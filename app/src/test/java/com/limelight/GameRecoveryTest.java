package com.limelight;

import android.app.Application;
import android.content.ComponentName;
import android.content.Intent;
import android.content.pm.ActivityInfo;
import android.os.SystemClock;

import com.limelight.GameRecoveryTestSupport.MuteConnection;
import com.limelight.GameRecoveryTestSupport.RecoveryBridge;
import com.limelight.binding.input.ControllerHandler;
import com.limelight.nvstream.jni.MoonBridge;
import com.limelight.nvstream.jni.NightjarPolicyJni;
import com.limelight.preferences.PreferenceConfiguration;

import org.junit.Test;
import org.junit.runner.RunWith;
import org.robolectric.Robolectric;
import org.robolectric.RuntimeEnvironment;
import org.robolectric.annotation.Config;
import org.robolectric.util.ReflectionHelpers;

import java.util.concurrent.atomic.AtomicInteger;

import static com.limelight.GameRecoveryTestSupport.*;
import static org.junit.Assert.*;

/**
 * Core tests for {@link GameRecovery}: recovery text/bitrate policy, microphone mute preservation
 * across reconnects, startup/disconnect/quit classification, and media failure provenance.
 */
@RunWith(org.robolectric.RobolectricTestRunner.class)
@Config(sdk = 29, application = Application.class)
public class GameRecoveryTest {
    /** A recovery that gives up says why its last attempt failed, then that it stopped (desktop's recovery_gave_up). */
    @Test public void aRecoveryThatGivesUpSaysWhyTheLastAttemptFailed() {
        String stopped = RuntimeEnvironment.getApplication().getString(R.string.stream_recovery_stopped);
        assertEquals("Starting the stream failed.\n\n" + stopped, GameRecovery.gaveUpText("Starting the stream failed.", stopped));
        assertEquals(stopped, GameRecovery.gaveUpText(null, stopped));
        assertEquals(stopped, GameRecovery.gaveUpText("", stopped));
        // A resume from the background that finds no attempts left names the failure too, else the unreachable PC.
        String unreachable = RuntimeEnvironment.getApplication().getString(R.string.stream_recovery_unreachable);
        assertEquals("The connection was lost.", GameRecovery.gaveUpCause("The connection was lost.", unreachable));
        assertEquals(unreachable, GameRecovery.gaveUpCause(null, unreachable));
        assertEquals(unreachable, GameRecovery.gaveUpCause("", unreachable));
        assertFalse(RuntimeEnvironment.getApplication().getString(R.string.stream_recovery_attempt, 2, 5).contains("Back"));
    }

    /** A bitrate the player set starts every reconnect; an automatic cut is where an automatic one starts again. */
    @Test public void aReconnectKeepsTheBitrateTheStreamSettledOn() {
        Game game = Robolectric.buildActivity(Game.class, new Intent()).get();
        game.currentBitrate = 12000;
        game.adaptiveBitrate = new com.limelight.nvstream.AdaptiveBitrateController(30000, 12000, 60, 0, 1920, 1080, null);
        Intent automatic = new Intent();
        game.streamRecovery.putSessionBitrate(automatic, true);
        assertEquals(12000, automatic.getIntExtra(GameRecovery.EXTRA_RECOVERY_AUTO_BITRATE, 0));
        assertFalse(automatic.hasExtra(GameRecovery.EXTRA_RECOVERY_MANUAL_BITRATE));
        // A Reconnect the player pressed starts from the saved bitrate again.
        Intent manualPress = new Intent(automatic);
        game.streamRecovery.putSessionBitrate(manualPress, false);
        assertFalse(manualPress.hasExtra(GameRecovery.EXTRA_RECOVERY_AUTO_BITRATE));
        // The automatic start is taken once, and only lowers the encoder's rate.
        Game replacement = Robolectric.buildActivity(Game.class, automatic).get();
        assertEquals(12000, replacement.streamRecovery.takeAutomaticBitrateStart());
        assertEquals(0, replacement.streamRecovery.takeAutomaticBitrateStart());
        assertEquals(12000, GameRecovery.automaticBitrateStart(30000, 12000));
        assertEquals(20000, GameRecovery.automaticBitrateStart(20000, 30000));
        assertEquals(30000, GameRecovery.automaticBitrateStart(30000, 0));

        // A bitrate the player set wins over the cut and starts the new stream with automatic bitrate off.
        game.sessionManualBitrate = 8000;
        Intent manual = new Intent();
        game.streamRecovery.putSessionBitrate(manual, true);
        assertEquals(8000, manual.getIntExtra(GameRecovery.EXTRA_RECOVERY_MANUAL_BITRATE, 0));
        assertFalse(manual.hasExtra(GameRecovery.EXTRA_RECOVERY_AUTO_BITRATE));
        Game restored = Robolectric.buildActivity(Game.class, manual).get();
        // Not read from the preferences: that loads the native library, which a unit test has not.
        restored.prefConfig = new PreferenceConfiguration();
        restored.prefConfig.automaticBitrate = true;
        restored.streamRecovery.restoreSessionBitrate();
        assertEquals(8000, restored.prefConfig.bitrate);
        assertEquals(8000, restored.sessionManualBitrate);
        assertFalse(restored.prefConfig.automaticBitrate);
    }

    @Test public void mergedManifestAllowsReturningToAStoppedStream() throws Exception {
        Game game = Robolectric.buildActivity(Game.class).get();
        ActivityInfo info = game.getPackageManager().getActivityInfo(new ComponentName(game, Game.class), 0);
        assertEquals(0, info.flags & ActivityInfo.FLAG_NO_HISTORY);
    }

    /**
     * A recreated stream screen ends its stream: another TV, monitor or panel must not recreate it for its colours, nor
     * Android's Bold text or form of address, which can be switched while the stream is in a small window.
     */
    @Test public void aScreenWithOtherColoursOrBoldTextKeepsTheStreamScreen() throws Exception {
        Application app = RuntimeEnvironment.getApplication();
        int kept = ActivityInfo.CONFIG_COLOR_MODE | ActivityInfo.CONFIG_FONT_WEIGHT_ADJUSTMENT
                | ActivityInfo.CONFIG_GRAMMATICAL_GENDER;
        for (Class<?> stream : new Class<?>[] {Game.class, GameSecondary.class}) {
            ActivityInfo info = app.getPackageManager().getActivityInfo(new ComponentName(app, stream), 0);
            assertEquals(stream.getSimpleName(), kept, info.configChanges & kept);
        }
    }

    @Test public void settingsAfterAShortcutsFailedStartHaveTheLibraryUnderThem() {
        Application app = org.robolectric.RuntimeEnvironment.getApplication();
        Intent start = new Intent(app, Game.class).putExtra(Game.EXTRA_PC_UUID, "pc-1").putExtra(Game.EXTRA_PC_NAME, "Desk");
        Intent[] alone = GameRecovery.settingsAfterFailedStart(app, start, true);
        assertEquals("a shortcut's stream had nothing under it: the library goes under Settings", 2, alone.length);
        assertEquals(AppView.class.getName(), alone[0].getComponent().getClassName());
        assertEquals("pc-1", alone[0].getStringExtra(AppView.UUID_EXTRA));
        assertEquals("Desk", alone[0].getStringExtra(AppView.NAME_EXTRA));
        assertEquals(com.limelight.preferences.StreamSettings.class.getName(), alone[1].getComponent().getClassName());
        Intent[] fromLibrary = GameRecovery.settingsAfterFailedStart(app, start, false);
        assertEquals("started from the library, which is still under it", 1, fromLibrary.length);
        assertEquals(com.limelight.preferences.StreamSettings.class.getName(), fromLibrary[0].getComponent().getClassName());
    }

    @Test public void passthroughNoticeFollowsTheLaunchButStatusFollowsTheCurrentRoute() throws Exception {
        Game first = recoveryGame();
        first.prefConfig.disableWarnings = false;
        String host = first.getString(R.string.audio_passthrough_host_fallback, "AC3");
        String output = first.getString(R.string.audio_passthrough_output_fallback, "AC3");
        first.audioPassthroughFallback(host);
        assertTrue(first.messages.showing());
        assertEquals(java.util.List.of(host), first.messages.notes());
        assertNull(first.connectionErrorMessage);

        Game recovered = recoveryGame();
        recovered.prefConfig.disableWarnings = false;
        try {
            assertTrue(first.streamRecovery.tryAutomaticRecovery());
            recovered.setIntent(awaitRecoveryLaunch(first, 1));
        } finally {
            cleanupRecovery(first);
        }
        assertTrue(recovered.messages.notes().isEmpty());
        recovered.audioPassthroughFallback(output);
        assertEquals(java.util.List.of(output), recovered.messages.notes());
        assertFalse(recovered.messages.showing());

        Game fresh = recoveryGame();
        fresh.prefConfig.disableWarnings = false;
        fresh.audioPassthroughFallback(host);
        assertTrue(fresh.messages.showing());
    }

    @Test public void aStreamWithoutTheChosenFullColorSaysSoOnceAlsoWithWarningsHidden() throws Exception {
        Game first = recoveryGame();
        assertTrue(first.prefConfig.disableWarnings);
        String lost = first.getString(R.string.sharp_color_unavailable_pc);
        first.fullColorLost(lost);
        assertTrue(first.messages.showing());

        Game recovered = recoveryGame();
        try {
            assertTrue(first.streamRecovery.tryAutomaticRecovery());
            recovered.setIntent(awaitRecoveryLaunch(first, 1));
        } finally {
            cleanupRecovery(first);
        }
        recovered.fullColorLost(lost);
        assertFalse("the same stream", recovered.messages.showing());
        assertEquals(java.util.List.of(lost), recovered.messages.notes());

        Game next = recoveryGame();
        next.fullColorLost(lost);
        assertTrue("the next stream", next.messages.showing());
    }

    @Test public void aSimplerPictureIsSaidOnceOnThePictureAlsoWithWarningsHidden() {
        for (boolean crashed : new boolean[] {false, true}) {
            Game game = recoveryGame();
            assertTrue(game.prefConfig.disableWarnings);
            game.setIntent(new Intent().putExtra(Game.EXTRA_PC_UUID, "failed"));
            android.content.SharedPreferences crashes = game.getSharedPreferences("recovery-test", 0);
            org.robolectric.shadows.ShadowToast.reset();
            try {
                if (crashed) {
                    crashes.edit().putInt("CrashCount", 1).putString("CrashHostUuid", "failed").commit();
                    GameVideoRecovery.apply(game, crashes);
                } else {
                    GameVideoRecovery.prepare(game.getIntent(), new int[3]);
                }
                GameVideoRecovery.connected(game);
                assertEquals(game.getString(crashed ? R.string.stream_video_safe_after_crash : R.string.stream_video_safe),
                        org.robolectric.shadows.ShadowToast.getTextOfLatestToast());
                GameVideoRecovery.connected(game);
                assertEquals("once", 1, org.robolectric.shadows.ShadowToast.shownToastCount());
            } finally {
                crashes.edit().clear().commit();
                cleanupRecovery(game);
            }
        }
    }

    @Test public void hiddenWarningsKeepPassthroughStatusWithoutAToast() {
        Game game = recoveryGame();
        game.prefConfig.disableWarnings = true;
        game.audioPassthroughFallback("Using Opus");
        assertEquals(java.util.List.of("Using Opus"), game.messages.notes());
        assertFalse(game.messages.showing());
    }

    @Test public void automaticRecoveryRestoresLocalAndControllerHostMuteBeforeCapture() throws Exception {
        for (boolean controllerMuted : new boolean[] {false, true}) {
            Game game = recoveryGame();
            MuteConnection connection = new MuteConnection();
            ReflectionHelpers.setField(game, "conn", connection);
            if (controllerMuted) connection.controllerMicrophoneState(new Object(), false, false, true);
            else connection.setMicrophoneMuted(true);
            try {
                assertTrue(ReflectionHelpers.callInstanceMethod(game.streamRecovery, "tryAutomaticRecovery"));
                Intent retry = awaitRecoveryLaunch(game, 1);
                assertRestoredMute(retry, true);
            } finally {
                cleanupRecovery(game);
            }
        }
    }

    /** The next stream watches the call itself: a call's mute carried over would stay after it. */
    @Test public void aCallsMuteEndsWithTheCallWhileTheUsersReachesTheNextStream() throws Exception {
        for (String mutedBy : new String[] {"call", "user", "controller", "controller in the call",
                "controller that left in the call"}) {
            Game game = recoveryGame();
            MuteConnection connection = new MuteConnection();
            ReflectionHelpers.setField(game, "conn", connection);
            if (mutedBy.equals("user")) connection.setMicrophoneMuted(true);
            if (mutedBy.equals("controller")) connection.controllerMicrophoneState(new Object(), false, false, true);
            ReflectionHelpers.callInstanceMethod(game.lifecycle, "onCallMode",
                    ReflectionHelpers.ClassParameter.from(int.class, android.media.AudioManager.MODE_IN_CALL));
            assertTrue(mutedBy, connection.isMicrophoneMuted());
            if (mutedBy.endsWith("in the call")) {
                Object pad = new Object();
                connection.controllerMicrophoneState(pad, false, false, true);
                if (mutedBy.contains("left")) connection.releaseControllerMicrophone(pad);
            }
            try {
                assertTrue(ReflectionHelpers.callInstanceMethod(game.streamRecovery, "tryAutomaticRecovery"));
                assertRestoredMute(awaitRecoveryLaunch(game, 1), !mutedBy.equals("call"));
            } finally {
                // The call also silenced the sound, for the whole process.
                ReflectionHelpers.callInstanceMethod(game.lifecycle, "onCallMode",
                        ReflectionHelpers.ClassParameter.from(int.class, android.media.AudioManager.MODE_NORMAL));
                cleanupRecovery(game);
            }
        }
    }

    @Test public void lockResumeKeepsHostMuteAfterTheStoppedConnectionClearsControllerState() throws Exception {
        Game game = establishedGame();
        MuteConnection connection = new MuteConnection();
        connection.controllerMicrophoneState(new Object(), false, false, true);
        ReflectionHelpers.setField(game, "conn", connection);
        try {
            game.onPause();
            game.onStop();
            Thread stopping = ReflectionHelpers.getField(game, "connectionStopThread");
            join(stopping);
            assertFalse(connection.isMicrophoneMutedForReconnect());
            game.onResume();
            assertRestoredMute(awaitRecoveryLaunch(game, 1), true);
        } finally {
            cleanupRecovery(game);
        }
    }

    @Test public void manualAndOutputReconnectPreserveTheCurrentMuteWithoutPersistingAnOldMute() {
        for (boolean outputSwitch : new boolean[] {false, true}) {
            Game game = recoveryGame();
            MuteConnection connection = new MuteConnection();
            ReflectionHelpers.setField(game, "conn", connection);
            ReflectionHelpers.setField(game, "outputSwitchPending", outputSwitch);
            connection.setMicrophoneMuted(true);
            assertRestoredMute(ReflectionHelpers.callInstanceMethod(game.streamRecovery, "createReconnectIntent"), true);
            connection.setMicrophoneMuted(false);
            assertRestoredMute(ReflectionHelpers.callInstanceMethod(game.streamRecovery, "createReconnectIntent"), false);
        }
        // A separate fresh launch still uses the unmuted default; the choice belongs to this session.
        assertRestoredMute(new Intent(), false);
    }

    @Test public void manualReconnectKeepsTheMuteSnapshotWhenTheStoppedConnectionIsGone() throws Exception {
        Game game = recoveryGame();
        MuteConnection connection = new MuteConnection();
        connection.controllerMicrophoneState(new Object(), false, false, true);
        ReflectionHelpers.setField(game, "conn", connection);
        ReflectionHelpers.callInstanceMethod(game.streamConnection, "stopConnection");
        Thread stopping = ReflectionHelpers.getField(game, "connectionStopThread");
        join(stopping);
        assertFalse(connection.isMicrophoneMutedForReconnect());
        ReflectionHelpers.setField(game, "conn", null);
        assertRestoredMute(ReflectionHelpers.callInstanceMethod(game.streamRecovery, "createReconnectIntent"), true);
    }

    @Test
    @Config(shadows = PcViewLifecycleTest.NoNativeMoonBridge.class, instrumentedPackages = "com.limelight.nvstream.jni")
    public void finalControllerTeardownMuteReachesAlreadyPreparedRecoveryAndReconnectIntents() throws Exception {
        for (boolean automatic : new boolean[] {false, true}) {
            Game game = recoveryGame();
            MuteConnection connection = new MuteConnection();
            ReflectionHelpers.setField(game, "conn", connection);
            PreferenceConfiguration config = ReflectionHelpers.getField(game, "prefConfig");
            // This fixture has no Shield service; do not post a successful binding with a null binder.
            org.robolectric.Shadows.shadowOf(game.getApplication()).declareComponentUnbindable(
                    new ComponentName("com.nvidia.blakepairing", "com.nvidia.blakepairing.AccessoryService"));
            ControllerHandler handler = new ControllerHandler(game, connection, null, config) {
                @Override public synchronized void stop() {
                    // A USB worker can publish its last host mute while being synchronously joined.
                    Object owner = new Object();
                    connection.controllerMicrophoneState(owner, false, false, true);
                    connection.releaseControllerMicrophone(owner);
                    super.stop();
                }
            };
            ReflectionHelpers.setField(game, "controllerHandler", handler);
            try {
                assertFalse(connection.isMicrophoneMutedForReconnect());
                if (automatic) assertTrue(ReflectionHelpers.callInstanceMethod(game.streamRecovery, "tryAutomaticRecovery"));
                else ReflectionHelpers.callInstanceMethod(game.streamRecovery, "reconnectStream");
                assertRestoredMute(awaitRecoveryLaunch(game, automatic ? 1 : 0), true);
            } finally {
                cleanupRecovery(game);
                handler.destroy();
            }
        }
    }

    /** Only an automatic recovery tries again while the PC closes the old stream; other refusals and the user's own start show. */
    @Test
    @Config(shadows = RecoveryBridge.class, instrumentedPackages = "com.limelight.nvstream.jni")
    public void aRecoveryRetriesWhileThePcClosesTheOldStreamAndAFreshStartShowsIt() {
        for (boolean recovering : new boolean[] {true, false}) {
            for (boolean closing : new boolean[] {true, false}) {
                String condition = "recovering " + recovering + ", closing " + closing;
                Game game = recoveryGame();
                long started = SystemClock.elapsedRealtime();
                if (recovering) {
                    game.setIntent(new Intent().putExtra("RecoveryAttempts", 1).putExtra("RecoveryStarted", started));
                    setBudget(game, 1, started);
                }
                game.conn = new MuteConnection() {
                    @Override public boolean wasRefusedWhileClosing() { return closing; }
                };
                game.connected = false;
                game.connecting = true;
                try {
                    game.stageFailed("Game", 0, 503);
                    boolean retries = recovering && closing;
                    assertEquals(condition, retries, game.pendingRecovery != null);
                    assertEquals(condition, recovering ? (closing ? 2 : 1) : 0, game.recoveryAttempts);
                    assertEquals(condition, retries, game.streamMenu == null);
                } finally {
                    cleanupRecovery(game);
                }
            }
        }
    }

    /** A PC that never finishes closing ends the recovery with its budget, and the dialog offers Reconnect. */
    @Test
    @Config(shadows = RecoveryBridge.class, instrumentedPackages = "com.limelight.nvstream.jni")
    public void aPcThatNeverFinishesClosingEndsTheRecovery() {
        Game game = recoveryGame();
        long started = SystemClock.elapsedRealtime();
        game.setIntent(new Intent().putExtra("RecoveryAttempts", 5).putExtra("RecoveryStarted", started));
        setBudget(game, 5, started);
        game.conn = new MuteConnection() {
            @Override public boolean wasRefusedWhileClosing() { return true; }
        };
        game.connected = false;
        game.connecting = true;
        try {
            game.stageFailed("Game", 0, 503);
            assertNull(game.pendingRecovery);
            assertNotNull(game.streamMenu);
            game.streamMenu.findViewById(R.id.conn_error_details).performClick();
            assertTrue(game.streamMenu.<android.widget.TextView>findViewById(R.id.conn_error_detail_text).getText().toString()
                    .contains(game.getString(R.string.stream_recovery_stopped)));
        } finally {
            cleanupRecovery(game);
        }
    }

    @Test
    @Config(shadows = RecoveryBridge.class, instrumentedPackages = "com.limelight.nvstream.jni")
    public void nativeStartupTimeoutQueuesNextRecoveryWithoutAConnectivityProbe() {
        Game game = recoveryGame();
        long started = SystemClock.elapsedRealtime();
        game.setIntent(new Intent().putExtra("RecoveryAttempts", 1).putExtra("RecoveryStarted", started));
        setBudget(game, 1, started);
        ReflectionHelpers.setField(game, "connected", false);
        ReflectionHelpers.setField(game, "connecting", true);
        RecoveryBridge.connectivityTests = 0;
        try {
            game.stageFailed("Control stream establishment", MoonBridge.ML_PORT_FLAG_UDP_47999, 110);
            assertNotNull(ReflectionHelpers.getField(game, "pendingRecovery"));
            assertEquals(2, game.recoveryAttempts);
            assertEquals(0, RecoveryBridge.connectivityTests);
            assertNull(ReflectionHelpers.getField(game, "streamMenu"));
        } finally {
            cleanupRecovery(game);
        }
    }

    @Test
    @Config(shadows = RecoveryBridge.class, instrumentedPackages = "com.limelight.nvstream.jni")
    public void aLocalVideoCrashRestartsOnceWithoutEffectsOrLaunchingAnotherGame() throws Exception {
        for (int code : new int[]{MoonBridge.CLIENT_ERROR_DECODER, MoonBridge.CLIENT_ERROR_VULKAN_RENDERER}) {
            Game first = establishedGame();
            Game next = establishedGame();
            first.conn = new MuteConnection();
            first.sessionManualBitrate = 16_000;
            first.prefConfig.width = 1920;
            first.prefConfig.height = 1080;
            first.prefConfig.resolutionFollowsScreen = true;
            try {
                first.connectionTerminated(code);
                Intent retry = awaitRecoveryLaunch(first, 1);
                startStream(next, retry);
                assertTrue(next.streamRecovery.isResumeOnlyStream());
                assertEquals(73, retry.getIntExtra(Game.EXTRA_APP_ID, 0));
                assertTrue(retry.getBooleanExtra(Game.EXTRA_RECOVERY_MEDIA_FAILURE, false));
                next.prefConfig.resolutionFollowsScreen = true;
                next.prefConfig.videoFormat = PreferenceConfiguration.FormatOption.FORCE_HEVC;
                next.prefConfig.vulkanRender = next.prefConfig.enableHdr = next.prefConfig.frameWarp = true;
                GameVideoRecovery.apply(next, next.tombstonePrefs);
                next.streamRecovery.restoreSessionBitrate();
                assertFalse(next.prefConfig.vulkanRender || next.prefConfig.enableHdr || next.prefConfig.frameWarp);
                assertEquals(1280, next.prefConfig.width);
                assertEquals(720, next.prefConfig.height);
                assertEquals(16_000, next.prefConfig.bitrate);
                assertEquals(PreferenceConfiguration.FormatOption.FORCE_HEVC, next.prefConfig.videoFormat);
                assertFalse("a second local failure is terminal", next.streamRecovery.tryVideoRecovery());
            } finally {
                cleanupRecovery(first);
                cleanupRecovery(next);
            }
        }
    }

    @Test
    public void aRateKeptOrChosenForThisStreamIsNeverAnAutomaticTrial() {
        Game game = recoveryGame();
        game.conn = null;
        game.prefConfig.bitrate = 40_000;
        assertEquals(40_000, GameStreamTips.trialBitrate(game));
        game.prefConfig.keepBitrate = true;
        assertEquals(0, GameStreamTips.trialBitrate(game));
        game.prefConfig.keepBitrate = false;
        game.sessionManualBitrate = 40_000;
        assertEquals(0, GameStreamTips.trialBitrate(game));
        game.sessionManualBitrate = 0;
        game.healthTrialBitrate = 10_000;
        assertEquals(0, GameStreamTips.trialBitrate(game));
    }

    @Test
    public void afterProcessDeathOnlyTheAffectedPcGetsSimplerPlaybackWithItsFixedSettings() {
        Game game = recoveryGame();
        android.content.SharedPreferences crashes = game.getSharedPreferences("recovery-test", 0);
        crashes.edit().putInt("CrashCount", 3).putString("CrashHostUuid", "failed").commit();
        PreferenceConfiguration config = game.prefConfig;
        config.width = 2560;
        config.height = 1440;
        config.fps = 120;
        config.bitrate = 40_000;
        config.videoFormat = PreferenceConfiguration.FormatOption.FORCE_HEVC;
        config.vrrRequested = config.vrr = true;
        config.vulkanRender = config.frameWarp = true;
        try {
            game.setIntent(new Intent().putExtra(Game.EXTRA_PC_UUID, "other"));
            GameVideoRecovery.apply(game, crashes);
            assertTrue(config.vulkanRender && config.frameWarp);
            game.setIntent(new Intent().putExtra(Game.EXTRA_PC_UUID, "failed"));
            GameVideoRecovery.apply(game, crashes);
            assertFalse(config.vrr || config.vrrRequested || config.vulkanRender || config.frameWarp);
            assertEquals(2560, config.width);
            assertEquals(1440, config.height);
            assertEquals(120, config.fps);
            assertEquals(40_000, config.bitrate);
            assertEquals(PreferenceConfiguration.FormatOption.FORCE_HEVC, config.videoFormat);
        } finally {
            crashes.edit().clear().commit();
            cleanupRecovery(game);
        }
    }

    @Test
    public void localVideoRecoveryRespectsExplicitChoicesAndNeverRejoinsAsAGuest() {
        Game game = recoveryGame();
        game.prefConfig.autoReconnect = false;
        assertNull(GameVideoRecovery.plan(game, false));
        game.prefConfig.autoReconnect = true;
        assertNull(GameVideoRecovery.plan(game, true));
        game.prefConfig.videoFormat = PreferenceConfiguration.FormatOption.FORCE_PYROWAVE;
        assertNull(GameVideoRecovery.plan(game, false));
        game.prefConfig.videoFormat = PreferenceConfiguration.FormatOption.AUTO;
        game.prefConfig.width = 3840;
        game.prefConfig.height = 2160;
        game.prefConfig.fps = 120;
        assertArrayEquals("fixed picture and refresh stay fixed", new int[3], GameVideoRecovery.plan(game, false));
    }

    /** A generic video-stage failure without a local decoder record is not proof of a crash. */
    @Test
    @Config(shadows = RecoveryBridge.class, instrumentedPackages = "com.limelight.nvstream.jni")
    public void aVideoStartFailureOffersAnotherTryAndTheSettings() {
        Game game = recoveryGame();
        game.connected = false;
        game.connecting = true;
        try {
            game.stageFailed("video stream establishment", 0, -1);
            android.app.Dialog dialog = game.streamMenu;
            assertNotNull(dialog);
            assertEquals(game.getString(R.string.video_decoder_init_failed),
                    dialog.<android.widget.TextView>findViewById(R.id.conn_error_message).getText().toString());
            for (int button : new int[]{R.id.conn_retry, R.id.conn_settings}) {
                assertEquals(android.view.View.VISIBLE, dialog.findViewById(button).getVisibility());
            }
        } finally {
            cleanupRecovery(game);
        }
    }

    @Test
    @Config(shadows = RecoveryBridge.class, instrumentedPackages = "com.limelight.nvstream.jni")
    public void aMissingGameOrPairingRequiresANewChoiceAndAnUnsupportedFormatOffersSettings() {
        for (int reason : new int[]{R.string.startup_not_paired, R.string.pc_another_answers,
                R.string.stream_recovery_session_changed, R.string.startup_app_missing,
                R.string.startup_resume_missing, R.string.startup_device_resolution_unsupported,
                R.string.startup_launch_cancelled, R.string.input_only_other_game, R.string.startup_permission_denied,
                R.string.guest_denied, R.string.guest_blocked, R.string.guest_leave_first}) {
            Game game = recoveryGame();
            game.conn = new MuteConnection() {
                @Override public int getStartupFailureMessage() { return reason; }
            };
            game.connected = false;
            game.connecting = true;
            game.getIntent().putExtra(Game.EXTRA_PC_NAME, "Desk");
            try {
                game.displayMessage(game.getString(reason));
                // Another PC at the address comes with the HTTP ports for a recovery's sake; none is in question.
                RecoveryBridge.connectivityTests = 0;
                game.stageFailed("Game", reason == R.string.pc_another_answers
                        ? com.limelight.nvstream.jni.MoonBridge.ML_PORT_FLAG_TCP_47984
                                | com.limelight.nvstream.jni.MoonBridge.ML_PORT_FLAG_TCP_47989 : 0, 0);
                assertEquals(0, RecoveryBridge.connectivityTests);
                android.app.Dialog dialog = game.streamMenu;
                assertNotNull(dialog);
                assertRecoveryMessage(dialog, game.getString(reason));
                assertEquals("Desk", dialog.<android.widget.TextView>findViewById(R.id.conn_error_what).getText().toString());
                assertEquals(reason == R.string.startup_permission_denied || reason == R.string.guest_denied
                                ? android.view.View.VISIBLE : android.view.View.GONE,
                        dialog.findViewById(R.id.conn_retry).getVisibility());
                assertEquals(android.view.View.GONE, dialog.findViewById(R.id.conn_test).getVisibility());
                assertEquals(reason == R.string.startup_device_resolution_unsupported
                                ? android.view.View.VISIBLE : android.view.View.GONE,
                        dialog.findViewById(R.id.conn_settings).getVisibility());
                dialog.findViewById(R.id.conn_back).performClick();
                assertTrue(game.isFinishing());
                assertNull(game.pendingRecovery);
                assertNull(org.robolectric.Shadows.shadowOf(game).getNextStartedActivity());
            } finally {
                cleanupRecovery(game);
            }
        }
    }

    /** The PC answered, so nothing is wrong with the connection: a heading of its own, and no network test. */
    @Test
    @Config(shadows = RecoveryBridge.class, instrumentedPackages = "com.limelight.nvstream.jni")
    public void anotherAccountAtThePcReadsAsWhatHappenedNotAsAFault() {
        for (boolean exhausted : new boolean[] {true, false}) {
            Game game = recoveryGame();
            game.conn = new MuteConnection() {
                @Override public int getStartupFailureMessage() { return R.string.startup_other_account; }
            };
            try {
                game.streamRecovery.showStartupFailure(game.getString(R.string.startup_other_account), false, exhausted);
                android.app.Dialog dialog = game.streamMenu;
                assertEquals(game.getString(R.string.startup_other_account_title),
                        dialog.<android.widget.TextView>findViewById(R.id.conn_error_title).getText().toString());
                assertEquals(android.view.View.VISIBLE, dialog.findViewById(R.id.conn_retry).getVisibility());
                assertEquals(game.getString(R.string.pair_try_again),
                        dialog.<android.widget.TextView>findViewById(R.id.conn_retry).getText().toString());
                assertEquals(android.view.View.GONE, dialog.findViewById(R.id.conn_test).getVisibility());
                assertEquals(android.view.View.GONE, dialog.findViewById(R.id.conn_settings).getVisibility());
            } finally {
                cleanupRecovery(game);
            }
        }
    }

    /** A router may forward another port to the PC, whose stream still uses the ports beside its own. */
    @Test
    @Config(shadows = RecoveryBridge.class, instrumentedPackages = "com.limelight.nvstream.jni")
    public void theNamedPortsAreCountedFromThePcsOwnPort() {
        for (int own : new int[] {47989, 0}) {
            com.limelight.nvstream.http.ComputerDetails pc = new com.limelight.nvstream.http.ComputerDetails();
            pc.externalPort = own;
            Game game = recoveryGame();
            game.conn = new MuteConnection() {
                @Override public com.limelight.nvstream.http.ComputerDetails getHostDetails() { return pc; }
            };
            game.connected = false;
            game.connecting = true;
            game.getIntent().putExtra(Game.EXTRA_PORT, 50000);
            RecoveryBridge.portsNamedFrom = 0;
            try {
                game.stageFailed("RTSP handshake", com.limelight.nvstream.jni.MoonBridge.ML_PORT_FLAG_TCP_48010, 110);
                assertEquals("until the PC named its port, the one dialled", own == 0 ? 50000 : own,
                        RecoveryBridge.portsNamedFrom);
            } finally {
                cleanupRecovery(game);
            }
        }
    }

    /** The device may have been on another network for a while: Reconnect stays once automatic reconnecting stopped. */
    @Test
    @Config(shadows = RecoveryBridge.class, instrumentedPackages = "com.limelight.nvstream.jni")
    public void aReconnectThatOnlyMetAnotherPcCanBeTriedAgain() {
        for (boolean exhausted : new boolean[] {true, false}) {
            Game game = recoveryGame();
            game.conn = new MuteConnection() {
                @Override public int getStartupFailureMessage() { return R.string.pc_another_answers; }
            };
            try {
                game.streamRecovery.showStartupFailure("Another PC", false, exhausted);
                assertEquals(exhausted ? android.view.View.VISIBLE : android.view.View.GONE,
                        game.streamMenu.findViewById(R.id.conn_retry).getVisibility());
            } finally {
                cleanupRecovery(game);
            }
        }
    }

    // The review's regression: video showed, the network dropped, and the first reconnect had no frame
    // yet when it dropped too. The chain carries its video, so the next attempt follows; a stream whose
    // chain never showed video shows its error at once, and a network return does not reconnect it.
    @Test
    @Config(shadows = RecoveryBridge.class, instrumentedPackages = "com.limelight.nvstream.jni")
    public void aReconnectWithoutAFrameYetKeepsTheChainGoingAfterARealDrop() throws Exception {
        Game shown = establishedGame();
        ReflectionHelpers.setField(shown, "conn", new MuteConnection());
        try {
            assertTrue(ReflectionHelpers.callInstanceMethod(shown.streamRecovery, "tryAutomaticRecovery"));
            assertTrue("the drop came after video", awaitRecoveryLaunch(shown, 1).getBooleanExtra("RecoveryVideoShown", false));
        } finally {
            cleanupRecovery(shown);
        }
        for (boolean chainHadVideo : new boolean[] {true, false}) {
            Game attempt = establishedGame();
            ReflectionHelpers.setField(ReflectionHelpers.getField(attempt, "decoderRenderer"), "lastVideoFrameTimeMs", 0L);
            attempt.setIntent(new Intent().putExtra("RecoveryVideoShown", chainHadVideo));
            ReflectionHelpers.setField(attempt, "conn", new MuteConnection() {
                @Override public boolean hasEndedSession(boolean recoveryFollows) { return false; }
            });
            try {
                attempt.connectionTerminated(MoonBridge.ML_ERROR_NO_VIDEO_TRAFFIC);
                assertEquals(chainHadVideo, ReflectionHelpers.getField(attempt, "pendingRecovery") != null);
            } finally {
                cleanupRecovery(attempt);
            }
        }
        for (boolean video : new boolean[] {true, false}) {
            Game returned = establishedGame();
            PreferenceConfiguration prefs = ReflectionHelpers.getField(returned, "prefConfig");
            prefs.networkGraceSeconds = 0;
            if (!video) {
                ReflectionHelpers.setField(ReflectionHelpers.getField(returned, "decoderRenderer"), "lastVideoFrameTimeMs", 0L);
            }
            ReflectionHelpers.setField(returned, "conn", new MuteConnection());
            try {
                returned.streamNetworkReturned(MoonBridge.NETWORK_CANNOT_CONTINUE, false);
                org.robolectric.shadows.ShadowLooper.idleMainLooper();
                assertEquals("a network return reconnects only a stream that had video",
                        video, ReflectionHelpers.getField(returned.streamRecovery, "pendingRecoveryIntent") != null);
            } finally {
                cleanupRecovery(returned);
            }
        }
    }

    /**
     * The PC moved to another Windows session, which ended the game: every attempt may start it again until one
     * shows video. After that the leave is used up: Home and back, another drop or an output change only resumes.
     */
    @Test
    @Config(shadows = RecoveryBridge.class, instrumentedPackages = "com.limelight.nvstream.jni")
    public void aSessionSwitchMayStartTheGameAgainOnlyUntilTheStreamIsBack() throws Exception {
        Game dropped = establishedGame();
        ReflectionHelpers.setField(dropped, "conn", new MuteConnection());
        Game early = establishedGame();
        ReflectionHelpers.setField(ReflectionHelpers.getField(early, "decoderRenderer"), "lastVideoFrameTimeMs", 0L);
        Game back = establishedGame();
        try {
            dropped.connectionTerminated(MoonBridge.CLIENT_ERROR_SESSION_SWITCH);
            startStream(early, awaitRecoveryLaunch(dropped, 1));
            assertFalse("the reconnect may start the game", early.streamRecovery.isResumeOnlyStream());

            assertTrue(early.streamRecovery.tryAutomaticRecovery(false));
            startStream(back, awaitRecoveryLaunch(early, 5));
            assertFalse("so may the next attempt when no video came", back.streamRecovery.isResumeOnlyStream());

            assertTrue("an output change", resumesOnly(back.streamRecovery, true));
            Game returned = leaveAndReturn(back, 5000);
            try {
                assertTrue("Home and back", returned.streamRecovery.isResumeOnlyStream());
                assertTrue(returned.streamRecovery.tryAutomaticRecovery(false));
                Game later = Robolectric.buildActivity(Game.class).get();
                startStream(later, awaitRecoveryLaunch(returned, 5));
                assertTrue("a later drop", later.streamRecovery.isResumeOnlyStream());
            } finally {
                cleanupRecovery(returned);
            }
        } finally {
            cleanupRecovery(dropped);
            cleanupRecovery(early);
            cleanupRecovery(back);
        }
    }

    @Test
    public void pauseAndPlayIsNeverReplayedOrConvertedToAnOrdinaryLaunch() {
        Game first = Robolectric.buildActivity(Game.class).get();
        first.setIntent(new Intent().putExtra(Game.EXTRA_PAUSE_AND_PLAY, "single press"));
        assertFalse(first.streamRecovery.isResumeOnlyStream());
        Intent retry = ReflectionHelpers.callInstanceMethod(first.streamRecovery, "createReconnectIntent");
        assertFalse(retry.hasExtra(Game.EXTRA_PAUSE_AND_PLAY));
        Game next = Robolectric.buildActivity(Game.class).get();
        next.setIntent(retry.putExtra(GameRecovery.EXTRA_RECOVERY_RELAUNCH, true));
        assertTrue(next.streamRecovery.isResumeOnlyStream());
        assertTrue(resumesOnly(next.streamRecovery, false));
    }

    /** Whether the stream that {@code recovery}'s own reconnect starts may only resume. */
    private static boolean resumesOnly(GameRecovery recovery, boolean outputChange) {
        Intent retry = ReflectionHelpers.callInstanceMethod(recovery, "createReconnectIntent",
                ReflectionHelpers.ClassParameter.from(boolean.class, outputChange));
        Game next = Robolectric.buildActivity(Game.class).get();
        next.setIntent(retry);
        return next.streamRecovery.isResumeOnlyStream();
    }

    @Test
    @Config(shadows = RecoveryBridge.class, instrumentedPackages = "com.limelight.nvstream.jni")
    public void confirmedHostExitFinishesWithoutAnErrorOrRetryWithRecoveryOnOrOff() {
        for (boolean recoveryEnabled : new boolean[] {false, true}) {
            Game game = establishedGame();
            PreferenceConfiguration prefs = ReflectionHelpers.getField(game, "prefConfig");
            prefs.autoReconnect = recoveryEnabled;
            AtomicInteger probes = new AtomicInteger();
            ReflectionHelpers.setField(game, "conn", new MuteConnection() {
                @Override public boolean hasEndedSession(boolean recoveryFollows) { probes.incrementAndGet(); return true; }
            });
            RecoveryBridge.connectivityTests = 0;
            try {
                game.connectionTerminated(-1);
                assertEquals(1, probes.get());
                assertTrue(game.isFinishing());
                assertNull(ReflectionHelpers.getField(game, "pendingRecovery"));
                assertNull(ReflectionHelpers.getField(game, "streamMenu"));
                assertEquals(0, RecoveryBridge.connectivityTests);
                assertNull(org.robolectric.Shadows.shadowOf(game).getNextStartedActivity());
            } finally {
                cleanupRecovery(game);
            }
        }
    }

    /** Only a stream that reconnects on its own may stop waiting early: with recovery off or spent, nothing asks the PC again. */
    @Test
    @Config(shadows = RecoveryBridge.class, instrumentedPackages = "com.limelight.nvstream.jni")
    public void onlyADropThatReconnectsAsksThePcBriefly() {
        for (String recovery : new String[] {"on", "off", "spent"}) {
            Game game = establishedGame();
            game.prefConfig.autoReconnect = !recovery.equals("off");
            if (recovery.equals("spent")) setBudget(game, NightjarPolicyJni.RECOVERY_MAX_ATTEMPTS, SystemClock.elapsedRealtime());
            java.util.List<Boolean> asked = new java.util.ArrayList<>();
            ReflectionHelpers.setField(game, "conn", new MuteConnection() {
                @Override public boolean hasEndedSession(boolean recoveryFollows) {
                    asked.add(recoveryFollows);
                    return true;
                }
            });
            try {
                game.connectionTerminated(-1);
                assertEquals(recovery, java.util.List.of(recovery.equals("on")), asked);
                assertTrue("the session is over: it closes quietly", game.isFinishing());
                assertNull(recovery, game.streamMenu);
            } finally {
                cleanupRecovery(game);
            }
        }
    }

    /**
     * The PC ended the session but its answer came too late for the drop: the player sees the first
     * reconnect begin, then the stream closes as it does after an answer in time. It never comes back.
     */
    @Test
    @Config(shadows = RecoveryBridge.class, instrumentedPackages = "com.limelight.nvstream.jni")
    public void aSessionWhoseEndIsHeardLateClosesDuringTheReconnect() throws Exception {
        Game dropped = establishedGame();
        ReflectionHelpers.setField(dropped, "conn", new MuteConnection() {
            @Override public boolean hasEndedSession(boolean recoveryFollows) { return false; }
        });
        Game resumed = establishedGame();
        try {
            dropped.connectionTerminated(-1);
            assertNotNull(dropped.pendingRecovery);
            assertNotNull("the reconnect shows", dropped.spinner);
            startStream(resumed, awaitRecoveryLaunch(dropped, 0));
            assertTrue("it never launches a game", resumed.streamRecovery.isResumeOnlyStream());
            ReflectionHelpers.setField(resumed, "conn", new MuteConnection());
            resumed.connected = false;
            resumed.connecting = true;
            // What a resume reports once the PC says that the session is over.
            resumed.connectionTerminated(MoonBridge.ML_ERROR_GRACEFUL_TERMINATION);
            assertTrue(resumed.isFinishing());
            assertNull(resumed.pendingRecovery);
            assertNull("no error over it", resumed.streamMenu);
            org.robolectric.shadows.ShadowLooper.idleMainLooper(30, java.util.concurrent.TimeUnit.SECONDS);
            assertNull(org.robolectric.Shadows.shadowOf(resumed).getNextStartedActivity());
        } finally {
            cleanupRecovery(dropped);
            cleanupRecovery(resumed);
        }
    }

    @Test
    @Config(shadows = RecoveryBridge.class, instrumentedPackages = "com.limelight.nvstream.jni")
    public void unconfirmedDisconnectStillRetriesOrShowsTheOriginalErrorAndKeepsItsReason() {
        for (boolean recoveryEnabled : new boolean[] {false, true}) {
            Game game = establishedGame();
            PreferenceConfiguration prefs = ReflectionHelpers.getField(game, "prefConfig");
            prefs.autoReconnect = recoveryEnabled;
            ReflectionHelpers.setField(game, "conn", new MuteConnection() {
                @Override public boolean hasEndedSession(boolean recoveryFollows) { return false; }
            });
            try {
                game.connectionTerminated(-1);
                // With recovery off the stream closes and says why in a message that outlives it.
                assertEquals(!recoveryEnabled, game.isFinishing());
                assertEquals(recoveryEnabled, ReflectionHelpers.getField(game, "pendingRecovery") != null);
                assertNull(ReflectionHelpers.getField(game, "streamMenu"));
                if (!recoveryEnabled) {
                    String toast = org.robolectric.shadows.ShadowToast.getTextOfLatestToast();
                    assertEquals(game.getString(R.string.lost_connection), toast);
                }
                assertTrue(LimeLog.getRedactedLog().contains("Connection terminated: -1"));
            } finally {
                cleanupRecovery(game);
            }
        }
    }

    @Test
    @Config(shadows = RecoveryBridge.class, instrumentedPackages = "com.limelight.nvstream.jni")
    public void quittingFromTheStreamMenuEndsQuietlyWhenTheHostDropsTheStream() throws Exception {
        for (boolean recoveryEnabled : new boolean[] {false, true}) {
            Game game = establishedGame();
            PreferenceConfiguration prefs = ReflectionHelpers.getField(game, "prefConfig");
            prefs.autoReconnect = recoveryEnabled;
            java.util.concurrent.CountDownLatch quitting = new java.util.concurrent.CountDownLatch(1);
            java.util.concurrent.CountDownLatch answered = new java.util.concurrent.CountDownLatch(1);
            ReflectionHelpers.setField(game, "conn", new MuteConnection() {
                @Override public void closeGame() {
                    quitting.countDown();
                    // The host tears the stream down before Quit game answers.
                    try { answered.await(HANG_GUARD_MS, java.util.concurrent.TimeUnit.MILLISECONDS); }
                    catch (InterruptedException e) { Thread.currentThread().interrupt(); }
                }
                // The game is still exiting, so the host does not look idle yet.
                @Override public boolean hasEndedSession(boolean recoveryFollows) { return false; }
            });
            RecoveryBridge.connectivityTests = 0;
            try {
                ReflectionHelpers.callInstanceMethod(game.menuActions, "quitStreamApp");
                assertTrue(quitting.await(HANG_GUARD_MS, java.util.concurrent.TimeUnit.MILLISECONDS));
                game.connectionTerminated(-1);
                assertTrue(game.isFinishing());
                assertNull(ReflectionHelpers.getField(game, "pendingRecovery"));
                assertNull(ReflectionHelpers.getField(game, "streamMenu"));
                assertEquals(0, RecoveryBridge.connectivityTests);
                assertNull(org.robolectric.Shadows.shadowOf(game).getNextStartedActivity());
            } finally {
                answered.countDown();
                cleanupRecovery(game);
            }
        }
    }

    @Test
    @Config(shadows = RecoveryBridge.class, instrumentedPackages = "com.limelight.nvstream.jni")
    public void aFailedQuitRequestLeavesLaterFailuresVisible() throws Exception {
        Game game = establishedGame();
        PreferenceConfiguration prefs = ReflectionHelpers.getField(game, "prefConfig");
        prefs.autoReconnect = false;
        java.util.concurrent.CountDownLatch refused = new java.util.concurrent.CountDownLatch(1);
        ReflectionHelpers.setField(game, "conn", new MuteConnection() {
            @Override public void closeGame() throws java.io.IOException {
                refused.countDown();
                throw new java.io.IOException("The host did not quit the app.");
            }
            @Override public boolean hasEndedSession(boolean recoveryFollows) { return false; }
        });
        try {
            ReflectionHelpers.callInstanceMethod(game.menuActions, "quitStreamApp");
            assertTrue(refused.await(HANG_GUARD_MS, java.util.concurrent.TimeUnit.MILLISECONDS));
            awaitHostAction(game);
            // The stream outlived the time a dropped stream takes to report.
            org.robolectric.shadows.ShadowLooper.idleMainLooper(16, java.util.concurrent.TimeUnit.SECONDS);
            game.connectionTerminated(-1);
            // Not a graceful exit: the reason shows in a message that outlives the stream.
            assertTrue(game.isFinishing());
            String toast = org.robolectric.shadows.ShadowToast.getTextOfLatestToast();
            assertEquals(game.getString(R.string.lost_connection), toast);
        } finally {
            cleanupRecovery(game);
        }
    }

    @Test
    @Config(shadows = RecoveryBridge.class, instrumentedPackages = "com.limelight.nvstream.jni")
    public void aRequestThatFailsAfterTheHostDroppedTheStreamStillEndsQuietly() throws Exception {
        for (String request : new String[] {"quitStreamApp", "endRemoteSession"}) {
            for (boolean recoveryEnabled : new boolean[] {false, true}) {
                Game game = establishedGame();
                PreferenceConfiguration prefs = ReflectionHelpers.getField(game, "prefConfig");
                prefs.autoReconnect = recoveryEnabled;
                java.util.concurrent.CountDownLatch failed = new java.util.concurrent.CountDownLatch(1);
                ReflectionHelpers.setField(game, "conn", new MuteConnection() {
                    // The host ended the session and dropped the stream, then the reply was lost.
                    @Override public void closeGame() throws java.io.IOException {
                        failed.countDown();
                        throw new java.net.SocketException("Connection reset");
                    }
                    @Override public void disconnectRemoteSession() throws java.io.IOException {
                        failed.countDown();
                        throw new java.net.SocketException("Connection reset");
                    }
                    // The game is still exiting, so the host does not look idle yet.
                    @Override public boolean hasEndedSession(boolean recoveryFollows) { return false; }
                });
                RecoveryBridge.connectivityTests = 0;
                try {
                    ReflectionHelpers.callInstanceMethod(game.menuActions, request);
                    assertTrue(failed.await(HANG_GUARD_MS, java.util.concurrent.TimeUnit.MILLISECONDS));
                    awaitHostAction(game);
                    // The lost transport reports only after its timeout, well after the failure.
                    org.robolectric.shadows.ShadowLooper.idleMainLooper(9, java.util.concurrent.TimeUnit.SECONDS);
                    game.connectionTerminated(-1);
                    assertTrue(request + " ended in an error or a reconnect instead of closing", game.isFinishing());
                    assertNull(request, ReflectionHelpers.getField(game, "pendingRecovery"));
                    assertNull(request, ReflectionHelpers.getField(game, "streamMenu"));
                    assertEquals(0, RecoveryBridge.connectivityTests);
                    assertNull(org.robolectric.Shadows.shadowOf(game).getNextStartedActivity());
                } finally {
                    cleanupRecovery(game);
                }
            }
        }
    }

    @Test public void aReasonlessDisconnectIsNotAttributedToThePc() {
        assertFalse(Game.terminationDescription(-1).contains("reported by the PC"));
        assertTrue(Game.terminationDescription(-1).startsWith("-1 ("));
        assertTrue(Game.terminationDescription(0x80030042).contains("reported by the PC"));
        assertTrue(Game.terminationDescription(MoonBridge.CLIENT_ERROR_VULKAN_RENDERER).contains("Vulkan"));
        assertEquals("-111 (the PC switched to another Windows session)",
                Game.terminationDescription(MoonBridge.CLIENT_ERROR_SESSION_SWITCH));
    }

    @Test
    @Config(shadows = RecoveryBridge.class, instrumentedPackages = "com.limelight.nvstream.jni")
    public void aSessionThePcEndsAfterLeavingIsNeverResumed() throws Exception {
        Game game = establishedGame();
        try {
            game.onPause();
            game.onStop();
            assertNotNull(ReflectionHelpers.getField(game, "stoppedStreamResumeIntent"));
            // The termination callback was already on its way when the stream stopped.
            game.connectionTerminated(MoonBridge.ML_ERROR_GRACEFUL_TERMINATION);
            assertTrue(game.isFinishing());
            game.onResume();
            assertNull(ReflectionHelpers.getField(game, "pendingRecovery"));
            org.robolectric.shadows.ShadowLooper.idleMainLooper(15, java.util.concurrent.TimeUnit.SECONDS);
            assertNull(org.robolectric.Shadows.shadowOf(game).getNextStartedActivity());
        } finally {
            cleanupRecovery(game);
        }
    }

    @Test
    @Config(shadows = RecoveryBridge.class, instrumentedPackages = "com.limelight.nvstream.jni")
    public void explicitHostFailuresNeverBecomeGracefulExitsEvenWhenTheHostIsIdle() {
        for (int error : new int[] {MoonBridge.ML_ERROR_PROTECTED_CONTENT, MoonBridge.ML_ERROR_FRAME_CONVERSION}) {
            Game game = establishedGame();
            ReflectionHelpers.setField(game, "conn", new MuteConnection() {
                @Override public boolean hasEndedSession(boolean recoveryFollows) { throw new AssertionError("Explicit failure probed the host"); }
            });
            try {
                game.connectionTerminated(error);
                assertFalse(game.isFinishing());
                assertNotNull(ReflectionHelpers.getField(game, "streamMenu"));
                assertNull(ReflectionHelpers.getField(game, "pendingRecovery"));
            } finally {
                cleanupRecovery(game);
            }
        }
    }

    @Test
    @Config(shadows = RecoveryBridge.class, instrumentedPackages = "com.limelight.nvstream.jni")
    public void aReasonOnlyTheHostKnowsIsNotProbedAndStillReturnsToTheList() {
        Game game = establishedGame();
        ReflectionHelpers.setField(game, "conn", new MuteConnection() {
            @Override public boolean hasEndedSession(boolean recoveryFollows) { throw new AssertionError("Explicit failure probed the host"); }
        });
        try {
            game.connectionTerminated(503);
            assertTrue(game.isFinishing());
            assertNull(ReflectionHelpers.getField(game, "streamMenu"));
            assertNull(ReflectionHelpers.getField(game, "pendingRecovery"));
            assertEquals(game.getString(R.string.stream_ended_by_pc_error, "503"),
                    org.robolectric.shadows.ShadowToast.getTextOfLatestToast());
        } finally {
            cleanupRecovery(game);
        }
    }

    @Test
    @Config(shadows = RecoveryBridge.class, instrumentedPackages = "com.limelight.nvstream.jni")
    public void aHostShutdownOrLostConnectionReturnsToTheListWithAMessageInsteadOfADialog() {
        // -1 is an ENet disconnect, 110 and 10054 the socket's own errors, 503 a reason from the PC.
        for (int error : new int[] {-1, 110, 10054, 503}) {
            Game game = establishedGame();
            PreferenceConfiguration prefs = ReflectionHelpers.getField(game, "prefConfig");
            prefs.autoReconnect = false;
            ReflectionHelpers.setField(game, "conn", new MuteConnection() {
                @Override public boolean hasEndedSession(boolean recoveryFollows) { return false; }
            });
            try {
                game.connectionTerminated(error);
                assertTrue("code " + error, game.isFinishing());
                assertNull(ReflectionHelpers.getField(game, "streamMenu"));
                assertNull(ReflectionHelpers.getField(game, "pendingRecovery"));
                String cause = error == 503 ? game.getString(R.string.stream_ended_by_pc_error, "503")
                        : game.getString(R.string.lost_connection);
                assertEquals("code " + error, cause,
                        org.robolectric.shadows.ShadowToast.getTextOfLatestToast());
            } finally {
                cleanupRecovery(game);
            }
        }
    }

    @Test
    @Config(shadows = RecoveryBridge.class, instrumentedPackages = "com.limelight.nvstream.jni")
    public void anErrorThePcEndedTheStreamWithKeepsTheDialog() {
        Game game = establishedGame();
        PreferenceConfiguration prefs = ReflectionHelpers.getField(game, "prefConfig");
        prefs.autoReconnect = false;
        ReflectionHelpers.setField(game, "conn", new MuteConnection() {
            @Override public boolean hasEndedSession(boolean recoveryFollows) { return false; }
        });
        try {
            game.connectionTerminated(0x80030020);
            assertFalse(game.isFinishing());
            assertNotNull(ReflectionHelpers.getField(game, "streamMenu"));
            assertNull(ReflectionHelpers.getField(game, "pendingRecovery"));
        } finally {
            cleanupRecovery(game);
        }
    }

    /** A blocked network test is a hint of its own. It used to replace the reason the stream ended. */
    @Test
    @Config(shadows = BlockedPortsBridge.class, instrumentedPackages = "com.limelight.nvstream.jni")
    public void aBlockedNetworkTestKeepsTheReasonTheStreamEnded() {
        Game game = establishedGame();
        PreferenceConfiguration prefs = ReflectionHelpers.getField(game, "prefConfig");
        prefs.autoReconnect = false;
        ReflectionHelpers.setField(game, "conn", new MuteConnection() {
            @Override public boolean hasEndedSession(boolean recoveryFollows) { return false; }
        });
        try {
            game.connectionTerminated(-1);
            assertFalse(game.isFinishing());
            String cause = game.streamRecovery.lastFailureCause;
            assertTrue(cause, cause.startsWith(game.getString(R.string.lost_connection)));
            assertTrue(cause, cause.contains(game.getString(R.string.nettest_text_blocked)));
        } finally {
            cleanupRecovery(game);
        }
    }

    @Test
    @Config(shadows = RecoveryBridge.class, instrumentedPackages = "com.limelight.nvstream.jni")
    public void usedUpAutomaticReconnectingKeepsTheDialogWithItsReconnectButton() {
        Game game = establishedGame();
        PreferenceConfiguration prefs = ReflectionHelpers.getField(game, "prefConfig");
        prefs.autoReconnect = true;
        ReflectionHelpers.setField(game, "conn", new MuteConnection() {
            @Override public boolean hasEndedSession(boolean recoveryFollows) { return false; }
        });
        long now = SystemClock.elapsedRealtime();
        setBudget(game, NightjarPolicyJni.RECOVERY_MAX_ATTEMPTS, now);
        ReflectionHelpers.setField(game.streamRecovery, "connectedAt", now);
        try {
            game.connectionTerminated(-1);
            assertFalse(game.isFinishing());
            assertNull(ReflectionHelpers.getField(game, "pendingRecovery"));
            android.app.Dialog dialog = ReflectionHelpers.getField(game, "streamMenu");
            assertNotNull(dialog);
            assertTrue(dialog.isShowing());
            assertEquals(game.getString(R.string.stream_reconnect),
                    dialog.<android.widget.Button>findViewById(R.id.conn_retry).getText().toString());
            dialog.findViewById(R.id.conn_error_details).performClick();
            String message = dialog.<android.widget.TextView>findViewById(R.id.conn_error_detail_text).getText().toString();
            assertTrue(message, message.contains(game.getString(R.string.stream_recovery_stopped)));
            dialog.onBackPressed();
            assertTrue(game.isFinishing());
            assertNull(org.robolectric.Shadows.shadowOf(game).getNextStartedActivity());
        } finally {
            cleanupRecovery(game);
        }
    }

    @Test
    @Config(shadows = RecoveryBridge.class, instrumentedPackages = "com.limelight.nvstream.jni")
    public void aGraceTimeThatMayHaveRunOutKeepsTheDialogForItsAdvice() {
        Game game = establishedGame();
        PreferenceConfiguration prefs = ReflectionHelpers.getField(game, "prefConfig");
        prefs.autoReconnect = false;
        prefs.networkGraceSeconds = 30;
        ReflectionHelpers.setField(game, "conn", new MuteConnection() {
            @Override public boolean hasEndedSession(boolean recoveryFollows) { return false; }
        });
        try {
            game.connectionTerminated(-1);
            assertFalse(game.isFinishing());
            assertNotNull(ReflectionHelpers.getField(game, "streamMenu"));
            game.streamMenu.findViewById(R.id.conn_error_details).performClick();
            String reason = game.streamMenu.<android.widget.TextView>findViewById(R.id.conn_error_detail_text).getText().toString();
            assertTrue(reason, reason.contains(game.getString(R.string.network_grace_gave_up, 30)));
        } finally {
            cleanupRecovery(game);
        }
    }

    @Test
    @Config(shadows = RecoveryBridge.class, instrumentedPackages = "com.limelight.nvstream.jni")
    public void mediaFailuresKeepTheirRecoveryBehaviorWithoutBeingReclassifiedAsHostExits() throws Exception {
        for (int error : new int[] {MoonBridge.ML_ERROR_NO_VIDEO_TRAFFIC, MoonBridge.ML_ERROR_NO_VIDEO_FRAME,
                MoonBridge.ML_ERROR_UNEXPECTED_EARLY_TERMINATION}) {
            Game game = establishedGame();
            ReflectionHelpers.setField(game, "conn", new MuteConnection() {
                @Override public boolean hasEndedSession(boolean recoveryFollows) { throw new AssertionError("Media failure probed the host"); }
            });
            try {
                game.connectionTerminated(error);
                assertFalse(game.isFinishing());
                assertNull(ReflectionHelpers.getField(game, "streamMenu"));
                assertNotNull(ReflectionHelpers.getField(game, "pendingRecovery"));
                assertEquals(game.getString(R.string.conn_stage_finding),
                        game.spinner.dialog().<android.widget.TextView>findViewById(R.id.conn_word).getText().toString());
                assertTrue(awaitRecoveryLaunch(game, 1).getBooleanExtra("RecoveryMediaFailure", false));
            } finally {
                cleanupRecovery(game);
            }
        }
    }

    @Test
    @Config(shadows = RecoveryBridge.class, instrumentedPackages = "com.limelight.nvstream.jni")
    public void mediaFailureProvenanceSurvivesStartupRetriesUntilAManualReconnect() throws Exception {
        Game game = recoveryGame();
        game.setIntent(new Intent().putExtra("RecoveryAttempts", 1).putExtra("RecoveryMediaFailure", true));
        ReflectionHelpers.setField(game, "connected", false);
        ReflectionHelpers.setField(game, "connecting", true);
        try {
            game.stageFailed("Game", MoonBridge.ML_PORT_FLAG_TCP_47984 | MoonBridge.ML_PORT_FLAG_TCP_47989, 0);
            assertTrue(awaitRecoveryLaunch(game, 1).getBooleanExtra("RecoveryMediaFailure", false));
            Intent manual = ReflectionHelpers.callInstanceMethod(game.streamRecovery, "createReconnectIntent");
            assertFalse(manual.hasExtra("RecoveryMediaFailure"));
        } finally {
            cleanupRecovery(game);
        }
    }

    @Test
    @Config(shadows = RecoveryBridge.class, instrumentedPackages = "com.limelight.nvstream.jni")
    public void anEndedSessionDuringRecoveryStartupFinishesWithoutAnotherAttempt() {
        Game game = recoveryGame();
        game.setIntent(new Intent().putExtra("RecoveryAttempts", 1));
        ReflectionHelpers.setField(game, "connected", false);
        ReflectionHelpers.setField(game, "connecting", true);
        try {
            game.connectionTerminated(MoonBridge.ML_ERROR_GRACEFUL_TERMINATION);
            assertTrue(game.isFinishing());
            assertNull(ReflectionHelpers.getField(game, "pendingRecovery"));
            assertNull(ReflectionHelpers.getField(game, "streamMenu"));
        } finally {
            cleanupRecovery(game);
        }
    }
}

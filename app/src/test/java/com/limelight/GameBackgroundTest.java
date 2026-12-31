/** Exercises the two app-switch orders, privacy while away, notification actions, and bounded teardown. */
package com.limelight;

import android.app.Application;
import android.app.KeyguardManager;
import android.app.Notification;
import android.content.Intent;
import android.graphics.SurfaceTexture;
import android.view.Surface;

import com.limelight.binding.input.capture.InputCaptureProvider;
import com.limelight.binding.video.MediaCodecDecoderRenderer;
import com.limelight.preferences.LinkGate;
import com.limelight.utils.ServerHelper;

import java.util.concurrent.TimeUnit;

import org.junit.After;
import org.junit.Before;
import org.junit.Test;
import org.junit.runner.RunWith;
import org.robolectric.Robolectric;
import org.robolectric.RobolectricTestRunner;
import org.robolectric.annotation.Config;
import org.robolectric.shadows.ShadowLooper;
import org.robolectric.util.ReflectionHelpers;

import static com.limelight.GameRecoveryTestSupport.*;
import static org.junit.Assert.*;
import static org.robolectric.Shadows.shadowOf;

@RunWith(RobolectricTestRunner.class)
@Config(sdk = 34, application = Application.class, shadows = PcViewLifecycleTest.NoNativeMoonBridge.class,
        instrumentedPackages = "com.limelight.nvstream.jni")
public class GameBackgroundTest {
    private Game game;
    private boolean announced;
    private boolean parked;
    private boolean prepared;
    private boolean acceptHide = true;
    private boolean acceptReturn = true;

    @Before public void stream() {
        game = establishedGame();
        game.setIntent(new Intent().putExtra(Game.EXTRA_PC_UUID, "pc").putExtra(Game.EXTRA_APP_ID, 73));
        game.conn = new MuteConnection() {
            @Override public boolean canSendInput() { return true; }
            @Override public void announceDisconnect() { announced = true; }
        };
        game.inputCaptureProvider = new InputCaptureProvider() {};
        game.touchInput.setInputGrabState(true);
        showVideo(game);
        game.surfaceCreated = true;
        game.onStart();
    }

    @After public void close() {
        game.background.stopping();
        LinkGate.release(game, game);
        if (game.videoSurface != null) game.videoSurface.release();
        cleanupRecovery(game);
    }

    private void away() {
        game.onPause();
        game.onStop();
        assertTrue(game.background.held());
        assertTrue(game.connected);
        assertNull(game.connectionStopThread);
        assertTrue(LinkGate.held());
    }

    private void back() {
        game.onStart();
        game.onResume();
    }

    @Test public void packetWriteCompletingAfterHomeWaitsForOneResumeOnlyHandoff() throws Exception {
        game.getIntent().setClass(game, Game.class);
        java.util.concurrent.CountDownLatch write = new java.util.concurrent.CountDownLatch(1);
        Thread worker = new Thread(() -> {
            try {
                write.await();
            } catch (InterruptedException stopped) {
                Thread.currentThread().interrupt();
                return;
            }
            game.runOnUiThread(() -> game.background.packetFinished(9, 1, g -> g == 9));
        });
        worker.start();
        try {
            away();
        } finally {
            write.countDown();
        }
        worker.join(2000);
        ShadowLooper.idleMainLooper();
        assertTrue(game.connected);
        assertFalse(game.recoveryHandoffInProgress);
        assertNull(game.connectionStopThread);
        back();
        assertResumesOnly(awaitStartedActivity(game));
        assertNull(shadowOf(game).getNextStartedActivity());
    }

    private void fullChromaFails() {
        game.streamRecovery.onPackedChromaFailure("the GPU path failed");
        ShadowLooper.idleMainLooper();
        assertTrue("the stream stays", game.connected);
        assertFalse(game.isFinishing());
        assertNull(game.pendingRecovery);
    }

    @Test public void fullChromaThatStopsInAnotherAppFallsBackOnTheWayBackEvenWithReconnectOff() throws Exception {
        game.prefConfig.autoReconnect = false;
        away();
        fullChromaFails();
        back();
        assertTrue(awaitRecoveryLaunch(game, 1).getBooleanExtra(Game.EXTRA_PACKED_OFF, false));
    }

    @Test public void fullChromaThatStopsUnderAnotherWindowFallsBackOnceItIsGone() throws Exception {
        game.prefConfig.autoReconnect = false;
        game.onPause();
        fullChromaFails();
        game.onResume();
        assertTrue(awaitRecoveryLaunch(game, 1).getBooleanExtra(Game.EXTRA_PACKED_OFF, false));
    }

    // Whichever came first, one new stream leaves full chroma out and takes the new packet size, which the engine holds.
    @Test public void fullChromaAndANewPacketSizeTogetherReconnectOnceWithoutFullChroma() throws Exception {
        for (boolean packetFirst : new boolean[] {true, false}) {
            java.util.List<Long> accepted = new java.util.ArrayList<>();
            Runnable packet = () -> game.background.packetFinished(9, 1, g -> accepted.add(g));
            away();
            if (packetFirst) packet.run();
            fullChromaFails();
            if (!packetFirst) packet.run();
            back();
            Intent next = awaitRecoveryLaunch(game, 1);
            assertTrue("packet first: " + packetFirst, next.getBooleanExtra(Game.EXTRA_PACKED_OFF, false));
            assertEquals(java.util.List.of(9L), accepted);
            ShadowLooper.idleMainLooper(1, TimeUnit.MINUTES);
            settleHandoff(game);
            assertNull(shadowOf(game).getNextStartedActivity());
            if (packetFirst) {
                close();
                stream();
            }
        }
    }

    @Test public void aStreamThatEndsAwayAfterFullChromaStoppedResumesWithoutIt() {
        away();
        fullChromaFails();
        ShadowLooper.idleMainLooper(GameBackground.GRACE_MS, TimeUnit.MILLISECONDS);
        assertFalse(game.connected);
        assertTrue(game.stoppedStreamResumeIntent.getBooleanExtra(Game.EXTRA_PACKED_OFF, false));
    }

    @Test public void theDecoderKnowsWhenItsPictureIsHidden() {
        java.util.List<Boolean> inView = new java.util.ArrayList<>();
        game.decoderRenderer = new MediaCodecDecoderRenderer(game, game.prefConfig, null, 0, false, false, "", null) {
            @Override public boolean hasShownVideo() { return true; }
            @Override public void setInView(boolean seen) { inView.add(seen); }
        };
        away();
        assertEquals(java.util.List.of(false), inView);
        back();
        assertEquals(java.util.List.of(false, true), inView);
    }

    @Test public void rollbackReissuedAfterHomeAndRoamStartsOneResumeOnlyStream() throws Exception {
        game.getIntent().setClass(game, Game.class);
        long[] generation = {9};
        away();
        game.background.packetFinished(9, 1, g -> g == generation[0]);
        generation[0]++;
        back();
        assertTrue(game.connected);
        assertFalse(game.recoveryHandoffInProgress);
        game.background.packetFinished(10, 1, g -> g == generation[0]);
        assertResumesOnly(awaitStartedActivity(game));
        assertNull(shadowOf(game).getNextStartedActivity());
    }

    @Test public void pendingPacketChangeCannotReconnectAReplacementOrStoppedSession() {
        long[] generation = {9};
        away();
        game.background.packetFinished(9, 1, g -> g == generation[0]);
        generation[0]++;
        back();
        assertTrue(game.connected);
        away();
        game.background.packetFinished(10, 1, g -> g == generation[0]);
        game.background.stopping();
        back();
        assertTrue(game.connected);
        assertFalse(game.recoveryHandoffInProgress);
    }

    @Test public void aClientHeldBitrateDropsWhileHiddenAndReturnsBeforeTheAnswer() {
        java.util.List<Integer> sent = new java.util.ArrayList<>();
        game.rateChanges = new StreamRateChanges((serial, kbps, fps) -> sent.add(kbps));
        game.bitrateKept = game.adaptation.clientTookBitrate = true;
        game.currentBitrate = 19000;
        away();
        ShadowLooper.idleMainLooper(1100, TimeUnit.MILLISECONDS);
        assertEquals(java.util.Collections.singletonList(2000), sent);
        back();
        assertEquals(java.util.Arrays.asList(2000, 19000), sent);
        assertEquals(19000, game.currentBitrate);
    }

    @Test public void switchingAppsDoesNotTakeControlFromThePc() {
        game.rateChanges = new StreamRateChanges((serial, kbps, fps) -> {
            fail("a bitrate write would turn off host congestion control");
            return false;
        });
        game.currentBitrate = 19000;
        away();
        ShadowLooper.idleMainLooper(1100, TimeUnit.MILLISECONDS);
        back();
    }

    @Test public void aShortSwitchSilencesEverythingAndReturnsToTheSameStreamEvenWithRecoveryOff() {
        game.prefConfig.autoReconnect = false;
        game.prefConfig.muteOnFocusLoss = false;
        Object connection = game.conn;
        Intent launch = game.getIntent();
        away();
        assertTrue(game.conn.isMicrophoneMuted());
        game.conn.setMicrophoneMuted(false);
        assertTrue("a controller cannot open the mic in another app", game.conn.isMicrophoneMuted());
        assertFalse(game.lifecycle.microphoneMutedForReconnect());
        assertTrue(GameLifecycle.engineMuted);
        assertFalse(game.inputCaptureProvider.isCapturingEnabled());
        game.touchInput.setInputGrabState(true);
        assertFalse(game.grabbedInput);
        ShadowLooper.idleMainLooper(GameBackground.GRACE_MS - 1, TimeUnit.MILLISECONDS);
        game.onNewIntent(new Intent().setAction(Game.ACTION_RETURN_TO_STREAM));
        back();
        assertSame(launch, game.getIntent());
        assertSame(connection, game.conn);
        assertFalse(game.conn.isMicrophoneMuted());
        assertTrue(game.grabbedInput);
        assertFalse(GameLifecycle.engineMuted);
        assertFalse(game.background.held());
        ShadowLooper.idleMainLooper(10, TimeUnit.SECONDS);
        assertTrue(game.connected);
        assertNull(game.stoppedStreamResumeIntent);
        assertNull(shadowOf(game).getNextStartedActivity());
    }

    private void dismissMenuWithoutFocus(Runnable action) {
        android.app.Dialog dialog = new android.app.Dialog(game);
        game.menuActions.showStreamDialog(dialog);
        game.streamMenuAction = action;
        assertFalse(game.hasWindowFocus());
        dialog.dismiss();
        ShadowLooper.idleMainLooper();
        assertNull(game.streamMenu);
        assertFalse(game.grabbedInput);
    }

    @Test public void homeWhileTheMenuClosesPreservesCaptureAndCancelsTheQueuedAction() {
        dismissMenuWithoutFocus(() -> fail("the old menu action must not run after Home"));
        away();
        assertFalse(game.inputCaptureProvider.isCapturingEnabled());
        back();
        assertTrue(game.grabbedInput);
        assertTrue(game.inputCaptureProvider.isCapturingEnabled());
        game.windowFocusActions.runPending(true, android.os.SystemClock.uptimeMillis());
        game.touchInput.setInputGrabState(false);
        away();
        back();
        assertFalse("a later release stays released", game.grabbedInput);
    }

    @Test public void closingAMenuWithCaptureOffDoesNotGrabTheStreamAfterHome() {
        game.touchInput.setInputGrabState(false);
        dismissMenuWithoutFocus(null);
        away();
        back();
        assertFalse(game.grabbedInput);
        assertFalse(game.inputCaptureProvider.isCapturingEnabled());
    }

    @Test public void regainingFocusConsumesTheMenuCaptureRequestBeforeALaterSwitch() {
        dismissMenuWithoutFocus(null);
        game.windowFocusActions.runPending(true, android.os.SystemClock.uptimeMillis());
        assertTrue(game.grabbedInput);
        game.touchInput.setInputGrabState(false);
        away();
        back();
        assertFalse(game.grabbedInput);
    }

    @Test @Config(sdk = 29) public void gamepadSoundAndEffectsWaitForThePictureToReturn() {
        canRetarget();
        java.util.List<Boolean> holds = new java.util.ArrayList<>();
        game.controllerHandler = new com.limelight.binding.input.ControllerHandler(game, game.conn, null, game.prefConfig) {
            @Override public void holdGameOutput(boolean held) { holds.add(held); }
        };
        try {
            away();
            loseSurface();
            back();
            assertEquals(java.util.List.of(true), holds);
            game.streamConnection.configureVideoSurface(new Surface(new SurfaceTexture(2)));
            assertEquals(java.util.List.of(true, false), holds);
        } finally {
            game.controllerHandler.destroy();
            game.controllerHandler = null;
        }
    }

    @Test public void theDeadlineEndsTheConnectionAndOnlyRemembersTheCapturedGameForRecovery() {
        away();
        ShadowLooper.idleMainLooper(GameBackground.GRACE_MS, TimeUnit.MILLISECONDS);
        assertFalse(game.connected);
        assertFalse(game.background.held());
        assertFalse(LinkGate.held());
        assertFalse(announced);
        assertEquals(73, game.stoppedStreamResumeIntent.getIntExtra(Game.EXTRA_APP_ID, 0));
        assertEquals("captured-game", game.stoppedStreamResumeIntent.getStringExtra(Game.EXTRA_APP_UUID));
        assertTrue(game.stoppedStreamResumeIntent.hasExtra("rubylight.tripBudget"));
        assertNull(shadowOf(game).getNextStartedActivity());
    }

    @Test public void screenOffEndsTheGraceAndDoesNotReopenTheMicrophone() {
        away();
        game.lifecycle.onScreenOff();
        assertFalse(game.connected);
        assertTrue(game.conn.isMicrophoneMuted());
        assertFalse(game.background.held());
        assertFalse(LinkGate.held());
    }

    @Test public void thePlayersOwnMuteAndACallSurviveAnAppSwitch() {
        game.conn.setMicrophoneMuted(true);
        away();
        back();
        assertTrue(game.conn.isMicrophoneMuted());
        game.conn.setMicrophoneMuted(false);
        away();
        call(true);
        back();
        assertTrue(game.conn.isMicrophoneMuted());
        call(false);
        assertFalse(game.conn.isMicrophoneMuted());
        call(true);
        away();
        call(false);
        assertTrue(game.conn.isMicrophoneMuted());
        back();
        assertFalse(game.conn.isMicrophoneMuted());
    }

    private void call(boolean active) {
        ReflectionHelpers.callInstanceMethod(game.lifecycle, "pauseForCall",
                ReflectionHelpers.ClassParameter.from(boolean.class, active));
    }

    @Test public void aReturnAfterProcessDeathCannotStartOrRecoverAStream() {
        Intent back = shadowOf(ServerHelper.returnToStream(game)).getSavedIntent();
        try (var cold = Robolectric.buildActivity(Game.class, back).create()) {
            assertTrue(cold.get().isFinishing());
            assertNull(cold.get().conn);
            assertNull(cold.get().stoppedStreamResumeIntent);
            assertNull(shadowOf(cold.get()).getNextStartedActivity());
        }
    }

    @Test public void leaveIsExplicitAndAStaleNotificationCannotEndAnotherTrip() {
        GameBackgroundService service = Robolectric.buildService(GameBackgroundService.class).create().get();
        away();
        Intent start = shadowOf(game).getNextStartedService();
        assertNotNull(start);
        service.onStartCommand(start, 0, 1);
        Notification notification = shadowOf(service).getLastForegroundNotification();
        assertNotNull(notification);
        Intent back = shadowOf(notification.contentIntent).getSavedIntent();
        assertEquals(Game.ACTION_RETURN_TO_STREAM, back.getAction());
        assertEquals(Game.class.getName(), back.getComponent().getClassName());
        assertTrue(notification.contentIntent.isImmutable());
        assertNull(back.getExtras());
        assertEquals(1, notification.actions.length);
        Intent leave = shadowOf(notification.actions[0].actionIntent).getSavedIntent();
        back();
        ShadowLooper.idleMainLooper(1, TimeUnit.SECONDS);
        away();
        service.onStartCommand(leave, 0, 2);
        assertTrue(game.connected);
        assertFalse(announced);
        service.onStartCommand(shadowOf(game).getNextStartedService(), 0, 3);
        notification = shadowOf(service).getLastForegroundNotification();
        service.onStartCommand(shadowOf(notification.actions[0].actionIntent).getSavedIntent(), 0, 4);
        assertTrue(announced);
        assertTrue(game.isFinishing());
        assertFalse(game.connected);
        assertFalse(LinkGate.held());
        assertNull(game.stoppedStreamResumeIntent);
        service.onDestroy();
    }

    /** A presentation on another screen stays there at Home while the stream waits to resume. */
    @Test public void theModePinnedForHdrGoesWithTheStreamAtHome() {
        android.view.WindowManager.LayoutParams window = game.getWindow().getAttributes();
        window.preferredDisplayModeId = 2;
        ReflectionHelpers.setField(game.videoOutput.refresh, "hdrPin", com.limelight.binding.video.RefreshSwitchMonitorTest.mode(2, 60f));
        shadowOf(game.getSystemService(KeyguardManager.class)).setKeyguardLocked(true);
        game.onPause();
        game.onStop();
        assertFalse(game.isFinishing());
        assertEquals(0, game.getWindow().getAttributes().preferredDisplayModeId);
    }

    @Test public void lockedDevicesKeepTheirOrdinaryStopPath() {
        shadowOf(game.getSystemService(KeyguardManager.class)).setKeyguardLocked(true);
        game.onPause();
        game.onStop();
        assertFalse(game.background.held());
        assertFalse(game.connected);
        assertFalse(LinkGate.held());
    }

    @Test public void picturePickingRequiresAnEligibleStreamBeforeSwitchingApps() {
        assertTrue(game.canPickPadPicture());
        game.prefConfig.dualScreen = true;
        assertFalse(game.canPickPadPicture());
        assertTrue(game.connected);
        assertNull(game.connectionStopThread);
    }

    @Test @Config(sdk = 33)
    public void aRendererThatCannotParkRefusesPicturesAndStopsOnHome() throws Exception {
        ReflectionHelpers.setField(game.decoderRenderer, "videoDecoder", android.media.MediaCodec.createDecoderByType("video/avc"));
        assertTrue(game.canPickPadPicture());
        ReflectionHelpers.setField(game.decoderRenderer, "vulkanRenderer",
                ReflectionHelpers.callConstructor(com.limelight.binding.video.VulkanRendererBridge.class,
                        ReflectionHelpers.ClassParameter.from(long.class, 0L)));
        assertFalse(game.canPickPadPicture());
        assertFalse(game.background.canHoldForAppSwitch());
        game.onPause();
        game.onStop();
        assertFalse(game.background.held());
        assertFalse(game.connected);
        assertFalse(LinkGate.held());
    }

    @Test public void aSecondScreenMustNotLeaveAnotherConnectionBehind() {
        game.prefConfig.dualScreen = true;
        game.onPause();
        game.onStop();
        assertFalse(game.background.held());
        assertFalse(game.connected);
    }

    private void canRetarget() {
        game.decoderRenderer = new MediaCodecDecoderRenderer(game, game.prefConfig, null, 0, false, false, "", null) {
            @Override public boolean hasShownVideo() { return true; }
            @Override public void prepareForStop() { prepared = true; }
            @Override public boolean canHideOutput() { return true; }
            @Override public boolean hideOutput() { parked = acceptHide; return parked; }
            @Override public boolean showOutput(Surface target) { parked = false; return acceptReturn; }
        };
    }

    private void loseSurface() {
        Surface previous = game.videoSurface;
        game.streamConnection.destroyVideoSurface();
        previous.release();
    }

    @Test @Config(sdk = 29) public void losingTheSurfaceBeforeStopKeepsTheDecoderUntilTheNewSurfaceArrives() {
        canRetarget();
        game.onPause();
        loseSurface();
        assertTrue(parked);
        game.onStop();
        back();
        assertTrue(game.background.held());
        assertTrue(game.conn.isMicrophoneMuted());
        game.streamConnection.configureVideoSurface(new Surface(new SurfaceTexture(2)));
        assertFalse(parked);
        assertFalse(prepared);
        assertFalse(game.background.held());
        assertFalse(game.conn.isMicrophoneMuted());
        assertTrue(game.connected);
        assertNull(game.connectionStopThread);
    }

    @Test @Config(sdk = 29) public void aSurfaceReplacedWhileStoppedCannotUnmuteUntilResume() {
        canRetarget();
        away();
        loseSurface();
        assertTrue(parked);
        game.streamConnection.configureVideoSurface(new Surface(new SurfaceTexture(2)));
        assertFalse(parked);
        assertTrue(game.conn.isMicrophoneMuted());
        back();
        assertFalse(game.background.held());
        assertFalse(game.conn.isMicrophoneMuted());
        assertTrue(game.connected);
    }

    @Test @Config(sdk = 29) public void aDecoderThatCannotReattachFallsBackToTheNormalRecovery() {
        canRetarget();
        away();
        loseSurface();
        acceptReturn = false;
        game.streamConnection.configureVideoSurface(new Surface(new SurfaceTexture(2)));
        assertFalse(game.background.held());
        assertFalse(game.connected);
        assertNotNull(game.stoppedStreamResumeIntent);
        assertTrue(game.conn.isMicrophoneMuted());
    }

    @Test @Config(sdk = 29) public void aDecoderWithoutATemporaryTargetStillStopsAndOffersResume() {
        canRetarget();
        acceptHide = false;
        away();
        loseSurface();
        assertFalse(game.background.held());
        assertFalse(game.connected);
        assertNotNull(game.stoppedStreamResumeIntent);
        assertFalse(LinkGate.held());
    }
}

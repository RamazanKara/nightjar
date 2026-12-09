package com.limelight;

import android.app.Application;
import android.app.KeyguardManager;
import android.content.Context;
import android.content.Intent;
import android.os.PowerManager;

import com.limelight.GameRecoveryTestSupport.MuteConnection;
import com.limelight.GameRecoveryTestSupport.RecoveryBridge;
import com.limelight.nativeapi.HostEndpoint;
import com.limelight.nativeapi.NativeApiClient;
import com.limelight.nativeapi.NativeApiFixtures;
import com.limelight.nvstream.http.ComputerDetails;
import com.limelight.nvstream.http.NvApp;
import com.limelight.preferences.PreferenceConfiguration;

import org.junit.Test;
import org.junit.runner.RunWith;
import org.robolectric.RobolectricTestRunner;
import org.robolectric.Shadows;
import org.robolectric.annotation.Config;
import org.robolectric.shadows.ShadowKeyguardManager;
import org.robolectric.shadows.ShadowLooper;
import org.robolectric.shadows.ShadowPowerManager;
import org.robolectric.shadows.ShadowToast;
import org.robolectric.util.ReflectionHelpers;

import java.util.ArrayList;
import java.util.Collections;
import java.util.List;
import java.util.concurrent.CountDownLatch;
import java.util.concurrent.TimeUnit;
import java.util.concurrent.atomic.AtomicBoolean;

import static com.limelight.GameRecoveryTestSupport.HANG_GUARD_MS;
import static com.limelight.GameRecoveryTestSupport.awaitOnUi;
import static com.limelight.GameRecoveryTestSupport.awaitRecoveryLaunch;
import static com.limelight.GameRecoveryTestSupport.cleanupRecovery;
import static com.limelight.GameRecoveryTestSupport.establishedGame;
import static com.limelight.GameRecoveryTestSupport.join;
import static org.junit.Assert.assertEquals;
import static org.junit.Assert.assertFalse;
import static org.junit.Assert.assertNotNull;
import static org.junit.Assert.assertNull;
import static org.junit.Assert.assertTrue;

/**
 * Unit tests for Nightjar #314 console-style Automatic Quick Suspend on device sleep and
 * unlock-gated resume on wake: pure policy guards, Home vs Power distinction, stop-thread ENet
 * race guard, autoReconnect=false survival, keyguard deferral, quick-wake resume, and anti-cheat
 * quiet refusal.
 */
@RunWith(RobolectricTestRunner.class)
@Config(sdk = 29, application = Application.class,
        shadows = RecoveryBridge.class,
        instrumentedPackages = "com.limelight.nvstream.jni")
public class AutoQuickSuspendTest {
    private static String statusReply(String state, String reason) {
        return NativeApiFixtures.ok("{\"state\":\"" + state + "\",\"reason\":\"" + reason
                + "\",\"message\":null,\"app_title\":\"Hollow Knight\",\"suspended_count\":1,"
                + "\"suspended_since_unix_ms\":null,\"suspended_by\":null}");
    }

    private static final String SUSPENDED = statusReply("suspended", "none");
    private static final String READY = statusReply("ready", "none");
    private static final String REFUSED_ANTI_CHEAT = statusReply("refused", "anti_cheat_detected");

    private static NativeApiClient nativeClient(com.limelight.nativeapi.NativeApiTransport transport) {
        ComputerDetails host = NativeApiFixtures.nativeHost("pc", "PC", true);
        return new NativeApiClient(transport, HostEndpoint.of(host, "unique", NativeApiFixtures.crypto()));
    }

    private static void setInteractive(Game game, boolean interactive) {
        PowerManager pm = (PowerManager) game.getSystemService(Context.POWER_SERVICE);
        ShadowPowerManager shadowPm = Shadows.shadowOf(pm);
        shadowPm.setIsInteractive(interactive);
    }

    private static void setKeyguardLocked(Game game, boolean locked) {
        KeyguardManager km = (KeyguardManager) game.getSystemService(Context.KEYGUARD_SERVICE);
        ShadowKeyguardManager shadowKm = Shadows.shadowOf(km);
        shadowKm.setKeyguardLocked(locked);
    }

    @Test
    public void shouldAutoSuspendRequiresEveryGuardFlag() {
        assertTrue(AutoQuickSuspendPolicy.shouldAutoSuspend(
                true, true, false, true, true, false, false, false));

        // Flip each guard individually and verify it suppresses auto-suspend.
        assertFalse("setting off", AutoQuickSuspendPolicy.shouldAutoSuspend(
                false, true, false, true, true, false, false, false));
        assertFalse("not connected", AutoQuickSuspendPolicy.shouldAutoSuspend(
                true, false, false, true, true, false, false, false));
        assertFalse("finishing", AutoQuickSuspendPolicy.shouldAutoSuspend(
                true, true, true, true, true, false, false, false));
        assertFalse("non-stream role", AutoQuickSuspendPolicy.shouldAutoSuspend(
                true, true, false, false, true, false, false, false));
        assertFalse("host does not offer Quick Suspend", AutoQuickSuspendPolicy.shouldAutoSuspend(
                true, true, false, true, false, false, false, false));
        assertFalse("already paused", AutoQuickSuspendPolicy.shouldAutoSuspend(
                true, true, false, true, true, true, false, false));
        assertFalse("Home / app switch keeps screen interactive", AutoQuickSuspendPolicy.shouldAutoSuspend(
                true, true, false, true, true, false, true, false));
        assertFalse("Picture-in-Picture active", AutoQuickSuspendPolicy.shouldAutoSuspend(
                true, true, false, true, true, false, false, true));
    }

    @Test
    public void policyOverridesAutoReconnectAndDefersWhileKeyguardLocked() {
        assertFalse(AutoQuickSuspendPolicy.keepsStreamAliveAcrossSleep(false, false));
        assertTrue(AutoQuickSuspendPolicy.keepsStreamAliveAcrossSleep(true, false));
        assertTrue(AutoQuickSuspendPolicy.keepsStreamAliveAcrossSleep(false, true));
        assertTrue(AutoQuickSuspendPolicy.keepsStreamAliveAcrossSleep(true, true));

        assertFalse(AutoQuickSuspendPolicy.shouldDeferResumeForKeyguard(false, false));
        assertFalse(AutoQuickSuspendPolicy.shouldDeferResumeForKeyguard(false, true));
        assertFalse(AutoQuickSuspendPolicy.shouldDeferResumeForKeyguard(true, false));
        assertTrue(AutoQuickSuspendPolicy.shouldDeferResumeForKeyguard(true, true));
    }

    @Test
    public void sleepSuspendsOnceWaitsBeforeEnetStopSurvivesAutoReconnectOffAndResumesOnUnlock() throws Exception {
        Game game = establishedGame();
        PreferenceConfiguration prefs = ReflectionHelpers.getField(game, "prefConfig");
        prefs.autoQuickSuspend = true;
        prefs.autoReconnect = false;

        List<String> events = Collections.synchronizedList(new ArrayList<>());
        CountDownLatch suspendStarted = new CountDownLatch(1);
        CountDownLatch allowSuspendFinish = new CountDownLatch(1);
        AtomicBoolean enetStoppedBeforeSuspendFinished = new AtomicBoolean(false);

        NativeApiClient client = nativeClient((host, op, argument) -> {
            events.add("api:" + op);
            if ("quick_suspend.suspend".equals(op)) {
                suspendStarted.countDown();
                try {
                    assertTrue(allowSuspendFinish.await(HANG_GUARD_MS, TimeUnit.MILLISECONDS));
                } catch (InterruptedException e) {
                    Thread.currentThread().interrupt();
                }
                events.add("api:suspend_done");
                return SUSPENDED;
            }
            return READY;
        });

        ReflectionHelpers.setField(game, "conn", new MuteConnection() {
            @Override public boolean offersQuickSuspend() { return true; }
            @Override public NativeApiClient nativeApiClient() { return client; }
            @Override public void stop() {
                if (allowSuspendFinish.getCount() > 0) {
                    enetStoppedBeforeSuspendFinished.set(true);
                }
                events.add("enet:stop");
                super.stop();
            }
        });

        game.lifecycle.registerScreenStateReceiver();
        try {
            // 1. Power button pressed -> ACTION_SCREEN_OFF fires immediately before Doze.
            setInteractive(game, false);
            game.screenStateReceiver.onReceive(game, new Intent(Intent.ACTION_SCREEN_OFF));
            assertTrue("suspend request started on background thread",
                    suspendStarted.await(HANG_GUARD_MS, TimeUnit.MILLISECONDS));
            assertTrue(game.autoSuspendedForSleep);

            // 2. onPause() with !isInteractive() is deduplicated (no second suspend request).
            game.onPause();

            // 3. onStop() returns immediately on the UI thread, keeps the stream alive despite autoReconnect=false,
            //    and the background stop thread waits for suspendGame() before closing ENet.
            game.onStop();
            assertFalse("auto-suspended stream must not finish onStop even with autoReconnect=false",
                    game.isFinishing());
            assertNotNull("resume intent remembered despite autoReconnect=false",
                    game.stoppedStreamResumeIntent);
            Thread stopThread = ReflectionHelpers.getField(game, "connectionStopThread");
            assertNotNull(stopThread);
            Thread.sleep(60);
            assertTrue("background stop thread waits for in-flight suspendGame before closing ENet",
                    stopThread.isAlive());
            assertFalse("ENet must not stop before suspendGame completes",
                    enetStoppedBeforeSuspendFinished.get());

            // Release the suspend HTTP call -> ENet teardown runs right after.
            allowSuspendFinish.countDown();
            join(stopThread);
            assertFalse(enetStoppedBeforeSuspendFinished.get());
            assertEquals(java.util.Arrays.asList("api:quick_suspend.suspend", "api:suspend_done", "enet:stop"), events);

            // 4. Peeking lock-screen notifications (onResume while keyguard locked) must NOT reconnect yet.
            setKeyguardLocked(game, true);
            setInteractive(game, true);
            game.onResume();
            ShadowLooper.idleMainLooper(2, TimeUnit.SECONDS);
            assertNull("must defer reconnect while keyguard is locked", game.pendingRecovery);
            assertNotNull("resume intent preserved until unlock", game.stoppedStreamResumeIntent);
            assertNull("no replacement stream started on lock screen", Shadows.shadowOf(game).getNextStartedActivity());

            // 5. Device unlocked -> ACTION_USER_PRESENT triggers reconnect even with autoReconnect=false.
            setKeyguardLocked(game, false);
            game.screenStateReceiver.onReceive(game, new Intent(Intent.ACTION_USER_PRESENT));
            Intent retry = awaitRecoveryLaunch(game, 1);
            assertNotNull(retry);
            assertTrue("unlock reconnect carries trip-resume marker for host /resume auto-thaw",
                    retry.hasExtra(Game.EXTRA_TRIP_RESUME_STARTED));
            assertFalse(game.autoSuspendedForSleep);
        } finally {
            allowSuspendFinish.countDown();
            game.lifecycle.unregisterScreenStateReceiver();
            if (game.nativeMenuThread != null) game.nativeMenuThread.shutdownNow();
            cleanupRecovery(game);
        }
    }

    @Test
    public void homeButtonAndAppSwitchNeverTriggerAutoSuspend() throws Exception {
        Game game = establishedGame();
        PreferenceConfiguration prefs = ReflectionHelpers.getField(game, "prefConfig");
        prefs.autoQuickSuspend = true;
        prefs.autoReconnect = false;

        NativeApiFixtures.FakeTransport transport = new NativeApiFixtures.FakeTransport();
        transport.reply("pc", "quick_suspend.suspend", SUSPENDED);
        NativeApiClient client = nativeClient(transport);

        ReflectionHelpers.setField(game, "conn", new MuteConnection() {
            @Override public boolean offersQuickSuspend() { return true; }
            @Override public NativeApiClient nativeApiClient() { return client; }
        });

        try {
            // Home / Recents keeps screen interactive.
            setInteractive(game, true);
            game.onPause();
            game.onStop();
            join(ReflectionHelpers.getField(game, "connectionStopThread"));
            ShadowLooper.idleMainLooper();

            assertTrue("Home press must never invoke quick_suspend.suspend", transport.calls.isEmpty());
            assertFalse(game.autoSuspendedForSleep);
            assertTrue("autoReconnect=false finishes normally on Home press", game.isFinishing());
            assertNull(game.stoppedStreamResumeIntent);
        } finally {
            if (game.nativeMenuThread != null) game.nativeMenuThread.shutdownNow();
            cleanupRecovery(game);
        }
    }

    @Test
    public void quickWakeBeforeOnStopDefersOnLockScreenAndResumesDirectlyOnUnlock() throws Exception {
        Game game = establishedGame();
        PreferenceConfiguration prefs = ReflectionHelpers.getField(game, "prefConfig");
        prefs.autoQuickSuspend = true;
        prefs.autoReconnect = false;

        NativeApiFixtures.FakeTransport transport = new NativeApiFixtures.FakeTransport();
        transport.reply("pc", "quick_suspend.suspend", SUSPENDED);
        transport.reply("pc", "quick_suspend.resume", READY);
        NativeApiClient client = nativeClient(transport);

        ReflectionHelpers.setField(game, "conn", new MuteConnection() {
            @Override public boolean offersQuickSuspend() { return true; }
            @Override public NativeApiClient nativeApiClient() { return client; }
        });

        try {
            // Screen turns off and onPause runs, but user wakes right back up before onStop().
            setInteractive(game, false);
            game.screenStateReceiver.onReceive(game, new Intent(Intent.ACTION_SCREEN_OFF));
            game.onPause();
            awaitOnUi(() -> transport.calls.contains("pc|quick_suspend.suspend"));
            assertTrue(game.connected);
            assertTrue(game.autoSuspendedForSleep);

            // Peeking lock screen while still connected must keep the game suspended.
            setInteractive(game, true);
            setKeyguardLocked(game, true);
            game.onResume();
            ShadowLooper.idleMainLooper();
            assertEquals(Collections.singletonList("pc|quick_suspend.suspend"), transport.calls);
            assertTrue(game.autoSuspendedForSleep);

            // Unlocking calls POST /session/resume directly without tearing down the stream.
            setKeyguardLocked(game, false);
            game.screenStateReceiver.onReceive(game, new Intent(Intent.ACTION_USER_PRESENT));
            awaitOnUi(() -> transport.calls.contains("pc|quick_suspend.resume"));
            assertFalse(game.autoSuspendedForSleep);
            assertEquals(java.util.Arrays.asList("pc|quick_suspend.suspend", "pc|quick_suspend.resume"), transport.calls);
            assertNull("quick-wake stays on the live stream without launching a replacement activity",
                    Shadows.shadowOf(game).getNextStartedActivity());
        } finally {
            if (game.nativeMenuThread != null) game.nativeMenuThread.shutdownNow();
            cleanupRecovery(game);
        }
    }

    @Test
    public void antiCheatRefusalDuringSleepIsQuietAndDoesNotOverrideAutoReconnectOff() throws Exception {
        Game game = establishedGame();
        PreferenceConfiguration prefs = ReflectionHelpers.getField(game, "prefConfig");
        prefs.autoQuickSuspend = true;
        prefs.autoReconnect = false;

        NativeApiFixtures.FakeTransport transport = new NativeApiFixtures.FakeTransport();
        transport.reply("pc", "quick_suspend.suspend", REFUSED_ANTI_CHEAT);
        NativeApiClient client = nativeClient(transport);

        ReflectionHelpers.setField(game, "conn", new MuteConnection() {
            @Override public boolean offersQuickSuspend() { return true; }
            @Override public NativeApiClient nativeApiClient() { return client; }
        });

        try {
            ShadowToast.reset();
            setInteractive(game, false);
            game.screenStateReceiver.onReceive(game, new Intent(Intent.ACTION_SCREEN_OFF));
            awaitOnUi(() -> !game.autoSuspendedForSleep && transport.calls.size() == 1);

            // Subsequent onPause() in the same sleep cycle must not retry the refused suspend.
            game.onPause();
            assertEquals(1, transport.calls.size());
            assertNull("refusal while sleeping must not show a toast", ShadowToast.getLatestToast());

            // Since Quick Suspend was refused and autoReconnect is off, onStop() finishes normally.
            game.onStop();
            join(ReflectionHelpers.getField(game, "connectionStopThread"));
            assertTrue(game.isFinishing());
            assertNull(game.stoppedStreamResumeIntent);
        } finally {
            if (game.nativeMenuThread != null) game.nativeMenuThread.shutdownNow();
            cleanupRecovery(game);
        }
    }

    @Test
    public void unsupportedHostAndNonStreamRoleSkipAutoSuspend() throws Exception {
        for (boolean offersQuickSuspend : new boolean[] {false, true}) {
            Game game = establishedGame();
            PreferenceConfiguration prefs = ReflectionHelpers.getField(game, "prefConfig");
            prefs.autoQuickSuspend = true;
            if (offersQuickSuspend) {
                NvApp monitor = new NvApp("Monitor", 2147483505, false);
                assertEquals(NvApp.Role.REMOTE_MONITOR, monitor.getRole());
                ReflectionHelpers.setField(game, "app", monitor);
            }

            NativeApiFixtures.FakeTransport transport = new NativeApiFixtures.FakeTransport();
            transport.reply("pc", "quick_suspend.suspend", SUSPENDED);
            NativeApiClient client = nativeClient(transport);

            ReflectionHelpers.setField(game, "conn", new MuteConnection() {
                @Override public boolean offersQuickSuspend() { return offersQuickSuspend; }
                @Override public NativeApiClient nativeApiClient() { return client; }
            });

            try {
                setInteractive(game, false);
                game.screenStateReceiver.onReceive(game, new Intent(Intent.ACTION_SCREEN_OFF));
                ShadowLooper.idleMainLooper();
                assertTrue(transport.calls.isEmpty());
                assertFalse(game.autoSuspendedForSleep);
            } finally {
                if (game.nativeMenuThread != null) game.nativeMenuThread.shutdownNow();
                cleanupRecovery(game);
            }
        }
    }

    @Test
    public void rapidWakeThenResleepQueuesSecondSuspendBehindInFlightResume() throws Exception {
        Game game = establishedGame();
        PreferenceConfiguration prefs = ReflectionHelpers.getField(game, "prefConfig");
        prefs.autoQuickSuspend = true;
        prefs.autoReconnect = false;

        CountDownLatch resumeStarted = new CountDownLatch(1);
        CountDownLatch allowResumeFinish = new CountDownLatch(1);
        List<String> calls = Collections.synchronizedList(new ArrayList<>());
        NativeApiClient client = nativeClient((host, op, argument) -> {
            calls.add(op);
            if ("quick_suspend.resume".equals(op)) {
                resumeStarted.countDown();
                try {
                    allowResumeFinish.await(HANG_GUARD_MS, TimeUnit.MILLISECONDS);
                } catch (InterruptedException e) {
                    Thread.currentThread().interrupt();
                }
                return READY;
            }
            return SUSPENDED;
        });

        ReflectionHelpers.setField(game, "conn", new MuteConnection() {
            @Override public boolean offersQuickSuspend() { return true; }
            @Override public NativeApiClient nativeApiClient() { return client; }
        });

        game.lifecycle.registerScreenStateReceiver();
        try {
            // 1. Sleep once (completes).
            setInteractive(game, false);
            game.screenStateReceiver.onReceive(game, new Intent(Intent.ACTION_SCREEN_OFF));
            awaitOnUi(() -> calls.size() == 1);

            // 2. Unlock -> resumeGame() starts and stays in-flight (inFlight == 1).
            setInteractive(game, true);
            setKeyguardLocked(game, false);
            game.screenStateReceiver.onReceive(game, new Intent(Intent.ACTION_USER_PRESENT));
            assertTrue("resumeGame started", resumeStarted.await(HANG_GUARD_MS, TimeUnit.MILLISECONDS));

            // 3. User presses Power again while resumeGame() is still in-flight -> second suspend must queue FIFO.
            setInteractive(game, false);
            game.screenStateReceiver.onReceive(game, new Intent(Intent.ACTION_SCREEN_OFF));
            assertTrue("second sleep suspend queued despite in-flight resume", game.autoSuspendedForSleep);

            allowResumeFinish.countDown();
            awaitOnUi(() -> calls.size() == 3);
            assertEquals(java.util.Arrays.asList(
                    "quick_suspend.suspend", "quick_suspend.resume", "quick_suspend.suspend"), calls);
        } finally {
            allowResumeFinish.countDown();
            game.lifecycle.unregisterScreenStateReceiver();
            if (game.nativeMenuThread != null) game.nativeMenuThread.shutdownNow();
            cleanupRecovery(game);
        }
    }
}

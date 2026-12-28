package com.limelight.computers;

import static org.junit.Assert.assertEquals;
import static org.junit.Assert.assertFalse;
import static org.junit.Assert.assertNotNull;
import static org.junit.Assert.assertNull;
import static org.junit.Assert.assertTrue;
import static org.junit.Assert.fail;
import static org.robolectric.Shadows.shadowOf;

import android.app.Application;
import android.app.Notification;
import android.app.Service;
import android.content.Intent;
import android.os.Looper;
import android.preference.PreferenceManager;

import com.limelight.R;
import com.limelight.preferences.SettingsCatalogGen;

import org.junit.After;
import org.junit.Before;
import org.junit.Test;
import org.junit.runner.RunWith;
import org.robolectric.Robolectric;
import org.robolectric.RobolectricTestRunner;
import org.robolectric.RuntimeEnvironment;
import org.robolectric.android.controller.ServiceController;
import org.robolectric.annotation.Config;
import org.robolectric.annotation.Implementation;
import org.robolectric.annotation.Implements;
import org.robolectric.shadows.ShadowLooper;
import org.robolectric.shadows.ShadowService;

import java.io.File;
import java.io.FileWriter;
import java.io.IOException;
import java.util.ArrayList;
import java.util.Collections;
import java.util.List;
import java.util.concurrent.CountDownLatch;
import java.util.concurrent.TimeUnit;

/** Android TV wake relay: the switch's availability, restart after boot, and pause while streaming. */
@RunWith(RobolectricTestRunner.class)
@Config(sdk = 28, application = Application.class, qualifiers = "w400dp-h800dp-port")
public class WakeRelayHostTest {
    private final Application app = RuntimeEnvironment.getApplication();
    private final File processes = new File(app.getCacheDir(), "processes");
    private WakeRelayService.Engine originalEngine;

    private static class FakeEngine implements WakeRelayService.Engine {
        final List<String> events = Collections.synchronizedList(new ArrayList<>());
        final List<Boolean> streaming = Collections.synchronizedList(new ArrayList<>());
        volatile boolean onMainThread;
        volatile int opened;
        volatile int stopped;
        volatile boolean paired = true;

        private void offMain() {
            if (Looper.myLooper() == Looper.getMainLooper()) onMainThread = true;
        }

        @Override
        public long open(String filesDir, String deviceName) {
            offMain();
            events.add("open");
            opened++;
            return 42;
        }

        @Override
        public boolean sync(long handle, boolean enabled, boolean streamingNow) {
            offMain();
            assertTrue(enabled);
            events.add("sync");
            streaming.add(streamingNow);
            return paired;
        }

        @Override
        public void stop(long handle) {
            offMain();
            events.add("stop");
            stopped++;
        }

        List<Boolean> streamingNow() {
            synchronized (streaming) {
                return new ArrayList<>(streaming);
            }
        }

        List<String> eventLog() {
            synchronized (events) {
                return new ArrayList<>(events);
            }
        }
    }

    @Before
    public void setUp() {
        PreferenceManager.getDefaultSharedPreferences(app).edit().clear().commit();
        originalEngine = WakeRelayService.engine;
        WakeRelayHost.processes = processes;
        WakeRelayHost.processNameForTest = null;
        WakeRelayHost.serviceWanted = false;
        WakeRelayService.alive = false;
    }

    @After
    public void tearDown() {
        WakeRelayService.engine = originalEngine;
        WakeRelayHost.processes = new File("/proc");
        WakeRelayHost.processNameForTest = null;
        WakeRelayHost.serviceWanted = false;
        WakeRelayService.alive = false;
        PreferenceManager.getDefaultSharedPreferences(app).edit().clear().commit();
    }

    private static void waitUntil(String what, java.util.function.BooleanSupplier done) {
        long deadline = System.currentTimeMillis() + 5_000;
        while (System.currentTimeMillis() < deadline) {
            if (done.getAsBoolean()) return;
            try {
                Thread.sleep(10);
            } catch (InterruptedException e) {
                Thread.currentThread().interrupt();
                fail(what);
            }
        }
        fail("timed out waiting for " + what);
    }

    private static Intent action(String action) {
        return new Intent(RuntimeEnvironment.getApplication(), WakeRelayService.class).setAction(action);
    }

    @Test
    public void aPhoneNeverShowsOrStartsTheRelay() {
        assertFalse(WakeRelayHost.supported(app));
        PreferenceManager.getDefaultSharedPreferences(app).edit()
                .putBoolean(SettingsCatalogGen.WAKE_RELAY_PREF_STRING, true).commit();
        assertFalse("a phone never starts the relay", WakeRelayHost.enabled(app));
        WakeRelayHost.sync(app);
        WakeRelayHost.noteStreaming(app, "phone", true);
        new WakeRelayBootReceiver().onReceive(app, new Intent(Intent.ACTION_BOOT_COMPLETED));
        org.junit.Assert.assertNull(shadowOf(app).getNextStartedService());
    }

    @Test
    @Config(qualifiers = "television")
    public void televisionSupportsTheSwitchOffByDefault() {
        assertTrue(WakeRelayHost.supported(app));
        assertFalse(WakeRelayHost.enabled(app));
        PreferenceManager.getDefaultSharedPreferences(app).edit()
                .putBoolean(SettingsCatalogGen.WAKE_RELAY_PREF_STRING, true).commit();
        assertTrue(WakeRelayHost.enabled(app));
    }

    @Test
    @Config(qualifiers = "television")
    public void relayListenerRunsOnlyInTheMainProcess() {
        assertEquals(app.getPackageName().equals(Application.getProcessName()),
                WakeRelayHost.supportedInThisProcess(app));
        WakeRelayHost.processNameForTest = app.getPackageName() + ":split1";
        assertTrue("the TV build still supports the relay", WakeRelayHost.supported(app));
        assertFalse(WakeRelayHost.isMainProcess(app));
        assertFalse("a stream process never starts the service", WakeRelayHost.supportedInThisProcess(app));
        WakeRelayHost.processNameForTest = app.getPackageName();
        assertTrue(WakeRelayHost.supportedInThisProcess(app));
    }

    @Test
    @Config(qualifiers = "television")
    public void bootStartsWithTheSwitchOnAndDoesNothingWhenOff() {
        new WakeRelayBootReceiver().onReceive(app, new Intent(Intent.ACTION_BOOT_COMPLETED));
        WakeRelayHost.sync(app);
        WakeRelayHost.noteStreaming(app, "tv", true);
        Intent off = shadowOf(app).getNextStartedService();
        assertTrue(off == null);

        PreferenceManager.getDefaultSharedPreferences(app).edit()
                .putBoolean(SettingsCatalogGen.WAKE_RELAY_PREF_STRING, true).commit();
        new WakeRelayBootReceiver().onReceive(app, new Intent(Intent.ACTION_BOOT_COMPLETED));
        Intent start = shadowOf(app).getNextStartedService();
        assertNotNull(start);
        assertEquals(WakeRelayService.class.getName(), start.getComponent().getClassName());
        assertEquals(WakeRelayService.ACTION_START, start.getAction());
    }

    @Test
    @Config(qualifiers = "television")
    public void stopUsesAStopActionSoAPendingStartStillEntersForeground() {
        PreferenceManager.getDefaultSharedPreferences(app).edit()
                .putBoolean(SettingsCatalogGen.WAKE_RELAY_PREF_STRING, true).commit();
        WakeRelayHost.start(app);
        Intent start = shadowOf(app).getNextStartedService();
        assertNotNull(start);
        assertEquals(WakeRelayService.ACTION_START, start.getAction());
        WakeRelayHost.stop(app);
        Intent stop = shadowOf(app).getNextStartedService();
        assertNotNull("stop goes through onStartCommand, not stopService", stop);
        assertEquals(WakeRelayService.class.getName(), stop.getComponent().getClassName());
        assertEquals(WakeRelayService.ACTION_STOP, stop.getAction());
    }

    /** Counts what the service asks for: its notification is gone again once it has stopped. */
    @Implements(Service.class)
    public static class ForegroundCalls extends ShadowService {
        static int started;
        @Implementation
        @Override
        protected void startForeground(int id, Notification notification) throws Exception {
            assertFalse("before the stop", isForegroundStopped());
            started++;
            super.startForeground(id, notification);
        }
    }

    @Test
    @Config(sdk = {26, 28}, qualifiers = "television", shadows = ForegroundCalls.class)
    public void stopActionStillEntersForegroundBeforeStopping() {
        ForegroundCalls.started = 0;
        FakeEngine fake = new FakeEngine();
        WakeRelayService.engine = fake;
        ServiceController<WakeRelayService> controller = Robolectric.buildService(WakeRelayService.class).create();
        WakeRelayService service = controller.get();
        assertEquals(Service.START_NOT_STICKY,
                service.onStartCommand(action(WakeRelayService.ACTION_STOP), 0, 1));
        assertEquals("startForegroundService requires startForeground even when stopping", 1, ForegroundCalls.started);
        assertTrue(shadowOf(service).isForegroundStopped());
        assertTrue(fake.eventLog().isEmpty());
        service.onDestroy();
    }

    @Test
    @Config(sdk = {28, 34}, qualifiers = "television")
    public void servicePausesWhileStreamingResumesAndStopsCleanly() {
        PreferenceManager.getDefaultSharedPreferences(app).edit()
                .putBoolean(SettingsCatalogGen.WAKE_RELAY_PREF_STRING, true).commit();
        FakeEngine fake = new FakeEngine();
        WakeRelayService.engine = fake;
        ServiceController<WakeRelayService> controller = Robolectric.buildService(WakeRelayService.class).create();
        WakeRelayService service = controller.get();

        assertEquals(Service.START_STICKY,
                service.onStartCommand(action(WakeRelayService.ACTION_START), 0, 1));
        if (android.os.Build.VERSION.SDK_INT >= 29) {
            assertEquals(android.content.pm.ServiceInfo.FOREGROUND_SERVICE_TYPE_CONNECTED_DEVICE,
                    service.getForegroundServiceType());
        }
        waitUntil("started", () -> fake.streamingNow().equals(List.of(false)));
        assertFalse("engine work stays off the main thread", fake.onMainThread);
        assertEquals(List.of("open", "sync"), fake.eventLog());

        WakeRelayHost.noteStreaming(app, streamOf("71"), true);
        service.onStartCommand(action(WakeRelayService.ACTION_STREAMS_CHANGED), 0, 2);
        waitUntil("paused", () -> fake.streamingNow().equals(List.of(false, true)));
        assertEquals(List.of("open", "sync", "sync"), fake.eventLog());

        WakeRelayHost.noteStreaming(app, streamOf("71"), false);
        service.onStartCommand(action(WakeRelayService.ACTION_STREAMS_CHANGED), 0, 3);
        waitUntil("resumed", () -> fake.streamingNow().equals(List.of(false, true, false)));

        service.onDestroy();
        waitUntil("stopped", () -> fake.stopped == 1);
        assertFalse("stop stays off the main thread", fake.onMainThread);
        assertEquals("stop", fake.eventLog().get(fake.eventLog().size() - 1));
    }

    /** A stream of its own process, which the stand-in for /proc lists until the test removes it. */
    private String streamOf(String process) {
        startProcess(process, "5000");
        return process + "-5000-stream";
    }

    private void startProcess(String process, String start) {
        File folder = new File(processes, process);
        folder.mkdirs();
        try (FileWriter stat = new FileWriter(new File(folder, "stat"))) {
            stat.write(process + " (a name) 1) S 1 1 0 0 -1 0 0 0 0 0 0 0 0 0 20 0 30 0 " + start + " 0 0\n");
        } catch (IOException e) {
            throw new AssertionError(e);
        }
    }

    private void endProcess(String process) {
        assertTrue(new File(new File(processes, process), "stat").delete());
        assertTrue(new File(processes, process).delete());
    }

    @Test
    public void aStreamsTokenKnowsItsOwnProcess() {
        WakeRelayHost.processes = new File("/proc");
        String token = WakeRelayHost.newStreamToken();
        assertTrue(token, token.matches("\\d+-\\d*-.+"));
        String self = String.valueOf(android.os.Process.myPid());
        WakeRelayHost.processes = processes;
        startProcess(self, "77");
        String own = WakeRelayHost.newStreamToken();
        assertTrue(own, own.startsWith(self + "-77-"));
        assertTrue(WakeRelayHost.streamRuns(own));
        startProcess(self, "78");
        assertFalse("another process has its number now", WakeRelayHost.streamRuns(own));
        endProcess(self);
        assertFalse(WakeRelayHost.streamRuns(own));
    }

    @Test
    @Config(qualifiers = "television")
    public void aStreamWhoseProcessDiedNoLongerPausesTheRelay() {
        PreferenceManager.getDefaultSharedPreferences(app).edit()
                .putBoolean(SettingsCatalogGen.WAKE_RELAY_PREF_STRING, true).commit();
        FakeEngine fake = new FakeEngine();
        WakeRelayService.engine = fake;
        WakeRelayService service = Robolectric.buildService(WakeRelayService.class).create().get();
        WakeRelayHost.noteStreaming(app, streamOf("71"), true);
        service.onStartCommand(action(WakeRelayService.ACTION_STREAMS_CHANGED), 0, 1);
        waitUntil("paused", () -> fake.streamingNow().equals(List.of(true)));
        WakeRelayHost.noteStreaming(app, streamOf("72"), true);
        service.onStartCommand(action(WakeRelayService.ACTION_STREAMS_CHANGED), 0, 2);
        waitUntil("paused for both", () -> fake.streamingNow().equals(List.of(true, true)));

        // The second one is killed and says nothing; the first ends as it should.
        endProcess("72");
        WakeRelayHost.noteStreaming(app, streamOf("71"), false);
        service.onStartCommand(action(WakeRelayService.ACTION_STREAMS_CHANGED), 0, 3);
        waitUntil("resumed", () -> fake.streamingNow().equals(List.of(true, true, false)));

        // The only stream is killed: noticed at the next look.
        WakeRelayHost.noteStreaming(app, streamOf("73"), true);
        service.onStartCommand(action(WakeRelayService.ACTION_STREAMS_CHANGED), 0, 4);
        waitUntil("paused again", () -> fake.streamingNow().equals(List.of(true, true, false, true)));
        ShadowLooper.idleMainLooper(WakeRelayService.CHECK_MS, TimeUnit.MILLISECONDS);
        waitUntil("still paused", () -> fake.streamingNow().equals(List.of(true, true, false, true, true)));
        startProcess("73", "9000"); // killed, and another of the app's processes got its number
        ShadowLooper.idleMainLooper(WakeRelayService.CHECK_MS, TimeUnit.MILLISECONDS);
        waitUntil("resumed again", () -> fake.streamingNow().equals(List.of(true, true, false, true, true, false)));
        service.onDestroy();
    }

    @Test
    @Config(qualifiers = "television")
    public void aRelayTurnedOnBeforeTheFirstPairingServesOnceThereIsOne() {
        PreferenceManager.getDefaultSharedPreferences(app).edit()
                .putBoolean(SettingsCatalogGen.WAKE_RELAY_PREF_STRING, true).commit();
        FakeEngine fake = new FakeEngine();
        fake.paired = false;
        WakeRelayService.engine = fake;
        WakeRelayService service = Robolectric.buildService(WakeRelayService.class).create().get();
        service.onStartCommand(action(WakeRelayService.ACTION_START), 0, 1);
        waitUntil("asked once", () -> fake.streamingNow().size() == 1);
        ShadowLooper.idleMainLooper();
        assertNull("claims nothing yet", notificationText(service));

        fake.paired = true;
        // The check is posted from the worker's answer, which may reach the looper only now.
        waitUntil("asked again", () -> {
            ShadowLooper.idleMainLooper(WakeRelayService.CHECK_MS, TimeUnit.MILLISECONDS);
            return fake.streamingNow().size() >= 2;
        });
        waitUntil("running", () -> {
            ShadowLooper.idleMainLooper();
            return app.getString(R.string.wake_relay_host_running).equals(notificationText(service));
        });
        fake.paired = false; // the last PC is unpaired
        waitUntil("claims nothing again", () -> {
            ShadowLooper.idleMainLooper(WakeRelayService.CHECK_MS, TimeUnit.MILLISECONDS);
            return notificationText(service) == null;
        });
        service.onDestroy();
    }

    @Test
    @Config(qualifiers = "television")
    public void aServiceStartedAgainDuringAStreamStaysPaused() {
        PreferenceManager.getDefaultSharedPreferences(app).edit()
                .putBoolean(SettingsCatalogGen.WAKE_RELAY_PREF_STRING, true).commit();
        FakeEngine fake = new FakeEngine();
        WakeRelayService.engine = fake;
        WakeRelayService killed = Robolectric.buildService(WakeRelayService.class).create().get();
        WakeRelayHost.noteStreaming(app, streamOf("71"), true);
        killed.onStartCommand(action(WakeRelayService.ACTION_STREAMS_CHANGED), 0, 1);
        waitUntil("paused", () -> fake.streamingNow().equals(List.of(true)));

        WakeRelayService again = Robolectric.buildService(WakeRelayService.class).create().get();
        again.onStartCommand(null, 0, 1);
        waitUntil("still paused", () -> fake.streamingNow().equals(List.of(true, true)));
        endProcess("71");
        ShadowLooper.idleMainLooper(WakeRelayService.CHECK_MS, TimeUnit.MILLISECONDS);
        waitUntil("resumed", () -> fake.streamingNow().contains(false));
        killed.onDestroy();
        again.onDestroy();
    }

    @Test
    @Config(qualifiers = "television")
    public void aStreamThatEndsWhileTheSwitchIsOffPausesNothingLater() {
        String stream = streamOf("71");
        PreferenceManager.getDefaultSharedPreferences(app).edit()
                .putBoolean(SettingsCatalogGen.WAKE_RELAY_PREF_STRING, true).commit();
        WakeRelayHost.noteStreaming(app, stream, true);
        assertTrue(WakeRelayHost.streaming(app));
        PreferenceManager.getDefaultSharedPreferences(app).edit()
                .putBoolean(SettingsCatalogGen.WAKE_RELAY_PREF_STRING, false).commit();
        assertTrue("still runs", WakeRelayHost.streaming(app));
        WakeRelayHost.noteStreaming(app, stream, false);
        assertFalse("its process runs on, the stream does not", WakeRelayHost.streaming(app));
    }

    private static String notificationText(WakeRelayService service) {
        CharSequence text = shadowOf(service).getLastForegroundNotification()
                .extras.getCharSequence(Notification.EXTRA_TEXT);
        return text == null ? null : text.toString();
    }

    @Test
    @Config(qualifiers = "television")
    public void stopForNowCanStartAgainBeforeDestroyAndStopsAgain() {
        PreferenceManager.getDefaultSharedPreferences(app).edit()
                .putBoolean(SettingsCatalogGen.WAKE_RELAY_PREF_STRING, true).commit();
        FakeEngine fake = new FakeEngine();
        WakeRelayService.engine = fake;
        ServiceController<WakeRelayService> controller = Robolectric.buildService(WakeRelayService.class).create();
        WakeRelayService service = controller.get();

        service.onStartCommand(action(WakeRelayService.ACTION_START), 0, 1);
        waitUntil("opened once", () -> fake.opened == 1 && fake.streamingNow().size() == 1);
        service.onStartCommand(action(WakeRelayService.ACTION_STOP), 0, 2);
        waitUntil("stopped once", () -> fake.stopped == 1);

        service.onStartCommand(action(WakeRelayService.ACTION_START), 0, 3);
        waitUntil("opened again", () -> fake.opened == 2 && fake.streamingNow().size() == 2);
        service.onDestroy();
        waitUntil("stopped again on destroy", () -> fake.stopped == 2);
    }

    @Test
    @Config(qualifiers = "television")
    public void notificationTurnOffClearsTheSwitchAndStopsTheWorker() {
        PreferenceManager.getDefaultSharedPreferences(app).edit()
                .putBoolean(SettingsCatalogGen.WAKE_RELAY_PREF_STRING, true).commit();
        FakeEngine fake = new FakeEngine();
        WakeRelayService.engine = fake;
        ServiceController<WakeRelayService> controller = Robolectric.buildService(WakeRelayService.class).create();
        WakeRelayService service = controller.get();
        service.onStartCommand(action(WakeRelayService.ACTION_START), 0, 1);
        waitUntil("opened", () -> fake.opened == 1);
        service.onStartCommand(action(WakeRelayService.ACTION_TURN_OFF), 0, 2);
        waitUntil("stopped", () -> fake.stopped == 1);
        assertFalse(PreferenceManager.getDefaultSharedPreferences(app)
                .getBoolean(SettingsCatalogGen.WAKE_RELAY_PREF_STRING, true));
        service.onDestroy();
    }

    @Test
    @Config(sdk = 34, qualifiers = "television")
    public void disabledStickyRestartStopsOnlyItsOwnStartId() {
        WakeRelayService service = Robolectric.buildService(WakeRelayService.class).create().get();
        assertEquals(Service.START_NOT_STICKY, service.onStartCommand(null, 0, 7));
        assertEquals(7, shadowOf(service).getStopSelfId());
        assertTrue(shadowOf(service).isForegroundStopped());
        service.onDestroy();
    }

    @Test
    @Config(qualifiers = "television")
    public void stopDuringOpenClosesOnceWithoutStartingTheWorker() throws Exception {
        PreferenceManager.getDefaultSharedPreferences(app).edit()
                .putBoolean(SettingsCatalogGen.WAKE_RELAY_PREF_STRING, true).commit();
        CountDownLatch opening = new CountDownLatch(1);
        CountDownLatch resume = new CountDownLatch(1);
        FakeEngine fake = new FakeEngine() {
            @Override public long open(String dir, String name) {
                opening.countDown();
                try {
                    assertTrue(resume.await(5, TimeUnit.SECONDS));
                } catch (InterruptedException e) {
                    throw new AssertionError(e);
                }
                return super.open(dir, name);
            }
        };
        WakeRelayService.engine = fake;
        WakeRelayService service = Robolectric.buildService(WakeRelayService.class).create().get();
        service.onStartCommand(action(WakeRelayService.ACTION_START), 0, 1);
        assertTrue(opening.await(5, TimeUnit.SECONDS));
        service.onStartCommand(action(WakeRelayService.ACTION_STOP), 0, 2);
        service.onDestroy();
        resume.countDown();
        waitUntil("closed", () -> fake.stopped == 1);
        assertEquals(List.of("open", "stop"), fake.eventLog());
    }
}

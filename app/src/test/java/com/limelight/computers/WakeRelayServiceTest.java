/** The TV relay's notification and Wi-Fi lock follow the worker after pairing. */
package com.limelight.computers;

import static org.junit.Assert.*;
import static org.robolectric.Shadows.shadowOf;

import android.app.Application;
import android.app.Notification;
import android.net.ConnectivityManager;
import android.net.NetworkCapabilities;
import android.net.wifi.WifiManager;
import android.preference.PreferenceManager;

import com.limelight.R;
import com.limelight.preferences.SettingsCatalogGen;

import org.junit.Test;
import org.junit.runner.RunWith;
import org.robolectric.Robolectric;
import org.robolectric.RobolectricTestRunner;
import org.robolectric.RuntimeEnvironment;
import org.robolectric.annotation.Config;
import org.robolectric.shadows.ShadowLooper;
import org.robolectric.shadows.ShadowNetworkCapabilities;

import java.util.concurrent.TimeUnit;
import java.util.function.BooleanSupplier;

@RunWith(RobolectricTestRunner.class)
@Config(sdk = 28, application = Application.class, qualifiers = "television")
public class WakeRelayServiceTest {
    private static class Paired implements WakeRelayService.Engine {
        volatile String status = "{\"running\":false,\"problem\":\"socket\"}";
        volatile int syncs;
        volatile boolean stopped;

        public long open(String dir, String name) { return 42; }
        public boolean sync(long handle, boolean enabled, boolean streaming) {
            syncs++;
            return true;
        }
        @Override public int status(long handle) { return WakeRelayService.workerMessage(status); }
        public void stop(long handle) { stopped = true; }
    }

    private static void await(BooleanSupplier done) throws InterruptedException {
        for (int i = 0; i < 200; i++) {
            ShadowLooper.idleMainLooper();
            if (done.getAsBoolean()) return;
            Thread.sleep(10);
        }
        fail("relay state did not change");
    }

    private static CharSequence text(WakeRelayService service) {
        return shadowOf(service).getLastForegroundNotification().extras.getCharSequence(Notification.EXTRA_TEXT);
    }

    @Test
    public void aWorkerReportingAProblemCannotClaimToServe() {
        assertEquals(R.string.pcview_menu_header_offline, WakeRelayService.workerMessage(
                "{\"running\":true,\"problem\":\"text\"}"));
        assertEquals(R.string.wake_relay_host_paused, WakeRelayService.workerMessage(
                "{\"running\":true,\"paused_for_stream\":true}"));
        assertEquals(R.string.wake_relay_host_hard_to_reach, WakeRelayService.workerMessage(
                "{\"running\":true,\"hard_to_reach\":true}"));
        assertEquals(0, WakeRelayService.workerMessage("{\"running\":false,\"hard_to_reach\":true}"));
        assertEquals(R.string.pcview_menu_header_offline, WakeRelayService.workerMessage(null));
    }

    @Test
    public void pairedWorkerFailsThenStartsThenLosesItsLan() throws Exception {
        Application app = RuntimeEnvironment.getApplication();
        PreferenceManager.getDefaultSharedPreferences(app).edit()
                .putBoolean(SettingsCatalogGen.WAKE_RELAY_PREF_STRING, true).commit();
        ConnectivityManager networks = app.getSystemService(ConnectivityManager.class);
        NetworkCapabilities wifi = ShadowNetworkCapabilities.newInstance();
        shadowOf(wifi).addTransportType(NetworkCapabilities.TRANSPORT_WIFI);
        shadowOf(networks).setNetworkCapabilities(networks.getActiveNetwork(), wifi);
        WifiManager manager = app.getSystemService(WifiManager.class);
        WakeRelayService.Engine original = WakeRelayService.engine;
        Paired paired = new Paired();
        WakeRelayService.engine = paired;
        WakeRelayService service = Robolectric.buildService(WakeRelayService.class).create().get();
        try {
            service.onStartCommand(null, 0, 1);
            String offline = app.getString(R.string.pcview_menu_header_offline);
            String running = app.getString(R.string.wake_relay_host_running);
            await(() -> text(service) != null);
            assertEquals(offline, text(service));
            assertEquals(0, shadowOf(manager).getActiveLockCount());

            paired.status = "{\"running\":true,\"problem\":null}";
            ShadowLooper.idleMainLooper(5, TimeUnit.SECONDS);
            await(() -> running.equals(text(service)));
            assertEquals(1, shadowOf(manager).getActiveLockCount());

            paired.status = "{\"running\":true,\"hard_to_reach\":true}";
            String hard = app.getString(R.string.wake_relay_host_hard_to_reach);
            ShadowLooper.idleMainLooper(WakeRelayService.CHECK_MS, TimeUnit.MILLISECONDS);
            await(() -> hard.equals(text(service)));
            assertEquals("it still serves", 1, shadowOf(manager).getActiveLockCount());

            paired.status = "{\"running\":false,\"problem\":\"no_lan\"}";
            ShadowLooper.idleMainLooper(WakeRelayService.CHECK_MS, TimeUnit.MILLISECONDS);
            await(() -> offline.equals(text(service)));
            assertEquals(0, shadowOf(manager).getActiveLockCount());
            assertTrue("failure did not disable sync", paired.syncs >= 2);
        } finally {
            service.onDestroy();
            try {
                await(() -> paired.stopped);
            } finally {
                WakeRelayService.engine = original;
            }
        }
    }
}

/** An idle check may wait for the computer service. Starting a game must never wait for it. */
package com.limelight.nvstream;

import android.app.Activity;
import android.app.Application;
import android.net.ConnectivityManager;
import android.net.NetworkCapabilities;
import android.preference.PreferenceManager;

import com.limelight.nativeapi.NativeApiFixtures;
import com.limelight.nvstream.http.ComputerDetails;
import com.limelight.nvstream.http.PairingManager;
import com.limelight.nvstream.http.TestHosts;
import com.limelight.preferences.StreamSettingsDefaults;
import com.limelight.utils.WiredLink;

import org.junit.Test;
import org.junit.runner.RunWith;
import org.robolectric.Robolectric;
import org.robolectric.RobolectricTestRunner;
import org.robolectric.annotation.Config;
import org.robolectric.shadows.ShadowNetworkCapabilities;

import java.util.concurrent.CountDownLatch;
import java.util.concurrent.TimeUnit;
import java.util.concurrent.atomic.AtomicReference;

import static org.junit.Assert.*;
import static org.robolectric.Shadows.shadowOf;

@RunWith(RobolectricTestRunner.class)
@Config(sdk = 28, application = Application.class)
public class AutoRateCheckTest {
    @Test public void arrivingAtPlayCancelsWithoutWaitingForTheService() throws Exception {
        try (var screen = Robolectric.buildActivity(Activity.class).setup().visible()) {
            Activity page = screen.get();
            Application app = page.getApplication();
            StreamSettingsDefaults.fill(app, PreferenceManager.getDefaultSharedPreferences(app), true);
            ConnectivityManager cm = app.getSystemService(ConnectivityManager.class);
            // Robolectric initially uses its mobile network with a zero (unknown) handle.
            android.net.Network network = NvConnectionPacketSizeTest.useNetwork(ConnectivityManager.TYPE_WIFI);
            NetworkCapabilities wifi = ShadowNetworkCapabilities.newInstance();
            shadowOf(wifi).addTransportType(NetworkCapabilities.TRANSPORT_WIFI);
            shadowOf(wifi).addCapability(NetworkCapabilities.NET_CAPABILITY_NOT_METERED);
            shadowOf(cm).setNetworkCapabilities(network, wifi);
            shadowOf(cm).setRestrictBackgroundStatus(ConnectivityManager.RESTRICT_BACKGROUND_STATUS_DISABLED);
            String fixture = "rubylight-30-serverinfo.xml";
            ComputerDetails pc = TestHosts.details(fixture);
            pc.uuid = "paired";
            pc.caps = TestHosts.caps(TestHosts.serverInfo(fixture)
                    .replace("</root>", "<AutoRateCheckVersion>1</AutoRateCheckVersion></root>"));
            pc.activeAddress = new ComputerDetails.AddressTuple("192.0.2.1", 47989);
            pc.state = ComputerDetails.State.ONLINE;
            pc.pairState = PairingManager.PairState.PAIRED;
            pc.serverCert = NativeApiFixtures.hostIdentity().certificate;
            WiredLink.Hints link = WiredLink.hintsToward(app, pc.activeAddress.address);
            assertTrue(link.allowsIdleCheck());
            assertTrue(AutoRateCheck.wanted(app, pc, null, link) > 0);

            CountDownLatch waiting = new CountDownLatch(1);
            CountDownLatch result = new CountDownLatch(1);
            AtomicReference<Thread> worker = new AtomicReference<>();
            AtomicReference<AutoRateCheck> stopped = new AtomicReference<>();
            java.util.function.Consumer<AutoRateCheck> callback = stopped::set;
            AutoRateCheck check = new AutoRateCheck(callback);
            try {
                assertTrue(check.start(page, pc, () -> {
                    worker.set(Thread.currentThread());
                    waiting.countDown();
                    try {
                        result.await(10, TimeUnit.SECONDS);
                    } catch (InterruptedException interrupted) {
                        Thread.currentThread().interrupt();
                    }
                    return null;
                }, null));
                assertTrue(waiting.await(5, TimeUnit.SECONDS));
                assertNotSame(Thread.currentThread(), worker.get());
                AutoRateCheck.streamOpened();
                try {
                    assertTrue(worker.get().isAlive());
                    result.countDown();
                    worker.get().join(3000);
                    assertFalse(worker.get().isAlive());
                    assertSame(check, stopped.get());
                    java.lang.ref.Reference.reachabilityFence(callback);
                    assertFalse(new AutoRateCheck().start(page, pc, () -> null, null));
                } finally {
                    AutoRateCheck.streamClosed();
                }
            } finally {
                result.countDown();
                check.cancel();
            }
        }
    }
}

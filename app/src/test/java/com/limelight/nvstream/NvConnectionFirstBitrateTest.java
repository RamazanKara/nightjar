package com.limelight.nvstream;

import android.app.Application;
import android.content.SharedPreferences;
import android.net.ConnectivityManager;
import android.net.NetworkCapabilities;
import android.preference.PreferenceManager;

import com.limelight.nvstream.av.video.VideoDecoderRenderer;
import com.limelight.nvstream.http.ComputerDetails;
import com.limelight.nvstream.http.FecChoice;
import com.limelight.nvstream.http.NvApp;
import com.limelight.nvstream.http.TestHosts;
import com.limelight.nvstream.jni.Json;
import com.limelight.nvstream.jni.MoonBridge;
import com.limelight.preferences.AppStreamSettings;
import com.limelight.preferences.HostStreamProfile;
import com.limelight.preferences.StreamSettingsDefaults;
import com.limelight.utils.WiredLink;
import com.limelight.preferences.PreferenceConfiguration;
import com.limelight.tips.TipBook;

import org.junit.Before;
import org.junit.Test;
import org.junit.runner.RunWith;
import org.robolectric.RuntimeEnvironment;
import org.robolectric.annotation.Config;

import java.io.IOException;
import java.lang.reflect.Proxy;
import java.util.List;

import static org.junit.Assert.*;

/** The link test before a new stream's first bitrate, and the error correction asked for at launch. */
@RunWith(org.robolectric.RobolectricTestRunner.class)
@Config(sdk = 29, application = Application.class,
        shadows = {NvConnectionRecoveryTest.FakeHost.class, NvConnectionHapticsFlagTest.CapturingBridge.class,
                NvConnectionHapticsFlagTest.FakeWiredLink.class},
        instrumentedPackages = {"com.limelight.nvstream.jni", "com.limelight.utils"})
public class NvConnectionFirstBitrateTest {
    private static final String NEW = "<state>SUNSHINE_SERVER_FREE</state><currentgame>0</currentgame><currentgameuuid></currentgameuuid>";
    private static final String RUNNING = "<state>SUNSHINE_SERVER_BUSY</state><currentgame>73</currentgame><currentgameuuid>game-a</currentgameuuid>";
    private static final String PROBE = "<BandwidthProbeVersion>1</BandwidthProbeVersion>";
    private static final String FEC = "<FecControlVersion>1</FecControlVersion>";

    @Before public void reset() {
        NvConnectionPacketSizeTest.setActiveNetwork(NetworkCapabilities.TRANSPORT_ETHERNET, true);
        NvConnectionHapticsFlagTest.FakeWiredLink.mbps = 0;
        NvConnectionHapticsFlagTest.FakeWiredLink.wireless = false;
        NvConnectionRecoveryTest.FakeHost.linkMbps = 0;
        NvConnectionRecoveryTest.FakeHost.linkFailure = null;
        NvConnectionRecoveryTest.FakeHost.lastQuery = null;
    }

    @Test public void aNewStreamAtTheAutomaticBitrateStartsAt80PercentOfTheLinkTest() throws Exception {
        NvConnectionRecoveryTest.FakeHost.linkMbps = 25;
        NvConnection connection = start(NEW + PROBE, 40000, true, null);
        assertEquals(List.of("bandwidth-probe", "launch"), NvConnectionRecoveryTest.FakeHost.requests);
        assertEquals(20000, NvConnectionHapticsFlagTest.CapturingBridge.bitrate);
        assertEquals(20000, connection.getStartBitrateKbps());
    }

    @Test public void aFastLinkNeverRaisesTheBitrate() throws Exception {
        NvConnectionRecoveryTest.FakeHost.linkMbps = 900;
        start(NEW + PROBE, 40000, true, null);
        assertEquals(40000, NvConnectionHapticsFlagTest.CapturingBridge.bitrate);
    }

    private static final String CHECK = "<AutoRateCheckVersion>1</AutoRateCheckVersion>";

    @Test public void initialAndUpgradedDefaultsAskForTheSameAutoBudgetOnThePageAndAtLaunch() throws Exception {
        Application app = RuntimeEnvironment.getApplication();
        SharedPreferences store = PreferenceManager.getDefaultSharedPreferences(app);
        ComputerDetails pc = TestHosts.details("rubylight-30-serverinfo.xml");
        pc.caps = TestHosts.caps(TestHosts.serverInfo("rubylight-30-serverinfo.xml").replace("</root>", CHECK + "</root>"));
        pc.uuid = "test-host";
        pc.activeAddress = new ComputerDetails.AddressTuple("192.0.2.1", 47989);
        NvApp game = new NvApp("Game", 73, false);
        game.setAppUuid("game-a");
        org.robolectric.Shadows.shadowOf(app.getSystemService(ConnectivityManager.class))
                .setRestrictBackgroundStatus(ConnectivityManager.RESTRICT_BACKGROUND_STATUS_DISABLED);
        for (boolean upgrade : new boolean[]{false, true}) {
            store.edit().clear().commit();
            StreamSettingsDefaults.fill(app, store, true);
            if (upgrade) {
                // 8.2.1 inflated the XML and stored a computed rate, explicitly marked as automatic.
                store.edit().putInt("prefs_version", 4).putBoolean("resolution_follows_screen", true)
                        .putString("list_resolution", "1920x1080").putString("list_fps", "60")
                        .putInt("seekbar_bitrate_kbps", PreferenceConfiguration.getDefaultBitrate("1920x1080", "60"))
                        .putBoolean("bitrate_user_set", false).putBoolean("checkbox_vulkan_render", false).commit();
            }
            int wanted = AutoRateCheck.wanted(app, pc, game, null, new WiredLink.Hints(0, true));
            PreferenceConfiguration prefs = PreferenceConfiguration.readPreferences(
                    app, pc.uuid, pc.caps, game.getAppUuid(), game.getStableId(), game.getAppId(), null, null);
            assertTrue(wanted > 0);
            start(NEW + CHECK, new StreamConfiguration.Builder().setStartBitrate(prefs, false, true)
                    .setHostIdentity(pc.uuid, pc.uuid));
            Json.Obj plan = NvConnectionRecoveryTest.FakeHost.lastAutoRate;
            assertNotNull(plan);
            assertEquals(wanted, plan.getInt("wanted_kbps"));
            assertEquals(wanted, NvConnectionHapticsFlagTest.CapturingBridge.bitrate);
            assertEquals("", plan.getString("path"));
            assertEquals(List.of("launch"), NvConnectionRecoveryTest.FakeHost.requests);
        }
        HostStreamProfile own = new HostStreamProfile();
        own.bitrate = 17300;
        AppStreamSettings.save(app, pc.uuid, game.getAppUuid(), game.getAppId(), own);
        assertEquals(0, AutoRateCheck.wanted(app, pc, game, null, new WiredLink.Hints(0, true)));
    }

    @Test public void aNewCheckNeverOverridesThePortOrOptsInAnIneligibleStart() throws Exception {
        ConnectivityManager cm = RuntimeEnvironment.getApplication().getSystemService(ConnectivityManager.class);
        org.robolectric.Shadows.shadowOf(cm).setRestrictBackgroundStatus(ConnectivityManager.RESTRICT_BACKGROUND_STATUS_DISABLED);
        NvConnectionHapticsFlagTest.FakeWiredLink.mbps = 10;
        start(NEW + CHECK, auto(40_000));
        Json.Obj start = NvConnectionRecoveryTest.FakeHost.lastAutoRate;
        assertNotNull(start);
        assertEquals(8_000, start.getInt("wanted_kbps"));
        assertEquals(10, start.getInt("link_mbps"));
        assertEquals(8_000, NvConnectionHapticsFlagTest.CapturingBridge.bitrate);
        for (StreamConfiguration.Builder config : List.of(auto(40_000).setMeasuredStart(false),
                auto(40_000).setAutomaticBitrate(false), auto(40_000).setBitrateLimit(60_000),
                auto(40_000).setAutomaticReconnect(true))) {
            start(NEW + CHECK, config);
            assertNull(NvConnectionRecoveryTest.FakeHost.lastAutoRate);
        }
        start(NEW, auto(40_000));
        assertNull(NvConnectionRecoveryTest.FakeHost.lastAutoRate);
        start(RUNNING + CHECK, auto(40_000));
        assertNull(NvConnectionRecoveryTest.FakeHost.lastAutoRate);
        org.robolectric.Shadows.shadowOf(cm).setRestrictBackgroundStatus(ConnectivityManager.RESTRICT_BACKGROUND_STATUS_ENABLED);
        start(NEW + CHECK, auto(40_000));
        assertNull(NvConnectionRecoveryTest.FakeHost.lastAutoRate);
    }

    private static StreamConfiguration.Builder auto(int kbps) {
        return new StreamConfiguration.Builder().setBitrate(kbps).setAutomaticBitrate(true).setMeasuredStart(true);
    }

    @Test public void freshAutoUsesTheWiredPortWithoutTipsOrAProbe() throws Exception {
        PreferenceManager.getDefaultSharedPreferences(RuntimeEnvironment.getApplication())
                .edit().putBoolean(TipBook.SETTING, false).commit();
        NvConnectionHapticsFlagTest.FakeWiredLink.mbps = 10;
        NvConnection connection = start(NEW + PROBE, auto(40000));
        assertEquals(List.of("launch"), NvConnectionRecoveryTest.FakeHost.requests);
        assertEquals(8000, NvConnectionHapticsFlagTest.CapturingBridge.bitrate);
        assertEquals(8000, connection.getStartBitrateKbps());
        assertEquals(5000, start(NEW, auto(5000)).getStartBitrateKbps());
    }

    @Test public void aWiredPortLeavesChosenRatesAndResumesAlone() throws Exception {
        NvConnectionHapticsFlagTest.FakeWiredLink.mbps = 10;
        assertEquals(40000, start(NEW, auto(40000).setMeasuredStart(false)).getStartBitrateKbps());
        assertEquals(40000, start(NEW, auto(40000).setAutomaticBitrate(false)).getStartBitrateKbps());
        assertEquals(40000, start(RUNNING, auto(40000)).getStartBitrateKbps());
        assertEquals(List.of("resume"), NvConnectionRecoveryTest.FakeHost.requests);
    }

    @Test public void unknownAndWirelessSpeedsDoNotCapAuto() throws Exception {
        assertEquals(40000, start(NEW, auto(40000)).getStartBitrateKbps());
        NvConnectionHapticsFlagTest.FakeWiredLink.mbps = 10;
        NvConnectionHapticsFlagTest.FakeWiredLink.wireless = true;
        assertEquals(40000, start(NEW, auto(40000)).getStartBitrateKbps());
    }

    @Test public void aTunnelOrVpnCannotBorrowTheEthernetSpeed() throws Exception {
        NvConnectionHapticsFlagTest.FakeWiredLink.mbps = 10;
        // Even an explicit local override must not make the loopback end of a tunnel a wired port.
        StreamConfiguration.Builder local = auto(40000).setRemoteConfiguration(StreamConfiguration.STREAM_CFG_LOCAL);
        assertEquals(40000, start(NEW, local, "127.78.0.1").getStartBitrateKbps());
        assertEquals(List.of("launch"), NvConnectionRecoveryTest.FakeHost.requests);
        NvConnectionPacketSizeTest.setActiveNetwork(NetworkCapabilities.TRANSPORT_VPN, false);
        assertEquals(40000, start(NEW, auto(40000)).getStartBitrateKbps());
        assertEquals(List.of("launch"), NvConnectionRecoveryTest.FakeHost.requests);
    }

    @Test public void earlierMeasurementsOnlyApplyToNewAutomaticVideo() {
        ConnectionContext context = new ConnectionContext();
        StreamConfiguration.Builder builder = new StreamConfiguration.Builder()
                .setApp(new NvApp("Game", 73, false)).setAutomaticBitrate(true);
        context.streamConfig = builder.build();
        assertFalse(NvConnectionLaunch.usesMeasuredStart(context));
        context.streamConfig = builder.setMeasuredStart(true).build();
        assertTrue(NvConnectionLaunch.usesMeasuredStart(context));
        context.negotiatedVideoFormats = MoonBridge.VIDEO_FORMAT_MASK_PYROWAVE;
        assertFalse(NvConnectionLaunch.usesMeasuredStart(context));
        context.negotiatedVideoFormats = MoonBridge.VIDEO_FORMAT_H264;
        context.streamConfig = builder.setAutomaticBitrate(false).build();
        assertFalse(NvConnectionLaunch.usesMeasuredStart(context));
        context.streamConfig = builder.setAutomaticBitrate(true).setResumeOnly(true).build();
        assertFalse(NvConnectionLaunch.usesMeasuredStart(context));
        context.streamConfig = builder.setResumeOnly(false).setAutomaticReconnect(true).build();
        assertFalse(NvConnectionLaunch.usesMeasuredStart(context));
        context.streamConfig = builder.setAutomaticReconnect(false).setJoinRunning(true).build();
        assertFalse(NvConnectionLaunch.usesMeasuredStart(context));
    }

    // A failed test is logged and the stream still launches, at the configured bitrate.
    @Test public void aFailedLinkTestStartsAtTheConfiguredBitrate() throws Exception {
        NvConnectionRecoveryTest.FakeHost.linkFailure = new IOException("409 Conflict");
        start(NEW + PROBE, 40000, true, null);
        assertEquals(List.of("bandwidth-probe", "launch"), NvConnectionRecoveryTest.FakeHost.requests);
        assertEquals(40000, NvConnectionHapticsFlagTest.CapturingBridge.bitrate);
    }

    // The pre-stream link test measured worse on the NUC (rust/PERFORMANCE.md) and was retired:
    // stored checkbox_link_probe values are removed cleanly on read and automatic streams launch directly.
    @Test public void retiredLinkProbePrefIsClearedOnRead() throws Exception {
        SharedPreferences prefs = PreferenceManager.getDefaultSharedPreferences(RuntimeEnvironment.getApplication());
        prefs.edit().clear().putBoolean("checkbox_link_probe", true).putBoolean("checkbox_pyrowave_preacquire", true).commit();
        NvConnectionRecoveryTest.FakeHost.linkMbps = 25;
        PreferenceConfiguration config = PreferenceConfiguration.readPreferences(RuntimeEnvironment.getApplication());
        assertTrue(config.automaticBitrate);
        assertFalse(prefs.contains("checkbox_link_probe"));
        assertFalse(prefs.contains("checkbox_pyrowave_preacquire"));
        start(NEW + PROBE, 40000, false, null);
        assertEquals(List.of("launch"), NvConnectionRecoveryTest.FakeHost.requests);
        assertEquals(40000, NvConnectionHapticsFlagTest.CapturingBridge.bitrate);
        prefs.edit().clear().commit();
    }

    // A bitrate the user chose, a PC without the test and a resume (the PC refuses the test while
    // it streams) all start at the configured bitrate without testing.
    @Test public void onlyANewStreamAtTheAutomaticBitrateOnAPcWithTheTestIsTested() throws Exception {
        NvConnectionRecoveryTest.FakeHost.linkMbps = 5;
        start(NEW + PROBE, 40000, false, null);
        assertEquals(List.of("launch"), NvConnectionRecoveryTest.FakeHost.requests);
        assertEquals(40000, NvConnectionHapticsFlagTest.CapturingBridge.bitrate);

        start(NEW, 40000, true, null);
        assertEquals(List.of("launch"), NvConnectionRecoveryTest.FakeHost.requests);
        assertEquals(40000, NvConnectionHapticsFlagTest.CapturingBridge.bitrate);

        start(RUNNING + PROBE, 40000, true, null);
        assertEquals(List.of("resume"), NvConnectionRecoveryTest.FakeHost.requests);
        assertEquals(40000, NvConnectionHapticsFlagTest.CapturingBridge.bitrate);
    }

    // The setting reaches the launch of a PC that takes it; one without FecControlVersion is not asked.
    @Test public void theErrorCorrectionSettingReachesTheLaunch() throws Exception {
        start(NEW + FEC, 20000, false, FecChoice.AUTO);
        assertTrue(NvConnectionRecoveryTest.FakeHost.lastQuery, NvConnectionRecoveryTest.FakeHost.lastQuery
                .contains("&" + FecChoice.LAUNCH_PARAMETER + "=auto"));
        start(NEW + FEC, 20000, false, FecChoice.fixed(30));
        assertTrue(NvConnectionRecoveryTest.FakeHost.lastQuery.contains("&" + FecChoice.LAUNCH_PARAMETER + "=30"));
        start(NEW, 20000, false, FecChoice.AUTO);
        assertFalse(NvConnectionRecoveryTest.FakeHost.lastQuery.contains(FecChoice.LAUNCH_PARAMETER));
    }

    private static NvConnection start(String serverInfo, int bitrate, boolean automatic, FecChoice fec) throws Exception {
        return start(serverInfo, new StreamConfiguration.Builder().setBitrate(bitrate)
                .setProbeFirstBitrate(automatic).setFecChoice(fec));
    }

    private static NvConnection start(String serverInfo, StreamConfiguration.Builder builder) throws Exception {
        return start(serverInfo, builder, "192.0.2.1");
    }

    private static NvConnection start(String serverInfo, StreamConfiguration.Builder builder, String host) throws Exception {
        NvConnectionRecoveryTest.FakeHost.initial = "<root status_code=\"200\"><appversion>7.1.431.0</appversion>" +
                "<uniqueid>test-host</uniqueid><HttpsPort>47984</HttpsPort><PairStatus>1</PairStatus>" +
                "<RustHostVersion>3.0.0</RustHostVersion>" + serverInfo + "</root>";
        NvConnectionRecoveryTest.FakeHost.resumeFailure = null;
        NvConnectionRecoveryTest.FakeHost.resumeResult = true;
        NvConnectionRecoveryTest.FakeHost.requests.clear();
        NvConnectionHapticsFlagTest.CapturingBridge.bitrate = -1;
        NvApp app = new NvApp("Game", 73, false);
        app.setAppUuid("game-a");
        NvConnection connection = new NvConnection(RuntimeEnvironment.getApplication(),
                new ComputerDetails.AddressTuple(host, 47989), 47984, "device",
                builder.setApp(app).setResolution(1280, 720).setRefreshRate(60)
                        .setSupportedVideoFormats(MoonBridge.VIDEO_FORMAT_H264).build(), ConnectionStartup.crypto(), null);
        NvConnectionListener listener = (NvConnectionListener) Proxy.newProxyInstance(
                NvConnectionListener.class.getClassLoader(), new Class<?>[] {NvConnectionListener.class},
                (proxy, method, args) -> null);
        connection.start(null, renderer(), listener);
        Thread worker = ConnectionStartup.await(connection);
        assertFalse("Connection startup did not finish", worker.isAlive());
        return connection;
    }

    private static VideoDecoderRenderer renderer() {
        return ConnectionStartup.refusingRenderer();
    }
}

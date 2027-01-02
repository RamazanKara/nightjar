/** Unit tests for {@link GameHostActions} physical monitor privacy curtain state synchronization. */
package com.limelight;

import static org.junit.Assert.assertEquals;
import static org.junit.Assert.assertFalse;
import static org.junit.Assert.assertNotNull;
import static org.junit.Assert.assertNull;
import static org.junit.Assert.assertTrue;

import android.app.Application;

import com.limelight.nativeapi.HostEndpoint;
import com.limelight.nativeapi.KnownCapabilities;
import com.limelight.nativeapi.NativeApiClient;
import com.limelight.nativeapi.NativeApiFixtures;
import com.limelight.nativeapi.NativePrivacyCurtain;
import com.limelight.nvstream.NvConnection;
import com.limelight.nvstream.StreamConfiguration;
import com.limelight.nvstream.http.ComputerDetails;
import com.limelight.nvstream.http.NvApp;
import com.limelight.nvstream.http.TestHosts;
import com.limelight.preferences.PreferenceConfiguration;

import org.junit.After;
import org.junit.Before;
import org.junit.Test;
import org.junit.runner.RunWith;
import org.robolectric.Robolectric;
import org.robolectric.RobolectricTestRunner;
import org.robolectric.annotation.Config;
import org.robolectric.shadows.ShadowLooper;
import org.robolectric.util.ReflectionHelpers;

import java.util.ArrayList;
import java.util.List;
import java.util.concurrent.ScheduledExecutorService;

@RunWith(RobolectricTestRunner.class)
@Config(sdk = 29, application = Application.class,
        shadows = PcViewLifecycleTest.NoNativeMoonBridge.class,
        instrumentedPackages = "com.limelight.nvstream.jni")
public class GamePrivacyCurtainTest {
    @Before
    public void setUp() {
        KnownCapabilities.clear();
    }

    @After
    public void tearDown() {
        KnownCapabilities.clear();
    }

    private static Game buildGameWithCurtain(NativeApiClient client, ComputerDetails host) {
        Game game = Robolectric.buildActivity(Game.class).get();
        game.setTheme(R.style.StreamTheme);
        game.setContentView(R.layout.activity_game);
        ReflectionHelpers.setField(game, "prefConfig", new PreferenceConfiguration());
        NvApp app = new NvApp("Game", 73, false);
        ReflectionHelpers.setField(game, "app", app);
        ReflectionHelpers.setField(game, "foreground", true);
        ReflectionHelpers.setField(game, "connected", true);
        NvConnection connection = new NvConnection(null,
                new ComputerDetails.AddressTuple("127.0.0.1", 47989), 47984,
                "test", new StreamConfiguration.Builder().setApp(app).build(), null, null) {
            @Override public void stop() { }
            @Override public NativeApiClient nativeApiClient() { return client; }
        };
        ReflectionHelpers.setField(connection, "hostDetails", host);
        ReflectionHelpers.setField(game, "conn", connection);
        return game;
    }

    private static ComputerDetails recordCurtainHost() throws Exception {
        ComputerDetails host = NativeApiFixtures.host("curtain-host", "Curtain PC",
                TestHosts.caps("<root status_code=\"200\"><RustHostVersion>3.8.0</RustHostVersion>"
                        + "<PairStatus>1</PairStatus><NativeApiVersion>1</NativeApiVersion></root>"),
                true);
        NativeApiFixtures.FakeTransport capsTransport = new NativeApiFixtures.FakeTransport();
        capsTransport.reply(host.uuid, "capabilities", NativeApiFixtures.ok(
                "{\"api_version\":1,\"host\":{\"version\":\"3.8.0\",\"name\":\"PC\",\"unique_id\":\"U\"},"
                        + "\"features\":[\"session.privacy_curtain\"],"
                        + "\"permissions\":{\"list\":true,\"view\":true,\"launch\":true,\"host_control\":false}}"));
        HostEndpoint endpoint = new HostEndpoint(host.uuid, "127.0.0.1", 47989, 47984,
                "pem", "uid", new byte[1], new byte[1]);
        new NativeApiClient(capsTransport, endpoint).capabilities();
        return host;
    }

    @Test
    public void unknownAndFailedStatusReadsNeverGuessOffAndAllowRetryingRead() throws Exception {
        ComputerDetails host = recordCurtainHost();
        List<String> ops = new ArrayList<>();
        List<String> args = new ArrayList<>();
        boolean[] failReads = {true};
        String[] readMode = {"blank"};
        HostEndpoint endpoint = new HostEndpoint(host.uuid, "127.0.0.1", 47989, 47984,
                "pem", "uid", new byte[1], new byte[1]);
        NativeApiClient client = new NativeApiClient((ep, op, arg) -> {
            ops.add(op);
            args.add(arg);
            if ("session.privacy_curtain".equals(op)) {
                if (failReads[0]) {
                    return "{\"error\":{\"kind\":\"network\",\"message\":\"timeout\"}}";
                }
                return NativeApiFixtures.ok("{\"mode\":\"" + readMode[0] + "\",\"active\":true,"
                        + "\"emergency_dismissed\":false,\"can_toggle\":true,\"monitors_covered\":1}");
            }
            if ("session.privacy_curtain.set".equals(op)) {
                return NativeApiFixtures.ok("{\"mode\":\"poster\",\"active\":true,"
                        + "\"emergency_dismissed\":false,\"can_toggle\":true,\"monitors_covered\":1}");
            }
            throw new AssertionError("Unexpected op: " + op);
        }, endpoint);

        Game game = buildGameWithCurtain(client, host);
        GameHostActions actions = ReflectionHelpers.getField(game.menuActions, "hostActions");
        try {
            assertTrue(actions.offersPrivacyCurtain());
            assertNull(actions.privacyCurtainStatus());
            assertFalse(actions.privacyCurtainUnread());

            // 1. Unknown state before first read completes must NEVER issue a write.
            actions.cyclePrivacyCurtain();
            waitExecutor(game);
            assertTrue("Unknown curtain state must not call setPrivacyCurtain", ops.isEmpty());

            // 2. Failed read clears any stale status and marks privacyCurtainUnread = true.
            actions.refreshPrivacyCurtain();
            waitExecutor(game);
            assertNull(actions.privacyCurtainStatus());
            assertTrue("Failed read must set privacyCurtainUnread", actions.privacyCurtainUnread());
            assertEquals(List.of("session.privacy_curtain"), ops);

            // 3. Clicking while unread retries reading (never writes Blank from a guessed Off!).
            failReads[0] = false;
            actions.cyclePrivacyCurtain();
            waitExecutor(game);
            assertEquals(List.of("session.privacy_curtain", "session.privacy_curtain"), ops);
            assertFalse("Successful retry clears privacyCurtainUnread", actions.privacyCurtainUnread());
            assertNotNull(actions.privacyCurtainStatus());
            assertEquals(NativePrivacyCurtain.Mode.BLANK, actions.privacyCurtainStatus().mode);

            // 4. Now that live status is known (BLANK), cycling writes its real successor (POSTER).
            actions.cyclePrivacyCurtain();
            waitExecutor(game);
            assertEquals(3, ops.size());
            assertEquals("session.privacy_curtain.set", ops.get(2));
            assertEquals("{\"mode\":\"poster\"}", args.get(2));
            assertEquals(NativePrivacyCurtain.Mode.POSTER, actions.privacyCurtainStatus().mode);

            // 5. A subsequent failed refresh must clear stale POSTER status instead of leaving it behind.
            failReads[0] = true;
            actions.refreshPrivacyCurtain();
            waitExecutor(game);
            assertNull("Failed refresh must clear stale curtain status", actions.privacyCurtainStatus());
            assertTrue(actions.privacyCurtainUnread());
        } finally {
            ScheduledExecutorService exec = game.nativeMenuThread;
            if (exec != null) exec.shutdownNow();
        }
    }

    @Test
    public void blankOnlyMacHostCyclesOffBlankOffAndNeverSendsPoster() throws Exception {
        ComputerDetails mac = NativeApiFixtures.host("mac-curtain-host", "Mac Host",
                TestHosts.caps("<root status_code=\"200\"><RustHostVersion>8.3.0</RustHostVersion>"
                        + "<PairStatus>1</PairStatus><NativeApiVersion>1</NativeApiVersion></root>"),
                true);
        NativeApiFixtures.FakeTransport capsTransport = new NativeApiFixtures.FakeTransport();
        capsTransport.reply(mac.uuid, "capabilities", NativeApiFixtures.ok(
                "{\"api_version\":1,\"host\":{\"version\":\"8.3.0\",\"name\":\"Mac\",\"unique_id\":\"M\"},"
                        + "\"features\":[\"library\"],\"privacy_curtain_modes\":[\"blank\"],"
                        + "\"permissions\":{\"list\":true,\"view\":true,\"launch\":true,\"host_control\":false}}"));
        HostEndpoint endpoint = new HostEndpoint(mac.uuid, "127.0.0.1", 47989, 47984,
                "pem", "uid", new byte[1], new byte[1]);
        new NativeApiClient(capsTransport, endpoint).capabilities();

        List<String> sentModes = new ArrayList<>();
        NativeApiClient client = new NativeApiClient((ep, op, arg) -> {
            if ("session.privacy_curtain".equals(op)) {
                return NativeApiFixtures.ok("{\"mode\":\"off\",\"active\":false,"
                        + "\"emergency_dismissed\":false,\"can_toggle\":true,\"monitors_covered\":0,"
                        + "\"monitors_total\":1,\"coverage_complete\":false}");
            }
            if ("session.privacy_curtain.set".equals(op)) {
                String mode = com.limelight.nvstream.jni.Json.parseObject(arg).getString("mode");
                sentModes.add(mode);
                boolean active = "blank".equals(mode);
                return NativeApiFixtures.ok("{\"mode\":\"" + mode + "\",\"active\":" + active
                        + ",\"emergency_dismissed\":false,\"can_toggle\":true,\"monitors_covered\":"
                        + (active ? 1 : 0) + ",\"monitors_total\":1,\"coverage_complete\":" + active + "}");
            }
            throw new AssertionError("Unexpected op: " + op);
        }, endpoint);

        Game game = buildGameWithCurtain(client, mac);
        GameHostActions actions = ReflectionHelpers.getField(game.menuActions, "hostActions");
        try {
            assertTrue(actions.offersPrivacyCurtain());
            assertEquals(List.of(NativePrivacyCurtain.Mode.BLANK), NativePrivacyCurtain.hostModes(mac));
            actions.refreshPrivacyCurtain();
            waitExecutor(game);
            assertEquals(NativePrivacyCurtain.Mode.OFF, actions.privacyCurtainStatus().mode);

            actions.cyclePrivacyCurtain();
            waitExecutor(game);
            assertEquals(NativePrivacyCurtain.Mode.BLANK, actions.privacyCurtainStatus().mode);

            actions.cyclePrivacyCurtain();
            waitExecutor(game);
            assertEquals(NativePrivacyCurtain.Mode.OFF, actions.privacyCurtainStatus().mode);

            assertEquals(List.of("blank", "off"), sentModes);
        } finally {
            ScheduledExecutorService exec = game.nativeMenuThread;
            if (exec != null) exec.shutdownNow();
        }
    }

    private static void waitExecutor(Game game) throws Exception {
        ScheduledExecutorService exec = game.nativeMenuThread;
        if (exec != null) {
            exec.submit(() -> { }).get();
        }
        ShadowLooper.idleMainLooper();
    }
}

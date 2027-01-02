/** Coverage confirmation and cycle transitions for the in-stream privacy curtain. */
package com.limelight;

import static org.junit.Assert.assertEquals;
import static org.junit.Assert.assertFalse;
import static org.junit.Assert.assertNull;
import static org.junit.Assert.assertTrue;

import android.app.Application;

import com.limelight.nativeapi.HostEndpoint;
import com.limelight.nativeapi.KnownCapabilities;
import com.limelight.nativeapi.NativeApiClient;
import com.limelight.nativeapi.NativeApiFixtures;
import com.limelight.nativeapi.NativePrivacyCurtain.Mode;
import com.limelight.nativeapi.NativePrivacyCurtain.Status;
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
public class GameHostActionsTest {
    @Before
    public void setUp() {
        KnownCapabilities.clear();
    }

    @After
    public void tearDown() {
        KnownCapabilities.clear();
    }

    private static final int HEADPHONES = 2, SPEAKERS = 1;

    @Test public void aNewOutputSwitchesThePcsHeadphoneSurroundAndAFailureLeavesIt() throws Exception {
        int[] output = {HEADPHONES};
        com.limelight.binding.audio.SpatialSound sound = com.limelight.binding.audio.SpatialSoundFakes.on(() -> output[0]);
        List<Boolean> written = new ArrayList<>();
        GameHostActions.HostAudioRead on = () -> NativeApiFixtures.audio(NativeApiFixtures.audioJson(false, true));
        GameHostActions.HostSurroundWrite write = value -> {
            written.add(value);
            return NativeApiFixtures.audio(NativeApiFixtures.audioJson(false, value));
        };
        // The same headphones: nothing to do.
        GameHostActions.followOutput(sound, on, write);
        assertTrue(written.isEmpty());
        output[0] = SPEAKERS;
        assertEquals(Boolean.FALSE, GameHostActions.followOutput(sound, on, write)
                .get(com.limelight.nativeapi.NativeCapabilities.HEADPHONE_SURROUND).value);
        output[0] = HEADPHONES;
        GameHostActions.followOutput(sound, () -> NativeApiFixtures.audio(NativeApiFixtures.audioJson(false, false)), write);
        assertEquals(java.util.Arrays.asList(false, true), written);
        // No answer, and a refusal: the stream goes on as it is.
        output[0] = SPEAKERS;
        assertNull(GameHostActions.followOutput(sound, () -> { throw new java.io.IOException("gone"); }, write));
        assertEquals(Boolean.TRUE, GameHostActions.followOutput(sound, on, value -> { throw new java.io.IOException("refused"); })
                .get(com.limelight.nativeapi.NativeCapabilities.HEADPHONE_SURROUND).value);
        assertEquals(2, written.size());
        // Nothing reached the PC, so the next look at the same speakers asks again.
        GameHostActions.followOutput(sound, on, write);
        assertEquals(java.util.Arrays.asList(false, true, false), written);
    }

    /** Rubylight up to 8.0.2: whatever is written last starts the game's next stream. */
    @Test public void aPcThatKeepsLiveChangesIsReadButNeverWrittenTo() {
        int[] output = {HEADPHONES};
        com.limelight.binding.audio.SpatialSound sound = com.limelight.binding.audio.SpatialSoundFakes.on(() -> output[0]);
        String older = NativeApiFixtures.audioJson(false, true).replace("\"changes_end_with_stream\":true,", "");
        GameHostActions.HostSurroundWrite never = value -> { throw new AssertionError("its setting stays"); };
        for (int now : new int[] {SPEAKERS, HEADPHONES, SPEAKERS}) {
            output[0] = now;
            assertEquals(Boolean.TRUE, GameHostActions.followOutput(sound, () -> NativeApiFixtures.audio(older), never)
                    .get(com.limelight.nativeapi.NativeCapabilities.HEADPHONE_SURROUND).value);
        }
    }

    @Test public void curtainRequiresConfirmedCoverageUnlessTurningOff() {
        for (Mode mode : new Mode[]{Mode.BLANK, Mode.POSTER}) {
            assertFalse(GameHostActions.curtainConfirmed(mode, new Status(mode, false, false, true, 0)));
            assertFalse(GameHostActions.curtainConfirmed(mode, new Status(mode, false, false, true, 1)));
            assertFalse(GameHostActions.curtainConfirmed(mode, new Status(mode, true, false, true, 0)));
            assertTrue(GameHostActions.curtainConfirmed(mode, new Status(mode, true, false, true, 1)));
            assertFalse(GameHostActions.curtainConfirmed(mode, new Status(mode, true, false, true, 1, 2, false)));
            assertFalse(GameHostActions.curtainConfirmed(mode, new Status(mode, true, false, true, 1, 2, true)));
            assertTrue(GameHostActions.curtainConfirmed(mode, new Status(mode, true, false, true, 2, 2, true)));
        }
        assertTrue(GameHostActions.curtainConfirmed(Mode.OFF, new Status(Mode.OFF, false, false, true, 0)));
        assertFalse(GameHostActions.curtainConfirmed(Mode.OFF, new Status(Mode.BLANK, false, false, true, 0)));
        assertFalse(GameHostActions.curtainConfirmed(Mode.OFF, new Status(Mode.OFF, false, false, true, 1)));
        assertFalse(GameHostActions.curtainConfirmed(Mode.OFF, new Status(Mode.BLANK, true, false, true, 1)));
    }

    @Test public void nextPrivacyCurtainModeMatchesDisplayedStateForFailedAndConfirmedModes() {
        assertNull(GameHostActions.nextPrivacyCurtainMode(null));
        // Confirmed Off advances to Blank; inconsistent active/covered Off resets safely to Off.
        assertEquals(Mode.BLANK, GameHostActions.nextPrivacyCurtainMode(new Status(Mode.OFF, false, false, true, 0)));
        assertEquals(Mode.OFF, GameHostActions.nextPrivacyCurtainMode(new Status(Mode.OFF, true, false, true, 1)));
        assertEquals(Mode.OFF, GameHostActions.nextPrivacyCurtainMode(new Status(Mode.OFF, false, false, true, 1)));
        // Confirmed and failed Blank both advance to Poster (matching Blank / Blank · Failed).
        assertEquals(Mode.POSTER, GameHostActions.nextPrivacyCurtainMode(new Status(Mode.BLANK, true, false, true, 1)));
        assertEquals(Mode.POSTER, GameHostActions.nextPrivacyCurtainMode(new Status(Mode.BLANK, false, false, true, 0)));
        assertEquals(Mode.POSTER, GameHostActions.nextPrivacyCurtainMode(new Status(Mode.BLANK, true, false, true, 0)));
        // Confirmed and failed Poster explicitly clear the host override back to Off.
        assertEquals(Mode.OFF, GameHostActions.nextPrivacyCurtainMode(new Status(Mode.POSTER, true, false, true, 1)));
        assertEquals(Mode.OFF, GameHostActions.nextPrivacyCurtainMode(new Status(Mode.POSTER, false, false, true, 0)));
        assertEquals(Mode.OFF, GameHostActions.nextPrivacyCurtainMode(new Status(Mode.POSTER, true, false, true, 0)));
        // Unknown always resets safely to Off.
        assertEquals(Mode.OFF, GameHostActions.nextPrivacyCurtainMode(new Status(Mode.UNKNOWN, false, false, true, 0)));

        // Blank-only (Mac) host cycles Off -> Blank -> Off and never sends Poster.
        List<Mode> blankOnly = List.of(Mode.BLANK);
        assertEquals(Mode.BLANK, GameHostActions.nextPrivacyCurtainMode(new Status(Mode.OFF, false, false, true, 0), blankOnly));
        assertEquals(Mode.OFF, GameHostActions.nextPrivacyCurtainMode(new Status(Mode.OFF, true, false, true, 1), blankOnly));
        assertEquals(Mode.OFF, GameHostActions.nextPrivacyCurtainMode(new Status(Mode.BLANK, true, false, true, 1), blankOnly));
        assertEquals(Mode.OFF, GameHostActions.nextPrivacyCurtainMode(new Status(Mode.BLANK, false, false, true, 0), blankOnly));
        assertEquals(Mode.OFF, GameHostActions.nextPrivacyCurtainMode(new Status(Mode.POSTER, true, false, true, 1), blankOnly));
        assertEquals(Mode.OFF, GameHostActions.nextPrivacyCurtainMode(new Status(Mode.UNKNOWN, false, false, true, 0), blankOnly));
    }

    @Test public void failedBlankAndFailedPosterCyclePredictablyAndClearOverrideExplicitly() throws Exception {
        ComputerDetails host = NativeApiFixtures.host("curtain-fail-host", "Curtain PC",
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

        List<String> sentModes = new ArrayList<>();
        NativeApiClient client = new NativeApiClient((ep, op, arg) -> {
            if ("session.privacy_curtain".equals(op)) {
                return NativeApiFixtures.ok("{\"mode\":\"off\",\"active\":false,"
                        + "\"emergency_dismissed\":false,\"can_toggle\":true,\"monitors_covered\":0}");
            }
            if ("session.privacy_curtain.set".equals(op)) {
                String requested = com.limelight.nvstream.jni.Json.parseObject(arg).getString("mode");
                sentModes.add(requested);
                // Blank and Poster fail to cover any monitor; Off clears the host override.
                return NativeApiFixtures.ok("{\"mode\":\"" + requested + "\",\"active\":false,"
                        + "\"emergency_dismissed\":false,\"can_toggle\":true,\"monitors_covered\":0}");
            }
            throw new AssertionError("Unexpected op: " + op);
        }, endpoint);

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

        GameHostActions actions = ReflectionHelpers.getField(game.menuActions, "hostActions");
        try {
            actions.refreshPrivacyCurtain();
            waitExecutor(game);
            assertEquals(Mode.OFF, actions.privacyCurtainStatus().mode);

            // 1. Confirmed Off -> sends Blank; host returns unconfirmed Blank -> visible Blank failure notice.
            actions.cyclePrivacyCurtain();
            waitExecutor(game);
            assertEquals(List.of("blank"), sentModes);
            assertEquals(Mode.BLANK, actions.privacyCurtainStatus().mode);
            assertFalse(actions.privacyCurtainStatus().active);
            assertEquals(game.getString(R.string.stream_privacy_curtain_failed,
                    game.getString(R.string.stream_privacy_curtain_blank)), currentAlertText(game));

            // 2. Failed Blank -> sends Poster (tries protection instead of redundant Off).
            actions.cyclePrivacyCurtain();
            waitExecutor(game);
            assertEquals(List.of("blank", "poster"), sentModes);
            assertEquals(Mode.POSTER, actions.privacyCurtainStatus().mode);
            assertFalse(actions.privacyCurtainStatus().active);
            assertEquals(game.getString(R.string.stream_privacy_curtain_failed,
                    game.getString(R.string.stream_privacy_curtain_poster)), currentAlertText(game));

            // 3. Failed Poster -> sends Off (explicitly clears unsuccessful host override).
            actions.cyclePrivacyCurtain();
            waitExecutor(game);
            assertEquals(List.of("blank", "poster", "off"), sentModes);
            assertEquals(Mode.OFF, actions.privacyCurtainStatus().mode);
            assertFalse(actions.privacyCurtainStatus().active);
            assertEquals(game.getString(R.string.stream_privacy_curtain_changed,
                    game.getString(R.string.stream_privacy_curtain_off)), currentAlertText(game));

            // 4. Confirmed Off -> sends Blank again cleanly.
            actions.cyclePrivacyCurtain();
            waitExecutor(game);
            assertEquals(List.of("blank", "poster", "off", "blank"), sentModes);
        } finally {
            ScheduledExecutorService exec = game.nativeMenuThread;
            if (exec != null) exec.shutdownNow();
        }
    }

    private static String currentAlertText(Game game) {
        return org.robolectric.shadows.ShadowToast.getTextOfLatestToast();
    }

    private static void waitExecutor(Game game) throws Exception {
        ScheduledExecutorService exec = game.nativeMenuThread;
        if (exec != null) {
            exec.submit(() -> { }).get();
        }
        ShadowLooper.idleMainLooper();
    }
}

package com.limelight;

import android.app.Application;
import android.content.ComponentName;
import android.graphics.drawable.ColorDrawable;
import android.os.Looper;
import android.preference.PreferenceManager;
import android.view.View;
import android.view.ViewGroup;

import com.limelight.binding.input.ControllerHandler;
import com.limelight.binding.video.MediaCodecDecoderRenderer;
import com.limelight.binding.video.MediaCodecHelper;
import com.limelight.nvstream.NvConnection;
import com.limelight.nvstream.StreamConfiguration;
import com.limelight.nvstream.http.ComputerDetails;
import com.limelight.nvstream.http.NvApp;
import com.limelight.preferences.PreferenceConfiguration;
import com.limelight.ui.CompositorHeartbeat;
import com.limelight.ui.StreamView;

import org.junit.After;
import org.junit.Test;
import org.junit.runner.RunWith;
import org.robolectric.Robolectric;
import org.robolectric.RuntimeEnvironment;
import org.robolectric.annotation.Config;
import org.robolectric.util.ReflectionHelpers;

import java.util.concurrent.TimeUnit;

import static org.junit.Assert.*;
import static org.robolectric.Shadows.shadowOf;

/**
 * Automatic TV compositor keepalive in the stream: the dot runs in the window that holds the video while
 * keepalive is active during a stream, and stops on pause, at the stream's end and with the screen;
 * picture-in-picture and an inactive keepalive have none.
 */
@RunWith(org.robolectric.RobolectricTestRunner.class)
@Config(sdk = 29, application = Application.class,
        shadows = PcViewLifecycleTest.NoNativeMoonBridge.class,
        instrumentedPackages = "com.limelight.nvstream.jni")
public class GameTvDisplayCompatibilityTest {
    @After
    public void clear() {
        PreferenceManager.getDefaultSharedPreferences(RuntimeEnvironment.getApplication()).edit().clear().commit();
    }

    /** Runs in place of the connection's own start. */
    private Runnable atConnect = () -> {};

    /** A stream screen whose stream is connecting; the start is the caller's. */
    private Game connecting() {
        Game game = Robolectric.buildActivity(Game.class).get();
        game.setTheme(R.style.StreamTheme);
        game.setContentView(R.layout.activity_game);
        StreamView stream = game.findViewById(R.id.surfaceView);
        game.streamView = stream;
        game.renderView = stream;
        game.prefConfig = PreferenceConfiguration.readPreferences(game);
        NvApp app = new NvApp("Desktop", 73, false);
        ReflectionHelpers.setField(game, "app", app);
        NvConnection conn = new NvConnection(null, new ComputerDetails.AddressTuple("192.0.2.1", 47989),
                47984, "test", new StreamConfiguration.Builder().setApp(app).build(), null, null) {
            @Override public synchronized void start(com.limelight.nvstream.av.audio.AudioRenderer audio,
                    com.limelight.nvstream.av.video.VideoDecoderRenderer video,
                    com.limelight.nvstream.NvConnectionListener listener, Runnable beforeConnect) {
                atConnect.run();
            }
            @Override public void stop() {}
        };
        ReflectionHelpers.setField(game, "conn", conn);
        // The start announces the controllers again, of which this screen has none, and starts the
        // bitrate from the decoder's format. No Shield controller service answers here.
        shadowOf(game.getApplication()).declareComponentUnbindable(
                new ComponentName("com.nvidia.blakepairing", "com.nvidia.blakepairing.AccessoryService"));
        game.controllerHandler = new ControllerHandler(game, conn, game, game.prefConfig) {
            @Override public synchronized void resendControllerArrivals() {}
        };
        ReflectionHelpers.setStaticField(MediaCodecHelper.class, "initialized", true);
        game.decoderRenderer = new MediaCodecDecoderRenderer(game, game.prefConfig, null, 0, false, false, "", null);
        // As on a real start, the screen is resumed before the stream connects.
        game.foreground = true;
        game.videoOutput.updateCompositorHeartbeat();
        assertNull("nothing before the stream", game.videoOutput.compositorHeartbeat);
        return game;
    }

    /** The real start: GameConnection.connectionStarted, as the engine calls it. Whatever it throws fails the test. */
    private static void start(Game game) {
        game.connecting = true;
        game.streamConnection.connectionStarted();
        assertFalse("the start ran past its checks", game.connecting);
        shadowOf(Looper.getMainLooper()).idle();
    }

    private Game streaming(boolean keepaliveOn) {
        Game game = connecting();
        start(game);
        assertTrue(game.connected);
        if (keepaliveOn) {
            game.videoOutput.surfaceControlKeepaliveTried = true;
            game.videoOutput.setAutoCompositorKeepalive(true);
            shadowOf(Looper.getMainLooper()).idle();
        }
        return game;
    }

    private static void idle(long ms) {
        shadowOf(Looper.getMainLooper()).idleFor(ms, TimeUnit.MILLISECONDS);
    }

    private static int color(View dot) {
        return ((ColorDrawable) dot.getBackground()).getColor();
    }

    private static View dot(Game game) {
        CompositorHeartbeat heartbeat = game.videoOutput.compositorHeartbeat;
        return heartbeat == null ? null : heartbeat.dot();
    }

    @Test
    public void cpuWarmupFollowsVisiblePlaybackIndependentlyOfCompositorPulses() {
        org.junit.Assume.assumeTrue(Runtime.getRuntime().availableProcessors() >= 2);
        Game game = connecting();
        // On Android 10 ContextCompat uses the signature permission in the merged manifest.
        shadowOf(game.getApplication()).grantPermissions(
                game.getPackageName() + ".DYNAMIC_RECEIVER_NOT_EXPORTED_PERMISSION");
        game.prefConfig.decoderCpuWarmup = "light";
        try {
            start(game);
            Object warmup = ReflectionHelpers.getField(game.videoOutput, "decoderWarmup");
            Object session = ReflectionHelpers.getField(warmup, "session");
            assertFalse("waiting for video", ReflectionHelpers.getField(session, "active"));
            game.surfaceCreated = true;
            game.videoOutput.updatePlaybackState();
            assertTrue("visible stream", ReflectionHelpers.getField(session, "active"));
            game.lifecycle.onScreenOff();
            game.videoOutput.pulseCompositorKeepalive(100);
            assertFalse("screen off", ReflectionHelpers.getField(session, "active"));
            game.lifecycle.onUserPresent();
            assertTrue("unlocked", ReflectionHelpers.getField(session, "active"));
            game.onPause();
            assertFalse("paused", ReflectionHelpers.getField(session, "active"));
            game.onResume();
            assertTrue("resumed", ReflectionHelpers.getField(session, "active"));
            game.enterPictureInPictureMode(new android.app.PictureInPictureParams.Builder().build());
            game.videoOutput.updatePlaybackState();
            assertFalse("picture in picture", ReflectionHelpers.getField(session, "active"));
            game.streamConnection.stopConnection();
            assertNull(ReflectionHelpers.getField(game.videoOutput, "decoderWarmup"));
        } finally {
            game.videoOutput.stopDecoderWarmup();
        }
    }

    @Test
    public void onTheDotShowsOverTheVideoAndAlternatesEvery100Ms() {
        Game game = streaming(true);
        View dot = dot(game);
        assertNotNull("running during the stream", dot);
        assertSame("in the window that holds the video", game.renderView.getParent(), dot.getParent());
        assertEquals(View.VISIBLE, dot.getVisibility());
        int first = color(dot);
        assertEquals("escalated keepalive must use opaque VIEW_BLACK phase 1",
                CompositorHeartbeat.COLOR_PHASE_ONE, first);
        idle(CompositorHeartbeat.INTERVAL_MS);
        int second = color(dot);
        assertEquals("escalated keepalive must alternate to opaque VIEW_BLACK phase 2",
                CompositorHeartbeat.COLOR_PHASE_TWO, second);
        idle(CompositorHeartbeat.INTERVAL_MS);
        assertEquals(first, color(dot));
        assertFalse(dot.isFocusable());
        assertFalse(dot.isClickable());
        assertEquals(View.IMPORTANT_FOR_ACCESSIBILITY_NO, dot.getImportantForAccessibility());
    }

    @Test
    public void pauseStopsAndRemovesItAndResumeKeepsUnlockedKeepaliveCleared() {
        Game game = streaming(true);
        View dot = dot(game);
        game.onPause();
        assertNull(game.videoOutput.compositorHeartbeat);
        assertEquals(View.GONE, dot.getVisibility());
        shadowOf(Looper.getMainLooper()).idle();
        assertNull("gone on pause", dot.getParent());
        int paused = color(dot);
        idle(300);
        assertEquals("no tick while paused", paused, color(dot));
        game.onResume();
        assertNull("unlocked keepalive stays off after pause until re-triggered", game.videoOutput.compositorHeartbeat);
        game.videoOutput.setAutoCompositorKeepalive(true);
        shadowOf(Looper.getMainLooper()).idle();
        assertNotNull("back when auto keepalive re-engages", dot(game));
    }

    /** Home's card says to choose a game to play it: they have. */
    @Test
    public void theFirstStreamPutsTheEverythingIsReadyCardAway() {
        Application app = RuntimeEnvironment.getApplication();
        com.limelight.console.SetupCard.show(app, "tower");
        Game game = connecting();
        assertTrue("a start that fails leaves it", app.getSharedPreferences("home_setup_card", 0).contains("host"));
        start(game);
        assertFalse(app.getSharedPreferences("home_setup_card", 0).contains("host"));
    }

    @Test
    public void inPictureInPictureThereIsNoDot() {
        Game game = connecting();
        game.enterPictureInPictureMode(new android.app.PictureInPictureParams.Builder().build());
        assertTrue(game.isInPictureInPictureMode());
        start(game);
        assertTrue(game.connected);
        game.videoOutput.setAutoCompositorKeepalive(true);
        shadowOf(Looper.getMainLooper()).idle();
        assertNull("not while the stream is in picture-in-picture", game.videoOutput.compositorHeartbeat);
        game.videoOutput.updateCompositorHeartbeat();
        assertNull(game.videoOutput.compositorHeartbeat);
    }

    @Test
    public void offOnATvThereIsNoDot() {
        shadowOf(RuntimeEnvironment.getApplication().getPackageManager())
                .setSystemFeature(android.content.pm.PackageManager.FEATURE_LEANBACK, true);
        Game game = connecting();
        ViewGroup window = (ViewGroup) game.renderView.getParent();
        int children = window.getChildCount();
        start(game);
        assertTrue(game.connected);
        assertNull(game.videoOutput.compositorHeartbeat);
        idle(300);
        assertEquals(children, window.getChildCount());
    }

    @Test
    public void theStreamsEndStopsAndRemovesIt() {
        Game game = streaming(true);
        View dot = dot(game);
        ReflectionHelpers.callInstanceMethod(game.streamConnection, "stopConnection");
        assertNull(game.videoOutput.compositorHeartbeat);
        assertEquals(View.GONE, dot.getVisibility());
        shadowOf(Looper.getMainLooper()).idle();
        assertNull("gone at the stream's end", dot.getParent());
        int ended = color(dot);
        idle(300);
        assertEquals(ended, color(dot));
    }

    @Test
    public void nothingIsLeftWhenTheScreenGoes() {
        Game game = streaming(true);
        View dot = dot(game);
        game.onDestroy();
        assertNull(game.videoOutput.compositorHeartbeat);
        assertEquals(View.GONE, dot.getVisibility());
        shadowOf(Looper.getMainLooper()).idle();
        assertNull(dot.getParent());
    }

    @Test
    public void offThereIsNoDotAndNoTicking() {
        Game game = connecting();
        ViewGroup window = (ViewGroup) game.renderView.getParent();
        int children = window.getChildCount();
        start(game);
        assertNull(game.videoOutput.compositorHeartbeat);
        idle(300);
        assertEquals(children, window.getChildCount());
        assertNull(game.videoOutput.compositorHeartbeat);
    }

    @Test
    public void autoPulseShowsBrieflyAndAutoKeepaliveHoldsUntilStopped() {
        Game game = connecting();
        start(game);
        assertNull(game.videoOutput.compositorHeartbeat);

        game.videoOutput.pulseCompositorKeepalive(500L);
        shadowOf(Looper.getMainLooper()).idle();
        assertNotNull("500 ms pulse starts keepalive", dot(game));
        idle(500);
        assertNull("pulse clears after 500 ms", game.videoOutput.compositorHeartbeat);

        game.videoOutput.setAutoCompositorKeepalive(true);
        shadowOf(Looper.getMainLooper()).idle();
        assertNotNull("auto keepalive holds on", dot(game));
        idle(2000);
        assertNotNull("auto keepalive stays active beyond pulse duration", dot(game));

        game.videoOutput.setAutoCompositorKeepalive(false);
        shadowOf(Looper.getMainLooper()).idle();
        assertNull("auto keepalive stops cleanly", game.videoOutput.compositorHeartbeat);
    }

    @Test
    public void surfaceViewTargetWaitsForSurfaceCreatedAndStopsOnDestroy() {
        Game game = connecting();
        game.streamView.initializeSurface();
        assertFalse(game.surfaceCreated);
        start(game);
        game.videoOutput.setAutoCompositorKeepalive(true);
        shadowOf(Looper.getMainLooper()).idle();
        assertNull("must wait until SurfaceView surfaceCreated before attaching keepalive",
                game.videoOutput.compositorHeartbeat);

        game.surfaceCreated = true;
        game.videoOutput.setAutoCompositorKeepalive(true);
        shadowOf(Looper.getMainLooper()).idle();
        assertNotNull("keepalive starts once surfaceCreated is true", game.videoOutput.compositorHeartbeat);
        assertTrue(game.videoOutput.compositorHeartbeat.running());

        game.surfaceCreated = false;
        game.videoOutput.updateCompositorHeartbeat();
        assertNull("keepalive stops cleanly when SurfaceView surface destroys",
                game.videoOutput.compositorHeartbeat);
    }

    @Test
    public void surfaceViewWaitsForSurfaceCreatedAndPauseClearsUnlockedAutoKeepalive() {
        Game game = connecting();
        game.streamView.initializeSurface();
        start(game);
        game.videoOutput.setAutoCompositorKeepalive(true);
        shadowOf(Looper.getMainLooper()).idle();
        assertNull("SurfaceView must wait until surfaceCreated is true",
                game.videoOutput.compositorHeartbeat);

        game.surfaceCreated = true;
        game.videoOutput.setAutoCompositorKeepalive(true);
        shadowOf(Looper.getMainLooper()).idle();
        assertNotNull(game.videoOutput.compositorHeartbeat);

        game.surfaceCreated = false;
        game.videoOutput.updateCompositorHeartbeat();
        assertNull(game.videoOutput.compositorHeartbeat);

        game.surfaceCreated = true;
        game.videoOutput.setAutoCompositorKeepalive(true);
        shadowOf(Looper.getMainLooper()).idle();
        assertNotNull(game.videoOutput.compositorHeartbeat);

        game.onPause();
        assertNull("pause clears unlocked keepalive synchronously", game.videoOutput.compositorHeartbeat);
        assertFalse("pause resets surfaceControlKeepaliveTried for unlocked probe",
                game.videoOutput.surfaceControlKeepaliveTried);
        game.onResume();
        assertNull("unlocked keepalive does not resume after pause", game.videoOutput.compositorHeartbeat);

        // Next Stage 2 probe after pause/resume must still try the silent stream keepalive first.
        game.videoOutput.setAutoCompositorKeepalive(true);
        shadowOf(Looper.getMainLooper()).idle();
        assertFalse("pause must not cause premature escalation to 100 ms View fallback",
                game.videoOutput.autoCompositorViewFallback);
    }

    @Test
    public void aTvWithMediaTeksDisplaySoftwareKeepsTheLayerFromTheStreamsStartToItsEnd() {
        String hardware = android.os.Build.HARDWARE, maker = android.os.Build.MANUFACTURER;
        try {
            for (String device : new String[] {"mt5896 TCL", "mt5896 Hisense", "mtktv Hisense", "mtktv TCL",
                    "mt5895 Sony", "mt9653 Xiaomi", "mt8696 Amazon", "mt6991 Xiaomi", "amlogic TCL"}) {
                for (boolean tv : new boolean[] {true, false}) {
                    org.robolectric.shadows.ShadowBuild.setHardware(device.split(" ")[0]);
                    org.robolectric.shadows.ShadowBuild.setManufacturer(device.split(" ")[1]);
                    shadowOf(RuntimeEnvironment.getApplication().getPackageManager())
                            .setSystemFeature(android.content.pm.PackageManager.FEATURE_LEANBACK, tv);
                    Game game = connecting();
                    start(game);
                    boolean kept = tv && (device.startsWith("mt5896 ") || device.startsWith("mtktv "));
                    assertEquals(device + " tv " + tv, kept, game.videoOutput.compositorHeartbeat != null);
                    assertEquals(device + " tv " + tv, kept, !game.videoOutput.steadyLayerSummary().isEmpty());
                    if (!kept) continue;
                    assertTrue(game.videoOutput.steadyLayerSummary().contains("for the whole stream"));
                    CompositorHeartbeat layer = game.videoOutput.compositorHeartbeat;

                    // A decoder set up anew, a changed display and the watch's own verdicts leave it alone.
                    game.decoderRenderer.resetCompositorWatchWindow();
                    idle(12_000);
                    assertSame(layer, game.videoOutput.compositorHeartbeat);
                    game.videoOutput.setAutoCompositorKeepalive(true);
                    game.videoOutput.setAutoCompositorKeepalive(false);
                    game.videoOutput.setAutoCompositorKeepalive(true);
                    game.videoOutput.clearAutoCompositorKeepalive();
                    shadowOf(Looper.getMainLooper()).idle();
                    assertSame("never swapped for the opaque dot", layer, game.videoOutput.compositorHeartbeat);
                    assertTrue(layer.running());

                    game.onPause();
                    assertNull(game.videoOutput.compositorHeartbeat);
                    game.onResume();
                    assertNotNull("back with the picture", game.videoOutput.compositorHeartbeat);
                    // Set where the video surface comes up, which this screen never gets to.
                    game.attemptedConnection = true;
                    ReflectionHelpers.callInstanceMethod(game.streamConnection, "stopConnection");
                    assertTrue("frames stop before the layer goes",
                            (boolean) ReflectionHelpers.getField(game.decoderRenderer, "stopping"));
                    assertNull(game.videoOutput.compositorHeartbeat);
                }
            }
        } finally {
            org.robolectric.shadows.ShadowBuild.setHardware(hardware);
            org.robolectric.shadows.ShadowBuild.setManufacturer(maker);
        }
    }

    @Test
    public void fixedTclFirmwareLeavesTheStartupLayerOffAndUnreadableKeepsIt() {
        String hardware = android.os.Build.HARDWARE, maker = android.os.Build.MANUFACTURER;
        try {
            org.robolectric.shadows.ShadowBuild.setManufacturer("TCL");
            shadowOf(RuntimeEnvironment.getApplication().getPackageManager())
                    .setSystemFeature(android.content.pm.PackageManager.FEATURE_LEANBACK, true);
            String[][] cases = {
                    {"V8-T653T01-LF1V655", "false"},
                    {"V8-T653T02-LF1V339", "false"},
                    {"V8-T653T01-LF1V643", "true"},
                    {"V8-T653T02-LF1V333", "true"},
                    {"", "true"},
                    {"V8-T653T01-unknown", "true"},
            };
            for (String hw : new String[] {"mt5896", "mtktv"}) {
                org.robolectric.shadows.ShadowBuild.setHardware(hw);
                for (String[] c : cases) {
                    org.robolectric.shadows.ShadowSystemProperties.override("persist.software.version_id", c[0]);
                    Game game = connecting();
                    start(game);
                    boolean kept = Boolean.parseBoolean(c[1]);
                    String tv = hw + " firmware '" + c[0] + "'";
                    assertEquals(tv, kept, game.videoOutput.keepsLayerOverVideo());
                    assertEquals(tv, kept, game.videoOutput.compositorHeartbeat != null);
                    assertEquals(tv, kept, !game.videoOutput.steadyLayerSummary().isEmpty());
                }
            }
        } finally {
            org.robolectric.shadows.ShadowBuild.setHardware(hardware);
            org.robolectric.shadows.ShadowBuild.setManufacturer(maker);
            org.robolectric.shadows.ShadowSystemProperties.reset();
        }
    }

    @Test
    public void theLayerOfATclTvFollowsItsSurfaceAndNeverTheWatch() {
        String hardware = android.os.Build.HARDWARE, maker = android.os.Build.MANUFACTURER;
        try {
            org.robolectric.shadows.ShadowBuild.setHardware("mt5896");
            org.robolectric.shadows.ShadowBuild.setManufacturer("TCL");
            shadowOf(RuntimeEnvironment.getApplication().getPackageManager())
                    .setSystemFeature(android.content.pm.PackageManager.FEATURE_LEANBACK, true);
            Game game = connecting();
            game.streamView.initializeSurface();
            game.surfaceCreated = true;
            surfaceControl(game, true);
            // Two recoveries on record: the watch would start its own trial with this stream.
            game.tombstonePrefs = game.getSharedPreferences("DecoderTombstone", 0);
            ReflectionHelpers.setField(game.decoderRenderer, "activeDecoderName", "c2.test.hevc");
            ReflectionHelpers.setField((Object) ReflectionHelpers.getField(game.decoderRenderer, "session"),
                    "frameRenderedListenerSet", true);
            GameVideoRefresh refresh = game.videoOutput.refresh;
            game.connected = true;
            String target = ReflectionHelpers.callInstanceMethod(refresh, "tvCompositorTarget");
            game.connected = false;
            assertNotNull("this output can have a record", target);
            long now = System.currentTimeMillis();
            TvCompositorHistory.recordRecovery(game.tombstonePrefs, target, now - 2);
            TvCompositorHistory.recordRecovery(game.tombstonePrefs, target, now - 1);

            start(game);
            CompositorHeartbeat layer = game.videoOutput.compositorHeartbeat;
            assertTrue("the transparent layer, not a view", layer.usesSurfaceControl());
            assertFalse("no trial beside it", ReflectionHelpers.<Boolean>getField(refresh, "rememberedProbe"));
            assertFalse(game.videoOutput.autoCompositorKeepalive);

            // Its surface goes and comes back, without the screen being told: the once-a-second look finds it.
            surfaceControl(game, false);
            idle(1_100);
            CompositorHeartbeat meanwhile = game.videoOutput.compositorHeartbeat;
            assertNotSame(layer, meanwhile);
            assertFalse(layer.running());
            assertFalse("nothing to hang the layer on", meanwhile.usesSurfaceControl());
            surfaceControl(game, true);
            idle(1_100);
            CompositorHeartbeat again = game.videoOutput.compositorHeartbeat;
            assertTrue("back on the new surface", again.usesSurfaceControl());
            assertFalse(meanwhile.running());

            // The same with the callbacks a real loss brings.
            game.surfaceCreated = false;
            game.videoOutput.updatePlaybackState();
            assertNull(game.videoOutput.compositorHeartbeat);
            assertTrue(game.videoOutput.steadyLayerSummary().contains("no layer"));
            game.surfaceCreated = true;
            game.videoOutput.updatePlaybackState();
            assertTrue(game.videoOutput.compositorHeartbeat.usesSurfaceControl());
            assertTrue("the record stays as it was", TvCompositorHistory.proven(game.tombstonePrefs, target, now));
            ReflectionHelpers.callInstanceMethod(game.streamConnection, "stopConnection");
            assertNull(game.videoOutput.compositorHeartbeat);
        } finally {
            org.robolectric.shadows.ShadowBuild.setHardware(hardware);
            org.robolectric.shadows.ShadowBuild.setManufacturer(maker);
        }
    }

    /** nightjar#379: smooth in one stream and juddery in the next, with a layer that came six seconds late. */
    @Test
    public void aMediaTekTvStartsWithTheLayerAtAnyFrameRateAndTheReportSaysWhatTheWatchSaw() {
        String hardware = android.os.Build.HARDWARE;
        try {
            org.robolectric.shadows.ShadowBuild.setHardware("mtktv");
            for (int fps : new int[] {60, 90}) {
                Game game = onATv(fps * 1000, PreferenceConfiguration.FRAME_PACING_MIN_LATENCY);
                start(game);
                CompositorHeartbeat layer = game.videoOutput.compositorHeartbeat;
                assertTrue(fps + " fps, before the first look of the watch", layer.usesSurfaceControl());

                com.limelight.binding.video.CompositorWatch watch =
                        ReflectionHelpers.getField(game.decoderRenderer, "compositorWatch");
                long begun = System.nanoTime();
                watch.poll(begun, false, false);
                long judged = begun + TimeUnit.SECONDS.toNanos(4);
                watch.poll(judged, false, false);
                for (int i = 1; i <= fps; i++) {
                    long at = judged + TimeUnit.SECONDS.toNanos(1) * i / fps;
                    watch.onReleased(at, true);
                    if (i % 2 == 0) watch.onRendered(at, at + 1);
                }
                assertEquals("it asks for nothing", com.limelight.binding.video.CompositorWatch.ACTION_NONE,
                        watch.poll(judged + TimeUnit.SECONDS.toNanos(1), false, false));
                String seen = watch.takeEvent();
                assertNotNull(seen);
                assertTrue(seen, seen.contains("on from the start (rendered=" + fps / 2 + "/" + fps));
                idle(2_000);
                assertSame(layer, game.videoOutput.compositorHeartbeat);
                ReflectionHelpers.callInstanceMethod(game.streamConnection, "stopConnection");
            }
        } finally {
            org.robolectric.shadows.ShadowBuild.setHardware(hardware);
        }
    }

    /**
     * The first pictures decode before the sound and the input are up, and a reconnect's held picture goes with the
     * first one shown: the layer must be there before the connection starts. No other TV gets one that early.
     */
    @Test
    public void aMediaTekTvHasTheLayerBeforeTheConnectionStartsAndKeepsThatOne() {
        String hardware = android.os.Build.HARDWARE;
        try {
            for (String hw : new String[] {"mtktv", "mt5895", "amlogic"}) {
                for (boolean reconnect : new boolean[] {false, true}) {
                    String what = hw + " reconnect " + reconnect;
                    boolean steady = hw.equals("mtktv");
                    org.robolectric.shadows.ShadowBuild.setHardware(hw);
                    Game game = onATv(60_000, PreferenceConfiguration.FRAME_PACING_MIN_LATENCY);
                    game.prefConfig.muteAudio = true;
                    if (reconnect) {
                        game.getIntent().putExtra("RecoveryAttempts", 1);
                        game.recoveryStartedAt = android.os.SystemClock.elapsedRealtime();
                    }
                    ViewGroup window = (ViewGroup) game.renderView.getParent();
                    int views = window.getChildCount();
                    CompositorHeartbeat[] before = {null};
                    int[] starts = {0};
                    atConnect = () -> {
                        starts[0]++;
                        before[0] = game.videoOutput.compositorHeartbeat;
                    };

                    game.surfaceCreated = false;
                    game.surfaceChanged(null, 0, 1920, 1080);
                    assertEquals(what + ", no surface yet", 0, starts[0]);
                    assertNull(what, game.videoOutput.compositorHeartbeat);

                    game.surfaceCreated = true;
                    game.surfaceChanged(null, 0, 1920, 1080);
                    assertEquals(what, 1, starts[0]);
                    assertTrue(what, game.connecting && !game.connected);
                    assertEquals(what, steady, before[0] != null);
                    if (steady) {
                        assertTrue(what, before[0].running() && before[0].usesSurfaceControl());
                        assertEquals("nothing in the window, so the connecting screen keeps its focus and look",
                                views, window.getChildCount());
                    }
                    if (reconnect) {
                        // Paused, a reconnect ends when the player is back.
                        game.videoOutput.updatePlaybackState();
                    } else {
                        game.onPause();
                        assertNull(what, game.videoOutput.compositorHeartbeat);
                        game.onResume();
                    }
                    CompositorHeartbeat connecting = game.videoOutput.compositorHeartbeat;
                    assertEquals(what, steady, connecting != null);

                    game.streamConnection.connectionStarted();
                    shadowOf(Looper.getMainLooper()).idle();
                    assertTrue(what, game.connected);
                    assertSame(what + ", the same one goes on", connecting, game.videoOutput.compositorHeartbeat);
                    game.streamConnection.stopConnection();
                    assertNull(what, game.videoOutput.compositorHeartbeat);
                }
            }
        } finally {
            org.robolectric.shadows.ShadowBuild.setHardware(hardware);
        }
    }

    /** A start that fails, is cancelled or gives up never reaches connectionStarted; all of them end here. */
    @Test
    public void aStartThatDoesNotSucceedTakesTheLayerAway() {
        String hardware = android.os.Build.HARDWARE;
        try {
            org.robolectric.shadows.ShadowBuild.setHardware("mtktv");
            Game game = onATv(60_000, PreferenceConfiguration.FRAME_PACING_MIN_LATENCY);
            game.prefConfig.muteAudio = true;
            game.surfaceChanged(null, 0, 1920, 1080);
            CompositorHeartbeat layer = game.videoOutput.compositorHeartbeat;
            assertTrue("while it connects", layer.running());
            game.streamConnection.stopConnection();
            assertTrue("pictures stop before the layer goes",
                    (boolean) ReflectionHelpers.getField(game.decoderRenderer, "stopping"));
            assertFalse(layer.running());
            assertNull(game.videoOutput.compositorHeartbeat);
            game.videoOutput.updatePlaybackState();
            assertNull("and stays away", game.videoOutput.compositorHeartbeat);
        } finally {
            org.robolectric.shadows.ShadowBuild.setHardware(hardware);
        }
    }

    /** Robolectric draws nothing, so a SurfaceView never gets its layer by itself. */
    private static void surfaceControl(Game game, boolean there) {
        ReflectionHelpers.setField(android.view.SurfaceView.class, game.streamView.getSurfaceView(), "mSurfaceControl",
                there ? new android.view.SurfaceControl.Builder().setName("video").build() : null);
    }

    /** A TV that reports 60 Hz, its video surface there, and a decoder that reports its pictures. */
    private Game onATv(int fpsMilliHz, int framePacing) {
        shadowOf(RuntimeEnvironment.getApplication().getPackageManager())
                .setSystemFeature(android.content.pm.PackageManager.FEATURE_LEANBACK, true);
        Game game = connecting();
        game.streamView.initializeSurface();
        game.surfaceCreated = true;
        surfaceControl(game, true);
        game.tombstonePrefs = game.getSharedPreferences("DecoderTombstone", 0);
        game.prefConfig.framePacing = framePacing;
        ReflectionHelpers.setField(game.decoderRenderer, "activeDecoderName", "c2.test.hevc");
        ReflectionHelpers.setField(game.decoderRenderer, "streamFrameRateMilliHz", fpsMilliHz);
        ReflectionHelpers.setField(game.decoderRenderer, "vsyncIntervalNs", 16_666_667L);
        ReflectionHelpers.setField((Object) ReflectionHelpers.getField(game.decoderRenderer, "session"),
                "frameRenderedListenerSet", true);
        return game;
    }

    private static String target(Game game) {
        boolean connected = game.connected;
        game.connected = true;
        String target = ReflectionHelpers.callInstanceMethod(game.videoOutput.refresh, "tvCompositorTarget");
        game.connected = connected;
        return target;
    }

    /** nightjar#379: a TV that reports 60 Hz and shows 90 had every stream begin without the layer. */
    @Test
    public void evidenceFromTwoStreamsStartsTheNextWithTheLayerAtAnyFrameRateAndPacing() {
        long now = System.currentTimeMillis();
        int[] pacings = {PreferenceConfiguration.FRAME_PACING_MIN_LATENCY, PreferenceConfiguration.FRAME_PACING_BALANCED};
        for (int next : new int[] {60_000, 90_000}) {
            Game first = onATv(90_000, pacings[0]);
            TvCompositorHistory.recordRecovery(first.tombstonePrefs, target(first), now - 2);
            Game once = onATv(next, pacings[1]);
            assertFalse("one stream is no evidence",
                    TvCompositorHistory.proven(once.tombstonePrefs, target(once), now));
            TvCompositorHistory.recordRecovery(once.tombstonePrefs, target(onATv(60_000, pacings[1])), now - 1);

            Game game = onATv(next, pacings[1]);
            start(game);
            GameVideoRefresh refresh = game.videoOutput.refresh;
            assertTrue(next + " starts with it", ReflectionHelpers.<Boolean>getField(refresh, "rememberedProbe"));
            assertTrue(game.videoOutput.compositorHeartbeat.usesSurfaceControl());

            // Something on the display changed meanwhile: the probe ends, and what was learned stays.
            game.decoderRenderer.resetCompositorWatchWindow();
            ReflectionHelpers.callInstanceMethod(refresh, "checkCompositorWatch");
            assertNull(game.videoOutput.compositorHeartbeat);
            assertFalse(ReflectionHelpers.<Boolean>getField(refresh, "rememberedProbe"));
            assertTrue("cut short, not failed", TvCompositorHistory.proven(game.tombstonePrefs, target(game), now));
            TvCompositorHistory.forget(game.tombstonePrefs, target(game));
        }
    }

    /** The PC may show a still picture for the whole probe: only a layer that failed with pictures loses its record. */
    @Test
    public void aRememberedLayerThatBringsNoCallbacksForgetsItsRecord() {
        for (int pictures : new int[] {0, 60}) {
            Game game = onATv(90_000, PreferenceConfiguration.FRAME_PACING_BALANCED);
            start(game);
            String target = target(game);
            long now = System.currentTimeMillis();
            TvCompositorHistory.recordRecovery(game.tombstonePrefs, target, now - 2);
            TvCompositorHistory.recordRecovery(game.tombstonePrefs, target, now - 1);
            com.limelight.binding.video.CompositorWatch watch =
                    ReflectionHelpers.getField(game.decoderRenderer, "compositorWatch");
            long begun = System.nanoTime() - TimeUnit.SECONDS.toNanos(6);
            assertTrue(watch.startRememberedProbe(begun));
            for (int i = 1; i <= pictures; i++) watch.onReleased(begun + TimeUnit.MILLISECONDS.toNanos(16L * i), true);
            watch.poll(begun + TimeUnit.SECONDS.toNanos(1), false, false);
            GameVideoRefresh refresh = game.videoOutput.refresh;
            ReflectionHelpers.setField(refresh, "callbackProbeTarget", target);
            ReflectionHelpers.setField(refresh, "rememberedProbe", true);
            game.videoOutput.setAutoCompositorKeepalive(true);
            assertTrue(game.videoOutput.compositorHeartbeat.usesSurfaceControl());
            ReflectionHelpers.callInstanceMethod(refresh, "checkCompositorWatch");
            assertNull(game.videoOutput.compositorHeartbeat);
            assertEquals(pictures + " pictures", pictures == 0,
                    TvCompositorHistory.proven(game.tombstonePrefs, target, now));
            TvCompositorHistory.forget(game.tombstonePrefs, target);
        }
    }

    /** An app update must not ask for the evidence again, and a mode's number can change by itself. */
    @Test
    public void theRememberedOutputNamesTheFirmwareTheModeAndTheDecoderAndNothingElse() {
        Game game = onATv(90_000, PreferenceConfiguration.FRAME_PACING_BALANCED);
        android.view.Display.Mode mode = game.videoOutput.getVideoDisplay().getMode();
        assertEquals(android.os.Build.FINGERPRINT + "|" + mode.getPhysicalWidth() + "x" + mode.getPhysicalHeight()
                + "@" + mode.getRefreshRate() + "|" + game.decoderRenderer.directCompositorTarget(), target(game));
        assertTrue(game.decoderRenderer.directCompositorTarget().startsWith("c2.test.hevc|8|420|"));
    }

    @Test
    public void rememberedTargetRequiresADirectCallbackListenerAndMatchesTheStream() {
        Game game = connecting();
        MediaCodecDecoderRenderer renderer = game.decoderRenderer;
        ReflectionHelpers.setField(renderer, "activeDecoderName", "c2.test.hevc");
        assertNull(renderer.directCompositorTarget());
        Object session = ReflectionHelpers.getField(renderer, "session");
        ReflectionHelpers.setField(session, "frameRenderedListenerSet", true);
        String hevc = renderer.directCompositorTarget();
        assertNotNull(hevc);
        ReflectionHelpers.setField(renderer, "initialWidth", 1920);
        assertNotEquals(hevc, renderer.directCompositorTarget());
        String fullHd = renderer.directCompositorTarget();
        ReflectionHelpers.setField(renderer, "activeDecoderName", "c2.test.avc");
        String avc = renderer.directCompositorTarget();
        assertNotEquals(fullHd, avc);
        ReflectionHelpers.setField(renderer, "streamFrameRateMilliHz", 120000);
        ReflectionHelpers.setField(renderer, "vsyncIntervalNs", 16_666_667L);
        assertEquals("the same output above the display refresh", avc, renderer.directCompositorTarget());
        ReflectionHelpers.setField(renderer, "videoFormat",
                com.limelight.nvstream.jni.MoonBridge.VIDEO_FORMAT_H265_MAIN10);
        assertNotEquals("10-bit pictures take another way", avc, renderer.directCompositorTarget());
        String tenBit = renderer.directCompositorTarget();
        ReflectionHelpers.setField(renderer, "videoFormat",
                com.limelight.nvstream.jni.MoonBridge.VIDEO_FORMAT_H265_REXT10_444);
        assertNotEquals("and so does full color", tenBit, renderer.directCompositorTarget());
    }

    @Test
    public void failedRememberedLayerClearsItsRecordAndLeavesTheNormalFirstAttemptAvailable() {
        Game game = connecting();
        game.streamView.initializeSurface();
        game.surfaceCreated = true;
        game.tombstonePrefs = game.getSharedPreferences("DecoderTombstone", 0);
        start(game);
        long now = System.currentTimeMillis();
        TvCompositorHistory.recordRecovery(game.tombstonePrefs, "target", now - 2);
        TvCompositorHistory.recordRecovery(game.tombstonePrefs, "target", now - 1);
        assertTrue(TvCompositorHistory.proven(game.tombstonePrefs, "target", now));
        // An unattached SurfaceView cannot sustain a transparent child layer.
        game.videoOutput.setAutoCompositorKeepalive(true);
        GameVideoRefresh refresh = game.videoOutput.refresh;
        ReflectionHelpers.setField(refresh, "callbackProbeTarget", "target");
        ReflectionHelpers.setField(refresh, "rememberedProbe", true);
        ReflectionHelpers.callInstanceMethod(refresh, "checkCompositorWatch");
        assertFalse(TvCompositorHistory.proven(game.tombstonePrefs, "target", now));
        assertNull(game.videoOutput.compositorHeartbeat);
        game.videoOutput.setAutoCompositorKeepalive(true);
        assertFalse(game.videoOutput.autoCompositorViewFallback);
        game.videoOutput.clearAutoCompositorKeepalive();
    }

    @Test
    @SuppressWarnings({"unchecked", "rawtypes"})
    public void stopThenSecondKeepOnEscalatesFromSurfaceControlTo100MsViewBlack() throws Exception {
        Game game = connecting();
        game.streamView.initializeSurface();
        game.surfaceCreated = true;
        start(game);

        // First auto keepalive attempt starts in stream mode (SurfaceControl on Android TV 14+).
        game.videoOutput.setAutoCompositorKeepalive(true);
        shadowOf(Looper.getMainLooper()).idle();
        CompositorHeartbeat first = game.videoOutput.compositorHeartbeat;
        assertNotNull("first auto KeepOn starts keepalive", first);
        assertFalse("first attempt does not start in escalated 100 ms View fallback",
                game.videoOutput.autoCompositorViewFallback);

        // Simulate Android TV 14+ where the first auto keepalive succeeded in SurfaceControl mode.
        Class<?> modeClass = Class.forName("com.limelight.ui.CompositorHeartbeat$Mode");
        Object scMode = Enum.valueOf((Class<Enum>) modeClass, "SURFACE_CONTROL_CLEAR");
        ReflectionHelpers.setField(first, "mode", scMode);
        assertTrue(first.usesSurfaceControl());

        // CompositorWatch emits Stop when SurfaceControl keepalive fails to prevent HWC freezes.
        game.videoOutput.setAutoCompositorKeepalive(false);
        shadowOf(Looper.getMainLooper()).idle();
        assertNull("Stop tears down first keepalive", game.videoOutput.compositorHeartbeat);
        assertTrue("surfaceControlKeepaliveTried must survive setAutoCompositorKeepalive(false)",
                game.videoOutput.surfaceControlKeepaliveTried);

        // Second KeepOn retry must escalate to the 100 ms opaque 1 dp VIEW_BLACK keepalive.
        game.videoOutput.setAutoCompositorKeepalive(true);
        shadowOf(Looper.getMainLooper()).idle();
        CompositorHeartbeat second = game.videoOutput.compositorHeartbeat;
        assertNotNull("second KeepOn starts escalated keepalive", second);
        assertTrue("second KeepOn sets autoCompositorViewFallback",
                game.videoOutput.autoCompositorViewFallback);
        assertFalse("escalated keepalive must use View fallback instead of SurfaceControl",
                second.usesSurfaceControl());
        ViewGroup holder = (ViewGroup) game.renderView.getParent();
        assertTrue("escalated keepalive must be 100 ms VIEW_BLACK",
                second.matchesStreamTarget(holder, game.renderView.getSurfaceView(), true));
        View escalatedDot = dot(game);
        assertNotNull("escalated View keepalive attaches opaque dot", escalatedDot);
        assertEquals("escalated View keepalive must use opaque VIEW_BLACK phase 1",
                CompositorHeartbeat.COLOR_PHASE_ONE, color(escalatedDot));
        idle(CompositorHeartbeat.INTERVAL_MS);
        assertEquals("escalated View keepalive ticks every 100 ms to VIEW_BLACK phase 2",
                CompositorHeartbeat.COLOR_PHASE_TWO, color(escalatedDot));

        // Full session clear resets escalation state for the next stream.
        game.videoOutput.clearAutoCompositorKeepalive();
        shadowOf(Looper.getMainLooper()).idle();
        assertNull(game.videoOutput.compositorHeartbeat);
        assertFalse(game.videoOutput.surfaceControlKeepaliveTried);
        assertFalse(game.videoOutput.autoCompositorViewFallback);
    }

    @Test
    public void debugCompositorPropertyForcesOffSc10AndView10() {
        try {
            org.robolectric.shadows.ShadowSystemProperties.override("debug.nightjar.compositor", "off");
            Game offGame = streaming(false);
            offGame.videoOutput.setAutoCompositorKeepalive(true);
            shadowOf(Looper.getMainLooper()).idle();
            assertEquals("off", offGame.videoOutput.compositorDebugMode());
            assertNull("debug.nightjar.compositor=off must suppress keepalive",
                    offGame.videoOutput.compositorHeartbeat);

            org.robolectric.shadows.ShadowSystemProperties.override("debug.nightjar.compositor", "sc10");
            Game sc10Game = streaming(false);
            sc10Game.videoOutput.updateCompositorHeartbeat();
            shadowOf(Looper.getMainLooper()).idle();
            assertEquals("sc10", sc10Game.videoOutput.compositorDebugMode());
            assertNotNull(sc10Game.videoOutput.compositorHeartbeat);
            assertTrue(sc10Game.videoOutput.compositorHeartbeat.describe().contains("100 ms"));

            org.robolectric.shadows.ShadowSystemProperties.override("debug.nightjar.compositor", "view10");
            Game view10Game = streaming(false);
            view10Game.videoOutput.updateCompositorHeartbeat();
            shadowOf(Looper.getMainLooper()).idle();
            assertEquals("view10", view10Game.videoOutput.compositorDebugMode());
            assertNotNull(view10Game.videoOutput.compositorHeartbeat);
            assertTrue(view10Game.videoOutput.compositorHeartbeat.describe().startsWith("view_black"));
            assertTrue(view10Game.videoOutput.compositorHeartbeat.describe().contains("100 ms"));
        } finally {
            org.robolectric.shadows.ShadowSystemProperties.reset();
        }
    }
}

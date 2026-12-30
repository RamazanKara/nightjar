package com.limelight;

import android.app.Application;
import android.media.MediaFormat;

import com.limelight.binding.video.MediaCodecDecoderRenderer;
import com.limelight.binding.video.MediaCodecHelper;
import com.limelight.binding.video.ReconfigureLimitsTest;
import com.limelight.nvstream.jni.MoonBridge;
import com.limelight.preferences.PreferenceConfiguration;
import com.limelight.ui.StreamOrientation;

import org.junit.Before;
import org.junit.Test;
import org.junit.runner.RunWith;
import org.robolectric.Robolectric;
import org.robolectric.RobolectricTestRunner;
import org.robolectric.annotation.Config;
import org.robolectric.annotation.Implementation;
import org.robolectric.annotation.Implements;
import org.robolectric.shadows.ShadowLooper;
import org.robolectric.util.ReflectionHelpers;

import java.util.ArrayList;
import java.util.List;
import java.util.concurrent.TimeUnit;

import static org.junit.Assert.*;

@RunWith(RobolectricTestRunner.class)
@Config(sdk = 29, application = Application.class, shadows = GameRotateReconfigureTest.ReconfigureBridge.class,
        instrumentedPackages = "com.limelight.nvstream.jni", qualifiers = "w800dp-h400dp-land")
public class GameRotateReconfigureTest {
    @Before public void reset() {
        ReconfigureBridge.requests.clear();
    }

    private static Game connectedRotateStream(int launchWidth, int launchHeight) {
        Game activity = Robolectric.buildActivity(Game.class).get();
        PreferenceConfiguration prefs = new PreferenceConfiguration();
        prefs.videoFormat = PreferenceConfiguration.FormatOption.AUTO;
        prefs.fps = 60;
        prefs.width = launchWidth;
        prefs.height = launchHeight;
        ReflectionHelpers.setStaticField(MediaCodecHelper.class, "initialized", true);
        ReflectionHelpers.setField(activity, "prefConfig", prefs);
        ReflectionHelpers.setField(activity, "decoderRenderer", new Renderer(activity, prefs, launchWidth, launchHeight));
        ReflectionHelpers.setField(activity, "streamOrientation", StreamOrientation.ROTATE);
        ReflectionHelpers.setField(activity, "hostShapesStream", true);
        ReflectionHelpers.setField(activity.videoOutput, "launchWidth", launchWidth);
        ReflectionHelpers.setField(activity.videoOutput, "launchHeight", launchHeight);
        ReflectionHelpers.setField(activity, "streamFps", 60);
        ReflectionHelpers.setField(activity, "connected", true);
        return activity;
    }

    @Test
    public void aTurnBeforeTheConnectionFinishedIsCorrectedOnceConnected() {
        // Launched in a portrait window; the phone turned to landscape while the stream connected.
        Game activity = connectedRotateStream(1080, 1920);
        ReflectionHelpers.callInstanceMethod(activity.videoOutput, "startReconfigureTracking");
        ShadowLooper.idleMainLooper(2, TimeUnit.SECONDS);
        assertEquals(1, ReconfigureBridge.requests.size());
        assertArrayEquals(new int[] {1920, 1080, 60000}, ReconfigureBridge.requests.get(0));

        // Once turned, nothing more is asked.
        ReflectionHelpers.callInstanceMethod(activity.videoOutput, "checkStreamReconfigure");
        assertEquals(1, ReconfigureBridge.requests.size());
    }

    @Test
    public void aStreamThatStartedInTheWindowsShapeAsksForNothing() {
        Game activity = connectedRotateStream(1920, 1080);
        ReflectionHelpers.callInstanceMethod(activity.videoOutput, "startReconfigureTracking");
        ShadowLooper.idleMainLooper(2, TimeUnit.SECONDS);
        assertTrue(ReconfigureBridge.requests.isEmpty());
    }

    @Test
    public void automaticFollowsOnlyAScreenSizedTabletVirtualDisplay() {
        int auto = StreamOrientation.AUTO;
        assertEquals(StreamOrientation.ROTATE, StreamOrientation.forStream(auto, true, true, true, false));
        assertEquals(auto, StreamOrientation.forStream(auto, false, true, true, false));
        assertEquals(auto, StreamOrientation.forStream(auto, true, false, true, false));
        assertEquals(auto, StreamOrientation.forStream(auto, true, true, false, false));
        assertEquals(auto, StreamOrientation.forStream(auto, true, true, true, true));
    }

    @Test
    public void onlyOneResumeForARealTurnThatCannotResize() {
        Game game = connectedRotateStream(1080, 1920);
        game.foreground = true;
        game.app = new com.limelight.nvstream.http.NvApp("Game", 42, false);
        game.prefConfig.resolutionFollowsScreen = true;
        game.reconfigureRequester.start(1080, 1920, 60000, 1080, 1920, 60000);
        GameVideoReconfigure check = new GameVideoReconfigure(game, game.videoOutput);
        assertFalse(check.takeRotationResume(false, true));
        check.noteRotationWithoutReconfigure();
        assertFalse("turned back", check.takeRotationResume(false, false));
        check.noteRotationWithoutReconfigure();
        assertFalse("resize in place", check.takeRotationResume(true, true));
        check.noteRotationWithoutReconfigure();
        assertTrue(check.takeRotationResume(false, true));
        assertFalse("already handled", check.takeRotationResume(false, true));
        game.prefConfig.resolutionFollowsScreen = false;
        check.noteRotationWithoutReconfigure();
        assertTrue("a fixed size turns too", check.takeRotationResume(false, true));
    }

    @Test
    public void aTurnBeforeTheStreamsSizeIsKnownIsKept() {
        Game game = connectedRotateStream(1080, 1920);
        game.foreground = true;
        game.app = new com.limelight.nvstream.http.NvApp("Game", 42, false);
        GameVideoReconfigure check = new GameVideoReconfigure(game, game.videoOutput);
        check.noteRotationWithoutReconfigure();
        assertFalse(check.takeRotationResume(false, true));
        game.reconfigureRequester.start(1080, 1920, 60000, 1080, 1920, 60000);
        assertTrue(check.takeRotationResume(false, true));
    }

    @Implements(value = GameRecovery.class, isInAndroidSdk = false)
    public static class Resume {
        static int count;

        @Implementation public void reconnectStream(boolean behindPin, boolean resumeOnly) {
            assertFalse(behindPin);
            assertTrue(resumeOnly);
            count++;
        }
    }

    private static Game tablet(int width, int height, boolean packed, boolean gles, int maxWidth, int maxHeight) throws Exception {
        ReconfigureBridge.requests.clear();
        Resume.count = 0;
        Game game = connectedRotateStream(width, height);
        game.foreground = true;
        game.app = new com.limelight.nvstream.http.NvApp("Game", 42, false);
        game.decoderRenderer = ReconfigureLimitsTest.tabletRenderer(game, game.prefConfig, packed, gles, maxWidth, maxHeight);
        int[] size = game.decoderRenderer.getStreamSize();
        game.reconfigureRequester.start(size[0], size[1], 60000, size[0], size[1], 60000);
        return game;
    }

    private static void turn(Game game, boolean resume, int... request) {
        GameVideoReconfigure check = new GameVideoReconfigure(game, game.videoOutput);
        check.noteRotationWithoutReconfigure();
        check.checkStreamReconfigure();
        assertEquals(resume ? 1 : 0, Resume.count);
        assertFalse(game.videoOutput.orientationNoticeShown);
        assertEquals(request.length == 0 ? 0 : 1, ReconfigureBridge.requests.size());
        if (request.length > 0) assertArrayEquals(request, ReconfigureBridge.requests.get(0));
        assertFalse("a layout pass cannot reconnect again", check.takeRotationResume(false, true));
    }

    // With the screen's own size and with a fixed one: both turn on a PC that draws the stream's shape.
    private static void rotateOnce(int width, int height, boolean packed, boolean gles, int... request) throws Exception {
        for (boolean followsScreen : new boolean[] {true, false}) {
            Game game = tablet(width, height, packed, gles, 4096, 4096);
            game.prefConfig.resolutionFollowsScreen = followsScreen;
            turn(game, request.length == 0, request);
        }
    }

    @Test @Config(sdk = 34, shadows = Resume.class, qualifiers = "w1280dp-h800dp-land")
    public void rotationResumesPackedChroma() throws Exception { rotateOnce(1080, 1920, true, false); }

    /** Coded as 2560x3200, which is no portrait picture. */
    @Test @Config(sdk = 34, shadows = Resume.class, qualifiers = "w800dp-h1280dp-port")
    public void rotationToPortraitResumesPackedChroma() throws Exception { rotateOnce(2560, 1600, true, false); }

    @Test @Config(sdk = 34, shadows = Resume.class, qualifiers = "w1280dp-h800dp-land")
    public void rotationPreservesTheGlesPresenter() throws Exception { rotateOnce(1080, 1920, false, true); }

    @Test @Config(sdk = 34, shadows = Resume.class, qualifiers = "w1280dp-h800dp-land")
    public void rotationResumesWhenTheCoveringSizeIsTooLarge() throws Exception {
        // HEVC level 5.1 accepts both shapes individually, but not a 3200-square maximum.
        rotateOnce(2000, 3200, false, false);
    }

    @Test @Config(sdk = 34, shadows = Resume.class, qualifiers = "w1280dp-h800dp-land")
    public void rotationStillResizesDirectOutputWhenBothShapesFit() throws Exception {
        rotateOnce(1080, 1920, false, false, 1920, 1080, 60000);
    }

    /** Automatic quality runs lower: the small turned size fits, the full one asked for does not. */
    @Test @Config(sdk = 34, shadows = Resume.class, qualifiers = "w1280dp-h800dp-land")
    public void rotationJudgesTheOfferedSizeNotTheLoweredOne() throws Exception {
        Game game = tablet(2000, 3200, false, false, 4096, 4096);
        game.reconfigureRequester.start(1000, 1600, 60000, 2000, 3200, 60000);
        turn(game, true);
    }

    @Test @Config(sdk = 34, shadows = Resume.class, qualifiers = "w800dp-h1280dp-port")
    public void rotationResizesToThePortraitSizeTheDecoderTakes() throws Exception {
        turn(tablet(2560, 1600, false, false, 3840, 2160), false, 1350, 2160, 60000);
    }

    @Test @Config(sdk = 34, shadows = Resume.class, qualifiers = "w1280dp-h800dp-land")
    public void aTurnWhileTheStreamEndsOrItsDecoderFailedStartsNothing() throws Exception {
        for (boolean packed : new boolean[] {false, true}) {
            Game ended = tablet(1080, 1920, packed, false, 4096, 4096);
            ended.streamTerminated = true;
            GameVideoReconfigure check = new GameVideoReconfigure(ended, ended.videoOutput);
            check.noteRotationWithoutReconfigure();
            check.checkStreamReconfigure();
            Game failed = tablet(1080, 1920, packed, false, 4096, 4096);
            ReflectionHelpers.setField(failed.decoderRenderer, "decoderFailure", "hung");
            check = new GameVideoReconfigure(failed, failed.videoOutput);
            check.noteRotationWithoutReconfigure();
            check.checkStreamReconfigure();
            assertEquals(0, Resume.count);
            assertTrue(ReconfigureBridge.requests.isEmpty());
        }
    }

    /** A stream on an 800x400 screen that started at 800x240, above the on-screen controls. */
    private static Game aboveControls() {
        Game game = connectedRotateStream(800, 240);
        game.streamOrientation = StreamOrientation.AUTO;
        game.nativeResolutionStream = true;
        game.videoOutput.padLaunchSize = true;
        game.videoOutput.fullSizeLandscape = true;
        game.videoOutput.reconfigure.controlsBelow = true;
        return game;
    }

    private static void track(Game game) {
        game.videoOutput.startReconfigureTracking();
        ShadowLooper.idleMainLooper(2, TimeUnit.SECONDS);
    }

    private static void controls(Game game, boolean below, long thenMs) {
        game.videoOutput.reconfigure.onControlsBelow(below);
        ShadowLooper.idleMainLooper(thenMs, TimeUnit.MILLISECONDS);
    }

    private static void assertRequests(int[]... sizes) {
        assertEquals(sizes.length, ReconfigureBridge.requests.size());
        for (int i = 0; i < sizes.length; i++) assertArrayEquals(sizes[i], ReconfigureBridge.requests.get(i));
    }

    private static final int[] FULL = {800, 400, 60000}, ABOVE = {800, 240, 60000};

    @Test
    public void theStreamFillsTheScreenOnceTheControlsLeaveAndMakesRoomOnceTheyStay() {
        Game game = aboveControls();
        track(game);
        assertRequests();
        controls(game, false, 1000);
        assertRequests(FULL);
        controls(game, true, 9000);
        assertRequests(FULL);
        ShadowLooper.idleMainLooper(2, TimeUnit.SECONDS);
        assertRequests(FULL, ABOVE);
        ShadowLooper.idleMainLooper(60, TimeUnit.SECONDS);
        assertRequests(FULL, ABOVE);
    }

    @Test
    public void aControllerThatDropsAgainAndAgainChangesTheSizeOnceEachWayAtMost() {
        Game game = aboveControls();
        track(game);
        for (int i = 0; i < 5; i++) {
            controls(game, false, 1000);
            controls(game, true, 1000);
        }
        assertRequests(FULL);
        ShadowLooper.idleMainLooper(30, TimeUnit.SECONDS);
        assertRequests(FULL, ABOVE);

        // Out for a moment while it was connected all along: nothing at all.
        controls(game, false, 1000);
        ReconfigureBridge.requests.clear();
        for (int i = 0; i < 3; i++) {
            controls(game, true, 2000);
            controls(game, false, 1000);
        }
        ShadowLooper.idleMainLooper(30, TimeUnit.SECONDS);
        assertRequests();
    }

    @Test
    public void aTurnWhileTheControlsAreThereOnlyScalesThePicture() {
        Game game = aboveControls();
        track(game);
        game.videoOutput.scheduleReconfigureCheck();
        ShadowLooper.idleMainLooper(2, TimeUnit.SECONDS);
        assertRequests();
    }

    @Test
    public void controlsThatLeftWhileTheStreamConnectedLeaveNoSmallPicture() {
        Game game = aboveControls();
        game.connected = false;
        controls(game, false, 1000);
        assertRequests();
        game.connected = true;
        track(game);
        assertRequests(FULL);
    }

    @Test
    public void aFixedSizeOrADecoderThatCannotChangeItIsLeftAlone() {
        Game fixed = aboveControls();
        fixed.nativeResolutionStream = false;
        fixed.videoOutput.padLaunchSize = false;
        fixed.videoOutput.reconfigure.controlsBelow = false;
        track(fixed);
        controls(fixed, true, 20_000);
        controls(fixed, false, 20_000);
        assertRequests();

        // As with Vulkan rendering.
        Game vulkan = aboveControls();
        ((Renderer) vulkan.decoderRenderer).changesSize = false;
        track(vulkan);
        controls(vulkan, false, 20_000);
        controls(vulkan, true, 20_000);
        assertRequests();
    }

    private static class Renderer extends MediaCodecDecoderRenderer {
        private final int width, height;
        boolean changesSize = true;

        Renderer(Game activity, PreferenceConfiguration prefs, int width, int height) {
            super(activity, prefs, null, 0, false, false, "", null);
            this.width = width;
            this.height = height;
            ReflectionHelpers.setField(this, "configuredFormat", MediaFormat.createVideoFormat("video/avc", width, height));
        }

        @Override public int[] getStreamSize() {
            return new int[] {width, height};
        }

        @Override public int[] getReconfigureLimits() {
            return changesSize ? new int[] {4096, 4096, 2, 2} : null;
        }

        @Override public boolean prepareForReconfigure(int width, int height) {
            return true;
        }
    }

    @Implements(value = MoonBridge.class, isInAndroidSdk = false)
    public static class ReconfigureBridge {
        static final List<int[]> requests = new ArrayList<>();

        @Implementation protected static void __staticInitializer__() { }

        @Implementation public static boolean hostSupportsControlMessage(int messageType) {
            return true;
        }

        @Implementation public static boolean requestReconfigure(int width, int height, int fpsMillihz) {
            requests.add(new int[] {width, height, fpsMillihz});
            return true;
        }
    }
}

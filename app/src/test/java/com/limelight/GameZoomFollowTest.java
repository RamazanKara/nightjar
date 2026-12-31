package com.limelight;

import android.app.Application;
import android.os.Looper;
import android.view.MotionEvent;
import android.view.View;
import android.widget.FrameLayout;

import com.limelight.binding.input.touch.TouchMode;
import com.limelight.nvstream.http.ComputerDetails;
import com.limelight.nvstream.http.HostCapabilities;
import com.limelight.nvstream.http.TestHosts;
import com.limelight.nvstream.jni.MoonBridge;
import com.limelight.preferences.PreferenceConfiguration;
import com.limelight.ui.DesktopGestures;
import com.limelight.ui.DesktopViewport;
import com.limelight.ui.LocalCursorView;

import org.junit.Before;
import org.junit.Test;
import org.junit.runner.RunWith;
import org.robolectric.RobolectricTestRunner;
import org.robolectric.Shadows;
import org.robolectric.annotation.Config;
import org.robolectric.annotation.Implementation;
import org.robolectric.annotation.Implements;
import org.robolectric.shadows.ShadowChoreographer;
import org.robolectric.util.ReflectionHelpers;

import java.time.Duration;
import java.util.ArrayList;
import java.util.Arrays;
import java.util.Collections;
import java.util.List;
import java.util.concurrent.TimeUnit;

import static com.limelight.GameTouchInputTest.dispatch;
import static com.limelight.GameTouchInputTest.touchConfig;
import static org.junit.Assert.*;

/** The zoomed-in picture follows the pointer (nightjar#530): what moves it, what must not, and what the PC is asked for. */
@RunWith(RobolectricTestRunner.class)
@Config(sdk = 29, application = Application.class, shadows = GameZoomFollowTest.ReportingMoonBridge.class,
        instrumentedPackages = "com.limelight.nvstream.jni")
public class GameZoomFollowTest {
    @Implements(value = MoonBridge.class, isInAndroidSdk = false)
    public static class ReportingMoonBridge {
        static final List<Boolean> requests = new ArrayList<>();
        static boolean reports;

        @Implementation protected static void __staticInitializer__() { }
        @Implementation protected static boolean hostSupportsControlMessage(int type) {
            return reports && (type == MoonBridge.CONTROL_MESSAGE_CURSOR_SHAPE_REQUEST
                    || type == MoonBridge.CONTROL_MESSAGE_CURSOR_POSITION);
        }
        @Implementation protected static boolean sendCursorShapeRequest(boolean enabled) {
            requests.add(enabled);
            return true;
        }
        @Implementation protected static long getEstimatedRttInfo() { return -1; }
    }

    private final GameTouchInputTest.RecordingConnection connection = new GameTouchInputTest.RecordingConnection();
    private Game game;
    private FrameLayout container;
    private DesktopGestures desktop;
    private DesktopViewport view;

    @Before public void setUp() {
        // Frames come with the time a test lets pass, as on a 60 Hz screen.
        ShadowChoreographer.setPaused(true);
        ShadowChoreographer.setFrameDelay(Duration.ofMillis(16));
        ReportingMoonBridge.requests.clear();
        ReportingMoonBridge.reports = true;
        ComputerDetails host = new ComputerDetails();
        host.caps = TestHosts.caps(TestHosts.serverInfo("rubylight-serverinfo.xml")
                .replace("</root>", "<CursorShapeVersion>2</CursorShapeVersion></root>"));
        assertTrue(host.caps.has(HostCapabilities.Feature.CURSOR_SHAPE));
        ReflectionHelpers.setField(connection, "hostDetails", host);
    }

    /** An 800x400 picture that fills its container, not zoomed yet. */
    private void stream(int touchMode, boolean follow) {
        game = GameTouchInputTest.game(connection);
        PreferenceConfiguration config = touchConfig(game, touchMode);
        config.zoomFollowsPointer = follow;
        config.mouseSpeed = 100;
        game.nativeTouchEnabled = touchMode == TouchMode.MULTI_TOUCH;
        container = GameTouchInputTest.streamContainer(game, null);
        LocalCursorView cursor = new LocalCursorView(game);
        cursor.setId(R.id.localCursor);
        container.addView(cursor);
        game.setTheme(R.style.AppTheme);
        game.setContentView(container);
        game.touchInput.initializeTouchContexts();
        desktop = new DesktopGestures(game, game.streamView, game.touchInput::cancelHostTouchInput,
                game.touchInput::clickRightMouseButton);
        game.desktopGestures = desktop;
        game.trackpadPointer.setViewport(desktop.viewport());
        game.touchInput.setUpPointerFollow();
        desktop.setEnabled(true);
        view = desktop.viewport();
        layOut(800, 400);
    }

    private void layOut(int width, int height) {
        container.measure(View.MeasureSpec.makeMeasureSpec(width, View.MeasureSpec.EXACTLY),
                View.MeasureSpec.makeMeasureSpec(height, View.MeasureSpec.EXACTLY));
        container.layout(0, 0, width, height);
        assertEquals(width, game.streamView.getWidth());
    }

    private void zoomTo(float scale) {
        view.zoom(scale / view.scale(), 0, 0);
        desktop.syncBounds();
    }

    private static void wait(int ms) {
        for (int passed = 0; passed < ms; passed += 16) {
            Shadows.shadowOf(Looper.getMainLooper()).idleFor(16, TimeUnit.MILLISECONDS);
        }
    }

    /** The PC reports its visible cursor at this spot of the 800x400 picture. */
    private void pcCursorAt(float x, float y) {
        game.cursorPosition(true, Math.round(x / 799 * 65535), Math.round(y / 399 * 65535), 0);
        Shadows.shadowOf(Looper.getMainLooper()).idle();
    }

    private void assertPictureAt(float x, float y) {
        assertEquals(x, view.x(), 0.6f);
        assertEquals(y, view.y(), 0.6f);
    }

    /** Two fingers move 100 px down together. */
    private void dragTwoFingers() {
        int[] ids = {0, 1};
        float[] a = {300, 150}, b = {500, 150};
        dispatch(container, MotionEvent.ACTION_DOWN, 0, new int[] {0}, a);
        dispatch(container, MotionEvent.ACTION_POINTER_DOWN, 1, ids, a, b);
        a = new float[] {300, 250};
        b = new float[] {500, 250};
        dispatch(container, MotionEvent.ACTION_MOVE, 0, ids, a, b);
        dispatch(container, MotionEvent.ACTION_POINTER_UP, 1, ids, a, b);
        dispatch(container, MotionEvent.ACTION_UP, 0, new int[] {0}, a);
        wait(200);
    }

    @Test public void thePointerStaysInTheMiddleUntilThePictureEnds() {
        stream(TouchMode.LOCAL_CURSOR, true);
        zoomTo(2);
        game.trackpadPointer.moveBy(0, 0);
        wait(1000);
        assertPictureAt(-400, -200);
        // A move made here moves the picture at once, without a frame of delay.
        game.trackpadPointer.moveBy(100, 50);
        assertPictureAt(-600, -300);
        game.trackpadPointer.moveBy(300, 0);
        assertPictureAt(-800, -300);
        game.trackpadPointer.moveBy(-799, -399);
        assertPictureAt(0, 0);
    }

    @Test public void theZoomStaysAsItWasWhileTheOptionIsOff() {
        stream(TouchMode.LOCAL_CURSOR, false);
        zoomTo(2);
        game.trackpadPointer.moveBy(100, 50);
        wait(1000);
        assertPictureAt(0, 0);
        dragTwoFingers();
        assertTrue("two fingers move the picture", connection.scrolls.isEmpty());
        assertPictureAt(0, 100);

        ReportingMoonBridge.requests.clear();
        stream(TouchMode.TRACKPAD, false);
        zoomTo(2);
        game.trackpadPointer.moveBy(100, 50);
        assertEquals("the PC keeps drawing its cursor", Collections.emptyList(), ReportingMoonBridge.requests);
        assertFalse(game.trackpadPointer.isLocalCursor());
    }

    @Test public void onATrackpadThePictureGlidesToWhereThePcSaysItsCursorIs() {
        stream(TouchMode.TRACKPAD, true);
        assertEquals("nothing is asked before the zoom", Collections.emptyList(), ReportingMoonBridge.requests);
        zoomTo(2);
        assertEquals(Collections.singletonList(true), ReportingMoonBridge.requests);
        LocalCursorView cursor = container.findViewById(R.id.localCursor);
        assertEquals("no arrow in the wrong place", View.GONE, cursor.getVisibility());
        assertPictureAt(0, 0);

        pcCursorAt(500, 250);
        assertEquals(View.VISIBLE, cursor.getVisibility());
        wait(32);
        assertTrue("it glides rather than jumps: " + view.x(), view.x() < 0 && view.x() > -590);
        wait(1000);
        assertPictureAt(-600, -300);

        game.trackpadPointer.moveBy(10, 0);
        assertArrayEquals("the finger still sends relative moves", new int[] {10, 0}, connection.moves.get(0));
        assertTrue(connection.positions.isEmpty());
        assertPictureAt(-600, -300);

        zoomTo(1);
        assertEquals("zooming in again soon asks for nothing new", 1, ReportingMoonBridge.requests.size());
        wait(1100);
        assertEquals(Arrays.asList(true, false), ReportingMoonBridge.requests);
        assertFalse(game.trackpadPointer.isLocalCursor());
    }

    @Test public void aGameThatHidesItsCursorDoesNotDragThePictureAlong() {
        stream(TouchMode.TRACKPAD, true);
        zoomTo(2);
        pcCursorAt(400, 200);
        wait(1000);
        assertPictureAt(-400, -200);
        game.trackpadPointer.setHostCursorHidden(true);
        game.trackpadPointer.moveBy(300, 100);
        pcCursorAt(700, 300);
        wait(1000);
        assertPictureAt(-400, -200);
        dragTwoFingers();
        assertTrue("two fingers move the picture again", connection.scrolls.isEmpty());
        assertPictureAt(-400, -100);
    }

    @Test public void whatPointsAtThePictureItselfDoesNotMoveIt() {
        for (int mode : new int[] {TouchMode.DIRECT, TouchMode.MULTI_TOUCH}) {
            ReportingMoonBridge.requests.clear();
            stream(mode, true);
            float[] spot = {600, 300};
            dispatch(container, MotionEvent.ACTION_DOWN, 0, new int[] {0}, spot);
            dispatch(container, MotionEvent.ACTION_UP, 0, new int[] {0}, spot);
            zoomTo(2);
            wait(1000);
            assertEquals(Collections.emptyList(), ReportingMoonBridge.requests);
            assertPictureAt(0, 0);
            dragTwoFingers();
            assertPictureAt(0, 100);
        }
        // An uncaptured mouse points at what is below it; its next captured move steers again.
        stream(TouchMode.LOCAL_CURSOR, true);
        zoomTo(2);
        game.trackpadPointer.moveBy(0, 0);
        wait(1000);
        game.trackpadPointer.setMouseLocalCursor(true);
        game.trackpadPointer.moveMouseTo(700, 300, 800, 400);
        wait(1000);
        assertPictureAt(-400, -200);
        pcCursorAt(700, 300);
        wait(1000);
        assertPictureAt(-400, -200);
        game.trackpadPointer.moveMouseBy(-50, 10);
        wait(1000);
        assertPictureAt(-800, -400);
    }

    @Test public void theControllerMouseStartsFollowingAfterAFingerPointed() {
        stream(TouchMode.DIRECT, true);
        float[] spot = {600, 300};
        dispatch(container, MotionEvent.ACTION_DOWN, 0, new int[] {0}, spot);
        dispatch(container, MotionEvent.ACTION_UP, 0, new int[] {0}, spot);
        zoomTo(2);
        assertEquals(Collections.emptyList(), ReportingMoonBridge.requests);
        game.touchInput.onControllerMouseMove(5, 0);
        assertEquals(Collections.singletonList(true), ReportingMoonBridge.requests);
        pcCursorAt(500, 200);
        wait(1000);
        assertPictureAt(-600, -200);
    }

    @Test public void aPcThatDoesNotReportItsCursorKeepsTheOldZoomOnATrackpad() {
        ReportingMoonBridge.reports = false;
        stream(TouchMode.TRACKPAD, true);
        zoomTo(2);
        game.trackpadPointer.moveBy(100, 50);
        wait(1000);
        assertEquals(Collections.emptyList(), ReportingMoonBridge.requests);
        assertFalse(game.trackpadPointer.isLocalCursor());
        assertPictureAt(0, 0);
        dragTwoFingers();
        assertTrue(connection.scrolls.isEmpty());
        assertPictureAt(0, 100);
    }

    @Test public void twoFingersScrollOnThePcAndAPinchZoomsAroundThePointer() {
        stream(TouchMode.LOCAL_CURSOR, true);
        zoomTo(2);
        game.trackpadPointer.moveBy(-100, 0);
        wait(1000);
        assertPictureAt(-200, -200);
        dragTwoFingers();
        assertFalse("two fingers scroll on the PC", connection.scrolls.isEmpty());
        assertPictureAt(-200, -200);

        int[] ids = {0, 1};
        dispatch(container, MotionEvent.ACTION_DOWN, 0, new int[] {0}, new float[] {600, 200});
        dispatch(container, MotionEvent.ACTION_POINTER_DOWN, 1, ids, new float[] {600, 200}, new float[] {700, 200});
        dispatch(container, MotionEvent.ACTION_MOVE, 0, ids, new float[] {550, 200}, new float[] {750, 200});
        dispatch(container, MotionEvent.ACTION_MOVE, 0, ids, new float[] {500, 200}, new float[] {800, 200});
        assertEquals(3, view.scale(), 0.001f);
        // The pointer, at 300 of 800, is still in the middle, not the fingers' spot.
        assertPictureAt(400 - 300 * 3, 200 - 200 * 3);
        dispatch(container, MotionEvent.ACTION_MOVE, 0, ids, new float[] {640, 200}, new float[] {660, 200});
        assertEquals("the full picture is the smallest", 1, view.scale(), 0);
        assertPictureAt(0, 0);
        dispatch(container, MotionEvent.ACTION_POINTER_UP, 1, ids, new float[] {640, 200}, new float[] {660, 200});
        dispatch(container, MotionEvent.ACTION_UP, 0, new int[] {0}, new float[] {640, 200});
        wait(200);
        assertTrue("a pinch clicks nothing", connection.buttons.isEmpty());
    }

    @Test public void aTurnedScreenAndTheKeyboardKeepThePointerInViewAtOnce() {
        stream(TouchMode.LOCAL_CURSOR, true);
        zoomTo(2);
        game.trackpadPointer.moveBy(-100, 0);
        wait(1000);
        layOut(400, 800);
        assertPictureAt(200 - 300f / 800 * 800, 400 - 800);
        layOut(800, 400);
        assertPictureAt(-200, -200);
        // The keyboard covers the lower half: the middle of what is left is at 100.
        desktop.setKeyboardCover(200);
        assertPictureAt(-200, 100 - 400);
        desktop.setKeyboardCover(0);
        assertPictureAt(-200, -200);
    }

    @Test public void aCorrectionByThePcGlidesAndALocalMoveMeanwhileCountsAtOnce() {
        stream(TouchMode.LOCAL_CURSOR, true);
        zoomTo(4);
        game.trackpadPointer.moveBy(0, 0);
        wait(1000);
        float before = view.x();
        pcCursorAt(500, 200);
        assertEquals("nothing jumps", before, view.x(), 0.6f);
        wait(32);
        float gliding = view.x();
        assertTrue(gliding < before - 1 && gliding > 400 - 500 * 4 + 1);
        game.trackpadPointer.moveBy(-10, 0);
        assertEquals(gliding + 40, view.x(), 0.6f);
        wait(1000);
        assertPictureAt(400 - 490 * 4, 200 - 200 * 4);
    }

    @Test public void turningItOffLeavesThePictureAndPictureInPictureResetsIt() {
        stream(TouchMode.TRACKPAD, true);
        zoomTo(2);
        pcCursorAt(500, 250);
        wait(1000);
        game.touchInput.setZoomFollowsPointer(false);
        wait(1100);
        assertPictureAt(-600, -300);
        assertEquals(Arrays.asList(true, false), ReportingMoonBridge.requests);
        game.touchInput.setZoomFollowsPointer(true);
        assertEquals(Arrays.asList(true, false, true), ReportingMoonBridge.requests);
        pcCursorAt(400, 200);
        game.trackpadPointer.setCursorShown(false);
        desktop.reset();
        pcCursorAt(700, 200);
        wait(1100);
        assertPictureAt(0, 0);
        assertEquals(Arrays.asList(true, false, true, false), ReportingMoonBridge.requests);
        game.trackpadPointer.setCursorShown(true);
        assertPictureAt(0, 0);
    }

    @Test public void switchingToLocalCursorWhileZoomedAsksForItsOwnShapes() {
        stream(TouchMode.TRACKPAD, true);
        zoomTo(2);
        assertTrue(game.hostCursorShapes.atVideoSize());
        game.touchInput.applyTouchMode(TouchMode.LOCAL_CURSOR, false);
        assertFalse(game.trackpadPointer.isReportedCursor());
        assertFalse(game.hostCursorShapes.atVideoSize());
        game.touchInput.applyTouchMode(TouchMode.TRACKPAD, false);
        assertTrue(game.trackpadPointer.isReportedCursor());
        assertTrue(game.hostCursorShapes.atVideoSize());
        assertEquals(Arrays.asList(true, true, true), ReportingMoonBridge.requests);
    }
}

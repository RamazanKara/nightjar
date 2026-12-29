package com.limelight.ui;

import android.app.Application;
import android.view.InputDevice;
import android.view.MotionEvent;

import com.limelight.nvstream.http.NvApp;

import org.junit.Test;
import org.junit.runner.RunWith;
import org.robolectric.RobolectricTestRunner;
import org.robolectric.RuntimeEnvironment;
import org.robolectric.annotation.Config;

import java.util.List;
import java.util.concurrent.atomic.AtomicInteger;

import static org.junit.Assert.*;

/**
 * Tests {@link DesktopGestures} passive pinch-to-zoom alongside two-finger scroll-through at 1.0x
 * (#189) and menu Zoom reset visibility when zoomed without explicit Zoom mode.
 */
@RunWith(RobolectricTestRunner.class)
@Config(sdk = 29, application = Application.class)
public class DesktopGesturesTest {
    private static MotionEvent fingerEvent(int action, int actionIndex, int[] ids, long time, float[]... points) {
        MotionEvent.PointerProperties[] props = new MotionEvent.PointerProperties[points.length];
        MotionEvent.PointerCoords[] coords = new MotionEvent.PointerCoords[points.length];
        for (int i = 0; i < points.length; i++) {
            props[i] = new MotionEvent.PointerProperties();
            props[i].id = ids[i];
            props[i].toolType = MotionEvent.TOOL_TYPE_FINGER;
            coords[i] = new MotionEvent.PointerCoords();
            coords[i].x = points[i][0];
            coords[i].y = points[i][1];
        }
        int masked = action == MotionEvent.ACTION_POINTER_DOWN || action == MotionEvent.ACTION_POINTER_UP
                ? action | (actionIndex << MotionEvent.ACTION_POINTER_INDEX_SHIFT)
                : action;
        return MotionEvent.obtain(1000L, time, masked, points.length, props, coords, 0, 0, 1f, 1f,
                0, 0, InputDevice.SOURCE_TOUCHSCREEN, 0);
    }

    private static boolean send(DesktopGestures gestures, boolean allowRightClick, boolean allowScrollThrough,
                                int action, int actionIndex, int[] ids, long time, float[]... points) {
        MotionEvent event = fingerEvent(action, actionIndex, ids, time, points);
        try {
            return gestures.onTouch(event, allowRightClick, allowScrollThrough);
        } finally {
            event.recycle();
        }
    }

    private static DesktopGestures newGestures(AtomicInteger cancels, AtomicInteger rightClicks) {
        Application app = RuntimeEnvironment.getApplication();
        StreamView view = new StreamView(app);
        view.initializeSurface(false);
        view.layout(0, 0, 800, 400);
        DesktopGestures gestures = new DesktopGestures(app, view, cancels::incrementAndGet, rightClicks::incrementAndGet);
        gestures.viewport().resize(800, 400);
        return gestures;
    }

    @Test
    public void passiveTwoFingerDragAtOneXPassesThroughForScrollingWithoutCancelingHostInput() {
        AtomicInteger cancels = new AtomicInteger();
        AtomicInteger rightClicks = new AtomicInteger();
        DesktopGestures gestures = newGestures(cancels, rightClicks);
        int[] one = {0};
        int[] two = {0, 1};

        assertFalse(send(gestures, true, true, MotionEvent.ACTION_DOWN, 0, one, 1000, new float[] {200, 150}));
        assertFalse(send(gestures, true, true, MotionEvent.ACTION_POINTER_DOWN, 1, two, 1010,
                new float[] {200, 150}, new float[] {400, 150}));
        assertFalse(send(gestures, true, true, MotionEvent.ACTION_MOVE, 0, two, 1020,
                new float[] {200, 260}, new float[] {400, 260}));
        assertFalse(send(gestures, true, true, MotionEvent.ACTION_POINTER_UP, 1, two, 1030,
                new float[] {200, 260}, new float[] {400, 260}));
        assertFalse(send(gestures, true, true, MotionEvent.ACTION_UP, 0, one, 1040, new float[] {200, 260}));

        assertEquals(0, cancels.get());
        assertEquals(0, rightClicks.get());
        assertEquals(1.0f, gestures.viewport().scale(), 0f);
    }

    @Test
    public void passivePinchPastThresholdZoomsPansAndReturnsToScrollingAtOneX() {
        AtomicInteger cancels = new AtomicInteger();
        AtomicInteger rightClicks = new AtomicInteger();
        DesktopGestures gestures = newGestures(cancels, rightClicks);
        int[] one = {0};
        int[] two = {0, 1};

        // Small divergence below 40 dp keeps scrolling instead of hijacking input.
        assertFalse(send(gestures, true, true, MotionEvent.ACTION_DOWN, 0, one, 1000, new float[] {300, 200}));
        assertFalse(send(gestures, true, true, MotionEvent.ACTION_POINTER_DOWN, 1, two, 1010,
                new float[] {300, 200}, new float[] {500, 200}));
        assertFalse(send(gestures, true, true, MotionEvent.ACTION_MOVE, 0, two, 1020,
                new float[] {282, 200}, new float[] {518, 200}));
        assertEquals(0, cancels.get());
        assertEquals(1.0f, gestures.viewport().scale(), 0f);

        // Diverging >= 40 dp latches consuming, cancels host input once, and zooms in.
        assertTrue(send(gestures, true, true, MotionEvent.ACTION_MOVE, 0, two, 1030,
                new float[] {200, 200}, new float[] {600, 200}));
        assertEquals(1, cancels.get());
        assertTrue(send(gestures, true, true, MotionEvent.ACTION_MOVE, 0, two, 1040,
                new float[] {100, 200}, new float[] {700, 200}));
        float zoomedScale = gestures.viewport().scale();
        float zoomedX = gestures.viewport().x();
        float zoomedY = gestures.viewport().y();
        assertTrue("expected zoom > 1.0, got " + zoomedScale, zoomedScale > 1.0f);
        assertTrue(send(gestures, true, true, MotionEvent.ACTION_POINTER_UP, 1, two, 1050,
                new float[] {100, 200}, new float[] {700, 200}));
        assertTrue(send(gestures, true, true, MotionEvent.ACTION_UP, 0, one, 1060, new float[] {100, 200}));

        // While zoomed > 1.0x without Zoom toggled on, parallel two-finger drag passes through for scrolling.
        assertFalse(send(gestures, true, true, MotionEvent.ACTION_DOWN, 0, one, 2000, new float[] {200, 150}));
        assertFalse(send(gestures, true, true, MotionEvent.ACTION_POINTER_DOWN, 1, two, 2010,
                new float[] {200, 150}, new float[] {400, 150}));
        assertFalse(send(gestures, true, true, MotionEvent.ACTION_MOVE, 0, two, 2020,
                new float[] {200, 260}, new float[] {400, 260}));
        assertFalse(send(gestures, true, true, MotionEvent.ACTION_POINTER_UP, 1, two, 2030,
                new float[] {200, 260}, new float[] {400, 260}));
        assertFalse(send(gestures, true, true, MotionEvent.ACTION_UP, 0, one, 2040, new float[] {200, 260}));
        assertEquals(1, cancels.get());
        assertEquals(zoomedScale, gestures.viewport().scale(), 0.0001f);
        assertEquals(zoomedX, gestures.viewport().x(), 0.0001f);
        assertEquals(zoomedY, gestures.viewport().y(), 0.0001f);

        // Diverging >= 40 dp while zoomed latches pinch-zoom, zooms back to 1.0x, and snaps cleanly to unity.
        assertFalse(send(gestures, true, true, MotionEvent.ACTION_DOWN, 0, one, 2500, new float[] {100, 150}));
        assertFalse(send(gestures, true, true, MotionEvent.ACTION_POINTER_DOWN, 1, two, 2510,
                new float[] {100, 150}, new float[] {700, 150}));
        assertTrue(send(gestures, true, true, MotionEvent.ACTION_MOVE, 0, two, 2520,
                new float[] {130, 150}, new float[] {670, 150}));
        assertEquals(2, cancels.get());
        assertTrue(send(gestures, true, true, MotionEvent.ACTION_MOVE, 0, two, 2530,
                new float[] {240, 150}, new float[] {560, 150}));
        assertEquals(1.0f, gestures.viewport().scale(), 0.001f);
        assertFalse(gestures.viewport().isTransformed());
        assertTrue(send(gestures, true, true, MotionEvent.ACTION_POINTER_UP, 1, two, 2540,
                new float[] {240, 150}, new float[] {560, 150}));
        assertFalse(send(gestures, true, true, MotionEvent.ACTION_UP, 0, one, 2550, new float[] {240, 150}));
        assertFalse(gestures.viewport().isTransformed());

        assertFalse(send(gestures, true, true, MotionEvent.ACTION_DOWN, 0, one, 3000, new float[] {200, 150}));
        assertFalse(send(gestures, true, true, MotionEvent.ACTION_POINTER_DOWN, 1, two, 3010,
                new float[] {200, 150}, new float[] {400, 150}));
        assertFalse(send(gestures, true, true, MotionEvent.ACTION_MOVE, 0, two, 3020,
                new float[] {200, 260}, new float[] {400, 260}));
        assertEquals(2, cancels.get());
        assertEquals(0, rightClicks.get());
    }

    @Test
    public void zoomedStreamMenuMarksUnifiedZoomTileActiveEvenWhenZoomToggleIsOff() {
        StreamMenu.Options options = StreamMenuTestSupport.options("rubylight-serverinfo.xml", NvApp.Role.STREAM);
        options.localOutput = true;
        options.zoomEnabled = false;
        options.zoomed = false;
        assertEquals(Boolean.FALSE, StreamMenuTestSupport.entry(StreamMenu.mainPage(options), StreamMenu.Item.ZOOM).checked);

        options.zoomed = true;
        assertEquals(Boolean.TRUE, StreamMenuTestSupport.entry(StreamMenu.mainPage(options), StreamMenu.Item.ZOOM).checked);
    }

    @Test
    public void passivePinchClampsAtOneXAndSnapsCleanlyWithoutShrinkingBelowFullScreen() {
        AtomicInteger cancels = new AtomicInteger();
        AtomicInteger rightClicks = new AtomicInteger();
        DesktopGestures gestures = newGestures(cancels, rightClicks);
        int[] one = {0};
        int[] two = {0, 1};

        // Pinching inward at 1.0x in passive mode never shrinks below 1.0x.
        assertFalse(send(gestures, true, true, MotionEvent.ACTION_DOWN, 0, one, 1000, new float[] {100, 200}));
        assertFalse(send(gestures, true, true, MotionEvent.ACTION_POINTER_DOWN, 1, two, 1010,
                new float[] {100, 200}, new float[] {700, 200}));
        assertTrue(send(gestures, true, true, MotionEvent.ACTION_MOVE, 0, two, 1020,
                new float[] {250, 200}, new float[] {550, 200}));
        assertTrue(send(gestures, true, true, MotionEvent.ACTION_MOVE, 0, two, 1030,
                new float[] {300, 200}, new float[] {500, 200}));
        assertEquals("passive pinch clamps minScale at 1.0x", 1.0f, gestures.viewport().scale(), 0.0001f);
        assertFalse("passive pinch inward at 1.0x stays untransformed", gestures.viewport().isTransformed());
        // Spreading outward in the same gesture smoothly zooms in without locking out.
        assertTrue(send(gestures, true, true, MotionEvent.ACTION_MOVE, 0, two, 1035,
                new float[] {200, 200}, new float[] {600, 200}));
        assertTrue("expected zoom > 1.0, got " + gestures.viewport().scale(), gestures.viewport().scale() > 1.0f);
        // Pinching back out to 1.0x snaps cleanly back to unity.
        assertTrue(send(gestures, true, true, MotionEvent.ACTION_MOVE, 0, two, 1040,
                new float[] {320, 200}, new float[] {480, 200}));
        assertEquals(1.0f, gestures.viewport().scale(), 0.0001f);
        assertEquals(0f, gestures.viewport().x(), 0.0001f);
        assertEquals(0f, gestures.viewport().y(), 0.0001f);
        assertFalse(gestures.viewport().isTransformed());
        assertTrue(send(gestures, true, true, MotionEvent.ACTION_POINTER_UP, 1, two, 1050,
                new float[] {320, 200}, new float[] {480, 200}));
        assertFalse(send(gestures, true, true, MotionEvent.ACTION_UP, 0, one, 1060, new float[] {320, 200}));

        // Subsequent two-finger drag passes through for scrolling.
        assertFalse(send(gestures, true, true, MotionEvent.ACTION_DOWN, 0, one, 2000, new float[] {200, 150}));
        assertFalse(send(gestures, true, true, MotionEvent.ACTION_POINTER_DOWN, 1, two, 2010,
                new float[] {200, 150}, new float[] {400, 150}));
        assertFalse(send(gestures, true, true, MotionEvent.ACTION_MOVE, 0, two, 2020,
                new float[] {200, 260}, new float[] {400, 260}));
    }

    @Test
    public void explicitZoomAllowsFreeOneXDraggingAndContinuousZoomFromHalfToFourX() {
        AtomicInteger cancels = new AtomicInteger();
        AtomicInteger rightClicks = new AtomicInteger();
        DesktopGestures gestures = newGestures(cancels, rightClicks);
        gestures.setEnabled(true);
        int[] one = {0};
        int[] two = {0, 1};

        // Drag immediately at 1.0x to pull top-right inward.
        assertFalse(send(gestures, true, false, MotionEvent.ACTION_DOWN, 0, one, 1000, new float[] {300, 100}));
        assertTrue(send(gestures, true, false, MotionEvent.ACTION_POINTER_DOWN, 1, two, 1010,
                new float[] {300, 100}, new float[] {700, 100}));
        assertTrue(send(gestures, true, false, MotionEvent.ACTION_MOVE, 0, two, 1080,
                new float[] {150, 250}, new float[] {550, 250}));
        assertEquals(-150f, gestures.viewport().x(), 0.1f);
        assertEquals(150f, gestures.viewport().y(), 0.1f);
        assertEquals(1.0f, gestures.viewport().scale(), 0.001f);

        // Pinch in and out crosses 1.0x continuously without snapping back to 0 pan.
        assertTrue(send(gestures, true, false, MotionEvent.ACTION_MOVE, 0, two, 1100,
                new float[] {200, 250}, new float[] {500, 250}));
        assertTrue(send(gestures, true, false, MotionEvent.ACTION_MOVE, 0, two, 1120,
                new float[] {250, 250}, new float[] {450, 250}));
        float zoomedOut = gestures.viewport().scale();
        assertTrue("expected < 1.0, got " + zoomedOut,
                zoomedOut < 1.0f && zoomedOut >= DesktopViewport.MIN_SCALE);
        assertTrue(send(gestures, true, false, MotionEvent.ACTION_MOVE, 0, two, 1140,
                new float[] {100, 250}, new float[] {600, 250}));
        assertTrue("expected > 1.0, got " + gestures.viewport().scale(), gestures.viewport().scale() > 1.0f);
        assertTrue("expected pan preserved across 1.0x", gestures.viewport().y() != 0f);
    }

    @Test
    public void streamViewUnclippedAndSyncsContainerBoundsAcrossBlackBorders() {
        Application app = RuntimeEnvironment.getApplication();
        android.widget.FrameLayout parent = new android.widget.FrameLayout(app);
        StreamView view = new StreamView(app);
        view.initializeSurface(false);
        assertFalse(view.getClipChildren());
        assertFalse(view.getClipToPadding());
        parent.addView(view);
        parent.layout(0, 0, 2400, 1080);
        view.layout(240, 0, 2160, 1080);

        DesktopGestures gestures = new DesktopGestures(app, view, () -> { }, () -> { });
        gestures.setEnabled(true);
        int[] one = {0};
        int[] two = {0, 1};
        assertFalse(send(gestures, true, false, MotionEvent.ACTION_DOWN, 0, one, 1000, new float[] {400, 300}));
        assertTrue(send(gestures, true, false, MotionEvent.ACTION_POINTER_DOWN, 1, two, 1010,
                new float[] {400, 300}, new float[] {800, 300}));
        assertTrue(send(gestures, true, false, MotionEvent.ACTION_MOVE, 0, two, 1080,
                new float[] {160, 300}, new float[] {560, 300}));
        assertEquals(-240f, gestures.viewport().x(), 0.1f);
        assertEquals(-240f, view.getChildAt(0).getTranslationX(), 0.1f);
    }

    @Test
    public void passivePinchCrossingThresholdOnBeginDoesNotStrandPanAndReversingSubOnePercentResets() {
        DesktopGestures gestures = newGestures(new AtomicInteger(), new AtomicInteger());
        int[] one = {0}, two = {0, 1};

        assertFalse(send(gestures, true, true, MotionEvent.ACTION_DOWN, 0, one, 1000, new float[] {250, 200}));
        assertFalse(send(gestures, true, true, MotionEvent.ACTION_POINTER_DOWN, 1, two, 1010,
                new float[] {250, 200}, new float[] {550, 200}));
        assertTrue(send(gestures, true, true, MotionEvent.ACTION_MOVE, 0, two, 1020,
                new float[] {220, 200}, new float[] {580, 200}));
        assertTrue(send(gestures, true, true, MotionEvent.ACTION_MOVE, 0, two, 1030,
                new float[] {180, 220}, new float[] {540, 220}));
        assertTrue(send(gestures, true, true, MotionEvent.ACTION_POINTER_UP, 1, two, 1040,
                new float[] {180, 220}, new float[] {540, 220}));
        assertFalse(send(gestures, true, true, MotionEvent.ACTION_UP, 0, one, 1050, new float[] {180, 220}));
        assertFalse(gestures.viewport().isTransformed());

        assertFalse(send(gestures, true, true, MotionEvent.ACTION_DOWN, 0, one, 2000, new float[] {-600, 200}));
        assertFalse(send(gestures, true, true, MotionEvent.ACTION_POINTER_DOWN, 1, two, 2010,
                new float[] {-600, 200}, new float[] {1400, 200}));
        assertTrue(send(gestures, true, true, MotionEvent.ACTION_MOVE, 0, two, 2020,
                new float[] {-620, 200}, new float[] {1420, 200}));
        assertTrue(send(gestures, true, true, MotionEvent.ACTION_MOVE, 0, two, 2030,
                new float[] {-628, 200}, new float[] {1428, 200}));
        assertTrue(gestures.viewport().scale() > 1.0f && gestures.viewport().scale() <= 1.01f);
        assertTrue(send(gestures, true, true, MotionEvent.ACTION_MOVE, 0, two, 2040,
                new float[] {-575, 200}, new float[] {1375, 200}));
        assertEquals("reversing clamps cleanly at 1.0x instead of shrinking below full screen",
                1.0f, gestures.viewport().scale(), 0.0001f);
        assertFalse(gestures.viewport().isTransformed());
        assertTrue(send(gestures, true, true, MotionEvent.ACTION_MOVE, 0, two, 2045,
                new float[] {-595, 200}, new float[] {1395, 200}));
        assertTrue("spreading back out continues zooming without locking out",
                gestures.viewport().scale() > 1.0f && gestures.viewport().scale() <= 1.03f);
        assertTrue(send(gestures, true, true, MotionEvent.ACTION_POINTER_UP, 1, two, 2050,
                new float[] {-595, 200}, new float[] {1395, 200}));
        assertFalse(send(gestures, true, true, MotionEvent.ACTION_UP, 0, one, 2060, new float[] {-595, 200}));
        assertFalse(gestures.viewport().isTransformed());
    }

    @Test
    public void passiveThresholdRebaselinesWithoutStartJumpAndRejectsScrollDrift() {
        AtomicInteger cancels = new AtomicInteger();
        DesktopGestures gestures = newGestures(cancels, new AtomicInteger());
        int[] one = {0}, two = {0, 1};

        // Two-finger scroll with moderate drift (dSpan = 50dp <= focusTravel 50dp * 1.1) stays scroll.
        assertFalse(send(gestures, true, true, MotionEvent.ACTION_DOWN, 0, one, 1000, new float[] {300, 100}));
        assertFalse(send(gestures, true, true, MotionEvent.ACTION_POINTER_DOWN, 1, two, 1010,
                new float[] {300, 100}, new float[] {500, 100}));
        assertFalse(send(gestures, true, true, MotionEvent.ACTION_MOVE, 0, two, 1030,
                new float[] {275, 150}, new float[] {525, 150}));
        assertEquals(0, cancels.get());
        assertEquals(1.0f, gestures.viewport().scale(), 0f);
        assertFalse(send(gestures, true, true, MotionEvent.ACTION_POINTER_UP, 1, two, 1040,
                new float[] {275, 150}, new float[] {525, 150}));
        assertFalse(send(gestures, true, true, MotionEvent.ACTION_UP, 0, one, 1050, new float[] {275, 150}));

        // Small finger splay below the raised 40dp threshold (36dp) stays scroll even with zero focus travel.
        assertFalse(send(gestures, true, true, MotionEvent.ACTION_DOWN, 0, one, 1500, new float[] {300, 200}));
        assertFalse(send(gestures, true, true, MotionEvent.ACTION_POINTER_DOWN, 1, two, 1510,
                new float[] {300, 200}, new float[] {500, 200}));
        assertFalse(send(gestures, true, true, MotionEvent.ACTION_MOVE, 0, two, 1520,
                new float[] {282, 200}, new float[] {518, 200}));
        assertEquals(0, cancels.get());
        assertEquals(1.0f, gestures.viewport().scale(), 0f);
        assertFalse(send(gestures, true, true, MotionEvent.ACTION_POINTER_UP, 1, two, 1530,
                new float[] {282, 200}, new float[] {518, 200}));
        assertFalse(send(gestures, true, true, MotionEvent.ACTION_UP, 0, one, 1540, new float[] {282, 200}));

        // Pure pinch latching >= 40dp re-baselines prevSpan/prevFocus so the latching move produces zero start jump.
        assertFalse(send(gestures, true, true, MotionEvent.ACTION_DOWN, 0, one, 2000, new float[] {300, 200}));
        assertFalse(send(gestures, true, true, MotionEvent.ACTION_POINTER_DOWN, 1, two, 2010,
                new float[] {300, 200}, new float[] {500, 200}));
        assertTrue(send(gestures, true, true, MotionEvent.ACTION_MOVE, 0, two, 2020,
                new float[] {250, 200}, new float[] {550, 200}));
        assertEquals(1, cancels.get());
        assertEquals("re-baselined latch move has zero start jump", 1.0f, gestures.viewport().scale(), 0.0001f);
        assertEquals(0f, gestures.viewport().x(), 0.0001f);
    }

    @Test
    public void atomicZoomAndPanKeepsContentAnchoredUnderMovingFocusWithoutDrift() {
        DesktopGestures gestures = newGestures(new AtomicInteger(), new AtomicInteger());
        gestures.setEnabled(true);
        int[] one = {0}, two = {0, 1};
        assertFalse(send(gestures, true, false, MotionEvent.ACTION_DOWN, 0, one, 1000, new float[] {200, 100}));
        assertTrue(send(gestures, true, false, MotionEvent.ACTION_POINTER_DOWN, 1, two, 1010,
                new float[] {200, 100}, new float[] {400, 100}));
        float uX = gestures.viewport().inputX(300f), uY = gestures.viewport().inputY(100f);
        assertTrue(send(gestures, true, false, MotionEvent.ACTION_MOVE, 0, two, 1030,
                new float[] {140, 130}, new float[] {540, 130}));
        assertEquals(2.0f, gestures.viewport().scale(), 0.001f);
        assertEquals("new focus screen X preserves original world X without drift",
                340f, gestures.viewport().x() + uX * gestures.viewport().scale(), 0.05f);
        assertEquals("new focus screen Y preserves original world Y without drift",
                130f, gestures.viewport().y() + uY * gestures.viewport().scale(), 0.05f);
    }

    @Test
    public void threeFingerSwapAndPrimaryLiftDoNotTeleportViewport() {
        DesktopGestures gestures = newGestures(new AtomicInteger(), new AtomicInteger());
        gestures.setEnabled(true);
        int[] one = {0}, two = {0, 1}, three = {0, 1, 2};
        assertFalse(send(gestures, true, false, MotionEvent.ACTION_DOWN, 0, one, 1000, new float[] {200, 200}));
        assertTrue(send(gestures, true, false, MotionEvent.ACTION_POINTER_DOWN, 1, two, 1010,
                new float[] {200, 200}, new float[] {400, 200}));
        assertTrue(send(gestures, true, false, MotionEvent.ACTION_MOVE, 0, two, 1020,
                new float[] {150, 200}, new float[] {450, 200}));
        float scaleBeforeThird = gestures.viewport().scale();
        float xBeforeThird = gestures.viewport().x();
        // Adding a 3rd finger and lifting primary finger 0 re-anchors on pointers (1, 2) with zero teleport.
        assertTrue(send(gestures, true, false, MotionEvent.ACTION_POINTER_DOWN, 2, three, 1030,
                new float[] {150, 200}, new float[] {450, 200}, new float[] {650, 200}));
        assertTrue(send(gestures, true, false, MotionEvent.ACTION_POINTER_UP, 0, three, 1040,
                new float[] {150, 200}, new float[] {450, 200}, new float[] {650, 200}));
        assertEquals(scaleBeforeThird, gestures.viewport().scale(), 0.0001f);
        assertEquals(xBeforeThird, gestures.viewport().x(), 0.0001f);
        int[] swappedTwo = {1, 2};
        assertTrue(send(gestures, true, false, MotionEvent.ACTION_MOVE, 0, swappedTwo, 1050,
                new float[] {450, 200}, new float[] {650, 200}));
        assertEquals(scaleBeforeThird, gestures.viewport().scale(), 0.0001f);
        assertEquals(xBeforeThird, gestures.viewport().x(), 0.0001f);
    }

    @Test
    public void onTransformChangedFiresWhenParentPaddingOrLayoutChangesSyncBounds() {
        Application app = RuntimeEnvironment.getApplication();
        android.widget.FrameLayout parent = new android.widget.FrameLayout(app);
        StreamView view = new StreamView(app);
        view.initializeSurface(false);
        parent.addView(view, new android.widget.FrameLayout.LayoutParams(1920, 1080));
        parent.measure(android.view.View.MeasureSpec.makeMeasureSpec(2400, android.view.View.MeasureSpec.EXACTLY),
                android.view.View.MeasureSpec.makeMeasureSpec(1080, android.view.View.MeasureSpec.EXACTLY));
        parent.layout(0, 0, 2400, 1080);

        AtomicInteger syncs = new AtomicInteger();
        DesktopGestures gestures = new DesktopGestures(app, view, () -> { }, () -> { });
        gestures.setOnTransformChanged(syncs::incrementAndGet);
        parent.setPadding(100, 0, 100, 0);
        parent.measure(android.view.View.MeasureSpec.makeMeasureSpec(2400, android.view.View.MeasureSpec.EXACTLY),
                android.view.View.MeasureSpec.makeMeasureSpec(1200, android.view.View.MeasureSpec.EXACTLY));
        parent.layout(0, 0, 2400, 1200);
        assertTrue(syncs.get() > 0);
    }

    @Test
    public void passivePointerUpSoftResetClearsConsumingForSingleFingerDragAndReEntryRequiresThreshold() {
        AtomicInteger cancels = new AtomicInteger();
        DesktopGestures gestures = newGestures(cancels, new AtomicInteger());
        int[] one = {0}, two = {0, 1};

        // Zoom slightly in passively, then pinch right back within [0.97, 1.03] and lift 2nd finger (2 -> 1).
        assertFalse(send(gestures, true, true, MotionEvent.ACTION_DOWN, 0, one, 1000, new float[] {250, 200}));
        assertFalse(send(gestures, true, true, MotionEvent.ACTION_POINTER_DOWN, 1, two, 1010,
                new float[] {250, 200}, new float[] {550, 200}));
        assertTrue(send(gestures, true, true, MotionEvent.ACTION_MOVE, 0, two, 1020,
                new float[] {220, 200}, new float[] {580, 200}));
        assertTrue(send(gestures, true, true, MotionEvent.ACTION_MOVE, 0, two, 1030,
                new float[] {218, 200}, new float[] {582, 200}));
        assertTrue(gestures.viewport().scale() > 1.0f && gestures.viewport().scale() <= 1.03f);
        assertTrue(send(gestures, true, true, MotionEvent.ACTION_POINTER_UP, 1, two, 1040,
                new float[] {218, 200}, new float[] {582, 200}));
        assertFalse("2 -> 1 soft reset returned viewport to un-transformed 1.0x", gestures.viewport().isTransformed());

        // Subsequent single-finger drags must not be swallowed, and re-landing 2nd finger (1 -> 2) requires 28dp latch.
        assertFalse("single-finger drag after 2 -> 1 soft reset is not swallowed",
                send(gestures, true, true, MotionEvent.ACTION_MOVE, 0, one, 1050, new float[] {260, 220}));
        assertFalse("1 -> 2 re-entry back in passive 1.0x wait does not consume or cancel",
                send(gestures, true, true, MotionEvent.ACTION_POINTER_DOWN, 1, two, 1060,
                        new float[] {260, 220}, new float[] {460, 220}));
        assertFalse("two-finger vertical scroll after 1 -> 2 re-entry passes through without bypassing threshold",
                send(gestures, true, true, MotionEvent.ACTION_MOVE, 0, two, 1070,
                        new float[] {260, 320}, new float[] {460, 320}));
        assertEquals(1, cancels.get());
        assertEquals(1.0f, gestures.viewport().scale(), 0f);
    }
}

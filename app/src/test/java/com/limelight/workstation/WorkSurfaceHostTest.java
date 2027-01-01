/** Offline Robolectric tests for Work surface host blanking and input event wiring. */
package com.limelight.workstation;

import static org.junit.Assert.assertEquals;
import static org.junit.Assert.assertFalse;
import static org.junit.Assert.assertNotNull;
import static org.junit.Assert.assertTrue;
import static org.robolectric.Shadows.shadowOf;

import android.app.Application;
import android.graphics.Bitmap;
import android.graphics.Canvas;
import android.graphics.Color;
import android.graphics.Region;
import android.graphics.drawable.ColorDrawable;
import android.os.Bundle;
import android.os.Looper;
import android.view.Gravity;
import android.view.InputDevice;
import android.view.KeyEvent;
import android.view.MotionEvent;
import android.view.SurfaceView;
import android.view.View;
import android.widget.EditText;
import android.widget.FrameLayout;

import androidx.appcompat.app.AppCompatActivity;

import com.limelight.R;
import com.limelight.ui.DesktopGestures;

import org.junit.Test;
import org.junit.runner.RunWith;
import org.robolectric.Robolectric;
import org.robolectric.RobolectricTestRunner;
import org.robolectric.android.controller.ActivityController;
import org.robolectric.annotation.Config;
import org.robolectric.annotation.GraphicsMode;
import org.robolectric.util.ReflectionHelpers;

import java.util.concurrent.TimeUnit;

/** Verifies opaque blank cover and touch/stylus/mouse/scroll/keyboard routing through WorkInputRouter. */
@RunWith(RobolectricTestRunner.class)
@Config(sdk = 29, application = Application.class)
public class WorkSurfaceHostTest {
    public static final class TestScreen extends AppCompatActivity {
        @Override
        protected void onCreate(Bundle savedInstanceState) {
            setTheme(R.style.AppTheme);
            super.onCreate(savedInstanceState);
            setContentView(new FrameLayout(this));
        }
    }

    private static MotionEvent event(int action, int toolType, int source, float x, float y,
                                     float pressure, float scroll) {
        MotionEvent.PointerProperties[] properties = new MotionEvent.PointerProperties[1];
        properties[0] = new MotionEvent.PointerProperties();
        properties[0].id = 0;
        properties[0].toolType = toolType;
        MotionEvent.PointerCoords[] coords = new MotionEvent.PointerCoords[1];
        coords[0] = new MotionEvent.PointerCoords();
        coords[0].x = x;
        coords[0].y = y;
        coords[0].pressure = pressure;
        coords[0].size = 1f;
        coords[0].setAxisValue(MotionEvent.AXIS_VSCROLL, scroll);
        return MotionEvent.obtain(100, 200, action, 1, properties, coords, 0, 0,
                1f, 1f, 0, 0, source, 0);
    }

    private static void layout(View host) {
        host.measure(
                View.MeasureSpec.makeMeasureSpec(1000, View.MeasureSpec.EXACTLY),
                View.MeasureSpec.makeMeasureSpec(500, View.MeasureSpec.EXACTLY));
        host.layout(0, 0, 1000, 500);
    }

    /**
     * Between two windows the last picture stays, but only for a moment. A tap on it still names its
     * window, so that the native session doesn't take what is typed next for the place before.
     */
    @Test
    public void theCoverWaitsAMomentWhileAnotherWindowComes() {
        try (ActivityController<TestScreen> controller =
                     Robolectric.buildActivity(TestScreen.class)) {
            WorkSurfaceHost host = new WorkSurfaceHost(controller.get());
            controller.setup().get().setContentView(host);
            WorkInputRouter router = new WorkInputRouter(new WorkTestBridge(), null);
            host.setInputRouter(router);
            layout(host);
            host.setSurfaceTarget(7, 1, 800, 800);
            host.setBlanked(false);
            host.setBlankedSoon();
            assertTrue(host.isBlanked());
            assertEquals(View.GONE, host.blankCover().getVisibility());
            assertEquals("not stretched", 500, host.surfaceView().getLayoutParams().width);
            assertEquals(0, host.surfaceId());
            assertEquals(7, router.surfaceId());
            assertEquals(1, router.surfaceIncarnation());
            host.setSurfaceTarget(8, 1, 800, 400);
            host.setBlanked(false);
            assertEquals("the new window's shape", 1000,
                    host.surfaceView().getLayoutParams().width);
            shadowOf(Looper.getMainLooper()).idleFor(5, TimeUnit.SECONDS);
            assertEquals("its picture came", View.GONE, host.blankCover().getVisibility());
            assertEquals(8, router.surfaceId());

            host.setBlankedSoon();
            shadowOf(Looper.getMainLooper()).idleFor(499, TimeUnit.MILLISECONDS);
            assertEquals(View.GONE, host.blankCover().getVisibility());
            shadowOf(Looper.getMainLooper()).idleFor(1, TimeUnit.MILLISECONDS);
            assertEquals(View.VISIBLE, host.blankCover().getVisibility());
            assertEquals("nobody can aim there", 0, router.surfaceId());
        }
    }

    @Test
    public void blankCoverIsOpaqueStudioSurfaceAndTogglesImmediately() {
        try (ActivityController<TestScreen> controller =
                     Robolectric.buildActivity(TestScreen.class).setup().visible()) {
            WorkSurfaceHost host = new WorkSurfaceHost(controller.get());
            assertTrue(host.isBlanked());
            assertEquals(View.VISIBLE, host.blankCover().getVisibility());
            host.setBlanked(false);
            assertFalse(host.isBlanked());
            assertEquals(View.GONE, host.blankCover().getVisibility());
            host.setBlanked(true);
            assertTrue(host.isBlanked());
            assertEquals(View.VISIBLE, host.blankCover().getVisibility());
            assertNotNull(host.surfaceView());
        }
    }

    @Test
    public void aMessageShowsWithoutAPictureAndOverAnOldOne() {
        try (ActivityController<TestScreen> controller =
                     Robolectric.buildActivity(TestScreen.class).setup().visible()) {
            WorkSurfaceHost host = new WorkSurfaceHost(controller.get());
            assertEquals(View.GONE, host.blankMessage().getVisibility());
            host.setBlankMessage("No window");
            assertEquals(View.VISIBLE, host.blankMessage().getVisibility());
            host.setBlanked(false);
            assertEquals(View.VISIBLE, host.blankMessage().getVisibility());
            host.setBlankMessage(null);
            assertEquals(View.GONE, host.blankMessage().getVisibility());
        }
    }

    /** Reading without touching the screen must not end in its timeout, which pauses the session. */
    @Test
    public void theScreenStaysOnOnlyWhileAPictureShows() {
        try (ActivityController<TestScreen> controller =
                     Robolectric.buildActivity(TestScreen.class).setup().visible()) {
            WorkSurfaceHost host = new WorkSurfaceHost(controller.get());
            controller.get().setContentView(host);
            assertFalse(host.getKeepScreenOn());
            host.setBlanked(false);
            assertTrue(host.getKeepScreenOn());
            host.setBlanked(true);
            assertFalse(host.getKeepScreenOn());
        }
    }

    @Test
    public void routesTouchStylusMouseScrollAndKeyboardThroughWorkInputRouter() {
        try (ActivityController<TestScreen> controller =
                     Robolectric.buildActivity(TestScreen.class).setup().visible()) {
            TestScreen activity = controller.get();
            WorkTestBridge bridge = new WorkTestBridge();
            WorkInputRouter router = new WorkInputRouter(bridge, null);
            WorkSurfaceHost host = WorkFreeformLauncher.createSurfaceHost(activity, router);
            host.setSurfaceTarget(7, 1600, 800);
            activity.setContentView(host);
            layout(host);
            assertTrue(router.hasViewport());

            MotionEvent touch = event(MotionEvent.ACTION_DOWN, MotionEvent.TOOL_TYPE_FINGER,
                    InputDevice.SOURCE_TOUCHSCREEN, 500f, 250f, 1f, 0f);
            assertTrue(host.dispatchTouchEvent(touch));
            touch.recycle();
            assertEquals(1, bridge.pointers.size());
            assertEquals(WorkSessionBridge.INPUT_DOWN, bridge.lastPointerAction);
            assertEquals(7, bridge.lastPointerSurface);
            assertEquals(800f, bridge.pointers.get(0)[2], 0.1f);
            assertEquals(400f, bridge.pointers.get(0)[3], 0.1f);

            MotionEvent stylus = event(MotionEvent.ACTION_DOWN, MotionEvent.TOOL_TYPE_STYLUS,
                    InputDevice.SOURCE_STYLUS, 500f, 250f, 0.7f, 0f);
            assertTrue(host.dispatchTouchEvent(stylus));
            stylus.recycle();
            assertEquals(1, bridge.pens.size());
            assertEquals(WorkSessionBridge.INPUT_DOWN, bridge.lastPenAction);
            assertEquals(0.7f, bridge.pens.get(0)[4], 0.01f);
            assertEquals(WorkInputRouter.PEN_BUTTON_TIP, bridge.lastPenButtons);
            assertEquals(WorkInputRouter.PEN_FLAG_IN_RANGE, bridge.lastPenFlags);

            MotionEvent hover = event(MotionEvent.ACTION_HOVER_MOVE, MotionEvent.TOOL_TYPE_MOUSE,
                    InputDevice.SOURCE_MOUSE, 500f, 250f, 0f, 0f);
            assertTrue(host.dispatchGenericMotionEvent(hover));
            hover.recycle();
            assertEquals(WorkSessionBridge.INPUT_HOVER_MOVE, bridge.lastPointerAction);

            int beforeScroll = bridge.wheels.size();
            int pointersBefore = bridge.pointers.size();
            MotionEvent scroll = event(MotionEvent.ACTION_SCROLL, MotionEvent.TOOL_TYPE_MOUSE,
                    InputDevice.SOURCE_MOUSE, 500f, 250f, 0f, 1f);
            assertTrue(host.dispatchGenericMotionEvent(scroll));
            scroll.recycle();
            assertEquals(beforeScroll + 1, bridge.wheels.size());
            assertEquals("Wheel routes through native sendWheel",
                    pointersBefore, bridge.pointers.size());
            assertEquals(7, bridge.lastWheelSurface);
            assertEquals(800, bridge.lastWheelX);
            assertEquals(400, bridge.lastWheelY);
            assertEquals(WorkInputRouter.WHEEL_DELTA, bridge.lastWheelDy);

            activity.getWindow().getDecorView().requestFocus();
            assertTrue(host.requestFocus());
            assertTrue(host.dispatchKeyEvent(new KeyEvent(KeyEvent.ACTION_DOWN,
                    KeyEvent.KEYCODE_A)));
            assertTrue(host.dispatchKeyEvent(new KeyEvent(KeyEvent.ACTION_UP,
                    KeyEvent.KEYCODE_A)));
            assertFalse(bridge.keys.isEmpty());
            assertEquals(WorkSessionBridge.INPUT_DOWN, bridge.keys.get(bridge.keys.size() - 2)[0]);
            assertEquals((0x07 << 16) | 0x04,
                    bridge.keys.get(bridge.keys.size() - 2)[2]);
        }
    }

    private static WorkSurfaceHost zoomed(TestScreen activity, WorkInputRouter router) {
        WorkSurfaceHost host = new WorkSurfaceHost(activity);
        activity.setContentView(host);
        host.setInputRouter(router);
        host.setOnShapeChanged(() -> { });
        host.setSurfaceTarget(7, 1, 1000, 500);
        host.setFrameSize(1000, 500);
        host.setBlanked(false);
        layout(host);
        DesktopGestures zoom = ReflectionHelpers.getField(host, "zoom");
        zoom.viewport().zoom(2, 500, 250);
        zoom.syncBounds();
        return host;
    }

    private static void fingers(WorkSurfaceHost host, int action, float... xs) {
        MotionEvent.PointerProperties[] props = new MotionEvent.PointerProperties[xs.length];
        MotionEvent.PointerCoords[] points = new MotionEvent.PointerCoords[xs.length];
        for (int i = 0; i < xs.length; i++) {
            props[i] = new MotionEvent.PointerProperties();
            props[i].id = i;
            props[i].toolType = MotionEvent.TOOL_TYPE_FINGER;
            points[i] = new MotionEvent.PointerCoords();
            points[i].x = xs[i];
            points[i].y = 250;
        }
        MotionEvent e = MotionEvent.obtain(100, 200, action, xs.length, props, points, 0, 0,
                1, 1, 0, 0, InputDevice.SOURCE_TOUCHSCREEN, 0);
        assertTrue(host.dispatchTouchEvent(e));
        e.recycle();
    }

    @Test public void desktopAtFitScrollsThroughTheSurfaceAndKeepsPinchLocal() {
        try (var controller = Robolectric.buildActivity(TestScreen.class).setup().visible()) {
            WorkTestBridge bridge = new WorkTestBridge();
            WorkInputRouter router = new WorkInputRouter(bridge, null);
            router.setDesktopTouch(() -> true);
            WorkSurfaceHost host = zoomed(controller.get(), router);
            host.resetZoom();
            router.setNotchPixels(100);
            int second = 1 << MotionEvent.ACTION_POINTER_INDEX_SHIFT;
            fingers(host, MotionEvent.ACTION_DOWN, 300);
            fingers(host, MotionEvent.ACTION_POINTER_DOWN | second, 300, 500);
            fingers(host, MotionEvent.ACTION_MOVE, 400, 600);
            fingers(host, MotionEvent.ACTION_POINTER_UP | second, 400, 600);
            fingers(host, MotionEvent.ACTION_UP, 400);
            assertEquals(1, bridge.wheels.size());
            assertEquals(-120, bridge.lastWheelDx);

            fingers(host, MotionEvent.ACTION_DOWN, 350);
            fingers(host, MotionEvent.ACTION_POINTER_DOWN | second, 350, 650);
            fingers(host, MotionEvent.ACTION_MOVE, 200, 800);
            fingers(host, MotionEvent.ACTION_MOVE, 50, 950);
            fingers(host, MotionEvent.ACTION_POINTER_UP | second, 50, 950);
            fingers(host, MotionEvent.ACTION_UP, 50);
            assertTrue(host.surfaceView().getScaleX() > 1);
            assertEquals(1, bridge.wheels.size());
            assertTrue(bridge.pointers.isEmpty());
        }
    }

    @Test public void parallelFingersPanAnAlreadyZoomedPicture() {
        try (var controller = Robolectric.buildActivity(TestScreen.class).setup().visible()) {
            WorkTestBridge bridge = new WorkTestBridge();
            WorkInputRouter router = new WorkInputRouter(bridge, null);
            WorkSurfaceHost host = zoomed(controller.get(), router);
            float start = host.surfaceView().getTranslationX();
            fingers(host, MotionEvent.ACTION_DOWN, 300);
            fingers(host, MotionEvent.ACTION_POINTER_DOWN | (1 << MotionEvent.ACTION_POINTER_INDEX_SHIFT), 300, 500);
            fingers(host, MotionEvent.ACTION_MOVE, 450, 650);
            fingers(host, MotionEvent.ACTION_MOVE, 550, 750);
            fingers(host, MotionEvent.ACTION_POINTER_UP | (1 << MotionEvent.ACTION_POINTER_INDEX_SHIFT), 550, 750);
            fingers(host, MotionEvent.ACTION_UP, 550);
            assertEquals(2, host.surfaceView().getScaleX(), .01f);
            float moved = host.surfaceView().getTranslationX() - start;
            assertTrue("The picture should follow the fingers", moved >= 100);
            float[] point = new float[2];
            assertTrue(router.mapPoint(500 + moved, 250, point));
            assertEquals(500, point[0], .01f);
            assertEquals(WorkSessionBridge.INPUT_CANCEL, bridge.lastPointerAction);
        }
    }

    @Test public void pinchingBackCannotShrinkTheDesktopAndSnapsNearFit() {
        try (var controller = Robolectric.buildActivity(TestScreen.class).setup().visible()) {
            for (float span : new float[]{180, 408}) {
                WorkSurfaceHost host = zoomed(controller.get(), new WorkInputRouter(new WorkTestBridge(), null));
                float a = 500 - span / 2, b = 500 + span / 2;
                fingers(host, MotionEvent.ACTION_DOWN, 100);
                fingers(host, MotionEvent.ACTION_POINTER_DOWN | (1 << MotionEvent.ACTION_POINTER_INDEX_SHIFT), 100, 900);
                fingers(host, MotionEvent.ACTION_MOVE, a, b);
                assertEquals(Math.max(1f, 2 * span / 800), host.surfaceView().getScaleX(), .001f);
                fingers(host, MotionEvent.ACTION_POINTER_UP | (1 << MotionEvent.ACTION_POINTER_INDEX_SHIFT), a, b);
                fingers(host, MotionEvent.ACTION_UP, a);
                assertEquals(1, host.surfaceView().getScaleX(), .001f);
                assertEquals(0, host.surfaceView().getTranslationX(), .001f);
            }
        }
    }

    @Test public void identicalVideoFramesDoNotReapplyTheTransform() {
        try (var controller = Robolectric.buildActivity(TestScreen.class).setup().visible()) {
            WorkInputRouter router = new WorkInputRouter(new WorkTestBridge(), null);
            WorkSurfaceHost host = zoomed(controller.get(), router);
            DesktopGestures zoom = ReflectionHelpers.getField(host, "zoom");
            int[] updates = {0};
            zoom.setOnTransformChanged(() -> updates[0]++);
            for (int frame = 0; frame < 60; frame++) {
                host.setFrameSize(1000, 500);
                host.setSurfaceTarget(7, 1, 1000, 500);
            }
            assertEquals(0, updates[0]);
            host.setSurfaceTarget(7, 2, 1000, 500);
            assertEquals(2, router.surfaceIncarnation());
            host.setSurfaceTarget(8, 2, 1000, 500);
            assertEquals(8, router.surfaceId());
            host.setFrameSize(1200, 500);
            assertTrue(updates[0] > 0);
        }
    }

    @Test
    public void primaryInputFollowsTheVisibleAppInsideItsFrameAndTheLocalZoom() {
        try (ActivityController<TestScreen> controller =
                     Robolectric.buildActivity(TestScreen.class).setup().visible()) {
            WorkTestBridge bridge = new WorkTestBridge();
            WorkInputRouter router = new WorkInputRouter(bridge, null);
            WorkSurfaceHost host = new WorkSurfaceHost(controller.get());
            controller.get().setContentView(host);
            host.setInputRouter(router);
            host.setOnShapeChanged(() -> { });
            host.setSurfaceTarget(7, 1, 800, 800);
            host.setFrameSize(1600, 900);
            host.setBlanked(false);
            layout(host);
            layout(host);
            float[] point = new float[2];
            assertFalse(router.mapPoint(249, 0, point));
            assertTrue(router.mapPoint(250, 0, point));
            assertEquals(0, point[0], .01f);
            assertEquals(0, point[1], .01f);
            assertTrue(router.mapPoint(749.9f, 499.9f, point));
            assertEquals(799, point[0], 1f);
            assertEquals(799, point[1], 1f);
            assertFalse(router.mapPoint(750, 499, point));
            host.setVideoTransform(2, -500, -250);
            assertTrue(router.mapPoint(0, 0, point));
            assertEquals(0, point[0], .01f);
            assertEquals(200, point[1], .01f);
            host.resetZoom();
            assertFalse(router.mapPoint(0, 0, point));
            host.toggleKeyboard();
            assertTrue(host.onCheckIsTextEditor());
            assertTrue(host.onCreateInputConnection(new android.view.inputmethod.EditorInfo())
                    .commitText("a", 1));
            assertEquals(2, bridge.keys.size());
            host.closeKeyboard();
            assertFalse(host.onCheckIsTextEditor());
        }
    }

    @Test
    public void surfaceListenerReceivesCreatedAndDestroyedSurfaceLifecycle() {
        try (ActivityController<TestScreen> controller =
                     Robolectric.buildActivity(TestScreen.class).setup().visible()) {
            WorkSurfaceHost host = new WorkSurfaceHost(controller.get());
            final int[] created = {0};
            final int[] destroyed = {0};
            host.setListener(new WorkSurfaceHost.Listener() {
                @Override
                public void onSurfaceAvailable(@androidx.annotation.NonNull android.view.Surface surface) {
                    created[0]++;
                }

                @Override
                public void onSurfaceDestroyed() {
                    destroyed[0]++;
                }
            });
            assertNotNull(host.surfaceView().getHolder());
            host.setListener(null);
        }
    }

    @Test
    public void preservesFull64BitSurfaceIdAndIncarnationAcrossTouchStylusAndWheel() {
        try (ActivityController<TestScreen> controller =
                     Robolectric.buildActivity(TestScreen.class).setup().visible()) {
            TestScreen activity = controller.get();
            WorkTestBridge bridge = new WorkTestBridge();
            WorkInputRouter router = new WorkInputRouter(bridge, null);
            WorkSurfaceHost host = WorkFreeformLauncher.createSurfaceHost(activity, router);
            long surfaceId = (1L << 63) + 42L;
            long incarnation = (1L << 63) + 7L;
            host.setSurfaceTarget(surfaceId, incarnation, 1600, 800);
            assertEquals(surfaceId, host.surfaceId());
            assertEquals(incarnation, host.surfaceIncarnation());
            activity.setContentView(host);
            layout(host);

            MotionEvent touch = event(MotionEvent.ACTION_DOWN, MotionEvent.TOOL_TYPE_FINGER,
                    InputDevice.SOURCE_TOUCHSCREEN, 500f, 250f, 1f, 0f);
            assertTrue(host.dispatchTouchEvent(touch));
            touch.recycle();
            assertEquals(surfaceId, bridge.lastPointerSurfaceId);
            assertEquals(incarnation, bridge.lastPointerIncarnation);

            MotionEvent stylus = event(MotionEvent.ACTION_DOWN, MotionEvent.TOOL_TYPE_STYLUS,
                    InputDevice.SOURCE_STYLUS, 500f, 250f, 0.5f, 0f);
            assertTrue(host.dispatchTouchEvent(stylus));
            stylus.recycle();
            assertEquals(surfaceId, bridge.lastPenSurfaceId);
            assertEquals(incarnation, bridge.lastPenIncarnation);

            MotionEvent scroll = event(MotionEvent.ACTION_SCROLL, MotionEvent.TOOL_TYPE_MOUSE,
                    InputDevice.SOURCE_MOUSE, 500f, 250f, 0f, -1f);
            assertTrue(host.dispatchGenericMotionEvent(scroll));
            scroll.recycle();
            assertEquals(surfaceId, bridge.lastWheelSurfaceId);
            assertEquals(incarnation, bridge.lastWheelIncarnation);
            assertEquals(-WorkInputRouter.WHEEL_DELTA, bridge.lastWheelDy);
        }
    }

    @Test
    public void aHeldKeyComesUpOnThePcWhenAnotherPartOfTheScreenTakesTheKeyboard() {
        try (ActivityController<TestScreen> controller =
                     Robolectric.buildActivity(TestScreen.class).setup().visible()) {
            TestScreen activity = controller.get();
            WorkTestBridge bridge = new WorkTestBridge();
            WorkInputRouter router = new WorkInputRouter(bridge, null);
            WorkSurfaceHost host = WorkFreeformLauncher.createSurfaceHost(activity, router);
            EditText field = new EditText(activity);
            FrameLayout screen = new FrameLayout(activity);
            screen.addView(host);
            screen.addView(field);
            activity.setContentView(screen);
            layout(screen);

            assertTrue(host.requestFocus());
            assertTrue(host.dispatchKeyEvent(new KeyEvent(KeyEvent.ACTION_DOWN,
                    KeyEvent.KEYCODE_CTRL_LEFT)));
            assertEquals(1, bridge.keys.size());
            // Its release goes to the field.
            assertTrue(field.requestFocus());
            assertEquals(2, bridge.keys.size());
            assertEquals(WorkSessionBridge.INPUT_UP, bridge.keys.get(1)[0]);
            assertEquals(bridge.keys.get(0)[2], bridge.keys.get(1)[2]);
            assertEquals(0, router.modifiers());
            assertEquals("the sound goes on", 0, bridge.releaseInputCount);
        }
    }

    @Test
    public void mixedPointerTouchAndStylusClassifiesActionIndexToolType() {
        try (ActivityController<TestScreen> controller =
                     Robolectric.buildActivity(TestScreen.class).setup().visible()) {
            TestScreen activity = controller.get();
            WorkTestBridge bridge = new WorkTestBridge();
            WorkInputRouter router = new WorkInputRouter(bridge, null);
            WorkSurfaceHost host = WorkFreeformLauncher.createSurfaceHost(activity, router);
            host.setSurfaceTarget(15L, 2L, 1000, 500);
            activity.setContentView(host);
            layout(host);

            MotionEvent.PointerProperties[] props = new MotionEvent.PointerProperties[2];
            props[0] = new MotionEvent.PointerProperties();
            props[0].id = 0;
            props[0].toolType = MotionEvent.TOOL_TYPE_FINGER;
            props[1] = new MotionEvent.PointerProperties();
            props[1].id = 1;
            props[1].toolType = MotionEvent.TOOL_TYPE_STYLUS;
            MotionEvent.PointerCoords[] coords = new MotionEvent.PointerCoords[2];
            coords[0] = new MotionEvent.PointerCoords();
            coords[0].x = 100f;
            coords[0].y = 100f;
            coords[0].pressure = 1f;
            coords[0].size = 1f;
            coords[1] = new MotionEvent.PointerCoords();
            coords[1].x = 500f;
            coords[1].y = 250f;
            coords[1].pressure = 0.6f;
            coords[1].size = 1f;
            int action = MotionEvent.ACTION_POINTER_DOWN | (1 << MotionEvent.ACTION_POINTER_INDEX_SHIFT);
            MotionEvent mixed = MotionEvent.obtain(100, 200, action, 2, props, coords, 0, 0,
                    1f, 1f, 0, 0, InputDevice.SOURCE_TOUCHSCREEN, 0);
            assertTrue(host.dispatchTouchEvent(mixed));
            mixed.recycle();
            assertEquals("Action-index stylus must route to pen even when pointer 0 is finger",
                    1, bridge.pens.size());
            assertTrue("Must not misclassify pointer 1 stylus as finger pointer",
                    bridge.pointers.isEmpty());
            assertEquals(500f, bridge.pens.get(0)[2], 0.1f);
            assertEquals(250f, bridge.pens.get(0)[3], 0.1f);
        }
    }

    @Test
    public void letterboxSetsBlackBackgroundAndResizesCenteredSurfaceViewToMatchContentRect() {
        try (ActivityController<TestScreen> controller =
                     Robolectric.buildActivity(TestScreen.class).setup().visible()) {
            TestScreen activity = controller.get();
            WorkTestBridge bridge = new WorkTestBridge();
            WorkInputRouter router = new WorkInputRouter(bridge, null);
            WorkSurfaceHost host = WorkFreeformLauncher.createSurfaceHost(activity, router);
            assertTrue("Host background must be solid black for letterbox bars",
                    host.getBackground() instanceof ColorDrawable);
            assertEquals(Color.BLACK, ((ColorDrawable) host.getBackground()).getColor());

            // 1000x500 host showing a 4:3 (800x600) stream -> pillarboxed 667x500 centered.
            host.setSurfaceTarget(9L, 1L, 800, 600);
            activity.setContentView(host);
            layout(host);

            FrameLayout.LayoutParams lp =
                    (FrameLayout.LayoutParams) host.surfaceView().getLayoutParams();
            assertEquals(667, lp.width);
            assertEquals(500, lp.height);
            assertEquals(Gravity.CENTER, lp.gravity);

            // Clearing dimensions back to 0 restores MATCH_PARENT centered.
            host.setSurfaceTarget(0L, 0L, 0, 0);
            FrameLayout.LayoutParams resetLp =
                    (FrameLayout.LayoutParams) host.surfaceView().getLayoutParams();
            assertEquals(FrameLayout.LayoutParams.MATCH_PARENT, resetLp.width);
            assertEquals(FrameLayout.LayoutParams.MATCH_PARENT, resetLp.height);
            assertEquals(Gravity.CENTER, resetLp.gravity);
        }
    }

    /**
     * A wide window's host on a page that, like Work's, doesn't clip what is on it. The view behind
     * the picture reaches 62 pixels over the upper and the lower edge, with the frame's black bars.
     */
    private static WorkSurfaceHost onAPageWithoutClipping(FrameLayout page) {
        page.setClipChildren(false);
        View above = new View(page.getContext());
        above.setBackgroundColor(Color.CYAN);
        page.addView(above, new FrameLayout.LayoutParams(400, 200));
        WorkSurfaceHost host = new WorkSurfaceHost(page.getContext());
        FrameLayout.LayoutParams middle = new FrameLayout.LayoutParams(400, 100);
        middle.topMargin = 200;
        page.addView(host, middle);
        int wide = View.MeasureSpec.makeMeasureSpec(400, View.MeasureSpec.EXACTLY);
        int high = View.MeasureSpec.makeMeasureSpec(600, View.MeasureSpec.EXACTLY);
        page.measure(wide, high);
        page.layout(0, 0, 400, 600);
        host.setFrameSize(1280, 720);
        host.setSurfaceTarget(9L, 1L, 900, 150);
        host.setBlanked(false);
        page.measure(wide, high);
        page.layout(0, 0, 400, 600);
        assertEquals("the bars are outside", 225, host.surfaceView().getHeight());
        // As once its first picture shows.
        ReflectionHelpers.setField(SurfaceView.class, host.surfaceView(), "mDrawFinished", true);
        return host;
    }

    /** Android shows the picture through a hole, and behind the bars it would be black. */
    @Test
    @GraphicsMode(GraphicsMode.Mode.NATIVE)
    public void theHoleForThePictureEndsAtTheEdge() {
        try (ActivityController<TestScreen> controller =
                     Robolectric.buildActivity(TestScreen.class).setup().visible()) {
            FrameLayout page = new FrameLayout(controller.get());
            controller.get().setContentView(page);
            onAPageWithoutClipping(page);
            Bitmap shown = Bitmap.createBitmap(400, 600, Bitmap.Config.ARGB_8888);
            Canvas canvas = new Canvas(shown);
            canvas.drawColor(Color.YELLOW);
            page.draw(canvas);
            assertEquals("the hole", 0, shown.getPixel(200, 250));
            assertEquals("the toolbar above", Color.CYAN, shown.getPixel(200, 198));
            assertEquals("the page below", Color.YELLOW, shown.getPixel(200, 302));
        }
    }

    /** Android leaves out what it believes to be a hole, whatever is drawn there. */
    @Test
    @GraphicsMode(GraphicsMode.Mode.NATIVE) // Regions are only computed there.
    public void barsBeyondTheEdgeLeaveWhatIsBesideAlone() {
        try (ActivityController<TestScreen> controller =
                     Robolectric.buildActivity(TestScreen.class).setup().visible()) {
            FrameLayout page = new FrameLayout(controller.get());
            controller.get().setContentView(page);
            WorkSurfaceHost host = onAPageWithoutClipping(page);
            int[] at = new int[2];
            host.getLocationInWindow(at);
            Region region = new Region(0, 0, 10, 10);
            host.surfaceView().gatherTransparentRegion(region);
            Region expected = new Region(0, 0, 10, 10);
            expected.op(at[0], at[1], at[0] + 400, at[1] + 100, Region.Op.UNION);
            assertEquals(expected, region);
        }
    }
}

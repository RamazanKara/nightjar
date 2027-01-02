package com.limelight.ui;

import android.app.Activity;
import android.app.Application;
import android.graphics.Rect;
import android.view.Gravity;
import android.view.View;
import android.widget.FrameLayout;

import androidx.core.graphics.Insets;

import org.junit.Test;
import org.junit.runner.RunWith;
import org.robolectric.Robolectric;
import org.robolectric.RobolectricTestRunner;
import org.robolectric.annotation.Config;

import java.util.ArrayList;
import java.util.Arrays;
import java.util.Collections;
import java.util.List;

import static org.junit.Assert.*;

@RunWith(RobolectricTestRunner.class)
@Config(sdk = 29, application = Application.class)
public class OverlayPlacementTest {
    // A 2400x1080 landscape phone; the overlay is the one-line compact text.
    private static final Rect AREA = new Rect(16, 16, 2384, 1064);
    private static final int WIDTH = 520, HEIGHT = 56;

    @Test
    public void withoutControlsTheOverlayStaysTopStart() {
        assertEquals(OverlayPlacement.Spot.TOP_START,
                OverlayPlacement.choose(AREA, WIDTH, HEIGHT, Collections.emptyList(), false));
        assertEquals(new Rect(16, 16, 536, 72),
                OverlayPlacement.bounds(OverlayPlacement.Spot.TOP_START, AREA, WIDTH, HEIGHT, false));
    }

    @Test
    public void eachPreferredCornerIsKeptWhenNothingCoversIt() {
        OverlayPlacement.Spot[] ltr = {OverlayPlacement.Spot.TOP_START, OverlayPlacement.Spot.TOP_END,
                OverlayPlacement.Spot.BOTTOM_START, OverlayPlacement.Spot.BOTTOM_END};
        OverlayPlacement.Corner[] corners = OverlayPlacement.Corner.values();
        for (int i = 0; i < corners.length; i++) {
            assertEquals(corners[i].toString(), ltr[i], OverlayPlacement.choose(AREA, WIDTH, HEIGHT,
                    Collections.emptyList(), corners[i].spot(false), false));
            // Left and right are the screen's own: a right-to-left layout swaps the start and end spots.
            OverlayPlacement.Spot rtl = corners[i].spot(true);
            assertEquals(corners[i].toString(), ltr[i ^ 1], rtl);
            assertEquals(corners[i].toString(), rtl, OverlayPlacement.choose(AREA, WIDTH, HEIGHT,
                    Collections.emptyList(), rtl, true));
        }
    }

    @Test
    public void cornersParseTheirStoredValuesAndUnknownOnesAreTopLeft() {
        for (OverlayPlacement.Corner corner : OverlayPlacement.Corner.values()) {
            assertEquals(corner, OverlayPlacement.Corner.parse(corner.key));
        }
        assertEquals(OverlayPlacement.Corner.TOP_LEFT, OverlayPlacement.Corner.parse(null));
        assertEquals(OverlayPlacement.Corner.TOP_LEFT, OverlayPlacement.Corner.parse("center"));
    }

    @Test
    public void aCoveredPreferredCornerFallsBackThroughTheOtherSpotsWithoutRepeating() {
        // A centre spot has no mirror: top centre is wanted but covered; the usual order's first free spot follows.
        Rect bottomEnd = OverlayPlacement.bounds(OverlayPlacement.Spot.BOTTOM_END, AREA, WIDTH, HEIGHT, false);
        Rect topCentre = OverlayPlacement.bounds(OverlayPlacement.Spot.TOP_CENTER, AREA, WIDTH, HEIGHT, false);
        assertEquals(OverlayPlacement.Spot.TOP_START, OverlayPlacement.choose(AREA, WIDTH, HEIGHT,
                Collections.singletonList(topCentre), OverlayPlacement.Spot.TOP_CENTER, false));
        // Bottom end is wanted but a control sits there: its mirror, top end, is free.
        assertEquals(OverlayPlacement.Spot.TOP_END, OverlayPlacement.choose(AREA, WIDTH, HEIGHT,
                Collections.singletonList(bottomEnd), OverlayPlacement.Spot.BOTTOM_END, false));
        // Every spot covered, the preferred one the least: it stays.
        List<Rect> all = new ArrayList<>();
        for (OverlayPlacement.Spot spot : OverlayPlacement.Spot.values()) {
            Rect bounds = OverlayPlacement.bounds(spot, AREA, WIDTH, HEIGHT, false);
            bounds.inset(spot == OverlayPlacement.Spot.BOTTOM_END ? 20 : 0, 0);
            all.add(bounds);
        }
        assertEquals(OverlayPlacement.Spot.BOTTOM_END, OverlayPlacement.choose(AREA, WIDTH, HEIGHT, all,
                OverlayPlacement.Spot.BOTTOM_END, false));
    }

    // A 1920x1080 television: the chosen corner is kept there as on a phone, with the on-screen controls hidden
    // (invisible, as the demo and a stream without them leave them) beside it.
    @Test
    @Config(qualifiers = "w960dp-h540dp-television-xhdpi")
    public void aTelevisionKeepsTheChosenCornerBesideHiddenControls() {
        Activity activity = Robolectric.buildActivity(Activity.class).setup().get();
        assertEquals(android.content.res.Configuration.UI_MODE_TYPE_TELEVISION,
                activity.getResources().getConfiguration().uiMode & android.content.res.Configuration.UI_MODE_TYPE_MASK);
        FrameLayout parent = new FrameLayout(activity);
        View overlay = new View(activity);
        parent.addView(overlay, new FrameLayout.LayoutParams(606, 259, Gravity.TOP | Gravity.START));
        List<View> controls = new ArrayList<>();
        for (int[] box : new int[][] {{1590, 15}, {1740, 165}, {1440, 165}}) {
            View button = new View(activity);
            FrameLayout.LayoutParams params = new FrameLayout.LayoutParams(150, 150, Gravity.TOP | Gravity.START);
            params.leftMargin = box[0];
            params.topMargin = box[1];
            parent.addView(button, params);
            button.setVisibility(View.INVISIBLE);
            controls.add(button);
        }
        activity.setContentView(parent);
        parent.measure(View.MeasureSpec.makeMeasureSpec(1920, View.MeasureSpec.EXACTLY),
                View.MeasureSpec.makeMeasureSpec(1080, View.MeasureSpec.EXACTLY));
        parent.layout(0, 0, 1920, 1080);
        OverlayPlacement.Obstacles hidden = out -> {
            for (View button : controls) OverlayPlacement.addVisible(button, parent, out);
        };
        assertEquals(OverlayPlacement.Spot.TOP_END, OverlayPlacement.place(overlay, parent, hidden, 16,
                OverlayPlacement.Corner.TOP_RIGHT));
        assertEquals(Gravity.TOP | Gravity.END, ((FrameLayout.LayoutParams) overlay.getLayoutParams()).gravity);
        // Shown, they cover the top right and the overlay takes the mirror spot below them, not top left.
        for (View button : controls) button.setVisibility(View.VISIBLE);
        assertEquals(OverlayPlacement.Spot.BOTTOM_END, OverlayPlacement.place(overlay, parent, hidden, 16,
                OverlayPlacement.Corner.TOP_RIGHT));
    }

    @Test
    public void aCoveredCornerTriesItsVerticalMirrorBeforeTheUsualOrder() {
        Rect bottomEnd = OverlayPlacement.bounds(OverlayPlacement.Spot.BOTTOM_END, AREA, WIDTH, HEIGHT, false);
        Rect bottomStart = OverlayPlacement.bounds(OverlayPlacement.Spot.BOTTOM_START, AREA, WIDTH, HEIGHT, false);
        assertEquals(OverlayPlacement.Spot.TOP_END, OverlayPlacement.choose(AREA, WIDTH, HEIGHT,
                Collections.singletonList(bottomEnd), OverlayPlacement.Spot.BOTTOM_END, false));
        Rect topEnd = OverlayPlacement.bounds(OverlayPlacement.Spot.TOP_END, AREA, WIDTH, HEIGHT, false);
        assertEquals(OverlayPlacement.Spot.BOTTOM_END, OverlayPlacement.choose(AREA, WIDTH, HEIGHT,
                Collections.singletonList(topEnd), OverlayPlacement.Spot.TOP_END, false));
        assertEquals(OverlayPlacement.Spot.TOP_START, OverlayPlacement.choose(AREA, WIDTH, HEIGHT,
                Collections.singletonList(bottomStart), OverlayPlacement.Spot.BOTTOM_START, false));
        // Both bottom end and its mirror covered: the usual order, top start first.
        assertEquals(OverlayPlacement.Spot.TOP_START, OverlayPlacement.choose(AREA, WIDTH, HEIGHT,
                Arrays.asList(bottomEnd, topEnd), OverlayPlacement.Spot.BOTTOM_END, false));
        // The default keeps the old order: top start covered goes to top end, not bottom start.
        Rect topStart = OverlayPlacement.bounds(OverlayPlacement.Spot.TOP_START, AREA, WIDTH, HEIGHT, false);
        assertEquals(OverlayPlacement.Spot.TOP_END, OverlayPlacement.choose(AREA, WIDTH, HEIGHT,
                Collections.singletonList(topStart), OverlayPlacement.Spot.TOP_START, false));
    }

    @Test
    public void rightCornersHugTheSafeAreasRightEdgeBesideACutout() {
        Rect area = new Rect(118, 16, 2268, 1064);
        Rect topRight = OverlayPlacement.bounds(OverlayPlacement.Corner.TOP_RIGHT.spot(false), area, WIDTH, HEIGHT, false);
        assertEquals(new Rect(2268 - WIDTH, 16, 2268, 16 + HEIGHT), topRight);
        Rect bottomRight = OverlayPlacement.bounds(OverlayPlacement.Corner.BOTTOM_RIGHT.spot(false), area, WIDTH, HEIGHT, false);
        assertEquals(new Rect(2268 - WIDTH, 1064 - HEIGHT, 2268, 1064), bottomRight);
        Rect bottomLeft = OverlayPlacement.bounds(OverlayPlacement.Corner.BOTTOM_LEFT.spot(false), area, WIDTH, HEIGHT, false);
        assertEquals(new Rect(118, 1064 - HEIGHT, 118 + WIDTH, 1064), bottomLeft);
    }

    @Test
    public void theLayoutGearAndLeftStickMoveItToAFreeCorner() {
        List<Rect> controls = Arrays.asList(new Rect(15, 15, 111, 111), new Rect(100, 120, 460, 480));
        assertEquals(OverlayPlacement.Spot.TOP_END, OverlayPlacement.choose(AREA, WIDTH, HEIGHT, controls, false));
    }

    @Test
    public void theDefaultGamepadLeavesOnlyTheTopCentreFree() {
        // Gear, left stick and D-pad on the left; Y button and right stick on the right.
        List<Rect> gamepad = Arrays.asList(new Rect(15, 15, 111, 111), new Rect(100, 70, 470, 440),
                new Rect(70, 620, 500, 1050), new Rect(2070, 20, 2220, 160), new Rect(1960, 640, 2330, 1010),
                new Rect(520, 960, 690, 1060), new Rect(1220, 960, 1390, 1060), new Rect(1730, 960, 1900, 1060));
        OverlayPlacement.Spot spot = OverlayPlacement.choose(AREA, WIDTH, HEIGHT, gamepad, false);
        assertEquals(OverlayPlacement.Spot.TOP_CENTER, spot);
        Rect bounds = OverlayPlacement.bounds(spot, AREA, WIDTH, HEIGHT, false);
        for (Rect control : gamepad) assertFalse(control.toShortString(), Rect.intersects(bounds, control));
    }

    @Test
    public void whenEverySpotIsCoveredTheLeastCoveredWins() {
        List<Rect> controls = new ArrayList<>();
        for (OverlayPlacement.Spot spot : OverlayPlacement.Spot.values()) {
            Rect bounds = OverlayPlacement.bounds(spot, AREA, WIDTH, HEIGHT, false);
            int inset = spot == OverlayPlacement.Spot.BOTTOM_END ? 250 : 10;
            controls.add(new Rect(bounds.left + inset, bounds.top, bounds.right - inset, bounds.bottom));
        }
        assertEquals(OverlayPlacement.Spot.BOTTOM_END, OverlayPlacement.choose(AREA, WIDTH, HEIGHT, controls, false));
    }

    @Test
    public void rightToLeftStartsOnTheRight() {
        assertEquals(new Rect(1864, 16, 2384, 72),
                OverlayPlacement.bounds(OverlayPlacement.Spot.TOP_START, AREA, WIDTH, HEIGHT, true));
        List<Rect> gear = Collections.singletonList(new Rect(2280, 15, 2384, 111));
        assertEquals(OverlayPlacement.Spot.TOP_END, OverlayPlacement.choose(AREA, WIDTH, HEIGHT, gear, true));
    }

    @Test
    public void aFullPanelStreamKeepsTheOverlayOutOfTheCutoutInEitherLandscapeRotation() {
        Activity activity = Robolectric.buildActivity(Activity.class).setup().get();
        FrameLayout parent = new FrameLayout(activity);
        View overlay = new View(activity);
        parent.addView(overlay, new FrameLayout.LayoutParams(WIDTH, HEIGHT, Gravity.TOP | Gravity.START));
        activity.setContentView(parent, new android.view.ViewGroup.LayoutParams(2400, 1080));
        parent.layout(0, 0, 2400, 1080);
        // A camera cutout on the left after one rotation, on the right after the other.
        assertEquals(new Rect(118, 8, 2392, 1072), OverlayPlacement.safeArea(parent, Insets.of(110, 0, 0, 0), 8));
        assertEquals(new Rect(8, 8, 2282, 1072), OverlayPlacement.safeArea(parent, Insets.of(0, 0, 110, 0), 8));
        // A cutout-safe stream's padding already holds the cutout: it is not counted twice.
        parent.setPadding(110, 0, 0, 0);
        assertEquals(new Rect(118, 8, 2392, 1072), OverlayPlacement.safeArea(parent, Insets.of(110, 0, 0, 0), 8));
        // A half-opened fold pads the stream into one pane; the overlay stays in that pane.
        parent.setPadding(0, 0, 1220, 0);
        assertEquals(new Rect(8, 8, 1172, 1072), OverlayPlacement.safeArea(parent, Insets.NONE, 8));
    }

    @Test
    public void placingSetsGravityAndMarginsForTheChosenSpot() {
        Activity activity = Robolectric.buildActivity(Activity.class).setup().get();
        FrameLayout parent = new FrameLayout(activity);
        View overlay = new View(activity);
        View gear = new View(activity);
        parent.addView(overlay, new FrameLayout.LayoutParams(WIDTH, HEIGHT, Gravity.TOP | Gravity.START));
        FrameLayout.LayoutParams gearParams = new FrameLayout.LayoutParams(96, 96);
        gearParams.setMargins(15, 15, 0, 0);
        parent.addView(gear, gearParams);
        activity.setContentView(parent);
        parent.measure(View.MeasureSpec.makeMeasureSpec(2400, View.MeasureSpec.EXACTLY),
                View.MeasureSpec.makeMeasureSpec(1080, View.MeasureSpec.EXACTLY));
        parent.layout(0, 0, 2400, 1080);
        OverlayPlacement.Spot spot = OverlayPlacement.place(overlay, parent,
                out -> OverlayPlacement.addVisible(gear, parent, out), 8);
        assertEquals(OverlayPlacement.Spot.TOP_END, spot);
        FrameLayout.LayoutParams params = (FrameLayout.LayoutParams) overlay.getLayoutParams();
        assertEquals(Gravity.TOP | Gravity.END, params.gravity);
        assertEquals(8, params.topMargin);
        assertEquals(8, params.getMarginEnd());
        gear.setVisibility(View.INVISIBLE);
        assertEquals(OverlayPlacement.Spot.TOP_START, OverlayPlacement.place(overlay, parent,
                out -> OverlayPlacement.addVisible(gear, parent, out), 8));
        assertEquals(Gravity.TOP | Gravity.START, ((FrameLayout.LayoutParams) overlay.getLayoutParams()).gravity);
        // The chosen corner is taken at once, and its margins keep it inside the safe area.
        assertEquals(OverlayPlacement.Spot.BOTTOM_END, OverlayPlacement.place(overlay, parent, null, 8,
                OverlayPlacement.Corner.BOTTOM_RIGHT));
        FrameLayout.LayoutParams corner = (FrameLayout.LayoutParams) overlay.getLayoutParams();
        assertEquals(Gravity.BOTTOM | Gravity.END, corner.gravity);
        assertEquals(8, corner.bottomMargin);
        assertEquals(8, corner.getMarginEnd());
    }

    @Test
    public void portraitCompactOverlayShiftsBelowShoulderButtonsWhenEdgesOverlapControls() {
        Activity activity = Robolectric.buildActivity(Activity.class).setup().get();
        FrameLayout parent = new FrameLayout(activity);
        View overlay = new View(activity);
        parent.addView(overlay, new FrameLayout.LayoutParams(584, 52, Gravity.TOP | Gravity.START));
        activity.setContentView(parent);
        parent.measure(View.MeasureSpec.makeMeasureSpec(786, View.MeasureSpec.EXACTLY),
                View.MeasureSpec.makeMeasureSpec(1704, View.MeasureSpec.EXACTLY));
        parent.layout(0, 0, 786, 1704);

        List<Rect> portraitControls = Arrays.asList(
                new Rect(233, 16, 329, 112), new Rect(345, 16, 441, 112), new Rect(457, 16, 553, 112),
                new Rect(20, 128, 164, 224), new Rect(622, 128, 766, 224),
                new Rect(20, 237, 164, 333), new Rect(622, 237, 766, 333),
                new Rect(31, 1395, 220, 1584), new Rect(16, 1592, 112, 1688),
                new Rect(229, 1560, 364, 1695), new Rect(404, 1542, 557, 1695),
                new Rect(575, 1404, 755, 1584), new Rect(674, 1592, 770, 1688));
        OverlayPlacement.Spot spot = OverlayPlacement.place(overlay, parent, out -> out.addAll(portraitControls), 16);
        assertNotNull(spot);
        FrameLayout.LayoutParams lp = (FrameLayout.LayoutParams) overlay.getLayoutParams();
        int top = (lp.gravity & Gravity.VERTICAL_GRAVITY_MASK) == Gravity.BOTTOM
                ? parent.getHeight() - lp.bottomMargin - 52 : lp.topMargin;
        Rect placed = new Rect(16, top, 16 + 584, top + 52);
        for (Rect control : portraitControls) {
            assertFalse("Portrait overlay " + placed + " overlaps " + control, Rect.intersects(placed, control));
        }
        // With a top cutout (like sunset's 91px), TOP_START shifts just below LB/RB (333) with smaller displacement.
        parent.setPadding(0, 91, 0, 0);
        OverlayPlacement.place(overlay, parent, out -> out.addAll(portraitControls), 16);
        lp = (FrameLayout.LayoutParams) overlay.getLayoutParams();
        int cutoutTop = parent.getPaddingTop() + lp.topMargin;
        Rect cutoutPlaced = new Rect(16, cutoutTop, 16 + 584, cutoutTop + 52);
        assertEquals(Gravity.TOP, lp.gravity & Gravity.VERTICAL_GRAVITY_MASK);
        assertTrue("Expected overlay below LB/RB (333): " + cutoutPlaced, cutoutPlaced.top > 333);
        for (Rect control : portraitControls) {
            assertFalse("Portrait cutout overlay " + cutoutPlaced + " overlaps " + control, Rect.intersects(cutoutPlaced, control));
        }
    }

    @Test
    public void freeDragOverlayReclampsAfterHiddenOrientationChangeAndMirrorsRtlAlignment() {
        // RTL alignment mirrors physical X so text hugs the physical edge it sits near.
        assertEquals(OverlayPlacement.Spot.TOP_START, OverlayDragController.alignmentSpotForNormalizedX(0.05f, false));
        assertEquals(OverlayPlacement.Spot.TOP_END, OverlayDragController.alignmentSpotForNormalizedX(0.95f, false));
        assertEquals(OverlayPlacement.Spot.TOP_END, OverlayDragController.alignmentSpotForNormalizedX(0.05f, true));
        assertEquals(OverlayPlacement.Spot.TOP_START, OverlayDragController.alignmentSpotForNormalizedX(0.95f, true));

        // Simulate bottom-right free-drag in landscape (2400x1080), hide (GONE), rotate to
        // portrait (1080x2400) while hidden, then show again with unchanged overlay pixel size.
        Activity activity = Robolectric.buildActivity(Activity.class).setup().get();
        FrameLayout parent = new FrameLayout(activity);
        View overlay = new View(activity);
        parent.addView(overlay, new FrameLayout.LayoutParams(400, 80, Gravity.TOP | Gravity.LEFT));
        activity.setContentView(parent);

        parent.measure(View.MeasureSpec.makeMeasureSpec(2400, View.MeasureSpec.EXACTLY),
                View.MeasureSpec.makeMeasureSpec(1080, View.MeasureSpec.EXACTLY));
        parent.layout(0, 0, 2400, 1080);

        assertTrue(OverlayDragController.applyNormalizedPosition(overlay, parent, 1.0f, 1.0f, 10));
        FrameLayout.LayoutParams landscapeLp = (FrameLayout.LayoutParams) overlay.getLayoutParams();
        assertTrue("Landscape bottom-right should sit beyond portrait width", landscapeLp.leftMargin > 1080);

        // Hide overlay and rotate to portrait while hidden -> applyNormalizedPosition refuses while GONE.
        overlay.setVisibility(View.GONE);
        parent.measure(View.MeasureSpec.makeMeasureSpec(1080, View.MeasureSpec.EXACTLY),
                View.MeasureSpec.makeMeasureSpec(2400, View.MeasureSpec.EXACTLY));
        parent.layout(0, 0, 1080, 2400);
        assertFalse(OverlayDragController.applyNormalizedPosition(overlay, parent, 1.0f, 1.0f, 10));

        // Transition back to VISIBLE with unchanged overlay pixel size and re-apply normalized position.
        overlay.setVisibility(View.VISIBLE);
        overlay.layout(0, 0, 400, 80);
        assertTrue(OverlayDragController.applyNormalizedPosition(overlay, parent, 1.0f, 1.0f, 10));
        FrameLayout.LayoutParams portraitLp = (FrameLayout.LayoutParams) overlay.getLayoutParams();
        assertTrue("Portrait left margin must keep overlay on-screen (" + portraitLp.leftMargin + ")",
                portraitLp.leftMargin >= 10 && portraitLp.leftMargin + 400 <= 1080);
        assertTrue("Portrait top margin must keep overlay on-screen (" + portraitLp.topMargin + ")",
                portraitLp.topMargin >= 10 && portraitLp.topMargin + 80 <= 2400);
    }

    /** AAU-24: attach skips obstacle collection while GONE and collects once per layout pass when visible. */
    @Test
    public void attachSkipsHiddenOverlayAndCollectsObstaclesOncePerLayout() {
        Activity activity = Robolectric.buildActivity(Activity.class).setup().get();
        FrameLayout parent = new FrameLayout(activity);
        View overlay = new View(activity);
        parent.addView(overlay, new FrameLayout.LayoutParams(WIDTH, HEIGHT, Gravity.TOP | Gravity.START));
        activity.setContentView(parent);
        parent.measure(View.MeasureSpec.makeMeasureSpec(2400, View.MeasureSpec.EXACTLY),
                View.MeasureSpec.makeMeasureSpec(1080, View.MeasureSpec.EXACTLY));
        parent.layout(0, 0, 2400, 1080);

        java.util.concurrent.atomic.AtomicInteger collects = new java.util.concurrent.atomic.AtomicInteger();
        Runnable detach = OverlayPlacement.attach(overlay, parent, out -> {
            collects.incrementAndGet();
            out.add(new Rect(0, 0, 50, 50));
        }, () -> OverlayPlacement.Corner.TOP_LEFT, null);
        try {
            overlay.setVisibility(View.GONE);
            parent.getViewTreeObserver().dispatchOnGlobalLayout();
            assertEquals("no obstacle traversal while overlay is GONE", 0, collects.get());

            overlay.setVisibility(View.VISIBLE);
            parent.getViewTreeObserver().dispatchOnGlobalLayout();
            assertEquals("single obstacle traversal per visible layout pass", 1, collects.get());
        } finally {
            detach.run();
        }
    }

    @Test
    public void placeCollectedPlacesWithoutRecollectingAndSkipsHiddenOverlay() {
        Activity activity = Robolectric.buildActivity(Activity.class).setup().get();
        FrameLayout parent = new FrameLayout(activity);
        View overlay = new View(activity);
        parent.addView(overlay, new FrameLayout.LayoutParams(WIDTH, HEIGHT, Gravity.TOP | Gravity.START));
        activity.setContentView(parent);
        parent.measure(View.MeasureSpec.makeMeasureSpec(2400, View.MeasureSpec.EXACTLY),
                View.MeasureSpec.makeMeasureSpec(1080, View.MeasureSpec.EXACTLY));
        parent.layout(0, 0, 2400, 1080);

        overlay.setVisibility(View.GONE);
        assertNull(OverlayPlacement.placeCollected(overlay, parent, Collections.emptyList(), 8,
                OverlayPlacement.Corner.TOP_LEFT));

        overlay.setVisibility(View.VISIBLE);
        List<Rect> obstacles = Collections.singletonList(new Rect(0, 0, 120, 120));
        assertEquals(OverlayPlacement.Spot.TOP_END,
                OverlayPlacement.placeCollected(overlay, parent, obstacles, 8, OverlayPlacement.Corner.TOP_LEFT));
        assertEquals(Gravity.TOP | Gravity.END, ((FrameLayout.LayoutParams) overlay.getLayoutParams()).gravity);
    }
}

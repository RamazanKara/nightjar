package com.limelight;

import android.app.Application;
import android.os.Looper;
import android.widget.GridView;
import android.widget.TextView;

import androidx.appcompat.app.AlertDialog;

import com.limelight.PcViewLifecycleTest.Library;
import com.limelight.nvstream.http.ComputerDetails;
import com.limelight.nvstream.http.PairingManager;

import org.junit.Test;
import org.junit.runner.RunWith;
import org.robolectric.RuntimeEnvironment;
import org.robolectric.Shadows;
import org.robolectric.android.controller.ActivityController;
import org.robolectric.annotation.Config;
import org.robolectric.util.ReflectionHelpers;

import java.util.concurrent.CountDownLatch;

import static com.limelight.PcViewTestSupport.*;
import static org.junit.Assert.*;

/**
 * Tests {@link PcView} gamepad/D-pad focus restoration, TV overscan/tile layout, selection rings,
 * footer navigation, and options hints.
 */
@RunWith(org.robolectric.RobolectricTestRunner.class)
@Config(sdk = 28, application = Application.class, shadows = PcViewLifecycleTest.NoNativeMoonBridge.class,
        instrumentedPackages = "com.limelight.nvstream.jni")
public class PcViewFocusAndTvTest {
    private final PcViewTestSupport support = new PcViewTestSupport();

    @Test
    public void backFromAStreamAPadDroveThePcThatRunsTheGameHoldsFocus() {
        // A real stream on the Retroid: after Disconnect no card had focus, so a pad or a remote could not act at once.
        ActivityController<Library> controller = support.pairingScreen(new CountDownLatch(0), 47989);
        try {
            Library screen = controller.get();
            support.report(pc("ready", "Office", ComputerDetails.State.ONLINE, PairingManager.PairState.PAIRED));
            ComputerDetails running = pc("running", "Den", ComputerDetails.State.ONLINE, PairingManager.PairState.PAIRED);
            running.runningGameId = 7;
            support.report(running);
            GridView grid = screen.findViewById(R.id.fragmentView);
            assertEquals("Den", ((PcView.ComputerObject) grid.getItemAtPosition(0)).details.name);
            grid.setSelection(1);

            // The stream: this screen goes away, the pad leaves touch mode, and it comes back with focus off the list.
            controller.pause().stop();
            com.limelight.ui.TvScreensPreviewTest.leaveTouchMode(screen);
            assertTrue(screen.findViewById(R.id.shell_bar).requestFocus());
            assertFalse("the list starts without focus", grid.hasFocus());
            // This test's manager knows no PCs, so a resume with it would drop them; the real one keeps them.
            Object manager = ReflectionHelpers.getField(screen, "managerBinder");
            ReflectionHelpers.setField(screen, "managerBinder", null);
            controller.restart().resume();
            ReflectionHelpers.setField(screen, "managerBinder", manager);
            assertEquals(3, grid.getCount());
            screen.onWindowFocusChanged(true);
            Shadows.shadowOf(Looper.getMainLooper()).idle();

            assertTrue("the list holds focus", grid.hasFocus());
            assertFalse(grid.isInTouchMode());
            assertEquals("the PC that runs the game", "Den",
                    ((PcView.ComputerObject) grid.getSelectedItem()).details.name);
        } finally {
            controller.pause().stop().destroy();
        }
    }

    @Test
    public void backFromAPadsDisconnectInTouchModeThePcThatRunsTheGameShowsTheRing() {
        // On the Retroid this window kept the touch mode of the tap that started the stream, the list focused with nothing
        // selected: no ring until a first pad press, which only brought the ring.
        ActivityController<Library> controller = support.pairingScreen(new CountDownLatch(0), 47989);
        try {
            Library screen = controller.get();
            support.report(pc("ready", "Office", ComputerDetails.State.ONLINE, PairingManager.PairState.PAIRED));
            ComputerDetails running = pc("running", "Den", ComputerDetails.State.ONLINE, PairingManager.PairState.PAIRED);
            running.runningGameId = 7;
            support.report(running);
            GridView grid = screen.findViewById(R.id.fragmentView);
            controller.pause().stop();
            // The stream menu's sheet saw the pad's A on Disconnect.
            com.limelight.ui.InputSource.remember(com.limelight.ui.InputSource.PAD);
            Object manager = ReflectionHelpers.getField(screen, "managerBinder");
            ReflectionHelpers.setField(screen, "managerBinder", null);
            controller.restart().resume();
            ReflectionHelpers.setField(screen, "managerBinder", manager);
            Object root = ReflectionHelpers.callInstanceMethod(screen.getWindow().getDecorView(), "getViewRootImpl");
            ReflectionHelpers.callInstanceMethod(root, "ensureTouchMode", ReflectionHelpers.ClassParameter.from(boolean.class, true));
            grid.requestFocus();
            assertTrue(grid.isInTouchMode());
            assertTrue(grid.hasFocus());
            screen.onWindowFocusChanged(true);
            Shadows.shadowOf(Looper.getMainLooper()).idle();

            assertFalse("the ring shows", grid.isInTouchMode());
            assertTrue(grid.hasFocus());
            assertEquals("Den", ((PcView.ComputerObject) grid.getSelectedItem()).details.name);
        } finally {
            com.limelight.ui.InputSource.remember(null);
            controller.pause().stop().destroy();
        }
    }

    /** One paired PC: the user's list, with the page's title and its Add PC. */
    private ActivityController<Library> readyScreen() {
        ActivityController<Library> controller = support.emptyScreen(new CountDownLatch(0));
        support.report(pc("host-uuid", "PC", ComputerDetails.State.ONLINE, PairingManager.PairState.PAIRED));
        return controller;
    }

    @Test
    public void rightFromThePcCardStepsOntoItsOverflowButtonThenOntoAddPc() {
        rightStepsOntoTheOverflowButtonThenOntoAddPc();
    }

    /** A TV's PC card and its Add PC button keep the same way out. */
    @Test
    @Config(qualifiers = "w960dp-h540dp-land-television-xhdpi")
    public void rightFromATelevisionPcTileStepsOntoItsOverflowButtonThenOntoAddPc() {
        rightStepsOntoTheOverflowButtonThenOntoAddPc();
    }

    private void rightStepsOntoTheOverflowButtonThenOntoAddPc() {
        ActivityController<Library> controller = readyScreen();
        try {
            Library screen = controller.get();
            GridView grid = screen.findViewById(R.id.fragmentView);
            android.view.View add = screen.findViewById(R.id.manuallyAddPc);
            assertNotNull(add);
            assertEquals(1, grid.getCount());
            assertTrue(grid.requestFocusFromTouch());
            grid.setSelection(0);
            android.view.View root = screen.findViewById(android.R.id.content);
            int w = screen.getResources().getDisplayMetrics().widthPixels;
            int h = screen.getResources().getDisplayMetrics().heightPixels;
            root.measure(android.view.View.MeasureSpec.makeMeasureSpec(w, android.view.View.MeasureSpec.EXACTLY),
                    android.view.View.MeasureSpec.makeMeasureSpec(h, android.view.View.MeasureSpec.EXACTLY));
            root.layout(0, 0, w, h);
            android.view.View more = grid.getSelectedView().findViewById(R.id.grid_more);
            assertNotNull(more);
            assertFalse(more.isHovered());
            grid.dispatchKeyEvent(new android.view.KeyEvent(android.view.KeyEvent.ACTION_DOWN, android.view.KeyEvent.KEYCODE_DPAD_RIGHT));
            assertTrue("the first Right marks the overflow button", more.isHovered());
            assertTrue(grid.hasFocus());
            grid.dispatchKeyEvent(new android.view.KeyEvent(android.view.KeyEvent.ACTION_DOWN, android.view.KeyEvent.KEYCODE_DPAD_RIGHT));
            assertTrue("the second Right reaches Add PC", add.hasFocus());
            assertFalse(more.isHovered());
        } finally {
            controller.pause().stop().destroy();
        }
    }

    /**
     * The footer under the PCs (still looking, How to connect) was placed with a translation, which focus search ignores:
     * Down from the last PC skipped to Add PC and the link was out of the D-pad's reach. It is laid out by its top margin
     * now, and while it shows, the list, its link and Add PC follow each other.
     */
    @Test
    @Config(qualifiers = "w411dp-h891dp-xxhdpi")
    public void theListFooterIsLaidOutUnderTheLastPcAndItsLinkIsOnTheDpadPath() {
        ActivityController<Library> controller = readyScreen();
        try {
            Library screen = controller.get();
            GridView grid = screen.findViewById(R.id.fragmentView);
            android.view.View footer = screen.findViewById(R.id.pc_list_footer);
            android.view.View help = screen.findViewById(R.id.pc_list_help);
            android.view.View add = screen.findViewById(R.id.manuallyAddPc);
            android.view.View root = screen.getWindow().getDecorView();
            int w = screen.getResources().getDisplayMetrics().widthPixels;
            int h = screen.getResources().getDisplayMetrics().heightPixels;
            for (int pass = 0; pass < 2; pass++) {
                root.measure(android.view.View.MeasureSpec.makeMeasureSpec(w, android.view.View.MeasureSpec.EXACTLY),
                        android.view.View.MeasureSpec.makeMeasureSpec(h, android.view.View.MeasureSpec.EXACTLY));
                root.layout(0, 0, w, h);
                screen.placeListFooter();
            }
            assertEquals(android.view.View.VISIBLE, footer.getVisibility());
            assertEquals("placed by layout, not drawn somewhere else", 0f, footer.getTranslationY(), 0f);
            android.view.View last = grid.getChildAt(grid.getChildCount() - 1);
            int[] lastAt = new int[2];
            int[] footerAt = new int[2];
            last.getLocationInWindow(lastAt);
            footer.getLocationInWindow(footerAt);
            assertEquals(lastAt[1] + last.getHeight() + screen.getResources().getDimensionPixelSize(R.dimen.space_l), footerAt[1]);

            assertEquals(R.id.pc_list_help, grid.getNextFocusDownId());
            assertEquals(R.id.fragmentView, help.getAccessibilityTraversalAfter());
            assertTrue(grid.requestFocus());
            assertSame("Down from the last PC reaches the link", help, grid.focusSearch(android.view.View.FOCUS_DOWN));
            assertSame(grid, help.focusSearch(android.view.View.FOCUS_UP));
            assertTrue("the + stays a stop", add.isFocusable());

            // Hidden (here: the list is replaced by the empty state), the link drops out of the path again.
            screen.findViewById(R.id.pcFragmentContainer).setVisibility(android.view.View.GONE);
            screen.placeListFooter();
            assertEquals(android.view.View.INVISIBLE, footer.getVisibility());
            assertEquals(android.view.View.NO_ID, grid.getNextFocusDownId());
        } finally {
            controller.pause().stop().destroy();
        }
    }

    /**
     * TV run on a TCL C6K: Right on Settings, the last tab, jumped to the PC tile below it, and the next Select asked
     * the PC to pair. Right there stays on Settings; Down still reaches the tiles.
     */
    @Test
    @Config(qualifiers = "w960dp-h540dp-land-television-xhdpi")
    public void onATelevisionRightOnTheLastShellTabStaysThere() {
        ActivityController<Library> controller = readyScreen();
        try {
            Library screen = controller.get();
            com.limelight.ui.TvScreensPreviewTest.leaveTouchMode(screen);
            android.view.View root = screen.getWindow().getDecorView();
            int w = screen.getResources().getDisplayMetrics().widthPixels;
            int h = screen.getResources().getDisplayMetrics().heightPixels;
            root.measure(android.view.View.MeasureSpec.makeMeasureSpec(w, android.view.View.MeasureSpec.EXACTLY),
                    android.view.View.MeasureSpec.makeMeasureSpec(h, android.view.View.MeasureSpec.EXACTLY));
            root.layout(0, 0, w, h);
            android.view.View settings = screen.findViewById(R.id.shell_settings);
            android.view.View pcs = screen.findViewById(R.id.shell_pcs);
            assertTrue(settings.requestFocus());
            // Along the bar's own controls, never down to a card or Add PC.
            android.view.View bar = screen.findViewById(R.id.shell_top);
            android.view.View beside = settings.focusSearch(android.view.View.FOCUS_RIGHT);
            assertNotNull(beside);
            assertSame("Right on the last tab stays in the bar", beside, bar.findViewById(beside.getId()));
            assertSame("Left still walks the bar", pcs, settings.focusSearch(android.view.View.FOCUS_LEFT));
            android.view.View below = settings.focusSearch(android.view.View.FOCUS_DOWN);
            assertNotNull(below);
            assertNotSame("Down leaves the bar", settings, below);
            assertEquals("the other tabs still lead on", android.view.View.NO_ID, pcs.getNextFocusRightId());
        } finally {
            controller.pause().stop().destroy();
        }
    }

    /** nightjar#7: TV D-pad Down from the PCs tab explicitly targets fragmentView so focus lands on the first PC card. */
    @Test
    @Config(qualifiers = "w960dp-h540dp-land-television-xhdpi")
    public void onATelevisionDpadDownFromPcsTabTargetsFragmentView() {
        ActivityController<Library> controller = readyScreen();
        try {
            Library screen = controller.get();
            com.limelight.ui.TvScreensPreviewTest.leaveTouchMode(screen);
            android.view.View root = screen.getWindow().getDecorView();
            int w = screen.getResources().getDisplayMetrics().widthPixels;
            int h = screen.getResources().getDisplayMetrics().heightPixels;
            root.measure(android.view.View.MeasureSpec.makeMeasureSpec(w, android.view.View.MeasureSpec.EXACTLY),
                    android.view.View.MeasureSpec.makeMeasureSpec(h, android.view.View.MeasureSpec.EXACTLY));
            root.layout(0, 0, w, h);
            android.view.View pcs = screen.findViewById(R.id.shell_pcs);
            GridView grid = screen.findViewById(R.id.fragmentView);
            assertEquals(R.id.fragmentView, pcs.getNextFocusDownId());
            assertTrue(pcs.requestFocus());
            assertSame("D-pad Down from PCs tab lands on fragmentView", grid, pcs.focusSearch(android.view.View.FOCUS_DOWN));
        } finally {
            controller.pause().stop().destroy();
        }
    }

    /** The row started at x=330 with the title at x=96, and the capsule 8 px below Home's. */
    @Test
    @Config(qualifiers = "w960dp-h540dp-land-television-xhdpi")
    public void onATelevisionTheCapsuleIsHomesAndTheRowStartsUnderTheTitle() {
        ActivityController<Library> controller = readyScreen();
        try {
            Library screen = controller.get();
            support.report(pc("b", "Beta", ComputerDetails.State.ONLINE, PairingManager.PairState.PAIRED));
            assertEquals(com.limelight.console.HomeShellTest.tvCapsule(), com.limelight.ui.TvAudit.topCapsule(screen));
            GridView grid = screen.findViewById(R.id.fragmentView);
            assertEquals(96, laidOutLeft(screen.findViewById(R.id.pc_title)));
            assertEquals(96, laidOutLeft(grid.getChildAt(0).findViewById(R.id.grid_card)));
        } finally {
            controller.pause().stop().destroy();
        }
    }

    /** Bigger hosts' words: the update line wraps inside its card instead of ending in dots. */
    @Test
    @Config(qualifiers = "de-w960dp-h540dp-land-television-xhdpi")
    public void aLongUpdateLineWrapsInsideItsCard() {
        android.view.LayoutInflater inflater = android.view.LayoutInflater.from(new android.view.ContextThemeWrapper(
                RuntimeEnvironment.getApplication(), R.style.AppTheme));
        android.view.View card = inflater.inflate(R.layout.pc_grid_item, null);
        android.widget.TextView update = card.findViewById(R.id.grid_update);
        assertEquals(2, update.getMaxLines());
    }

    /** The tabs draw the ring themselves: when focus left for the page below, the ring stayed on Settings beside the new one. */
    @Test
    @Config(qualifiers = "w960dp-h540dp-land-television-xhdpi")
    public void theTabsRingGoesWithFocus() throws java.io.IOException {
        ActivityController<Library> controller = readyScreen();
        try {
            Library screen = controller.get();
            Object root = ReflectionHelpers.callInstanceMethod(screen.getWindow().getDecorView(), "getViewRootImpl");
            ReflectionHelpers.callInstanceMethod(root, "ensureTouchMode", ReflectionHelpers.ClassParameter.from(boolean.class, false));
            android.view.View tabs = screen.findViewById(R.id.shell_bar_items);
            android.view.View plus = screen.findViewById(R.id.manuallyAddPc);
            plus.setVisibility(android.view.View.VISIBLE);
            android.view.View settings = screen.findViewById(R.id.shell_settings);
            assertTrue(settings.requestFocus());
            android.view.View pcs = screen.findViewById(R.id.shell_pcs);
            assertTrue(pcs.isSelected());
            int reach = com.limelight.ui.PageMetrics.ringReach(settings.getContext());
            assertTrue("the frame around Settings must stay clear of the selected PCs tab",
                    settings.getLeft() - reach > pcs.getRight());
            com.limelight.ui.TvScreensPreviewTest.previewIfRequested(screen, "pc-tabs-focus");
            org.robolectric.Shadows.shadowOf(tabs).clearWasInvalidated();
            assertTrue(plus.requestFocus());
            assertTrue(org.robolectric.Shadows.shadowOf(tabs).wasInvalidated());
        } finally {
            controller.pause().stop().destroy();
        }
    }

    /**
     * Shield TV, Android 11: the PCs page opened with the title naming the first PC and the hints offering OK, but its tile
     * had no ring, glow or scale until Right ringed the second. The grid, handed an empty adapter, took no focus until the
     * adapter reported the PCs, so the focus came from inside its first layout, which had already left the tile unmarked.
     */
    @Test
    @Config(qualifiers = "w960dp-h540dp-land-television-xhdpi")
    public void onATelevisionTheFirstPcWearsTheRingBeforeAnyKey() {
        ActivityController<Library> controller = support.emptyScreen(new CountDownLatch(0));
        try {
            Library screen = controller.get();
            com.limelight.ui.TvScreensPreviewTest.leaveTouchMode(screen);
            Shadows.shadowOf(Looper.getMainLooper()).idle();
            // As polling starts, the manager reports every PC it knows, one after the other, before the list is laid out.
            support.polling[0].notifyComputerUpdated(pc("a", "Alpha", ComputerDetails.State.ONLINE, PairingManager.PairState.PAIRED));
            support.polling[0].notifyComputerUpdated(pc("b", "Beta", ComputerDetails.State.ONLINE, PairingManager.PairState.PAIRED));
            Shadows.shadowOf(Looper.getMainLooper()).idle();

            GridView grid = screen.findViewById(R.id.fragmentView);
            assertEquals(2, grid.getCount());
            assertFalse(grid.isInTouchMode());
            assertTrue("the list holds focus", grid.isFocused());
            assertEquals(0, grid.getSelectedItemPosition());
            assertEquals("Alpha", ((PcView.ComputerObject) grid.getSelectedItem()).details.name);
            assertTrue("the first tile wears the ring with no key pressed", wearsRing(grid, 0));
            assertFalse(wearsRing(grid, 1));

            assertTrue("both tiles share a row", grid.getNumColumns() > 1);
            grid.dispatchKeyEvent(new android.view.KeyEvent(android.view.KeyEvent.ACTION_DOWN, android.view.KeyEvent.KEYCODE_DPAD_RIGHT));
            Shadows.shadowOf(Looper.getMainLooper()).idle();
            assertEquals(1, grid.getSelectedItemPosition());
            assertTrue("Right moves the ring to the second tile", wearsRing(grid, 1));
            assertFalse(wearsRing(grid, 0));
        } finally {
            controller.pause().stop().destroy();
        }
    }

    /** A PC that changes group moves in the sorted list; the ring moves with it, so OK acts on the PC it shows. */
    @Test
    @Config(qualifiers = "w960dp-h540dp-land-television-xhdpi")
    public void theRingFollowsItsPcWhenARefreshSortsItBehindAnother() {
        ActivityController<Library> controller = support.emptyScreen(new CountDownLatch(0));
        try {
            Library screen = controller.get();
            com.limelight.ui.TvScreensPreviewTest.leaveTouchMode(screen);
            Shadows.shadowOf(Looper.getMainLooper()).idle();
            support.report(pc("a", "Alpha", ComputerDetails.State.ONLINE, PairingManager.PairState.PAIRED));
            support.report(pc("b", "Beta", ComputerDetails.State.ONLINE, PairingManager.PairState.PAIRED));
            GridView grid = screen.findViewById(R.id.fragmentView);
            assertTrue("the list holds focus", grid.hasFocus());
            assertEquals(0, grid.getSelectedItemPosition());
            assertEquals("Alpha", ((PcView.ComputerObject) grid.getSelectedItem()).details.name);

            // Alpha stops answering: the PCs that answer come first, so Beta overtakes it.
            support.report(pc("a", "Alpha", ComputerDetails.State.OFFLINE, PairingManager.PairState.PAIRED));
            assertEquals("Beta", ((PcView.ComputerObject) grid.getItemAtPosition(0)).details.name);
            assertEquals(1, grid.getSelectedItemPosition());
            assertEquals("Alpha", ((PcView.ComputerObject) grid.getSelectedItem()).details.name);
            assertTrue("the ring is on Alpha's tile", wearsRing(grid, 1));
            assertFalse(wearsRing(grid, 0));
        } finally {
            controller.pause().stop().destroy();
        }
    }

    /** A touched phone keeps no selection as its first PCs arrive: no row wears the ring until a key is pressed. */
    @Test
    @Config(qualifiers = "w411dp-h891dp-xxhdpi")
    public void onATouchedPhoneTheFirstPcsWearNoRing() {
        ActivityController<Library> controller = support.emptyScreen(new CountDownLatch(0));
        try {
            Library screen = controller.get();
            Object root = ReflectionHelpers.callInstanceMethod(screen.getWindow().getDecorView(), "getViewRootImpl");
            ReflectionHelpers.callInstanceMethod(root, "ensureTouchMode", ReflectionHelpers.ClassParameter.from(boolean.class, true));
            Shadows.shadowOf(Looper.getMainLooper()).idle();
            support.polling[0].notifyComputerUpdated(pc("a", "Alpha", ComputerDetails.State.ONLINE, PairingManager.PairState.PAIRED));
            support.polling[0].notifyComputerUpdated(pc("b", "Beta", ComputerDetails.State.ONLINE, PairingManager.PairState.PAIRED));
            Shadows.shadowOf(Looper.getMainLooper()).idle();

            GridView grid = screen.findViewById(R.id.fragmentView);
            assertTrue(grid.isInTouchMode());
            assertTrue(grid.getChildCount() > 0);
            assertTrue("a phone lists PCs as rows", grid.getChildAt(0) instanceof com.limelight.ui.PcRow);
            assertFalse(grid.isFocused());
            assertEquals(android.widget.AdapterView.INVALID_POSITION, grid.getSelectedItemPosition());
            for (int i = 0; i < grid.getChildCount(); i++) {
                assertFalse(grid.getChildAt(i).isSelected());
            }
        } finally {
            controller.pause().stop().destroy();
        }
    }

    /** With a remote a sheet opens with the ring on its first row. */
    @Test
    @Config(qualifiers = "w960dp-h540dp-land-television-xhdpi")
    public void aSheetOpensWithItsFirstRowFocused() {
        ActivityController<Library> controller = support.pairingScreen(new CountDownLatch(0), 47989);
        try {
            Library screen = controller.get();
            Object root = ReflectionHelpers.callInstanceMethod(screen.getWindow().getDecorView(), "getViewRootImpl");
            ReflectionHelpers.callInstanceMethod(root, "ensureTouchMode", ReflectionHelpers.ClassParameter.from(boolean.class, false));
            com.limelight.ui.ActionSheet sheet = new com.limelight.ui.ActionSheet(screen, screen.getString(R.string.title_add_pc));
            sheet.addAction(R.drawable.ic_keyboard, screen.getString(R.string.addpc_type_address));
            sheet.addAction(R.drawable.ic_camera, screen.getString(R.string.addpc_scan_qr));
            sheet.show();
            org.robolectric.Shadows.shadowOf(android.os.Looper.getMainLooper()).idle();
            android.view.View dropped = sheet.getCurrentFocus();
            if (dropped != null) dropped.clearFocus();
            sheet.getWindow().getDecorView().clearFocus();
            sheet.onWindowFocusChanged(true);
            android.view.View focus = sheet.getCurrentFocus();
            assertNotNull(focus);
            assertTrue(focus.getClass().getName(), focus.isClickable());
            // Seen on a TV: the sheet's scroll began at the row and cut the top of its ring.
            android.view.View scroll = focus;
            while (!(scroll instanceof androidx.core.widget.NestedScrollView)) scroll = (android.view.View) scroll.getParent();
            android.graphics.Rect row = new android.graphics.Rect(0, 0, focus.getWidth(), focus.getHeight());
            ((android.view.ViewGroup) scroll).offsetDescendantRectToMyCoords(focus, row);
            assertTrue("the ring has " + (row.top - scroll.getScrollY()) + " px over the row",
                    row.top - scroll.getScrollY() >= com.limelight.ui.PageMetrics.ringReach(screen));
            sheet.dismiss();
        } finally {
            controller.pause().stop().destroy();
        }
    }

    /** The link wears the ring every control wears, not a Material stroke of its own. */
    @Test
    public void howToConnectWearsTheGlassRing() {
        ActivityController<Library> controller = support.pairingScreen(new CountDownLatch(0), 47989);
        try {
            assertTrue(controller.get().findViewById(R.id.pc_list_help) instanceof com.limelight.ui.GlassButton);
        } finally {
            controller.pause().stop().destroy();
        }
    }

    /** The words of "How to connect" start where the words above them start, not a few dots beside them. */
    @Test
    public void howToConnectLinesUpWithTheLineAboveIt() {
        ActivityController<Library> controller = support.pairingScreen(new CountDownLatch(0), 47989);
        try {
            Library screen = controller.get();
            android.view.View help = screen.findViewById(R.id.pc_list_help);
            android.view.ViewGroup row = (android.view.ViewGroup) screen.findViewById(R.id.pc_list_spinner).getParent();
            android.view.ViewGroup footer = (android.view.ViewGroup) help.getParent();
            footer.measure(android.view.View.MeasureSpec.makeMeasureSpec(1000, android.view.View.MeasureSpec.EXACTLY),
                    android.view.View.MeasureSpec.makeMeasureSpec(0, android.view.View.MeasureSpec.UNSPECIFIED));
            footer.layout(0, 0, 1000, footer.getMeasuredHeight());
            assertEquals(row.getLeft() + row.getChildAt(1).getLeft(), help.getLeft() + help.getPaddingLeft());
        } finally {
            controller.pause().stop().destroy();
        }
    }

    /** Three PCs on a 1080p TV: two to a row from the page's margin, inside the overscan, with Add PC clear of them and still reachable. */
    @Test
    @Config(qualifiers = "w960dp-h540dp-land-television-xhdpi")
    public void onATelevisionThreePcsStandTwoToARowAndAddPcStaysClearAndReachable() {
        ActivityController<Library> controller = support.pairingScreen(new CountDownLatch(0), 47989);
        try {
            Library screen = controller.get();
            support.report(pc("b", "Beta", ComputerDetails.State.ONLINE, PairingManager.PairState.PAIRED));
            support.report(pc("c", "Gamma", ComputerDetails.State.OFFLINE, PairingManager.PairState.PAIRED));
            GridView grid = screen.findViewById(R.id.fragmentView);
            assertEquals(3, grid.getCount());
            android.view.View root = screen.findViewById(android.R.id.content);
            int w = screen.getResources().getDisplayMetrics().widthPixels;
            int h = screen.getResources().getDisplayMetrics().heightPixels;
            root.measure(android.view.View.MeasureSpec.makeMeasureSpec(w, android.view.View.MeasureSpec.EXACTLY),
                    android.view.View.MeasureSpec.makeMeasureSpec(h, android.view.View.MeasureSpec.EXACTLY));
            root.layout(0, 0, w, h);
            assertEquals("two to a row", grid.getChildAt(0).getTop(), grid.getChildAt(1).getTop());
            assertEquals("the third starts the next", grid.getChildAt(0).getLeft(), grid.getChildAt(2).getLeft());
            assertTrue(grid.getChildAt(2).getTop() >= grid.getChildAt(0).getBottom());
            int margin = com.limelight.ui.PageMetrics.of(screen).marginPx();
            android.view.View add = screen.findViewById(R.id.manuallyAddPc);
            android.graphics.Rect addRect = new android.graphics.Rect();
            add.getGlobalVisibleRect(addRect);
            for (int i = 0; i < grid.getChildCount(); i++) {
                android.view.View card = grid.getChildAt(i).findViewById(R.id.grid_card);
                android.graphics.Rect cardRect = new android.graphics.Rect();
                card.getGlobalVisibleRect(cardRect);
                assertFalse("Add PC clear of card " + i, android.graphics.Rect.intersects(addRect, cardRect));
                assertTrue("card " + i + " inside the page's margins: " + cardRect, cardRect.left >= margin && cardRect.right <= w - margin);
                assertEquals("card " + i + " whole on the page", grid.getChildAt(i).getHeight(), cardRect.height());
            }
            assertTrue(grid.requestFocusFromTouch());
            grid.setSelection(2);
            root.measure(android.view.View.MeasureSpec.makeMeasureSpec(w, android.view.View.MeasureSpec.EXACTLY),
                    android.view.View.MeasureSpec.makeMeasureSpec(h, android.view.View.MeasureSpec.EXACTLY));
            root.layout(0, 0, w, h);
            grid.dispatchKeyEvent(new android.view.KeyEvent(android.view.KeyEvent.ACTION_DOWN, android.view.KeyEvent.KEYCODE_DPAD_RIGHT));
            grid.dispatchKeyEvent(new android.view.KeyEvent(android.view.KeyEvent.ACTION_DOWN, android.view.KeyEvent.KEYCODE_DPAD_RIGHT));
            assertTrue("Right past the last card reaches Add PC", add.hasFocus());
        } finally {
            controller.pause().stop().destroy();
        }
    }

    @Test
    public void theOptionsHintStaysInItsPlaceWhilePointerAndKeysTakeTurns() {
        ActivityController<Library> controller = support.pairingScreen(new CountDownLatch(0), 47989);
        try {
            Library screen = controller.get();
            support.report(pc("a", "Alpha", ComputerDetails.State.ONLINE, PairingManager.PairState.PAIRED));
            android.view.View hint = screen.findViewById(R.id.pc_options_hint);
            long now = android.os.SystemClock.uptimeMillis();
            screen.dispatchKeyEvent(new android.view.KeyEvent(now, now, android.view.KeyEvent.ACTION_DOWN,
                    android.view.KeyEvent.KEYCODE_DPAD_DOWN, 0));
            assertEquals(android.view.View.VISIBLE, hint.getVisibility());
            screen.dispatchTouchEvent(android.view.MotionEvent.obtain(now, now, android.view.MotionEvent.ACTION_DOWN, 1, 1, 0));
            // Invisible, not gone: the list above must not change size on every switch.
            assertEquals(android.view.View.INVISIBLE, hint.getVisibility());
        } finally {
            controller.pause().stop().destroy();
        }
    }

    /** The PC list and its pairing PIN on a 1080p TV: readable text, nothing read or focused in the overscan band. */
    @Test
    @Config(qualifiers = "w960dp-h540dp-land-television-xhdpi")
    @org.robolectric.annotation.GraphicsMode(org.robolectric.annotation.GraphicsMode.Mode.NATIVE)
    public void onATelevisionThePcListAndItsPinKeepTheirTextReadableAndInsideTheOverscan() throws Exception {
        ActivityController<Library> controller = support.pairingScreen(new CountDownLatch(1), 47989);
        Thread worker = null;
        try {
            Library screen = controller.get();
            // The PIN for the one unpaired PC first, then the list once two more PCs have joined it.
            GridView grid = screen.findViewById(R.id.fragmentView);
            grid.performItemClick(null, 0, 0);
            worker = ReflectionHelpers.getField(screen.hostActions(), "pairingThread");
            AlertDialog dialog = ReflectionHelpers.getField(screen.hostActions(), "pairingDialog");
            assertTrue(dialog.isShowing());
            assertEquals(java.util.Collections.emptyList(), com.limelight.ui.TvAudit.findings(dialog));
            dialog.findViewById(R.id.pairing_cinema_cancel).performClick();
            Shadows.shadowOf(Looper.getMainLooper()).idle();
            support.report(pc("b", "Beta", ComputerDetails.State.ONLINE, PairingManager.PairState.PAIRED));
            support.report(pc("c", "Gamma", ComputerDetails.State.OFFLINE, PairingManager.PairState.PAIRED));
            Shadows.shadowOf(Looper.getMainLooper()).idle();
            assertEquals(java.util.Collections.emptyList(), com.limelight.ui.TvAudit.findings(screen));
            com.limelight.ui.TvScreensPreviewTest.previewIfRequested(screen, "PcView-three");
        } finally {
            controller.pause().stop().destroy();
            if (worker != null) worker.join(5000);
        }
    }

    @Test
    @Config(qualifiers = "w960dp-h540dp-land-television-xhdpi")
    public void onATelevisionDpadDownFromThePcsTabFocusesTheFirstPcCard() {
        ActivityController<Library> controller = support.pairingScreen(new CountDownLatch(0), 47989);
        try {
            Library screen = controller.get();
            support.report(pc("b", "Beta", ComputerDetails.State.ONLINE, PairingManager.PairState.PAIRED));
            support.report(pc("c", "Gamma", ComputerDetails.State.ONLINE, PairingManager.PairState.PAIRED));
            Shadows.shadowOf(Looper.getMainLooper()).idle();
            com.limelight.ui.TvScreensPreviewTest.leaveTouchMode(screen);
            GridView grid = screen.findViewById(R.id.fragmentView);
            grid.setSelection(1);
            android.view.View pcsTab = screen.findViewById(R.id.shell_pcs);
            assertNotNull(pcsTab);
            assertTrue(pcsTab.requestFocus());
            assertTrue(pcsTab.isFocused());

            long now = android.os.SystemClock.uptimeMillis();
            assertTrue(screen.dispatchKeyEvent(new android.view.KeyEvent(now, now,
                    android.view.KeyEvent.ACTION_DOWN, android.view.KeyEvent.KEYCODE_DPAD_DOWN, 0)));
            assertTrue("grid takes focus on D-pad Down from PCs tab", grid.hasFocus());
            assertEquals("D-pad Down lands on the first PC card", 0, grid.getSelectedItemPosition());
        } finally {
            controller.pause().stop().destroy();
        }
    }

    /** Add PC stands in the page's head, over the cards: Down from it comes back to the PC that was selected. */
    @Test
    @Config(qualifiers = "w960dp-h540dp-land-television-xhdpi")
    public void onATelevisionDownFromAddPcReturnsToTheSelectedPc() {
        ActivityController<Library> controller = support.pairingScreen(new CountDownLatch(0), 47989);
        try {
            Library screen = controller.get();
            support.report(pc("b", "Beta", ComputerDetails.State.ONLINE, PairingManager.PairState.PAIRED));
            support.report(pc("c", "Gamma", ComputerDetails.State.ONLINE, PairingManager.PairState.PAIRED));
            Shadows.shadowOf(Looper.getMainLooper()).idle();
            com.limelight.ui.TvScreensPreviewTest.leaveTouchMode(screen);
            GridView grid = screen.findViewById(R.id.fragmentView);
            assertTrue("both PCs share a row", grid.getNumColumns() > 1);
            grid.setSelection(1);
            assertTrue(screen.findViewById(R.id.manuallyAddPc).requestFocus());

            com.limelight.ui.TvScreensPreviewTest.key(screen, android.view.KeyEvent.KEYCODE_DPAD_DOWN);
            assertTrue(grid.hasFocus());
            assertEquals("Down comes back to the selected PC", 1, grid.getSelectedItemPosition());
        } finally {
            controller.pause().stop().destroy();
        }
    }

    @Test
    @Config(qualifiers = "w960dp-h540dp-land-television-xhdpi")
    public void pcSelectionHintReadsQuickResumeWithoutTriggeringFullPreferenceMigrations() {
        android.content.SharedPreferences prefs =
                android.preference.PreferenceManager.getDefaultSharedPreferences(RuntimeEnvironment.getApplication());
        ActivityController<Library> controller = support.pairingScreen(new CountDownLatch(0), 47989);
        try {
            Library screen = controller.get();
            ComputerDetails running = pc("running", "Den", ComputerDetails.State.ONLINE, PairingManager.PairState.PAIRED);
            running.runningGameId = 7;
            support.report(running);
            Shadows.shadowOf(Looper.getMainLooper()).idle();

            prefs.edit().putBoolean("checkbox_gl_render", true).putBoolean("checkbox_quick_resume", true).commit();
            long now = android.os.SystemClock.uptimeMillis();
            screen.dispatchKeyEvent(new android.view.KeyEvent(now, now,
                    android.view.KeyEvent.ACTION_DOWN, android.view.KeyEvent.KEYCODE_DPAD_DOWN, 0));

            TextView hint = screen.findViewById(R.id.pc_options_hint);
            assertTrue("goWord must reflect checkbox_quick_resume directly: " + hint.getText(),
                    hint.getText().toString().contains(screen.getString(R.string.applist_menu_resume)));
            assertTrue("PcViewChrome key handling must not run full readPreferences/migrations",
                    prefs.contains("checkbox_gl_render"));
        } finally {
            prefs.edit().clear().commit();
            controller.pause().stop().destroy();
        }
    }

    /** No key of a remote reaches the Resume on a PC's card: OK on a PC that runs a game must lead to it. */
    @Test
    @Config(qualifiers = "w960dp-h540dp-land-television-xhdpi")
    public void onATelevisionOkOnAPcWithARunningGameOpensItsMenuOnResume() {
        ActivityController<Library> controller = support.pairingScreen(new CountDownLatch(0), 47989);
        try {
            Library screen = controller.get();
            com.limelight.ui.TvScreensPreviewTest.leaveTouchMode(screen);
            ComputerDetails running = pc("running", "Den", ComputerDetails.State.ONLINE, PairingManager.PairState.PAIRED);
            running.runningGameId = 7;
            support.report(running);
            Shadows.shadowOf(Looper.getMainLooper()).idle();
            PcView.ComputerObject den = screen.findComputer("running");
            assertEquals(R.string.pc_accessibility_actions, com.limelight.grid.PcGridAdapter.mainActionLabel(screen, den));
            GridView grid = screen.findViewById(R.id.fragmentView);
            int at = 0;
            while (grid.getItemAtPosition(at) != den) at++;
            grid.requestFocus();
            grid.setSelection(at);
            long now = android.os.SystemClock.uptimeMillis();
            screen.dispatchKeyEvent(new android.view.KeyEvent(now, now,
                    android.view.KeyEvent.ACTION_DOWN, android.view.KeyEvent.KEYCODE_DPAD_LEFT, 0));
            String hint = ((TextView) screen.findViewById(R.id.pc_options_hint)).getText().toString(), options = screen.getString(R.string.console_hint_options);
            assertTrue("the line says what OK does: " + hint, hint.contains(options));
            assertEquals("and says it once: " + hint, hint.indexOf(options), hint.lastIndexOf(options));

            grid.performItemClick(grid.getChildAt(at), at, at);
            Shadows.shadowOf(Looper.getMainLooper()).idle();
            assertNull("the library does not open", Shadows.shadowOf(screen).getNextStartedActivity());
            com.limelight.ui.ActionSheet menu = ReflectionHelpers.getField(screen, "pcMenu");
            assertNotNull(menu);
            android.view.View resume = com.limelight.computers.HostMenuFixture.button(menu, R.string.applist_menu_resume);
            assertNotNull("the menu has Resume", resume);
            assertSame("and the keys start on it", resume, ReflectionHelpers.getField(menu, "firstAction"));
            menu.dismiss();
        } finally {
            controller.pause().stop().destroy();
        }
    }
}

/** The focus ring where a TV's player meets it: nothing cuts it, and with NIGHTJAR_PREVIEW_OUTPUT set, its picture. */
package com.limelight.ui;

import android.app.Activity;
import android.app.Application;
import android.view.View;
import android.view.ViewGroup;

import androidx.appcompat.app.AlertDialog;

import com.limelight.R;
import com.limelight.nvstream.http.NvApp;

import static org.junit.Assert.assertNotNull;
import static org.junit.Assert.assertNull;
import static org.junit.Assert.assertTrue;

import org.junit.After;
import org.junit.Before;
import org.junit.Test;
import org.junit.runner.RunWith;
import org.robolectric.Robolectric;
import org.robolectric.RobolectricTestRunner;
import org.robolectric.annotation.Config;
import org.robolectric.annotation.GraphicsMode;

import java.io.File;
import java.util.ArrayList;

@RunWith(RobolectricTestRunner.class)
@Config(sdk = 34, application = Application.class, qualifiers = ControlCenterTest.TELEVISION)
@GraphicsMode(GraphicsMode.Mode.NATIVE)
public class FocusRingPreviewTest {
    @Before
    public void quiet() {
        ControlCenterTest.quietDevice();
    }

    @After
    public void forget() {
        ControlCenterTest.forgetDevice();
    }

    /** nightjar#445: the first name's ring lost its top and left edge, a slider's tile all but the corners. */
    @Test
    public void nothingCutsTheRingInTheControlCenter() throws Exception {
        checkControlCenter("");
    }

    @Test
    public void largeTvTextKeepsTheBitrateChoicesAndTheirRingsWhole() throws Exception {
        try {
            org.robolectric.RuntimeEnvironment.setFontScale(1.5f);
            checkControlCenter("-large");
        } finally {
            org.robolectric.RuntimeEnvironment.setFontScale(1f);
        }
    }

    @Test @Config(qualifiers = "de-w360dp-h640dp-port-xhdpi")
    public void aShortFirstPageStillFitsLargePhoneLabelsAndCanOpenMore() throws Exception {
        org.robolectric.RuntimeEnvironment.setFontScale(2f);
        try (var controller = Robolectric.buildActivity(Activity.class).setup().visible()) {
            Activity activity = controller.get();
            activity.setTheme(R.style.StreamTheme);
            StreamMenu.Options state = ControlCenterTest.everything(NvApp.Role.STREAM);
            state.rateChange = true;
            StreamMenu menu = new StreamMenu(activity, () -> state, item -> {});
            menu.show();
            ControlCenterTest.layOut(activity, menu);
            ControlCenterDock dock = menu.sheet();
            assertTrue(dock.frame().sheet());
            assertTrue(dock.page().scroll().getHeight() > 0);
            // One row of four stands under the picture; what has no place there is behind More.
            int shown = 0;
            for (int i = 0; i < menu.grid().getChildCount(); i++) {
                if (!(menu.grid().getChildAt(i) instanceof android.widget.TextView card) || !card.isShown()) continue;
                assertWholeLabel(card);
                shown++;
            }
            assertTrue("four, Return and the ways out: " + shown, shown == 7);
            assertWholeLabel(dock.primary());
            if (System.getenv("NIGHTJAR_PREVIEW_OUTPUT") != null) {
                ScreenShots.capture(activity, dock, 720, 1280, new File(ScreenShots.directory("focus"), "cc-phone-de.png"));
            }
            assertTrue(menu.row(StreamMenu.Item.MORE).isShown());
            menu.row(StreamMenu.Item.MORE).performClick();
            ControlCenterTest.layOut(activity, menu);
            assertTrue(dock.railView().isShown());
            for (String module : menu.modules()) assertWholeLabel(dock.railEntry(module));
            menu.back();
            ControlCenterTest.layOut(activity, menu);
            assertTrue(menu.row(StreamMenu.Item.MORE).isShown());
            menu.sheet().dismiss();
        } finally {
            org.robolectric.RuntimeEnvironment.setFontScale(1f);
        }
    }

    private static void assertWholeLabel(android.widget.TextView label) {
        android.text.Layout layout = label.getLayout();
        assertNotNull(label.getText().toString(), layout);
        for (int line = 0; line < layout.getLineCount(); line++) {
            assertTrue(label.getText().toString(), layout.getEllipsisCount(line) == 0);
        }
    }

    private static void checkControlCenter(String suffix) throws Exception {
        try (var controller = Robolectric.buildActivity(Activity.class).setup().visible()) {
            Activity activity = controller.get();
            // The state of the stream that has the bitrate's tile on Picture (ControlCenterTest's TV picture tab).
            StreamMenu.Options state = StreamMenuTestSupport.options(StreamMenuTestSupport.nativeApiHost(), NvApp.Role.STREAM);
            state.appName = "Skybound";
            // Without a rate change the PC offers no bitrate, and Picture has no slider.
            state.rateChange = true;
            state.rateChangeBitrate = true;
            state.bitrateKbps = 20000;
            state.bitrateChange = kbps -> kbps;
            state.bitrateModeChange = mode -> {
                state.automaticBitrateOn = mode == StreamMenuModel.LiveBitrate.AUTO;
                state.keepBitrateOn = mode == StreamMenuModel.LiveBitrate.KEEP;
            };
            StreamMenu menu = ControlCenterTest.open(activity, state, new ArrayList<>(), null);
            ControlCenterTest.layOut(activity, menu);
            ControlCenterTest.byKeys(menu.sheet().panel());
            ControlCenterTest.backToModules(activity, menu);
            for (String module : menu.modules()) {
                android.widget.TextView name = menu.sheet().railEntry(module);
                assertTrue(name.requestFocus());
                ControlCenterTest.layOut(activity, menu);
                FocusRingReach.assertWhole(name);
                assertWholeLabel(name);
                if (suffix.isEmpty()) assertTrue("three names fit on one row",
                        name.getTop() == menu.sheet().railEntry(menu.modules().get(menu.modules().indexOf(module) / 3 * 3)).getTop());
            }
            capture(activity, menu.sheet(), "cc-tab" + suffix);
            menu.select(ControlCenterModel.PICTURE);
            ControlCenterTest.layOut(activity, menu);
            View slider = menu.bitrateSlider();
            assertNotNull("the bitrate's slider on Picture", slider);
            assertTrue(slider.requestFocus());
            ControlCenterTest.layOut(activity, menu);
            View tile = (View) slider.getParent().getParent();
            ViewGroup editor = (ViewGroup) tile.getParent();
            assertTrue("the track ring can extend into the editor padding", !editor.getClipToPadding());
            assertTrue("the tile has the slider's ring", ((ControlCenterCards.Tint) tile.getBackground()).ringShown());
            assertNull("and the row inside it has none of its own", ((View) slider.getParent()).getBackground());
            FocusRingReach.assertWhole(tile);
            capture(activity, menu.sheet(), "cc-bitrate" + suffix);
            View precise = menu.row(StreamMenu.Item.RATE_CHANGE);
            assertTrue(precise.requestFocus());
            ControlCenterTest.layOut(activity, menu);
            assertTrue("precise entry has its own ring", !((ControlCenterCards.Tint) tile.getBackground()).ringShown());
            FocusRingReach.assertWhole(precise);
            for (StreamMenuModel.LiveBitrate mode : StreamMenuModel.LiveBitrate.values()) {
                ChoiceButton choice = editor.findViewWithTag(mode);
                assertNotNull(mode.name(), choice);
                assertTrue(choice.requestFocus());
                ControlCenterTest.layOut(activity, menu);
                FocusRingReach.assertWhole(choice);
                assertWholeLabel(choice);
                assertTrue("the choice has its own ring", !((ControlCenterCards.Tint) tile.getBackground()).ringShown());
            }
            capture(activity, menu.sheet(), "cc-bitrate-modes" + suffix);
            int expandedHeight = menu.sheet().panel().getHeight();
            menu.back();
            menu.back();
            ControlCenterTest.layOut(activity, menu);
            assertTrue("the first page needs no modules", !menu.sheet().railView().isShown());
            assertTrue("the first page fits its choices", menu.sheet().panel().getHeight() < expandedHeight);
            assertTrue("all choices stay visible", !menu.sheet().page().scroll().canScrollVertically(1));
            FocusRingReach.assertWhole(menu.row(StreamMenu.Item.MORE));
            capture(activity, menu.sheet(), "cc-primary" + suffix);
            menu.sheet().dismiss();
        }
    }

    /** nightjar#445: the platform's grey square stood behind the corners of a preview card's ring. */
    @Test
    public void aPreviewCardHasNoFocusLookButItsOwn() {
        try (var controller = Robolectric.buildActivity(UiNavigationTest.Screen.class).setup()) {
            View card = android.view.LayoutInflater.from(controller.get())
                    .inflate(R.layout.settings_preview_choice, new android.widget.LinearLayout(controller.get()), false);
            assertTrue(!card.getDefaultFocusHighlightEnabled());
        }
    }

    /** nightjar#445: the chosen entry, first in its list, had no room for its ring's top. */
    @Test
    @Config(qualifiers = "w960dp-h540dp-land-television-night-xhdpi")
    public void theChosenFirstEntryOfAChoiceHasRoomForItsRing() throws Exception {
        try (var controller = Robolectric.buildActivity(UiNavigationTest.Screen.class).setup().visible()) {
            Activity activity = controller.get();
            // Longer than the screen: a list that fits is pushed into its ring room by Android itself.
            String[] entries = new String[20];
            for (int i = 0; i < entries.length; i++) entries[i] = "Choice " + (i + 1);
            AlertDialog dialog = new NavigationDialogBuilder(activity).setTitle("Resolution")
                    .setSingleChoiceItems(entries, 0, null)
                    .setPositiveButton("Custom...", null).setNegativeButton(android.R.string.cancel, null).show();
            ScreenShots.fit(activity, 1920, 1080);
            android.widget.ListView list = dialog.getListView();
            // Nothing here scrolls the list again: what the dialog shows as it opens is what counts.
            View root = dialog.getWindow().getDecorView();
            root.measure(View.MeasureSpec.makeMeasureSpec(1920, View.MeasureSpec.EXACTLY),
                    View.MeasureSpec.makeMeasureSpec(1080, View.MeasureSpec.AT_MOST));
            root.layout(0, 0, root.getMeasuredWidth(), root.getMeasuredHeight());
            assertTrue("row at " + list.getChildAt(0).getTop(),
                    list.getChildAt(0).getTop() >= PageMetrics.ringReach(dialog.getContext()));
            ControlCenterTest.byKeys(list);
            list.requestFocus();
            // The row's look is placed by a selection, which a window that opens under keys has from the start.
            list.setSelection(0);
            ScreenShots.fit(activity, 1920, 1080);
            capture(activity, dialog, "dialog-first");
            dialog.dismiss();
        }
    }

    /** The header lets the ring of its way back out; the sheet still cuts the rows that scroll up under the header. */
    @Test
    public void aScrolledSheetKeepsItsRowsUnderTheHeader() throws Exception {
        try (var controller = Robolectric.buildActivity(UiNavigationTest.Screen.class).setup().visible()) {
            Activity activity = controller.get();
            ActionSheet sheet = new ActionSheet(activity, "Long sheet");
            for (int i = 0; i < 30; i++) sheet.addAction(R.drawable.ic_power, "Entry " + i);
            sheet.setBackHandler(() -> { });
            sheet.show();
            ScreenShots.fit(activity, 1920, 1080);
            View root = sheet.getWindow().getDecorView();
            root.measure(View.MeasureSpec.makeMeasureSpec(1920, View.MeasureSpec.EXACTLY),
                    View.MeasureSpec.makeMeasureSpec(1080, View.MeasureSpec.EXACTLY));
            root.layout(0, 0, 1920, 1080);
            capture(activity, sheet, "sheet-top");
            View back = sheet.findViewById(R.id.action_sheet_back);
            android.view.ViewGroup body = (android.view.ViewGroup) back.getParent().getParent();
            assertTrue("the sheet cuts its scroll", body.getClipChildren());
            assertTrue(back.requestFocusFromTouch());
            FocusRingReach.assertWhole(back);
            View scroll = body.getChildAt(1);
            assertTrue(scroll.canScrollVertically(1));
            scroll.scrollTo(0, 400);
            capture(activity, sheet, "sheet-scrolled");
            sheet.dismiss();
        }
    }

    private static void capture(Activity activity, android.app.Dialog dialog, String name) throws java.io.IOException {
        String output = System.getenv("NIGHTJAR_PREVIEW_OUTPUT");
        if (output != null && !output.isBlank()) {
            ScreenShots.capture(activity, dialog, 1920, 1080, new File(ScreenShots.directory("focus"), name + ".png"));
        }
    }
}

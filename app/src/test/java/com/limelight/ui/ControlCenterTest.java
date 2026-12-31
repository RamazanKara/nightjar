package com.limelight.ui;

import android.app.Activity;
import android.app.Application;
import android.content.Context;
import android.content.res.Resources;
import android.graphics.drawable.Drawable;
import android.preference.PreferenceManager;
import android.view.View;
import android.view.ViewGroup;
import android.widget.TextView;

import androidx.core.content.ContextCompat;
import androidx.core.graphics.ColorUtils;

import com.google.android.material.button.MaterialButton;
import com.google.android.material.color.MaterialColors;
import com.limelight.R;
import com.limelight.nativeapi.NativeApiFixtures;
import com.limelight.nvstream.http.NvApp;
import com.limelight.nvstream.jni.NightjarUiPolicyJni;

import org.json.JSONObject;
import org.junit.After;
import org.junit.Before;
import org.junit.Test;
import org.junit.runner.RunWith;
import org.robolectric.Robolectric;
import org.robolectric.RobolectricTestRunner;
import org.robolectric.RuntimeEnvironment;
import org.robolectric.annotation.Config;
import org.robolectric.annotation.GraphicsMode;
import org.robolectric.shadows.ShadowLooper;
import org.robolectric.util.ReflectionHelpers;

import java.util.ArrayList;
import java.util.Arrays;
import java.util.Collections;
import java.util.HashSet;
import java.util.List;
import java.util.concurrent.TimeUnit;

import static com.limelight.ui.StreamMenu.Item.*;
import static com.limelight.ui.StreamMenuTestSupport.*;
import static org.junit.Assert.*;

/**
 * The Control Center over a stream, as a player meets it. Everything the 6.x menu offered is on exactly one module or
 * under every page and still does what it did; an upright phone gets the sheet and everything wide the dock; the
 * stream's notice heads Quick and the PC's encoder load stands on Picture; a later feature's card waits for the PC's
 * gate; and it is the night palette under any theme, solid under high contrast. How it is steered is
 * {@link ControlCenterNavigationTest}'s; what it costs the stream, closed and open, {@link ControlCenterSurfaceTest}'s.
 */
@RunWith(RobolectricTestRunner.class)
@Config(sdk = 34, application = Application.class, qualifiers = ControlCenterTest.HANDHELD)
@GraphicsMode(GraphicsMode.Mode.NATIVE)
public class ControlCenterTest {
    static final String HANDHELD = "w640dp-h360dp-land-xxhdpi";
    static final String PHONE_UPRIGHT = "w393dp-h852dp-port-xxhdpi";
    static final String TELEVISION = "w960dp-h540dp-land-television-xhdpi";

    @Before
    public void aDeviceThatDoesNotBlur() {
        quietDevice();
    }

    @After
    public void forget() {
        forgetDevice();
    }

    /** A device whose system never blurs: the panel is the baked one, as on most streams. */
    static void quietDevice() {
        ControlCenterSurface.signalsForTest = owner -> {
            ControlCenterSurfaceTest.Registry quiet = new ControlCenterSurfaceTest.Registry();
            quiet.blur = false;
            return quiet;
        };
        MenuBlurWindow.enabledForTest = false;
        GlassTier.force(RuntimeEnvironment.getApplication(), GlassTier.BAKED);
    }

    static void forgetDevice() {
        ControlCenterSurface.signalsForTest = null;
        MenuBlurWindow.enabledForTest = null;
        StreamMenu.gamepadForTest = null;
        GlassTier.force(RuntimeEnvironment.getApplication(), null);
        PreferenceManager.getDefaultSharedPreferences(RuntimeEnvironment.getApplication()).edit().clear().commit();
    }

    /** A stream on a PC that offers all there is to offer, so every module but Clips has something. */
    static StreamMenu.Options everything(NvApp.Role role) throws Exception {
        StreamMenu.Options o = options(nativeApiHost(), role);
        o.appName = "Skybound";
        o.health = com.limelight.binding.video.PerformanceOverlay.Health.GOOD;
        o.microphoneOffered = o.micButtonAvailable = o.menuButtonAvailable = o.mouseConnected = o.controllerMouseAvailable = true;
        o.onscreenControls = o.gameControls = o.scalingAvailable = o.zoomEnabled = o.pictureInPicture = true;
        o.externalDisplays = o.hostMenu = o.usbForwarding = o.sessionGuests = o.imageClipboard = true;
        o.nightModeOffered = o.headphoneSurroundOffered = true;
        o.hostAudio = NativeApiFixtures.audio(NativeApiFixtures.audioJson(true, true));
        o.bitrateKbps = 20000;
        o.bitrateChange = kbps -> kbps;
        return o;
    }

    static StreamMenu open(Activity activity, StreamMenu.Options state, List<StreamMenu.Item> chosen,
                                   StreamMenu.Session session) {
        activity.setTheme(R.style.StreamTheme);
        StreamMenu menu = new StreamMenu(activity, () -> state, chosen::add, null,
                new SavedShortcuts().add("Snip", "WIN+SHIFT+S"), session);
        menu.show();
        menu.row(MORE).performClick();
        menu.sheet().railEntry(menu.module()).performClick();
        settle();
        return menu;
    }

    static void settle() {
        ShadowLooper.idleMainLooper(600, TimeUnit.MILLISECONDS);
    }

    /** Lays the Control Center's window out at the screen's size, as the system does once it shows. */
    static void layOut(Activity activity, StreamMenu menu) {
        settle();
        View window = menu.sheet().getWindow().getDecorView();
        android.util.DisplayMetrics screen = activity.getResources().getDisplayMetrics();
        window.measure(View.MeasureSpec.makeMeasureSpec(screen.widthPixels, View.MeasureSpec.EXACTLY),
                View.MeasureSpec.makeMeasureSpec(screen.heightPixels, View.MeasureSpec.EXACTLY));
        window.layout(0, 0, screen.widthPixels, screen.heightPixels);
        settle();
    }

    /** As after a key press: the view's window leaves touch mode, so its cards take the focus. */
    static void byKeys(View inWindow) {
        Object root = ReflectionHelpers.callInstanceMethod(inWindow.getRootView(), "getViewRootImpl");
        ReflectionHelpers.callInstanceMethod(root, "ensureTouchMode", ReflectionHelpers.ClassParameter.from(boolean.class, false));
    }

    static int[] inWindow(View view) {
        int[] at = new int[2];
        view.getLocationInWindow(at);
        return at;
    }

    /** The modules {@link #everything} fills: all but Clips, which waits for a PC's Instant Replay, and Split screen, for a second PC. */
    static List<String> allButClips() {
        List<String> modules = new ArrayList<>(ControlCenterModel.MODULES);
        modules.remove(ControlCenterModel.CLIPS);
        modules.remove(ControlCenterModel.SPLIT);
        return modules;
    }

    /** From a module's page back to the modules behind More, laid out. */
    static void backToModules(Activity activity, StreamMenu menu) {
        menu.back();
        layOut(activity, menu);
        assertTrue("the modules", menu.sheet().railView().isShown());
    }

    /** Three to a row on a page of their own, each name whole and all in sight at once. */
    private static void assertModulesInRowsOfThree(ControlCenterDock dock, List<String> modules) {
        View surface = dock.railView(), page = dock.page().scroll();
        for (int i = 0; i < modules.size(); i++) {
            MaterialButton cell = dock.railEntry(modules.get(i));
            assertWholeName(modules.get(i), cell);
            assertOnSurface(surface, cell);
            assertOnSurface(page, cell);
            if (i % 3 == 0) {
                if (i > 0) assertTrue("another row", cell.getTop() >= dock.railEntry(modules.get(i - 1)).getBottom());
                continue;
            }
            MaterialButton before = dock.railEntry(modules.get(i - 1));
            assertEquals("three to a row", before.getTop(), cell.getTop());
            assertTrue(cell.getLeft() >= before.getRight());
        }
        assertFalse("nothing under the edge", page.canScrollVertically(1));
    }

    private static void assertWholeName(String what, MaterialButton cell) {
        android.text.Layout name = cell.getLayout();
        for (int line = 0; line < name.getLineCount(); line++) assertEquals(what + "'s name whole", 0, name.getEllipsisCount(line));
    }

    private static void assertOnSurface(View surface, MaterialButton cell) {
        assertTrue(cell.getTag() + " stands on the surface", inWindow(cell)[1] >= inWindow(surface)[1]
                && inWindow(cell)[1] + cell.getHeight() <= inWindow(surface)[1] + surface.getHeight());
    }

    /** Large type and longer words may need fewer to a row, and never lose one: what does not fit is scrolled to. */
    @Test @Config(qualifiers = PHONE_UPRIGHT)
    public void everyModuleStandsInTheGridInEachLanguageAndTypeSize() throws Exception {
        try {
            for (String language : new String[] {"en", "de", "ja"}) {
                for (float font : new float[] {1f, 1.3f, 2f}) {
                    org.robolectric.RuntimeEnvironment.setQualifiers("+" + language);
                    org.robolectric.RuntimeEnvironment.setFontScale(font);
                    try (var controller = Robolectric.buildActivity(Activity.class).setup().visible()) {
                        Activity activity = controller.get();
                        StreamMenu menu = open(activity, everything(NvApp.Role.STREAM), new ArrayList<>(), null);
                        backToModules(activity, menu);
                        ControlCenterDock dock = menu.sheet();
                        View surface = dock.railView(), page = dock.page().scroll();
                        MaterialButton first = dock.railEntry(menu.modules().get(0));
                        MaterialButton last = dock.railEntry(menu.modules().get(menu.modules().size() - 1));
                        String what = language + " " + font;
                        assertTrue(what + ": more than one row", last.getTop() >= first.getBottom());
                        for (String module : menu.modules()) {
                            assertOnSurface(surface, dock.railEntry(module));
                            assertWholeName(what + " " + module, dock.railEntry(module));
                        }
                        assertTrue(what + ": all in sight or scrolled to", page.canScrollVertically(1)
                                || inWindow(surface)[1] + surface.getHeight() <= inWindow(page)[1] + page.getHeight());
                        assertTrue(what + ": the page keeps room", page.getHeight() >= last.getHeight());
                        menu.sheet().dismiss();
                    }
                }
            }
        } finally {
            org.robolectric.RuntimeEnvironment.setFontScale(1f);
        }
    }

    private static int danger(ViewGroup exits) {
        int red = 0;
        for (int i = 0; i < exits.getChildCount(); i++) {
            Drawable background = exits.getChildAt(i).getBackground();
            if (background instanceof GlassControlDrawable
                    && ((GlassControlDrawable) background).kind() == GlassControlDrawable.Kind.DANGER) red++;
        }
        return red;
    }

    @Test
    public void everythingTheStreamOffersIsOnOneModuleOrUnderThePagesAndDoesWhatItDid() throws Exception {
        for (NvApp.Role role : NvApp.Role.values()) {
            try (var controller = Robolectric.buildActivity(Activity.class).setup().visible()) {
                Activity activity = controller.get();
                StreamMenu.Options state = everything(role);
                List<StreamMenu.Item> chosen = new ArrayList<>();
                StreamMenu menu = open(activity, state, chosen, null);
                List<StreamMenu.Entry> offered = StreamMenuCatalog.pageEntries(activity, StreamMenu.Page.MAIN, state);
                if (state.canSendInput) {
                    offered.add(StreamMenuCatalog.action(StreamMenu.Section.QUICK, SHORTCUTS, R.string.stream_menu_shortcuts,
                            R.drawable.ic_shortcut));
                }
                assertTrue(role + " offers enough to sort", offered.size() > 5);
                ControlCenterModel.Dock dock = menu.dock();
                assertNotNull(role.name(), dock);
                ViewGroup exits = menu.sheet().exits();
                for (StreamMenu.Entry entry : offered) {
                    String id = StreamMenuCatalog.id(entry.item);
                    String what = role + " " + id;
                    // The shared model: one page, or the footer.
                    int pages = 0;
                    for (ControlCenterModel.Page page : dock.pages) if (page.holds(id)) pages++;
                    assertEquals(what + " in the model", 1, pages + (dock.footer.contains(id) ? 1 : 0));
                    // What is drawn: one module's page, or under every page.
                    int shown = 0;
                    boolean under = false;
                    for (String module : menu.modules()) {
                        menu.select(module);
                        View view = menu.row(entry.item);
                        if (view == null) continue;
                        if (view.getParent() == exits) under = true;
                        else shown++;
                    }
                    assertEquals(what + " on the screen", 1, shown + (under ? 1 : 0));
                    assertEquals(what + " is a way out", dock.footer.contains(id), under);
                    // Choosing it does what the list's row did: the stream hears the item, or its page opens.
                    chosen.clear();
                    MaterialButton view = menu.reveal(entry.item);
                    assertNotNull(what, view);
                    assertTrue(what + " can be chosen", view.isClickable() && view.isFocusable() && view.isEnabled());
                    if (!under) assertEquals(what, dock.moduleOf(id), menu.module());
                    view.performClick();
                    if (entry.opensPage()) {
                        assertTrue(what, chosen.isEmpty());
                        assertNotEquals(what, StreamMenu.Page.MAIN, menu.page());
                        menu.back();
                        assertEquals(what, StreamMenu.Page.MAIN, menu.page());
                    } else {
                        assertEquals(what, Arrays.asList(entry.item), chosen);
                    }
                }
                // Under every module the same ways out, and one red control at most: Quit game.
                for (String module : menu.modules()) {
                    menu.select(module);
                    assertSame(menu.sheet().primary(), menu.row(CLOSE));
                    assertSame(exits, menu.row(DISCONNECT).getParent());
                    assertEquals(role + " " + module, role == NvApp.Role.STREAM ? 1 : 0, danger(exits));
                    assertEquals(role + " " + module, role == NvApp.Role.STREAM ? 2 : 1, exits.getChildCount());
                }
                menu.sheet().dismiss();
            }
        }
    }

    private static String policyPlacement(String form, float widthDp, float heightDp) throws Exception {
        JSONObject reply = new JSONObject(NightjarUiPolicyJni.controlCenterCall(new JSONObject().put("op", "placement")
                .put("form", form).put("width_dp", widthDp).put("height_dp", heightDp).toString()));
        return reply.getString("ok");
    }

    @Test
    public void onlyAnUprightPhoneGetsTheSheetAndTheMirrorSaysWhatThePolicySays() throws Exception {
        assertEquals(ControlCenterModel.SHEET, policyPlacement(ViewportScaler.PHONE, 393, 852));
        assertEquals(ControlCenterModel.DOCK, policyPlacement(ViewportScaler.PHONE, 852, 393));
        assertEquals(ControlCenterModel.DOCK, policyPlacement(ViewportScaler.HANDHELD, 1280, 720));
        assertEquals(ControlCenterModel.DOCK, policyPlacement(ViewportScaler.TV, 960, 540));
        float[][] sizes = {{322, 792}, {393, 852}, {852, 393}, {360, 640}, {640, 360}, {600, 600}, {673, 841}, {841, 673},
                {1280, 720}, {960, 540}, {540, 960}};
        // The forms an Android window has (ViewportScaler.form): the Java copy answers as the policy for each.
        for (String form : new String[] {ViewportScaler.PHONE, ViewportScaler.HANDHELD, ViewportScaler.TV}) {
            for (float[] size : sizes) {
                String what = form + " " + size[0] + "x" + size[1];
                String policy = policyPlacement(form, size[0], size[1]);
                assertEquals(what, policy, ControlCenterModel.placement(form, size[0], size[1]));
                assertEquals(what, policy, ControlCenterModel.placementMirror(form, size[0], size[1]));
            }
        }
    }

    /**
     * A small phone with the largest type: sections and three ways out under each other left the page one row of tiles. The ways
     * out scroll with it there, and the facts take a second line; with type at its usual size both stay as everywhere.
     */
    @Test @Config(qualifiers = "de-w360dp-h640dp-port-xhdpi")
    public void aSmallPhonesWaysOutScrollWithThePageInTheLargestType() throws Exception {
        for (float type : new float[] {1f, 2f}) {
            org.robolectric.RuntimeEnvironment.setFontScale(type);
            try (var controller = Robolectric.buildActivity(Activity.class).setup().visible()) {
                Activity activity = controller.get();
                StreamMenu.Options state = everything(NvApp.Role.STREAM);
                state.streamWidth = 2560; state.streamHeight = 1440; state.streamFps = 120; state.hdr = true;
                StreamMenu menu = open(activity, state, new ArrayList<>(), null);
                layOut(activity, menu);
                ControlCenterDock dock = menu.sheet();
                View scroll = dock.page().scroll();
                boolean inPage = false;
                for (android.view.ViewParent at = dock.primary().getParent(); at != null; at = at.getParent()) inPage |= at == scroll;
                assertEquals("type at " + type, type > 1f, inPage);
                assertTrue(dock.primary().isShown());
                float density = activity.getResources().getDisplayMetrics().density;
                assertTrue("the page has room, " + scroll.getHeight() / density + "dp at " + type, scroll.getHeight() >= 200 * density);
                android.text.Layout facts = dock.subtitle().getLayout();
                for (int line = 0; line < facts.getLineCount(); line++) assertEquals("the facts are whole", 0, facts.getEllipsisCount(line));
                menu.sheet().dismiss();
            }
        }
    }

    @Test @Config(qualifiers = PHONE_UPRIGHT)
    public void anUprightPhoneGetsTheSheetFromTheBottomWithTheModulesOnTheirOwnPage() throws Exception {
        try (var controller = Robolectric.buildActivity(Activity.class).setup().visible()) {
            Activity activity = controller.get();
            StreamMenu menu = open(activity, everything(NvApp.Role.STREAM), new ArrayList<>(), null);
            layOut(activity, menu);
            ControlCenterDock dock = menu.sheet();
            Resources res = dock.getContext().getResources();
            float density = res.getDisplayMetrics().density;
            int touch = res.getDimensionPixelSize(R.dimen.nj_size_touch_min);
            assertEquals(ControlCenterModel.SHEET, dock.placement());
            assertTrue(dock.frame().sheet());
            View frame = dock.frame(), panel = dock.panel();
            assertTrue(frame.getWidth() > 0 && frame.getHeight() > frame.getWidth());
            int margin = res.getDimensionPixelSize(R.dimen.control_center_margin);
            assertEquals("floating, the game at both sides", margin, panel.getLeft());
            assertEquals(frame.getWidth() - margin, panel.getRight());
            assertEquals("and under it", frame.getHeight() - res.getDimensionPixelSize(R.dimen.control_center_sheet_foot), panel.getBottom());
            assertTrue("the top of the picture stays in sight", panel.getTop() >= 56 * density);
            assertTrue("as tall whatever its page holds", panel.getHeight() <= Math.round(frame.getHeight() * 0.72f));

            List<String> tabs = menu.modules();
            assertEquals(allButClips(), tabs);
            View page = dock.page().scroll();
            assertTrue("the page has room", page.getHeight() > touch * 3);
            // Under the page, in sight: Return to stream as wide as the sheet's footer, then the ways out.
            MaterialButton back = dock.primary();
            assertTrue(back.isShown() && back.getHeight() >= touch && back.getWidth() > panel.getWidth() / 2);
            assertTrue(inWindow(back)[1] >= inWindow(page)[1] + page.getHeight());
            assertTrue(inWindow(dock.exits())[1] >= inWindow(back)[1] + back.getHeight());
            assertTrue(inWindow(dock.exits())[1] + dock.exits().getHeight() <= inWindow(frame)[1] + frame.getHeight());
            for (int i = 0; i < dock.exits().getChildCount(); i++) {
                assertTrue(dock.exits().getChildAt(i).getHeight() >= touch);
            }
            for (int i = 0; i < menu.grid().getChildCount(); i++) {
                View card = menu.grid().getChildAt(i);
                assertTrue(card.getHeight() >= res.getDimensionPixelSize(R.dimen.nj_size_control_center_card));
                assertTrue(card.getWidth() >= touch);
            }

            // The modules have the sheet to themselves, as low on the screen; the one that was open is where the focus starts.
            backToModules(activity, menu);
            assertModulesInRowsOfThree(dock, tabs);
            assertEquals(margin, panel.getLeft());
            assertEquals(frame.getHeight() - res.getDimensionPixelSize(R.dimen.control_center_sheet_foot), panel.getBottom());
            assertTrue("the modules span the sheet", dock.railView().getWidth() > panel.getWidth() * 3 / 4);
            for (String tab : tabs) {
                MaterialButton entry = dock.railEntry(tab);
                assertTrue(tab + " is a finger wide", entry.getWidth() >= touch && entry.getHeight() >= touch);
                String name = activity.getString(ControlCenterCards.label(tab)), state = String.valueOf(((TileGrid.Tile) entry).state());
                assertEquals(((TileGrid.Tile) entry).state() == null ? name : name + ", " + state, String.valueOf(entry.getContentDescription()));
                assertEquals(tab, tab.equals(menu.module()), entry == dock.page().firstAction());
            }
            menu.sheet().dismiss();
        }
    }

    @Test @Config(qualifiers = TELEVISION)
    public void aTvGetsTheDockFloatingAtItsEndEdgeWithTheModulesOnTheirOwnPage() throws Exception {
        StreamMenu.gamepadForTest = true;
        try (var controller = Robolectric.buildActivity(Activity.class).setup().visible()) {
            Activity activity = controller.get();
            StreamMenu menu = open(activity, everything(NvApp.Role.STREAM), new ArrayList<>(), null);
            layOut(activity, menu);
            ControlCenterDock dock = menu.sheet();
            Resources res = dock.getContext().getResources();
            // Inside the overscan, as everything else on a TV.
            int side = res.getDimensionPixelSize(R.dimen.shell_overscan_horizontal), ends = res.getDimensionPixelSize(R.dimen.shell_overscan_vertical);
            assertEquals(ControlCenterModel.DOCK, dock.placement());
            assertFalse(dock.frame().sheet());
            View frame = dock.frame(), panel = dock.panel();
            assertEquals(res.getDimensionPixelSize(R.dimen.nj_size_control_center_width_compact), panel.getWidth());
            assertEquals("at the end edge, the game around it", frame.getWidth() - side, panel.getRight());
            assertEquals(ends, panel.getTop());
            assertEquals(frame.getHeight() - ends, panel.getBottom());

            List<String> tabs = menu.modules();
            assertEquals(allButClips(), tabs);
            assertEquals(2, menu.grid().columns());
            for (int i = 0; i < menu.grid().getChildCount(); i++) {
                if (!(menu.grid().getChildAt(i) instanceof TileGrid.Tile)) continue;
                TileGrid.Tile card = (TileGrid.Tile) menu.grid().getChildAt(i);
                assertEquals(card.getText() + " beside its cap, no word broken", android.text.Layout.HYPHENATION_FREQUENCY_NONE,
                        card.getHyphenationFrequency());
            }
            backToModules(activity, menu);
            assertModulesInRowsOfThree(dock, tabs);
            assertEquals("the grid stands in the same corner", frame.getWidth() - side, panel.getRight());
            assertEquals(frame.getHeight() - ends, panel.getBottom());
            menu.sheet().dismiss();
        }
    }

    /** A phone on its side and a handheld: the dock at its narrower width, clear of the edges. */
    @Test @Config(qualifiers = "w852dp-h393dp-land-xxhdpi")
    public void aPhoneOnItsSideGetsTheDockAtItsCompactWidth() throws Exception {
        try (var controller = Robolectric.buildActivity(Activity.class).setup().visible()) {
            Activity activity = controller.get();
            StreamMenu menu = open(activity, everything(NvApp.Role.STREAM), new ArrayList<>(), null);
            layOut(activity, menu);
            ControlCenterDock dock = menu.sheet();
            Resources res = dock.getContext().getResources();
            int margin = res.getDimensionPixelSize(R.dimen.control_center_margin);
            assertEquals(ControlCenterModel.DOCK, dock.placement());
            View frame = dock.frame(), panel = dock.panel();
            assertEquals(res.getDimensionPixelSize(R.dimen.nj_size_control_center_width_compact), panel.getWidth());
            assertEquals(frame.getWidth() - margin, panel.getRight());
            assertEquals(margin, panel.getTop());
            assertEquals(frame.getHeight() - margin, panel.getBottom());
            assertTrue("most of the picture stays in sight", panel.getLeft() > frame.getWidth() / 2);
            int touch = res.getDimensionPixelSize(R.dimen.nj_size_touch_min);
            MaterialButton play = dock.primary();
            assertNotNull(play.getIcon());
            assertTrue(play.getWidth() >= touch && play.getHeight() >= touch);
            assertTrue(play.getContentDescription().toString().contains(activity.getString(R.string.stream_tile_return)));
            assertEquals(activity.getString(R.string.stream_tile_return), play.getTooltipText());
            assertEquals("actions share a row", inWindow(play)[1], inWindow(dock.exits())[1]);
            assertTrue(inWindow(play)[0] + play.getWidth() < inWindow(dock.exits())[0]);
            assertTrue("vertical fade softens bottom edge", dock.page().scroll().isVerticalFadingEdgeEnabled());
            assertTrue(dock.page().scroll().getVerticalFadingEdgeLength() >= Math.round(16 * res.getDisplayMetrics().density));
            assertFalse(dock.page().content().getClipToPadding());
            for (int i = 0; i < menu.grid().getChildCount(); i++) {
                if (!(menu.grid().getChildAt(i) instanceof TileGrid.Tile)) continue;
                TileGrid.Tile card = (TileGrid.Tile) menu.grid().getChildAt(i);
                assertEquals(card.getText() + ": never hyphenates mid-word on compact dock",
                        android.text.Layout.HYPHENATION_FREQUENCY_NONE, card.getHyphenationFrequency());
                String firstLine = card.getText().toString().split("\n", 2)[0];
                if (!firstLine.contains(" ")) {
                    int line0End = card.getLayout().getLineEnd(0);
                    assertTrue("single-word label '" + firstLine + "' stays unbroken on line 0",
                            line0End >= firstLine.length());
                }
            }
            menu.sheet().dismiss();
        }
    }

    /** The tiles have the panel's whole width and height under its title, so single words stay whole. */
    @Test
    public void aNarrowCardsNameStaysWholeAndTheModulesLeaveThePageToTheCards() throws Exception {
        StreamMenu.gamepadForTest = true;
        try (var controller = Robolectric.buildActivity(Activity.class).setup().visible()) {
            Activity activity = controller.get();
            StreamMenu menu = open(activity, everything(NvApp.Role.STREAM), new ArrayList<>(), null);
            layOut(activity, menu);
            for (int i = 0; i < menu.grid().getChildCount(); i++) {
                if (!(menu.grid().getChildAt(i) instanceof TileGrid.Tile)) continue;
                TileGrid.Tile card = (TileGrid.Tile) menu.grid().getChildAt(i);
                assertEquals(card.getText() + ": no word broken", android.text.Layout.HYPHENATION_FREQUENCY_NONE,
                        card.getHyphenationFrequency());
            }
            ControlCenterDock dock = menu.sheet();
            assertFalse("the modules are not over the cards", dock.railView().isShown());
            assertEquals("the title says which module it is", activity.getString(ControlCenterCards.label(menu.module())), dock.heading().toString());
            View title = (View) dock.subtitle().getParent();
            int gap = dock.getContext().getResources().getDimensionPixelSize(R.dimen.control_center_part_gap);
            assertTrue("the cards start right under it",
                    inWindow(menu.grid().getChildAt(0))[1] - (inWindow(title)[1] + title.getHeight()) <= gap * 2);
            menu.sheet().dismiss();
        }
    }

    @Test
    public void whatThePcSaysIsWrongStandsOnQuickWithReconnectUntilThePcReportsItGone() throws Exception {
        try (var controller = Robolectric.buildActivity(Activity.class).setup().visible()) {
            Activity activity = controller.get();
            StreamMenu.Options state = everything(NvApp.Role.STREAM);
            List<StreamMenu.Item> chosen = new ArrayList<>();
            StreamMenu menu = open(activity, state, chosen, null);
            assertEquals(ControlCenterModel.QUICK, menu.module());
            assertNull("nothing wrong", menu.problems());
            View firstCard = menu.grid().getChildAt(0);
            assertNotNull(firstCard);
            int cards = menu.grid().getChildCount();

            // The PC answers a moment after the menu opened.
            state.problems = activity.getString(R.string.pc_problem_sound_stopped);
            state.problemsReconnect = true;
            menu.refresh();
            TextView problem = menu.problems();
            assertNotNull(problem);
            assertEquals(state.problems, problem.getText().toString());
            assertTrue("above the cards", inWindow(problem)[1] <= inWindow(menu.grid())[1]);
            assertFalse("a line, with nothing to press", problem.isClickable() || problem.isFocusable());
            assertNotSame("the page never opens on Reconnect", menu.grid().getChildAt(0), menu.sheet().page().firstAction());
            assertEquals("Reconnect joins them", cards + 1, menu.grid().getChildCount());
            TileGrid.Tile reconnect = (TileGrid.Tile) menu.grid().getChildAt(0);
            assertTrue(reconnect.getText().toString(),
                    reconnect.getText().toString().contains(activity.getString(R.string.stream_reconnect)));
            menu.refresh();
            assertSame("the same answer rebuilds nothing", problem, menu.problems());

            assertTrue(menu.showsProblems());
            menu.select(ControlCenterModel.PICTURE);
            assertNull("Quick's alone", menu.problems());
            assertFalse("so the PC is not asked for them here", menu.showsProblems());
            menu.select(ControlCenterModel.QUICK);
            assertTrue(menu.showsProblems());

            // A locked PC: a new stream would meet the same screen.
            state.problems = activity.getString(R.string.pc_problem_input_blocked);
            state.problemsReconnect = false;
            menu.refresh();
            assertEquals(state.problems, menu.problems().getText().toString());
            assertEquals(cards, menu.grid().getChildCount());

            state.problems = null;
            menu.refresh();
            assertNull("gone with its cause", menu.problems());
            assertEquals(cards, menu.grid().getChildCount());
            assertTrue(chosen.isEmpty());

            state.problems = activity.getString(R.string.pc_problem_sound_stopped);
            state.problemsReconnect = true;
            menu.refresh();
            menu.grid().getChildAt(0).performClick();
            assertEquals(List.of(StreamMenu.Item.RECONNECT), chosen);
        }
    }

    @Test
    public void aColourProblemHasItsRemedyRightUnderItAndThenItsUndo() throws Exception {
        try (var controller = Robolectric.buildActivity(Activity.class).setup().visible()) {
            Activity activity = controller.get();
            StreamMenu.Options state = everything(NvApp.Role.STREAM);
            List<String> pressed = new ArrayList<>();
            state.colourPress = line -> pressed.add(line.remedy + (line.undo ? " undo " : " apply ") + line.trialId);
            state.colours = colours("{\"id\":\"hdr10_picture\",\"configurable\":true}", "");
            StreamMenu menu = open(activity, state, new ArrayList<>(), null);
            assertEquals(ControlCenterModel.QUICK, menu.module());
            assertNull("no paragraph among the other problems", menu.problems());
            TextView text = menu.colourTexts().get(0);
            MaterialButton button = menu.colourButtons().get(0);
            assertEquals(activity.getString(R.string.pc_colour_looks_like_hdr10), text.getText().toString());
            assertEquals(activity.getString(R.string.pc_colour_button_read_as_hdr10), button.getText().toString());
            assertEquals(activity.getString(R.string.pc_colour_button_read_as_hdr10), button.getContentDescription().toString());
            assertTrue(inWindow(text)[1] <= inWindow(button)[1] && inWindow(button)[1] <= inWindow(menu.grid())[1]);
            button.performClick();

            // The PC's answer: the same row is the undo now, so the focus keeps its place.
            state.colours = colours("", "{\"trial_id\":\"t-9\",\"remedy\":\"hdr10_picture\",\"applied_value\":1,"
                    + "\"previous_value\":0,\"can_undo\":true}");
            menu.refresh();
            assertSame(button, menu.colourButtons().get(0));
            assertEquals(activity.getString(R.string.pc_colour_read_as_hdr10), text.getText().toString());
            assertEquals(activity.getString(R.string.library_undo), button.getText().toString());
            assertEquals("a screen reader hears what it does now", activity.getString(R.string.library_undo), button.getContentDescription().toString());
            button.performClick();
            assertEquals(List.of("hdr10_picture apply null", "hdr10_picture undo t-9"), pressed);

            // A PC without the remedy: the text alone.
            state.colours = colours("", "");
            menu.refresh();
            assertEquals(activity.getString(R.string.pc_problem_hdr_picture_unlabelled),
                    menu.colourTexts().get(0).getText().toString());
            assertNull(menu.colourButtons().get(0));
            state.colours = java.util.Collections.emptyList();
            menu.refresh();
            assertTrue(menu.colourTexts().isEmpty());
        }
    }

    // The lines the shared policy makes of a PC that names a picture without its colour space.
    private static List<com.limelight.nativeapi.StreamProblems.Colour> colours(String remedies, String trials) {
        return com.limelight.nativeapi.StreamProblems.coloursOf(com.limelight.nativeapi.NativeStreamDoctor.parse(
                com.limelight.nvstream.jni.Json.parseObject("{\"schema_version\":1,\"session_active\":true,"
                        + "\"caller_is_owner\":true,\"window_seconds\":30,\"encoder\":null,\"host_stages\":null,"
                        + "\"active_trials\":[" + trials + "],\"eligible_remedies\":[" + remedies + "],"
                        + "\"problems\":[\"hdr_picture_unlabelled\"]}")));
    }

    @Test
    public void theStreamsNoticeHeadsQuickAndThePcsEncoderLoadStandsOnPicture() throws Exception {
        try (var controller = Robolectric.buildActivity(Activity.class).setup().visible()) {
            Activity activity = controller.get();
            StreamMenu.Options state = everything(NvApp.Role.STREAM);
            state.launchNotice = activity.getString(R.string.launch_warning_virtual_display_unavailable);
            List<StreamMenu.Item> chosen = new ArrayList<>();
            StreamMenu menu = open(activity, state, chosen, null);
            assertEquals(ControlCenterModel.QUICK, menu.module());
            TextView notice = menu.launchNotice();
            assertNotNull(notice);
            assertEquals("in the stream's own words", state.launchNotice, notice.getText().toString());
            assertSame("at the top of the page", notice, menu.sheet().page().content().getChildAt(0));
            assertFalse("a line, with nothing to press", notice.isClickable() || notice.isFocusable());
            assertNull("the encoder is the picture's", menu.encoderLoad());

            menu.select(ControlCenterModel.PICTURE);
            assertNull("the notice is Quick's", menu.launchNotice());
            assertNull("nothing while the PC reports no load", menu.encoderLoad());
            state.encoderLoad = "12.5";
            menu.refresh();
            TextView load = menu.encoderLoad();
            assertNotNull(load);
            assertEquals(activity.getString(R.string.hardware_gpu_encoder, "12.5"), load.getText().toString());
            assertTrue(load.getText().toString(), load.getText().toString().contains("12.5"));
            assertFalse("read, not pressed", load.isClickable() || load.isFocusable());
            assertTrue("with the page's rows", inScroll(load));
            state.encoderLoad = "40.0";
            menu.refresh();
            assertSame("the line is updated, not rebuilt", load, menu.encoderLoad());
            assertEquals(activity.getString(R.string.hardware_gpu_encoder, "40.0"), load.getText().toString());
            state.encoderLoad = null;
            menu.refresh();
            assertNull("gone when the PC stops reporting", menu.encoderLoad());
            assertEquals(ControlCenterModel.PICTURE, menu.module());
            menu.select(ControlCenterModel.QUICK);
            assertNotNull(menu.launchNotice());
            assertTrue(chosen.isEmpty());
            menu.sheet().dismiss();

            // A stream with nothing to say starts Quick with its cards.
            StreamMenu quiet = open(activity, everything(NvApp.Role.STREAM), chosen, null);
            assertNull(quiet.launchNotice());
            assertSame(quiet.grid(), quiet.sheet().page().content().getChildAt(0));
            quiet.sheet().dismiss();
        }
    }

    @Test
    public void aLaterFeaturesCardWaitsForThePcsGateAndThisClientOffersNoneToday() throws Exception {
        List<StreamMenuModel.Offer> offers = new ArrayList<>();
        for (String id : new String[] {"keyboard", "save_clip", "quick_suspend", "disconnect"}) {
            offers.add(new StreamMenuModel.Offer(id, null));
        }
        java.util.Set<String> none = Collections.emptySet();
        ControlCenterModel.Dock plain = ControlCenterModel.dock(offers, null, null, none);
        assertEquals(Arrays.asList(ControlCenterModel.QUICK), plain.modules());
        assertNull(plain.moduleOf("save_clip"));
        ControlCenterModel.Dock gated = ControlCenterModel.dock(offers, null, null, Collections.singleton("stream_dvr"));
        assertEquals(Arrays.asList(ControlCenterModel.QUICK, ControlCenterModel.CLIPS), gated.modules());
        assertEquals(ControlCenterModel.CLIPS, gated.moduleOf("save_clip"));
        assertNull("one feature opens only its own cards", gated.moduleOf("quick_suspend"));
        assertEquals(ControlCenterModel.CLIPS, gated.step(ControlCenterModel.QUICK, true));
        assertEquals(Arrays.asList(StreamMenuModel.CLOSE, "disconnect"), gated.footer);

        // No PC has these features yet and the stream offers none of their cards: whatever a PC says, no empty module.
        try (var controller = Robolectric.buildActivity(Activity.class).setup().visible()) {
            Activity activity = controller.get();
            StreamMenu.Options state = everything(NvApp.Role.STREAM);
            assertTrue("a stream names no gate by itself", state.gates.isEmpty());
            state.gates = new HashSet<>(Arrays.asList("stream_dvr", "hdr_sdr_tone_map", "frame_warp", "party_audio",
                    "input_deck", "quick_suspend"));
            StreamMenu menu = open(activity, state, new ArrayList<>(), null);
            assertNotNull("the model takes the gates", menu.dock());
            assertNull(menu.failure());
            assertFalse(menu.modules().contains(ControlCenterModel.CLIPS));
            for (String id : new String[] {"tone_map", "frame_warp", "party_mix", "save_clip", "record", "input_deck", "quick_suspend"}) {
                assertNull(id, menu.dock().moduleOf(id));
            }
            menu.sheet().dismiss();
        }
    }

    /** What a Control Center shows its colours as, under an owner of this theme. */
    private static int[] colours(int theme) throws Exception {
        try (var controller = Robolectric.buildActivity(Activity.class).setup().visible()) {
            Activity activity = controller.get();
            activity.setTheme(theme);
            StreamMenu.Options state = everything(NvApp.Role.STREAM);
            state.overlayShown = true;
            StreamMenu menu = new StreamMenu(activity, () -> state, item -> { }, null, null, null);
            menu.show();
            menu.row(MORE).performClick();
            menu.sheet().railEntry(ControlCenterModel.QUICK).performClick();
            settle();
            Context context = menu.sheet().getContext();
            MaterialButton card = menu.row(KEYBOARD), on = menu.row(OVERLAY);
            ControlCenterCards.Tint rest = (ControlCenterCards.Tint) card.getBackground();
            ControlCenterCards.Tint lit = (ControlCenterCards.Tint) on.getBackground();
            android.text.Spanned words = (android.text.Spanned) on.getText();
            int stateInk = words.getSpans(0, words.length(), android.text.style.ForegroundColorSpan.class)[0].getForegroundColor();
            int[] colours = {
                    menu.sheet().surface().glass().fillColor(),
                    MaterialColors.getColor(context, com.google.android.material.R.attr.colorSurface, 0),
                    MaterialColors.getColor(context, com.google.android.material.R.attr.colorOnSurface, 0),
                    MaterialColors.getColor(context, androidx.appcompat.R.attr.colorPrimary, 0),
                    card.getCurrentTextColor(), rest.fill(), rest.rim(), lit.fill(), lit.rim(),
                    menu.sheet().primary().getCurrentTextColor(),
                    ((TextView) menu.sheet().exits().getChildAt(0)).getCurrentTextColor(),
                    menu.sheet().subtitle().getCurrentTextColor(),
                    menu.reveal(HOST_STATUS).getCurrentTextColor(),
                    stateInk,
            };
            menu.sheet().dismiss();
            return colours;
        }
    }

    @Test @Config(qualifiers = "w640dp-h360dp-land-notnight-xxhdpi")
    public void underADayThemeItIsTheNightPalette() throws Exception {
        int[] day = colours(R.style.AppTheme), night = colours(R.style.StreamTheme);
        assertArrayEquals("the app's day theme changes nothing over a stream", night, day);
        Context app = RuntimeEnvironment.getApplication();
        assertEquals("the baked panel", ContextCompat.getColor(app, R.color.nj_surface_control_center_baked_fill), day[0]);
        assertTrue("a dark surface", ColorUtils.calculateLuminance(day[1]) < 0.1);
        assertTrue("light ink on it", ColorUtils.calculateLuminance(day[2]) > 0.6);
        assertEquals(ContextCompat.getColor(app, R.color.night_primary), day[3]);
        assertEquals(ContextCompat.getColor(app, R.color.nj_surface_control_center_label), day[4]);
        assertEquals(ContextCompat.getColor(app, R.color.nj_surface_control_center_card_fill), day[5]);
        assertEquals("flat, without a rim", 0, day[6]);
        assertEquals("a switch that is on", ContextCompat.getColor(app, R.color.nj_surface_control_center_card_fill_on), day[7]);
        assertEquals(0, day[8]);
        assertEquals("and says so in its own ink", ContextCompat.getColor(app, R.color.nj_surface_control_center_card_rim_on), day[13]);
        assertTrue("a row's ink is light", ColorUtils.calculateLuminance(day[12]) > 0.6);
    }

    @Test
    public void highContrastDrawsItsCardsOnBlackInsideATwoDpRim() throws Exception {
        PreferenceManager.getDefaultSharedPreferences(RuntimeEnvironment.getApplication()).edit()
                .putBoolean(AppTheme.HIGH_CONTRAST, true).commit();
        try (var controller = Robolectric.buildActivity(Activity.class).setup().visible()) {
            Activity activity = controller.get();
            StreamMenu.Options state = everything(NvApp.Role.STREAM);
            state.overlayShown = true;
            StreamMenu menu = open(activity, state, new ArrayList<>(), null);
            float density = activity.getResources().getDisplayMetrics().density;
            ControlCenterSurface surface = menu.sheet().surface();
            assertEquals(ControlCenterModel.SOLID, surface.kind());
            assertNull(surface.blurWindow());
            assertEquals("solid black", 0xFF000000, surface.glass().fillColor());
            assertEquals(2 * density, surface.glass().rimWidth(), 0.01f);
            ControlCenterCards.Tint rest = (ControlCenterCards.Tint) menu.row(KEYBOARD).getBackground();
            assertEquals("no tint over the black", 0, rest.fill());
            assertEquals(2 * density, rest.rimWidth(), 0.01f);
            assertEquals(ContextCompat.getColor(activity, R.color.nj_hc_color_rim), rest.rim());
            ControlCenterCards.Tint lit = (ControlCenterCards.Tint) menu.row(OVERLAY).getBackground();
            assertEquals("on is said by the rim", ContextCompat.getColor(activity, R.color.nj_hc_color_moon), lit.rim());
            assertTrue(menu.row(OVERLAY).getText().toString().endsWith("\n" + activity.getString(R.string.native_on)));
            menu.sheet().dismiss();
        }
    }

    @Test
    @Config(qualifiers = "w322dp-h792dp-port-xhdpi")
    @GraphicsMode(GraphicsMode.Mode.NATIVE)
    public void foldCoverScreenStaysSheetWithUncutCardLabelsAndCompactTypography() throws Exception {
        try (var controller = Robolectric.buildActivity(Activity.class).setup().visible()) {
            Activity activity = controller.get();
            StreamMenu menu = open(activity, everything(NvApp.Role.STREAM), new ArrayList<>(), null);
            assertEquals("narrow upright cover stays sheet", ControlCenterModel.SHEET, menu.sheet().placement());
            assertTrue("cover screen under 600dp uses tight compact dock",
                    Boolean.TRUE.equals(ReflectionHelpers.getField(menu.sheet(), "compact")));
            View decor = menu.sheet().getWindow().getDecorView();
            float density = activity.getResources().getDisplayMetrics().density;
            float scaled = activity.getResources().getDisplayMetrics().scaledDensity;
            int wPx = Math.round(322 * density);
            int hPx = Math.round(792 * density);
            decor.measure(View.MeasureSpec.makeMeasureSpec(wPx, View.MeasureSpec.EXACTLY),
                    View.MeasureSpec.makeMeasureSpec(hPx, View.MeasureSpec.EXACTLY));
            decor.layout(0, 0, wPx, hPx);

            MaterialButton firstCard = menu.row(KEYBOARD);
            assertNotNull(firstCard.getLayout());
            assertEquals("card text fits without ellipsis on 322dp cover", 0,
                    firstCard.getLayout().getEllipsisCount(Math.max(0, firstCard.getLayout().getLineCount() - 1)));
            assertTrue("a tile's name is no larger than its token", firstCard.getTextSize() <= activity.getResources().getDimension(R.dimen.nj_type_body_size) + 0.5f);
            android.text.Spanned spanned = (android.text.Spanned) menu.row(OVERLAY).getText();
            assertEquals("card detail text uses sp TextAppearance instead of dp AbsoluteSizeSpan", 0,
                    spanned.getSpans(0, spanned.length(), android.text.style.AbsoluteSizeSpan.class).length);
            ControlCenterHeader header = ReflectionHelpers.getField(menu.sheet(), "header");
            assertEquals("the game's name is the panel's title", activity.getResources().getDimension(R.dimen.nj_type_title_size),
                    header.heading.getTextSize(), 0.5f);
            for (int i = 0; i < menu.sheet().exits().getChildCount(); i++) {
                MaterialButton exit = (MaterialButton) menu.sheet().exits().getChildAt(i);
                assertNotNull(exit.getLayout());
                assertEquals("exit button " + i + " fits without ellipsis", 0,
                        exit.getLayout().getEllipsisCount(0));
            }
            menu.sheet().dismiss();
        }
    }

    @Test
    @Config(qualifiers = "w673dp-h841dp-port-xhdpi")
    public void unfoldedFoldGetsWideRightDockWithExitIconsAndUpdatesOnResize() throws Exception {
        try (var controller = Robolectric.buildActivity(Activity.class).setup().visible()) {
            Activity activity = controller.get();
            StreamMenu menu = open(activity, everything(NvApp.Role.STREAM), new ArrayList<>(), null);
            ControlCenterDock dock = menu.sheet();
            float density = activity.getResources().getDisplayMetrics().density;
            assertEquals("unfolded 673dp fold gets right-edge Dock even when taller than wide",
                    ControlCenterModel.DOCK, dock.placement());
            assertFalse("673x841 fold does not force tight compact dock",
                    Boolean.TRUE.equals(ReflectionHelpers.getField(dock, "compact")));
            assertTrue("wide dock has exit icons", ((MaterialButton) dock.exits().getChildAt(0)).getIcon() != null);

            View decor = dock.getWindow().getDecorView();
            decor.measure(View.MeasureSpec.makeMeasureSpec(Math.round(673 * density), View.MeasureSpec.EXACTLY),
                    View.MeasureSpec.makeMeasureSpec(Math.round(841 * density), View.MeasureSpec.EXACTLY));
            decor.layout(0, 0, decor.getMeasuredWidth(), decor.getMeasuredHeight());
            assertEquals("wide dock uses 408dp width", Math.round(408f * density),
                    dock.panel().getWidth(), 2f);
            int tallMinHeight = menu.row(KEYBOARD).getMinimumHeight();
            int tallCardHeight = menu.row(KEYBOARD).getHeight();

            dock.onResized(Math.round(322 * density), Math.round(792 * density));
            assertEquals("closing fold switches back to Sheet", ControlCenterModel.SHEET, dock.placement());
            assertTrue("narrow cover sets tight compact mode",
                    Boolean.TRUE.equals(ReflectionHelpers.getField(dock, "compact")));

            dock.onResized(Math.round(841 * density), Math.round(400 * density));
            assertEquals("low height landscape switches back to Dock", ControlCenterModel.DOCK, dock.placement());
            decor.measure(View.MeasureSpec.makeMeasureSpec(Math.round(841 * density), View.MeasureSpec.EXACTLY),
                    View.MeasureSpec.makeMeasureSpec(Math.round(400 * density), View.MeasureSpec.EXACTLY));
            decor.layout(0, 0, decor.getMeasuredWidth(), decor.getMeasuredHeight());
            int lowMinHeight = menu.row(KEYBOARD).getMinimumHeight();
            int lowCardHeight = menu.row(KEYBOARD).getHeight();
            assertTrue("crossing <440dp height tightens minHeight (" + lowMinHeight + " < " + tallMinHeight + ")",
                    lowMinHeight < tallMinHeight);
            assertTrue("crossing <440dp height tightens laid-out cardHeight (" + lowCardHeight + " < " + tallCardHeight + ")",
                    lowCardHeight < tallCardHeight);
            dock.dismiss();
        }
    }

    @Test
    @Config(qualifiers = "w673dp-h841dp-port-xhdpi")
    public void resizingDockFitsTheShortcutCardsAndLeavesTheKeyCapsAlone() throws Exception {
        try (var controller = Robolectric.buildActivity(Activity.class).setup().visible()) {
            Activity activity = controller.get();
            StreamMenu menu = open(activity, everything(NvApp.Role.STREAM), new ArrayList<>(), null);
            MaterialButton shortcutsRow = null;
            for (String module : menu.modules()) {
                menu.select(module);
                shortcutsRow = menu.row(SHORTCUTS);
                if (shortcutsRow != null) break;
            }
            assertNotNull("Shortcuts action is offered", shortcutsRow);
            shortcutsRow.performClick();
            settle();

            ControlCenterDock dock = menu.sheet();
            ControlCenterPage page = ReflectionHelpers.getField(dock, "page");
            TileGrid.Tile shortcutTile = null;
            for (int i = 0; i < page.content().getChildCount() && shortcutTile == null; i++) {
                View child = page.content().getChildAt(i);
                if (child instanceof TileGrid && ((TileGrid) child).getChildCount() > 0) {
                    shortcutTile = (TileGrid.Tile) ((TileGrid) child).getChildAt(0);
                }
            }
            assertNotNull("Shortcuts page rendered shortcut cards", shortcutTile);
            int padTopBefore = shortcutTile.getPaddingTop();
            assertEquals("a shortcut is a card like any other", ControlCenterCards.cardHeight(shortcutTile.getContext(), 841), shortcutTile.getMinimumHeight());

            float density = activity.getResources().getDisplayMetrics().density;
            dock.onResized(Math.round(841 * density), Math.round(400 * density));
            assertEquals("and takes the low window's height with them", ControlCenterCards.cardHeight(shortcutTile.getContext(), 400), shortcutTile.getMinimumHeight());
            assertEquals("resizing dock does not overwrite shortcut tile top padding", padTopBefore, shortcutTile.getPaddingTop());

            // The editor's key caps are no cards: they keep the touch target they have.
            TileGrid shortcuts = (TileGrid) shortcutTile.getParent();
            shortcuts.getChildAt(shortcuts.getChildCount() - 1).performClick();
            settle();
            TileGrid.Tile cap = keyCap(page.content());
            assertNotNull("the editor shows its key caps", cap);
            int touch = activity.getResources().getDimensionPixelSize(R.dimen.nj_size_touch_min);
            assertEquals(touch, cap.getMinimumHeight());
            dock.onResized(Math.round(673 * density), Math.round(841 * density));
            assertEquals("resizing dock does not overwrite a key cap's height", touch, cap.getMinimumHeight());
            dock.dismiss();
        }
    }

    /** The first tile under {@code group} that is not a card. */
    private static TileGrid.Tile keyCap(ViewGroup group) {
        for (int i = 0; i < group.getChildCount(); i++) {
            View child = group.getChildAt(i);
            if (child instanceof TileGrid.Tile && !((TileGrid.Tile) child).isCard()) return (TileGrid.Tile) child;
            TileGrid.Tile found = child instanceof ViewGroup ? keyCap((ViewGroup) child) : null;
            if (found != null) return found;
        }
        return null;
    }

    // nightjar#225: TV Control Center options must not truncate across any tab, and two card rows stay visible above the footer.
    @Test @Config(qualifiers = TELEVISION)
    public void tvControlCenterFitsAllTabOptionsWithoutEllipsisAndShowsTwoCardRowsAboveFooter() throws Exception {
        StreamMenu.gamepadForTest = true;
        try (var controller = Robolectric.buildActivity(Activity.class).setup().visible()) {
            Activity activity = controller.get();
            StreamMenu.Options state = everything(NvApp.Role.STREAM);
            state.rateChange = true;
            state.overlayShown = true;
            state.quickSuspendOffered = state.quickSuspendPaused = true;
            StreamMenu menu = open(activity, state, new ArrayList<>(), null);
            layOut(activity, menu);
            ControlCenterDock dock = menu.sheet();
            float scaled = activity.getResources().getDisplayMetrics().scaledDensity;

            // Two full rows of cards fit in Quick's scroll viewport above Return to stream.
            View scroll = dock.page().scroll();
            assertTrue("Quick has at least two rows of cards", menu.grid().getChildCount() >= 3);
            View thirdCard = menu.grid().getChildAt(2);
            int thirdBottom = inWindow(thirdCard)[1] + thirdCard.getHeight();
            int scrollBottom = inWindow(scroll)[1] + scroll.getHeight();
            assertTrue("second row of TV cards fits above footer (" + thirdBottom + " <= " + scrollBottom + ")",
                    thirdBottom <= scrollBottom);

            // On every module, every card, row, primary button, and exit button has zero ellipsis and >= 14sp text.
            for (String module : menu.modules()) {
                menu.select(module);
                layOut(activity, menu);
                TileGrid grid = menu.grid();
                if (grid != null && grid.getVisibility() == View.VISIBLE) {
                    for (int i = 0; i < grid.getChildCount(); i++) {
                        if (grid.getChildAt(i) instanceof TextView) {
                            assertNoEllipsisAndTvMinSize(module + " card " + i, (TextView) grid.getChildAt(i), scaled);
                        }
                    }
                }
            }
            assertNoEllipsisAndTvMinSize("primary", dock.primary(), scaled);
            for (int i = 0; i < dock.exits().getChildCount(); i++) {
                assertNoEllipsisAndTvMinSize("exit " + i, (TextView) dock.exits().getChildAt(i), scaled);
            }
            // Rows stand straight on the panel: no second fill inside it.
            menu.select(ControlCenterModel.CONTROLLER);
            layOut(activity, menu);
            View controllerSettings = menu.row(CONTROLLER_SETTINGS);
            assertNotNull("Controller settings row present on Controller", controllerSettings);
            for (View up = (View) controllerSettings.getParent(); up != dock.panel(); up = (View) up.getParent()) {
                assertNull("no box in the panel", up.getBackground());
            }
            // So has every module's name behind More.
            backToModules(activity, menu);
            for (String module : menu.modules()) assertNoEllipsisAndTvMinSize("module " + module, dock.railEntry(module), scaled);
            dock.dismiss();
        }
        // Standard TV Picture tab (Bitrate slider + Quality + Diagnostics, no extra host-only cards) fits Diagnostics above footer (A-4).
        try (var controller = Robolectric.buildActivity(Activity.class).setup().visible()) {
            Activity activity = controller.get();
            StreamMenu.Options state = options(nativeApiHost(), NvApp.Role.STREAM);
            state.appName = "Skybound";
            state.bitrateKbps = 20000;
            state.bitrateChange = kbps -> kbps;
            StreamMenu menu = open(activity, state, new ArrayList<>(), null);
            menu.select(ControlCenterModel.PICTURE);
            layOut(activity, menu);
            ControlCenterDock dock = menu.sheet();
            View scroll = dock.page().scroll();
            View diagnostics = menu.row(OVERLAY_PAGE);
            assertNotNull("Diagnostics row present on Picture tab", diagnostics);
            int diagBottom = inWindow(diagnostics)[1] + diagnostics.getHeight();
            int picScrollBottom = inWindow(scroll)[1] + scroll.getHeight();
            assertTrue("Diagnostics fits above footer on 1080p TV (" + diagBottom + " <= " + picScrollBottom + ")",
                    diagBottom <= picScrollBottom);
            dock.dismiss();
        }
    }

    private static void assertNoEllipsisAndTvMinSize(String what, TextView view, float scaledDensity) {
        android.text.Layout layout = view.getLayout();
        assertNotNull(what + " laid out", layout);
        for (int line = 0; line < layout.getLineCount(); line++) {
            assertEquals(what + " (\"" + view.getText() + "\") truncated on line " + line,
                    0, layout.getEllipsisCount(line));
        }
        assertTrue(what + " text >= 14sp on TV (got " + (view.getTextSize() / scaledDensity) + "sp)",
                view.getTextSize() / scaledDensity >= TvAudit.MIN_TEXT_SP - 0.05f);
    }

    @Test
    public void dockStepsLocallyOverItsModulesWithoutCrossingJni() throws Exception {
        ControlCenterModel.Page quick = new ControlCenterModel.Page(
                ControlCenterModel.QUICK,
                Collections.singletonList(new StreamMenuModel.Cell(StreamMenuModel.Cell.Kind.TILE, "keyboard", null, null, -1)),
                Collections.emptyList());
        ControlCenterModel.Page audio = new ControlCenterModel.Page(
                ControlCenterModel.AUDIO,
                Collections.singletonList(new StreamMenuModel.Cell(StreamMenuModel.Cell.Kind.TILE, "mute", null, null, -1)),
                Collections.emptyList());
        ControlCenterModel.Page pc = new ControlCenterModel.Page(
                ControlCenterModel.PC,
                Collections.emptyList(),
                Collections.singletonList("reconnect"));
        // Dock constructed directly proves step and hotkey never touch JNI.
        ControlCenterModel.Dock dock = new ControlCenterModel.Dock(
                quick.cards,
                Arrays.asList(quick, audio, pc),
                Collections.singletonList("disconnect"),
                Collections.singletonMap("y", "mute"));

        assertEquals(Arrays.asList(ControlCenterModel.QUICK, ControlCenterModel.AUDIO, ControlCenterModel.PC), dock.modules());
        assertEquals(ControlCenterModel.PC, dock.step(ControlCenterModel.AUDIO, true));
        assertEquals(ControlCenterModel.AUDIO, dock.step(ControlCenterModel.PC, false));
        assertEquals(ControlCenterModel.AUDIO, dock.step(ControlCenterModel.QUICK, true));
        assertEquals(ControlCenterModel.QUICK, dock.step(ControlCenterModel.QUICK, false));
        assertEquals(ControlCenterModel.PC, dock.step(ControlCenterModel.PC, true));
        assertEquals(ControlCenterModel.QUICK, dock.step(ControlCenterModel.PICTURE, true));

        ControlCenterModel.Place place = dock.hotkey("y");
        assertNotNull(place);
        assertEquals(ControlCenterModel.AUDIO, place.module);
        assertEquals(0, place.card);
        assertNull(dock.hotkey("x"));
    }
}

/** With large letters no look breaks a word: boxes, tables, buttons and names give it the room or stand under each other. */
package com.limelight.console;

import static org.junit.Assert.assertEquals;
import static org.junit.Assert.assertFalse;
import static org.junit.Assert.assertTrue;

import android.app.Application;
import android.content.Context;
import android.text.Layout;
import android.view.View;
import android.view.ViewGroup;
import android.widget.LinearLayout;
import android.widget.TextView;

import com.limelight.ui.NameFit;
import com.limelight.ui.PageMetrics;

import org.junit.Before;
import org.junit.Test;
import org.junit.runner.RunWith;
import org.robolectric.Robolectric;
import org.robolectric.RobolectricTestRunner;
import org.robolectric.RuntimeEnvironment;
import org.robolectric.annotation.Config;
import org.robolectric.annotation.GraphicsMode;

import java.util.ArrayList;
import java.util.List;

@RunWith(RobolectricTestRunner.class)
@Config(sdk = 33, application = Application.class, qualifiers = "w750dp-h832dp-port-420dpi",
        shadows = com.limelight.PcViewLifecycleTest.NoNativeMoonBridge.class, instrumentedPackages = "com.limelight.nvstream.jni")
@GraphicsMode(GraphicsMode.Mode.NATIVE)
public class PluginFactsTest {
    private static final String[][] FACTS = {{"Publisher", "Lantern Row Interactive"}, {"Released", "2024"},
            {"Genres", "Adventure, Role-playing (RPG)"}, {"Themes", "Open world, Survival"}, {"Last played", "31 Dec 2026"}};
    private Context context;
    private PageMetrics metrics;

    @Before public void setUp() {
        context = Robolectric.buildActivity(android.app.Activity.class).setup().get();
        metrics = PageMetrics.of(context);
    }

    private TextView words(String text, float size) {
        TextView view = new TextView(context);
        view.setText(text);
        view.setTextSize(size);
        return view;
    }

    private List<LinearLayout> cells(float size, boolean padded) {
        List<LinearLayout> cells = new ArrayList<>();
        for (String[] fact : FACTS) {
            LinearLayout cell = new LinearLayout(context);
            cell.setOrientation(LinearLayout.VERTICAL);
            for (String word : fact) cell.addView(words(word, size));
            if (padded) cell.setPadding(30, 30, 30, 30);
            cells.add(cell);
        }
        return cells;
    }

    private void lay(View view, float dp) {
        int width = metrics.px(dp);
        view.measure(View.MeasureSpec.makeMeasureSpec(width, View.MeasureSpec.EXACTLY), View.MeasureSpec.makeMeasureSpec(0, View.MeasureSpec.UNSPECIFIED));
        view.layout(0, 0, width, view.getMeasuredHeight());
    }

    /** Every line but the last ends after a space. */
    private static void assertWhole(View view) {
        if (view instanceof TextView) {
            Layout lines = ((TextView) view).getLayout();
            for (int i = 0; i + 1 < lines.getLineCount(); i++) {
                char last = lines.getText().charAt(lines.getLineEnd(i) - 1);
                assertTrue(lines.getText() + " breaks after " + last + " at " + view.getWidth() + " wide, " + ((TextView) view).getTextSize(), last == ' ');
            }
        } else if (view instanceof ViewGroup) {
            for (int i = 0; i < ((ViewGroup) view).getChildCount(); i++) assertWhole(((ViewGroup) view).getChildAt(i));
        }
    }

    @Test public void boxesStandInTwoColumnsUntilAWordWouldBreak() {
        for (float size : new float[] {15, 20, 30}) for (float width : new float[] {150, 260, 335, 702}) {
            List<LinearLayout> cells = cells(size, true);
            PluginFacts boxes = new PluginFacts(context, cells, metrics.px(12));
            lay(boxes, width);
            // Not even the whole width holds the longest word of the largest letters here.
            if (size < 30 || width > 150) assertWhole(boxes);
            boolean beside = cells.get(1).getTop() == cells.get(0).getTop() && cells.get(1).getLeft() > 0;
            if (size == 15 && width >= 335) assertTrue("two columns at the usual size", beside);
            if (size == 30 && width == 260) assertFalse("one column", beside);
            assertEquals(beside ? (metrics.px(width) - metrics.px(12)) / 2 : metrics.px(width), cells.get(0).getWidth(), 1);
            assertEquals("the odd last one is as wide as the others", cells.get(0).getWidth(), cells.get(4).getWidth(), 1);
            // Turned wide again, they stand beside each other again.
            lay(boxes, 1200);
            assertEquals(cells.get(0).getHeight(), cells.get(1).getHeight());
            assertTrue(cells.get(1).getLeft() == 0 && ((View) cells.get(1).getParent()).getWidth() > 0 || cells.get(1).getLeft() > metrics.px(500));
        }
    }

    @Test public void boxesThatMissByAHairStandBesideEachOtherInNarrowerLetters() {
        float word = words("Role-playing", 20).getPaint().measureText("Role-playing");
        for (float more : new float[] {1.02f, 0.95f, 0.8f}) {
            List<LinearLayout> cells = cells(20, true);
            PluginFacts boxes = new PluginFacts(context, cells, 20);
            int width = 2 * Math.round(word * more + 60) + 20;
            boxes.measure(View.MeasureSpec.makeMeasureSpec(width, View.MeasureSpec.EXACTLY), View.MeasureSpec.makeMeasureSpec(0, View.MeasureSpec.UNSPECIFIED));
            boxes.layout(0, 0, width, boxes.getMeasuredHeight());
            assertWhole(boxes);
            assertEquals("beside each other with " + more, more > 0.9f, cells.get(1).getLeft() > 0);
            for (LinearLayout cell : cells) for (int i = 0; i < 2; i++) {
                float letters = ((TextView) cell.getChildAt(i)).getTextScaleX();
                assertTrue(more + ": " + letters, more == 0.95f ? letters < 1 && letters >= 0.9f : letters == 1);
            }
        }
    }

    @Test public void aTablesValueStandsUnderItsNameWhereAWordWouldBreak() {
        for (float size : new float[] {15, 20, 30}) for (float width : new float[] {200, 335, 702}) {
            List<LinearLayout> rows = cells(size, false);
            PluginFacts table = new PluginFacts(context, rows, metrics);
            lay(table, width);
            assertWhole(table);
            LinearLayout row = rows.get(0);
            boolean beside = row.getOrientation() == LinearLayout.HORIZONTAL;
            if (size == 15 && width >= 335 || width == 702) assertTrue(size + " " + width, beside);
            if (size == 30 && width == 200) assertFalse(beside);
            for (LinearLayout other : rows) assertEquals("one form for all rows", row.getOrientation(), other.getOrientation());
        }
    }

    @Test public void aButtonUnderPlayKeepsItsWholeWord() {
        StageActions row = new StageActions(context, null);
        for (String word : new String[] {"Resume", "A", "B", "Quit game"}) {
            TextView button = words(word, 30);
            button.setSingleLine();
            row.addView(button);
        }
        row.setUnder(true, false, metrics.px(8), null);
        int free = View.MeasureSpec.makeMeasureSpec(0, View.MeasureSpec.UNSPECIFIED);
        View quit = row.getChildAt(3);
        quit.measure(free, free);
        int whole = quit.getMeasuredWidth();
        // As much as the three need together, where an even share is too little for the last one.
        row.measure(View.MeasureSpec.makeMeasureSpec(whole * 2, View.MeasureSpec.AT_MOST), free);
        assertEquals(whole, quit.getMeasuredWidth());
    }

    @Test public void aLongWordUnderACoverIsNotBroken() {
        TextView name = words("Brightwater", 30);
        float needs = name.getPaint().measureText("Brightwater");
        assertTrue(NameFit.words(name, "Brightwater", Math.round(needs * 0.95f)));
        assertTrue("a little narrower", name.getTextScaleX() < 1 && name.getTextScaleX() >= 0.9f);
        assertFalse("one line with dots", NameFit.words(name, "Brightwater", Math.round(needs * 0.6f)));
        assertEquals(1, name.getTextScaleX(), 0);
        assertTrue("two short words take two lines", NameFit.words(name, "Open World", Math.round(name.getPaint().measureText("World") + 2)));
        assertEquals(1, name.getTextScaleX(), 0);
    }

    /** "Veröffentlicht" broke after its 13th letter: at 97 % its letters were still 28 pixels wide, not 27. */
    @Test public void lettersThatKeepToWholePixelsGetNarrowerUntilTheyFit() {
        double[] scale = {0};
        assertTrue(NameFit.narrow(letters -> 380.0 / (14 * Math.round(28 * (scale[0] = letters)))));
        assertEquals(27, Math.round(28 * scale[0]));
        assertTrue(scale[0] > 0.9);
        assertFalse(NameFit.narrow(letters -> 340.0 / (14 * Math.round(28 * (scale[0] = letters)))));
        assertEquals("as they were", 1, scale[0], 0);
    }

    @Test public void aGamesPageHasOneColumnWhereLargeLettersNeedIt() {
        assertTrue(GamePage.aside(context, metrics, metrics.px(702)) > 0);
        RuntimeEnvironment.setFontScale(2);
        try {
            Context large = Robolectric.buildActivity(android.app.Activity.class).setup().get();
            PageMetrics m = PageMetrics.of(large);
            assertEquals(0, GamePage.aside(large, m, m.px(702)));
            assertTrue("a tablet still has two", GamePage.aside(large, m, m.px(1200)) > 0);
        } finally {
            RuntimeEnvironment.setFontScale(1);
        }
    }
}

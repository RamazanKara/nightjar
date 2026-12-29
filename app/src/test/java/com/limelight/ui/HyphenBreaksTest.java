package com.limelight.ui;

import static org.junit.Assert.assertEquals;
import static org.junit.Assert.assertFalse;
import static org.junit.Assert.assertNull;
import static org.junit.Assert.assertTrue;

import android.app.Application;
import android.content.Context;
import android.graphics.Rect;
import android.view.ContextThemeWrapper;
import android.view.LayoutInflater;
import android.view.View;
import android.view.ViewGroup;
import android.widget.FrameLayout;
import android.widget.TextView;

import com.limelight.R;

import org.junit.Test;
import org.junit.runner.RunWith;
import org.robolectric.Robolectric;
import org.robolectric.RobolectricTestRunner;
import org.robolectric.RuntimeEnvironment;
import org.robolectric.annotation.Config;
import org.robolectric.annotation.GraphicsMode;

/** Where a line that is too narrow ends: a page's name behind a hyphen, and a row of buttons before a link, whose words then start it. */
@RunWith(RobolectricTestRunner.class)
@GraphicsMode(GraphicsMode.Mode.NATIVE)
@Config(sdk = 34, application = Application.class, qualifiers = "w360dp-h740dp-port-xhdpi")
public class HyphenBreaksTest {
    private static Context themed() {
        return new ContextThemeWrapper(RuntimeEnvironment.getApplication(), R.style.AppTheme);
    }

    private static void layOut(View view, int width) {
        view.measure(View.MeasureSpec.makeMeasureSpec(width, View.MeasureSpec.EXACTLY), View.MeasureSpec.makeMeasureSpec(0, View.MeasureSpec.UNSPECIFIED));
        view.layout(0, 0, width, view.getMeasuredHeight());
    }

    /** At large type a PC's page said "Living", and "-room PC" under it. */
    @Test
    public void aPagesNameBreaksBehindItsHyphenOnlyWhileItMust() {
        PageHead head = new PageHead(themed(), null);
        head.setTitle("Living-room PC");
        head.setCount("12");
        TextView title = head.findViewById(R.id.page_title);
        float word = title.getPaint().measureText("Living-room");
        int margins = 2 * PageMetrics.of(themed()).marginPx() + head.findViewById(R.id.page_count).getWidth();
        layOut(head, Math.round(word * .85f) + margins);
        assertTrue("too wide for one line", title.getLineCount() > 1);
        String first = title.getText().subSequence(0, title.getLayout().getLineEnd(0)).toString();
        assertEquals("Living-" + HyphenBreaks.BREAK, first);
        assertEquals("read aloud it is one name", "Living-room PC", String.valueOf(title.getContentDescription()));

        layOut(head, Math.round(word * 4) + margins);
        assertEquals("Living-room PC", title.getText().toString());
        assertNull(title.getContentDescription());
        head.setTitle("Tower");
        layOut(head, Math.round(word * 4) + margins);
        assertEquals("Tower", title.getText().toString());
    }

    private static WrapRow row(boolean linksOnEdge, String button, String words) {
        Context context = themed();
        WrapRow row = new WrapRow(context, Robolectric.buildAttributeSet().addAttribute(R.attr.linksOnEdge, String.valueOf(linksOnEdge)).build());
        LayoutInflater inflater = LayoutInflater.from(context);
        GlassButton first = (GlassButton) inflater.inflate(R.layout.settings_button, row, false);
        GlassButton link = (GlassButton) inflater.inflate(R.layout.settings_button_quiet, row, false);
        first.setText(button);
        link.setText(words);
        row.addView(first);
        row.addView(link);
        assertTrue(link.isLink());
        assertFalse(first.isLink());
        return row;
    }

    /** Its box started 2dp outside a phone's window and its ring 8dp, because its words stand on the page's margin. */
    @Test
    public void aLinkOnALineOfItsOwnHasItsWordsOnTheEdgeAndItsRingInsideTheMargin() {
        float density = themed().getResources().getDisplayMetrics().density;
        int margin = Math.round(16 * density), touch = Math.round(48 * density), ring = PageMetrics.ringReach(themed());
        for (String words : new String[] {"So verbindest du dich", "OK"}) {
            WrapRow row = row(true, "PC hinzufügen", words);
            View add = row.getChildAt(0);
            GlassButton link = (GlassButton) row.getChildAt(1);
            layOut(row, 4000);
            assertEquals("beside the button", add.getTop(), link.getTop());
            assertTrue(link.getLeft() >= add.getRight());
            int beside = link.getWidth(), room = link.getPaddingStart();

            int narrow = Math.max(add.getWidth(), beside) + 1;
            for (int pass = 0; pass < 2; pass++) {
                layOut(row, narrow);
                assertTrue("on the next line", link.getTop() >= add.getBottom());
                assertEquals("its words start the line", 0, link.getLeft() + link.getPaddingStart());
                assertEquals("they are whole", 1, link.getLineCount());
                assertTrue("its ring is inside the narrowest margin", link.getLeft() - ring >= -margin);
                assertTrue("and on the other side", link.getRight() + ring <= narrow + margin);
                assertTrue("a finger still finds it: " + link.getWidth(), link.getWidth() >= touch && link.getHeight() >= touch);
                assertEquals("the first of the row stays where it is", 0, add.getLeft());
                assertEquals("nothing is cut", row.getHeight(), link.getBottom());
            }

            // It could stand beside the button without its room: it does not go back before there is room for all of it.
            layOut(row, add.getWidth() + beside - 1);
            assertTrue(link.getTop() >= add.getBottom());
            layOut(row, 4000);
            assertEquals("back beside the button", add.getTop(), link.getTop());
            assertEquals("with its room", room, link.getPaddingStart());
            assertEquals(beside, link.getWidth());
        }
    }

    /** A tip's card cut the ring of its buttons at its padding, on every side. */
    @Test
    public void aTipsButtonsHaveTheirRingsWholeAndInsideItsCard() {
        Context context = themed();
        ViewGroup page = new FrameLayout(context);
        View card = LayoutInflater.from(context).inflate(R.layout.view_stream_tip, page, false);
        page.addView(card);
        card.setVisibility(View.VISIBLE);
        GlassButton main = card.findViewById(R.id.stream_tip_main), leave = card.findViewById(R.id.stream_tip_leave);
        GlassButton why = card.findViewById(R.id.stream_tip_why);
        main.setText("Auf 40 Mbit/s stellen");
        leave.setText("So lassen");
        layOut(page, 4000);
        layOut(page, main.getWidth() + card.getPaddingLeft() + card.getPaddingRight() + 1);
        assertTrue(leave.getTop() >= main.getBottom());
        assertEquals("its words stand under the tip's", 0, leave.getLeft() + leave.getPaddingStart());
        int ring = PageMetrics.ringReach(context);
        for (View button : new View[] {main, leave, why}) {
            Rect at = new Rect(-ring, -ring, button.getWidth() + ring, button.getHeight() + ring);
            ((ViewGroup) card).offsetDescendantRectToMyCoords(button, at);
            assertTrue(at + " in " + card.getWidth(), at.left >= 0 && at.right <= card.getWidth() && at.bottom <= card.getHeight());
            FocusRingReach.assertWhole(button);
        }
    }

    /** A row that places itself, such as a Work heading, keeps every link inside. */
    @Test
    public void aRowThatDoesNotAskForItKeepsItsLinksInside() {
        WrapRow row = row(false, "Aktualisieren", "Arbeitsbereich speichern");
        GlassButton link = (GlassButton) row.getChildAt(1);
        layOut(row, 4000);
        int room = link.getPaddingStart();
        layOut(row, Math.max(row.getChildAt(0).getWidth(), link.getWidth()) + 1);
        assertTrue(link.getTop() >= row.getChildAt(0).getBottom());
        assertEquals(0, link.getLeft());
        assertEquals(room, link.getPaddingStart());
    }
}

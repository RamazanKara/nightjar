package com.limelight.ui;

import static org.junit.Assert.assertEquals;
import static org.junit.Assert.assertNull;
import static org.junit.Assert.assertTrue;

import android.app.Application;
import android.content.Context;
import android.view.ContextThemeWrapper;
import android.view.LayoutInflater;
import android.view.View;
import android.widget.TextView;

import com.limelight.R;

import org.junit.Test;
import org.junit.runner.RunWith;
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

    @Test
    public void aLinkOnALineOfItsOwnHasItsWordsOnTheEdge() {
        Context context = themed();
        WrapRow row = new WrapRow(context);
        LayoutInflater inflater = LayoutInflater.from(context);
        GlassButton add = (GlassButton) inflater.inflate(R.layout.settings_button_quiet, row, false);
        GlassButton link = (GlassButton) inflater.inflate(R.layout.settings_button_quiet, row, false);
        add.setText("PC hinzufügen");
        link.setText("So verbindest du dich");
        row.addView(add);
        row.addView(link);
        assertTrue(link.isLink());

        layOut(row, 4000);
        assertEquals("beside the button", add.getTop(), link.getTop());
        assertTrue(link.getLeft() >= add.getRight());

        layOut(row, Math.max(add.getWidth(), link.getWidth()) + 1);
        assertTrue("on the next line", link.getTop() >= add.getBottom());
        assertEquals("its words start the line", 0, link.getLeft() + link.getPaddingStart());
        assertEquals("the first of the row stays where it is", 0, add.getLeft());
        assertEquals("nothing is cut", row.getHeight(), link.getBottom());
    }
}

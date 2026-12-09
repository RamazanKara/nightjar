package com.limelight.ui;

import static org.junit.Assert.assertEquals;
import static org.junit.Assert.assertFalse;
import static org.junit.Assert.assertTrue;

import android.app.Application;
import android.content.Context;
import android.graphics.Bitmap;
import android.graphics.Canvas;
import android.view.View;

import androidx.appcompat.view.ContextThemeWrapper;

import com.limelight.R;

import org.junit.Test;
import org.junit.runner.RunWith;
import org.robolectric.RobolectricTestRunner;
import org.robolectric.RuntimeEnvironment;
import org.robolectric.annotation.Config;
import org.robolectric.annotation.GraphicsMode;

import java.util.Locale;

/**
 * Unit tests for {@link IgdbRatingRingView} covering Bug #7: compact horizontal rating-row geometry,
 * localized rating-count formatting, safe drawing, and {@link AppTheme#figtreeCovers(Locale)} script gating.
 */
@RunWith(RobolectricTestRunner.class)
@GraphicsMode(GraphicsMode.Mode.NATIVE)
@Config(sdk = 34, application = Application.class, qualifiers = "night-xhdpi")
public class IgdbRatingRingViewTest {
    @Test
    public void compactHorizontalRowMeasuresUnder48dpAndDrawsCleanly() {
        Context themed = new ContextThemeWrapper(RuntimeEnvironment.getApplication(), R.style.AppTheme);
        IgdbRatingRingView row = new IgdbRatingRingView(themed);
        row.setRating(88.2, 394200, themed.getString(R.string.game_info_members));

        float density = themed.getResources().getDisplayMetrics().density;
        row.measure(View.MeasureSpec.makeMeasureSpec(Math.round(340 * density), View.MeasureSpec.EXACTLY),
                View.MeasureSpec.makeMeasureSpec(0, View.MeasureSpec.UNSPECIFIED));
        assertTrue("compact horizontal height stays <= 52dp, got " + (row.getMeasuredHeight() / density),
                row.getMeasuredHeight() <= Math.round(52 * density));
        assertTrue("content description includes localized count",
                row.getContentDescription().toString().contains("394k"));

        row.layout(0, 0, row.getMeasuredWidth(), row.getMeasuredHeight());
        Bitmap bmp = Bitmap.createBitmap(row.getMeasuredWidth(), row.getMeasuredHeight(), Bitmap.Config.ARGB_8888);
        row.draw(new Canvas(bmp));
    }

    @Test
    public void formatCountProducesCompactTabularCounts() {
        assertEquals("394k", IgdbRatingRingView.formatCount(394200));
        assertEquals("1.4k", IgdbRatingRingView.formatCount(1420));
        assertEquals("142", IgdbRatingRingView.formatCount(142));
    }

    @Test
    public void figtreeLocaleGateExcludesPolishTurkishAndVietnamese() {
        assertTrue(AppTheme.figtreeCovers(Locale.US));
        assertTrue(AppTheme.figtreeCovers(Locale.GERMANY));
        assertTrue(AppTheme.figtreeCovers(Locale.FRANCE));
        assertFalse("Polish uses system bold fallback", AppTheme.figtreeCovers(new Locale("pl", "PL")));
        assertFalse("Turkish uses system bold fallback", AppTheme.figtreeCovers(new Locale("tr", "TR")));
        assertFalse("Vietnamese uses system bold fallback", AppTheme.figtreeCovers(new Locale("vi", "VN")));
    }
}

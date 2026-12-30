package com.limelight.console;

import static org.junit.Assert.assertEquals;
import static org.junit.Assert.assertTrue;

import android.app.Application;
import android.graphics.Bitmap;
import android.graphics.Canvas;
import android.graphics.Color;
import android.view.ContextThemeWrapper;
import android.view.View;
import android.widget.TextView;

import com.limelight.R;
import com.limelight.ui.InputSource;
import com.limelight.ui.PageMetrics;
import com.limelight.ui.PluginSession;

import org.json.JSONObject;
import org.junit.Test;
import org.junit.runner.RunWith;
import org.robolectric.RobolectricTestRunner;
import org.robolectric.RuntimeEnvironment;
import org.robolectric.annotation.Config;
import org.robolectric.annotation.GraphicsMode;
import org.robolectric.util.ReflectionHelpers;

/** The canvas behind the key hints: the page under it has gone where the words begin. */
@RunWith(RobolectricTestRunner.class)
@GraphicsMode(GraphicsMode.Mode.NATIVE)
@Config(sdk = 28, application = Application.class)
public class HomeHintsFadeTest {
    @Test
    @Config(qualifiers = "w960dp-h540dp-land-television-night-xhdpi")
    public void aTrialReleasesTheTvHintRowUntilTheTrialEnds() throws Exception {
        ContextThemeWrapper context = new ContextThemeWrapper(RuntimeEnvironment.getApplication(), R.style.AppTheme);
        TextView line = new TextView(context);
        PageMetrics metrics = PageMetrics.of(context);
        HomeHints hints = new HomeHints(context, line, InputSource.REMOTE);
        JSONObject previous = ReflectionHelpers.getStaticField(PluginSession.class, "state");
        try {
            ReflectionHelpers.setStaticField(PluginSession.class, "state", new JSONObject().put("trial", new JSONObject()));
            hints.onFocus("Open", "Options");
            assertEquals(View.GONE, line.getVisibility());
            assertEquals(0, HomeHints.foot(metrics, line));
            assertEquals(0, HomeHints.room(metrics));
        } finally {
            ReflectionHelpers.setStaticField(PluginSession.class, "state", previous);
        }
        hints.onFocus("Open", "Options");
        assertEquals(View.VISIBLE, line.getVisibility());
        assertTrue(HomeHints.foot(metrics, line) > 0);
        assertTrue(HomeHints.room(metrics) > 0);
    }

    /** A gesture bar makes the line higher. The fade grew with it, and a heading of the page stood behind the words. */
    @Test
    public void thePageIsGoneWhereTheWordsBeginHoweverMuchTheWindowTakes() {
        for (int window : new int[] {0, 24, 48}) {
            TextView line = new TextView(new ContextThemeWrapper(RuntimeEnvironment.getApplication(), R.style.AppTheme));
            HomeHints.fade(line);
            line.setPadding(0, 16, 0, 18 + window);
            int height = 16 + 26 + 18 + window;
            line.measure(View.MeasureSpec.makeMeasureSpec(100, View.MeasureSpec.EXACTLY),
                    View.MeasureSpec.makeMeasureSpec(height, View.MeasureSpec.EXACTLY));
            line.layout(0, 0, 100, height);
            Bitmap bitmap = Bitmap.createBitmap(100, height, Bitmap.Config.ARGB_8888);
            line.draw(new Canvas(bitmap));
            assertTrue("it starts clear", Color.alpha(bitmap.getPixel(50, 0)) < 40);
            for (int y = 17; y < height; y++) assertEquals("opaque at " + y + " over " + window, 255, Color.alpha(bitmap.getPixel(50, y)));
        }
    }
}

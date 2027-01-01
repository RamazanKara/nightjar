/** The Plugins page is laid out by the room it has: a half of a folded screen is a phone's width. */
package com.limelight.ui;

import static org.junit.Assert.assertEquals;
import static org.junit.Assert.assertTrue;
import static org.robolectric.Shadows.shadowOf;

import android.content.Intent;
import android.graphics.Rect;
import android.os.Looper;
import android.view.View;
import android.view.ViewGroup;
import android.widget.LinearLayout;

import androidx.core.util.Consumer;
import androidx.window.layout.FoldingFeature;
import androidx.window.layout.WindowLayoutInfo;

import com.limelight.R;

import org.junit.Test;
import org.junit.runner.RunWith;
import org.robolectric.Robolectric;
import org.robolectric.RobolectricTestRunner;
import org.robolectric.RuntimeEnvironment;
import org.robolectric.android.controller.ActivityController;
import org.robolectric.annotation.Config;
import org.robolectric.util.ReflectionHelpers;

import java.util.Collections;

@RunWith(RobolectricTestRunner.class)
@Config(sdk = 33, application = android.app.Application.class, shadows = com.limelight.PcViewLifecycleTest.NoNativeMoonBridge.class,
        instrumentedPackages = "com.limelight.nvstream.jni")
public class PluginsPageFoldTest {
    private static ViewGroup page(PluginsActivity page) {
        return (ViewGroup) ((ViewGroup) page.findViewById(R.id.plugin_scroll)).getChildAt(0);
    }

    private static LinearLayout firstRow(PluginsActivity page) {
        for (int i = 0; i < page(page).getChildCount(); i++) {
            View child = page(page).getChildAt(i);
            if (child instanceof LinearLayout) return (LinearLayout) child;
        }
        throw new AssertionError("no pictures");
    }

    private static void fold(PluginsActivity page, boolean half) {
        View root = page.getWindow().getDecorView();
        int width = root.getWidth(), height = root.getHeight();
        Object layout = page.findViewById(android.R.id.content).getTag(R.id.adaptive_layout);
        Consumer<WindowLayoutInfo> listener = ReflectionHelpers.getField(layout, "listener");
        listener.accept(new WindowLayoutInfo(!half ? Collections.emptyList() : Collections.singletonList(new FoldingFeature() {
            @Override public Rect getBounds() { return new Rect(width / 2 - 10, 0, width / 2 + 10, height); }
            @Override public boolean isSeparating() { return true; }
            @Override public State getState() { return State.HALF_OPENED; }
            @Override public Orientation getOrientation() { return Orientation.VERTICAL; }
            @Override public OcclusionType getOcclusionType() { return OcclusionType.NONE; }
        })));
        lay(page);
    }

    private static void lay(PluginsActivity page) {
        android.content.res.Configuration size = page.getResources().getConfiguration();
        float density = page.getResources().getDisplayMetrics().density;
        int width = Math.round(size.screenWidthDp * density), height = Math.round(size.screenHeightDp * density);
        View root = page.getWindow().getDecorView();
        for (int i = 0; i < 3; i++) {
            root.measure(View.MeasureSpec.makeMeasureSpec(width, View.MeasureSpec.EXACTLY), View.MeasureSpec.makeMeasureSpec(height, View.MeasureSpec.EXACTLY));
            root.layout(0, 0, width, height);
            shadowOf(Looper.getMainLooper()).idle();
        }
    }

    @Test public void aBookHasTwoPicturesInARowAndTheOpenedScreenThree() {
        RuntimeEnvironment.setQualifiers("w750dp-h832dp-port-420dpi");
        try (ActivityController<PluginsActivity> controller = Robolectric.buildActivity(PluginsActivity.class).setup().visible()) {
            PluginsActivity page = controller.get();
            lay(page);
            assertEquals(3, firstRow(page).getChildCount());
            View second = firstRow(page).getChildAt(1);
            Object look = second.getTag();
            second.setFocusableInTouchMode(true);
            assertTrue(second.requestFocus());
            fold(page, true);
            assertEquals(2, firstRow(page).getChildCount());
            Rect at = new Rect();
            firstRow(page).getChildAt(0).getDrawingRect(at);
            ((ViewGroup) page.getWindow().getDecorView()).offsetDescendantRectToMyCoords(firstRow(page).getChildAt(0), at);
            assertTrue("beside the fold " + at, at.left >= page.getWindow().getDecorView().getWidth() / 2 + 10);
            fold(page, false);
            assertEquals(3, firstRow(page).getChildCount());
            assertEquals(look, firstRow(page).getChildAt(1).getTag());
        }
    }

    @Test public void aLooksOwnPageStandsInOneColumnThereAndKeepsTheChosenColour() {
        RuntimeEnvironment.setQualifiers("w750dp-h832dp-port-420dpi");
        Intent intent = new Intent(RuntimeEnvironment.getApplication(), PluginsActivity.class).putExtra("detail", "panorama");
        try (ActivityController<PluginsActivity> controller = Robolectric.buildActivity(PluginsActivity.class, intent).setup().visible()) {
            PluginsActivity page = controller.get();
            lay(page);
            java.util.List<GlassButton> colors = ReflectionHelpers.getField(page, "colors");
            int count = colors.size();
            assertTrue(count > 1);
            Object last = colors.get(count - 1).getTag();
            colors.get(count - 1).performClick();
            assertEquals("beside its pictures", LinearLayout.HORIZONTAL, firstRow(page).getOrientation());
            fold(page, true);
            assertEquals("under its pictures", LinearLayout.VERTICAL, firstRow(page).getOrientation());
            assertEquals(count, colors.size());
            assertEquals(last, ReflectionHelpers.getField(page, "palette"));
            assertTrue(colors.get(count - 1).isSelected());
        }
    }
}

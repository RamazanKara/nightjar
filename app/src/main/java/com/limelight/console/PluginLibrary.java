/** Resolve Home's initial View without writing plugin defaults to the player's settings. */
package com.limelight.console;

import android.content.Context;
import android.graphics.Color;
import android.graphics.drawable.GradientDrawable;
import android.view.Gravity;
import android.view.View;
import android.view.ViewGroup;
import android.widget.FrameLayout;
import android.widget.LinearLayout;
import android.widget.TextView;

import com.limelight.ui.PageMetrics;
import com.limelight.ui.PluginContext;

import org.json.JSONArray;

import java.util.Locale;

final class PluginLibrary {
    private PluginLibrary() {}

    static HomeView view(Context context, HomeView original) {
        PluginContext plugin = PluginContext.of(context);
        if (plugin == null) return original;
        HomeView.Layout layout = HomeView.Layout.valueOf(plugin.home.optString("library", "rows").toUpperCase(Locale.ROOT));
        // Under a stage in the middle (Showcase), All games defaults to a poster grid unless the player chose another layout.
        if (PluginViews.layout(context) == null && isShowcaseGridDefault(plugin)) {
            layout = HomeView.Layout.GRID;
        }
        HomeView result = original.with(layout);
        // One row of all games starts with the ones somebody plays now.
        if (plugin.artPage && !PluginViews.sorted(context)) result = result.with(HomeView.Sort.LAST_PLAYED).with(HomeView.Order.DESCENDING);
        if (PluginViews.grouped(context)) return result;
        JSONArray rows = plugin.home.optJSONArray("rows");
        return result.with(has(rows, "stores") ? HomeView.Group.STORE : HomeView.Group.NONE);
    }

    static boolean isShowcaseGridDefault(PluginContext plugin) {
        return plugin != null && plugin.showcase && has(plugin.home.optJSONArray("rows"), "all")
                && "rows".equals(plugin.home.optString("library", "rows"));
    }

    static boolean isShowcase(Context context) {
        PluginContext plugin = PluginContext.of(context);
        return plugin != null && plugin.showcase;
    }

    static boolean has(JSONArray rows, String key) {
        if (rows != null) for (int i = 0; i < rows.length(); i++) if (key.equals(rows.optString(i))) return true;
        return false;
    }

    /** A look's button at the end of a heading: its sign ends where the covers under it do, on a TV as well. */
    static void endHead(View button) {
        if (PluginContext.of(button.getContext()) == null) return;
        ((ViewGroup.MarginLayoutParams) button.getLayoutParams()).setMarginEnd(-button.getPaddingEnd());
    }

    /**
     * As many columns as the page's grid has, in a list whose content is {@code width} pixels wide, a cover's own space on both sides
     * included: a look has one grid for its shelves, All games and a search.
     */
    static int columns(Context context, int width, int height, float scale, PluginPlace.Part part) {
        PluginPlace place = place(context, width, height, scale, part);
        return place == null ? HomeFocusManager.columnsFor(width, HomeFocusManager.cardWidth(context, scale)) : place.columns;
    }

    /** How many lines the words under such a grid's covers have. */
    static int nameLines(Context context, int width, int height, float scale, PluginPlace.Part part) {
        PluginPlace place = place(context, width, height, scale, part);
        return place == null ? 1 : place.names;
    }

    private static PluginPlace place(Context context, int width, int height, float scale, PluginPlace.Part part) {
        PluginContext look = PluginContext.of(context);
        if (look == null) return null;
        int inset = context.getResources().getDimensionPixelSize(com.limelight.R.dimen.cover_inset);
        return PluginPlace.gridOf(look, Math.max(1, width - 2 * inset), height, scale, part);
    }

    static int posterHeight(int width) {
        return Math.max(1, width * 3 / 2);
    }

    static int height(Context context, int width) {
        return height(context, width, false);
    }

    static int height(Context context, int width, boolean gridCovers) {
        PluginContext plugin = PluginContext.of(context);
        if (plugin != null && !(gridCovers && plugin.showcase)) {
            switch (plugin.home.optString("covers")) {
                case "wide": return Math.max(1, width * 9 / 16);
                case "square": return width;
            }
        }
        return posterHeight(width);
    }

    /** Put the existing label at the foot of the picture. The item still owns all speech and input. */
    static boolean decorate(View item, View frame, TextView title, TextView subtitle) {
        return decorate(item, frame, title, subtitle, false);
    }

    static boolean decorate(View item, View frame, TextView title, TextView subtitle, boolean gridCovers) {
        PluginContext plugin = PluginContext.of(item.getContext());
        if (plugin == null || frame == null) return false;
        // Showcase grids (All games, Search) keep captions under poster covers.
        if (gridCovers && plugin.showcase) return false;
        PageMetrics m = PageMetrics.of(plugin);
        // A line of a list has its name beside the cover.
        if (subtitle != null) return false;
        if (!"over".equals(plugin.home.optString("names"))) return false;
        ((ViewGroup) title.getParent()).removeView(title);
        ((FrameLayout) frame).addView(title, new FrameLayout.LayoutParams(-1, -2, Gravity.BOTTOM));
        title.setBackground(new GradientDrawable(GradientDrawable.Orientation.TOP_BOTTOM,
                plugin.artPage ? new int[]{Color.TRANSPARENT, Color.BLACK, Color.BLACK}
                        : new int[]{Color.TRANSPARENT, 0xb8000000, 0xe0000000}));
        title.setTextColor(Color.WHITE);
        title.setPadding(m.px(12), m.px(30), m.px(12), m.px(10));
        return true;
    }
}

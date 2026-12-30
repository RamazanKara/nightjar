/** Resolve Home's initial View without writing plugin defaults to the player's settings. */
package com.limelight.console;

import android.content.Context;
import android.content.SharedPreferences;
import android.graphics.Color;
import android.graphics.drawable.GradientDrawable;
import android.preference.PreferenceManager;
import android.view.Gravity;
import android.view.View;
import android.view.ViewGroup;
import android.widget.FrameLayout;
import android.widget.ImageView;
import android.widget.LinearLayout;
import android.widget.TextView;

import com.limelight.R;
import com.limelight.grid.assets.CachedAppAssetLoader;
import com.limelight.nvstream.http.ComputerDetails;
import com.limelight.nvstream.http.NvApp;
import com.limelight.ui.PageMetrics;
import com.limelight.ui.PluginContext;

import org.json.JSONArray;

import java.util.Locale;

final class PluginLibrary {
    private PluginLibrary() {}

    static HomeView view(Context context, HomeView original) {
        PluginContext plugin = PluginContext.of(context);
        if (plugin == null) return original;
        SharedPreferences prefs = PreferenceManager.getDefaultSharedPreferences(context);
        HomeView.Layout layout = HomeView.Layout.valueOf(plugin.home.optString("library", "rows").toUpperCase(Locale.ROOT));
        HomeView result = original.with(layout);
        if (prefs.contains(HomeView.KEY_GROUP)) return result;
        JSONArray rows = plugin.home.optJSONArray("rows");
        return result.with(has(rows, "stores") ? HomeView.Group.STORE : HomeView.Group.NONE);
    }

    static boolean has(JSONArray rows, String key) {
        if (rows != null) for (int i = 0; i < rows.length(); i++) if (key.equals(rows.optString(i))) return true;
        return false;
    }

    static float width(Context context) {
        PluginContext plugin = PluginContext.of(context);
        if (plugin == null) return 1f;
        switch (plugin.home.optString("covers")) {
            case "wide": return plugin.getResources().getConfiguration().screenHeightDp < 480 ? 1.35f : 1.9f;
            case "square": return com.limelight.ui.GlassForm.of(plugin) == com.limelight.ui.GlassForm.TELEVISION ? 1f : 1.12f;
            default: return 1f;
        }
    }

    /** Share the stage's bounded loader and discard answers for recycled cards. */
    static void banner(CoverLoaders covers, ComputerDetails pc, NvApp app, HomeModel.GameCard game,
                       ImageView image, TextView fallback) {
        HeroArtLoader loader = covers.heroArt();
        if (!loader.mayHave(pc, app, game.source) && loader.peek(pc, app, game.source) == null) return;
        loader.load(pc, app, game.source, wide -> {
            if (wide == null || image.getTag(R.id.console_cover_frame) != game) return;
            CachedAppAssetLoader.clearBoundView(image);
            image.setTag(null);
            image.setVisibility(View.VISIBLE);
            image.setImageBitmap(wide);
            fallback.setVisibility(View.GONE);
        });
    }

    static int height(Context context, int width) {
        PluginContext plugin = PluginContext.of(context);
        if (plugin != null) {
            switch (plugin.home.optString("covers")) {
                case "wide": return Math.max(1, width * 9 / 16);
                case "square": return width;
            }
        }
        return Math.max(1, width * 3 / 2);
    }

    /** Put the existing label at the foot of the picture. The item still owns all speech and input. */
    static boolean decorate(View item, View frame, TextView title, TextView subtitle) {
        PluginContext plugin = PluginContext.of(item.getContext());
        if (plugin == null || frame == null) return false;
        PageMetrics m = PageMetrics.of(plugin);
        if (subtitle != null) {
            if ("list".equals(plugin.home.optString("library"))) {
                item.setMinimumHeight(m.px(m.phone() ? 58 : 50));
                frame.setVisibility(View.GONE);
                LinearLayout.LayoutParams lp = (LinearLayout.LayoutParams) ((View) title.getParent()).getLayoutParams();
                lp.setMarginStart(0);
                if (!m.phone() && plugin.getResources().getConfiguration().fontScale <= 1.3f) {
                    LinearLayout words = (LinearLayout) title.getParent();
                    words.setOrientation(LinearLayout.HORIZONTAL);
                    words.setGravity(Gravity.CENTER_VERTICAL);
                    title.setLayoutParams(new LinearLayout.LayoutParams(0, -2, 1));
                    subtitle.setLayoutParams(new LinearLayout.LayoutParams(0, -2, 1));
                }
            }
            return false;
        }
        if (!"over".equals(plugin.home.optString("names"))) return false;
        ((ViewGroup) title.getParent()).removeView(title);
        ((FrameLayout) frame).addView(title, new FrameLayout.LayoutParams(-1, -2, Gravity.BOTTOM));
        title.setBackground(new GradientDrawable(GradientDrawable.Orientation.TOP_BOTTOM,
                new int[]{Color.TRANSPARENT, 0xb8000000, 0xe0000000}));
        title.setTextColor(Color.WHITE);
        title.setPadding(m.px(12), m.px(30), m.px(12), m.px(10));
        return true;
    }
}

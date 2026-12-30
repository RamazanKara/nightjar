/** A page's own resources. The activity, dialogs and the video window keep Nightjar's resources. */
package com.limelight.ui;

import android.content.Context;
import android.content.ContextWrapper;
import android.content.res.Configuration;
import android.content.res.loader.ResourcesLoader;
import android.content.res.loader.ResourcesProvider;
import android.os.ParcelFileDescriptor;
import android.system.Os;
import android.util.TypedValue;
import android.view.ContextThemeWrapper;

import androidx.annotation.RequiresApi;

import com.limelight.R;

import org.json.JSONException;
import org.json.JSONObject;

import java.io.FileOutputStream;
import java.util.TreeMap;

public final class PluginContext extends ContextThemeWrapper {
    public final JSONObject home, game, background;
    public final float spacing, grow;
    public final int line;
    public final boolean day, still, quick;

    @RequiresApi(30)
    PluginContext(Context base, JSONObject look) throws Exception {
        super(base, AppTheme.isOledBlack(base) ? R.style.OledBlackTheme
                : look.getBoolean("day") ? R.style.AppTheme : R.style.DarkTheme);
        JSONObject parts = look.getJSONObject("parts");
        home = parts.getJSONObject("home");
        game = parts.getJSONObject("game");
        background = parts.getJSONObject("background");
        spacing = (float) look.getDouble("spacing");
        grow = (float) parts.getJSONObject("focus").getDouble("grow");
        line = parts.getJSONObject("shape").getInt("line");
        day = look.getBoolean("day");
        still = "none".equals(parts.getString("motion"));
        quick = "quick".equals(parts.getString("motion"));
        Configuration config = new Configuration(base.getResources().getConfiguration());
        config.uiMode = (config.uiMode & ~Configuration.UI_MODE_NIGHT_MASK)
                | (day ? Configuration.UI_MODE_NIGHT_NO : Configuration.UI_MODE_NIGHT_YES);
        applyOverrideConfiguration(config);
        Loader.install(this, look, false);
        // Theme.setTo between two different AssetManagers can drop AppCompat attributes.
        // Reapply the base style on these resources, then add the player's accessibility overlays.
        AppTheme.applyOverlays(base, getTheme());
    }

    /** Plain wrapper for the dock. No launcher layout, motion, background or display face. */
    @RequiresApi(30)
    static Context controls(Context base, JSONObject look) throws Exception {
        ContextThemeWrapper controls = new ContextThemeWrapper(base, R.style.ControlCenterWindow);
        Configuration config = new Configuration();
        config.uiMode = Configuration.UI_MODE_NIGHT_YES
                | (base.getResources().getConfiguration().uiMode & Configuration.UI_MODE_TYPE_MASK);
        // Before Android 13 the game applies Nightjar's language after the dock has been prepared.
        if (android.os.Build.VERSION.SDK_INT < 33) {
            Context localized = com.limelight.utils.UiHelper.localeContext(base);
            if (localized != base) config.setLocales(localized.getResources().getConfiguration().getLocales());
        }
        // Inherit display changes. Only a deliberate dock scale fixes the density.
        if (base instanceof ContextThemeWrapper && !(base instanceof android.app.Activity)) {
            config.densityDpi = base.getResources().getConfiguration().densityDpi;
        }
        controls.applyOverrideConfiguration(config);
        Loader.install(controls, look, true);
        return controls;
    }

    public static PluginContext of(Context context) {
        while (context instanceof ContextWrapper) {
            if (context instanceof PluginContext) return (PluginContext) context;
            if (context instanceof android.app.Activity) break;
            context = ((ContextWrapper) context).getBaseContext();
        }
        return null;
    }

    /** Keep every loader class reference in an API 30 class, including the method signatures. */
    @RequiresApi(30)
    private static final class Loader {
        private final TreeMap<Integer, int[]> values = new TreeMap<>();

        static void install(Context context, JSONObject look, boolean controls) throws Exception {
            Loader loader = new Loader();
            if (!look.isNull("colors")) {
                JSONObject colors = look.getJSONObject("colors");
                loader.accents(colors);
                if (!controls) loader.palette(colors);
            }
            JSONObject parts = look.getJSONObject("parts");
            JSONObject shape = parts.getJSONObject("shape");
            loader.radius(shape.getInt("control"), R.dimen.nj_radius_capsule, R.dimen.nj_radius_control,
                    R.dimen.nj_radius_tile, R.dimen.nj_radius_tab_inset, R.dimen.control_center_pill_radius);
            loader.radius(shape.getInt("cover"), R.dimen.nj_radius_cover, R.dimen.nj_radius_cover_tv);
            loader.radius(shape.getInt("surface"), R.dimen.nj_radius_sheet, R.dimen.nj_radius_panel, R.dimen.nj_radius_group);
            JSONObject faces = parts.getJSONObject("faces");
            loader.face(faces.getString("text"), false);
            if (!controls) loader.face(faces.getString("titles"), true);
            byte[] data = PluginTable.of(context.getPackageName(), loader.values);
            ResourcesLoader resources = new ResourcesLoader();
            java.io.FileDescriptor memory = Os.memfd_create("nightjar", 0);
            try (FileOutputStream stream = new FileOutputStream(memory)) {
                stream.write(data);
                stream.getChannel().position(0);
                try (ParcelFileDescriptor fd = ParcelFileDescriptor.dup(stream.getFD())) {
                    resources.addProvider(ResourcesProvider.loadFromTable(fd, null));
                }
            } finally {
                Os.close(memory);
            }
            context.getResources().addLoaders(resources);
        }

        private void face(String name, boolean title) {
            int family, strong, bold;
            switch (name) {
                case "serif":
                    family = R.font.plugin_serif; strong = R.font.plugin_serif_600; bold = R.font.plugin_serif_700; break;
                case "rounded":
                    family = R.font.plugin_rounded; strong = R.font.plugin_rounded_600; bold = R.font.plugin_rounded_700; break;
                case "mono":
                    family = R.font.plugin_mono; strong = R.font.plugin_mono_600; bold = R.font.plugin_mono_700; break;
                case "pixel":
                    family = strong = bold = R.font.plugin_pixel_600; break;
                default: return;
            }
            if (title) {
                values.put(R.font.nj_face_title, new int[]{TypedValue.TYPE_REFERENCE, bold});
            } else {
                values.put(R.font.nj_face, new int[]{TypedValue.TYPE_REFERENCE, family});
                values.put(R.font.nj_face_strong, new int[]{TypedValue.TYPE_REFERENCE, strong});
                values.put(R.font.nj_face_bold, new int[]{TypedValue.TYPE_REFERENCE, bold});
            }
        }

        private void radius(int dp, int... ids) {
            for (int id : ids) values.put(id, new int[]{TypedValue.TYPE_DIMENSION, PluginTable.dp(dp)});
        }

        private void color(int rgb, int... ids) {
            for (int id : ids) values.put(id, new int[]{TypedValue.TYPE_INT_COLOR_ARGB8, 0xff000000 | rgb});
        }

        // The stream always retains Nightjar's night surfaces, text and warning colours.
        private void accents(JSONObject p) throws JSONException {
            color(p.getInt("accent"), R.color.nj_color_moon, R.color.nj_color_moon_hi, R.color.nj_color_moon_lo,
                    R.color.nj_play_fill_top, R.color.nj_play_fill_bottom);
            color(p.getInt("on_accent"), R.color.nj_color_on_moon);
            color(p.getInt("accent_ink"), R.color.nj_color_moon_ink, R.color.nj_day_color_moon_ink);
            color(p.getInt("accent_soft"), R.color.nj_color_ruby_soft, R.color.nj_day_color_ruby_soft);
            // The tile's icon and On label share this accent. Darken its fill only as far as the label needs.
            int accent = 0xff000000 | p.getInt("accent");
            int fill = 0xff000000 | p.getInt("accent_soft");
            for (int step = 0; step < 20 && androidx.core.graphics.ColorUtils.calculateContrast(accent, fill) < 4.5; step++) {
                fill = androidx.core.graphics.ColorUtils.blendARGB(fill, android.graphics.Color.BLACK, .12f);
            }
            color(accent, R.color.nj_surface_control_center_card_rim_on);
            color(fill, R.color.nj_surface_control_center_card_fill_on);
        }

        // All of these tokens have a single default configuration. Qualified roles (e.g. glass_canvas)
        // point at them, so they also work when Android prefers a day or TV resource over the table.
        private void palette(JSONObject p) throws JSONException {
            color(p.getInt("canvas"), R.color.nj_color_night, R.color.nj_color_canvas, R.color.nj_color_canvas_tv,
                    R.color.nj_day_color_canvas, R.color.nj_day_color_canvas_tv, R.color.nj_tint_fade,
                    R.color.nj_day_tint_fade, R.color.nj_color_surface_lowest, R.color.nj_focus_gap_color,
                    R.color.nj_day_focus_gap_color, R.color.nj_sky_top, R.color.nj_sky_mid, R.color.nj_sky_bottom,
                    R.color.nj_day_sky_top, R.color.nj_day_sky_mid, R.color.nj_day_sky_bottom);
            color(p.getInt("surface"), R.color.nj_color_surface, R.color.nj_color_surface_low,
                    R.color.nj_color_surface_high, R.color.nj_color_orbit, R.color.nj_day_color_surface,
                    R.color.nj_day_color_surface_low, R.color.nj_day_color_surface_high,
                    R.color.nj_tint_group_fill, R.color.nj_day_tint_group_fill, R.color.nj_tint_group_on_art_fill,
                    R.color.nj_day_tint_group_on_art_fill, R.color.nj_detail_card_fill, R.color.nj_day_detail_card_fill,
                    R.color.nj_solid_group_fill, R.color.nj_surface_control_center_fill,
                    R.color.nj_surface_control_center_baked_fill, R.color.nj_surface_control_center_solid_fill,
                    R.color.nj_surface_control_center_rail_fill);
            color(p.getInt("control"), R.color.nj_tint_control_fill, R.color.nj_day_tint_control_fill,
                    R.color.nj_solid_control_fill, R.color.nj_surface_control_center_card_fill,
                    R.color.nj_cover_placeholder, R.color.nj_day_cover_placeholder, R.color.nj_color_surface_highest,
                    R.color.nj_day_color_surface_highest, R.color.nj_tint_track_fill, R.color.nj_day_tint_track_fill);
            color(p.getInt("selected"), R.color.nj_tint_selected_fill, R.color.nj_day_tint_selected_fill,
                    R.color.nj_color_surface_bright, R.color.nj_day_color_surface_bright,
                    R.color.nj_tint_seg_on_fill, R.color.nj_day_tint_seg_on_fill);
            color(p.getInt("text"), R.color.nj_color_label, R.color.nj_day_color_label, R.color.nj_color_on_selected,
                    R.color.nj_day_color_on_selected, R.color.nj_surface_control_center_label);
            color(p.getInt("quiet"), R.color.nj_color_label_secondary, R.color.nj_day_color_label_secondary,
                    R.color.nj_surface_control_center_label_secondary);
            color(p.getInt("ring"), R.color.nj_focus_ring_color, R.color.nj_day_focus_ring_color,
                    R.color.nj_focus_ring_color_on_moon, R.color.nj_day_focus_ring_color_on_moon);
            color(p.getInt("line"), R.color.nj_tint_separator, R.color.nj_day_tint_separator,
                    R.color.nj_detail_card_rim, R.color.nj_day_detail_card_rim, R.color.nj_surface_control_center_card_rim);
            color(p.getInt("ok"), R.color.nj_color_ok, R.color.nj_day_color_ok);
            color(p.getInt("danger"), R.color.nj_color_danger_text, R.color.nj_day_color_danger_text,
                    R.color.nj_color_danger_border, R.color.nj_day_color_danger_border);
            color(p.getInt("danger_soft"), R.color.nj_color_danger_soft_fill, R.color.nj_day_color_danger_soft_fill);
        }
    }
}

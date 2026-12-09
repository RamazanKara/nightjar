package com.limelight.console;

import android.content.Context;
import android.graphics.Color;
import android.graphics.drawable.Drawable;
import android.graphics.drawable.GradientDrawable;

import androidx.annotation.ColorInt;
import androidx.annotation.DrawableRes;

import com.limelight.R;
import com.limelight.ui.AppTheme;

import java.util.HashMap;
import java.util.Locale;
import java.util.Map;

/**
 * The stores a host reads games from, by the key the host sends. Names are the stores' own product names and stay
 * untranslated; the host's name wins when it sends one. The glyphs are the stores' monochrome marks from Simple Icons
 * (CC0, see assets/NOTICE-SIMPLE-ICONS.txt), paired with vivid branded circular badge fills on game cover cards.
 */
final class Stores {
    private static final int DEFAULT_BADGE_COLOR = 0xFF2B3448;
    private static final Map<String, String> NAMES = new HashMap<>();
    private static final Map<String, Integer> GLYPHS = new HashMap<>();
    private static final Map<String, Integer> COLORS = new HashMap<>();

    static {
        add("steam", "Steam", R.drawable.ic_store_steam, 0xFF1B2838);
        add("epic", "Epic Games", R.drawable.ic_store_epic, 0xFF23262F);
        add("gog", "GOG", R.drawable.ic_store_gog, 0xFF6E2C91);
        add("ea", "EA app", R.drawable.ic_store_ea, 0xFFCC2222);
        add("ubisoft", "Ubisoft Connect", R.drawable.ic_store_ubisoft, 0xFF2452B8);
        add("battlenet", "Battle.net", R.drawable.ic_store_battlenet, 0xFF0074E0);
        add("microsoft", "Xbox", R.drawable.ic_store_xbox, 0xFF107C10);
        add("xbox", "Xbox", R.drawable.ic_store_xbox, 0xFF107C10);
        add("playstation", "PlayStation", R.drawable.ic_store_playstation, 0xFF00439C);
        add("psn", "PlayStation", R.drawable.ic_store_playstation, 0xFF00439C);
        add("playnite", "Playnite", R.drawable.ic_store_playnite, 0xFF2C3242);
    }

    private Stores() {
    }

    private static void add(String key, String name, int glyph, @ColorInt int badgeColor) {
        NAMES.put(key, name);
        GLYPHS.put(key, glyph);
        COLORS.put(key, badgeColor);
    }

    /** The store's name: the host's, else the known one, else the key itself; null without a store. */
    static String name(String key, String hostName) {
        if (hostName != null && !hostName.isEmpty()) return hostName;
        if (key == null) return null;
        String known = NAMES.get(key.toLowerCase(Locale.ROOT));
        return known != null ? known : key;
    }

    /** The store's glyph, or 0 for a store without one (its chip is its name). */
    @DrawableRes
    static int glyph(String key) {
        Integer glyph = key == null ? null : GLYPHS.get(key.toLowerCase(Locale.ROOT));
        return glyph == null ? 0 : glyph;
    }

    /** Uniform corner micro-badge glyph for a game card: store vector glyph or PC monitor glyph fallback. */
    @DrawableRes
    static int badgeGlyph(String key) {
        int found = glyph(key);
        return found != 0 ? found : R.drawable.ic_computer;
    }

    /** Branded circular badge fill color for {@code key}, falling back to crisp PC slate. */
    @ColorInt
    static int badgeColor(String key) {
        if (key == null) return DEFAULT_BADGE_COLOR;
        Integer color = COLORS.get(key.toLowerCase(Locale.ROOT));
        return color != null ? color : DEFAULT_BADGE_COLOR;
    }

    /** Builds a crisp circular store micro-badge background with specular rim (AAA black+white in High Contrast). */
    static Drawable badgeBackground(Context context, String key) {
        boolean hc = AppTheme.isHighContrast(context);
        float density = context.getResources().getDisplayMetrics().density;
        GradientDrawable circle = new GradientDrawable();
        circle.setShape(GradientDrawable.OVAL);
        circle.setColor(hc ? Color.BLACK : badgeColor(key));
        circle.setStroke(Math.max(1, Math.round(density * (hc ? 1.5f : 1f))), hc ? Color.WHITE : 0x66FFFFFF);
        return circle;
    }
}

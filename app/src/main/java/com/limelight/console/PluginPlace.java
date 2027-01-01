/** Where a look's parts stand in the room a page really has. The rules are the ones of protocol/policy/src/plugin/place.rs. */
package com.limelight.console;

import android.content.Context;
import android.util.LruCache;

import com.limelight.R;
import com.limelight.nvstream.jni.NightjarPolicyJni;
import com.limelight.ui.GlassForm;
import com.limelight.ui.PageMetrics;
import com.limelight.ui.PluginContext;

import org.json.JSONArray;
import org.json.JSONException;
import org.json.JSONObject;

final class PluginPlace {
    enum Order { ABOVE, UNDER, BESIDE, LINE, CENTER, FOOT }

    /** The one row of covers under a stage at the foot of its artwork, in pixels. */
    static final class Strip {
        /** A cover's width and height, how high all rows are with the air under them, and the line of the switch over them: 0 beside Play. */
        final int cover, high, height, line;
        final int lines;
        /** What is known of the game stands beside Play, else under its name. */
        final boolean facts;

        private Strip(JSONObject strip, PageMetrics m) throws JSONException {
            cover = (int) Math.floor(strip.getDouble("cover") * unit(m) + .02);
            high = (int) Math.floor(strip.getDouble("high") * unit(m) + .02);
            height = px(m, strip.getDouble("height"));
            line = px(m, strip.getDouble("line"));
            lines = strip.getInt("lines");
            facts = strip.getBoolean("facts");
        }
    }

    /** What the room holds: half open, the stage and the games have a half each. */
    enum Part { WHOLE, STAGE, GAMES }

    /** Everything is in pixels, a title in sp. */
    final Order order;
    final int pictureWidth, pictureHeight, grownWidth, grownHeight, least, most, fill, top, pad, gap, after, foot, play;
    final float title, smallTitle;
    /** Play takes what its line has left; else it hugs its word. */
    final boolean widePlay;
    /** The other buttons stand under a round Play. */
    final boolean below;
    /** Home's stage stands right over a phone's destinations. */
    final boolean dock;
    /** The page's one column grid, and a cover on a shelf. */
    final int columns, shelf;
    /** Lines for the words under a cover. */
    final int names;
    /** Only where the artwork is the page. */
    final Strip strip;

    /** A page asks again with every layout, with the same few sizes. */
    private static final LruCache<String, PluginPlace> KNOWN = new LruCache<>(24);

    private PluginPlace(JSONObject place, PageMetrics m) throws JSONException {
        order = Order.valueOf(place.getString("order").toUpperCase(java.util.Locale.ROOT));
        JSONArray picture = place.getJSONArray("picture"), grown = place.getJSONArray("grown"), titles = place.getJSONArray("title");
        pictureWidth = px(m, picture.getDouble(0));
        pictureHeight = px(m, picture.getDouble(1));
        grownWidth = px(m, grown.getDouble(0));
        grownHeight = px(m, grown.getDouble(1));
        least = px(m, place.getDouble("least"));
        most = px(m, place.getDouble("most"));
        fill = px(m, place.getDouble("fill"));
        top = px(m, place.getDouble("top"));
        pad = px(m, place.getDouble("pad"));
        gap = px(m, place.getDouble("gap"));
        after = px(m, place.getDouble("after"));
        foot = px(m, place.getDouble("foot"));
        play = px(m, place.getDouble("play"));
        title = (float) titles.getDouble(0);
        smallTitle = (float) titles.getDouble(1);
        widePlay = place.getBoolean("wide_play");
        below = place.getBoolean("below");
        dock = place.getBoolean("dock");
        JSONObject row = place.optJSONObject("strip");
        strip = row == null ? null : new Strip(row, m);
        JSONObject cells = place.getJSONObject("cells");
        columns = cells.getInt("columns");
        names = cells.getInt("names");
        // Rounded down: a pixel too many in each cover would push the last one over the page's edge.
        shelf = (int) Math.floor(cells.getDouble("shelf") * unit(m) + .02);
    }

    /** Pixels in one dp. Many at once: one alone, or a hundred, would lose what comes after the point. */
    private static float unit(PageMetrics m) {
        return m.px(10_000) / 10_000f;
    }

    private static int px(PageMetrics m, double dp) {
        return m.px((float) dp);
    }

    /**
     * The places for a page whose content is {@code width} by {@code height} pixels between its margins and bars. {@code cover} is the
     * player's size of a cover, {@code hints} what the button hints take of the page's foot.
     */
    static PluginPlace of(PluginContext look, boolean game, int width, int height, int hints, float cover, Part part) {
        PageMetrics m = PageMetrics.of(look);
        float unit = unit(m);
        JSONObject page = game ? look.game : look.home;
        String key = System.identityHashCode(page) + ":" + width + "x" + height + "-" + hints + "@" + unit + ":" + cover + game + part
                + look.getResources().getConfiguration().fontScale + m.form;
        PluginPlace known = KNOWN.get(key);
        if (known != null) return known;
        try {
            JSONObject room = new JSONObject().put("width", width / unit).put("height", height / unit).put("hints", hints / unit)
                    .put("text", look.getResources().getConfiguration().fontScale).put("cover", cover)
                    .put("gap", 2 * (look.artPage && !game ? look.getResources().getDimensionPixelSize(R.dimen.cover_inset)
                            : look.getResources().getDimension(R.dimen.cover_inset)) / unit)
                    .put("aside", game ? Math.max(GamePage.aside(look, m, width), m.px(GameAbout.BETWEEN_TILES)) / unit : 0)
                    .put("tv", m.form == GlassForm.TELEVISION).put("game", game).put("part", part.name().toLowerCase(java.util.Locale.ROOT));
            JSONObject answer = new JSONObject(NightjarPolicyJni.plugin(new JSONObject().put("op", "place").put("page", page)
                    .put("spacing", look.spacing).put("room", room).toString()));
            known = new PluginPlace(answer.getJSONObject("place"), m);
        } catch (JSONException impossible) {
            // The page came from the same rules a moment ago.
            throw new IllegalStateException(impossible);
        }
        KNOWN.put(key, known);
        return known;
    }

    /** How high a page is between the bar over it and what the frame has at its foot. */
    static int roomHeight(com.limelight.ui.ShellFrame frame, int barFoot) {
        return Math.max(1, windowHeight(frame.getContext()) - barFoot - frame.foot());
    }

    /** The window's own size in pixels, known before its first layout. */
    static int windowHeight(Context context) {
        return window(context).height();
    }

    static int windowWidth(Context context) {
        return window(context).width();
    }

    private static android.graphics.Rect window(Context context) {
        Context at = context;
        while (at instanceof android.content.ContextWrapper && !(at instanceof android.app.Activity)) at = ((android.content.ContextWrapper) at).getBaseContext();
        if (android.os.Build.VERSION.SDK_INT >= android.os.Build.VERSION_CODES.R && at instanceof android.app.Activity) {
            return ((android.app.Activity) at).getWindowManager().getCurrentWindowMetrics().getBounds();
        }
        android.view.View page = at instanceof android.app.Activity ? ((android.app.Activity) at).findViewById(R.id.glass_host) : null;
        if (page != null && page.getWidth() > 0 && page.getHeight() > 0) return new android.graphics.Rect(0, 0, page.getWidth(), page.getHeight());
        android.content.res.Configuration size = context.getResources().getConfiguration();
        float density = context.getResources().getDisplayMetrics().density;
        return new android.graphics.Rect(0, 0, Math.round(size.screenWidthDp * density), Math.round(size.screenHeightDp * density));
    }
}

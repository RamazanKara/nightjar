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
    enum Order { ABOVE, UNDER, BESIDE, LINE, CENTER, STRIP, FOOT }

    /** How much lower a heading is that is no button, in dp (matches policy's PLAIN_HEAD). */
    static final int PLAIN_HEAD_DP = 14;
    /** How far a sideways phone's words rise towards the bar, in dp (matches desktop-ui's SLIM_RISE). */
    static final int SLIM_RISE_DP = 14;
    /** A flat Home window below this height (dp) uses the slim stage on touch or the horizontal strip without touch. */
    private static final float STRIP_BELOW_DP = 390f;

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
    /** Name and Play in the middle of a phone held sideways: one line over the name, and no word under Play. */
    final boolean slim;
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
        slim = place.optBoolean("slim", false);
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
        return ofPage(look, game ? look.game : look.home, game, width, height, hints, cover, part, false);
    }

    /**
     * Grid cells for a look's grids (All games on Home, AllGamesActivity, Search). Where the look's rows use wide
     * cards, grids use poster covers with captions under them in their own columns.
     */
    static PluginPlace gridOf(PluginContext look, int width, int height, float cover, Part part) {
        return gridStageOf(look, width, height, 0, cover, Part.GAMES);
    }

    /** Stage + poster-grid metrics for Showcase on TV when "Your games" is empty and "All games" stands directly under the stage. */
    static PluginPlace gridStageOf(PluginContext look, int width, int height, int hints, float cover, Part part) {
        if (!"wide".equals(look.home.optString("covers"))) {
            return of(look, false, width, height, hints, cover, part);
        }
        try {
            JSONObject page = new JSONObject(look.home.toString());
            page.put("library", "grid");
            page.put("covers", "poster");
            page.put("names", "under");
            page.put("rows", new org.json.JSONArray().put("all"));
            return ofPage(look, page, false, width, height, hints, cover, part, true);
        } catch (JSONException impossible) {
            throw new IllegalStateException(impossible);
        }
    }

    /** Whether Home is a phone held sideways in Showcase: compact centered stage over a whole row, icon-only bar. */
    static boolean slims(PluginContext look, int width, int height, int hints, Part part) {
        if (look == null || !look.showcase || part != Part.WHOLE) return false;
        return of(look, false, width, height, hints, 1f, part).slim;
    }

    private static boolean isTouchHandheld(PluginContext look, PageMetrics m, Part part) {
        if (m.form != GlassForm.HANDHELD || part != Part.WHOLE) return false;
        int touch = look.getResources().getConfiguration().touchscreen;
        return touch != android.content.res.Configuration.TOUCHSCREEN_NOTOUCH;
    }

    private static PluginPlace ofPage(PluginContext look, JSONObject page, boolean game, int width, int height, int hints,
                                      float cover, Part part, boolean gridPoster) {
        PageMetrics m = PageMetrics.of(look);
        float unit = unit(m);
        boolean beside = look.showcase;
        boolean touch = !game && !gridPoster && isTouchHandheld(look, m, part);
        float widthDp = width / unit;
        float heightDp = height / unit;
        float fontScale = look.getResources().getConfiguration().fontScale;
        float hintsDp = hints / unit;
        boolean willSlim = beside && touch && !game && part == Part.WHOLE
                && m.form != GlassForm.TELEVISION
                && widthDp >= 560f + 260f * Math.max(0f, fontScale - 1f)
                && (heightDp - hintsDp) < STRIP_BELOW_DP;
        float overDp = willSlim && hints <= 0 ? SLIM_RISE_DP : 0f;
        float roomHeightDp = willSlim
                ? (hints > 0 ? Math.max(120f, heightDp - hintsDp) : Math.min(STRIP_BELOW_DP - 0.5f, heightDp + SLIM_RISE_DP))
                : heightDp;
        String key = (gridPoster ? "grid:" : "") + System.identityHashCode(game ? look.game : look.home) + ":" + width + "x" + height
                + "-" + hints + "@" + unit + ":" + cover + game + part + fontScale + m.form + touch;
        PluginPlace known = KNOWN.get(key);
        if (known != null) return known;
        try {
            JSONObject room = new JSONObject().put("width", widthDp).put("height", roomHeightDp).put("hints", hints / unit)
                    .put("text", fontScale).put("cover", cover).put("over", overDp)
                    .put("gap", 2 * (look.artPage && !game ? look.getResources().getDimensionPixelSize(R.dimen.cover_inset)
                            : look.getResources().getDimension(R.dimen.cover_inset)) / unit)
                    .put("aside", game ? Math.max(GamePage.aside(look, m, width), m.px(GameAbout.BETWEEN_TILES)) / unit : 0)
                    .put("beside", beside).put("touch", touch)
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

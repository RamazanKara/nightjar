package com.limelight.console;

import android.content.Context;
import android.text.TextUtils;
import android.view.Gravity;
import android.view.View;
import android.view.ViewGroup;
import android.widget.LinearLayout;
import android.widget.TextView;

import androidx.core.view.ViewCompat;

import com.google.android.material.color.MaterialColors;
import com.limelight.R;
import com.limelight.nativeapi.ConsoleSnapshot;
import com.limelight.preferences.RowPage;
import com.limelight.ui.GlassForm;
import com.limelight.ui.IgdbRatingRingView;
import com.limelight.ui.PageMetrics;
import com.limelight.ui.WrapRow;

import java.util.ArrayList;
import java.util.List;

/**
 * What a game is, on its page: its description, two ratings as rings and its facts as names over values. It is there only with
 * something to say. A long description is cut, and a press shows the rest.
 */
final class GameAbout {
    private static final int LINES = 8, TV_LINES = 3;
    /** Between a look's fact boxes, in dp: where a page has one column, its second half begins after this. */
    static final int BETWEEN_TILES = 12;

    private final Context context;
    private final PageMetrics metrics;
    private final View view;
    private final TextView synopsis, source;
    private final CharSequence igdb;
    private final LinearLayout store;
    private final View fetchSteam, fetchIgdb;
    private Runnable askSteam, askIgdb;
    private final View ratings, members, critics;
    private final LinearLayout facts;
    private final int lines;
    private boolean open;
    final PluginAbout plugin;

    GameAbout(View view) {
        this.view = view;
        context = view.getContext();
        metrics = PageMetrics.of(context);
        synopsis = view.findViewById(R.id.detail_synopsis);
        source = view.findViewById(R.id.detail_about_source);
        igdb = source.getText();
        store = view.findViewById(R.id.detail_steam);
        RowPage page = new RowPage(store);
        ViewGroup group = page.surface();
        fetchSteam = page.action(group, context.getString(R.string.game_info_steam_get),
                context.getString(R.string.game_info_steam_disclosure), page.open(group),
                () -> { if (askSteam != null) askSteam.run(); });
        fetchIgdb = page.action(group, context.getString(R.string.game_info_igdb_get),
                context.getString(R.string.game_info_igdb_disclosure), page.open(group),
                () -> { if (askIgdb != null) askIgdb.run(); });
        ratings = view.findViewById(R.id.detail_ratings);
        members = view.findViewById(R.id.detail_rating_members);
        critics = view.findViewById(R.id.detail_rating_critics);
        facts = view.findViewById(R.id.detail_facts);
        com.limelight.ui.PluginContext look = com.limelight.ui.PluginContext.of(context);
        plugin = look == null ? null : new PluginAbout(look, (LinearLayout) view);
        boolean fronts = ShowcaseGameFront.active(context, false);
        lines = metrics.form == GlassForm.TELEVISION && !fronts ? TV_LINES : LINES;
        synopsis.setOnClickListener(v -> {
            open = !open;
            fold();
        });
        // Whether the words are cut is known once they are laid out. Only then do they take a press and the focus.
        synopsis.addOnLayoutChangeListener((v, l, t, r, b, ol, ot, or, ob) -> v.post(this::offerTheRest));
        fold();
    }

    private void fold() {
        synopsis.setMaxLines(open ? Integer.MAX_VALUE : lines);
        ViewCompat.setStateDescription(synopsis, synopsis.isFocusable()
                ? context.getString(open ? R.string.ws_state_expanded : R.string.ws_state_collapsed) : null);
    }

    private void offerTheRest() {
        android.text.Layout layout = synopsis.getLayout();
        if (layout == null || layout.getLineCount() == 0) return;
        boolean more = open || layout.getEllipsisCount(layout.getLineCount() - 1) > 0;
        if (synopsis.isFocusable() == more && synopsis.isClickable() == more) return;
        synopsis.setFocusable(more);
        synopsis.setClickable(more);
        fold();
    }

    /**
     * Include what the host knows even when no online source has been selected. {@code filled}: the other source has a part in
     * {@code details}. {@code askSteam} and {@code askIgdb} are null where that source is not offered.
     */
    void show(GameInfoModel.Details details, ConsoleSnapshot.Source local, boolean steam, boolean filled, Runnable askSteam, Runnable askIgdb) {
        this.askSteam = askSteam;
        this.askIgdb = askIgdb;
        boolean asks = askSteam != null || askIgdb != null;
        store.setVisibility(asks ? View.VISIBLE : View.GONE);
        // After a press the row of the other source stands there instead, and takes the focus.
        boolean leaves = askSteam == null && fetchSteam.isFocused() || askIgdb == null && fetchIgdb.isFocused();
        if (askSteam != null) fetchSteam.setVisibility(View.VISIBLE);
        if (askIgdb != null) fetchIgdb.setVisibility(View.VISIBLE);
        if (leaves) (askSteam != null ? fetchSteam : fetchIgdb).requestFocus();
        if (askSteam == null) fetchSteam.setVisibility(View.GONE);
        if (askIgdb == null) fetchIgdb.setVisibility(View.GONE);
        source.setVisibility(details == null || details.isEmpty() ? View.GONE : View.VISIBLE);
        String valve = Stores.name("steam", null);
        source.setText(!filled ? steam ? valve : igdb : steam ? valve + " · " + igdb : igdb + " · " + valve);
        String summary = details == null ? null : details.summary;
        if (!TextUtils.equals(synopsis.getText(), summary)) open = false;
        fold();
        List<Fact> known = details == null ? new ArrayList<>() : factsOf(context, details);
        if (local != null) {
            if (ShowcaseGameFront.active(context, false)) {
                String storeName = Stores.name(local.storeSource, local.storeName);
                if (!TextUtils.isEmpty(storeName)) known.add(0, new Fact(context.getString(R.string.home_view_group_store), storeName));
            }
            add(known, context, R.string.home_view_group_collection, TextUtils.join(", ", local.collections));
            if (local.lastPlayed != null && local.lastPlayed > 0 && local.lastPlayed <= Long.MAX_VALUE / 1000L) {
                add(known, context, R.string.home_view_sort_last_played,
                        android.text.format.DateFormat.getMediumDateFormat(context).format(new java.util.Date(local.lastPlayed * 1000L)));
            }
        }
        boolean says = asks || !known.isEmpty() || details != null && !details.isEmpty();
        view.setVisibility(says ? View.VISIBLE : View.GONE);
        if (plugin != null && !says) plugin.show(false);
        if (!says) return;
        synopsis.setText(summary);
        synopsis.setVisibility(TextUtils.isEmpty(summary) ? View.GONE : View.VISIBLE);
        boolean rated = details != null && rate(members, details.rating, details.ratingCount, R.string.game_info_members, R.string.game_info_ratings_count);
        boolean reviewed = details != null && rate(critics, details.aggregatedRating, details.aggregatedRatingCount, R.string.game_info_critics, R.string.game_info_reviews_count);
        ratings.setVisibility(rated || reviewed ? View.VISIBLE : View.GONE);
        if (plugin != null) plugin.splitTime(known, this);
        fill(known);
        if (plugin != null) plugin.show(true);
    }

    void loading(boolean busy) {
        RowPage.enable(fetchSteam, !busy);
        RowPage.enable(fetchIgdb, !busy);
    }

    private boolean rate(View rating, Double score, Integer count, int who, int counted) {
        boolean known = score != null && score > 0;
        rating.setVisibility(known ? View.VISIBLE : View.GONE);
        if (!known) return false;
        int points = (int) Math.round(Math.min(100, score));
        ((IgdbRatingRingView) rating.findViewById(R.id.rating_ring)).setScore(points);
        ((TextView) rating.findViewById(R.id.rating_who)).setText(who);
        TextView many = rating.findViewById(R.id.rating_count);
        boolean told = count != null && count > 0;
        many.setVisibility(told ? View.VISIBLE : View.GONE);
        if (told) many.setText(context.getString(counted, IgdbRatingRingView.formatCount(count)));
        rating.setContentDescription(context.getString(who) + ": " + points + " / 100" + (told ? ", " + many.getText() : ""));
        return true;
    }

    /** A fact: its name and its value, which may take several lines. */
    static final class Fact {
        final String name, value;

        Fact(String name, String value) {
            this.name = name;
            this.value = value;
        }
    }

    /** Publisher, year, genres, themes and the time to beat, each only when it is known. */
    static List<Fact> factsOf(Context context, GameInfoModel.Details details) {
        List<Fact> out = new ArrayList<>(5);
        add(out, context, R.string.game_info_publisher, details.publisher);
        add(out, context, R.string.game_info_released, details.releaseYear != null && details.releaseYear > 0 ? String.valueOf(details.releaseYear) : null);
        add(out, context, R.string.game_info_genres, TextUtils.join(", ", details.genres));
        add(out, context, R.string.game_info_themes, TextUtils.join(", ", details.themes));
        List<String> times = new ArrayList<>(3);
        if (details.timeToBeat != null) {
            time(times, context, R.string.game_info_story, details.timeToBeat.hastily);
            time(times, context, R.string.game_info_extras, details.timeToBeat.normally);
            time(times, context, R.string.game_info_everything, details.timeToBeat.completely);
        }
        add(out, context, R.string.game_info_time_to_beat, TextUtils.join("\n", times));
        return out;
    }

    private static void add(List<Fact> out, Context context, int name, String value) {
        if (!TextUtils.isEmpty(value)) out.add(new Fact(context.getString(name), value));
    }

    private static void time(List<String> out, Context context, int name, String hours) {
        if (hours != null) out.add(context.getString(name) + " " + context.getString(R.string.game_info_hours, hours));
    }

    /** Two columns. A TV's low screen has the short ones beside each other, as wide as they need. */
    private void fill(List<Fact> known) {
        facts.removeAllViews();
        facts.setVisibility(known.isEmpty() ? View.GONE : View.VISIBLE);
        if (plugin != null) {
            plugin.fill(facts, known, this);
            return;
        }
        // What may be asked for online stands clear of the facts above it.
        ((ViewGroup.MarginLayoutParams) store.getLayoutParams()).topMargin = known.isEmpty() ? 0 : metrics.px(16);
        int across = metrics.px(24), down = metrics.px(12);
        if (metrics.form == GlassForm.TELEVISION) {
            WrapRow line = new WrapRow(context);
            for (Fact fact : known) {
                ViewGroup.MarginLayoutParams params = new ViewGroup.MarginLayoutParams(ViewGroup.LayoutParams.WRAP_CONTENT, ViewGroup.LayoutParams.WRAP_CONTENT);
                params.setMarginStart(across);
                line.addView(cell(fact), params);
            }
            facts.addView(line);
            return;
        }
        LinearLayout row = null;
        for (int i = 0; i < known.size(); i++) {
            boolean first = i % 2 == 0;
            if (first) {
                row = new LinearLayout(context);
                row.setBaselineAligned(false);
                row.setWeightSum(2f);
                LinearLayout.LayoutParams at = new LinearLayout.LayoutParams(ViewGroup.LayoutParams.MATCH_PARENT, ViewGroup.LayoutParams.WRAP_CONTENT);
                at.topMargin = i == 0 ? 0 : down;
                facts.addView(row, at);
            }
            LinearLayout.LayoutParams half = new LinearLayout.LayoutParams(0, ViewGroup.LayoutParams.WRAP_CONTENT, 1f);
            View cell = cell(known.get(i));
            // The gap is inside the first half, so an odd last fact is as wide as those above it.
            if (first) cell.setPaddingRelative(0, 0, across, 0);
            row.addView(cell, half);
        }
    }

    View cell(Fact fact) {
        LinearLayout cell = new LinearLayout(context);
        cell.setOrientation(LinearLayout.VERTICAL);
        cell.setGravity(Gravity.START);
        cell.addView(words(fact.name, R.style.TextAppearance_Nightjar_Supporting, com.google.android.material.R.attr.colorOnSurfaceVariant));
        cell.addView(words(fact.value, R.style.TextAppearance_Nightjar_RowName, com.google.android.material.R.attr.colorOnSurface));
        // One stop for a screen reader: "Released: 2024".
        cell.setImportantForAccessibility(View.IMPORTANT_FOR_ACCESSIBILITY_YES);
        cell.setContentDescription(fact.name + ": " + fact.value.replace("\n", ", "));
        return cell;
    }

    private TextView words(String text, int style, int ink) {
        TextView view = new TextView(context);
        view.setTextAppearance(style);
        view.setTextColor(MaterialColors.getColor(context, ink, 0));
        view.setText(text);
        view.setImportantForAccessibility(View.IMPORTANT_FOR_ACCESSIBILITY_NO);
        return view;
    }
}

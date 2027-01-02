package com.limelight.console;

import android.graphics.Rect;
import android.os.Bundle;
import android.view.LayoutInflater;
import android.view.View;
import android.view.ViewGroup;
import android.view.ViewTreeObserver;
import android.widget.LinearLayout;

import androidx.activity.ComponentActivity;
import androidx.core.view.ViewCompat;
import androidx.core.view.WindowInsetsCompat;
import androidx.recyclerview.widget.GridLayoutManager;
import androidx.recyclerview.widget.RecyclerView;

import com.google.android.material.button.MaterialButton;
import com.limelight.R;
import com.limelight.ui.Motion;
import com.limelight.ui.PageMetrics;
import com.limelight.ui.SearchField;

import java.text.Normalizer;
import java.util.ArrayList;
import java.util.Collections;
import java.util.LinkedHashMap;
import java.util.List;
import java.util.Locale;
import java.util.Map;
import java.util.function.Supplier;
import java.util.regex.Pattern;

/**
 * Search on Home's own page ({@link SearchField}): under the field a chip for each store and the covers found. Nothing leaves the
 * screen, so the place on Home stays.
 */
final class HomeSearch {
    private static final int FADE_MS = 150;
    private static final int QUICK_FILTERS = 6, BETWEEN_ROWS_DP = 16;
    private static final String SHELF = "search";
    private static final String STATE_QUERY = "home_search_query";
    private static final String STATE_FILTER = "home_search_filter";
    private static final Pattern COMBINING_MARKS = Pattern.compile("\\p{M}+");
    private static final int FOLDED_CACHE_MAX = 4096;
    private static final Map<String, String> FOLDED_CACHE = new LinkedHashMap<String, String>(256, 0.75f, true) {
        @Override
        protected boolean removeEldestEntry(Map.Entry<String, String> eldest) {
            return size() > FOLDED_CACHE_MAX;
        }
    };

    private static final class MatchEntry {
        final HomeModel.GameCard card;
        final String foldedTitle;
        final int rank;

        MatchEntry(HomeModel.GameCard card, String foldedTitle, int rank) {
            this.card = card;
            this.foldedTitle = foldedTitle;
            this.rank = rank;
        }
    }

    private final ComponentActivity activity;
    private final PageMetrics metrics;
    private final ShelfAdapter.Env env;
    private final ShelfAdapter adapter;
    private final Supplier<HomeModel> model;
    private final SearchField field;
    private final View sky;
    private final View filtersScroll;
    private final LinearLayout quickFilters;
    private final RecyclerView results;
    private final View none;
    private final View list;
    private final Runnable onOpen;
    private final Runnable onClose;
    private final GridLayoutManager grid;
    private final ViewTreeObserver.OnGlobalLayoutListener keyboard = this::fitKeyboard;
    private String activeQuickFilter = HomeModel.FILTER_ALL;
    private String query = "";
    private int left, right, bottom, top;

    HomeSearch(ComponentActivity activity, ShelfAdapter.Env env, Supplier<HomeModel> model, Runnable onOpen, Runnable onClose) {
        this.activity = activity;
        this.env = env;
        this.model = model;
        this.onOpen = onOpen;
        this.onClose = onClose;
        metrics = PageMetrics.of(activity);
        sky = activity.findViewById(R.id.home_search_sky);
        filtersScroll = activity.findViewById(R.id.home_search_filters_scroll);
        quickFilters = activity.findViewById(R.id.home_search_quick_filters);
        results = activity.findViewById(R.id.home_search_results);
        none = activity.findViewById(R.id.home_search_none);
        list = activity.findViewById(R.id.console_list);
        adapter = new ShelfAdapter(env);
        grid = new GridLayoutManager(activity, 2);
        results.setLayoutManager(grid);
        results.setItemAnimator(null);
        int between = metrics.px(BETWEEN_ROWS_DP);
        results.addItemDecoration(new RecyclerView.ItemDecoration() {
            @Override public void getItemOffsets(Rect out, View view, RecyclerView parent, RecyclerView.State state) {
                out.bottom = between;
            }
        });
        results.setAdapter(adapter);
        // Home's content doesn't clip its children, for the focus rings: the results do, at their own top.
        results.addOnLayoutChangeListener((v, l, t, r, b, ol, ot, or, ob) -> {
            results.setClipBounds(new Rect(0, 0, r - l, b - t));
            if (r - l != or - ol) results.post(this::fitColumns);
        });
        field = new SearchField(activity, new SearchField.Page() {
            @Override public void onSearch(boolean open) {
                if (open) begin();
                else end();
            }
            @Override public void onQuery(String text) {
                query = text;
                showMatches();
            }
            @Override public boolean toResults() {
                RecyclerView.ViewHolder first = results.findViewHolderForAdapterPosition(0);
                return first != null && first.itemView.requestFocus();
            }
        });
        field.setOnMoved(this::place);
    }

    boolean isOpen() {
        return field.isOpen();
    }

    boolean focusField() {
        return field.focus();
    }

    /** {@code from} gets focus back at the end. */
    void open(View from) {
        field.open(from, "");
    }

    void close() {
        field.close();
    }

    private void begin() {
        activeQuickFilter = HomeModel.FILTER_ALL;
        results.scrollToPosition(0);
        list.setVisibility(View.INVISIBLE);
        rebuildQuickFilters();
        for (View part : new View[] {sky, results}) {
            part.setVisibility(View.VISIBLE);
            comeIn(part);
        }
        place();
        results.getViewTreeObserver().addOnGlobalLayoutListener(keyboard);
        onOpen.run();
    }

    /** Back at Home where it was. */
    private void end() {
        results.getViewTreeObserver().removeOnGlobalLayoutListener(keyboard);
        for (View part : new View[] {sky, filtersScroll, results, none}) part.setVisibility(View.GONE);
        list.setVisibility(View.VISIBLE);
        onClose.run();
    }

    /** An open search goes along to the screen Android puts in this one's place: a phone that is turned makes Home again. */
    void save(Bundle out) {
        if (!isOpen()) return;
        out.putString(STATE_QUERY, field.query());
        out.putString(STATE_FILTER, activeQuickFilter);
    }

    static boolean saved(Bundle state) {
        return state != null && state.containsKey(STATE_QUERY);
    }

    void restore(Bundle state, View from) {
        open(from);
        activeQuickFilter = state.getString(STATE_FILTER, HomeModel.FILTER_ALL);
        rebuildQuickFilters();
        field.setQuery(state.getString(STATE_QUERY, ""));
    }

    /** The library changed while the search is open: the same search over the new games. */
    void onModel() {
        if (!isOpen()) return;
        rebuildQuickFilters();
        place();
        showMatches();
    }

    /** The window's side insets, where the frame leaves off at the top, and what it covers at the bottom. */
    void place(int left, int top, int right, int bottom) {
        this.left = left + metrics.marginPx();
        this.right = right + metrics.marginPx();
        this.bottom = bottom;
        this.top = top;
        field.place(left, top, right);
        place();
    }

    /** Held like a book, the page behind keeps the half its stage is in: a search covers only the other one. */
    void cover(int left, int right) {
        ViewGroup.MarginLayoutParams at = (ViewGroup.MarginLayoutParams) sky.getLayoutParams();
        if (at.leftMargin == left && at.rightMargin == right) return;
        at.setMargins(left, 0, right, 0);
        sky.setLayoutParams(at);
    }

    /** The chips stand under the field and the covers under them. */
    private void place() {
        int from = field.foot() + metrics.px(8);
        if (filtersScroll.getVisibility() == View.VISIBLE) {
            ViewGroup.MarginLayoutParams chips = (ViewGroup.MarginLayoutParams) filtersScroll.getLayoutParams();
            if (chips.topMargin != from) {
                chips.topMargin = from;
                filtersScroll.setLayoutParams(chips);
            }
            filtersScroll.setPadding(left, 0, right, 0);
            from += activity.getResources().getDimensionPixelSize(R.dimen.touch_target) + metrics.px(8);
        }
        ViewGroup.MarginLayoutParams params = (ViewGroup.MarginLayoutParams) results.getLayoutParams();
        if (params.topMargin != from) {
            params.topMargin = from;
            results.setLayoutParams(params);
        }
        int inset = activity.getResources().getDimensionPixelSize(R.dimen.cover_inset);
        results.setPadding(left - inset, metrics.px(8), right - inset, results.getPaddingBottom());
        fitKeyboard();
        fitColumns();
    }

    private void rebuildQuickFilters() {
        HomeModel m = model.get();
        View focused = quickFilters.getFocusedChild();
        if (m == null || m.filters.size() <= 1) {
            // An empty model may still be waiting for the saved search's first library.
            if (m != null && !m.filters.isEmpty()) activeQuickFilter = HomeModel.FILTER_ALL;
            if (focused != null) field.focus();
            filtersScroll.setVisibility(View.GONE);
            return;
        }
        Object focusedKey = focused == null ? null : focused.getTag();
        View restore = null;
        quickFilters.removeAllViews();
        LayoutInflater inflater = LayoutInflater.from(quickFilters.getContext());
        int limit = Math.min(m.filters.size(), QUICK_FILTERS);
        boolean chosen = false;
        for (int i = 0; i < limit; i++) {
            HomeModel.Filter f = m.filters.get(i);
            MaterialButton chip = (MaterialButton) inflater.inflate(R.layout.view_filter_chip, quickFilters, false);
            chip.setTag(f.key);
            if (f.key.equals(focusedKey)) restore = chip;
            chip.setText(AllGamesActivity.labelOf(activity, f));
            chip.setSelected(f.key.equals(activeQuickFilter));
            chosen |= chip.isSelected();
            String store = f.key.startsWith(HomeModel.STORE_FILTER) ? f.key.substring(HomeModel.STORE_FILTER.length()) : null;
            int glyph = Stores.glyph(store);
            if (glyph != 0) chip.setIconResource(glyph);
            chip.setOnClickListener(v -> {
                activeQuickFilter = f.key;
                for (int c = 0; c < quickFilters.getChildCount(); c++) {
                    quickFilters.getChildAt(c).setSelected(quickFilters.getChildAt(c) == v);
                }
                showMatches();
            });
            quickFilters.addView(chip);
        }
        if (!chosen) {
            activeQuickFilter = m.filters.get(0).key;
            quickFilters.getChildAt(0).setSelected(true);
        }
        filtersScroll.setVisibility(View.VISIBLE);
        if (focused != null) (restore != null ? restore : quickFilters.getChildAt(0)).requestFocus();
    }

    private void showMatches() {
        List<ShelfAdapter.Item> items = new ArrayList<>();
        for (HomeModel.GameCard card : matches(model.get().cardsUnder(activeQuickFilter), query)) {
            items.add(new ShelfAdapter.Item(card.key, card, null));
        }
        adapter.setItems(SHELF, items);
        // Before the first answer from the PCs there is nothing to say about a search.
        none.setVisibility(items.isEmpty() && !model.get().allGames.isEmpty() ? View.VISIBLE : View.GONE);
    }

    /** As many covers across as Home's grid has in this window. */
    private void fitColumns() {
        int width = results.getWidth() > 0 ? results.getWidth() : activity.getResources().getDisplayMetrics().widthPixels;
        width -= results.getPaddingLeft() + results.getPaddingRight();
        int room = PluginPlace.roomHeight(activity.findViewById(R.id.glass_host), top);
        int columns = PluginLibrary.columns(results.getContext(), width, room, 1f, PluginPlace.Part.WHOLE);
        int slot = width / columns;
        if (grid.getSpanCount() == columns && env.cardWidthPx == slot) return;
        grid.setSpanCount(columns);
        ShelfAdapter.keepRows(results, ShelfAdapter.COVER_GAME, columns);
        env.cardWidthPx = slot;
        env.nameLines = PluginLibrary.nameLines(results.getContext(), width, room, 1f, PluginPlace.Part.WHOLE);
        env.coverHeightPx = ShelfAdapter.coverHeight(results.getContext(), false, slot, env.gridCovers);
        adapter.notifyDataSetChanged();
    }

    /** The last covers stay reachable above the keyboard. */
    private void fitKeyboard() {
        WindowInsetsCompat insets = ViewCompat.getRootWindowInsets(results);
        int ime = insets == null ? 0 : insets.getInsets(WindowInsetsCompat.Type.ime()).bottom;
        // The last row brings its own gap.
        int free = Math.max(bottom, ime);
        if (results.getPaddingBottom() != free) {
            results.setPadding(results.getPaddingLeft(), results.getPaddingTop(), results.getPaddingRight(), free);
        }
        // "No games" stands in the middle of what is left between the field and the keyboard.
        none.setTranslationY((results.getTop() - ime) / 2f);
    }

    private void comeIn(View view) {
        view.animate().cancel();
        if (!Motion.canAnimate(activity)) {
            view.setAlpha(1f);
            return;
        }
        view.setAlpha(0f);
        view.animate().alpha(1f).setDuration(FADE_MS).start();
    }

    /**
     * The games whose title has every word of the search, ignoring case and accents: titles that start with it first, then
     * those with a word that starts with it, each alphabetically. An empty search has them all.
     */
    static List<HomeModel.GameCard> matches(List<HomeModel.GameCard> games, String query) {
        String wanted = folded(query == null ? "" : query.trim());
        String[] words = wanted.isEmpty() ? new String[0] : wanted.split("\\s+");
        String wordPrefix = wanted.isEmpty() ? null : " " + wanted;
        List<MatchEntry> entries = new ArrayList<>(games.size());
        for (HomeModel.GameCard card : games) {
            String title = folded(card.title);
            boolean all = true;
            for (String word : words) {
                if (!title.contains(word)) {
                    all = false;
                    break;
                }
            }
            if (all) {
                int rank = wanted.isEmpty() || title.startsWith(wanted) ? 0
                        : title.contains(wordPrefix) ? 1 : 2;
                entries.add(new MatchEntry(card, title, rank));
            }
        }
        Collections.sort(entries, (a, b) -> {
            int rank = Integer.compare(a.rank, b.rank);
            return rank != 0 ? rank : a.foldedTitle.compareTo(b.foldedTitle);
        });
        List<HomeModel.GameCard> found = new ArrayList<>(entries.size());
        for (MatchEntry entry : entries) {
            found.add(entry.card);
        }
        return found;
    }

    /** Lower case without accents, so "pokemon" finds "Pokémon". */
    static String folded(String text) {
        if (text == null || text.isEmpty()) return "";
        synchronized (FOLDED_CACHE) {
            String cached = FOLDED_CACHE.get(text);
            if (cached != null) return cached;
        }
        boolean ascii = true;
        for (int i = 0; i < text.length(); i++) {
            if (text.charAt(i) >= 0x80) {
                ascii = false;
                break;
            }
        }
        String result = ascii
                ? text.toLowerCase(Locale.ROOT)
                : COMBINING_MARKS.matcher(Normalizer.normalize(text, Normalizer.Form.NFD))
                        .replaceAll("")
                        .toLowerCase(Locale.ROOT);
        synchronized (FOLDED_CACHE) {
            FOLDED_CACHE.put(text, result);
        }
        return result;
    }
}

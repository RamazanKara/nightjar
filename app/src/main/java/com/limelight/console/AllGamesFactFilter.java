package com.limelight.console;

import android.app.Activity;
import android.os.Bundle;
import android.os.Handler;
import android.os.Looper;

import com.limelight.R;

import org.json.JSONObject;

import java.lang.ref.WeakReference;
import java.util.ArrayList;
import java.util.HashMap;
import java.util.HashSet;
import java.util.List;
import java.util.Map;
import java.util.Set;
import java.util.function.Consumer;
import java.util.function.Supplier;

/**
 * What is known of the games' genres and lengths, for {@link AllGamesActivity}'s two filters: read, fetched ahead and applied.
 * The filters are there only while at least one game has cached facts and GameInfo facts are enabled.
 */
final class AllGamesFactFilter {
    private final Activity activity;
    private final Supplier<HomeModel> model;
    private final Supplier<String> filter;
    private final Consumer<Boolean> bindGrid;

    private final Map<String, JSONObject> facts = new HashMap<>();
    private final Handler mainHandler = new Handler(Looper.getMainLooper());
    private GameInfoModel.Library factsLibrary;
    private String genreChoice;
    private String lengthChoice;
    private String factsLoadedFor;
    private boolean factsReloadPending;
    private boolean destroyed;
    private Runnable onFactsBound;

    AllGamesFactFilter(Activity activity, Supplier<HomeModel> model, Supplier<String> filter, Consumer<Boolean> bindGrid) {
        this.activity = activity;
        this.model = model;
        this.filter = filter;
        this.bindGrid = bindGrid;
    }

    void save(Bundle out) {
        out.putString("genreChoice", genreChoice);
        out.putString("lengthChoice", lengthChoice);
    }

    void restore(Bundle state) {
        genreChoice = state.getString("genreChoice");
        lengthChoice = state.getString("lengthChoice");
    }

    /** Called whenever the facts there are to choose from, or the choices, changed. */
    void setOnFactsBound(Runnable listener) {
        this.onFactsBound = listener;
    }

    /** Directly injects cached facts (for tests verifying Phone/Handheld IGDB Genre/Length dropdowns). */
    void putFactsForTest(Map<String, JSONObject> injected) {
        facts.clear();
        if (injected != null) facts.putAll(injected);
        bindGrid.accept(false);
    }

    /** True when IGDB genre facets are available for the active filter. */
    boolean hasGenres() {
        return factsLibrary != null && !factsLibrary.genres.isEmpty();
    }

    /** True when IGDB length facets are available for the active filter. */
    boolean hasLengths() {
        return factsLibrary != null && !factsLibrary.lengths.isEmpty();
    }

    /** Label shown on the Genre dropdown trigger. */
    CharSequence genreTriggerLabel() {
        return genreChoice == null ? activity.getString(R.string.game_info_genre) : genreChoice;
    }

    /** Label shown on the Length dropdown trigger. */
    CharSequence lengthTriggerLabel() {
        return lengthChoice == null ? activity.getString(R.string.game_info_length)
                : activity.getString(GameInfoFilter.lengthLabel(lengthChoice));
    }

    /** Builds {@link com.limelight.ui.GlassFilterPopover.Option} rows for the Genre dropdown. */
    List<com.limelight.ui.GlassFilterPopover.Option> genreOptions() {
        List<com.limelight.ui.GlassFilterPopover.Option> out = new ArrayList<>();
        out.add(new com.limelight.ui.GlassFilterPopover.Option("",
                activity.getString(R.string.game_info_any_genre), "", 0, genreChoice == null));
        if (factsLibrary != null) {
            for (GameInfoModel.Count c : factsLibrary.genres) {
                out.add(new com.limelight.ui.GlassFilterPopover.Option(c.value, c.value,
                        String.valueOf(c.count), 0, c.value.equals(genreChoice)));
            }
        }
        return out;
    }

    /** Builds {@link com.limelight.ui.GlassFilterPopover.Option} rows for the Length dropdown. */
    List<com.limelight.ui.GlassFilterPopover.Option> lengthOptions() {
        List<com.limelight.ui.GlassFilterPopover.Option> out = new ArrayList<>();
        out.add(new com.limelight.ui.GlassFilterPopover.Option("",
                activity.getString(R.string.game_info_any_length), "", 0, lengthChoice == null));
        if (factsLibrary != null) {
            for (GameInfoModel.Count c : factsLibrary.lengths) {
                out.add(new com.limelight.ui.GlassFilterPopover.Option(c.value,
                        activity.getString(GameInfoFilter.lengthLabel(c.value)),
                        String.valueOf(c.count), 0, c.value.equals(lengthChoice)));
            }
        }
        return out;
    }

    /** Applies a Genre choice from the dropdown popover (empty/null clears it). */
    void selectGenre(String choice) {
        genreChoice = choice == null || choice.isEmpty() ? null : choice;
        bindGrid.accept(true);
    }

    /** Applies a Length choice from the dropdown popover (empty/null clears it). */
    void selectLength(String choice) {
        lengthChoice = choice == null || choice.isEmpty() ? null : choice;
        bindGrid.accept(true);
    }

    /** Stops pending callbacks and lets queued background prefetch tasks drop their reference to this filter. */
    void destroy() {
        destroyed = true;
        factsReloadPending = false;
        mainHandler.removeCallbacksAndMessages(null);
    }

    /** Reads the facts kept for the library's games, then asks for the missing ones in the background. */
    void loadFacts() {
        if (destroyed || !GameInfo.factsWanted(activity)) return;
        List<HomeModel.GameCard> cards = AllGamesActivity.cardsOf(model.get(), HomeModel.FILTER_ALL);
        // The keys are part of it: corrected keys ask again for the games a refused key found nothing for.
        StringBuilder signature = new StringBuilder(GameInfo.keys(activity).json(true, true).toString()).append('|');
        for (HomeModel.GameCard card : cards) signature.append(card.key).append(';');
        if (signature.toString().equals(factsLoadedFor)) return;
        factsLoadedFor = signature.toString();
        List<String> keys = new ArrayList<>();
        List<GameInfo.Game> games = new ArrayList<>();
        for (HomeModel.GameCard card : cards) {
            keys.add(card.key);
            games.add(new GameInfo.Game(card.title, card.source == null ? null : card.source.gameId,
                    card.source == null ? null : card.source.storeSource, card.source == null ? null : card.source.storeId));
        }
        GameInfo info = GameInfo.get(activity);
        WeakReference<AllGamesFactFilter> selfRef = new WeakReference<>(this);
        Thread thread = new Thread(() -> {
            Map<String, JSONObject> found = new HashMap<>();
            List<GameInfo.Game> missing = new ArrayList<>();
            for (int i = 0; i < games.size(); i++) {
                AllGamesFactFilter current = selfRef.get();
                if (current == null || current.destroyed) return;
                JSONObject kept = info.cachedFacts(games.get(i));
                if (kept != null) found.put(keys.get(i), kept);
                else missing.add(games.get(i));
            }
            AllGamesFactFilter current = selfRef.get();
            if (current == null || current.destroyed) return;
            current.mainHandler.post(() -> {
                AllGamesFactFilter target = selfRef.get();
                if (target == null || target.destroyed || target.activity.isFinishing()
                        || target.activity.isDestroyed() || found.isEmpty()) return;
                target.facts.putAll(found);
                target.bindGrid.accept(false);
            });
            info.prefetchFacts(missing, () -> {
                AllGamesFactFilter target = selfRef.get();
                if (target != null) target.factsArrived();
            });
        }, "game-info-library");
        thread.setDaemon(true);
        thread.start();
    }

    /** A lookup found facts: read them again once things settle, not after each game. */
    private void factsArrived() {
        mainHandler.post(() -> {
            if (destroyed || factsReloadPending || activity.isFinishing() || activity.isDestroyed()) return;
            factsReloadPending = true;
            mainHandler.postDelayed(() -> {
                factsReloadPending = false;
                if (destroyed || activity.isFinishing() || activity.isDestroyed()) return;
                factsLoadedFor = null;
                loadFacts();
            }, 2000);
        });
    }

    /** The cards the Genre and Length choices leave; every card when no game has facts. */
    List<HomeModel.GameCard> withFacts(List<HomeModel.GameCard> cards) {
        factsLibrary = null;
        if (facts.isEmpty() || !GameInfo.factsWanted(activity)) {
            factsBound();
            return cards;
        }
        List<HomeModel.GameCard> sourceCards = AllGamesActivity.cardsOf(model.get(), filter.get());
        GameInfoFilter.Result<HomeModel.GameCard> result = GameInfoFilter.apply(sourceCards,
                card -> facts.get(card.key), genreChoice, lengthChoice);
        if (result == null) {
            factsBound();
            return cards;
        }
        // A choice the library no longer has (the last game of a genre went) falls back to Any.
        boolean stale = false;
        if (genreChoice != null && !hasValue(result.library.genres, genreChoice)) {
            genreChoice = null;
            stale = true;
        }
        if (lengthChoice != null && !hasValue(result.library.lengths, lengthChoice)) {
            lengthChoice = null;
            stale = true;
        }
        if (stale) {
            result = GameInfoFilter.apply(sourceCards, card -> facts.get(card.key), genreChoice, lengthChoice);
            if (result == null) {
                factsBound();
                return cards;
            }
        }
        factsLibrary = result.library;
        factsBound();
        if (genreChoice == null && lengthChoice == null) return cards;
        Set<String> keep = new HashSet<>();
        for (HomeModel.GameCard card : result.shown) keep.add(card.key);
        List<HomeModel.GameCard> out = new ArrayList<>();
        for (HomeModel.GameCard card : cards) {
            if (keep.contains(card.key)) out.add(card);
        }
        return out;
    }

    private static boolean hasValue(List<GameInfoModel.Count> counts, String value) {
        for (GameInfoModel.Count count : counts) {
            if (count.value.equals(value)) return true;
        }
        return false;
    }

    private void factsBound() {
        if (onFactsBound != null) onFactsBound.run();
    }
}

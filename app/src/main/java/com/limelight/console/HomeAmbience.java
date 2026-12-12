package com.limelight.console;

import android.content.Context;
import android.os.Handler;
import android.os.Looper;
import android.view.Choreographer;
import android.view.View;
import android.view.animation.AnimationUtils;
import android.widget.TextView;

import com.limelight.R;
import com.limelight.nvstream.http.ComputerDetails;
import com.limelight.ui.BackdropView;
import com.limelight.ui.InputSource;
import com.limelight.ui.Motion;

import org.json.JSONArray;
import org.json.JSONObject;

import java.util.ArrayList;
import java.util.Collections;
import java.util.HashMap;
import java.util.List;
import java.util.Locale;
import java.util.Map;
import java.util.concurrent.ExecutorService;
import java.util.concurrent.Executors;
import java.util.function.BooleanSupplier;
import java.util.function.Function;
import java.util.function.Supplier;

/**
 * What TV Home shows about the card that has focus: its cover as the screen's backdrop and its name, state and keys in the
 * hero above the shelves. Focus moves in {@code onFocusChange}; this follows a moment later, and writes the hero's text once
 * per frame at most, so a held key costs neither a text layout nor an animation per card.
 */
final class HomeAmbience implements ShelfAdapter.FocusListener, Choreographer.FrameCallback {
    private static final int MAX_HEADER_GENRES = 2;

    private final Context context;
    private final BackdropView backdrop;
    private final View hero;
    private final TextView meta;
    private final TextView title;
    private final TextView hints;
    private final Function<String, ComputerDetails> hosts;
    private final Supplier<CoverLoaders> covers;
    private final BooleanSupplier fast;
    private final Handler main = new Handler(Looper.getMainLooper());
    private final Map<String, List<String>> cachedGenres = new HashMap<>();
    private ExecutorService factsReader;

    private ShelfAdapter.Item pending;
    private String shown;
    private boolean queued;
    private boolean destroyed;
    private InputSource input = InputSource.NONE;
    private int vendor;
    private HomeHeroStage stage;

    /** Either part may be missing (a layout without the backdrop or the hero, as on a phone). */
    HomeAmbience(Context context, BackdropView backdrop, View hero, Function<String, ComputerDetails> hosts,
                 Supplier<CoverLoaders> covers, BooleanSupplier fast) {
        this.context = context;
        this.backdrop = backdrop;
        this.hero = hero;
        this.meta = hero == null ? null : hero.findViewById(R.id.home_hero_meta);
        this.title = hero == null ? null : hero.findViewById(R.id.home_hero_title);
        this.hints = hero == null ? null : hero.findViewById(R.id.home_hero_hints);
        this.hosts = hosts;
        this.covers = covers;
        this.fast = fast;
    }

    /** The hero of a phone or a handheld is about this game now: the ambient is that game's, and so is the art. */
    void heroShown(HomeModel.GameCard card) {
        refresh(new ShelfAdapter.Item(card.key, card, null));
        if (stage != null) stage.hero(card);
    }

    /** The hero's art: it is told the covers that arrive and the words this writes. */
    void setStage(HomeHeroStage stage) {
        this.stage = stage;
    }

    @Override
    public void onCardFocus(String shelf, ShelfAdapter.Item item, View card) {
        select(item);
    }

    private void select(ShelfAdapter.Item item) {
        pending = item;
        if (!queued && hero != null) {
            queued = true;
            Choreographer.getInstance().postFrameCallback(this);
        }
        askBackdrop(item);
    }

    /** The focused card's state can change under it (it starts or stops running); write the hero again. */
    void refresh(ShelfAdapter.Item item) {
        if (item == null) return;
        shown = null;
        select(item);
    }

    /** The key of the game or PC the backdrop and hero follow now; null when none. */
    String current() {
        return pending == null ? null : pending.key;
    }

    /** The backdrop's key for a game on a host: Home and the game's page use the same one, so the page opens on Home's picture. */
    static String gameKey(String hostUuid, int appId, String title) {
        // A game not added has no app id yet: its title tells it from the others.
        String id = appId != 0 ? String.valueOf(appId) : "title:" + title;
        return "game:" + hostUuid + ":" + id;
    }

    /** A cover that was still loading has arrived: if it is the focused game's, the backdrop can have it. */
    void onArt(com.limelight.nvstream.http.NvApp app) {
        ShelfAdapter.Item item = pending;
        if (item != null && item.game != null && item.game.appId == app.getAppId()) askBackdrop(item);
        if (stage != null) stage.onArt(app);
    }

    private void askBackdrop(ShelfAdapter.Item item) {
        if (backdrop == null) return;
        if (stage != null) stage.tvFocus(item.game);
        if (item.game == null) {
            // A PC and an "All N" tile have no art: the canvas, with no waiting for a cover.
            backdrop.focus(item.host != null ? "host:" + item.host.uuid : item.key, null, true, fast.getAsBoolean());
            return;
        }
        HomeModel.GameCard card = item.game;
        CoverLoaders loaders = covers.get();
        ComputerDetails host = CoverLoaders.coverHost(hosts.apply(card.hostUuid), card.source);
        com.limelight.nvstream.http.NvApp app = CoverLoaders.appOf(card.title, card.appId, card.source);
        backdrop.focus(gameKey(card.hostUuid, card.appId, card.title), loaders == null ? null : loaders.peek(host, app),
                loaders != null && loaders.lacksArt(host, app), card.title, fast.getAsBoolean());
    }

    /** No card has focus (the shelves are empty). */
    void clear() {
        pending = null;
        shown = null;
        if (stage != null) stage.tvFocus(null);
        if (title != null) title.setText("");
        if (meta != null) meta.setText("");
        if (hints != null) hints.setText("");
    }

    @Override
    public void doFrame(long frameTimeNanos) {
        queued = false;
        ShelfAdapter.Item item = pending;
        if (item == null || hero == null) return;
        // The same card told twice (a refresh repeats its focus) costs no text layout.
        if (item.key.equals(shown) && !hasChanged(item)) return;
        boolean first = shown == null;
        shown = item.key;
        write(item);
        if (!first && !fast.getAsBoolean() && !Motion.reduced(context)) enter();
        else {
            hero.animate().cancel();
            hero.setAlpha(1f);
            hero.setTranslationX(0f);
        }
    }

    private String written;

    private boolean hasChanged(ShelfAdapter.Item item) {
        return !text(item).equals(written);
    }

    private String text(ShelfAdapter.Item item) {
        return metaOf(item) + "\n" + titleOf(item);
    }

    /** The line over the title: a game's store · state · where, a PC's games, a row's name for its "All N" tile. */
    private String metaOf(ShelfAdapter.Item item) {
        if (item.game != null) return ShelfAdapter.CardHolder.metaOf(context, item.game);
        if (item.all != null) return String.valueOf(ShelfAdapter.CardHolder.rowTitle(context, item.all));
        return ShelfAdapter.CardHolder.hostLine(context, item.host);
    }

    private String titleOf(ShelfAdapter.Item item) {
        if (item.game != null) return item.game.title;
        if (item.all != null) {
            return context.getResources().getQuantityString(R.plurals.console_all_tile_title, item.all.total, item.all.total);
        }
        return item.host.name;
    }

    private void write(ShelfAdapter.Item item) {
        setText(meta, metaOf(item));
        setText(title, titleOf(item));
        setText(hints, hintText(item));
        written = text(item);
        if (item.game != null) loadCachedGenres(item);
    }

    /** What Go does on a card: a game opens its page, a PC its library. */
    static CharSequence goWord(Context context, boolean game) {
        return context.getString(game ? R.string.console_hint_open : R.string.library_open);
    }

    /** The line under the title: a game's facts (store, state, genres, play time, last played), then the keys of the device in the hand. */
    private CharSequence hintText(ShelfAdapter.Item item) {
        CharSequence line = HomeHints.line(context, input, vendor, goWord(context, item.game != null), context.getString(R.string.console_hint_options));
        String facts = item.game == null ? null : factsOf(context, item.game, cachedGenres.get(item.key), System.currentTimeMillis());
        if (facts == null) return line == null ? "" : line;
        android.text.SpannableStringBuilder text = new android.text.SpannableStringBuilder(facts);
        text.setSpan(new android.text.style.ForegroundColorSpan(androidx.core.content.ContextCompat.getColor(context, R.color.nj_color_label_secondary)),
                0, facts.length(), android.text.Spanned.SPAN_EXCLUSIVE_EXCLUSIVE);
        return line == null ? text : text.append("    ").append(line);
    }

    /** What the header shows under the title: store, state, play time and last played. Null when a game has none. */
    static String factsOf(Context context, HomeModel.GameCard card) {
        return factsOf(context, card, Collections.emptyList(), System.currentTimeMillis());
    }

    /** {@link #factsOf(Context, HomeModel.GameCard)} with optional cached IGDB genres and explicit clock for tests. */
    static String factsOf(Context context, HomeModel.GameCard card, List<String> genres, long nowMs) {
        List<String> parts = new ArrayList<>(5);
        String store = card.storeName();
        if (store != null && !store.isEmpty()) parts.add(store);
        CharSequence state = ShelfAdapter.CardHolder.stateOf(context, card);
        if (state != null && state.length() > 0) parts.add(state.toString());
        if (genres != null && !genres.isEmpty()) {
            int count = Math.min(MAX_HEADER_GENRES, genres.size());
            for (int i = 0; i < count; i++) {
                String g = genres.get(i);
                if (g != null && !g.isEmpty()) parts.add(g);
            }
        }
        String playtime = formatPlaytime(context, card.playtimeMinutes());
        if (playtime != null) parts.add(playtime);
        if (card.lastPlayed != null && card.lastPlayed > 0) {
            CharSequence when = PlayedWhen.of(context, card.lastPlayed * 1000L, nowMs);
            if (when != null && when.length() > 0) parts.add(when.toString());
        }
        if (parts.isEmpty()) return null;
        StringBuilder out = new StringBuilder();
        for (int i = 0; i < parts.size(); i++) {
            if (i > 0) out.append(" · ");
            out.append(parts.get(i));
        }
        return out.toString();
    }

    /** Formats a positive play time in minutes as a concise localized duration (e.g. "45 min", "2.5 h", "42 h"). */
    static String formatPlaytime(Context context, Long minutes) {
        if (minutes == null || minutes <= 0) return null;
        if (minutes < 60) {
            return context.getString(R.string.wifi_period_minutes, String.valueOf(minutes));
        }
        String hours;
        if (minutes >= 600 || minutes % 60 == 0) {
            hours = String.valueOf((minutes + 30) / 60);
        } else {
            double h = Math.round((minutes / 60.0) * 10.0) / 10.0;
            hours = (h == Math.rint(h)) ? String.valueOf((long) h) : String.format(Locale.getDefault(), "%.1f", h);
        }
        return context.getString(R.string.game_info_hours, hours);
    }

    /** Reads cached IGDB genres off the main thread without issuing network requests, updating the header if still focused. */
    private void loadCachedGenres(ShelfAdapter.Item item) {
        if (destroyed || cachedGenres.containsKey(item.key)) return;
        HomeModel.GameCard card = item.game;
        if (card == null) return;
        if (factsReader == null) {
            factsReader = Executors.newSingleThreadExecutor(r -> {
                Thread t = new Thread(r, "home-hero-facts");
                t.setDaemon(true);
                return t;
            });
        }
        final String key = item.key;
        final GameInfo.Game game = new GameInfo.Game(
                card.title,
                card.source == null ? null : card.source.gameId,
                card.source == null ? null : card.source.storeSource,
                card.source == null ? null : card.source.storeId);
        try {
            factsReader.execute(() -> {
                List<String> found = extractGenres(GameInfo.get(context).cachedFacts(game));
                main.post(() -> {
                    if (destroyed) return;
                    cachedGenres.put(key, found);
                    ShelfAdapter.Item current = pending;
                    if (!found.isEmpty() && current != null && key.equals(current.key)) {
                        setText(hints, hintText(current));
                    }
                });
            });
        } catch (RuntimeException ignored) {
            // Shut down.
        }
    }

    static List<String> extractGenres(JSONObject facts) {
        if (facts == null) return Collections.emptyList();
        JSONArray array = facts.optJSONArray("genres");
        if (array == null || array.length() == 0) return Collections.emptyList();
        List<String> out = new ArrayList<>(Math.min(MAX_HEADER_GENRES, array.length()));
        for (int i = 0; i < array.length() && out.size() < MAX_HEADER_GENRES; i++) {
            String value = array.optString(i, "").trim();
            if (!value.isEmpty()) out.add(value);
        }
        return out;
    }

    /** The next input came from {@code source} (null says nothing): the hints name that device's keys, at once. */
    void setInput(InputSource source, int padVendor) {
        if (source == null || (source == input && padVendor == vendor)) return;
        input = source;
        vendor = padVendor;
        ShelfAdapter.Item item = pending;
        if (item != null) setText(hints, hintText(item));
    }

    /** Drops the pending frame callback: the screen is going away. */
    void destroy() {
        destroyed = true;
        Choreographer.getInstance().removeFrameCallback(this);
        queued = false;
        pending = null;
        if (factsReader != null) {
            factsReader.shutdownNow();
            factsReader = null;
        }
        if (hero != null) hero.animate().cancel();
        if (stage != null) stage.destroy();
    }

    private static void setText(TextView view, CharSequence text) {
        if (view != null && !text.toString().contentEquals(view.getText())) view.setText(text);
    }

    /** The new text comes in from a little to the side over 140 ms. */
    private void enter() {
        float offset = 8 * context.getResources().getDisplayMetrics().density;
        hero.animate().cancel();
        hero.setAlpha(0f);
        hero.setTranslationX(offset);
        hero.animate().alpha(1f).translationX(0f).setDuration(140)
                .setInterpolator(AnimationUtils.loadInterpolator(context, R.interpolator.tv_emph_dec)).start();
    }
}

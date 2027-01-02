package com.limelight.console;

import android.content.Context;
import android.os.Handler;
import android.os.Looper;
import android.view.KeyEvent;
import android.view.View;

import com.google.android.material.button.MaterialButton;
import com.limelight.R;
import com.limelight.nvstream.http.ComputerDetails;
import com.limelight.ui.AppTheme;
import com.limelight.ui.InputSource;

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
import java.util.function.Function;
import java.util.function.Supplier;

/**
 * Home's stage: the game on it, what its words say and what Play and More do. On a phone and a handheld it is the game to continue,
 * on a TV the one the keys are on ({@link HomeAmbience}); a PC on a TV's shelf stands here by its name.
 */
final class HomeStage {
    private static final int MAX_GENRES = 2;

    final GameStage view;
    private final Context context;
    private final ConsoleHomeAdapter.Listener listener;
    private final Supplier<CoverLoaders> covers;
    private final Function<String, ComputerDetails> hosts;
    private final StagePicture picture;
    private final MaterialButton favourite;
    private final MaterialButton more;
    private final MaterialButton profile;
    private final GameProfilePicker picker;
    private final Handler main = new Handler(Looper.getMainLooper());
    private final Map<String, List<String>> genres = new HashMap<>();
    private final Map<String, String> summaries = new HashMap<>();
    private ExecutorService factsReader;
    private HomeModel.GameCard game;
    private HomeModel.GameCard toggledCard;
    private boolean toggledFavourite;
    private HomeModel.HostCard host;
    private boolean destroyed;
    private boolean searching;

    HomeStage(GameStage view, ConsoleHomeAdapter.Listener listener, Supplier<CoverLoaders> covers, Function<String, ComputerDetails> hosts) {
        this.view = view;
        this.context = view.getContext();
        this.listener = listener;
        this.covers = covers;
        this.hosts = hosts;
        picture = new StagePicture(view, covers, hosts);
        picture.setArtwork(AppTheme.isHomeArtworkEnabled(context));
        picker = new GameProfilePicker(context);
        profile = view.plugin != null && view.plugin.foot
                ? view.addAction(R.id.hero_profile, R.drawable.ic_glass_down, null, null) : null;
        if (profile != null) {
            profile.setVisibility(View.GONE);
            profile.setEllipsize(android.text.TextUtils.TruncateAt.END);
            profile.setOnFocusChangeListener((v, focused) -> listener.onHeroFocus(focused ? profile.getText() : null));
        }
        boolean showcase = PluginLibrary.isShowcase(context);
        favourite = showcase
                ? view.addAction(R.id.hero_favourite, R.drawable.ic_star, null, context.getString(R.string.console_favourite_add))
                : null;
        if (favourite != null) {
            favourite.setOnClickListener(v -> toggleFavourite());
            favourite.setOnFocusChangeListener((v, focused) -> listener.onHeroFocus(
                    focused ? context.getString(R.string.console_favourite_description) : null));
        }
        more = view.addAction(R.id.hero_more, showcase ? R.drawable.ic_tune : R.drawable.ic_glass_more,
                null, context.getString(R.string.console_hint_options));
        more.setOnClickListener(v -> openMenu());
        View.OnKeyListener menu = (v, keyCode, event) -> {
            if (!InputSource.isMoreKey(event) && keyCode != KeyEvent.KEYCODE_BUTTON_X && keyCode != KeyEvent.KEYCODE_MENU) return false;
            if (event.getAction() == KeyEvent.ACTION_UP && !event.isCanceled()) openMenu();
            return true;
        };
        MaterialButton play = view.play();
        play.setOnKeyListener(menu);
        if (favourite != null) favourite.setOnKeyListener(menu);
        more.setOnKeyListener(menu);
        play.setOnLongClickListener(v -> {
            openMenu();
            return true;
        });
        play.setOnFocusChangeListener((v, focused) -> listener.onHeroFocus(focused ? play.getText() : null));
        more.setOnFocusChangeListener((v, focused) -> listener.onHeroFocus(focused ? context.getString(R.string.console_hint_options) : null));
        view.cover().setOnClickListener(v -> {
            if (game != null) listener.onGame(game);
        });
    }

    private void openMenu() {
        if (game != null) listener.onGameMenu(game);
        else if (host != null) listener.onHostOptions(host);
    }

    private void toggleFavourite() {
        if (game == null || game.notAdded()) return;
        boolean next = favourite != null ? !favourite.isSelected() : !game.favourite;
        toggledCard = game;
        toggledFavourite = next;
        bindFavourite(next);
        listener.onGameToggleFavourite(game);
    }

    private void bindFavourite(boolean starred) {
        if (favourite == null) return;
        favourite.setIconResource(starred ? R.drawable.ic_star_filled : R.drawable.ic_star);
        favourite.setSelected(starred);
        favourite.setContentDescription(context.getString(starred ? R.string.console_favourite_remove : R.string.console_favourite_add));
    }

    HomeModel.GameCard game() {
        return game;
    }

    /** {@code settled}: the keys rest on it, so its art may be looked up. A run across the shelf only changes the words. */
    void show(HomeModel.GameCard card, boolean settled, boolean animate) {
        game = card;
        host = null;
        updateVisibility();
        words();
        ComputerDetails pc = hosts.apply(card.hostUuid);
        HomeHero.bindAction(view.play(), listener, card, pc, OfflineLook.allAway(card.hostUuids, hosts));
        if (view.play().isFocused()) listener.onHeroFocus(view.play().getText());
        if (profile != null) bindProfile(card);
        if (favourite != null) {
            boolean showStar = !card.notAdded();
            favourite.setVisibility(showStar ? View.VISIBLE : View.GONE);
            if (showStar) {
                boolean starred = card == toggledCard ? toggledFavourite : card.favourite;
                if (card != toggledCard) toggledCard = null;
                bindFavourite(starred);
            }
        }
        more.setVisibility(card.notAdded() ? View.GONE : View.VISIBLE);
        more.setContentDescription(context.getString(R.string.library_more_for, card.title));
        if (settled) picture.show(StagePicture.Subject.of(card), animate);
        loadGenres(card);
    }

    private void bindProfile(HomeModel.GameCard card) {
        boolean visible = !card.notAdded() && !HomeHero.needsPc(card)
                && picker.bind(card.hostUuid, card.source, card.source == null ? null : card.source.stableId(), card.appId, card.title);
        profile.setVisibility(visible ? View.VISIBLE : View.GONE);
        if (!visible) {
            picker.clear();
            view.play().setNextFocusRightId(View.NO_ID);
            return;
        }
        view.setActionWord(profile, picker.name, picker.description());
        profile.setOnClickListener(v -> picker.show(() -> bindProfile(game), () -> {
            if (!destroyed && view.isShown() && !view.isInTouchMode()) view.play().requestFocus();
        }));
    }

    void show(HomeModel.HostCard card, boolean animate) {
        if (profile != null) {
            profile.setVisibility(View.GONE);
            view.play().setNextFocusRightId(View.NO_ID);
        }
        if (favourite != null) favourite.setVisibility(View.GONE);
        picker.clear();
        game = null;
        host = card;
        updateVisibility();
        view.setStatus(ShelfAdapter.CardHolder.hostLine(context, card), card.online ? R.attr.glassOk : R.attr.glassOffline);
        view.setTitle(card.name);
        view.setFacts(null, 0);
        if (view.plugin != null) view.plugin.summary(null);
        MaterialButton play = view.play();
        play.setIconResource(card.online ? R.drawable.ic_glass_right : R.drawable.ic_glass_power);
        play.setText(card.online ? R.string.library_open : R.string.pc_action_wake);
        play.setContentDescription(play.getText() + ", " + card.name);
        play.setEnabled(true);
        play.setOnClickListener(v -> listener.onHost(card));
        more.setVisibility(View.VISIBLE);
        more.setContentDescription(context.getString(R.string.library_more_for, card.name));
        picture.clear(animate);
    }

    /** The covers' loaders exist, or a cover that was still loading arrived. */
    void refreshPicture() {
        picture.refresh();
    }

    /** Nothing to show: a TV's stage leaves the page to what says why. */
    void clear() {
        picker.clear();
        game = null;
        host = null;
        picture.clear(false);
        updateVisibility();
    }

    /** A delayed cover update must not put Play back into the remote's focus path behind Search. */
    void setSearching(boolean searching) {
        this.searching = searching;
        updateVisibility();
    }

    /** Whether there is a game or a PC to show. */
    boolean shows() {
        return game != null || host != null;
    }

    /** What the stage takes of a page {@code width} pixels wide. */
    int height(int width) {
        view.measure(View.MeasureSpec.makeMeasureSpec(width, View.MeasureSpec.EXACTLY), View.MeasureSpec.makeMeasureSpec(0, View.MeasureSpec.UNSPECIFIED));
        return view.getMeasuredHeight();
    }

    private void updateVisibility() {
        view.setVisibility(!searching && shows() ? View.VISIBLE : View.INVISIBLE);
    }

    private void words() {
        HomeModel.GameCard card = game;
        view.setTitle(card.title);
        if (view.plugin != null) view.plugin.summary(summaries.get(card.key));
        boolean away = OfflineLook.allAway(card.hostUuids, hosts);
        boolean running = card.badge == HomeModel.Badge.RUNNING;
        String device = running && !away ? listener.playingOn(card) : null;
        CharSequence state = device != null ? context.getString(R.string.home_playing_on, device)
                : away ? join(context.getString(R.string.console_host_offline), card.hostName)
                : card.badge == HomeModel.Badge.NONE ? null
                : context.getString(running ? R.string.console_running_on : R.string.console_suspended_on, card.hostName);
        CharSequence missing = ShelfAdapter.CardHolder.availabilityOf(context, card);
        List<String> known = genres.getOrDefault(card.key, Collections.emptyList());
        if (state != null) {
            view.setStatus(state, away ? R.attr.glassOffline : running ? R.attr.glassOk : R.attr.glassWarn);
            view.setFacts(facts(card, known, true), 0);
        } else if (view.plugin != null && view.plugin.foot) {
            // One quiet line: where it comes from, what it still needs, and how long it was played.
            String played = playtime(context, card.playtimeMinutes());
            view.setStatus(join(card.storeName(), missing, played == null ? null : context.getString(R.string.console_played_time, played)), 0);
        } else {
            view.setStatus(join(card.storeName(), missing != null ? missing : ShelfAdapter.CardHolder.whereOf(context, card)), 0);
            view.setFacts(facts(card, known, false), 0);
        }
    }

    /** What is known of the game under its title: its launcher where the status does not say it, genres, play time and the last time. */
    private String facts(HomeModel.GameCard card, List<String> known, boolean store) {
        List<CharSequence> parts = new ArrayList<>(5);
        if (store) parts.add(card.storeName());
        parts.addAll(known);
        String played = playtime(context, card.playtimeMinutes());
        if (played != null) parts.add(context.getString(R.string.console_played_time, played));
        if (card.badge == HomeModel.Badge.NONE && card.lastPlayed != null && card.lastPlayed > 0) {
            parts.add(ConsoleHomeListAdapter.listLine(context, null, card.lastPlayed, System.currentTimeMillis() / 1000));
        }
        return join(parts.toArray(new CharSequence[0]));
    }

    static String join(CharSequence... parts) {
        StringBuilder out = new StringBuilder();
        for (CharSequence part : parts) {
            if (part == null || part.length() == 0) continue;
            if (out.length() > 0) out.append(" · ");
            out.append(part);
        }
        return out.toString();
    }

    /** A positive play time in minutes as a short localized duration ("45 min", "2.5 h", "42 h"); null without one. */
    static String playtime(Context context, Long minutes) {
        if (minutes == null || minutes <= 0) return null;
        if (minutes < 60) return context.getString(R.string.wifi_period_minutes, String.valueOf(minutes));
        String hours;
        if (minutes >= 600 || minutes % 60 == 0) {
            hours = String.valueOf((minutes + 30) / 60);
        } else {
            double h = Math.round((minutes / 60.0) * 10.0) / 10.0;
            hours = h == Math.rint(h) ? String.valueOf((long) h) : String.format(Locale.getDefault(), "%.1f", h);
        }
        return context.getString(R.string.game_info_hours, hours);
    }

    /** Genres the app looked up before, read off the main thread and never asked for over the network. */
    private void loadGenres(HomeModel.GameCard card) {
        if (destroyed || genres.containsKey(card.key)) return;
        if (factsReader == null) {
            factsReader = Executors.newSingleThreadExecutor(task -> {
                Thread thread = new Thread(task, "home-stage-facts");
                thread.setDaemon(true);
                return thread;
            });
        }
        GameInfo.Game lookup = new GameInfo.Game(card.title, card.source == null ? null : card.source.gameId,
                card.source == null ? null : card.source.storeSource, card.source == null ? null : card.source.storeId);
        try {
            factsReader.execute(() -> {
                JSONObject facts = GameInfo.get(context).cachedFacts(lookup);
                List<String> found = genresOf(facts);
                String summary = view.plugin == null || !view.plugin.page.optBoolean("about") || facts == null
                        ? null : facts.optString("summary", null);
                main.post(() -> {
                    if (destroyed) return;
                    genres.put(card.key, found);
                    if (summary != null) summaries.put(card.key, summary);
                    if ((!found.isEmpty() || summary != null) && game != null && card.key.equals(game.key)) words();
                });
            });
        } catch (RuntimeException ignored) {
            // Shut down.
        }
    }

    static List<String> genresOf(JSONObject facts) {
        JSONArray array = facts == null ? null : facts.optJSONArray("genres");
        if (array == null) return Collections.emptyList();
        List<String> out = new ArrayList<>(MAX_GENRES);
        for (int i = 0; i < array.length() && out.size() < MAX_GENRES; i++) {
            String value = array.optString(i, "").trim();
            if (!value.isEmpty()) out.add(value);
        }
        return out;
    }

    void destroy() {
        destroyed = true;
        picker.clear();
        picture.destroy();
        main.removeCallbacksAndMessages(null);
        if (factsReader != null) factsReader.shutdownNow();
        factsReader = null;
    }
}

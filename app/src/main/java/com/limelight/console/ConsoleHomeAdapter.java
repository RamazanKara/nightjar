package com.limelight.console;

import android.content.Context;
import android.view.LayoutInflater;
import android.view.View;
import android.view.ViewGroup;
import android.widget.TextView;

import androidx.annotation.NonNull;
import androidx.annotation.StringRes;
import androidx.recyclerview.widget.LinearLayoutManager;
import androidx.recyclerview.widget.RecyclerView;

import com.limelight.R;
import com.limelight.nvstream.http.ComputerDetails;
import com.limelight.ui.Motion;
import com.limelight.ui.PageMetrics;
import com.limelight.ui.ShellFrame;

import java.util.ArrayList;
import java.util.HashMap;
import java.util.List;
import java.util.Map;
import java.util.function.Function;

/**
 * Home's page: on a phone and a handheld the stage of the game to continue ({@link GameStage}), then the shelves, one row each: what was
 * played last, favourites and the library's rows (see {@link HomeModel#rows}). A TV's stage stands still over its shelves. A shelf
 * scrolls sideways on its own (see {@link ShelfAdapter}), and its heading opens all of its games. Each shelf remembers the card that
 * had focus last, so a key up or down returns to it; a shelf not seen before takes the card nearest the one focus came from. Cards are
 * found again across a refresh by their stable keys.
 */
final class ConsoleHomeAdapter extends RecyclerView.Adapter<ConsoleHomeAdapter.ShelfHolder> implements ShelfLayoutManager.RowFocus {
    interface Listener {
        void onGame(HomeModel.GameCard card);

        /** Called when a game card is pressed; Showcase Home uses this for first-press Play. */
        default void onGamePressed(View cardView, String shelf, HomeModel.GameCard card, boolean listLine) {
            onGame(card);
        }

        /** A long press (or the D-pad centre held), X or Menu on a game card (on a phone's Home, Menu stars it instead). */
        void onGameMenu(HomeModel.GameCard card);

        /** The Menu key on a game card of a phone's Home: star or unstar it at once. */
        void onGameToggleFavourite(HomeModel.GameCard card);

        void onHost(HomeModel.HostCard card);

        /** The three dots, a long press, Menu, X or a right-click on a host card: that PC's options. */
        void onHostOptions(HomeModel.HostCard card);

        /** A shelf's heading: All games under that shelf's filter. */
        default void onAllGames(String filter) {
        }

        /** The hero's Play: starts or resumes the game, or opens its page where that has to happen first. */
        default void onHeroPlay(HomeModel.GameCard card) {
        }

        /** The hero's Wake up, on a game whose only PC is away: wakes the PC, then starts the game. */
        default void onHeroWake(HomeModel.GameCard card) {
        }

        /** Whether Play brings back a game this device left running, as the game's own page has it. */
        default boolean resumes(HomeModel.GameCard card) {
            return false;
        }

        /** The named device offering this game to this player, if the PC allows a move. */
        default String playingOn(HomeModel.GameCard card) { return null; }

        default boolean checking(String uuid) { return false; }

        /** The PC shown on a saved game's Check again button. */
        default void onCheckAgain(ComputerDetails pc) { }

        /** The hero's Quit game. */
        default void onHeroQuit(HomeModel.GameCard card) {
        }

        /** The button at the end of the first heading: how Home is laid out. */
        default void onView(View button) {
        }

        /** What Go on the stage's Play or More says while it has focus; null when neither has it any more. */
        default void onHeroFocus(CharSequence go) {
        }

        /** Called when a card's three-dots action becomes marked or unmarked; {@code clear} unmarks it. */
        default void onHostMoreMark(Object owner, Runnable clear) {
        }
    }

    /** A row of cards, or the stage over them. */
    private static final int ROW = 0;
    private static final int STAGE = 1;
    /** The one row of small covers under a stage whose artwork is the page. */
    private static final int STRIP = 2;
    /** From the names under one shelf's covers to the next heading's target, in dp. */
    static final int BETWEEN_SHELVES_DP = 20;

    /** One shelf: a heading and its cards. */
    private static final class Shelf {
        final String key;
        final CharSequence title;
        List<ShelfAdapter.Item> items;
        /** How many games the row has, also past those it shows; 0 says no count. */
        int count;
        /** What the heading's chevron opens in All games; null without one. */
        String filter;
        int type = ROW;

        Shelf(String key, CharSequence title, List<ShelfAdapter.Item> items) {
            this.key = key;
            this.title = title;
            this.items = items;
        }
    }

    /** A position on Home: the shelf and the card on it. */
    static final class Cursor {
        final int row;
        final int card;

        Cursor(int row, int card) {
            this.row = row;
            this.card = card;
        }

        @Override public boolean equals(Object other) {
            return other instanceof Cursor && ((Cursor) other).row == row && ((Cursor) other).card == card;
        }

        @Override public int hashCode() {
            return row * 31 + card;
        }

        @Override public String toString() {
            return "row " + row + " card " + card;
        }
    }

    private final ShelfAdapter.Env env;
    private final List<Shelf> shelves = new ArrayList<>();
    private final Map<String, Long> ids = new HashMap<>();
    /** The card that last had focus on each shelf, and where each shelf is scrolled to. */
    private final Map<String, String> remembered = new HashMap<>();
    private final Map<String, int[]> scrolled = new HashMap<>();
    /** The shelves on screen now: their places are written down before a new list of shelves takes them over. */
    private final java.util.Set<ShelfHolder> attached = new java.util.HashSet<>();
    private final RecyclerView.RecycledViewPool pool = new RecyclerView.RecycledViewPool();
    private ShelfAdapter.FocusListener focusListener;
    private boolean television;
    private HomeView.Group group = HomeView.Group.STORE;
    private float cardScale = 1f;
    /** The page starts with the stage; a TV's stands over the list. */
    private boolean withStage;
    private final PageMetrics metrics;
    private final Listener listener;
    private HomeHero hero;
    /** The stage turns to the game the player is at. */
    private final boolean turns;
    /** The game on the stage, kept across a refresh. */
    private String heroKey;
    /** The game that led the page at the last refresh. */
    private String heroLead;
    private HomeStage stage;
    private int stageLeft, stageTop, stageRight, barFoot, room;
    /** The list's side padding, which the stage runs over. */
    private int listLeft, listRight;
    /** The stage while it stands in its own half of a folded screen instead of in the list, else null. */
    private HomeStage apart;
    private int rowHeight;
    private Function<View, View> aboveFirst;
    private final boolean artPage;
    private final boolean showcase;
    private boolean slim;
    /** Where that row has its places, once the page knows its room, and how many covers are on the page at once. */
    private PluginPlace.Strip strip;
    private int fits = Integer.MAX_VALUE;
    /** The switch at the end of Play's line; a narrow page has it in the row. */
    private HomeStrip stageStrip;
    private HomeModel model;
    /** A TV's stage, which stands over the list, turns to the row's first game. */
    private java.util.function.Consumer<ShelfAdapter.Item> onChosen;

    ConsoleHomeAdapter(Context context, CoverLoaders covers, Function<String, ComputerDetails> hosts, Listener listener) {
        env = new ShelfAdapter.Env(context, covers, hosts, listener);
        turns = HomeHero.follows(context);
        if (turns) env.rest = this::turn;
        this.listener = listener;
        com.limelight.ui.PluginContext look = com.limelight.ui.PluginContext.of(context);
        artPage = look != null && look.artPage;
        showcase = look != null && look.showcase;
        metrics = PageMetrics.of(context);
        env.focus = (shelf, item, card) -> {
            remembered.put(shelf, item.key);
            if (focusListener != null) focusListener.onCardFocus(shelf, item, card);
        };
        pool.setMaxRecycledViews(ShelfAdapter.COVER_GAME, 24);
        pool.setMaxRecycledViews(ShelfAdapter.HOST, 8);
        setHasStableIds(true);
    }

    /** Who hears of every card that takes focus (a TV's stage). */
    void setFocusListener(ShelfAdapter.FocusListener listener) {
        this.focusListener = listener;
    }

    /** Whether the page starts with the stage. */
    void setWithStage(boolean withStage) {
        this.withStage = withStage;
    }

    /** Where the stage stands under the frame's bar and inside the window's insets, and the page's height under that bar, in pixels. */
    void placeStage(int left, int windowTop, int right, int barFoot, int room, int listLeft, int listRight) {
        stageLeft = left;
        stageTop = windowTop;
        stageRight = right;
        this.barFoot = barFoot;
        this.room = room;
        this.listLeft = listLeft;
        this.listRight = listRight;
        if (stage != null && stage != apart) place(stage.view);
    }

    private void place(GameStage view) {
        ConsoleHomeListAdapter.runOver(view, listLeft, listRight);
        view.place(stageLeft, stageTop, stageRight, barFoot, follow());
        view.setRoom(room, 0);
    }

    /** The stage goes to its own half of a folded screen, or with null back to the start of the list. */
    void setApart(HomeStage apart) {
        if (this.apart == apart) return;
        this.apart = apart;
        stage = apart;
        boolean row = !shelves.isEmpty() && shelves.get(0).type == STAGE;
        if (row && apart != null) shelves.remove(0);
        else if (!row && apart == null && withStage && hero != null) shelves.add(0, front());
        showApart(false);
        notifyDataSetChanged();
    }

    private void showApart(boolean animate) {
        if (apart == null) return;
        if (hero == null) apart.clear();
        else apart.show(hero.shown(heroKey), true, animate);
    }

    /** What its PC says has changed: the stage in its own half is written again. False while it is a row of the list. */
    boolean refreshApart() {
        showApart(false);
        return apart != null;
    }

    /** Whether the list starts with the stage. */
    boolean hasStageRow() {
        return withStage && hero != null && apart == null;
    }

    private Shelf front() {
        Shelf front = new Shelf(HomeHero.SHELF, hero.shown(heroKey).title, new ArrayList<>());
        front.type = STAGE;
        return front;
    }

    /** What stands between the stage and the first heading's target: a phone's page breathes, a wide one's heading joins the art. */
    private int follow() {
        return metrics.phone() ? BETWEEN_SHELVES_DP : -4;
    }

    /** On a TV one shelf at a time fills the space under the stage. */
    void setRowHeight(int pixels) {
        if (rowHeight == pixels) return;
        rowHeight = pixels;
        for (ShelfHolder holder : attached) holder.itemView.setMinimumHeight(holder.stage == null ? pixels : 0);
    }

    /** Restores Showcase's inline Play overlay whenever a visible cover is rebound. */
    void setCoverBindListener(java.util.function.BiConsumer<com.limelight.ui.CoverCard, HomeModel.GameCard> listener) {
        env.onBindCover = listener;
    }

    /** The stage turns to the game the player rests at. */
    void turn(HomeModel.GameCard game) {
        if (hero == null || !withStage || hero.shown(heroKey).key.equals(game.key)) return;
        hero.turn(game);
        heroKey = game.key;
        if (hasStageRow()) shelves.set(0, front());
        if (stage != null) stage.show(game, true, true);
        named(game.key);
    }

    /** The stage starts with this game again, if it is still one to continue. */
    void setHero(String key) {
        heroKey = key;
    }

    /** The game on the stage row, or null without one. */
    ShelfAdapter.Item heroItem() {
        if (hero == null || !withStage) return null;
        HomeModel.GameCard card = hero.shown(heroKey);
        return new ShelfAdapter.Item(card.key, card, null);
    }

    /** The stage row's Play, when it is laid out. */
    View heroPlay(RecyclerView list) {
        if (heroItem() == null) return null;
        if (apart != null) return apart.view.play();
        RecyclerView.ViewHolder holder = list.findViewHolderForAdapterPosition(0);
        return holder instanceof ShelfHolder && ((ShelfHolder) holder).stage != null ? ((ShelfHolder) holder).stage.view.play() : null;
    }

    /** A cover that was still loading has arrived: the stage's may be the one. */
    void onArt(com.limelight.nvstream.http.NvApp app) {
        if (stage != null && stage.game() != null && stage.game().appId == app.getAppId()) stage.refreshPicture();
    }

    void destroy() {
        if (stage != null) stage.destroy();
    }

    void setTelevision(boolean television) {
        this.television = television;
        setCardScale(cardScale);
    }

    void setSlim(boolean slim) {
        if (this.slim == slim) return;
        this.slim = slim;
        notifyDataSetChanged();
    }

    /** A cover's width against the usual one of this form ({@link HomeView#coverScale}); its height follows. */
    void setCardScale(float scale) {
        cardScale = scale;
        int inset = env.context.getResources().getDimensionPixelSize(R.dimen.cover_inset);
        setCardWidth(metrics.px(metrics.cover * scale) + 2 * inset, 1, 0);
    }

    /** Whether the page's games are one row that ends it. The player can choose groups instead, which go on below. */
    boolean oneRow() {
        return artPage && group == HomeView.Group.NONE;
    }

    /** The places of that row, and how many covers are in sight at once. */
    void setStrip(PluginPlace.Strip strip, int fits, int extra) {
        boolean anew = env.widerCards != extra || this.strip == null || this.strip.cover != strip.cover || this.strip.high != strip.high || this.strip.lines != strip.lines
                || this.strip.line != strip.line || this.strip.height != strip.height;
        this.strip = strip;
        this.fits = fits;
        env.cardWidthPx = strip.cover + 2 * env.context.getResources().getDimensionPixelSize(R.dimen.cover_inset);
        // Preserve the poster ratio in device pixels. Rounding the height in dp first costs several pixels on a dense screen.
        env.coverHeightPx = strip.lines == 1 && strip.high > strip.cover ? PluginLibrary.height(env.context, strip.cover) : strip.high;
        env.widerCards = extra;
        if (anew) notifyDataSetChanged();
        bindStageStrip();
    }

    /** The switch of the stage, which can stand outside of the list. */
    void setStageStrip(HomeStrip view) {
        stageStrip = view;
        bindStageStrip();
    }

    void setOnChosen(java.util.function.Consumer<ShelfAdapter.Item> chosen) {
        onChosen = chosen;
    }

    private void bindStageStrip() {
        if (stageStrip == null) return;
        boolean here = oneRow() && strip != null && strip.line == 0 && env.bare;
        if (here) bind(stageStrip);
        stageStrip.show(here);
    }

    private boolean onFavourites() {
        return HomeStrip.favourites() && model != null && !model.favourites.isEmpty();
    }

    private void bind(HomeStrip view) {
        view.bind(model != null && !model.favourites.isEmpty(), onFavourites(), model != null && model.library.size() > fits, new HomeStrip.Actions() {
            @Override public void choose(boolean favourites) {
                if (favourites == onFavourites()) return;
                HomeStrip.choose(favourites);
                // The page turns to the first game of the row that comes.
                heroKey = null;
                scrolled.clear();
                submit(model);
                Cursor first = firstCard();
                if (onChosen != null && first != null) onChosen.accept(itemAt(first));
            }

            @Override public void everything() {
                listener.onAllGames(HomeModel.FILTER_ALL);
            }

            @Override public void view(View button) {
                listener.onView(button);
            }
        });
    }

    /** The switch where the page shows it, or null. */
    HomeStrip shownStrip() {
        if (stageStrip != null && stageStrip.isShown()) return stageStrip;
        for (ShelfHolder holder : attached) if (holder.strip != null && holder.strip.isShown()) return holder.strip;
        return null;
    }

    /** The cover of the game the page names gets its mark. */
    void named(String key) {
        if (!artPage || java.util.Objects.equals(env.named, key)) return;
        env.named = key;
        for (ShelfHolder holder : attached) if (holder.strip != null) holder.mark();
    }

    /** The cover over or under {@code card} where the row has several lines, or null. */
    View inColumn(View card, boolean up) {
        for (ShelfHolder holder : attached) {
            if (holder.strip == null || strip == null || strip.lines < 2) continue;
            int at = holder.cards.getChildAdapterPosition(card), line = at % strip.lines + (up ? -1 : 1);
            if (at < 0 || line < 0 || line >= strip.lines) return null;
            RecyclerView.ViewHolder next = holder.cards.findViewHolderForAdapterPosition(at + (up ? -1 : 1));
            return next == null ? null : next.itemView;
        }
        return null;
    }

    /** The card of the game the page names, else the row's first. */
    Cursor namedCard(String pending) {
        String key = pending == null ? env.named : pending;
        Cursor at = key == null ? null : positionOfKey(key);
        return at != null ? at : firstCard();
    }

    /** What the row shows: the favourites, or every game, those that run first. */
    private List<HomeModel.GameCard> oneRowOf(HomeModel model) {
        if (onFavourites()) return model.favourites;
        List<HomeModel.GameCard> running = new ArrayList<>(), rest = new ArrayList<>();
        // A hidden game can still have a session that the player needs to resume.
        for (HomeModel.GameCard card : model.continuePlaying) {
            if (card.badge != HomeModel.Badge.NONE && !holds(model.library, card)) running.add(card);
        }
        for (HomeModel.GameCard card : model.library) {
            if (!card.notAdded()) (card.badge == HomeModel.Badge.RUNNING ? running : rest).add(card);
        }
        running.addAll(rest);
        return running;
    }

    /** A cover with its own space on both sides; its height follows. */
    void setCardWidth(int px, int nameLines, int widerCards) {
        if (nameLines != env.nameLines || widerCards != env.widerCards) {
            env.nameLines = nameLines;
            env.widerCards = widerCards;
            notifyDataSetChanged();
        }
        if (px == env.cardWidthPx) return;
        env.cardWidthPx = px;
        setCoverHeight(ShelfAdapter.coverHeight(env.context, television, px));
    }

    /** A row per store, the games apart from the apps, or the library as one row ({@link HomeModel#rows(HomeView.Group)}). */
    void setGroup(HomeView.Group group) {
        this.group = group;
    }

    /** The cover loaders exist once the app's client identity is known. */
    void setCovers(CoverLoaders covers) {
        env.covers = covers;
        notifyDataSetChanged();
    }

    /** Covers are this tall: half again their width. */
    void setCoverHeight(int px) {
        if (px != env.coverHeightPx) {
            env.coverHeightPx = px;
            notifyDataSetChanged();
        }
    }

    /** True while a key is held down along the cards, or the next one is a moment away from the last. */
    boolean isFastTravel() {
        return env.travel.isActive(android.os.SystemClock.uptimeMillis());
    }

    void submit(HomeModel model) {
        for (ShelfHolder holder : attached) saveScroll(holder);
        this.model = model;
        shelves.clear();
        List<HomeModel.GameCard> row = oneRow() ? oneRowOf(model) : java.util.Collections.emptyList();
        env.bare = !row.isEmpty();
        hero = env.bare ? new HomeHero(row, HomeHero.Source.LIBRARY) : HomeHero.pick(model, group);
        if (hero != null) {
            String key = hero.shownAfterRefresh(heroKey, heroLead);
            if (turns) hero.turn(HomeHero.find(model, key));
            heroKey = hero.shown(key).key;
            heroLead = hero.games.get(0).key;
            if (hasStageRow()) shelves.add(front());
        } else if (stage != null && stage != apart) {
            // An empty library removes the row. There will be no rebind to close its picker.
            stage.clear();
        }
        showApart(false);
        bindStageStrip();
        if (env.bare) {
            if (withStage) env.named = heroKey;
            Shelf games = new Shelf(onFavourites() ? "shelf:favourites" : HomeModel.LIBRARY_ROW,
                    env.context.getString(onFavourites() ? R.string.console_section_favourites : R.string.console_all_games_title), items(row));
            games.type = STRIP;
            shelves.add(games);
            notifyDataSetChanged();
            return;
        }
        com.limelight.ui.PluginContext plugin = com.limelight.ui.PluginContext.of(env.context);
        if (plugin != null && !PluginViews.grouped(env.context)) {
            org.json.JSONArray order = plugin.home.optJSONArray("rows");
            for (int i = 0; order != null && i < order.length(); i++) {
                switch (order.optString(i)) {
                    case "yours": addPlayed(model, true); break;
                    case "recent": addPlayed(model, false); break;
                    case "favourites":
                        addGames("favourites", R.string.console_section_favourites, model.favourites, HomeModel.FILTER_ALL);
                        break;
                    case "stores": library(model, HomeView.Group.STORE); break;
                    case "all": case "library": library(model, HomeView.Group.NONE); break;
                }
            }
            if (!PluginLibrary.has(order, "stores") && !PluginLibrary.has(order, "all")
                    && !PluginLibrary.has(order, "library")) library(model, group);
        } else {
            addPlayed(model, false);
            addGames("favourites", R.string.console_section_favourites, model.favourites, HomeModel.FILTER_ALL);
            library(model, group);
        }
        // The PCs have a page of their own and the picker in the frame. They stand here only while they are all there is.
        if (!model.hosts.isEmpty() && shelves.isEmpty()) {
            List<ShelfAdapter.Item> items = new ArrayList<>();
            for (HomeModel.HostCard card : model.hosts) {
                items.add(new ShelfAdapter.Item("host:" + card.uuid, null, card));
            }
            shelves.add(new Shelf("shelf:hosts", env.context.getString(R.string.console_section_hosts), items));
        }
        notifyDataSetChanged();
    }

    private void library(HomeModel model, HomeView.Group group) {
        // The library's rows: one per store (largest first), Other apps, the games not added; by type, Games and Other apps; or,
        // ungrouped, the library in one row.
        for (HomeModel.Row row : model.rows(group)) {
            if (row.kind == HomeModel.RowKind.RECENT) continue;
            Shelf shelf = new Shelf(row.key, ShelfAdapter.CardHolder.rowTitle(env.context, row), items(row.cards));
            shelf.count = row.total;
            shelf.filter = row.filter;
            shelves.add(shelf);
        }
    }

    /** The first shelf: what runs or waits now, then what was played last, each game once. */
    private void addPlayed(HomeModel model, boolean yours) {
        List<HomeModel.GameCard> cards = new ArrayList<>(model.continuePlaying);
        HomeModel.Row recent = null;
        for (HomeModel.Row row : model.rows(com.limelight.ui.PluginContext.of(env.context) == null ? group : HomeView.Group.STORE)) if (row.kind == HomeModel.RowKind.RECENT) recent = row;
        int more = 0;
        if (recent != null) {
            for (HomeModel.GameCard card : recent.cards) if (!holds(model.continuePlaying, card)) cards.add(card);
            more = recent.total - recent.cards.size();
        }
        if (cards.isEmpty()) return;
        Shelf shelf = new Shelf("shelf:continue", env.context.getString(yours ? R.string.plugin_yours : recent != null ? R.string.console_row_recent : R.string.console_section_continue),
                items(cards));
        shelf.count = cards.size() + more;
        shelf.filter = recent != null ? recent.filter : HomeModel.FILTER_ALL;
        shelves.add(shelf);
    }

    private static boolean holds(List<HomeModel.GameCard> cards, HomeModel.GameCard game) {
        for (HomeModel.GameCard card : cards) {
            if (game.hostUuids.contains(card.hostUuid) && (card.appId != 0 && card.appId == game.appId || card.title.equalsIgnoreCase(game.title))) {
                return true;
            }
        }
        return false;
    }

    private void addGames(String name, @StringRes int title, List<HomeModel.GameCard> cards, String filter) {
        if (cards.isEmpty()) return;
        Shelf shelf = new Shelf("shelf:" + name, env.context.getString(title), items(cards));
        shelf.count = cards.size();
        shelf.filter = filter;
        shelves.add(shelf);
    }

    private static List<ShelfAdapter.Item> items(List<HomeModel.GameCard> cards) {
        List<ShelfAdapter.Item> items = new ArrayList<>(cards.size() + 1);
        for (HomeModel.GameCard card : cards) {
            items.add(new ShelfAdapter.Item(card.key, card, null));
        }
        return items;
    }

    // ---- Cursors: where cards are, found again by key. ----

    int rowCount() {
        return shelves.size();
    }

    String rowKey(int row) {
        return shelves.get(row).key;
    }

    int cardCount(int row) {
        return shelves.get(row).items.size();
    }

    /** The item at the cursor, or null when there is none. */
    ShelfAdapter.Item itemAt(Cursor at) {
        if (at == null || at.row < 0 || at.row >= shelves.size()) return null;
        List<ShelfAdapter.Item> items = shelves.get(at.row).items;
        return at.card >= 0 && at.card < items.size() ? items.get(at.card) : null;
    }

    /** The stable id of the card at the cursor, or null. */
    String keyAt(Cursor at) {
        ShelfAdapter.Item item = itemAt(at);
        return item == null ? null : item.key;
    }

    /** The first card of the first shelf, or null when there is none. */
    Cursor firstCard() {
        for (int row = 0; row < shelves.size(); row++) if (!shelves.get(row).items.isEmpty()) return new Cursor(row, 0);
        return null;
    }

    /**
     * Where focus starts: the game that runs now (in Continue playing, else anywhere), otherwise the first card of the
     * first shelf.
     */
    Cursor initialFocus() {
        Cursor anywhere = null;
        for (int row = 0; row < shelves.size(); row++) {
            List<ShelfAdapter.Item> items = shelves.get(row).items;
            if (shelves.get(row).type == STAGE) continue;
            for (int card = 0; card < items.size(); card++) {
                HomeModel.GameCard game = items.get(card).game;
                if (game != null && game.badge == HomeModel.Badge.RUNNING) {
                    if (shelves.get(row).key.equals("shelf:continue")) return new Cursor(row, card);
                    if (anywhere == null) anywhere = new Cursor(row, card);
                }
            }
        }
        return anywhere != null ? anywhere : firstCard();
    }

    /** A game is on several shelves: this card on this shelf, else the first place it is, or null. */
    Cursor positionOfKey(String shelf, String key) {
        for (int row = 0; row < shelves.size(); row++) {
            if (!shelves.get(row).key.equals(shelf)) continue;
            List<ShelfAdapter.Item> items = shelves.get(row).items;
            for (int card = 0; card < items.size(); card++) {
                if (items.get(card).key.equals(key)) return new Cursor(row, card);
            }
        }
        return positionOfKey(key);
    }

    /** Every shelf starts at its first card again. */
    void forgetScroll() {
        scrolled.clear();
        for (ShelfHolder holder : attached) {
            if (holder.stage == null) holder.layout.scrollToPosition(0);
        }
    }

    /** Where the card with this stable id is, or null. */
    Cursor positionOfKey(String key) {
        for (int row = 0; row < shelves.size(); row++) {
            List<ShelfAdapter.Item> items = shelves.get(row).items;
            for (int card = 0; card < items.size(); card++) {
                if (items.get(card).key.equals(key)) return new Cursor(row, card);
            }
        }
        return null;
    }

    /** The card at or before the cursor on its shelf, else the shelf's first, else the nearest shelf's; null with no cards. */
    Cursor nearestCard(Cursor at) {
        if (shelves.isEmpty() || at == null) return firstCard();
        int row = Math.max(0, Math.min(at.row, shelves.size() - 1));
        int count = shelves.get(row).items.size();
        return count == 0 ? firstCard() : new Cursor(row, Math.max(0, Math.min(at.card, count - 1)));
    }

    /** The shelf and card that hold focus now, or null. */
    Cursor focusedCard(RecyclerView list) {
        View focused = list.getFocusedChild();
        if (focused == null) return null;
        RecyclerView.ViewHolder holder = list.getChildViewHolder(focused);
        if (!(holder instanceof ShelfHolder)) return null;
        ShelfHolder shelf = (ShelfHolder) holder;
        View card = shelf.cards == null ? null : shelf.cards.getFocusedChild();
        if (card == null) return null;
        int row = shelf.getBindingAdapterPosition();
        int at = shelf.cards.getChildAdapterPosition(card);
        return row < 0 || at < 0 ? null : new Cursor(row, at);
    }

    /** The card's view when its shelf and the card are laid out, else null. */
    View cardView(RecyclerView list, Cursor at) {
        if (at == null) return null;
        RecyclerView.ViewHolder holder = list.findViewHolderForAdapterPosition(at.row);
        if (!(holder instanceof ShelfHolder) || ((ShelfHolder) holder).cards == null) return null;
        RecyclerView.ViewHolder card = ((ShelfHolder) holder).cards.findViewHolderForAdapterPosition(at.card);
        return card == null ? null : card.itemView;
    }

    /** Brings the tapped card in "Your games" toward the horizontal middle of its shelf. */
    void centerYoursCard(View card) {
        if (card == null) return;
        for (ShelfHolder holder : attached) {
            if ("shelf:continue".equals(holder.key) && holder.cards != null && holder.cards.findContainingItemView(card) != null) {
                int dx = (card.getLeft() + card.getRight()) / 2 - holder.cards.getWidth() / 2;
                if (dx != 0) holder.cards.smoothScrollBy(dx, 0);
                return;
            }
        }
    }

    /** Returns the laid-out card view in "Your games" matching {@code key}, or null. */
    View yoursCardFor(String key) {
        if (key == null) return null;
        for (ShelfHolder holder : attached) {
            if ("shelf:continue".equals(holder.key) && holder.cards != null && holder.adapter != null) {
                int at = holder.adapter.positionOfKey(key);
                if (at >= 0) {
                    RecyclerView.ViewHolder vh = holder.cards.findViewHolderForAdapterPosition(at);
                    if (vh != null) return vh.itemView;
                }
            }
        }
        return null;
    }

    /** Brings the card in range of the layout when it is not laid out; ask again after the next layout. */
    void reveal(RecyclerView list, Cursor at) {
        if (at == null) return;
        RecyclerView.ViewHolder holder = list.findViewHolderForAdapterPosition(at.row);
        if (!(holder instanceof ShelfHolder)) {
            list.scrollToPosition(at.row);
            return;
        }
        if (((ShelfHolder) holder).cards != null) ((ShelfHolder) holder).cards.scrollToPosition(at.card);
    }

    // ---- Vertical moves: the card a key lands on in the shelf it moves to. ----

    /**
     * Up from a shelf's cards stops on its own heading, which opens all of its games, before it goes to the shelf above; Down goes
     * straight from cards to cards, and so does a held key in both directions.
     */
    @Override
    public View withinRow(RecyclerView rows, View row, View from, int direction) {
        RecyclerView.ViewHolder holder = rows.getChildViewHolder(row);
        if (!(holder instanceof ShelfHolder) || ((ShelfHolder) holder).stage != null) return null;
        ShelfHolder shelf = (ShelfHolder) holder;
        if (shelf.cards.findContainingItemView(from) != null) {
            return direction == View.FOCUS_UP && shelf.head.isFocusable() && !isFastTravel() ? shelf.head : null;
        }
        return direction == View.FOCUS_DOWN ? cardIn(shelf, from) : null;
    }

    @Override
    public View cardIn(RecyclerView rows, View row, View from) {
        RecyclerView.ViewHolder holder = rows.getChildViewHolder(row);
        if (!(holder instanceof ShelfHolder)) return null;
        ShelfHolder shelf = (ShelfHolder) holder;
        return shelf.stage != null ? shelf.stage.view.play() : cardIn(shelf, from);
    }

    private View cardIn(ShelfHolder shelf, View from) {
        if (shelf.adapter.getItemCount() == 0) return null;
        String key = remembered.get(shelf.key);
        if (key != null) {
            int at = shelf.adapter.positionOfKey(key);
            RecyclerView.ViewHolder card = at < 0 ? null : shelf.cards.findViewHolderForAdapterPosition(at);
            if (card != null) return card.itemView;
        }
        return nearestTo(shelf.cards, from);
    }

    /** Up from the first row: a TV's stage stands over the shelves, elsewhere it is the frame's bar. */
    @Override
    public View aboveFirst(RecyclerView rows, View row, View from) {
        return aboveFirst == null || rows.getChildAdapterPosition(row) != 0 ? null : aboveFirst.apply(from);
    }

    void setAboveFirst(Function<View, View> aboveFirst) {
        this.aboveFirst = aboveFirst;
    }

    /** The stage starts at the window's top, behind the bar; every other row under it, with room for its heading's ring. */
    @Override
    public int topOf(int position) {
        if (position == 0 && hasStageRow() || barFoot == 0) return 0;
        android.content.res.Resources res = env.context.getResources();
        return barFoot + res.getDimensionPixelSize(R.dimen.glass_ring_gap) + res.getDimensionPixelSize(R.dimen.glass_ring_width);
    }

    /** The first row at rest has the page's own start over it; a phone's top row leaves with the page. */
    @Override
    public int clearOf(int position) {
        return position == 0 || barFoot == 0 || metrics.phone() ? 0 : ShellFrame.fade(metrics);
    }

    /** A TV's shelf is as high as its list. Where larger type leaves the list less than that, the covers stay whole. */
    @Override
    public int cardFirst() {
        return television ? PageMetrics.ringReach(env.context) : -1;
    }

    /** The laid-out card whose centre is the closest across to {@code from}'s. */
    static View nearestTo(RecyclerView cards, View from) {
        int[] where = new int[2];
        from.getLocationInWindow(where);
        int centre = where[0] + from.getWidth() / 2;
        View best = null;
        int distance = Integer.MAX_VALUE;
        for (int i = 0; i < cards.getChildCount(); i++) {
            View card = cards.getChildAt(i);
            if (!card.isFocusable()) continue;
            card.getLocationInWindow(where);
            int d = Math.abs(where[0] + card.getWidth() / 2 - centre);
            if (d < distance) {
                distance = d;
                best = card;
            }
        }
        return best;
    }

    // ---- RecyclerView.Adapter ----

    @Override
    public int getItemCount() {
        return shelves.size();
    }

    @Override
    public int getItemViewType(int position) {
        int type = shelves.get(position).type;
        // Rows over each other have another layout than one.
        return type == STRIP && strip != null ? STRIP + strip.lines - 1 : type;
    }

    @Override
    public long getItemId(int position) {
        // The switch keeps focus while the games under it change.
        Shelf shelf = shelves.get(position);
        String key = shelf.type == STRIP ? "shelf:strip" : shelf.key;
        Long id = ids.get(key);
        if (id == null) {
            id = (long) ids.size() + 1;
            ids.put(key, id);
        }
        return id;
    }

    @NonNull
    @Override
    public ShelfHolder onCreateViewHolder(@NonNull ViewGroup parent, int type) {
        if (type == STAGE) {
            GameStage view = new GameStage(parent.getContext());
            view.setId(R.id.home_stage);
            view.setLayoutParams(new RecyclerView.LayoutParams(ViewGroup.LayoutParams.MATCH_PARENT, ViewGroup.LayoutParams.WRAP_CONTENT));
            place(view);
            if (artPage) setStageStrip(view.plugin.strip());
            return new ShelfHolder(view, new HomeStage(view, listener, () -> env.covers, env.hosts));
        }
        return new ShelfHolder(LayoutInflater.from(parent.getContext()).inflate(R.layout.console_shelf, parent, false), type >= STRIP);
    }

    @Override
    public void onBindViewHolder(@NonNull ShelfHolder holder, int position) {
        Shelf shelf = shelves.get(position);
        if (holder.stage != null) {
            stage = holder.stage;
            place(stage.view);
            holder.key = shelf.key;
            HomeModel.GameCard shown = hero.shown(heroKey);
            HomeModel.GameCard before = stage.game();
            stage.show(shown, true, before != null && !before.key.equals(shown.key));
            return;
        }
        // A holder that still shows this shelf (a refresh, a poll, a return from the game page) is where its user left it.
        // Only a holder that takes up a different shelf is put where that shelf was left.
        boolean moved = !shelf.key.equals(holder.key);
        if (moved) saveScroll(holder);
        holder.key = shelf.key;
        holder.itemView.setMinimumHeight(rowHeight);
        if (holder.strip != null) holder.place();
        holder.title.setText(shelf.title);
        holder.cards.setContentDescription(shelf.title);
        holder.adapter.setItems(shelf.key, shelf.items);
        if (holder.strip == null) {
            boolean first = position == 0 || shelves.get(position - 1).type == STAGE;
            boolean plain = showcase && (television || slim) && "shelf:continue".equals(shelf.key)
                    && position + 1 < shelves.size();
            boolean prevPlain = position > 0 && showcase && (television || slim)
                    && "shelf:continue".equals(shelves.get(position - 1).key);
            holder.bindHead(shelf, !plain && (first || prevPlain), plain);
        }
        if (!moved) return;
        int[] at = scrolled.get(shelf.key);
        if (at != null && at[0] < shelf.items.size()) holder.layout.scrollToPositionWithOffset(at[0], at[1]);
        else holder.layout.scrollToPositionWithOffset(0, 0);
    }

    @Override
    public void onViewRecycled(@NonNull ShelfHolder holder) {
        saveScroll(holder);
        holder.key = null;
    }

    @Override
    public void onViewAttachedToWindow(@NonNull ShelfHolder holder) {
        attached.add(holder);
    }

    @Override
    public void onViewDetachedFromWindow(@NonNull ShelfHolder holder) {
        saveScroll(holder);
        attached.remove(holder);
    }

    private void saveScroll(ShelfHolder holder) {
        // The stage stands by its game, not by a scroll offset.
        if (holder.key == null || holder.stage != null) return;
        int first = holder.layout.findFirstVisibleItemPosition();
        View view = first < 0 ? null : holder.layout.findViewByPosition(first);
        if (view == null) return;
        // The layout manager counts a card's margin as part of it: without it the shelf would come back a little further on each time.
        int margin = ((ViewGroup.MarginLayoutParams) view.getLayoutParams()).leftMargin;
        scrolled.put(holder.key, new int[]{first, view.getLeft() - margin - holder.cards.getPaddingLeft()});
    }

    /** Multiple rows under a fold use the same motion preference as a single shelf. */
    static final class FoldGrid extends androidx.recyclerview.widget.GridLayoutManager {
        private final java.util.function.BooleanSupplier fast;

        FoldGrid(android.content.Context context, int lines, java.util.function.BooleanSupplier fast) {
            super(context, lines, LinearLayoutManager.HORIZONTAL, false);
            this.fast = fast;
        }

        @Override public boolean requestChildRectangleOnScreen(RecyclerView parent, View child, android.graphics.Rect rect,
                                                               boolean immediate, boolean focusedChildVisible) {
            return super.requestChildRectangleOnScreen(parent, child, rect,
                    immediate || fast.getAsBoolean() || Motion.reduced(parent.getContext()), focusedChildVisible);
        }
    }

    final class ShelfHolder extends RecyclerView.ViewHolder {
        /** The stage; every other view of the holder is null then. */
        final HomeStage stage;
        final TextView title;
        final RecyclerView cards;
        final ShelfAdapter adapter;
        final LinearLayoutManager layout;
        /** The switch over the covers; null in an ordinary shelf. */
        final HomeStrip strip;
        final TextView count;
        final View more;
        final View head;
        final View view;
        String key;

        ShelfHolder(GameStage view, HomeStage stage) {
            super(view);
            this.stage = stage;
            title = null;
            cards = null;
            adapter = null;
            layout = null;
            count = null;
            more = null;
            head = null;
            strip = null;
            this.view = null;
        }

        ShelfHolder(View row, boolean oneRow) {
            super(row);
            stage = null;
            title = row.findViewById(R.id.shelf_title);
            cards = row.findViewById(R.id.shelf_cards);
            count = row.findViewById(R.id.shelf_count);
            more = row.findViewById(R.id.shelf_more);
            head = row.findViewById(R.id.shelf_head);
            view = row.findViewById(R.id.shelf_view);
            // The cover above stands where a ring around the button would be.
            ((com.limelight.ui.GlassIconButton) view).setRingInside();
            PluginLibrary.endHead(view);
            // Moving down into a shelf announces it by its name.
            title.setLabelFor(R.id.shelf_cards);
            adapter = new ShelfAdapter(env);
            layout = oneRow && ConsoleHomeAdapter.this.strip != null && ConsoleHomeAdapter.this.strip.lines > 1
                    ? new FoldGrid(row.getContext(), ConsoleHomeAdapter.this.strip.lines, ConsoleHomeAdapter.this::isFastTravel)
                    : new ShelfLayoutManager(row.getContext(), LinearLayoutManager.HORIZONTAL, () -> isFastTravel() || Motion.reduced(row.getContext()));
            layout.setRecycleChildrenOnDetach(true);
            layout.setItemPrefetchEnabled(true);
            cards.setLayoutManager(layout);
            // As Home's list: a finger leaves the keys' focus nowhere, never on a strip whose shelf would scroll under the tap.
            cards.setFocusableInTouchMode(false);
            int inset = row.getResources().getDimensionPixelSize(R.dimen.cover_inset);
            int margin = metrics.marginPx();
            cards.setPaddingRelative(margin - inset, 0, margin - inset, 0);
            // The heading's words stand on the page's margin, its target reaches past them.
            View line = row.findViewById(R.id.shelf_line);
            line.setPaddingRelative(margin - head.getPaddingStart(), 0, margin, 0);
            row.setPadding(0, 0, 0, metrics.px(BETWEEN_SHELVES_DP));
            cards.setAdapter(adapter);
            cards.setRecycledViewPool(pool);
            cards.setItemAnimator(null);
            cards.setItemViewCacheSize(4);
            // In Showcase, swiping through Your games on touch does not change the game on top; only a tap does.
            if (turns && !showcase) cards.addOnScrollListener(new Swiped());
            strip = oneRow ? HomeStrip.in((ViewGroup) row) : null;
            if (strip == null) return;
            strip.fill(metrics);
            ((ViewGroup) row).addView(strip, 0);
            line.setVisibility(View.GONE);
            row.setPadding(0, 0, 0, 0);
        }

        /** The one row of an artwork page: the switch over it where Play's line has no room for it, and as many lines as half a screen holds. */
        void place() {
            PluginPlace.Strip at = ConsoleHomeAdapter.this.strip;
            boolean own = at != null && at.line > 0;
            strip.show(own);
            if (own) bind(strip);
            itemView.setPadding(0, television ? metrics.px(PluginStage.OVER_COVERS_DP) : 0, 0, 0);
            if (at == null) return;
            int gap = 2 * itemView.getResources().getDimensionPixelSize(R.dimen.cover_inset);
            int high = at.lines > 1 ? at.lines * (at.high + gap) : ViewGroup.LayoutParams.WRAP_CONTENT;
            if (cards.getLayoutParams().height == high) return;
            cards.getLayoutParams().height = high;
            cards.requestLayout();
        }

        /** The covers in sight say again which of them the page names. */
        void mark() {
            for (int i = 0; i < cards.getChildCount(); i++) {
                View card = cards.getChildAt(i);
                ShelfAdapter.Item item = adapter.itemAt(cards.getChildAdapterPosition(card));
                if (item != null && card instanceof com.limelight.ui.CoverCard) ((com.limelight.ui.CoverCard) card).setNamed(item.key.equals(env.named));
            }
        }

        /** A finger moves a shelf, not the focus: the game it brings to the shelf's start is the one the player is at. */
        private final class Swiped extends RecyclerView.OnScrollListener {
            private boolean dragged;

            @Override
            public void onScrollStateChanged(@NonNull RecyclerView list, int state) {
                if (state == RecyclerView.SCROLL_STATE_DRAGGING) dragged = true;
                if (state != RecyclerView.SCROLL_STATE_IDLE || !dragged) return;
                dragged = false;
                ShelfAdapter.Item item = adapter.itemAt(atStart(list));
                if (item != null && item.game != null) turn(item.game);
            }

            /** The first whole cover, or where a phone has room for less than two the one nearest to the start. */
            private int atStart(RecyclerView list) {
                int whole = layout.findFirstCompletelyVisibleItemPosition(), first = layout.findFirstVisibleItemPosition();
                View card = whole >= 0 ? null : layout.findViewByPosition(first);
                if (card == null) return whole;
                int start = layout.getLayoutDirection() == View.LAYOUT_DIRECTION_RTL ? list.getWidth() - list.getPaddingRight() - card.getRight()
                        : card.getLeft() - list.getPaddingLeft();
                return -start > card.getWidth() / 2 ? first + 1 : first;
            }
        }

        /** The heading: its count, the chevron when it opens all of its games, and at the first one how Home is laid out. */
        void bindHead(Shelf shelf, boolean showView, boolean plain) {
            if (plain) {
                count.setVisibility(View.GONE);
                more.setVisibility(View.GONE);
                head.setFocusable(false);
                head.setClickable(false);
                head.setOnClickListener(null);
                head.setContentDescription(null);
                view.setId(R.id.shelf_view);
                view.setVisibility(View.GONE);
                view.setOnClickListener(null);
                return;
            }
            count.setText(shelf.count > 0 ? String.format(java.util.Locale.getDefault(), "%d", shelf.count) : null);
            count.setVisibility(shelf.count > 0 ? View.VISIBLE : View.GONE);
            boolean opens = shelf.filter != null;
            more.setVisibility(opens ? View.VISIBLE : View.GONE);
            head.setFocusable(opens);
            head.setOnClickListener(opens ? v -> listener.onAllGames(shelf.filter) : null);
            head.setClickable(opens);
            head.setContentDescription(!opens ? null : env.context.getResources().getQuantityString(R.plurals.console_all_tile_description,
                    shelf.count, shelf.title, shelf.count));
            view.setId(showView ? R.id.console_view : R.id.shelf_view);
            view.setVisibility(showView ? View.VISIBLE : View.GONE);
            view.setOnClickListener(showView ? listener::onView : null);
        }
    }
}

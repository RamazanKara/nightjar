package com.limelight.console;

import android.content.Context;
import android.os.SystemClock;
import android.view.LayoutInflater;
import android.view.View;
import android.view.ViewGroup;
import android.widget.TextView;

import androidx.annotation.NonNull;
import androidx.recyclerview.widget.RecyclerView;

import com.limelight.R;
import com.limelight.nvstream.http.ComputerDetails;
import com.limelight.ui.GlassForm;
import com.limelight.ui.PageMetrics;

import java.util.ArrayList;
import java.util.HashMap;
import java.util.List;
import java.util.Map;
import java.util.function.Function;

/**
 * Home as one grid or list: the stage of the game to continue on a phone and a handheld, then the library in parts, each under its
 * heading, as covers or as lines. Cards are focusable, so the D-pad and a controller move over them like over the library grid; ids
 * are stable, so a refresh keeps the focused card focused.
 */
final class ConsoleHomeListAdapter extends RecyclerView.Adapter<RecyclerView.ViewHolder> {
    static final int HEADER = 0;
    static final int COVER_GAME = 2;
    static final int HOST = 3;
    /** A library game as a line of the List layout: a small cover, the title, its store and when it was last played. */
    static final int LIST_GAME = 4;
    /** The game to continue, over everything else. */
    static final int STAGE = 5;
    /** The shelf a card tells the focus listener it is on: the grid is one. */
    private static final String GRID = "home-grid";

    private static final class Row {
        final int type;
        final String key;
        final CharSequence title;
        final int count;
        final HomeModel.GameCard game;
        final HomeModel.HostCard host;

        Row(int type, String key, CharSequence title, int count, HomeModel.GameCard game, HomeModel.HostCard host) {
            this.type = type;
            this.key = key;
            this.title = title;
            this.count = count;
            this.game = game;
            this.host = host;
        }

        /** A card, which takes focus; a heading and the stage are not one. */
        boolean card() {
            return type != HEADER && type != STAGE;
        }
    }

    private final Context context;
    private final ConsoleHomeAdapter.Listener listener;
    private final List<Row> rows = new ArrayList<>();
    private final Map<String, Long> ids = new HashMap<>();
    private final ShelfAdapter.Env env;
    private final PageMetrics metrics;
    /** The List layout: library games are lines instead of covers. */
    private boolean listLayout;
    /** The page starts with the stage; a TV's stands over the list. */
    private boolean withStage;
    private HomeHero hero;
    /** The stage turns to the game the player is at. */
    private final boolean turns;
    private String heroKey;
    private String heroLead;
    private HomeStage stage;
    private int stageLeft, stageTop, stageRight, barFoot, room;
    /** The stage while it stands in its own half of a folded screen instead of in the list, else null. */
    private HomeStage apart;
    /** The list's side padding, which the stage runs over. */
    private int listLeft, listRight;

    ConsoleHomeListAdapter(Context context, CoverLoaders covers, Function<String, ComputerDetails> hosts, ConsoleHomeAdapter.Listener listener) {
        this.context = context;
        this.listener = listener;
        metrics = PageMetrics.of(context);
        turns = HomeHero.follows(context);
        env = new ShelfAdapter.Env(context, covers, hosts, listener);
        if (turns) env.rest = this::turn;
        // A phone's grid stars a game at once on Menu, where a shelf and a TV open its options.
        env.menuStars = GlassForm.of(context) != GlassForm.TELEVISION;
        setHasStableIds(true);
    }

    /** Library games as lines (the List layout) or as covers. */
    void setListLayout(boolean lines) {
        if (lines != listLayout) {
            listLayout = lines;
            notifyDataSetChanged();
        }
    }

    /** Whether the page starts with the stage. */
    void setWithStage(boolean withStage) {
        this.withStage = withStage;
    }

    /** Where the stage stands under the frame's bar and inside the window's insets, in pixels. */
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

    /** The stage goes to its own half of a folded screen, or with null back to the start of the list. */
    void setApart(HomeStage apart) {
        if (this.apart == apart) return;
        this.apart = apart;
        stage = apart;
        boolean row = !rows.isEmpty() && rows.get(0).type == STAGE;
        if (row && apart != null) rows.remove(0);
        else if (!row && apart == null && withStage && hero != null) rows.add(0, front());
        showApart();
        notifyDataSetChanged();
    }

    private Row front() {
        return new Row(STAGE, "stage", null, 0, hero.shown(heroKey), null);
    }

    private void showApart() {
        if (apart == null) return;
        if (hero == null) apart.clear();
        else apart.show(hero.shown(heroKey), true, false);
    }

    /** What its PC says has changed: the stage in its own half is written again. False while it is a row of the list. */
    boolean refreshApart() {
        showApart();
        return apart != null;
    }

    /** Whether the list starts with the stage. */
    boolean hasStageRow() {
        return withStage && hero != null && apart == null;
    }

    /** The stage spans the window, also in a list that keeps its sides free. */
    static void runOver(View stage, int listLeft, int listRight) {
        ViewGroup.MarginLayoutParams params = (ViewGroup.MarginLayoutParams) stage.getLayoutParams();
        if (params.leftMargin == -listLeft && params.rightMargin == -listRight) return;
        params.leftMargin = -listLeft;
        params.rightMargin = -listRight;
        stage.setLayoutParams(params);
    }

    private void place(GameStage view) {
        runOver(view, listLeft, listRight);
        view.place(stageLeft, stageTop, stageRight, barFoot, 0);
        view.setRoom(room, 0);
    }

    /** The cover loaders exist once the app's client identity is known. */
    void setCovers(CoverLoaders covers) {
        env.covers = covers;
        notifyDataSetChanged();
    }

    /** A cover's width is its column's, the space to its neighbours included, and its height half again as much as what is left. */
    void setCardWidth(int px, int page, int nameLines) {
        int height = ShelfAdapter.coverHeight(context, !env.names, px);
        if (px == env.cardWidthPx && height == env.coverHeightPx && page == env.pageWidthPx && nameLines == env.nameLines) return;
        env.cardWidthPx = px;
        env.nameLines = nameLines;
        env.pageWidthPx = page;
        env.coverHeightPx = height;
        notifyDataSetChanged();
    }

    /** Who hears of every card that takes focus (a TV's stage). */
    void setFocusListener(ShelfAdapter.FocusListener listener) {
        env.focus = listener;
    }

    /** True while a key is held down along the cards, or the next one is a moment away from the last. */
    boolean isFastTravel() {
        return env.travel.isActive(SystemClock.uptimeMillis());
    }

    /** The stage turns to the game the player rests at. */
    void turn(HomeModel.GameCard game) {
        if (hero == null || !withStage || hero.shown(heroKey).key.equals(game.key)) return;
        hero.turn(game);
        heroKey = game.key;
        if (hasStageRow()) rows.set(0, front());
        if (stage != null) stage.show(game, true, true);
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

    /** A cover that was still loading has arrived: the stage's may be the one. */
    void onArt(com.limelight.nvstream.http.NvApp app) {
        if (stage != null && stage.game() != null && stage.game().appId == app.getAppId()) stage.refreshPicture();
    }

    void destroy() {
        if (stage != null && stage != apart) stage.destroy();
    }

    /** The item of the card at the position, or null for anything else. */
    ShelfAdapter.Item itemAt(int position) {
        if (position < 0 || position >= rows.size() || !rows.get(position).card()) return null;
        Row row = rows.get(position);
        return new ShelfAdapter.Item(row.key, row.game, row.host);
    }

    void submit(HomeModel model) {
        submit(model, HomeView.Group.NONE);
    }

    /**
     * By store or type: the library under a heading per part, each part whole, as the shelves have it; otherwise one Library part.
     */
    void submit(HomeModel model, HomeView.Group group) {
        rows.clear();
        hero = HomeHero.pick(model, group);
        if (hero != null) {
            String key = hero.shownAfterRefresh(heroKey, heroLead);
            if (turns) hero.turn(HomeHero.find(model, key));
            heroKey = hero.shown(key).key;
            heroLead = hero.games.get(0).key;
            if (hasStageRow()) rows.add(front());
        }
        showApart();
        com.limelight.ui.PluginContext plugin = com.limelight.ui.PluginContext.of(context);
        part("favourites", context.getString(R.string.console_section_favourites), model.favourites,
                plugin == null ? COVER_GAME : libraryType());
        if (plugin == null || !PluginLibrary.has(plugin.home.optJSONArray("rows"), "library")) {
            part("continue", context.getString(R.string.console_section_continue), model.continuePlaying, COVER_GAME);
        }
        if (group != HomeView.Group.NONE) {
            for (HomeModel.Row part : model.rows(group)) {
                part(part.key, ShelfAdapter.CardHolder.rowTitle(context, part).toString(), model.whole(part), libraryType());
            }
        } else {
            part("library", context.getString(R.string.console_section_library), model.library, libraryType());
        }
        // The PCs have a page of their own and the picker in the frame. They stand here only while they are all there is.
        if (!model.hosts.isEmpty() && rows.isEmpty()) {
            rows.add(new Row(HEADER, "header:hosts", context.getString(R.string.console_section_hosts), 0, null, null));
            for (HomeModel.HostCard card : model.hosts) {
                rows.add(new Row(HOST, "host:" + card.uuid, null, 0, null, card));
            }
        }
        notifyDataSetChanged();
    }

    private void part(String key, String title, List<HomeModel.GameCard> cards, int type) {
        if (cards.isEmpty()) return;
        rows.add(new Row(HEADER, "header:" + key, title, cards.size(), null, null));
        for (HomeModel.GameCard card : cards) rows.add(new Row(type, card.key, null, 0, card, null));
    }

    private int libraryType() {
        return listLayout ? LIST_GAME : COVER_GAME;
    }

    int viewTypeAt(int position) {
        return rows.get(position).type;
    }

    /** Position of the first card, or -1 when there is none. */
    int firstCard() {
        for (int i = 0; i < rows.size(); i++) {
            if (rows.get(i).card()) {
                return i;
            }
        }
        return -1;
    }

    /**
     * The heading of the section {@code position} belongs to, or {@code position} itself for a heading. A TV brings a
     * card in from its section's start, so the title above it stays on screen (nightjar#7).
     */
    int sectionStart(int position) {
        if (rows.isEmpty()) return position;
        int at = Math.max(0, Math.min(position, rows.size() - 1));
        for (int i = at; i >= 0; i--) {
            if (rows.get(i).type == HEADER) {
                return i;
            }
        }
        return at;
    }

    /** A place to bring a card in: the position the list starts at, and its top offset in pixels. */
    static final class Reveal {
        final int position;
        final int offset;

        Reveal(int position, int offset) {
            this.position = position;
            this.offset = offset;
        }
    }

    /**
     * Whether a card {@code rowsBelowHeading} rows under its section's heading stays on screen when the list starts at
     * the heading, in a viewport this tall: the heading takes its own height and every row above the card one card
     * row's. A height or viewport that is not measured yet answers no, so the card is brought in itself rather than
     * left past the screen where it cannot take focus.
     */
    static boolean titleKeepsCardOnScreen(int rowsBelowHeading, int headingHeight, int rowHeight, int viewport) {
        if (headingHeight <= 0 || rowHeight <= 0 || viewport <= 0) return false;
        return headingHeight + (long) rowsBelowHeading * rowHeight <= viewport;
    }

    /**
     * Where bringing {@code position} in starts the list: a phone goes to the card itself; a TV to its section's
     * heading while the card stays on screen under it (nightjar#7), else to the card under an empty heading's height,
     * where it can take focus. {@code rowsBelowHeading} is the card's row distance from the heading's row.
     */
    Reveal reveal(int position, int rowsBelowHeading, int headingHeight, int rowHeight, int viewport,
            boolean television) {
        if (!television) return new Reveal(position, 0);
        if (titleKeepsCardOnScreen(rowsBelowHeading, headingHeight, rowHeight, viewport)) {
            return new Reveal(sectionStart(position), 0);
        }
        return new Reveal(position, headingHeight);
    }

    /**
     * Where focus starts: the game that runs now, otherwise the first card.
     */
    int initialFocus() {
        int anywhere = -1;
        for (int i = 0; i < rows.size(); i++) {
            HomeModel.GameCard game = rows.get(i).game;
            if (anywhere < 0 && rows.get(i).card() && game != null && game.badge == HomeModel.Badge.RUNNING) anywhere = i;
        }
        return anywhere >= 0 ? anywhere : firstCard();
    }

    /** The stable id of the card at the position, or null for a header or out of range. */
    String keyAt(int position) {
        if (position < 0 || position >= rows.size() || !rows.get(position).card()) {
            return null;
        }
        return rows.get(position).key;
    }

    /** Position of the card with this stable id, or -1. */
    int positionOfKey(String key) {
        for (int i = 0; i < rows.size(); i++) {
            if (rows.get(i).card() && rows.get(i).key.equals(key)) {
                return i;
            }
        }
        return -1;
    }

    /** The nearest card at or before the position, else after it; -1 when there is none. */
    int nearestCard(int position) {
        for (int i = Math.min(position, rows.size() - 1); i >= 0; i--) {
            if (rows.get(i).card()) {
                return i;
            }
        }
        for (int i = Math.max(position, 0); i < rows.size(); i++) {
            if (rows.get(i).card()) {
                return i;
            }
        }
        return -1;
    }

    @Override
    public int getItemCount() {
        return rows.size();
    }

    @Override
    public int getItemViewType(int position) {
        return rows.get(position).type;
    }

    @Override
    public void onViewRecycled(@NonNull RecyclerView.ViewHolder holder) {
        if (holder instanceof ShelfAdapter.CardHolder) {
            ((ShelfAdapter.CardHolder) holder).releaseTile();
            ((ShelfAdapter.CardHolder) holder).clearMark();
        }
        super.onViewRecycled(holder);
    }

    @Override
    public long getItemId(int position) {
        String key = rows.get(position).key;
        Long id = ids.get(key);
        if (id == null) {
            id = (long) ids.size() + 1;
            ids.put(key, id);
        }
        return id;
    }

    @NonNull
    @Override
    public RecyclerView.ViewHolder onCreateViewHolder(@NonNull ViewGroup parent, int type) {
        LayoutInflater inflater = LayoutInflater.from(parent.getContext());
        switch (type) {
            case STAGE:
                GameStage view = new GameStage(parent.getContext());
                view.setId(R.id.home_stage);
                view.setLayoutParams(new RecyclerView.LayoutParams(ViewGroup.LayoutParams.MATCH_PARENT, ViewGroup.LayoutParams.WRAP_CONTENT));
                place(view);
                return new StageHolder(view);
            case HEADER:
                return new HeaderHolder(inflater.inflate(R.layout.console_section_header, parent, false));
            case LIST_GAME:
                return new ShelfAdapter.CardHolder(env, inflater.inflate(R.layout.console_card_line, parent, false), true);
            default:
                boolean cover = type == COVER_GAME;
                View card = inflater.inflate(cover ? R.layout.console_card_cover : R.layout.console_card_host, parent, false);
                // A card fills its column.
                ViewGroup.LayoutParams params = card.getLayoutParams();
                params.width = ViewGroup.LayoutParams.MATCH_PARENT;
                card.setLayoutParams(params);
                return new ShelfAdapter.CardHolder(env, card, cover);
        }
    }

    @Override
    public void onBindViewHolder(@NonNull RecyclerView.ViewHolder holder, int position) {
        Row row = rows.get(position);
        if (holder instanceof StageHolder) {
            stage = ((StageHolder) holder).stage;
            place(stage.view);
            HomeModel.GameCard before = stage.game();
            stage.show(row.game, true, before != null && !before.key.equals(row.game.key));
        } else if (holder instanceof HeaderHolder) {
            ((HeaderHolder) holder).bind(row, position == 0 || rows.get(position - 1).type == STAGE);
        } else {
            ShelfAdapter.CardHolder card = (ShelfAdapter.CardHolder) holder;
            ShelfAdapter.Item item = new ShelfAdapter.Item(row.key, row.game, row.host);
            if (row.game == null) card.bindHost(GRID, item);
            else if (row.type == LIST_GAME) card.bindLine(GRID, item);
            else card.bindGame(GRID, item);
        }
    }

    private final class StageHolder extends RecyclerView.ViewHolder {
        final HomeStage stage;

        StageHolder(GameStage view) {
            super(view);
            stage = new HomeStage(view, listener, () -> env.covers, env.hosts);
        }
    }

    /** A part's heading and count; at the end of the first one stands how Home is laid out. */
    private final class HeaderHolder extends RecyclerView.ViewHolder {
        final TextView title;
        final TextView count;
        final View view;
        private final int over = ((ViewGroup.MarginLayoutParams) itemView.getLayoutParams()).topMargin;
        /** On a TV a look's heading stands under the stage as a shelf's does, and a later one a little nearer: the rows after them need that room over the button hints. */
        private final boolean close = GlassForm.of(context) == GlassForm.TELEVISION && com.limelight.ui.PluginContext.of(context) != null;

        HeaderHolder(View line) {
            super(line);
            title = line.findViewById(R.id.section_title);
            count = line.findViewById(R.id.section_count);
            view = line.findViewById(R.id.shelf_view);
            ((com.limelight.ui.GlassIconButton) view).setRingInside();
            PluginLibrary.endHead(view);
        }

        void bind(Row row, boolean first) {
            title.setText(row.title);
            count.setText(row.count > 0 ? String.format(java.util.Locale.getDefault(), "%d", row.count) : null);
            view.setId(first ? R.id.console_view : R.id.shelf_view);
            view.setVisibility(first ? View.VISIBLE : View.GONE);
            view.setOnClickListener(first ? listener::onView : null);
            ((ViewGroup.MarginLayoutParams) itemView.getLayoutParams()).topMargin = !close ? over : first ? 0 : over - metrics.px(6);
        }
    }

    /**
     * A List line under the title: the store, then when the game was last played ({@code lastPlayed} and {@code now}
     * in epoch seconds; 0 is the host's never played). Nothing about playing when no host says (null).
     */
    static String listLine(Context context, String store, Long lastPlayed, long now) {
        String played;
        if (lastPlayed == null || lastPlayed < 0) {
            played = null;
        } else if (lastPlayed == 0) {
            played = context.getString(R.string.console_list_not_played);
        } else {
            // Whole days since, as on the desktop.
            long days = Math.max(0, now - lastPlayed) / 86_400;
            played = days == 0 ? context.getString(R.string.console_list_played_today)
                    : days == 1 ? context.getString(R.string.console_list_played_yesterday)
                    : context.getResources().getQuantityString(R.plurals.console_list_played_days, (int) Math.min(days, Integer.MAX_VALUE), (int) Math.min(days, Integer.MAX_VALUE));
        }
        if (store == null || store.isEmpty()) return played == null ? "" : played;
        return played == null ? store : store + " · " + played;
    }
}

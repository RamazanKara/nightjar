package com.limelight.console;

import android.app.Activity;
import android.content.Context;
import android.content.res.Configuration;
import android.view.KeyEvent;
import android.view.View;
import android.view.ViewGroup;
import android.view.ViewParent;

import androidx.recyclerview.widget.GridLayoutManager;
import androidx.recyclerview.widget.LinearLayoutManager;
import androidx.recyclerview.widget.RecyclerView;

import com.limelight.R;
import com.limelight.ui.GlassForm;
import com.limelight.ui.InputSource;
import com.limelight.ui.Motion;
import com.limelight.ui.PageMetrics;
import com.limelight.ui.ShellBar;
import com.limelight.ui.ShellFrame;
import com.limelight.ui.StreamMenuHint;

import java.util.ArrayList;
import java.util.List;
import java.util.function.BooleanSupplier;

/**
 * List surface, ambience wiring, column sizing and D-pad focus preservation for {@link ConsoleHomeActivity}.
 * Reads the activity's live adapter, shelves, ambience and focus state on every call so test hooks stay in sync.
 */
final class HomeFocusManager {
    private static final int FOCUS_TRIES = 8;

    interface Host {
        Activity activity();
        RecyclerView list();
        GridLayoutManager grid();
        void setGrid(GridLayoutManager grid);
        ConsoleHomeListAdapter adapter();
        void setAdapter(ConsoleHomeListAdapter adapter);
        ConsoleHomeAdapter shelves();
        void setShelves(ConsoleHomeAdapter shelves);
        HomeAmbience ambience();
        void setAmbience(HomeAmbience ambience);
        HomeHints hints();
        void setHints(HomeHints hints);
        HomeChrome chrome();
        HomeView view();
        HostFeed feed();
        CoverLoaders covers();
        boolean isTelevision();
        boolean isFocusPending();
        void setFocusPending(boolean pending);
        boolean isAtStart();
        void onInput(InputSource source, int vendor);
    }

    private final Host host;
    private int columns = 2;
    private int lastWidthPx;
    private int modelVersion;
    private ConsoleHomeAdapter.Listener listener;
    /** The page's height under the bar, in pixels, and what it holds. */
    private int room;
    /** Where the list's first free row starts under the bar. */
    private int listTop;
    private PluginPlace.Part part = PluginPlace.Part.WHOLE;
    /** Where a stage outside the list stands. */
    private StageAt outside = StageAt.ABOVE;
    /** The game card key left in Showcase's "Your games" shelf when moving Down into "All games". */
    private String leftShelfKey;
    /** Last card focused in a grid before moving Up to Stage Play, so Down returns to it. */
    private String gridBeforeStage;

    /** Where the stage of the game to continue stands, seen from the games. Whatever asks which way leads from one to the other asks this. */
    enum StageAt {
        /** Nowhere: no game to continue, or something else has its place. */ NONE,
        /** It is the list's first row and scrolls with the games. */ FIRST_ROW,
        /** Over the list, which scrolls under it: on a TV, and in the upper half of a half-open screen. */ ABOVE,
        /** In the other half of a screen held like a book. */ BESIDE,
        /** Under the list, at the foot of a phone. */ FOOT
    }

    HomeFocusManager(Host host) {
        this.host = host;
    }

    void resetWidth() {
        lastWidthPx = 0;
    }

    /** A cover takes one column; the stage, headings and lines the whole row; a PC half of it, or all of a narrow one. */
    static int spanOf(int viewType, int columns) {
        switch (viewType) {
            case ConsoleHomeListAdapter.COVER_GAME:
                return 1;
            case ConsoleHomeListAdapter.HOST:
                return columns <= 3 ? columns : Math.max(2, columns / 2);
            default:
                return columns;
        }
    }

    /**
     * How wide a grid's card should be for a cover {@code scale} times a shelf's, the space to its neighbours included. Where names stand
     * under the covers, large type gets the next size up, at a shelf's width one long word would break. No cover grows past a large one:
     * a taller one and its focus ring would not fit a low window.
     */
    static int cardWidth(Context context, float scale) {
        PageMetrics metrics = PageMetrics.of(context);
        float large = HomeView.Size.LARGE.scale;
        if (metrics.form != GlassForm.TELEVISION && ShelfAdapter.largeType(context)) scale = Math.min(large, scale * large);
        return metrics.px(metrics.cover * scale) + 2 * context.getResources().getDimensionPixelSize(R.dimen.cover_inset);
    }

    /** As many columns as come closest to a shelf's covers at the chosen size, at least two. A cover fills its column. */
    static int columnsFor(int contentPx, int cardPx) {
        return Math.max(2, Math.round((float) contentPx / Math.max(1, cardPx)));
    }

    /** Wires the frame's Search to the search on this page. */
    HomeSearch setUpSearch(androidx.activity.ComponentActivity activity, ShelfAdapter.Env searchEnv,
                           java.util.function.Supplier<HomeModel> model, HomeDestinations destinations) {
        HomeSearch search = new HomeSearch(activity, searchEnv, model, () -> {
            host.ambience().setSearching(true);
            View empty = activity.findViewById(R.id.console_empty);
            if (empty.getVisibility() == View.VISIBLE) empty.setVisibility(View.INVISIBLE);
            if (host.hints() != null) host.hints().onFocus(null, null);
            host.chrome().fitSetupCard();
        }, () -> {
            host.ambience().setSearching(false);
            View empty = activity.findViewById(R.id.console_empty);
            if (empty.getVisibility() == View.INVISIBLE) {
                empty.setVisibility(View.VISIBLE);
                host.list().setVisibility(View.INVISIBLE);
            }
            host.chrome().fitSetupCard();
        });
        host.chrome().setSearch(search);
        activity.findViewById(R.id.home_search).setOnClickListener(v -> {
            destinations.searchGames();
            search.open(v);
        });
        return search;
    }

    void setUpGrid(ConsoleHomeAdapter.Listener listener) {
        this.listener = listener;
        Activity activity = host.activity();
        RecyclerView list = host.list();
        GridLayoutManager grid = new HomeGridLayoutManager(activity, columns, position -> {
            int first = host.adapter().firstCard();
            return first >= 0 && first < position;
        }, position -> position < host.adapter().getItemCount()
                && host.adapter().viewTypeAt(position) == ConsoleHomeListAdapter.HEADER,
                position -> host.adapter().keyAt(position), key -> host.adapter().positionOfKey(key));
        grid.setSpanSizeLookup(new GridLayoutManager.SpanSizeLookup() {
            @Override
            public int getSpanSize(int position) {
                return spanOf(host.adapter().viewTypeAt(position), columns);
            }
        });
        host.setGrid(grid);
        list.setLayoutManager(grid);
        list.setItemAnimator(null);
        // A TV's covers would touch the next row's, which drew over the foot of the focus ring, and elsewhere what stands under a cover
        // would. The list ends with its last row: more under that is a way to scroll no key goes.
        list.addItemDecoration(new RecyclerView.ItemDecoration() {
            private final int between = PageMetrics.of(activity).px(AllGamesFrame.BETWEEN_ROWS_DP);

            @Override public void getItemOffsets(android.graphics.Rect out, View view, RecyclerView parent, RecyclerView.State state) {
                int at = parent.getChildAdapterPosition(view);
                if (at < 0) return;
                if (host.adapter().viewTypeAt(at) == ConsoleHomeListAdapter.COVER_GAME
                        && !((HomeGridLayoutManager) grid).inLastRow(at)) out.bottom = between;
                // On TV in Showcase, push "All games" below the viewport while "Your games" is at the top so no half-cut covers peek in.
                if (host.isTelevision() && host.adapter().showcase && at == host.adapter().firstHeaderAfterShelf()) {
                    int shelfH = host.adapter().yoursShelfHeight();
                    int viewport = parent.getHeight() - parent.getPaddingTop() - parent.getPaddingBottom();
                    if (shelfH > 0 && viewport > shelfH) out.top = viewport - shelfH;
                }
            }
        });
        list.addOnLayoutChangeListener((v, l, t, r, b, ol, ot, or, ob) -> fitColumns(r - l));
        ConsoleHomeListAdapter adapter = new ConsoleHomeListAdapter(list.getContext(), null, host.feed()::host, listener);
        adapter.setListLayout(host.view().layout == HomeView.Layout.LIST);
        adapter.setWithStage(!host.isTelevision());
        if (adapter.showcase) {
            ((HomeGridLayoutManager) grid).setShelfHandoff(new HomeGridLayoutManager.ShelfHandoff() {
                @Override public boolean isShelf(int position) {
                    return position >= 0 && position < adapter.getItemCount()
                            && adapter.viewTypeAt(position) == ConsoleHomeListAdapter.SHELF;
                }

                @Override public boolean stageBeside() {
                    return stageAt() == StageAt.BESIDE;
                }

                @Override public View downFromShelf(RecyclerView rv, View focused, int shelfPos) {
                    // Remember the card in Your games that we left, and jump to the matching column in the first row of All games.
                    ShelfAdapter.Item focusedItem = adapter.focusedShelfItem();
                    if (focusedItem != null) leftShelfKey = focusedItem.key;
                    int firstCard = -1;
                    for (int i = shelfPos + 1; i < adapter.getItemCount(); i++) {
                        int t = adapter.viewTypeAt(i);
                        if (t == ConsoleHomeListAdapter.COVER_GAME || t == ConsoleHomeListAdapter.LIST_GAME) {
                            firstCard = i;
                            break;
                        }
                    }
                    if (firstCard < 0) return null;
                    int col = 0;
                    if (adapter.viewTypeAt(firstCard) == ConsoleHomeListAdapter.COVER_GAME && columns > 1) {
                        int[] cardLoc = new int[2], listLoc = new int[2];
                        focused.getLocationInWindow(cardLoc);
                        rv.getLocationInWindow(listLoc);
                        int contentWidth = Math.max(1, rv.getWidth() - rv.getPaddingLeft() - rv.getPaddingRight());
                        int centerX = cardLoc[0] + focused.getWidth() / 2 - (listLoc[0] + rv.getPaddingLeft());
                        col = Math.max(0, Math.min(columns - 1, centerX * columns / contentWidth));
                    }
                    int targetPos = firstCard;
                    for (int c = 0; c < col && firstCard + c + 1 < adapter.getItemCount(); c++) {
                        int nextType = adapter.viewTypeAt(firstCard + c + 1);
                        if (nextType != ConsoleHomeListAdapter.COVER_GAME) break;
                        targetPos = firstCard + c + 1;
                    }
                    View target = grid.findViewByPosition(targetPos);
                    if (target != null) return target;
                    // On TV, All games sits below the viewport until scrolled into view.
                    int headerPos = adapter.firstHeaderAfterShelf();
                    grid.scrollToPositionWithOffset(headerPos >= 0 ? headerPos : targetPos, 0);
                    final int focusPos = targetPos;
                    rv.post(() -> {
                        View laid = grid.findViewByPosition(focusPos);
                        if (laid != null) laid.requestFocus();
                    });
                    return focused;
                }

                @Override public View upFromGrid(RecyclerView rv, View focused, int position, boolean onHeader) {
                    int shelfPos = adapter.shelfPosition();
                    if (shelfPos < 0) return null;
                    int headerAfterShelf = adapter.firstHeaderAfterShelf();
                    if (headerAfterShelf < 0) return null;
                    // Only intercept Up from the header right after Your games or the first row immediately under it.
                    if (onHeader) {
                        if (position != headerAfterShelf) return null;
                    } else {
                        int rowStart = position;
                        GridLayoutManager.SpanSizeLookup spans = grid.getSpanSizeLookup();
                        int rowIdx = spans.getSpanGroupIndex(position, columns);
                        while (rowStart > 0 && spans.getSpanGroupIndex(rowStart - 1, columns) == rowIdx) rowStart--;
                        if (rowStart - 1 != headerAfterShelf) return null;
                        // If the focused card is horizontally under the clickable "All games" heading, stop on the heading first
                        // (on TV never trap on the View button).
                        View headerRow = grid.findViewByPosition(headerAfterShelf);
                        if (headerRow != null) {
                            View titleWrap = (View) headerRow.findViewById(R.id.section_title).getParent();
                            if (titleWrap.isFocusable()) {
                                int[] cardLoc = new int[2], headLoc = new int[2];
                                focused.getLocationInWindow(cardLoc);
                                titleWrap.getLocationInWindow(headLoc);
                                int cardLeft = cardLoc[0], cardRight = cardLeft + focused.getWidth();
                                int headLeft = headLoc[0], headRight = headLeft + titleWrap.getWidth();
                                if (cardLeft < headRight && cardRight > headLeft) return titleWrap;
                            }
                        }
                    }
                    // Return to the remembered card in Your games, or fall back to its first card if missing or scrolled by touch/mouse.
                    View target = adapter.yoursFocusTarget(leftShelfKey);
                    if (target != null) return target;
                    grid.scrollToPositionWithOffset(shelfPos, 0);
                    rv.post(() -> {
                        View back = adapter.yoursFocusTarget(leftShelfKey);
                        if (back != null) back.requestFocus();
                    });
                    return focused;
                }
            });
        }
        host.setAdapter(adapter);
        list.setAdapter(adapter);
    }

    /** Where the stage stands behind the frame's bar. It spans the window, also in a list that keeps its sides free. */
    void placeStage(int left, int windowTop, int right, int barFoot, int room, int listLeft, int listRight) {
        listTop = barFoot;
        if (host.shelves() != null) {
            host.shelves().placeStage(left, windowTop, right, barFoot, room, listLeft, listRight);
            return;
        }
        host.adapter().placeStage(left, windowTop, right, barFoot, room, listLeft, listRight);
        PageMetrics metrics = PageMetrics.of(host.activity());
        ((HomeGridLayoutManager) host.grid()).setBarFoot(barFoot, metrics.phone() ? 0 : ShellFrame.fade(metrics));
    }

    /** The games have {@code content} by {@code room} pixels between the page's margins and bars: a look's covers are made for them. */
    void placeLibrary(int content, int room, PluginPlace.Part part) {
        if (room != this.room || part != this.part) lastWidthPx = 0;
        this.room = room;
        this.part = part;
        Activity activity = host.activity();
        com.limelight.ui.PluginContext look = com.limelight.ui.PluginContext.of(host.list().getContext());
        if (look == null || content <= 0) return;
        if (oneRow()) {
            int gap = 2 * activity.getResources().getDimensionPixelSize(R.dimen.cover_inset);
            PluginPlace.Strip strip = PluginPlace.of(look, false, content, room, HomeHints.overLine(PageMetrics.of(activity)),
                    host.view().coverScale(activity), part).strip;
            int columns = (content + gap) / (strip.cover + gap);
            int spare = content + gap - columns * (strip.cover + gap);
            host.shelves().setStrip(strip, columns * strip.lines, spare < columns ? spare : 0);
            return;
        }
        int overHints = host.isTelevision() ? 0 : HomeHints.overLine(PageMetrics.of(activity));
        if (host.shelves() == null) {
            if (host.adapter() != null && host.adapter().showcase) {
                PluginPlace place = PluginPlace.of(look, false, content, room, overHints, host.view().coverScale(activity), part);
                int inset = activity.getResources().getDimensionPixelSize(R.dimen.cover_inset);
                int cols = place.columns;
                int slot = place.shelf + 2 * inset;
                // On a low sideways handheld with controller hints, shrink wide covers if needed so the first row fits above hints
                // without scrolling the stage title under the top bar.
                if (place.slim && overHints > 0) {
                    PageMetrics m = PageMetrics.of(activity);
                    int availCover = room - overHints - m.px(204);
                    while (cols < 6 && availCover > 0 && (slot - 2 * inset) * 9 / 16 > availCover) {
                        cols++;
                        slot = (content + 2 * inset) / cols;
                    }
                }
                int spare = content + 2 * inset - cols * slot;
                host.adapter().setShelfMetrics(slot, place.names, spare > 0 && spare < cols ? spare : 0,
                        host.isTelevision() || place.slim);
            }
            fitColumns(host.list().getWidth());
            return;
        }
        PluginPlace place = PluginPlace.of(look, false, content, room, overHints, host.view().coverScale(activity), part);
        int inset = activity.getResources().getDimensionPixelSize(R.dimen.cover_inset);
        int cols = place.columns;
        int slot = place.shelf + 2 * inset;
        if (place.slim && overHints > 0) {
            PageMetrics m = PageMetrics.of(activity);
            int availCover = room - overHints - m.px(204);
            while (cols < 6 && availCover > 0 && (slot - 2 * inset) * 9 / 16 > availCover) {
                cols++;
                slot = (content + 2 * inset) / cols;
            }
        }
        // Whole columns end at the margin: the pixels that rounding left over go to the first covers. A narrow page's shelf runs on.
        int spare = content + 2 * inset - cols * slot;
        host.shelves().setSlim(place.slim);
        host.shelves().setCardWidth(slot, place.names, spare > 0 && spare < cols ? spare : 0);
    }

    /** The stage stands outside the list ({@code view}): in a half of its own or at the foot. Null puts it back into the list. */
    HomeStage setApart(GameStage view) {
        HomeStage stage = view == null ? null : new HomeStage(view, listener, host::covers, host.feed()::host);
        if (host.shelves() != null) host.shelves().setApart(stage);
        else host.adapter().setApart(stage);
        return stage;
    }

    /** Whether the grid adapter currently shows Showcase's "Your games" horizontal shelf. */
    boolean adapterHasYours() {
        return host.adapter() != null && host.adapter().shelfPosition() >= 0;
    }

    /** Whether the games are one row under a stage whose artwork is the page. */
    boolean oneRow() {
        return host.shelves() != null && host.shelves().oneRow();
    }

    void setOutside(StageAt outside) {
        this.outside = outside;
    }

    StageAt stageAt() {
        return hasStageRow() ? StageAt.FIRST_ROW : stagePlay() == null ? StageAt.NONE : outside;
    }

    /** The card over the list comes between the stage and the games. A TV has it on the stage itself. */
    boolean isCardUnderStage() {
        StageAt at = stageAt();
        return at == StageAt.FIRST_ROW || at == StageAt.ABOVE && !host.isTelevision();
    }

    /** A PC is being asked or has answered: the stage's button says so, with the same games on the page. */
    void refreshStage() {
        if (host.shelves() != null && host.shelves().refreshApart() || host.adapter() != null && host.adapter().refreshApart()) return;
        if (host.shelves() != null && host.shelves().heroItem() != null) host.shelves().notifyItemChanged(0);
        else if (host.adapter() != null && host.adapter().heroItem() != null) host.adapter().notifyItemChanged(0);
        else if (host.ambience() != null) host.ambience().refresh();
    }

    /** A cover that was still loading has arrived: the stage's may be the one. */
    void onArt(com.limelight.nvstream.http.NvApp app) {
        if (host.ambience() != null) host.ambience().onArt(app);
        if (host.shelves() != null) host.shelves().onArt(app);
        if (host.adapter() != null) host.adapter().onArt(app);
    }

    /** Whether the list starts with the stage now. */
    boolean hasStageRow() {
        return host.shelves() != null ? host.shelves().hasStageRow() : host.adapter() != null && host.adapter().hasStageRow();
    }

    /** Whether focus currently sits inside the first-row stage while that row is still on screen. */
    boolean stageRowFocused() {
        RecyclerView list = host.list();
        if (!hasStageRow() || list == null) return false;
        View focused = list.getFocusedChild();
        return focused != null && list.getChildAdapterPosition(focused) == 0 && focused.getBottom() > 0;
    }

    /** A TV's list has this height: one shelf at a time fills it. */
    void setShelfHeight(int pixels) {
        RecyclerView list = host.list();
        if (host.shelves() != null) host.shelves().setRowHeight(pixels - list.getPaddingTop() - list.getPaddingBottom());
    }

    /** The shelves: a vertical list of rows that snaps the focused row to the top and returns to each row's last card. */
    void setUpShelves(ConsoleHomeAdapter.Listener listener) {
        this.listener = listener;
        Activity activity = host.activity();
        RecyclerView list = host.list();
        ConsoleHomeAdapter shelves = new ConsoleHomeAdapter(list.getContext(), null, host.feed()::host, listener);
        host.setShelves(shelves);
        ShelfLayoutManager rows = new ShelfLayoutManager(activity, LinearLayoutManager.VERTICAL,
                () -> host.shelves().isFastTravel() || Motion.reduced(activity));
        rows.setRowFocus(shelves);
        shelves.setAboveFirst(from -> stageAt() == StageAt.ABOVE ? stagePlay() : topRow(from));
        list.setLayoutManager(rows);
        list.setItemAnimator(null);
        list.setItemViewCacheSize(2);
        shelves.setGroup(host.view().group);
        shelves.setCardScale(host.view().coverScale(activity));
        shelves.setTelevision(host.isTelevision());
        shelves.setWithStage(!host.isTelevision());
        list.setAdapter(shelves);
    }

    void setUpAmbience(ConsoleHomeAdapter.Listener listener) {
        Activity activity = host.activity();
        RecyclerView list = host.list();
        BooleanSupplier fast = () -> host.shelves() != null
                ? host.shelves().isFastTravel() : host.adapter().isFastTravel();
        // A TV's stage stands over the list and follows the keys; elsewhere it is the list's first row.
        GameStage fixed = host.isTelevision() ? activity.findViewById(R.id.home_stage) : null;
        if (fixed != null) fixed.setLow(host.view().lowStage(activity));
        java.util.function.Consumer<HomeModel.GameCard> turn = !HomeHero.follows(list.getContext()) ? null
                : game -> {
                    if (host.shelves() != null) host.shelves().turn(game);
                    else host.adapter().turn(game);
                };
        HomeAmbience ambience = new HomeAmbience(fixed == null ? null : new HomeStage(fixed, listener, host::covers, host.feed()::host), turn, fast);
        host.setAmbience(ambience);
        if (oneRow()) {
            ambience.setNamed(host.shelves()::named);
            if (fixed != null) {
                host.shelves().setStageStrip(fixed.plugin.strip());
                host.shelves().setOnChosen(ambience::refresh);
            }
        }
        InputSource start = InputSource.last() != null ? InputSource.last() : host.isTelevision()
                ? (StreamMenuHint.hasGamepad() ? InputSource.PAD : InputSource.REMOTE) : InputSource.NONE;
        // A phone has no room for the line, and its page says what its keys do.
        HomeHints hints = new HomeHints(activity, PageMetrics.of(activity).phone() ? null : activity.findViewById(R.id.home_hints), start);
        host.setHints(hints);
        ShelfAdapter.FocusListener focus = (shelf, item, card) -> {
            hints.onFocus(HomeAmbience.goWord(host.list().getContext(), item.host == null), activity.getString(R.string.console_hint_options));
            ambience.onCardFocus(shelf, item, card);
        };
        if (host.shelves() != null) {
            host.shelves().setFocusListener(focus);
        } else {
            host.adapter().setFocusListener(focus);
        }
        list.getViewTreeObserver().addOnTouchModeChangeListener(touch -> {
            if (touch || hints.source() != InputSource.NONE) return;
            host.onInput(InputSource.leavingTouch(StreamMenuHint.hasGamepad(),
                    activity.getResources().getConfiguration().keyboard == Configuration.KEYBOARD_QWERTY), 0);
        });
        // Focus on the frame has nothing for the hints to say, and the choice of the games is no game with options.
        list.getViewTreeObserver().addOnGlobalFocusChangeListener((before, now) -> {
            if (now == null || now.getParent() instanceof HomeStrip || !isInList(list, now) && (fixed == null || !fixed.hasFocus())) {
                hints.onFocus(null, null);
            }
        });
    }

    private static boolean isInList(RecyclerView list, View view) {
        for (ViewParent up = view.getParent(); up != null; up = up.getParent()) {
            if (up == list) return true;
        }
        return false;
    }

    private void fitColumns(int widthPx) {
        if (widthPx <= 0 || widthPx == lastWidthPx) {
            return;
        }
        lastWidthPx = widthPx;
        Activity activity = host.activity();
        RecyclerView list = host.list();
        int content = widthPx - list.getPaddingLeft() - list.getPaddingRight();
        int count = PluginLibrary.columns(host.list().getContext(), content, room, host.view().coverScale(activity), part);
        int nameLines = PluginLibrary.nameLines(host.list().getContext(), content, room, host.view().coverScale(activity), part);
        int columnWidth = content / count;
        list.post(() -> {
            if (count != columns) {
                columns = count;
                host.grid().setSpanCount(count);
                ShelfAdapter.keepRows(list, ConsoleHomeListAdapter.COVER_GAME, count);
            }
            host.adapter().setCardWidth(columnWidth, content, nameLines);
        });
    }

    /** The control of the page's top row straight above {@code from}. */
    private View topRow(View from) {
        return ShellBar.nearestInTopRow(host.activity(), from, R.id.home_search, R.id.home_split, R.id.home_pc);
    }

    /** The stage's Play, while the stage is on the page: a TV's stands over the list, elsewhere it is the list's first row. */
    private View stagePlay() {
        GameStage stage = host.activity().findViewById(R.id.home_stage);
        return stage != null && stage.isShown() && stage.play().isShown() ? stage.play() : null;
    }

    /** Focuses Play on the stage; false while no stage shows it. */
    private boolean trialFocused() {
        return host.activity() instanceof com.limelight.ui.NightjarActivity
                && ((com.limelight.ui.NightjarActivity) host.activity()).trialFocused();
    }

    /**
     * A look has the stage in a half of its own or at the foot, where a focus search from it or to it finds something else first: Down
     * from the stage goes to the first row of games instead of the button at its heading's end, and sideways out of the games never
     * to the destinations at the foot. From games over the stage it goes to Play, which a long list has far below. Up from the games
     * the stage is entered at Play, not at the button that happens to stand nearer. In a book each half leads up to the bar and sideways to the other one.
     */
    boolean steer(KeyEvent event) {
        RecyclerView list = host.list();
        int key = event.getKeyCode();
        boolean down = key == KeyEvent.KEYCODE_DPAD_DOWN, up = key == KeyEvent.KEYCODE_DPAD_UP;
        boolean left = key == KeyEvent.KEYCODE_DPAD_LEFT, right = key == KeyEvent.KEYCODE_DPAD_RIGHT;
        if (!down && !up && !left && !right || event.getAction() != KeyEvent.ACTION_DOWN || !event.hasNoModifiers()) return false;
        View focused = host.activity().getWindow().getDecorView().findFocus(), play = stagePlay();
        if (focused == null) return false;
        View stage = play == null ? null : host.activity().findViewById(R.id.home_stage);
        StageAt at = stageAt();
        boolean towardsEnd = right == (list.getLayoutDirection() == View.LAYOUT_DIRECTION_LTR);
        if (at == StageAt.BESIDE) {
            // Up and down the games of an artwork page go through the switch over them, sideways the halves lead to each other.
            if (oneRow() && (up || down) && walkStrip(focused, null, null, up, down, towardsEnd)) return true;
            // Each half has the bar over it. What stands higher or lower in the other one is not on the way, only sideways leads across
            // and down from the stage, as everywhere, to the games.
            boolean onStage = isUnder(stage, focused);
            if (!onStage && !isUnder(list, focused) || (left || right) && towardsEnd != onStage) return false;
            View next = focused.focusSearch(up ? View.FOCUS_UP : down ? View.FOCUS_DOWN : left ? View.FOCUS_LEFT : View.FOCUS_RIGHT);
            // A shelf's first game holds the focus there, which is as good as nothing further on this side.
            if (next != focused && isUnder(onStage ? stage : list, next)) return false;
            if (down && !onStage) return isUnder(stage, next);
            next = up ? topRow(focused) : onStage ? firstCard(list, stage, focused) : play;
            return next != null && next.requestFocus();
        }
        if (com.limelight.ui.PluginContext.of(list.getContext()) == null) return false;
        if (oneRow()) return walkStrip(focused, stage, play, up, down, towardsEnd);
        if (down) {
            if (stage == null) return false;
            if (!isUnder(stage, focused)) {
                // Down from a focusable section header above a grid returns to the remembered card if we came up from it.
                if (host.adapter() != null && gridBeforeStage != null && isUnder(list, focused)) {
                    View item = list.findContainingItemView(focused);
                    int pos = item == null ? RecyclerView.NO_POSITION : list.getChildAdapterPosition(item);
                    if (pos != RecyclerView.NO_POSITION && host.adapter().viewTypeAt(pos) == ConsoleHomeListAdapter.HEADER) {
                        int cardPos = host.adapter().positionOfKey(gridBeforeStage);
                        View remembered = cardPos >= 0 && list.getLayoutManager() != null
                                ? list.getLayoutManager().findViewByPosition(cardPos) : null;
                        if (remembered != null && remembered.isFocusable() && remembered.requestFocus(View.FOCUS_DOWN)) return true;
                    }
                }
                return false;
            }
            View next = focused.focusSearch(View.FOCUS_DOWN);
            // Under a stage at the foot are the destinations, under every other one the games.
            if (isUnder(stage, next) || at == StageAt.FOOT && !isUnder(list, next)) return false;
            if (host.adapter() != null && host.adapter().showcase && host.adapter().shelfPosition() >= 0) {
                View target = host.adapter().yoursFocusTarget(null);
                if (target != null && target.requestFocus(View.FOCUS_DOWN)) return true;
            }
            if (host.adapter() != null && gridBeforeStage != null) {
                int pos = host.adapter().positionOfKey(gridBeforeStage);
                View remembered = pos >= 0 && list.getLayoutManager() != null ? list.getLayoutManager().findViewByPosition(pos) : null;
                if (remembered != null && remembered.isFocusable() && remembered.requestFocus(View.FOCUS_DOWN)) return true;
            }
            if (isUnder(list, next) && next.findViewById(R.id.console_cover_frame) != null) return false;
            View card = firstCard(list, stage, focused);
            return card != null && card.requestFocus(View.FOCUS_DOWN);
        }
        if (up) {
            if (stage == null || isUnder(stage, focused) || !isUnder(list, focused)) return false;
            if (host.adapter() != null) {
                View item = list.findContainingItemView(focused);
                int pos = item == null ? RecyclerView.NO_POSITION : list.getChildAdapterPosition(item);
                String cardKey = pos == RecyclerView.NO_POSITION ? null : host.adapter().keyAt(pos);
                if (cardKey != null) gridBeforeStage = cardKey;
            }
            View next = focused.focusSearch(View.FOCUS_UP);
            return next != null && next != play && isUnder(stage, next) && play.requestFocus(View.FOCUS_UP);
        }
        if (!isUnder(list, focused) || isUnder(stage, focused) && !isUnder(list, stage)) return false;
        View next = focused.focusSearch(left ? View.FOCUS_LEFT : View.FOCUS_RIGHT);
        if (next == null || isUnder(stage, next)) return false;
        boolean toPlay = towardsEnd && at == StageAt.FOOT;
        if (isUnder(list, next) && (!toPlay || next.findViewById(R.id.console_cover_frame) != null)) return false;
        if (toPlay) play.requestFocus();
        return true;
    }

    /**
     * The keys between Play, the switch and the one row of games: up from the games to the switch where it stands over them, to Play where
     * it stands beside it, and from both on to the bar. What a focus search finds nearest is another button for each width.
     */
    private boolean walkStrip(View focused, View stage, View play, boolean up, boolean down, boolean towardsEnd) {
        ConsoleHomeAdapter shelves = host.shelves();
        HomeStrip strip = shelves.shownStrip();
        boolean onStrip = isUnder(strip, focused), beside = strip != null && isUnder(stage, strip);
        boolean onStage = !onStrip && isUnder(stage, focused), onCard = shelves.focusedCard(host.list()) != null;
        if (!onStrip && !onStage && !onCard) return false;
        View profile = stage == null ? null : stage.findViewById(R.id.hero_profile);
        boolean lower = profile != null && profile.isShown() && play != null && profile.getTop() >= play.getBottom();
        View over = lower ? profile : play != null ? play : topRow(focused), next;
        if (lower && onStage) {
            View more = lastAction(stage);
            boolean together = more != play && more.getTop() >= play.getBottom();
            boolean onLowerRow = focused == profile || (together && focused == more);
            if (onLowerRow && up) return play.requestFocus();
            if (!onLowerRow && down) return profile.requestFocus();
            if (!up && !down) {
                if (focused == profile) return !towardsEnd || !together || more.requestFocus();
                if (focused == more && !towardsEnd) return (together ? profile : play).requestFocus();
                if (focused == play && towardsEnd && together) return true;
            }
        }
        if (onCard) {
            // Sideways the row itself knows its next cover.
            if (!up && !down) return false;
            next = shelves.inColumn(focused, up);
            if (next == null && down) return false;
            if (next == null) next = strip != null && !beside ? strip.entry() : over;
        } else if (up) {
            next = onStrip && !beside ? over : topRow(focused);
        } else if (down) {
            if (onStrip || beside || strip == null || stage == null) return focusNamed();
            next = strip.entry();
        } else if (onStrip) {
            next = strip.beside(focused, towardsEnd);
            if (next == null && !towardsEnd && beside) next = lastAction(stage);
            if (next == null) return true;
        } else {
            if (!towardsEnd || focused != lastAction(stage)) return false;
            if (!beside) return true;
            next = strip.entry();
        }
        return next != null && next.requestFocus();
    }

    private static View lastAction(View stage) {
        View more = stage.findViewById(R.id.hero_more);
        return more != null && more.isShown() ? more : stage.findViewById(R.id.hero_play);
    }

    /** Down comes to the game the page names. */
    private boolean focusNamed() {
        ConsoleHomeAdapter shelves = host.shelves();
        // The stage may still be waiting for a quick run of key presses to end.
        ConsoleHomeAdapter.Cursor at = shelves.namedCard(host.ambience() == null ? null : host.ambience().current());
        if (at == null) return false;
        View card = shelves.cardView(host.list(), at);
        if (card != null) return card.requestFocus(View.FOCUS_DOWN);
        shelves.reveal(host.list(), at);
        restoreFocus(at, 0);
        return true;
    }

    private static boolean isUnder(View parent, View view) {
        for (View at = view; at != null && parent != null; at = at.getParent() instanceof View ? (View) at.getParent() : null) {
            if (at == parent) return true;
        }
        return false;
    }

    private static int[] at(View view) {
        int[] at = new int[2];
        view.getLocationInWindow(at);
        return at;
    }

    /** The card of the highest row in sight that stands closest under {@code from}. */
    private static View firstCard(RecyclerView list, View stage, View from) {
        List<View> frames = new ArrayList<>();
        frames(list, stage, frames);
        int middle = at(from)[0] + from.getWidth() / 2, top = Integer.MAX_VALUE, away = Integer.MAX_VALUE;
        View best = null;
        for (View frame : frames) {
            int[] at = at(frame);
            int off = Math.abs(at[0] + frame.getWidth() / 2 - middle);
            if (at[1] > top || at[1] == top && off >= away) continue;
            top = at[1];
            away = off;
            best = frame;
        }
        while (best != null && !best.isFocusable()) best = best.getParent() instanceof View ? (View) best.getParent() : null;
        return best;
    }

    private static void frames(View in, View without, List<View> into) {
        if (in == without || !in.isShown()) return;
        if (in.getId() == R.id.console_cover_frame) into.add(in);
        else if (in instanceof ViewGroup) for (int i = 0; i < ((ViewGroup) in).getChildCount(); i++) frames(((ViewGroup) in).getChildAt(i), without, into);
    }

    boolean focusPlay() {
        View play = stagePlay();
        return play != null && play.requestFocus();
    }

    /**
     * With a D-pad or controller something has focus from the start, so a press opens something: Play on the stage of the game to
     * continue, or on a TV without a game to resume the first cover.
     */
    void focusFirstCard(boolean emptyShown) {
        if (!host.isFocusPending() && !host.isAtStart()) {
            return;
        }
        if (emptyShown) {
            host.setFocusPending(false);
            LibraryRecovery recovery = host.activity().findViewById(R.id.library_recovery);
            recovery.firstAction().requestFocus();
            return;
        }
        RecyclerView list = host.list();
        HomeAmbience ambience = host.ambience();
        ConsoleHomeAdapter shelves = host.shelves();
        ConsoleHomeListAdapter adapter = host.adapter();
        ShelfAdapter.Item front = shelves != null ? shelves.heroItem() : adapter.heroItem();
        ShelfAdapter.Item start = front != null ? front
                : shelves != null ? shelves.itemAt(shelves.initialFocus())
                : adapter.showcase && adapter.firstYoursItem() != null ? adapter.firstYoursItem()
                : adapter.itemAt(adapter.initialFocus());
        if (start == null) {
            if (ambience != null) ambience.clear();
            return;
        }
        // Before the first key nothing has focus, but a TV's stage is not left blank: it shows the card the keys would start on.
        if (front == null && ambience != null && list.getFocusedChild() == null) ambience.refresh(start);
        if (list.isInTouchMode() || trialFocused()) return;
        host.setFocusPending(false);
        if (front != null || oneRow() && start.game != null || start.game != null && start.game.badge != HomeModel.Badge.NONE) {
            // The first post can beat the TV's stage frame or the layout of a handheld's stage row.
            list.post(new Runnable() {
                private final int version = modelVersion;
                private final boolean initial = host.isAtStart();
                private int attempts;

                @Override public void run() {
                    if (version != modelVersion || initial && !host.isAtStart()
                            || !list.isShown() || list.isInTouchMode() || trialFocused()) return;
                    if (focusPlay()) return;
                    if (initial && ++attempts < FOCUS_TRIES) list.postOnAnimation(this);
                    else host.setFocusPending(true);
                }
            });
        } else if (shelves != null) {
            restoreFocus(shelves.initialFocus(), 0);
        } else {
            list.post(() -> {
                if (host.adapter().showcase && host.adapter().shelfPosition() >= 0) {
                    View first = host.adapter().yoursFocusTarget(null);
                    if (first != null && first.requestFocus()) return;
                }
                // Asked again here: the hosts' answer may have changed the list since.
                int now = host.adapter().initialFocus();
                if (now < 0) return;
                RecyclerView.ViewHolder holder = list.findViewHolderForAdapterPosition(now);
                if (holder != null) {
                    holder.itemView.requestFocus();
                } else {
                    // A TV brings the card in under its section's title where that leaves the card on screen.
                    revealCard(now);
                    host.setFocusPending(true);
                }
            });
        }
    }

    /** Moves D-pad Down focus from the bar directly to the pairing banner, the card over the list, the empty page's action, Play or the first card. */
    boolean focusDownFromTopRow(View pairingBanner, View cardEntry, View empty) {
        if (pairingBanner != null && pairingBanner.getVisibility() == View.VISIBLE
                && pairingBanner.isFocusable() && pairingBanner.requestFocus()) {
            return true;
        }
        // Elsewhere the card comes after Play, or after the games.
        if (cardEntry != null && (stageAt() == StageAt.NONE || host.isTelevision()) && cardEntry.isFocusable() && cardEntry.requestFocus()) return true;
        if (empty != null && empty.getVisibility() == View.VISIBLE) {
            LibraryRecovery recovery = empty.findViewById(R.id.library_recovery);
            if (recovery.firstAction().requestFocus()) return true;
        }
        RecyclerView list = host.list();
        if (list == null || list.getVisibility() != View.VISIBLE) return false;
        View play = stagePlay();
        if (play != null && play.requestFocus()) return true;
        ConsoleHomeAdapter shelves = host.shelves();
        ConsoleHomeListAdapter adapter = host.adapter();
        if ((shelves != null ? shelves.heroItem() : adapter == null ? null : adapter.heroItem()) != null) {
            // The stage has scrolled away.
            list.scrollToPosition(0);
            list.post(() -> {
                View back = stagePlay();
                if (back != null) back.requestFocus();
            });
            return true;
        }
        if (shelves != null) {
            ConsoleHomeAdapter.Cursor first = shelves.initialFocus();
            if (first != null) {
                View card = shelves.cardView(list, first);
                if (card != null && card.requestFocus()) return true;
                String cardKey = shelves.keyAt(first);
                if (cardKey != null) {
                    shelves.reveal(list, first);
                    restoreFocus(shelves.rowKey(first.row), cardKey, 0);
                    return true;
                }
            }
        } else {
            int first = adapter != null ? adapter.initialFocus() : -1;
            if (first >= 0) {
                RecyclerView.ViewHolder holder = list.findViewHolderForAdapterPosition(first);
                if (holder != null && holder.itemView.requestFocus()) return true;
                revealCard(first);
                list.post(() -> {
                    RecyclerView.ViewHolder h = list.findViewHolderForAdapterPosition(first);
                    if (h != null) h.itemView.requestFocus();
                });
                return true;
            }
        }
        return false;
    }

    /**
     * Focuses the card once its shelf and it are laid out; a card out of range is brought in and asked for again. A place on the
     * list means nothing once the list has changed, so the card goes by its keys, and at the start it is whatever starts now.
     */
    void restoreFocus(ConsoleHomeAdapter.Cursor target, int attempt) {
        ConsoleHomeAdapter shelves = host.shelves();
        restoreFocus(shelves.rowKey(target.row), shelves.keyAt(target), attempt);
    }

    private void restoreFocus(String shelf, String key, int attempt) {
        RecyclerView list = host.list();
        list.post(() -> {
            ConsoleHomeAdapter shelves = host.shelves();
            ConsoleHomeAdapter.Cursor target = host.isAtStart() ? shelves.initialFocus() : shelves.positionOfKey(shelf, key);
            if (target == null || attempt >= FOCUS_TRIES) return;
            if (list.hasPendingAdapterUpdates()) {
                // The list is about to lay out what it was just given: a frame from now it knows its cards.
                list.postOnAnimation(() -> restoreFocus(shelf, key, attempt + 1));
                return;
            }
            View card = shelves.cardView(list, target);
            if (card != null) {
                if (!card.hasFocus()) {
                    card.requestFocus();
                } else if (host.ambience() != null) {
                    // The card kept focus through the refresh: its state may have changed, so the hero is written again.
                    host.ambience().refresh(shelves.itemAt(target));
                }
            } else {
                shelves.reveal(list, target);
                restoreFocus(shelf, key, attempt + 1);
            }
        });
    }

    /** Where somebody is on the page: the card that has the focus, else the first one in sight. */
    static final class Place {
        final String shelf, key;
        final boolean focused, play;

        Place(String shelf, String key, boolean focused, boolean play) {
            this.shelf = shelf;
            this.key = key;
            this.focused = focused;
            this.play = play;
        }
    }

    /** Null at the start of the page with nothing chosen. */
    Place place() {
        RecyclerView list = host.list();
        View play = stagePlay();
        if (play != null && play.isFocused()) return new Place(null, null, true, true);
        ConsoleHomeAdapter shelves = host.shelves();
        if (shelves != null) {
            ConsoleHomeAdapter.Cursor at = shelves.focusedCard(list);
            boolean focused = at != null;
            if (!focused && list.canScrollVertically(-1)) {
                for (int i = 0; i < list.getChildCount() && at == null; i++) {
                    View row = list.getChildAt(i);
                    int position = list.getChildAdapterPosition(row);
                    if (row.getTop() >= 0 && position >= 0 && shelves.cardCount(position) > 0) at = new ConsoleHomeAdapter.Cursor(position, 0);
                }
            }
            return at == null ? null : new Place(shelves.rowKey(at.row), shelves.keyAt(at), focused, false);
        }
        ConsoleHomeListAdapter adapter = host.adapter();
        ShelfAdapter.Item shelfItem = adapter.focusedShelfItem();
        if (shelfItem != null) return new Place(ConsoleHomeListAdapter.YOURS_SHELF, shelfItem.key, true, false);
        View card = list.getFocusedChild();
        String key = card == null ? null : adapter.keyAt(list.getChildAdapterPosition(card));
        if (key != null) return new Place(null, key, true, false);
        if (!list.canScrollVertically(-1)) return null;
        for (int i = 0; i < list.getChildCount(); i++) {
            View row = list.getChildAt(i);
            int position = list.getChildAdapterPosition(row);
            if (row.getTop() >= 0 && position >= 0 && adapter.keyAt(position) != null) return new Place(null, adapter.keyAt(position), false, false);
        }
        return null;
    }

    /** The new page of a folded, opened or turned screen shows the same place, and a key goes on from the same card. */
    void returnTo(Place place) {
        if (place == null) return;
        RecyclerView list = host.list();
        host.setFocusPending(false);
        // Before the first frame is drawn: the start of the page does not flash by.
        list.getViewTreeObserver().addOnPreDrawListener(new android.view.ViewTreeObserver.OnPreDrawListener() {
            @Override public boolean onPreDraw() {
                list.getViewTreeObserver().removeOnPreDrawListener(this);
                return !goTo(place);
            }
        });
    }

    /** True when the list has to be laid out again for it. */
    private boolean goTo(Place place) {
        if (place.play) {
            if (hasStageRow()) host.list().scrollToPosition(0);
            if (!focusPlay()) host.setFocusPending(true);
            return false;
        }
        ConsoleHomeAdapter shelves = host.shelves();
        if (shelves == null && ConsoleHomeListAdapter.YOURS_SHELF.equals(place.shelf)) {
            int shelfPos = host.adapter().shelfPosition();
            if (shelfPos < 0) {
                if (place.focused) host.setFocusPending(true);
                return false;
            }
            RecyclerView list = host.list();
            ((LinearLayoutManager) list.getLayoutManager()).scrollToPositionWithOffset(shelfPos, Math.max(0, listTop - list.getPaddingTop()));
            if (place.focused) {
                list.post(() -> {
                    View target = host.adapter().yoursFocusTarget(place.key);
                    if (target != null) target.requestFocus();
                });
            }
            return true;
        }
        ConsoleHomeAdapter.Cursor at = shelves == null ? null : shelves.positionOfKey(place.shelf, place.key);
        int row = shelves == null ? host.adapter().positionOfKey(place.key) : at == null ? -1 : at.row;
        if (row < 0) {
            // The game is gone: what has the focus at the start of a page gets it.
            if (place.focused) host.setFocusPending(true);
            return false;
        }
        RecyclerView list = host.list();
        ((LinearLayoutManager) list.getLayoutManager()).scrollToPositionWithOffset(row, Math.max(0, listTop - list.getPaddingTop()));
        if (place.focused && shelves != null) restoreFocus(place.shelf, place.key, 0);
        else if (place.focused) focusCard(place.key, FOCUS_TRIES);
        return true;
    }

    private void focusCard(String key, int tries) {
        RecyclerView list = host.list();
        int at = host.adapter().positionOfKey(key);
        RecyclerView.ViewHolder card = at < 0 ? null : list.findViewHolderForAdapterPosition(at);
        if (card != null) card.itemView.requestFocus();
        else if (at >= 0 && tries > 0) list.postOnAnimation(() -> focusCard(key, tries - 1));
    }

    /** Submits the model; when a card had focus, the same card (by its stable id) has it afterwards. */
    void submitKeepingFocus(HomeModel model) {
        modelVersion++;
        ConsoleHomeAdapter shelves = host.shelves();
        if (shelves == null) {
            submitGridKeepingFocus(model);
            return;
        }
        RecyclerView list = host.list();
        if (host.isAtStart()) {
            // Nobody chose anything yet: the shelves start over, and focusFirstCard places the start.
            shelves.forgetScroll();
            shelves.submit(model);
            list.scrollToPosition(0);
            return;
        }
        boolean stageFocused = stageRowFocused();
        ConsoleHomeAdapter.Cursor at = shelves.focusedCard(list);
        String key = shelves.keyAt(at);
        String shelf = at == null ? null : shelves.rowKey(at.row);
        shelves.submit(model);
        if (key == null) {
            if (stageFocused && shelves.hasStageRow()) list.scrollToPosition(0);
            // The TV stage lives outside the list. Play can keep focus across a stream or a quit,
            // so no card will bind the host's new status to the stage.
            if (host.isTelevision() && oneRow() && host.ambience() != null) {
                ConsoleHomeAdapter.Cursor named = shelves.namedCard(host.ambience().current());
                if (named != null) host.ambience().refresh(shelves.itemAt(named));
                else host.ambience().clear();
            }
            return;
        }
        // A card that left (an unstarred favourite) hands focus to its neighbour instead of dropping it.
        ConsoleHomeAdapter.Cursor target = shelves.positionOfKey(shelf, key);
        if (target == null) {
            target = shelves.nearestCard(at);
        }
        if (target == null) {
            return;
        }
        restoreFocus(target, 0);
    }

    private void submitGridKeepingFocus(HomeModel model) {
        RecyclerView list = host.list();
        ConsoleHomeListAdapter adapter = host.adapter();
        boolean stageFocused = stageRowFocused();
        ShelfAdapter.Item shelfFocused = adapter.focusedShelfItem();
        View focused = list.getFocusedChild();
        int at = focused == null ? -1 : list.getChildAdapterPosition(focused);
        String key = at < 0 ? null : adapter.keyAt(at);
        adapter.submit(model, host.view().group);
        if (host.isTelevision() && host.ambience() != null && host.ambience().current() != null) {
            HomeModel.GameCard refreshed = HomeHero.find(model, host.ambience().current());
            if (refreshed != null) host.ambience().refresh(new ShelfAdapter.Item(refreshed.key, refreshed, null));
        }
        if (shelfFocused != null) {
            final String shelfKey = shelfFocused.key;
            list.post(() -> {
                View target = adapter.yoursFocusTarget(shelfKey);
                if (target != null) {
                    if (!target.hasFocus()) target.requestFocus();
                } else {
                    list.post(() -> {
                        View later = adapter.yoursFocusTarget(shelfKey);
                        if (later != null && !later.hasFocus()) later.requestFocus();
                    });
                }
            });
            return;
        }
        if (key == null) {
            if (adapter.hasStageRow() && (host.isAtStart() || stageFocused)) list.scrollToPosition(0);
            return;
        }
        final String focusKey = key;
        final int focusAt = at;
        list.post(() -> {
            int position = resolveGridPosition(adapter, focusKey, focusAt);
            if (position < 0) {
                return;
            }
            RecyclerView.ViewHolder holder = list.findViewHolderForAdapterPosition(position);
            if (holder != null) {
                if (!holder.itemView.hasFocus()) {
                    holder.itemView.requestFocus();
                }
            } else {
                revealCard(position);
                list.post(() -> {
                    int latest = resolveGridPosition(adapter, focusKey, focusAt);
                    if (latest < 0) {
                        return;
                    }
                    RecyclerView.ViewHolder later = list.findViewHolderForAdapterPosition(latest);
                    if (later != null) {
                        later.itemView.requestFocus();
                    }
                });
            }
        });
    }

    private static int resolveGridPosition(ConsoleHomeListAdapter adapter, String key, int fallbackAt) {
        int count = adapter.getItemCount();
        if (count == 0) {
            return -1;
        }
        int position = adapter.positionOfKey(key);
        if (position < 0) {
            position = adapter.nearestCard(fallbackAt);
        }
        return position >= 0 && position < count ? position : -1;
    }

    /**
     * Brings the card at {@code position} in so it can take focus. On a TV its section's title shows above it while
     * that leaves the card on screen; a card further down a long section comes in itself under an empty title's
     * height, since from the title it would lie past the screen and never be laid out to take focus.
     */
    private void revealCard(int position) {
        if (position < 0 || position >= host.adapter().getItemCount()) {
            return;
        }
        ConsoleHomeListAdapter.Reveal reveal = revealFor(position);
        host.grid().scrollToPositionWithOffset(reveal.position, reveal.offset);
    }

    /** Where {@link #revealCard} starts the list for the card at {@code position}, from what the list has laid out. */
    ConsoleHomeListAdapter.Reveal revealFor(int position) {
        ConsoleHomeListAdapter adapter = host.adapter();
        if (position < 0 || position >= adapter.getItemCount()) {
            return new ConsoleHomeListAdapter.Reveal(0, 0);
        }
        GridLayoutManager grid = host.grid();
        RecyclerView list = host.list();
        int heading = adapter.sectionStart(position);
        int spanCount = grid.getSpanCount();
        int rows = heading < 0
                ? 0
                : grid.getSpanSizeLookup().getSpanGroupIndex(position, spanCount)
                        - grid.getSpanSizeLookup().getSpanGroupIndex(heading, spanCount);
        int viewport = list.getHeight() - list.getPaddingTop() - list.getPaddingBottom();
        return adapter.reveal(position, rows, headingHeight(), cardRowHeight(position), viewport, host.isTelevision());
    }

    /** The height a section heading takes: a laid-out one's, else the TV title's share of the list. */
    private int headingHeight() {
        RecyclerView list = host.list();
        for (int i = 0; i < list.getChildCount(); i++) {
            View child = list.getChildAt(i);
            if (list.getChildViewHolder(child).getItemViewType() == ConsoleHomeListAdapter.HEADER
                    && child.getHeight() > 0) {
                return child.getHeight();
            }
        }
        return host.activity().getResources().getDimensionPixelSize(R.dimen.touch_target);
    }

    /** The height a row of cards like the one at {@code position} takes, from a laid-out one; 0 when none is. */
    private int cardRowHeight(int position) {
        RecyclerView list = host.list();
        int type = host.adapter().viewTypeAt(position);
        for (int i = 0; i < list.getChildCount(); i++) {
            View child = list.getChildAt(i);
            if (list.getChildViewHolder(child).getItemViewType() == type && child.getHeight() > 0) {
                return child.getHeight();
            }
        }
        return 0;
    }
}

package com.limelight.console;

import android.app.Activity;
import android.content.Context;
import android.content.res.Configuration;
import android.view.View;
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
                if (at >= 0 && host.adapter().viewTypeAt(at) == ConsoleHomeListAdapter.COVER_GAME
                        && !((HomeGridLayoutManager) grid).inLastRow(at)) out.bottom = between;
            }
        });
        list.addOnLayoutChangeListener((v, l, t, r, b, ol, ot, or, ob) -> fitColumns(r - l));
        ConsoleHomeListAdapter adapter = new ConsoleHomeListAdapter(list.getContext(), null, host.feed()::host, listener);
        adapter.setListLayout(host.view().layout == HomeView.Layout.LIST);
        adapter.setWithStage(!host.isTelevision());
        host.setAdapter(adapter);
        list.setAdapter(adapter);
    }

    /** Where the stage stands behind the frame's bar. It spans the window, also in a list that keeps its sides free. */
    void placeStage(int left, int windowTop, int right, int barFoot, int listLeft, int listRight) {
        if (host.shelves() != null) {
            // A TV's shelves have a list of their own under the stage: nothing covers its top.
            host.shelves().placeStage(left, windowTop, right, host.isTelevision() ? 0 : barFoot);
            return;
        }
        host.adapter().placeStage(left, windowTop, right, barFoot, listLeft, listRight);
        PageMetrics metrics = PageMetrics.of(host.activity());
        ((HomeGridLayoutManager) host.grid()).setBarFoot(host.isTelevision() ? 0 : barFoot,
                metrics.phone() ? 0 : ShellFrame.fade(metrics));
    }

    /** A PC is being asked or has answered: the stage's button says so, with the same games on the page. */
    void refreshStage() {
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
        return host.shelves() != null ? host.shelves().heroItem() != null : host.adapter() != null && host.adapter().heroItem() != null;
    }

    /** A TV's list has this height: one shelf at a time fills it. */
    void setShelfHeight(int pixels) {
        RecyclerView list = host.list();
        if (host.shelves() != null) host.shelves().setRowHeight(pixels - list.getPaddingTop() - list.getPaddingBottom());
    }

    /** The shelves: a vertical list of rows that snaps the focused row to the top and returns to each row's last card. */
    void setUpShelves(ConsoleHomeAdapter.Listener listener) {
        Activity activity = host.activity();
        RecyclerView list = host.list();
        ConsoleHomeAdapter shelves = new ConsoleHomeAdapter(list.getContext(), null, host.feed()::host, listener);
        host.setShelves(shelves);
        ShelfLayoutManager rows = new ShelfLayoutManager(activity, LinearLayoutManager.VERTICAL,
                () -> host.shelves().isFastTravel() || Motion.reduced(activity));
        rows.setRowFocus(shelves);
        shelves.setAboveFirst(from -> host.isTelevision() && ((GameStage) activity.findViewById(R.id.home_stage)).play().isShown()
                ? ((GameStage) activity.findViewById(R.id.home_stage)).play()
                : ShellBar.nearestInTopRow(activity, from, R.id.home_search, R.id.home_split, R.id.home_pc));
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
        HomeAmbience ambience = new HomeAmbience(fixed == null ? null : new HomeStage(fixed, listener, host::covers, host.feed()::host), fast);
        host.setAmbience(ambience);
        InputSource start = InputSource.last() != null ? InputSource.last() : host.isTelevision()
                ? (StreamMenuHint.hasGamepad() ? InputSource.PAD : InputSource.REMOTE) : InputSource.NONE;
        // A phone has no room for the line, and its page says what its keys do.
        HomeHints hints = new HomeHints(activity, PageMetrics.of(activity).phone() ? null : activity.findViewById(R.id.home_hints), start);
        host.setHints(hints);
        ShelfAdapter.FocusListener focus = (shelf, item, card) -> {
            hints.onFocus(HomeAmbience.goWord(activity, item.host == null), activity.getString(R.string.console_hint_options));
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
        // Focus on the frame has nothing for the hints to say.
        list.getViewTreeObserver().addOnGlobalFocusChangeListener((before, now) -> {
            if (now == null || !isInList(list, now) && (fixed == null || !fixed.hasFocus())) hints.onFocus(null, null);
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
        int count = columnsFor(content, cardWidth(host.list().getContext(), host.view().coverScale(activity) * PluginLibrary.width(host.list().getContext())));
        int columnWidth = content / count;
        list.post(() -> {
            if (count != columns) {
                columns = count;
                host.grid().setSpanCount(count);
                ShelfAdapter.keepRows(list, ConsoleHomeListAdapter.COVER_GAME, count);
            }
            host.adapter().setCardWidth(columnWidth);
        });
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
                : shelves != null ? shelves.itemAt(shelves.initialFocus()) : adapter.itemAt(adapter.initialFocus());
        if (start == null) {
            if (ambience != null) ambience.clear();
            return;
        }
        // Before the first key nothing has focus, but a TV's stage is not left blank: it shows the card the keys would start on.
        if (front == null && ambience != null && list.getFocusedChild() == null) ambience.refresh(start);
        if (list.isInTouchMode() || trialFocused()) return;
        host.setFocusPending(false);
        if (front != null || start.game != null && start.game.badge != HomeModel.Badge.NONE) {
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
        // Under the stage the card comes after Play.
        if (cardEntry != null && !hasStageRow() && cardEntry.isFocusable() && cardEntry.requestFocus()) return true;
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
        ConsoleHomeAdapter.Cursor at = shelves.focusedCard(list);
        String key = shelves.keyAt(at);
        String shelf = at == null ? null : shelves.rowKey(at.row);
        shelves.submit(model);
        if (key == null) {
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
        View focused = list.getFocusedChild();
        int at = focused == null ? -1 : list.getChildAdapterPosition(focused);
        String key = at < 0 ? null : adapter.keyAt(at);
        adapter.submit(model, host.view().group);
        if (key == null) {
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

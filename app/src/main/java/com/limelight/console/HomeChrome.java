package com.limelight.console;

import android.app.Activity;
import android.graphics.Rect;
import android.view.Gravity;
import android.view.View;
import android.view.ViewGroup;
import android.widget.FrameLayout;
import android.widget.LinearLayout;
import android.widget.TextView;

import androidx.recyclerview.widget.RecyclerView;

import com.limelight.R;
import com.limelight.tips.TipCard;
import com.limelight.ui.GlassHost;
import com.limelight.ui.GlassForm;
import com.limelight.ui.PageMetrics;
import com.limelight.ui.ShellFocus;
import com.limelight.ui.ShellFrame;

/**
 * Places Home in the frame ({@link ShellFrame}). On a phone and a handheld the stage is the list's first row, so the list starts at the
 * window's top and scrolls under the bar. A TV's stage stands still and the list has the space under it. On a half-open screen the
 * stage has a half to itself, the one that stands up or lies at the start, and the list the other. The set-up card, a stream tip in its
 * place, the empty page, the search and the pairing banner get their places here too.
 */
final class HomeChrome {
    private static final int GAP_DP = 8;
    /** What the page keeps free under its last row, over the bars. */
    private static final int UNDER_LAST_DP = 24;
    /** What the first row takes of a TV's stage, which leaves the space for it under the stage's actions. */
    private static final int INTO_STAGE_DP = 12;
    /** Between the last whole row of a look's grid or list and what is over a TV's button hints. */
    private static final int OVER_HINTS_DP = 8;
    /** A stream tip over a TV's art: it keeps to the half without the stage's words. */
    private static final int TV_TIP_DP = 380;
    /** A heading's words are gone once this much of their line is over a TV's list: no more than the air over their letters. */
    static final int HEADING_FADE_DP = 4;
    static final float HEADING_GONE = .001f;

    private final Activity activity;
    private final PageMetrics metrics;
    private final ShellFrame frame;
    private final RecyclerView list;
    private final HomeFocusManager page;
    private final HomeDestinations destinations;
    private final boolean shelves;
    private final LibraryRecovery recovery;
    private final TextView hints;
    /** A TV's stage over the list, else null. */
    private final GameStage fixedStage;
    /** Home's set-up card. Between the stage and the first row it is part of the page; a TV has it over the art. */
    private final View setupCard;
    /** A stream tip, there only while the set-up card is not. */
    private final TipCard tipCard;
    /** The room the first row leaves above itself for the card; 0 without it. */
    private int cardRoom;
    /** Where the card stands in the page while it scrolls with the rows. */
    private int cardTop;
    /** What the window and the frame take of each side. */
    private int left, top, right, bottom;
    /** The same for the list and what stands over it: on a half-open screen the other half too. */
    private int pageLeft, pageTop, pageRight;
    /** The fold of a half-open screen, else null, and the stage in its own half then. */
    private Rect fold;
    private HomeStage apart;
    /** The stage stands over a phone's destinations and the list over it ({@link PluginPlace#dock}), and how high it is there. */
    private boolean docked;
    private int dockHeight, dockWidth;
    /** What a TV's grid keeps free under its last row for the ring, in pixels; one shelf at a time has that room itself. */
    private final int underRing;
    /** What a look's rows keep free over a TV's button hints beyond that, as the end of a shelf does. */
    private final int overHints;
    /** What the page keeps free for the hints of a pad or a keyboard, 0 for touch, and whether it ever did: only then are a look's rows looked at. */
    private int overLine;
    private boolean hinted;
    private boolean placed;
    private HomeSearch search;

    HomeChrome(Activity activity, RecyclerView list, boolean shelves, HomeFocusManager page, HomeDestinations destinations) {
        this.activity = activity;
        this.list = list;
        this.shelves = shelves;
        this.page = page;
        this.destinations = destinations;
        metrics = PageMetrics.of(activity);
        frame = activity.findViewById(R.id.glass_host);
        recovery = activity.findViewById(R.id.library_recovery);
        hints = activity.findViewById(R.id.home_hints);
        setupCard = activity.findViewById(R.id.home_setup_card);
        tipCard = activity.findViewById(R.id.stream_tip_card);
        fixedStage = form() == GlassForm.TELEVISION ? activity.findViewById(R.id.home_stage) : null;
        underRing = fixedStage == null || shelves ? 0 : PageMetrics.ringReach(activity);
        overHints = underRing == 0 || com.limelight.ui.PluginContext.of(list.getContext()) == null ? 0 : metrics.px(OVER_HINTS_DP);
        if (fixedStage == null) HomeHints.fade(hints);
        else {
            // A TV's rows go under the stage, which stands still: they fade there, a shelf only over what its heading keeps free at rest.
            list.setVerticalFadingEdgeEnabled(true);
            list.setFadingEdgeLength(metrics.px(shelves ? 8 : 16));
            // Nothing on Home clips its children, for the focus rings: the list does, at its own top, so its rows never draw over the stage.
            list.addOnLayoutChangeListener((v, l, t, r, b, ol, ot, or, ob) -> {
                list.setClipBounds(new Rect(0, 0, r - l, b - t - list.getPaddingBottom() + underRing));
                if (b - t != ob - ot) list.post(() -> {
                    page.setShelfHeight(b - t);
                    bringFocusIn();
                });
            });
            fixedStage.addOnLayoutChangeListener((v, l, t, r, b, ol, ot, or, ob) -> {
                if (b - t != ob - ot) v.post(this::placeUnderStage);
            });
        }
        if (form() != GlassForm.PHONE) {
            ShellFocus.setTabsNextFocusDown(activity, R.id.console_list);
            for (int id : new int[] {R.id.home_split, R.id.home_pc, R.id.home_search}) activity.findViewById(id).setNextFocusDownId(R.id.console_list);
        }
        activity.findViewById(R.id.home_pairing_banner).addOnLayoutChangeListener((v, l, t, r, b, ol, ot, or, ob) -> {
            if (b - t != ob - ot) v.post(this::placeRecovery);
        });
        // Its size is known a layout after it shows; the list's rows cannot change inside that layout.
        for (View card : new View[] {setupCard, tipCard}) {
            card.addOnLayoutChangeListener((v, l, t, r, b, ol, ot, or, ob) -> {
                // A layout puts it back at the page's top.
                if (fixedStage == null) card.offsetTopAndBottom(cardTop - card.getTop());
                if (b - t != ob - ot) card.post(this::fitSetupCard);
            });
        }
        if (fixedStage == null) {
            // The card scrolls with the list but is not in it: a key that lands on its button brings it in whole.
            setupCard.findViewById(R.id.home_setup_dismiss).setOnFocusChangeListener((v, focused) -> {
                if (focused) bringCardIn();
            });
            tipCard.setOnButtonFocus(this::bringCardIn);
        } else {
            tipCard.setWide(false);
        }
        // The card's room belongs to the row under it, not to the list's padding: it scrolls away with that row.
        list.addItemDecoration(new RecyclerView.ItemDecoration() {
            @Override public void getItemOffsets(Rect out, View view, RecyclerView parent, RecyclerView.State state) {
                if (cardRoom > 0 && parent.getChildAdapterPosition(view) == firstRow()) out.top = cardRoom;
            }
        });
        list.addOnScrollListener(new RecyclerView.OnScrollListener() {
            @Override public void onScrolled(RecyclerView view, int dx, int dy) {
                followList();
            }

            @Override public void onScrollStateChanged(RecyclerView view, int state) {
                if (state != RecyclerView.SCROLL_STATE_IDLE) return;
                if (fixedStage != null) fadeHeadings();
                else endOverHints();
            }
        });
        list.addOnLayoutChangeListener((v, l, t, r, b, ol, ot, or, ob) -> {
            if (split()) clipToHalf();
            followList();
        });
        frame.setSafeAreaListener(this::onSafeArea);
    }

    GlassForm form() {
        return metrics.form;
    }

    /** The bar of a wide window, a phone's own top row. */
    View topRow() {
        return frame.topRow();
    }

    void setSearch(HomeSearch search) {
        this.search = search;
        if (placed) placeSearch();
    }

    /** Where the first row under the stage is in the list. */
    private int firstRow() {
        return page.hasStageRow() ? 1 : 0;
    }

    private void onSafeArea(int left, int top, int right, int bottom) {
        this.left = left;
        this.top = top;
        this.right = right;
        this.bottom = bottom;
        placed = true;
        int margin = metrics.marginPx();
        splitAtFold();
        if (fixedStage != null) fixedStage.place(left, frame.windowTop(), right, top, -INTO_STAGE_DP);
        placeList();
        placeLoading();
        View banner = activity.findViewById(R.id.home_pairing_banner);
        FrameLayout.LayoutParams at = (FrameLayout.LayoutParams) banner.getLayoutParams();
        // Over a phone's stage the banner would cover the art: it rests on the bar.
        boolean phone = metrics.phone();
        at.gravity = (phone ? Gravity.BOTTOM : Gravity.TOP) | Gravity.CENTER_HORIZONTAL;
        at.setMargins(pageLeft + margin, phone ? 0 : pageTop + metrics.px(GAP_DP), pageRight + margin, phone ? bottom + dockHeight + metrics.px(GAP_DP) : 0);
        banner.setLayoutParams(at);
        FrameLayout.LayoutParams line = (FrameLayout.LayoutParams) hints.getLayoutParams();
        line.gravity = Gravity.BOTTOM;
        HomeHints.place(hints, metrics, pageLeft, pageRight, bottom);
        hints.setLayoutParams(line);
        placeCard();
        destinations.place(pageLeft + margin, pageTop, pageRight + margin, bottom);
        placeRecovery();
        placeSearch();
    }

    /** The line that says the page is loading: right over what stands at the top, not behind it. */
    private void placeLoading() {
        View line = activity.findViewById(R.id.console_loading);
        ViewGroup.MarginLayoutParams at = (ViewGroup.MarginLayoutParams) line.getLayoutParams();
        int over = Math.max(0, frame.windowTop() - at.height);
        if (at.topMargin == over) return;
        at.topMargin = over;
        line.setLayoutParams(at);
    }

    /** Whether the stage stands outside the list. */
    private boolean split() {
        return fold != null || docked;
    }

    /** Whether the look has its stage at the foot of a page of this height. */
    private boolean docks() {
        com.limelight.ui.PluginContext look = com.limelight.ui.PluginContext.of(list.getContext());
        if (look == null || fold != null || fixedStage != null || !metrics.phone()) return false;
        int width = PluginPlace.windowWidth(activity) - left - right - 2 * metrics.marginPx();
        return PluginPlace.of(look, false, Math.max(1, width), PluginPlace.roomHeight(frame, top), 0, 1f, PluginPlace.Part.WHOLE).dock;
    }

    /**
     * A half-open screen: which half the list has, and the stage in the other one. A stage at the foot has the list over it. Else the
     * stage is the list's first row.
     */
    private void splitAtFold() {
        fold = fixedStage == null ? frame.hinge() : null;
        docked = docks();
        boolean book = GlassHost.isBook(fold), rtl = list.getLayoutDirection() == View.LAYOUT_DIRECTION_RTL;
        int width = frame.getWidth();
        pageLeft = book && !rtl ? fold.right : left;
        pageRight = book && rtl ? width - fold.left : right;
        // With very large letters a stage may need more than its half: then the games begin under it, not over its buttons.
        pageTop = fold == null || book ? top : apart == null ? fold.bottom : Math.max(fold.bottom, apart.view.getHeight());
        if (fixedStage != null) return;
        list.setVerticalFadingEdgeEnabled(split());
        ((TopFadeRecyclerView) list).setFootFades(docked);
        list.setFadingEdgeLength(metrics.px(GAP_DP));
        clipToHalf();
        View focused = activity.getCurrentFocus();
        boolean onPlay = focused != null && focused.getId() == R.id.hero_play;
        ViewGroup content = activity.findViewById(R.id.home_content);
        if (!split()) {
            if (apart != null) {
                page.setApart(null);
                content.removeView(apart.view);
                apart.destroy();
                apart = null;
            }
        } else {
            if (apart == null) {
                GameStage view = new GameStage(content.getContext());
                view.setId(R.id.home_stage);
                content.addView(view, 0, new FrameLayout.LayoutParams(0, ViewGroup.LayoutParams.WRAP_CONTENT));
                apart = page.setApart(view);
                view.addOnLayoutChangeListener((v, l, t, r, b, ol, ot, or, ob) -> {
                    // Its real height counts from here on. It never depends on the list's, so this ends after one round.
                    if (docked && apart != null && apart.shows() && b - t != dockHeight) v.post(() -> dock(v.getHeight()));
                    else if (fold != null && b - t != ob - ot && Math.max(b - t, fold.bottom) != pageTop && !GlassHost.isBook(fold)) {
                        v.post(() -> onSafeArea(left, top, right, bottom));
                    }
                });
            }
            FrameLayout.LayoutParams half = (FrameLayout.LayoutParams) apart.view.getLayoutParams();
            half.gravity = (docked ? Gravity.BOTTOM : Gravity.TOP) | Gravity.LEFT;
            half.bottomMargin = docked ? bottom : 0;
            half.leftMargin = book && rtl ? fold.right : 0;
            half.width = !book ? ViewGroup.LayoutParams.MATCH_PARENT : rtl ? width - fold.right : fold.left;
            apart.view.setLayoutParams(half);
            apart.view.place(book && rtl ? 0 : left, docked ? 0 : frame.windowTop(), book && !rtl ? 0 : right, docked ? 0 : top, 0);
            page.setOutside(docked ? HomeFocusManager.StageAt.FOOT : book ? HomeFocusManager.StageAt.BESIDE : HomeFocusManager.StageAt.ABOVE);
            // The destinations stand under the other half, their bar under both.
            if (docked) apart.view.setRoom(PluginPlace.roomHeight(frame, top), 0);
            else apart.view.setRoom(0, book ? PluginPlace.windowHeight(activity) - frame.foot() : fold.top);
            showApart();
        }
        int window = PluginPlace.windowWidth(activity);
        // Measured only until it stands there at this width.
        if (!docked || !apart.shows()) dockHeight = 0;
        else if (dockHeight == 0 || dockWidth != window) {
            dockHeight = apart.height(window);
            dockWidth = window;
        }
        placeBesideStage();
        if (onPlay) list.post(page::focusPlay);
    }

    /** The list's part of the page: all of it, a half, or what the stage at the foot leaves. */
    private void placeBesideStage() {
        ViewGroup.MarginLayoutParams at = (ViewGroup.MarginLayoutParams) list.getLayoutParams();
        int startAt = pageLeft == left ? 0 : pageLeft, endAt = pageRight == right ? 0 : pageRight;
        int over = split() ? pageTop : 0, under = docked ? bottom + dockHeight : 0;
        if (at.leftMargin == startAt && at.rightMargin == endAt && at.topMargin == over && at.bottomMargin == under) return;
        at.setMargins(startAt, over, endAt, under);
        list.setLayoutParams(at);
    }

    /** The stage at the foot is this high now: another game has a longer name. */
    private void dock(int height) {
        if (!docked || !apart.shows() || height <= 0 || height == dockHeight) return;
        dockHeight = height;
        placeBesideStage();
        placeCard();
    }

    /** A list in a part of the screen ends there, also with its focus rings. */
    private void clipToHalf() {
        list.setClipBounds(!split() ? null : new Rect(0, 0, list.getWidth(), list.getHeight()));
    }

    /** The stage in its own half gives way to Work, and to a search that has that half because the keyboard has the other. */
    private void showApart() {
        if (apart != null) apart.setSearching(destinations.showingWork() || searching() && !GlassHost.isBook(fold));
    }

    /** The list runs from edge to edge; its padding and its rows keep the safe area. */
    private void placeList() {
        boolean television = fixedStage != null, oneRow = page.oneRow();
        int margin = metrics.marginPx(), width = PluginPlace.windowWidth(activity);
        int centring = metrics.centring(width - pageLeft - pageRight);
        int side = centring + (shelves ? 0 : margin - activity.getResources().getDimensionPixelSize(R.dimen.cover_inset));
        // In half a screen the list starts at the fold itself.
        int from = pageLeft == left ? left : 0, to = pageRight == right ? right : 0;
        int room = PluginPlace.roomHeight(frame, pageTop);
        overLine = HomeHints.overLine(metrics);
        // The one row under an artwork page ends over a TV's hints, and its stage is made for what is left.
        if (television && oneRow) room -= HomeHints.foot(metrics, hints);
        if (television && fixedStage.plugin != null && fixedStage.plugin.foot) fixedStage.setRoom(room, 0);
        if (television && fixedStage.plugin != null) {
            boolean gridDirect = !shelves && !page.adapterHasYours();
            fixedStage.plugin.setGridDirectlyUnder(gridDirect);
            if (gridDirect) fixedStage.setRoom(Math.max(1, room - HomeHints.foot(metrics, hints)), 0);
        }
        // Nothing covers the top of a list that has the stage over it or beside it.
        page.placeStage(left, frame.windowTop(), right, television || split() ? 0 : top, room, from + side, to + side);
        int contentWidth = width - pageLeft - pageRight - 2 * (centring + margin);
        com.limelight.ui.PluginContext look = com.limelight.ui.PluginContext.of(list.getContext());
        boolean slim = !television && !split() && !destinations.showingWork()
                && PluginPlace.slims(look, Math.max(1, contentWidth), room, overLine, PluginPlace.Part.WHOLE);
        // A TV's row ends over the hints with its ring, and what comes after it does not show under them.
        int foot = docked ? 0 : bottom + (television ? HomeHints.foot(metrics, hints) + underRing + overHints
                : metrics.phone() || (slim && overLine == 0) ? metrics.px(UNDER_LAST_DP) : HomeHints.room(metrics));
        // That row brings the air under it itself, and ends the page.
        if (oneRow && !television) foot = bottom;
        list.setPadding(from + side, television || page.hasStageRow() || oneRow && split() ? 0 : split() ? metrics.px(GAP_DP) : top + metrics.px(GAP_DP), to + side, foot);
        if (frame.topRow() instanceof com.limelight.ui.ShellTopBar) {
            ((com.limelight.ui.ShellTopBar) frame.topRow()).setSlim(slim);
        }
        page.placeLibrary(contentWidth, room, fold == null ? PluginPlace.Part.WHOLE : PluginPlace.Part.GAMES);
        if (television) placeUnderStage();
    }

    /** The stage took more of the screen, or gave some back, after a card got the focus: the card comes in whole again. */
    private void bringFocusIn() {
        View card = list.hasFocus() ? list.findFocus() : null;
        if (card != null && card != list) card.requestRectangleOnScreen(new Rect(0, 0, card.getWidth(), card.getHeight()));
    }

    /** A TV's list has what the stage leaves of the window. */
    private void placeUnderStage() {
        ViewGroup.MarginLayoutParams params = (ViewGroup.MarginLayoutParams) list.getLayoutParams();
        int under = fixedStage.getHeight() > 0 ? fixedStage.getHeight() : frame.windowTop() + metrics.px(metrics.stage - INTO_STAGE_DP);
        if (params.topMargin == under) return;
        params.topMargin = under;
        list.setLayoutParams(params);
    }

    /** Games and Work switched: the frame's top goes with the page that shows. */
    void onDestination() {
        showApart();
        if (destinations.showingWork() && frame.topRow() instanceof com.limelight.ui.ShellTopBar) {
            ((com.limelight.ui.ShellTopBar) frame.topRow()).setSlim(false);
        }
        placeRecovery();
        followList();
    }

    /** The list holds other rows now: the stage may have come or gone. */
    void onContent() {
        if (!placed) return;
        if (docked) splitAtFold();
        placeList();
        fitSetupCard();
    }

    // ---- The set-up card, or a stream tip in its place ----

    /** The one of the two that shows, else the set-up card. */
    private View current() {
        return tipCard.getVisibility() == View.VISIBLE ? tipCard : setupCard;
    }

    /** The card over the list; null for none. */
    ViewGroup card() {
        View card = current();
        return card.getVisibility() == View.VISIBLE ? (ViewGroup) card : null;
    }

    /** The button a D-pad enters that card by: a tip's change, or the set-up card's close button. */
    View cardEntry() {
        View card = card();
        return card == null ? null : card == tipCard ? tipCard.entry() : setupCard.findViewById(R.id.home_setup_dismiss);
    }

    /** Up or Down inside that card; null where the press leaves it. */
    View nextInCard(boolean up) {
        return card() == tipCard ? tipCard.nextLine(up) : null;
    }

    boolean isCardReachable() {
        return current() == tipCard ? tipCard.isReachable() : setupCard.findViewById(R.id.home_setup_dismiss).isFocusable();
    }

    /** Whether keys can land on that card's buttons. */
    void setCardReachable(boolean reachable) {
        if (isCardReachable() == reachable) return;
        if (current() == tipCard) tipCard.setReachable(reachable);
        else setupCard.findViewById(R.id.home_setup_dismiss).setFocusable(reachable);
    }

    private void bringCardIn() {
        int at = current().getTop();
        list.scrollBy(0, ShelfLayoutManager.rowShift(at, at + current().getHeight(), pageTop,
                metrics.phone() || fold != null ? 0 : ShellFrame.fade(metrics), list.getBottom() - list.getPaddingBottom()));
    }

    private void placeCard() {
        boolean phone = metrics.phone();
        int margin = metrics.marginPx();
        for (View card : new View[] {setupCard, tipCard}) {
            FrameLayout.LayoutParams params = (FrameLayout.LayoutParams) card.getLayoutParams();
            params.gravity = Gravity.TOP | (fixedStage != null ? Gravity.END : Gravity.START);
            params.width = card == tipCard && fixedStage != null ? metrics.px(TV_TIP_DP)
                    : phone || card == tipCard ? ViewGroup.LayoutParams.MATCH_PARENT : ViewGroup.LayoutParams.WRAP_CONTENT;
            params.setMargins(pageLeft + margin, fixedStage != null ? top + metrics.px(GAP_DP) : 0, pageRight + margin, 0);
            card.setLayoutParams(params);
        }
        if (!phone) return;
        LinearLayout.LayoutParams words = (LinearLayout.LayoutParams) setupCard.findViewById(R.id.home_setup_text).getLayoutParams();
        words.width = 0;
        words.weight = 1f;
        ((TextView) setupCard.findViewById(R.id.home_setup_title)).setMaxWidth(Integer.MAX_VALUE);
        ((TextView) setupCard.findViewById(R.id.home_setup_line)).setMaxWidth(Integer.MAX_VALUE);
    }

    /** The room the first row leaves for the card now; 0 without one. */
    int setupCardRoom() {
        return cardRoom;
    }

    /** The card came, went or changed its size: the row under it makes room, and the card scrolls with it. */
    void fitSetupCard() {
        showApart();
        placeRecovery();
        // The search lies over it.
        if (fixedStage != null) setCardReachable(!searching());
        if (fixedStage != null || !placed) return;
        View card = current();
        int room = card.getVisibility() != View.VISIBLE || card.getHeight() == 0 ? 0 : card.getHeight() + metrics.px(GAP_DP);
        if (room != cardRoom) {
            // A list at its start stays there: its first row moves down with the room instead of keeping its place.
            boolean atStart = !list.canScrollVertically(-1) || page.stageRowFocused();
            cardRoom = room;
            list.invalidateItemDecorations();
            if (atStart) list.scrollToPosition(0);
        }
        followList();
    }

    /** Whatever stands over the list or in it moves with its rows. */
    private void followList() {
        RecyclerView.LayoutManager rows = list.getLayoutManager();
        View start = rows == null ? null : rows.findViewByPosition(0);
        boolean empty = list.getChildCount() == 0 || list.getVisibility() != View.VISIBLE || destinations.showingWork();
        if (fixedStage != null) fadeHeadings();
        else endOverHints();
        if (fixedStage == null) {
            // In half a screen nothing scrolls under the bar.
            frame.setScroll(empty || fold != null ? 0 : start == null ? Integer.MAX_VALUE
                    : Math.max(0, list.getPaddingTop() + (page.hasStageRow() ? 0 : cardRoom) - start.getTop() + topMargin(start)));
        }
        View card = current();
        if (fixedStage != null || card.getVisibility() != View.VISIBLE) return;
        View under = rows == null ? null : rows.findViewByPosition(firstRow());
        float at = empty ? pageTop + metrics.px(GAP_DP) : under == null ? -card.getHeight() - frame.windowTop()
                : list.getTop() + under.getTop() - topMargin(under) - cardRoom;
        // Moved in the layout, not by a translation: the focus search does not see one, and Up from the tabs went down to its button.
        cardTop = Math.round(at);
        card.offsetTopAndBottom(cardTop - card.getTop());
        // A remote does not land on a button that is under the bar or the search.
        setCardReachable(!searching() && (at + card.getHeight() / 2f > pageTop || empty));
    }

    /**
     * Under a TV's stage a heading shows whole or not at all: with larger type the covers may need its place. It goes over a few pixels
     * of a scroll and never stands in between. Gone it keeps a trace, for a screen reader passes over what has none. The last
     * games of a look's grid or list do the same over the hints.
     */
    private void fadeHeadings() {
        Rect at = new Rect();
        View focusedChild = list.getFocusedChild();
        int focusedTop = focusedChild != null ? focusedChild.getTop() : Integer.MIN_VALUE;
        int firstCardTop = Integer.MAX_VALUE;
        for (int i = 0; i < list.getChildCount(); i++) {
            View row = list.getChildAt(i);
            if (!shelves && row.findViewById(R.id.shelf_line) == null && row.findViewById(R.id.section_title) == null
                    && row.findViewById(R.id.console_cover_frame) != null && row.getBottom() > 0) {
                firstCardTop = Math.min(firstCardTop, row.getTop());
            }
        }
        for (int i = 0; i < list.getChildCount(); i++) {
            View row = list.getChildAt(i);
            View shelfLine = row.findViewById(R.id.shelf_line);
            boolean shelfRow = shelves || shelfLine != null;
            View line = shelfRow ? shelfLine : row;
            View words = row.findViewById(shelfRow ? R.id.shelf_title : R.id.section_title);
            if (line == null || words == null && overHints == 0) continue;
            int over;
            if (words != null) over = in(words, at).top;
            else {
                // Keep the focused row and the topmost grid row visible; fade later rows that would clip behind TV hints.
                if (row.hasFocus() || row.getTop() == focusedTop || row.getTop() == firstCardTop) {
                    line.setAlpha(1f);
                    continue;
                }
                View cover = row.findViewById(R.id.console_cover_frame), name = row.findViewById(R.id.console_title);
                if (cover == null) continue;
                int end = Math.max(in(cover, at).bottom, name == null || !name.isShown() ? 0 : in(name, at).bottom);
                over = list.getHeight() - list.getPaddingBottom() + underRing - end;
            }
            float shown = 1f + (float) over / metrics.px(HEADING_FADE_DP);
            if (list.getScrollState() == RecyclerView.SCROLL_STATE_IDLE) shown = shown >= .5f ? 1f : 0f;
            line.setAlpha(Math.max(HEADING_GONE, Math.min(1f, shown)));
        }
    }

    /** The hints came with a key or went with a touch: the first row ends over them, or has the whole page again. */
    void fitHints() {
        if (!placed || overLine == HomeHints.overLine(metrics)) return;
        placeList();
        followList();
    }

    /** What comes after a look's first row shows whole over the hints or stays away until the page scrolls to it, as over a TV's. */
    private void endOverHints() {
        boolean keys = overLine > 0 && com.limelight.ui.PluginContext.of(list.getContext()) != null;
        if (!(hinted |= keys)) return;
        Rect at = new Rect();
        int end = list.getHeight() - list.getPaddingBottom(), first = Integer.MAX_VALUE;
        for (int i = 0; i < list.getChildCount(); i++) {
            View row = list.getChildAt(i), cover = row.findViewById(shelves ? R.id.shelf_cards : R.id.console_cover_frame);
            View words = row.findViewById(shelves ? R.id.shelf_title : cover == null ? R.id.section_title : R.id.console_title);
            if (words == null) continue;
            int foot = words.isShown() ? in(words, at).bottom : 0;
            if (cover != null) {
                foot = Math.max(foot, in(cover, at).bottom);
                first = Math.min(first, at.top);
            }
            float shown = !keys || cover != null && at.top == first ? 1f : 1f + (float) (end - foot) / metrics.px(HEADING_FADE_DP);
            if (list.getScrollState() == RecyclerView.SCROLL_STATE_IDLE) shown = shown >= .5f ? 1f : 0f;
            row.setAlpha(Math.max(HEADING_GONE, Math.min(1f, shown)));
        }
    }

    /** Where a part of a row stands in the list. */
    private Rect in(View part, Rect at) {
        at.set(0, 0, part.getWidth(), part.getHeight());
        list.offsetDescendantRectToMyCoords(part, at);
        return at;
    }

    private boolean searching() {
        return search != null && search.isOpen();
    }

    private static int topMargin(View view) {
        return view.getLayoutParams() instanceof ViewGroup.MarginLayoutParams ? ((ViewGroup.MarginLayoutParams) view.getLayoutParams()).topMargin : 0;
    }

    // ---- The empty page and the search ----

    void placeRecovery() {
        if (!placed) return;
        int start = pageTop, foot = bottom;
        if (current().getVisibility() == View.VISIBLE) start += current().getHeight() + metrics.px(GAP_DP);
        View banner = activity.findViewById(R.id.home_pairing_banner);
        if (banner.getVisibility() == View.VISIBLE) {
            if (metrics.phone()) foot += banner.getHeight();
            else start += banner.getHeight();
        }
        recovery.place(pageLeft, start, pageRight, foot);
    }

    private void placeSearch() {
        if (search == null) return;
        // With one half lying on a table the keyboard has it: the search goes over the stage.
        boolean over = fold != null && !GlassHost.isBook(fold);
        search.place(pageLeft, top, pageRight, over ? frame.getHeight() - fold.top : bottom);
        search.cover(over || pageLeft == left ? 0 : pageLeft, over || pageRight == right ? 0 : pageRight);
    }
}

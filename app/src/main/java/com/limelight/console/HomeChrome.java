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
import com.limelight.ui.GlassForm;
import com.limelight.ui.PageMetrics;
import com.limelight.ui.ShellFocus;
import com.limelight.ui.ShellFrame;

/**
 * Places Home in the frame ({@link ShellFrame}). On a phone and a handheld the stage is the list's first row, so the list starts at the
 * window's top and scrolls under the bar. A TV's stage stands still and the list has the space under it. The set-up card, a
 * stream tip in its place, the empty page, the search and the pairing banner get their places here too.
 */
final class HomeChrome {
    private static final int GAP_DP = 8;
    /** What the page keeps free under its last row, over the bars. */
    private static final int UNDER_LAST_DP = 24;
    /** What the first row takes of a TV's stage, which leaves the space for it under the stage's actions. */
    private static final int INTO_STAGE_DP = 12;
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
    private int left, top, right, bottom;
    /** What a TV's grid keeps free under its last row for the ring, in pixels; one shelf at a time has that room itself. */
    private final int underRing;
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
                if (fixedStage != null && state == RecyclerView.SCROLL_STATE_IDLE) fadeHeadings();
            }
        });
        list.addOnLayoutChangeListener((v, l, t, r, b, ol, ot, or, ob) -> followList());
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
        if (fixedStage != null) fixedStage.place(left, frame.windowTop(), right, top, -INTO_STAGE_DP);
        placeList();
        ((ViewGroup.MarginLayoutParams) activity.findViewById(R.id.console_loading).getLayoutParams()).topMargin = frame.windowTop();
        View banner = activity.findViewById(R.id.home_pairing_banner);
        FrameLayout.LayoutParams at = (FrameLayout.LayoutParams) banner.getLayoutParams();
        // Over a phone's stage the banner would cover the art: it rests on the bar.
        boolean phone = metrics.phone();
        at.gravity = (phone ? Gravity.BOTTOM : Gravity.TOP) | Gravity.CENTER_HORIZONTAL;
        at.setMargins(left + margin, phone ? 0 : top + metrics.px(GAP_DP), right + margin, phone ? bottom + metrics.px(GAP_DP) : 0);
        banner.setLayoutParams(at);
        FrameLayout.LayoutParams line = (FrameLayout.LayoutParams) hints.getLayoutParams();
        line.gravity = Gravity.BOTTOM;
        HomeHints.place(hints, metrics, left, right, bottom);
        hints.setLayoutParams(line);
        placeCard();
        destinations.place(left + margin, top, right + margin, bottom);
        placeRecovery();
        placeSearch();
    }

    /** The list runs from edge to edge; its padding and its rows keep the safe area. */
    private void placeList() {
        int side = shelves ? 0 : metrics.marginPx() - activity.getResources().getDimensionPixelSize(R.dimen.cover_inset);
        boolean television = fixedStage != null;
        page.placeStage(left, frame.windowTop(), right, top, left + side, right + side);
        // A TV's row ends over the hints with its ring, and what comes after it does not show under them.
        int foot = bottom + (television ? HomeHints.foot(metrics, hints) + underRing : metrics.phone() ? metrics.px(UNDER_LAST_DP) : HomeHints.room(metrics));
        list.setPadding(left + side, television || page.hasStageRow() ? 0 : top + metrics.px(GAP_DP), right + side, foot);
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
        placeRecovery();
        followList();
    }

    /** The list holds other rows now: the stage may have come or gone. */
    void onContent() {
        if (!placed) return;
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
        list.scrollBy(0, ShelfLayoutManager.rowShift(at, at + current().getHeight(), top,
                metrics.phone() ? 0 : ShellFrame.fade(metrics), list.getHeight() - list.getPaddingBottom()));
    }

    private void placeCard() {
        boolean phone = metrics.phone();
        int margin = metrics.marginPx();
        for (View card : new View[] {setupCard, tipCard}) {
            FrameLayout.LayoutParams params = (FrameLayout.LayoutParams) card.getLayoutParams();
            params.gravity = Gravity.TOP | (fixedStage != null ? Gravity.END : Gravity.START);
            params.width = card == tipCard && fixedStage != null ? metrics.px(TV_TIP_DP)
                    : phone || card == tipCard ? ViewGroup.LayoutParams.MATCH_PARENT : ViewGroup.LayoutParams.WRAP_CONTENT;
            params.setMargins(left + margin, fixedStage != null ? top + metrics.px(GAP_DP) : 0, right + margin, 0);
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
        placeRecovery();
        // The search lies over it.
        if (fixedStage != null) setCardReachable(!searching());
        if (fixedStage != null || !placed) return;
        View card = current();
        int room = card.getVisibility() != View.VISIBLE || card.getHeight() == 0 ? 0 : card.getHeight() + metrics.px(GAP_DP);
        if (room != cardRoom) {
            // A list at its start stays there: its first row moves down with the room instead of keeping its place.
            boolean atStart = !list.canScrollVertically(-1);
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
        if (fixedStage == null) {
            frame.setScroll(empty ? 0 : start == null ? Integer.MAX_VALUE
                    : Math.max(0, list.getPaddingTop() + (page.hasStageRow() ? 0 : cardRoom) - start.getTop() + topMargin(start)));
        }
        View card = current();
        if (fixedStage != null || card.getVisibility() != View.VISIBLE) return;
        View under = rows == null ? null : rows.findViewByPosition(firstRow());
        float at = empty ? top + metrics.px(GAP_DP) : under == null ? -card.getHeight() - frame.windowTop()
                : list.getTop() + under.getTop() - topMargin(under) - cardRoom;
        // Moved in the layout, not by a translation: the focus search does not see one, and Up from the tabs went down to its button.
        cardTop = Math.round(at);
        card.offsetTopAndBottom(cardTop - card.getTop());
        // A remote does not land on a button that is under the bar or the search.
        setCardReachable(!searching() && (at + card.getHeight() / 2f > top || empty));
    }

    /**
     * Under a TV's stage a heading shows whole or not at all: with larger type the covers may need its place. It goes over a few pixels
     * of a scroll and never stands in between. Gone it keeps a trace, for a screen reader passes over what has none.
     */
    private void fadeHeadings() {
        Rect at = new Rect();
        for (int i = 0; i < list.getChildCount(); i++) {
            View row = list.getChildAt(i), line = shelves ? row.findViewById(R.id.shelf_line) : row;
            View words = row.findViewById(shelves ? R.id.shelf_title : R.id.section_title);
            if (line == null || words == null) continue;
            at.set(0, 0, words.getWidth(), words.getHeight());
            list.offsetDescendantRectToMyCoords(words, at);
            float shown = 1f + (float) at.top / metrics.px(HEADING_FADE_DP);
            if (list.getScrollState() == RecyclerView.SCROLL_STATE_IDLE) shown = shown >= .5f ? 1f : 0f;
            line.setAlpha(Math.max(HEADING_GONE, Math.min(1f, shown)));
        }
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
        int start = top, foot = bottom;
        if (current().getVisibility() == View.VISIBLE) start += current().getHeight() + metrics.px(GAP_DP);
        View banner = activity.findViewById(R.id.home_pairing_banner);
        if (banner.getVisibility() == View.VISIBLE) {
            if (metrics.phone()) foot += banner.getHeight();
            else start += banner.getHeight();
        }
        recovery.place(left, start, right, foot);
    }

    private void placeSearch() {
        if (search != null) search.place(left, top, right, bottom);
    }
}

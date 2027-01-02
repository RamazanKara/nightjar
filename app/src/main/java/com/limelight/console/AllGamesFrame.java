package com.limelight.console;

import android.app.Activity;
import android.graphics.Rect;
import android.view.View;
import android.view.ViewGroup;
import android.widget.FrameLayout;
import android.widget.TextView;

import androidx.recyclerview.widget.GridLayoutManager;
import androidx.recyclerview.widget.RecyclerView;

import com.limelight.R;
import com.limelight.ui.GlassForm;
import com.limelight.ui.PageHead;
import com.limelight.ui.PageMetrics;
import com.limelight.ui.SearchField;
import com.limelight.ui.ShellFrame;

/**
 * Places All games in the frame. A TV's head stands still and its rows end under it; elsewhere the head is the first thing on the page
 * and scrolls away under the bar. While searching, the field has the head's place; a TV's head goes on under it, without its filters,
 * because it names the game the keys are on. As many covers stand in a row as on Home's grid.
 */
final class AllGamesFrame {
    /** Under the frame's bar, and between the head and the covers, whose own inset comes on top. */
    private static final int OVER_HEAD_DP = 8, UNDER_HEAD_DP = 8, LOOK_UNDER_HEAD_DP = 16;
    private static final int UNDER_LAST_DP = 16;
    /** Between two rows of covers, as beside them: the focus ring has its room there. */
    static final int BETWEEN_ROWS_DP = 16;

    private final Activity activity;
    private final PageMetrics metrics;
    private final ShellFrame frame;
    private final PageHead head;
    private final RecyclerView list;
    private final GridLayoutManager grid;
    private final ShelfAdapter adapter;
    private final ShelfAdapter.Env env;
    private final TextView empty, hints;
    private final boolean television;
    private SearchField search;
    private int left, top, right, bottom;
    private int fittedWidth;

    AllGamesFrame(Activity activity, RecyclerView list, GridLayoutManager grid, ShelfAdapter adapter, ShelfAdapter.Env env) {
        this.activity = activity;
        this.list = list;
        this.grid = grid;
        this.adapter = adapter;
        this.env = env;
        metrics = PageMetrics.of(activity);
        television = metrics.form == GlassForm.TELEVISION;
        frame = activity.findViewById(R.id.glass_host);
        head = activity.findViewById(R.id.all_games_header);
        empty = activity.findViewById(R.id.all_games_empty);
        hints = activity.findViewById(R.id.all_games_hints);
        HomeHints.fade(hints);
        list.setVerticalFadingEdgeEnabled(television);
        list.setFadingEdgeLength(metrics.px(16));
        list.addOnLayoutChangeListener((v, l, t, r, b, ol, ot, or, ob) -> {
            // The page lets focus rings out; a TV's rows and a search's end at the list's own top.
            list.setClipBounds(television || searching() ? new Rect(0, 0, r - l, b - t) : null);
            if (r - l != or - ol) list.post(this::fitColumns);
            follow();
        });
        int between = metrics.px(BETWEEN_ROWS_DP);
        list.addItemDecoration(new RecyclerView.ItemDecoration() {
            @Override public void getItemOffsets(Rect out, View view, RecyclerView parent, RecyclerView.State state) {
                out.bottom = between;
            }
        });
        list.addOnScrollListener(new RecyclerView.OnScrollListener() {
            @Override public void onScrolled(RecyclerView view, int dx, int dy) {
                follow();
            }
        });
        head.addOnLayoutChangeListener((v, l, t, r, b, ol, ot, or, ob) -> {
            if (b != ob) head.post(this::place);
        });
    }

    /** The frame reports its safe area at once, and that needs the search in its place. */
    void install(SearchField search) {
        this.search = search;
        search.setOnMoved(this::place);
        frame.setSafeAreaListener((left, top, right, bottom) -> {
            this.left = left;
            this.top = top;
            this.right = right;
            this.bottom = bottom;
            search.place(left, top, right);
            head.place(left, right);
            ((ViewGroup.MarginLayoutParams) activity.findViewById(R.id.all_games_loading).getLayoutParams()).topMargin = frame.windowTop();
            HomeHints.place(hints, metrics, left, right, bottom);
            place();
        });
    }

    private boolean searching() {
        return search != null && search.isOpen();
    }

    /** The head, or the field that has its place, then the covers. */
    void place() {
        int underHead = metrics.px(television || com.limelight.ui.PluginContext.of(list.getContext()) == null ? UNDER_HEAD_DP : LOOK_UNDER_HEAD_DP);
        boolean searching = searching();
        head.setVisibility(searching && !television ? View.INVISIBLE : View.VISIBLE);
        head.setToolsShown(!searching);
        FrameLayout.LayoutParams at = (FrameLayout.LayoutParams) head.getLayoutParams();
        int over = searching && television ? search.foot() + metrics.px(UNDER_HEAD_DP) : top + metrics.px(OVER_HEAD_DP);
        if (at.topMargin != over) {
            at.topMargin = over;
            head.setLayoutParams(at);
        }
        int from = (searching && !television ? search.foot() : over + head.getHeight()) + underHead;
        boolean fixed = television || searching;
        FrameLayout.LayoutParams rows = (FrameLayout.LayoutParams) list.getLayoutParams();
        // The first row's ring has its room inside the list, which ends at its own top.
        int ring = underHead, listTop = fixed ? from - ring : 0;
        if (rows.topMargin != listTop) {
            rows.topMargin = listTop;
            list.setLayoutParams(rows);
        }
        int side = metrics.marginPx() - activity.getResources().getDimensionPixelSize(R.dimen.cover_inset);
        int foot = bottom + (metrics.phone() ? metrics.px(UNDER_LAST_DP) : HomeHints.room(metrics)) - metrics.px(BETWEEN_ROWS_DP);
        list.setPadding(left + side, fixed ? ring : from, right + side, foot);
        empty.setPadding(left + metrics.marginPx(), from + metrics.px(UNDER_HEAD_DP), right + metrics.marginPx(), 0);
        fitColumns();
        follow();
    }

    /** The head may have scrolled away when a key goes to one of its filters. */
    void bringHeadBack() {
        if (head.getTranslationY() != 0f) list.scrollToPosition(0);
    }

    /** The head and a phone's top row leave with the covers, and the canvas comes up behind the bar. */
    private void follow() {
        if (television || searching()) {
            head.setTranslationY(0f);
            frame.setScroll(0);
            return;
        }
        View first = grid.findViewByPosition(0);
        int away = list.getChildCount() == 0 ? 0 : first == null ? Integer.MAX_VALUE
                : Math.max(0, list.getPaddingTop() - grid.getDecoratedTop(first)
                        + ((ViewGroup.MarginLayoutParams) first.getLayoutParams()).topMargin);
        head.setTranslationY(-Math.min(away, head.getBottom()));
        frame.setScroll(away);
    }

    private void fitColumns() {
        int width = list.getWidth() - list.getPaddingLeft() - list.getPaddingRight();
        if (list.getWidth() <= 0 || width == fittedWidth) return;
        fittedWidth = width;
        int room = PluginPlace.roomHeight(frame, top);
        int columns = PluginLibrary.columns(list.getContext(), width, room, 1f, PluginPlace.Part.WHOLE);
        env.nameLines = PluginLibrary.nameLines(list.getContext(), width, room, 1f, PluginPlace.Part.WHOLE);
        env.cardWidthPx = width / columns;
        env.coverHeightPx = ShelfAdapter.coverHeight(list.getContext(), television, env.cardWidthPx, env.gridCovers);
        grid.setSpanCount(columns);
        ShelfAdapter.keepRows(list, ShelfAdapter.COVER_GAME, columns);
        adapter.notifyDataSetChanged();
    }
}

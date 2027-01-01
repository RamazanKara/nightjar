/** The controls for a single row of games. */
package com.limelight.console;

import android.content.Context;
import android.util.AttributeSet;
import android.view.LayoutInflater;
import android.view.View;
import android.view.ViewGroup;
import android.widget.LinearLayout;
import android.widget.TextView;

import com.limelight.R;
import com.limelight.ui.GlassIconButton;
import com.limelight.ui.PageMetrics;

import java.util.ArrayList;
import java.util.List;

/**
 * Which games Home's one row holds and in what order, where a game's artwork is the page: All games or Favourites, the way to every game
 * on a page of its own, and View. It stands at the end of Play's line, on a narrow page right over the covers.
 */
public final class HomeStrip extends LinearLayout {
    /** What a word and a sign have around them: with it they start and end where the page does. */
    static final int WORD_PAD_DP = 12, ICON_PAD_DP = 13;

    /** Chosen until the app ends, as on the desktop: also on the page a fold or a turn brings. */
    private static boolean favourites;

    interface Actions {
        void choose(boolean favourites);

        void everything();

        void view(View button);
    }

    private TextView all, starred;
    private View everything, view;

    public HomeStrip(Context context, AttributeSet attrs) {
        super(context, attrs);
    }

    static HomeStrip in(ViewGroup parent) {
        return (HomeStrip) LayoutInflater.from(parent.getContext()).inflate(R.layout.view_home_strip, parent, false);
    }

    static boolean favourites() {
        return favourites;
    }

    static void choose(boolean starred) {
        favourites = starred;
    }

    @Override
    protected void onFinishInflate() {
        super.onFinishInflate();
        all = findViewById(R.id.home_all);
        starred = findViewById(R.id.home_favourites);
        everything = findViewById(R.id.home_everything);
        view = findViewById(R.id.console_view);
        // Two signs beside each other leave no room for a ring between them.
        for (View sign : new View[] {everything, view}) ((GlassIconButton) sign).setRingInside();
    }

    @Override
    protected void onMeasure(int widthSpec, int heightSpec) {
        // Reserve both icons before measuring long translations at a large text size.
        if (all.getVisibility() == VISIBLE && MeasureSpec.getMode(widthSpec) != MeasureSpec.UNSPECIFIED) {
            int side = getResources().getDimensionPixelSize(R.dimen.touch_target);
            int room = MeasureSpec.getSize(widthSpec) - getPaddingLeft() - getPaddingRight()
                    - side * (everything.getVisibility() == VISIBLE ? 2 : 1);
            int limit = Math.max(side, room / 2);
            if (all.getMaxWidth() != limit) all.setMaxWidth(limit);
            if (starred.getMaxWidth() != limit) starred.setMaxWidth(limit);
        }
        super.onMeasure(widthSpec, heightSpec);
    }

    /** On a line of its own: its first word and its last sign stand on the page's margins. */
    void fill(PageMetrics metrics) {
        setPaddingRelative(metrics.marginPx() - metrics.px(WORD_PAD_DP), 0, metrics.marginPx() - metrics.px(ICON_PAD_DP), 0);
    }

    /** {@code choice}: there are favourites to choose. {@code more}: the row is longer than the page is wide. */
    void bind(boolean choice, boolean onFavourites, boolean more, Actions actions) {
        all.setVisibility(choice ? VISIBLE : GONE);
        starred.setVisibility(choice ? VISIBLE : GONE);
        everything.setVisibility(more ? VISIBLE : GONE);
        mark(all, !onFavourites);
        mark(starred, onFavourites);
        all.setOnClickListener(v -> actions.choose(false));
        starred.setOnClickListener(v -> actions.choose(true));
        everything.setOnClickListener(v -> actions.everything());
        view.setOnClickListener(actions::view);
    }

    void show(boolean shown) {
        // What hangs under View finds the one that shows: a page can have this twice, at Play and over the covers.
        view.setId(shown ? R.id.console_view : R.id.shelf_view);
        int next = shown ? VISIBLE : GONE;
        if (getVisibility() != next) setVisibility(next);
    }

    private static void mark(View word, boolean chosen) {
        if (word.isSelected() != chosen) word.setSelected(chosen);
    }

    /** The button the keys come to: the chosen word, or without one the first sign. */
    View entry() {
        for (View word : new View[] {all, starred}) if (word.getVisibility() == VISIBLE && word.isSelected()) return word;
        return shown().get(0);
    }

    /** The next button towards the end or the start, or null past the last one. */
    View beside(View focused, boolean towardsEnd) {
        List<View> shown = shown();
        int at = shown.indexOf(focused) + (towardsEnd ? 1 : -1);
        return at < 0 || at >= shown.size() ? null : shown.get(at);
    }

    private List<View> shown() {
        List<View> shown = new ArrayList<>();
        for (View button : new View[] {all, starred, everything, view}) if (button.getVisibility() == VISIBLE) shown.add(button);
        return shown;
    }
}

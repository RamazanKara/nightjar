package com.limelight.console;

import android.content.Context;
import android.util.AttributeSet;
import android.view.View;
import android.widget.LinearLayout;

import com.limelight.R;

/**
 * The stage's actions: one row, or two where the main one needs the width for its words ("Wake up the PC and play" on a phone, large
 * type). Then the quiet ones share the row under it. {@link GameStage} decides which.
 */
public final class StageActions extends LinearLayout {
    private boolean under, fill;
    private int gap;
    private View profileBelow;
    private int circle, icon, between, drop;
    private boolean separate, below, stripMode;

    /** A round Play in the middle. {@code below} puts the others in a row under it, {@code drop} pixels down: its word stands between. */
    void center(int circle, int icon, int between, boolean below, int drop) {
        this.circle = circle;
        this.icon = icon;
        this.between = between;
        this.below = below;
        this.drop = drop;
        this.stripMode = false;
    }

    /** Horizontal low-window strip: quiet buttons first (preserving profile picker width), round Play at the far end. */
    void strip(int circle, int icon, int between) {
        this.circle = circle;
        this.icon = icon;
        this.between = between;
        this.below = false;
        this.drop = 0;
        this.stripMode = true;
    }

    /** Total width needed by the strip buttons (quiet buttons + gaps + Play). */
    int stripWidth() {
        int total = circle;
        for (int i = 1; i < getChildCount(); i++) {
            View button = getChildAt(i);
            if (button.getVisibility() == GONE) continue;
            total += stripButtonWidth(button) + between;
        }
        return total;
    }

    private int stripButtonWidth(View button) {
        if (button.getId() == R.id.hero_profile) {
            button.measure(MeasureSpec.makeMeasureSpec(0, MeasureSpec.UNSPECIFIED), makeExact(icon));
            return Math.max(icon, button.getMeasuredWidth());
        }
        return icon;
    }

    private void measureStrip(int width) {
        separate = false;
        getChildAt(0).measure(makeExact(circle), makeExact(circle));
        for (int i = 1; i < getChildCount(); i++) {
            View button = getChildAt(i);
            if (button.getVisibility() == GONE) continue;
            button.measure(makeExact(stripButtonWidth(button)), makeExact(icon));
        }
        setMeasuredDimension(width, Math.max(circle, icon));
    }

    private void placeStrip(int width) {
        int height = getMeasuredHeight();
        int playStart = width - circle;
        View play = getChildAt(0);
        put(play, playStart, (height - circle) / 2, width);
        play.setNextFocusRightId(NO_ID);
        int cursor = playStart;
        View rightNeighbor = play;
        for (int i = getChildCount() - 1; i >= 1; i--) {
            View button = getChildAt(i);
            if (button.getVisibility() == GONE) continue;
            int w = button.getMeasuredWidth();
            cursor -= between + w;
            put(button, cursor, (height - icon) / 2, width);
            button.setNextFocusRightId(rightNeighbor.getId());
            rightNeighbor.setNextFocusLeftId(button.getId());
            rightNeighbor = button;
        }
        rightNeighbor.setNextFocusLeftId(NO_ID);
    }

    private void measureCenter(int width) {
        int count = quiet();
        // The side with more of them decides: Play stands in the middle.
        separate = count > 0 && (below || circle + 2 * ((count + 1) / 2) * (icon + between) > width);
        int cell = makeExact(icon);
        getChildAt(0).measure(makeExact(circle), makeExact(circle));
        for (int i = 1; i < getChildCount(); i++) {
            View button = getChildAt(i);
            if (button.getVisibility() != GONE) button.measure(cell, cell);
        }
        int per = Math.max(1, (width + between) / (icon + between));
        int rows = separate ? (count + per - 1) / per : 0;
        setMeasuredDimension(width, circle + (rows == 0 ? 0 : drop + rows * (icon + between) - between));
    }

    private static int makeExact(int px) { return MeasureSpec.makeMeasureSpec(px, MeasureSpec.EXACTLY); }

    private void placeCenter(int width) {
        int count = quiet(), step = icon + between, per = Math.max(1, (width + between) / step);
        int before = count / 2;
        int middle = (width - circle) / 2;
        put(getChildAt(0), middle, 0, width);
        getChildAt(0).setNextFocusLeftId(NO_ID);
        getChildAt(0).setNextFocusRightId(NO_ID);
        int n = 0;
        java.util.List<View> rowButtons = separate ? null : new java.util.ArrayList<>(count + 1);
        for (int i = 1; i < getChildCount(); i++) {
            View button = getChildAt(i);
            if (button.getVisibility() == GONE) continue;
            button.setNextFocusLeftId(NO_ID);
            button.setNextFocusRightId(NO_ID);
            if (separate) {
                int row = n / per;
                int first = (width - Math.min(per, count - row * per) * step + between) / 2;
                put(button, first + n % per * step, circle + drop + row * step, width);
            } else {
                if (n == before) rowButtons.add(getChildAt(0));
                rowButtons.add(button);
                int x = n < before ? middle - (before - n) * step : middle + circle + between + (n - before) * step;
                put(button, x, (circle - icon) / 2, width);
            }
            n++;
        }
        if (rowButtons != null) {
            if (n <= before) rowButtons.add(getChildAt(0));
            if (getLayoutDirection() == LAYOUT_DIRECTION_RTL) java.util.Collections.reverse(rowButtons);
            for (int i = 0; i < rowButtons.size(); i++) {
                View cur = rowButtons.get(i);
                cur.setNextFocusLeftId(i > 0 ? rowButtons.get(i - 1).getId() : NO_ID);
                cur.setNextFocusRightId(i + 1 < rowButtons.size() ? rowButtons.get(i + 1).getId() : NO_ID);
            }
        }
    }

    public StageActions(Context context, AttributeSet attrs) {
        super(context, attrs);
    }

    /** Whether the quiet ones stand in a row of their own under a round Play. */
    boolean separate() {
        return separate;
    }

    /** {@code fill}: both rows are as wide as the room, a phone's. */
    void setUnder(boolean under, boolean fill, int gap, View profileBelow) {
        if (this.under == under && this.fill == fill && this.gap == gap && this.profileBelow == profileBelow) return;
        this.profileBelow = profileBelow;
        this.under = under;
        this.fill = fill;
        this.gap = gap;
        forceLayout();
    }

    private int quiet() {
        int count = 0;
        for (int i = 1; i < getChildCount(); i++) if (getChildAt(i).getVisibility() != GONE) count++;
        return count;
    }

    @Override
    protected void onMeasure(int widthSpec, int heightSpec) {
        if (circle != 0) {
            if (stripMode) measureStrip(MeasureSpec.getSize(widthSpec));
            else measureCenter(MeasureSpec.getSize(widthSpec));
            return;
        }
        if (profileBelow != null) {
            int room = MeasureSpec.getSize(widthSpec), free = MeasureSpec.makeMeasureSpec(0, MeasureSpec.UNSPECIFIED);
            View main = getChildAt(0), more = getChildAt(2);
            more.measure(free, free);
            main.measure(makeExact(Math.max(0, room - more.getMeasuredWidth() - gap)), free);
            profileBelow.measure(makeExact(room), free);
            setMeasuredDimension(room, main.getMeasuredHeight() + gap + profileBelow.getMeasuredHeight());
            return;
        }
        if (!under) {
            super.onMeasure(widthSpec, heightSpec);
            return;
        }
        int room = MeasureSpec.getSize(widthSpec), free = MeasureSpec.makeMeasureSpec(0, MeasureSpec.UNSPECIFIED);
        View main = getChildAt(0);
        main.measure(MeasureSpec.makeMeasureSpec(room, fill ? MeasureSpec.EXACTLY : MeasureSpec.AT_MOST), free);
        int count = Math.max(1, quiet()), cell = (room - gap * (count - 1)) / count, wide = -gap, high = 0;
        for (int i = 1; i < getChildCount(); i++) {
            View child = getChildAt(i);
            if (child.getVisibility() == GONE) continue;
            // GameStage gave them only the words the whole row has room for, and "Quit game" needs more than its even share of it.
            child.measure(MeasureSpec.makeMeasureSpec(fill ? cell : room, fill ? MeasureSpec.EXACTLY : MeasureSpec.AT_MOST), free);
            wide += child.getMeasuredWidth() + gap;
            high = Math.max(high, child.getMeasuredHeight());
        }
        setMeasuredDimension(fill ? room : Math.max(main.getMeasuredWidth(), wide), main.getMeasuredHeight() + gap + high);
    }

    @Override
    protected void onLayout(boolean changed, int l, int t, int r, int b) {
        if (circle == 0 && profileBelow == null && !under) {
            super.onLayout(changed, l, t, r, b);
        } else {
            placeActions(r - l);
        }
        if (stripMode) return;
        View profile = findViewById(R.id.hero_profile);
        if (profile == null || profile.getVisibility() != VISIBLE) return;
        View play = getChildAt(0), more = findViewById(R.id.hero_more);
        boolean lower = profile.getTop() >= play.getBottom();
        play.setNextFocusRightId(!lower ? profile.getId()
                : more != null && more.getTop() < play.getBottom() ? more.getId() : NO_ID);
        profile.setNextFocusUpId(lower ? play.getId() : NO_ID);
    }

    private void placeActions(int width) {
        if (circle != 0) {
            if (stripMode) placeStrip(width);
            else placeCenter(width);
            return;
        }
        if (profileBelow != null) {
            View main = getChildAt(0), more = getChildAt(2);
            put(main, 0, 0, width);
            put(more, width - more.getMeasuredWidth(), 0, width);
            put(profileBelow, 0, main.getMeasuredHeight() + gap, width);
            return;
        }
        View main = getChildAt(0);
        put(main, 0, 0, width);
        int x = 0;
        for (int i = 1; i < getChildCount(); i++) {
            View child = getChildAt(i);
            if (child.getVisibility() == GONE) continue;
            put(child, x, main.getMeasuredHeight() + gap, width);
            x += child.getMeasuredWidth() + gap;
        }
    }

    private void put(View view, int start, int top, int width) {
        int left = getLayoutDirection() == LAYOUT_DIRECTION_RTL ? width - start - view.getMeasuredWidth() : start;
        view.layout(left, top, left + view.getMeasuredWidth(), top + view.getMeasuredHeight());
    }
}

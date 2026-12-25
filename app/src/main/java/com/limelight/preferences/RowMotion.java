package com.limelight.preferences;

import android.graphics.Canvas;
import android.graphics.Picture;
import android.preference.Preference;
import android.view.View;
import android.view.ViewTreeObserver;
import android.widget.ListAdapter;
import android.widget.ListView;

import androidx.dynamicanimation.animation.FloatValueHolder;
import androidx.dynamicanimation.animation.SpringAnimation;

import com.limelight.ui.Motion;
import com.limelight.ui.Springs;

import java.util.ArrayList;
import java.util.HashMap;
import java.util.HashSet;
import java.util.List;
import java.util.Map;
import java.util.Set;

/**
 * Rows that come and go inside a settings list: the others glide to their new places, a new row fades in where it stands and one
 * that leaves fades out where it stood. One spring drives all of it, and a change during it starts from what is on screen. The list
 * itself is laid out at once, so keys and taps never wait. A page that opens, or another one in its place, does not move.
 */
final class RowMotion {
    /** A row as it was on screen: where, how visible, and what it drew if it may be gone from the list. */
    private static final class Seen {
        final float y, alpha;
        final int width;
        Picture picture;

        Seen(float y, float alpha, View row) {
            this.y = y;
            this.alpha = alpha;
            this.width = row.getWidth();
        }

        Seen(Seen other, float y, float alpha) {
            this.y = y;
            this.alpha = alpha;
            this.width = other.width;
            this.picture = other.picture;
        }
    }

    /** A row on its way: from {@code shift} away and {@code alpha} to its place, opaque. */
    private static final class Moving {
        final View row;
        final float shift, alpha;

        Moving(View row, float shift, float alpha) {
            this.row = row;
            this.shift = shift;
            this.alpha = alpha;
        }
    }

    /** What a row that is no longer in the list drew: fading in place, or pushed past the list's foot by {@code push}. */
    private static final class Gone {
        final Object name;
        final Seen seen;
        final float push;

        Gone(Object name, Seen seen, float push) {
            this.name = name;
            this.seen = seen;
            this.push = push;
        }
    }

    private final ListView list;
    /** The names of the list's rows, in order ({@link #names}). */
    private List<Object> rows = new ArrayList<>();
    private int headers;
    /** The rows of the last drawn list by their name, while a change waits for its layout; null otherwise. */
    private Map<Object, Seen> before;
    private List<Object> rowsBefore;
    /** Where the last row's card ended on screen when that change came; NaN where that was out of sight. */
    private float footBefore = Float.NaN;
    /** Rows that were still on their way out when that change came. */
    private final List<Gone> fading = new ArrayList<>();
    private ViewTreeObserver.OnPreDrawListener waiting;
    private ViewTreeObserver waitingOn;
    /** Where the list stood when the motion began: once it scrolls, its rows are other views at other places. */
    private int firstRow, firstTop;
    private final List<Moving> moving = new ArrayList<>();
    private final List<Gone> gone = new ArrayList<>();
    /** How far the end of the last row was from where it is now; 0 where either was out of sight. */
    private float foot;
    private SpringAnimation spring;
    private float progress = 1f;

    RowMotion(ListView list) {
        this.list = list;
    }

    /** Another list of rows took this one's place: nothing of the old one moves. */
    void reset() {
        stop();
        rows = names();
        headers = list.getHeaderViewsCount();
    }

    /** The adapter's rows changed; the list still shows the old ones, since it lays out later. */
    void changed() {
        List<Object> now = names();
        List<Object> old = rows;
        rows = now;
        // A second change before the layout keeps the first one's picture of the list.
        if (before != null) return;
        // Most changes are a row's new value. During a motion that counts too: the list may build its rows anew for it, and the
        // new views have to go on from where the old ones are.
        if (old.equals(now) && spring == null) return;
        int headersBefore = headers;
        headers = list.getHeaderViewsCount();
        if (headers != headersBefore || !list.isLaidOut() || !list.isShown() || list.getChildCount() == 0
                || !Motion.canAnimate(list.getContext())) {
            finish();
            return;
        }
        Set<Object> stay = new HashSet<>(now);
        // What is inserted pushes about as many rows past the list's foot; those are drawn on their way out.
        int pushed = list.getChildCount() - 1 - Math.max(0, now.size() - old.size());
        Map<Object, Seen> seen = new HashMap<>();
        float footEnd = Float.NaN;
        for (int i = 0; i < list.getChildCount(); i++) {
            int position = list.getFirstVisiblePosition() + i - headers;
            if (position < 0 || position >= old.size()) continue;
            View row = list.getChildAt(i);
            Seen as = new Seen(row.getY(), row.getAlpha(), row);
            if (!stay.contains(old.get(position)) || i >= pushed) as.picture = pictureOf(row);
            seen.put(old.get(position), as);
            if (position == old.size() - 1) footEnd = row.getBottom() + footShift();
        }
        for (Gone one : gone) {
            Seen left = new Seen(one.seen, one.seen.y + one.push * progress, alphaOf(one));
            if (left.alpha > 0f) fading.add(new Gone(one.name, left, 0f));
        }
        finish();
        before = seen;
        footBefore = footEnd;
        rowsBefore = old;
        waiting = () -> {
            if (list.isLayoutRequested()) return true;
            ignoreDraws();
            // Whoever follows a row (the TV rail's bar) may have looked before it moved: that frame is not shown.
            return !start();
        };
        waitingOn = list.getViewTreeObserver();
        waitingOn.addOnPreDrawListener(waiting);
    }

    private void ignoreDraws() {
        // The observer of a list that is not in a window yet is merged into the window's and dies.
        if (waiting != null) (waitingOn.isAlive() ? waitingOn : list.getViewTreeObserver()).removeOnPreDrawListener(waiting);
        waiting = null;
        waitingOn = null;
    }

    /** Ends a motion, and forgets a change that waits for its layout: the list goes away or shows something else. */
    void stop() {
        ignoreDraws();
        before = null;
        rowsBefore = null;
        fading.clear();
        finish();
    }

    /** The new list is laid out and not drawn yet. Whether anything moves. */
    private boolean start() {
        Map<Object, Seen> seen = before;
        Set<Object> known = new HashSet<>(rowsBefore);
        before = null;
        View end = list.getLastVisiblePosition() == list.getCount() - 1 ? list.getChildAt(list.getChildCount() - 1) : null;
        foot = Float.isNaN(footBefore) || end == null ? 0f : footBefore - end.getBottom();
        float shift = 0f;
        rowsBefore = null;
        // One that comes back while it still fades out goes on from there, and so does one still being pushed past the foot.
        Set<Object> stay = new HashSet<>(rows);
        for (Gone one : fading) {
            if (stay.contains(one.name)) seen.putIfAbsent(one.name, one.seen);
            else gone.add(one);
        }
        fading.clear();
        // A row that was past the edge has no old place: it moves with the row above it, or the first one below that has one.
        List<Moving> unplaced = new ArrayList<>();
        boolean found = false;
        for (int i = 0; i < list.getChildCount(); i++) {
            int position = list.getFirstVisiblePosition() + i - headers;
            if (position < 0 || position >= rows.size()) continue;
            View row = list.getChildAt(i);
            Object item = rows.get(position);
            Seen was = seen.remove(item);
            if (was != null) {
                shift = was.y - row.getTop();
                if (!found) for (Moving above : unplaced) moving.add(new Moving(above.row, shift, 1f));
                found = true;
                if (shift != 0f || was.alpha < 1f) moving.add(new Moving(row, shift, was.alpha));
            } else if (!known.contains(item)) {
                moving.add(new Moving(row, 0f, 0f));
            } else if (found) {
                if (shift != 0f) moving.add(new Moving(row, shift, 1f));
            } else {
                unplaced.add(new Moving(row, 0f, 1f));
            }
        }
        for (Map.Entry<Object, Seen> left : seen.entrySet()) {
            if (left.getValue().picture == null) continue;
            boolean pushedOut = stay.contains(left.getKey());
            // Pushed past the foot: as far as the rows above it went.
            if (!pushedOut || shift < 0f) gone.add(new Gone(left.getKey(), left.getValue(), pushedOut ? -shift : 0f));
        }
        if (list.getChildCount() == 0 || moving.isEmpty() && gone.isEmpty()) {
            finish();
            return false;
        }
        firstRow = list.getFirstVisiblePosition();
        firstTop = list.getChildAt(0).getTop();
        FloatValueHolder at = new FloatValueHolder(0f);
        SpringAnimation run = new SpringAnimation(at);
        run.setSpring(Springs.force(list, Springs.Kind.NAV).setFinalPosition(1f));
        run.setMinimumVisibleChange(0.002f);
        run.addUpdateListener((animation, value, velocity) -> show(value));
        run.addEndListener((animation, canceled, value, velocity) -> {
            if (spring == run) finish();
        });
        spring = run;
        show(0f);
        if (spring != run) return false;
        run.start();
        return true;
    }

    private void show(float value) {
        if (list.getChildCount() == 0 || list.getFirstVisiblePosition() != firstRow || list.getChildAt(0).getTop() != firstTop) {
            finish();
            return;
        }
        progress = value;
        for (Moving one : moving) {
            one.row.setTranslationY(one.shift * (1f - value));
            // A new row waits until the ones that stood there are out of its way.
            float shown = one.shift == 0f ? clamp((value - 0.3f) / 0.7f) : clamp(value);
            one.row.setAlpha(one.alpha + (1f - one.alpha) * shown);
        }
        list.invalidate();
    }

    /** Every row stands where the list laid it out. */
    void finish() {
        SpringAnimation run = spring;
        spring = null;
        if (run != null && run.isRunning()) run.cancel();
        for (Moving one : moving) {
            one.row.setTranslationY(0f);
            one.row.setAlpha(1f);
        }
        boolean drew = !moving.isEmpty() || !gone.isEmpty();
        moving.clear();
        gone.clear();
        progress = 1f;
        foot = 0f;
        if (drew) list.invalidate();
    }

    /** Whether this row is new and fades in where it stands. */
    boolean arriving(View row) {
        for (Moving one : moving) if (one.row == row) return one.shift == 0f && one.alpha == 0f;
        return false;
    }

    /** How far the list's last row still ends from its place. */
    float footShift() {
        return foot * (1f - progress);
    }

    /** The rows that left, over the ones that take their place. */
    void draw(Canvas canvas) {
        for (Gone one : gone) {
            float alpha = alphaOf(one);
            if (alpha <= 0f) continue;
            int saved = canvas.save();
            canvas.translate(list.getListPaddingLeft(), one.seen.y + one.push * progress);
            if (alpha < 1f) {
                canvas.saveLayerAlpha(0f, 0f, one.seen.width, one.seen.picture.getHeight(), Math.round(alpha * 255f));
            }
            canvas.drawPicture(one.seen.picture);
            canvas.restoreToCount(saved);
        }
    }

    private float alphaOf(Gone one) {
        return one.seen.alpha * (one.push > 0f ? 1f : 1f - clamp(progress / 0.5f));
    }

    private static Picture pictureOf(View row) {
        Picture picture = new Picture();
        row.draw(picture.beginRecording(row.getWidth(), row.getHeight()));
        picture.endRecording();
        return picture;
    }

    /**
     * What each row is called. Some pages build their rows anew for every change, so a setting is known by its key, or by its
     * title without one; the second row of a name is another one.
     */
    private List<Object> names() {
        ListAdapter adapter = list.getAdapter();
        List<Object> names = new ArrayList<>();
        if (adapter == null) return names;
        Map<Object, Integer> used = new HashMap<>();
        for (int i = list.getHeaderViewsCount(); i < adapter.getCount() - list.getFooterViewsCount(); i++) {
            Object name = adapter.getItem(i);
            if (name instanceof Preference) {
                Preference row = (Preference) name;
                name = row.getKey() != null ? row.getKey() : row.getClass().getName() + "\n" + row.getTitle();
            }
            int times = used.merge(name, 1, Integer::sum);
            names.add(times == 1 ? name : name + "\n" + times);
        }
        return names;
    }

    private static float clamp(float value) {
        return Math.max(0f, Math.min(1f, value));
    }
}

package com.limelight.ui;

import android.app.Activity;
import android.app.Dialog;
import android.graphics.Rect;
import android.graphics.drawable.Drawable;
import android.graphics.drawable.InsetDrawable;
import android.view.Gravity;
import android.view.MotionEvent;
import android.view.View;
import android.view.ViewGroup;
import android.view.Window;
import android.view.WindowManager;

import androidx.core.graphics.Insets;
import androidx.core.util.Consumer;
import androidx.core.view.ViewCompat;
import androidx.core.view.WindowInsetsCompat;

import com.limelight.R;

/** A half-open screen has two halves: a dialog, a sheet or a panel stands whole in the one nearer to the hands, never on the fold. */
final class FoldHalf {
    /** As wide as Material lets a dialog get. */
    private static final int WIDEST_DP = 560;
    /** Material keeps 80 dp free over and under a dialog, but on a page lower than this only 10. A half counts as such a page. */
    private static final int LOW_DP = 480, LOW_AIR_DP = 10;

    private FoldHalf() {
    }

    /** The half nearer to the hands of a page folded at {@code hinge}: the lower one, or a book's far page. */
    static Rect of(Rect hinge, int width, int height, boolean rtl) {
        if (!GlassHost.isBook(hinge)) return new Rect(0, hinge.bottom, width, height);
        return rtl ? new Rect(0, 0, hinge.left, height) : new Rect(hinge.right, 0, width, height);
    }

    /** Tells {@code place} the half {@code dialog} has, now and whenever the screen folds while it is open; null on a flat screen. */
    static void follow(Dialog dialog, Consumer<Rect> place) {
        Activity owner = StreamGlass.activityOf(dialog.getContext());
        Window window = dialog.getWindow();
        // Over a whole split screen the owner's own window does not say where the fold is.
        if (owner == null || window == null || StreamWindow.dialogWindow(owner) != null) return;
        View page = owner.findViewById(android.R.id.content);
        if (page == null || !(page.getTag(R.id.adaptive_layout) instanceof AdaptiveLayout)) return;
        AdaptiveLayout layout = (AdaptiveLayout) page.getTag(R.id.adaptive_layout);
        Runnable moved = () -> place.accept(layout.half());
        moved.run();
        window.getDecorView().addOnAttachStateChangeListener(new View.OnAttachStateChangeListener() {
            @Override public void onViewAttachedToWindow(View decor) { layout.onFold(moved, true); }
            @Override public void onViewDetachedFromWindow(View decor) { layout.onFold(moved, false); }
        });
    }

    /** Has a floating dialog, whose views exist, stand in the middle of its half and never be bigger than that. */
    static void keep(Dialog dialog) {
        Window window = dialog.getWindow();
        if (window == null || !window.isFloating()) return;
        WindowManager.LayoutParams flat = new WindowManager.LayoutParams();
        flat.copyFrom(window.getAttributes());
        Rect[] half = new Rect[1];
        Rect air = new Rect();
        Drawable panel = window.getDecorView().getBackground();
        if (panel instanceof InsetDrawable) panel.getPadding(air);
        follow(dialog, now -> {
            boolean was = half[0] != null;
            half[0] = now;
            if (panel instanceof InsetDrawable) air(dialog, ((InsetDrawable) panel).getDrawable(), air, now);
            if (now != null) stand(window, now);
            else if (was) {
                WindowManager.LayoutParams back = window.getAttributes();
                back.width = flat.width;
                back.height = flat.height;
                back.gravity = flat.gravity;
                back.x = flat.x;
                back.y = flat.y;
                window.setAttributes(back);
            }
        });
        // Words that arrive later must not push it over the fold either.
        window.getDecorView().addOnLayoutChangeListener((view, left, top, right, bottom, oldLeft, oldTop, oldRight, oldBottom) -> {
            if (half[0] != null && bottom - top != oldBottom - oldTop) view.post(() -> { if (half[0] != null) stand(window, half[0]); });
        });
    }

    /** The free space around the dialog's {@code panel}: {@code flat}, or less over and under it in a low half, where its list needs it. */
    private static void air(Dialog dialog, Drawable panel, Rect flat, Rect half) {
        Window window = dialog.getWindow();
        View decor = window.getDecorView();
        float density = decor.getResources().getDisplayMetrics().density;
        int most = half != null && half.height() < LOW_DP * density ? Math.round(LOW_AIR_DP * density) : Integer.MAX_VALUE;
        int top = Math.min(flat.top, most), bottom = Math.min(flat.bottom, most);
        if (panel == null || decor.getPaddingTop() == top && decor.getPaddingBottom() == bottom) return;
        window.setBackgroundDrawable(new InsetDrawable(panel, flat.left, top, flat.right, bottom));
        // Material's own listener keeps to the first space: a tap on the panel's edge would close the dialog.
        decor.setOnTouchListener((view, event) -> {
            float x = event.getX(), y = event.getY();
            if (x >= view.getPaddingLeft() && x < view.getWidth() - view.getPaddingRight()
                    && y >= view.getPaddingTop() && y < view.getHeight() - view.getPaddingBottom()) return false;
            MotionEvent outside = MotionEvent.obtain(event);
            if (event.getAction() == MotionEvent.ACTION_UP) outside.setAction(MotionEvent.ACTION_OUTSIDE);
            view.performClick();
            boolean took = dialog.onTouchEvent(outside);
            outside.recycle();
            return took;
        });
    }

    private static void stand(Window window, Rect half) {
        View decor = window.getDecorView();
        View page = StreamGlass.activityOf(window.getContext()).findViewById(android.R.id.content);
        // A dialog's place counts from the middle, or the foot, of what the system's bars leave.
        WindowInsetsCompat all = ViewCompat.getRootWindowInsets(page);
        Insets bars = all == null ? Insets.NONE : all.getInsets(WindowInsetsCompat.Type.systemBars());
        boolean book = half.height() == page.getHeight();
        int room = page.getHeight() - bars.bottom - Math.max(half.top, bars.top);
        int widest = Math.round(WIDEST_DP * page.getResources().getDisplayMetrics().density);
        WindowManager.LayoutParams at = window.getAttributes();
        int width = Math.min(half.width(), widest);
        decor.measure(View.MeasureSpec.makeMeasureSpec(width, View.MeasureSpec.EXACTLY),
                View.MeasureSpec.makeMeasureSpec(room, View.MeasureSpec.AT_MOST));
        int tall = decor.getMeasuredHeight();
        int height = tall >= room ? room : ViewGroup.LayoutParams.WRAP_CONTENT;
        int gravity = Gravity.CENTER_HORIZONTAL | (book ? Gravity.CENTER_VERTICAL : Gravity.BOTTOM);
        int x = half.centerX() - (bars.left + page.getWidth() - bars.right) / 2;
        int y = book ? 0 : Math.max(0, (room - tall) / 2);
        if (at.width == width && at.height == height && at.gravity == gravity && at.x == x && at.y == y) return;
        at.width = width;
        at.height = height;
        at.gravity = gravity;
        at.x = x;
        at.y = y;
        window.setAttributes(at);
    }
}

package com.limelight.ui;

import android.content.Context;
import android.graphics.Rect;
import android.util.AttributeSet;
import android.widget.FrameLayout;

/**
 * The root of a screen that lays out edge to edge. Its first child is the content, which the later children stand over. It tells the
 * screen the window's safe area.
 */
public class GlassHost extends FrameLayout {
    public GlassHost(Context context) {
        this(context, null);
    }

    public GlassHost(Context context, AttributeSet attrs) {
        super(context, attrs);
        setClipChildren(false);
    }

    /** Told the window's safe area: a screen lays out edge to edge and keeps its controls and text inside it. */
    public interface SafeAreaListener {
        void onSafeArea(int left, int top, int right, int bottom);
    }

    /** The fold of a half-open screen in this view's own pixels, or null on a flat one. */
    private Rect hinge;

    void setHinge(Rect hinge) {
        this.hinge = hinge;
    }

    /** Where a half-open screen folds, in this view's own pixels; null on a flat one. Nothing important stands on it. */
    public final Rect hinge() {
        return hinge;
    }

    /** The fold runs from the top to the foot: the screen is held like a book. */
    public static boolean isBook(Rect hinge) {
        return hinge != null && hinge.height() > hinge.width();
    }

    private SafeAreaListener safeAreaListener;
    private final int[] safeArea = new int[4];

    public void setSafeAreaListener(SafeAreaListener listener) {
        safeAreaListener = listener;
        listener.onSafeArea(safeArea[0], safeArea[1], safeArea[2], safeArea[3]);
    }

    void setSafeArea(int left, int top, int right, int bottom) {
        tellSafeArea(left, top, right, bottom);
    }

    /** Hands the page its room: on a half-open screen a page that is not laid out for two halves has the one nearer to the hands. */
    final void tellSafeArea(int left, int top, int right, int bottom) {
        if (hinge != null && !splits()) {
            Rect half = FoldHalf.of(hinge, getWidth(), getHeight(), getLayoutDirection() == LAYOUT_DIRECTION_RTL);
            left = Math.max(left, half.left);
            top = Math.max(top, half.top);
            right = Math.max(right, getWidth() - half.right);
        }
        report(left, top, right, bottom);
    }

    /** Whether the page puts its stage in one half and the rest in the other itself. */
    boolean splits() {
        return false;
    }

    private void report(int left, int top, int right, int bottom) {
        safeArea[0] = left;
        safeArea[1] = top;
        safeArea[2] = right;
        safeArea[3] = bottom;
        if (safeAreaListener != null) safeAreaListener.onSafeArea(left, top, right, bottom);
    }
}

/**
 * An activity that shows a stream full screen. AdaptiveLayout asks it which edges of the
 * display the video can use, including the space beside a camera cutout.
 */
package com.limelight.ui;

public interface StreamWindow {
    /** True when the video should cover the whole panel, cutout included. */
    boolean usesFullDisplayForVideo();

    /** If present this was built before connection, without changing the stream's own resources. */
    default android.content.Context preparedControls() { return null; }

    /** True when Fit would use the full width, possibly leaving space above or below the picture. */
    default boolean fitsFullWidth(int width, int height) {
        return false;
    }

    /** True for Safe fit: the video also keeps clear of rounded screen corners and the swipe-home strip. */
    default boolean keepsCornersClear() {
        return false;
    }

    /**
     * True in split screen or a free-form window smaller than the display. A multi-window
     * activity whose window still covers the whole display streams like a full-screen one.
     */
    boolean isWindowedStream();

    /**
     * The window this stream's dialogs stand on instead of its own, or null: a split screen side's own windows end at
     * its half, so its dialogs stand on a screen over both, and take their shape from that.
     */
    default android.view.Window dialogWindow() {
        return null;
    }

    /** {@link #dialogWindow} of a stream's activity; null for its own window, and for any other activity. */
    static android.view.Window dialogWindow(android.app.Activity owner) {
        return owner instanceof StreamWindow ? ((StreamWindow) owner).dialogWindow() : null;
    }

    /** Has a dialog's window, not shown yet, stand where {@code owner}'s dialogs do ({@link #dialogWindow}). */
    static void stand(android.view.Window window, android.app.Activity owner) {
        android.view.Window over = dialogWindow(owner);
        if (over != null && window != null) window.getAttributes().token = over.getAttributes().token;
    }

    /** Called when Safe Fit / cutout / hinge padding changes on the stream's root frame. */
    default void onSafeAreaChanged(int left, int top, int right, int bottom) {
    }
}

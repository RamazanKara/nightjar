package com.limelight.ui;

import android.view.Choreographer;

import com.limelight.binding.input.touch.TrackpadPointer;

/**
 * Keeps the pointer in the middle of a zoomed-in picture until the picture's edge is reached (nightjar#530), as Chrome
 * Remote Desktop's trackpad mode does. A move made here moves the picture with it at once. Where the PC placed the
 * pointer, or following only starts, the picture glides there on the display's frames; otherwise nothing runs. A pointer
 * the PC hides, as most games do, is not followed, and neither is one a finger, pen or mouse points with directly.
 */
public final class PointerFollow implements TrackpadPointer.Follower {
    /** The rest of a glide shrinks to a third in this time: a jump settles in a quarter of a second. */
    static final float GLIDE_MS = 70;
    private static final float SETTLED_PX = 0.5f;

    private final DesktopViewport viewport;
    private final Runnable apply;
    private final TrackpadPointer pointer;
    private Runnable whenNeeded = () -> { };
    private boolean enabled;
    private boolean following;
    // How far the picture still is from where the pointer wants it.
    private float restX, restY;
    private boolean frameScheduled;
    private long lastFrameNs;
    private final Choreographer.FrameCallback glide = this::glide;

    PointerFollow(DesktopViewport viewport, Runnable apply, TrackpadPointer pointer) {
        this.viewport = viewport;
        this.apply = apply;
        this.pointer = pointer;
    }

    /** {@code listener} runs when the pointer's position may be needed from the PC, or no longer. */
    public void setWhenNeeded(Runnable listener) {
        whenNeeded = listener;
    }

    public boolean isEnabled() {
        return enabled;
    }

    /** The player's choice. Turned on while zoomed in, the picture glides to the pointer; turned off, it stays. */
    public void setEnabled(boolean enabled) {
        this.enabled = enabled;
        whenNeeded.run();
        if (enabled) pointerChanged(false);
        else stop();
    }

    /** Whether the picture would move with a pointer whose position is known. */
    public boolean isZoomed() {
        return enabled && viewport.scale() > 1;
    }

    @Override
    public void steeredAgain() {
        if (!enabled) return;
        whenNeeded.run();
        pointerChanged(false);
    }

    @Override
    public void pointerChanged(boolean here) {
        if (!enabled) return;
        if (!isZoomed() || !pointer.canBeFollowed()) {
            stop();
            return;
        }
        if (!following || !here) {
            restX = viewport.x() - viewport.centredX(pointer.fractionX());
            restY = viewport.y() - viewport.centredY(pointer.fractionY());
        }
        following = true;
        show();
        scheduleIfUnsettled();
    }

    /** After a new layout (a turned or folded screen, the keyboard): the picture is where it belongs at once. */
    void settle() {
        if (!isZoomed() || !pointer.canBeFollowed()) return;
        stop();
        following = true;
        viewport.place(viewport.centredX(pointer.fractionX()), viewport.centredY(pointer.fractionY()));
    }

    /** A pinch zooms around the pointer. False while it is not followed: then the fingers are the middle. */
    boolean pinch(float factor) {
        if (!enabled || !pointer.canBeFollowed()) return false;
        float x = pointer.fractionX(), y = pointer.fractionY();
        viewport.zoom(factor, viewport.shownX(x), viewport.shownY(y), 1, DesktopViewport.MAX_SCALE);
        pointerChanged(true);
        return true;
    }

    private void show() {
        if (viewport.place(viewport.centredX(pointer.fractionX()) + restX,
                viewport.centredY(pointer.fractionY()) + restY)) apply.run();
    }

    private void scheduleIfUnsettled() {
        if (frameScheduled || (restX == 0 && restY == 0)) return;
        frameScheduled = true;
        Choreographer.getInstance().postFrameCallback(glide);
    }

    private void glide(long frameTimeNs) {
        frameScheduled = false;
        if (!isZoomed() || !pointer.canBeFollowed()) {
            stop();
            return;
        }
        float elapsedMs = lastFrameNs == 0 ? 16 : Math.max(0, Math.min(100, (frameTimeNs - lastFrameNs) / 1e6f));
        lastFrameNs = frameTimeNs;
        float left = (float) Math.exp(-elapsedMs / GLIDE_MS);
        restX *= left;
        restY *= left;
        if (Math.abs(restX) < SETTLED_PX && Math.abs(restY) < SETTLED_PX) {
            restX = restY = 0;
            lastFrameNs = 0;
        }
        show();
        scheduleIfUnsettled();
    }

    /** The picture stays where it is. */
    private void stop() {
        following = false;
        restX = restY = 0;
        lastFrameNs = 0;
        if (!frameScheduled) return;
        frameScheduled = false;
        Choreographer.getInstance().removeFrameCallback(glide);
    }
}

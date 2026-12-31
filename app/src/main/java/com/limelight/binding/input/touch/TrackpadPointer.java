package com.limelight.binding.input.touch;

import android.os.Handler;
import android.os.Looper;
import android.os.SystemClock;
import android.view.Choreographer;
import android.view.View;

import com.limelight.binding.input.AutomaticMouse;
import com.limelight.nvstream.NvConnection;
import com.limelight.ui.DesktopViewport;
import com.limelight.ui.LocalCursorView;
import com.limelight.ui.VideoScaling;

/**
 * Where relative finger movement goes: to the host as mouse moves, or, in Local cursor mode, to a
 * pointer drawn on this device whose absolute position is sent to the host. Also runs fling
 * momentum on the UI thread's frame callbacks, only while a glide is in progress. A physical mouse
 * drives the same pointer with the Local mouse cursor (nightjar#229) and in automatic mouse mode,
 * where the shared policy ({@link AutomaticMouse}) picks absolute or relative input instead of the
 * host's hide.
 */
public final class TrackpadPointer {
    /** The zoomed-in picture that moves with this pointer ({@link com.limelight.ui.PointerFollow}). */
    public interface Follower {
        /** {@code here}: this device moved it. Otherwise the PC placed it, or it was shown, hidden or taken over. */
        void pointerChanged(boolean here);
        /** A mouse, stick or trackpad finger moves the pointer again after a finger, pen or mouse pointed directly. */
        void steeredAgain();
    }

    private final NvConnection conn;
    private final View streamView;
    private final LocalCursorView cursorView;
    private final boolean absoluteMouseMode;
    private final PointerAcceleration acceleration;
    private final TouchMomentum momentum;
    private DesktopViewport viewport;
    private boolean touchLocalCursor;
    private boolean mouseLocalCursor;
    // Drawn only where the PC reports its cursor, while its moves still go out as relative ones.
    private boolean reportedCursor;
    private boolean positionReported;
    private boolean pointedDirectly;
    private Follower follower;
    private boolean cursorShown;
    private boolean hostCursorHidden;
    private boolean systemCursorVisible;
    /** Minimum idle window before host 0x5542 positions snap the local cursor after local motion. */
    private static final long HOST_SYNC_IDLE_MS = 150;
    private static final long MAX_HOST_SYNC_IDLE_MS = 1000;
    private long hostSyncIdleMs = HOST_SYNC_IDLE_MS;
    private int referenceWidth = 1, referenceHeight = 1;
    private float cursorX, cursorY;
    private long lastLocalMoveMs = -HOST_SYNC_IDLE_MS;
    private boolean hasLocalMove;
    private boolean frameScheduled;
    // Automatic mouse mode (docs/designs/30-automatic-mouse-mode.md §5.2): the decision in effect (AutomaticMouse.mode
    // and friends), what runs when it changes, and the policy's own timer (recentring ends). UI thread only.
    private AutomaticMouse automatic;
    private int decision;
    private Runnable decisionListener;
    private final int[] confinement = new int[4];
    private Handler handler;
    private final Runnable automaticUpdate = this::runAutomaticUpdate;
    private long scheduledUpdateAt = -1L;
    private int lastCursorVisibility = -1;
    private boolean hostHasConfinement;
    /**
     * How long after a finger or a controller moved the PC's cursor its moves count as theirs: a slow round trip.
     * They come back in single pixels, which must be followed and are no game putting its cursor back.
     */
    private static final long OTHER_POINTER_MS = 1000;
    private long otherPointerUntilMs;

    private final Choreographer.FrameCallback momentumFrame = new Choreographer.FrameCallback() {
        @Override
        public void doFrame(long frameTimeNanos) {
            frameScheduled = false;
            boolean more = momentum.step(frameTimeNanos / 1_000_000L);
            int dx = momentum.stepX(), dy = momentum.stepY();
            if (dx != 0 || dy != 0) moveBy(dx, dy);
            if (more) scheduleFrame();
        }
    };

    public TrackpadPointer(NvConnection conn, View streamView, LocalCursorView cursorView, boolean absoluteMouseMode,
                           PointerAcceleration acceleration, TouchMomentum momentum) {
        this.conn = conn;
        this.streamView = streamView;
        this.cursorView = cursorView;
        this.absoluteMouseMode = absoluteMouseMode;
        this.acceleration = acceleration;
        this.momentum = momentum;
    }

    public void setViewport(DesktopViewport viewport) {
        this.viewport = viewport;
    }

    public void setFollower(Follower follower) {
        this.follower = follower;
    }

    /** Null when acceleration is off. */
    public PointerAcceleration acceleration() {
        return acceleration;
    }

    /** Whether either touch or physical mouse local cursor rendering is active. */
    public boolean isLocalCursor() {
        return touchLocalCursor || isMouseLocalCursor() || reportedCursor;
    }

    /** Whether touchscreen gestures drive the drawn local cursor. */
    public boolean isTouchLocalCursor() {
        return touchLocalCursor;
    }

    /** Whether a physical mouse or touchpad drives the drawn local cursor (nightjar#229, or automatic mouse mode). */
    public boolean isMouseLocalCursor() {
        return mouseLocalCursor || automatic != null;
    }

    public void setReferenceSize(int width, int height) {
        if (width <= 0 || height <= 0) return;
        if (width != referenceWidth || height != referenceHeight) {
            cursorX = cursorX / referenceWidth * width;
            cursorY = cursorY / referenceHeight * height;
            referenceWidth = width;
            referenceHeight = height;
            if (automatic != null) automatic.setPicture(width, height);
        }
    }

    /**
     * Hands the physical mouse to automatic mouse mode for this stream, or back (null). {@code listener} runs on
     * the UI thread whenever the decision changes. Capture stays on: in absolute input the mouse moves this
     * pointer, drawn with the PC's cursor, and sends its position; in relative input it sends its motion.
     */
    public void setAutomaticMouse(AutomaticMouse mouse, Runnable listener) {
        boolean wasActive = isLocalCursor();
        uiHandler().removeCallbacks(automaticUpdate);
        scheduledUpdateAt = -1L;
        lastCursorVisibility = -1;
        hostHasConfinement = false;
        automatic = mouse;
        decisionListener = mouse != null ? listener : null;
        decision = mouse != null ? mouse.decision() : 0;
        onLocalCursorModeChanged(wasActive);
    }

    /** Automatic mouse mode's decision in effect (AutomaticMouse.mode, source, what is drawn), 0 without it. */
    public int mouseDecision() {
        return decision;
    }

    /** Turns touchscreen Local cursor mode on or off; the pointer starts at the centre of the stream. */
    public void setLocalCursor(boolean enabled) {
        stopMomentum();
        boolean wasActive = isLocalCursor();
        boolean enablingTouch = enabled && !touchLocalCursor;
        touchLocalCursor = enabled;
        if (enablingTouch) {
            // Clear any stale host-hidden state (for example from a prior mouse/automatic hide)
            // so switching to Local cursor shows the pointer immediately until the host says otherwise.
            hostCursorHidden = false;
        }
        onLocalCursorModeChanged(wasActive);
    }

    /** Turns physical mouse Local cursor rendering on or off independently of touchscreen mode (nightjar#229). */
    public void setMouseLocalCursor(boolean enabled) {
        boolean wasActive = isLocalCursor();
        mouseLocalCursor = enabled;
        onLocalCursorModeChanged(wasActive);
    }

    /**
     * Draws the PC's cursor where the PC reports it, so the zoomed-in picture can follow it, and leaves the input as it
     * is. Nothing is drawn before the first report. Local cursor and automatic mouse mode know the position themselves.
     */
    public void setReportedCursor(boolean enabled) {
        if (enabled == reportedCursor) return;
        boolean wasActive = isLocalCursor();
        reportedCursor = enabled;
        positionReported = false;
        onLocalCursorModeChanged(wasActive);
    }

    /** Whether the pointer is drawn from the PC's reports alone. */
    public boolean isReportedCursor() {
        return reportedCursor && !touchLocalCursor && !isMouseLocalCursor();
    }

    private void onLocalCursorModeChanged(boolean wasActive) {
        boolean active = isLocalCursor();
        if (active && !wasActive) {
            cursorX = referenceWidth / 2f;
            cursorY = referenceHeight / 2f;
            hasLocalMove = false;
        }
        setCursorShown(active);
    }

    /** Hides the drawn pointer (for example in picture-in-picture) without leaving the mode. */
    public void setCursorShown(boolean shown) {
        cursorShown = shown && isLocalCursor();
        if (cursorView == null) return;
        boolean drawn = cursorShown && !hidesCursor();
        int visibility = drawn ? View.VISIBLE : View.GONE;
        if (lastCursorVisibility != visibility) {
            lastCursorVisibility = visibility;
            cursorView.setVisibility(visibility);
            if (follower != null) follower.pointerChanged(false);
        }
        if (drawn) syncCursor();
    }

    /**
     * Nothing to draw: Android's own pointer shows, or the host hid its cursor. In automatic mouse mode the
     * decision says instead (the PC's cursor as this device's pointer, or as the sprite over a captured mouse),
     * and the shapes' hide plays no part.
     */
    private boolean hidesCursor() {
        if (systemCursorVisible || (isReportedCursor() && !positionReported)) return true;
        if (automatic != null && !touchLocalCursor) {
            return !AutomaticMouse.drawsLocalCursor(decision) && !AutomaticMouse.drawsSprite(decision);
        }
        return hostCursorHidden;
    }

    /** The host hid its cursor (host cursor shapes): draw nothing until it shows one again. */
    public void setHostCursorHidden(boolean hidden) {
        hostCursorHidden = hidden;
        setCursorShown(cursorShown);
    }

    /** Android's own system cursor is visible: avoid showing two cursors. */
    public void setSystemCursorVisible(boolean visible) {
        systemCursorVisible = visible;
        setCursorShown(cursorShown);
    }

    /** Scales the 0x5542 host-position settle window with stream RTT so WAN links do not rubber-band. */
    public void setHostSyncRttMs(long rttMs) {
        hostSyncIdleMs = rttMs >= 0
                ? Math.max(HOST_SYNC_IDLE_MS, Math.min(MAX_HOST_SYNC_IDLE_MS, rttMs + 100L))
                : HOST_SYNC_IDLE_MS;
    }

    /** Zoom of the desktop view, so the drawn pointer can follow the finger one to one. */
    public float zoomScale() {
        return viewport != null ? viewport.scale() : 1;
    }

    /** A new gesture's first finger landed. */
    public void touchDown() {
        stopMomentum();
        if (acceleration != null) acceleration.reset();
        if (touchLocalCursor) {
            lastLocalMoveMs = SystemClock.uptimeMillis();
            hasLocalMove = true;
            // The host pointer may have been moved by a mouse or the host itself since.
            sendCursorPosition();
        }
    }

    /**
     * Syncs the drawn pointer to an authoritative host cursor position (0x5542, normalized
     * 0..65535) when the user is not actively moving or flinging the local cursor.
     */
    public void syncHostPosition(boolean visible, int xNorm, int yNorm) {
        if (!isLocalCursor() || automatic != null || !visible) return;
        if (!isReportedCursor() && (isGliding()
                || (hasLocalMove && SystemClock.uptimeMillis() - lastLocalMoveMs < hostSyncIdleMs))) return;
        float clampedX = Math.max(0, Math.min(65535, xNorm)) / 65535f;
        float clampedY = Math.max(0, Math.min(65535, yNorm)) / 65535f;
        cursorX = clampedX * Math.max(0, referenceWidth - 1);
        cursorY = clampedY * Math.max(0, referenceHeight - 1);
        if (reportedCursor && !positionReported) {
            positionReported = true;
            setCursorShown(cursorShown);
        }
        if (follower != null) follower.pointerChanged(false);
        syncCursor();
    }

    /** A mouse, a stick or a finger on a trackpad moves the pointer from where it is: a zoomed-in picture may follow. */
    public void noteSteered() {
        if (!pointedDirectly) return;
        pointedDirectly = false;
        if (follower != null) follower.steeredAgain();
    }

    /** A finger, a pen or a mouse points at the picture itself, which must not move away under it. */
    public void notePointedDirectly() {
        if (pointedDirectly) return;
        pointedDirectly = true;
        if (follower != null) follower.pointerChanged(false);
    }

    public boolean isPointedDirectly() {
        return pointedDirectly;
    }

    /** Whether the pointer is on the picture, its place is known and it is being steered rather than pointed. */
    public boolean canBeFollowed() {
        return cursorShown && !hidesCursor() && !pointedDirectly;
    }

    /** The PC runs something that hides its cursor, as most games do. */
    public boolean isHiddenByHost() {
        return isLocalCursor() && hostCursorHidden;
    }

    /** The pointer's place in the picture, 0 to 1. */
    public float fractionX() { return cursorX / referenceWidth; }
    public float fractionY() { return cursorY / referenceHeight; }

    /** The controller mouse moved the PC's cursor beside the physical mouse (automatic mouse mode). */
    public void noteStickMove(int dx, int dy) {
        noteOtherPointer();
        noteSteered();
        if (automatic != null) automatic.stickMoved(SystemClock.uptimeMillis(), dx, dy);
    }

    /**
     * Whether the controller mouse is known to move a desktop's pointer, as the PC reports its cursor in automatic
     * mouse mode. False where nothing is reported: a stick may turn a game's view there.
     */
    public boolean stickMovesDesktop() {
        return automatic != null && automatic.stickMovesDesktop(SystemClock.uptimeMillis());
    }

    /** A finger or a controller moves the PC's cursor beside the physical mouse (automatic mouse mode). */
    public void noteOtherPointer() {
        otherPointerUntilMs = SystemClock.uptimeMillis() + OTHER_POINTER_MS;
    }

    public void moveBy(int dx, int dy) {
        if (!touchLocalCursor) noteOtherPointer();
        noteSteered();
        if (touchLocalCursor) {
            moveLocalClamped(dx, dy);
        } else if (absoluteMouseMode && referenceWidth > 1 && referenceHeight > 1) {
            conn.sendMouseMoveAsMousePosition((short) dx, (short) dy, (short) referenceWidth, (short) referenceHeight);
        } else {
            conn.sendMouseMove((short) dx, (short) dy);
        }
    }

    /**
     * Physical USB/Bluetooth mouse or touchpad relative motion (nightjar#229). When the PC cursor
     * is visible, moves the drawn local cursor at display refresh rate and sends its clamped stream
     * position; when the host hid the cursor (FPS camera look), sends raw relative deltas unclamped.
     */
    public void moveMouseBy(int dx, int dy) {
        stopMomentum();
        noteSteered();
        if (automatic != null) {
            moveAutomatic(dx, dy);
        } else if (mouseLocalCursor && !hostCursorHidden) {
            moveLocalClamped(dx, dy);
        } else if (!mouseLocalCursor && absoluteMouseMode && referenceWidth > 1 && referenceHeight > 1) {
            conn.sendMouseMoveAsMousePosition((short) dx, (short) dy, (short) referenceWidth, (short) referenceHeight);
        } else {
            conn.sendMouseMove((short) dx, (short) dy);
        }
    }

    /** Physical mouse absolute hover/pointer position when pointer capture is unavailable (nightjar#229). */
    public void moveMouseTo(float viewX, float viewY, int viewWidth, int viewHeight) {
        if (viewWidth <= 0 || viewHeight <= 0) return;
        stopMomentum();
        notePointedDirectly();
        float clampedX = Math.max(0f, Math.min(viewX, viewWidth));
        float clampedY = Math.max(0f, Math.min(viewY, viewHeight));
        if (automatic != null ? AutomaticMouse.mode(decision) == AutomaticMouse.MODE_ABSOLUTE
                : mouseLocalCursor && !hostCursorHidden) {
            lastLocalMoveMs = SystemClock.uptimeMillis();
            hasLocalMove = true;
            cursorX = (clampedX / viewWidth) * Math.max(0, referenceWidth - 1);
            cursorY = (clampedY / viewHeight) * Math.max(0, referenceHeight - 1);
            sendCursorPosition();
            syncCursor();
        } else {
            conn.sendMousePosition((short) clampedX, (short) clampedY, (short) viewWidth, (short) viewHeight);
        }
    }

    private void moveLocalClamped(int dx, int dy) {
        lastLocalMoveMs = SystemClock.uptimeMillis();
        hasLocalMove = true;
        cursorX = Math.max(0, Math.min(referenceWidth - 1, cursorX + dx));
        cursorY = Math.max(0, Math.min(referenceHeight - 1, cursorY + dy));
        sendCursorPosition();
        if (follower != null) follower.pointerChanged(true);
        syncCursor();
    }

    /**
     * Physical mouse motion in automatic mouse mode. The first motion after the PC hides, locks or keeps re-centring
     * its cursor switches to relative input before it is sent, and already goes to the game as relative motion. In
     * absolute input the pointer moves within the stream, and within the PC's clip while it confines a visible cursor.
     */
    private void moveAutomatic(int dx, int dy) {
        long now = SystemClock.uptimeMillis();
        if (automatic.localMotion(now)) {
            applyDecision(automatic.decision(), now);
            conn.sendMouseMove((short) dx, (short) dy);
        } else if (AutomaticMouse.mode(decision) == AutomaticMouse.MODE_ABSOLUTE) {
            lastLocalMoveMs = now;
            hasLocalMove = true;
            float minX = 0, minY = 0;
            float maxX = Math.max(0, referenceWidth - 1), maxY = Math.max(0, referenceHeight - 1);
            if (hostHasConfinement && automatic.confinement(now, confinement)) {
                minX = toPixels(confinement[0], referenceWidth);
                minY = toPixels(confinement[1], referenceHeight);
                maxX = toPixels(confinement[2], referenceWidth);
                maxY = toPixels(confinement[3], referenceHeight);
            }
            cursorX = Math.max(minX, Math.min(maxX, cursorX + dx));
            cursorY = Math.max(minY, Math.min(maxY, cursorY + dy));
            sendCursorPosition();
            if (follower != null) follower.pointerChanged(true);
            syncCursor();
        } else {
            // Relative input, or Captured until the PC's first state.
            conn.sendMouseMove((short) dx, (short) dy);
        }
    }

    /**
     * Automatic mouse mode: the PC's cursor state (0x5542 version 2, normalized, UI thread). The pointer follows a
     * move the PC made itself (a game placing its cursor, the controller mouse) and starts where the PC's cursor is
     * when absolute input returns; neither sends anything, as the PC's cursor is already there. Over a captured mouse
     * the sprite shows where the PC reports its visible cursor.
     */
    public void onCursorState(int flags, int xNorm, int yNorm, int clipLeft, int clipTop, int clipRight, int clipBottom) {
        if (automatic == null) return;
        hostHasConfinement = (flags & AutomaticMouse.CLIPPED) != 0;
        long now = SystemClock.uptimeMillis();
        if (now < otherPointerUntilMs) flags |= AutomaticMouse.OTHER_POINTER;
        boolean local = AutomaticMouse.mode(decision) == AutomaticMouse.MODE_ABSOLUTE;
        long follow = automatic.state(now, flags, xNorm, yNorm, clipLeft, clipTop, clipRight, clipBottom,
                local ? normalized(cursorX, referenceWidth) : -1, local ? normalized(cursorY, referenceHeight) : -1,
                echoTolerance());
        if (follow != AutomaticMouse.NONE) placeAt(AutomaticMouse.x(follow), AutomaticMouse.y(follow));
        int next = automatic.decision();
        if (AutomaticMouse.mode(next) == AutomaticMouse.MODE_RELATIVE && (flags & AutomaticMouse.VISIBLE) != 0) {
            placeAt(xNorm, yNorm);
        }
        applyDecision(next, now);
    }

    /** After each physical mouse button change is sent: absolute input returns only once every button is up. */
    public void mouseButtonsHeld(boolean held) {
        if (automatic == null) return;
        long now = SystemClock.uptimeMillis();
        applyDecision(automatic.buttonsHeld(now, held), now);
    }

    /** The mouse mode hotkey in automatic mouse mode: the other mode, locked. False while it is unavailable. */
    public boolean flipAndLockMouseMode() {
        if (automatic == null) return false;
        long now = SystemClock.uptimeMillis();
        if (!automatic.flipAndLock(now)) return false;
        applyDecision(automatic.decision(), now);
        return true;
    }

    /** The lock hotkey in automatic mouse mode: lock the current mode, or back to automatic. False while unavailable. */
    public boolean toggleMouseModeLock() {
        if (automatic == null) return false;
        long now = SystemClock.uptimeMillis();
        if (!automatic.toggleLock(now)) return false;
        applyDecision(automatic.decision(), now);
        return true;
    }

    /**
     * Takes a new decision. On a switch to absolute input the pointer starts where the PC's cursor is, with nothing
     * sent. Then what is drawn, the policy's next timer and the listener.
     */
    private void applyDecision(int next, long now) {
        int previous = decision;
        decision = next;
        if (AutomaticMouse.mode(next) == AutomaticMouse.MODE_ABSOLUTE
                && AutomaticMouse.mode(previous) != AutomaticMouse.MODE_ABSOLUTE) {
            long warp = automatic.warpTarget();
            if (warp != AutomaticMouse.NONE) placeAt(AutomaticMouse.x(warp), AutomaticMouse.y(warp));
        }
        setCursorShown(cursorShown);
        long at = automatic.nextUpdate();
        long targetAt = at >= 0 ? Math.max(at, now) : -1L;
        if (targetAt != scheduledUpdateAt) {
            Handler ui = uiHandler();
            ui.removeCallbacks(automaticUpdate);
            scheduledUpdateAt = targetAt;
            if (targetAt >= 0) {
                ui.postAtTime(automaticUpdate, targetAt);
            }
        }
        if (next != previous && decisionListener != null) decisionListener.run();
    }

    private void runAutomaticUpdate() {
        scheduledUpdateAt = -1L;
        if (automatic == null) return;
        long now = SystemClock.uptimeMillis();
        applyDecision(automatic.update(now), now);
    }

    /** The echo tolerance for this stream drawn at the stream view's size, desktop zoom included. */
    private long echoTolerance() {
        float viewWidth = streamView.getWidth() * zoomScale();
        return AutomaticMouse.echoTolerance(referenceWidth, referenceHeight,
                viewWidth > 0 ? referenceWidth / viewWidth : 1f);
    }

    private void placeAt(int xNorm, int yNorm) {
        cursorX = toPixels(xNorm, referenceWidth);
        cursorY = toPixels(yNorm, referenceHeight);
        if (follower != null) follower.pointerChanged(false);
        syncCursor();
    }

    /** A normalized coordinate (0..65535 across the stream, as 0x5542 has it) in stream pixels. */
    static float toPixels(int norm, int extent) {
        return Math.max(0, Math.min(65535, norm)) / 65535f * Math.max(0, extent - 1);
    }

    /** A stream pixel normalized like 0x5542. */
    static int normalized(float pixel, int extent) {
        return Math.max(0, Math.min(65535, Math.round(pixel * 65535f / Math.max(1, extent - 1))));
    }

    private Handler uiHandler() {
        if (handler == null) handler = new Handler(Looper.getMainLooper());
        return handler;
    }

    public void track(int dx, int dy, long timeMs) {
        if (momentum != null) momentum.track(dx, dy, timeMs);
    }

    /** The finger that moved the pointer lifted at timeMs after a plain move. */
    public void release(long timeMs) {
        if (momentum != null && momentum.release(timeMs)) scheduleFrame();
    }

    public void stopMomentum() {
        if (momentum != null) momentum.stop();
        if (frameScheduled) {
            frameScheduled = false;
            Choreographer.getInstance().removeFrameCallback(momentumFrame);
        }
    }

    public boolean isGliding() {
        return momentum != null && momentum.isActive();
    }

    /** Places the drawn pointer over the stream pixel it points at, including desktop zoom and pan. */
    public void syncCursor() {
        if (!cursorShown || cursorView == null) return;
        float scale = 1, panX = 0, panY = 0;
        if (viewport != null) {
            scale = viewport.scale();
            panX = viewport.x();
            panY = viewport.y();
        }
        // The stream view is the video's rectangle in every scaling mode, so this holds for all of them.
        float x = VideoScaling.toScreen(cursorX, referenceWidth, streamView.getX(), streamView.getWidth(), scale, panX);
        float y = VideoScaling.toScreen(cursorY, referenceHeight, streamView.getY(), streamView.getHeight(), scale, panY);
        // A host shape in automatic mouse mode is as large as the PC's cursor in the video.
        if (streamView.getWidth() > 0) cursorView.setStreamScale(streamView.getWidth() * scale / referenceWidth);
        cursorView.moveTo(x, y);
    }

    float cursorX() {
        return cursorX;
    }

    float cursorY() {
        return cursorY;
    }

    private void sendCursorPosition() {
        short x = (short) cursorX, y = (short) cursorY;
        conn.sendMousePosition(x, y, (short) referenceWidth, (short) referenceHeight);
        // Automatic mouse mode tells the PC's report of this position coming back from a move of its own.
        if (automatic != null) automatic.noteSent(normalized(x, referenceWidth), normalized(y, referenceHeight));
    }

    private void scheduleFrame() {
        if (frameScheduled) return;
        frameScheduled = true;
        Choreographer.getInstance().postFrameCallback(momentumFrame);
    }
}

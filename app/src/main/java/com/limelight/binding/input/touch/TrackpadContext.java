package com.limelight.binding.input.touch;

import android.os.Handler;
import android.os.Looper;
import android.view.Choreographer;
import android.view.MotionEvent;
import android.view.View;

import com.limelight.nvstream.NvConnection;
import com.limelight.nvstream.input.MouseButtonPacket;

/**
 * Tap-to-click, double-tap drag, two-finger scroll and flick momentum for a physical touchpad (a
 * keyboard cover's, for example) whose finger touches reach the stream as SOURCE_TOUCHPAD events.
 * Ported from Artemis (ClassicOldSong/moonlight-android).
 */
public class TrackpadContext implements TouchContext {
    private double pendingDeltaX = 0;
    private double pendingDeltaY = 0;
    private int lastTouchX = 0;
    private int lastTouchY = 0;
    private int originalTouchX = 0;
    private int originalTouchY = 0;
    private long originalTouchTime = 0;
    private boolean cancelled;
    private boolean confirmedMove;
    private boolean confirmedDrag;
    private boolean confirmedScroll;
    private double distanceMoved;
    private int pointerCount;
    private boolean gestureNonTap = false;
    private int maxPointerCountInGesture;
    private boolean isClickPending;
    private byte pendingClickButton = MouseButtonPacket.BUTTON_LEFT;
    private byte activeDragButton = MouseButtonPacket.BUTTON_LEFT;
    private boolean isDblClickPending;
    private boolean isFlicking;
    private double velocityX = 0.0;
    private double velocityY = 0.0;
    // Scrolling is linear in the finger movement, so it has its own velocity and no acceleration.
    private double scrollVelocityX = 0.0;
    private double scrollVelocityY = 0.0;
    private double scrollRemainderX, scrollRemainderY;
    private float scrollSpeed = 0.5f;
    // Input units per millimetre of finger travel, so scrolling feels the same on any touchpad or screen.
    private float unitsPerMm = 10f;
    // A touchscreen scrolls per screen pixel rather than per millimetre; see TOUCHSCREEN_SCROLL_UNITS_PER_PIXEL.
    private boolean scrollsPerPixel;
    private long lastMoveTime;
    private boolean isScrollTransitioning = false;

    private final NvConnection conn;
    private final int actionIndex;
    private final Handler handler;

    private View view;
    private TrackpadPointer localMousePointer;
    private MoveScale moveScale;
    private float moveScaleX = 1, moveScaleY = 1;
    private double moveRemainderX, moveRemainderY;
    private int referenceWidth, referenceHeight;
    private boolean swapAxis = false;
    private float sensitivityX = 1;
    private float sensitivityY = 1;

    /** Shared across paired finger contexts (actionIndex 0 & 1) so scroll and middle-click state latches until all fingers lift. */
    public static final class GestureState {
        boolean scrolled;
        boolean middleClicked;
        boolean moved;
        final float[] startX = new float[3], startY = new float[3];
    }

    private GestureState gestureState = new GestureState();
    private boolean multiTapButtonUpPending;
    private byte multiTapButton = MouseButtonPacket.BUTTON_RIGHT;
    private float tapSlop = TAP_MOVEMENT_THRESHOLD;

    private static final int TAP_MOVEMENT_THRESHOLD = 30;
    private static final int TAP_MOVEMENT_THRESHOLD_DP = 12;
    private static final int TAP_TIME_THRESHOLD = 230;
    private static final int CLICK_RELEASE_DELAY = 160;
    private static final int MULTI_TAP_RELEASE_DELAY = 100;
    // Unit: millimetres/ms.
    private static final double SCROLL_FLICK_THRESHOLD = 0.1;
    // High-resolution scroll units (120 is one notch) per millimetre of finger travel at 100%;
    // the default setting is 50%.
    private static final double SCROLL_UNITS_PER_MM = 1.2;
    // High-resolution scroll units per screen pixel at 100%. The normal trackpad mode sends 5 units per
    // pixel at its default speed (RelativeTouchContext SCROLL_SPEED_FACTOR), so this is 5 at the default 50%.
    // Per pixel rather than per millimetre, so the feel does not depend on the screen's density.
    private static final double TOUCHSCREEN_SCROLL_UNITS_PER_PIXEL = 10.0;
    private static final double HORIZONTAL_SCROLL_RATIO = 2.0 / 3.0;
    private static final double ACCELERATION_THRESHOLD = 8.0;
    private static final double FLICK_FRICTION = 0.93;
    // Unit: pixels/ms.
    private static final double FLICK_THRESHOLD = 0.8;
    private static final int MOMENTUM_FRAME_INTERVAL_MS = 10;
    private static final double MOMENTUM_TAU_MS = -MOMENTUM_FRAME_INTERVAL_MS / Math.log(FLICK_FRICTION);
    private static final long MOMENTUM_MAX_STEP_MS = 50L;
    private static final int FLICK_VELOCITY_DECAY_TIMEOUT_MS = 50;
    private static final int SCROLL_TRANSITION_TIMEOUT_MS = 200;

    private boolean momentumFrameScheduled;
    private boolean scrollMomentumActive;
    private long lastMomentumFrameMs = -1L;

    public TrackpadContext(NvConnection conn, int actionIndex) {
        this.conn = conn;
        this.actionIndex = actionIndex;
        this.handler = new Handler(Looper.getMainLooper());
    }

    /**
     * @param swapAxis swap X and Y of the touchpad before the sensitivity applies
     * @param sensitivityX percent, negative flips the axis
     * @param sensitivityY percent, negative flips the axis
     * @param speed percent from Mouse speed, applied on top of the sensitivity
     * @param view stream view used to send movement as a position, or null to send it as relative movement
     */
    public TrackpadContext(NvConnection conn, int actionIndex, boolean swapAxis, int sensitivityX, int sensitivityY,
                           int speed, View view) {
        this(conn, actionIndex);
        this.swapAxis = swapAxis;
        this.sensitivityX = (float) sensitivityX / 100 * speed / 100;
        this.sensitivityY = (float) sensitivityY / 100 * speed / 100;
        this.view = view;
        if (view != null) {
            setDensity(view.getResources().getDisplayMetrics().density);
        }
    }

    /** Scales tap movement slop with screen density (~12 dp). */
    public void setDensity(float density) {
        if (density > 0f) {
            this.tapSlop = Math.max(12f, TAP_MOVEMENT_THRESHOLD_DP * density);
        }
    }

    /** Shares gesture scroll latch state across paired finger contexts. */
    public void setGestureState(GestureState state) {
        if (state != null) {
            this.gestureState = state;
        }
    }

    /** Extra scale for pointer movement only, read at the start of each touch; scrolling is not scaled. */
    public interface MoveScale {
        float x();
        float y();
    }

    /**
     * For a touchscreen: movement is scaled from screen pixels to the stream's resolution (and by
     * the trackpad speed), and sent as a position over the stream size when {@code absolute} is set.
     */
    public TrackpadContext(NvConnection conn, int actionIndex, boolean absolute, int referenceWidth, int referenceHeight,
                           MoveScale moveScale) {
        this(conn, actionIndex);
        this.moveScale = moveScale;
        this.scrollsPerPixel = true;
        this.referenceWidth = absolute ? referenceWidth : 0;
        this.referenceHeight = absolute ? referenceHeight : 0;
    }

    /** Resolution of the input in units per millimetre; ignored when not positive. */
    public void setUnitsPerMm(float unitsPerMm) {
        if (unitsPerMm > 0) {
            this.unitsPerMm = unitsPerMm;
        }
    }

    private double scrollGainY() {
        if (scrollsPerPixel) {
            return TOUCHSCREEN_SCROLL_UNITS_PER_PIXEL * scrollSpeed;
        }
        return SCROLL_UNITS_PER_MM * scrollSpeed / unitsPerMm;
    }

    private double scrollGainX() {
        return scrollGainY() * HORIZONTAL_SCROLL_RATIO;
    }

    /** @param percent how far two-finger scrolling goes per finger movement, from Trackpad Scroll Speed */
    public void setScrollSpeed(int percent) {
        this.scrollSpeed = percent / 100f;
    }

    /**
     * Sends scrolling in high-resolution units, keeping the fractions for the next call. An axis
     * that is not sent drops its fraction.
     */
    private void sendScroll(double unitsX, double unitsY, boolean horizontal, boolean vertical) {
        scrollRemainderX = horizontal ? scrollRemainderX + unitsX : 0;
        scrollRemainderY = vertical ? scrollRemainderY + unitsY : 0;
        short x = (short) scrollRemainderX;
        short y = (short) scrollRemainderY;
        scrollRemainderX -= x;
        scrollRemainderY -= y;
        if (x != 0) {
            conn.sendMouseHighResHScroll(x);
        }
        if (y != 0) {
            conn.sendMouseHighResScroll(y);
        }
    }

    /** Routes physical touchpad movement through {@link TrackpadPointer} when local mouse cursor is on. */
    public void setLocalMousePointer(TrackpadPointer pointer) {
        this.localMousePointer = pointer;
    }

    private void sendMove(short deltaX, short deltaY) {
        // Scale here rather than on the raw deltas so that scrolling keeps its own speed.
        moveRemainderX += deltaX * moveScaleX;
        moveRemainderY += deltaY * moveScaleY;
        short x = (short) moveRemainderX;
        short y = (short) moveRemainderY;
        moveRemainderX -= x;
        moveRemainderY -= y;
        if (x == 0 && y == 0) {
            return;
        }
        if (localMousePointer != null) localMousePointer.noteSteered();
        if (localMousePointer != null && localMousePointer.isMouseLocalCursor()) {
            localMousePointer.moveMouseBy(x, y);
        } else if (referenceWidth > 0) {
            conn.sendMouseMoveAsMousePosition(x, y, (short) referenceWidth, (short) referenceHeight);
        } else if (view != null) {
            conn.sendMouseMoveAsMousePosition(x, y, (short) view.getWidth(), (short) view.getHeight());
        } else {
            conn.sendMouseMove(x, y);
        }
    }

    private final Runnable scrollTransitionRunnable = new Runnable() {
        @Override
        public void run() {
            isScrollTransitioning = false;
        }
    };

    private final Runnable clickReleaseRunnable = new Runnable() {
        @Override
        public void run() {
            if (isClickPending) {
                conn.sendMouseButtonUp(pendingClickButton);
                isClickPending = false;
            }
            isDblClickPending = false;
        }
    };

    private final Runnable multiTapReleaseRunnable = new Runnable() {
        @Override
        public void run() {
            if (multiTapButtonUpPending) {
                multiTapButtonUpPending = false;
                conn.sendMouseButtonUp(multiTapButton);
            }
        }
    };

    private void flushPendingMultiTapRelease() {
        if (multiTapButtonUpPending) {
            handler.removeCallbacks(multiTapReleaseRunnable);
            multiTapButtonUpPending = false;
            conn.sendMouseButtonUp(multiTapButton);
        }
    }

    private void sendHeldMultiTapClick(byte button) {
        flushPendingMultiTapRelease();
        conn.sendMouseButtonDown(button);
        multiTapButton = button;
        multiTapButtonUpPending = true;
        handler.postDelayed(multiTapReleaseRunnable, MULTI_TAP_RELEASE_DELAY);
    }

    private void clearGestureRunnables() {
        stopMomentumCallback();
        handler.removeCallbacks(clickReleaseRunnable);
        handler.removeCallbacks(scrollTransitionRunnable);
    }

    private void startMomentum(boolean scroll) {
        scrollMomentumActive = scroll;
        isFlicking = true;
        lastMomentumFrameMs = -1L;
        scheduleMomentumFrame();
    }

    private void scheduleMomentumFrame() {
        if (momentumFrameScheduled) {
            return;
        }
        momentumFrameScheduled = true;
        Choreographer.getInstance().postFrameCallback(momentumFrameCallback);
    }

    private void stopMomentumCallback() {
        if (momentumFrameScheduled) {
            momentumFrameScheduled = false;
            Choreographer.getInstance().removeFrameCallback(momentumFrameCallback);
        }
    }

    private final Choreographer.FrameCallback momentumFrameCallback = new Choreographer.FrameCallback() {
        @Override
        public void doFrame(long frameTimeNanos) {
            momentumFrameScheduled = false;
            if (!isFlicking) {
                return;
            }
            long frameMs = frameTimeNanos / 1_000_000L;
            if (lastMomentumFrameMs < 0L) {
                lastMomentumFrameMs = frameMs;
                scheduleMomentumFrame();
                return;
            }
            long elapsedMs = Math.max(0L, Math.min(MOMENTUM_MAX_STEP_MS, frameMs - lastMomentumFrameMs));
            lastMomentumFrameMs = frameMs;
            if (elapsedMs == 0L) {
                scheduleMomentumFrame();
                return;
            }
            double decay = Math.exp(-elapsedMs / MOMENTUM_TAU_MS);
            double travel = MOMENTUM_TAU_MS * (1.0 - decay);

            if (scrollMomentumActive) {
                double frameX = scrollVelocityX * travel;
                double frameY = scrollVelocityY * travel;
                double unitsX = -frameX * scrollGainX();
                double unitsY = frameY * scrollGainY();

                if (Math.abs(frameX) > Math.abs(frameY)) {
                    sendScroll(unitsX, unitsY, true, Math.abs(frameY) * 1.05 > Math.abs(frameX));
                } else {
                    sendScroll(unitsX, unitsY, Math.abs(frameX) * 1.05 >= Math.abs(frameY), true);
                }

                scrollVelocityX *= decay;
                scrollVelocityY *= decay;

                double stepXPer10Ms = scrollVelocityX * MOMENTUM_FRAME_INTERVAL_MS * scrollGainX();
                double stepYPer10Ms = scrollVelocityY * MOMENTUM_FRAME_INTERVAL_MS * scrollGainY();
                if (Math.hypot(stepXPer10Ms, stepYPer10Ms) < 0.5) {
                    isFlicking = false;
                }
            } else {
                pendingDeltaX += velocityX * travel;
                pendingDeltaY += velocityY * travel;

                short intDeltaX = (short) pendingDeltaX;
                short intDeltaY = (short) pendingDeltaY;

                if (intDeltaX != 0 || intDeltaY != 0) {
                    sendMove(intDeltaX, intDeltaY);
                    pendingDeltaX -= intDeltaX;
                    pendingDeltaY -= intDeltaY;
                }

                velocityX *= decay;
                velocityY *= decay;

                if (Math.sqrt(velocityX * velocityX + velocityY * velocityY) * MOMENTUM_FRAME_INTERVAL_MS < 0.5) {
                    isFlicking = false;
                    if (confirmedDrag) {
                        conn.sendMouseButtonUp(activeDragButton);
                        confirmedDrag = false;
                    }
                }
            }

            if (isFlicking) {
                scheduleMomentumFrame();
            }
        }
    };

    @Override
    public int getActionIndex() {
        return actionIndex;
    }

    /** Only the first two fingers have move contexts. Watch all three until the first lift,
     * including batched samples and the final coordinates carried by POINTER_UP. */
    public void observeThreeFingerTap(MotionEvent event, float scale) {
        if (event.getPointerCount() != 3 || gestureState.moved) return;
        if (event.getActionMasked() == MotionEvent.ACTION_POINTER_DOWN) {
            for (int finger = 0; finger < 3; finger++) {
                gestureState.startX[finger] = event.getX(finger);
                gestureState.startY[finger] = event.getY(finger);
            }
            return;
        }
        int history = event.getHistorySize();
        for (int i = 0; i <= history; i++) {
            for (int finger = 0; finger < 3; finger++) {
                float x = i == history ? event.getX(finger) : event.getHistoricalX(finger, i);
                float y = i == history ? event.getY(finger) : event.getHistoricalY(finger, i);
                if (Math.abs(x - gestureState.startX[finger]) * scale > tapSlop ||
                        Math.abs(y - gestureState.startY[finger]) * scale > tapSlop) {
                    gestureState.moved = true;
                    return;
                }
            }
        }
    }

    private boolean isWithinTapBounds(int touchX, int touchY) {
        int xDelta = Math.abs(touchX - originalTouchX);
        int yDelta = Math.abs(touchY - originalTouchY);
        return xDelta <= tapSlop && yDelta <= tapSlop;
    }

    private boolean isTap(long eventTime) {
        if (confirmedDrag || confirmedMove || confirmedScroll || gestureState.scrolled) {
            return false;
        }

        if (actionIndex + 1 != maxPointerCountInGesture) {
            return false;
        }

        long timeDelta = eventTime - originalTouchTime;
        return isWithinTapBounds(lastTouchX, lastTouchY) && timeDelta <= TAP_TIME_THRESHOLD;
    }

    private byte getMouseButtonIndex() {
        if (pointerCount == 2) {
            return MouseButtonPacket.BUTTON_RIGHT;
        } else if (pointerCount == 3) {
            return MouseButtonPacket.BUTTON_MIDDLE;
        } else {
            return MouseButtonPacket.BUTTON_LEFT;
        }
    }

    /** Moves this context onto the finger now at its index after another one lifted, without a click. */
    public void handOffPointer(int eventX, int eventY, long eventTime) {
        originalTouchX = lastTouchX = eventX;
        originalTouchY = lastTouchY = eventY;
        pendingDeltaX = pendingDeltaY = 0;
        lastMoveTime = eventTime;
    }

    /**
     * A stationary three-finger tap clicks middle once when any finger lifts first. The handler calls
     * this for the second or third finger; the primary finger keeps its existing touchDownEvent path.
     */
    public boolean middleTapAfterLift(long eventTime) {
        if (cancelled || pointerCount != 2 || maxPointerCountInGesture != 3
                || gestureState.moved || gestureState.middleClicked) {
            return false;
        }
        long elapsed = eventTime - originalTouchTime;
        boolean tapEligible = !gestureNonTap
                && !gestureState.scrolled
                && !confirmedMove
                && !confirmedScroll
                && !confirmedDrag
                && !isDblClickPending
                && !isClickPending
                && elapsed > 0
                && elapsed <= TAP_TIME_THRESHOLD;
        if (!tapEligible) {
            return false;
        }
        sendHeldMultiTapClick(MouseButtonPacket.BUTTON_MIDDLE);
        isClickPending = false;
        isDblClickPending = false;
        confirmedDrag = false;
        gestureState.middleClicked = true;
        return true;
    }

    @Override
    public boolean touchDownEvent(int eventX, int eventY, long eventTime, boolean isNewFinger) {
        if (moveScale != null) {
            // The view may have been resized since the last touch.
            moveScaleX = moveScale.x();
            moveScaleY = moveScale.y();
        }
        if (isFlicking) {
            isFlicking = false;
            clearGestureRunnables();
            if (confirmedDrag) {
                conn.sendMouseButtonUp(activeDragButton);
                confirmedDrag = false;
            }
        }

        originalTouchX = lastTouchX = eventX;
        originalTouchY = lastTouchY = eventY;

        pendingDeltaX = pendingDeltaY = 0;

        if (isNewFinger) {
            // A completely new gesture has started.
            // Cancel any pending scroll->move transition.
            gestureNonTap = false;
            if (pointerCount <= 1) {
                gestureState.scrolled = false;
                gestureState.middleClicked = false;
                gestureState.moved = false;
            }
            handler.removeCallbacks(scrollTransitionRunnable);
            isScrollTransitioning = false;
            maxPointerCountInGesture = pointerCount;
            originalTouchTime = eventTime;
            if (confirmedDrag) {
                conn.sendMouseButtonUp(activeDragButton);
            }
            cancelled = confirmedMove = confirmedScroll = confirmedDrag = isDblClickPending = false;
            distanceMoved = 0;
            velocityX = 0;
            velocityY = 0;
            scrollVelocityX = 0;
            scrollVelocityY = 0;
            scrollRemainderX = 0;
            scrollRemainderY = 0;
            lastMoveTime = eventTime;
            if (isClickPending) {
                isClickPending = false;
                isDblClickPending = true;
                confirmedDrag = true;
                activeDragButton = pendingClickButton;
            }
        } else {
            long elapsed = eventTime - originalTouchTime;
            boolean tapEligible = !gestureNonTap
                    && !gestureState.scrolled
                    && !confirmedMove
                    && !confirmedScroll
                    && !confirmedDrag
                    && !isDblClickPending
                    && !isClickPending
                    && elapsed >= 0
                    && elapsed <= TAP_TIME_THRESHOLD;
            if (pointerCount == 2 && maxPointerCountInGesture == 3 && !gestureState.moved
                    && !gestureState.middleClicked && tapEligible) {
                sendHeldMultiTapClick(MouseButtonPacket.BUTTON_MIDDLE);
                isClickPending = false;
                isDblClickPending = false;
                confirmedDrag = false;
                gestureState.middleClicked = true;
            // Second finger released, should trigger right click with a 100ms hold so polled games see it
            } else if (pointerCount == 1 && maxPointerCountInGesture == 2 && !gestureState.middleClicked && tapEligible) {
                sendHeldMultiTapClick(MouseButtonPacket.BUTTON_RIGHT);
                isClickPending = false;
                isDblClickPending = false;
                confirmedDrag = false;
            }
        }

        originalTouchX = lastTouchX = eventX;
        originalTouchY = lastTouchY = eventY;

        pendingDeltaX = pendingDeltaY = 0;

        return true;
    }

    @Override
    public void touchUpEvent(int eventX, int eventY, long eventTime) {
        if (cancelled) {
            return;
        }

        // Decay velocity based on time since last move event to avoid
        // flicks when the user pauses before lifting their finger.
        long timeSinceLastMove = eventTime - lastMoveTime;
        if (timeSinceLastMove > 0) {
            double decay = Math.max(0.0, 1.0 - (double)timeSinceLastMove / FLICK_VELOCITY_DECAY_TIMEOUT_MS);
            velocityX *= decay;
            velocityY *= decay;
            scrollVelocityX *= decay;
            scrollVelocityY *= decay;
        }

        byte buttonIndex = getMouseButtonIndex();

        if (isDblClickPending) {
            clearGestureRunnables();
            conn.sendMouseButtonUp(activeDragButton);
            conn.sendMouseButtonDown(activeDragButton);
            conn.sendMouseButtonUp(activeDragButton);
            isClickPending = false;
            isDblClickPending = false;
            confirmedDrag = false;
            gestureNonTap = true;
        }
        else if (confirmedDrag) {
            clearGestureRunnables();

            double speed = Math.sqrt(velocityX * velocityX + velocityY * velocityY);
            if (speed > FLICK_THRESHOLD) {
                startMomentum(false);
            } else {
                conn.sendMouseButtonUp(activeDragButton);
                confirmedDrag = false;
            }
            gestureNonTap = true;
        }
        else if (isTap(eventTime)) {
            if (buttonIndex == MouseButtonPacket.BUTTON_MIDDLE) {
                gestureState.middleClicked = true;
            }
            conn.sendMouseButtonDown(buttonIndex);
            isClickPending = true;
            pendingClickButton = buttonIndex;

            clearGestureRunnables();
            handler.postDelayed(clickReleaseRunnable, CLICK_RELEASE_DELAY);
        }
        else if (confirmedMove) {
            // This was a move/scroll that wasn't a drag or tap. Let's see if we should flick.
            double speed = Math.sqrt(velocityX * velocityX + velocityY * velocityY);
            if (confirmedScroll) {
                if (Math.hypot(scrollVelocityX, scrollVelocityY) / unitsPerMm > SCROLL_FLICK_THRESHOLD) {
                    startMomentum(true);
                }
            } else if (speed > FLICK_THRESHOLD) {
                // A 1-finger move can flick. A >1 finger move or post-scroll lift shouldn't cause a mouse move flick.
                if (maxPointerCountInGesture == 1 && !gestureState.scrolled) {
                    startMomentum(false);
                }
            }
        }
    }

    @Override
    public boolean touchMoveEvent(int eventX, int eventY, long eventTime) {
        if (cancelled) {
            return true;
        }

        if (eventX != lastTouchX || eventY != lastTouchY) {
            long deltaTime = eventTime - lastMoveTime;

            checkForConfirmedMove(eventX, eventY);
            if (confirmedMove) gestureState.moved = true;

            if (isDblClickPending) {
                isDblClickPending = false;
                confirmedDrag = true;
            }

            int rawDeltaX = eventX - lastTouchX;
            int rawDeltaY = eventY - lastTouchY;
            int absDeltaX, absDeltaY;

            double magnitude = Math.sqrt(rawDeltaX * rawDeltaX + rawDeltaY * rawDeltaY);
            double precisionMultiplier = Math.cbrt(magnitude / ACCELERATION_THRESHOLD);

            float deltaX, deltaY;
            if (swapAxis) {
                deltaY = rawDeltaX;
                deltaX = rawDeltaY;

                absDeltaX = Math.abs(rawDeltaY);
                absDeltaY = Math.abs(rawDeltaX);
            } else {
                deltaX = rawDeltaX;
                deltaY = rawDeltaY;

                absDeltaX = Math.abs(rawDeltaX);
                absDeltaY = Math.abs(rawDeltaY);
            }

            // Scrolling follows the finger linearly: no acceleration, but the axis swap, direction
            // and sensitivity of the touchpad still apply.
            float scrollDeltaX = deltaX * sensitivityX;
            float scrollDeltaY = deltaY * sensitivityY;

            deltaX *= precisionMultiplier;
            deltaY *= precisionMultiplier;

            deltaX *= sensitivityX;
            deltaY *= sensitivityY;

            // Update velocity for flicking
            if (deltaTime > 0 && (confirmedMove || confirmedDrag)) {
                double currentVelocityX = deltaX / deltaTime;
                double currentVelocityY = deltaY / deltaTime;

                if (velocityX == 0 && velocityY == 0) {
                    // First measurement
                    velocityX = currentVelocityX;
                    velocityY = currentVelocityY;
                } else {
                    // Simple EMA for smoothing
                    velocityX = velocityX * 0.8 + currentVelocityX * 0.2;
                    velocityY = velocityY * 0.8 + currentVelocityY * 0.2;
                }

                double currentScrollX = scrollDeltaX / deltaTime;
                double currentScrollY = scrollDeltaY / deltaTime;
                if (scrollVelocityX == 0 && scrollVelocityY == 0) {
                    scrollVelocityX = currentScrollX;
                    scrollVelocityY = currentScrollY;
                } else {
                    scrollVelocityX = scrollVelocityX * 0.8 + currentScrollX * 0.2;
                    scrollVelocityY = scrollVelocityY * 0.8 + currentScrollY * 0.2;
                }
            }

            lastMoveTime = eventTime;

            pendingDeltaX += deltaX;
            pendingDeltaY += deltaY;

            lastTouchX = eventX;
            lastTouchY = eventY;

            short sendDeltaX = (short)pendingDeltaX;
            short sendDeltaY = (short)pendingDeltaY;

            if (pointerCount == 1) {
                // Don't move the mouse after a scroll until all fingers have lifted
                if (!isScrollTransitioning && !gestureState.scrolled) {
                    if (sendDeltaX != 0 || sendDeltaY != 0) {
                        sendMove(sendDeltaX, sendDeltaY);
                    }
                }
            } else {
                if (actionIndex == 1) {
                    if (confirmedDrag) {
                        if (sendDeltaX != 0 || sendDeltaY != 0) {
                            sendMove(sendDeltaX, sendDeltaY);
                        }
                    } else if (pointerCount == 2) {
                        checkForConfirmedScroll();
                        if (confirmedScroll) {
                            double unitsX = -scrollDeltaX * scrollGainX();
                            double unitsY = scrollDeltaY * scrollGainY();
                            if (absDeltaX > absDeltaY) {
                                sendScroll(unitsX, unitsY, true, absDeltaY * 1.05 > absDeltaX);
                            } else {
                                sendScroll(unitsX, unitsY, absDeltaX * 1.05 >= absDeltaY, true);
                            }
                        }
                    }
                }
            }

            pendingDeltaX -= sendDeltaX;
            pendingDeltaY -= sendDeltaY;
        }

        return true;
    }

    @Override
    public void cancelTouch() {
        cancelled = true;
        gestureState.scrolled = false;

        if (isFlicking) {
            isFlicking = false;
            clearGestureRunnables();
        }

        flushPendingMultiTapRelease();

        if (isClickPending) {
            handler.removeCallbacks(clickReleaseRunnable);
            isClickPending = false;
            conn.sendMouseButtonUp(pendingClickButton);
        }

        if (confirmedDrag) {
            handler.removeCallbacks(clickReleaseRunnable);
            conn.sendMouseButtonUp(activeDragButton);
            confirmedDrag = false;
        }
        isDblClickPending = false;
    }

    @Override
    public boolean isCancelled() {
        return cancelled;
    }

    @Override
    public void setPointerCount(int pointerCount) {
        if (pointerCount == 0) {
            gestureState.scrolled = false;
            gestureState.middleClicked = false;
            handler.removeCallbacks(scrollTransitionRunnable);
            isScrollTransitioning = false;
        } else if (this.pointerCount == 2 && pointerCount == 1) {
            // We just finished a 2-finger scroll.
            // Block mouse movement for a short period to avoid stray movement
            // from the remaining finger before it's lifted.
            isScrollTransitioning = true;
            handler.postDelayed(scrollTransitionRunnable, SCROLL_TRANSITION_TIMEOUT_MS);
        } else if (this.pointerCount == 1 && pointerCount == 2) {
            // User put a second finger down. If we were in a scroll transition, cancel it.
            handler.removeCallbacks(scrollTransitionRunnable);
            isScrollTransitioning = false;
        }

        if (pointerCount < this.pointerCount && confirmedDrag && !isFlicking) {
            conn.sendMouseButtonUp(activeDragButton);
            confirmedDrag = false;
            confirmedMove = false;
            confirmedScroll = false;
            isClickPending = false;
            isDblClickPending = false;
            gestureNonTap = true;
        }

        this.pointerCount = pointerCount;

        if (pointerCount > maxPointerCountInGesture) {
            maxPointerCountInGesture = pointerCount;
        }
    }

    private void checkForConfirmedMove(int eventX, int eventY) {
        // If we've already confirmed something, get out now
        if (confirmedMove || confirmedDrag) {
            return;
        }

        // If it leaves the tap bounds before the drag time expires, it's a move.
        if (!isWithinTapBounds(eventX, eventY)) {
            confirmedMove = true;
            return;
        }

        // Check if we've exceeded the maximum distance moved
        double dx = eventX - lastTouchX;
        double dy = eventY - lastTouchY;
        distanceMoved += Math.sqrt(dx * dx + dy * dy);
        if (distanceMoved >= tapSlop) {
            confirmedMove = true;
        }
    }

    private void checkForConfirmedScroll() {
        confirmedScroll = (actionIndex == 1 && pointerCount == 2 && confirmedMove);
        if (confirmedScroll) {
            gestureState.scrolled = true;
        }
    }
}

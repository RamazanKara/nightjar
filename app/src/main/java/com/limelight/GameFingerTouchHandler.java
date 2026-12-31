package com.limelight;

import android.os.Build;
import android.util.DisplayMetrics;
import android.view.MotionEvent;
import android.view.View;

import com.limelight.binding.input.touch.AbsoluteTouchContext;
import com.limelight.binding.input.touch.FingerTapGesture;
import com.limelight.binding.input.touch.PointerAcceleration;
import com.limelight.binding.input.touch.RelativeTouchContext;
import com.limelight.binding.input.touch.TouchContext;
import com.limelight.binding.input.touch.TouchMode;
import com.limelight.binding.input.touch.TouchMomentum;
import com.limelight.binding.input.touch.TrackpadArea;
import com.limelight.binding.input.touch.TrackpadContext;
import com.limelight.binding.input.touch.TrackpadPointer;
import com.limelight.binding.input.touch.TwoFingerTapGesture;
import com.limelight.computers.HostNotices;
import com.limelight.nvstream.http.NvApp;
import com.limelight.nvstream.input.MouseButtonPacket;
import com.limelight.nvstream.jni.MoonBridge;

/**
 * Touchscreen finger input for a running stream: touch contexts, trackpad area filtering, native
 * multi-touch fallback, and two-/three-/four-finger tap gestures.
 */
final class GameFingerTouchHandler {
    // Travel allowed for a three- or four-finger tap, in dp.
    private static final int FINGER_TAP_SLOP_DP = 40;

    private final Game game;
    private final FingerTapGesture fingerTap;
    // Mouse emulation uses two touches; native touch forwards all pointers.
    private final TouchContext[] touchContextMap = new TouchContext[2];
    private final TwoFingerTapGesture twoFingerTap = new TwoFingerTapGesture();

    private TrackpadArea trackpadArea;

    // The current finger gesture started outside the trackpad area or while touch is off.
    private boolean touchGestureIgnored;
    private boolean middleButtonUpPending;
    private final Runnable middleButtonUp = () -> {
        middleButtonUpPending = false;
        GameFingerTouchHandler.this.game.conn.sendMouseButtonUp(MouseButtonPacket.BUTTON_MIDDLE);
    };
    private boolean rightButtonUpPending;
    private final Runnable rightButtonUp = () -> {
        rightButtonUpPending = false;
        GameFingerTouchHandler.this.game.conn.sendMouseButtonUp(MouseButtonPacket.BUTTON_RIGHT);
    };

    private boolean nativeTouchUnsupported;
    private final java.util.Set<Integer> nativeTouchPointers = new java.util.HashSet<>();

    // Single reusable motion-scale buffer refreshed when view/stream dimensions or speed change.
    private final float[] motionScaleCache = new float[2];
    private boolean motionScaleValid;
    private int cachedRefWidth, cachedRefHeight, cachedViewWidth, cachedViewHeight;
    private float cachedTrackpadSpeed;
    private boolean cachedIsotropic;

    private float[] cachedMotionScale(boolean isotropic) {
        int rw = game.prefConfig.width;
        int rh = game.prefConfig.height;
        int vw = game.streamView.getWidth();
        int vh = game.streamView.getHeight();
        float speed = game.prefConfig.trackpadSpeed / 100f;
        // The picture that follows the pointer keeps pace with the finger, as in the other trackpad modes.
        if (game.trackpadPointer != null && game.trackpadPointer.isReportedCursor()) speed /= game.trackpadPointer.zoomScale();
        if (!motionScaleValid || rw != cachedRefWidth || rh != cachedRefHeight
                || vw != cachedViewWidth || vh != cachedViewHeight
                || speed != cachedTrackpadSpeed || isotropic != cachedIsotropic) {
            RelativeTouchContext.motionScale(rw, rh, vw, vh, speed, isotropic, motionScaleCache);
            cachedRefWidth = rw;
            cachedRefHeight = rh;
            cachedViewWidth = vw;
            cachedViewHeight = vh;
            cachedTrackpadSpeed = speed;
            cachedIsotropic = isotropic;
            motionScaleValid = true;
        }
        return motionScaleCache;
    }

    GameFingerTouchHandler(Game game, FingerTapGesture fingerTap) {
        this.game = game;
        this.fingerTap = fingerTap;
    }

    private boolean isInputOnly() {
        return game.app != null && game.app.getRole() == NvApp.Role.INPUT_ONLY;
    }

    void ensureTrackpadPointer(int mode) {
        if (game.trackpadPointer == null) {
            game.trackpadPointer = new TrackpadPointer(game.conn, game.streamView, game.findViewById(R.id.localCursor),
                    game.prefConfig.absoluteMouseMode && !isInputOnly(),
                    game.prefConfig.trackpadAcceleration ? PointerAcceleration.forCurve(game.prefConfig.trackpadAccelerationCurve) : null,
                    game.prefConfig.trackpadMomentum ? new TouchMomentum(game.prefConfig.trackpadMomentumGlide) : null);
            trackpadArea = TrackpadArea.forPreset(game.prefConfig.trackpadArea);
            if (game.desktopGestures != null) game.trackpadPointer.setViewport(game.desktopGestures.viewport());
        }
        game.trackpadPointer.stopMomentum();
        game.trackpadPointer.setReferenceSize(game.prefConfig.width, game.prefConfig.height);
        game.trackpadPointer.setLocalCursor(mode == TouchMode.LOCAL_CURSOR);
        if (TouchMode.isRelative(mode)) game.trackpadPointer.noteSteered();
        syncMouseLocalCursor();
    }

    /**
     * Enables physical-mouse Local cursor rendering only after a physical mouse/touchpad has
     * actually sent input this stream, so OEM {@code uinput} virtual mouse devices or a saved
     * {@code localMouseCursor} preference never strip the host OS cursor in touch-only Trackpad
     * mode (nightjar#262).
     */
    void syncMouseLocalCursor() {
        if (game.trackpadPointer == null) return;
        boolean physicalMouse = game.touchInput != null && game.touchInput.physicalMouseActive();
        game.trackpadPointer.setMouseLocalCursor(
                game.prefConfig.localMouseCursor && physicalMouse && !isInputOnly() && game.externalPresentation == null);
    }

    void initializeTouchContexts(boolean usesTrackpadGestures) {
        boolean inputOnly = isInputOnly();
        TrackpadContext.GestureState sharedTrackpadGesture = usesTrackpadGestures ? new TrackpadContext.GestureState() : null;
        for (int i = 0; i < touchContextMap.length; i++) {
            if (usesTrackpadGestures) {
                // Same gestures as a physical touchpad: tap to click, two-finger scroll and right-click,
                // tap and touch again to drag, flick momentum.
                TrackpadContext gestures = new TrackpadContext(game.conn, i, game.prefConfig.absoluteMouseMode && !inputOnly,
                        game.prefConfig.width, game.prefConfig.height, new TrackpadContext.MoveScale() {
                            @Override public float x() {
                                return cachedMotionScale(inputOnly)[0];
                            }
                            @Override public float y() {
                                return cachedMotionScale(inputOnly)[1];
                            }
                        });
                gestures.setScrollSpeed(game.prefConfig.trackpadScrollSpeed);
                DisplayMetrics metrics = game.streamView.getResources().getDisplayMetrics();
                gestures.setUnitsPerMm((metrics.xdpi + metrics.ydpi) / 2f / 25.4f);
                gestures.setDensity(metrics.density);
                gestures.setGestureState(sharedTrackpadGesture);
                touchContextMap[i] = gestures;
                continue;
            }
            if (game.prefConfig.touchscreenTrackpad) {
                RelativeTouchContext relative = new RelativeTouchContext(game.conn, i, game.prefConfig.width,
                        game.prefConfig.height, game.streamView, game.prefConfig, game.trackpadPointer);
                relative.setIsotropic(inputOnly);
                touchContextMap[i] = relative;
            } else {
                touchContextMap[i] = new AbsoluteTouchContext(game.conn, i, game.streamView,
                        () -> game.desktopGestures != null ? game.desktopGestures.viewport().scale() : 1);
            }
        }
    }

    boolean isInTrackpadArea(View view, MotionEvent event) {
        float x = event.getX(0) + (view != null ? view.getX() : 0);
        float y = event.getY(0) + (view != null ? view.getY() : 0);
        return isInTrackpadArea(x, y);
    }

    private boolean isInTrackpadArea(float x, float y) {
        if (game.streamView != null && game.streamView.abovePad() && y >= game.streamView.getY() + game.streamView.getHeight()) return true;
        if (trackpadArea == null || trackpadArea.isFull()) return true;
        View parent = (View) game.streamView.getParent();
        if (parent == null) return true;
        return trackpadArea.contains(x, y, parent.getWidth(), parent.getHeight());
    }

    /** Fingers reach the PC as its own touches, each sorted by where it began. */
    boolean sendsNativeTouch() {
        return game.nativeTouchEnabled && !nativeTouchUnsupported;
    }

    void resetNativeTouchUnsupported() {
        nativeTouchUnsupported = false;
    }

    void clickRightMouseButton() {
        if (rightButtonUpPending) {
            game.bitrateHandler.removeCallbacks(rightButtonUp);
            rightButtonUp.run();
        }
        game.conn.sendMouseButtonDown(MouseButtonPacket.BUTTON_RIGHT);
        rightButtonUpPending = true;
        game.bitrateHandler.postDelayed(rightButtonUp, 100);
    }

    // Desktop pan/zoom takes over the host gesture while retaining its own tap candidate.
    void cancelHostTouchInput() {
        for (TouchContext context : touchContextMap) {
            if (context != null) {
                context.cancelTouch();
                context.setPointerCount(0);
            }
        }
        if (!nativeTouchPointers.isEmpty()) {
            game.conn.sendTouchEvent(MoonBridge.LI_TOUCH_EVENT_CANCEL_ALL, 0, 0, 0, 0, 0, 0, MoonBridge.LI_ROT_UNKNOWN);
            nativeTouchPointers.clear();
        }
        fingerTap.reset();
        twoFingerTap.reset();
        touchGestureIgnored = false;
        if (game.trackpadPointer != null) game.trackpadPointer.stopMomentum();
        if (middleButtonUpPending) {
            game.bitrateHandler.removeCallbacks(middleButtonUp);
            middleButtonUp.run();
        }
        if (rightButtonUpPending) {
            game.bitrateHandler.removeCallbacks(rightButtonUp);
            rightButtonUp.run();
        }
    }

    private void onFingerTap(String action) {
        if (FingerTapGesture.NONE.equals(action)) return;
        if (FingerTapGesture.DESKTOP_CONTROLS.equals(action)) {
            game.keyboardInput.toggleKeyboardOverlay();
        } else if (FingerTapGesture.PC_KEYBOARD.equals(action)) {
            game.keyboardInput.togglePcKeyboard();
        } else if (FingerTapGesture.MIDDLE_CLICK.equals(action)) {
            if (middleButtonUpPending) {
                game.bitrateHandler.removeCallbacks(middleButtonUp);
                middleButtonUp.run();
            }
            game.conn.sendMouseButtonDown(MouseButtonPacket.BUTTON_MIDDLE);
            // Held briefly, like a trackpad tap, so games that poll the buttons see it.
            middleButtonUpPending = true;
            game.bitrateHandler.postDelayed(middleButtonUp, 100);
        } else {
            game.toggleKeyboard();
        }
    }

    /** Whether the fingers on the screen can still be a three- or four-finger tap. */
    boolean fingerTapPossible(MotionEvent event) {
        return fingerTap.isPossible(event.getEventTime(),
                FINGER_TAP_SLOP_DP * game.getResources().getDisplayMetrics().density);
    }

    /**
     * Zoom mode takes every gesture of two or more fingers. Taps with three or four fingers still
     * run their shortcut, wherever they would without zoom mode.
     */
    void handleFingerTapInZoomMode(View view, MotionEvent event, int mode) {
        if (!game.grabbedInput || (game.modernController != null && game.modernController.isEditing())
                || (game.nativeTouchEnabled && !nativeTouchUnsupported && !game.prefConfig.multiTouchFingerTaps)) {
            return;
        }
        if (!fingerTap.isStarted() && (mode == TouchMode.OFF
                || (TouchMode.isRelative(mode) && !isInTrackpadArea(view, event)))) {
            return;
        }
        handleFingerTapGesture(event, 1f, 0f, 0f);
    }

    /** Own the whole multi-finger sequence so lifting in any order cannot leak mouse events. */
    private boolean handleFingerTapGesture(MotionEvent event, float coordScale, float coordOffsetX, float coordOffsetY) {
        int action = event.getActionMasked();
        if (action == MotionEvent.ACTION_DOWN) fingerTap.reset();
        if (!fingerTap.isStarted() && action == MotionEvent.ACTION_POINTER_DOWN &&
                event.getPointerCount() == 3 &&
                // Only fingers landing together tap: a third one beside two held thumbs is play.
                event.getEventTime() - event.getDownTime() < FingerTapGesture.TIME_LIMIT_MS &&
                (!FingerTapGesture.NONE.equals(game.prefConfig.threeFingerTap) ||
                        !FingerTapGesture.NONE.equals(game.prefConfig.fourFingerTap))) {
            fingerTap.start(event.getEventTime(), event.getPointerId(0),
                    event.getX(0) * coordScale + coordOffsetX,
                    event.getY(0) * coordScale + coordOffsetY);
            for (TouchContext context : touchContextMap) {
                if (context != null) {
                    context.cancelTouch();
                    context.setPointerCount(0);
                }
            }
            if (game.trackpadPointer != null) game.trackpadPointer.stopMomentum();
        }
        if (!fingerTap.isStarted()) return false;

        fingerTap.pointers(event.getPointerCount());
        int tracked = event.findPointerIndex(fingerTap.pointerId());
        if (tracked >= 0) {
            for (int i = 0; i < event.getHistorySize(); i++) {
                fingerTap.move(event.getHistoricalX(tracked, i) * coordScale + coordOffsetX,
                        event.getHistoricalY(tracked, i) * coordScale + coordOffsetY);
            }
            fingerTap.move(event.getX(tracked) * coordScale + coordOffsetX,
                    event.getY(tracked) * coordScale + coordOffsetY);
        }
        if (action == MotionEvent.ACTION_CANCEL) {
            // Some devices (seen on ColorOS) cancel the touches ~40 ms after the third finger lands, even
            // with their own three-finger gestures off, and then never deliver the lifts. A cancel that
            // arrives inside the tap window, with the fingers still, is the tap itself. From Android 13 only
            // a cancel the system flags as its own counts; older versions have no flag to check.
            boolean systemCancel = Build.VERSION.SDK_INT < Build.VERSION_CODES.TIRAMISU
                    || (event.getFlags() & MotionEvent.FLAG_CANCELED) != 0;
            if (game.prefConfig.fingerTapOnCancel && systemCancel) {
                int fingers = fingerTap.finish(event.getEventTime(),
                        FINGER_TAP_SLOP_DP * game.getResources().getDisplayMetrics().density);
                if (fingers == 3) onFingerTap(game.prefConfig.threeFingerTap);
                else if (fingers == 4) onFingerTap(game.prefConfig.fourFingerTap);
            } else {
                fingerTap.reset();
            }
        } else {
            if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU &&
                    (event.getFlags() & MotionEvent.FLAG_CANCELED) != 0) {
                fingerTap.invalidate();
            }
            if (action == MotionEvent.ACTION_UP) {
                int fingers = fingerTap.finish(event.getEventTime(),
                        FINGER_TAP_SLOP_DP * game.getResources().getDisplayMetrics().density);
                if (fingers == 3) onFingerTap(game.prefConfig.threeFingerTap);
                else if (fingers == 4) onFingerTap(game.prefConfig.fourFingerTap);
            }
        }
        return true;
    }

    private TouchContext getTouchContext(int actionIndex) {
        if (actionIndex < touchContextMap.length) {
            return touchContextMap[actionIndex];
        }
        else {
            return null;
        }
    }

    boolean handleFingerEvent(View view, MotionEvent event, int mode, boolean usesTrackpadGestures) {
        return handleFingerEvent(view, event, mode, usesTrackpadGestures, false, 1f, 0f, 0f);
    }

    boolean handleFingerEvent(View view, MotionEvent event, int mode, boolean usesTrackpadGestures,
                              boolean transformed, float coordScale, float coordOffsetX, float coordOffsetY) {
        if (game.modernController != null && game.modernController.isEditing()) {
            // Ignore presses while the on-screen controller's layout is being edited
            return true;
        }

        if (event.getActionMasked() == MotionEvent.ACTION_DOWN) {
            boolean outsideTrackpad = TouchMode.isRelative(mode) && (transformed
                    ? !isInTrackpadArea(event.getX(0) * coordScale + coordOffsetX + game.streamView.getX(),
                            event.getY(0) * coordScale + coordOffsetY + game.streamView.getY())
                    : !isInTrackpadArea(view, event));
            touchGestureIgnored = mode == TouchMode.OFF || outsideTrackpad;
        }
        if (touchGestureIgnored) {
            if (event.getActionMasked() == MotionEvent.ACTION_UP ||
                    event.getActionMasked() == MotionEvent.ACTION_CANCEL) {
                touchGestureIgnored = false;
            }
            return true;
        }

        float nativeOffsetX = transformed ? coordOffsetX : GameNativeTouchSender.getStreamViewOffsetX(game, view);
        float nativeOffsetY = transformed ? coordOffsetY : GameNativeTouchSender.getStreamViewOffsetY(game, view);
        float gestureOffsetX = transformed ? coordOffsetX : 0f;
        float gestureOffsetY = transformed ? coordOffsetY : 0f;

        if (game.nativeTouchEnabled && !nativeTouchUnsupported) {
            int action = event.getActionMasked();
            int index = event.getActionIndex();
            int id = event.getPointerId(index);
            boolean beside = false;
            if (action == MotionEvent.ACTION_DOWN || action == MotionEvent.ACTION_POINTER_DOWN) {
                if (game.streamView.abovePad()) {
                    float x = event.getX(index) * coordScale + nativeOffsetX;
                    float y = event.getY(index) * coordScale + nativeOffsetY;
                    beside = x < 0 || y < 0 || x >= game.streamView.getWidth() || y >= game.streamView.getHeight();
                }
                // Accept the gesture, but only forward contacts that began on the picture.
                if (!beside) nativeTouchPointers.add(id);
            } else if (game.streamView.abovePad() && !fingerTap.isStarted() && (action == MotionEvent.ACTION_POINTER_UP
                    || action == MotionEvent.ACTION_UP) && !nativeTouchPointers.contains(id)) {
                return true;
            }
            // A finger beside the picture still completes a tap of three.
            if (nativeTouchPointers.isEmpty() && !fingerTap.isStarted() && !beside) {
                return true;
            }
            if (game.prefConfig.multiTouchFingerTaps) {
                boolean tapBefore = fingerTap.isStarted();
                if (handleFingerTapGesture(event, coordScale, gestureOffsetX, gestureOffsetY)) {
                    // The third finger starts a tap: the PC lets go of the two it already has,
                    // and the rest of the sequence stays here.
                    if (!tapBefore) {
                        game.conn.sendTouchEvent(MoonBridge.LI_TOUCH_EVENT_CANCEL_ALL, 0, 0, 0, 0, 0, 0,
                                MoonBridge.LI_ROT_UNKNOWN);
                        nativeTouchPointers.clear();
                    }
                    if (action == MotionEvent.ACTION_UP || action == MotionEvent.ACTION_CANCEL) {
                        nativeTouchPointers.clear();
                    }
                    return true;
                }
            }
            if (beside) return true;
            if (GameNativeTouchSender.trySendTouchEvent(game, event, coordScale, nativeOffsetX, nativeOffsetY,
                    game.streamView.abovePad() ? nativeTouchPointers : null)) {
                if (game.trackpadPointer != null) game.trackpadPointer.notePointedDirectly();
                if (action == MotionEvent.ACTION_UP || action == MotionEvent.ACTION_POINTER_UP) {
                    nativeTouchPointers.remove(event.getPointerId(event.getActionIndex()));
                } else if (action == MotionEvent.ACTION_CANCEL) {
                    nativeTouchPointers.clear();
                }
                return true;
            }
            nativeTouchPointers.clear();
            nativeTouchUnsupported = true;
            game.overlays.hostNotice(HostNotices.Notice.NATIVE_TOUCH_UNAVAILABLE, R.string.stream_native_touch_fallback);
        }

        // The touchpad gestures right-click on a two-finger tap themselves.
        boolean rightTap = game.prefConfig.touchscreenTrackpad && !usesTrackpadGestures &&
                twoFingerTap.onTouch(event, game.getResources().getDisplayMetrics().density);
        if (handleFingerTapGesture(event, coordScale, gestureOffsetX, gestureOffsetY)) return true;
        // Direct touch and the trackpad gestures send their moves themselves, past TrackpadPointer.
        if (usesTrackpadGestures || !game.prefConfig.touchscreenTrackpad) game.touchInput.noteOtherPointer();
        if (game.trackpadPointer != null) {
            if (game.prefConfig.touchscreenTrackpad) game.trackpadPointer.noteSteered();
            else game.trackpadPointer.notePointedDirectly();
        }

        // If this is the parent view, we'll offset our coordinates to appear as if they
        // are relative to the StreamView like our StreamView touch events are.
        float xOffset, yOffset;
        if (transformed) {
            xOffset = coordOffsetX;
            yOffset = coordOffsetY;
        }
        else if (view != game.streamView && !game.prefConfig.touchscreenTrackpad) {
            xOffset = GameNativeTouchSender.getStreamViewOffsetX(game, view);
            yOffset = GameNativeTouchSender.getStreamViewOffsetY(game, view);
        }
        else {
            xOffset = 0.f;
            yOffset = 0.f;
        }

        int actionIndex = event.getActionIndex();

        int eventX = (int)(event.getX(actionIndex) * coordScale + xOffset);
        int eventY = (int)(event.getY(actionIndex) * coordScale + yOffset);

        TouchContext context = getTouchContext(actionIndex);
        if (touchContextMap[0] instanceof TrackpadContext) {
            ((TrackpadContext) touchContextMap[0]).observeThreeFingerTap(event, coordScale);
        }

        switch (event.getActionMasked())
        {
        case MotionEvent.ACTION_POINTER_DOWN:
        case MotionEvent.ACTION_DOWN:
            for (TouchContext touchContext : touchContextMap) {
                touchContext.setPointerCount(event.getPointerCount());
            }
            if (context == null) {
                return false;
            }
            context.touchDownEvent(eventX, eventY, event.getEventTime(), true);
            break;
        case MotionEvent.ACTION_POINTER_UP:
        case MotionEvent.ACTION_UP:
            boolean palm = Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU &&
                    (event.getFlags() & MotionEvent.FLAG_CANCELED) != 0;
            if (context != null) {
                if (palm) {
                    context.cancelTouch();
                }
                else {
                    context.touchUpEvent(eventX, eventY, event.getEventTime());
                }
            }

            for (TouchContext touchContext : touchContextMap) {
                touchContext.setPointerCount(event.getPointerCount() - 1);
            }
            if (actionIndex > 0 && event.getPointerCount() == 3 && !palm
                    && touchContextMap[0] instanceof TrackpadContext) {
                ((TrackpadContext) touchContextMap[0]).middleTapAfterLift(event.getEventTime());
            }
            if (context == null) {
                return false;
            }
            if (actionIndex == 0 && event.getPointerCount() > 1 && !context.isCancelled()) {
                // The original secondary touch now becomes primary
                context.touchDownEvent(
                        (int)(event.getX(1) * coordScale + xOffset),
                        (int)(event.getY(1) * coordScale + yOffset),
                        event.getEventTime(), false);
            }
            if (actionIndex < touchContextMap.length && event.getPointerCount() > 2
                    && touchContextMap[1] instanceof TrackpadContext) {
                // The third finger shifts into index 1; its next move must not jump from the old finger's position.
                ((TrackpadContext) touchContextMap[1]).handOffPointer(
                        (int)(event.getX(2) * coordScale + xOffset),
                        (int)(event.getY(2) * coordScale + yOffset),
                        event.getEventTime());
            }
            break;
        case MotionEvent.ACTION_MOVE:
            // ACTION_MOVE is special because it always has actionIndex == 0
            // We'll call the move handlers for all indexes manually
            // First process the historical events
            for (int i = 0; i < event.getHistorySize(); i++) {
                for (TouchContext aTouchContextMap : touchContextMap) {
                    if (aTouchContextMap.getActionIndex() < event.getPointerCount())
                    {
                        aTouchContextMap.touchMoveEvent(
                                (int)(event.getHistoricalX(aTouchContextMap.getActionIndex(), i) * coordScale + xOffset),
                                (int)(event.getHistoricalY(aTouchContextMap.getActionIndex(), i) * coordScale + yOffset),
                                event.getHistoricalEventTime(i));
                    }
                }
            }

            // Now process the current values
            for (TouchContext aTouchContextMap : touchContextMap) {
                if (aTouchContextMap.getActionIndex() < event.getPointerCount())
                {
                    aTouchContextMap.touchMoveEvent(
                            (int)(event.getX(aTouchContextMap.getActionIndex()) * coordScale + xOffset),
                            (int)(event.getY(aTouchContextMap.getActionIndex()) * coordScale + yOffset),
                            event.getEventTime());
                }
            }
            break;
        case MotionEvent.ACTION_CANCEL:
            for (TouchContext aTouchContext : touchContextMap) {
                aTouchContext.cancelTouch();
                aTouchContext.setPointerCount(0);
            }
            break;
        default:
            return false;
        }
        if (rightTap) clickRightMouseButton();
        return true;
    }
}

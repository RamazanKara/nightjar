package com.limelight;

import android.os.Build;
import android.view.InputDevice;
import android.view.MotionEvent;

import com.limelight.binding.input.touch.TouchContext;
import com.limelight.binding.input.touch.TouchpadSurface;
import com.limelight.binding.input.touch.TrackpadContext;
import com.limelight.computers.HostNotices;
import com.limelight.nvstream.jni.MoonBridge;

/**
 * Physical touchpad ({@link InputDevice#SOURCE_TOUCHPAD}) handling: forwards multi-finger touchpad
 * frames to the PC when supported, or translates finger gestures through {@link TrackpadContext}.
 */
final class GamePhysicalTouchpad {
    private final Game game;

    // Finger touches of a physical touchpad: tap-to-click, scroll and drag, with the Trackpad Sensitivity settings.
    private final TrackpadContext[] touchpadContextMap = new TrackpadContext[2];
    private int touchpadResolutionDevice = -2;

    // Touchpad gestures on the PC: 0 not decided yet (the touchpad's first event decides), 1 a
    // physical touchpad's fingers go to the PC, 2 the touchpad stays a mouse.
    private int nativeTouchpadState;
    // The PC holds fingers or the click of the touchpad.
    private boolean nativeTouchpadHeld;
    // Reused by every touchpad frame: a touchpad sends 125-250 of them a second, and the host copies each out
    // before sendTouchpadFrame returns, so one set of buffers serves every event.
    private int[] nativeTouchpadIds = new int[16];
    private float[] nativeTouchpadXs = new float[16];
    private float[] nativeTouchpadYs = new float[16];
    private float[] nativeTouchpadPressures = new float[16];

    private boolean activeFallbackTouchpad;
    private int nativeRangeDeviceId = -2;
    private float nativeXMin, nativeXMax, nativeYMin, nativeYMax;
    private short nativeXLenMm, nativeYLenMm;

    GamePhysicalTouchpad(Game game) {
        this.game = game;
    }

    void initializeContexts() {
        TrackpadContext.GestureState sharedGesture = new TrackpadContext.GestureState();
        for (int i = 0; i < touchpadContextMap.length; i++) {
            TrackpadContext touchpad = new TrackpadContext(game.conn, i, game.prefConfig.trackpadSwapAxis,
                    game.prefConfig.trackpadSensitivityX, game.prefConfig.trackpadSensitivityY,
                    game.prefConfig.mouseSpeed, game.prefConfig.absoluteMouseMode ? game.streamView : null);
            touchpad.setScrollSpeed(game.prefConfig.trackpadScrollSpeed);
            touchpad.setLocalMousePointer(game.trackpadPointer);
            touchpad.setGestureState(sharedGesture);
            touchpadContextMap[i] = touchpad;
        }
        touchpadResolutionDevice = -2;
        nativeRangeDeviceId = -2;
        activeFallbackTouchpad = false;
    }

    boolean handleFingerEvent(MotionEvent event) {
        // Like the mouse case, ignore the touchpad while we aren't capturing it; returning
        // true keeps Android from turning the touches into d-pad events.
        if (!game.inputCaptureProvider.isCapturingActive()) {
            if (nativeTouchpadHeld || activeFallbackTouchpad) {
                cancelTouchpad();
            }
            return true;
        }
        if (nativeTouchpad()) {
            sendNativeTouchpadFrame(event);
            return true;
        }
        return handleTouchpadTouch(event);
    }

    private static InputDevice.MotionRange touchpadRange(InputDevice device, int axis, int eventSource) {
        if (device == null) return null;
        InputDevice.MotionRange range = device.getMotionRange(axis, InputDevice.SOURCE_TOUCHPAD);
        if (range == null && eventSource != InputDevice.SOURCE_TOUCHPAD) {
            range = device.getMotionRange(axis, eventSource);
        }
        if (range == null) {
            range = device.getMotionRange(axis);
        }
        return range != null && range.getRange() > 0f ? range : null;
    }

    /** Tells the touchpad gestures how many input units are a millimetre, so scrolling does not depend on the device. */
    private void updateTouchpadResolution(MotionEvent event) {
        int deviceId = event.getDeviceId();
        if (deviceId == touchpadResolutionDevice) {
            return;
        }
        InputDevice device = event.getDevice();
        InputDevice.MotionRange range = touchpadRange(device, MotionEvent.AXIS_X, event.getSource());
        if (device == null || range == null) {
            return;
        }
        touchpadResolutionDevice = deviceId;
        float unitsPerMm = range.getResolution();
        if (unitsPerMm <= 0) {
            // Not reported: assume a pad about 100 mm wide.
            unitsPerMm = range.getRange() / 100f;
        }
        for (TrackpadContext context : touchpadContextMap) {
            context.setUnitsPerMm(unitsPerMm);
        }
    }

    /**
     * Whether a physical touchpad's fingers go to the PC this stream (Touchpad gestures on the PC and a
     * PC that takes them), decided at the touchpad's first event; otherwise it stays a mouse, and the
     * PC is named once.
     */
    boolean nativeTouchpad() {
        if (nativeTouchpadState == 0) {
            if (!game.prefConfig.nativeTouchpad) {
                nativeTouchpadState = 2;
            } else if (game.conn.touchpadTransport() != MoonBridge.TOUCHPAD_NONE) {
                nativeTouchpadState = 1;
            } else {
                nativeTouchpadState = 2;
                LimeLog.warning("Touchpad gestures stay a mouse: this stream takes no touchpad fingers");
                game.overlays.hostNotice(HostNotices.Notice.NATIVE_TOUCHPAD_UNAVAILABLE, R.string.stream_native_touchpad_fallback);
            }
        }
        return nativeTouchpadState == 1;
    }

    /** Lifts the fingers and click the PC holds for the touchpad (capture or focus lost). */
    void cancelNativeTouchpad() {
        if (nativeTouchpadHeld) {
            nativeTouchpadHeld = false;
            game.conn.cancelTouchpad();
        }
    }

    /** Cancels both native touchpad frames and fallback touchpad mouse gestures (capture or focus lost). */
    void cancelTouchpad() {
        cancelNativeTouchpad();
        activeFallbackTouchpad = false;
        for (TrackpadContext context : touchpadContextMap) {
            if (context != null) {
                context.cancelTouch();
                context.setPointerCount(0);
            }
        }
    }

    /** The touchpad's fingers still on it after this event, and its click, as one frame for the PC. */
    void sendNativeTouchpadFrame(MotionEvent event) {
        int action = event.getActionMasked();
        if (action == MotionEvent.ACTION_CANCEL) {
            cancelNativeTouchpad();
            return;
        }
        int lifted = action == MotionEvent.ACTION_UP || action == MotionEvent.ACTION_POINTER_UP ? event.getActionIndex() : -1;
        int pointers = event.getPointerCount();
        // Reused buffers, grown only past their size: this runs for every touchpad event on the main thread.
        if (nativeTouchpadIds.length < pointers) {
            int size = Math.max(pointers, nativeTouchpadIds.length * 2);
            nativeTouchpadIds = new int[size];
            nativeTouchpadXs = new float[size];
            nativeTouchpadYs = new float[size];
            nativeTouchpadPressures = new float[size];
        }
        int[] ids = nativeTouchpadIds;
        float[] xs = nativeTouchpadXs;
        float[] ys = nativeTouchpadYs;
        float[] pressures = nativeTouchpadPressures;
        int deviceId = event.getDeviceId();
        if (deviceId != nativeRangeDeviceId) {
            InputDevice device = event.getDevice();
            InputDevice.MotionRange xRange = touchpadRange(device, MotionEvent.AXIS_X, event.getSource());
            InputDevice.MotionRange yRange = touchpadRange(device, MotionEvent.AXIS_Y, event.getSource());
            if (device != null && xRange != null && yRange != null) {
                nativeRangeDeviceId = deviceId;
                nativeXMin = xRange.getMin();
                nativeXMax = xRange.getMax();
                nativeXLenMm = TouchpadSurface.lengthMm(xRange.getRange(), xRange.getResolution());
                nativeYMin = yRange.getMin();
                nativeYMax = yRange.getMax();
                nativeYLenMm = TouchpadSurface.lengthMm(yRange.getRange(), yRange.getResolution());
            } else {
                nativeXMin = 0;
                nativeXMax = 0;
                nativeXLenMm = 0;
                nativeYMin = 0;
                nativeYMax = 0;
                nativeYLenMm = 0;
            }
        }
        boolean swapAxis = game.prefConfig.trackpadSwapAxis;
        boolean invertX = game.prefConfig.trackpadSensitivityX < 0;
        boolean invertY = game.prefConfig.trackpadSensitivityY < 0;
        int count = 0;
        for (int i = 0; i < pointers; i++) {
            if (i == lifted) {
                continue;
            }
            ids[count] = event.getPointerId(i);
            float u = TouchpadSurface.unit(event.getX(i), nativeXMin, nativeXMax);
            float v = TouchpadSurface.unit(event.getY(i), nativeYMin, nativeYMax);
            if (swapAxis) {
                float tmp = u;
                u = v;
                v = tmp;
            }
            if (invertX) u = 1f - u;
            if (invertY) v = 1f - v;
            xs[count] = u;
            ys[count] = v;
            pressures[count] = Math.max(0f, Math.min(1f, event.getPressure(i)));
            count++;
        }
        boolean button = (event.getButtonState() & MotionEvent.BUTTON_PRIMARY) != 0;
        nativeTouchpadHeld = count > 0 || button;
        game.conn.sendTouchpadFrame(deviceId, ids, xs, ys, pressures, count, button,
                swapAxis ? nativeYLenMm : nativeXLenMm,
                swapAxis ? nativeXLenMm : nativeYLenMm);
    }

    private boolean handleTouchpadTouch(MotionEvent event) {
        if (game.touchInput != null) {
            game.touchInput.notePhysicalMouseUsed();
        }
        updateTouchpadResolution(event);
        int actionIndex = event.getActionIndex();
        int pointerCount = event.getPointerCount();
        TrackpadContext context = actionIndex < touchpadContextMap.length ? touchpadContextMap[actionIndex] : null;

        switch (event.getActionMasked()) {
            case MotionEvent.ACTION_POINTER_DOWN:
            case MotionEvent.ACTION_DOWN:
                activeFallbackTouchpad = true;
                for (TouchContext touchContext : touchpadContextMap) {
                    touchContext.setPointerCount(pointerCount);
                }
                if (context == null) {
                    return false;
                }
                context.touchDownEvent((int) event.getX(actionIndex), (int) event.getY(actionIndex), event.getEventTime(), true);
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
                        context.touchUpEvent((int) event.getX(actionIndex), (int) event.getY(actionIndex), event.getEventTime());
                    }
                }
                for (TouchContext touchContext : touchpadContextMap) {
                    touchContext.setPointerCount(pointerCount - 1);
                }
                if (pointerCount <= 1) {
                    activeFallbackTouchpad = false;
                }
                if (actionIndex > 0 && pointerCount == 3 && !palm) {
                    touchpadContextMap[0].middleTapAfterLift(event.getEventTime());
                }
                if (context == null) {
                    return false;
                }
                if (actionIndex == 0 && pointerCount > 1 && !context.isCancelled()) {
                    // The original secondary touch now becomes primary
                    context.touchDownEvent((int) event.getX(1), (int) event.getY(1), event.getEventTime(), false);
                }
                if (actionIndex < touchpadContextMap.length && pointerCount > 2) {
                    // The third finger shifts into index 1; its next move must not jump from the old finger's position.
                    touchpadContextMap[1].handOffPointer((int) event.getX(2), (int) event.getY(2), event.getEventTime());
                }
                break;
            case MotionEvent.ACTION_MOVE:
                if (context == null) {
                    return false;
                }
                // ACTION_MOVE always has actionIndex 0, so call the move handler of every finger
                for (int i = 0; i < event.getHistorySize(); i++) {
                    for (TouchContext touchContext : touchpadContextMap) {
                        if (touchContext.getActionIndex() < pointerCount) {
                            touchContext.touchMoveEvent((int) event.getHistoricalX(touchContext.getActionIndex(), i),
                                    (int) event.getHistoricalY(touchContext.getActionIndex(), i), event.getHistoricalEventTime(i));
                        }
                    }
                }
                for (TouchContext touchContext : touchpadContextMap) {
                    if (touchContext.getActionIndex() < pointerCount) {
                        touchContext.touchMoveEvent((int) event.getX(touchContext.getActionIndex()),
                                (int) event.getY(touchContext.getActionIndex()), event.getEventTime());
                    }
                }
                break;
            case MotionEvent.ACTION_CANCEL:
                activeFallbackTouchpad = false;
                for (TouchContext touchContext : touchpadContextMap) {
                    touchContext.cancelTouch();
                    touchContext.setPointerCount(0);
                }
                break;
            default:
                return false;
        }
        return true;
    }
}

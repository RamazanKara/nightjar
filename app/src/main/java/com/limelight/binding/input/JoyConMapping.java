/**
 * 2026-12-28: Nightjar respects Android layouts that already position X and Y correctly.
 * Vertical Android axis selection, Linux BTN_DPAD_* scan-code fallback, and per-half device
 * state for combined Nintendo Joy-Con (L) and Joy-Con (R) controllers.
 *
 * Adapted from Moonlight V+ (https://github.com/qiin2333/moonlight-vplus, JoyConMapping.kt and
 * JoyConDeviceState.kt, GPL-3.0), matching SDL's Android Joy-Con mapping (SDL_gamepad.c).
 */
package com.limelight.binding.input;

import android.view.KeyEvent;
import android.view.MotionEvent;

import com.limelight.nvstream.input.ControllerPacket;

import java.util.Set;

/**
 * Pure mapping helpers for first-generation Nintendo Joy-Con (L/R) halves on Android.
 */
public final class JoyConMapping {
    /** Linux input-event-codes.h BTN_DPAD_UP..BTN_DPAD_RIGHT often missing from Android Generic.kl. */
    public static final int SCAN_BTN_DPAD_UP = 0x220;
    public static final int SCAN_BTN_DPAD_DOWN = 0x221;
    public static final int SCAN_BTN_DPAD_LEFT = 0x222;
    public static final int SCAN_BTN_DPAD_RIGHT = 0x223;

    /** Linux input-event-codes.h BTN_NORTH (top, 307) and BTN_WEST (left, 308). */
    public static final int SCAN_BTN_NORTH = 0x133;
    public static final int SCAN_BTN_WEST = 0x134;

    /** Combined D-pad button flags supplied by the Left Joy-Con even when InputDevice.hasKeys() misses them. */
    public static final int DPAD_BUTTON_MASK =
            ControllerPacket.UP_FLAG | ControllerPacket.DOWN_FLAG |
            ControllerPacket.LEFT_FLAG | ControllerPacket.RIGHT_FLAG;

    private static final int[][] RIGHT_STICK_CANDIDATES = {
            {MotionEvent.AXIS_Z, MotionEvent.AXIS_RZ},
            {MotionEvent.AXIS_RX, MotionEvent.AXIS_RY},
            {MotionEvent.AXIS_X, MotionEvent.AXIS_Y}
    };

    private JoyConMapping() {
    }

    /** Returns true when {@code scanCode} is one of Linux's {@code BTN_DPAD_*} scan codes (0x220..0x223). */
    public static boolean isLeftDpadScanCode(int scanCode) {
        return scanCode >= SCAN_BTN_DPAD_UP && scanCode <= SCAN_BTN_DPAD_RIGHT;
    }

    /**
     * Picks the vertical-orientation stick axis pair {@code {xAxis, yAxis}} for a Joy-Con half
     * from {@code availableAxes}, or returns null when no usable axis pair exists.
     */
    public static int[] stickAxes(JoyConPairing.Side side, Set<Integer> availableAxes) {
        if (side == null || availableAxes == null) {
            return null;
        }
        if (side == JoyConPairing.Side.LEFT) {
            if (availableAxes.contains(MotionEvent.AXIS_X) && availableAxes.contains(MotionEvent.AXIS_Y)) {
                return new int[]{MotionEvent.AXIS_X, MotionEvent.AXIS_Y};
            }
            return null;
        }
        for (int[] candidate : RIGHT_STICK_CANDIDATES) {
            if (availableAxes.contains(candidate[0]) && availableAxes.contains(candidate[1])) {
                return new int[]{candidate[0], candidate[1]};
            }
        }
        return null;
    }

    /**
     * Remaps Joy-Con keys for vertical combined play and fixes unmapped Left Joy-Con
     * {@code BTN_DPAD_*} scan codes (always active for Left Joy-Con even when unpaired).
     */
    public static int remapKey(JoyConPairing.Side side, boolean combineEnabled, int keyCode, int scanCode) {
        if (side == JoyConPairing.Side.LEFT && keyCode == KeyEvent.KEYCODE_UNKNOWN) {
            switch (scanCode) {
                case SCAN_BTN_DPAD_UP:
                    return KeyEvent.KEYCODE_DPAD_UP;
                case SCAN_BTN_DPAD_DOWN:
                    return KeyEvent.KEYCODE_DPAD_DOWN;
                case SCAN_BTN_DPAD_LEFT:
                    return KeyEvent.KEYCODE_DPAD_LEFT;
                case SCAN_BTN_DPAD_RIGHT:
                    return KeyEvent.KEYCODE_DPAD_RIGHT;
                default:
                    return keyCode;
            }
        }
        if (side == JoyConPairing.Side.RIGHT && combineEnabled) {
            // hid-nintendo reports physical North (top) as BTN_NORTH (0x133) and West (left) as
            // BTN_WEST (0x134). Android's stock Generic.kl maps 0x133 -> BUTTON_X and 0x134 ->
            // BUTTON_Y, so X and Y arrive swapped. Patched or updated keylayouts already map
            // 0x133 -> BUTTON_Y and 0x134 -> BUTTON_X, so avoid double-swapping when scanCode
            // shows Android already mapped the button to its physical position.
            if (keyCode == KeyEvent.KEYCODE_BUTTON_X && scanCode != SCAN_BTN_WEST) {
                return KeyEvent.KEYCODE_BUTTON_Y;
            }
            if (keyCode == KeyEvent.KEYCODE_BUTTON_Y && scanCode != SCAN_BTN_NORTH) {
                return KeyEvent.KEYCODE_BUTTON_X;
            }
        }
        return keyCode;
    }

    /** Per-InputDeviceContext state recording a Joy-Con's physical side and combine mode. */
    public static final class DeviceState {
        public final JoyConPairing.Side side;
        public final boolean combineEnabled;

        private DeviceState(JoyConPairing.Side side, boolean combineEnabled) {
            this.side = side;
            this.combineEnabled = combineEnabled;
        }

        public static DeviceState create(int vendorId, int productId, boolean combineEnabled) {
            JoyConPairing.Side side = JoyConPairing.sideFor(vendorId, productId);
            return side == null ? null : new DeviceState(side, combineEnabled);
        }

        /** Right Joy-Con carries the primary gyro/accelerometer when both halves are combined. */
        public boolean preferMotionSource(boolean hasActivePeer) {
            return combineEnabled && side == JoyConPairing.Side.RIGHT && hasActivePeer;
        }

        /** Applies Joy-Con key/scan-code remapping for this physical half. */
        public int remapKey(int keyCode, int scanCode) {
            return JoyConMapping.remapKey(side, combineEnabled, keyCode, scanCode);
        }
    }
}

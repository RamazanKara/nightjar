/**
 * Android InputDevice integration for Nintendo Joy-Con Left+Right combining: pairing refresh,
 * vertical axis layout, combined arrival capabilities, motion-source preference, and clean
 * disconnect teardown.
 *
 * Adapted from Moonlight V+ (https://github.com/qiin2333/moonlight-vplus, JoyConControllerSupport.kt, GPL-3.0).
 */
package com.limelight.binding.input;

import android.hardware.Sensor;
import android.hardware.SensorManager;
import android.view.InputDevice;
import android.view.KeyEvent;
import android.view.MotionEvent;

import com.limelight.nvstream.input.ControllerPacket;
import com.limelight.nvstream.jni.MoonBridge;

import java.util.HashMap;
import java.util.HashSet;
import java.util.Map;
import java.util.Set;
import java.util.function.IntFunction;

/**
 * Coordinates combined Bluetooth Nintendo Joy-Con (L) + (R) contexts inside {@link ControllerHandler}.
 */
final class JoyConControllerSupport {
    static final class ArrivalContribution {
        static final ArrivalContribution NONE = new ArrivalContribution(0, (short) 0, false);

        final int supportedButtonFlags;
        final short capabilities;
        final boolean peerHasSensors;

        ArrivalContribution(int supportedButtonFlags, short capabilities, boolean peerHasSensors) {
            this.supportedButtonFlags = supportedButtonFlags;
            this.capabilities = capabilities;
            this.peerHasSensors = peerHasSensors;
        }
    }

    private final JoyConPairing pairing = new JoyConPairing();
    private final IntFunction<ControllerHandler.InputDeviceContext> lookupContext;

    JoyConControllerSupport(IntFunction<ControllerHandler.InputDeviceContext> lookupContext) {
        this.lookupContext = lookupContext;
    }

    /** Refreshes active Joy-Con L+R pairings from currently attached Android input devices. */
    void refreshPairing(ControllerHandler.InputDeviceContext context) {
        if (context == null || context.joyCon == null || !context.joyCon.combineEnabled) {
            return;
        }
        Map<Integer, JoyConPairing.Side> devices = new HashMap<>();
        for (int id : InputDevice.getDeviceIds()) {
            InputDevice device = InputDevice.getDevice(id);
            if (device == null) {
                continue;
            }
            JoyConPairing.Side side = JoyConPairing.sideFor(device.getVendorId(), device.getProductId());
            if (side != null && ControllerDeviceClassifier.hasJoystickAxes(device)) {
                devices.put(id, side);
            }
        }
        pairing.update(devices);
    }

    /**
     * Unlinks a disconnected Joy-Con half and returns its surviving paired peer context (if still
     * present in the controller handler), so slot ownership and neutral input can be updated cleanly.
     */
    ControllerHandler.InputDeviceContext onDeviceRemoved(int deviceId) {
        Integer peerId = pairing.remove(deviceId);
        return peerId == null ? null : lookupContext.apply(peerId);
    }

    /** Package-visible hook for unit tests to populate Joy-Con pairing state without real hardware. */
    void updatePairingForTests(Map<Integer, JoyConPairing.Side> devices) {
        pairing.update(devices);
    }

    /** Clears pairing state when the controller handler stops. */
    void clear() {
        pairing.clear();
    }

    /** Returns the active paired Joy-Con half context, or null if unpaired or already on a different slot. */
    ControllerHandler.InputDeviceContext peer(ControllerHandler.InputDeviceContext context) {
        if (context == null || context.joyCon == null || !context.joyCon.combineEnabled) {
            return null;
        }
        Integer peerId = pairing.partner(context.id);
        if (peerId == null) {
            return null;
        }
        ControllerHandler.InputDeviceContext peer = lookupContext.apply(peerId);
        if (peer == null) {
            return null;
        }
        // Never move two already-assigned players into a different slot implicitly.
        if (peer.assignedControllerNumber && context.assignedControllerNumber &&
                peer.controllerNumber != context.controllerNumber) {
            return null;
        }
        return peer;
    }

    /** Returns the paired partner device ID from the current pairing table, or null. */
    Integer partnerId(int deviceId) {
        return pairing.partner(deviceId);
    }

    /** Prefers the Right Joy-Con's motion sensors when both halves share an active slot. */
    boolean preferMotionSource(ControllerHandler.InputDeviceContext context) {
        if (context == null || context.joyCon == null) {
            return false;
        }
        ControllerHandler.InputDeviceContext peer = peer(context);
        boolean hasActivePeer = peer != null && peer.assignedControllerNumber &&
                context.assignedControllerNumber && peer.controllerNumber == context.controllerNumber;
        return context.joyCon.preferMotionSource(hasActivePeer);
    }

    /**
     * Returns true when {@code context} should defer sensor streaming for {@code sensorType} to its
     * combined Joy-Con partner (Right half when both halves share a slot and Right carries it).
     */
    boolean shouldDeferMotionToPeer(ControllerHandler.InputDeviceContext context, int sensorType) {
        ControllerHandler.InputDeviceContext peer = peer(context);
        if (peer == null || !preferMotionSource(peer) || peer.sensorManager == null) {
            return false;
        }
        return sensorType == Sensor.TYPE_GYROSCOPE
                ? ControllerMotionBridge.findGyroscopeSensor(peer.sensorManager) != null
                : peer.sensorManager.getDefaultSensor(sensorType) != null;
    }

    /**
     * Configures vertical left/right stick axes for a combined Joy-Con half so Left drives only
     * the left stick and Right drives only the right stick without overwriting each other.
     */
    boolean configureInput(ControllerHandler.InputDeviceContext context, InputDevice device) {
        if (context == null || context.joyCon == null || !context.joyCon.combineEnabled || device == null) {
            return false;
        }
        Set<Integer> availableAxes = availableJoystickAxes(device);
        int[] axes = JoyConMapping.stickAxes(context.joyCon.side, availableAxes);
        context.hasJoystickAxes = axes != null;
        if (context.joyCon.side == JoyConPairing.Side.LEFT) {
            context.leftStickXAxis = axes != null ? axes[0] : -1;
            context.leftStickYAxis = axes != null ? axes[1] : -1;
            context.rightStickXAxis = -1;
            context.rightStickYAxis = -1;
        } else {
            context.leftStickXAxis = -1;
            context.leftStickYAxis = -1;
            context.rightStickXAxis = axes != null ? axes[0] : -1;
            context.rightStickYAxis = axes != null ? axes[1] : -1;
        }
        // ZL/ZR are digital on Joy-Cons; Plus/Minus/Home are supplied across the two halves.
        context.leftTriggerAxis = -1;
        context.rightTriggerAxis = -1;
        context.hasSelect = true;
        context.hasMode = true;
        return context.hasJoystickAxes;
    }

    /** Collects joystick-capable axes for {@code device}. */
    static Set<Integer> availableJoystickAxes(InputDevice device) {
        Set<Integer> axes = new HashSet<>();
        if (device == null) {
            return axes;
        }
        for (InputDevice.MotionRange range : device.getMotionRanges()) {
            if (ControllerDeviceClassifier.getMotionRangeForJoystickAxis(device, range.getAxis()) != null) {
                axes.add(range.getAxis());
            }
        }
        return axes;
    }

    /**
     * Computes additional button flags and capabilities contributed by this Joy-Con half and its
     * paired partner (including Left Joy-Con D-pad buttons mapped only via Linux scan codes).
     */
    ArrivalContribution arrivalContribution(ControllerHandler.InputDeviceContext context) {
        if (context == null || context.joyCon == null) {
            return ArrivalContribution.NONE;
        }
        ControllerHandler.InputDeviceContext peer = peer(context);
        int buttons = 0;
        if (context.joyCon.side == JoyConPairing.Side.LEFT ||
                (peer != null && peer.joyCon != null && peer.joyCon.side == JoyConPairing.Side.LEFT)) {
            buttons |= JoyConMapping.DPAD_BUTTON_MASK;
        }
        int capabilities = 0;
        boolean peerHasSensors = false;
        if (peer != null) {
            if (peer.inputDevice != null) {
                buttons |= supportedButtonsFor(peer.inputDevice);
                if (peer.hatXAxis != -1) {
                    buttons |= ControllerPacket.LEFT_FLAG | ControllerPacket.RIGHT_FLAG;
                }
                if (peer.hatYAxis != -1) {
                    buttons |= ControllerPacket.UP_FLAG | ControllerPacket.DOWN_FLAG;
                }
            }
            if (peer.vibrator != null || peer.vibratorManager != null) {
                capabilities |= MoonBridge.LI_CCAP_RUMBLE;
            }
            SensorManager sensors = peer.sensorManager;
            if (sensors != null) {
                boolean hasGyro = ControllerMotionBridge.findGyroscopeSensor(sensors) != null;
                boolean hasAccel = sensors.getDefaultSensor(Sensor.TYPE_ACCELEROMETER) != null;
                if (hasGyro) {
                    capabilities |= MoonBridge.LI_CCAP_GYRO;
                }
                if (hasAccel) {
                    capabilities |= MoonBridge.LI_CCAP_ACCEL;
                }
                peerHasSensors = hasGyro || hasAccel;
            }
        }
        return new ArrivalContribution(buttons, (short) capabilities, peerHasSensors);
    }

    private static int supportedButtonsFor(InputDevice device) {
        int flags = 0;
        if (device.hasKeys(KeyEvent.KEYCODE_BUTTON_A)[0]) flags |= ControllerPacket.A_FLAG;
        if (device.hasKeys(KeyEvent.KEYCODE_BUTTON_B)[0]) flags |= ControllerPacket.B_FLAG;
        if (device.hasKeys(KeyEvent.KEYCODE_BUTTON_X)[0]) flags |= ControllerPacket.X_FLAG;
        if (device.hasKeys(KeyEvent.KEYCODE_BUTTON_Y)[0]) flags |= ControllerPacket.Y_FLAG;
        if (device.hasKeys(KeyEvent.KEYCODE_DPAD_UP)[0]) flags |= ControllerPacket.UP_FLAG;
        if (device.hasKeys(KeyEvent.KEYCODE_DPAD_DOWN)[0]) flags |= ControllerPacket.DOWN_FLAG;
        if (device.hasKeys(KeyEvent.KEYCODE_DPAD_LEFT)[0]) flags |= ControllerPacket.LEFT_FLAG;
        if (device.hasKeys(KeyEvent.KEYCODE_DPAD_RIGHT)[0]) flags |= ControllerPacket.RIGHT_FLAG;
        if (device.hasKeys(KeyEvent.KEYCODE_BUTTON_L1)[0]) flags |= ControllerPacket.LB_FLAG;
        if (device.hasKeys(KeyEvent.KEYCODE_BUTTON_R1)[0]) flags |= ControllerPacket.RB_FLAG;
        if (device.hasKeys(KeyEvent.KEYCODE_BUTTON_THUMBL)[0]) flags |= ControllerPacket.LS_CLK_FLAG;
        if (device.hasKeys(KeyEvent.KEYCODE_BUTTON_THUMBR)[0]) flags |= ControllerPacket.RS_CLK_FLAG;
        if (device.hasKeys(KeyEvent.KEYCODE_BUTTON_START)[0] || device.hasKeys(KeyEvent.KEYCODE_MENU)[0]) {
            flags |= ControllerPacket.PLAY_FLAG;
        }
        if (device.hasKeys(KeyEvent.KEYCODE_BUTTON_SELECT)[0] || device.hasKeys(KeyEvent.KEYCODE_BACK)[0]) {
            flags |= ControllerPacket.BACK_FLAG;
        }
        if (device.hasKeys(KeyEvent.KEYCODE_BUTTON_MODE)[0]) flags |= ControllerPacket.SPECIAL_BUTTON_FLAG;
        return flags;
    }
}

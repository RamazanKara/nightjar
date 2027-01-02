/**
 * Automatic, zero-setup input arbiter for Nightjar on standalone headsets (Meta Quest 3/3S and
 * Valve Steam Frame).
 *
 * <p>Rules:
 * <ul>
 *   <li>Unfocused ({@code VISIBLE} system menu on top, {@code STOPPING}, {@code IDLE}) suppresses
 *       all app input so menu clicks never leak into Nightjar or the game.</li>
 *   <li>Pointer ray (controller ray first, hand tracking pinch seamlessly when controllers are
 *       idle and the runtime offers hands) reaching the slim bar always controls the 6-button bar.</li>
 *   <li>On real Nightjar pages and Control Center, controllers/hands act as pointer touch.</li>
 *   <li>On a live stream, a paired Bluetooth/USB external controller wins automatically (XR
 *       controller gamepad synthesis pauses cleanly); otherwise headset controllers act as an Xbox
 *       gamepad.</li>
 * </ul>
 */
package com.limelight.xr;

import android.content.Context;
import android.hardware.input.InputManager;
import android.view.InputDevice;

import java.util.Locale;

/**
 * Tracks paired external gamepads and arbitrates controller, hand, and external gamepad routing.
 */
public final class OpenXrInputArbiter implements AutoCloseable {
    public enum Target {
        SUPPRESSED,
        SLIM_BAR,
        UI_POINTER,
        EXTERNAL_GAMEPAD_WINS,
        STREAM_GAMEPAD,
        STREAM_POINTER
    }

    public enum Source {
        NONE,
        CONTROLLER_RAY,
        HAND_PINCH,
        CONTROLLER_GAMEPAD,
        EXTERNAL_GAMEPAD
    }

    public static final class Decision {
        public final Target target;
        public final Source source;
        public final boolean barClicked;

        public Decision(Target target, Source source, boolean barClicked) {
            this.target = target;
            this.source = source;
            this.barClicked = barClicked;
        }
    }

    private final InputManager inputManager;
    private final InputManager.InputDeviceListener deviceListener;
    private volatile boolean externalGamepadConnected;
    private boolean barClickWasDown;

    public OpenXrInputArbiter(Context context) {
        if (context != null) {
            inputManager = (InputManager) context.getSystemService(Context.INPUT_SERVICE);
        } else {
            inputManager = null;
        }
        if (inputManager != null) {
            deviceListener = new InputManager.InputDeviceListener() {
                @Override
                public void onInputDeviceAdded(int deviceId) {
                    refreshExternalGamepads();
                }

                @Override
                public void onInputDeviceRemoved(int deviceId) {
                    refreshExternalGamepads();
                }

                @Override
                public void onInputDeviceChanged(int deviceId) {
                    refreshExternalGamepads();
                }
            };
            inputManager.registerInputDeviceListener(deviceListener, null);
            refreshExternalGamepads();
        } else {
            deviceListener = null;
        }
    }

    /** Creates a headless instance for JVM unit tests without an Android {@link InputManager}. */
    public static OpenXrInputArbiter forTest() {
        return new OpenXrInputArbiter(null);
    }

    /** Refreshes whether any non-XR paired Bluetooth or USB gamepad is currently attached. */
    public void refreshExternalGamepads() {
        if (inputManager == null) {
            return;
        }
        boolean found = false;
        int[] ids = inputManager.getInputDeviceIds();
        if (ids != null) {
            for (int id : ids) {
                InputDevice dev = inputManager.getInputDevice(id);
                if (dev != null && !dev.isVirtual()
                        && isExternalGamepadDevice(dev.getName(), dev.getSources())) {
                    found = true;
                    break;
                }
            }
        }
        externalGamepadConnected = found;
    }

    /**
     * Returns {@code true} when an Android input device is a paired Bluetooth/USB gamepad rather
     * than the headset's own built-in XR controllers.
     */
    public static boolean isExternalGamepadDevice(String name, int sources) {
        boolean hasGamepadBits = (sources & InputDevice.SOURCE_GAMEPAD) == InputDevice.SOURCE_GAMEPAD
                || (sources & InputDevice.SOURCE_JOYSTICK) == InputDevice.SOURCE_JOYSTICK;
        if (!hasGamepadBits) {
            return false;
        }
        if (name == null) {
            return true;
        }
        String lower = name.toLowerCase(Locale.ROOT);
        return !lower.contains("oculus")
                && !lower.contains("meta quest")
                && !lower.contains("openxr")
                && !lower.contains("steamvr")
                && !lower.contains("valve frame")
                && !lower.contains("lepton virtual");
    }

    public boolean isExternalGamepadConnected() {
        return externalGamepadConnected;
    }

    /** Overrides external gamepad detection (used by unit tests and manual diagnostics). */
    public void setExternalGamepadConnectedForTest(boolean connected) {
        this.externalGamepadConnected = connected;
    }

    /**
     * Decides automatically where this frame's headset input goes with zero player configuration.
     */
    public Decision decide(
            boolean focused,
            boolean uiInteractive,
            boolean manualStreamPointer,
            boolean controllerRayValid,
            boolean controllerClickDown,
            boolean handOffered,
            boolean handRayValid,
            boolean handPinchDown,
            boolean hittingSlimBar) {
        if (!focused) {
            barClickWasDown = false;
            return new Decision(Target.SUPPRESSED, Source.NONE, false);
        }

        Source raySource = Source.NONE;
        boolean rayClickDown = false;
        if (controllerRayValid) {
            raySource = Source.CONTROLLER_RAY;
            rayClickDown = controllerClickDown;
        } else if (handOffered && handRayValid) {
            raySource = Source.HAND_PINCH;
            rayClickDown = handPinchDown;
        }

        if (raySource != Source.NONE && hittingSlimBar) {
            boolean clicked = rayClickDown && !barClickWasDown;
            barClickWasDown = rayClickDown;
            return new Decision(Target.SLIM_BAR, raySource, clicked);
        }
        barClickWasDown = false;

        if (uiInteractive) {
            return new Decision(Target.UI_POINTER, raySource, false);
        }
        if (externalGamepadConnected) {
            return new Decision(Target.EXTERNAL_GAMEPAD_WINS, Source.EXTERNAL_GAMEPAD, false);
        }
        if (manualStreamPointer) {
            return new Decision(Target.STREAM_POINTER, raySource, false);
        }
        return new Decision(Target.STREAM_GAMEPAD, Source.CONTROLLER_GAMEPAD, false);
    }

    @Override
    public void close() {
        if (inputManager != null && deviceListener != null) {
            try {
                inputManager.unregisterInputDeviceListener(deviceListener);
            } catch (Throwable ignored) {
                // Ignore unregister races during Activity teardown.
            }
        }
    }
}

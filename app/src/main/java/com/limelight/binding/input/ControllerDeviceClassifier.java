package com.limelight.binding.input;

import android.annotation.TargetApi;
import android.content.Context;
import android.hardware.Sensor;
import android.hardware.input.InputManager;
import android.hardware.lights.Light;
import android.hardware.usb.UsbDevice;
import android.hardware.usb.UsbManager;
import android.os.Build;
import android.os.VibratorManager;
import android.view.InputDevice;
import android.view.KeyEvent;
import android.view.MotionEvent;

import com.limelight.LimeLog;
import com.limelight.binding.input.driver.AbstractController;
import com.limelight.binding.input.driver.UsbDriverService;
import com.limelight.nvstream.jni.MoonBridge;
import com.limelight.nvstream.jni.NightjarInputJni;
import com.limelight.preferences.ControllerMapLayers;
import com.limelight.preferences.PreferenceConfiguration;

import java.lang.reflect.InvocationTargetException;

/**
 * Classifies Android {@link InputDevice} and USB controller hardware, probes joystick axes,
 * vibrators, sensors, and quirks, and builds {@link ControllerHandler.InputDeviceContext} and
 * {@link ControllerHandler.UsbDeviceContext} instances for {@link ControllerHandler}.
 */
final class ControllerDeviceClassifier {
    private final ControllerHandler handler;

    ControllerDeviceClassifier(ControllerHandler handler) {
        this.handler = handler;
    }

    static InputDevice.MotionRange getMotionRangeForJoystickAxis(InputDevice dev, int axis) {
        InputDevice.MotionRange range;

        // First get the axis for SOURCE_JOYSTICK
        range = dev.getMotionRange(axis, InputDevice.SOURCE_JOYSTICK);
        if (range == null) {
            // Now try the axis for SOURCE_GAMEPAD
            range = dev.getMotionRange(axis, InputDevice.SOURCE_GAMEPAD);
        }

        return range;
    }

    static boolean isController(InputDevice device) {
        return device != null && hasJoystickAxes(device);
    }

    static boolean hasJoystickAxes(InputDevice device) {
        if ((device.getSources() & InputDevice.SOURCE_JOYSTICK) != InputDevice.SOURCE_JOYSTICK) {
            return false;
        }
        if (getMotionRangeForJoystickAxis(device, MotionEvent.AXIS_X) != null &&
                getMotionRangeForJoystickAxis(device, MotionEvent.AXIS_Y) != null) {
            return true;
        }
        return JoyConPairing.sideFor(device.getVendorId(), device.getProductId()) == JoyConPairing.Side.RIGHT &&
                JoyConMapping.stickAxes(JoyConPairing.Side.RIGHT,
                        JoyConControllerSupport.availableJoystickAxes(device)) != null;
    }

    static boolean hasGamepadButtons(InputDevice device) {
        return (device.getSources() & InputDevice.SOURCE_GAMEPAD) == InputDevice.SOURCE_GAMEPAD;
    }

    /**
     * Whether the device advertises at least one standard gamepad face button (A/B/X/Y) or
     * generic HID gamepad button (BUTTON_1..BUTTON_4 for fight sticks / DirectInput pads using
     * {@code Generic.kl}). Distinguishes real button-only controllers from TV remotes and virtual
     * search/CEC devices whose kernel drivers set {@link InputDevice#SOURCE_GAMEPAD} without
     * actual gamepad buttons (nightjar#318).
     */
    static boolean hasGamepadFaceButtons(InputDevice device) {
        if (device == null) {
            return false;
        }
        boolean[] keys = device.hasKeys(
                KeyEvent.KEYCODE_BUTTON_A,
                KeyEvent.KEYCODE_BUTTON_B,
                KeyEvent.KEYCODE_BUTTON_X,
                KeyEvent.KEYCODE_BUTTON_Y,
                KeyEvent.KEYCODE_BUTTON_1,
                KeyEvent.KEYCODE_BUTTON_2,
                KeyEvent.KEYCODE_BUTTON_3,
                KeyEvent.KEYCODE_BUTTON_4);
        if (keys == null) {
            return false;
        }
        for (boolean hasKey : keys) {
            if (hasKey) {
                return true;
            }
        }
        return false;
    }

    /**
     * Whether the device declares {@link InputDevice#SOURCE_GAMEPAD} and exposes real gamepad face
     * buttons, rather than a TV remote or system key device that merely sets the source flag.
     */
    static boolean hasRealGamepadButtons(InputDevice device) {
        return device != null && hasGamepadButtons(device) && hasGamepadFaceButtons(device);
    }

    /**
     * Whether the device is a controller at all: joystick axes or real gamepad buttons. A fight
     * stick or NES-style pad with only a hat and face buttons has no X/Y sticks and still counts;
     * a TV remote that advertises {@code SOURCE_GAMEPAD} without face buttons does not.
     */
    /**
     * Whether a device is a player's pad: a gamepad with sticks, or an external one without. Built-in or
     * virtual devices that merely advertise gamepad keys (#29, #30) are not, until they send gamepad input.
     */
    static boolean isPlayerPad(InputDevice device) {
        return device != null && isGamepadDevice(device) && (hasJoystickAxes(device) || isExternal(device));
    }

    static boolean isGamepadDevice(InputDevice device) {
        return device != null && (hasJoystickAxes(device) || hasRealGamepadButtons(device));
    }

    /**
     * Whether this is an ordinary keyboard rather than a pad that also types: its layout is alphabetic and it has
     * neither real gamepad buttons nor the gamepad's A button.
     */
    static boolean isAlphabeticKeyboard(InputDevice device) {
        return device.getKeyboardType() == InputDevice.KEYBOARD_TYPE_ALPHABETIC &&
                !hasRealGamepadButtons(device) && !device.hasKeys(KeyEvent.KEYCODE_BUTTON_A)[0];
    }

    /**
     * Fire TV, Android TV, and similar remotes have a D-pad without an alphabetic keyboard,
     * joystick axes, or real gamepad face buttons, even if their kernel driver sets
     * {@link InputDevice#SOURCE_GAMEPAD} (nightjar#318).
     */
    static boolean isRemoteControlDevice(InputDevice device) {
        return device != null && !device.isVirtual() && device.getId() >= 0 &&
                device.supportsSource(InputDevice.SOURCE_DPAD) &&
                device.getKeyboardType() != InputDevice.KEYBOARD_TYPE_ALPHABETIC &&
                !hasJoystickAxes(device) && !hasRealGamepadButtons(device);
    }

    static boolean isRemoteControlEvent(KeyEvent event) {
        InputDevice device = event.getDevice();
        if (device != null) return isRemoteControlDevice(device);
        // A remote can disappear between the press and release; preserve its event source.
        return event.isFromSource(InputDevice.SOURCE_DPAD) &&
                !event.isFromSource(InputDevice.SOURCE_GAMEPAD) &&
                !event.isFromSource(InputDevice.SOURCE_JOYSTICK);
    }

    static boolean isGameControllerDevice(InputDevice device) {
        if (device == null) {
            return true;
        }

        if (isRemoteControlDevice(device)) return false;

        if (hasJoystickAxes(device) || hasRealGamepadButtons(device)) {
            // Has real joystick axes or gamepad face buttons
            return true;
        }

        if (hasGamepadButtons(device)) {
            // SOURCE_GAMEPAD without joystick axes or real gamepad buttons (TV remote / CEC /
            // search device that spuriously sets SOURCE_GAMEPAD, nightjar#318).
            return false;
        }

        // HACK for https://issuetracker.google.com/issues/163120692
        if (Build.VERSION.SDK_INT == Build.VERSION_CODES.R) {
            if (device.getId() == -1) {
                // This "virtual" device could be input from any of the attached devices.
                // Look to see if any gamepads are connected.
                int[] ids = InputDevice.getDeviceIds();
                for (int id : ids) {
                    InputDevice dev = InputDevice.getDevice(id);
                    if (dev == null) {
                        // This device was removed during enumeration
                        continue;
                    }

                    // If there are any gamepad devices connected, we'll
                    // report that this virtual device is a gamepad.
                    if (hasJoystickAxes(dev) || hasRealGamepadButtons(dev)) {
                        return true;
                    }
                }
            }
        }

        // Preserve non-alphabetic controller sub-devices without joystick axes or SOURCE_GAMEPAD
        // (DS4/DualSense standalone touchpads, built-in handheld gpio-keys / Back-as-Select).
        return device.getKeyboardType() != InputDevice.KEYBOARD_TYPE_ALPHABETIC;
    }

    static short getAttachedControllerMask(Context context) {
        return attachedMasks(context)[0];
    }

    /** The slots of {@link #getAttachedControllerMask} that hold PlayStation controllers (psmap). */
    static short getAttachedPlayStationMask(Context context) {
        return attachedMasks(context)[1];
    }

    /** Whether a real controller is attached; {@link #getAttachedControllerMask} counts the on-screen one too. */
    static boolean hasAttachedController(Context context) {
        return attachedMasks(context)[2] != 0;
    }

    private static boolean isPlayStation(int vendorId, int productId) {
        return vendorId == 0x054c || MoonBridge.guessControllerType(vendorId, productId) == MoonBridge.LI_CTYPE_PS;
    }

    /** USB controllers the driver takes that Android did not already list as gamepads. */
    static java.util.List<UsbDevice> driverPads(Context context, PreferenceConfiguration config,
                                               java.util.Map<Long, Integer> countedJoystickVidPidCounts) {
        java.util.List<UsbDevice> pads = new java.util.ArrayList<>();
        UsbManager usbManager = (UsbManager) context.getSystemService(Context.USB_SERVICE);
        if (usbManager != null) {
            for (UsbDevice dev : usbManager.getDeviceList().values()) {
                if (!UsbDriverService.shouldClaimDevice(context, dev, config)) {
                    continue;
                }
                // Skip devices already counted as joystick InputDevices, while letting SC26 and
                // GameSir G7 Pro 8K yellow HID mode count even when a secondary kernel
                // keyboard/mouse InputDevice is present, consuming one joystick match per dongle.
                boolean directHid = com.limelight.binding.input.driver.SteamController2026Driver.canClaimDevice(dev)
                        || com.limelight.binding.input.driver.GameSirHidController.canClaimDevice(dev);
                long vidPidKey = (((long) dev.getVendorId()) << 16) | (dev.getProductId() & 0xFFFFL);
                boolean alreadyCounted;
                if (directHid) {
                    Integer remaining = countedJoystickVidPidCounts.get(vidPidKey);
                    if (remaining != null && remaining > 0) {
                        countedJoystickVidPidCounts.put(vidPidKey, remaining - 1);
                        alreadyCounted = true;
                    } else {
                        alreadyCounted = false;
                    }
                } else {
                    alreadyCounted = UsbDriverService.isRecognizedInputDevice(dev);
                }
                if (!alreadyCounted) pads.add(dev);
            }
        }
        return pads;
    }

    /** {every counted controller's slot, the PlayStation ones among them, how many are real}. */
    private static short[] attachedMasks(Context context) {
        int count = 0;
        short mask = 0;
        short playStation = 0;

        // Count all input devices that are gamepads (combining paired Joy-Con L+R into one slot).
        java.util.HashMap<Long, Integer> countedJoystickVidPidCounts = new java.util.HashMap<>();
        java.util.Map<Integer, JoyConPairing.Side> joyCons = new java.util.HashMap<>();
        java.util.List<InputDevice> joystickDevices = new java.util.ArrayList<>();
        InputManager im = (InputManager) context.getSystemService(Context.INPUT_SERVICE);
        for (int id : im.getInputDeviceIds()) {
            InputDevice dev = im.getInputDevice(id);
            // In split screen, the other side's pads are not this stream's.
            if (dev == null || !ControllerHandler.padsOfThisProcess.test(id)) {
                continue;
            }
            if (hasJoystickAxes(dev)) {
                joystickDevices.add(dev);
                JoyConPairing.Side joyConSide = JoyConPairing.sideFor(dev.getVendorId(), dev.getProductId());
                if (joyConSide != null) {
                    joyCons.put(id, joyConSide);
                }
            }
        }
        JoyConPairing joyConPairing = new JoyConPairing();
        if (!joyCons.isEmpty()) {
            joyConPairing.update(joyCons);
        }
        for (InputDevice dev : ControllerPlayers.inChosenOrder(joystickDevices)) {
            JoyConPairing.Side joyConSide = JoyConPairing.sideFor(dev.getVendorId(), dev.getProductId());
            if (joyConSide == JoyConPairing.Side.RIGHT && joyConPairing.isPaired(dev.getId())) {
                // Combined into its paired Left Joy-Con's slot.
                continue;
            }
            LimeLog.info("Counting InputDevice: " + dev.getName());
            long vidPidKey = (((long) dev.getVendorId()) << 16) | (dev.getProductId() & 0xFFFFL);
            countedJoystickVidPidCounts.merge(vidPidKey, 1, Integer::sum);
            if (isPlayStation(dev.getVendorId(), dev.getProductId())) {
                playStation |= 1 << count;
            }
            mask |= 1 << count++;
        }

        // Count all USB devices that match our drivers (including plug-and-play Steam Controller 2026)
        PreferenceConfiguration config = PreferenceConfiguration.readPreferences(context);
        for (UsbDevice dev : driverPads(context, config, countedJoystickVidPidCounts)) {
            // A wireless puck stays enumerated when no controller is linked (nightjar#279).
            if (com.limelight.binding.input.driver.SteamController2026Driver.isPuckDevice(
                    dev.getVendorId(), dev.getProductId())) continue;
            LimeLog.info("Counting UsbDevice: " + dev.getDeviceName());
            if (isPlayStation(dev.getVendorId(), dev.getProductId())) {
                playStation |= 1 << count;
            }
            mask |= 1 << count++;
        }

        if (ControllerHandler.onscreenOwnsPlayerOne(config)) {
            // The pads counted above arrive from controller 2 up.
            mask = (short) (mask << 1);
            playStation = (short) (playStation << 1);
        }

        if (config.onscreenController) {
            LimeLog.info("Counting OSC gamepad");
            mask |= 1;
        }

        LimeLog.info("Enumerated " + count + " gamepads");
        return new short[] {mask, playStation, (short) count};
    }

    static boolean isAssociatedJoystick(InputDevice originalDevice, InputDevice possibleAssociatedJoystick) {
        if (possibleAssociatedJoystick == null) {
            return false;
        }

        // This can't be an associated joystick if it's not a joystick
        if ((possibleAssociatedJoystick.getSources() & InputDevice.SOURCE_JOYSTICK) != InputDevice.SOURCE_JOYSTICK) {
            return false;
        }

        // Make sure the device names *don't* match in order to prevent us from accidentally matching
        // on another of the exact same device.
        if (possibleAssociatedJoystick.getName().equals(originalDevice.getName())) {
            return false;
        }

        // Make sure the descriptor matches. This can match in cases where two of the exact same
        // input device are connected, so we perform the name check to exclude that case.
        if (!possibleAssociatedJoystick.getDescriptor().equals(originalDevice.getDescriptor())) {
            return false;
        }

        return true;
    }

    static boolean hasButtonUnderTouchpad(InputDevice dev, byte type) {
        // It has to have a touchpad to have a button under it
        if ((dev.getSources() & InputDevice.SOURCE_TOUCHPAD) != InputDevice.SOURCE_TOUCHPAD) {
            return false;
        }

        // Landroid/view/InputDevice;->hasButtonUnderPad()Z is blocked after O
        if (Build.VERSION.SDK_INT <= Build.VERSION_CODES.O) {
            try {
                return (Boolean) dev.getClass().getMethod("hasButtonUnderPad").invoke(dev);
            } catch (NoSuchMethodException e) {
                e.printStackTrace();
            } catch (IllegalAccessException e) {
                e.printStackTrace();
            } catch (InvocationTargetException e) {
                e.printStackTrace();
            } catch (ClassCastException e) {
                e.printStackTrace();
            }
        }

        // We can't use the platform API, so we'll have to just guess based on the gamepad type.
        // If this is a PlayStation controller with a touchpad, we know it has a clickpad.
        return type == MoonBridge.LI_CTYPE_PS;
    }

    static boolean isExternal(InputDevice dev) {
        int override = NightjarInputJni.isExternalOverride(Build.MODEL, dev.getName());
        if (override >= 0) {
            return override == 1;
        }

        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.Q) {
            // Landroid/view/InputDevice;->isExternal()Z is officially public on Android Q
            return dev.isExternal();
        }
        else {
            try {
                // Landroid/view/InputDevice;->isExternal()Z is on the light graylist in Android P
                return (Boolean) dev.getClass().getMethod("isExternal").invoke(dev);
            } catch (NoSuchMethodException e) {
                e.printStackTrace();
            } catch (IllegalAccessException e) {
                e.printStackTrace();
            } catch (InvocationTargetException e) {
                e.printStackTrace();
            } catch (ClassCastException e) {
                e.printStackTrace();
            }
        }

        // Answer true if we don't know
        return true;
    }

    static boolean isDualSense(int vendorId, int productId) {
        return vendorId == 0x054c && (productId == 0x0ce6 || productId == 0x0df2);
    }

    @TargetApi(31)
    static boolean hasRumbleVibrators(VibratorManager vm) {
        if (vm == null) return false;
        int[] vibratorIds = vm.getVibratorIds();
        return vibratorIds != null && vibratorIds.length > 0;
    }

    @TargetApi(31)
    static boolean hasMultiRumbleVibrators(VibratorManager vm) {
        if (vm == null) return false;
        int[] vibratorIds = vm.getVibratorIds();
        return vibratorIds != null && vibratorIds.length >= 2;
    }

    @TargetApi(31)
    static boolean hasQuadRumbleVibrators(VibratorManager vm) {
        if (vm == null) return false;
        int[] vibratorIds = vm.getVibratorIds();
        return vibratorIds != null && vibratorIds.length >= 4;
    }

    // A TV remote can advertise even a face button (#436). In separate-player mode wait
    // for a gamepad press if a button-only device also has a remote's OK and TV controls.
    // Once assigned, the same device's D-pad and presence belong to its controller.
    boolean awaitingGamepadButton(InputDevice device) {
        return handler.prefConfig.multiController && device != null && isRemoteCandidate(device)
                && hasGamepadFaceButtons(device) && hasRemoteLayout(probeRemoteKeys(device));
    }

    private boolean isRemoteCandidate(InputDevice device) {
        return hasRemoteShape(device)
                && !handler.inputDeviceContexts.containsKeyInt(device.getId()) && isExternal(device);
    }

    /**
     * Whether an external device is a TV remote by its keys, also one that advertises a gamepad's (nightjar#318, #436):
     * for texts that name the input in the hand before any key was pressed.
     */
    static boolean looksLikeRemote(InputDevice device) {
        return isRemoteControlDevice(device) || (hasRemoteShape(device) && hasGamepadFaceButtons(device)
                && hasRemoteLayout(probeRemoteKeys(device)));
    }

    private static boolean hasRemoteShape(InputDevice device) {
        return hasGamepadButtons(device) && device.supportsSource(InputDevice.SOURCE_DPAD)
                && !hasJoystickAxes(device) && device.getKeyboardType() != InputDevice.KEYBOARD_TYPE_ALPHABETIC;
    }

    private static boolean[] probeRemoteKeys(InputDevice device) {
        return device.hasKeys(KeyEvent.KEYCODE_DPAD_CENTER, KeyEvent.KEYCODE_TV_INPUT,
                KeyEvent.KEYCODE_TV_POWER, KeyEvent.KEYCODE_VOICE_ASSIST,
                KeyEvent.KEYCODE_ASSIST, KeyEvent.KEYCODE_VOLUME_UP, KeyEvent.KEYCODE_VOLUME_DOWN);
    }

    private static boolean hasRemoteLayout(boolean[] keys) {
        return keys[0] && (keys[1] || keys[2] || keys[3] || keys[4] || (keys[5] && keys[6]));
    }

    // Only capability flags go into the exported stream summary. A host screenshot shows
    // emulated controllers, so it cannot tell which Android capabilities led to a slot.
    void logControllerCandidate(InputDevice device) {
        if (!handler.prefConfig.multiController || device == null || (!hasGamepadButtons(device)
                && !device.supportsSource(InputDevice.SOURCE_JOYSTICK))) return;
        boolean face = hasGamepadFaceButtons(device);
        boolean[] keys = probeRemoteKeys(device);
        LimeLog.info("Stream summary: Android input external=" + isExternal(device)
                + " dpad=" + device.supportsSource(InputDevice.SOURCE_DPAD)
                + " gamepad=" + hasGamepadButtons(device) + " sticks=" + hasJoystickAxes(device)
                + " face=" + face + " center=" + keys[0] + " tv=" + (keys[1] || keys[2])
                + " assist=" + (keys[3] || keys[4]) + " volume=" + (keys[5] && keys[6])
                + " deferred=" + (isRemoteCandidate(device) && face && hasRemoteLayout(keys)));
    }

    private boolean countsAsExternalController(InputDevice device, boolean external) {
        return !awaitingGamepadButton(device) && ControllerHandler.countsAsExternalController(external,
                isGamepadDevice(device), isRemoteControlDevice(device), isAlphabeticKeyboard(device),
                isHandheldControls(device));
    }

    boolean hasExternalControllers() {
        for (ControllerHandler.InputDeviceContext context : handler.inputDeviceContexts.values()) {
            // A handheld's own pad is always there; counting it would keep the touch controls off for good. A remote
            // or an ordinary keyboard is not a controller either.
            InputDevice device = context.inputDevice;
            if (device != null && countsAsExternalController(device, context.external)) {
                return true;
            }
        }
        if (!handler.usbDeviceContexts.isEmpty()) return true;
        // Before the first input event, look at what is attached rather than waiting for it to send one.
        if (handler.inputManager == null) return false;
        for (int id : handler.inputManager.getInputDeviceIds()) {
            InputDevice device = handler.inputManager.getInputDevice(id);
            if (device != null && countsAsExternalController(device, isExternal(device))) {
                return true;
            }
        }
        return false;
    }

    /**
     * The external controllers {@link #hasExternalControllers} counts, as {model, name} pairs in the order they
     * connected (Android numbers input devices upwards as they attach; the USB driver's come after), each model once.
     * The model is the key its button mapping uses, so the on-screen controls can bring the layout saved for it.
     */
    java.util.List<String[]> externalControllerModels() {
        java.util.List<String[]> out = new java.util.ArrayList<>();
        if (handler.inputManager != null) {
            int[] ids = handler.inputManager.getInputDeviceIds().clone();
            java.util.Arrays.sort(ids);
            for (int id : ids) {
                InputDevice device = handler.inputManager.getInputDevice(id);
                if (device == null) continue;
                ControllerHandler.InputDeviceContext context = handler.inputDeviceContexts.get(id);
                boolean external = context != null ? context.external : isExternal(device);
                if (!countsAsExternalController(device, external)) continue;
                addModel(out, ControllerButtonMap.deviceKey(device.getVendorId(), device.getProductId(), device.getName()),
                        device.getName());
            }
        }
        java.util.List<ControllerHandler.UsbDeviceContext> usb = new java.util.ArrayList<>(handler.usbDeviceContexts.values());
        usb.sort((a, b) -> Integer.compare(a.id, b.id));
        for (ControllerHandler.UsbDeviceContext context : usb) {
            String model = ControllerButtonMap.deviceKey(context.vendorId, context.productId, null);
            addModel(out, model, String.format(java.util.Locale.ROOT, "USB %04x:%04x",
                    context.vendorId & 0xFFFF, context.productId & 0xFFFF));
        }
        return out;
    }

    private static void addModel(java.util.List<String[]> out, String model, String name) {
        for (String[] known : out) if (known[0].equals(model)) return;
        out.add(new String[] {model, name == null || name.trim().isEmpty() ? model : name.trim()});
    }

    boolean shouldIgnoreBack(InputDevice dev) {
        boolean external = isExternal(dev);
        boolean internalGamepad = false;
        boolean internalSelect = false;
        if (!external) {
            boolean[] internal = handler.findInternalGamepadAndSelect();
            internalGamepad = internal[0];
            internalSelect = internal[1];
        }
        return NightjarInputJni.shouldIgnoreBack(
                dev.getName(), hasJoystickAxes(dev), hasRealGamepadButtons(dev),
                external, internalGamepad, internalSelect);
    }

    boolean[] findInternalGamepadAndSelect() {
        InputManager im = (InputManager) handler.activityContext.getSystemService(Context.INPUT_SERVICE);

        boolean foundInternalGamepad = false;
        boolean foundInternalSelect = false;
        boolean foundGamepad = false;
        for (int id : im.getInputDeviceIds()) {
            InputDevice currentDev = im.getInputDevice(id);
            if (currentDev == null) {
                continue;
            }
            if (!currentDev.isVirtual() && hasRealGamepadButtons(currentDev)) {
                foundGamepad = true;
            }

            // Ignore external devices
            if (isExternal(currentDev)) {
                continue;
            }

            // Note that we are explicitly NOT excluding the device a Back came from here,
            // since the other gamepad buttons may be on that device and that's fine.
            if (currentDev.hasKeys(KeyEvent.KEYCODE_BUTTON_SELECT)[0]) {
                foundInternalSelect = true;
            }

            // Require SOURCE_GAMEPAD plus real gamepad buttons (not bare KEYCODE_BUTTON_A alone,
            // since the Shield Android TV virtual mouse claims KEYCODE_BUTTON_A without SOURCE_GAMEPAD,
            // and not bare SOURCE_GAMEPAD alone, since TV remotes may set it without face buttons).
            if (hasRealGamepadButtons(currentDev)) {
                foundInternalGamepad = true;
            }
        }
        return new boolean[] {foundInternalGamepad, foundInternalSelect, foundGamepad};
    }

    boolean backIsSpareButton() {
        boolean[] found = handler.findInternalGamepadAndSelect();
        return ControllerHandler.backIsSpareButton(found[0], found[1], found[2]);
    }

    /** Whether a gamepad Android lists as external is the handheld's own controls. */
    boolean isHandheldControls(InputDevice device) {
        if (device == null) return false;
        int gamepads = 0;
        for (int id : InputDevice.getDeviceIds()) {
            InputDevice other = InputDevice.getDevice(id);
            if (other != null && !other.isVirtual() && hasJoystickAxes(other)) gamepads++;
        }
        boolean attachedUsb = false;
        UsbManager usbManager = (UsbManager) handler.activityContext.getSystemService(Context.USB_SERVICE);
        if (usbManager != null) {
            for (UsbDevice usb : usbManager.getDeviceList().values()) {
                if (usb.getVendorId() == device.getVendorId() && usb.getProductId() == device.getProductId()) {
                    attachedUsb = true;
                }
            }
        }
        return ControllerHandler.looksLikeHandheldControls(device.getName(), device.getVendorId(), gamepads == 1, attachedUsb);
    }

    /** What the controller plays with in the stream's PC and game. */
    void loadMaps(ControllerHandler.UsbDeviceContext context) {
        ControllerMapLayers.Maps maps = ControllerMapLayers.forStream(handler.activityContext, handler.mapScope,
                ControllerButtonMap.deviceKey(context.vendorId, context.productId, null));
        context.buttonMap = maps.buttons;
        context.axisMap = maps.axes;
    }

    void loadMaps(ControllerHandler.InputDeviceContext context) {
        ControllerMapLayers.Maps maps = ControllerMapLayers.forStream(handler.activityContext, handler.mapScope,
                ControllerButtonMap.deviceKey(context.vendorId, context.productId, context.name));
        context.buttonMap = maps.buttons;
        context.axisMap = maps.axes;
    }

    ControllerHandler.UsbDeviceContext createUsbDeviceContextForDevice(AbstractController device) {
        ControllerHandler.UsbDeviceContext context = handler.new UsbDeviceContext();

        context.id = device.getControllerId();
        context.device = device;
        context.external = true;

        context.vendorId = device.getVendorId();
        context.productId = device.getProductId();
        loadMaps(context);
        context.stickCalibration = GamepadStickCalibration.load(handler.activityContext,
                context.vendorId, context.productId, null, null);
        context.gyroMapping = GyroMappingPreferences.transformerForModel(handler.activityContext,
                ControllerButtonMap.deviceKey(context.vendorId, context.productId, null));

        context.leftStickDeadzoneRadius = (float) handler.stickDeadzone;
        context.rightStickDeadzoneRadius = (float) handler.stickDeadzone;
        context.stickOuterDeadzone = handler.stickOuterDeadzone;
        context.triggerDeadzone = handler.triggerDeadzone;

        return context;
    }

    ControllerHandler.InputDeviceContext createInputDeviceContextForDevice(InputDevice dev) {
        ControllerHandler.InputDeviceContext context = handler.new InputDeviceContext();
        String devName = dev.getName();

        LimeLog.info("Creating controller context for device: " + devName);
        LimeLog.info("Vendor ID: " + dev.getVendorId());
        LimeLog.info("Product ID: " + dev.getProductId());
        LimeLog.info(dev.toString());

        context.inputDevice = dev;
        context.name = devName;
        context.id = dev.getId();
        context.external = isExternal(dev);

        context.vendorId = dev.getVendorId();
        context.productId = dev.getProductId();
        context.joyCon = JoyConMapping.DeviceState.create(context.vendorId, context.productId, true);
        loadMaps(context);
        context.stickCalibration = GamepadStickCalibration.load(handler.activityContext,
                context.vendorId, context.productId, devName, dev.getDescriptor());

        // These aren't always present in the Android key layout files, so they won't show up
        // in our normal InputDevice.hasKeys() probing.
        context.hasPaddles = MoonBridge.guessControllerHasPaddles(context.vendorId, context.productId);
        context.hasShare = MoonBridge.guessControllerHasShareButton(context.vendorId, context.productId);

        configureVibrators(context, dev);
        configureMotionSensorsAndLights(context, dev);
        configureAxesAndQuirks(context, dev, devName);

        return context;
    }

    private void configureVibrators(ControllerHandler.InputDeviceContext context, InputDevice dev) {
        boolean canCheckBt = !handler.stopped
                && handler.rumbleAllowed
                && handler.prefConfig.sendControllers;
        PadRumbleRoute.Way btWay = canCheckBt
                ? PadRumbleRoute.of(handler.activityContext, dev)
                : PadRumbleRoute.Way.NONE;
        if (btWay == PadRumbleRoute.Way.BLUETOOTH) {
            // On Android 14 TVs with permission, bypass Android's vibrator completely (including
            // cancel()) so nothing hits the InputReader queued-listener race.
            context.vibratorManager = null;
            context.vibrator = null;
            context.quadVibrators = false;
            context.btNeedsPermission = false;
            context.btDirectPreferred = true;
            reportRumbleRoute(context, dev, "bt-hid-waiting");
            return;
        }
        String route = attachAndroidVibrators(context, dev);
        if (btWay == PadRumbleRoute.Way.BLUETOOTH_NEEDS_PERMISSION) {
            context.btNeedsPermission = true;
            route = "none".equals(route) ? "bt-hid-no-permission" : route + ",bt-hid-no-permission";
            handler.mainThreadHandler.post(() -> {
                if (!handler.stopped && handler.activityContext instanceof com.limelight.Game) {
                    ((com.limelight.Game) handler.activityContext).askForBluetoothRumble();
                }
            });
        }
        reportRumbleRoute(context, dev, route);
    }

    /** Attaches Android's own vibrators (InputDevice or internal handheld fallback) and returns the route name. */
    String attachAndroidVibrators(ControllerHandler.InputDeviceContext context, InputDevice dev) {
        String route = "none";
        // Try to use the InputDevice's associated vibrators first (nightjar#277: accept 1/2/3/4+ motors
        // and non-amplitude-controlled vibrators instead of dropping to NullVibrator).
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.S && hasQuadRumbleVibrators(dev.getVibratorManager())) {
            context.vibratorManager = dev.getVibratorManager();
            context.quadVibrators = true;
            route = "vm-quad";
        }
        else if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.S && hasRumbleVibrators(dev.getVibratorManager())) {
            context.vibratorManager = dev.getVibratorManager();
            context.quadVibrators = false;
            route = dev.getVibratorManager().getVibratorIds().length == 1 ? "vm-single" : "vm-multi";
        }
        else if (dev.getVibrator().hasVibrator()) {
            context.vibrator = dev.getVibrator();
            route = "legacy-vibrator";
        }
        else if (!context.external) {
            // If this is an internal controller, try to use the device's vibrator
            if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.S && hasQuadRumbleVibrators(handler.deviceVibratorManager)) {
                context.vibratorManager = handler.deviceVibratorManager;
                context.quadVibrators = true;
                route = "device-vm-quad";
            }
            else if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.S && hasMultiRumbleVibrators(handler.deviceVibratorManager)) {
                context.vibratorManager = handler.deviceVibratorManager;
                context.quadVibrators = false;
                route = "device-vm-multi";
            }
            else if (handler.deviceVibrator.hasVibrator()) {
                context.vibrator = handler.deviceVibrator;
                route = "device-vibrator";
            }
        }
        return route;
    }

    /** For the log and the problem report; a later call for the same controller replaces the entry. */
    static void reportRumbleRoute(ControllerHandler.InputDeviceContext context, InputDevice dev, String route) {
        recordRumbleRoute(context.vendorId, context.productId, context.external, dev, route);
    }

    /** Records privacy-safe controller vibrator diagnostics and rumble route from outside a stream (e.g. Controller test). */
    public static void recordRumbleRoute(InputDevice dev, String route) {
        if (dev == null) {
            return;
        }
        boolean external = Build.VERSION.SDK_INT < Build.VERSION_CODES.Q || dev.isExternal();
        recordRumbleRoute(dev.getVendorId(), dev.getProductId(), external, dev, route);
    }

    private static void recordRumbleRoute(int vendorId, int productId, boolean external, InputDevice dev, String route) {
        String summary = formatVibratorDiagnostics(vendorId, productId, external, dev, route);
        LimeLog.info("Controller rumble: " + summary);
        com.limelight.utils.ProblemReport.recordControllerRumble(
                String.format(java.util.Locale.ROOT, "%04x:%04x:%s",
                        vendorId & 0xFFFF, productId & 0xFFFF, external ? "ext" : "int"),
                summary);
    }

    /** Formats privacy-safe controller vibrator IDs and amplitude flags for ProblemReport and redacted logs. */
    static String formatVibratorDiagnostics(int vendorId, int productId, boolean external, InputDevice dev, String route) {
        StringBuilder sb = new StringBuilder();
        sb.append(String.format(java.util.Locale.ROOT, "vid=0x%04x pid=0x%04x external=%s",
                vendorId & 0xFFFF, productId & 0xFFFF, external));
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.S && dev != null) {
            VibratorManager vm = dev.getVibratorManager();
            int[] ids = vm != null ? vm.getVibratorIds() : new int[0];
            sb.append(" vmIds=[");
            StringBuilder amps = new StringBuilder("] amp=[");
            for (int i = 0; i < ids.length; i++) {
                if (i > 0) {
                    sb.append(',');
                    amps.append(',');
                }
                sb.append(ids[i]);
                android.os.Vibrator v = vm.getVibrator(ids[i]);
                amps.append(v != null && v.hasAmplitudeControl());
            }
            sb.append(amps).append(']');
        }
        if (dev != null) {
            android.os.Vibrator legacy = dev.getVibrator();
            boolean hasLegacy = legacy != null && legacy.hasVibrator();
            sb.append(" legacy=").append(hasLegacy);
            if (hasLegacy && Build.VERSION.SDK_INT >= Build.VERSION_CODES.O) {
                sb.append("(amp=").append(legacy.hasAmplitudeControl()).append(')');
            }
        }
        sb.append(" route=").append(route);
        return sb.toString();
    }

    private void configureMotionSensorsAndLights(ControllerHandler.InputDeviceContext context, InputDevice dev) {
        // On Android 12, we can try to use the InputDevice's sensors. This may not work if the
        // Linux kernel version doesn't have motion sensor support, which is common for third-party
        // gamepads.
        //
        // Android 12 has a bug that causes InputDeviceSensorManager to cause a NPE on a background
        // thread due to bad error checking in InputListener callbacks. InputDeviceSensorManager is
        // created upon the first call to InputDevice.getSensorManager(), so we avoid calling this
        // on Android 12 unless we have a gamepad that could plausibly have motion sensors.
        // https://cs.android.com/android/_/android/platform/frameworks/base/+/8970010a5e9f3dc5c069f56b4147552accfcbbeb
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.S) {
            if ((Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU || context.vendorId == 0x054c || context.vendorId == 0x057e) && // Sony or Nintendo
                    handler.prefConfig.gamepadMotionSensors && !handler.dropsMotionAndTouchpadFor(context.buttonMap)) {
                android.hardware.SensorManager devSm = dev.getSensorManager();
                if (devSm != null
                        && (devSm.getDefaultSensor(Sensor.TYPE_ACCELEROMETER) != null
                            || ControllerMotionBridge.findGyroscopeSensor(devSm) != null)) {
                    context.sensorManager = devSm;
                }
            }
        }

        // Check if this device has a usable RGB LED and cache that result
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.S) {
            for (Light light : dev.getLightsManager().getLights()) {
                if (light.hasRgbControl()) {
                    context.hasRgbLed = true;
                    break;
                }
            }

            // Light.hasRgbControl() was totally broken prior to Android 14.
            // It always returned true because LIGHT_CAPABILITY_RGB was defined as 0,
            // so we will just guess RGB is supported if it's a PlayStation controller.
            if (Build.VERSION.SDK_INT < Build.VERSION_CODES.UPSIDE_DOWN_CAKE && context.vendorId != 0x054c) {
                context.hasRgbLed = false;
            }
        }
    }

    private void configureAxesAndQuirks(ControllerHandler.InputDeviceContext context, InputDevice dev, String devName) {
        // Detect if the gamepad has Mode and Select buttons according to the Android key layouts.
        // We do this first because other codepaths below may override these defaults.
        boolean[] buttons = dev.hasKeys(KeyEvent.KEYCODE_BUTTON_MODE, KeyEvent.KEYCODE_BUTTON_SELECT, KeyEvent.KEYCODE_BACK, 0);
        context.hasMode = buttons[0];
        context.hasSelect = buttons[1] || buttons[2];
        boolean[] dpadButtons = dev.hasKeys(KeyEvent.KEYCODE_DPAD_UP, KeyEvent.KEYCODE_DPAD_DOWN,
                KeyEvent.KEYCODE_DPAD_LEFT, KeyEvent.KEYCODE_DPAD_RIGHT);
        context.hasHardwareDpadKeys = dpadButtons[0] || dpadButtons[1] || dpadButtons[2] || dpadButtons[3];

        context.touchpadXRange = dev.getMotionRange(MotionEvent.AXIS_X, InputDevice.SOURCE_TOUCHPAD);
        context.touchpadYRange = dev.getMotionRange(MotionEvent.AXIS_Y, InputDevice.SOURCE_TOUCHPAD);
        context.touchpadPressureRange = dev.getMotionRange(MotionEvent.AXIS_PRESSURE, InputDevice.SOURCE_TOUCHPAD);

        context.leftStickXAxis = MotionEvent.AXIS_X;
        context.leftStickYAxis = MotionEvent.AXIS_Y;
        if (getMotionRangeForJoystickAxis(dev, context.leftStickXAxis) != null &&
                getMotionRangeForJoystickAxis(dev, context.leftStickYAxis) != null) {
            // This is a gamepad
            handler.hasGameController = true;
            context.hasJoystickAxes = true;
        }

        InputDevice.MotionRange leftTriggerRange = getMotionRangeForJoystickAxis(dev, MotionEvent.AXIS_LTRIGGER);
        InputDevice.MotionRange rightTriggerRange = getMotionRangeForJoystickAxis(dev, MotionEvent.AXIS_RTRIGGER);
        InputDevice.MotionRange brakeRange = getMotionRangeForJoystickAxis(dev, MotionEvent.AXIS_BRAKE);
        InputDevice.MotionRange gasRange = getMotionRangeForJoystickAxis(dev, MotionEvent.AXIS_GAS);
        InputDevice.MotionRange throttleRange = getMotionRangeForJoystickAxis(dev, MotionEvent.AXIS_THROTTLE);
        InputDevice.MotionRange rxRange = getMotionRangeForJoystickAxis(dev, MotionEvent.AXIS_RX);
        InputDevice.MotionRange ryRange = getMotionRangeForJoystickAxis(dev, MotionEvent.AXIS_RY);
        InputDevice.MotionRange zRange = getMotionRangeForJoystickAxis(dev, MotionEvent.AXIS_Z);
        InputDevice.MotionRange rzRange = getMotionRangeForJoystickAxis(dev, MotionEvent.AXIS_RZ);
        InputDevice.MotionRange hatXRange = getMotionRangeForJoystickAxis(dev, MotionEvent.AXIS_HAT_X);
        InputDevice.MotionRange hatYRange = getMotionRangeForJoystickAxis(dev, MotionEvent.AXIS_HAT_Y);
        if (hatXRange != null && hatYRange != null) {
            context.hatXAxis = MotionEvent.AXIS_HAT_X;
            context.hatYAxis = MotionEvent.AXIS_HAT_Y;
        }
        boolean hasRxRy = rxRange != null && ryRange != null;
        boolean hasButtonC = hasRxRy && devName != null && dev.getVendorId() == 0x054c &&
                dev.hasKeys(KeyEvent.KEYCODE_BUTTON_C)[0];
        boolean hasStartOrMenu = true;
        if (devName != null && devName.contains("ASUS Gamepad")) {
            boolean[] hasStartKey = dev.hasKeys(KeyEvent.KEYCODE_BUTTON_START, KeyEvent.KEYCODE_MENU, 0);
            hasStartOrMenu = hasStartKey[0] || hasStartKey[1];
        }
        context.ignoreBack = shouldIgnoreBack(dev);

        int[] classifyInts = new int[6];
        float[] classifyFloat = new float[1];
        NightjarInputJni.classifyInputDevice(
                context.vendorId, context.productId, devName,
                dev.getSources() == (InputDevice.SOURCE_KEYBOARD | InputDevice.SOURCE_MOUSE),
                leftTriggerRange != null && rightTriggerRange != null,
                brakeRange != null && gasRange != null,
                brakeRange != null && throttleRange != null,
                gasRange != null,
                hasRxRy,
                zRange != null && rzRange != null,
                hasButtonC,
                context.hatXAxis != -1 && context.hatYAxis != -1,
                hasStartOrMenu,
                context.hasSelect,
                context.hasMode,
                context.ignoreBack,
                handler.triggerDeadzone,
                classifyInts,
                classifyFloat);
        context.rightStickXAxis = classifyInts[0];
        context.rightStickYAxis = classifyInts[1];
        context.leftTriggerAxis = classifyInts[2];
        context.rightTriggerAxis = classifyInts[3];
        int quirks = classifyInts[4];
        context.isDualShockStandaloneTouchpad = (quirks & NightjarInputJni.QUIRK_DS4_STANDALONE_TOUCHPAD) != 0;
        context.usesLinuxGamepadStandardFaceButtons = (quirks & NightjarInputJni.QUIRK_LINUX_STD_FACE) != 0;
        context.isNonStandardDualShock4 = (quirks & NightjarInputJni.QUIRK_NON_STD_DS4) != 0;
        context.isServal = (quirks & NightjarInputJni.QUIRK_SERVAL) != 0;
        context.isNonStandardXboxBtController = (quirks & NightjarInputJni.QUIRK_NON_STD_XBOX_BT) != 0;
        context.backIsStart = (quirks & NightjarInputJni.QUIRK_BACK_IS_START) != 0;
        context.modeIsSelect = (quirks & NightjarInputJni.QUIRK_MODE_IS_SELECT) != 0;
        context.searchIsMode = (quirks & NightjarInputJni.QUIRK_SEARCH_IS_MODE) != 0;
        int boolBits = classifyInts[5];
        context.triggersIdleNegative = (boolBits & 1) != 0;
        context.hasSelect = (boolBits & 2) != 0;
        context.hasMode = (boolBits & 4) != 0;
        context.triggerDeadzone = classifyFloat[0];

        if (context.joyCon != null && context.joyCon.combineEnabled) {
            if (handler.joyCon.configureInput(context, dev)) {
                handler.hasGameController = true;
            }
        }

        if (context.leftStickXAxis != -1 && context.leftStickYAxis != -1) {
            context.leftStickDeadzoneRadius = (float) handler.stickDeadzone;
        }
        if (context.rightStickXAxis != -1 && context.rightStickYAxis != -1) {
            context.rightStickDeadzoneRadius = (float) handler.stickDeadzone;
        }
        context.stickOuterDeadzone = handler.stickOuterDeadzone;

        LimeLog.info("Analog stick deadzone: " + context.leftStickDeadzoneRadius + " " + context.rightStickDeadzoneRadius + " outer=" + context.stickOuterDeadzone);
        LimeLog.info("Trigger deadzone: " + context.triggerDeadzone);
    }
}

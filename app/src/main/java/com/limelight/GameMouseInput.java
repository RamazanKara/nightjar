package com.limelight;

import android.os.Build;
import android.os.SystemClock;
import android.view.InputDevice;
import android.view.KeyEvent;
import android.view.MotionEvent;
import android.view.View;

import com.limelight.binding.input.MouseDeltaAccumulator;
import com.limelight.binding.input.StylusButtonMapper;
import com.limelight.nvstream.input.MouseButtonPacket;
import com.limelight.nvstream.jni.MoonBridge;

/**
 * Handles mice, DeX desktop mice, and stylus/eraser pointer fallback for a running stream.
 */
final class GameMouseInput {
    private static final int STYLUS_DOWN_DEAD_ZONE_DELAY = 100;
    private static final int STYLUS_DOWN_DEAD_ZONE_RADIUS = 20;

    private static final int STYLUS_UP_DEAD_ZONE_DELAY = 150;
    private static final int STYLUS_UP_DEAD_ZONE_RADIUS = 50;

    private final Game game;
    private int lastButtonState = 0;
    private boolean mouseTertiaryHeld = false;
    private boolean stylusTertiaryHeld = false;
    private boolean mouseBackHeld = false;
    private boolean mouseForwardHeld = false;
    private boolean nativePenActive = false;
    private final MouseDeltaAccumulator mouseDeltaX = new MouseDeltaAccumulator();
    private final MouseDeltaAccumulator mouseDeltaY = new MouseDeltaAccumulator();
    private final MouseDeltaAccumulator mouseScrollV = new MouseDeltaAccumulator();
    private final MouseDeltaAccumulator mouseScrollH = new MouseDeltaAccumulator();

    private long lastAbsTouchUpTime = 0;
    private long lastAbsTouchDownTime = 0;
    private float lastAbsTouchUpX, lastAbsTouchUpY;
    private float lastAbsTouchDownX, lastAbsTouchDownY;

    GameMouseInput(Game game) {
        this.game = game;
    }

    // A USB or Bluetooth mouse, not a touchscreen, stylus, gamepad touchpad, Steam Controller
    // lizard mouse, or virtual device (nightjar#262).
    boolean hasExternalMouse() {
        for (int id : InputDevice.getDeviceIds()) {
            InputDevice device = InputDevice.getDevice(id);
            if (device == null) continue;
            boolean external = Build.VERSION.SDK_INT < Build.VERSION_CODES.Q || device.isExternal();
            int sources = device.getSources();
            if (isExternalMouseOrRelativeCandidate(device.isVirtual(), external, sources,
                    game.isSteamControllerLizardEvent(device),
                    isGamepadMouseDevice(device, sources), device.getName())) {
                return true;
            }
        }
        return false;
    }

    /**
     * Pure classifier for whether an {@link InputDevice} is a dedicated external mouse/pointing
     * device rather than a composite touchscreen (e.g. Samsung One UI {@code sec_touchpad}),
     * OEM {@code uinput} virtual mouse (e.g. {@code Retroid Pocket Virtual Mouse}),
     * stylus/S-Pen, gamepad with touchpad (DualSense/DS4), or Steam Controller lizard mouse.
     */
    static boolean isExternalMouseCandidate(boolean virtual, boolean external, int sources,
                                            boolean steamControllerLizard) {
        return isExternalMouseCandidate(virtual, external, sources, steamControllerLizard, null);
    }

    static boolean isExternalMouseCandidate(boolean virtual, boolean external, int sources,
                                            boolean steamControllerLizard, String name) {
        if (!external || isExcludedMouseDevice(virtual, sources, steamControllerLizard, name)) return false;
        return (sources & InputDevice.SOURCE_MOUSE) == InputDevice.SOURCE_MOUSE;
    }

    /**
     * Pure classifier for whether an {@link InputDevice} is an external mouse, including when
     * pointer capture switches its reported source to {@code SOURCE_MOUSE_RELATIVE} (nightjar#317).
     */
    static boolean isExternalMouseOrRelativeCandidate(boolean virtual, boolean external, int sources,
                                                      boolean steamControllerLizard, String name) {
        if (!external || isExcludedMouseDevice(virtual, sources, steamControllerLizard, name)) return false;
        return (sources & InputDevice.SOURCE_MOUSE) == InputDevice.SOURCE_MOUSE
                || (sources & InputDevice.SOURCE_MOUSE_RELATIVE) == InputDevice.SOURCE_MOUSE_RELATIVE;
    }

    /**
     * Gamepad-aware external mouse classifier matching {@link #isPhysicalMouseEventCandidate}:
     * allows external composite gaming mice that expose extra {@code SOURCE_JOYSTICK}/
     * {@code SOURCE_GAMEPAD} interfaces without real sticks or face buttons so hotplug removal
     * cleanly clears {@code physicalMouseSeen} and restores host cursor compositing (#222).
     */
    static boolean isExternalMouseOrRelativeCandidate(boolean virtual, boolean external, int sources,
                                                      boolean steamControllerLizard, boolean gamepadDevice,
                                                      String name) {
        if (!external || virtual || steamControllerLizard || gamepadDevice || isVirtualMouseName(name)) {
            return false;
        }
        if ((sources & InputDevice.SOURCE_TOUCHSCREEN) == InputDevice.SOURCE_TOUCHSCREEN) return false;
        if ((sources & InputDevice.SOURCE_STYLUS) == InputDevice.SOURCE_STYLUS) return false;
        if ((sources & InputDevice.SOURCE_BLUETOOTH_STYLUS) == InputDevice.SOURCE_BLUETOOTH_STYLUS) return false;
        return (sources & InputDevice.SOURCE_MOUSE) == InputDevice.SOURCE_MOUSE
                || (sources & InputDevice.SOURCE_MOUSE_RELATIVE) == InputDevice.SOURCE_MOUSE_RELATIVE;
    }

    private static boolean isVirtualMouseName(String name) {
        if (name == null) return false;
        String lower = name.toLowerCase(java.util.Locale.ROOT);
        return lower.contains("virtual mouse") || lower.contains("virtual pointer");
    }

    static boolean isExcludedMouseDevice(boolean virtual, int sources,
                                         boolean steamControllerLizard, String name) {
        if (virtual || steamControllerLizard || isVirtualMouseName(name)) return true;
        if ((sources & InputDevice.SOURCE_TOUCHSCREEN) == InputDevice.SOURCE_TOUCHSCREEN) return true;
        if ((sources & InputDevice.SOURCE_STYLUS) == InputDevice.SOURCE_STYLUS) return true;
        if ((sources & InputDevice.SOURCE_BLUETOOTH_STYLUS) == InputDevice.SOURCE_BLUETOOTH_STYLUS) return true;
        if ((sources & InputDevice.SOURCE_GAMEPAD) == InputDevice.SOURCE_GAMEPAD) return true;
        if ((sources & InputDevice.SOURCE_JOYSTICK) == InputDevice.SOURCE_JOYSTICK) return true;
        return false;
    }

    private static boolean isGamepadMouseDevice(InputDevice device, int deviceSources) {
        if (device == null) return false;
        if ((deviceSources & InputDevice.SOURCE_JOYSTICK) == InputDevice.SOURCE_JOYSTICK
                && device.getMotionRange(MotionEvent.AXIS_X, InputDevice.SOURCE_JOYSTICK) != null
                && device.getMotionRange(MotionEvent.AXIS_Y, InputDevice.SOURCE_JOYSTICK) != null) {
            return true;
        }
        if ((deviceSources & InputDevice.SOURCE_GAMEPAD) == InputDevice.SOURCE_GAMEPAD) {
            boolean[] keys = device.hasKeys(
                    KeyEvent.KEYCODE_BUTTON_A,
                    KeyEvent.KEYCODE_BUTTON_B,
                    KeyEvent.KEYCODE_BUTTON_X,
                    KeyEvent.KEYCODE_BUTTON_Y);
            if (keys != null) {
                for (boolean hasKey : keys) {
                    if (hasKey) return true;
                }
            }
        }
        return false;
    }

    /**
     * Pure classifier for whether a mouse/pointer event should engage physical mouse mode
     * ({@code notePhysicalMouseUsed()}): rejects styluses/erasers, passive {@code ACTION_HOVER_ENTER}/
     * {@code ACTION_HOVER_EXIT} without buttons, Android virtual devices, OEM {@code uinput} virtual mice,
     * composite touchscreens, and gamepad touchpads while still allowing real external mice and
     * built-in DeX/laptop touchpads (nightjar#262).
     */
    static boolean isPhysicalMouseEventCandidate(int actionMasked, int buttonState, int toolType,
                                                 boolean hasDevice, boolean virtual, int sources,
                                                 boolean steamControllerLizard, String name) {
        return isPhysicalMouseEventCandidate(0, actionMasked, buttonState, toolType,
                hasDevice, virtual, false, sources, steamControllerLizard, false, name);
    }

    /**
     * Event-source-aware physical mouse classifier (nightjar#262, nightjar#378): preserves the
     * guards against styluses, passive hover boundaries, OEM {@code uinput} virtual mice, internal
     * composite touchscreens ({@code sec_touchpad}), and real gamepads while accepting real
     * hardware mice that deliver {@code SOURCE_MOUSE_RELATIVE} under pointer capture, Samsung DeX
     * desktop mouse events ({@code 12290 = SOURCE_TOUCHSCREEN | SOURCE_MOUSE}), or uncaptured
     * external composite mice (e.g. gaming mice exposing extra {@code SOURCE_JOYSTICK}/{@code SOURCE_GAMEPAD}
     * HID interfaces without gamepad sticks or face buttons).
     */
    static boolean isPhysicalMouseEventCandidate(int eventSource, int actionMasked, int buttonState, int toolType,
                                                 boolean hasDevice, boolean virtual, boolean external,
                                                 int deviceSources, boolean steamControllerLizard,
                                                 boolean gamepadDevice, String name) {
        if (toolType == MotionEvent.TOOL_TYPE_STYLUS || toolType == MotionEvent.TOOL_TYPE_ERASER) {
            return false;
        }
        boolean relativeMouseEvent = (eventSource & InputDevice.SOURCE_MOUSE_RELATIVE) == InputDevice.SOURCE_MOUSE_RELATIVE;
        boolean mouseEvent = (eventSource & InputDevice.SOURCE_MOUSE) == InputDevice.SOURCE_MOUSE;
        if (!relativeMouseEvent && !mouseEvent
                && ((eventSource & InputDevice.SOURCE_STYLUS) == InputDevice.SOURCE_STYLUS
                || (eventSource & InputDevice.SOURCE_BLUETOOTH_STYLUS) == InputDevice.SOURCE_BLUETOOTH_STYLUS)) {
            return false;
        }
        if ((actionMasked == MotionEvent.ACTION_HOVER_ENTER || actionMasked == MotionEvent.ACTION_HOVER_EXIT)
                && buttonState == 0) {
            return false;
        }
        // Finger input on a non-relative touchscreen+mouse source (e.g. 12290) is touch, never a physical mouse,
        // even on external touchscreens, pre-Android-10 devices, or events without an InputDevice (#222).
        if (!relativeMouseEvent && toolType == MotionEvent.TOOL_TYPE_FINGER
                && (eventSource & InputDevice.SOURCE_TOUCHSCREEN) == InputDevice.SOURCE_TOUCHSCREEN) {
            return false;
        }
        if (!hasDevice) {
            return true;
        }
        if (steamControllerLizard || isVirtualMouseName(name)) {
            return false;
        }
        if (relativeMouseEvent) {
            return !gamepadDevice;
        }
        // Samsung DeX / One UI desktop mode delivers mouse input as 12290 (SOURCE_TOUCHSCREEN | SOURCE_MOUSE).
        if (eventSource == 12290 && !virtual && !gamepadDevice && toolType != MotionEvent.TOOL_TYPE_FINGER) {
            return true;
        }
        // External USB/BT mice may advertise extra HID sources (joystick/gamepad/touch/stylus) while
        // actively sending SOURCE_MOUSE pointer events.
        if (mouseEvent && external && !virtual && !gamepadDevice) {
            return true;
        }
        return !isExcludedMouseDevice(virtual, deviceSources, steamControllerLizard, name);
    }

    private boolean shouldNotePhysicalMouse(MotionEvent event, int eventSource, int buttonState) {
        int toolType = event.getPointerCount() > 0 ? event.getToolType(0) : MotionEvent.TOOL_TYPE_UNKNOWN;
        InputDevice device = event.getDevice();
        boolean external = device != null && (Build.VERSION.SDK_INT < Build.VERSION_CODES.Q || device.isExternal());
        int deviceSources = device != null ? device.getSources() : 0;
        return isPhysicalMouseEventCandidate(
                eventSource,
                event.getActionMasked(),
                buttonState,
                toolType,
                device != null,
                device != null && device.isVirtual(),
                external,
                deviceSources,
                device != null && game.isSteamControllerLizardEvent(device),
                isGamepadMouseDevice(device, deviceSources),
                device != null ? device.getName() : null);
    }

    static boolean isTrackpadDeviceName(String name) {
        if (name == null || name.isEmpty()) {
            return false;
        }
        String lower = name.toLowerCase(java.util.Locale.ROOT);
        return lower.contains("touchpad") ||
                lower.contains("trackpad") ||
                lower.contains("book cover") ||
                lower.contains("keyboard cover") ||
                lower.contains("smart cover") ||
                lower.contains("folio");
    }

    static boolean isTrackpadMotionEvent(MotionEvent event, int eventSource) {
        if ((eventSource & InputDevice.SOURCE_TOUCHPAD) == InputDevice.SOURCE_TOUCHPAD ||
                (eventSource & InputDevice.SOURCE_CLASS_POSITION) != 0) {
            return true;
        }
        if (event.getPointerCount() > 0 && event.getToolType(0) == MotionEvent.TOOL_TYPE_FINGER) {
            return true;
        }
        InputDevice device = event.getDevice();
        if (device != null) {
            return device.supportsSource(InputDevice.SOURCE_TOUCHPAD) ||
                    isTrackpadDeviceName(device.getName());
        }
        return false;
    }

    /** A mouse or pen button the PC knows as held. */
    boolean holdsButton() {
        return lastButtonState != 0;
    }

    static boolean isMouseOrNonFingerEvent(MotionEvent event, int eventSource) {
        // A touchpad's finger touches carry no action button; only its clicks do. Clicks are handled
        // below like a mouse, and the touches go to the trackpad gesture handling.
        boolean hasActionButton = event.getActionButton() != 0;

        return (eventSource & InputDevice.SOURCE_MOUSE) == InputDevice.SOURCE_MOUSE ||
                ((eventSource & InputDevice.SOURCE_CLASS_POSITION) != 0 && hasActionButton) || // SOURCE_TOUCHPAD
                (eventSource & InputDevice.SOURCE_MOUSE_RELATIVE) == InputDevice.SOURCE_MOUSE_RELATIVE ||
                (event.getPointerCount() >= 1 &&
                        (event.getToolType(0) == MotionEvent.TOOL_TYPE_MOUSE ||
                                event.getToolType(0) == MotionEvent.TOOL_TYPE_STYLUS ||
                                event.getToolType(0) == MotionEvent.TOOL_TYPE_ERASER)) ||
                eventSource == 12290; // 12290 = Samsung DeX mode desktop mouse
    }

    void handleMouseOrStylusEvent(View view, MotionEvent event, int eventSource, GamePhysicalTouchpad touchpad) {
        float offsetX = view != null ? GameNativeTouchSender.getStreamViewOffsetX(game, view) : 0f;
        float offsetY = view != null ? GameNativeTouchSender.getStreamViewOffsetY(game, view) : 0f;
        handleMouseOrStylusEvent(view != null, event, eventSource, touchpad, 1f, offsetX, offsetY);
    }

    void handleMouseOrStylusEvent(boolean hasView, MotionEvent event, int eventSource, GamePhysicalTouchpad touchpad,
                                  float coordScale, float coordOffsetX, float coordOffsetY) {
        if (game.isSteamControllerLizardEvent(event.getDevice())) {
            return;
        }
        int buttonState = event.getButtonState();
        int changedButtons = buttonState ^ lastButtonState;

        // The DeX touchpad on the Fold 4 sends proper right click events using BUTTON_SECONDARY,
        // but doesn't send BUTTON_PRIMARY for a regular click. Instead it sends ACTION_DOWN/UP,
        // so we need to fix that up to look like a sane input event to process it correctly.
        if (eventSource == 12290) {
            if (event.getActionMasked() == MotionEvent.ACTION_DOWN) {
                buttonState |= MotionEvent.BUTTON_PRIMARY;
            }
            else if (event.getAction() == MotionEvent.ACTION_UP || event.getAction() == MotionEvent.ACTION_CANCEL) {
                buttonState &= ~MotionEvent.BUTTON_PRIMARY;
            }
            else {
                // We may be faking the primary button down from a previous event,
                // so be sure to add that bit back into the button state.
                buttonState |= (lastButtonState & MotionEvent.BUTTON_PRIMARY);
            }

            changedButtons = buttonState ^ lastButtonState;
        }

        // Ignore mouse input if we're not capturing from our input source
        if (!game.inputCaptureProvider.isCapturingActive()) {
            cancelNativePen();
            if (lastButtonState != 0) {
                releaseMouseButtons();
            }
            mouseDeltaX.reset();
            mouseDeltaY.reset();
            mouseScrollV.reset();
            mouseScrollH.reset();
            // We return here because otherwise the events may end up causing
            // Android to synthesize d-pad events.
            return;
        }

        // The touchpad's click rides on its frames, with the fingers on it.
        if ((eventSource & InputDevice.SOURCE_TOUCHPAD) == InputDevice.SOURCE_TOUCHPAD && touchpad.nativeTouchpad()) {
            touchpad.sendNativeTouchpadFrame(event);
            return;
        }

        // Physical mouse/touchpad input (not stylus/eraser, OEM virtual mice, composite touchscreens,
        // or passive hover enter/exit): engage Automatic mouse mode / Local mouse cursor if configured
        // (nightjar#262, nightjar#378). Skip per-packet device inspection once already active.
        if (game.touchInput != null && !game.touchInput.physicalMouseActive()
                && shouldNotePhysicalMouse(event, eventSource, buttonState)) {
            game.touchInput.notePhysicalMouseUsed();
        }

        boolean trackpadAxes = isTrackpadMotionEvent(event, eventSource) ||
                (game.prefConfig.trackpadSwapAxis &&
                        event.getDevice() == null &&
                        (eventSource & InputDevice.SOURCE_MOUSE_RELATIVE) == InputDevice.SOURCE_MOUSE_RELATIVE);

        // Always update the position before sending any button events. If we're
        // dealing with a stylus without hover support, our position might be
        // significantly different than before.
        if (game.inputCaptureProvider.eventHasRelativeMouseAxes(event)) {
            float rawX = game.inputCaptureProvider.getRelativeAxisX(event);
            float rawY = game.inputCaptureProvider.getRelativeAxisY(event);
            float scaleX = game.prefConfig.mouseSpeed / 100f;
            float scaleY = scaleX;
            if (trackpadAxes) {
                if (game.prefConfig.trackpadSwapAxis) {
                    float tmp = rawX;
                    rawX = rawY;
                    rawY = tmp;
                }
                scaleX *= game.prefConfig.trackpadSensitivityX / 100f;
                scaleY *= game.prefConfig.trackpadSensitivityY / 100f;
            }
            short deltaX = (short)mouseDeltaX.scale(rawX, scaleX);
            short deltaY = (short)mouseDeltaY.scale(rawY, scaleY);

            if (deltaX != 0 || deltaY != 0) {
                if (game.trackpadPointer != null) game.trackpadPointer.noteSteered();
                if (game.trackpadPointer != null && game.trackpadPointer.isMouseLocalCursor()) {
                    game.trackpadPointer.moveMouseBy(deltaX, deltaY);
                }
                else if (game.prefConfig.absoluteMouseMode) {
                    // NB: view may be null, but we can unconditionally use streamView because we don't need to adjust
                    // relative axis deltas for the position of the streamView within the parent's coordinate system.
                    game.conn.sendMouseMoveAsMousePosition(deltaX, deltaY, (short)game.streamView.getWidth(), (short)game.streamView.getHeight());
                }
                else {
                    game.conn.sendMouseMove(deltaX, deltaY);
                }
            }
        }
        else if ((eventSource & InputDevice.SOURCE_CLASS_POSITION) != 0) {
            // If this input device is not associated with the view itself (like a trackpad),
            // we'll convert the device-specific coordinates to use to send the cursor position.
            // This really isn't ideal but it's probably better than nothing.
            //
            // Trackpad on newer versions of Android (Oreo and later) should be caught by the
            // relative axes case above. If we get here, we're on an older version that doesn't
            // support pointer capture.
            InputDevice device = event.getDevice();
            if (device != null) {
                InputDevice.MotionRange xRange = device.getMotionRange(MotionEvent.AXIS_X, eventSource);
                InputDevice.MotionRange yRange = device.getMotionRange(MotionEvent.AXIS_Y, eventSource);

                // All touchpads coordinate planes should start at (0, 0)
                if (xRange != null && yRange != null && xRange.getMin() == 0 && yRange.getMin() == 0) {
                    int xMax = (int)xRange.getMax();
                    int yMax = (int)yRange.getMax();

                    // Touchpads must be smaller than (65535, 65535)
                    if (xMax <= Short.MAX_VALUE && yMax <= Short.MAX_VALUE) {
                        float posX = event.getX();
                        float posY = event.getY();
                        if (game.prefConfig.trackpadSwapAxis) {
                            float tmpPos = posX;
                            posX = posY;
                            posY = tmpPos;
                            int tmpMax = xMax;
                            xMax = yMax;
                            yMax = tmpMax;
                        }
                        if (game.prefConfig.trackpadSensitivityX < 0) {
                            posX = xMax - posX;
                        }
                        if (game.prefConfig.trackpadSensitivityY < 0) {
                            posY = yMax - posY;
                        }
                        if (game.trackpadPointer != null) game.trackpadPointer.notePointedDirectly();
                        game.conn.sendMousePosition((short)posX, (short)posY,
                                (short)xMax, (short)yMax);
                    }
                }
            }
        }
        else if (hasView && GameNativeTouchSender.trySendPenEvent(game, event, coordScale, coordOffsetX, coordOffsetY)) {
            if (game.trackpadPointer != null) game.trackpadPointer.notePointedDirectly();
            updateNativePenActive(GameNativeTouchSender.getLiTouchTypeFromEvent(event));
            // If our host supports pen events, send it directly; still track stylus barrel buttons
            // (including BUTTON_TERTIARY 0x04 from 3-button pens) for custom mappings and
            // deduplication against Android 14+ KEYCODE_STYLUS_BUTTON_* (nightjar#283).
            handleStylusMotionButtons(changedButtons, buttonState, true, true);
            lastButtonState = buttonState;
            return;
        }
        else if (hasView) {
            // Otherwise send absolute position based on the view for SOURCE_CLASS_POINTER
            updateMousePosition(event, coordScale, coordOffsetX, coordOffsetY);
        }

        if (event.getActionMasked() == MotionEvent.ACTION_SCROLL) {
            float rawVScroll = event.getAxisValue(MotionEvent.AXIS_VSCROLL);
            float rawHScroll = event.getAxisValue(MotionEvent.AXIS_HSCROLL);
            if (trackpadAxes && game.prefConfig.trackpadSwapAxis) {
                float tmp = rawVScroll;
                rawVScroll = rawHScroll;
                rawHScroll = tmp;
            }
            int vScroll = mouseScrollV.scale(rawVScroll, 120f);
            if (vScroll != 0) {
                game.conn.sendMouseHighResScroll((short) vScroll);
            }
            int hScroll = mouseScrollH.scale(rawHScroll, 120f);
            if (hScroll != 0) {
                game.conn.sendMouseHighResHScroll((short) hScroll);
            }
        }

        if ((changedButtons & MotionEvent.BUTTON_PRIMARY) != 0) {
            if ((buttonState & MotionEvent.BUTTON_PRIMARY) != 0) {
                game.conn.sendMouseButtonDown(MouseButtonPacket.BUTTON_LEFT);
            }
            else {
                game.conn.sendMouseButtonUp(MouseButtonPacket.BUTTON_LEFT);
            }
        }

        // Mouse secondary is right click
        if ((changedButtons & MotionEvent.BUTTON_SECONDARY) != 0) {
            if ((buttonState & MotionEvent.BUTTON_SECONDARY) != 0) {
                game.conn.sendMouseButtonDown(MouseButtonPacket.BUTTON_RIGHT);
            }
            else {
                game.conn.sendMouseButtonUp(MouseButtonPacket.BUTTON_RIGHT);
            }
        }

        boolean stylusEvent = isStylusMotionEvent(event, eventSource);

        // Mouse tertiary is middle click (3-button styluses route BUTTON_TERTIARY via StylusButtonMapper).
        // Release whichever side was actually pressed even if a different pointer device reports the up.
        if ((changedButtons & MotionEvent.BUTTON_TERTIARY) != 0) {
            boolean down = (buttonState & MotionEvent.BUTTON_TERTIARY) != 0;
            if (down) {
                if (!stylusEvent) {
                    mouseTertiaryHeld = true;
                    game.conn.sendMouseButtonDown(MouseButtonPacket.BUTTON_MIDDLE);
                }
            } else if (mouseTertiaryHeld) {
                mouseTertiaryHeld = false;
                game.conn.sendMouseButtonUp(MouseButtonPacket.BUTTON_MIDDLE);
            }
        }

        // Stylus barrel buttons (default: primary = right click, secondary = middle click, tertiary = X1; configurable, nightjar#283)
        handleStylusMotionButtons(changedButtons, buttonState, false, stylusEvent);

        boolean navButtonChanged = handleMouseNavButtons(
                event.getActionMasked(), event.getActionButton(), changedButtons, buttonState);

        // Automatic mouse mode returns to absolute input only once every button is up, so a camera drag never ends
        // in a jump; it hears of each change after it was sent.
        int sentButtons = MotionEvent.BUTTON_PRIMARY | MotionEvent.BUTTON_SECONDARY |
                (game.prefConfig.mouseNavButtons ? MotionEvent.BUTTON_BACK | MotionEvent.BUTTON_FORWARD : 0);
        int trackedButtons = sentButtons | MotionEvent.BUTTON_TERTIARY |
                MotionEvent.BUTTON_STYLUS_PRIMARY | MotionEvent.BUTTON_STYLUS_SECONDARY;
        if ((changedButtons & trackedButtons) != 0 || navButtonChanged) {
            noteButtonsHeld((buttonState & sentButtons) != 0 || mouseTertiaryHeld
                    || mouseBackHeld || mouseForwardHeld || game.stylusButtons.hasHeldMouseButton());
        }

        // Handle stylus presses
        if (event.getPointerCount() == 1 && event.getActionIndex() == 0) {
            if (event.getActionMasked() == MotionEvent.ACTION_DOWN) {
                if (event.getToolType(0) == MotionEvent.TOOL_TYPE_STYLUS) {
                    lastAbsTouchDownTime = event.getEventTime();
                    lastAbsTouchDownX = event.getX(0) * coordScale + (hasView ? coordOffsetX : 0f);
                    lastAbsTouchDownY = event.getY(0) * coordScale + (hasView ? coordOffsetY : 0f);

                    // Stylus is left click
                    game.conn.sendMouseButtonDown(MouseButtonPacket.BUTTON_LEFT);
                } else if (event.getToolType(0) == MotionEvent.TOOL_TYPE_ERASER) {
                    lastAbsTouchDownTime = event.getEventTime();
                    lastAbsTouchDownX = event.getX(0) * coordScale + (hasView ? coordOffsetX : 0f);
                    lastAbsTouchDownY = event.getY(0) * coordScale + (hasView ? coordOffsetY : 0f);

                    // Eraser tip routes through the configurable Tail mapping (default: right click, nightjar#283)
                    game.stylusButtons.onMotionButton(StylusButtonMapper.Button.TAIL, true,
                            game.stylusButtonMapping(StylusButtonMapper.Button.TAIL));
                    noteButtonsHeld((buttonState & sentButtons) != 0 || game.stylusButtons.hasHeldMouseButton());
                }
            }
            else if (event.getActionMasked() == MotionEvent.ACTION_UP || event.getActionMasked() == MotionEvent.ACTION_CANCEL) {
                if (event.getToolType(0) == MotionEvent.TOOL_TYPE_STYLUS) {
                    lastAbsTouchUpTime = event.getEventTime();
                    lastAbsTouchUpX = event.getX(0) * coordScale + (hasView ? coordOffsetX : 0f);
                    lastAbsTouchUpY = event.getY(0) * coordScale + (hasView ? coordOffsetY : 0f);

                    // Stylus is left click
                    game.conn.sendMouseButtonUp(MouseButtonPacket.BUTTON_LEFT);
                } else if (event.getToolType(0) == MotionEvent.TOOL_TYPE_ERASER) {
                    lastAbsTouchUpTime = event.getEventTime();
                    lastAbsTouchUpX = event.getX(0) * coordScale + (hasView ? coordOffsetX : 0f);
                    lastAbsTouchUpY = event.getY(0) * coordScale + (hasView ? coordOffsetY : 0f);

                    game.stylusButtons.onMotionButton(StylusButtonMapper.Button.TAIL, false,
                            game.stylusButtonMapping(StylusButtonMapper.Button.TAIL));
                    noteButtonsHeld((buttonState & sentButtons) != 0 || game.stylusButtons.hasHeldMouseButton());
                }
            }
        }

        lastButtonState = buttonState;
    }

    private void updateMousePosition(MotionEvent event, float coordScale, float coordOffsetX, float coordOffsetY) {
        float eventX = event.getX(0) * coordScale + coordOffsetX;
        float eventY = event.getY(0) * coordScale + coordOffsetY;

        if (event.getPointerCount() == 1 && event.getActionIndex() == 0 &&
                (event.getToolType(0) == MotionEvent.TOOL_TYPE_ERASER ||
                event.getToolType(0) == MotionEvent.TOOL_TYPE_STYLUS))
        {
            switch (event.getActionMasked()) {
                case MotionEvent.ACTION_DOWN:
                case MotionEvent.ACTION_HOVER_ENTER:
                case MotionEvent.ACTION_HOVER_EXIT:
                case MotionEvent.ACTION_HOVER_MOVE:
                    if (event.getEventTime() - lastAbsTouchUpTime <= STYLUS_UP_DEAD_ZONE_DELAY &&
                            Math.sqrt(Math.pow(eventX - lastAbsTouchUpX, 2) + Math.pow(eventY - lastAbsTouchUpY, 2)) <= STYLUS_UP_DEAD_ZONE_RADIUS) {
                        // Enforce a small deadzone between touch up and hover or touch down to allow more precise double-clicking
                        return;
                    }
                    break;

                case MotionEvent.ACTION_MOVE:
                case MotionEvent.ACTION_UP:
                    if (event.getEventTime() - lastAbsTouchDownTime <= STYLUS_DOWN_DEAD_ZONE_DELAY &&
                            Math.sqrt(Math.pow(eventX - lastAbsTouchDownX, 2) + Math.pow(eventY - lastAbsTouchDownY, 2)) <= STYLUS_DOWN_DEAD_ZONE_RADIUS) {
                        // Enforce a small deadzone between touch down and move or touch up to allow more precise double-clicking
                        return;
                    }
                    break;
            }
        }

        // We may get values slightly outside our view region on ACTION_HOVER_ENTER and ACTION_HOVER_EXIT.
        // Normalize these to the view size. We can't just drop them because we won't always get an event
        // right at the boundary of the view, so dropping them would result in our cursor never really
        // reaching the sides of the screen.
        eventX = Math.min(Math.max(eventX, 0), game.streamView.getWidth());
        eventY = Math.min(Math.max(eventY, 0), game.streamView.getHeight());

        boolean stylusTool = event.getPointerCount() > 0 &&
                (event.getToolType(0) == MotionEvent.TOOL_TYPE_STYLUS ||
                 event.getToolType(0) == MotionEvent.TOOL_TYPE_ERASER);
        if (!stylusTool && game.trackpadPointer != null && game.trackpadPointer.isMouseLocalCursor()) {
            game.trackpadPointer.moveMouseTo(eventX, eventY, game.streamView.getWidth(), game.streamView.getHeight());
        } else {
            if (game.trackpadPointer != null) {
                if (stylusTool) game.trackpadPointer.noteOtherPointer();
                game.trackpadPointer.notePointedDirectly();
            }
            game.conn.sendMousePosition((short)eventX, (short)eventY, (short)game.streamView.getWidth(), (short)game.streamView.getHeight());
        }
    }

    private void noteButtonsHeld(boolean held) {
        if (game.trackpadPointer != null) game.trackpadPointer.mouseButtonsHeld(held);
    }

    void sendCustomMouse(int button, boolean down) {
        if (game.conn != null) game.conn.sendOverlayMouseButton((byte)button, down);
    }

    static boolean isStylusMotionEvent(MotionEvent event, int eventSource) {
        if (event.getPointerCount() > 0) {
            int tool = event.getToolType(0);
            if (tool == MotionEvent.TOOL_TYPE_STYLUS || tool == MotionEvent.TOOL_TYPE_ERASER) {
                return true;
            }
            if (tool != MotionEvent.TOOL_TYPE_UNKNOWN) {
                return false;
            }
        }
        return (eventSource & InputDevice.SOURCE_STYLUS) == InputDevice.SOURCE_STYLUS ||
                (eventSource & InputDevice.SOURCE_BLUETOOTH_STYLUS) == InputDevice.SOURCE_BLUETOOTH_STYLUS;
    }

    private void handleStylusMotionButtons(int changedButtons, int buttonState, boolean nativePenPath, boolean stylusEvent) {
        if ((changedButtons & MotionEvent.BUTTON_STYLUS_PRIMARY) != 0) {
            boolean down = (buttonState & MotionEvent.BUTTON_STYLUS_PRIMARY) != 0;
            String mapping = game.stylusButtonMapping(StylusButtonMapper.Button.PRIMARY);
            if (nativePenPath && !StylusButtonMapper.isCustomized(mapping)) {
                game.stylusButtons.noteNativePenMotionButton(StylusButtonMapper.Button.PRIMARY, down);
            } else {
                game.stylusButtons.onMotionButton(StylusButtonMapper.Button.PRIMARY, down, mapping);
            }
        }
        if ((changedButtons & MotionEvent.BUTTON_STYLUS_SECONDARY) != 0) {
            boolean down = (buttonState & MotionEvent.BUTTON_STYLUS_SECONDARY) != 0;
            String mapping = game.stylusButtonMapping(StylusButtonMapper.Button.SECONDARY);
            if (nativePenPath && !StylusButtonMapper.isCustomized(mapping)) {
                game.stylusButtons.noteNativePenMotionButton(StylusButtonMapper.Button.SECONDARY, down);
            } else {
                game.stylusButtons.onMotionButton(StylusButtonMapper.Button.SECONDARY, down, mapping);
            }
        }
        if ((changedButtons & MotionEvent.BUTTON_TERTIARY) != 0) {
            boolean down = (buttonState & MotionEvent.BUTTON_TERTIARY) != 0;
            if (down && stylusEvent) {
                // Native Windows pen packets have no 3rd barrel bit, so always dispatch through StylusButtonMapper.
                stylusTertiaryHeld = true;
                String mapping = game.stylusButtonMapping(StylusButtonMapper.Button.TERTIARY);
                game.stylusButtons.onMotionButton(StylusButtonMapper.Button.TERTIARY, true, mapping);
            } else if (!down) {
                if (stylusTertiaryHeld) {
                    stylusTertiaryHeld = false;
                    String mapping = game.stylusButtonMapping(StylusButtonMapper.Button.TERTIARY);
                    game.stylusButtons.onMotionButton(StylusButtonMapper.Button.TERTIARY, false, mapping);
                }
                if (nativePenPath && mouseTertiaryHeld) {
                    mouseTertiaryHeld = false;
                    game.conn.sendMouseButtonUp(MouseButtonPacket.BUTTON_MIDDLE);
                }
            }
        }
    }

    boolean handleMouseNavButtons(int actionMasked, int actionButton, int changedButtons, int buttonState) {
        if (!game.prefConfig.mouseNavButtons) {
            return false;
        }
        boolean navButtonChanged = false;
        boolean backDown = ((changedButtons & MotionEvent.BUTTON_BACK) != 0 && (buttonState & MotionEvent.BUTTON_BACK) != 0)
                || (actionMasked == MotionEvent.ACTION_BUTTON_PRESS && actionButton == MotionEvent.BUTTON_BACK);
        boolean backUp = ((changedButtons & MotionEvent.BUTTON_BACK) != 0 && (buttonState & MotionEvent.BUTTON_BACK) == 0)
                || (actionMasked == MotionEvent.ACTION_BUTTON_RELEASE && actionButton == MotionEvent.BUTTON_BACK);
        if (backDown || backUp) {
            game.keyboardInput.noteMotionNavButtonHandled(KeyEvent.KEYCODE_BACK, backDown, SystemClock.uptimeMillis());
            navButtonChanged = setNavigationButton(KeyEvent.KEYCODE_BACK, backDown);
        }

        boolean forwardDown = ((changedButtons & MotionEvent.BUTTON_FORWARD) != 0 && (buttonState & MotionEvent.BUTTON_FORWARD) != 0)
                || (actionMasked == MotionEvent.ACTION_BUTTON_PRESS && actionButton == MotionEvent.BUTTON_FORWARD);
        boolean forwardUp = ((changedButtons & MotionEvent.BUTTON_FORWARD) != 0 && (buttonState & MotionEvent.BUTTON_FORWARD) == 0)
                || (actionMasked == MotionEvent.ACTION_BUTTON_RELEASE && actionButton == MotionEvent.BUTTON_FORWARD);
        if (forwardDown || forwardUp) {
            game.keyboardInput.noteMotionNavButtonHandled(KeyEvent.KEYCODE_FORWARD, forwardDown, SystemClock.uptimeMillis());
            navButtonChanged |= setNavigationButton(KeyEvent.KEYCODE_FORWARD, forwardDown);
        }
        return navButtonChanged;
    }

    /** Android can deliver the key before the motion button or vice versa. Send each transition once. */
    boolean setNavigationButton(int keyCode, boolean down) {
        boolean back = keyCode == KeyEvent.KEYCODE_BACK;
        if ((back ? mouseBackHeld : mouseForwardHeld) == down) return false;
        if (back) mouseBackHeld = down;
        else mouseForwardHeld = down;
        byte button = back ? MouseButtonPacket.BUTTON_X1 : MouseButtonPacket.BUTTON_X2;
        if (down) game.conn.sendMouseButtonDown(button);
        else game.conn.sendMouseButtonUp(button);
        return true;
    }

    private void updateNativePenActive(byte eventType) {
        switch (eventType) {
            case MoonBridge.LI_TOUCH_EVENT_DOWN:
            case MoonBridge.LI_TOUCH_EVENT_MOVE:
            case MoonBridge.LI_TOUCH_EVENT_HOVER:
            case MoonBridge.LI_TOUCH_EVENT_BUTTON_ONLY:
                nativePenActive = true;
                break;
            case MoonBridge.LI_TOUCH_EVENT_UP:
            case MoonBridge.LI_TOUCH_EVENT_HOVER_LEAVE:
            case MoonBridge.LI_TOUCH_EVENT_CANCEL:
            case MoonBridge.LI_TOUCH_EVENT_CANCEL_ALL:
                nativePenActive = false;
                break;
            default:
                break;
        }
    }

    /** Cancels any active native pen contact or hover state on focus loss, ungrab, or menu open. */
    void cancelNativePen() {
        if (!nativePenActive) {
            return;
        }
        nativePenActive = false;
        if (game.conn != null) {
            game.conn.sendPenEvent(MoonBridge.LI_TOUCH_EVENT_CANCEL_ALL, MoonBridge.LI_TOOL_TYPE_UNKNOWN, (byte) 0,
                    0, 0, 0, 0, 0,
                    MoonBridge.LI_ROT_UNKNOWN, MoonBridge.LI_TILT_UNKNOWN);
        }
    }

    void releaseMouseButtons() {
        cancelNativePen();
        game.stylusButtons.releaseAll();
        mouseTertiaryHeld = false;
        stylusTertiaryHeld = false;
        mouseBackHeld = false;
        mouseForwardHeld = false;
        if (game.connected) {
            // Stylus and synthetic Back clicks do not share the MotionEvent button mask.
            byte[] buttons = {MouseButtonPacket.BUTTON_LEFT, MouseButtonPacket.BUTTON_RIGHT, MouseButtonPacket.BUTTON_MIDDLE,
                    MouseButtonPacket.BUTTON_X1, MouseButtonPacket.BUTTON_X2};
            for (byte button : buttons) {
                game.conn.sendMouseButtonUp(button);
            }
        }
        lastButtonState = 0;
        noteButtonsHeld(false);
    }
}

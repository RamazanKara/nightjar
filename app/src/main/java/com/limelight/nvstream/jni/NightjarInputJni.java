package com.limelight.nvstream.jni;

/**
 * Pure-JDK JNI declarations for {@code nightjar_policy::controller}
 * ({@code client/protocol/android/src/policy_input/}). Loads {@code nightjar_core} via
 * {@link NightjarJni#ensureLibraryLoaded()}.
 */
public final class NightjarInputJni {
    static {
        NightjarJni.ensureLibraryLoaded();
    }

    private NightjarInputJni() {
    }

    /** Two rectangles (left, top, width, height), or false to stay over the picture. */
    public static native boolean controlsBelow(int width, int height, int left, int top, int right, int bottom,
            int hingeTop, int hingeBottom, int videoWidth, int videoHeight, float perMm, float[] out);

    /** {width, height} an automatic stream starts at above the controls. {@code sideways} is 1 or 0 for the way the
     * window is about to turn, -1 when it stays; {@code pixels} is the panel's pixels per window pixel. */
    public static native boolean controlsBelowSize(int width, int height, int left, int top, int right, int bottom,
            int sideways, float perMm, float pixels, int[] out);

    /** Centres and sizes of the basic controls, in PadLayout.Control order through HOME. */
    public static native void belowButtons(float width, float height, float perMm, float[] out);

    // --- 1. Deadzone & Normalization ---

    public static native void applyStickDeadzone(
            float x, float y, float deadzoneRadius, float[] out);

    public static native void applyStickDeadzoneRange(
            float x, float y, float innerRadius, float outerDeadzone, float[] out);

    public static native void normalizeUsbAxes(
            float lsX, float lsY, float rsX, float rsY, float lt, float rt,
            float leftDeadzone, float rightDeadzone, float outerDeadzone, float triggerDeadzone,
            int[] out);

    // --- 2. Remapping & Emulated Combos ---

    public static final int QUIRK_IGNORE_BACK = 1 << 0;
    public static final int QUIRK_HAS_SHARE = 1 << 1;
    public static final int QUIRK_DS4_STANDALONE_TOUCHPAD = 1 << 2;
    public static final int QUIRK_LINUX_STD_FACE = 1 << 3;
    public static final int QUIRK_NON_STD_DS4 = 1 << 4;
    public static final int QUIRK_SERVAL = 1 << 5;
    public static final int QUIRK_NON_STD_XBOX_BT = 1 << 6;
    public static final int QUIRK_NO_HAT = 1 << 7;
    public static final int QUIRK_BACK_IS_START = 1 << 8;
    public static final int QUIRK_MODE_IS_SELECT = 1 << 9;
    public static final int QUIRK_SEARCH_IS_MODE = 1 << 10;

    public static native int remapKeyEvent(
            boolean backAsGuide, int keyCode, int scanCode, int flags, boolean hasNoModifiers,
            int vendorId, int productId, int sdkInt, int quirkFlags, int[] outStateUpdate);

    public static native int flipFaceButtonKeyCode(int keyCode);

    public static native int normalizeMappedTarget(int target);

    public static native void buttonDownStep(
            int inputMap, byte leftTrigger, byte rightTrigger,
            boolean hasPaddles, boolean hatXUsed, boolean hatYUsed,
            boolean ltUsed, boolean rtUsed, int keyCode, int scanCode, int[] out);

    public static native void buttonUpStep(
            int inputMap, byte leftTrigger, byte rightTrigger,
            boolean hasPaddles, boolean hatXUsed, boolean hatYUsed,
            boolean ltUsed, boolean rtUsed, int keyCode, int scanCode, int[] out);

    public static native int heldButtons(
            int inputMap, int emulatingFlags,
            boolean hasTargetTouchpad, boolean hasSelect, boolean hasLb);

    public static native void applyEmulatedCombosOnDown(
            int inputMap, int emulatingFlags, boolean hasSelect, boolean hasMode,
            boolean needsClickpad, long eventTimeMs, long lastLbUpMs, long lastRbUpMs,
            int[] out);

    public static native void applyEmulatedCombosOnUp(
            int inputMap, int emulatingFlags,
            boolean hasTargetTouchpad, boolean hasSelect, boolean hasLb,
            int[] out);

    public static native void applyUsbClickpad(
            int buttons, int clickpadSwallowed, byte deviceType, byte connectAs,
            boolean hasDeviceMotion, boolean needsClickpad, int[] out);

    // --- 3. Arrival, Capabilities & Steam Controls ---

    public static native boolean countsAsExternalController(
            boolean external, boolean gamepad, boolean remote,
            boolean keyboard, boolean handheldControls);

    public static native boolean onscreenOwnsPlayerOne(
            boolean onscreenOwnPlayer, boolean multiController,
            boolean onscreenController, boolean onlyL3R3);

    public static native boolean looksLikeHandheldControls(
            String name, int vendorId, boolean onlyGamepad, boolean attachedUsb);

    public static native boolean isBackAsGuide(boolean backAsGuide, int keyCode, int flags);

    public static native boolean isHandheldSystemBack(
            int keyCode, int flags, int source, boolean virtualDevice, boolean external,
            boolean alphabeticKeyboard, boolean gamepad, boolean backIsSpareButton);

    public static native boolean backIsSpareButton(
            boolean internalGamepad, boolean internalSelect, boolean anyGamepad);

    public static native int isExternalOverride(String buildModel, String devName);

    public static native boolean shouldIgnoreBack(
            String devName, boolean hasJoystickAxes, boolean hasGamepadButtons,
            boolean external, boolean internalGamepad, boolean internalSelect);

    public static native byte arrivalType(
            byte detectedType, byte connectAs, int targetButtonFlags);

    public static native byte inputDeviceArrivalType(
            byte detectedType, boolean hasMotion, byte connectAs, int targetButtonFlags);

    public static native boolean dropsMotionAndTouchpad(byte connectAs);

    /**
     * Whether the link Nightjar holds to a Steam Controller (2026) owns this firmware setting, over
     * USB, the wireless puck and Bluetooth alike, so that a host's write of it is left out
     * ({@code nightjar_policy::sc26_hid::HOST_SETTINGS_RESERVED}, policy_input/sc26.rs).
     */
    public static native boolean sc26HostSettingReserved(int settingId);

    public static native short arrivalCapabilities(short capabilities, byte connectAs);

    public static native boolean takesDeviceMotion(
            boolean fallbackToDevice, short relativeSlot, short padCapabilities, byte connectAs);

    public static native boolean motionOverridesType(
            byte detectedType, boolean hasMotion, byte connectAs);

    public static native boolean needsClickpadEmulation(int targetButtonFlags);

    public static native byte onscreenPadType(boolean touchpadButton);

    public static native int onscreenPadButtons(boolean touchpadButton, boolean steamControls);

    public static native short onscreenPadCapabilities(boolean steamControls);

    public static native boolean carriesSteamControls(
            boolean steamControls, boolean onscreenOwnPlayer, short controllerNumber);

    public static native short withSteamControlsCapabilities(
            boolean steamControls, boolean onscreenOwnPlayer, short controllerNumber,
            short capabilities, byte connectAs);

    public static native int withSteamControlsButtons(
            boolean steamControls, boolean onscreenOwnPlayer, short controllerNumber, int buttons);

    public static native void classifyInputDevice(
            int vendorId, int productId, String devName, boolean isKeyboardMouseOnly,
            boolean hasLTriggerRTrigger, boolean hasBrakeGas, boolean hasBrakeThrottle,
            boolean hasGasRange, boolean hasRxRy, boolean hasZRz,
            boolean hasButtonC, boolean hasHat, boolean hasStartOrMenu,
            boolean initialHasSelect, boolean initialHasMode, boolean ignoreBack,
            float baseTriggerDeadzone, int[] outInts, float[] outTriggerDeadzone);

    public static native int computeBaseSupportedButtons(
            boolean[] hasKeys, boolean hasPaddles, boolean hasShare,
            int targetButtonFlags, boolean hasHatX, boolean hasHatY, boolean hasClickpad);

    public static native void computeInputDeviceArrival(
            byte detectedType, int baseSupportedButtons, short baseCapabilities,
            boolean hasMotion, byte connectAs, int targetButtonFlags,
            boolean carriesTouchpadButton, boolean steamControls,
            boolean onscreenOwnPlayer, short controllerNumber, int[] out);

    public static native String formatLaunchController(
            short slot, byte kind, short capabilities, int buttons);

    // --- 4. Slot Reservation & Context Fusion ---

    public static native long slotStateCreate(
            short initialControllers, boolean onscreenOwnPlayerSession,
            boolean touchpadButtonSession, boolean steamControlsSession);

    public static native void slotStateDestroy(long handle);

    /** The next pad that needs a number of its own gets this one while it is free; below 0 for none. */
    public static native void preferSlot(long handle, int slot);

    /** The pads on two numbers change places; nobody has to be on {@code b}. Returns the numbers in use then. */
    public static native short exchangeSlots(long handle, short a, short b);

    // The order of the players (nightjar-policy's player_order), the whole app's until it is closed.
    // {@code models} and {@code units} say which controllers; players count from 0.

    /** Whether the player changed the order since the app started. */
    public static native boolean playersChosen();

    public static native boolean playersAllowed(boolean sends, boolean separate, boolean joined, boolean controllersOnly);

    public static native boolean playersNeedUnplug(String appVersion);

    /** The connected controllers have these numbers now. */
    public static native void playersChoose(String[] models, String[] units, int[] numbers);

    /** The number a controller had, while none of {@code taken}'s bits has it; -1 without one. */
    public static native int playersSeat(String model, String unit, int taken);

    /** The connected controllers from Player 1 on, as places in the arrays. */
    public static native int[] playersArrange(String[] models, String[] units);

    /** The number a press on the line of {@code mine} gives it, -1 for Player 1; {@code first} is the lowest there is. */
    public static native int playersChange(int mine, int first);

    /** What a list calls a controller: "DualSense Wireless Controller" is a DualSense. */
    public static native String playersName(String name);

    /** How a controller says hello: after how long a focus in ms, how strong, and for how long in ms. */
    public static native int[] playersHello();

    /** For tests: as if the app had just started. */
    public static native void playersResetForTests();

    public static native short activeControllerMask(
            long handle, boolean sendControllers, boolean multiController,
            boolean onscreenController, boolean layoutGamepadUsed, boolean hasBuiltInPlayerOne);

    public static native int assignInputDeviceSlot(
            long handle, boolean external, boolean hasJoystickAxes,
            boolean hasGamepadButtons, boolean hasAdjacentAssociatedJoystick,
            boolean multiController, int builtInPadSlot);

    public static native int resolveAssociatedFallbackSlot(long handle);

    public static native int assignUsbDeviceSlot(long handle, boolean multiController);

    public static native int releaseReservedSlot(
            long handle, short slot, boolean wasReserved, boolean assigned,
            boolean sendControllers, boolean multiController, boolean onscreenController,
            boolean layoutGamepadUsed, boolean hasBuiltInPlayerOne, boolean pendingUsbArrival);

    public static native void markSlotHasInput(long handle, short slot);

    public static native boolean slotHasInput(long handle, short slot);

    public static native boolean announcesOnscreenPad(
            long handle, boolean sendControllers, boolean onscreenController,
            boolean layoutGamepadUsed, boolean hasSlotZeroDevice);

    public static native int launchPassForInputDevice(
            boolean external, boolean hasJoystickAxes);

    public static native void fuseControllerInputs(
            int[] packedContexts, int count, boolean steamControlsSession,
            short controllerNumber, float steamPadTouchX, boolean mouseEmulationActive,
            int[] out);

    // --- 5. State Machines (Combos, GuideHold, Mouse Mode, Steer/Capture) ---

    public static native long usbInputStateCreate();

    public static native void usbInputStateDestroy(long handle);

    public static native int usbSteerMenuStep(
            long handle, int controllerId, int buttons,
            float leftTrigger, float rightTrigger, int menuCombo, int[] outKeys);

    public static native void usbCapturePadStep(
            long handle, int controllerId, int buttons,
            float stickX, float stickY, int generation, int[] out);

    public static native int usbFilterGameButtons(long handle, int controllerId, int buttons);

    public static native void usbRemovePadCapture(long handle, int controllerId, int[] out);

    public static native int quitComboMask(String combo);

    public static native int quitButtonFlag(int keyCode);

    /** The chosen Control Center combo's button flags; 0 when Unset or the same as the quit combo. */
    public static native int menuComboMask(String menuCombo, String quitCombo);

    /**
     * One controller button in the open Control Center through the menu combo's gate, kept in {@code state}
     * (4 ints, zeroed when the menu opens): 0 the menu takes it, 1 it ignores it, 2 a combo button it held back
     * is pressed and let go now, 3 the combo is complete and the menu closes.
     */
    public static native int menuComboGateStep(int[] state, int bit, boolean down, int combo);

    /**
     * {@link #padShortcutGate}'s operations: the held buttons changed, its timer ran, the controller is not the game's,
     * something without a place in the combos was pressed.
     */
    public static final int PAD_SHORTCUT_STEP = 0, PAD_SHORTCUT_TICK = 1, PAD_SHORTCUT_OFF = 2, PAD_SHORTCUT_PASS = 3;

    /**
     * One physical controller through the gate of the combos that send a keyboard shortcut (nightjar#381), kept in
     * {@code state} (5 ints, zeroed for a new controller). {@code held} are its buttons by their place on it,
     * {@code assigned} has a bit for each combo in use. {@code out} (5 ints): the held buttons the PC may see; 1 when it
     * has to be sent other ones first, and those; the combo that fired or -1; milliseconds until the next tick or -1.
     */
    public static native void padShortcutGate(int[] state, int op, int held, int assigned, long nowMs, int[] out);

    /** Whether a trigger (0 to 255) was pulled between two reports, for a Select waiting in {@link #padShortcutGate}. */
    public static native boolean padShortcutTrigger(int before, int now);

    /**
     * One physical controller through the user-defined button-combination gate (nightjar#471), kept in
     * {@code state} (15 ints, zeroed for a new controller). {@code rules} is a flat {@code [buttons, target, ...]}
     * array from {@link #padComboRules}. {@code out} (6 ints): visible physical buttons, injected target wire flag,
     * 1 when a leading report must be sent first, leading physical buttons, leading injected target, and ms until
     * the next tick or -1.
     */
    public static native void padComboGate(int[] state, int op, int held, int[] rules, long nowMs, int[] out);

    /** Parses saved button combinations into flat {@code [buttons, target, ...]} pairs for {@link #padComboGate}. */
    public static native int[] padComboRules(String text);

    /** Lists, validates, adds or removes user-defined button combinations, returning JSON. */
    public static native String padComboEdit(String text, String op, int buttons, int targetIdx, int removeIdx,
                                             int menuMask, int menuAlsoMask, int quitMask, int shortcutMask,
                                             int vendor, int paddleStyle);

    /** Formats a physical Moonlight button mask in the controller's own button names. */
    public static native String padComboFormat(int mask, int vendor, int paddleStyle);

    /** Detects back-paddle naming style (0 = neutral, 1 = Steam L4/R4/L5/R5, 2 = Xbox Elite P1-P4). */
    public static native int padComboPaddleStyle(int vendor, int product, String name);

    /** Maps an Android keyCode + scanCode (including back paddles) to a Moonlight button flag. */
    public static native int padComboButtonFlag(int keyCode, int scanCode, boolean hasPaddles);

    /**
     * The combos saved in {@code text} that still fit the {@code saved} shortcuts ({@code [{"id","keys"}]}), after giving
     * the shortcut {@code id} (null: no change) the combo {@code combo} (-1: none). JSON: {@code text} to save (null when
     * none is left), {@code owners} (each combo's shortcut ID or null), and {@code ok}, false when the combo is taken.
     */
    public static native String padShortcutAssignments(String text, String saved, String id, int combo);
    public static native String macroSchedule(String steps);

    /** A combo's name on a controller of this USB vendor: {@code Select+X}. {@code direction} names its D-pad direction. */
    public static native String padShortcutLabel(int combo, int vendor, String direction);

    /**
     * One JSON request about what sits in the Hold Start wheel's places (nightjar-policy's {@code wheel_slots::json}),
     * answered with {@code {"ok": …}} or {@code {"error": code}}; {@link com.limelight.binding.input.WheelSlots} asks.
     */
    public static native String wheelCall(String request);

    /**
     * One JSON request about the USB devices plugged in here (nightjar-policy's {@code usb_devices::json}), answered with
     * one entry for each; {@link com.limelight.binding.usb.UsbTable} asks.
     */
    public static native String usbDevicesCall(String request);

    public static native int guideHoldStep(int stateBits, int op, long holdMs, boolean repeat);

    public static native void usbGuideHoldStep(
            boolean guideDown, int guideHoldBits, boolean guideTapping,
            int buttonFlags, long holdMs, boolean canHold, int[] out);

    public static native int fixedStepNext(int step);

    public static native int fixedStepDelta(double component, int step);

    public static native int pickMenuMouseTarget(
            boolean[] eligible, short[] numbers, boolean[] active, int count);

    public static native void mousePacketStep(
            int inputMap, int lastInputMap, boolean fixedStepEnabled,
            int currentStep, int[] out);

    /**
     * Computes 100 Hz mouse movement and scroll deltas for one tick.
     *
     * @param lines the picture's shorter side, which the speed follows; 0 (a game holds the PC's cursor) is the
     *              speed at 1080 lines.
     * @param out 6-float buffer filled with {@code [move1X, move1Y, move2X, move2Y, scrollV, scrollH]}.
     * @return bitmask {@code (hasMove1 ? 1 : 0) | (hasMove2 ? 2 : 0) | (hasScroll ? 4 : 0)}.
     */
    public static native int mouseTickStepFloat(
            short lx, short ly, short rx, short ry,
            int scrollStickMode, int fixedStep, int sensitivityPercent, int lines, float[] out);

    // --- 6. Rumble, Sensors, Gyro & Battery ---

    public static native long rumbleStateCreate(
            boolean allowed, int feelOrdinal, short deviceFallbackSlot);

    public static native void rumbleStateDestroy(long handle);

    public static native int rumbleRecordMotor(
            long handle, short slot, short low, short high, boolean stopped);

    public static native int rumbleRecordTriggers(
            long handle, short slot, short lt, short rt, boolean stopped);

    public static native int rumbleSetPaused(
            long handle, boolean paused, boolean stopped, int[] out);

    public static native boolean rumblePlanDual(
            short low, short high, int feelOrdinal, int[] out);

    public static native boolean rumblePlanQuad(
            short low, short high, short lt, short rt, int feelOrdinal, int[] out);

    public static native int rumblePlanSingle(
            short low, short high, int feelOrdinal, int strengthPercent, long[] out);

    public static native int rumbleDeviceVibratorRoute(
            long handle, short slot, short low, short high,
            boolean foundMatching, boolean vibrated, boolean osc, boolean onlyL3R3,
            boolean vibrateOsc, boolean fallbackToDevice, int fallbackStrength, long[] out);

    public static native int rumbleReleaseSlot(
            long handle, short slot, boolean assigned,
            boolean slotStillAssigned, boolean devVibForP1);

    public static native boolean gyroLivenessStep(
            long zeroNanos, float x, float y, float z, long timestampNanos, long[] state);

    public static native boolean checksGyroLiveness(
            short slot, short deviceFallbackSlot, boolean usingDeviceSensors,
            boolean fallbackToDevice, boolean hasDeviceGyro);

    public static native int clampMotionRateHz(int rateHz);

    public static native int motionSamplingPeriodUs(int rateHz);

    public static native int usbMotionRateHz(
            int reportRateHz, boolean gamepadMotionSensors,
            boolean dropsMotionAndTouchpad, boolean usesDeviceSensors);

    public static native boolean isValidGyroSensitivity(float value);

    public static native int validateGyroMapping(
            int xAxis, int yAxis, int zAxis,
            int xSign, int ySign, int zSign, float hSens, float vSens);

    public static native long motionFilterCreate(
            byte motionType, boolean needsDeviceOrientation, boolean checkLiveness,
            boolean hasMapping, int xAxis, int yAxis, int zAxis,
            int xSign, int ySign, int zSign, float hSens, float vSens);

    public static native void motionFilterDestroy(long handle);

    public static native int motionSampleStep(
            long handle, float x, float y, float z,
            long timestampNanos, int displayRotation, boolean flydigiForced, float[] out);

    public static native int sceBatteryReading(
            int percentage, int connectionType, int chargingState, float[] out);

    public static native boolean evaluateBatteryUpdate(
            boolean sendControllers, int status, float capacity,
            int lastStatus, float lastCapacity, int[] out);

    /**
     * Decodes a raw Steam Controller haptic report ({@code 0x80}/{@code 0x81}/{@code 0x82}) into
     * controller-motor and Android phone LRA parameters.
     *
     * @param out 7-int output filled with
     *            {@code [kind, sides, low, high, motorHoldMs, deviceAmplitude, deviceDurationMs]}:
     *            {@code kind} is 0 (ignore), 1 (stop), 2 (tick), 3 (click), 4 (pulse), or 5 (continuous).
     * @return {@code kind} (0 if the report is null, short, or unrenderable).
     */
    public static native int decodeSteamHaptic(byte[] report, int[] out);

    // --- 6b. Steam Controller (2026) link (policy_input/sc26.rs, nightjar_policy::sc26_hid) ---

    /**
     * Counts how long a linked Steam Controller (2026) has sent no state report. Its firmware
     * sends them all the time, so one that stops for three seconds is gone.
     *
     * @param silentMs what the last call returned, 0 after a state report.
     * @param waitedMs how long the read that brought no state report took. One read counts as
     *                 half of the three seconds at most, so that a late reader releases nothing.
     * @return the new count, or -1 when the controller is to be released as if unplugged.
     */
    public static native int sc26StateSilenceStep(int silentMs, int waitedMs);

    // --- 7. Automatic mouse mode (policy_input/cursor_mode.rs, nightjar_policy::cursor_mode) ---
    // Positions are normalized like 0x5542 (0..65535 across the stream); points come back packed as
    // (x << 16 | y), or -1 for none. Decisions are packed ints: mode = d & 3 (0 fallback, 1 absolute,
    // 2 relative), source = (d >> 2) & 3 (0 fallback, 1 automatic, 2 locked), bit 4 draws the local
    // cursor, bit 5 the sprite. Every nowMs is SystemClock.uptimeMillis().

    public static native long cursorModeCreate(int streamWidth, int streamHeight);

    public static native void cursorModeDestroy(long handle);

    public static native void cursorModeSetPicture(long handle, int width, int height);

    public static native int cursorModeUnavailable(long handle, long nowMs);

    public static native long cursorModeState(long handle, long nowMs, int flags, int x, int y,
            int clipLeft, int clipTop, int clipRight, int clipBottom, int localX, int localY, long tolerance);

    public static native boolean cursorModeLocalMotion(long handle, long nowMs);

    public static native void cursorModeNoteSent(long handle, int x, int y);

    public static native int cursorModeButtonsHeld(long handle, long nowMs, boolean held);

    public static native boolean cursorModeFlipAndLock(long handle, long nowMs);

    public static native boolean cursorModeToggleLock(long handle, long nowMs);

    public static native int cursorModeLocked(long handle);

    public static native void cursorModeRestoreLock(long handle, int locked);

    public static native int cursorModeUpdate(long handle, long nowMs);

    public static native int cursorModeDecision(long handle);

    public static native void cursorModeStickMoved(long handle, long nowMs, int dx, int dy);

    public static native boolean cursorModeStickMovesDesktop(long handle, long nowMs);

    public static native long cursorModeNextUpdate(long handle);

    public static native long cursorModeWarpTarget(long handle);

    public static native boolean cursorModeConfinement(long handle, long nowMs, int[] out);

    public static native long cursorModeEchoTolerance(int width, int height, float streamPixelsPerViewPixel);

    // --- 7b. The magnifier over the stream (policy_input/magnifier.rs, nightjar_policy::magnifier) ---
    // Pixels of the stream's parent view, x right and y down. binding/input/touch/Magnifier.java has the handle.

    public static native long magnifierCreate(float spotX, float spotY, float width, float height, float zoom);

    public static native void magnifierDestroy(long handle);

    public static native void magnifierSetOpen(long handle, boolean open);

    public static native void magnifierSetView(long handle, float pictureX, float pictureY, float pictureWidth,
            float pictureHeight, float screenX, float screenY, float screenWidth, float screenHeight, float density);

    /** @param out 19 floats: lens, close button and handle (x, y, width, height each), then the draw's 7 */
    public static native boolean magnifierPlacement(long handle, float surfaceX, float surfaceY, float surfaceWidth,
            float surfaceHeight, float[] out);

    public static native boolean magnifierDown(long handle, int id, float x, float y);

    public static native boolean magnifierMoved(long handle, int id, float x, float y);

    /** 0 for a pointer that was not the lens's, 1 for one that was, 2 when lifting it closed the lens. */
    public static native int magnifierUp(long handle, int id, float x, float y);

    public static native void magnifierCancel(long handle);

    public static native boolean magnifierHoldsPointers(long handle);

    public static native boolean magnifierWheel(long handle, float x, float y, float steps);

    /** @param out 5 floats, as magnifierCreate takes them */
    public static native void magnifierSaved(long handle, float[] out);

    // --- 8. Client-side audio-to-haptics DSP & lock-free PCM tap (audio_haptics.rs) ---

    public static native void audioHapticsConfigure(
            boolean enabled, int sceneOrdinal, int targetOrdinal,
            int intensityPct, int noiseGatePct);

    public static native void audioHapticsReset();

    public static native int audioHapticsPushPcm(short[] pcm, int length, int channels, int sampleRate);

    /**
     * Drains queued tapped PCM frames through the DSP analyzer.
     *
     * @param outInts 6-int output filled with
     *                {@code [deviceAmplitude, gamepadLow, gamepadHigh, hasTransient, transientDurationMs, detectedSceneOrdinal]}.
     * @return mono sample frames processed (0 when idle or buffer empty).
     */
    public static native int audioHapticsStep(int[] outInts);

    public static native long audioHapticsDroppedFrames();
}

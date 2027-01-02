package com.limelight.binding.input;

import android.annotation.SuppressLint;
import android.annotation.TargetApi;
import android.app.Activity;
import android.content.Context;
import android.hardware.SensorManager;
import android.hardware.input.InputManager;
import android.hardware.lights.LightsManager;
import android.os.Build;
import android.os.Handler;
import android.os.HandlerThread;
import android.os.Looper;
import android.os.SystemClock;
import android.os.Vibrator;
import android.os.VibratorManager;
import android.view.InputDevice;
import android.view.InputEvent;
import android.view.KeyEvent;
import android.view.MotionEvent;

import com.limelight.Game;
import com.limelight.binding.audio.AndroidAudioRenderer;
import com.limelight.binding.input.driver.AbstractController;
import com.limelight.binding.input.driver.DualSenseController;
import com.limelight.binding.input.driver.UsbDriverListener;
import com.limelight.binding.input.haptics.UsbRumbleSink;
import com.limelight.binding.input.haptics.WaveformHapticsSink;
import com.limelight.nvstream.NvConnection;
import com.limelight.nvstream.input.ControllerPacket;
import com.limelight.nvstream.jni.MoonBridge;
import com.limelight.nvstream.jni.NightjarInputJni;
import com.limelight.preferences.ControllerMapLayers;
import com.limelight.preferences.EmulatedControllerPolicy;
import com.limelight.preferences.PreferenceConfiguration;
import com.limelight.ui.GameGestures;
import com.limelight.utils.Vector2d;

import org.cgutman.shieldcontrollerextensions.SceManager;

import java.util.HashMap;
import java.util.Map;
import java.util.Set;
import java.util.concurrent.ConcurrentHashMap;
import java.util.concurrent.CopyOnWriteArrayList;
import java.util.concurrent.atomic.AtomicInteger;
import java.util.concurrent.atomic.AtomicIntegerArray;

/**
 * Coordinates physical Android gamepads, USB-driver controllers, on-screen gamepad fusion,
 * rumble/haptics, motion sensors, and launch controller preparation during a stream.
 */
public class ControllerHandler implements InputManager.InputDeviceListener, UsbDriverListener {

    public static final int MINIMUM_BUTTON_DOWN_TIME_MS = 25;
    static final int EMULATING_SPECIAL = 0x1;
    static final int EMULATING_SELECT = 0x2;
    static final int EMULATING_TOUCHPAD = 0x4;
    static final short MAX_GAMEPADS = 16; // Limited by bits in activeGamepadMask
    static final int BATTERY_RECHECK_INTERVAL_MS = 120 * 1000;
    static final double MIN_STICK_DEADZONE = 0.01;
    static final float QUIRK_TRIGGER_DEADZONE = 0.30f;

    /** The buttons the on-screen controller has, for its arrival. */
    static final int ONSCREEN_PAD_BUTTONS = ControllerPacket.A_FLAG | ControllerPacket.B_FLAG |
            ControllerPacket.X_FLAG | ControllerPacket.Y_FLAG | ControllerPacket.UP_FLAG |
            ControllerPacket.DOWN_FLAG | ControllerPacket.LEFT_FLAG | ControllerPacket.RIGHT_FLAG |
            ControllerPacket.LB_FLAG | ControllerPacket.RB_FLAG | ControllerPacket.LS_CLK_FLAG |
            ControllerPacket.RS_CLK_FLAG | ControllerPacket.BACK_FLAG | ControllerPacket.PLAY_FLAG |
            ControllerPacket.SPECIAL_BUTTON_FLAG | ControllerPacket.TOUCHPAD_FLAG;

    private static final int[] ANDROID_BUTTON_KEYCODES = {
            KeyEvent.KEYCODE_BUTTON_A,
            KeyEvent.KEYCODE_BUTTON_B,
            KeyEvent.KEYCODE_BUTTON_X,
            KeyEvent.KEYCODE_BUTTON_Y,
            KeyEvent.KEYCODE_DPAD_UP,
            KeyEvent.KEYCODE_DPAD_DOWN,
            KeyEvent.KEYCODE_DPAD_LEFT,
            KeyEvent.KEYCODE_DPAD_RIGHT,
            KeyEvent.KEYCODE_DPAD_UP_LEFT,
            KeyEvent.KEYCODE_DPAD_UP_RIGHT,
            KeyEvent.KEYCODE_DPAD_DOWN_LEFT,
            KeyEvent.KEYCODE_DPAD_DOWN_RIGHT,
            KeyEvent.KEYCODE_BUTTON_L1,
            KeyEvent.KEYCODE_BUTTON_R1,
            KeyEvent.KEYCODE_BUTTON_THUMBL,
            KeyEvent.KEYCODE_BUTTON_THUMBR,
            KeyEvent.KEYCODE_BUTTON_START,
            KeyEvent.KEYCODE_MENU,
            KeyEvent.KEYCODE_BUTTON_SELECT,
            KeyEvent.KEYCODE_BACK,
            KeyEvent.KEYCODE_BUTTON_MODE,
            KeyEvent.KEYCODE_MEDIA_RECORD,
            KeyEvent.KEYCODE_BUTTON_1,
    };

    private static final int[] CAPTURED_BUTTON_FLAGS = {
            ControllerPacket.UP_FLAG,
            ControllerPacket.DOWN_FLAG,
            ControllerPacket.LEFT_FLAG,
            ControllerPacket.RIGHT_FLAG,
            ControllerPacket.A_FLAG,
            ControllerPacket.B_FLAG,
            ControllerPacket.X_FLAG,
            ControllerPacket.Y_FLAG,
            ControllerPacket.LB_FLAG,
            ControllerPacket.RB_FLAG,
            ControllerPacket.PLAY_FLAG,
    };

    static int[] androidButtonKeycodes() {
        return ANDROID_BUTTON_KEYCODES;
    }

    static int[] capturedButtonFlags() {
        return CAPTURED_BUTTON_FLAGS;
    }

    final Object fuseLock = new Object();
    long slotStateHandle, usbInputStateHandle, rumbleStateHandle;

    final ControllerSnapshotMaps.IntMap<InputDeviceContext> inputDeviceContexts =
            new ControllerSnapshotMaps.IntMap<>(InputDeviceContext[]::new);
    final android.util.SparseArray<android.util.SparseBooleanArray> heldRemoteKeys = new android.util.SparseArray<>();
    /** Whether {@link #heldRemoteKeys} has any, readable without the lock. */
    private volatile boolean remoteKeyHeld;
    final ControllerSnapshotMaps.IntMap<UsbDeviceContext> usbDeviceContexts =
            new ControllerSnapshotMaps.IntMap<>(UsbDeviceContext[]::new);
    final ControllerSnapshotMaps.SlotMap<AbstractController> waveformControllers =
            new ControllerSnapshotMaps.SlotMap<>(AbstractController[]::new);
    volatile AbstractController[] waveformControllerSnapshot = new AbstractController[0];

    void refreshWaveformControllerSnapshot() {
        waveformControllerSnapshot = waveformControllers.valuesSnapshot();
    }
    final ConcurrentHashMap<Short, WaveformHapticsSink> companionWaveformSinks = new ConcurrentHashMap<>();
    final ConcurrentHashMap<Short, UsbRumbleSink> companionRumbleSinks = new ConcurrentHashMap<>();
    final Set<Integer> failedUsbDevices = ConcurrentHashMap.newKeySet();
    /** Whether this stream has the USB driver: a second screen and a split screen side don't. */
    public volatile boolean usbDriverBound;
    final AtomicIntegerArray controllerSlotsWithInput = new AtomicIntegerArray(MAX_GAMEPADS);

    final NvConnection conn;
    final Activity activityContext;
    volatile ControllerMapLayers.Scope mapScope;
    final double stickDeadzone;
    final float stickOuterDeadzone;
    final float triggerDeadzone;
    final InputDeviceContext defaultContext = new InputDeviceContext();
    volatile boolean layoutGamepadUsed;
    volatile long coverState;
    int layoutInputMap;
    short layoutLeftStickX, layoutLeftStickY, layoutRightStickX, layoutRightStickY;
    byte layoutLeftTrigger, layoutRightTrigger;
    /**
     * Whether this process's stream plays with a pad: all of them, except in split screen, where each pad
     * belongs to one side and each side's stream has a process of its own ({@link #setPadsOfThisProcess}).
     */
    static volatile java.util.function.IntPredicate padsOfThisProcess = id -> true;
    final GameGestures gestures;
    final InputManager inputManager;
    final Vibrator deviceVibrator;
    volatile boolean deviceVibratorForPlayerOne;
    final Object rumbleLock = new Object();
    final Object usbRumbleLock = new Object();
    final Map<Short, short[]> rumbleLevels = new ConcurrentHashMap<>();
    final VibratorManager deviceVibratorManager;
    final SensorManager deviceSensorManager;
    final SceManager sceManager;
    final Handler mainThreadHandler;
    private final HandlerThread backgroundHandlerThread;
    final Handler backgroundThreadHandler;
    final MotionSensorThread motionSensorThread = new MotionSensorThread();
    final ControllerHostOutputs hostOutputs = new ControllerHostOutputs(new ControllerHostOutputs.Sink() {
        @Override public void stopAllRumble() {
            rumble.clearSecondaryState();
            rumble.clearAdaptiveTriggers();
            for (short slot = 0; slot < 16; slot++) {
                handleRumble(slot, (short) 0, (short) 0);
                handleRumbleTriggers(slot, (short) 0, (short) 0);
            }
        }
        @Override public void rumble(short controllerNumber, short low, short high) { handleRumble(controllerNumber, low, high); }
        @Override public void rumbleTriggers(short controllerNumber, short left, short right) { handleRumbleTriggers(controllerNumber, left, right); }
        @Override public void adaptiveTriggers(short controllerNumber, byte eventFlags, byte typeLeft, byte typeRight, byte[] left, byte[] right) {
            handleSetAdaptiveTriggers(controllerNumber, eventFlags, typeLeft, typeRight, left, right);
        }
        @Override public void led(short controllerNumber, byte r, byte g, byte b) { handleSetControllerLED(controllerNumber, r, g, b); }
    });
    final Object motionSendLock = new Object();
    boolean hasGameController, connectionStarted;
    volatile boolean stopped = false;
    volatile boolean sensorsEnabled = true;
    volatile boolean inputEnabled = true;
    private boolean sensorsOffForFocus;

    final PreferenceConfiguration prefConfig;
    /** Session-wide LI_CTYPE_* override from {@code list_emulated_controller}; 0 keeps per-controller connectAs. */
    final byte forcedControllerType;
    private volatile String cachedMenuCombo;
    private volatile String cachedMenuQuitCombo;
    private volatile int cachedMenuComboMask;
    private volatile boolean cachedMenuComboValid;
    private volatile String cachedQuitCombo;
    private volatile int cachedQuitComboMask;
    private volatile boolean cachedQuitComboValid;
    final boolean touchpadButtonSession, onscreenOwnPlayerSession, steamControlsSession;
    volatile float steamPadTouchX = Float.NaN;
    final short deviceFallbackSlot;
    final InputDeviceContext handheldContext;
    final boolean rumbleAllowed;
    final RumblePolicy.Feel rumbleFeel;
    /** TCL's Android 14 firmware aborts in InputReader when InputDevice vibration comes too often. */
    final boolean throttleInputRumble;
    short currentControllers, initialControllers;

    PresenceListener presenceListener;
    boolean externalPresent;
    ModelListener modelListener;
    java.util.List<String[]> controllerModels = java.util.Collections.emptyList();
    Runnable controllerAddedListener;
    private final CopyOnWriteArrayList<Runnable> slotTopologyListeners = new CopyOnWriteArrayList<>();
    volatile PadCapture padCapture;
    volatile RadialWheelHost radialWheelHost;
    final AtomicInteger captureGeneration = new AtomicInteger();

    final ControllerDeviceClassifier classifier = new ControllerDeviceClassifier(this);
    final ControllerMotionBridge motion = new ControllerMotionBridge(this);
    final ControllerRumbleRouter rumble = new ControllerRumbleRouter(this);
    final ControllerSlotRouter slots = new ControllerSlotRouter(this);
    final ControllerContextLifecycle lifecycle = new ControllerContextLifecycle(this);
    final ControllerGamepadRouter gamepad = new ControllerGamepadRouter(this);
    final ControllerButtonRouter buttons = new ControllerButtonRouter(this);
    final ControllerUsbRouter usb = new ControllerUsbRouter(this);
    final ControllerPadShortcuts padShortcuts = new ControllerPadShortcuts(this);
    final ControllerPadCombos padCombos = new ControllerPadCombos(this);
    final ControllerPlayers players = new ControllerPlayers(this);
    final JoyConControllerSupport joyCon = new JoyConControllerSupport(inputDeviceContexts::getInt);

    /** With the main button mapping alone. */
    public ControllerHandler(Activity activityContext, NvConnection conn, GameGestures gestures, PreferenceConfiguration prefConfig) {
        this(activityContext, conn, gestures, prefConfig, null);
    }

    /** {@code mapScope} is the PC and game whose own remaps go over the main mapping. */
    public ControllerHandler(Activity activityContext, NvConnection conn, GameGestures gestures, PreferenceConfiguration prefConfig,
                             ControllerMapLayers.Scope mapScope) {
        this.mapScope = mapScope;
        this.activityContext = activityContext;
        this.conn = conn;
        this.gestures = gestures;
        this.prefConfig = prefConfig;
        this.forcedControllerType = EmulatedControllerPolicy.forcedControllerType(prefConfig.emulatedController);
        this.cachedMenuCombo = prefConfig.gamepadMenuCombo;
        this.cachedMenuQuitCombo = prefConfig.gamepadQuitCombo;
        this.padCombos.reload();
        this.cachedMenuComboMask = NightjarInputJni.menuComboMask(prefConfig.gamepadMenuCombo, prefConfig.gamepadQuitCombo);
        this.cachedMenuComboValid = true;
        this.cachedQuitCombo = prefConfig.gamepadQuitCombo;
        this.cachedQuitComboMask = NightjarInputJni.quitComboMask(prefConfig.gamepadQuitCombo);
        this.cachedQuitComboValid = true;
        this.touchpadButtonSession = prefConfig.showTouchpadButton && !prefConfig.onlyL3R3;
        this.onscreenOwnPlayerSession = onscreenOwnsPlayerOne(prefConfig);
        this.steamControlsSession = prefConfig.oscSteamControls;
        this.deviceFallbackSlot = (short) (onscreenOwnPlayerSession ? 1 : 0);
        this.rumbleAllowed = RumblePolicy.allows(prefConfig.disableRumble);
        this.rumbleFeel = RumblePolicy.Feel.fromKey(prefConfig.rumbleFeel);
        this.throttleInputRumble = InputRumbleThrottle.isAndroid14Tv(activityContext);

        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.S) {
            this.deviceVibratorManager = (VibratorManager) activityContext.getSystemService(Context.VIBRATOR_MANAGER_SERVICE);
            this.deviceVibrator = this.deviceVibratorManager.getDefaultVibrator();
        } else {
            this.deviceVibratorManager = null;
            this.deviceVibrator = (Vibrator) activityContext.getSystemService(Context.VIBRATOR_SERVICE);
        }

        this.deviceSensorManager = (SensorManager) activityContext.getSystemService(Context.SENSOR_SERVICE);
        this.inputManager = (InputManager) activityContext.getSystemService(Context.INPUT_SERVICE);
        this.mainThreadHandler = new Handler(Looper.getMainLooper());
        this.backgroundHandlerThread = new HandlerThread("ControllerHandler");
        this.backgroundHandlerThread.start();
        this.backgroundThreadHandler = new Handler(backgroundHandlerThread.getLooper());
        this.sceManager = new SceManager(activityContext);
        this.sceManager.setDeviceListener(lifecycle.shieldBatteryListener);
        this.sceManager.start();

        lifecycle.initAttachedGamepadFlag();

        // Negative values are an anti-deadzone, see applyStickDeadzone()
        this.stickDeadzone = (double) prefConfig.deadzonePercentage / 100.0;
        this.stickOuterDeadzone = prefConfig.stickOuterDeadzonePercentage / 100f;
        this.triggerDeadzone = prefConfig.triggerDeadzonePercentage / 100f;

        lifecycle.initNoDeviceContext(defaultContext, (short) 0);
        handheldContext = onscreenOwnPlayerSession || !prefConfig.sendControllers ? new InputDeviceContext() : defaultContext;
        if (handheldContext != defaultContext) lifecycle.initNoDeviceContext(handheldContext, deviceFallbackSlot);

        initialControllers = getAttachedControllerMask(activityContext);
        if (onscreenOwnPlayerSession) currentControllers |= 1;
        slotStateHandle = NightjarInputJni.slotStateCreate(
                initialControllers, onscreenOwnPlayerSession, touchpadButtonSession, steamControlsSession);
        usbInputStateHandle = NightjarInputJni.usbInputStateCreate();
        rumbleStateHandle = NightjarInputJni.rumbleStateCreate(
                rumbleAllowed, rumbleFeel.ordinal(), deviceFallbackSlot);

        inputManager.registerInputDeviceListener(this, null);
    }

    void quitBackgroundThread() { backgroundHandlerThread.quit(); }

    /** Tells a listener when a physical controller comes or goes, so the on-screen controls can step aside. */
    public interface PresenceListener {
        void onControllerPresenceChanged(boolean connected);
    }

    /**
     * Tells a listener which external controllers are connected, as {model, name} pairs in the order they connected,
     * whenever that changes, so the on-screen controls can switch to a layout saved for one of them.
     */
    public interface ModelListener {
        void onControllerModelsChanged(java.util.List<String[]> models);
    }

    /** Takes over the buttons and left stick of USB-driver controllers while the on-screen PC keyboard is open. */
    public interface PadCapture {
        void button(int flag, boolean down);
        void stick(int controllerId, float x, float y);
    }

    /** Host bridge for the "Hold Start" 8-sector radial quick wheel during a stream. */
    public interface RadialWheelHost {
        default boolean continuingDismissedStart(Object owner, boolean repeat) { return false; }
        StartRadialWheelState.StartDownAction onStartDown(Object owner, boolean repeat);
        boolean onChord(Object owner);
        StartRadialWheelState.StartUpAction onStartUp(Object owner);
        void onStickInput(float x, float y);
        void onHatInput(float hatX, float hatY);
        boolean onButtonWhileOverlayVisible(int keyCode, boolean down);
        boolean isOverlayVisible();
        boolean isWheelOpen();
        void dismiss(boolean keepSwallowingIfHeld);
        /** The context is destroyed: its controller left, or changed and has a new one. */
        void onOwnerGone(Object owner);
    }

    /** The stream's side of the controller combos that send a saved keyboard shortcut ({@link PadShortcuts}). */
    public interface PadShortcutHost {
        /** Whether nothing of the app's own is over the game: no curtain, on-screen keyboard or layout editor. */
        boolean takesPadShortcuts();
        /** Presses the keys on the PC. On the main thread. */
        void sendPadShortcut(int[] keys);
        default void sendPadShortcut(KeyboardShortcuts.Shortcut saved) { sendPadShortcut(saved.keys()); }
    }

    /** What a controller's battery reported, in BatteryState's terms. */
    static final class BatteryReading {
        final int status;
        final float capacity;

        BatteryReading(int status, float capacity) {
            this.status = status;
            this.capacity = capacity;
        }
    }

    /** Whether a device is a player's pad, as a stream numbers them (split screen places these on sides). */
    public static boolean isPlayerPad(android.view.InputDevice device) {
        return ControllerDeviceClassifier.isPlayerPad(device);
    }

    /**
     * In split screen: which pads this process's stream plays with, set before its controllers start (they
     * count and announce only these).
     */
    public static void setPadsOfThisProcess(java.util.function.IntPredicate owns) {
        padsOfThisProcess = owns;
    }

    /** In split screen: pads this side gained or lost arrive or leave at once. */
    public synchronized void padsMoved(int[] gained, int[] lost) {
        for (int id : lost) slots.onInputDeviceRemoved(id);
        for (int id : gained) slots.onInputDeviceAdded(id);
    }

    @Override public synchronized void onInputDeviceAdded(int deviceId) { slots.onInputDeviceAdded(deviceId); }
    // heldRemoteKeys stays: Android cancels a gone remote's held keys after this, and those releases must still
    // reach the PC. One that never comes changes no later device's keys: Android gives each a new number.
    @Override public synchronized void onInputDeviceRemoved(int deviceId) { slots.onInputDeviceRemoved(deviceId); }
    @Override public synchronized void onInputDeviceChanged(int deviceId) { slots.onInputDeviceChanged(deviceId); }

    public synchronized void setPresenceListener(PresenceListener listener) {
        presenceListener = listener;
        externalPresent = hasExternalControllers();
    }

    /**
     * Reports the connected controllers' models now and whenever they change; see {@link ModelListener}. The first
     * report runs outside this handler's lock, since the listener may build views.
     */
    public void setModelListener(ModelListener listener) {
        java.util.List<String[]> models;
        synchronized (this) {
            modelListener = listener;
            models = controllerModels = classifier.externalControllerModels();
        }
        if (listener != null) listener.onControllerModelsChanged(models);
    }

    public synchronized boolean hasExternalControllers() { return classifier.hasExternalControllers(); }
    public synchronized void stop() { lifecycle.stopHandler(); }
    public void destroy() { lifecycle.destroyHandler(); }
    public boolean hasUsbControllers() { return !usbDeviceContexts.isEmpty(); }

    /** Whether a button, stick or trigger is held as it is, which sends nothing new. The drift of a stick at rest is not. */
    public boolean holdsInput() {
        for (InputDeviceContext context : inputDeviceContexts.values()) if (holdsInput(context)) return true;
        for (UsbDeviceContext context : usbDeviceContexts.values()) if (holdsInput(context)) return true;
        return holdsInput(defaultContext) || holdsInput(handheldContext);
    }

    // The values as the PC gets them: a trigger that rests at -1 is 0 here.
    private static boolean holdsInput(GenericControllerContext context) {
        return ControllerActivity.played(context.inputMap, context.leftStickX / 32767f, context.leftStickY / 32767f,
                context.rightStickX / 32767f, context.rightStickY / 32767f,
                (context.leftTrigger & 0xFF) / 255f, (context.rightTrigger & 0xFF) / 255f);
    }

    public void resyncPadCapture() { captureGeneration.incrementAndGet(); }

    public void setPadCapture(PadCapture capture) {
        padCapture = capture;
        if (capture != null) {
            gamepad.releaseInput(false);
            gamepad.releaseUsbTriggers();
        }
    }

    public void setRadialWheelHost(RadialWheelHost host) {
        radialWheelHost = host;
    }

    public void setPadShortcutHost(PadShortcutHost host) {
        padShortcuts.setHost(host);
    }

    public void setInputEnabled(boolean enabled) {
        if (enabled) {
            padShortcuts.reload();
            padCombos.reload();
        }
        inputEnabled = enabled;
        if (!enabled) {
            RadialWheelHost wheel = radialWheelHost;
            if (wheel != null) wheel.dismiss(true);
            releaseInput();
            if (sensorsEnabled && !stopped) {
                motion.stopSensors(false);
                sensorsOffForFocus = true;
            }
        } else if (sensorsOffForFocus) {
            sensorsOffForFocus = false;
            enableSensors();
        }
        backgroundThreadHandler.post(() -> pauseRumble(!enabled));
    }

    @SuppressWarnings("unused") // Invoked via reflection by unit tests
    private void pauseRumble(boolean paused) {
        rumble.pauseRumble(paused);
        usb.pauseRumble(paused);
    }

    public void releaseInput() { gamepad.releaseInput(true); }

    /** Clears active and focus-cached rumble across all slots (e.g. when Quick Suspend pauses the game). */
    public void stopAllRumble() { hostOutputs.stopAllRumble(); }

    /** A hidden stream keeps its pad connections and control messages but discards the game's sound and effects. */
    public void holdGameOutput(boolean held) {
        hostOutputs.hold(held);
        usb.holdGameOutput(held);
    }

    /** The PC's outputs for a controller, on the thread that receives them: {@link #hostOutputs} runs them. */
    public void hostRumble(short controllerNumber, short lowFreqMotor, short highFreqMotor) { hostOutputs.rumble(controllerNumber, lowFreqMotor, highFreqMotor); }
    public void hostRumbleTriggers(short controllerNumber, short leftTrigger, short rightTrigger) { hostOutputs.rumbleTriggers(controllerNumber, leftTrigger, rightTrigger); }
    public void hostControllerLED(short controllerNumber, byte r, byte g, byte b) { hostOutputs.led(controllerNumber, r, g, b); }
    public void hostAdaptiveTriggers(short controllerNumber, byte eventFlags, byte typeLeft, byte typeRight, byte[] left, byte[] right) {
        hostOutputs.adaptiveTriggers(controllerNumber, eventFlags, typeLeft, typeRight, left, right);
    }
    public void hostSteamHaptic(short controllerNumber, byte[] report) { hostOutputs.haptic(() -> handleSteamHaptic(controllerNumber, report)); }

    public void submitAudioHapticsRumble(short low, short high) {
        rumble.submitAudioHapticsRumble(low, high, SystemClock.uptimeMillis());
    }

    public void clearAudioHapticsRumble() {
        rumble.clearAudioHapticsRumble(SystemClock.uptimeMillis());
    }

    public boolean isDeviceHostRumbleActive() {
        return rumble.isDeviceHostRumbleActive(SystemClock.uptimeMillis());
    }

    public boolean hasRumbleCapableController() {
        return rumble.hasRumbleCapableController();
    }

    public void submitAuthoredFallbackRumble(short controllerNumber, short low, short high) {
        rumble.submitAuthoredFallbackRumble(controllerNumber, low, high, SystemClock.uptimeMillis());
    }

    public void setHardwareWaveformActive(short controllerNumber, boolean active) {
        rumble.setHardwareWaveformActive(controllerNumber, active, SystemClock.uptimeMillis());
    }

    /** The stream leads to another PC or game: its remaps apply, also to the controllers that are here already. */
    public synchronized void setMapScope(ControllerMapLayers.Scope scope) {
        if (scope == null ? mapScope == null : scope.sameAs(mapScope)) return;
        mapScope = scope;
        for (InputDeviceContext context : inputDeviceContexts.values()) classifier.loadMaps(context);
        for (UsbDeviceContext context : usbDeviceContexts.values()) classifier.loadMaps(context);
    }

    /** Who is Player 1, and the other players, for the Control Center. */
    public PlayerSource players() { return players; }

    /** Whether rumble is enabled by the session's vibration preference. */
    public boolean isRumbleAllowed() {
        return rumbleAllowed;
    }

    // A swap moves the registration immediately. The USB worker may still be closing the old binding.
    private static <S> short companionSlot(java.util.Map<Short, S> sinks, S sink) {
        for (java.util.Map.Entry<Short, S> entry : sinks.entrySet()) {
            if (entry.getValue() == sink) return entry.getKey();
        }
        return -1;
    }

    public short companionWaveformSlot(WaveformHapticsSink sink) {
        return companionSlot(companionWaveformSinks, sink);
    }

    public boolean hasRumbleCompanion(short slot, UsbRumbleSink sink) {
        return companionRumbleSinks.get(slot) == sink;
    }

    /** Registers an output-only USB rumble companion (e.g. GameSir Android mode) for a player slot. */
    public synchronized void registerCompanionRumbleSink(short controllerNumber, UsbRumbleSink sink) {
        if (controllerNumber < 0 || sink == null || stopped) {
            return;
        }
        companionRumbleSinks.put(controllerNumber, sink);
        resendControllerArrivals();
    }

    /**
     * Registers a Bluetooth HID fallback sink for a player slot without displacing an existing
     * USB/GameSir companion sink. Returns false if another non-Bluetooth companion already owns the slot.
     */
    public synchronized boolean registerBluetoothRumbleSink(short controllerNumber, UsbRumbleSink sink) {
        if (controllerNumber < 0 || sink == null || stopped) {
            return false;
        }
        UsbRumbleSink existing = companionRumbleSinks.get(controllerNumber);
        if (existing != null
                && existing != sink
                && !com.limelight.binding.input.haptics.BluetoothHidRumbleCompanion.isBluetoothHidSink(existing)) {
            return false;
        }
        if (!usb.usbPadsOf(controllerNumber).isEmpty()) {
            return false;
        }
        companionRumbleSinks.put(controllerNumber, sink);
        resendControllerArrivals();
        return true;
    }

    /** Whether a connected Bluetooth controller lacks only Android's permission for nearby devices to vibrate. */
    public boolean rumbleNeedsBluetoothPermission() {
        if (stopped) {
            return false;
        }
        for (InputDeviceContext ctx : inputDeviceContexts.valuesSnapshot()) {
            if (ctx.btNeedsPermission) {
                return true;
            }
        }
        return false;
    }

    /** Android allows nearby devices now: update waiting controllers' diagnostics and refresh the BT HID companion. */
    public void bluetoothPermissionGranted() {
        if (stopped) {
            return;
        }
        com.limelight.LimeLog.info("Controller rumble: nearby devices are allowed");
        for (InputDeviceContext ctx : inputDeviceContexts.valuesSnapshot()) {
            if (ctx.btNeedsPermission && ctx.inputDevice != null) {
                ctx.btNeedsPermission = false;
                if (PadRumbleRoute.of(activityContext, ctx.inputDevice) == PadRumbleRoute.Way.BLUETOOTH) {
                    if (ctx.vibratorManager != null || ctx.vibrator != null) {
                        // Drop Android vibrator references without calling cancel(): on Android 14
                        // cancelVibrate() enters the same InputReader queued-listener race.
                        ctx.vibratorManager = null;
                        ctx.vibrator = null;
                        ctx.quadVibrators = false;
                        ctx.vibratorThrottle.clearPending();
                    }
                    ctx.btDirectPreferred = true;
                    ctx.btDirectFailed = false;
                    ControllerDeviceClassifier.reportRumbleRoute(ctx, ctx.inputDevice, "bt-hid-waiting");
                }
            }
        }
        notifySlotTopologyChanged();
    }

    /**
     * Falls back to the paced Android vibrator path when direct Bluetooth HID rumble fails or
     * never gets going on a controller that had Android vibrators. When {@code allowTakeover} is
     * true (service unavailable / lookup exhausted), a later BT HID match may take over again.
     */
    public void fallbackToAndroidRumble(int deviceId, boolean allowTakeover) {
        if (stopped) {
            return;
        }
        InputDeviceContext ctx = inputDeviceContexts.getInt(deviceId);
        if (ctx == null || ctx.destroyed || ctx.inputDevice == null || !ctx.btDirectPreferred
                || ctx.vibratorManager != null || ctx.vibrator != null) {
            return;
        }
        String route = classifier.attachAndroidVibrators(ctx, ctx.inputDevice);
        if (!"none".equals(route)) {
            if (!allowTakeover) {
                ctx.btDirectPreferred = false;
                ctx.btDirectFailed = true;
            }
            ControllerDeviceClassifier.reportRumbleRoute(
                    ctx, ctx.inputDevice, (allowTakeover ? "bt-hid-off," : "bt-hid-lost,") + route);
            resendControllerArrivals();
        }
    }

    /** Direct BT HID attached (possibly taking over after a temporary Android fallback): drop Android refs without cancel(). */
    public void directBluetoothAttached(int deviceId) {
        if (stopped) {
            return;
        }
        InputDeviceContext ctx = inputDeviceContexts.getInt(deviceId);
        if (ctx == null || ctx.destroyed) {
            return;
        }
        if (ctx.vibratorManager != null || ctx.vibrator != null) {
            ctx.vibratorManager = null;
            ctx.vibrator = null;
            ctx.quadVibrators = false;
            ctx.vibratorThrottle.clearPending();
        }
    }

    /** Updates the problem-report and log rumble route for an active controller after BT HID attaches or drops. */
    public void reportBluetoothRumbleRoute(int deviceId, String route) {
        if (stopped) {
            return;
        }
        InputDeviceContext ctx = inputDeviceContexts.getInt(deviceId);
        if (ctx != null && ctx.inputDevice != null) {
            ControllerDeviceClassifier.reportRumbleRoute(ctx, ctx.inputDevice, route);
        }
    }

    /** Records privacy-safe controller vibrator diagnostics and rumble route from outside a stream (e.g. Controller test). */
    public static void recordRumbleRoute(InputDevice device, String route) {
        ControllerDeviceClassifier.recordRumbleRoute(device, route);
    }

    /** Unregisters an output-only USB rumble companion for a player slot. */
    public synchronized void unregisterCompanionRumbleSink(short controllerNumber, UsbRumbleSink sink) {
        if (controllerNumber < 0 || sink == null) {
            return;
        }
        controllerNumber = companionSlot(companionRumbleSinks, sink);
        if (controllerNumber >= 0 && companionRumbleSinks.remove(controllerNumber, sink) && !stopped) {
            resendControllerArrivals();
        }
    }

    /** Registers an output-only USB waveform companion (e.g. Razer Kishi) for a player slot. */
    public synchronized void registerCompanionWaveformSink(short controllerNumber, WaveformHapticsSink sink) {
        if (controllerNumber < 0 || sink == null || stopped) {
            return;
        }
        companionWaveformSinks.put(controllerNumber, sink);
        resendControllerArrivals();
    }

    /** Unregisters an output-only USB waveform companion for a player slot. */
    public synchronized void unregisterCompanionWaveformSink(short controllerNumber, WaveformHapticsSink sink) {
        if (controllerNumber < 0 || sink == null) {
            return;
        }
        controllerNumber = companionWaveformSlot(sink);
        if (controllerNumber >= 0 && companionWaveformSinks.remove(controllerNumber, sink)) {
            setHardwareWaveformActive(controllerNumber, false);
            if (!stopped) {
                resendControllerArrivals();
            }
        }
    }

    /** Snapshot of an assigned external InputDevice lacking Android kernel vibrators. */
    public static final class BtHidSlotCandidate {
        public final short controllerNumber;
        public final int deviceId;
        public final int vendorId;
        public final int productId;
        public final String name;
        public final String descriptor;
        public final String deviceDetails;
        public final String bluetoothAddress;

        public BtHidSlotCandidate(short controllerNumber, int vendorId, int productId,
                           String name, String descriptor, String deviceDetails) {
            this(controllerNumber, -1, vendorId, productId, name, descriptor, deviceDetails, null);
        }

        public BtHidSlotCandidate(short controllerNumber, int deviceId, int vendorId, int productId,
                           String name, String descriptor, String deviceDetails, String bluetoothAddress) {
            this.controllerNumber = controllerNumber;
            this.deviceId = deviceId;
            this.vendorId = vendorId;
            this.productId = productId;
            this.name = name;
            this.descriptor = descriptor;
            this.deviceDetails = deviceDetails;
            this.bluetoothAddress = bluetoothAddress;
        }
    }

    /** Collects assigned external non-USB InputDevices with zero Android vibrators for Bluetooth HID rumble fallback. */
    public synchronized void collectVibrationlessBtHidSlots(java.util.List<BtHidSlotCandidate> out) {
        if (out == null || stopped) {
            return;
        }
        for (InputDeviceContext ctx : inputDeviceContexts.values()) {
            if (!ctx.assignedControllerNumber || ctx.inputDevice == null) {
                continue;
            }
            if (ctx.btDirectFailed
                    || sceManager.isRecognizedDevice(ctx.inputDevice)
                    || (!ctx.btDirectPreferred
                        && (ctx.vibratorManager != null || ctx.vibrator != null
                            || PadRumbleRoute.androidVibrates(ctx.inputDevice)))) {
                continue;
            }
            if (!PadRumbleRoute.isBluetoothFallbackCandidate(activityContext, ctx.inputDevice)) {
                continue;
            }
            if (!usb.usbPadsOf(ctx.controllerNumber).isEmpty()) {
                continue;
            }
            UsbRumbleSink existing = companionRumbleSinks.get(ctx.controllerNumber);
            if (existing != null
                    && !com.limelight.binding.input.haptics.BluetoothHidRumbleCompanion.isBluetoothHidSink(existing)) {
                continue;
            }
            String details = "";
            try {
                details = ctx.inputDevice.toString();
            } catch (RuntimeException ignored) {
            }
            out.add(new BtHidSlotCandidate(
                    ctx.controllerNumber,
                    ctx.inputDevice.getId(),
                    ctx.vendorId,
                    ctx.productId,
                    ctx.inputDevice.getName(),
                    ctx.inputDevice.getDescriptor(),
                    details,
                    com.limelight.binding.input.haptics.BluetoothHidMethodLookup.getBluetoothAddress(ctx.inputDevice)));
        }
    }

    /**
     * Finds the unique assigned Android InputDevice slot matching a USB vendor/product ID.
     * Returns -1 if zero or multiple distinct slots match, preventing mis-association.
     */
    public synchronized short findUniqueInputSlotForUsb(int vendorId, int productId) {
        short matchedSlot = -1;
        for (InputDeviceContext ctx : inputDeviceContexts.values()) {
            if (ctx.assignedControllerNumber && ctx.vendorId == vendorId && ctx.productId == productId) {
                if (matchedSlot == -1) {
                    matchedSlot = ctx.controllerNumber;
                } else if (matchedSlot != ctx.controllerNumber) {
                    return -1;
                }
            }
        }
        return matchedSlot;
    }

    /** Populates active USB DualSense controllers keyed by USB device name along with their slots. */
    public synchronized void collectActiveDualSenses(
            Map<String, DualSenseController> outControllers,
            Map<String, Short> outSlots) {
        for (UsbDeviceContext ctx : usbDeviceContexts.values()) {
            if (ctx.device instanceof DualSenseController) {
                DualSenseController ds = (DualSenseController) ctx.device;
                String name = ds.getUsbDeviceName();
                if (name != null) {
                    outControllers.put(name, ds);
                    outSlots.put(name, ctx.assignedControllerNumber ? ctx.controllerNumber : (short) -1);
                }
            }
        }
    }

    /** Finds an active USB DualSense controller by its USB device name, or null. */
    public synchronized DualSenseController findDualSenseByUsbName(String deviceKey) {
        if (deviceKey == null) {
            return null;
        }
        for (UsbDeviceContext ctx : usbDeviceContexts.values()) {
            if (ctx.device instanceof DualSenseController) {
                DualSenseController ds = (DualSenseController) ctx.device;
                if (deviceKey.equals(ds.getUsbDeviceName())) {
                    return ds;
                }
            }
        }
        return null;
    }

    /** Clears authored waveform-to-rumble fallback state (e.g. when toggled off live). */
    public void resetWaveformFallback() {
        usb.resetWaveformFallback();
    }

    /** Registers a listener notified asynchronously when controller slot assignments change. */
    public void addSlotTopologyListener(Runnable listener) {
        if (listener != null) {
            slotTopologyListeners.addIfAbsent(listener);
        }
    }

    /** Unregisters a previously added slot topology listener. */
    public void removeSlotTopologyListener(Runnable listener) {
        if (listener != null) {
            slotTopologyListeners.remove(listener);
        }
    }

    void notifySlotTopologyChanged() {
        for (Runnable listener : slotTopologyListeners) {
            listener.run();
        }
    }

    public void disableSensors() {
        sensorsOffForFocus = false;
        motion.stopSensors(true);
    }

    public void enableSensors() { motion.enableSensors(); }
    public synchronized void setControllerAddedListener(Runnable listener) { controllerAddedListener = listener; }
    protected boolean[] findInternalGamepadAndSelect() { return classifier.findInternalGamepadAndSelect(); }
    public boolean isHandheldSystemBack(KeyEvent event) { return buttons.isHandheldSystemBack(event); }
    public boolean handleHandheldBackAsGuide(KeyEvent event) { return buttons.handleHandheldBackAsGuide(event); }
    InputDeviceContext createInputDeviceContextForDevice(InputDevice dev) { return classifier.createInputDeviceContextForDevice(dev); }
    InputDeviceContext getContextForEvent(InputEvent event) { return gamepad.getContextForEvent(event); }
    void assignControllerNumberIfNeeded(GenericControllerContext context) { slots.assignControllerNumberIfNeeded(context); }
    short getActiveControllerMask() { return slots.getActiveControllerMask(); }
    @SuppressLint("InlinedApi")
    void sendControllerBatteryPacket(InputDeviceContext context, BatteryReading battery) { lifecycle.sendControllerBatteryPacket(context, battery); }
    void sendControllerInputPacket(GenericControllerContext originalContext) { gamepad.sendControllerInputPacket(originalContext); }

    public synchronized int userMappedKey(KeyEvent event) {
        InputDeviceContext context = inputDeviceContexts.getInt(event.getDeviceId());
        return context == null ? ControllerButtonMap.UNMAPPED :
                context.buttonMap.mapEvent(event.getKeyCode(), event.getScanCode());
    }

    public boolean tryHandleTouchpadEvent(MotionEvent event) { return gamepad.tryHandleTouchpadEvent(event); }
    public boolean handleMotionEvent(MotionEvent event) { return gamepad.handleMotionEvent(event); }
    public void handleRumble(short controllerNumber, short lowFreqMotor, short highFreqMotor) { rumble.handleRumble(controllerNumber, lowFreqMotor, highFreqMotor); }
    public void handleRumbleTriggers(short controllerNumber, short leftTrigger, short rightTrigger) { rumble.handleRumbleTriggers(controllerNumber, leftTrigger, rightTrigger); }
    public String prepareControllersForLaunch() { return slots.prepareControllersForLaunch(); }
    public synchronized void resendControllerArrivals() { slots.resendControllerArrivals(); }
    public void handleControllerAudio(int kind, byte[] payload) { usb.handleControllerAudio(kind, payload); }
    public AndroidAudioRenderer.HeadphoneSink headphoneAudioSink() { return usb.headphoneAudioSink(); }
    public boolean routeHeadphoneAudio(short[] samples, int length, float volume) { return usb.routeHeadphoneAudio(samples, length, volume); }
    public void handleControllerHaptics(short controllerNumber, int sequence, byte[] pcm) { usb.handleControllerHaptics(controllerNumber, sequence, pcm); }

    public synchronized void handleSetAdaptiveTriggers(short controllerNumber, byte eventFlags, byte typeLeft,
                                                       byte typeRight, byte[] left, byte[] right) {
        usb.handleSetAdaptiveTriggers(controllerNumber, eventFlags, typeLeft, typeRight, left, right);
        rumble.handleAdaptiveTriggers(controllerNumber, eventFlags, typeLeft, typeRight, left, right);
    }

    public void handleSteamHaptic(short controllerNumber, byte[] report) {
        usb.handleSteamHaptic(controllerNumber, report);
    }

    public void handleSteamSettings(short controllerNumber, byte command, byte[] triples) {
        usb.handleSteamSettings(controllerNumber, command, triples);
    }

    boolean checksGyroLiveness(short controllerNumber, SensorManager controllerSensors) { return motion.checksGyroLiveness(controllerNumber, controllerSensors); }
    void fallBackToDeviceSensors(InputDeviceContext context) { motion.fallBackToDeviceSensors(context); }
    public void handleSetMotionEventState(final short controllerNumber, final byte motionType, short reportRateHz) { motion.handleSetMotionEventState(controllerNumber, motionType, reportRateHz); }
    public synchronized void handleSetControllerLED(short controllerNumber, byte r, byte g, byte b) {
        usb.handleSetControllerLED(controllerNumber, r, g, b);
        UsbRumbleSink companion = companionRumbleSinks.get(controllerNumber);
        if (companion != null) {
            companion.setLed(r, g, b);
        }
    }
    public boolean handleButtonUp(KeyEvent event) { return buttons.handleButtonUp(event); }
    public boolean handleButtonDown(KeyEvent event) { return buttons.handleButtonDown(event); }

    public void reportOscState(int buttonFlags, short leftStickX, short leftStickY,
                               short rightStickX, short rightStickY, byte leftTrigger, byte rightTrigger) {
        if (stopped) return;
        defaultContext.leftStickX = leftStickX;
        defaultContext.leftStickY = leftStickY;
        defaultContext.rightStickX = rightStickX;
        defaultContext.rightStickY = rightStickY;
        defaultContext.leftTrigger = leftTrigger;
        defaultContext.rightTrigger = rightTrigger;
        defaultContext.inputMap = buttonFlags;
        sendControllerInputPacket(defaultContext);
    }

    public void reportOscTouch(byte eventType, int pointerId, float x, float y, float pressure) {
        if (stopped) return;
        conn.sendControllerTouchEvent((byte) defaultContext.controllerNumber, eventType, pointerId, x, y, pressure);
    }

    /** Publish one complete rear report to the same fusion pass as the layout and physical pad. */
    public void reportCoverState(int buttons, int lt, int rt) {
        long state = (buttons & 0xffffffffL) | ((long) lt << 32) | ((long) rt << 40);
        if (stopped || state == coverState || (!inputEnabled && state != 0)) return;
        coverState = state;
        markLayoutUsed();
        sendControllerInputPacket(defaultContext);
    }

    private void markLayoutUsed() {
        if (!layoutGamepadUsed) {
            layoutGamepadUsed = true;
            slots.invalidateActiveMask();
        }
    }

    public void reportLayoutGamepadState(int buttonFlags, short leftStickX, short leftStickY,
                                         short rightStickX, short rightStickY, byte leftTrigger, byte rightTrigger) {
        if (stopped) return;
        markLayoutUsed();
        layoutInputMap = buttonFlags;
        layoutLeftStickX = leftStickX;
        layoutLeftStickY = leftStickY;
        layoutRightStickX = rightStickX;
        layoutRightStickY = rightStickY;
        layoutLeftTrigger = leftTrigger;
        layoutRightTrigger = rightTrigger;
        sendControllerInputPacket(defaultContext);
    }

    public boolean isMouseEmulationActive() { return gamepad.isMouseEmulationActive(); }

    public boolean hasControllers() {
        return (!inputDeviceContexts.isEmpty() || !usbDeviceContexts.isEmpty())
                && (prefConfig.sendControllers || isMouseEmulationActive());
    }

    /**
     * The stream menu's controller mouse switch, as in Moonlight V+ PC: every active controller
     * mouse turns off, or the first controller's turns on. It works with the Start long press off.
     */
    public void toggleMouseEmulationFromMenu() { gamepad.toggleMouseEmulationFromMenu(); }

    @Override
    public void reportControllerState(int controllerId, int buttonFlags, float leftStickX, float leftStickY,
                                      float rightStickX, float rightStickY, float leftTrigger, float rightTrigger) {
        usb.reportControllerState(controllerId, buttonFlags, leftStickX, leftStickY, rightStickX, rightStickY, leftTrigger, rightTrigger);
    }

    @Override public void reportControllerTouch(int controllerId, byte eventType, int pointerId, float x, float y, float pressure) { usb.reportControllerTouch(controllerId, eventType, pointerId, x, y, pressure); }
    @Override public void reportControllerTouch(int controllerId, byte eventType, byte touchpad, int pointerId, float x, float y, float pressure) { usb.reportControllerTouch(controllerId, eventType, touchpad, pointerId, x, y, pressure); }
    @Override public void reportControllerMotion(int controllerId, byte motionType, float x, float y, float z) { usb.reportControllerMotion(controllerId, motionType, x, y, z); }
    @Override public void reportControllerBattery(int controllerId, byte state, byte percentage) { usb.reportControllerBattery(controllerId, state, percentage); }
    @Override public void reportSteamAttributes(int controllerId, byte[] packet) { usb.reportSteamAttributes(controllerId, packet); }
    @Override public void deviceStartFailed(int usbDeviceId) { failedUsbDevices.add(usbDeviceId); }
    @Override public synchronized void deviceRemoved(AbstractController controller) { usb.deviceRemoved(controller); }
    @Override public synchronized void deviceAdded(AbstractController controller) { usb.deviceAdded(controller); }

    static boolean countsAsExternalController(boolean external, boolean gamepad, boolean remote, boolean keyboard, boolean handheldControls) {
        return NightjarInputJni.countsAsExternalController(external, gamepad, remote, keyboard, handheldControls);
    }

    public static boolean isController(InputDevice device) { return ControllerDeviceClassifier.isController(device); }
    public static boolean isRemoteControlDevice(InputDevice device) { return ControllerDeviceClassifier.isRemoteControlDevice(device); }
    public static boolean looksLikeRemote(InputDevice device) { return ControllerDeviceClassifier.looksLikeRemote(device); }
    public static boolean isRemoteControlEvent(KeyEvent event) { return ControllerDeviceClassifier.isRemoteControlEvent(event); }
    public boolean routeAsRemoteKey(KeyEvent event) {
        if (isRemoteControlEvent(event)) return true;
        if (KeyEvent.isGamepadButton(event.getKeyCode())) return false;
        // Every key press asks. Other threads hold the lock across sensor and USB calls, so only a
        // remote's own keys may wait for it.
        if (!remoteKeyHeld && !mayBeRemoteKey(event)) return false;
        return routeRemoteKeyLocked(event);
    }
    private boolean mayBeRemoteKey(KeyEvent event) {
        return !inputDeviceContexts.containsKeyInt(event.getDeviceId())
                && classifier.awaitingGamepadButton(event.getDevice());
    }
    private synchronized boolean routeRemoteKeyLocked(KeyEvent event) {
        // A D-pad press and the gamepad button confirming this device can share a timestamp.
        // Keep each held key on its original route until its own release.
        int device = event.getDeviceId(), key = event.getKeyCode();
        android.util.SparseBooleanArray held = heldRemoteKeys.get(device);
        if (held != null && held.get(key)) {
            if (event.getAction() == KeyEvent.ACTION_UP) {
                held.delete(key);
                if (held.size() == 0) heldRemoteKeys.remove(device);
                remoteKeyHeld = heldRemoteKeys.size() != 0;
            }
            return true;
        }
        if (!mayBeRemoteKey(event)) return false;
        if (event.getAction() == KeyEvent.ACTION_DOWN && event.getRepeatCount() == 0) {
            if (held == null) {
                held = new android.util.SparseBooleanArray();
                heldRemoteKeys.put(device, held);
            }
            held.put(key, true);
            remoteKeyHeld = true;
        }
        return true;
    }
    public static boolean isGameControllerDevice(InputDevice device) { return ControllerDeviceClassifier.isGameControllerDevice(device); }
    public static short getAttachedControllerMask(Context context) { return ControllerDeviceClassifier.getAttachedControllerMask(context); }
    public static boolean hasAttachedController(Context context) { return ControllerDeviceClassifier.hasAttachedController(context); }
    public static short getAttachedPlayStationMask(Context context) { return ControllerDeviceClassifier.getAttachedPlayStationMask(context); }

    static boolean onscreenOwnsPlayerOne(PreferenceConfiguration config) {
        return NightjarInputJni.onscreenOwnsPlayerOne(config.onscreenOwnPlayer, config.multiController, config.onscreenController, config.onlyL3R3);
    }

    static boolean isBackAsGuide(boolean backAsGuide, int keyCode, int flags) { return NightjarInputJni.isBackAsGuide(backAsGuide, keyCode, flags); }

    public static boolean isHandheldSystemBack(int keyCode, int flags, int source, boolean virtualDevice,
                                               boolean external, boolean alphabeticKeyboard, boolean gamepad,
                                               boolean backIsSpareButton) {
        return NightjarInputJni.isHandheldSystemBack(keyCode, flags, source, virtualDevice, external, alphabeticKeyboard, gamepad, backIsSpareButton);
    }

    static boolean backIsSpareButton(boolean internalGamepad, boolean internalSelect, boolean anyGamepad) {
        return NightjarInputJni.backIsSpareButton(internalGamepad, internalSelect, anyGamepad);
    }

    @SuppressWarnings("unused") // Invoked via reflection by unit tests
    private static byte maxByMagnitude(byte a, byte b) { return (byte) Math.max(a & 0xFF, b & 0xFF); }

    @SuppressWarnings("unused") // Invoked via reflection by unit tests
    private static short maxByMagnitude(short a, short b) { return Math.abs((int) a) > Math.abs((int) b) ? a : b; }

    static boolean looksLikeHandheldControls(String name, int vendorId, boolean onlyGamepad, boolean attachedUsb) { return NightjarInputJni.looksLikeHandheldControls(name, vendorId, onlyGamepad, attachedUsb); }
    static int onscreenPadButtons(boolean touchpadButton, boolean steamControls) { return NightjarInputJni.onscreenPadButtons(touchpadButton, steamControls); }
    static short onscreenPadCapabilities(boolean steamControls) { return NightjarInputJni.onscreenPadCapabilities(steamControls); }
    static boolean carriesSteamControls(boolean steamControls, boolean onscreenOwnPlayer, short controllerNumber) { return NightjarInputJni.carriesSteamControls(steamControls, onscreenOwnPlayer, controllerNumber); }
    static byte arrivalType(byte type, ControllerButtonMap map) { return NightjarInputJni.arrivalType(type, map.connectAs(), map.targetButtonFlags()); }
    static byte inputDeviceArrivalType(byte detected, boolean hasMotion, ControllerButtonMap map) { return NightjarInputJni.inputDeviceArrivalType(detected, hasMotion, map.connectAs(), map.targetButtonFlags()); }
    static boolean dropsMotionAndTouchpad(ControllerButtonMap map) { return NightjarInputJni.dropsMotionAndTouchpad(map.connectAs()); }
    static short arrivalCapabilities(short capabilities, ControllerButtonMap map) { return NightjarInputJni.arrivalCapabilities(capabilities, map.connectAs()); }
    static boolean takesDeviceMotion(boolean fallbackToDevice, short controllerNumber, short padCapabilities, ControllerButtonMap map) { return NightjarInputJni.takesDeviceMotion(fallbackToDevice, controllerNumber, padCapabilities, map.connectAs()); }
    static boolean motionOverridesType(byte detected, boolean hasMotion, ControllerButtonMap map) { return NightjarInputJni.motionOverridesType(detected, hasMotion, map.connectAs()); }
    static boolean needsClickpadEmulation(ControllerButtonMap map) { return NightjarInputJni.needsClickpadEmulation(map.targetButtonFlags()); }

    /** The chosen "Buttons to show/hide the Control Center" as button flags; 0 when Unset. */
    int effectiveMenuComboMask() {
        String menu = prefConfig.gamepadMenuCombo;
        String quit = prefConfig.gamepadQuitCombo;
        if (!cachedMenuComboValid
                || !java.util.Objects.equals(menu, cachedMenuCombo)
                || !java.util.Objects.equals(quit, cachedMenuQuitCombo)) {
            cachedMenuComboMask = NightjarInputJni.menuComboMask(menu, quit);
            cachedMenuCombo = menu;
            cachedMenuQuitCombo = quit;
            cachedMenuComboValid = true;
        }
        return cachedMenuComboMask;
    }

    int effectiveQuitComboMask() {
        String quit = prefConfig.gamepadQuitCombo;
        if (!cachedQuitComboValid || !java.util.Objects.equals(quit, cachedQuitCombo)) {
            cachedQuitComboMask = NightjarInputJni.quitComboMask(quit);
            cachedQuitCombo = quit;
            cachedQuitComboValid = true;
        }
        return cachedQuitComboMask;
    }

    /** Effective connect-as type for a controller: session emulated-controller override beats per-controller connectAs. */
    byte effectiveConnectAs(ControllerButtonMap map) {
        if (forcedControllerType != MoonBridge.LI_CTYPE_UNKNOWN) {
            return forcedControllerType;
        }
        return map == null ? ControllerButtonMap.CONNECT_AS_AUTOMATIC : map.connectAs();
    }

    boolean isConnectAsForcedOrPinned(ControllerButtonMap map) {
        return effectiveConnectAs(map) != ControllerButtonMap.CONNECT_AS_AUTOMATIC;
    }

    boolean dropsMotionAndTouchpadFor(ControllerButtonMap map) {
        return effectiveConnectAs(map) == MoonBridge.LI_CTYPE_XBOX;
    }

    static boolean shouldArmMenuComboWith(int heldButtons, int menuComboMask) {
        return menuComboMask != 0 && heldButtons == menuComboMask;
    }

    static boolean shouldOpenMenuOnRelease(boolean pendingExit, int inputMap, boolean pressedEmpty) {
        return pendingExit && inputMap == 0 && pressedEmpty;
    }

    static long saturatingSub(long a, long b) {
        long res = a - b;
        if (((a ^ b) & (a ^ res)) < 0) {
            return a >= 0 ? Long.MAX_VALUE : Long.MIN_VALUE;
        }
        return res;
    }

    static long tapHoldRemainingMs(long downTimeMs, long eventTimeMs) {
        long elapsed = saturatingSub(eventTimeMs, downTimeMs);
        return saturatingSub(25L, elapsed);
    }

    static boolean startLongPressTogglesMouse(long startDownTimeMs, long eventTimeMs, boolean mouseEmulationEnabled) {
        return mouseEmulationEnabled && saturatingSub(eventTimeMs, startDownTimeMs) > 750L;
    }

    static int flipFaceButtonKeyCode(int keyCode) {
        switch (keyCode) {
            case android.view.KeyEvent.KEYCODE_BUTTON_A:
                return android.view.KeyEvent.KEYCODE_BUTTON_B;
            case android.view.KeyEvent.KEYCODE_BUTTON_B:
                return android.view.KeyEvent.KEYCODE_BUTTON_A;
            case android.view.KeyEvent.KEYCODE_BUTTON_X:
                return android.view.KeyEvent.KEYCODE_BUTTON_Y;
            case android.view.KeyEvent.KEYCODE_BUTTON_Y:
                return android.view.KeyEvent.KEYCODE_BUTTON_X;
            default:
                return keyCode;
        }
    }

    static boolean isHandledGamepadKey(int keyCode, int scanCode, boolean hasPaddles) {
        switch (keyCode) {
            case android.view.KeyEvent.KEYCODE_BUTTON_MODE:
            case android.view.KeyEvent.KEYCODE_BUTTON_START:
            case android.view.KeyEvent.KEYCODE_MENU:
            case android.view.KeyEvent.KEYCODE_BACK:
            case android.view.KeyEvent.KEYCODE_BUTTON_SELECT:
            case android.view.KeyEvent.KEYCODE_DPAD_LEFT:
            case android.view.KeyEvent.KEYCODE_DPAD_RIGHT:
            case android.view.KeyEvent.KEYCODE_DPAD_UP:
            case android.view.KeyEvent.KEYCODE_DPAD_DOWN:
            case android.view.KeyEvent.KEYCODE_DPAD_UP_LEFT:
            case android.view.KeyEvent.KEYCODE_DPAD_UP_RIGHT:
            case android.view.KeyEvent.KEYCODE_DPAD_DOWN_LEFT:
            case android.view.KeyEvent.KEYCODE_DPAD_DOWN_RIGHT:
            case android.view.KeyEvent.KEYCODE_BUTTON_B:
            case android.view.KeyEvent.KEYCODE_DPAD_CENTER:
            case android.view.KeyEvent.KEYCODE_BUTTON_A:
            case android.view.KeyEvent.KEYCODE_BUTTON_X:
            case android.view.KeyEvent.KEYCODE_BUTTON_Y:
            case android.view.KeyEvent.KEYCODE_BUTTON_L1:
            case android.view.KeyEvent.KEYCODE_BUTTON_R1:
            case android.view.KeyEvent.KEYCODE_BUTTON_THUMBL:
            case android.view.KeyEvent.KEYCODE_BUTTON_THUMBR:
            case android.view.KeyEvent.KEYCODE_MEDIA_RECORD:
            case android.view.KeyEvent.KEYCODE_BUTTON_1:
            case android.view.KeyEvent.KEYCODE_BUTTON_L2:
            case android.view.KeyEvent.KEYCODE_BUTTON_R2:
            case ControllerButtonMap.TARGET_TOUCHPAD:
            case ControllerButtonMap.TARGET_MISC:
            case ControllerButtonMap.TARGET_PADDLE1:
            case ControllerButtonMap.TARGET_PADDLE2:
            case ControllerButtonMap.TARGET_PADDLE3:
            case ControllerButtonMap.TARGET_PADDLE4:
                return true;
            case android.view.KeyEvent.KEYCODE_UNKNOWN:
                return hasPaddles && scanCode >= 0x2c4 && scanCode <= 0x2c7;
            default:
                return false;
        }
    }

    short arrivalCapabilitiesFor(short capabilities, ControllerButtonMap map) {
        return NightjarInputJni.arrivalCapabilities(capabilities, effectiveConnectAs(map));
    }

    byte inputDeviceArrivalTypeFor(byte detected, boolean hasMotion, ControllerButtonMap map) {
        return NightjarInputJni.inputDeviceArrivalType(detected, hasMotion, effectiveConnectAs(map),
                map == null ? 0 : map.targetButtonFlags());
    }

    boolean takesDeviceMotionFor(boolean fallbackToDevice, short controllerNumber, short padCapabilities, ControllerButtonMap map) {
        return NightjarInputJni.takesDeviceMotion(fallbackToDevice, controllerNumber, padCapabilities, effectiveConnectAs(map));
    }

    boolean motionOverridesTypeFor(byte detected, boolean hasMotion, ControllerButtonMap map) {
        return NightjarInputJni.motionOverridesType(detected, hasMotion, effectiveConnectAs(map));
    }

    static boolean updateMappedButton(Map<Integer, Integer> pressedButtons, int physicalKey, int target, boolean down) {
        int normalized = NightjarInputJni.normalizeMappedTarget(target);
        if (normalized == 0) return true;
        if (down) {
            boolean alreadyPressed = pressedButtons.containsValue(normalized);
            pressedButtons.put(physicalKey, normalized);
            return !alreadyPressed;
        }
        pressedButtons.remove(physicalKey);
        return !pressedButtons.containsValue(normalized);
    }

    static int heldButtons(InputDeviceContext context) {
        if ((context.emulatingButtonFlags & EMULATING_TOUCHPAD) == 0) return context.inputMap;
        return NightjarInputJni.heldButtons(
                context.inputMap, context.emulatingButtonFlags,
                context.pressedButtons.containsValue(ControllerButtonMap.TARGET_TOUCHPAD),
                context.pressedButtons.containsValue(KeyEvent.KEYCODE_BUTTON_SELECT),
                context.pressedButtons.containsValue(KeyEvent.KEYCODE_BUTTON_L1));
    }

    static float applyTriggerDeadzone(float value, float deadzone) { return value <= deadzone ? 0f : value; }

    private static final ThreadLocal<float[]> STICK_DEADZONE_OUT = ThreadLocal.withInitial(() -> new float[2]);

    // Positive radius: inputs inside it are dropped. We're not normalizing here because we let the
    // computer handle the deadzones. Normalizing can make the deadzones larger than they should
    // be after the computer also evaluates the deadzone.
    // Zero or negative radius (anti-deadzone, as in Artemis): the magnitude is remapped from
    // [0.01, 1] to [|radius|, 1], so small movements jump past a controller's or game's own deadzone.
    static void applyStickDeadzone(Vector2d stickVector, float deadzoneRadius) {
        float[] out = STICK_DEADZONE_OUT.get();
        NightjarInputJni.applyStickDeadzone(stickVector.getX(), stickVector.getY(), deadzoneRadius, out);
        stickVector.initialize(out[0], out[1]);
    }

    static void applyStickDeadzone(Vector2d stickVector, float deadzoneRadius, float outerDeadzone) {
        float[] out = STICK_DEADZONE_OUT.get();
        NightjarInputJni.applyStickDeadzoneRange(stickVector.getX(), stickVector.getY(), deadzoneRadius, outerDeadzone, out);
        stickVector.initialize(out[0], out[1]);
    }

    /**
     * The buttons of the controller quit combo chosen in Settings, or 0 when it is off (the default:
     * Start+Select+LB+RB opens the stream menu here). The choices are Moonlight V+ PC's
     * (qiin2333/moonlight-qt, gamepad.cpp), less its default, which is the menu combo on Android.
     */
    static int quitComboMask(String combo) { return NightjarInputJni.quitComboMask(combo); }
    static int quitButton(int keyCode) { return NightjarInputJni.quitButtonFlag(keyCode); }

    class GenericControllerContext {
        public int id, vendorId, productId;
        public boolean external, reservedControllerNumber;
        public float leftStickDeadzoneRadius, rightStickDeadzoneRadius, stickOuterDeadzone, triggerDeadzone;
        public volatile boolean assignedControllerNumber;
        public volatile short controllerNumber;
        long batteryOrder, batteryReadToken; // Guarded by ControllerContextLifecycle.batteryOwners
        public ControllerAxisMap axisMap = new ControllerAxisMap();
        public final ControllerAxisMap.Report mappedReport = new ControllerAxisMap.Report();
        public GamepadStickCalibration stickCalibration = GamepadStickCalibration.IDENTITY;
        public int inputMap = 0;
        public byte leftTrigger = 0x00, rightTrigger = 0x00;
        public short rightStickX = 0x0000, rightStickY = 0x0000, leftStickX = 0x0000, leftStickY = 0x0000;
        public volatile boolean mouseEmulationActive;
        volatile boolean quitComboPending;
        boolean guideTapping;
        int quitButtons;
        final GuideHold guideHold = new GuideHold();
        final Runnable guideHoldRunnable = () -> {
            if (!stopped && guideHold.expire() && activityContext instanceof Game) {
                ((Game) activityContext).showStreamMenuFromController();
            }
        };
        Runnable guideTapEnd;
        KeyEvent guideHeldDown;
        boolean startTapping;
        Runnable startTapEnd;
        KeyEvent startHeldDown;
        /** Set once a combo is assigned and this controller is used; see {@link ControllerPadShortcuts}. */
        volatile ControllerPadShortcuts.Gate shortcutGate;
        /** A Select the gate held back is running through the button handling now. */
        boolean shortcutReplaying;
        /** Set once user button combinations exist and this controller is used; see {@link ControllerPadCombos}. */
        volatile ControllerPadCombos.Gate comboGate;
        /** Wire button flags produced by {@link ControllerPadCombos} (mapped physical combo members + injected targets). */
        volatile int comboButtons;
        /** Mapped button flags temporarily withheld by {@link ControllerPadShortcuts} when running after {@link ControllerPadCombos}. */
        volatile int shortcutHidden;
        /** Raw physical key flags held on this controller (Moonlight bits, including paddles and diagonals). */
        int physicalKeys;
        /** Raw physical hat D-pad flags held on this controller (Moonlight bits). */
        int physicalHat;
        boolean usbStartDown;
        boolean usbStartTapping;
        boolean usbWheelSwallowB;
        Runnable usbStartTapEnd;
        public int mouseEmulationLastInputMap;
        public boolean mouseEmulationFixedStepHeld;
        public int mouseEmulationStep = FixedStepMouse.MIN_STEP;
        public final int mouseEmulationReportPeriod = ControllerMouseTick.REPORT_PERIOD_MS;
        final float[] mouseTickFloatOut = new float[6];
        final MouseDeltaAccumulator mouseMoveAccumX = new MouseDeltaAccumulator();
        final MouseDeltaAccumulator mouseMoveAccumY = new MouseDeltaAccumulator();
        final MouseDeltaAccumulator mouseScrollVAccum = new MouseDeltaAccumulator();
        final MouseDeltaAccumulator mouseScrollHAccum = new MouseDeltaAccumulator();
        long mouseEmulationLastTickNs;
        final int[] mousePacketOut = new int[5];
        final Object mousePacketLock = new Object();

        void resetMouseEmulationState() {
            synchronized (mousePacketLock) {
                mouseMoveAccumX.reset();
                mouseMoveAccumY.reset();
                mouseScrollVAccum.reset();
                mouseScrollHAccum.reset();
                mouseEmulationLastTickNs = 0L;
            }
        }

        public final Runnable mouseEmulationRunnable = new Runnable() {
            @Override public void run() { gamepad.runMouseEmulationTick(GenericControllerContext.this, this); }
        };

        public void toggleMouseEmulation() { gamepad.toggleMouseEmulation(this); }

        public void destroy() {
            mouseEmulationActive = false;
            resetMouseEmulationState();
            gamepad.releaseMouseButtons(this);
            mainThreadHandler.removeCallbacks(mouseEmulationRunnable);
            mainThreadHandler.removeCallbacks(guideHoldRunnable);
            guideHold.reset();
            if (guideTapEnd != null) {
                mainThreadHandler.removeCallbacks(guideTapEnd);
                guideTapEnd = null;
            }
            guideTapping = false;
            if (startTapEnd != null) {
                mainThreadHandler.removeCallbacks(startTapEnd);
                startTapEnd = null;
            }
            startTapping = false;
            startHeldDown = null;
            RadialWheelHost wheel = radialWheelHost;
            if (wheel != null) wheel.onOwnerGone(this);
            padShortcuts.destroy(this);
            padCombos.destroy(this);
            if (usbStartTapEnd != null) {
                mainThreadHandler.removeCallbacks(usbStartTapEnd);
                usbStartTapEnd = null;
            }
            usbStartDown = false;
            usbStartTapping = false;
            usbWheelSwallowB = false;
        }

        public void sendControllerArrival() {}
    }

    class InputDeviceContext extends GenericControllerContext {
        public String name;
        byte reportedType;
        short reportedCapabilities;
        int supportedButtonFlags;
        public ControllerButtonMap buttonMap = new ControllerButtonMap();
        Boolean handheldControls;
        public final Map<Integer, Integer> pressedButtons = new HashMap<>();
        public final Map<Integer, Runnable> pendingButtonReleases = new HashMap<>();
        public VibratorManager vibratorManager;
        public Vibrator vibrator;
        public boolean quadVibrators, hasRgbLed, triggersIdleNegative, leftTriggerAxisUsed, rightTriggerAxisUsed, hatXAxisUsed, hatYAxisUsed;
        public short lowFreqMotor, highFreqMotor, leftTriggerMotor, rightTriggerMotor, gyroReportRateHz, accelReportRateHz;
        final AdaptiveTriggerPlayback adaptiveTriggers = new AdaptiveTriggerPlayback();
        final InputRumbleThrottle vibratorThrottle = new InputRumbleThrottle();
        boolean vibratorFlushArmed;
        volatile boolean btNeedsPermission;
        volatile boolean btDirectPreferred;
        volatile boolean btDirectFailed;
        public SensorManager sensorManager;
        public SensorManager gyroSensorManager;
        SensorManager gyroListenerManager;
        public ControllerMotionBridge.MotionListener gyroListener, accelListener;
        public InputDevice inputDevice;
        public LightsManager.LightsSession lightsSession;
        public volatile int ledArgbValue;
        public int leftStickXAxis = -1, leftStickYAxis = -1, rightStickXAxis = -1, rightStickYAxis = -1;
        public int leftTriggerAxis = -1, rightTriggerAxis = -1, hatXAxis = -1, hatYAxis = -1;
        InputDevice.MotionRange touchpadXRange, touchpadYRange, touchpadPressureRange;
        public boolean isNonStandardDualShock4, usesLinuxGamepadStandardFaceButtons, isNonStandardXboxBtController;
        public boolean isServal, backIsStart, modeIsSelect, searchIsMode, ignoreBack, hasJoystickAxes, pendingExit, isDualShockStandaloneTouchpad;
        public int emulatingButtonFlags = 0;
        public boolean hasSelect, hasMode, hasPaddles, hasShare, needsClickpadEmulation, hasHardwareDpadKeys;
        public long lastLbUpTime = 0, lastRbUpTime = 0, startDownTime = 0;
        JoyConMapping.DeviceState joyCon;
        volatile boolean destroyed;

        volatile boolean hasPadBattery;
        // Guarded by ControllerContextLifecycle.batteryOwners, including while an arrival is pending.
        int batteryArrival;
        ControllerContextLifecycle.BatterySample batterySample = ControllerContextLifecycle.BatterySample.IDLE;
        BatteryReading padReading;
        // Queued pad reads replace this callback. Direct notifications and phone timers use the current token.
        volatile Runnable batteryStateUpdateRunnable = () -> lifecycle.runBatteryStateUpdate(this, false, 0);
        final Runnable deviceBatteryUpdateRunnable = () -> lifecycle.runBatteryStateUpdate(this, true, 0);

        public final Runnable enableSensorRunnable = new Runnable() {
            @Override public void run() {
                if (destroyed || stopped || !sensorsEnabled) return;
                if (accelReportRateHz != 0 && accelListener == null) handleSetMotionEventState(controllerNumber, MoonBridge.LI_MOTION_TYPE_ACCEL, accelReportRateHz);
                if (gyroReportRateHz != 0 && gyroListener == null) handleSetMotionEventState(controllerNumber, MoonBridge.LI_MOTION_TYPE_GYRO, gyroReportRateHz);
            }
        };

        public final Runnable setLedStateRunnable = new Runnable() {
            @TargetApi(Build.VERSION_CODES.S)
            @Override public void run() { lifecycle.runLedStateUpdate(InputDeviceContext.this); }
        };

        void cancelMotors() {
            if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.S && vibratorManager != null) vibratorManager.cancel();
            else if (vibrator != null) vibrator.cancel();
        }

        void destroyGenericBase() { super.destroy(); }
        @Override public synchronized void destroy() { lifecycle.destroyInputDeviceContext(this); }
        @Override public void sendControllerArrival() { lifecycle.sendInputDeviceArrival(this); }
        public void migrateContext(InputDeviceContext oldContext) { lifecycle.migrateInputDeviceContext(this, oldContext); }
        public void disableSensors() { disableSensors(true); }
        void disableSensors(boolean atRest) { motion.disableInputContextSensors(this, atRest); }
        public void enableSensors() { mainThreadHandler.postDelayed(enableSensorRunnable, 1000); }
    }

    class UsbDeviceContext extends GenericControllerContext {
        volatile boolean changingPlayer;
        public AbstractController device;
        public ControllerButtonMap buttonMap = new ControllerButtonMap();
        GyroAxisTransformer gyroMapping = GyroAxisTransformer.identity();
        final Object usbSendLock = new Object();
        final float[] mappedMotion = new float[3];
        boolean arrivalPending, menuComboPending, guideDown;
        long arrivalRetryAt;
        int clickpadSwallowed, lastRawButtons;
        final int[] usbAxesOut = new int[6], clickpadOut = new int[2], guideHoldOut = new int[5], captureOut = new int[4], steerKeysOut = new int[14], shortcutReports = new int[3], comboPhysicalReports = new int[3], comboInjectedReports = new int[3];
        float lastRawLeftStickX, lastRawLeftStickY, lastRawRightStickX, lastRawRightStickY, lastRawLeftTrigger, lastRawRightTrigger;
        SensorManager deviceSensors;
        ControllerMotionBridge.MotionListener gyroListener, accelListener;
        short gyroReportRateHz, accelReportRateHz;
        short leftTriggerMotor, rightTriggerMotor;
        final AdaptiveTriggerPlayback adaptiveTriggers = new AdaptiveTriggerPlayback();
        volatile boolean destroyed, reportedOwnBattery;
        byte batteryState, batteryPercentage;
        final Runnable batteryStateUpdateRunnable = new Runnable() {
            @Override public void run() { lifecycle.runUsbBatteryStateUpdate(UsbDeviceContext.this, this); }
        };

        byte arrivalType() { return inputDeviceArrivalTypeFor(device.getType(), deviceSensors != null, buttonMap); }

        int clickpadButtons(int buttons) {
            NightjarInputJni.applyUsbClickpad(
                    buttons, clickpadSwallowed, device.getType(), effectiveConnectAs(buttonMap),
                    deviceSensors != null, needsClickpadEmulation(buttonMap), clickpadOut);
            clickpadSwallowed = clickpadOut[1];
            return clickpadOut[0];
        }

        short capabilities() { return lifecycle.usbCapabilities(this); }

        @Override
        public void destroy() {
            synchronized (this) {
                destroyed = true;
            }
            backgroundThreadHandler.removeCallbacks(batteryStateUpdateRunnable);
            super.destroy();
            motion.unregisterUsbDeviceMotion(this);
            waveformControllers.remove((short) controllerNumber, device);
            refreshWaveformControllerSnapshot();
        }

        @Override public void sendControllerArrival() { lifecycle.sendUsbDeviceArrival(this); }
    }
}

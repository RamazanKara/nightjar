package com.limelight.binding.audio;

import android.content.BroadcastReceiver;
import android.content.Context;
import android.content.Intent;
import android.content.IntentFilter;
import android.media.AudioDeviceCallback;
import android.media.AudioDeviceInfo;
import android.media.AudioManager;
import android.os.Build;
import android.os.Handler;
import android.os.Looper;

import androidx.annotation.RequiresApi;
import androidx.core.content.ContextCompat;

import com.limelight.LimeLog;
import com.limelight.mic.MicOnlySession;

import java.util.ArrayList;
import java.util.Collections;
import java.util.List;
import java.util.concurrent.CountDownLatch;
import java.util.concurrent.TimeUnit;
import java.util.concurrent.atomic.AtomicBoolean;

/**
 * Resolves private-listening output routes (for automatic echo cancellation) and active Android
 * microphone input devices with classic Bluetooth A2DP stereo protection and opt-in Bluetooth
 * headset microphone capture.
 *
 * <p>By default ({@link InputMode#AUTO}, {@code allowBluetoothMic = false}), classic Bluetooth
 * headphones keep stereo A2DP audio by routing capture to the built-in microphone (while wired,
 * USB, and LE Audio headset microphones work without degrading game audio). Users may explicitly
 * switch input devices mid-stream or opt in to classic Bluetooth HFP/SCO capture from settings or
 * Nightjar's Control Center.
 *
 * <p>In-stream microphone switcher UX draws inspiration from {@code qiin2333/moonlight-vplus}
 * (#727, GPL-3.0).
 */
public class MicRoute {
    // AudioDeviceInfo.TYPE_USB_HEADSET (API 26), TYPE_HEARING_AID (API 28), TYPE_BLE_HEADSET (API 31), by value for older SDKs.
    static final int TYPE_USB_HEADSET = 22, TYPE_BLE_HEADSET = 26, TYPE_HEARING_AID = 23;
    // TYPE_BLE_SPEAKER (API 31) and TYPE_BLE_BROADCAST (API 33): the other LE Audio device types.
    static final int TYPE_BLE_SPEAKER = 27, TYPE_BLE_BROADCAST = 30;
    // AudioDeviceInfo.TYPE_ECHO_REFERENCE (28), by value for older SDKs: Qualcomm/AOSP permanent internal echo-reference port.
    static final int TYPE_ECHO_REFERENCE = 28;

    /** User-selectable microphone input category. */
    public enum InputMode {
        AUTO("auto"),
        BUILTIN("builtin"),
        WIRED("wired"),
        USB("usb"),
        BLUETOOTH("bluetooth");

        public final String key;

        InputMode(String key) {
            this.key = key;
        }

        public static InputMode fromKey(String key) {
            if (key == null) return AUTO;
            switch (key) {
                case "builtin": return BUILTIN;
                case "wired": return WIRED;
                case "usb": return USB;
                case "bluetooth": return BLUETOOTH;
                default: return AUTO;
            }
        }
    }

    /** Immutable snapshot of an Android input AudioDeviceInfo for pure route resolution and UI. */
    public static final class InputDeviceSnapshot {
        public final int id;
        public final int type;
        public final String productName;

        public InputDeviceSnapshot(int id, int type, String productName) {
            this.id = id;
            this.type = type;
            this.productName = productName != null ? productName : "";
        }

        public static InputDeviceSnapshot from(AudioDeviceInfo info) {
            CharSequence name = info.getProductName();
            return new InputDeviceSnapshot(
                    info.getId(),
                    info.getType(),
                    name != null ? name.toString().trim() : "");
        }
    }

    /** Pure route resolution result combining user mode, Bluetooth opt-in policy, and attached hardware. */
    public static final class Resolution {
        /** Preferred AudioDeviceInfo id, or 0 to let Android pick automatically. */
        public final int deviceId;
        /** Preferred AudioDeviceInfo type, or 0 when leaving the choice to Android. */
        public final int deviceType;
        /** Connected device product name when resolved to a specific device, else empty. */
        public final String productName;
        /** Effective input category chosen. */
        public final InputMode resolvedCategory;
        /** True only when classic Bluetooth SCO/HFP routing must be activated. */
        public final boolean needsBluetoothSco;
        /** True when classic A2DP stereo protection keeps capture off classic Bluetooth SCO. */
        public final boolean a2dpGuardActive;
        /** True when Bluetooth was requested but only classic SCO exists and BT opt-in is off. */
        public final boolean bluetoothBlockedByPolicy;
        /** True when an explicit non-AUTO mode was unavailable or policy-blocked and fell back. */
        public final boolean fallbackUsed;

        public Resolution(
                int deviceId,
                int deviceType,
                String productName,
                InputMode resolvedCategory,
                boolean needsBluetoothSco,
                boolean a2dpGuardActive,
                boolean bluetoothBlockedByPolicy,
                boolean fallbackUsed) {
            this.deviceId = deviceId;
            this.deviceType = deviceType;
            this.productName = productName != null ? productName : "";
            this.resolvedCategory = resolvedCategory;
            this.needsBluetoothSco = needsBluetoothSco;
            this.a2dpGuardActive = a2dpGuardActive;
            this.bluetoothBlockedByPolicy = bluetoothBlockedByPolicy;
            this.fallbackUsed = fallbackUsed;
        }
    }

    /**
     * The input type the microphone should prefer, or 0 to leave the choice to Android. Classic
     * Bluetooth headphones (A2DP) and no LE Audio device: the built-in microphone, because opening the
     * headset's own microphone drops the headphones to the hands-free profile (8 or 16 kHz mono)
     * for game audio too. Android keeps its choice while a call or voice app owns the audio route
     * ({@code inCall}), when a wired or USB microphone is attached, and when an LE Audio headset,
     * whose microphone works without that drop, is present.
     */
    static int preferredInput(int[] outputTypes, int[] inputTypes, boolean inCall) {
        if (inCall || !contains(outputTypes, AudioDeviceInfo.TYPE_BLUETOOTH_A2DP)) return 0;
        if (leAudio(outputTypes) || leAudio(inputTypes)) return 0;
        boolean builtIn = false;
        for (int type : inputTypes) {
            switch (type) {
                case AudioDeviceInfo.TYPE_BUILTIN_MIC:
                    builtIn = true;
                    break;
                case AudioDeviceInfo.TYPE_BLUETOOTH_SCO:
                case AudioDeviceInfo.TYPE_BLUETOOTH_A2DP:
                case AudioDeviceInfo.TYPE_TELEPHONY:
                case AudioDeviceInfo.TYPE_FM_TUNER:
                case AudioDeviceInfo.TYPE_TV_TUNER:
                case AudioDeviceInfo.TYPE_REMOTE_SUBMIX:
                case TYPE_ECHO_REFERENCE:
                    break;
                default:
                    // A wired, USB or other microphone the user plugged in.
                    return 0;
            }
        }
        return builtIn ? AudioDeviceInfo.TYPE_BUILTIN_MIC : 0;
    }

    /**
     * Pure input selection policy combining explicit user device choice with opt-in Bluetooth SCO
     * capture and safe default A2DP stereo preservation.
     */
    public static Resolution resolveInput(
            InputMode requestedMode,
            boolean allowBluetoothMic,
            int[] outputTypes,
            InputDeviceSnapshot[] inputs,
            boolean inCall) {
        InputMode mode = requestedMode != null ? requestedMode : InputMode.AUTO;
        int[] outs = outputTypes != null ? outputTypes : new int[0];
        InputDeviceSnapshot[] ins = inputs != null ? inputs : new InputDeviceSnapshot[0];
        boolean hasA2dpOut = contains(outs, AudioDeviceInfo.TYPE_BLUETOOTH_A2DP);

        InputDeviceSnapshot builtIn = firstMatching(ins, MicRoute::isBuiltInInput);
        InputDeviceSnapshot wired = firstMatching(ins, MicRoute::isWiredInput);
        InputDeviceSnapshot usb = firstMatching(ins, MicRoute::isUsbInput);
        InputDeviceSnapshot ble = firstMatching(ins, MicRoute::isBluetoothLeInput);
        InputDeviceSnapshot sco = firstMatching(ins, MicRoute::isBluetoothScoInput);

        if (mode == InputMode.BUILTIN) {
            if (builtIn != null) {
                return new Resolution(
                        builtIn.id, builtIn.type, builtIn.productName, InputMode.BUILTIN,
                        false, hasA2dpOut && !leAudio(outs), false, false);
            }
            return new Resolution(0, 0, "", InputMode.AUTO, false, false, false, true);
        }

        if (mode == InputMode.WIRED) {
            if (wired != null) {
                return new Resolution(
                        wired.id, wired.type, wired.productName, InputMode.WIRED,
                        false, false, false, false);
            }
            return fallbackToSafeAuto(allowBluetoothMic, outs, ins, inCall, false);
        }

        if (mode == InputMode.USB) {
            if (usb != null) {
                return new Resolution(
                        usb.id, usb.type, usb.productName, InputMode.USB,
                        false, false, false, false);
            }
            return fallbackToSafeAuto(allowBluetoothMic, outs, ins, inCall, false);
        }

        if (mode == InputMode.BLUETOOTH) {
            // LE Audio headsets stay stereo and never trigger classic HFP mono degradation.
            if (ble != null) {
                return new Resolution(
                        ble.id, ble.type, ble.productName, InputMode.BLUETOOTH,
                        false, false, false, false);
            }
            if (sco != null) {
                if (allowBluetoothMic) {
                    if (inCall) {
                        // Never hijack or tear down an active phone/VoIP call's SCO audio route.
                        return new Resolution(0, 0, "", InputMode.AUTO, false, false, false, true);
                    }
                    return new Resolution(
                            sco.id, sco.type, sco.productName, InputMode.BLUETOOTH,
                            true, false, false, false);
                }
                // Classic BT SCO requested without explicit opt-in: keep A2DP stereo safe!
                return fallbackToSafeAuto(false, outs, ins, inCall, true);
            }
            return fallbackToSafeAuto(allowBluetoothMic, outs, ins, inCall, false);
        }

        // AUTO mode:
        int[] inputTypes = new int[ins.length];
        for (int i = 0; i < ins.length; i++) {
            inputTypes[i] = ins[i].type;
        }
        if (!allowBluetoothMic) {
            int guardWanted = preferredInput(outs, inputTypes, inCall);
            if (guardWanted == AudioDeviceInfo.TYPE_BUILTIN_MIC && builtIn != null) {
                return new Resolution(
                        builtIn.id, builtIn.type, builtIn.productName, InputMode.BUILTIN,
                        false, true, false, false);
            }
            return describeAutoDefault(wired, usb, ble, builtIn, false);
        }

        // AUTO with explicit Bluetooth mic opt-in: prefer higher-fidelity mics (USB/wired/LE Audio),
        // else route to classic Bluetooth SCO when present and not in a phone call.
        if (usb != null) {
            return new Resolution(0, usb.type, usb.productName, InputMode.USB, false, false, false, false);
        }
        if (wired != null) {
            return new Resolution(0, wired.type, wired.productName, InputMode.WIRED, false, false, false, false);
        }
        if (ble != null) {
            return new Resolution(0, ble.type, ble.productName, InputMode.BLUETOOTH, false, false, false, false);
        }
        if (!inCall && sco != null) {
            return new Resolution(
                    sco.id, sco.type, sco.productName, InputMode.BLUETOOTH,
                    true, false, false, false);
        }
        return describeAutoDefault(null, null, null, builtIn, false);
    }

    private static Resolution fallbackToSafeAuto(
            boolean allowBluetoothMic,
            int[] outputTypes,
            InputDeviceSnapshot[] inputs,
            boolean inCall,
            boolean bluetoothBlockedByPolicy) {
        Resolution base = resolveInput(InputMode.AUTO, allowBluetoothMic, outputTypes, inputs, inCall);
        return new Resolution(
                base.deviceId,
                base.deviceType,
                base.productName,
                base.resolvedCategory,
                base.needsBluetoothSco,
                base.a2dpGuardActive,
                bluetoothBlockedByPolicy,
                true);
    }

    private static Resolution describeAutoDefault(
            InputDeviceSnapshot wired,
            InputDeviceSnapshot usb,
            InputDeviceSnapshot ble,
            InputDeviceSnapshot builtIn,
            boolean fallbackUsed) {
        if (usb != null) {
            return new Resolution(0, usb.type, usb.productName, InputMode.USB, false, false, false, fallbackUsed);
        }
        if (wired != null) {
            return new Resolution(0, wired.type, wired.productName, InputMode.WIRED, false, false, false, fallbackUsed);
        }
        if (ble != null) {
            return new Resolution(0, ble.type, ble.productName, InputMode.BLUETOOTH, false, false, false, fallbackUsed);
        }
        if (builtIn != null) {
            return new Resolution(0, builtIn.type, builtIn.productName, InputMode.BUILTIN, false, false, false, fallbackUsed);
        }
        return new Resolution(0, 0, "", InputMode.AUTO, false, false, false, fallbackUsed);
    }

    public static boolean isBuiltInInput(int type) {
        return type == AudioDeviceInfo.TYPE_BUILTIN_MIC;
    }

    public static boolean isWiredInput(int type) {
        return type == AudioDeviceInfo.TYPE_WIRED_HEADSET
                || type == AudioDeviceInfo.TYPE_LINE_ANALOG
                || type == AudioDeviceInfo.TYPE_AUX_LINE;
    }

    public static boolean isUsbInput(int type) {
        return type == TYPE_USB_HEADSET
                || type == AudioDeviceInfo.TYPE_USB_DEVICE
                || type == AudioDeviceInfo.TYPE_USB_ACCESSORY;
    }

    public static boolean isBluetoothLeInput(int type) {
        return type == TYPE_BLE_HEADSET;
    }

    public static boolean isBluetoothScoInput(int type) {
        return type == AudioDeviceInfo.TYPE_BLUETOOTH_SCO;
    }

    public static boolean isUserVisibleMicInput(int type) {
        return isBuiltInInput(type)
                || isWiredInput(type)
                || isUsbInput(type)
                || isBluetoothLeInput(type)
                || isBluetoothScoInput(type);
    }

    private interface TypePredicate {
        boolean test(int type);
    }

    private static InputDeviceSnapshot firstMatching(InputDeviceSnapshot[] inputs, TypePredicate pred) {
        for (InputDeviceSnapshot snap : inputs) {
            if (snap != null && pred.test(snap.type)) {
                return snap;
            }
        }
        return null;
    }

    /**
     * Whether the classic Bluetooth A2DP voice-quality guard is active for these audio devices:
     * classic A2DP stereo output with no LE Audio headset and no external wired/USB microphone, so
     * Nightjar records from the device's built-in mic to keep game audio in stereo.
     */
    public static boolean isClassicA2dpVoiceGuardActive(int[] outputTypes, int[] inputTypes, boolean inCall) {
        return preferredInput(outputTypes, inputTypes, inCall) == AudioDeviceInfo.TYPE_BUILTIN_MIC;
    }

    /** Whether the classic Bluetooth A2DP voice-quality guard is active for the current selection. */
    public boolean isClassicA2dpVoiceGuardActive() {
        return resolveCurrentInput().a2dpGuardActive;
    }

    private static boolean leAudio(int[] types) {
        return contains(types, TYPE_BLE_HEADSET) || contains(types, TYPE_BLE_SPEAKER)
                || contains(types, TYPE_BLE_BROADCAST);
    }

    private static boolean contains(int[] types, int wanted) {
        for (int type : types) {
            if (type == wanted) return true;
        }
        return false;
    }

    /** Whether one of these output device types plays privately (headphones, a headset, a hearing aid). */
    public static boolean privateOutput(int[] outputTypes) {
        for (int type : outputTypes) {
            switch (type) {
                case AudioDeviceInfo.TYPE_WIRED_HEADSET:
                case AudioDeviceInfo.TYPE_WIRED_HEADPHONES:
                case AudioDeviceInfo.TYPE_BLUETOOTH_A2DP:
                case AudioDeviceInfo.TYPE_BLUETOOTH_SCO:
                case AudioDeviceInfo.TYPE_USB_HEADSET:
                case TYPE_BLE_HEADSET:
                case TYPE_HEARING_AID:
                    return true;
                default:
                    break;
            }
        }
        return false;
    }

    static final long SCO_CONNECT_TIMEOUT_MS = 2500L;

    interface ScoSignal {
        void onConnected();
        void onFailed();
    }

    interface ScoSession {
        boolean start(ScoSignal signal);
        boolean isAlreadyActive();
        void abort();
        void unregister();
    }

    /**
     * Bounded wait (up to {@code timeoutMs}) for Bluetooth SCO/HFP link establishment before
     * opening {@link android.media.AudioRecord}, cleaning up and returning {@code false} cleanly
     * on refusal, error, interruption, or timeout (nightjar#297).
     */
    static boolean awaitScoActivation(ScoSession session, long timeoutMs, String routeLabel) {
        CountDownLatch done = new CountDownLatch(1);
        AtomicBoolean connected = new AtomicBoolean(false);
        AtomicBoolean failed = new AtomicBoolean(false);
        ScoSignal signal = new ScoSignal() {
            @Override public void onConnected() {
                connected.set(true);
                done.countDown();
            }
            @Override public void onFailed() {
                failed.set(true);
                done.countDown();
            }
        };
        try {
            if (!session.start(signal)) {
                LimeLog.warning("Microphone: " + routeLabel + " refused; falling back");
                return false;
            }
            if (session.isAlreadyActive() || connected.get()) {
                LimeLog.info("Microphone: " + routeLabel + " active");
                return true;
            }
            if (!failed.get() && timeoutMs > 0) {
                done.await(timeoutMs, TimeUnit.MILLISECONDS);
            }
            if (connected.get() || (!failed.get() && session.isAlreadyActive())) {
                LimeLog.info("Microphone: " + routeLabel + " active");
                return true;
            }
            if (failed.get()) {
                LimeLog.warning("Microphone: " + routeLabel + " reported error; falling back");
            } else {
                LimeLog.warning("Microphone: " + routeLabel + " timed out after " + timeoutMs + " ms; falling back");
            }
            session.abort();
            return false;
        } catch (InterruptedException e) {
            Thread.currentThread().interrupt();
            session.abort();
            return false;
        } catch (RuntimeException e) {
            LimeLog.warning("Microphone: " + routeLabel + " failed: " + e.getMessage());
            session.abort();
            return false;
        } finally {
            try {
                session.unregister();
            } catch (RuntimeException ignored) {
            }
        }
    }

    private final Context appContext;
    private final AudioManager audio;
    private final Handler handler = new Handler(Looper.getMainLooper());
    private AudioDeviceCallback callback;
    private volatile InputMode inputMode = InputMode.AUTO;
    private volatile boolean allowBluetoothMic;

    public MicRoute(Context context) {
        this(context, InputMode.AUTO, false);
    }

    public MicRoute(Context context, InputMode inputMode, boolean allowBluetoothMic) {
        this.appContext = context.getApplicationContext();
        this.audio = (AudioManager) this.appContext.getSystemService(Context.AUDIO_SERVICE);
        this.inputMode = inputMode != null ? inputMode : InputMode.AUTO;
        this.allowBluetoothMic = allowBluetoothMic;
    }

    /** Updates the live microphone input mode and classic Bluetooth SCO opt-in policy. */
    public void setSelection(InputMode mode, boolean allowBluetoothMic) {
        this.inputMode = mode != null ? mode : InputMode.AUTO;
        this.allowBluetoothMic = allowBluetoothMic;
    }

    public InputMode getInputMode() {
        return inputMode;
    }

    public boolean isAllowBluetoothMic() {
        return allowBluetoothMic;
    }

    /** Whether game audio plays privately now. The route reads as the speaker when no output device is attached. */
    public boolean privateOutput() {
        if (audio == null) return false;
        return privateOutput(types(audio.getDevices(AudioManager.GET_DEVICES_OUTPUTS)));
    }

    /** Resolves the active input device decision against currently connected Android audio devices. */
    public Resolution resolveCurrentInput() {
        if (audio == null) {
            return new Resolution(0, 0, "", InputMode.AUTO, false, false, false, false);
        }
        AudioDeviceInfo[] inputs = audio.getDevices(AudioManager.GET_DEVICES_INPUTS);
        InputDeviceSnapshot[] snapshots = new InputDeviceSnapshot[inputs.length];
        for (int i = 0; i < inputs.length; i++) {
            snapshots[i] = InputDeviceSnapshot.from(inputs[i]);
        }
        int[] outTypes = types(audio.getDevices(AudioManager.GET_DEVICES_OUTPUTS));
        return resolveInput(
                inputMode,
                allowBluetoothMic,
                outTypes,
                snapshots,
                MicOnlySession.isCall(audio.getMode()));
    }

    /**
     * The microphone device selected by {@link #resolveCurrentInput()}, or null to leave the
     * choice to Android.
     */
    public AudioDeviceInfo preferredInput() {
        if (audio == null) return null;
        Resolution res = resolveCurrentInput();
        if (res.deviceId == 0) return null;
        return findInputDevice(res.deviceId);
    }

    /** Looks up a currently attached input {@link AudioDeviceInfo} by id. */
    public AudioDeviceInfo findInputDevice(int deviceId) {
        if (audio == null || deviceId == 0) return null;
        for (AudioDeviceInfo device : audio.getDevices(AudioManager.GET_DEVICES_INPUTS)) {
            if (device.getId() == deviceId) {
                return device;
            }
        }
        return null;
    }

    /** Lists connected user-visible microphone input devices for the Control Center switcher. */
    public List<InputDeviceSnapshot> listConnectedInputs() {
        if (audio == null) return Collections.emptyList();
        AudioDeviceInfo[] inputs = audio.getDevices(AudioManager.GET_DEVICES_INPUTS);
        List<InputDeviceSnapshot> result = new ArrayList<>();
        for (AudioDeviceInfo info : inputs) {
            if (isUserVisibleMicInput(info.getType())) {
                result.add(InputDeviceSnapshot.from(info));
            }
        }
        return result;
    }

    /** Returns the connected device's product name for a category, or null if none is connected. */
    public String connectedDeviceNameFor(InputMode category) {
        if (category == null || category == InputMode.AUTO) return null;
        List<InputDeviceSnapshot> connected = listConnectedInputs();
        for (InputDeviceSnapshot snap : connected) {
            if (matchesCategory(snap.type, category)) {
                return snap.productName;
            }
        }
        return null;
    }

    /** Returns true if any input device in {@code category} is currently connected. */
    public boolean hasConnectedDeviceFor(InputMode category) {
        if (category == InputMode.AUTO) return true;
        for (InputDeviceSnapshot snap : listConnectedInputs()) {
            if (matchesCategory(snap.type, category)) {
                return true;
            }
        }
        return false;
    }

    /** Returns true when a classic Bluetooth SCO mic (not LE Audio) is attached. */
    public boolean hasClassicBluetoothScoMic() {
        for (InputDeviceSnapshot snap : listConnectedInputs()) {
            if (isBluetoothScoInput(snap.type)) {
                return true;
            }
        }
        return false;
    }

    private static boolean matchesCategory(int type, InputMode category) {
        switch (category) {
            case BUILTIN: return isBuiltInInput(type);
            case WIRED: return isWiredInput(type);
            case USB: return isUsbInput(type);
            case BLUETOOTH: return isBluetoothLeInput(type) || isBluetoothScoInput(type);
            default: return false;
        }
    }

    /** Attached input device types from {@link AudioManager#GET_DEVICES_INPUTS}, for diagnostics. */
    public int[] attachedInputTypes() {
        if (audio == null) return new int[0];
        return types(audio.getDevices(AudioManager.GET_DEVICES_INPUTS));
    }

    /**
     * Activates classic Bluetooth SCO/HFP communication routing when explicitly opted in, waiting
     * up to {@link #SCO_CONNECT_TIMEOUT_MS} for the link to become active before returning.
     * Returns true only when SCO routing is confirmed active; cleans up and returns false on
     * refusal or timeout so capture can fall back cleanly (nightjar#297).
     */
    public boolean activateBluetoothSco(AudioDeviceInfo preferredScoDevice) {
        return activateBluetoothSco(preferredScoDevice, SCO_CONNECT_TIMEOUT_MS);
    }

    @SuppressWarnings("deprecation")
    boolean activateBluetoothSco(AudioDeviceInfo preferredScoDevice, long timeoutMs) {
        if (audio == null || !allowBluetoothMic) {
            return false;
        }
        try {
            if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.S) {
                AudioDeviceInfo commTarget = findBluetoothCommunicationDevice(preferredScoDevice);
                if (commTarget != null) {
                    return Api31ScoSession.activate(audio, commTarget, timeoutMs);
                }
            }
            if (!audio.isBluetoothScoAvailableOffCall()) {
                LimeLog.warning("Microphone: Bluetooth SCO unavailable off-call; falling back");
                return false;
            }
            if (audio.isBluetoothScoOn()) {
                return true;
            }
            final AtomicBoolean scoStarted = new AtomicBoolean(false);
            final BroadcastReceiver[] holder = new BroadcastReceiver[1];
            ScoSession legacy = new ScoSession() {
                @Override public boolean start(ScoSignal signal) {
                    BroadcastReceiver receiver = new BroadcastReceiver() {
                        @Override public void onReceive(Context ctx, Intent intent) {
                            if (intent == null) return;
                            int state = intent.getIntExtra(
                                    AudioManager.EXTRA_SCO_AUDIO_STATE, AudioManager.SCO_AUDIO_STATE_ERROR);
                            if (state == AudioManager.SCO_AUDIO_STATE_CONNECTED) {
                                signal.onConnected();
                            } else if (!isInitialStickyBroadcast()
                                    && scoStarted.get()
                                    && state == AudioManager.SCO_AUDIO_STATE_ERROR) {
                                signal.onFailed();
                            }
                        }
                    };
                    holder[0] = receiver;
                    ContextCompat.registerReceiver(appContext, receiver,
                            new IntentFilter(AudioManager.ACTION_SCO_AUDIO_STATE_UPDATED),
                            ContextCompat.RECEIVER_EXPORTED);
                    scoStarted.set(true);
                    audio.startBluetoothSco();
                    audio.setBluetoothScoOn(true);
                    return true;
                }

                @Override public boolean isAlreadyActive() {
                    // Legacy setBluetoothScoOn(true) flips isBluetoothScoOn() before SCO connects;
                    // wait for ACTION_SCO_AUDIO_STATE_UPDATED (SCO_AUDIO_STATE_CONNECTED).
                    return false;
                }

                @Override public void abort() {
                    audio.setBluetoothScoOn(false);
                    audio.stopBluetoothSco();
                }

                @Override public void unregister() {
                    if (holder[0] != null) {
                        appContext.unregisterReceiver(holder[0]);
                        holder[0] = null;
                    }
                }
            };
            return awaitScoActivation(legacy, timeoutMs, "legacy Bluetooth SCO");
        } catch (RuntimeException e) {
            LimeLog.warning("Microphone: Bluetooth SCO activation failed: " + e.getMessage());
        }
        return false;
    }

    @RequiresApi(Build.VERSION_CODES.S)
    private static final class Api31ScoSession {
        static boolean activate(AudioManager audio, AudioDeviceInfo commTarget, long timeoutMs) {
            AudioDeviceInfo current = audio.getCommunicationDevice();
            if (current != null && current.getType() == AudioDeviceInfo.TYPE_BLUETOOTH_SCO) {
                return true;
            }
            final AudioManager.OnCommunicationDeviceChangedListener[] holder =
                    new AudioManager.OnCommunicationDeviceChangedListener[1];
            ScoSession session = new ScoSession() {
                @Override public boolean start(ScoSignal signal) {
                    AudioManager.OnCommunicationDeviceChangedListener listener = device -> {
                        if (device != null && device.getType() == AudioDeviceInfo.TYPE_BLUETOOTH_SCO) {
                            signal.onConnected();
                        }
                    };
                    holder[0] = listener;
                    audio.addOnCommunicationDeviceChangedListener(Runnable::run, listener);
                    return audio.setCommunicationDevice(commTarget);
                }

                @Override public boolean isAlreadyActive() {
                    AudioDeviceInfo active = audio.getCommunicationDevice();
                    return active != null && active.getType() == AudioDeviceInfo.TYPE_BLUETOOTH_SCO;
                }

                @Override public void abort() {
                    audio.clearCommunicationDevice();
                }

                @Override public void unregister() {
                    if (holder[0] != null) {
                        audio.removeOnCommunicationDeviceChangedListener(holder[0]);
                        holder[0] = null;
                    }
                }
            };
            return awaitScoActivation(session, timeoutMs, "Bluetooth SCO communication device");
        }
    }

    /** Releases classic Bluetooth SCO routing so stereo A2DP game audio restores immediately. */
    @SuppressWarnings("deprecation")
    public void deactivateBluetoothSco() {
        if (audio == null) {
            return;
        }
        try {
            if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.S) {
                audio.clearCommunicationDevice();
            }
            audio.setBluetoothScoOn(false);
            audio.stopBluetoothSco();
        } catch (RuntimeException e) {
            LimeLog.warning("Microphone: Bluetooth SCO teardown warning: " + e.getMessage());
        }
    }

    private AudioDeviceInfo findBluetoothCommunicationDevice(AudioDeviceInfo preferredScoDevice) {
        if (Build.VERSION.SDK_INT < Build.VERSION_CODES.S || audio == null) {
            return null;
        }
        List<AudioDeviceInfo> available = audio.getAvailableCommunicationDevices();
        if (preferredScoDevice != null) {
            for (AudioDeviceInfo dev : available) {
                if (dev.getId() == preferredScoDevice.getId()) {
                    return dev;
                }
            }
        }
        for (AudioDeviceInfo dev : available) {
            if (dev.getType() == AudioDeviceInfo.TYPE_BLUETOOTH_SCO) {
                return dev;
            }
        }
        return null;
    }

    private static int[] types(AudioDeviceInfo[] devices) {
        int[] types = new int[devices.length];
        for (int i = 0; i < devices.length; i++) types[i] = devices[i].getType();
        return types;
    }

    /** Runs {@code changed} when an input or output audio device comes or goes; null stops watching. */
    public void watch(Runnable changed) {
        if (audio == null) return;
        if (callback != null) {
            audio.unregisterAudioDeviceCallback(callback);
            callback = null;
        }
        if (changed == null) return;
        callback = new AudioDeviceCallback() {
            @Override public void onAudioDevicesAdded(AudioDeviceInfo[] added) { changed.run(); }
            @Override public void onAudioDevicesRemoved(AudioDeviceInfo[] removed) { changed.run(); }
        };
        audio.registerAudioDeviceCallback(callback, handler);
    }
}

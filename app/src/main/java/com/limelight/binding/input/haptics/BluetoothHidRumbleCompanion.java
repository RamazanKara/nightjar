/**
 * Output-only Bluetooth HID rumble companion for Android-owned Bluetooth controllers whose kernel
 * lacks force-feedback drivers (for example, Android 13 vendor kernels compiled without
 * {@code CONFIG_SONY_FF} or {@code CONFIG_HID_PLAYSTATION}).
 *
 * <p>Activates only on GitHub builds ({@link BuildConfig#BLUETOOTH_HID_RUMBLE}) on Android 12+
 * when an assigned external Bluetooth controller has zero Android {@link VibratorManager} /
 * {@link Vibrator} motors, so devices with working native kernel force feedback are untouched and
 * never double-vibrate.
 *
 * <p>The {@code BluetoothHidHost} proxy discovery and four-form {@code sendData}/{@code setReport}
 * dispatch follow Moonlight V+ ({@code AndroidBluetoothHidHostTransport.kt}, qiin2333, GPL-3.0)
 * and Starwire ({@code BluetoothHidHostLink.java} / {@code SendForm.java}, SicarioGaming, GPL-3.0).
 */
package com.limelight.binding.input.haptics;

import android.Manifest;
import android.annotation.SuppressLint;
import android.bluetooth.BluetoothAdapter;
import android.bluetooth.BluetoothDevice;
import android.bluetooth.BluetoothManager;
import android.bluetooth.BluetoothProfile;
import android.content.Context;
import android.content.pm.PackageManager;
import android.hardware.input.InputManager;
import android.os.Build;
import android.os.Handler;
import android.os.HandlerThread;
import android.os.Looper;
import android.os.SystemClock;
import android.os.Vibrator;
import android.os.VibratorManager;
import android.view.InputDevice;

import com.limelight.BuildConfig;
import com.limelight.LimeLog;
import com.limelight.binding.input.ControllerHandler;

import java.lang.reflect.Method;
import java.util.ArrayList;
import java.util.HashMap;
import java.util.HashSet;
import java.util.LinkedHashMap;
import java.util.List;
import java.util.Locale;
import java.util.Map;
import java.util.Set;
import java.util.concurrent.CountDownLatch;
import java.util.concurrent.TimeUnit;

public final class BluetoothHidRumbleCompanion {
    static final int HID_HOST_PROFILE = 4;
    static final int REPORT_TYPE_OUTPUT = 2;
    private static final long MIN_REPORT_INTERVAL_MS = 16L;

    enum SendForm {
        SEND_DATA_BYTES,
        SEND_DATA_HEX,
        SET_REPORT_BYTES,
        SET_REPORT_HEX
    }

    private static final SendForm[] SEND_ORDER = new SendForm[] {
            SendForm.SEND_DATA_BYTES,
            SendForm.SEND_DATA_HEX,
            SendForm.SET_REPORT_BYTES,
            SendForm.SET_REPORT_HEX
    };

    private static final class ActiveBinding {
        final short slot;
        final BtHidRumbleSink sink;

        ActiveBinding(short slot, BtHidRumbleSink sink) {
            this.slot = slot;
            this.sink = sink;
        }
    }

    private final Context appContext;
    private final ControllerHandler controllerHandler;
    private final BluetoothAdapter btAdapter;
    private final InputManager inputManager;
    private final Handler mainHandler = new Handler(Looper.getMainLooper());
    private final Object stateLock = new Object();

    private final Map<SendForm, Method> hidMethods = new LinkedHashMap<>();
    private final Map<String, ActiveBinding> activeBindings = new HashMap<>();

    private HandlerThread workerThread;
    private Handler workerHandler;
    private volatile BluetoothProfile hidHostProxy;
    private volatile SendForm workingForm;
    private volatile boolean stopped;
    private boolean started;

    private final Runnable slotTopologyListener = this::scheduleRefresh;
    private final InputManager.InputDeviceListener inputDeviceListener =
            new InputManager.InputDeviceListener() {
                @Override public void onInputDeviceAdded(int deviceId) { scheduleRefresh(); }
                @Override public void onInputDeviceRemoved(int deviceId) { scheduleRefresh(); }
                @Override public void onInputDeviceChanged(int deviceId) { scheduleRefresh(); }
            };

    public BluetoothHidRumbleCompanion(Context context, ControllerHandler controllerHandler) {
        this.appContext = context.getApplicationContext();
        this.controllerHandler = controllerHandler;
        BluetoothManager bm = (BluetoothManager) appContext.getSystemService(Context.BLUETOOTH_SERVICE);
        this.btAdapter = bm != null ? bm.getAdapter() : null;
        this.inputManager = (InputManager) appContext.getSystemService(Context.INPUT_SERVICE);
    }

    public static boolean isBuildSupported() {
        return BuildConfig.BLUETOOTH_HID_RUMBLE
                && Build.VERSION.SDK_INT >= Build.VERSION_CODES.S
                && BluetoothHidMethodLookup.isSupported();
    }

    public static boolean hasPermission(Context context) {
        return isBuildSupported()
                && context.checkSelfPermission(Manifest.permission.BLUETOOTH_CONNECT)
                == PackageManager.PERMISSION_GRANTED;
    }

    /** True when an attached external gamepad matches a supported BT protocol and has no kernel vibrators. */
    public static boolean hasVibrationlessSupportedBtGamepad() {
        if (!isBuildSupported()) {
            return false;
        }
        for (int id : InputDevice.getDeviceIds()) {
            InputDevice device = InputDevice.getDevice(id);
            if (device == null || !device.isExternal()) {
                continue;
            }
            int sources = device.getSources();
            boolean isPad = (sources & InputDevice.SOURCE_GAMEPAD) == InputDevice.SOURCE_GAMEPAD
                    || (sources & InputDevice.SOURCE_JOYSTICK) == InputDevice.SOURCE_JOYSTICK;
            if (!isPad || BluetoothHidRumbleReports.protocolFor(device.getVendorId(), device.getProductId()) == null) {
                continue;
            }
            VibratorManager vm = device.getVibratorManager();
            int[] ids = vm != null ? vm.getVibratorIds() : null;
            if (ids != null && ids.length > 0) {
                continue;
            }
            @SuppressWarnings("deprecation")
            Vibrator legacy = device.getVibrator();
            if (legacy != null && legacy.hasVibrator()) {
                continue;
            }
            return true;
        }
        return false;
    }

    public void start() {
        if (!isBuildSupported() || btAdapter == null) {
            return;
        }
        if (!hasPermission(appContext)) {
            return;
        }
        synchronized (stateLock) {
            if (started || stopped) {
                return;
            }
            started = true;
            workerThread = new HandlerThread("BtHidRumble");
            workerThread.setDaemon(true);
            workerThread.start();
            workerHandler = new Handler(workerThread.getLooper());
        }

        BluetoothHidMethodLookup.prepareBluetoothExemptions();

        if (inputManager != null) {
            inputManager.registerInputDeviceListener(inputDeviceListener, mainHandler);
        }
        if (controllerHandler != null) {
            controllerHandler.addSlotTopologyListener(slotTopologyListener);
        }

        try {
            boolean requested = btAdapter.getProfileProxy(appContext, new BluetoothProfile.ServiceListener() {
                @Override
                public void onServiceConnected(int profile, BluetoothProfile proxy) {
                    if (profile != HID_HOST_PROFILE) {
                        return;
                    }
                    if (stopped) {
                        closeProxyQuietly(proxy);
                        return;
                    }
                    Map<SendForm, Method> discovered = discoverHidMethods(proxy.getClass());
                    synchronized (hidMethods) {
                        hidMethods.clear();
                        hidMethods.putAll(discovered);
                    }
                    hidHostProxy = proxy;
                    if (discovered.isEmpty()) {
                        LimeLog.info("BtHidRumble: BluetoothHidHost connected without usable output methods");
                        return;
                    }
                    LimeLog.info("BtHidRumble: connected to BluetoothHidHost, methods=" + discovered.keySet());
                    scheduleRefresh();
                }

                @Override
                public void onServiceDisconnected(int profile) {
                    if (profile == HID_HOST_PROFILE) {
                        hidHostProxy = null;
                        workingForm = null;
                        LimeLog.warning("BtHidRumble: BluetoothHidHost disconnected");
                    }
                }
            }, HID_HOST_PROFILE);
            if (!requested) {
                LimeLog.info("BtHidRumble: getProfileProxy(HID_HOST) returned false");
            }
        } catch (RuntimeException e) {
            LimeLog.warning("BtHidRumble: getProfileProxy failed: " + e);
        }
    }

    public void stop() {
        List<ActiveBinding> toStop;
        BluetoothProfile proxyToClose;
        Handler h;
        HandlerThread t;
        boolean wasStarted;
        synchronized (stateLock) {
            if (stopped) {
                return;
            }
            stopped = true;
            wasStarted = started;
            started = false;
            toStop = new ArrayList<>(activeBindings.values());
            activeBindings.clear();
            proxyToClose = hidHostProxy;
            hidHostProxy = null;
            workingForm = null;
            h = workerHandler;
            t = workerThread;
            workerHandler = null;
            workerThread = null;
        }

        if (wasStarted) {
            if (controllerHandler != null) {
                controllerHandler.removeSlotTopologyListener(slotTopologyListener);
            }
            if (inputManager != null) {
                try {
                    inputManager.unregisterInputDeviceListener(inputDeviceListener);
                } catch (RuntimeException ignored) {
                }
            }
        }

        for (ActiveBinding binding : toStop) {
            if (controllerHandler != null) {
                controllerHandler.unregisterCompanionRumbleSink(binding.slot, binding.sink);
            }
            binding.sink.stopNow(h);
        }

        closeProxyQuietly(proxyToClose);
        if (t != null) {
            t.quitSafely();
        }
    }

    /** Updates the cached RGB lightbar color so DS4 rumble reports preserve game-requested colors. */
    public void updateSlotLed(short slot, byte r, byte g, byte b) {
        synchronized (stateLock) {
            for (ActiveBinding binding : activeBindings.values()) {
                if (binding.slot == slot) {
                    binding.sink.setLedColor(r & 0xFF, g & 0xFF, b & 0xFF);
                }
            }
        }
    }

    private void closeProxyQuietly(BluetoothProfile proxy) {
        if (proxy != null && btAdapter != null) {
            try {
                btAdapter.closeProfileProxy(HID_HOST_PROFILE, proxy);
            } catch (RuntimeException ignored) {
            }
        }
    }

    private void scheduleRefresh() {
        Handler h;
        synchronized (stateLock) {
            if (stopped || !started || workerHandler == null) {
                return;
            }
            h = workerHandler;
        }
        h.removeCallbacks(refreshRunnable);
        h.post(refreshRunnable);
    }

    private final Runnable refreshRunnable = this::refreshOnWorker;

    @SuppressLint("MissingPermission")
    private void refreshOnWorker() {
        BluetoothProfile proxy = hidHostProxy;
        if (stopped || proxy == null || controllerHandler == null || !controllerHandler.isRumbleAllowed()) {
            return;
        }
        if (!hasPermission(appContext)) {
            return;
        }
        synchronized (hidMethods) {
            if (hidMethods.isEmpty()) {
                return;
            }
        }

        List<ControllerHandler.BtHidSlotCandidate> candidates = new ArrayList<>();
        controllerHandler.collectVibrationlessBtHidSlots(candidates);

        List<BluetoothDevice> connectedHid;
        try {
            connectedHid = proxy.getConnectedDevices();
        } catch (RuntimeException e) {
            LimeLog.warning("BtHidRumble: getConnectedDevices failed: " + e);
            return;
        }
        if (connectedHid == null) {
            connectedHid = new ArrayList<>();
        }

        List<ControllerHandler.BtHidSlotCandidate> supportedCandidates = new ArrayList<>();
        for (ControllerHandler.BtHidSlotCandidate candidate : candidates) {
            if (BluetoothHidRumbleReports.protocolFor(candidate.vendorId, candidate.productId) != null) {
                supportedCandidates.add(candidate);
            }
        }

        Map<ControllerHandler.BtHidSlotCandidate, BluetoothDevice> assignments =
                matchCandidates(supportedCandidates, connectedHid);

        Set<String> matchedAddresses = new HashSet<>();
        for (Map.Entry<ControllerHandler.BtHidSlotCandidate, BluetoothDevice> entry : assignments.entrySet()) {
            ControllerHandler.BtHidSlotCandidate candidate = entry.getKey();
            BluetoothDevice btDevice = entry.getValue();
            BluetoothHidRumbleReports.Protocol protocol =
                    BluetoothHidRumbleReports.protocolFor(candidate.vendorId, candidate.productId);
            if (protocol == null || btDevice == null || btDevice.getAddress() == null) {
                continue;
            }
            String address = btDevice.getAddress().toUpperCase(Locale.US);
            matchedAddresses.add(address);

            ActiveBinding existing;
            synchronized (stateLock) {
                if (stopped) {
                    return;
                }
                existing = activeBindings.get(address);
            }
            if (existing != null) {
                if (existing.slot != candidate.controllerNumber) {
                    controllerHandler.unregisterCompanionRumbleSink(existing.slot, existing.sink);
                    synchronized (stateLock) {
                        if (!stopped) {
                            activeBindings.put(address, new ActiveBinding(candidate.controllerNumber, existing.sink));
                        }
                    }
                    controllerHandler.registerCompanionRumbleSink(candidate.controllerNumber, existing.sink);
                    LimeLog.info("BtHidRumble: rebound " + protocol + " controller to slot " + candidate.controllerNumber);
                }
                continue;
            }

            BtHidRumbleSink sink = new BtHidRumbleSink(btDevice, protocol);
            synchronized (stateLock) {
                if (stopped) {
                    return;
                }
                activeBindings.put(address, new ActiveBinding(candidate.controllerNumber, sink));
            }
            controllerHandler.registerCompanionRumbleSink(candidate.controllerNumber, sink);
            LimeLog.info("BtHidRumble: attached " + protocol + " fallback sink to slot " + candidate.controllerNumber);
        }

        List<String> stale = new ArrayList<>();
        synchronized (stateLock) {
            for (String address : activeBindings.keySet()) {
                if (!matchedAddresses.contains(address)) {
                    stale.add(address);
                }
            }
        }
        for (String address : stale) {
            ActiveBinding removed;
            synchronized (stateLock) {
                removed = activeBindings.remove(address);
            }
            if (removed != null) {
                controllerHandler.unregisterCompanionRumbleSink(removed.slot, removed.sink);
                removed.sink.stop();
                LimeLog.info("BtHidRumble: detached fallback sink from slot " + removed.slot);
            }
        }
    }

    /**
     * Matches supported vibrationless controller slots to connected Bluetooth HID devices without
     * guessing on ambiguous pairs (mirroring {@link ControllerHandler#findUniqueInputSlotForUsb}):
     * <ol>
     *   <li>Exact MAC match when the platform exposes the Bluetooth address (Android 14+).</li>
     *   <li>Unique normalized name match (1 candidate and 1 unmatched BT HID device with that name).</li>
     *   <li>Unique protocol-family name match (1 unmatched candidate of that protocol and 1 unmatched BT HID device).</li>
     *   <li>Final single-device fallback when only 1 unmatched candidate and 1 unmatched BT HID device remain.</li>
     * </ol>
     */
    @SuppressLint("MissingPermission")
    static Map<ControllerHandler.BtHidSlotCandidate, BluetoothDevice> matchCandidates(
            List<ControllerHandler.BtHidSlotCandidate> candidates,
            List<BluetoothDevice> connectedHid) {
        Map<ControllerHandler.BtHidSlotCandidate, BluetoothDevice> assigned = new LinkedHashMap<>();
        if (candidates == null || candidates.isEmpty() || connectedHid == null || connectedHid.isEmpty()) {
            return assigned;
        }
        Set<String> usedAddresses = new HashSet<>();
        List<ControllerHandler.BtHidSlotCandidate> remaining = new ArrayList<>();

        // Pass 1: exact Bluetooth MAC match (works for multiple identical controllers on Android 14+).
        for (ControllerHandler.BtHidSlotCandidate candidate : candidates) {
            String candidateMac = BluetoothHidRumbleReports.extractMac(candidate.deviceDetails);
            if (candidateMac == null) {
                candidateMac = BluetoothHidRumbleReports.extractMac(candidate.descriptor);
            }
            BluetoothDevice exact = null;
            if (candidateMac != null) {
                for (BluetoothDevice d : connectedHid) {
                    String a = d.getAddress();
                    if (a != null && a.equalsIgnoreCase(candidateMac)
                            && !usedAddresses.contains(a.toUpperCase(Locale.US))) {
                        exact = d;
                        break;
                    }
                }
            }
            if (exact != null) {
                assigned.put(candidate, exact);
                usedAddresses.add(exact.getAddress().toUpperCase(Locale.US));
            } else {
                remaining.add(candidate);
            }
        }

        // Pass 2: unique normalized name match (refuses to guess when two identical-name pads lack MACs).
        List<ControllerHandler.BtHidSlotCandidate> afterName = new ArrayList<>();
        for (ControllerHandler.BtHidSlotCandidate candidate : remaining) {
            String normName = BluetoothHidRumbleReports.normalizePadName(candidate.name);
            if (normName.isEmpty()) {
                afterName.add(candidate);
                continue;
            }
            int sameNameCandidates = 0;
            for (ControllerHandler.BtHidSlotCandidate other : remaining) {
                if (normName.equalsIgnoreCase(BluetoothHidRumbleReports.normalizePadName(other.name))) {
                    sameNameCandidates++;
                }
            }
            List<BluetoothDevice> matchingDevices = new ArrayList<>();
            for (BluetoothDevice d : connectedHid) {
                String a = d.getAddress();
                if (a == null || usedAddresses.contains(a.toUpperCase(Locale.US))) {
                    continue;
                }
                if (normName.equalsIgnoreCase(BluetoothHidRumbleReports.normalizePadName(d.getName()))) {
                    matchingDevices.add(d);
                }
            }
            if (sameNameCandidates == 1 && matchingDevices.size() == 1) {
                BluetoothDevice hit = matchingDevices.get(0);
                assigned.put(candidate, hit);
                usedAddresses.add(hit.getAddress().toUpperCase(Locale.US));
            } else {
                afterName.add(candidate);
            }
        }

        // Pass 3: unique protocol-family name match.
        List<ControllerHandler.BtHidSlotCandidate> afterFamily = new ArrayList<>();
        for (ControllerHandler.BtHidSlotCandidate candidate : afterName) {
            BluetoothHidRumbleReports.Protocol proto =
                    BluetoothHidRumbleReports.protocolFor(candidate.vendorId, candidate.productId);
            if (proto == null) {
                continue;
            }
            int sameProtoCandidates = 0;
            for (ControllerHandler.BtHidSlotCandidate other : afterName) {
                if (BluetoothHidRumbleReports.protocolFor(other.vendorId, other.productId) == proto) {
                    sameProtoCandidates++;
                }
            }
            List<BluetoothDevice> familyDevices = new ArrayList<>();
            for (BluetoothDevice d : connectedHid) {
                String a = d.getAddress();
                if (a == null || usedAddresses.contains(a.toUpperCase(Locale.US))) {
                    continue;
                }
                if (BluetoothHidRumbleReports.nameMatchesProtocolFamily(d.getName(), proto)) {
                    familyDevices.add(d);
                }
            }
            if (sameProtoCandidates == 1 && familyDevices.size() == 1) {
                BluetoothDevice hit = familyDevices.get(0);
                assigned.put(candidate, hit);
                usedAddresses.add(hit.getAddress().toUpperCase(Locale.US));
            } else {
                afterFamily.add(candidate);
            }
        }

        // Pass 4: single unmatched candidate + single unmatched BT HID device.
        if (afterFamily.size() == 1) {
            List<BluetoothDevice> unmatchedDevices = new ArrayList<>();
            for (BluetoothDevice d : connectedHid) {
                String a = d.getAddress();
                if (a != null && !usedAddresses.contains(a.toUpperCase(Locale.US))) {
                    unmatchedDevices.add(d);
                }
            }
            if (unmatchedDevices.size() == 1) {
                assigned.put(afterFamily.get(0), unmatchedDevices.get(0));
            }
        }
        return assigned;
    }

    @SuppressLint("PrivateApi")
    static Map<SendForm, Method> discoverHidMethods(Class<?> proxyClass) {
        Map<SendForm, Method> found = new LinkedHashMap<>();
        List<Class<?>> classes = new ArrayList<>();
        if (proxyClass != null) {
            classes.add(proxyClass);
        }
        try {
            Class<?> hid = Class.forName("android.bluetooth.BluetoothHidHost");
            if (hid != proxyClass) {
                classes.add(hid);
            }
        } catch (Throwable ignored) {
        }

        for (Class<?> start : classes) {
            for (Class<?> c = start; c != null; c = c.getSuperclass()) {
                List<?> declared = BluetoothHidMethodLookup.getDeclaredMethods(c);
                for (Object item : declared) {
                    if (!(item instanceof Method)) {
                        continue;
                    }
                    Method m = (Method) item;
                    SendForm form = classifyMethod(m);
                    if (form != null && !found.containsKey(form)) {
                        try {
                            m.setAccessible(true);
                        } catch (RuntimeException ignored) {
                        }
                        found.put(form, m);
                    }
                }
            }
        }
        return found;
    }

    static SendForm classifyMethod(Method m) {
        Class<?>[] params = m.getParameterTypes();
        if (params.length < 2 || !BluetoothDevice.class.isAssignableFrom(params[0])) {
            return null;
        }
        String name = m.getName();
        if ("sendData".equals(name) && params.length == 2) {
            if (params[1] == byte[].class) return SendForm.SEND_DATA_BYTES;
            if (params[1] == String.class) return SendForm.SEND_DATA_HEX;
        } else if ("setReport".equals(name) && params.length == 3 && isReportType(params[1])) {
            if (params[2] == byte[].class) return SendForm.SET_REPORT_BYTES;
            if (params[2] == String.class) return SendForm.SET_REPORT_HEX;
        }
        return null;
    }

    private static boolean isReportType(Class<?> type) {
        return type == byte.class || type == Byte.class || type == int.class || type == Integer.class;
    }

    private static Object reportTypeArg(Method m) {
        Class<?> type = m.getParameterTypes()[1];
        if (type == byte.class || type == Byte.class) {
            return Byte.valueOf((byte) REPORT_TYPE_OUTPUT);
        }
        return Integer.valueOf(REPORT_TYPE_OUTPUT);
    }

    static SendForm invokeFirstWorking(
            Map<SendForm, Method> methods,
            SendForm preferred,
            Object proxy,
            BluetoothDevice device,
            byte[] report) {
        if (proxy == null || device == null || methods == null || methods.isEmpty()) {
            return null;
        }
        if (preferred != null && invokeForm(methods.get(preferred), preferred, proxy, device, report)) {
            return preferred;
        }
        for (SendForm form : SEND_ORDER) {
            if (form == preferred) {
                continue;
            }
            if (invokeForm(methods.get(form), form, proxy, device, report)) {
                return form;
            }
        }
        return null;
    }

    private static boolean invokeForm(
            Method m, SendForm form, Object proxy, BluetoothDevice device, byte[] report) {
        if (m == null) {
            return false;
        }
        try {
            Object result;
            switch (form) {
                case SEND_DATA_BYTES:
                    result = m.invoke(proxy, device, report);
                    break;
                case SEND_DATA_HEX:
                    result = m.invoke(proxy, device, BluetoothHidRumbleReports.toHex(report));
                    break;
                case SET_REPORT_BYTES:
                    result = m.invoke(proxy, device, reportTypeArg(m), report);
                    break;
                case SET_REPORT_HEX:
                    result = m.invoke(proxy, device, reportTypeArg(m), BluetoothHidRumbleReports.toHex(report));
                    break;
                default:
                    return false;
            }
            return Boolean.TRUE.equals(result);
        } catch (Throwable t) {
            Throwable cause = t.getCause() != null ? t.getCause() : t;
            LimeLog.warning("BtHidRumble: " + form + " failed: "
                    + cause.getClass().getSimpleName() + ": " + cause.getMessage());
            return false;
        }
    }

    private boolean sendHidReport(BluetoothDevice device, byte[] report) {
        BluetoothProfile proxy = hidHostProxy;
        if (proxy == null || device == null || !hasPermission(appContext)) {
            return false;
        }
        Map<SendForm, Method> snapshot;
        synchronized (hidMethods) {
            if (hidMethods.isEmpty()) {
                return false;
            }
            snapshot = new LinkedHashMap<>(hidMethods);
        }
        SendForm previous = workingForm;
        SendForm used = invokeFirstWorking(snapshot, previous, proxy, device, report);
        if (used != null) {
            if (used != previous) {
                workingForm = used;
                LimeLog.info("BtHidRumble: selected transport form=" + used);
            }
            return true;
        }
        return false;
    }

    private final class BtHidRumbleSink implements UsbRumbleSink {
        private final BluetoothDevice device;
        private final BluetoothHidRumbleReports.Protocol protocol;
        private final Object motorLock = new Object();
        private int pendingLeft;
        private int pendingRight;
        private int lastSentLeft = -1;
        private int lastSentRight = -1;
        private int ledR = BluetoothHidRumbleReports.DEFAULT_DS4_LED_R;
        private int ledG = BluetoothHidRumbleReports.DEFAULT_DS4_LED_G;
        private int ledB = BluetoothHidRumbleReports.DEFAULT_DS4_LED_B;
        private int outputSeq;
        private long lastSendUptimeMs;
        private boolean flushScheduled;
        private volatile boolean sinkStopped;

        private final Runnable flushRunnable = this::flushOnWorker;

        BtHidRumbleSink(BluetoothDevice device, BluetoothHidRumbleReports.Protocol protocol) {
            this.device = device;
            this.protocol = protocol;
        }

        @Override
        public void setLed(byte r, byte g, byte b) {
            setLedColor(r & 0xFF, g & 0xFF, b & 0xFF);
        }

        void setLedColor(int r, int g, int b) {
            synchronized (motorLock) {
                ledR = r;
                ledG = g;
                ledB = b;
            }
        }

        @Override
        public void rumble(short lowFreqMotor, short highFreqMotor) {
            if (sinkStopped || stopped) {
                return;
            }
            int left = BluetoothHidRumbleReports.scaleMotor(lowFreqMotor);
            int right = BluetoothHidRumbleReports.scaleMotor(highFreqMotor);
            boolean immediateStop = (left == 0 && right == 0);

            Handler h;
            synchronized (stateLock) {
                h = workerHandler;
            }
            if (h == null) {
                return;
            }

            long delayMs;
            synchronized (motorLock) {
                pendingLeft = left;
                pendingRight = right;
                if (immediateStop) {
                    if (lastSentLeft == 0 && lastSentRight == 0 && !flushScheduled) {
                        return;
                    }
                    h.removeCallbacks(flushRunnable);
                    flushScheduled = true;
                    delayMs = 0L;
                } else {
                    if (left == lastSentLeft && right == lastSentRight && !flushScheduled) {
                        return;
                    }
                    if (flushScheduled) {
                        return;
                    }
                    long elapsed = SystemClock.uptimeMillis() - lastSendUptimeMs;
                    delayMs = elapsed >= MIN_REPORT_INTERVAL_MS ? 0L : (MIN_REPORT_INTERVAL_MS - elapsed);
                    flushScheduled = true;
                }
            }
            if (delayMs == 0L) {
                h.post(flushRunnable);
            } else {
                h.postDelayed(flushRunnable, delayMs);
            }
        }

        private void flushOnWorker() {
            int left;
            int right;
            int r;
            int g;
            int b;
            int seq;
            synchronized (motorLock) {
                flushScheduled = false;
                if (sinkStopped) {
                    return;
                }
                left = pendingLeft;
                right = pendingRight;
                if (left == lastSentLeft && right == lastSentRight) {
                    return;
                }
                lastSentLeft = left;
                lastSentRight = right;
                r = ledR;
                g = ledG;
                b = ledB;
                seq = outputSeq++;
                lastSendUptimeMs = SystemClock.uptimeMillis();
            }
            byte[] report = BluetoothHidRumbleReports.buildReport(protocol, left, right, seq, r, g, b);
            sendHidReport(device, report);
        }

        @Override
        public void stop() {
            Handler h;
            synchronized (stateLock) {
                h = workerHandler;
            }
            stopNow(h);
        }

        void stopNow(Handler h) {
            sinkStopped = true;
            synchronized (motorLock) {
                pendingLeft = 0;
                pendingRight = 0;
                flushScheduled = false;
            }
            if (h == null) {
                return;
            }
            h.removeCallbacks(flushRunnable);
            if (Looper.myLooper() == h.getLooper()) {
                sendZeroReport();
                return;
            }
            CountDownLatch done = new CountDownLatch(1);
            if (h.post(() -> {
                try {
                    sendZeroReport();
                } finally {
                    done.countDown();
                }
            })) {
                try {
                    done.await(250L, TimeUnit.MILLISECONDS);
                } catch (InterruptedException e) {
                    Thread.currentThread().interrupt();
                }
            }
        }

        private void sendZeroReport() {
            int r;
            int g;
            int b;
            int seq;
            synchronized (motorLock) {
                if (lastSentLeft == 0 && lastSentRight == 0) {
                    return;
                }
                lastSentLeft = 0;
                lastSentRight = 0;
                r = ledR;
                g = ledG;
                b = ledB;
                seq = outputSeq++;
            }
            sendHidReport(device, BluetoothHidRumbleReports.buildReport(protocol, 0, 0, seq, r, g, b));
        }
    }
}

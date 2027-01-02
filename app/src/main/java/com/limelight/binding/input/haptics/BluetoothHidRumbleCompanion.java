/**
 * Output-only Bluetooth HID rumble companion for Android-owned Bluetooth controllers whose kernel
 * offers no Android {@link VibratorManager} / {@link Vibrator} motors (for example Android 13
 * vendor kernels without {@code CONFIG_SONY_FF} / {@code CONFIG_HID_PLAYSTATION} or Android TVs
 * without Bluetooth gamepad vibrators).
 *
 * <p>Activates only on GitHub builds ({@link BuildConfig#BLUETOOTH_HID_RUMBLE}) on Android 12+
 * when an assigned external non-USB Bluetooth controller has zero Android vibrators, so devices
 * with working native kernel force feedback (including Android 14 TVs paced by
 * {@code InputRumbleThrottle}) and USB / GameSir companions are untouched and never double-vibrate.
 *
 * <p>The {@code BluetoothHidHost} proxy discovery and four-form {@code sendData}/{@code setReport}
 * dispatch follow Moonlight V+ ({@code AndroidBluetoothHidHostTransport.kt}, qiin2333, GPL-3.0)
 * and Starwire ({@code BluetoothHidHostLink.java} / {@code SendForm.java}, SicarioGaming, GPL-3.0).
 * Xbox and 8BitDo commands and 20 ms pacing are ported from {@code pabragin/moonlight-tcl} commit
 * {@code 441c630} (Pavel Bragin; 8BitDo Ultimate 2.4G by antoniskoutsouras, GPL-3.0).
 */
package com.limelight.binding.input.haptics;

import android.Manifest;
import android.annotation.SuppressLint;
import android.bluetooth.BluetoothAdapter;
import android.bluetooth.BluetoothClass;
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
import android.view.InputDevice;

import com.limelight.BuildConfig;
import com.limelight.LimeLog;
import com.limelight.binding.input.ControllerHandler;
import com.limelight.binding.input.PadRumbleRoute;

import java.lang.reflect.Method;
import java.util.ArrayList;
import java.util.Collections;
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
    static final int MAX_SEND_FAILURES = 3;
    static final long DEVICE_LOOKUP_RETRY_MS = 500L;
    static final int MAX_DEVICE_LOOKUP_RETRIES = 8;
    static final long SERVICE_CONNECT_TIMEOUT_MS = 5_000L;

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

    /** Transport seam shared by {@link BluetoothHidRumbleCompanion}, {@link BluetoothRumbleTest} and tests. */
    interface HidHostTransport {
        interface Listener {
            void onConnected();
            void onDisconnected();
        }

        void open(Listener listener);
        boolean isConnected();
        List<BluetoothDevice> connectedDevices();
        boolean send(BluetoothDevice device, byte[] report);
        void close();
    }

    /** Real Android {@code BluetoothHidHost} profile proxy transport using four-form hidden method dispatch. */
    static final class AndroidHidHostTransport implements HidHostTransport {
        private final Context appContext;
        private final BluetoothAdapter btAdapter;
        private final Object lock = new Object();
        private final Map<SendForm, Method> hidMethods = new LinkedHashMap<>();
        private volatile BluetoothProfile hidHostProxy;
        private volatile SendForm workingForm;
        private boolean opened;
        private boolean closed;

        AndroidHidHostTransport(Context context) {
            this.appContext = context.getApplicationContext();
            BluetoothManager bm = (BluetoothManager) appContext.getSystemService(Context.BLUETOOTH_SERVICE);
            this.btAdapter = bm != null ? bm.getAdapter() : null;
        }

        @Override
        @SuppressLint("MissingPermission")
        public void open(Listener listener) {
            boolean noAdapter = false;
            synchronized (lock) {
                if (opened || closed) {
                    return;
                }
                opened = true;
                if (btAdapter == null) {
                    noAdapter = true;
                }
            }
            if (noAdapter) {
                LimeLog.info("BtHidRumble: BluetoothAdapter unavailable");
                if (listener != null) {
                    listener.onDisconnected();
                }
                return;
            }
            BluetoothHidMethodLookup.prepareBluetoothExemptions();
            try {
                boolean requested = btAdapter.getProfileProxy(appContext, new BluetoothProfile.ServiceListener() {
                    @Override
                    public void onServiceConnected(int profile, BluetoothProfile proxy) {
                        if (profile != HID_HOST_PROFILE) {
                            return;
                        }
                        Thread binder = new Thread(() -> bindProxy(proxy, listener), "BtHidHostBind");
                        binder.setDaemon(true);
                        binder.start();
                    }

                    @Override
                    public void onServiceDisconnected(int profile) {
                        if (profile != HID_HOST_PROFILE) {
                            return;
                        }
                        synchronized (lock) {
                            hidHostProxy = null;
                            workingForm = null;
                        }
                        LimeLog.warning("BtHidRumble: BluetoothHidHost disconnected");
                        if (listener != null) {
                            listener.onDisconnected();
                        }
                    }
                }, HID_HOST_PROFILE);
                if (!requested) {
                    LimeLog.info("BtHidRumble: getProfileProxy(HID_HOST) returned false");
                    if (listener != null) {
                        listener.onDisconnected();
                    }
                }
            } catch (RuntimeException e) {
                LimeLog.warning("BtHidRumble: getProfileProxy failed: " + e);
                if (listener != null) {
                    listener.onDisconnected();
                }
            }
        }

        private void bindProxy(BluetoothProfile proxy, Listener listener) {
            if (proxy == null) {
                if (listener != null) {
                    listener.onDisconnected();
                }
                return;
            }
            Map<SendForm, Method> discovered;
            try {
                discovered = discoverHidMethods(proxy.getClass());
            } catch (Throwable t) {
                LimeLog.warning("BtHidRumble: failed to inspect BluetoothHidHost proxy: " + t);
                closeProxyQuietly(proxy);
                if (listener != null) {
                    listener.onDisconnected();
                }
                return;
            }
            boolean alreadyClosed;
            synchronized (lock) {
                alreadyClosed = closed;
                if (!alreadyClosed) {
                    hidMethods.clear();
                    hidMethods.putAll(discovered);
                    hidHostProxy = proxy;
                }
            }
            if (alreadyClosed) {
                closeProxyQuietly(proxy);
                return;
            }
            if (discovered.isEmpty()) {
                LimeLog.info("BtHidRumble: BluetoothHidHost connected without usable output methods");
                if (listener != null) {
                    listener.onDisconnected();
                }
                return;
            }
            LimeLog.info("BtHidRumble: connected to BluetoothHidHost, methods=" + discovered.keySet());
            if (listener != null) {
                listener.onConnected();
            }
        }

        @Override
        public boolean isConnected() {
            synchronized (lock) {
                return !closed && hidHostProxy != null && !hidMethods.isEmpty();
            }
        }

        @Override
        @SuppressLint("MissingPermission")
        public List<BluetoothDevice> connectedDevices() {
            BluetoothProfile proxy = hidHostProxy;
            if (proxy == null || !hasPermission(appContext)) {
                return Collections.emptyList();
            }
            try {
                List<BluetoothDevice> connected = proxy.getConnectedDevices();
                return connected != null ? connected : Collections.emptyList();
            } catch (RuntimeException e) {
                LimeLog.warning("BtHidRumble: getConnectedDevices failed: " + e);
                return Collections.emptyList();
            }
        }

        @Override
        public boolean send(BluetoothDevice device, byte[] report) {
            BluetoothProfile proxy = hidHostProxy;
            if (proxy == null || device == null || report == null || !hasPermission(appContext)) {
                return false;
            }
            Map<SendForm, Method> snapshot;
            synchronized (lock) {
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

        @Override
        public void close() {
            BluetoothProfile proxyToClose;
            synchronized (lock) {
                if (closed) {
                    return;
                }
                closed = true;
                proxyToClose = hidHostProxy;
                hidHostProxy = null;
                workingForm = null;
                hidMethods.clear();
            }
            closeProxyQuietly(proxyToClose);
        }

        private void closeProxyQuietly(BluetoothProfile proxy) {
            if (proxy != null && btAdapter != null) {
                try {
                    btAdapter.closeProfileProxy(HID_HOST_PROFILE, proxy);
                } catch (RuntimeException ignored) {
                }
            }
        }
    }

    private static final class ActiveBinding {
        final short slot;
        final int deviceId;
        final BtHidRumbleSink sink;

        ActiveBinding(short slot, int deviceId, BtHidRumbleSink sink) {
            this.slot = slot;
            this.deviceId = deviceId;
            this.sink = sink;
        }
    }

    private final Context appContext;
    private final ControllerHandler controllerHandler;
    private final InputManager inputManager;
    private final HidHostTransport transport;
    private final boolean checkPermission;
    private final long lookupRetryMs;
    private final long connectTimeoutMs;
    private final Handler mainHandler = new Handler(Looper.getMainLooper());
    private final Object stateLock = new Object();

    private final Map<String, ActiveBinding> activeBindings = new HashMap<>();

    private HandlerThread workerThread;
    private Handler workerHandler;
    private int lookupRetriesRemaining;
    private volatile boolean serviceUnavailable;
    private volatile boolean stopped;
    private boolean started;

    private final Runnable slotTopologyListener = this::scheduleRefreshResetRetries;
    private final InputManager.InputDeviceListener inputDeviceListener =
            new InputManager.InputDeviceListener() {
                @Override public void onInputDeviceAdded(int deviceId) { scheduleRefreshResetRetries(); }
                @Override public void onInputDeviceRemoved(int deviceId) { scheduleRefreshResetRetries(); }
                @Override public void onInputDeviceChanged(int deviceId) { scheduleRefreshResetRetries(); }
            };

    public BluetoothHidRumbleCompanion(Context context, ControllerHandler controllerHandler) {
        this(context, controllerHandler, new AndroidHidHostTransport(context), true,
                DEVICE_LOOKUP_RETRY_MS, SERVICE_CONNECT_TIMEOUT_MS);
    }

    /** Test constructor allowing a deterministic fake {@link HidHostTransport}. */
    BluetoothHidRumbleCompanion(
            Context context,
            ControllerHandler controllerHandler,
            HidHostTransport transport,
            boolean checkPermission,
            long lookupRetryMs) {
        this(context, controllerHandler, transport, checkPermission, lookupRetryMs, SERVICE_CONNECT_TIMEOUT_MS);
    }

    BluetoothHidRumbleCompanion(
            Context context,
            ControllerHandler controllerHandler,
            HidHostTransport transport,
            boolean checkPermission,
            long lookupRetryMs,
            long connectTimeoutMs) {
        this.appContext = context.getApplicationContext();
        this.controllerHandler = controllerHandler;
        this.inputManager = (InputManager) appContext.getSystemService(Context.INPUT_SERVICE);
        this.transport = transport;
        this.checkPermission = checkPermission;
        this.lookupRetryMs = lookupRetryMs;
        this.connectTimeoutMs = connectTimeoutMs;
    }

    public static boolean isBuildSupported() {
        return BuildConfig.BLUETOOTH_HID_RUMBLE
                && Build.VERSION.SDK_INT >= Build.VERSION_CODES.S
                && BluetoothHidMethodLookup.isSupported();
    }

    public static boolean hasPermission(Context context) {
        return isBuildSupported()
                && context != null
                && context.checkSelfPermission(Manifest.permission.BLUETOOTH_CONNECT)
                == PackageManager.PERMISSION_GRANTED;
    }

    /** Returns true when {@code sink} was created by this Bluetooth HID fallback rather than a USB companion. */
    public static boolean isBluetoothHidSink(UsbRumbleSink sink) {
        return sink instanceof BtHidRumbleSink;
    }

    /** True when an attached external non-USB gamepad matches a supported BT protocol and has no kernel vibrators. */
    public static boolean hasVibrationlessSupportedBtGamepad(Context context) {
        if (!isBuildSupported()) {
            return false;
        }
        for (int id : InputDevice.getDeviceIds()) {
            InputDevice device = InputDevice.getDevice(id);
            if (device == null) {
                continue;
            }
            int sources = device.getSources();
            boolean isPad = (sources & InputDevice.SOURCE_GAMEPAD) == InputDevice.SOURCE_GAMEPAD
                    || (sources & InputDevice.SOURCE_JOYSTICK) == InputDevice.SOURCE_JOYSTICK;
            if (!isPad) {
                continue;
            }
            if ((!PadRumbleRoute.androidVibrates(device)
                    || com.limelight.binding.input.InputRumbleThrottle.isAndroid14Tv(context))
                    && PadRumbleRoute.isBluetoothFallbackCandidate(context, device)) {
                return true;
            }
        }
        return false;
    }

    public void start() {
        if (checkPermission && (!isBuildSupported() || !hasPermission(appContext))) {
            return;
        }
        Handler h;
        synchronized (stateLock) {
            if (started || stopped) {
                return;
            }
            started = true;
            serviceUnavailable = false;
            lookupRetriesRemaining = MAX_DEVICE_LOOKUP_RETRIES;
            workerThread = new HandlerThread("BtHidRumble");
            workerThread.setDaemon(true);
            workerThread.start();
            workerHandler = new Handler(workerThread.getLooper());
            h = workerHandler;
        }

        if (inputManager != null) {
            inputManager.registerInputDeviceListener(inputDeviceListener, mainHandler);
        }
        if (controllerHandler != null) {
            controllerHandler.addSlotTopologyListener(slotTopologyListener);
        }

        h.postDelayed(serviceConnectTimeoutRunnable, connectTimeoutMs);

        transport.open(new HidHostTransport.Listener() {
            @Override
            public void onConnected() {
                serviceUnavailable = false;
                scheduleRefreshResetRetries();
            }

            @Override
            public void onDisconnected() {
                scheduleDisconnect();
            }
        });
    }

    public void stop() {
        List<ActiveBinding> toStop;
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
            lookupRetriesRemaining = 0;
            toStop = new ArrayList<>(activeBindings.values());
            activeBindings.clear();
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

        if (h != null) {
            h.removeCallbacks(refreshRunnable);
            h.removeCallbacks(disconnectRunnable);
            h.removeCallbacks(serviceConnectTimeoutRunnable);
        }

        // Send synchronous zero reports while the BluetoothHidHost proxy is still open.
        for (ActiveBinding binding : toStop) {
            if (controllerHandler != null) {
                controllerHandler.unregisterCompanionRumbleSink(binding.slot, binding.sink);
            }
            binding.sink.stopNow(h);
        }

        transport.close();
        if (t != null) {
            t.quitSafely();
        }
    }

    /** Test seam: returns the companion's worker Looper while started, or null. */
    Looper workerLooperForTest() {
        synchronized (stateLock) {
            return workerThread != null ? workerThread.getLooper() : null;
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

    private void scheduleRefreshResetRetries() {
        Handler h;
        synchronized (stateLock) {
            if (stopped || !started || workerHandler == null) {
                return;
            }
            lookupRetriesRemaining = MAX_DEVICE_LOOKUP_RETRIES;
            h = workerHandler;
        }
        if (transport.isConnected()) {
            serviceUnavailable = false;
            h.removeCallbacks(serviceConnectTimeoutRunnable);
        }
        h.removeCallbacks(refreshRunnable);
        h.post(refreshRunnable);
    }

    private void scheduleDisconnect() {
        serviceUnavailable = true;
        Handler h;
        synchronized (stateLock) {
            if (stopped || !started || workerHandler == null) {
                return;
            }
            h = workerHandler;
        }
        h.removeCallbacks(refreshRunnable);
        h.removeCallbacks(serviceConnectTimeoutRunnable);
        h.post(disconnectRunnable);
    }

    private final Runnable refreshRunnable = this::refreshOnWorker;
    private final Runnable disconnectRunnable = this::handleDisconnectOnWorker;
    private final Runnable serviceConnectTimeoutRunnable = this::handleServiceConnectTimeoutOnWorker;

    private void handleServiceConnectTimeoutOnWorker() {
        if (stopped || transport.isConnected()) {
            return;
        }
        serviceUnavailable = true;
        fallbackWaitingControllersToAndroid();
    }

    private void fallbackWaitingControllersToAndroid() {
        if (stopped || controllerHandler == null) {
            return;
        }
        List<ControllerHandler.BtHidSlotCandidate> candidates = new ArrayList<>();
        controllerHandler.collectVibrationlessBtHidSlots(candidates);
        Set<Integer> boundDeviceIds = new HashSet<>();
        synchronized (stateLock) {
            for (ActiveBinding binding : activeBindings.values()) {
                boundDeviceIds.add(binding.deviceId);
            }
        }
        for (ControllerHandler.BtHidSlotCandidate candidate : candidates) {
            if (!boundDeviceIds.contains(candidate.deviceId)) {
                controllerHandler.fallbackToAndroidRumble(candidate.deviceId, true);
            }
        }
    }

    private void handleDisconnectOnWorker() {
        List<ActiveBinding> lost;
        synchronized (stateLock) {
            if (stopped) {
                return;
            }
            lost = new ArrayList<>(activeBindings.values());
            activeBindings.clear();
        }
        for (ActiveBinding binding : lost) {
            binding.sink.markDetached();
            if (controllerHandler != null) {
                controllerHandler.reportBluetoothRumbleRoute(binding.deviceId, "bt-hid-lost");
                controllerHandler.unregisterCompanionRumbleSink(binding.slot, binding.sink);
                controllerHandler.fallbackToAndroidRumble(binding.deviceId, false);
            }
            LimeLog.info("BtHidRumble: detached slot " + binding.slot + " after BluetoothHidHost disconnect");
        }
        fallbackWaitingControllersToAndroid();
    }

    private void onSinkFailed(String address, int deviceId, BtHidRumbleSink failedSink) {
        ActiveBinding removed = null;
        synchronized (stateLock) {
            ActiveBinding current = activeBindings.get(address);
            if (current != null && current.sink == failedSink) {
                removed = activeBindings.remove(address);
            }
        }
        if (removed != null) {
            removed.sink.markDetached();
            if (controllerHandler != null) {
                controllerHandler.reportBluetoothRumbleRoute(removed.deviceId, "bt-hid-lost");
                controllerHandler.unregisterCompanionRumbleSink(removed.slot, removed.sink);
                controllerHandler.fallbackToAndroidRumble(removed.deviceId, false);
            }
            LimeLog.warning("Controller rumble: " + failedSink.protocol
                    + " takes no more commands over Bluetooth");
        }
    }

    private void refreshOnWorker() {
        if (stopped || controllerHandler == null || !controllerHandler.isRumbleAllowed()) {
            return;
        }
        if (checkPermission && !hasPermission(appContext)) {
            return;
        }
        if (!transport.isConnected()) {
            if (serviceUnavailable) {
                fallbackWaitingControllersToAndroid();
            }
            return;
        }

        List<ControllerHandler.BtHidSlotCandidate> candidates = new ArrayList<>();
        controllerHandler.collectVibrationlessBtHidSlots(candidates);

        List<BluetoothDevice> connectedHid = transport.connectedDevices();
        if (connectedHid == null) {
            connectedHid = Collections.emptyList();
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
                    existing.sink.deviceId = candidate.deviceId;
                    synchronized (stateLock) {
                        if (!stopped) {
                            activeBindings.put(address, new ActiveBinding(
                                    candidate.controllerNumber, candidate.deviceId, existing.sink));
                        }
                    }
                    if (controllerHandler.registerBluetoothRumbleSink(candidate.controllerNumber, existing.sink)) {
                        controllerHandler.directBluetoothAttached(candidate.deviceId);
                        controllerHandler.reportBluetoothRumbleRoute(candidate.deviceId, "bt-hid");
                        LimeLog.info("BtHidRumble: rebound " + protocol + " controller to slot " + candidate.controllerNumber);
                    } else {
                        synchronized (stateLock) {
                            activeBindings.remove(address);
                        }
                        existing.sink.stop();
                    }
                } else if (existing.deviceId != candidate.deviceId) {
                    existing.sink.deviceId = candidate.deviceId;
                    synchronized (stateLock) {
                        if (!stopped) {
                            activeBindings.put(address, new ActiveBinding(
                                    candidate.controllerNumber, candidate.deviceId, existing.sink));
                        }
                    }
                    controllerHandler.directBluetoothAttached(candidate.deviceId);
                    controllerHandler.reportBluetoothRumbleRoute(candidate.deviceId, "bt-hid");
                }
                continue;
            }

            BtHidRumbleSink sink = new BtHidRumbleSink(address, candidate.deviceId, btDevice, protocol);
            synchronized (stateLock) {
                if (stopped) {
                    return;
                }
                activeBindings.put(address, new ActiveBinding(candidate.controllerNumber, candidate.deviceId, sink));
            }
            if (controllerHandler.registerBluetoothRumbleSink(candidate.controllerNumber, sink)) {
                controllerHandler.directBluetoothAttached(candidate.deviceId);
                controllerHandler.reportBluetoothRumbleRoute(candidate.deviceId, "bt-hid");
                LimeLog.info("BtHidRumble: attached " + protocol + " fallback sink to slot " + candidate.controllerNumber);
            } else {
                synchronized (stateLock) {
                    activeBindings.remove(address);
                }
                sink.markDetached();
            }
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

        // Android may list a new InputDevice a moment before BluetoothHidHost reports it connected.
        if (assignments.size() < supportedCandidates.size()) {
            Handler h = null;
            synchronized (stateLock) {
                if (!stopped && started && workerHandler != null && lookupRetriesRemaining > 0) {
                    lookupRetriesRemaining--;
                    h = workerHandler;
                }
            }
            if (h != null) {
                h.removeCallbacks(refreshRunnable);
                h.postDelayed(refreshRunnable, lookupRetryMs);
            } else {
                for (ControllerHandler.BtHidSlotCandidate candidate : supportedCandidates) {
                    if (!assignments.containsKey(candidate)) {
                        controllerHandler.fallbackToAndroidRumble(candidate.deviceId, true);
                    }
                }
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
     *   <li>Final single-device fallback when only 1 unmatched candidate and 1 unmatched gamepad-compatible BT HID device remain.</li>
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
            String candidateMac = BluetoothHidRumbleReports.extractMac(candidate.bluetoothAddress);
            if (candidateMac == null) {
                candidateMac = BluetoothHidRumbleReports.extractMac(candidate.deviceDetails);
            }
            if (candidateMac == null) {
                candidateMac = BluetoothHidRumbleReports.extractMac(candidate.descriptor);
            }
            BluetoothDevice exact = null;
            if (candidateMac != null) {
                for (BluetoothDevice d : connectedHid) {
                    String a = d != null ? d.getAddress() : null;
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
                String a = d != null ? d.getAddress() : null;
                if (a == null || usedAddresses.contains(a.toUpperCase(Locale.US))) {
                    continue;
                }
                if (normName.equalsIgnoreCase(BluetoothHidRumbleReports.normalizePadName(safeDeviceName(d)))) {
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
                String a = d != null ? d.getAddress() : null;
                if (a == null || usedAddresses.contains(a.toUpperCase(Locale.US))) {
                    continue;
                }
                if (BluetoothHidRumbleReports.nameMatchesProtocolFamily(safeDeviceName(d), proto)) {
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

        // Pass 4: single unmatched candidate + single unmatched gamepad-compatible BT HID device.
        // Excludes known non-gamepad peripherals (TV remotes, keyboards, mice) when BluetoothClass says so.
        if (afterFamily.size() == 1) {
            List<BluetoothDevice> unmatchedDevices = new ArrayList<>();
            for (BluetoothDevice d : connectedHid) {
                String a = d != null ? d.getAddress() : null;
                if (a != null && !usedAddresses.contains(a.toUpperCase(Locale.US))
                        && isPossibleGamepadDevice(d)) {
                    unmatchedDevices.add(d);
                }
            }
            if (unmatchedDevices.size() == 1) {
                assigned.put(afterFamily.get(0), unmatchedDevices.get(0));
            }
        }
        return assigned;
    }

    @SuppressLint("MissingPermission")
    private static String safeDeviceName(BluetoothDevice device) {
        if (device == null) {
            return null;
        }
        try {
            return device.getName();
        } catch (RuntimeException e) {
            return null;
        }
    }

    /** Rejects Bluetooth devices whose CoD explicitly marks them as non-gamepad peripherals (TV remote, keyboard, mouse). */
    @SuppressLint("MissingPermission")
    static boolean isPossibleGamepadDevice(BluetoothDevice device) {
        if (device == null) {
            return false;
        }
        BluetoothClass btClass;
        try {
            btClass = device.getBluetoothClass();
        } catch (RuntimeException e) {
            return true;
        }
        if (btClass == null) {
            return true;
        }
        int major = btClass.getMajorDeviceClass();
        if (major == BluetoothClass.Device.Major.UNCATEGORIZED || major == BluetoothClass.Device.Major.MISC) {
            return true;
        }
        if (major != BluetoothClass.Device.Major.PERIPHERAL) {
            return false;
        }
        int devClass = btClass.getDeviceClass();
        int minor = devClass & 0xFF;
        int subtype = minor & 0x3C;
        if (subtype == 0x04 || subtype == 0x08) {
            // Joystick (0x04) or Gamepad (0x08).
            return true;
        }
        // Reject explicit remote control (0x0C), keyboard (0x40), pointing/mouse (0x80), or keyboard+mouse (0xC0).
        if (subtype == 0x0C || (minor & 0xC0) != 0) {
            return false;
        }
        return true;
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
            for (Class<?> c = start; c != null && c != Object.class; c = c.getSuperclass()) {
                List<?> declared = BluetoothHidMethodLookup.getDeclaredMethods(c);
                for (Object item : declared) {
                    if (!(item instanceof Method)) {
                        continue;
                    }
                    Method m = (Method) item;
                    SendForm form;
                    try {
                        form = classifyMethod(m);
                    } catch (Throwable ignored) {
                        continue;
                    }
                    if (form != null && !found.containsKey(form)) {
                        try {
                            m.setAccessible(true);
                        } catch (Throwable ignored) {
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

    private final class BtHidRumbleSink implements UsbRumbleSink {
        private final String address;
        volatile int deviceId;
        private final BluetoothDevice device;
        final BluetoothHidRumbleReports.Protocol protocol;
        private final Object motorLock = new Object();
        private short pendingLow;
        private short pendingHigh;
        private short pendingLeftTrigger;
        private short pendingRightTrigger;
        private short lastSentLow;
        private short lastSentHigh;
        private short lastSentLeftTrigger;
        private short lastSentRightTrigger;
        private boolean lastSendFailed;
        private boolean hasSentNonZero;
        private int consecutiveFailures;
        private int ledR = BluetoothHidRumbleReports.DEFAULT_DS4_LED_R;
        private int ledG = BluetoothHidRumbleReports.DEFAULT_DS4_LED_G;
        private int ledB = BluetoothHidRumbleReports.DEFAULT_DS4_LED_B;
        private int outputSeq;
        private long lastSendUptimeMs;
        private boolean flushScheduled;
        private volatile boolean sinkStopped;

        private final Runnable flushRunnable = this::flushOnWorker;

        BtHidRumbleSink(
                String address,
                int deviceId,
                BluetoothDevice device,
                BluetoothHidRumbleReports.Protocol protocol) {
            this.address = address;
            this.deviceId = deviceId;
            this.device = device;
            this.protocol = protocol;
        }

        @Override
        public boolean hasTriggerMotors() {
            return protocol.hasTriggerMotors();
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
            rumble(lowFreqMotor, highFreqMotor, (short) 0, (short) 0);
        }

        @Override
        public void rumble(short lowFreqMotor, short highFreqMotor, short leftTrigger, short rightTrigger) {
            if (sinkStopped || stopped) {
                return;
            }
            short lt = protocol.hasTriggerMotors() ? leftTrigger : 0;
            short rt = protocol.hasTriggerMotors() ? rightTrigger : 0;
            boolean immediateStop = (lowFreqMotor == 0 && highFreqMotor == 0 && lt == 0 && rt == 0);

            Handler h;
            synchronized (stateLock) {
                h = workerHandler;
            }
            if (h == null) {
                return;
            }

            long delayMs;
            synchronized (motorLock) {
                pendingLow = lowFreqMotor;
                pendingHigh = highFreqMotor;
                pendingLeftTrigger = lt;
                pendingRightTrigger = rt;
                if (immediateStop) {
                    if (!hasSentNonZero && !lastSendFailed && !flushScheduled) {
                        return;
                    }
                    h.removeCallbacks(flushRunnable);
                    flushScheduled = true;
                    delayMs = 0L;
                } else {
                    if (!lastSendFailed
                            && lowFreqMotor == lastSentLow
                            && highFreqMotor == lastSentHigh
                            && lt == lastSentLeftTrigger
                            && rt == lastSentRightTrigger
                            && !flushScheduled) {
                        return;
                    }
                    if (flushScheduled) {
                        return;
                    }
                    long elapsed = SystemClock.uptimeMillis() - lastSendUptimeMs;
                    long minInterval = protocol.minReportIntervalMs();
                    delayMs = elapsed >= minInterval ? 0L : (minInterval - elapsed);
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
            short low;
            short high;
            short lt;
            short rt;
            int r;
            int g;
            int b;
            int seq;
            synchronized (motorLock) {
                flushScheduled = false;
                if (sinkStopped) {
                    return;
                }
                low = pendingLow;
                high = pendingHigh;
                lt = pendingLeftTrigger;
                rt = pendingRightTrigger;
                if (!lastSendFailed
                        && low == lastSentLow
                        && high == lastSentHigh
                        && lt == lastSentLeftTrigger
                        && rt == lastSentRightTrigger) {
                    return;
                }
                r = ledR;
                g = ledG;
                b = ledB;
                seq = outputSeq++;
                lastSendUptimeMs = SystemClock.uptimeMillis();
                // Mark non-zero before releasing motorLock so a concurrent stop (pauseRumble or
                // stream teardown) arriving while transport.send() is in flight never drops its zero.
                if (low != 0 || high != 0 || lt != 0 || rt != 0) {
                    hasSentNonZero = true;
                }
            }
            byte[] report = BluetoothHidRumbleReports.buildReport(
                    protocol, low, high, lt, rt, seq, r, g, b);
            boolean ok = transport.send(device, report);
            boolean failedOut = false;
            synchronized (motorLock) {
                lastSendFailed = !ok;
                if (ok) {
                    consecutiveFailures = 0;
                    lastSentLow = low;
                    lastSentHigh = high;
                    lastSentLeftTrigger = lt;
                    lastSentRightTrigger = rt;
                    hasSentNonZero = (low != 0 || high != 0 || lt != 0 || rt != 0);
                } else {
                    consecutiveFailures++;
                    if (consecutiveFailures >= MAX_SEND_FAILURES && !sinkStopped) {
                        sinkStopped = true;
                        failedOut = true;
                    }
                }
            }
            if (failedOut) {
                onSinkFailed(address, deviceId, this);
            }
        }

        void markDetached() {
            sinkStopped = true;
            synchronized (motorLock) {
                pendingLow = 0;
                pendingHigh = 0;
                pendingLeftTrigger = 0;
                pendingRightTrigger = 0;
                flushScheduled = false;
            }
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
            boolean needsZero;
            synchronized (motorLock) {
                pendingLow = 0;
                pendingHigh = 0;
                pendingLeftTrigger = 0;
                pendingRightTrigger = 0;
                flushScheduled = false;
                needsZero = hasSentNonZero || lastSendFailed;
            }
            if (h == null) {
                return;
            }
            h.removeCallbacks(flushRunnable);
            if (!needsZero) {
                return;
            }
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
                if (!hasSentNonZero && !lastSendFailed) {
                    return;
                }
                lastSentLow = 0;
                lastSentHigh = 0;
                lastSentLeftTrigger = 0;
                lastSentRightTrigger = 0;
                hasSentNonZero = false;
                lastSendFailed = false;
                r = ledR;
                g = ledG;
                b = ledB;
                seq = outputSeq++;
            }
            transport.send(device, BluetoothHidRumbleReports.buildReport(
                    protocol, (short) 0, (short) 0, (short) 0, (short) 0, seq, r, g, b));
        }
    }
}

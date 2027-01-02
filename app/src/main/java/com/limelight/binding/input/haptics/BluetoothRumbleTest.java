/**
 * Controller-test and Controller Studio Bluetooth HID rumble driver sharing the single
 * {@link BluetoothHidRumbleCompanion} transport, protocol encoders and {@link PadRumbleRoute}.
 * Main thread, except where noted.
 */
package com.limelight.binding.input.haptics;

import android.bluetooth.BluetoothDevice;
import android.content.Context;
import android.os.Build;
import android.os.Handler;
import android.os.HandlerThread;
import android.os.Looper;
import android.os.VibratorManager;
import android.view.InputDevice;

import com.limelight.binding.input.ControllerHandler;
import com.limelight.binding.input.PadRumbleRoute;
import com.limelight.binding.input.RumblePolicy;

import java.util.Collections;
import java.util.List;
import java.util.Map;
import java.util.concurrent.CountDownLatch;
import java.util.concurrent.TimeUnit;
import java.util.function.Supplier;

public final class BluetoothRumbleTest {
    private final Context context;
    private final Runnable changed;
    private final Supplier<BluetoothHidRumbleCompanion.HidHostTransport> transportFactory;
    private final long lookupRetryMs;
    private final long connectTimeoutMs;
    private final Handler main = new Handler(Looper.getMainLooper());
    private final Runnable timeout = this::stop;

    private BluetoothHidRumbleCompanion.HidHostTransport transport;
    private HandlerThread workerThread;
    private Handler workerHandler;
    private InputDevice selectedDevice;
    private BluetoothHidRumbleReports.Protocol protocol;
    private volatile BluetoothDevice matchedBtDevice;
    private int deviceId = -1;
    private PadRumbleRoute.Way way = PadRumbleRoute.Way.NONE;
    private int lookupRetriesRemaining;
    private int outputSeq;
    private int consecutiveFailures;
    private boolean hasVibrated;
    private volatile boolean directFailed;
    private volatile boolean hardFailed;
    private volatile boolean closed;

    /** {@code changed} runs on the main thread when {@link #ready()} changes. */
    public BluetoothRumbleTest(Context context, Runnable changed) {
        this(context, changed, () -> new BluetoothHidRumbleCompanion.AndroidHidHostTransport(context),
                BluetoothHidRumbleCompanion.DEVICE_LOOKUP_RETRY_MS,
                BluetoothHidRumbleCompanion.SERVICE_CONNECT_TIMEOUT_MS);
    }

    /** Test constructor allowing a deterministic fake {@link BluetoothHidRumbleCompanion.HidHostTransport}. */
    BluetoothRumbleTest(
            Context context,
            Runnable changed,
            Supplier<BluetoothHidRumbleCompanion.HidHostTransport> transportFactory,
            long lookupRetryMs,
            long connectTimeoutMs) {
        this.context = context;
        this.changed = changed;
        this.transportFactory = transportFactory;
        this.lookupRetryMs = lookupRetryMs;
        this.connectTimeoutMs = connectTimeoutMs;
    }

    /** Turns to {@code device}, or away from any for null. The same device with the same route stays open. */
    public void select(InputDevice device) {
        PadRumbleRoute.Way next = device == null ? PadRumbleRoute.Way.NONE : PadRumbleRoute.of(context, device);
        if (device != null && device.getId() == deviceId && next == way) {
            return;
        }
        close();
        if (device == null) {
            return;
        }
        closed = false;
        directFailed = false;
        hardFailed = false;
        consecutiveFailures = 0;
        selectedDevice = device;
        deviceId = device.getId();
        way = next;
        protocol = BluetoothHidRumbleReports.protocolFor(device.getVendorId(), device.getProductId());

        if (way == PadRumbleRoute.Way.BLUETOOTH_NEEDS_PERMISSION) {
            ControllerHandler.recordRumbleRoute(device, PadRumbleRoute.androidVibrates(device)
                    ? androidRouteName(device) + ",bt-hid-no-permission"
                    : "bt-hid-no-permission");
            return;
        }
        if (way == PadRumbleRoute.Way.ANDROID) {
            ControllerHandler.recordRumbleRoute(device, androidRouteName(device));
            return;
        }
        if (way != PadRumbleRoute.Way.BLUETOOTH || protocol == null) {
            if (way == PadRumbleRoute.Way.NONE) {
                ControllerHandler.recordRumbleRoute(device, "none");
            }
            return;
        }
        ControllerHandler.recordRumbleRoute(device, "bt-hid-waiting");

        workerThread = new HandlerThread("BtHidRumbleTest");
        workerThread.setDaemon(true);
        workerThread.start();
        workerHandler = new Handler(workerThread.getLooper());
        lookupRetriesRemaining = BluetoothHidRumbleCompanion.MAX_DEVICE_LOOKUP_RETRIES;

        BluetoothHidRumbleCompanion.HidHostTransport t = transportFactory.get();
        transport = t;
        workerHandler.postDelayed(serviceConnectTimeoutRunnable, connectTimeoutMs);
        t.open(new BluetoothHidRumbleCompanion.HidHostTransport.Listener() {
            @Override
            public void onConnected() {
                Handler h = workerHandler;
                if (h != null) {
                    h.removeCallbacks(serviceConnectTimeoutRunnable);
                }
                if (!hardFailed) {
                    scheduleMatch();
                }
            }

            @Override
            public void onDisconnected() {
                Handler h = workerHandler;
                if (h != null) {
                    h.removeCallbacks(serviceConnectTimeoutRunnable);
                }
                boolean wasReady = matchedBtDevice != null;
                boolean wasDirect = way == PadRumbleRoute.Way.BLUETOOTH && !hardFailed;
                matchedBtDevice = null;
                if ((wasReady || wasDirect) && !closed) {
                    handleDirectFailure(device, !wasReady);
                }
            }
        });
    }

    private static String androidRouteName(InputDevice dev) {
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.S) {
            VibratorManager vm = dev.getVibratorManager();
            int[] ids = vm != null ? vm.getVibratorIds() : null;
            if (ids != null && ids.length >= 4) return "vm-quad";
            if (ids != null && ids.length == 1) return "vm-single";
            if (ids != null && ids.length > 0) return "vm-multi";
        }
        return "legacy-vibrator";
    }

    private void scheduleMatch() {
        Handler h = workerHandler;
        if (closed || h == null) {
            return;
        }
        h.removeCallbacks(matchRunnable);
        h.post(matchRunnable);
    }

    private final Runnable matchRunnable = this::matchOnWorker;
    private final Runnable serviceConnectTimeoutRunnable = this::handleServiceConnectTimeoutOnWorker;

    private void handleServiceConnectTimeoutOnWorker() {
        BluetoothHidRumbleCompanion.HidHostTransport t = transport;
        if (closed || hardFailed || matchedBtDevice != null || (t != null && t.isConnected())) {
            return;
        }
        handleDirectFailure(selectedDevice, true);
    }

    private void matchOnWorker() {
        BluetoothHidRumbleCompanion.HidHostTransport t = transport;
        InputDevice dev = selectedDevice;
        if (closed || hardFailed || t == null || !t.isConnected() || dev == null || protocol == null) {
            return;
        }
        String details = "";
        try {
            details = dev.toString();
        } catch (RuntimeException ignored) {
        }
        ControllerHandler.BtHidSlotCandidate candidate = new ControllerHandler.BtHidSlotCandidate(
                (short) 0,
                dev.getId(),
                dev.getVendorId(),
                dev.getProductId(),
                dev.getName(),
                dev.getDescriptor(),
                details,
                BluetoothHidMethodLookup.getBluetoothAddress(dev));
        List<BluetoothDevice> connected = t.connectedDevices();
        Map<ControllerHandler.BtHidSlotCandidate, BluetoothDevice> matched =
                BluetoothHidRumbleCompanion.matchCandidates(Collections.singletonList(candidate), connected);
        BluetoothDevice bt = matched.get(candidate);
        if (bt != null) {
            Handler h = workerHandler;
            if (h != null) {
                h.removeCallbacks(serviceConnectTimeoutRunnable);
            }
            directFailed = false;
            matchedBtDevice = bt;
            ControllerHandler.recordRumbleRoute(dev, "bt-hid");
            main.post(changed);
            return;
        }
        Handler h = workerHandler;
        if (!closed && h != null && lookupRetriesRemaining > 0) {
            lookupRetriesRemaining--;
            h.postDelayed(matchRunnable, lookupRetryMs);
        } else {
            handleDirectFailure(dev, true);
        }
    }

    private void handleDirectFailure(InputDevice device, boolean allowTakeover) {
        if (closed || device == null || (allowTakeover ? directFailed : hardFailed)) {
            return;
        }
        boolean canFallBack = PadRumbleRoute.androidVibrates(device);
        if (canFallBack) {
            directFailed = true;
            if (!allowTakeover) {
                hardFailed = true;
            }
            ControllerHandler.recordRumbleRoute(device,
                    (allowTakeover ? "bt-hid-off," : "bt-hid-lost,") + androidRouteName(device));
        } else {
            ControllerHandler.recordRumbleRoute(device, "bt-hid-lost");
        }
        main.post(changed);
    }

    /** Whether Android's own vibrators should be used for the selected controller. */
    Looper workerLooperForTest() {
        HandlerThread t = workerThread;
        return t != null ? t.getLooper() : null;
    }

    public boolean androidVibrates() {
        return way == PadRumbleRoute.Way.ANDROID
                || ((directFailed || way == PadRumbleRoute.Way.BLUETOOTH_NEEDS_PERMISSION)
                && PadRumbleRoute.androidVibrates(selectedDevice));
    }

    public boolean ready() {
        return matchedBtDevice != null && protocol != null && !directFailed && !closed;
    }

    /** True when the Bluetooth fallback route is active (connecting or ready) with permission granted. */
    public boolean bluetoothActive() {
        return way == PadRumbleRoute.Way.BLUETOOTH && !directFailed && protocol != null && !closed;
    }

    public boolean hasTriggerMotors() {
        return protocol != null && protocol.hasTriggerMotors();
    }

    /** It would vibrate over Bluetooth HID, but Android hasn't allowed nearby devices. */
    public boolean needsPermission() {
        return way == PadRumbleRoute.Way.BLUETOOTH_NEEDS_PERMISSION;
    }

    /** Plays a game's levels with the chosen strength, stopping automatically after {@code durationMs}. */
    public boolean play(short strong, short weak, short left, short right, long durationMs, RumblePolicy.Feel feel) {
        BluetoothDevice bt = matchedBtDevice;
        BluetoothHidRumbleReports.Protocol proto = protocol;
        Handler h = workerHandler;
        BluetoothHidRumbleCompanion.HidHostTransport t = transport;
        if (closed || bt == null || proto == null || h == null || t == null) {
            return false;
        }
        short shapedLow = RumblePolicy.shapeMotor(strong, feel);
        short shapedHigh = RumblePolicy.shapeMotor(weak, feel);
        short shapedLeft = proto.hasTriggerMotors() ? RumblePolicy.shapeMotor(left, feel) : 0;
        short shapedRight = proto.hasTriggerMotors() ? RumblePolicy.shapeMotor(right, feel) : 0;
        main.removeCallbacks(timeout);
        hasVibrated = true;
        h.post(() -> {
            if (closed || directFailed) {
                return;
            }
            byte[] report = BluetoothHidRumbleReports.buildReport(
                    proto, shapedLow, shapedHigh, shapedLeft, shapedRight, outputSeq++,
                    BluetoothHidRumbleReports.DEFAULT_DS4_LED_R,
                    BluetoothHidRumbleReports.DEFAULT_DS4_LED_G,
                    BluetoothHidRumbleReports.DEFAULT_DS4_LED_B);
            if (t.send(bt, report)) {
                consecutiveFailures = 0;
            } else if (++consecutiveFailures >= BluetoothHidRumbleCompanion.MAX_SEND_FAILURES) {
                matchedBtDevice = null;
                handleDirectFailure(selectedDevice, false);
            }
        });
        if (durationMs > 0L) {
            main.postDelayed(timeout, durationMs);
        }
        return true;
    }

    public void stop() {
        main.removeCallbacks(timeout);
        sendStopAsync();
    }

    private void sendStopAsync() {
        BluetoothDevice bt = matchedBtDevice;
        BluetoothHidRumbleReports.Protocol proto = protocol;
        Handler h = workerHandler;
        BluetoothHidRumbleCompanion.HidHostTransport t = transport;
        if (!hasVibrated || bt == null || proto == null || h == null || t == null) {
            return;
        }
        hasVibrated = false;
        h.post(() -> {
            byte[] report = BluetoothHidRumbleReports.buildReport(
                    proto, (short) 0, (short) 0, (short) 0, (short) 0, outputSeq++,
                    BluetoothHidRumbleReports.DEFAULT_DS4_LED_R,
                    BluetoothHidRumbleReports.DEFAULT_DS4_LED_G,
                    BluetoothHidRumbleReports.DEFAULT_DS4_LED_B);
            t.send(bt, report);
        });
    }

    public void close() {
        main.removeCallbacks(timeout);
        main.removeCallbacks(changed);
        closed = true;

        Handler h = workerHandler;
        HandlerThread thread = workerThread;
        BluetoothHidRumbleCompanion.HidHostTransport t = transport;
        BluetoothDevice bt = matchedBtDevice;
        BluetoothHidRumbleReports.Protocol proto = protocol;

        if (h != null) {
            h.removeCallbacks(matchRunnable);
            h.removeCallbacks(serviceConnectTimeoutRunnable);
        }
        if (hasVibrated && bt != null && proto != null && h != null && t != null) {
            hasVibrated = false;
            CountDownLatch done = new CountDownLatch(1);
            if (h.post(() -> {
                try {
                    byte[] report = BluetoothHidRumbleReports.buildReport(
                            proto, (short) 0, (short) 0, (short) 0, (short) 0, outputSeq++,
                            BluetoothHidRumbleReports.DEFAULT_DS4_LED_R,
                            BluetoothHidRumbleReports.DEFAULT_DS4_LED_G,
                            BluetoothHidRumbleReports.DEFAULT_DS4_LED_B);
                    t.send(bt, report);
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
        if (t != null) {
            t.close();
        }
        if (thread != null) {
            thread.quitSafely();
        }
        transport = null;
        workerHandler = null;
        workerThread = null;
        selectedDevice = null;
        matchedBtDevice = null;
        protocol = null;
        deviceId = -1;
        way = PadRumbleRoute.Way.NONE;
    }
}

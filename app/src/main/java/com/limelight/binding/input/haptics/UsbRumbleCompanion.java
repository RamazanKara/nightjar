/**
 * Passive output-only USB rumble companion coordinator for Android-owned gamepads whose rumble
 * motors live on a separate vendor HID interface (starting with GameSir G8+ MFi Android mode).
 */
package com.limelight.binding.input.haptics;

import android.app.PendingIntent;
import android.content.BroadcastReceiver;
import android.content.Context;
import android.content.Intent;
import android.content.IntentFilter;
import android.hardware.input.InputManager;
import android.hardware.usb.UsbDevice;
import android.hardware.usb.UsbManager;
import android.os.Build;
import android.os.Handler;
import android.os.Looper;

import com.limelight.LimeLog;
import com.limelight.binding.input.ControllerHandler;

import java.util.ArrayList;
import java.util.Collections;
import java.util.HashMap;
import java.util.HashSet;
import java.util.List;
import java.util.Map;
import java.util.Set;
import java.util.concurrent.ConcurrentHashMap;
import java.util.concurrent.CopyOnWriteArraySet;
import java.util.concurrent.CountDownLatch;
import java.util.concurrent.ExecutorService;
import java.util.concurrent.Executors;
import java.util.concurrent.RejectedExecutionException;
import java.util.concurrent.TimeUnit;
import java.util.concurrent.atomic.AtomicBoolean;
import java.util.function.Predicate;

/**
 * Output-only USB rumble companion coordinator mirroring {@link UsbWaveformCompanion}.
 *
 * <p>Pairs a matching attached USB controller (such as GameSir G8+ MFi in Android mode,
 * {@code 3537:0112}) with its assigned Android {@link android.view.InputDevice} player slot,
 * claims only its vendor HID rumble interface via {@link GameSirHidRumbleSink} without taking
 * ownership of gamepad input, requests USB permission at most once per stream attachment, and
 * yields immediately whenever USB forwarding claims the device.
 */
public final class UsbRumbleCompanion {
    static final String ACTION_RUMBLE_USB_PERMISSION =
            "com.limelight.RUMBLE_COMPANION_USB_PERMISSION";

    private static final CopyOnWriteArraySet<UsbRumbleCompanion> activeInstances =
            new CopyOnWriteArraySet<>();

    private final Context appContext;
    private final UsbManager usbManager;
    private final InputManager inputManager;
    private final ControllerHandler controllerHandler;
    private final Predicate<UsbDevice> isForwarded;
    private final Handler mainHandler = new Handler(Looper.getMainLooper());
    private final Runnable slotTopologyListener = this::refresh;
    private final ExecutorService ioExecutor = Executors.newSingleThreadExecutor(r -> {
        Thread t = new Thread(r, "UsbRumbleCompanion");
        t.setDaemon(true);
        return t;
    });
    private final AtomicBoolean refreshQueued = new AtomicBoolean(false);
    private final Object stateLock = new Object();

    private final Map<String, CompanionBinding> activeCompanions = new HashMap<>();
    private final Map<String, GameSirHidRumbleSink> stoppingCompanions = new ConcurrentHashMap<>();
    private final Map<String, CountDownLatch> inFlightOpens = new ConcurrentHashMap<>();
    private final Set<String> forwardedDeviceKeys = new HashSet<>();
    private final Set<String> permissionRequestedKeys = new HashSet<>();
    private final Set<String> failedDeviceKeys = new HashSet<>();

    private long generation;
    private boolean started;
    private volatile boolean stopped;

    private static final class CompanionBinding {
        final short playerSlot;
        final GameSirHidRumbleSink sink;

        CompanionBinding(short playerSlot, GameSirHidRumbleSink sink) {
            this.playerSlot = playerSlot;
            this.sink = sink;
        }
    }

    private final BroadcastReceiver usbReceiver = new BroadcastReceiver() {
        @Override
        public void onReceive(Context context, Intent intent) {
            if (intent == null || stopped) {
                return;
            }
            String action = intent.getAction();
            if (ACTION_RUMBLE_USB_PERMISSION.equals(action)) {
                refresh();
            } else if (UsbManager.ACTION_USB_DEVICE_ATTACHED.equals(action)
                    || UsbManager.ACTION_USB_DEVICE_DETACHED.equals(action)) {
                if (UsbManager.ACTION_USB_DEVICE_DETACHED.equals(action)) {
                    UsbDevice dev = extractUsbDevice(intent);
                    if (dev != null && dev.getDeviceName() != null) {
                        String key = dev.getDeviceName();
                        synchronized (stateLock) {
                            forwardedDeviceKeys.remove(key);
                            permissionRequestedKeys.remove(key);
                            failedDeviceKeys.remove(key);
                        }
                    }
                }
                refresh();
            }
        }
    };

    private final InputManager.InputDeviceListener inputDeviceListener = new InputManager.InputDeviceListener() {
        @Override public void onInputDeviceAdded(int deviceId) { refresh(); }
        @Override public void onInputDeviceRemoved(int deviceId) { refresh(); }
        @Override public void onInputDeviceChanged(int deviceId) { refresh(); }
    };

    public UsbRumbleCompanion(
            Context context,
            ControllerHandler controllerHandler,
            Predicate<UsbDevice> isForwarded) {
        this.appContext = context.getApplicationContext();
        this.usbManager = (UsbManager) this.appContext.getSystemService(Context.USB_SERVICE);
        this.inputManager = (InputManager) this.appContext.getSystemService(Context.INPUT_SERVICE);
        this.controllerHandler = controllerHandler;
        this.isForwarded = isForwarded != null ? isForwarded : dev -> false;
    }

    public void start() {
        synchronized (stateLock) {
            if (started || stopped) {
                return;
            }
            started = true;
        }
        activeInstances.add(this);
        IntentFilter filter = new IntentFilter();
        filter.addAction(UsbManager.ACTION_USB_DEVICE_ATTACHED);
        filter.addAction(UsbManager.ACTION_USB_DEVICE_DETACHED);
        filter.addAction(ACTION_RUMBLE_USB_PERMISSION);
        registerUsbReceiver(filter);
        if (inputManager != null) {
            inputManager.registerInputDeviceListener(inputDeviceListener, mainHandler);
        }
        if (controllerHandler != null) {
            controllerHandler.addSlotTopologyListener(slotTopologyListener);
        }
        if (stopped) {
            activeInstances.remove(this);
            if (controllerHandler != null) {
                controllerHandler.removeSlotTopologyListener(slotTopologyListener);
            }
            unregisterListeners();
            return;
        }
        refresh();
    }

    @android.annotation.SuppressLint("UnspecifiedRegisterReceiverFlag")
    private void registerUsbReceiver(IntentFilter filter) {
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU) {
            appContext.registerReceiver(usbReceiver, filter, Context.RECEIVER_NOT_EXPORTED);
        } else {
            appContext.registerReceiver(usbReceiver, filter);
        }
    }

    private void unregisterListeners() {
        try {
            appContext.unregisterReceiver(usbReceiver);
        } catch (RuntimeException ignored) {
        }
        if (inputManager != null) {
            try {
                inputManager.unregisterInputDeviceListener(inputDeviceListener);
            } catch (RuntimeException ignored) {
            }
        }
    }

    public void stop() {
        boolean wasStarted;
        List<CompanionBinding> toStop;
        synchronized (stateLock) {
            if (stopped) {
                return;
            }
            stopped = true;
            generation++;
            wasStarted = started;
            started = false;
            toStop = new ArrayList<>(activeCompanions.values());
            activeCompanions.clear();
            forwardedDeviceKeys.clear();
            permissionRequestedKeys.clear();
            failedDeviceKeys.clear();
        }
        activeInstances.remove(this);
        if (controllerHandler != null) {
            controllerHandler.removeSlotTopologyListener(slotTopologyListener);
        }
        if (wasStarted) {
            unregisterListeners();
        }
        for (CompanionBinding binding : toStop) {
            binding.sink.setOnFailure(null);
            if (controllerHandler != null) {
                controllerHandler.unregisterCompanionRumbleSink(binding.playerSlot, binding.sink);
            }
            binding.sink.stopAsync();
        }
        try {
            ioExecutor.execute(() -> {
                for (CompanionBinding binding : toStop) {
                    binding.sink.awaitShutdown(300L);
                }
                for (GameSirHidRumbleSink stopping : stoppingCompanions.values()) {
                    stopping.awaitShutdown(300L);
                }
                stoppingCompanions.clear();
            });
        } catch (RejectedExecutionException ignored) {
            stoppingCompanions.clear();
        }
        ioExecutor.shutdown();
    }

    /**
     * Releases any active USB rumble companion for {@code device} across all active in-process
     * instances and holds it unclaimed while USB forwarding owns the device.
     */
    public static void releaseActiveDevice(UsbDevice device) {
        if (device == null) {
            return;
        }
        for (UsbRumbleCompanion companion : activeInstances) {
            companion.releaseDeviceForForwarding(device);
        }
    }

    /**
     * Waits boundedly off the main thread for any tearing-down USB rumble companion on
     * {@code device} to finish {@code releaseInterface} and {@code close} before usbfs attach.
     */
    public static boolean awaitDeviceRelease(UsbDevice device, long timeoutMs) {
        if (device == null) {
            return true;
        }
        boolean allReleased = true;
        for (UsbRumbleCompanion companion : activeInstances) {
            if (!companion.awaitDeviceReleaseLocal(device, timeoutMs)) {
                allReleased = false;
            }
        }
        return allReleased;
    }

    /** Clears forwarding holds for {@code device} and refreshes companions if still attached. */
    public static void onForwardingEnded(UsbDevice device) {
        if (device == null || device.getDeviceName() == null) {
            return;
        }
        String key = device.getDeviceName();
        for (UsbRumbleCompanion companion : activeInstances) {
            boolean removed;
            synchronized (companion.stateLock) {
                removed = companion.forwardedDeviceKeys.remove(key);
            }
            if (removed) {
                companion.refresh();
            }
        }
    }

    /** Clears all forwarding holds across active instances and refreshes attached devices. */
    public static void clearForwardingHolds() {
        for (UsbRumbleCompanion companion : activeInstances) {
            boolean cleared;
            synchronized (companion.stateLock) {
                cleared = !companion.forwardedDeviceKeys.isEmpty();
                companion.forwardedDeviceKeys.clear();
            }
            if (cleared) {
                companion.refresh();
            }
        }
    }

    void releaseDeviceForForwarding(UsbDevice device) {
        if (stopped || device == null || device.getDeviceName() == null) {
            return;
        }
        String key = device.getDeviceName();
        CompanionBinding binding;
        synchronized (stateLock) {
            if (stopped) {
                return;
            }
            generation++;
            forwardedDeviceKeys.add(key);
            binding = activeCompanions.remove(key);
            if (binding != null) {
                stoppingCompanions.put(key, binding.sink);
            }
        }
        if (binding != null) {
            binding.sink.setOnFailure(null);
            if (controllerHandler != null) {
                controllerHandler.unregisterCompanionRumbleSink(binding.playerSlot, binding.sink);
            }
            binding.sink.stopAsync();
        }
    }

    boolean awaitDeviceReleaseLocal(UsbDevice device, long timeoutMs) {
        if (device == null || device.getDeviceName() == null) {
            return true;
        }
        String key = device.getDeviceName();
        long deadlineNs = System.nanoTime() + TimeUnit.MILLISECONDS.toNanos(Math.max(0L, timeoutMs));
        CountDownLatch openLatch = inFlightOpens.get(key);
        if (openLatch != null) {
            long remainingMs = TimeUnit.NANOSECONDS.toMillis(Math.max(0L, deadlineNs - System.nanoTime()));
            try {
                if (!openLatch.await(remainingMs, TimeUnit.MILLISECONDS)) {
                    return false;
                }
            } catch (InterruptedException e) {
                Thread.currentThread().interrupt();
                return false;
            }
        }
        GameSirHidRumbleSink stopping = stoppingCompanions.get(key);
        if (stopping == null) {
            return true;
        }
        long remainingMs = TimeUnit.NANOSECONDS.toMillis(Math.max(0L, deadlineNs - System.nanoTime()));
        boolean finished = stopping.awaitShutdown(remainingMs);
        if (finished) {
            stoppingCompanions.remove(key, stopping);
        }
        return finished;
    }

    /** Re-scans attached USB devices and binds or tears down output-only rumble companions. */
    public void refresh() {
        if (stopped || usbManager == null || controllerHandler == null || !controllerHandler.isRumbleAllowed()) {
            return;
        }
        if (!refreshQueued.compareAndSet(false, true)) {
            return;
        }
        try {
            ioExecutor.execute(() -> {
                refreshQueued.set(false);
                runRefresh();
            });
        } catch (RejectedExecutionException ignored) {
            refreshQueued.set(false);
        }
    }

    private void runRefresh() {
        if (stopped || usbManager == null || controllerHandler == null || !controllerHandler.isRumbleAllowed()) {
            return;
        }
        Map<String, UsbDevice> deviceMap;
        try {
            deviceMap = usbManager.getDeviceList();
        } catch (RuntimeException e) {
            return;
        }
        if (deviceMap == null) {
            deviceMap = Collections.emptyMap();
        }

        Set<String> seenKeys = new HashSet<>();
        for (UsbDevice dev : deviceMap.values()) {
            if (stopped) {
                return;
            }
            if (!GameSirHidRumbleSink.matches(dev)) {
                continue;
            }
            String key = dev.getDeviceName();
            if (key == null) {
                continue;
            }
            seenKeys.add(key);

            boolean forwardedByKey;
            boolean failed;
            CompanionBinding existing;
            synchronized (stateLock) {
                if (stopped) {
                    return;
                }
                forwardedByKey = forwardedDeviceKeys.contains(key);
                failed = failedDeviceKeys.contains(key);
                existing = activeCompanions.get(key);
            }

            boolean forwarded = forwardedByKey || isForwarded.test(dev);
            short slot = controllerHandler.findUniqueInputSlotForUsb(
                    dev.getVendorId(), dev.getProductId());
            if (failed || forwarded) {
                // A failed sink is already closed by its worker; forwarding owns the
                // device outright. Both release the interface once, here.
                teardownCompanion(key);
                continue;
            }

            if (existing != null && existing.sink.isOperational()) {
                // Closing and reopening the vendor HID interface makes this controller's
                // firmware re-enumerate the whole USB device (nightjar#326), so a live
                // sink is never torn down for a slot change: rebind its registration to
                // the new slot (or drop the registration while no slot is assigned yet)
                // and keep the interface claimed.
                if (existing.playerSlot != slot) {
                    controllerHandler.unregisterCompanionRumbleSink(existing.playerSlot, existing.sink);
                    boolean rebound = false;
                    synchronized (stateLock) {
                        if (!stopped && activeCompanions.get(key) == existing) {
                            activeCompanions.put(key, new CompanionBinding(slot, existing.sink));
                            rebound = true;
                        }
                    }
                    if (rebound && slot >= 0) {
                        controllerHandler.registerCompanionRumbleSink(slot, existing.sink);
                        boolean stillActive;
                        synchronized (stateLock) {
                            CompanionBinding current = activeCompanions.get(key);
                            stillActive = !stopped && current != null
                                    && current.sink == existing.sink && current.playerSlot == slot
                                    && existing.sink.isOperational();
                        }
                        if (!stillActive) {
                            controllerHandler.unregisterCompanionRumbleSink(slot, existing.sink);
                        }
                    }
                }
                continue;
            }

            if (slot < 0) {
                teardownCompanion(key);
                continue;
            }

            if (!usbManager.hasPermission(dev)) {
                teardownCompanion(key);
                boolean requestNow;
                synchronized (stateLock) {
                    requestNow = !stopped && permissionRequestedKeys.add(key);
                }
                if (requestNow) {
                    requestPermission(dev);
                }
                continue;
            }

            teardownCompanion(key);

            long openGen;
            CountDownLatch openLatch;
            synchronized (stateLock) {
                if (stopped || forwardedDeviceKeys.contains(key) || failedDeviceKeys.contains(key)) {
                    continue;
                }
                openGen = generation;
                openLatch = new CountDownLatch(1);
                inFlightOpens.put(key, openLatch);
            }

            try {
                GameSirHidRumbleSink sink = GameSirHidRumbleSink.open(usbManager, dev);
                if (sink == null) {
                    synchronized (stateLock) {
                        if (!stopped && generation == openGen && !forwardedDeviceKeys.contains(key)) {
                            failedDeviceKeys.add(key);
                        }
                    }
                    continue;
                }
                sink.setOnFailure(() -> scheduleFailureHandling(key, sink));
                boolean forwardedNow = isForwarded.test(dev);
                CompanionBinding binding = null;
                synchronized (stateLock) {
                    if (!stopped && generation == openGen && !forwardedNow && !forwardedDeviceKeys.contains(key)) {
                        binding = new CompanionBinding(slot, sink);
                        activeCompanions.put(key, binding);
                    }
                }
                if (binding == null) {
                    sink.setOnFailure(null);
                    sink.stop();
                    continue;
                }
                controllerHandler.registerCompanionRumbleSink(slot, sink);
                boolean stillActive;
                synchronized (stateLock) {
                    stillActive = !stopped && activeCompanions.get(key) == binding;
                }
                if (!stillActive) {
                    controllerHandler.unregisterCompanionRumbleSink(slot, sink);
                }
            } finally {
                inFlightOpens.remove(key, openLatch);
                openLatch.countDown();
            }
        }

        List<String> staleKeys = new ArrayList<>();
        synchronized (stateLock) {
            if (stopped) {
                return;
            }
            for (String existingKey : activeCompanions.keySet()) {
                if (!seenKeys.contains(existingKey)) {
                    staleKeys.add(existingKey);
                }
            }
            failedDeviceKeys.retainAll(seenKeys);
            permissionRequestedKeys.retainAll(seenKeys);
        }
        for (String staleKey : staleKeys) {
            teardownCompanion(staleKey);
        }
    }

    private void requestPermission(UsbDevice dev) {
        int flags = PendingIntent.FLAG_UPDATE_CURRENT;
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.S) {
            flags |= PendingIntent.FLAG_MUTABLE;
        }
        Intent intent = new Intent(ACTION_RUMBLE_USB_PERMISSION);
        intent.setPackage(appContext.getPackageName());
        PendingIntent pi = PendingIntent.getBroadcast(appContext, dev.getDeviceId(), intent, flags);
        try {
            usbManager.requestPermission(dev, pi);
        } catch (RuntimeException e) {
            LimeLog.warning("Rumble companion USB permission request failed: " + e.getMessage());
        }
    }

    private void scheduleFailureHandling(String key, GameSirHidRumbleSink failedSink) {
        if (stopped) {
            return;
        }
        try {
            ioExecutor.execute(() -> handleCompanionFailure(key, failedSink));
        } catch (RejectedExecutionException ignored) {
        }
    }

    private void handleCompanionFailure(String key, GameSirHidRumbleSink failedSink) {
        // The slot is read from the binding now, not captured at open time: a rebind may
        // have moved this sink's registration since, and unregistering the old slot would
        // leave the dead sink registered at the new one forever.
        short slot = -1;
        boolean removed = false;
        synchronized (stateLock) {
            if (stopped) {
                return;
            }
            CompanionBinding cur = activeCompanions.get(key);
            if (cur != null && cur.sink == failedSink) {
                slot = cur.playerSlot;
                activeCompanions.remove(key);
                failedDeviceKeys.add(key);
                removed = true;
            }
        }
        if (removed && slot >= 0 && controllerHandler != null) {
            controllerHandler.unregisterCompanionRumbleSink(slot, failedSink);
        }
    }

    @SuppressWarnings("deprecation")
    private static UsbDevice extractUsbDevice(Intent intent) {
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU) {
            return intent.getParcelableExtra(UsbManager.EXTRA_DEVICE, UsbDevice.class);
        }
        return intent.getParcelableExtra(UsbManager.EXTRA_DEVICE);
    }

    private void teardownCompanion(String deviceKey) {
        GameSirHidRumbleSink stopping = stoppingCompanions.get(deviceKey);
        if (stopping != null) {
            if (stopping.awaitShutdown(300L)) {
                stoppingCompanions.remove(deviceKey, stopping);
            }
        }
        CompanionBinding binding;
        synchronized (stateLock) {
            binding = activeCompanions.remove(deviceKey);
            if (binding != null) {
                stoppingCompanions.put(deviceKey, binding.sink);
            }
        }
        if (binding != null) {
            binding.sink.setOnFailure(null);
            if (controllerHandler != null) {
                controllerHandler.unregisterCompanionRumbleSink(binding.playerSlot, binding.sink);
            }
            binding.sink.stop();
            stoppingCompanions.remove(deviceKey, binding.sink);
        }
    }
}

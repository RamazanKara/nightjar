/**
 * Passive output-only USB rumble companion coordinator for Android-owned gamepads whose rumble
 * motors live on a separate vendor HID interface (GameSir G8+ MFi Android mode, and what {@link GameSirRumbleChoice} adds).
 */
package com.limelight.binding.input.haptics;

import android.content.BroadcastReceiver;
import android.content.Context;
import android.content.Intent;
import android.hardware.usb.UsbDevice;
import android.hardware.usb.UsbManager;

import com.limelight.binding.input.ControllerHandler;

import java.util.ArrayList;
import java.util.HashMap;
import java.util.HashSet;
import java.util.List;
import java.util.Map;
import java.util.Set;
import java.util.concurrent.CountDownLatch;
import java.util.concurrent.RejectedExecutionException;
import java.util.function.Predicate;

/**
 * Output-only USB rumble companion coordinator mirroring {@link UsbWaveformCompanion}.
 *
 * <p>Pairs a matching attached USB controller (such as GameSir G8+ MFi in Android mode,
 * {@code 3537:0112}) with its assigned Android {@link android.view.InputDevice} player slot,
 * claims only its vendor HID rumble interface via {@link GameSirHidRumbleSink} without taking
 * ownership of gamepad input, and yields immediately whenever USB forwarding claims the device.
 * {@link RumbleUsbPermission} asks for USB access before a stream; this asks, at most once per
 * attachment, only for a controller plugged in during the stream or from the haptics sheet.
 */
public final class UsbRumbleCompanion extends UsbHapticsCompanion<GameSirHidRumbleSink> {
    static final String ACTION_RUMBLE_USB_PERMISSION =
            "com.limelight.RUMBLE_COMPANION_USB_PERMISSION";

    private static final Instances activeInstances = new Instances();

    private final Map<String, CompanionBinding> activeCompanions = new HashMap<>();
    private final Set<String> permissionRequestedKeys = new HashSet<>();
    /** Plugged in during this stream, or looked for in the haptics sheet: only these are asked about over it. */
    private final Set<String> askableKeys = new HashSet<>();
    private boolean askAll;
    private final Set<String> failedDeviceKeys = new HashSet<>();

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
                            askableKeys.remove(key);
                            failedDeviceKeys.remove(key);
                        }
                    }
                } else {
                    UsbDevice dev = extractUsbDevice(intent);
                    if (dev != null && dev.getDeviceName() != null) {
                        synchronized (stateLock) {
                            askableKeys.add(dev.getDeviceName());
                        }
                    }
                }
                refresh();
            }
        }
    };

    public UsbRumbleCompanion(
            Context context,
            ControllerHandler controllerHandler,
            Predicate<UsbDevice> isForwarded) {
        super(context, controllerHandler, isForwarded, activeInstances, "UsbRumbleCompanion");
    }

    public void start() {
        startListening(usbReceiver, ACTION_RUMBLE_USB_PERMISSION);
    }

    @Override
    boolean awaitShutdown(GameSirHidRumbleSink sink, long timeoutMs) {
        return sink.awaitShutdown(timeoutMs);
    }

    private void unregister(CompanionBinding binding) {
        binding.sink.setOnFailure(null);
        if (controllerHandler != null) {
            controllerHandler.unregisterCompanionRumbleSink(binding.playerSlot, binding.sink);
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
            askableKeys.clear();
            failedDeviceKeys.clear();
        }
        stopListening(usbReceiver, wasStarted);
        for (CompanionBinding binding : toStop) {
            unregister(binding);
            binding.sink.stopAsync();
        }
        finishShutdown(() -> {
            for (CompanionBinding binding : toStop) {
                binding.sink.awaitShutdown(300L);
            }
        });
    }

    /** Give USB forwarding exclusive access until the device is returned. */
    public static void releaseActiveDevice(UsbDevice device) {
        activeInstances.releaseActiveDevice(device);
    }

    /** Wait off the main thread for every companion to release its USB interface. */
    public static boolean awaitDeviceRelease(UsbDevice device, long timeoutMs) {
        return activeInstances.awaitDeviceRelease(device, timeoutMs);
    }

    public static void onForwardingEnded(UsbDevice device) {
        activeInstances.onForwardingEnded(device);
    }

    public static void clearForwardingHolds() {
        activeInstances.clearForwardingHolds();
    }

    @Override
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
            unregister(binding);
            binding.sink.stopAsync();
        }
    }

    /** The player looks at the haptics of this stream: a controller that was plugged in before it is asked about too. */
    public void askForAccess() {
        synchronized (stateLock) {
            askAll = true;
        }
        refresh();
    }

    @Override
    boolean canRefresh() {
        return super.canRefresh() && controllerHandler != null && controllerHandler.isRumbleAllowed();
    }

    @Override
    void refreshDevices(Map<String, UsbDevice> deviceMap) {
        Set<String> seenKeys = new HashSet<>();
        for (UsbDevice dev : deviceMap.values()) {
            if (stopped) {
                return;
            }
            if (!GameSirRumbleChoice.supports(appContext, dev)) {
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
                    boolean moved = controllerHandler.hasRumbleCompanion(slot, existing.sink);
                    if (!moved) controllerHandler.unregisterCompanionRumbleSink(existing.playerSlot, existing.sink);
                    boolean rebound = false;
                    synchronized (stateLock) {
                        if (!stopped && activeCompanions.get(key) == existing) {
                            activeCompanions.put(key, new CompanionBinding(slot, existing.sink));
                            rebound = true;
                        }
                    }
                    if (rebound && slot >= 0 && !moved) {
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
                    requestNow = !stopped && (askAll || askableKeys.contains(key)) && permissionRequestedKeys.add(key);
                }
                if (requestNow) {
                    RumbleUsbPermission.request(appContext, usbManager, dev);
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
                GameSirHidRumbleSink sink = GameSirRumbleChoice.open(appContext, usbManager, dev);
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
            askableKeys.retainAll(seenKeys);
        }
        for (String staleKey : staleKeys) {
            teardownCompanion(staleKey);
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

    private void teardownCompanion(String deviceKey) {
        GameSirHidRumbleSink stopping = stoppingCompanions.get(deviceKey);
        if (stopping != null) {
            awaitStoppingSink(deviceKey, stopping, 300L);
        }
        CompanionBinding binding;
        synchronized (stateLock) {
            binding = activeCompanions.remove(deviceKey);
            if (binding != null) {
                stoppingCompanions.put(deviceKey, binding.sink);
            }
        }
        if (binding != null) {
            unregister(binding);
            binding.sink.stop();
            stoppingCompanions.remove(deviceKey, binding.sink);
        }
    }
}

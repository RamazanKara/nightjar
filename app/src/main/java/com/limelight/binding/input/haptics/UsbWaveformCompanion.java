/** Output-only USB waveform discovery and route management. */
package com.limelight.binding.input.haptics;

import android.app.PendingIntent;
import android.content.BroadcastReceiver;
import android.content.Context;
import android.content.Intent;
import android.hardware.usb.UsbDevice;
import android.hardware.usb.UsbManager;
import android.os.Build;

import com.limelight.LimeLog;
import com.limelight.binding.input.ControllerHandler;
import com.limelight.binding.input.driver.DualSenseController;
import com.limelight.binding.input.driver.UsbDriverService;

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
 * Passive USB waveform haptics discovery and output-only Razer Kishi companion coordinator.
 *
 * <p>Discovers both Sony DualSense USB UAC routes (owned by {@link DualSenseController}) and
 * Razer Kishi routes (owned as output-only {@link KishiUsbHapticsSink} or {@link KishiFrameHapticsSink}
 * companions without claiming input interfaces or allocating a second gamepad slot). Never
 * opens a USB device until permission is granted, never prompts unsolicited permission dialogs,
 * and yields immediately whenever a device is held by USB forwarding. All blocking USB opens,
 * control transfers, and teardown waits run off the caller/UI thread on {@link #ioExecutor}.
 */
public final class UsbWaveformCompanion extends UsbHapticsCompanion<UsbWaveformSink> {
    private static final String ACTION_WAVEFORM_USB_PERMISSION =
            "com.limelight.WAVEFORM_HAPTICS_USB_PERMISSION";

    private static final Instances activeInstances = new Instances();

    private final WaveformBackendRegistry registry = new WaveformBackendRegistry();
    private final WaveformBackendRegistry.RouteCatalog catalog = new WaveformBackendRegistry.RouteCatalog();
    private final Map<String, UsbDevice> discoveredDevices = new HashMap<>();
    private final Map<String, CompanionBinding> activeCompanions = new HashMap<>();
    private final Map<String, Long> routeTokens = new HashMap<>();

    private volatile Runnable onRoutesChanged;

    private static final class CompanionBinding {
        final long token;
        final short playerSlot;
        final UsbWaveformSink sink;

        CompanionBinding(long token, short playerSlot, UsbWaveformSink sink) {
            this.token = token;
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
            if (ACTION_WAVEFORM_USB_PERMISSION.equals(action)) {
                UsbDevice dev = extractUsbDevice(intent);
                boolean granted = intent.getBooleanExtra(UsbManager.EXTRA_PERMISSION_GRANTED, false);
                if (granted && dev != null && DualSenseController.canClaimDevice(dev)) {
                    // Hand off newly permitted DualSense to UsbDriverService so it opens
                    // DualSenseController with waveform haptics instead of remaining INITIALIZING.
                    UsbDriverService.claimDualSenseForWaveform(dev);
                }
                refresh();
            } else if (UsbManager.ACTION_USB_DEVICE_ATTACHED.equals(action)
                    || UsbManager.ACTION_USB_DEVICE_DETACHED.equals(action)) {
                if (UsbManager.ACTION_USB_DEVICE_DETACHED.equals(action)) {
                    UsbDevice dev = extractUsbDevice(intent);
                    if (dev != null && dev.getDeviceName() != null) {
                        synchronized (stateLock) {
                            forwardedDeviceKeys.remove(dev.getDeviceName());
                        }
                    }
                }
                refresh();
            }
        }
    };

    public UsbWaveformCompanion(
            Context context,
            ControllerHandler controllerHandler,
            Predicate<UsbDevice> isForwarded) {
        super(context, controllerHandler, isForwarded, activeInstances, "UsbWaveformCompanion");
    }

    /**
     * Pure passive scan used during stream preflight to detect whether an eligible Razer Kishi
     * Sensa HD USB device is attached (performs zero USB opens or interface claims).
     */
    public static boolean hasEligibleKishiAttached(Context context) {
        if (context == null || Build.VERSION.SDK_INT < Build.VERSION_CODES.O) {
            return false;
        }
        UsbManager manager = (UsbManager) context.getSystemService(Context.USB_SERVICE);
        if (manager == null) {
            return false;
        }
        Map<String, UsbDevice> list;
        try {
            list = manager.getDeviceList();
        } catch (RuntimeException e) {
            return false;
        }
        if (list == null || list.isEmpty()) {
            return false;
        }
        WaveformBackendRegistry reg = new WaveformBackendRegistry();
        for (UsbDevice dev : list.values()) {
            WaveformBackendRegistry.Candidate candidate =
                    reg.match(WaveformBackendRegistry.DeviceIdentity.fromUsbDevice(dev));
            if (candidate != null
                    && !WaveformBackendRegistry.PROFILE_DUALSENSE_USB.equals(candidate.capability.profileId)
                    && candidate.capability.sinkSupported) {
                return true;
            }
        }
        return false;
    }

    public void setOnRoutesChanged(Runnable listener) {
        this.onRoutesChanged = listener;
    }

    public void start() {
        startListening(usbReceiver, ACTION_WAVEFORM_USB_PERMISSION);
    }

    @Override
    boolean awaitShutdown(UsbWaveformSink sink, long timeoutMs) {
        return sink.awaitShutdown(timeoutMs);
    }

    private void unregister(CompanionBinding binding) {
        binding.sink.setOnFailure(null);
        binding.sink.setOnTestStateChanged(null);
        binding.sink.setOnPlaybackChanged(null);
        if (controllerHandler != null) {
            unregister(binding.playerSlot, binding.sink);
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
            discoveredDevices.clear();
            routeTokens.clear();
            catalog.clear();
        }
        stopListening(usbReceiver, wasStarted);
        for (CompanionBinding binding : toStop) {
            unregister(binding);
            binding.sink.stopAsync();
        }
        if (controllerHandler != null) {
            Map<String, DualSenseController> activeDualSenses = new HashMap<>();
            Map<String, Short> slots = new HashMap<>();
            controllerHandler.collectActiveDualSenses(activeDualSenses, slots);
            for (DualSenseController ds : activeDualSenses.values()) {
                ds.setWaveformUiListener(null);
            }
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
            catalog.updateAvailability(
                    key, binding.token, WaveformBackendRegistry.Availability.BUSY,
                    binding.playerSlot, false, false);
            catalog.updateActivity(key, binding.token, false, false);
            notifyChanged();
        }
    }

    @Override
    void refreshDevices(Map<String, UsbDevice> deviceMap) {
        Set<String> seenKeys = new HashSet<>();
        Map<String, DualSenseController> activeDualSenses = new HashMap<>();
        Map<String, Short> dualSenseSlots = new HashMap<>();
        if (controllerHandler != null) {
            controllerHandler.collectActiveDualSenses(activeDualSenses, dualSenseSlots);
        }

        for (UsbDevice dev : deviceMap.values()) {
            if (stopped) {
                return;
            }
            WaveformBackendRegistry.DeviceIdentity identity =
                    WaveformBackendRegistry.DeviceIdentity.fromUsbDevice(dev);
            WaveformBackendRegistry.Candidate candidate = registry.match(identity);
            if (candidate == null) {
                continue;
            }
            String key = identity.deviceKey;
            seenKeys.add(key);
            boolean forwardedByKey;
            synchronized (stateLock) {
                if (stopped) {
                    return;
                }
                discoveredDevices.put(key, dev);
                forwardedByKey = forwardedDeviceKeys.contains(key);
            }

            boolean forwarded = forwardedByKey || isForwarded.test(dev);
            if (WaveformBackendRegistry.PROFILE_DUALSENSE_USB.equals(candidate.capability.profileId)) {
                updateDualSenseRoute(dev, candidate, forwarded, activeDualSenses.get(key), dualSenseSlots.get(key));
            } else {
                updateKishiRoute(dev, candidate, forwarded);
            }
        }

        // Tear down detached devices.
        List<String> detached = new ArrayList<>();
        synchronized (stateLock) {
            if (stopped) {
                return;
            }
            for (String existingKey : routeTokens.keySet()) {
                if (!seenKeys.contains(existingKey)) {
                    detached.add(existingKey);
                }
            }
        }
        for (String key : detached) {
            teardownCompanion(key);
            synchronized (stateLock) {
                if (stopped) {
                    return;
                }
                discoveredDevices.remove(key);
                routeTokens.remove(key);
                catalog.remove(key);
            }
        }

        notifyChanged();
    }

    private void updateDualSenseRoute(
            UsbDevice dev,
            WaveformBackendRegistry.Candidate candidate,
            boolean forwarded,
            DualSenseController controller,
            Short slot) {
        WaveformBackendRegistry.Availability availability;
        short playerSlot = slot != null ? slot : (short) -1;
        boolean playbackActive = false;
        boolean testing = false;
        boolean canTest = false;
        boolean canRequestPermission = false;

        String key = candidate.device.deviceKey;
        if (forwarded) {
            availability = WaveformBackendRegistry.Availability.BUSY;
        } else if (controller != null && controller.isWaveformReady()) {
            availability = WaveformBackendRegistry.Availability.READY;
            playbackActive = controller.isWaveformActive();
            testing = controller.isWaveformTesting();
            canTest = true;
        } else if (!usbManager.hasPermission(dev)) {
            availability = WaveformBackendRegistry.Availability.NEEDS_PERMISSION;
            canRequestPermission = true;
        } else if (Build.VERSION.SDK_INT < candidate.capability.minApiLevel) {
            availability = WaveformBackendRegistry.Availability.UNSUPPORTED_PATH;
        } else if (controller != null && controller.isWaveformFailed()) {
            // The controller tries once. Without this it would seem to be initializing forever.
            availability = WaveformBackendRegistry.Availability.FAILED;
        } else {
            availability = WaveformBackendRegistry.Availability.INITIALIZING;
        }

        final long token;
        synchronized (stateLock) {
            if (stopped) {
                return;
            }
            Long existingToken = routeTokens.get(key);
            if (existingToken == null) {
                token = catalog.register(new WaveformBackendRegistry.RouteSnapshot(
                        0L,
                        key,
                        candidate.capability.profileId,
                        candidate.capability.displayName,
                        candidate.capability.transportDetail,
                        candidate.capability.ownership,
                        availability,
                        playerSlot,
                        playbackActive,
                        testing,
                        canRequestPermission,
                        canTest));
                routeTokens.put(key, token);
            } else {
                token = existingToken;
                catalog.updateAvailability(
                        key,
                        token,
                        availability,
                        playerSlot,
                        canRequestPermission,
                        canTest);
                catalog.updateActivity(key, token, playbackActive, testing);
            }
        }

        if (controller != null) {
            if (availability == WaveformBackendRegistry.Availability.READY) {
                controller.setWaveformUiListener(() -> {
                    if (!stopped) {
                        catalog.updateActivity(
                                key, token, controller.isWaveformActive(), controller.isWaveformTesting());
                        notifyChanged();
                        if (!controller.isWaveformReady()) {
                            refresh(); // The output has ended.
                        }
                    }
                });
                if (!controller.isWaveformReady()) refresh(); // It ended before the listener was set.
            } else {
                controller.setWaveformUiListener(null);
            }
        }
    }

    private void updateKishiRoute(
            UsbDevice dev,
            WaveformBackendRegistry.Candidate candidate,
            boolean forwarded) {
        String key = candidate.device.deviceKey;
        short slot = controllerHandler != null
                ? controllerHandler.findUniqueInputSlotForUsb(dev.getVendorId(), dev.getProductId())
                : (short) -1;
        boolean uniquelyAssociated = slot >= 0;
        boolean hasPermission = usbManager.hasPermission(dev);

        WaveformBackendRegistry.Availability policyState = WaveformBackendRegistry.ActivationPolicy.evaluate(
                candidate,
                Build.VERSION.SDK_INT,
                hasPermission,
                uniquelyAssociated,
                forwarded);

        CompanionBinding existing;
        synchronized (stateLock) {
            if (stopped) {
                return;
            }
            existing = activeCompanions.get(key);
        }
        if (policyState != WaveformBackendRegistry.Availability.INITIALIZING) {
            teardownCompanion(key);
            synchronized (stateLock) {
                if (stopped) {
                    return;
                }
                registerOrUpdateRouteLocked(
                        candidate,
                        policyState,
                        slot,
                        false,
                        false,
                        policyState == WaveformBackendRegistry.Availability.NEEDS_PERMISSION,
                        false);
            }
            return;
        }

        // A player swap has already moved the output. Keep its USB interface open.
        if (existing != null && existing.sink.isOperational()
                && (existing.playerSlot == slot || (controllerHandler != null
                && controllerHandler.companionWaveformSlot(existing.sink) == slot))) {
            synchronized (stateLock) {
                if (stopped || activeCompanions.get(key) != existing) return;
                if (existing.playerSlot != slot) {
                    activeCompanions.put(key, new CompanionBinding(existing.token, slot, existing.sink));
                }
                registerOrUpdateRouteLocked(
                        candidate,
                        WaveformBackendRegistry.Availability.READY,
                        slot,
                        existing.sink.isPlaybackActive(),
                        existing.sink.isTesting(),
                        false,
                        existing.sink.canTest());
            }
            return;
        }

        teardownCompanion(key);
        long token;
        long openGen;
        CountDownLatch openLatch;
        synchronized (stateLock) {
            if (stopped || forwardedDeviceKeys.contains(key)) {
                return;
            }
            token = ensureRouteTokenLocked(candidate, WaveformBackendRegistry.Availability.INITIALIZING, slot);
            openGen = generation;
            openLatch = new CountDownLatch(1);
            inFlightOpens.put(key, openLatch);
        }

        try {
            UsbWaveformSink sink = openKishi(dev, candidate.capability);
            if (sink == null) {
                boolean shouldMarkFailed;
                synchronized (stateLock) {
                    shouldMarkFailed = !stopped && generation == openGen && !forwardedDeviceKeys.contains(key);
                }
                if (shouldMarkFailed) {
                    catalog.updateAvailability(
                            key, token, WaveformBackendRegistry.Availability.FAILED, slot, false, false);
                }
                return;
            }
            sink.setOnPlaybackChanged(active -> {
                if (controllerHandler != null) {
                    short current = controllerHandler.companionWaveformSlot(sink);
                    if (current >= 0) controllerHandler.setHardwareWaveformActive(current, active);
                }
                catalog.updateActivity(key, token, active, sink.isTesting());
                notifyChanged();
            });
            sink.setOnTestStateChanged(isTesting -> {
                catalog.updateActivity(key, token, sink.isPlaybackActive(), isTesting);
                notifyChanged();
            });
            sink.setOnFailure(() -> scheduleFailureHandling(key, token, slot, sink));

            boolean forwardedNow = isForwarded.test(dev);
            CompanionBinding binding = null;
            synchronized (stateLock) {
                if (!stopped && generation == openGen && !forwardedNow && !forwardedDeviceKeys.contains(key)) {
                    binding = new CompanionBinding(token, slot, sink);
                    activeCompanions.put(key, binding);
                }
            }
            if (binding == null) {
                sink.setOnFailure(null);
                sink.setOnTestStateChanged(null);
                sink.setOnPlaybackChanged(null);
                sink.stop();
                return;
            }
            if (controllerHandler != null) {
                register(slot, sink);
            }
            boolean stillActive;
            synchronized (stateLock) {
                stillActive = !stopped && activeCompanions.get(key) == binding;
            }
            if (!stillActive) {
                if (controllerHandler != null) {
                    unregister(slot, sink);
                }
                return;
            }
            catalog.updateAvailability(
                    key, token, WaveformBackendRegistry.Availability.READY, slot, false, sink.canTest());
        } finally {
            inFlightOpens.remove(key, openLatch);
            openLatch.countDown();
        }
    }

    private UsbWaveformSink openKishi(UsbDevice dev, WaveformBackendRegistry.Capability capability) {
        if (Build.VERSION.SDK_INT < Build.VERSION_CODES.O) {
            return null;
        }
        return WaveformBackendRegistry.PROFILE_RAZER_KISHI_FRAMES.equals(capability.profileId)
                ? KishiFrameHapticsSink.open(usbManager, dev, capability.matchedInterfaceId)
                : KishiUsbHapticsSink.open(usbManager, dev);
    }

    /** The stream's haptics go to the sink, and a game's ordinary vibration too where the sink plays that as well. */
    private void register(short slot, UsbWaveformSink sink) {
        controllerHandler.registerCompanionWaveformSink(slot, sink);
        if (sink instanceof UsbRumbleSink) {
            controllerHandler.registerCompanionRumbleSink(slot, (UsbRumbleSink) sink);
        }
    }

    private void unregister(short slot, UsbWaveformSink sink) {
        controllerHandler.unregisterCompanionWaveformSink(slot, sink);
        if (sink instanceof UsbRumbleSink) {
            controllerHandler.unregisterCompanionRumbleSink(slot, (UsbRumbleSink) sink);
        }
    }

    private void scheduleFailureHandling(
            String key, long token, short slot, UsbWaveformSink failedSink) {
        if (stopped) {
            return;
        }
        try {
            ioExecutor.execute(() -> handleCompanionFailure(key, token, slot, failedSink));
        } catch (RejectedExecutionException ignored) {
        }
    }

    private void handleCompanionFailure(
            String key, long token, short slot, UsbWaveformSink failedSink) {
        if (stopped) {
            return;
        }
        boolean removed = false;
        synchronized (stateLock) {
            if (stopped) {
                return;
            }
            CompanionBinding cur = activeCompanions.get(key);
            if (cur != null && cur.sink == failedSink && cur.token == token) {
                activeCompanions.remove(key);
                slot = cur.playerSlot;
                removed = true;
            }
        }
        if (removed) {
            if (controllerHandler != null) {
                unregister(slot, failedSink);
            }
            catalog.updateAvailability(
                    key, token, WaveformBackendRegistry.Availability.FAILED, slot, false, false);
            catalog.updateActivity(key, token, false, false);
            notifyChanged();
        }
    }

    private long ensureRouteTokenLocked(
            WaveformBackendRegistry.Candidate candidate,
            WaveformBackendRegistry.Availability availability,
            short slot) {
        String key = candidate.device.deviceKey;
        Long existing = routeTokens.get(key);
        if (existing != null) {
            catalog.updateAvailability(key, existing, availability, slot, false, false);
            return existing;
        }
        long token = catalog.register(new WaveformBackendRegistry.RouteSnapshot(
                0L,
                key,
                candidate.capability.profileId,
                candidate.capability.displayName,
                candidate.capability.transportDetail,
                candidate.capability.ownership,
                availability,
                slot,
                false,
                false,
                false,
                false));
        routeTokens.put(key, token);
        return token;
    }

    private void registerOrUpdateRouteLocked(
            WaveformBackendRegistry.Candidate candidate,
            WaveformBackendRegistry.Availability availability,
            short slot,
            boolean playbackActive,
            boolean testing,
            boolean canRequestPermission,
            boolean canTest) {
        String key = candidate.device.deviceKey;
        Long existing = routeTokens.get(key);
        if (existing == null) {
            long token = catalog.register(new WaveformBackendRegistry.RouteSnapshot(
                    0L,
                    key,
                    candidate.capability.profileId,
                    candidate.capability.displayName,
                    candidate.capability.transportDetail,
                    candidate.capability.ownership,
                    availability,
                    slot,
                    playbackActive,
                    testing,
                    canRequestPermission,
                    canTest));
            routeTokens.put(key, token);
        } else {
            catalog.updateAvailability(key, existing, availability, slot, canRequestPermission, canTest);
            catalog.updateActivity(key, existing, playbackActive, testing);
        }
    }

    private void teardownCompanion(String deviceKey) {
        UsbWaveformSink stopping = stoppingCompanions.get(deviceKey);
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

    /** Returns immutable route snapshots for UI display (Control Center Waveform Haptics sheet). */
    public List<WaveformBackendRegistry.RouteSnapshot> getRoutes() {
        return catalog.snapshot();
    }

    /** Requests explicit Android USB permission for a route when the user clicks Grant. */
    public boolean requestPermission(String deviceKey) {
        if (stopped || usbManager == null || deviceKey == null) {
            return false;
        }
        UsbDevice dev;
        synchronized (stateLock) {
            if (stopped) {
                return false;
            }
            dev = discoveredDevices.get(deviceKey);
        }
        if (dev == null) {
            return false;
        }
        if (usbManager.hasPermission(dev)) {
            if (DualSenseController.canClaimDevice(dev)) {
                UsbDriverService.claimDualSenseForWaveform(dev);
            }
            refresh();
            return true;
        }
        int flags = PendingIntent.FLAG_UPDATE_CURRENT;
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.S) {
            flags |= PendingIntent.FLAG_MUTABLE;
        }
        Intent intent = new Intent(ACTION_WAVEFORM_USB_PERMISSION);
        intent.setPackage(appContext.getPackageName());
        PendingIntent pi = PendingIntent.getBroadcast(appContext, dev.getDeviceId(), intent, flags);
        try {
            usbManager.requestPermission(dev, pi);
            return true;
        } catch (RuntimeException e) {
            LimeLog.warning("Waveform USB permission request failed: " + e.getMessage());
            return false;
        }
    }

    /** Starts or cancels the L->R hardware waveform test pulse for a route without blocking UI. */
    public void toggleTestPulse(String deviceKey) {
        if (stopped || deviceKey == null) {
            return;
        }
        try {
            ioExecutor.execute(() -> runToggleTestPulse(deviceKey));
        } catch (RejectedExecutionException ignored) {
        }
    }

    private void runToggleTestPulse(String deviceKey) {
        if (stopped) {
            return;
        }
        CompanionBinding companion;
        Long tok;
        synchronized (stateLock) {
            if (stopped) {
                return;
            }
            companion = activeCompanions.get(deviceKey);
            tok = routeTokens.get(deviceKey);
        }
        if (companion != null) {
            if (companion.sink.isTesting()) {
                companion.sink.cancelTest();
            } else {
                companion.sink.testChannels();
            }
            if (tok != null) {
                catalog.updateActivity(deviceKey, tok, companion.sink.isPlaybackActive(), companion.sink.isTesting());
            }
            notifyChanged();
            return;
        }
        if (controllerHandler == null) {
            return;
        }
        DualSenseController ds = controllerHandler.findDualSenseByUsbName(deviceKey);
        if (ds != null && ds.isWaveformReady()) {
            if (ds.isWaveformTesting()) {
                ds.cancelWaveformTest();
            } else {
                ds.testWaveformChannels();
            }
            if (tok != null) {
                catalog.updateActivity(deviceKey, tok, ds.isWaveformActive(), ds.isWaveformTesting());
            }
            notifyChanged();
        }
    }

    /** Cancels any active waveform test pulses off the UI thread (e.g. when Control Center sheet closes). */
    public void cancelAllTests() {
        if (stopped) {
            return;
        }
        try {
            ioExecutor.execute(this::runCancelAllTests);
        } catch (RejectedExecutionException ignored) {
        }
    }

    private void runCancelAllTests() {
        if (stopped) {
            return;
        }
        List<CompanionBinding> bindings;
        synchronized (stateLock) {
            if (stopped) {
                return;
            }
            bindings = new ArrayList<>(activeCompanions.values());
        }
        for (CompanionBinding binding : bindings) {
            binding.sink.cancelTest();
        }
        if (controllerHandler != null) {
            Map<String, DualSenseController> activeDualSenses = new HashMap<>();
            Map<String, Short> slots = new HashMap<>();
            controllerHandler.collectActiveDualSenses(activeDualSenses, slots);
            for (DualSenseController ds : activeDualSenses.values()) {
                ds.cancelWaveformTest();
            }
        }
        notifyChanged();
    }

    private void notifyChanged() {
        Runnable listener = onRoutesChanged;
        if (listener != null) {
            mainHandler.post(listener);
        }
    }
}

package com.limelight.binding.input;

import android.annotation.SuppressLint;
import android.annotation.TargetApi;
import android.content.Context;
import android.content.Intent;
import android.content.IntentFilter;
import android.hardware.Sensor;
import android.hardware.SensorManager;
import android.hardware.lights.Light;
import android.hardware.lights.LightState;
import android.hardware.lights.LightsManager;
import android.hardware.lights.LightsRequest;
import android.os.BatteryManager;
import android.os.Build;
import android.view.InputDevice;
import android.view.MotionEvent;
import android.widget.Toast;

import com.limelight.LimeLog;
import com.limelight.R;
import com.limelight.binding.input.driver.AbstractController;
import com.limelight.binding.input.driver.SteamController2026Driver;
import com.limelight.binding.input.haptics.UsbRumbleSink;
import com.limelight.nvstream.jni.MoonBridge;
import com.limelight.nvstream.jni.NightjarInputJni;
import com.limelight.ui.StreamMessages;

import org.cgutman.shieldcontrollerextensions.SceChargingState;
import org.cgutman.shieldcontrollerextensions.SceManager;
import org.cgutman.shieldcontrollerextensions.SceConnectionType;

import java.util.ArrayList;
import java.util.Set;
import java.util.concurrent.ConcurrentHashMap;

/**
 * Handles {@link ControllerHandler.InputDeviceContext} and {@link ControllerHandler.UsbDeviceContext}
 * arrivals, battery polling, RGB LED sessions, context migration on device reconfiguration, and
 * teardown for {@link ControllerHandler}.
 *
 * <p>Android's own controllers are not asked for their battery, from Moonlight V+ (qiin2333, GPL-3.0), commit a15a1abd (#1016).
 */
final class ControllerContextLifecycle {
    private final ControllerHandler handler;
    private final int[] batteryOut = new int[2];
    // A controller's charge takes precedence over phone fallback on a shared slot.
    // Arrival order breaks ties. Never hold this lock over a device query.
    private final long[] batteryOwners = new long[ControllerHandler.MAX_GAMEPADS];
    // Selection may change several times while reads are pending. Only a packet sent to
    // the host changes the comparison point for that slot. Never retain device contexts.
    private final PublishedBattery[] published = new PublishedBattery[ControllerHandler.MAX_GAMEPADS];

    private static final class PublishedBattery {
        final long order;
        final boolean phone;
        final ControllerHandler.BatteryReading reading;
        final byte state, percentage;

        PublishedBattery(long order, boolean phone, ControllerHandler.BatteryReading reading, byte state, byte percentage) {
            this.order = order;
            this.phone = phone;
            this.reading = reading;
            this.state = state;
            this.percentage = percentage;
        }
    }

    private long batterySequence;
    private final float[] sceCapOut = new float[1];
    // Lazily cached host device battery presence (-1 unknown, 0 absent, 1 present) so USB/BLE
    // hot paths never invoke synchronous registerReceiver(null, ACTION_BATTERY_CHANGED) IPCs.
    private volatile int cachedHasDeviceBattery = -1;
    private final ConcurrentHashMap<ControllerHandler.UsbDeviceContext, UsbContextCache> usbContextCaches =
            new ConcurrentHashMap<>();
    private final Set<ControllerHandler.UsbDeviceContext> arrivalDeferLogged =
            ConcurrentHashMap.newKeySet();
    private static final int MAX_PENDING_USB_BATTERIES = 32;
    private long nextPendingUsbBatterySeq; // guarded by synchronized (handler)
    private final ConcurrentHashMap<Integer, PendingUsbBattery> pendingUsbBatteries =
            new ConcurrentHashMap<>();

    private static final class PendingUsbBattery {
        final byte state;
        final byte percentage;
        final long seq;

        PendingUsbBattery(byte state, byte percentage, long seq) {
            this.state = state;
            this.percentage = percentage;
            this.seq = seq;
        }
    }

    static final class UsbContextCache {
        final AbstractController device;
        final byte deviceType;
        final short rawCapabilities;
        final SensorManager deviceSensors;
        final ControllerButtonMap buttonMap;
        final byte connectAs;
        final boolean reportDeviceBattery;

        final byte arrivalType;
        final short capabilities;
        final short scopedSc26Capabilities;
        final boolean dropsMotionAndTouchpad;

        UsbContextCache(AbstractController device, byte deviceType, short rawCapabilities,
                        SensorManager deviceSensors, ControllerButtonMap buttonMap,
                        byte connectAs, boolean reportDeviceBattery,
                        byte arrivalType, short capabilities, short scopedSc26Capabilities,
                        boolean dropsMotionAndTouchpad) {
            this.device = device;
            this.deviceType = deviceType;
            this.rawCapabilities = rawCapabilities;
            this.deviceSensors = deviceSensors;
            this.buttonMap = buttonMap;
            this.connectAs = connectAs;
            this.reportDeviceBattery = reportDeviceBattery;
            this.arrivalType = arrivalType;
            this.capabilities = capabilities;
            this.scopedSc26Capabilities = scopedSc26Capabilities;
            this.dropsMotionAndTouchpad = dropsMotionAndTouchpad;
        }

        boolean matches(AbstractController device, byte deviceType, short rawCapabilities,
                        SensorManager deviceSensors, ControllerButtonMap buttonMap,
                        byte connectAs, boolean reportDeviceBattery) {
            return this.device == device
                    && this.deviceType == deviceType
                    && this.rawCapabilities == rawCapabilities
                    && this.deviceSensors == deviceSensors
                    && this.buttonMap == buttonMap
                    && this.connectAs == connectAs
                    && this.reportDeviceBattery == reportDeviceBattery;
        }
    }

    ControllerContextLifecycle(ControllerHandler handler) {
        this.handler = handler;
    }

    void initAttachedGamepadFlag() {
        for (int id : InputDevice.getDeviceIds()) {
            InputDevice dev = InputDevice.getDevice(id);
            if (dev == null) continue;
            handler.classifier.logControllerCandidate(dev);
            if ((dev.getSources() & InputDevice.SOURCE_JOYSTICK) != 0 ||
                    (dev.getSources() & InputDevice.SOURCE_GAMEPAD) != 0) {
                if (ControllerDeviceClassifier.getMotionRangeForJoystickAxis(dev, MotionEvent.AXIS_X) != null &&
                        ControllerDeviceClassifier.getMotionRangeForJoystickAxis(dev, MotionEvent.AXIS_Y) != null) {
                    handler.hasGameController = true;
                }
            }
        }
    }

    void initNoDeviceContext(ControllerHandler.InputDeviceContext context, short controllerNumber) {
        context.leftStickXAxis = MotionEvent.AXIS_X;
        context.leftStickYAxis = MotionEvent.AXIS_Y;
        context.leftStickDeadzoneRadius = (float) handler.stickDeadzone;
        context.rightStickXAxis = MotionEvent.AXIS_Z;
        context.rightStickYAxis = MotionEvent.AXIS_RZ;
        context.rightStickDeadzoneRadius = (float) handler.stickDeadzone;
        context.stickOuterDeadzone = handler.stickOuterDeadzone;
        context.triggerDeadzone = handler.triggerDeadzone;
        context.leftTriggerAxis = MotionEvent.AXIS_BRAKE;
        context.rightTriggerAxis = MotionEvent.AXIS_GAS;
        context.hatXAxis = MotionEvent.AXIS_HAT_X;
        context.hatYAxis = MotionEvent.AXIS_HAT_Y;
        context.controllerNumber = controllerNumber;
        context.assignedControllerNumber = true;
        context.external = false;
        // Some devices (GPD XD) send back with device ID == 0; ignore those on the default context.
        context.ignoreBack = true;
    }

    void stopHandler() {
        if (handler.stopped) return;
        handler.stopped = true;
        handler.heldRemoteKeys.clear();
        TouchGyroSensor aim = handler.motion.localAim;
        if (aim != null) handler.activityContext.runOnUiThread(aim::close);
        handler.motion.retireOnscreenMotion();
        handler.presenceListener = null;
        handler.inputManager.unregisterInputDeviceListener(handler);
        for (ControllerHandler.InputDeviceContext deviceContext : handler.inputDeviceContexts.values()) {
            deviceContext.destroy();
        }
        // Waits for a USB rumble write under way; one that comes after sees the handler stopped.
        synchronized (handler.usbRumbleLock) {
            for (ControllerHandler.UsbDeviceContext deviceContext : handler.usbDeviceContexts.values()) {
                deviceContext.device.stop();
                deviceContext.destroy();
            }
        }
        handler.usbDeviceContexts.clear();
        usbContextCaches.clear();
        arrivalDeferLogged.clear();
        pendingUsbBatteries.clear();
        handler.waveformControllers.clear();
        handler.refreshWaveformControllerSnapshot();
        handler.companionWaveformSinks.clear();
        for (UsbRumbleSink sink : new ArrayList<>(handler.companionRumbleSinks.values())) {
            sink.stop();
        }
        handler.companionRumbleSinks.clear();
        handler.inputDeviceContexts.clear();
        handler.joyCon.clear();
        handler.defaultContext.destroy();
        if (handler.handheldContext != handler.defaultContext) handler.handheldContext.destroy();
        handler.deviceVibratorForPlayerOne = false;
        handler.rumble.cancelPendingSteamHaptics();
        // Post secondary-state clear off the main thread so stop() never blocks on rumbleLock
        // while a slow HID/SCE rumble call is still in flight.
        handler.backgroundThreadHandler.post(handler.rumble::clearSecondaryState);
        if (handler.deviceVibrator != null) {
            handler.deviceVibrator.cancel();
        }
    }

    void destroyHandler() {
        if (!handler.stopped) {
            handler.stop();
        }
        handler.mainThreadHandler.removeCallbacksAndMessages(null);
        handler.backgroundThreadHandler.removeCallbacksAndMessages(null);
        handler.sceManager.stop();
        handler.quitBackgroundThread();
        handler.hostOutputs.quit();
        handler.motionSensorThread.quit();
        if (handler.slotStateHandle != 0L) {
            NightjarInputJni.slotStateDestroy(handler.slotStateHandle);
            handler.slotStateHandle = 0L;
        }
        if (handler.usbInputStateHandle != 0L) {
            NightjarInputJni.usbInputStateDestroy(handler.usbInputStateHandle);
            handler.usbInputStateHandle = 0L;
        }
        if (handler.rumbleStateHandle != 0L) {
            NightjarInputJni.rumbleStateDestroy(handler.rumbleStateHandle);
            handler.rumbleStateHandle = 0L;
        }
    }

    /** Reads the Android host device's battery status and level, or null if no battery is present (e.g. Android TV). */
    static ControllerHandler.BatteryReading readDeviceBattery(Context context) {
        if (context == null) return null;
        Intent battery = null;
        try {
            battery = context.registerReceiver(null, new IntentFilter(Intent.ACTION_BATTERY_CHANGED));
        } catch (RuntimeException ignored) {
            return null;
        }
        if (battery == null || !battery.getBooleanExtra(BatteryManager.EXTRA_PRESENT, true)) {
            return null;
        }
        int level = battery.getIntExtra(BatteryManager.EXTRA_LEVEL, -1);
        int scale = battery.getIntExtra(BatteryManager.EXTRA_SCALE, -1);
        if (level < 0 || scale <= 0) {
            return null;
        }
        int status = battery.getIntExtra(BatteryManager.EXTRA_STATUS, BatteryManager.BATTERY_STATUS_UNKNOWN);
        float capacity = Math.max(0f, Math.min(1f, level / (float) scale));
        return new ControllerHandler.BatteryReading(status, capacity);
    }

    boolean hasDeviceBattery() {
        int cached = cachedHasDeviceBattery;
        if (cached < 0) {
            cached = readDeviceBattery(handler.activityContext) != null ? 1 : 0;
            cachedHasDeviceBattery = cached;
        }
        return cached != 0;
    }

    // Android's own InputDevice.getBatteryState() is never asked. While a slow pad answers, Android 12 and 13
    // stop all touch, keys and pads (InputReader and EventHub hold their locks across the read), and later
    // versions still hold up the power button and a starting pen stroke (BatteryController's lock). No thread or
    // moment of ours avoids that, and the freeze can last over ten seconds (nightjar#73, moonlight-android#1395).
    // From Moonlight V+ (qiin2333, GPL-3.0), commit a15a1abd (#1016): only SHIELD's own service is read.
    final SceManager.SceDeviceListener shieldBatteryListener = new SceManager.SceDeviceListener() {
        private void refresh(int id) {
            handler.backgroundThreadHandler.post(() -> {
                ControllerHandler.InputDeviceContext pad = handler.inputDeviceContexts.getInt(id);
                if (pad != null && !handler.stopped) pad.batteryStateUpdateRunnable.run();
            });
        }

        @Override public void onDeviceAdded(int id) { refresh(id); }
        @Override public void onBatteryPercentageChanged(int id, int percentage) { refresh(id); }
        @Override public void onChargingStateChanged(int id, SceChargingState state) { refresh(id); }
        @Override public void onConnectionTypeChanged(int id, SceConnectionType type) { refresh(id); }
        @Override public void onInputDeviceIdChanged(int oldId, int id) { refresh(id); }
    };

    private ControllerHandler.BatteryReading readShieldBattery(ControllerHandler.InputDeviceContext context) {
        try {
            int batteryPercentage = handler.sceManager.getBatteryPercentage(context.inputDevice);
            SceConnectionType connectionType = handler.sceManager.getConnectionType(context.inputDevice);
            SceChargingState chargingState = handler.sceManager.getChargingState(context.inputDevice);
            int connType = connectionType == SceConnectionType.WIRED ? 1
                    : connectionType == SceConnectionType.WIRELESS ? 2
                    : connectionType == SceConnectionType.BOTH ? 3 : 0;
            int chargeState = chargingState == SceChargingState.NOT_CHARGING ? 1
                    : chargingState == SceChargingState.CHARGING ? 2 : 0;
            int status = NightjarInputJni.sceBatteryReading(batteryPercentage, connType, chargeState, sceCapOut);
            return new ControllerHandler.BatteryReading(status, sceCapOut[0]);
        } catch (RuntimeException unavailable) {
            // The service or the pad can disappear between notification and read.
            return null;
        }
    }

    // Only an arrival has unknown priority. STALE waits for the slot decision
    // before scheduling a refresh, so a newer pad with charge costs no extra read.
    enum BatterySample { IDLE, ARRIVAL, REFRESH, STALE }

    private void queueBatterySample(ControllerHandler.InputDeviceContext pad) {
        if (pad.batterySample != BatterySample.ARRIVAL) pad.batterySample = BatterySample.REFRESH;
        // A callback already dequeued before reannouncement escapes removeCallbacks().
        // Bind it to this read, so it cannot use the next arrival's token.
        long token = pad.batteryReadToken;
        pad.batteryStateUpdateRunnable = () -> runBatteryStateUpdate(pad, false, token);
        handler.backgroundThreadHandler.post(pad.batteryStateUpdateRunnable);
    }

    private static boolean hasOrMayHaveBattery(ControllerHandler.GenericControllerContext pad) {
        if (pad instanceof ControllerHandler.UsbDeviceContext) {
            return ((ControllerHandler.UsbDeviceContext) pad).reportedOwnBattery;
        }
        ControllerHandler.InputDeviceContext input = (ControllerHandler.InputDeviceContext) pad;
        // Hold an older result until the newer pad's one-off read settles.
        return input.hasPadBattery || input.batterySample == BatterySample.ARRIVAL;
    }

    private static boolean preferred(ControllerHandler.GenericControllerContext pad,
                                     ControllerHandler.GenericControllerContext best) {
        if (pad.batteryOrder == 0) return false;
        if (best == null) return true;
        boolean own = hasOrMayHaveBattery(pad);
        if (own != hasOrMayHaveBattery(best)) return own;
        return pad.batteryOrder > best.batteryOrder;
    }

    // The slot belongs to a successful arrival until detach or replacement publishes
    // the next snapshot. Teardown of the old sensors can overlap that handover.
    private ControllerHandler.GenericControllerContext selectBatteryOwner(
            short slot, ControllerHandler.GenericControllerContext best) {
        for (ControllerHandler.InputDeviceContext pad : handler.inputDeviceContexts.valuesSnapshot()) {
            if (pad.external && pad.assignedControllerNumber && pad.controllerNumber == slot &&
                    (!pad.destroyed || pad.batteryReadToken == 0) && preferred(pad, best)) best = pad;
        }
        for (ControllerHandler.UsbDeviceContext pad : handler.usbDeviceContexts.valuesSnapshot()) {
            if (!pad.destroyed && !pad.arrivalPending && pad.assignedControllerNumber && pad.controllerNumber == slot
                    && preferred(pad, best)) best = pad;
        }
        batteryOwners[slot] = best == null ? 0 : best.batteryOrder;
        return best;
    }

    void claimBatterySlot(ControllerHandler.GenericControllerContext context) {
        synchronized (batteryOwners) {
            context.batteryOrder = context.batteryReadToken = ++batterySequence;
            selectBatteryOwner(context.controllerNumber, context);
        }
    }

    /** The pads on two numbers change places, with what each tells of its battery. {@code b} may have none. */
    void exchangeNumbers(java.util.List<ControllerHandler.GenericControllerContext> onA, short a,
                         java.util.List<ControllerHandler.GenericControllerContext> onB, short b) {
        synchronized (batteryOwners) {
            for (ControllerHandler.GenericControllerContext pad : onA) pad.controllerNumber = b;
            for (ControllerHandler.GenericControllerContext pad : onB) pad.controllerNumber = a;
            long owner = batteryOwners[a];
            batteryOwners[a] = batteryOwners[b];
            batteryOwners[b] = owner;
            published[a] = published[b] = null;
        }
    }

    private boolean ownsBatterySlot(ControllerHandler.GenericControllerContext context) {
        return context.batteryOrder != 0 && context.batteryOrder == batteryOwners[context.controllerNumber];
    }

    // Built-in and touch controls have their own arrival on handback. A physical pad that
    // stayed connected needs a fresh sample without re-announcing its buttons or axes.
    void detachController(int id, ControllerHandler.GenericControllerContext removed,
                          ControllerHandler.InputDeviceContext reannouncing) {
        synchronized (batteryOwners) {
            // A finishing read must not see the new device list before the handback.
            if (removed instanceof ControllerHandler.UsbDeviceContext) {
                handler.usbDeviceContexts.remove(id, removed);
            } else {
                handler.inputDeviceContexts.remove(id, removed);
            }
            if (!removed.assignedControllerNumber) return;
            short slot = removed.controllerNumber;
            // A paired half will get its own sample after the solo arrival. Retire
            // queued or in-flight results before motor teardown can let them finish.
            if (reannouncing != null) reannouncing.batteryReadToken = 0;
            PublishedBattery last = published[slot];
            if (last != null && last.order == removed.batteryOrder) {
                // A pending arrival may own the slot without ever reporting charge.
                // Invalidate the fallbacks now, but read only the eventual winner.
                for (ControllerHandler.InputDeviceContext pad : handler.inputDeviceContexts.valuesSnapshot()) {
                    if (pad.external && pad.assignedControllerNumber && pad.controllerNumber == slot &&
                            pad.batterySample == BatterySample.IDLE) {
                        pad.batterySample = BatterySample.STALE;
                    }
                }
            }
            boolean owner = ownsBatterySlot(removed);
            removed.batteryOrder = 0;
            if (!owner) return;
            ControllerHandler.GenericControllerContext previous = selectBatteryOwner(slot, null);
            if (previous == null || handler.stopped) return;
            if (previous instanceof ControllerHandler.UsbDeviceContext) previous.batteryReadToken = ++batterySequence;
            resumeBattery(previous);
        }
    }

    // Withdrawal and completion of a provisional read can hand back the same slot.
    // Reuse an outstanding sample and never replay a reading marked stale on detach.
    private void resumeBattery(ControllerHandler.GenericControllerContext winner) {
        if (winner.batteryReadToken == 0) return;
        if (winner instanceof ControllerHandler.UsbDeviceContext) {
            resumeUsbBattery((ControllerHandler.UsbDeviceContext) winner);
            return;
        }
        ControllerHandler.InputDeviceContext pad = (ControllerHandler.InputDeviceContext) winner;
        if (pad.batterySample == BatterySample.ARRIVAL || pad.batterySample == BatterySample.REFRESH) return;
        if (pad.batterySample == BatterySample.STALE) {
            pad.batteryReadToken = ++batterySequence;
            handler.backgroundThreadHandler.removeCallbacks(pad.deviceBatteryUpdateRunnable);
            queueBatterySample(pad);
        } else if (pad.padReading != null) {
            handler.sendControllerBatteryPacket(pad, pad.padReading);
        } else if (!pad.hasPadBattery && handler.prefConfig.reportDeviceBattery) {
            // Read only the phone when the grip was silent behind a pad with charge.
            schedulePhonePoll(pad.deviceBatteryUpdateRunnable, 0);
        }
    }

    private void resumeUsbBattery(ControllerHandler.UsbDeviceContext pad) {
        UsbContextCache cache = usbContextCaches.get(pad);
        if (pad.reportedOwnBattery) {
            PublishedBattery last = published[pad.controllerNumber];
            if (last == null || last.order != pad.batteryOrder || last.phone ||
                    last.state != pad.batteryState || last.percentage != pad.batteryPercentage) {
                publishBattery(pad, false, null, pad.batteryState, pad.batteryPercentage);
            }
        } else if (handler.prefConfig.reportDeviceBattery && cache != null &&
                (cache.rawCapabilities & MoonBridge.LI_CCAP_BATTERY_STATE) == 0) {
            schedulePhonePoll(pad.batteryStateUpdateRunnable, 0);
        }
    }

    // Called under batteryOwners. Both phone timers use the same serial worker.
    // If a poll was already dequeued when a handback posted another, its fresh
    // reading satisfies both requests. Replace the pending request on rearm too.
    private void schedulePhonePoll(Runnable poll, long delayMs) {
        handler.backgroundThreadHandler.removeCallbacks(poll);
        handler.backgroundThreadHandler.postDelayed(poll, delayMs);
    }

    void runUsbBatteryStateUpdate(ControllerHandler.UsbDeviceContext context, Runnable self) {
        long token;
        synchronized (batteryOwners) {
            if (!ownsBatterySlot(context)) return;
            token = context.batteryReadToken;
            if (context.destroyed || handler.stopped || !context.assignedControllerNumber
                    || context.reportedOwnBattery || !handler.prefConfig.reportDeviceBattery) {
                return;
            }
        }
        ControllerHandler.BatteryReading battery = readDeviceBattery(handler.activityContext);
        synchronized (batteryOwners) {
            if (!ownsBatterySlot(context) || token != context.batteryReadToken) return;
            if (context.destroyed || handler.stopped || context.reportedOwnBattery) {
                return;
            }
            if (!context.arrivalPending && battery != null) sendControllerBatteryPacket(context, battery);
            schedulePhonePoll(self, ControllerHandler.BATTERY_RECHECK_INTERVAL_MS);
        }
    }

    @SuppressLint("InlinedApi")
    void sendControllerBatteryPacket(ControllerHandler.GenericControllerContext context, ControllerHandler.BatteryReading battery) {
        // USB passes only its phone fallback through Android's battery conversion.
        boolean phone = context instanceof ControllerHandler.UsbDeviceContext ||
                !((ControllerHandler.InputDeviceContext) context).hasPadBattery;
        PublishedBattery last = published[context.controllerNumber];
        ControllerHandler.BatteryReading previous = last != null && last.order == context.batteryOrder &&
                last.phone == phone ? last.reading : null;
        if (NightjarInputJni.evaluateBatteryUpdate(handler.prefConfig.sendControllers, battery.status, battery.capacity,
                previous == null ? 0 : previous.status, previous == null ? 0 : previous.capacity, batteryOut)) {
            publishBattery(context, phone, battery, (byte) batteryOut[0], (byte) batteryOut[1]);
        }
    }

    private void publishBattery(ControllerHandler.GenericControllerContext context, boolean phone,
                                ControllerHandler.BatteryReading reading, byte state, byte percentage) {
        short slot = context.controllerNumber;
        handler.conn.sendControllerBatteryEvent((byte) slot, state, percentage);
        published[slot] = new PublishedBattery(context.batteryOrder, phone, reading, state, percentage);
    }

    void announceWithBattery(ControllerHandler.InputDeviceContext context, short mask, byte type,
                             int buttons, short capabilities, boolean sample) {
        int arrival;
        synchronized (batteryOwners) {
            arrival = ++context.batteryArrival;
            context.batteryOrder = 0;
            handler.backgroundThreadHandler.removeCallbacks(context.batteryStateUpdateRunnable);
            handler.backgroundThreadHandler.removeCallbacks(context.deviceBatteryUpdateRunnable);
        }
        int result = handler.conn.sendControllerArrivalEvent((byte) context.controllerNumber, mask,
                type, buttons, capabilities);
        // Preflight prepares the pad before the transport exists. Only a live arrival owns a sample.
        if (result != 0 || !handler.connectionStarted || !sample) return;
        synchronized (batteryOwners) {
            if (context.destroyed || handler.stopped || arrival != context.batteryArrival ||
                    (!context.external && handler.slots.sharesSlotWithExternalPad(context))) return;
            context.batterySample = BatterySample.ARRIVAL;
            claimBatterySlot(context);
            queueBatterySample(context);
        }
    }

    private boolean canSample(ControllerHandler.InputDeviceContext context, boolean deviceOnly) {
        return context.batteryReadToken != 0 && context.batteryOrder != 0 &&
                !context.destroyed && !handler.stopped && context.assignedControllerNumber
                && (context.external || !handler.slots.sharesSlotWithExternalPad(context))
                && (!deviceOnly || (ownsBatterySlot(context) && context.batterySample == BatterySample.IDLE
                && !context.hasPadBattery && handler.prefConfig.reportDeviceBattery));
    }

    // A result from a still-connected pad can finish while another arrival is being sampled.
    // Retain it for that decision, without querying Android again or sending a stale result.
    private boolean finishPadSample(ControllerHandler.InputDeviceContext context, long token,
                                    ControllerHandler.BatteryReading reading, boolean ownBattery) {
        synchronized (batteryOwners) {
            if (token != context.batteryReadToken || !canSample(context, false)) return false;
            context.batterySample = BatterySample.IDLE;
            context.hasPadBattery = ownBattery;
            context.padReading = reading;
            short slot = context.controllerNumber;
            ControllerHandler.GenericControllerContext winner = selectBatteryOwner(slot, context);
            if (winner == context) return true;
            resumeBattery(winner);
            return false;
        }
    }

    void runBatteryStateUpdate(ControllerHandler.InputDeviceContext context, boolean deviceOnly, long scheduledToken) {
        long token;
        synchronized (batteryOwners) {
            token = context.batteryReadToken;
            if (scheduledToken != 0 && scheduledToken != token) return;
            if (!canSample(context, deviceOnly)) return;
        }

        // This can block for seconds. Other pads and the main thread must be free to progress.
        ControllerHandler.BatteryReading battery = null;
        boolean shield = context.inputDevice != null && handler.sceManager.isRecognizedDevice(context.inputDevice);
        if (shield) {
            battery = readShieldBattery(context);
        }
        if (!deviceOnly && !finishPadSample(context, token, battery, shield)) return;
        if (!shield && handler.prefConfig.reportDeviceBattery) {
            battery = readDeviceBattery(handler.activityContext);
        }

        synchronized (batteryOwners) {
            if (token != context.batteryReadToken || !ownsBatterySlot(context) || !canSample(context, deviceOnly)) return;
            if (battery != null) handler.sendControllerBatteryPacket(context, battery);
            if (!shield && battery != null) {
                schedulePhonePoll(context.deviceBatteryUpdateRunnable, ControllerHandler.BATTERY_RECHECK_INTERVAL_MS);
            } else {
                handler.backgroundThreadHandler.removeCallbacks(context.deviceBatteryUpdateRunnable);
            }
        }
    }

    @TargetApi(Build.VERSION_CODES.S)
    void runLedStateUpdate(ControllerHandler.InputDeviceContext context) {
        LightsManager.LightsSession session;
        int color;
        synchronized (context) {
            if (context.destroyed || handler.stopped) {
                return;
            }
            session = context.lightsSession;
            color = context.ledArgbValue;
            if (color == 0) context.lightsSession = null;
        }
        // Binder calls like the battery read, so outside the lock destroy() takes.
        try {
            if (color == 0) {
                if (session != null) session.close();
                return;
            }
            LightState lightState = new LightState.Builder().setColor(color).build();

            // Set the RGB value for each RGB-controllable LED on the device
            boolean hasRgbLight = false;
            LightsRequest.Builder lightsRequestBuilder = new LightsRequest.Builder();
            for (Light light : context.inputDevice.getLightsManager().getLights()) {
                if (light.hasRgbControl()) {
                    lightsRequestBuilder.addLight(light, lightState);
                    hasRgbLight = true;
                }
            }

            if (hasRgbLight) {
                // Create a new light session if one doesn't already exist
                if (session == null) {
                    session = context.inputDevice.getLightsManager().openSession();
                    boolean destroyedMeanwhile;
                    synchronized (context) {
                        destroyedMeanwhile = context.destroyed || handler.stopped;
                        if (!destroyedMeanwhile) {
                            context.lightsSession = session;
                        }
                    }
                    if (destroyedMeanwhile) {
                        session.close();
                        return;
                    }
                }

                // Apply the LED changes
                session.requestLights(lightsRequestBuilder.build());
            }
        } catch (RuntimeException e) {
            LimeLog.warning("Controller lights unavailable after detach");
        }
    }

    void destroyInputDeviceContext(ControllerHandler.InputDeviceContext context) {
        context.destroyed = true;
        for (Runnable r : context.pendingButtonReleases.values()) {
            handler.mainThreadHandler.removeCallbacks(r);
        }
        context.pendingButtonReleases.clear();
        context.destroyGenericBase();

        context.cancelMotors();

        handler.mainThreadHandler.removeCallbacks(context.enableSensorRunnable);
        handler.backgroundThreadHandler.removeCallbacks(context.setLedStateRunnable);

        if (context.gyroListener != null) {
            SensorManager gsm = context.gyroListenerManager != null
                    ? context.gyroListenerManager : ControllerMotionBridge.gyroSensorManagerFor(context);
            if (gsm != null) {
                handler.motion.closeMotionListener(gsm, context.gyroListener);
            }
            context.gyroListener = null;
            context.gyroListenerManager = null;
        }
        if (context.accelListener != null) {
            if (context.sensorManager != null) {
                handler.motion.closeMotionListener(context.sensorManager, context.accelListener);
            }
            context.accelListener = null;
        }

        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.S) {
            if (context.lightsSession != null) {
                try {
                    context.lightsSession.close();
                } catch (RuntimeException e) {
                    LimeLog.warning("Error closing LightsSession: " + e.getMessage());
                }
            }
        }

        handler.backgroundThreadHandler.removeCallbacks(context.batteryStateUpdateRunnable);
        handler.backgroundThreadHandler.removeCallbacks(context.deviceBatteryUpdateRunnable);
    }

    /** The host's type and sensors can change when the device gyro moves to the new Player 1. */
    int[] describeInputDevice(ControllerHandler.InputDeviceContext context) {
        byte type;
        switch (context.inputDevice.getVendorId()) {
            case 0x045e: // Microsoft
                type = MoonBridge.LI_CTYPE_XBOX;
                break;
            case 0x054c: // Sony
                type = MoonBridge.LI_CTYPE_PS;
                break;
            case 0x057e: // Nintendo
                type = MoonBridge.LI_CTYPE_NINTENDO;
                break;
            default:
                // Consult SDL's controller type list to see if it knows
                type = MoonBridge.guessControllerType(context.inputDevice.getVendorId(), context.inputDevice.getProductId());
                break;
        }

        int[] keyCodes = ControllerHandler.androidButtonKeycodes();
        boolean[] hasKeys = new boolean[keyCodes.length];
        for (int i = 0; i < keyCodes.length; i++) {
            hasKeys[i] = context.inputDevice.hasKeys(keyCodes[i])[0];
        }
        boolean hasHatX = ControllerDeviceClassifier.getMotionRangeForJoystickAxis(context.inputDevice, MotionEvent.AXIS_HAT_X) != null;
        boolean hasHatY = ControllerDeviceClassifier.getMotionRangeForJoystickAxis(context.inputDevice, MotionEvent.AXIS_HAT_Y) != null;
        boolean hasTouchpadSource =
                (context.inputDevice.getSources() & InputDevice.SOURCE_TOUCHPAD) == InputDevice.SOURCE_TOUCHPAD;
        boolean hasClickpad = hasTouchpadSource && ControllerDeviceClassifier.hasButtonUnderTouchpad(context.inputDevice, type);
        int baseSupportedButtons = NightjarInputJni.computeBaseSupportedButtons(
                hasKeys, context.hasPaddles, context.hasShare, context.buttonMap.targetButtonFlags(),
                hasHatX, hasHatY, hasClickpad);

        JoyConControllerSupport.ArrivalContribution joyConContrib = handler.joyCon.arrivalContribution(context);
        baseSupportedButtons |= joyConContrib.supportedButtonFlags;

        short capabilities = joyConContrib.capabilities;
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.S) {
            if (context.quadVibrators) {
                capabilities |= MoonBridge.LI_CCAP_RUMBLE | MoonBridge.LI_CCAP_TRIGGER_RUMBLE;
            }
            else if (context.vibratorManager != null || context.vibrator != null) {
                capabilities |= MoonBridge.LI_CCAP_RUMBLE;
            }
            if (context.hasRgbLed) {
                capabilities |= MoonBridge.LI_CCAP_RGB_LED;
            }
        }
        if (context.leftTriggerAxis != -1 || context.rightTriggerAxis != -1) {
            capabilities |= MoonBridge.LI_CCAP_ANALOG_TRIGGERS;
        }
        if (context.sensorManager != null && context.sensorManager.getDefaultSensor(Sensor.TYPE_ACCELEROMETER) != null) {
            capabilities |= MoonBridge.LI_CCAP_ACCEL;
        }
        SensorManager gyroSm = ControllerMotionBridge.gyroSensorManagerFor(context);
        if (gyroSm != null && ControllerMotionBridge.findGyroscopeSensor(gyroSm) != null) {
            capabilities |= MoonBridge.LI_CCAP_GYRO;
        }
        if (context.vibrator != null) {
            capabilities |= MoonBridge.LI_CCAP_RUMBLE;
        }
        if (handler.sceManager.isRecognizedDevice(context.inputDevice)) {
            capabilities |= MoonBridge.LI_CCAP_RUMBLE | MoonBridge.LI_CCAP_BATTERY_STATE;
        }
        UsbRumbleSink companionRumble = handler.companionRumbleSinks.get(context.controllerNumber);
        if (companionRumble != null) {
            capabilities |= MoonBridge.LI_CCAP_RUMBLE;
            if (companionRumble.hasTriggerMotors()) {
                capabilities |= MoonBridge.LI_CCAP_TRIGGER_RUMBLE;
            }
        }
        if (context.hasPadBattery || (handler.prefConfig.reportDeviceBattery && hasDeviceBattery())) {
            capabilities |= MoonBridge.LI_CCAP_BATTERY_STATE;
        }
        if (hasTouchpadSource) {
            capabilities |= MoonBridge.LI_CCAP_TOUCHPAD;
        }
        if (handler.companionWaveformSinks.containsKey(context.controllerNumber)
                || (handler.prefConfig.waveformRumbleFallback
                && (capabilities & MoonBridge.LI_CCAP_RUMBLE) != 0)) {
            capabilities |= MoonBridge.LI_CCAP_HAPTICS_PCM;
        }

        int[] arrivalOut = new int[4];
        boolean hasMotionSensors = context.sensorManager != null || context.gyroSensorManager != null || joyConContrib.peerHasSensors;
        NightjarInputJni.computeInputDeviceArrival(
                type, baseSupportedButtons, capabilities, hasMotionSensors,
                handler.effectiveConnectAs(context.buttonMap), context.buttonMap.targetButtonFlags(),
                handler.slots.carriesTouchpadButton(context), handler.steamControlsSession, handler.onscreenOwnPlayerSession,
                context.controllerNumber, arrivalOut);
        return arrivalOut;
    }

    void sendInputDeviceArrival(ControllerHandler.InputDeviceContext context) {
        if (context.inputDevice == null) return;
        int[] arrivalOut = describeInputDevice(context);
        context.reportedType = (byte) arrivalOut[0];
        context.reportedCapabilities = (short) arrivalOut[1];
        context.supportedButtonFlags = arrivalOut[2];
        int arrivalFlags = arrivalOut[3];
        if ((arrivalFlags & 1) != 0) {
            handler.mainThreadHandler.post(() -> {
                String text = handler.activityContext.getString(R.string.toast_controller_type_changed);
                StreamMessages messages = StreamMessages.activeFor(handler.activityContext);
                if (messages != null) {
                    if (handler.prefConfig.disableWarnings) messages.note(text);
                    else messages.alert(text, Toast.LENGTH_LONG);
                } else {
                    Toast.makeText(handler.activityContext, text, Toast.LENGTH_LONG).show();
                }
            });
        }
        if ((arrivalFlags & 2) != 0) {
            context.needsClickpadEmulation = (arrivalFlags & 4) != 0;
        }
        short capabilities = context.reportedCapabilities;
        // A built-in device sharing player 1 with an external pad stays quiet, so the host
        // keeps the external pad's type, touchpad and motion.
        if (!context.external && handler.slots.sharesSlotWithExternalPad(context)) return;
        if (!handler.prefConfig.sendControllers) return;
        // Which controller it is goes first, so the host can choose its pad on arrival.
        boolean combinedJoyCon = context.joyCon != null && handler.joyCon.peer(context) != null;
        int identityProductId = JoyConPairing.effectiveIdentityProductId(
                context.vendorId, context.productId, combinedJoyCon);
        handler.conn.sendControllerIdentityEvent((byte) context.controllerNumber, context.vendorId, identityProductId);
        announceWithBattery(context, handler.getActiveControllerMask(), context.reportedType,
                context.supportedButtonFlags, capabilities, true);
    }

    void migrateInputDeviceContext(ControllerHandler.InputDeviceContext target,
                                   ControllerHandler.InputDeviceContext oldContext) {
        // First, as letting Start go may itself wait among the releases below
        handler.buttons.endStartTap(oldContext);
        for (Runnable r : new ArrayList<>(oldContext.pendingButtonReleases.values())) {
            handler.mainThreadHandler.removeCallbacks(r);
            r.run();
        }
        target.reportedType = oldContext.reportedType;
        target.reportedCapabilities = oldContext.reportedCapabilities;
        target.supportedButtonFlags = oldContext.supportedButtonFlags;
        target.handheldControls = oldContext.handheldControls;
        target.inputMap = oldContext.inputMap;
        target.leftTrigger = oldContext.leftTrigger;
        target.rightTrigger = oldContext.rightTrigger;
        target.leftStickX = oldContext.leftStickX;
        target.leftStickY = oldContext.leftStickY;
        target.rightStickX = oldContext.rightStickX;
        target.rightStickY = oldContext.rightStickY;
        target.pressedButtons.putAll(oldContext.pressedButtons);
        target.startDownTime = oldContext.startDownTime;
        target.lastLbUpTime = oldContext.lastLbUpTime;
        target.lastRbUpTime = oldContext.lastRbUpTime;
        target.emulatingButtonFlags = oldContext.emulatingButtonFlags;
        target.pendingExit = oldContext.pendingExit;
        target.hasSelect |= oldContext.hasSelect;
        target.hasMode |= oldContext.hasMode;
        target.leftTriggerAxisUsed = oldContext.leftTriggerAxisUsed && target.leftTriggerAxis == oldContext.leftTriggerAxis;
        target.rightTriggerAxisUsed = oldContext.rightTriggerAxisUsed && target.rightTriggerAxis == oldContext.rightTriggerAxis;
        target.hatXAxisUsed = oldContext.hatXAxisUsed && target.hatXAxis == oldContext.hatXAxis;
        target.hatYAxisUsed = oldContext.hatYAxisUsed && target.hatYAxis == oldContext.hatYAxis;
        target.mouseEmulationActive = oldContext.mouseEmulationActive;
        int oldMouseLastInputMap;
        boolean oldMouseFixedStepHeld;
        int oldMouseStep;
        long oldMouseLastTickNs;
        final MouseDeltaAccumulator oldMoveX = new MouseDeltaAccumulator();
        final MouseDeltaAccumulator oldMoveY = new MouseDeltaAccumulator();
        final MouseDeltaAccumulator oldScrollV = new MouseDeltaAccumulator();
        final MouseDeltaAccumulator oldScrollH = new MouseDeltaAccumulator();
        synchronized (oldContext.mousePacketLock) {
            oldMouseLastInputMap = oldContext.mouseEmulationLastInputMap;
            oldMouseFixedStepHeld = oldContext.mouseEmulationFixedStepHeld;
            oldMouseStep = oldContext.mouseEmulationStep;
            oldMouseLastTickNs = oldContext.mouseEmulationLastTickNs;
            oldMoveX.copyFrom(oldContext.mouseMoveAccumX);
            oldMoveY.copyFrom(oldContext.mouseMoveAccumY);
            oldScrollV.copyFrom(oldContext.mouseScrollVAccum);
            oldScrollH.copyFrom(oldContext.mouseScrollHAccum);
            oldContext.mouseEmulationLastInputMap = 0;
            oldContext.mouseEmulationFixedStepHeld = false;
        }
        synchronized (target.mousePacketLock) {
            target.mouseEmulationLastInputMap = oldMouseLastInputMap;
            target.mouseEmulationFixedStepHeld = oldMouseFixedStepHeld;
            target.mouseEmulationStep = oldMouseStep;
            target.mouseEmulationLastTickNs = oldMouseLastTickNs;
            target.mouseMoveAccumX.copyFrom(oldMoveX);
            target.mouseMoveAccumY.copyFrom(oldMoveY);
            target.mouseScrollVAccum.copyFrom(oldScrollV);
            target.mouseScrollHAccum.copyFrom(oldScrollH);
        }
        int oldGuideBits = oldContext.guideHold.stateBits();
        android.view.KeyEvent oldGuideHeldDown = oldContext.guideHeldDown;
        boolean oldGuideTapping = oldContext.guideTapping;
        boolean oldQuitComboPending = oldContext.quitComboPending;
        int oldQuitButtons = oldContext.quitButtons;
        boolean oldGuideTapPending = oldContext.guideTapEnd != null;
        oldContext.guideHeldDown = null;
        handler.padShortcuts.move(oldContext, target);
        handler.padCombos.move(oldContext, target);

        target.lowFreqMotor = oldContext.lowFreqMotor;
        target.highFreqMotor = oldContext.highFreqMotor;
        target.leftTriggerMotor = oldContext.leftTriggerMotor;
        target.rightTriggerMotor = oldContext.rightTriggerMotor;

        synchronized (oldContext) {
            // Take ownership of the sensor and light sessions
            if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.S) {
                target.lightsSession = oldContext.lightsSession;
                oldContext.lightsSession = null;
            }
            target.ledArgbValue = oldContext.ledArgbValue;
            synchronized (batteryOwners) {
                // Keep the old source visible but retire its reads before tearing down
                // the device. Vendor calls below must run outside the battery lock.
                oldContext.batteryReadToken = 0;
            }
            target.gyroReportRateHz = oldContext.gyroReportRateHz;
            target.accelReportRateHz = oldContext.accelReportRateHz;

            // Don't release the controller number, because we will carry it over if it is present.
            // We also want to make sure the change is invisible to the host PC to avoid an add/remove
            // cycle for the gamepad which may break some games.
            oldContext.destroy();
        }

        // Copy over existing controller number state
        target.assignedControllerNumber = oldContext.assignedControllerNumber;
        target.reservedControllerNumber = oldContext.reservedControllerNumber;
        target.controllerNumber = oldContext.controllerNumber;

        target.guideHold.setStateBits(oldGuideBits);
        target.guideHeldDown = oldGuideHeldDown;
        target.guideTapping = oldGuideTapping;
        target.quitComboPending = oldQuitComboPending;
        target.quitButtons = oldQuitButtons;
        if (oldGuideBits == 1 && handler.prefConfig.guideMenuHoldMs > 0 && !handler.stopped) {
            long elapsed = oldGuideHeldDown != null
                    ? Math.max(0L, android.os.SystemClock.uptimeMillis() - oldGuideHeldDown.getEventTime()) : 0L;
            long remaining = Math.max(0L, handler.prefConfig.guideMenuHoldMs - elapsed);
            handler.mainThreadHandler.postDelayed(target.guideHoldRunnable, remaining);
        }
        if (oldGuideTapPending && !handler.stopped) {
            Runnable end = new Runnable() {
                @Override public void run() {
                    if (target.guideTapEnd != this) return;
                    target.guideTapEnd = null;
                    target.guideTapping = false;
                    if (!handler.stopped) {
                        target.inputMap &= ~com.limelight.nvstream.input.ControllerPacket.SPECIAL_BUTTON_FLAG;
                        handler.sendControllerInputPacket(target);
                    }
                }
            };
            target.guideTapEnd = end;
            handler.mainThreadHandler.postDelayed(end, ControllerHandler.MINIMUM_BUTTON_DOWN_TIME_MS);
        }

        if (target.mouseEmulationActive) {
            handler.mainThreadHandler.postDelayed(target.mouseEmulationRunnable, target.mouseEmulationReportPeriod);
        }

        // We may have set this device to use the built-in sensor manager (for all sensors or gyro-only).
        if (oldContext.sensorManager == handler.deviceSensorManager) {
            target.sensorManager = handler.deviceSensorManager;
        }
        if (oldContext.gyroSensorManager == handler.deviceSensorManager) {
            target.gyroSensorManager = handler.deviceSensorManager;
        }

        // Copy state initialized in reportControllerArrival()
        target.needsClickpadEmulation = oldContext.needsClickpadEmulation;

        // Re-enable sensors on the new context
        target.enableSensors();

        // Refresh the LED state if it's set. We don't know if there was a pending LED state
        // callback when the context was migrated, so we'll reset it just to be safe. The old
        // context may still have been opening its session, which it closes when it finds itself
        // destroyed, so a colour without a session counts too.
        if (target.lightsSession != null || target.ledArgbValue != 0) {
            handler.backgroundThreadHandler.post(target.setLedStateRunnable);
        }

        handler.rumble.reapplyMotors(target);

        synchronized (batteryOwners) {
            target.batteryOrder = oldContext.batteryOrder;
            target.batteryReadToken = ++batterySequence;
            oldContext.batteryOrder = 0;
            target.hasPadBattery = oldContext.hasPadBattery;
            target.padReading = oldContext.padReading;
            target.batterySample = oldContext.batterySample;
            if (!handler.inputDeviceContexts.replace(oldContext.id, oldContext, target)) {
                target.batteryOrder = 0;
                return;
            }
            if (handler.prefConfig.sendControllers && canSample(target, false)) {
                queueBatterySample(target);
            }
        }
    }

    UsbContextCache refreshUsbContextCache(ControllerHandler.UsbDeviceContext context) {
        AbstractController dev = context.device;
        byte devType = dev != null ? dev.getType() : MoonBridge.LI_CTYPE_UNKNOWN;
        short rawCaps = dev != null ? dev.getCapabilities() : 0;
        SensorManager sensors = context.deviceSensors;
        ControllerButtonMap map = context.buttonMap;
        byte connectAs = map == null ? ControllerButtonMap.CONNECT_AS_AUTOMATIC : map.connectAs();
        boolean reportBattery = handler.prefConfig.reportDeviceBattery;

        byte arrivalType = handler.inputDeviceArrivalTypeFor(devType, sensors != null, map);
        short capabilities = handler.arrivalCapabilitiesFor(rawCaps, map);
        if (sensors != null && sensors.getDefaultSensor(Sensor.TYPE_ACCELEROMETER) != null) {
            capabilities |= MoonBridge.LI_CCAP_ACCEL;
        }
        if (ControllerMotionBridge.findGyroscopeSensor(sensors) != null) {
            capabilities |= MoonBridge.LI_CCAP_GYRO;
        }
        if (reportBattery
                && (capabilities & MoonBridge.LI_CCAP_BATTERY_STATE) == 0
                && hasDeviceBattery()) {
            capabilities |= MoonBridge.LI_CCAP_BATTERY_STATE;
        }
        short scopedSc26Caps = SteamController2026Driver.scopeDriverCapabilities(arrivalType, capabilities);
        boolean dropsMotionAndTouchpad = handler.dropsMotionAndTouchpadFor(map);

        UsbContextCache cache = new UsbContextCache(
                dev, devType, rawCaps, sensors, map, connectAs, reportBattery,
                arrivalType, capabilities, scopedSc26Caps, dropsMotionAndTouchpad);
        usbContextCaches.put(context, cache);
        return cache;
    }

    UsbContextCache usbContextCache(ControllerHandler.UsbDeviceContext context) {
        AbstractController dev = context.device;
        byte devType = dev != null ? dev.getType() : MoonBridge.LI_CTYPE_UNKNOWN;
        short rawCaps = dev != null ? dev.getCapabilities() : 0;
        SensorManager sensors = context.deviceSensors;
        ControllerButtonMap map = context.buttonMap;
        byte connectAs = map == null ? ControllerButtonMap.CONNECT_AS_AUTOMATIC : map.connectAs();
        boolean reportBattery = handler.prefConfig.reportDeviceBattery;

        UsbContextCache cached = usbContextCaches.get(context);
        if (cached != null && cached.matches(dev, devType, rawCaps, sensors, map, connectAs, reportBattery)) {
            return cached;
        }
        return refreshUsbContextCache(context);
    }

    void clearUsbContextCache(ControllerHandler.UsbDeviceContext context) {
        if (context != null) {
            usbContextCaches.remove(context);
            arrivalDeferLogged.remove(context);
            pendingUsbBatteries.remove(context.id);
        }
    }

    void clearPendingUsbBattery(int controllerId) {
        pendingUsbBatteries.remove(controllerId);
    }

    short usbCapabilities(ControllerHandler.UsbDeviceContext context) {
        return usbContextCache(context).capabilities;
    }

    boolean usbDropsMotionAndTouchpad(ControllerHandler.UsbDeviceContext context) {
        return usbContextCache(context).dropsMotionAndTouchpad;
    }

    /**
     * Ensures a USB controller's capability announcement succeeded before input is sent on its slot.
     * Waits on {@code synchronized (handler)} if the initial announcement is still in flight
     * ({@code arrivalRetryAt == Long.MAX_VALUE}) and retries once per second after a failure.
     */
    boolean ensureUsbControllerArrival(ControllerHandler.UsbDeviceContext context) {
        if (!context.arrivalPending) {
            return true;
        }
        if (context.arrivalRetryAt != Long.MAX_VALUE
                && android.os.SystemClock.uptimeMillis() < context.arrivalRetryAt) {
            return false;
        }
        synchronized (handler) {
            if (handler.stopped || context.destroyed) {
                return false;
            }
            if (!context.arrivalPending) {
                return true;
            }
            if (context.arrivalRetryAt != Long.MAX_VALUE
                    && android.os.SystemClock.uptimeMillis() >= context.arrivalRetryAt) {
                sendUsbDeviceArrival(context);
            }
            return !context.arrivalPending;
        }
    }

    private void putPendingUsbBatteryLocked(int controllerId, byte state, byte percentage) {
        if (!pendingUsbBatteries.containsKey(controllerId)
                && pendingUsbBatteries.size() >= MAX_PENDING_USB_BATTERIES) {
            // Prefer evicting an orphaned pre-attach entry (no registered UsbDeviceContext),
            // breaking ties by oldest sequence number.
            Integer evictKey = null;
            long evictSeq = Long.MAX_VALUE;
            boolean evictIsOrphan = false;
            for (java.util.Map.Entry<Integer, PendingUsbBattery> entry : pendingUsbBatteries.entrySet()) {
                int key = entry.getKey();
                boolean orphan = handler.usbDeviceContexts.getInt(key) == null;
                long seq = entry.getValue().seq;
                if (evictKey == null
                        || (orphan && !evictIsOrphan)
                        || (orphan == evictIsOrphan && seq < evictSeq)) {
                    evictKey = key;
                    evictSeq = seq;
                    evictIsOrphan = orphan;
                }
            }
            if (evictKey != null) {
                pendingUsbBatteries.remove(evictKey);
            }
        }
        pendingUsbBatteries.put(controllerId,
                new PendingUsbBattery(state, percentage, ++nextPendingUsbBatterySeq));
    }

    private void publishUsbBattery(ControllerHandler.UsbDeviceContext context, byte state, byte percentage) {
        synchronized (batteryOwners) {
            if (!context.reportedOwnBattery) {
                context.reportedOwnBattery = true;
                handler.backgroundThreadHandler.removeCallbacks(context.batteryStateUpdateRunnable);
                if (context.batteryOrder != 0) selectBatteryOwner(context.controllerNumber, context);
            }
            context.batteryState = state;
            context.batteryPercentage = percentage;
            if (ownsBatterySlot(context)) {
                publishBattery(context, false, null, state, percentage);
            }
        }
    }

    /**
     * Reports USB controller battery state once the controller's arrival has succeeded, retaining
     * the latest reading by {@code controllerId} even before {@code deviceAdded} registers the
     * context (or before slot assignment / while arrival is pending) so initial readings are
     * delivered immediately after initial arrival succeeds.
     */
    void reportUsbBattery(int controllerId, byte state, byte percentage) {
        if (handler.stopped || !handler.prefConfig.sendControllers) {
            return;
        }
        ControllerHandler.UsbDeviceContext context = handler.usbDeviceContexts.getInt(controllerId);
        if (context != null && context.assignedControllerNumber && !context.arrivalPending) {
            if (!pendingUsbBatteries.isEmpty()) {
                pendingUsbBatteries.remove(controllerId);
            }
            publishUsbBattery(context, state, percentage);
            return;
        }
        synchronized (handler) {
            if (handler.stopped || !handler.prefConfig.sendControllers) {
                return;
            }
            context = handler.usbDeviceContexts.getInt(controllerId);
            if (context == null) {
                putPendingUsbBatteryLocked(controllerId, state, percentage);
                return;
            }
            if (context.destroyed) {
                pendingUsbBatteries.remove(controllerId);
                return;
            }
            if (!context.assignedControllerNumber) {
                putPendingUsbBatteryLocked(controllerId, state, percentage);
                return;
            }
            if (context.arrivalPending) {
                putPendingUsbBatteryLocked(controllerId, state, percentage);
                if (context.arrivalRetryAt != Long.MAX_VALUE
                        && android.os.SystemClock.uptimeMillis() >= context.arrivalRetryAt) {
                    sendUsbDeviceArrival(context);
                }
                return;
            }
            pendingUsbBatteries.remove(controllerId);
            publishUsbBattery(context, state, percentage);
        }
    }

    private void publishUsbArrivalState(ControllerHandler.UsbDeviceContext context, boolean pending, long retryAt) {
        context.arrivalPending = pending;
        context.arrivalRetryAt = retryAt;
        // Volatile release barrier matching readers that check assignedControllerNumber first.
        context.assignedControllerNumber = context.assignedControllerNumber;
    }

    void sendUsbDeviceArrival(ControllerHandler.UsbDeviceContext context) {
        boolean registerDeferredMotion = false;
        synchronized (handler) {
            boolean completed = false;
            try {
                if (!handler.conn.canSendControllerInput()) {
                    // The slot is already reserved. Keep its capabilities ahead of any
                    // input if permission is restored, with the same bounded retry rate.
                    publishUsbArrivalState(context, true, android.os.SystemClock.uptimeMillis() + 1000);
                    completed = true;
                    return;
                }
                UsbContextCache cache = refreshUsbContextCache(context);
                short capabilities = cache.capabilities;
                if ((capabilities & MoonBridge.LI_CCAP_HAPTICS_PCM) != 0) {
                    handler.waveformControllers.put((short) context.controllerNumber, context.device);
                    handler.refreshWaveformControllerSnapshot();
                    if (context.device instanceof com.limelight.binding.input.driver.DualSenseController) {
                        short slot = context.controllerNumber;
                        ((com.limelight.binding.input.driver.DualSenseController) context.device)
                                .setWaveformActivityListener(active -> handler.setHardwareWaveformActive(slot, active));
                    }
                } else if (handler.prefConfig.waveformRumbleFallback
                        && (capabilities & MoonBridge.LI_CCAP_RUMBLE) != 0) {
                    capabilities |= MoonBridge.LI_CCAP_HAPTICS_PCM;
                }
                if (!handler.prefConfig.gamepadMotionSensors) {
                    capabilities &= ~(MoonBridge.LI_CCAP_ACCEL | MoonBridge.LI_CCAP_GYRO);
                }
                byte type = cache.arrivalType;
                if (!handler.prefConfig.sendControllers) {
                    publishUsbArrivalState(context, true, android.os.SystemClock.uptimeMillis() + 1000);
                    completed = true;
                    return;
                }
                boolean isSc26 = com.limelight.binding.input.driver.SteamController2026Driver.isSc26Controller(context.device);
                if (isSc26) {
                    capabilities = com.limelight.binding.input.driver.SteamController2026Driver.scopeDriverCapabilities(type, capabilities);
                } else if (type == MoonBridge.LI_CTYPE_STEAM) {
                    capabilities &= ~com.limelight.binding.input.driver.SteamController2026Driver.LI_CCAP_STEAM_ATTRIBUTES;
                    capabilities |= SteamControls.LI_CCAP_STEAM_HAPTIC;
                }
                handler.conn.sendControllerIdentityEvent((byte) context.controllerNumber, context.vendorId, context.productId);
                short arrivalCaps = handler.slots.withSteamControls((short) context.controllerNumber, capabilities, context.buttonMap);
                if (isSc26) {
                    arrivalCaps = com.limelight.binding.input.driver.SteamController2026Driver.scopeDriverCapabilities(type, arrivalCaps);
                }
                // The engine keeps this only on a stream whose host sends the speaker as 0x5602.
                if (type == MoonBridge.LI_CTYPE_PS && context.device.playsSpeaker()) {
                    arrivalCaps |= MoonBridge.LI_CCAP_PS_SPEAKER_PCM;
                }
                if (type == MoonBridge.LI_CTYPE_STEAM
                        && (arrivalCaps & com.limelight.binding.input.driver.SteamController2026Driver.LI_CCAP_STEAM_ATTRIBUTES) != 0) {
                    byte[] steamAttrs = context.device.readSteamAttributesPacket((byte) context.controllerNumber);
                    if (steamAttrs != null) {
                        handler.conn.sendSteamAttributesEvent((byte) context.controllerNumber, steamAttrs);
                    }
                }
                int supportedButtons = handler.slots.withSteamControlButtons((short) context.controllerNumber,
                        context.device.getSupportedButtonFlags() | context.buttonMap.targetButtonFlags());
                if (isSc26) {
                    supportedButtons = com.limelight.binding.input.driver.SteamController2026Driver.filterButtonFlags(
                            type, arrivalCaps, supportedButtons, false);
                }
                int result = handler.conn.sendControllerArrivalEvent((byte) context.controllerNumber, handler.getActiveControllerMask(),
                        type, supportedButtons, arrivalCaps);
                if (result != 0) {
                    if (arrivalDeferLogged.add(context)) {
                        LimeLog.warning("USB controller announcement deferred: slot=" + context.controllerNumber + ", rc=" + result);
                    }
                    publishUsbArrivalState(context, true, android.os.SystemClock.uptimeMillis() + 1000);
                    completed = true;
                    return;
                }
                arrivalDeferLogged.remove(context);
                PendingUsbBattery pendingBattery = pendingUsbBatteries.remove(context.id);
                boolean usePhone = pendingBattery == null && !context.reportedOwnBattery
                        && handler.prefConfig.reportDeviceBattery
                        && (cache.rawCapabilities & MoonBridge.LI_CCAP_BATTERY_STATE) == 0 && hasDeviceBattery();
                // Publish the retained packet before admitting live reports. A competing
                // Android completion sees either the whole arrival or none of it.
                synchronized (batteryOwners) {
                    claimBatterySlot(context);
                    if (pendingBattery != null) {
                        publishUsbBattery(context, pendingBattery.state, pendingBattery.percentage);
                    } else if (context.reportedOwnBattery && ownsBatterySlot(context)) {
                        // A resend can reclaim the slot without another driver report.
                        resumeUsbBattery(context);
                    }
                    publishUsbArrivalState(context, false, 0L);
                    if (usePhone && !context.reportedOwnBattery) schedulePhonePoll(context.batteryStateUpdateRunnable, 0);
                }
                completed = true;
                registerDeferredMotion = context.deviceSensors != null;
                LimeLog.info("USB controller announcement queued: slot=" + context.controllerNumber +
                        ", type=" + type + ", capabilities=0x" + Integer.toHexString(capabilities & 0xffff));
                context.device.setPlayerNumber(context.controllerNumber);
                if (handler.prefConfig != null) {
                    context.device.setHeadphoneBufferMs(handler.prefConfig.soundBufferMs);
                }
                context.device.bindAudio(handler.conn, context.controllerNumber);
            } finally {
                if (!completed && context.arrivalPending && context.arrivalRetryAt == Long.MAX_VALUE) {
                    publishUsbArrivalState(context, true, android.os.SystemClock.uptimeMillis() + 1000);
                }
            }
        }
        if (registerDeferredMotion) {
            Runnable registerMotion = () -> {
                if (!handler.stopped && !context.destroyed && !context.arrivalPending) {
                    if (context.gyroReportRateHz != 0 && context.gyroListener == null) {
                        handler.motion.registerUsbDeviceMotion(context, MoonBridge.LI_MOTION_TYPE_GYRO);
                    }
                    if (context.accelReportRateHz != 0 && context.accelListener == null) {
                        handler.motion.registerUsbDeviceMotion(context, MoonBridge.LI_MOTION_TYPE_ACCEL);
                    }
                }
            };
            if (android.os.Looper.myLooper() == android.os.Looper.getMainLooper()) {
                registerMotion.run();
            } else {
                handler.mainThreadHandler.post(registerMotion);
            }
        }
    }
}

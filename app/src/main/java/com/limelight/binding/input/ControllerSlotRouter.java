package com.limelight.binding.input;

import android.content.Context;
import android.hardware.usb.UsbDevice;
import android.hardware.usb.UsbManager;
import android.os.Looper;
import android.view.InputDevice;
import android.widget.Toast;

import com.limelight.LimeLog;
import com.limelight.R;
import com.limelight.ui.StreamMessages;
import com.limelight.binding.input.driver.AbstractXboxController;
import com.limelight.binding.input.driver.DualSenseController;
import com.limelight.binding.input.driver.UsbDriverService;
import com.limelight.nvstream.jni.MoonBridge;
import com.limelight.nvstream.jni.NightjarInputJni;

import java.util.Collections;
import java.util.concurrent.atomic.AtomicInteger;
import java.util.concurrent.atomic.AtomicLong;

/**
 * Coordinates controller slot allocation, release, presence announcements, pre-launch pad
 * preparation, and arrival resends for {@link ControllerHandler}.
 */
final class ControllerSlotRouter {
    private static final class ActiveMaskCache {
        final long topologyGen;
        final int epoch;
        final int inputMapVersion;
        final boolean sendControllers;
        final boolean multiController;
        final boolean onscreenController;
        final boolean layoutGamepadUsed;
        final short mask;

        ActiveMaskCache(long topologyGen, int epoch, int inputMapVersion, boolean sendControllers,
                        boolean multiController, boolean onscreenController, boolean layoutGamepadUsed,
                        short mask) {
            this.topologyGen = topologyGen;
            this.epoch = epoch;
            this.inputMapVersion = inputMapVersion;
            this.sendControllers = sendControllers;
            this.multiController = multiController;
            this.onscreenController = onscreenController;
            this.layoutGamepadUsed = layoutGamepadUsed;
            this.mask = mask;
        }

        boolean matches(long topologyGen, int epoch, int inputMapVersion, boolean sendControllers,
                        boolean multiController, boolean onscreenController, boolean layoutGamepadUsed) {
            return this.topologyGen == topologyGen
                    && this.epoch == epoch
                    && this.inputMapVersion == inputMapVersion
                    && this.sendControllers == sendControllers
                    && this.multiController == multiController
                    && this.onscreenController == onscreenController
                    && this.layoutGamepadUsed == layoutGamepadUsed;
        }
    }

    private final ControllerHandler handler;
    // Monotonic generation incremented on every slot mutation entry, invalidation, and exit so
    // lock-free ActiveMaskCache reads cannot suffer an ABA race across assignmentsInFlight 0->1->0.
    private final AtomicLong topologyGen = new AtomicLong();
    private final AtomicInteger activeMaskEpoch = new AtomicInteger();
    private final AtomicInteger assignmentsInFlight = new AtomicInteger();
    private volatile ActiveMaskCache activeMaskCache;
    // All the pads get their numbers now, without gaps, not one that comes back.
    private volatile boolean preparing;

    ControllerSlotRouter(ControllerHandler handler) {
        this.handler = handler;
    }

    void invalidateActiveMask() {
        activeMaskEpoch.incrementAndGet();
        topologyGen.incrementAndGet();
    }

    long topologyGeneration() {
        return topologyGen.get();
    }

    void onInputDeviceAdded(int deviceId) {
        if (!ControllerHandler.padsOfThisProcess.test(deviceId)) return;
        InputDevice device = handler.inputManager.getInputDevice(deviceId);
        if (!handler.stopped) handler.classifier.logControllerCandidate(device);
        if (handler.connectionStarted && !handler.stopped && handler.conn.canSendControllerInput()) {
            ControllerHandler.InputDeviceContext context = prepareInputDevice(deviceId);
            if (context != null) handler.sendControllerInputPacket(context);
        }
        announcePresence();
        if (!handler.stopped && ControllerHandler.isController(device)) {
            controllerAdded();
        }
    }

    void onInputDeviceRemoved(int deviceId) {
        LimeLog.info("Bluetooth or Android controller detached");
        ControllerHandler.InputDeviceContext joyConPeer = handler.joyCon.onDeviceRemoved(deviceId);
        ControllerHandler.InputDeviceContext context = handler.inputDeviceContexts.get(deviceId);
        if (context != null) {
            LimeLog.info("Removed controller: " + context.name + " (" + deviceId + ")");
            // If this Joy-Con half held the slot reservation while its partner remains connected,
            // hand the reservation over so the surviving half keeps the slot active.
            if (joyConPeer != null && joyConPeer.assignedControllerNumber &&
                    joyConPeer.controllerNumber == context.controllerNumber && context.reservedControllerNumber) {
                joyConPeer.reservedControllerNumber = true;
                context.reservedControllerNumber = false;
            }
            boolean reannouncePeer = joyConPeer != null && joyConPeer.assignedControllerNumber && !handler.stopped &&
                    handler.inputDeviceContexts.containsKey(joyConPeer.id);
            // Out of the map first, so a built-in device no longer holds player 1 in the mask.
            handler.lifecycle.detachController(deviceId, context,
                    reannouncePeer && joyConPeer.inputDevice != null ? joyConPeer : null);
            handler.gamepad.clearTouchDevice(deviceId);
            invalidateActiveMask();
            releaseControllerNumber(context, reannouncePeer);
            context.destroy();
            handler.motion.resumeOnscreenMotion();
            if (reannouncePeer) {
                // Refresh arrival identity/capabilities BEFORE sending the surviving half's live
                // input state so switching back to a solo Joy-Con does not clear held controls.
                if (joyConPeer.inputDevice != null) {
                    joyConPeer.sendControllerArrival();
                }
                handler.sendControllerInputPacket(joyConPeer);
                // If the surviving half (e.g. Left) had deferred motion to the removed Right half,
                // re-evaluate motion sensor ownership so it seamlessly resumes streaming.
                reapplyMotionRates(joyConPeer.controllerNumber,
                        joyConPeer.gyroReportRateHz, joyConPeer.accelReportRateHz);
            }
            if (context.external && context.assignedControllerNumber) announceBuiltInControls(context.controllerNumber);
        }
        announcePresence();
    }

    // This can happen when gaining/losing input focus with some devices.
    // Input devices that have a trackpad may gain/lose AXIS_RELATIVE_X/Y.
    void onInputDeviceChanged(int deviceId) {
        InputDevice device = InputDevice.getDevice(deviceId);
        if (device == null) {
            return;
        }

        // If we don't have a context for this device, we don't need to update anything
        ControllerHandler.InputDeviceContext existingContext = handler.inputDeviceContexts.get(deviceId);
        if (existingContext == null) {
            return;
        }

        LimeLog.info("Device changed: " + existingContext.name + " (" + deviceId + ")");

        // Migrate the existing context into this new one by moving any stateful elements
        ControllerHandler.InputDeviceContext newContext = handler.createInputDeviceContextForDevice(device);
        newContext.migrateContext(existingContext);
        invalidateActiveMask();
    }

    void announcePresence() {
        if (Looper.myLooper() != Looper.getMainLooper()) {
            handler.mainThreadHandler.post(this::announcePresence);
            return;
        }
        // Which controllers first, so the presence listener already knows whether one of them brings its own layout.
        if (handler.modelListener != null) {
            java.util.List<String[]> models = handler.classifier.externalControllerModels();
            if (!sameModels(models, handler.controllerModels)) {
                handler.controllerModels = models;
                handler.modelListener.onControllerModelsChanged(models);
            }
        }
        boolean now = handler.hasExternalControllers();
        if (now == handler.externalPresent) return;
        handler.externalPresent = now;
        if (handler.presenceListener != null) handler.presenceListener.onControllerPresenceChanged(now);
    }

    /** Whether two {model, name} lists name the same models in the same order. */
    static boolean sameModels(java.util.List<String[]> a, java.util.List<String[]> b) {
        if (a.size() != b.size()) return false;
        for (int i = 0; i < a.size(); i++) if (!a.get(i)[0].equals(b.get(i)[0])) return false;
        return true;
    }

    void controllerAdded() {
        Runnable listener = handler.controllerAddedListener;
        if (listener == null) return;
        // Input devices are reported on the main thread; the USB driver reports from its own.
        if (Looper.myLooper() == Looper.getMainLooper()) listener.run();
        else handler.mainThreadHandler.post(listener);
    }

    /**
     * The built-in pad, the built-in device with sticks, numbered; null without one. While the on-screen
     * controls have controller 1, the handheld's other built-in devices and its system Back join it. With
     * {@code prepare}, a built-in pad without a number gets one first.
     */
    ControllerHandler.InputDeviceContext builtInPad(boolean prepare) {
        for (ControllerHandler.InputDeviceContext context : handler.inputDeviceContexts.values()) {
            if (!context.external && context.hasJoystickAxes && context.assignedControllerNumber) return context;
        }
        if (prepare) {
            for (int id : InputDevice.getDeviceIds()) {
                InputDevice device = InputDevice.getDevice(id);
                if (device == null || ControllerDeviceClassifier.isExternal(device) ||
                        !ControllerDeviceClassifier.hasJoystickAxes(device)) continue;
                ControllerHandler.InputDeviceContext context = prepareInputDevice(id);
                if (context != null && context.assignedControllerNumber) return context;
            }
        }
        return null;
    }

    /**
     * The context for input with no pad of its own. With the on-screen controls on controller 1 it takes
     * the number of the built-in pad, or of any built-in device without one, or else the first a pad can
     * have; it changes only while nothing is held on it, so a press never splits.
     */
    ControllerHandler.InputDeviceContext handheldContext() {
        synchronized (handler) {
            if (handler.handheldContext != handler.defaultContext &&
                    handler.handheldContext.inputMap == 0 &&
                    handler.handheldContext.guideTapEnd == null) {
                ControllerHandler.InputDeviceContext builtIn = builtInPad(false);
                for (ControllerHandler.InputDeviceContext context : handler.inputDeviceContexts.values()) {
                    if (builtIn == null && !context.external && context.assignedControllerNumber) builtIn = context;
                }
                handler.handheldContext.controllerNumber = builtIn != null ? builtIn.controllerNumber : handler.deviceFallbackSlot;
            }
            return handler.handheldContext;
        }
    }

    void releaseControllerNumber(ControllerHandler.GenericControllerContext context) {
        releaseControllerNumber(context, false);
    }

    private void releaseControllerNumber(ControllerHandler.GenericControllerContext context, boolean reannouncePeer) {
        assignmentsInFlight.incrementAndGet();
        topologyGen.incrementAndGet();
        try {
            boolean stillAssigned = context.assignedControllerNumber && slotStillAssigned(context, context.controllerNumber);
            int rumbleRelease = NightjarInputJni.rumbleReleaseSlot(
                    handler.rumbleStateHandle, context.controllerNumber, context.assignedControllerNumber,
                    stillAssigned, handler.deviceVibratorForPlayerOne);
            if ((rumbleRelease & 1) != 0) {
                handler.deviceVibratorForPlayerOne = false;
                handler.rumble.clearStandardDeviceRumble();
                if (handler.deviceVibrator != null) {
                    handler.deviceVibrator.cancel();
                }
            }

            // If we reserved a controller number, remove that reservation
            if (context.reservedControllerNumber) {
                LimeLog.info("Controller number " + context.controllerNumber + " is now available");
                handler.currentControllers &= ~(1 << context.controllerNumber);
            }

            boolean pendingArrival = (context instanceof ControllerHandler.UsbDeviceContext
                    && ((ControllerHandler.UsbDeviceContext) context).arrivalPending)
                    || handler.gamepad.hasPendingControllerArrival(context.controllerNumber);
            int released = NightjarInputJni.releaseReservedSlot(
                    handler.slotStateHandle, context.controllerNumber, context.reservedControllerNumber,
                    context.assignedControllerNumber, handler.prefConfig.sendControllers, handler.prefConfig.multiController,
                    handler.prefConfig.onscreenController, handler.layoutGamepadUsed, hasBuiltInPlayerOne(),
                    pendingArrival);
            invalidateActiveMask();
            short activeControllerMask = (short) (released & 0xFFFF);
            if ((released & (1 << 16)) != 0) {
                // A cleared slot can retire a pre-launch prepared pad even before arrival.
                // A new active shared slot waits for its capabilities, without retrying on removal.
                if (stillAssigned && (activeControllerMask & (1 << context.controllerNumber)) != 0) {
                    // A surviving Joy-Con sends its held state just after its new arrival.
                    if (!reannouncePeer) handler.gamepad.sendInputLeftOnSlot(context);
                } else {
                    handler.gamepad.sendNeutral(context.controllerNumber, activeControllerMask);
                }
            }
            if ((released & (1 << 17)) != 0) {
                handler.controllerSlotsWithInput.set(context.controllerNumber, 0);
            }
            if ((rumbleRelease & 2) != 0) {
                // The next pad in this slot must not play the old pad's levels when rumble resumes.
                handler.rumbleLevels.remove(context.controllerNumber);
                handler.rumble.resetSlot(context.controllerNumber);
                handler.motion.forget(context.controllerNumber);
                handler.usb.forget(context.controllerNumber);
            }
            handler.notifySlotTopologyChanged();
        } finally {
            topologyGen.incrementAndGet();
            assignmentsInFlight.decrementAndGet();
        }
    }

    /** Whether another pad still plays as this controller slot, after {@code released} goes. */
    private boolean slotStillAssigned(ControllerHandler.GenericControllerContext released, int controllerNumber) {
        for (ControllerHandler.InputDeviceContext other : handler.inputDeviceContexts.values()) {
            if (other != released && other.assignedControllerNumber && other.controllerNumber == controllerNumber) {
                return true;
            }
        }
        for (ControllerHandler.UsbDeviceContext other : handler.usbDeviceContexts.values()) {
            if (other != released && other.assignedControllerNumber && other.controllerNumber == controllerNumber) {
                return true;
            }
        }
        return false;
    }

    // Called before sending input but after we've determined that this
    // is definitely a controller (not a keyboard, mouse, or something else)
    void assignControllerNumberIfNeeded(ControllerHandler.GenericControllerContext context) {
        if (context.assignedControllerNumber) {
            return;
        }
        // Perform InputDevice/Binder queries before taking synchronized(handler).
        boolean hasGamepadBtns = false;
        ControllerHandler.InputDeviceContext associatedContext = null;
        if (context instanceof ControllerHandler.InputDeviceContext) {
            ControllerHandler.InputDeviceContext devContext = (ControllerHandler.InputDeviceContext) context;
            hasGamepadBtns = devContext.inputDevice != null
                    && ControllerDeviceClassifier.hasRealGamepadButtons(devContext.inputDevice);
            if (devContext.joyCon != null && devContext.joyCon.combineEnabled) {
                handler.joyCon.refreshPairing(devContext);
                ControllerHandler.InputDeviceContext joyConPeer = handler.joyCon.peer(devContext);
                if (joyConPeer != null && joyConPeer.assignedControllerNumber) {
                    associatedContext = joyConPeer;
                }
            }
            if (associatedContext == null && !devContext.hasJoystickAxes && hasGamepadBtns && handler.prefConfig.multiController) {
                InputDevice associatedDevice = InputDevice.getDevice(devContext.id + 1);
                if (!ControllerDeviceClassifier.isAssociatedJoystick(devContext.inputDevice, associatedDevice)) {
                    associatedDevice = InputDevice.getDevice(devContext.id - 1);
                    if (!ControllerDeviceClassifier.isAssociatedJoystick(devContext.inputDevice, associatedDevice)) {
                        LimeLog.info("No associated joystick device found");
                        associatedDevice = null;
                    }
                }
                if (associatedDevice != null) {
                    associatedContext = getOrCreateInputDeviceContext(associatedDevice.getId(), associatedDevice);
                    if (!associatedContext.assignedControllerNumber) {
                        assignControllerNumberIfNeeded(associatedContext);
                    }
                }
            }
        }
        boolean notifyTypeChanged = false;
        boolean tookPlayerOne = false;
        boolean recheckJoyConMotion = false;
        short joyConSlot = 0;
        short joyConGyroHz = 0;
        short joyConAccelHz = 0;
        // Input on the main thread and launch preparation on the connection worker can both
        // assign a pad. Without one lock a pad could take two slots, or two pads share one.
        synchronized (handler) {
            assignmentsInFlight.incrementAndGet();
            topologyGen.incrementAndGet();
            try {
                if (!context.assignedControllerNumber) {
                    if (assignControllerNumber(context, hasGamepadBtns, associatedContext)) {
                        if (context instanceof ControllerHandler.UsbDeviceContext) {
                            ControllerHandler.UsbDeviceContext usbContext = (ControllerHandler.UsbDeviceContext) context;
                            if (takesDeviceMotion(usbContext)) {
                                handler.motion.handOffOnscreenMotion(context.controllerNumber);
                                usbContext.deviceSensors = handler.deviceSensorManager;
                                notifyTypeChanged = handler.motionOverridesTypeFor(usbContext.device.getType(), true, usbContext.buttonMap);
                            }
                        } else if (context instanceof ControllerHandler.InputDeviceContext) {
                            ControllerHandler.InputDeviceContext devContext = (ControllerHandler.InputDeviceContext) context;
                            if (devContext.joyCon != null && devContext.joyCon.combineEnabled &&
                                    associatedContext != null && associatedContext.joyCon != null &&
                                    associatedContext.joyCon.side != devContext.joyCon.side &&
                                    (devContext.gyroReportRateHz != 0 || devContext.accelReportRateHz != 0)) {
                                recheckJoyConMotion = true;
                                joyConSlot = devContext.controllerNumber;
                                joyConGyroHz = devContext.gyroReportRateHz;
                                joyConAccelHz = devContext.accelReportRateHz;
                            }
                        }

                        // Report attributes of this new controller to the host before releasing the lock
                        // so concurrent arrival/input readers never observe half-assigned slot state.
                        context.sendControllerArrival();
                        tookPlayerOne = context.controllerNumber == 0 && handler.prefConfig.sendControllers;
                    }
                }
            } finally {
                topologyGen.incrementAndGet();
                assignmentsInFlight.decrementAndGet();
            }
        }
        if (tookPlayerOne) {
            handler.motion.passOnOnscreenMotion();
        }
        if (recheckJoyConMotion) {
            reapplyMotionRates(joyConSlot, joyConGyroHz, joyConAccelHz);
        }
        if (notifyTypeChanged) {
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
    }

    /** Re-applies active host-requested motion rates so Joy-Con pair handoff/fallback updates listeners. */
    void reapplyMotionRates(short controllerNumber, short gyroReportRateHz, short accelReportRateHz) {
        if (handler.stopped) {
            return;
        }
        if (gyroReportRateHz != 0) {
            handler.motion.handleSetMotionEventState(controllerNumber, MoonBridge.LI_MOTION_TYPE_GYRO, gyroReportRateHz);
        }
        if (accelReportRateHz != 0) {
            handler.motion.handleSetMotionEventState(controllerNumber, MoonBridge.LI_MOTION_TYPE_ACCEL, accelReportRateHz);
        }
    }

    boolean assignControllerNumber(ControllerHandler.GenericControllerContext context,
                                   boolean hasGamepadBtns,
                                   ControllerHandler.InputDeviceContext associatedDeviceContext) {
        // One that comes back during a stream gets the number the player gave it, if that is still free.
        NightjarInputJni.preferSlot(handler.slotStateHandle, preparing ? -1 : handler.players.seat(context));
        if (context instanceof ControllerHandler.InputDeviceContext) {
            ControllerHandler.InputDeviceContext devContext = (ControllerHandler.InputDeviceContext) context;

            LimeLog.info(devContext.name + " (" + context.id + ") needs a controller number assigned");
            if (devContext.joyCon != null && devContext.joyCon.combineEnabled &&
                    associatedDeviceContext != null && associatedDeviceContext.assignedControllerNumber &&
                    associatedDeviceContext.joyCon != null &&
                    associatedDeviceContext.joyCon.side != devContext.joyCon.side) {
                context.controllerNumber = associatedDeviceContext.controllerNumber;
                context.assignedControllerNumber = true;
                devContext.gyroReportRateHz = associatedDeviceContext.gyroReportRateHz;
                devContext.accelReportRateHz = associatedDeviceContext.accelReportRateHz;
                LimeLog.info("Combined Joy-Con half with " + associatedDeviceContext.name +
                        " on controller " + context.controllerNumber);
                return true;
            }
            ControllerHandler.InputDeviceContext builtInPad = handler.onscreenOwnPlayerSession && !devContext.external && !devContext.hasJoystickAxes ?
                    builtInPad(true) : null;
            int builtInSlot = builtInPad != null ? builtInPad.controllerNumber : -1;
            boolean hasAdjacentAssoc = handler.prefConfig.multiController && !devContext.hasJoystickAxes && hasGamepadBtns &&
                    associatedDeviceContext != null;
            int decision = NightjarInputJni.assignInputDeviceSlot(
                    handler.slotStateHandle, devContext.external, devContext.hasJoystickAxes,
                    hasGamepadBtns, hasAdjacentAssoc, handler.prefConfig.multiController, builtInSlot);
            if ((decision & (1 << 10)) != 0) {
                context.controllerNumber = 0;
                if (associatedDeviceContext != null) {
                    if (!associatedDeviceContext.assignedControllerNumber) {
                        return false;
                    }
                    context.controllerNumber = associatedDeviceContext.controllerNumber;
                    LimeLog.info("Propagated controller number from " + associatedDeviceContext.name);
                }
                else {
                    int fb = NightjarInputJni.resolveAssociatedFallbackSlot(handler.slotStateHandle);
                    if ((fb & (1 << 9)) == 0) {
                        return false;
                    }
                    context.controllerNumber = (short) (fb & 0xFF);
                    if ((fb & (1 << 8)) != 0) {
                        context.reservedControllerNumber = true;
                        handler.currentControllers |= (1 << context.controllerNumber);
                        handler.initialControllers &= ~(1 << context.controllerNumber);
                    }
                }
            }
            else if ((decision & (1 << 9)) == 0) {
                return false;
            }
            else {
                context.controllerNumber = (short) (decision & 0xFF);
                if ((decision & (1 << 8)) != 0) {
                    context.reservedControllerNumber = true;
                    handler.currentControllers |= (1 << context.controllerNumber);
                    handler.initialControllers &= ~(1 << context.controllerNumber);
                }
            }

            takeDeviceMotion(devContext);
            handler.motion.recordMotionDiagnostics(devContext);
        }
        else {
            int decision = NightjarInputJni.assignUsbDeviceSlot(handler.slotStateHandle, handler.prefConfig.multiController);
            if ((decision & (1 << 9)) == 0) {
                return false;
            }
            context.controllerNumber = (short) (decision & 0xFF);
            if ((decision & (1 << 8)) != 0) {
                context.reservedControllerNumber = true;
                handler.currentControllers |= (1 << context.controllerNumber);
                handler.initialControllers &= ~(1 << context.controllerNumber);
            }
            if (context instanceof ControllerHandler.UsbDeviceContext) {
                ControllerHandler.UsbDeviceContext usbContext = (ControllerHandler.UsbDeviceContext) context;
                // Mark arrival pending BEFORE publishing assignedControllerNumber = true so
                // concurrent USB/shared-slot reports wait for initial sendControllerArrival()
                // and cannot bypass a failed initial capability announcement.
                usbContext.arrivalPending = true;
                usbContext.arrivalRetryAt = Long.MAX_VALUE;
            }
        }

        // Retire the on-screen route before publishing slot zero, even if the new pad
        // has its own gyro. A separate player may also have claimed the phone sensors.
        if ((context.controllerNumber == 0 && handler.prefConfig.sendControllers)
                || handler.motion.deviceSensorsInUse()) {
            handler.motion.handOffOnscreenMotion(context.controllerNumber);
        }
        LimeLog.info("Assigned as controller " + context.controllerNumber);
        context.assignedControllerNumber = true;
        invalidateActiveMask();
        handler.notifySlotTopologyChanged();
        return true;
    }

    // If the gamepad lacks motion sensors (or has only an accelerometer without a gyro),
    // fall back to the on-device sensors for player 1 (nightjar#329).
    private void takeDeviceMotion(ControllerHandler.InputDeviceContext context) {
        if (!handler.prefConfig.gamepadMotionSensorsFallbackToDevice
                || context.controllerNumber != handler.deviceFallbackSlot
                || handler.dropsMotionAndTouchpadFor(context.buttonMap)
                || handler.motion.deviceSensorsInUse()) return;
        if (context.sensorManager == null) {
            context.sensorManager = handler.deviceSensorManager;
        } else if (ControllerMotionBridge.findGyroscopeSensor(context.sensorManager) == null
                && ControllerMotionBridge.findGyroscopeSensor(handler.deviceSensorManager) != null) {
            context.gyroSensorManager = handler.deviceSensorManager;
        }
    }

    private boolean takesDeviceMotion(ControllerHandler.UsbDeviceContext context) {
        return handler.deviceSensorManager != null && !handler.motion.deviceSensorsInUse()
                && handler.takesDeviceMotionFor(handler.prefConfig.gamepadMotionSensorsFallbackToDevice,
                        (short) (context.controllerNumber - handler.deviceFallbackSlot),
                        context.device.getCapabilities(), context.buttonMap);
    }

    /**
     * The pads on two numbers change places; {@code onB} may be empty. Nothing may be held on either any more, and
     * the PC hears of it only by what the caller sends. On the main thread, under the handler's lock.
     */
    void exchange(java.util.List<ControllerHandler.GenericControllerContext> onA, short a,
                  java.util.List<ControllerHandler.GenericControllerContext> onB, short b) {
        assignmentsInFlight.incrementAndGet();
        topologyGen.incrementAndGet();
        try {
            handler.lifecycle.exchangeNumbers(onA, a, onB, b);
            handler.currentControllers = NightjarInputJni.exchangeSlots(handler.slotStateHandle, a, b);
            handler.initialControllers &= ~(1 << a | 1 << b);
            for (short number : new short[] {a, b}) {
                if ((handler.currentControllers & (1 << number)) == 0) handler.controllerSlotsWithInput.set(number, 0);
                // Their arrival puts them there again, under the new number.
                handler.waveformControllers.remove(number);
            }
            handler.refreshWaveformControllerSnapshot();
            // This device's own sensors go to whoever is Player 1 now.
            java.util.List<ControllerHandler.GenericControllerContext> both = new java.util.ArrayList<>(onA);
            both.addAll(onB);
            for (ControllerHandler.GenericControllerContext pad : both) {
                if (pad instanceof ControllerHandler.UsbDeviceContext) {
                    ((ControllerHandler.UsbDeviceContext) pad).deviceSensors = null;
                } else {
                    ControllerHandler.InputDeviceContext context = (ControllerHandler.InputDeviceContext) pad;
                    if (context.sensorManager == handler.deviceSensorManager) context.sensorManager = null;
                    if (context.gyroSensorManager == handler.deviceSensorManager) context.gyroSensorManager = null;
                }
            }
            for (ControllerHandler.GenericControllerContext pad : both) {
                if (pad instanceof ControllerHandler.InputDeviceContext) {
                    takeDeviceMotion((ControllerHandler.InputDeviceContext) pad);
                } else if (takesDeviceMotion((ControllerHandler.UsbDeviceContext) pad)) {
                    ((ControllerHandler.UsbDeviceContext) pad).deviceSensors = handler.deviceSensorManager;
                }
            }
            invalidateActiveMask();
        } finally {
            topologyGen.incrementAndGet();
            assignmentsInFlight.decrementAndGet();
        }
    }

    // Slot assignment changes both masks under this lock, on the main thread or the connection
    // worker. Read them under it too, so input never carries a mask from mid-assignment.
    boolean sharesSlotWithExternalPad(ControllerHandler.GenericControllerContext builtIn) {
        for (ControllerHandler.InputDeviceContext context : handler.inputDeviceContexts.values()) {
            if (context != builtIn && context.external && context.assignedControllerNumber &&
                    context.controllerNumber == builtIn.controllerNumber) return true;
        }
        for (ControllerHandler.UsbDeviceContext context : handler.usbDeviceContexts.values()) {
            if (context.assignedControllerNumber && context.controllerNumber == builtIn.controllerNumber) return true;
        }
        return false;
    }

    // An external pad sharing the slot left: built-in controls there take over the slot's profile.
    void announceBuiltInControls(short slot) {
        if (!handler.connectionStarted || handler.stopped || !handler.conn.canSendControllerInput()) return;
        for (ControllerHandler.InputDeviceContext context : handler.inputDeviceContexts.values()) {
            if (!context.external && context.assignedControllerNumber && context.controllerNumber == slot) {
                context.sendControllerArrival();
                // A pad of another type begins with nothing held.
                handler.sendControllerInputPacket(context);
                return;
            }
        }
        if (slot == 0 && handler.prefConfig.reportDeviceBattery) announceOnscreenPadAgain();
    }

    boolean hasBuiltInPlayerOne() {
        for (ControllerHandler.InputDeviceContext context : handler.inputDeviceContexts.valuesSnapshot()) {
            if (context.assignedControllerNumber && !context.external && context.controllerNumber == 0) return true;
        }
        return false;
    }

    boolean carriesTouchpadButton(ControllerHandler.InputDeviceContext context) {
        if (!handler.touchpadButtonSession || context.controllerNumber != 0 || handler.isConnectAsForcedOrPinned(context.buttonMap)) return false;
        if (!context.external) return true;
        // Decided once, so the pad's type does not flip when another pad joins later.
        if (context.handheldControls == null) context.handheldControls = handler.classifier.isHandheldControls(context.inputDevice);
        return context.handheldControls;
    }

    /** Whether a pad other than the on-screen one is sent as player one. */
    boolean hasSlotZeroDevice() {
        if (!handler.prefConfig.sendControllers) return false;
        for (ControllerHandler.InputDeviceContext context : handler.inputDeviceContexts.values()) {
            if (context.assignedControllerNumber && context.controllerNumber == 0) return true;
        }
        for (ControllerHandler.UsbDeviceContext context : handler.usbDeviceContexts.values()) {
            if (context.assignedControllerNumber && context.controllerNumber == 0) return true;
        }
        return false;
    }

    boolean announcesOnscreenPad() {
        boolean hasSlotZeroDevice = hasSlotZeroDevice();
        if ((handler.forcedControllerType != MoonBridge.LI_CTYPE_UNKNOWN
                || onscreenDeviceMotionCapabilities() != 0
                || (handler.prefConfig.reportDeviceBattery && handler.lifecycle.hasDeviceBattery()))
                && handler.prefConfig.sendControllers
                && (handler.prefConfig.onscreenController || handler.layoutGamepadUsed)
                && !hasSlotZeroDevice) {
            return true;
        }
        return NightjarInputJni.announcesOnscreenPad(
                handler.slotStateHandle, handler.prefConfig.sendControllers, handler.prefConfig.onscreenController,
                handler.layoutGamepadUsed, hasSlotZeroDevice);
    }

    /** Announces the on-screen pad after another pad gave player one back. False when it can't yet. */
    boolean announceOnscreenPadAgain() {
        if (!handler.connectionStarted || !handler.conn.canSendControllerInput() || !announcesOnscreenPad()) return false;
        sendOnscreenPadArrival();
        return true;
    }

    void sendOnscreenPadArrival() {
        short caps = onscreenPadCapabilities();
        handler.lifecycle.announceWithBattery(handler.defaultContext, handler.getActiveControllerMask(),
                onscreenPadType(), onscreenPadButtons(), caps, (caps & MoonBridge.LI_CCAP_BATTERY_STATE) != 0);
    }

    /** Device motion capabilities available to the on-screen pad when fallback is on and no physical pad uses them (#235). */
    short onscreenDeviceMotionCapabilities() {
        if (!handler.prefConfig.gamepadMotionSensors
                || !handler.prefConfig.gamepadMotionSensorsFallbackToDevice
                || NightjarInputJni.dropsMotionAndTouchpad(handler.forcedControllerType)
                || handler.deviceSensorManager == null
                || handler.motion.deviceSensorsInUse()) {
            return 0;
        }
        short caps = 0;
        if (handler.deviceSensorManager.getDefaultSensor(android.hardware.Sensor.TYPE_ACCELEROMETER) != null) {
            caps |= MoonBridge.LI_CCAP_ACCEL;
        }
        if (ControllerMotionBridge.findGyroscopeSensor(handler.deviceSensorManager) != null) {
            caps |= MoonBridge.LI_CCAP_GYRO;
        }
        return caps;
    }

    short onscreenPadCapabilities() {
        short caps = (short) (ControllerHandler.onscreenPadCapabilities(handler.steamControlsSession)
                | onscreenDeviceMotionCapabilities());
        if (handler.forcedControllerType != MoonBridge.LI_CTYPE_UNKNOWN) {
            caps = NightjarInputJni.arrivalCapabilities(caps, handler.forcedControllerType);
        }
        if (onscreenPadType() == MoonBridge.LI_CTYPE_STEAM) {
            caps |= SteamControls.LI_CCAP_STEAM_HAPTIC;
        }
        if (handler.prefConfig.reportDeviceBattery && handler.lifecycle.hasDeviceBattery()) {
            caps |= MoonBridge.LI_CCAP_BATTERY_STATE;
        }
        return caps;
    }

    // Its own player without the Touchpad button or motion: the host's default pad, announced for its number.
    byte onscreenPadType() {
        if (handler.forcedControllerType != MoonBridge.LI_CTYPE_UNKNOWN) {
            return handler.forcedControllerType;
        }
        if (onscreenDeviceMotionCapabilities() != 0) {
            return MoonBridge.LI_CTYPE_PS;
        }
        return NightjarInputJni.onscreenPadType(handler.touchpadButtonSession);
    }

    int onscreenPadButtons() {
        return ControllerHandler.onscreenPadButtons(handler.touchpadButtonSession, handler.steamControlsSession);
    }

    /** A pad's arrival capabilities with the on-screen Steam Controller controls it carries; a pin to Xbox still drops the touchpad. */
    short withSteamControls(short controllerNumber, short capabilities, ControllerButtonMap map) {
        return NightjarInputJni.withSteamControlsCapabilities(
                handler.steamControlsSession, handler.onscreenOwnPlayerSession, controllerNumber, capabilities,
                handler.effectiveConnectAs(map));
    }

    int withSteamControlButtons(short controllerNumber, int buttons) {
        return NightjarInputJni.withSteamControlsButtons(
                handler.steamControlsSession, handler.onscreenOwnPlayerSession, controllerNumber, buttons);
    }

    short getActiveControllerMask() {
        boolean sendControllers = handler.prefConfig.sendControllers;
        boolean multiController = handler.prefConfig.multiController;
        boolean onscreenController = handler.prefConfig.onscreenController;
        boolean layoutUsed = handler.layoutGamepadUsed;
        long genBefore = topologyGen.get();
        int epochBefore = activeMaskEpoch.get();
        int mapVerBefore = handler.inputDeviceContexts.version();
        if (assignmentsInFlight.get() == 0) {
            ActiveMaskCache cache = activeMaskCache;
            if (cache != null
                    && cache.matches(genBefore, epochBefore, mapVerBefore, sendControllers,
                            multiController, onscreenController, layoutUsed)) {
                int inFlightAfter = assignmentsInFlight.get();
                int mapVerAfter = handler.inputDeviceContexts.version();
                int epochAfter = activeMaskEpoch.get();
                long genAfter = topologyGen.get();
                if (inFlightAfter == 0
                        && genAfter == genBefore
                        && epochAfter == epochBefore
                        && mapVerAfter == mapVerBefore) {
                    return cache.mask;
                }
            }
        }
        synchronized (handler) {
            long lockedGenBefore = topologyGen.get();
            int lockedEpochBefore = activeMaskEpoch.get();
            int lockedMapVerBefore = handler.inputDeviceContexts.version();
            int lockedInFlightBefore = assignmentsInFlight.get();
            ActiveMaskCache cache = activeMaskCache;
            if (lockedInFlightBefore == 0
                    && cache != null
                    && cache.matches(lockedGenBefore, lockedEpochBefore, lockedMapVerBefore,
                            sendControllers, multiController, onscreenController, layoutUsed)
                    && assignmentsInFlight.get() == 0
                    && handler.inputDeviceContexts.version() == lockedMapVerBefore
                    && activeMaskEpoch.get() == lockedEpochBefore
                    && topologyGen.get() == lockedGenBefore) {
                return cache.mask;
            }
            short mask = NightjarInputJni.activeControllerMask(
                    handler.slotStateHandle, sendControllers, multiController,
                    onscreenController, layoutUsed, hasBuiltInPlayerOne());
            if (lockedInFlightBefore == 0
                    && assignmentsInFlight.get() == 0
                    && handler.inputDeviceContexts.version() == lockedMapVerBefore
                    && activeMaskEpoch.get() == lockedEpochBefore
                    && topologyGen.get() == lockedGenBefore) {
                activeMaskCache = new ActiveMaskCache(lockedGenBefore, lockedEpochBefore,
                        lockedMapVerBefore, sendControllers, multiController, onscreenController,
                        layoutUsed, mask);
            }
            return mask;
        }
    }

    // Called only on the connection worker. Give the USB service time to finish its
    // permission/driver handover before the host starts a game that caches devices.
    String prepareControllersForLaunch() {
        if (!handler.conn.canSendControllerInput()) return "";
        long deadline = android.os.SystemClock.uptimeMillis() + 2500;
        do {
            int attachedDualSenses = handler.prefConfig.usbDualSenseHaptics ? countAttachedDualSenses() : 0;
            int attachedSc26 = countAttachedSteamControllers();
            int attachedXbox = countXboxPadsOfTheUsbDriver();
            synchronized (handler) {
                if (handler.stopped || !handler.conn.canSendControllerInput()) return "";
                int handedOverDualSense = 0;
                int handedOverSc26 = 0;
                int handedOverXbox = 0;
                for (ControllerHandler.UsbDeviceContext context : handler.usbDeviceContexts.values()) {
                    if (ControllerDeviceClassifier.isDualSense(context.vendorId, context.productId)) handedOverDualSense++;
                    if (com.limelight.binding.input.driver.SteamController2026Driver.isSc26Device(
                            context.vendorId, context.productId)
                            && !com.limelight.binding.input.driver.SteamController2026Driver.isPuckDevice(
                                    context.vendorId, context.productId)) handedOverSc26++;
                    if (context.device instanceof AbstractXboxController) handedOverXbox++;
                }
                // Wait only while an attached, permitted DualSense, SC26 or wired Xbox pad has not handed over yet.
                if (handedOverDualSense >= attachedDualSenses && handedOverSc26 >= attachedSc26
                        && handedOverXbox >= attachedXbox) break;
            }
            try { Thread.sleep(50); }
            catch (InterruptedException e) { Thread.currentThread().interrupt(); return ""; }
        } while (android.os.SystemClock.uptimeMillis() < deadline);
        // Enumerate and prepare devices outside synchronized(handler) to avoid Binder calls under lock.
        prepareInputDevices();
        synchronized (handler) {
            if (handler.stopped || !handler.conn.canSendControllerInput()) return "";
            String[] controllers = new String[ControllerHandler.MAX_GAMEPADS];
            // Controllers Off: no physical pad is announced, so the PC makes no pad that never sends.
            boolean physical = handler.prefConfig.sendControllers;
            for (ControllerHandler.InputDeviceContext context : physical ? handler.inputDeviceContexts.values() : Collections.<ControllerHandler.InputDeviceContext>emptyList()) {
                // Built-in controls share player 1 with an external pad; the external pad's type wins.
                if (context.assignedControllerNumber &&
                        (context.external || controllers[context.controllerNumber] == null)) {
                    controllers[context.controllerNumber] = launchController(context.controllerNumber,
                            context.reportedType, context.reportedCapabilities, context.supportedButtonFlags);
                }
            }
            for (ControllerHandler.UsbDeviceContext context : handler.usbDeviceContexts.values()) {
                handler.assignControllerNumberIfNeeded(context);
                if (!physical || !context.assignedControllerNumber) continue;
                byte type = context.arrivalType();
                short caps = context.capabilities();
                if (!handler.prefConfig.gamepadMotionSensors) caps &= ~(MoonBridge.LI_CCAP_ACCEL | MoonBridge.LI_CCAP_GYRO);
                boolean isSc26 = com.limelight.binding.input.driver.SteamController2026Driver.isSc26Controller(context.device);
                if (isSc26) {
                    caps = com.limelight.binding.input.driver.SteamController2026Driver.scopeDriverCapabilities(type, caps);
                } else if (type == MoonBridge.LI_CTYPE_STEAM) {
                    caps &= ~com.limelight.binding.input.driver.SteamController2026Driver.LI_CCAP_STEAM_ATTRIBUTES;
                    caps |= SteamControls.LI_CCAP_STEAM_HAPTIC;
                }
                short scopedCaps = withSteamControls(context.controllerNumber, caps, context.buttonMap);
                if (isSc26) {
                    scopedCaps = com.limelight.binding.input.driver.SteamController2026Driver.scopeDriverCapabilities(type, scopedCaps);
                }
                int buttons = withSteamControlButtons(context.controllerNumber,
                        context.device.getSupportedButtonFlags() | context.buttonMap.targetButtonFlags());
                if (isSc26) {
                    buttons = com.limelight.binding.input.driver.SteamController2026Driver.filterButtonFlags(
                            type, scopedCaps, buttons, false);
                }
                controllers[context.controllerNumber] = launchController(
                        context.controllerNumber, type, scopedCaps, buttons);
            }
            if (controllers[0] == null && announcesOnscreenPad()) {
                controllers[0] = launchController((short) 0, onscreenPadType(),
                        onscreenPadCapabilities(), onscreenPadButtons());
            }
            StringBuilder result = new StringBuilder();
            for (String controller : controllers) {
                if (controller == null) continue;
                if (result.length() != 0) result.append(',');
                result.append(controller);
            }
            return result.toString();
        }
    }

    private static String launchController(short slot, byte type, short capabilities, int buttons) {
        return NightjarInputJni.formatLaunchController(slot, type, capabilities, buttons);
    }

    ControllerHandler.InputDeviceContext getOrCreateInputDeviceContext(int deviceId, InputDevice device) {
        ControllerHandler.InputDeviceContext existing = handler.inputDeviceContexts.getInt(deviceId);
        if (existing != null) {
            return existing;
        }
        // Build outside the map bin lock so Binder calls do not stall concurrent map readers.
        ControllerHandler.InputDeviceContext created = handler.createInputDeviceContextForDevice(device);
        ControllerHandler.InputDeviceContext raced = handler.inputDeviceContexts.putIfAbsent(deviceId, created);
        return raced != null ? raced : created;
    }

    ControllerHandler.InputDeviceContext prepareInputDevice(int deviceId) {
        InputDevice device = InputDevice.getDevice(deviceId);
        // Built-in or virtual devices that merely advertise gamepad keys (#29, #30) get a
        // number when they first send gamepad input, never ahead of the real pads.
        if (!ControllerDeviceClassifier.isPlayerPad(device) || handler.classifier.awaitingGamepadButton(device)) return null;
        // In split screen, a pad the other side plays with is that side's alone.
        if (!ControllerHandler.padsOfThisProcess.test(deviceId)) return null;
        ControllerHandler.InputDeviceContext context = getOrCreateInputDeviceContext(deviceId, device);
        handler.assignControllerNumberIfNeeded(context);
        return context;
    }

    void prepareInputDevices() {
        preparing = true;
        try {
            // The order the player chose goes before the passes, which find those pads in place.
            if (NightjarInputJni.playersChosen()) handler.players.assignInOrder();
            prepareInPasses();
        } finally {
            preparing = false;
        }
    }

    private void prepareInPasses() {
        // External pads with sticks first (0), then USB-driver pads (1), then external
        // button-only pads with real face buttons (2), then built-in controls (3), which
        // share player 1 and so must find external pads already in place (nightjar#318).
        for (int pass = 0; pass < 4; pass++) {
            if (pass == 1) {
                for (ControllerHandler.UsbDeviceContext context : handler.usbDeviceContexts.values()) {
                    handler.assignControllerNumberIfNeeded(context);
                }
                continue;
            }
            for (int id : InputDevice.getDeviceIds()) {
                InputDevice device = InputDevice.getDevice(id);
                if (device == null) continue;
                boolean external = ControllerDeviceClassifier.isExternal(device);
                boolean sticks = ControllerDeviceClassifier.hasJoystickAxes(device);
                if (NightjarInputJni.launchPassForInputDevice(external, sticks) == pass) {
                    prepareInputDevice(id);
                }
            }
        }
    }

    private int countAttachedDualSenses() {
        UsbManager usbManager = (UsbManager) handler.activityContext.getSystemService(Context.USB_SERVICE);
        if (usbManager == null) return 0;
        int count = 0;
        for (UsbDevice device : usbManager.getDeviceList().values()) {
            // A pad still at the USB permission prompt, or whose driver failed, cannot arrive in time.
            if (DualSenseController.canClaimDevice(device) && usbManager.hasPermission(device) &&
                    !handler.failedUsbDevices.contains(device.getDeviceId())) count++;
        }
        return count;
    }

    /**
     * The wired Xbox pads the stream's USB driver runs, for their vibration or by "Always use the USB driver". Android stops
     * listing such a pad a second or more before the driver reports it, and a game that starts in between would miss it.
     */
    private int countXboxPadsOfTheUsbDriver() {
        if (!handler.usbDriverBound || !handler.prefConfig.sendControllers) return 0;
        UsbManager usbManager = (UsbManager) handler.activityContext.getSystemService(Context.USB_SERVICE);
        if (usbManager == null) return 0;
        int count = 0;
        for (UsbDevice device : usbManager.getDeviceList().values()) {
            if (usbManager.hasPermission(device) && !handler.failedUsbDevices.contains(device.getDeviceId())
                    && UsbDriverService.takesXboxPad(handler.activityContext, device, handler.prefConfig)) count++;
        }
        return count;
    }

    private int countAttachedSteamControllers() {
        UsbManager usbManager = (UsbManager) handler.activityContext.getSystemService(Context.USB_SERVICE);
        if (usbManager == null) return 0;
        int count = 0;
        for (UsbDevice device : usbManager.getDeviceList().values()) {
            if (com.limelight.binding.input.driver.SteamController2026Driver.canClaimDevice(device)
                    && !com.limelight.binding.input.driver.SteamController2026Driver.isPuckDevice(
                            device.getVendorId(), device.getProductId())
                    && usbManager.hasPermission(device)
                    && !com.limelight.binding.usb.UsbForwarding.isForwardingDevice(device)
                    && !handler.failedUsbDevices.contains(device.getDeviceId())) {
                count++;
            }
        }
        return count;
    }

    void resendControllerArrivals() {
        if (handler.stopped || !handler.conn.canSendControllerInput()) return;
        handler.connectionStarted = true;
        if (handler.onscreenOwnPlayerSession) {
            // Before any pad, so the PC's own numbering starts with it too. The neutral state is
            // for hosts that plug a controller at its first input instead of at its arrival.
            sendOnscreenPadArrival();
            handler.sendControllerInputPacket(handler.defaultContext);
        }
        for (ControllerHandler.InputDeviceContext context : handler.inputDeviceContexts.values()) {
            if (context.assignedControllerNumber) context.sendControllerArrival();
        }
        for (ControllerHandler.UsbDeviceContext context : handler.usbDeviceContexts.values()) {
            if (context.assignedControllerNumber) context.sendControllerArrival();
        }
        // Newly assigned pads announce themselves here.
        prepareInputDevices();
        if (!handler.onscreenOwnPlayerSession && announcesOnscreenPad()) sendOnscreenPadArrival();
        for (ControllerHandler.InputDeviceContext context : handler.inputDeviceContexts.values()) {
            if (context.assignedControllerNumber) handler.sendControllerInputPacket(context);
        }
        for (ControllerHandler.UsbDeviceContext context : handler.usbDeviceContexts.values()) {
            handler.sendControllerInputPacket(context);
        }
    }
}

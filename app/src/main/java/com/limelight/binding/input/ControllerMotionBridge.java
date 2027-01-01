package com.limelight.binding.input;

import android.app.Activity;
import android.content.Context;
import android.hardware.Sensor;
import android.hardware.SensorEvent;
import android.hardware.SensorEventListener;
import android.hardware.SensorManager;
import android.hardware.display.DisplayManager;
import android.os.Build;
import android.os.Looper;
import android.view.Display;

import com.limelight.LimeLog;
import com.limelight.nvstream.http.HostCapabilities;
import com.limelight.nvstream.jni.HandleReaper;
import com.limelight.nvstream.jni.MoonBridge;
import com.limelight.nvstream.jni.NightjarInputJni;

import java.util.concurrent.ConcurrentHashMap;

/**
 * Manages controller and fallback-device motion sensors, display orientation tracking, gyro
 * liveness checks, and host motion state updates for {@link ControllerHandler}.
 */
public final class ControllerMotionBridge {
    private final ControllerHandler handler;
    // The activity display's rotation for device-orientation motion, read per sample without a Display lookup.
    private final DeviceRotation displayRotation = new DeviceRotation();
    // Device motion fallback listeners for the on-screen pad in slot 0 (#235).
    private short onscreenAccelReportRateHz;
    private short onscreenGyroReportRateHz;
    // Another pad took player one from it, and the host's virtual pad with motion went as well.
    private boolean onscreenPadReplaced;
    private MotionListener onscreenAccelListener;
    private MotionListener onscreenGyroListener;
    private final ConcurrentHashMap<Integer, Short> waitingMotionRates = new ConcurrentHashMap<>();

    // Count successful device gyro registrations across on-screen, fallback and USB routes.
    // Motion requests and context teardown can arrive on different threads.
    volatile TouchGyroSensor localAim;
    private volatile int deviceGyros;

    boolean forwardingDeviceGyro() {
        return deviceGyros != 0;
    }

    private synchronized void setForwarding(MotionListener listener, boolean active) {
        if (listener.forwardsDeviceGyro == active) return;
        listener.forwardsDeviceGyro = active;
        deviceGyros += active ? 1 : -1;
        if (deviceGyros == (active ? 1 : 0)) refreshLocalAim();
    }

    private void refreshLocalAim() {
        TouchGyroSensor aim = localAim;
        if (aim != null) handler.mainThreadHandler.post(aim::refresh);
    }

    // What the PC last asked of each player's motion, accelerometer and gyroscope: it goes by the number, whoever has it.
    private final short[][] askedRates = new short[ControllerHandler.MAX_GAMEPADS][2];

    ControllerMotionBridge(ControllerHandler handler) {
        this.handler = handler;
    }

    private static int rateIndex(byte motionType) {
        return motionType == MoonBridge.LI_MOTION_TYPE_GYRO ? 1 : 0;
    }

    /** The pad's motion ends under the number it has; on the main thread. */
    void letGo(ControllerHandler.GenericControllerContext pad) {
        if (pad instanceof ControllerHandler.UsbDeviceContext) {
            ControllerHandler.UsbDeviceContext usb = (ControllerHandler.UsbDeviceContext) pad;
            usb.device.setMotionEventState(MoonBridge.LI_MOTION_TYPE_ACCEL, (short) 0);
            usb.device.setMotionEventState(MoonBridge.LI_MOTION_TYPE_GYRO, (short) 0);
            unregisterUsbDeviceMotion(usb);
        } else {
            disableInputContextSensors((ControllerHandler.InputDeviceContext) pad, true);
        }
    }

    /** The pads on this number move as the PC last asked of it; on the main thread. */
    void askAgain(short controllerNumber) {
        short accel = askedRates[controllerNumber][0], gyro = askedRates[controllerNumber][1];
        handleSetMotionEventState(controllerNumber, MoonBridge.LI_MOTION_TYPE_ACCEL, accel);
        handleSetMotionEventState(controllerNumber, MoonBridge.LI_MOTION_TYPE_GYRO, gyro);
    }

    /** The PC takes its controller of this number away and asks anew for the next one. */
    void forget(short controllerNumber) {
        askedRates[controllerNumber][0] = askedRates[controllerNumber][1] = 0;
    }

    /**
     * Returns the default calibrated {@link Sensor#TYPE_GYROSCOPE}, falling back to
     * {@link Sensor#TYPE_GYROSCOPE_UNCALIBRATED} on devices/tablets that omit calibrated gyro
     * fusion. Both report angular velocity in rad/s in {@code event.values[0..2]} (uncalibrated
     * additionally puts drift estimates in {@code values[3..5]}; nightjar#329).
     */
    public static Sensor findGyroscopeSensor(SensorManager sm) {
        if (sm == null) {
            return null;
        }
        Sensor gyro = sm.getDefaultSensor(Sensor.TYPE_GYROSCOPE);
        if (gyro == null) {
            gyro = sm.getDefaultSensor(Sensor.TYPE_GYROSCOPE_UNCALIBRATED);
        }
        return gyro;
    }

    /** Returns the {@link SensorManager} supplying gyro readings for {@code context} (per-sensor fallback aware). */
    static SensorManager gyroSensorManagerFor(ControllerHandler.InputDeviceContext context) {
        if (context == null) {
            return null;
        }
        return context.gyroSensorManager != null ? context.gyroSensorManager : context.sensorManager;
    }

    /** Formats privacy-safe controller and device gyroscope availability and fallback route for ProblemReport. */
    static String formatMotionDiagnostics(int vendorId, int productId, boolean external,
                                          boolean motionEnabled, boolean fallbackEnabled,
                                          SensorManager controllerSensors, SensorManager gyroFallbackSensors,
                                          SensorManager deviceSensors) {
        boolean devCalGyro = deviceSensors != null && deviceSensors.getDefaultSensor(Sensor.TYPE_GYROSCOPE) != null;
        boolean devUncalGyro = deviceSensors != null && deviceSensors.getDefaultSensor(Sensor.TYPE_GYROSCOPE_UNCALIBRATED) != null;
        boolean devAccel = deviceSensors != null && deviceSensors.getDefaultSensor(Sensor.TYPE_ACCELEROMETER) != null;
        SensorManager effectiveGyro = gyroFallbackSensors != null ? gyroFallbackSensors : controllerSensors;
        String route;
        if (controllerSensors == null && gyroFallbackSensors == null) {
            route = "none";
        } else if (controllerSensors == deviceSensors) {
            route = "device-fallback";
        } else if (gyroFallbackSensors == deviceSensors) {
            route = "controller-accel+device-gyro";
        } else {
            route = "controller-own";
        }
        Sensor chosenGyro = findGyroscopeSensor(effectiveGyro);
        String gyroKind = chosenGyro == null ? "none"
                : chosenGyro.getType() == Sensor.TYPE_GYROSCOPE_UNCALIBRATED ? "uncalibrated" : "calibrated";
        return String.format(java.util.Locale.ROOT,
                "vid=0x%04x pid=0x%04x external=%s motion=%s fallback=%s route=%s gyro=%s deviceGyro=(cal=%s,uncal=%s,accel=%s)",
                vendorId & 0xFFFF, productId & 0xFFFF, external, motionEnabled, fallbackEnabled,
                route, gyroKind, devCalGyro, devUncalGyro, devAccel);
    }

    void recordMotionDiagnostics(ControllerHandler.InputDeviceContext context) {
        if (context == null) return;
        String summary = formatMotionDiagnostics(
                context.vendorId, context.productId, context.external,
                handler.prefConfig.gamepadMotionSensors,
                handler.prefConfig.gamepadMotionSensorsFallbackToDevice,
                context.sensorManager, context.gyroSensorManager, handler.deviceSensorManager);
        LimeLog.info("Controller motion: " + summary);
        com.limelight.utils.ProblemReport.recordControllerMotion(
                String.format(java.util.Locale.ROOT, "%04x:%04x:%s",
                        context.vendorId & 0xFFFF, context.productId & 0xFFFF, context.external ? "ext" : "int"),
                summary);
    }

    /** Stops a pad's rotation on the host, ordered after any sensor sample being sent. */
    void sendGyroAtRest(short controllerNumber) {
        synchronized (handler.motionSendLock) {
            if (handler.gamepad.hasPendingControllerArrival(controllerNumber)) {
                return;
            }
            handler.conn.sendControllerMotionEvent((byte) controllerNumber, MoonBridge.LI_MOTION_TYPE_GYRO, 0, 0, 0);
        }
    }

    /** Unregisters a motion listener so that no sample of it reaches the host from here on. */
    void closeMotionListener(SensorManager sensors, MotionListener listener) {
        // Closed first: a sample already on the sensor thread finds the listener closed, since
        // unregistering alone does not hold back one that was delivered just before.
        listener.close();
        sensors.unregisterListener(listener);
        displayRotation.release(listener);
        if (sensors == handler.deviceSensorManager) setForwarding(listener, false);
    }

    /** Registers a motion listener; one that maps device orientation keeps the rotation current while it is registered. */
    boolean registerMotionListener(SensorManager sensors, Sensor sensor, MotionListener listener,
                                   int samplingPeriodUs) {
        // Acquired before registering, so the first sample already finds the rotation read.
        if (listener.needsDeviceOrientationCorrection) displayRotation.acquire(listener);
        boolean registered = handler.motionSensorThread.register(sensors, sensor, listener, samplingPeriodUs);
        if (registered && sensors == handler.deviceSensorManager && listener.motionType == MoonBridge.LI_MOTION_TYPE_GYRO) {
            setForwarding(listener, true);
        } else if (!registered) {
            listener.close();
            displayRotation.release(listener);
        }
        return registered;
    }

    /** atRest: also tell the PC each gyro is still, unless the caller's release has just done so. */
    void stopSensors(boolean atRest) {
        handler.sensorsEnabled = false;
        // A quick resume must not let a queued refresh see only the enabled state.
        TouchGyroSensor aim = localAim;
        if (aim != null) handler.activityContext.runOnUiThread(aim::cancel);
        for (ControllerHandler.InputDeviceContext deviceContext : handler.inputDeviceContexts.values()) {
            deviceContext.disableSensors(atRest);
        }
        for (ControllerHandler.UsbDeviceContext context : handler.usbDeviceContexts.values()) {
            unregisterUsbDeviceMotion(context);
            if (atRest && handler.prefConfig.sendControllers && handler.prefConfig.gamepadMotionSensors
                    && context.assignedControllerNumber && !context.arrivalPending
                    && (context.capabilities() & MoonBridge.LI_CCAP_GYRO) != 0) {
                sendGyroAtRest(context.controllerNumber);
            }
        }
        boolean gyroStopped;
        synchronized (handler) {
            gyroStopped = stopOnscreenSensors();
        }
        // A release ends the turns of real controllers, never that of the phone's own gyro.
        if (gyroStopped) sendGyroAtRest((short) 0);
    }

    // Slot assignment (including USB hotplug), registration and teardown share the handler lock.
    void retireOnscreenMotion() {
        onscreenAccelReportRateHz = onscreenGyroReportRateHz = 0;
        stopOnscreenSensors();
    }

    // A pad in another slot can borrow the phone sensors without replacing player one.
    void handOffOnscreenMotion(short slot) {
        boolean gyroStopped = stopOnscreenSensors();
        if (slot != 0) {
            if (gyroStopped) sendGyroAtRest((short) 0);
        } else if (handler.conn.getHostDetails().caps.has(HostCapabilities.Feature.CONTROLLER_PREPARATION)) {
            // A host that builds its virtual pads from what is announced replaces this one on the
            // new pad's arrival, then asks again if the new one uses motion. Sunshine and Apollo
            // keep theirs and never ask again, so their rates have to outlast the pad.
            onscreenPadReplaced |= onscreenAccelReportRateHz != 0 || onscreenGyroReportRateHz != 0;
            onscreenAccelReportRateHz = onscreenGyroReportRateHz = 0;
        }
    }

    /** What a host that never asks again wanted of player one is the new pad's to answer. */
    void passOnOnscreenMotion() {
        handler.slots.reapplyMotionRates((short) 0, onscreenGyroReportRateHz, onscreenAccelReportRateHz);
    }

    private boolean stopOnscreenSensors() {
        boolean gyroStopped = onscreenGyroListener != null;
        SensorManager sm = handler.deviceSensorManager;
        if (onscreenGyroListener != null) {
            if (sm != null) closeMotionListener(sm, onscreenGyroListener);
            onscreenGyroListener = null;
        }
        if (onscreenAccelListener != null) {
            if (sm != null) closeMotionListener(sm, onscreenAccelListener);
            onscreenAccelListener = null;
        }
        return gyroStopped;
    }

    void enableSensors() {
        if (handler.stopped) {
            return;
        }

        handler.sensorsEnabled = true;
        refreshLocalAim();

        for (ControllerHandler.InputDeviceContext deviceContext : handler.inputDeviceContexts.values()) {
            deviceContext.enableSensors();
        }
        for (ControllerHandler.UsbDeviceContext context : handler.usbDeviceContexts.values()) {
            registerUsbDeviceMotion(context, MoonBridge.LI_MOTION_TYPE_ACCEL);
            registerUsbDeviceMotion(context, MoonBridge.LI_MOTION_TYPE_GYRO);
        }
        resumeOnscreenMotion();
    }

    void resumeOnscreenMotion() {
        synchronized (handler) {
            if (handler.stopped || !handler.sensorsEnabled || deviceSensorsInUse()) return;
            if (onscreenAccelReportRateHz == 0 && onscreenGyroReportRateHz == 0) {
                // The pad that left had no motion, and neither has the virtual pad it leaves
                // behind. The on-screen pad's own arrival brings one with motion back.
                if (onscreenPadReplaced && handler.slots.announceOnscreenPadAgain()) onscreenPadReplaced = false;
                return;
            }
            onscreenPadReplaced = false;
            if (onscreenAccelReportRateHz != 0 && onscreenAccelListener == null) {
                updateOnscreenMotion(MoonBridge.LI_MOTION_TYPE_ACCEL, onscreenAccelReportRateHz);
            }
            if (onscreenGyroReportRateHz != 0 && onscreenGyroListener == null) {
                updateOnscreenMotion(MoonBridge.LI_MOTION_TYPE_GYRO, onscreenGyroReportRateHz);
            }
        }
    }

    private void updateOnscreenMotion(byte motionType, short reportRateHz) {
        if (!handler.stopped && (handler.slots.hasSlotZeroDevice()
                || (handler.onscreenOwnPlayerSession && deviceSensorsInUse()))) {
            // Another pad has player one or the phone sensors. Keep the host's current demand,
            // including zero: it does not ask again when that pad leaves.
            stopOnscreenSensors();
            if (motionType == MoonBridge.LI_MOTION_TYPE_ACCEL) onscreenAccelReportRateHz = reportRateHz;
            if (motionType == MoonBridge.LI_MOTION_TYPE_GYRO) onscreenGyroReportRateHz = reportRateHz;
            return;
        }
        if (handler.stopped || !handler.slots.announcesOnscreenPad() || handler.slots.onscreenDeviceMotionCapabilities() == 0) {
            retireOnscreenMotion();
            return;
        }
        SensorManager sm = handler.deviceSensorManager;
        if (sm == null) return;
        switch (motionType) {
            case MoonBridge.LI_MOTION_TYPE_ACCEL:
                onscreenAccelReportRateHz = reportRateHz;
                if (onscreenAccelListener != null) {
                    closeMotionListener(sm, onscreenAccelListener);
                    onscreenAccelListener = null;
                }
                Sensor accel = sm.getDefaultSensor(Sensor.TYPE_ACCELEROMETER);
                if (handler.sensorsEnabled && reportRateHz != 0 && accel != null) {
                    MotionListener listener = createSensorListener((short) 0, motionType, true, null);
                    if (registerMotionListener(sm, accel, listener, NightjarInputJni.motionSamplingPeriodUs(reportRateHz))) {
                        onscreenAccelListener = listener;
                    }
                }
                break;
            case MoonBridge.LI_MOTION_TYPE_GYRO:
                onscreenGyroReportRateHz = reportRateHz;
                if (onscreenGyroListener != null) {
                    closeMotionListener(sm, onscreenGyroListener);
                    onscreenGyroListener = null;
                }
                Sensor gyro = findGyroscopeSensor(sm);
                if (handler.sensorsEnabled && reportRateHz != 0 && gyro != null) {
                    MotionListener listener = createSensorListener((short) 0, motionType, true, null);
                    if (registerMotionListener(sm, gyro, listener, NightjarInputJni.motionSamplingPeriodUs(reportRateHz))) {
                        onscreenGyroListener = listener;
                    }
                }
                break;
        }
    }

    /** Whether a pad already streams this device's motion sensors, which only one pad may. */
    boolean deviceSensorsInUse() {
        if (handler.deviceSensorManager == null) return false;
        for (ControllerHandler.InputDeviceContext context : handler.inputDeviceContexts.values()) {
            if (context.sensorManager == handler.deviceSensorManager
                    || context.gyroSensorManager == handler.deviceSensorManager) return true;
        }
        for (ControllerHandler.UsbDeviceContext context : handler.usbDeviceContexts.values()) {
            if (context.deviceSensors != null) return true;
        }
        return false;
    }

    // Player 1's controller gyroscope gets a liveness check when its demand may move to the device
    // gyroscope, the way Moonlight V+ does it.
    boolean checksGyroLiveness(short controllerNumber, SensorManager controllerSensors) {
        return NightjarInputJni.checksGyroLiveness(
                controllerNumber, handler.deviceFallbackSlot, controllerSensors == handler.deviceSensorManager,
                handler.prefConfig.gamepadMotionSensorsFallbackToDevice,
                findGyroscopeSensor(handler.deviceSensorManager) != null);
    }

    // A controller gyroscope that reports only zeros hands both motion sensors to the device's own.
    // The new context keeps the device sensors through a reconfiguration, like the plain fallback.
    void fallBackToDeviceSensors(ControllerHandler.InputDeviceContext context) {
        synchronized (handler) {
            if (handler.stopped || context.destroyed || handler.deviceSensorManager == null
                    || deviceSensorsInUse()) return;
            LimeLog.warning("Gyroscope of " + context.name + " reports only zeros; using the device's motion sensors");
            context.disableSensors();
            // The host's pad stays the same and gets no new arrival, so keep its demand.
            if (stopOnscreenSensors() && context.controllerNumber != 0) sendGyroAtRest((short) 0);
            context.sensorManager = handler.deviceSensorManager;
            context.gyroSensorManager = null;
        }
        recordMotionDiagnostics(context);
        context.enableSensorRunnable.run();
    }

    private boolean deferredToJoyConMotionPeer(ControllerHandler.InputDeviceContext context, int sensorType) {
        return handler.joyCon.shouldDeferMotionToPeer(context, sensorType);
    }

    MotionListener createSensorListener(final short controllerNumber, final byte motionType,
                                        final boolean needsDeviceOrientationCorrection,
                                        final ControllerHandler.InputDeviceContext livenessContext) {
        return createSensorListener(controllerNumber, motionType, needsDeviceOrientationCorrection, livenessContext, null);
    }

    /** {@code gyroMapping} is a controller's own gyroscope's mapping; null for accelerometers and this device's sensors. */
    MotionListener createSensorListener(final short controllerNumber, final byte motionType,
                                        final boolean needsDeviceOrientationCorrection,
                                        final ControllerHandler.InputDeviceContext livenessContext,
                                        final GyroAxisTransformer gyroMapping) {
        return new MotionListener(controllerNumber, motionType, needsDeviceOrientationCorrection, livenessContext,
                gyroMapping);
    }

    void handleSetMotionEventState(final short controllerNumber, final byte motionType, short reportRateHz) {
        if (Looper.myLooper() != Looper.getMainLooper()) {
            // Only the newest rate per sensor waits for the main thread: a game that turns motion off and on
            // while that is busy costs one registration there, not one per request.
            int sensor = controllerNumber << 8 | (motionType & 0xFF);
            if (waitingMotionRates.put(sensor, reportRateHz) == null) {
                handler.mainThreadHandler.post(() ->
                        handleSetMotionEventState(controllerNumber, motionType, waitingMotionRates.remove(sensor)));
            }
            return;
        }
        if (handler.stopped) {
            return;
        }
        if (controllerNumber >= 0 && controllerNumber < askedRates.length) {
            askedRates[controllerNumber][rateIndex(motionType)] = reportRateHz;
        }

        for (ControllerHandler.UsbDeviceContext context : handler.usbDeviceContexts.values()) {
            if (context.assignedControllerNumber && context.controllerNumber == controllerNumber) {
                short rate = (short) NightjarInputJni.usbMotionRateHz(
                        reportRateHz, handler.prefConfig.gamepadMotionSensors,
                        handler.dropsMotionAndTouchpadFor(context.buttonMap), context.deviceSensors != null);
                if (context.deviceSensors != null) {
                    setUsbDeviceMotion(context, motionType, rate);
                }
                else {
                    context.device.setMotionEventState(motionType, rate);
                }
            }
        }

        // Report rate is restricted to <= 200 Hz without the HIGH_SAMPLING_RATE_SENSORS permission
        reportRateHz = (short) NightjarInputJni.clampMotionRateHz(reportRateHz);

        for (ControllerHandler.InputDeviceContext deviceContext : handler.inputDeviceContexts.values()) {

            if (deviceContext.assignedControllerNumber && deviceContext.controllerNumber == controllerNumber) {
                // Store the desired report rate even if we don't have sensors. In some cases,
                // input devices can be reconfigured at runtime which results in a change where
                // sensors disappear and reappear. By storing the desired report rate, we can
                // reapply the desired motion sensor configuration after they reappear.
                switch (motionType) {
                    case MoonBridge.LI_MOTION_TYPE_ACCEL:
                        deviceContext.accelReportRateHz = reportRateHz;
                        break;
                    case MoonBridge.LI_MOTION_TYPE_GYRO:
                        deviceContext.gyroReportRateHz = reportRateHz;
                        break;
                }

                handler.mainThreadHandler.removeCallbacks(deviceContext.enableSensorRunnable);

                SensorManager sm = deviceContext.sensorManager;
                SensorManager gyroSm = gyroSensorManagerFor(deviceContext);
                if (sm == null && gyroSm == null) {
                    continue;
                }

                switch (motionType) {
                    case MoonBridge.LI_MOTION_TYPE_ACCEL:
                        if (sm == null) {
                            break;
                        }
                        if (deviceContext.accelListener != null) {
                            closeMotionListener(sm, deviceContext.accelListener);
                            deviceContext.accelListener = null;
                        }

                        // Combined Joy-Con pair: defer to the preferred Right half when it carries this sensor.
                        if (deferredToJoyConMotionPeer(deviceContext, Sensor.TYPE_ACCELEROMETER)) {
                            break;
                        }

                        // Enable the accelerometer if requested
                        Sensor accelSensor = sm.getDefaultSensor(Sensor.TYPE_ACCELEROMETER);
                        if (handler.sensorsEnabled && reportRateHz != 0 && accelSensor != null) {
                            MotionListener listener = createSensorListener(controllerNumber, motionType, sm == handler.deviceSensorManager, null);
                            if (registerMotionListener(sm, accelSensor, listener, NightjarInputJni.motionSamplingPeriodUs(reportRateHz))) {
                                deviceContext.accelListener = listener;
                            }
                        }
                        break;
                    case MoonBridge.LI_MOTION_TYPE_GYRO:
                        if (deviceContext.gyroListener != null) {
                            SensorManager prevGyroSm = deviceContext.gyroListenerManager != null
                                    ? deviceContext.gyroListenerManager : gyroSm;
                            if (prevGyroSm != null) {
                                closeMotionListener(prevGyroSm, deviceContext.gyroListener);
                            }
                            deviceContext.gyroListener = null;
                            deviceContext.gyroListenerManager = null;
                        }
                        if (gyroSm == null) {
                            break;
                        }

                        if (deferredToJoyConMotionPeer(deviceContext, Sensor.TYPE_GYROSCOPE)) {
                            break;
                        }

                        // Enable the gyroscope if requested (calibrated first, uncalibrated fallback on tablets; nightjar#329)
                        Sensor gyroSensor = findGyroscopeSensor(gyroSm);
                        if (handler.sensorsEnabled && reportRateHz != 0 && gyroSensor != null) {
                            boolean isDeviceSensor = gyroSm == handler.deviceSensorManager;
                            MotionListener listener = createSensorListener(controllerNumber, motionType, isDeviceSensor,
                                    checksGyroLiveness(controllerNumber, gyroSm) ? deviceContext : null,
                                    isDeviceSensor ? null
                                            : GyroMappingPreferences.transformer(handler.activityContext, deviceContext.inputDevice));
                            if (registerMotionListener(gyroSm, gyroSensor, listener, NightjarInputJni.motionSamplingPeriodUs(reportRateHz))) {
                                deviceContext.gyroListener = listener;
                                deviceContext.gyroListenerManager = gyroSm;
                            }
                        }
                        break;
                }
            }
        }
        if (controllerNumber == 0) {
            synchronized (handler) {
                updateOnscreenMotion(motionType, reportRateHz);
            }
        }
    }

    void disableInputContextSensors(ControllerHandler.InputDeviceContext context, boolean atRest) {
        // Stop any pending enablement
        handler.mainThreadHandler.removeCallbacks(context.enableSensorRunnable);

        // Unregister all sensor listeners
        if (context.gyroListener != null) {
            SensorManager gsm = context.gyroListenerManager != null
                    ? context.gyroListenerManager : gyroSensorManagerFor(context);
            if (gsm != null) {
                closeMotionListener(gsm, context.gyroListener);
            }
            context.gyroListener = null;
            context.gyroListenerManager = null;

            // Send a gyro event to ensure the virtual controller is stationary
            if (atRest) {
                sendGyroAtRest(context.controllerNumber);
            }
        }
        if (context.accelListener != null) {
            if (context.sensorManager != null) {
                closeMotionListener(context.sensorManager, context.accelListener);
            }
            context.accelListener = null;

            // We leave the acceleration as-is to preserve the attitude of the controller
        }
    }

    void setUsbDeviceMotion(ControllerHandler.UsbDeviceContext context, byte motionType, short reportRateHz) {
        if (motionType == MoonBridge.LI_MOTION_TYPE_GYRO) context.gyroReportRateHz = reportRateHz;
        else if (motionType == MoonBridge.LI_MOTION_TYPE_ACCEL) context.accelReportRateHz = reportRateHz;
        else return;
        registerUsbDeviceMotion(context, motionType);
    }

    /** Registers the device sensor for the motion type at the rate the host asked for, if any. */
    void registerUsbDeviceMotion(ControllerHandler.UsbDeviceContext context, byte motionType) {
        if (context.deviceSensors == null) return;
        boolean gyro = motionType == MoonBridge.LI_MOTION_TYPE_GYRO;
        MotionListener old = gyro ? context.gyroListener : context.accelListener;
        if (old != null) closeMotionListener(context.deviceSensors, old);
        MotionListener listener = null;
        short rate = gyro ? context.gyroReportRateHz : context.accelReportRateHz;
        Sensor sensor = gyro ? findGyroscopeSensor(context.deviceSensors)
                : context.deviceSensors.getDefaultSensor(Sensor.TYPE_ACCELEROMETER);
        if (!handler.stopped && handler.sensorsEnabled
                && context.assignedControllerNumber && !context.arrivalPending
                && rate != 0 && sensor != null) {
            listener = createSensorListener(context.controllerNumber, motionType, true, null);
            if (!registerMotionListener(context.deviceSensors, sensor, listener, NightjarInputJni.motionSamplingPeriodUs(rate))) {
                listener = null;
            }
        }
        if (gyro) context.gyroListener = listener;
        else context.accelListener = listener;
    }

    void unregisterUsbDeviceMotion(ControllerHandler.UsbDeviceContext context) {
        if (context.deviceSensors == null) return;
        if (context.gyroListener != null) closeMotionListener(context.deviceSensors, context.gyroListener);
        if (context.accelListener != null) closeMotionListener(context.deviceSensors, context.accelListener);
        context.gyroListener = null;
        context.accelListener = null;
    }

    /**
     * The activity display's rotation. Held by the motion listeners that map device orientation:
     * read when the first one registers, kept current by a display listener that lives only while
     * one is registered. Display callbacks run on the main thread; the cached value is volatile.
     */
    private final class DeviceRotation implements DisplayManager.DisplayListener {
        private volatile int rotation;
        private volatile int displayId;
        private int holders; // guarded by this

        /** The activity's own display (API 30+ Activity.getDisplay), falling back to the default. */
        private Display activityDisplay() {
            Activity activity = handler.activityContext;
            if (activity != null && Build.VERSION.SDK_INT >= Build.VERSION_CODES.R) {
                try {
                    Display display = activity.getDisplay();
                    if (display != null && display.isValid()) return display;
                } catch (UnsupportedOperationException ignored) {
                    // Activity context may not yet be associated with a display.
                }
            }
            return activity.getWindowManager().getDefaultDisplay();
        }

        synchronized void acquire(MotionListener listener) {
            if (listener.holdsRotation) return;
            listener.holdsRotation = true;
            if (holders++ == 0) {
                Display display = activityDisplay();
                displayId = display.getDisplayId();
                rotation = display.getRotation();
                displayManager().registerDisplayListener(this, handler.mainThreadHandler);
            }
        }

        synchronized void release(MotionListener listener) {
            if (!listener.holdsRotation) return;
            listener.holdsRotation = false;
            if (--holders == 0) displayManager().unregisterDisplayListener(this);
        }

        int rotation() {
            return rotation;
        }

        private DisplayManager displayManager() {
            return (DisplayManager) handler.activityContext.getSystemService(Context.DISPLAY_SERVICE);
        }

        @Override
        public void onDisplayAdded(int addedDisplayId) {
        }

        @Override
        public void onDisplayRemoved(int removedDisplayId) {
        }

        @Override
        public void onDisplayChanged(int changedDisplayId) {
            // Read the activity's display again, not only the one cached: the window may have
            // moved to another display (Dual screen, a foldable's cover screen).
            Display display = activityDisplay();
            if (changedDisplayId == displayId || display.getDisplayId() != displayId) {
                displayId = display.getDisplayId();
                rotation = display.getRotation();
            }
        }
    }

    /**
     * One motion sensor of one pad. Its events arrive on {@link ControllerHandler#motionSensorThread},
     * in the order the sensor produced them, so everything here that the main thread also touches
     * is either volatile or under {@link ControllerHandler#motionSendLock}.
     */
    final class MotionListener implements SensorEventListener {
        private final short controllerNumber;
        private final byte motionType;
        private final boolean needsDeviceOrientationCorrection;
        private final ControllerHandler.InputDeviceContext livenessContext;
        private final float[] motionOut = new float[3];
        private final HandleReaper.Token reaper;
        private volatile long filterHandle;
        // Set by closeMotionListener() on the thread that unregisters this listener.
        volatile boolean closed;
        // Whether this listener holds the display rotation; guarded by the DeviceRotation monitor.
        boolean holdsRotation;
        boolean forwardsDeviceGyro;

        MotionListener(short controllerNumber, byte motionType, boolean needsDeviceOrientationCorrection,
                       ControllerHandler.InputDeviceContext livenessContext, GyroAxisTransformer gyroMapping) {
            this.controllerNumber = controllerNumber;
            this.motionType = motionType;
            this.needsDeviceOrientationCorrection = needsDeviceOrientationCorrection;
            this.livenessContext = livenessContext;
            GyroAxisTransformer map = gyroMapping != null ? gyroMapping : GyroAxisTransformer.identity();
            this.filterHandle = NightjarInputJni.motionFilterCreate(
                    motionType, needsDeviceOrientationCorrection, livenessContext != null,
                    gyroMapping != null, map.sourceAxes[0], map.sourceAxes[1], map.sourceAxes[2],
                    map.signs[0], map.signs[1], map.signs[2],
                    map.horizontalSensitivity, map.verticalSensitivity);
            this.reaper = HandleReaper.register(this, filterHandle, NightjarInputJni::motionFilterDestroy);
        }

        void close() {
            closed = true;
            filterHandle = 0L;
            reaper.close();
        }

        @Override
        public void onSensorChanged(SensorEvent sensorEvent) {
            if (closed || handler.stopped || !handler.sensorsEnabled || !handler.inputEnabled
                    || !handler.prefConfig.sendControllers
                    || handler.gamepad.hasPendingControllerArrival(controllerNumber)) {
                return;
            }
            int rotation = needsDeviceOrientationCorrection ? displayRotation.rotation() : 0;
            int step = NightjarInputJni.motionSampleStep(
                    filterHandle, sensorEvent.values[0], sensorEvent.values[1], sensorEvent.values[2],
                    sensorEvent.timestamp, rotation, GyroDiagnosticOverlay.isFlydigiForced(), motionOut);
            if ((step & 1) != 0) {
                handler.mainThreadHandler.post(() -> fallBackToDeviceSensors(livenessContext));
            }
            if ((step & 2) == 0) {
                return;
            }

            synchronized (handler.motionSendLock) {
                // Asked again under the lock: the main thread may have ended this pad's motion and
                // sent its stationary report since the check above, and this sample must not follow it.
                if (closed || handler.stopped || !handler.sensorsEnabled || !handler.inputEnabled
                        || !handler.prefConfig.sendControllers
                        || handler.gamepad.hasPendingControllerArrival(controllerNumber)) {
                    return;
                }
                float mx = motionOut[0];
                float my = motionOut[1];
                float mz = motionOut[2];
                if (GyroDiagnosticOverlay.isEnabled()) {
                    GyroDiagnosticOverlay.report("sensor", controllerNumber, motionType, mx, my, mz);
                }
                handler.conn.sendControllerMotionEvent((byte) controllerNumber, motionType, mx, my, mz);
            }
        }

        @Override
        public void onAccuracyChanged(Sensor sensor, int accuracy) {}
    }
}

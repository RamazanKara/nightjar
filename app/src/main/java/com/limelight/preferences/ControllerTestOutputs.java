package com.limelight.preferences;

import android.app.Activity;
import android.app.PendingIntent;
import android.content.BroadcastReceiver;
import android.content.Context;
import android.content.Intent;
import android.content.IntentFilter;
import android.hardware.Sensor;
import android.hardware.SensorEventListener;
import android.hardware.SensorManager;
import android.hardware.lights.Light;
import android.hardware.lights.LightState;
import android.hardware.lights.LightsManager;
import android.hardware.lights.LightsRequest;
import android.hardware.usb.UsbDevice;
import android.hardware.usb.UsbManager;
import android.os.Build;
import android.os.Handler;
import android.os.Vibrator;
import android.os.VibratorManager;
import android.view.InputDevice;
import android.view.View;
import android.widget.TextView;

import androidx.annotation.RequiresApi;

import com.google.android.material.chip.Chip;
import com.google.android.material.chip.ChipGroup;
import com.limelight.LimeLog;
import com.limelight.R;
import com.limelight.binding.input.BluetoothRumblePermission;
import com.limelight.binding.input.ControllerButtonMap;
import com.limelight.binding.input.InputRumbleThrottle;
import com.limelight.binding.input.ControllerTestModel;
import com.limelight.binding.input.RumblePolicy;
import com.limelight.binding.input.RumbleTest;
import com.limelight.binding.input.driver.AbstractController;
import com.limelight.binding.input.driver.WiredXboxRumble;
import com.limelight.binding.input.haptics.BluetoothHidRumbleCompanion;
import com.limelight.binding.input.haptics.BluetoothRumbleTest;
import com.limelight.binding.input.haptics.GameSirHidRumbleSink;
import com.limelight.binding.input.haptics.GameSirRumbleChoice;
import com.limelight.binding.input.haptics.RumbleUsbPermission;
import com.limelight.binding.usb.UsbForwarding;
import com.limelight.nvstream.jni.MoonBridge;

import java.util.ArrayList;
import java.util.HashSet;
import java.util.List;
import java.util.Map;
import java.util.Set;
import java.util.concurrent.ConcurrentHashMap;
import java.util.concurrent.ExecutorService;
import java.util.concurrent.Executors;
import java.util.concurrent.RejectedExecutionException;
import java.util.concurrent.atomic.AtomicLong;
import java.util.function.Supplier;

/**
 * Hardware output probing, action chip construction, rumble/light control, and motion-sensor
 * registration for {@link ControllerTestActivity}.
 */
final class ControllerTestOutputs {
    private static final int RUMBLE_MS = 600;
    private static final int REQUEST_NEARBY_DEVICES = 0x5C27;
    private static final String ACTION_COMPANION_USB_PERMISSION =
            "com.limelight.CONTROLLER_TEST_RUMBLE_USB_PERMISSION";
    private static final int[] LIGHT_COLORS = {0xFFFF0000, 0xFF00FF00, 0xFF0000FF};
    private static final int[] LIGHT_NAMES = {R.string.controller_test_light_red,
            R.string.controller_test_light_green, R.string.controller_test_light_blue};

    private final Context context;
    private final UsbManager usbManager;
    private final Handler handler;
    private final SensorEventListener sensorListener;
    private final Supplier<InputDevice> deviceSupplier;
    private final Supplier<AbstractController> usbSupplier;
    private final ChipGroup rumbleActions, lightActions;
    private final TextView rumbleNote, lightsNote;
    private final Runnable rumbleTimeout = this::stopRumble;

    private boolean rumbleDisabledForStreams;
    private boolean motionFallbackToDevice;
    private RumblePolicy.Feel rumbleFeel = RumblePolicy.Feel.STANDARD;

    private VibratorManager vibratorManager;
    private Vibrator vibrator;
    private final ExecutorService companionIoExecutor = Executors.newSingleThreadExecutor(r -> {
        Thread t = new Thread(r, "ControllerTestRumbleIO");
        t.setDaemon(true);
        return t;
    });
    private final AtomicLong companionGeneration = new AtomicLong();
    private final Set<GameSirHidRumbleSink> pendingOpenedSinks = ConcurrentHashMap.newKeySet();
    private GameSirHidRumbleSink companionRumbleSink;
    private String companionDeviceKey;
    private String companionOpeningKey;
    private int companionVendorId;
    private int companionProductId;
    private final Set<String> companionPermissionRequested = new HashSet<>();
    private final Set<String> companionFailedKeys = new HashSet<>();
    private boolean companionReceiverRegistered;
    private boolean showingCompanionRumbleActions;
    /** For a GameSir controller Nightjar doesn't know: runs its motors once and asks (nightjar#320). */
    private final ControllerRumbleTrial trial;
    /** For a Bluetooth controller Android offers no vibrator for. */
    private final BluetoothRumbleTest bluetoothRumble;
    private boolean askedForNearbyDevices;
    private boolean leftForegroundForNearbyDevices;
    private PreferenceConfiguration config;
    private boolean paused = true;
    private boolean destroyed;
    private LightsManager.LightsSession lightsSession;
    private final List<Light> rgbLights = new ArrayList<>();
    private SensorManager sensorManager;
    private SensorManager gyroSensorManager;
    private Sensor gyroSensor, accelSensor;
    private boolean hasTouchpad, hasMotion, usbLightActive;

    private final BroadcastReceiver companionUsbReceiver = new BroadcastReceiver() {
        @Override
        public void onReceive(Context ctx, Intent intent) {
            if (intent == null || destroyed) {
                return;
            }
            String action = intent.getAction();
            if (ACTION_COMPANION_USB_PERMISSION.equals(action)) {
                trial.permissionAnswered();
                InputDevice current = deviceSupplier.get();
                if (current != null && usbSupplier.get() == null) {
                    openCompanionRumbleIfAvailable(current, false);
                }
            } else if (UsbManager.ACTION_USB_DEVICE_ATTACHED.equals(action)) {
                InputDevice current = deviceSupplier.get();
                if (!paused && current != null && usbSupplier.get() == null) {
                    openCompanionRumbleIfAvailable(current, true);
                    if (trial.candidate(current) != null) buildActions();
                }
            } else if (UsbManager.ACTION_USB_DEVICE_DETACHED.equals(action)) {
                UsbDevice dev = extractUsbDevice(intent);
                if (dev != null) {
                    String key = usbDeviceKey(dev);
                    companionPermissionRequested.remove(key);
                    companionFailedKeys.remove(key);
                    trial.detached(dev);
                    if (key.equals(companionDeviceKey) || key.equals(companionOpeningKey)) {
                        closeCompanionRumble();
                        buildActions();
                    }
                }
            }
        }
    };

    ControllerTestOutputs(Context context, Handler handler, SensorEventListener sensorListener,
                          Supplier<InputDevice> deviceSupplier, Supplier<AbstractController> usbSupplier,
                          ChipGroup rumbleActions, ChipGroup lightActions,
                          TextView rumbleNote, TextView lightsNote) {
        this.context = context;
        this.usbManager = (UsbManager) context.getSystemService(Context.USB_SERVICE);
        this.handler = handler;
        this.sensorListener = sensorListener;
        this.deviceSupplier = deviceSupplier;
        this.usbSupplier = usbSupplier;
        this.rumbleActions = rumbleActions;
        this.lightActions = lightActions;
        this.rumbleNote = rumbleNote;
        this.lightsNote = lightsNote;
        this.bluetoothRumble = new BluetoothRumbleTest(context, this::onBluetoothRumbleChanged);
        this.trial = new ControllerRumbleTrial(context, usbManager, handler, companionIoExecutor,
                new ControllerRumbleTrial.Page() {
            @Override public boolean inFront() {
                return !paused && !destroyed;
            }

            @Override public boolean covered() {
                return !inFront() || !rumbleActions.hasWindowFocus();
            }

            @Override public boolean requestPermission(UsbDevice device) {
                return requestCompanionPermission(device);
            }

            @Override public void noteChanged() {
                InputDevice current = deviceSupplier.get();
                UsbDevice device = usbSupplier.get() == null ? trial.candidate(current) : null;
                int text = device != null ? trial.note(device) : usbSupplier.get() == null ? trial.goneNote(current) : 0;
                if (text != 0) setRumbleNote(text, null);
            }

            @Override public void felt(UsbDevice device, GameSirHidRumbleSink sink) {
                useCompanionRumble(usbDeviceKey(device), device, sink);
                buildActions();
                rumbleActions.requestFocus();
            }
        });
    }

    void start() {
        if (companionReceiverRegistered || usbManager == null) {
            return;
        }
        IntentFilter filter = new IntentFilter();
        filter.addAction(ACTION_COMPANION_USB_PERMISSION);
        filter.addAction(UsbManager.ACTION_USB_DEVICE_ATTACHED);
        filter.addAction(UsbManager.ACTION_USB_DEVICE_DETACHED);
        registerCompanionReceiver(filter);
        companionReceiverRegistered = true;
    }

    @android.annotation.SuppressLint("UnspecifiedRegisterReceiverFlag")
    private void registerCompanionReceiver(IntentFilter filter) {
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU) {
            context.registerReceiver(companionUsbReceiver, filter, Context.RECEIVER_NOT_EXPORTED);
        } else {
            context.registerReceiver(companionUsbReceiver, filter);
        }
    }

    void pause() {
        paused = true;
        if (askedForNearbyDevices) {
            leftForegroundForNearbyDevices = true;
        }
        release();
    }

    void noteWindowFocusLost() {
        if (askedForNearbyDevices) {
            leftForegroundForNearbyDevices = true;
        }
    }

    void resumeCompanionRumble() {
        if (destroyed) {
            return;
        }
        paused = false;
        trial.resume();
        InputDevice dev = deviceSupplier.get();
        boolean tvDirectRumble = InputRumbleThrottle.isAndroid14Tv(context);
        if (dev != null && usbSupplier.get() == null
                && ((vibratorManager == null && vibrator == null) || tvDirectRumble)) {
            if (BluetoothHidRumbleCompanion.hasPermission(context)) {
                BluetoothRumblePermission.granted(context);
                if (bluetoothRumble.needsPermission()
                        || (!bluetoothRumble.ready() && !bluetoothRumble.bluetoothActive() && !bluetoothRumble.androidVibrates())) {
                    if (tvDirectRumble) {
                        // Drop Android vibrators without calling cancel() (Android 14 InputReader race).
                        vibratorManager = null;
                        vibrator = null;
                    }
                    bluetoothRumble.select(dev);
                    buildActions();
                }
            } else if (bluetoothRumble.needsPermission()) {
                if (!askedForNearbyDevices) {
                    maybeAutoAskBluetoothPermission(dev);
                }
                buildActions();
            }
        } else if (dev == null && usbSupplier.get() == null
                && com.limelight.binding.input.driver.SteamControllerBleManager.hasConnectedSteamControllerInputDevice()) {
            if (BluetoothRumblePermission.hasBluetoothConnect(context)) {
                BluetoothRumblePermission.granted(context);
            }
            buildActions();
        }
        if (dev == null || usbSupplier.get() != null || vibratorManager != null || vibrator != null) {
            if (showingCompanionRumbleActions) {
                buildActions();
            }
            return;
        }
        if (companionRumbleSink != null && companionRumbleSink.isOperational()) {
            if (!showingCompanionRumbleActions) {
                buildActions();
            }
            return;
        }
        if (showingCompanionRumbleActions) {
            buildActions();
        }
        openCompanionRumbleIfAvailable(dev, true);
    }

    void onRequestPermissionsResult(int requestCode, int[] grantResults) {
        if (destroyed || requestCode != REQUEST_NEARBY_DEVICES) {
            return;
        }
        boolean wasAsked = askedForNearbyDevices;
        boolean dialogShown = leftForegroundForNearbyDevices;
        askedForNearbyDevices = false;
        leftForegroundForNearbyDevices = false;
        if (grantResults == null || grantResults.length == 0) {
            buildActions();
            return;
        }
        boolean granted = grantResults[0] == android.content.pm.PackageManager.PERMISSION_GRANTED;
        InputDevice dev = deviceSupplier.get();
        if (granted || BluetoothHidRumbleCompanion.hasPermission(context)) {
            BluetoothRumblePermission.granted(context);
            if (dev != null) {
                if (InputRumbleThrottle.isAndroid14Tv(context)) {
                    // Drop Android vibrators without calling cancel() (Android 14 InputReader race).
                    vibratorManager = null;
                    vibrator = null;
                }
                bluetoothRumble.select(dev);
            }
        } else {
            BluetoothRumblePermission.refused(context);
            if (wasAsked && !dialogShown) {
                BluetoothRumblePermission.deniedWithoutPrompt(context);
            }
        }
        buildActions();
    }

    private void maybeAutoAskBluetoothPermission(InputDevice dev) {
        if (paused || destroyed || Build.VERSION.SDK_INT < Build.VERSION_CODES.S
                || dev == null || usbSupplier.get() != null
                || ((vibratorManager != null || vibrator != null) && !InputRumbleThrottle.isAndroid14Tv(context))
                || !bluetoothRumble.needsPermission()
                || !(context instanceof Activity)
                || askedForNearbyDevices
                || !BluetoothRumblePermission.mayAskInTest(context)) {
            return;
        }
        BluetoothRumblePermission.askedInTest(context);
        requestNearbyDevicesPermission();
    }

    @RequiresApi(Build.VERSION_CODES.S)
    private void requestNearbyDevicesPermission() {
        if (!(context instanceof Activity)) {
            return;
        }
        leftForegroundForNearbyDevices = false;
        askedForNearbyDevices = true;
        if (!BluetoothRumblePermission.requestAgain((Activity) context, REQUEST_NEARBY_DEVICES)) {
            askedForNearbyDevices = false;
        }
    }

    void destroy() {
        paused = true;
        destroyed = true;
        release();
        if (companionReceiverRegistered) {
            companionReceiverRegistered = false;
            try {
                context.unregisterReceiver(companionUsbReceiver);
            } catch (RuntimeException ignored) {
            }
        }
        companionPermissionRequested.clear();
        companionFailedKeys.clear();
        companionIoExecutor.shutdown();
        bluetoothRumble.close();
    }

    void configure(PreferenceConfiguration config) {
        this.config = config;
        rumbleDisabledForStreams = config.disableRumble;
        motionFallbackToDevice = config.gamepadMotionSensorsFallbackToDevice;
        rumbleFeel = RumblePolicy.Feel.fromKey(config.rumbleFeel);
    }

    boolean hasTouchpad() {
        return hasTouchpad;
    }

    boolean hasMotion() {
        return hasMotion;
    }

    void markHasTouchpad() {
        hasTouchpad = true;
    }

    void cancelRumbleTimeout() {
        handler.removeCallbacks(rumbleTimeout);
    }

    void armUsbMotion(AbstractController usbController) {
        if (usbController == null ||
                (usbController.getCapabilities() & (MoonBridge.LI_CCAP_ACCEL | MoonBridge.LI_CCAP_GYRO)) == 0) {
            return;
        }
        usbController.setMotionEventState(MoonBridge.LI_MOTION_TYPE_ACCEL, (short) 60);
        usbController.setMotionEventState(MoonBridge.LI_MOTION_TYPE_GYRO, (short) 60);
    }

    // Leaves the controller as it was found: no rumble, the system's lights, no sensor listeners.
    void release() {
        // Paused, a press still counts while Android asks about USB access over the page.
        if (paused && !destroyed) trial.cancel();
        else trial.reset();
        releaseInternal(true);
    }

    /**
     * Releases active outputs before re-selecting {@code next}: preserves an operational GameSir
     * USB rumble companion when re-selecting the same GameSir VID/PID so closing and re-opening
     * interface 1 does not trigger a firmware HID re-enumeration loop (nightjar#326).
     */
    void releaseForNext(InputDevice next) {
        trial.keepFor(next);
        boolean keepCompanion = next != null
                && GameSirRumbleChoice.supports(context, next.getVendorId(), next.getProductId())
                && next.getVendorId() == companionVendorId
                && next.getProductId() == companionProductId
                && ((companionRumbleSink != null && companionRumbleSink.isOperational())
                    || companionOpeningKey != null);
        releaseInternal(!keepCompanion);
    }

    private void releaseInternal(boolean closeCompanion) {
        stopRumble();
        if (closeCompanion) {
            closeCompanionRumble();
        }
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.S && lightsSession != null) {
            lightsSession.close();
            lightsSession = null;
        }
        if (sensorManager != null) {
            sensorManager.unregisterListener(sensorListener);
        }
        if (gyroSensorManager != null && gyroSensorManager != sensorManager) {
            gyroSensorManager.unregisterListener(sensorListener);
        }
        AbstractController usbController = usbSupplier.get();
        if (usbController != null) {
            if (usbLightActive && (usbController.getCapabilities() & MoonBridge.LI_CCAP_RGB_LED) != 0) {
                usbController.setLed((byte) 0, (byte) 0, (byte) 0);
                usbLightActive = false;
            }
            usbController.setMotionEventState(MoonBridge.LI_MOTION_TYPE_ACCEL, (short) 0);
            usbController.setMotionEventState(MoonBridge.LI_MOTION_TYPE_GYRO, (short) 0);
        }
    }

    void reset() {
        reset(true);
    }

    void resetKeepingCompanion() {
        reset(false);
    }

    private void reset(boolean closeCompanion) {
        if (closeCompanion) {
            closeCompanionRumble();
            bluetoothRumble.close();
        }
        vibratorManager = null;
        vibrator = null;
        rgbLights.clear();
        if (sensorManager != null) sensorManager.unregisterListener(sensorListener);
        if (gyroSensorManager != null && gyroSensorManager != sensorManager) {
            gyroSensorManager.unregisterListener(sensorListener);
        }
        sensorManager = null;
        gyroSensorManager = null;
        gyroSensor = accelSensor = null;
        hasTouchpad = hasMotion = false;
    }

    void selectInputDevice(InputDevice dev) {
        bluetoothRumble.select(dev);
        boolean directBt = bluetoothRumble.bluetoothActive();
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.S) {
            selectOutputs(dev, !directBt);
        }
        else if (!directBt && dev.getVibrator().hasVibrator()) {
            vibrator = dev.getVibrator();
        }
        if (directBt) {
            closeCompanionRumble();
        } else if (vibratorManager == null && vibrator == null) {
            openCompanionRumbleIfAvailable(dev, true);
            maybeAutoAskBluetoothPermission(dev);
        } else {
            closeCompanionRumble();
            maybeAutoAskBluetoothPermission(dev);
        }
        selectDeviceMotion(dev.getVendorId(), dev.getProductId(), dev.getName());
        hasTouchpad = detectTouchpad(dev);
    }

    private void onBluetoothRumbleChanged() {
        if (paused || destroyed) {
            return;
        }
        InputDevice current = deviceSupplier.get();
        if (current != null && usbSupplier.get() == null) {
            if (bluetoothRumble.ready() && (vibratorManager != null || vibrator != null)) {
                // Direct BT took over after a temporary fallback: drop Android refs without cancel().
                vibratorManager = null;
                vibrator = null;
            } else if (bluetoothRumble.androidVibrates() && vibratorManager == null && vibrator == null) {
                attachAndroidVibrators(current);
            }
        }
        buildActions();
    }

    private void attachAndroidVibrators(InputDevice dev) {
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.S) {
            VibratorManager manager = dev.getVibratorManager();
            if (manager.getVibratorIds().length > 0) {
                vibratorManager = manager;
                return;
            }
        }
        if (dev.getVibrator().hasVibrator()) {
            vibrator = dev.getVibrator();
        }
    }

    private void openCompanionRumbleIfAvailable(InputDevice dev, boolean allowPermissionPrompt) {
        if (paused || destroyed || dev == null || usbManager == null || usbSupplier.get() != null
                || vibratorManager != null || vibrator != null) {
            return;
        }
        if (!GameSirRumbleChoice.supports(context, dev.getVendorId(), dev.getProductId())) {
            return;
        }
        if (companionRumbleSink != null) {
            if (companionRumbleSink.isOperational()) {
                return;
            }
            closeCompanionRumble();
        }
        Map<String, UsbDevice> devices;
        try {
            devices = usbManager.getDeviceList();
        } catch (RuntimeException e) {
            return;
        }
        if (devices == null || devices.isEmpty()) {
            return;
        }
        UsbDevice matched = null;
        for (UsbDevice usbDev : devices.values()) {
            if (GameSirRumbleChoice.supports(context, usbDev)
                    && usbDev.getVendorId() == dev.getVendorId()
                    && usbDev.getProductId() == dev.getProductId()) {
                matched = usbDev;
                break;
            }
        }
        if (matched == null || UsbForwarding.isForwardingDevice(matched)) {
            return;
        }
        String key = usbDeviceKey(matched);
        if (companionFailedKeys.contains(key) || key.equals(companionOpeningKey)) {
            return;
        }
        if (!usbManager.hasPermission(matched)) {
            if (allowPermissionPrompt && companionPermissionRequested.add(key)) {
                requestCompanionPermission(matched);
            }
            return;
        }
        final long gen = companionGeneration.incrementAndGet();
        final UsbDevice targetDevice = matched;
        companionOpeningKey = key;
        companionVendorId = targetDevice.getVendorId();
        companionProductId = targetDevice.getProductId();
        try {
            companionIoExecutor.execute(() -> {
                if (companionGeneration.get() != gen) {
                    return;
                }
                GameSirHidRumbleSink sink = GameSirRumbleChoice.open(context, usbManager, targetDevice);
                if (sink == null) {
                    handler.post(() -> {
                        if (companionGeneration.get() != gen) {
                            return;
                        }
                        if (key.equals(companionOpeningKey)) {
                            companionOpeningKey = null;
                            if (companionRumbleSink == null) {
                                companionVendorId = 0;
                                companionProductId = 0;
                            }
                        }
                        companionFailedKeys.add(key);
                    });
                    return;
                }
                pendingOpenedSinks.add(sink);
                if (companionGeneration.get() != gen) {
                    if (pendingOpenedSinks.remove(sink)) {
                        sink.stop();
                    }
                    return;
                }
                handler.post(() -> {
                    if (!pendingOpenedSinks.remove(sink)) {
                        return;
                    }
                    if (paused || destroyed || companionGeneration.get() != gen
                            || usbSupplier.get() != null || vibratorManager != null || vibrator != null) {
                        if (key.equals(companionOpeningKey)) {
                            companionOpeningKey = null;
                            if (companionRumbleSink == null) {
                                companionVendorId = 0;
                                companionProductId = 0;
                            }
                        }
                        stopSinkOffMainThread(sink);
                        return;
                    }
                    if (key.equals(companionOpeningKey)) {
                        companionOpeningKey = null;
                    }
                    useCompanionRumble(key, targetDevice, sink);
                    buildActions();
                });
            });
        } catch (RejectedExecutionException ignored) {
            if (key.equals(companionOpeningKey)) {
                companionOpeningKey = null;
                if (companionRumbleSink == null) {
                    companionVendorId = 0;
                    companionProductId = 0;
                }
            }
        }
    }

    private void useCompanionRumble(String key, UsbDevice device, GameSirHidRumbleSink sink) {
        companionRumbleSink = sink;
        companionDeviceKey = key;
        companionVendorId = device.getVendorId();
        companionProductId = device.getProductId();
        sink.setOnFailure(() -> handler.post(() -> {
            if (companionRumbleSink == sink) {
                companionRumbleSink = null;
                companionDeviceKey = null;
                if (companionOpeningKey == null) {
                    companionVendorId = 0;
                    companionProductId = 0;
                }
                companionFailedKeys.add(key);
                buildActions();
            }
        }));
    }

    private void closeCompanionRumble() {
        companionGeneration.incrementAndGet();
        companionOpeningKey = null;
        companionVendorId = 0;
        companionProductId = 0;
        for (GameSirHidRumbleSink pending : new ArrayList<>(pendingOpenedSinks)) {
            if (pendingOpenedSinks.remove(pending)) {
                stopSinkOffMainThread(pending);
            }
        }
        GameSirHidRumbleSink sink = companionRumbleSink;
        companionRumbleSink = null;
        companionDeviceKey = null;
        if (sink != null) {
            stopSinkOffMainThread(sink);
        }
    }

    private void stopSinkOffMainThread(GameSirHidRumbleSink sink) {
        sink.setOnFailure(null);
        sink.stopAsync();
        try {
            companionIoExecutor.execute(() -> sink.awaitShutdown(300L));
        } catch (RejectedExecutionException ignored) {
            // stopAsync() already signaled the sink's daemon worker to send motor-off,
            // release the USB interface, and close the connection.
        }
    }

    /** False if Android refused to take the question. */
    private boolean requestCompanionPermission(UsbDevice dev) {
        int flags = PendingIntent.FLAG_UPDATE_CURRENT;
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.S) {
            flags |= PendingIntent.FLAG_MUTABLE;
        }
        Intent intent = new Intent(ACTION_COMPANION_USB_PERMISSION);
        intent.setPackage(context.getPackageName());
        PendingIntent pi = PendingIntent.getBroadcast(context, dev.getDeviceId(), intent, flags);
        try {
            usbManager.requestPermission(dev, pi);
            return true;
        } catch (RuntimeException e) {
            LimeLog.warning("Controller test USB rumble permission request failed: " + e.getMessage());
            return false;
        }
    }

    private static String usbDeviceKey(UsbDevice dev) {
        String name = dev.getDeviceName();
        return name != null ? name : "id:" + dev.getDeviceId();
    }

    @SuppressWarnings("deprecation")
    private static UsbDevice extractUsbDevice(Intent intent) {
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU) {
            return intent.getParcelableExtra(UsbManager.EXTRA_DEVICE, UsbDevice.class);
        }
        return intent.getParcelableExtra(UsbManager.EXTRA_DEVICE);
    }

    /** See {@link ControllerRumbleTrial#holdsPage}. */
    boolean holdsPage(int vendorId, int productId) {
        return trial.holdsPage(vendorId, productId);
    }

    /** See {@link ControllerRumbleTrial#mayTurnTo}. */
    boolean mayTurnTo(InputDevice other) {
        return trial.mayTurnTo(other);
    }

    void selectUsbController(AbstractController controller) {
        // Also a press Android is still asking about: its answer must not make the other controller vibrate.
        trial.forget();
        bluetoothRumble.close();
        short caps = controller.getCapabilities();
        hasTouchpad = (caps & MoonBridge.LI_CCAP_TOUCHPAD) != 0;
        hasMotion = (caps & (MoonBridge.LI_CCAP_ACCEL | MoonBridge.LI_CCAP_GYRO)) != 0;
        armUsbMotion(controller);
        // As ControllerHandler's takesDeviceMotion for a USB pad without its own sensors.
        selectDeviceMotion(controller.getVendorId(), controller.getProductId(), null);
    }

    // A pad without motion sensors of its own streams this device's, as player 1 does in a stream
    // (the test has one pad, so it shows what that pad gets as player 1). `name` is null for a pad
    // the USB driver runs, as its button map is keyed.
    private void selectDeviceMotion(int vendorId, int productId, String name) {
        SensorManager system = (SensorManager) context.getSystemService(Context.SENSOR_SERVICE);
        if (system == null) return;
        Sensor deviceGyro = com.limelight.binding.input.ControllerMotionBridge.findGyroscopeSensor(system);
        Sensor deviceAccel = system.getDefaultSensor(Sensor.TYPE_ACCELEROMETER);
        boolean pinnedXbox = ControllerButtonMap.load(context,
                ControllerButtonMap.deviceKey(vendorId, productId, name))
                .connectAs() == MoonBridge.LI_CTYPE_XBOX;
        if (ControllerTestModel.usesDeviceMotion(hasMotion, motionFallbackToDevice, pinnedXbox,
                deviceGyro != null || deviceAccel != null)) {
            sensorManager = system;
            gyroSensorManager = system;
            gyroSensor = deviceGyro;
            accelSensor = deviceAccel;
            hasMotion = true;
        } else if (gyroSensor == null && motionFallbackToDevice && !pinnedXbox && deviceGyro != null) {
            // Partial-sensor controller (e.g. accelerometer only): fall back to device gyro (nightjar#329).
            gyroSensorManager = system;
            gyroSensor = deviceGyro;
            hasMotion = true;
        }
    }

    @RequiresApi(31)
    private void selectOutputs(InputDevice dev, boolean includeVibrators) {
        if (includeVibrators) {
            attachAndroidVibrators(dev);
        }
        for (Light light : dev.getLightsManager().getLights()) {
            if (ControllerTestModel.trustRgbLight(Build.VERSION.SDK_INT, dev.getVendorId(), light.hasRgbControl())) {
                rgbLights.add(light);
            }
        }
        if (ControllerTestModel.canProbeSensors(Build.VERSION.SDK_INT, dev.getVendorId())) {
            try {
                SensorManager manager2 = dev.getSensorManager();
                gyroSensor = com.limelight.binding.input.ControllerMotionBridge.findGyroscopeSensor(manager2);
                accelSensor = manager2.getDefaultSensor(Sensor.TYPE_ACCELEROMETER);
                if (gyroSensor != null || accelSensor != null) {
                    sensorManager = manager2;
                    if (gyroSensor != null) {
                        gyroSensorManager = manager2;
                    }
                    hasMotion = true;
                }
            } catch (RuntimeException e) {
                LimeLog.warning("Controller sensors unavailable: " + e);
            }
        }
    }

    private static boolean detectTouchpad(InputDevice dev) {
        if ((dev.getSources() & InputDevice.SOURCE_TOUCHPAD) == InputDevice.SOURCE_TOUCHPAD) {
            return true;
        }
        // Some kernels split a PlayStation pad's touch pad into its own device.
        for (int id : InputDevice.getDeviceIds()) {
            InputDevice other = InputDevice.getDevice(id);
            if (other != null && other.getId() != dev.getId() && other.getVendorId() == dev.getVendorId() &&
                    other.getProductId() == dev.getProductId() &&
                    (other.getSources() & InputDevice.SOURCE_TOUCHPAD) == InputDevice.SOURCE_TOUCHPAD) {
                return true;
            }
        }
        return false;
    }

    void registerSensors() {
        SensorManager effectiveGyroSm = gyroSensorManager != null ? gyroSensorManager : sensorManager;
        if (gyroSensor != null && effectiveGyroSm != null) {
            if (!effectiveGyroSm.registerListener(sensorListener, gyroSensor, SensorManager.SENSOR_DELAY_UI, handler)) {
                LimeLog.warning("Controller test gyro registerListener failed at SENSOR_DELAY_UI; retrying with SENSOR_DELAY_GAME");
                effectiveGyroSm.registerListener(sensorListener, gyroSensor, SensorManager.SENSOR_DELAY_GAME, handler);
            }
        }
        if (accelSensor != null && sensorManager != null) {
            if (!sensorManager.registerListener(sensorListener, accelSensor, SensorManager.SENSOR_DELAY_UI, handler)) {
                LimeLog.warning("Controller test accel registerListener failed at SENSOR_DELAY_UI; retrying with SENSOR_DELAY_GAME");
                sensorManager.registerListener(sensorListener, accelSensor, SensorManager.SENSOR_DELAY_GAME, handler);
            }
        }
    }

    void buildActions() {
        InputDevice device = deviceSupplier.get();
        AbstractController usbController = usbSupplier.get();
        boolean focused = rumbleActions.hasFocus() || rumbleNote.isFocused();
        rumbleActions.removeAllViews();
        lightActions.removeAllViews();
        showingCompanionRumbleActions = false;
        short caps = usbController != null ? usbController.getCapabilities() : 0;
        if (usbController != null) {
            if ((caps & MoonBridge.LI_CCAP_RUMBLE) != 0) {
                addAction(rumbleActions, R.string.controller_test_rumble_strong, v -> usbRumble(RumbleTest.STRONG_MOTOR, (short) 0));
                addAction(rumbleActions, R.string.controller_test_rumble_weak, v -> usbRumble((short) 0, RumbleTest.WEAK_MOTOR));
                addAction(rumbleActions, R.string.controller_test_rumble_all, v -> testUsbRumble());
            }
            if ((caps & MoonBridge.LI_CCAP_TRIGGER_RUMBLE) != 0) {
                addAction(rumbleActions, R.string.controller_test_rumble_left_trigger, v -> usbTriggerRumble(RumbleTest.STRONG_MOTOR, (short) 0));
                addAction(rumbleActions, R.string.controller_test_rumble_right_trigger, v -> usbTriggerRumble((short) 0, RumbleTest.STRONG_MOTOR));
            }
            if ((caps & MoonBridge.LI_CCAP_RGB_LED) != 0) {
                for (int i = 0; i < LIGHT_COLORS.length; i++) {
                    int color = LIGHT_COLORS[i];
                    addAction(lightActions, LIGHT_NAMES[i], v -> {
                        usbLightActive = true;
                        usbController.setLed((byte) (color >> 16), (byte) (color >> 8), (byte) color);
                    });
                }
                addAction(lightActions, R.string.controller_test_light_off, v -> {
                    usbLightActive = false;
                    usbController.setLed((byte) 0, (byte) 0, (byte) 0);
                });
            }
        }
        else if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.S && vibratorManager != null) {
            addVibratorActions();
        }
        else if (vibrator != null) {
            addAction(rumbleActions, R.string.controller_test_rumble_any, v -> RumbleTest.play(vibrator, RUMBLE_MS, rumbleFeel));
        }
        else if (device != null && companionRumbleSink != null && companionRumbleSink.isOperational()) {
            showingCompanionRumbleActions = true;
            addAction(rumbleActions, R.string.controller_test_rumble_strong, v -> companionRumble(RumbleTest.STRONG_MOTOR, (short) 0));
            addAction(rumbleActions, R.string.controller_test_rumble_weak, v -> companionRumble((short) 0, RumbleTest.WEAK_MOTOR));
            addAction(rumbleActions, R.string.controller_test_rumble_all, v -> companionRumble(RumbleTest.STRONG_MOTOR, RumbleTest.WEAK_MOTOR));
        }
        else if (device != null && bluetoothRumble.ready()) {
            addBluetoothActions();
        }
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.S && !rgbLights.isEmpty()) {
            for (int i = 0; i < LIGHT_COLORS.length; i++) {
                int color = LIGHT_COLORS[i];
                addAction(lightActions, LIGHT_NAMES[i], v -> setLights(color));
            }
            addAction(lightActions, R.string.controller_test_light_reset, v -> resetLights());
        }
        if (rumbleActions.getChildCount() > 0) {
            addAction(rumbleActions, R.string.controller_test_rumble_stop, v -> stopRumble());
        }
        boolean canRumble = rumbleActions.getChildCount() > 0;
        boolean tvDirectRumble = InputRumbleThrottle.isAndroid14Tv(context);
        boolean steamControllerNeedsNearby = Build.VERSION.SDK_INT >= Build.VERSION_CODES.S
                && usbController == null
                && !BluetoothRumblePermission.hasBluetoothConnect(context)
                && ((device != null && com.limelight.binding.input.driver.SteamControllerBleManager.isSteamControllerInputDevice(device))
                || (device == null && com.limelight.binding.input.driver.SteamControllerBleManager.hasConnectedSteamControllerInputDevice()));
        boolean needsNearbyDevices = (Build.VERSION.SDK_INT >= Build.VERSION_CODES.S && device != null
                && usbController == null && (!canRumble || tvDirectRumble)
                && bluetoothRumble.needsPermission() && context instanceof Activity)
                || (steamControllerNeedsNearby && context instanceof Activity);
        boolean deniedWithoutPrompt = needsNearbyDevices && BluetoothRumblePermission.wasDeniedWithoutPrompt(context);
        if (needsNearbyDevices) {
            if (deniedWithoutPrompt) {
                addAction(rumbleActions, R.string.bluetooth_rumble_open_settings,
                        v -> BluetoothRumblePermission.openAppSettings((Activity) context));
            } else {
                addAction(rumbleActions, steamControllerNeedsNearby
                        ? R.string.bluetooth_controller_allow : R.string.bluetooth_rumble_yes,
                        v -> requestNearbyDevicesPermission());
            }
        }
        boolean androidPad = device != null && usbController == null && vibratorManager == null && vibrator == null;
        UsbDevice untried = androidPad ? trial.candidate(device) : null;
        if (untried != null) {
            addAction(rumbleActions, R.string.controller_test_rumble_try, v -> trial.start(untried));
        } else if (androidPad && GameSirRumbleChoice.isFelt(context, device.getVendorId(), device.getProductId())) {
            addAction(rumbleActions, R.string.controller_test_rumble_forget, v -> {
                GameSirRumbleChoice.setFelt(context, device.getVendorId(), device.getProductId(), false);
                closeCompanionRumble();
                buildActions();
                rumbleActions.requestFocus();
            });
        }
        UsbDevice wiredXbox = androidPad && untried == null
                ? WiredXboxRumble.find(context, usbManager, device, config) : null;
        if (wiredXbox != null) addWiredXboxAction(wiredXbox);
        rumbleActions.setVisibility(rumbleActions.getChildCount() > 0 ? View.VISIBLE : View.GONE);
        lightActions.setVisibility(lightActions.getChildCount() > 0 ? View.VISIBLE : View.GONE);

        boolean anyController = device != null || usbController != null || steamControllerNeedsNearby;
        String rumbleText = !anyController ? context.getString(R.string.controller_test_waiting_short) :
                deniedWithoutPrompt ?
                context.getString(R.string.bluetooth_rumble_settings_note, context.getString(R.string.app_label)) :
                steamControllerNeedsNearby ? context.getString(
                        com.limelight.ui.BluetoothPermissionCard.isTelevision(context)
                                ? R.string.bluetooth_controller_permission_body_tv
                                : R.string.bluetooth_controller_permission_body) :
                needsNearbyDevices ? context.getString(tvDirectRumble && canRumble
                        ? R.string.bluetooth_rumble_note_android14_tv : R.string.bluetooth_rumble_note) :
                canRumble ? null : wiredXbox != null ? wiredXboxNote(wiredXbox) :
                androidPad && WiredXboxRumble.needsAlwaysUsb(context, usbManager, device, config) ?
                context.getString(R.string.wired_xbox_rumble_note_always, context.getString(R.string.title_checkbox_usb_bind_all)) :
                context.getString(R.string.controller_test_not_available);
        if (canRumble && rumbleDisabledForStreams) {
            rumbleText = context.getString(R.string.controller_test_rumble_disabled_note);
        }
        int trialText = untried != null ? trial.note(untried) : usbController == null ? trial.goneNote(device) : 0;
        setRumbleNote(trialText, rumbleText);
        boolean lightsApi = usbController != null || Build.VERSION.SDK_INT >= Build.VERSION_CODES.S;
        setNote(lightsNote, lightActions.getChildCount() > 0 ? null : !anyController ?
                context.getString(R.string.controller_test_waiting_short) : lightsApi ?
                context.getString(R.string.controller_test_not_available) : context.getString(R.string.controller_test_needs_android_12));
        if (focused || rumbleNote.isFocusable()) keepFocus(focused);
    }

    /**
     * The buttons that had the focus were built anew. While their controller is away the text beside them holds it, and it
     * goes back to them afterwards. Left alone it would go to the Back arrow, where A leaves the page.
     */
    private void keepFocus(boolean focused) {
        boolean onNote = focused && rumbleActions.getChildCount() == 0;
        if (onNote) {
            rumbleNote.setFocusable(true);
            rumbleNote.requestFocus();
        } else {
            if (focused) rumbleActions.requestFocus();
            rumbleNote.setFocusable(false);
        }
    }

    /** Where the answer to the stream's question about a wired Xbox controller can be given early or changed. */
    private void addWiredXboxAction(UsbDevice pad) {
        boolean runs = WiredXboxRumble.answer(context, pad) == WiredXboxRumble.Answer.YES;
        addAction(rumbleActions, runs ? R.string.wired_xbox_rumble_no : R.string.wired_xbox_rumble_yes, v -> {
            WiredXboxRumble.remember(context, pad, !runs);
            if (!runs && !usbManager.hasPermission(pad)) RumbleUsbPermission.ask(context, usbManager, pad);
            buildActions();
            rumbleActions.requestFocus();
        });
    }

    private String wiredXboxNote(UsbDevice pad) {
        return rumbleNoteWith(WiredXboxRumble.answer(context, pad) == WiredXboxRumble.Answer.YES
                ? R.string.wired_xbox_rumble_note_on : R.string.wired_xbox_rumble_note_off);
    }

    @RequiresApi(31)
    private void addVibratorActions() {
        int[] ids = vibratorManager.getVibratorIds();
        ControllerTestModel.Motor[] motors = ControllerTestModel.motors(ids.length);
        for (int i = 0; i < motors.length; i++) {
            int id = ids[i];
            addAction(rumbleActions, motorName(motors[i]), v -> vibrate(new int[] {id}));
        }
        addAction(rumbleActions, motors.length > 0 ? R.string.controller_test_rumble_all :
                R.string.controller_test_rumble_any, v -> vibrate(ids));
    }

    private void addBluetoothActions() {
        short strong = RumbleTest.STRONG_MOTOR, weak = RumbleTest.WEAK_MOTOR, off = 0;
        boolean triggers = bluetoothRumble.hasTriggerMotors();
        addBluetoothAction(R.string.controller_test_rumble_strong, strong, off, off, off);
        addBluetoothAction(R.string.controller_test_rumble_weak, off, weak, off, off);
        if (triggers) {
            addBluetoothAction(R.string.controller_test_rumble_left_trigger, off, off, strong, off);
            addBluetoothAction(R.string.controller_test_rumble_right_trigger, off, off, off, strong);
        }
        addBluetoothAction(R.string.controller_test_rumble_all, strong, weak, triggers ? strong : off, triggers ? strong : off);
    }

    private void addBluetoothAction(int label, short strong, short weak, short left, short right) {
        addAction(rumbleActions, label, v -> bluetoothRumble.play(strong, weak, left, right, RUMBLE_MS, rumbleFeel));
    }

    private static int motorName(ControllerTestModel.Motor motor) {
        switch (motor) {
            case WEAK: return R.string.controller_test_rumble_weak;
            case STRONG: return R.string.controller_test_rumble_strong;
            case LEFT_TRIGGER: return R.string.controller_test_rumble_left_trigger;
            default: return R.string.controller_test_rumble_right_trigger;
        }
    }

    private String rumbleNoteWith(int text) {
        String note = context.getString(text);
        return rumbleDisabledForStreams
                ? note + "\n" + context.getString(R.string.controller_test_rumble_disabled_note) : note;
    }

    /** {@code trialText} is about a try, or 0. It is read aloud when a try changes it, not at every change of the controller. */
    private void setRumbleNote(int trialText, String otherwise) {
        rumbleNote.setAccessibilityLiveRegion(trial.isNews(trialText)
                ? View.ACCESSIBILITY_LIVE_REGION_POLITE : View.ACCESSIBILITY_LIVE_REGION_NONE);
        setNote(rumbleNote, trialText != 0 ? rumbleNoteWith(trialText) : otherwise);
    }

    private static void setNote(TextView view, String text) {
        view.setText(text);
        view.setVisibility(text == null ? View.GONE : View.VISIBLE);
    }

    private void addAction(ChipGroup group, int label, View.OnClickListener onClick) {
        Chip chip = new Chip(context);
        chip.setText(label);
        chip.setCheckable(false);
        chip.setEnsureMinTouchTargetSize(true);
        chip.setOnClickListener(onClick);
        group.addView(chip);
    }

    @RequiresApi(31)
    private void vibrate(int[] ids) {
        if (ids == null || ids.length == 0) {
            return;
        }
        RumbleTest.play(vibratorManager, ids, RUMBLE_MS, rumbleFeel);
    }

    void testUsbRumble() {
        usbRumble(RumbleTest.STRONG_MOTOR, RumbleTest.WEAK_MOTOR);
    }

    private void usbRumble(short strong, short weak) {
        AbstractController usb = usbSupplier.get();
        if (usb == null) {
            return;
        }
        usb.rumble(RumblePolicy.shapeMotor(strong, rumbleFeel), RumblePolicy.shapeMotor(weak, rumbleFeel));
        handler.removeCallbacks(rumbleTimeout);
        handler.postDelayed(rumbleTimeout, RUMBLE_MS);
    }

    private void usbTriggerRumble(short left, short right) {
        AbstractController usb = usbSupplier.get();
        if (usb == null) {
            return;
        }
        usb.rumbleTriggers(RumblePolicy.shapeMotor(left, rumbleFeel), RumblePolicy.shapeMotor(right, rumbleFeel));
        handler.removeCallbacks(rumbleTimeout);
        handler.postDelayed(rumbleTimeout, RUMBLE_MS);
    }

    private void companionRumble(short strong, short weak) {
        GameSirHidRumbleSink sink = companionRumbleSink;
        if (sink == null || !sink.isOperational()) {
            return;
        }
        sink.rumble(RumblePolicy.shapeMotor(strong, rumbleFeel), RumblePolicy.shapeMotor(weak, rumbleFeel));
        handler.removeCallbacks(rumbleTimeout);
        handler.postDelayed(rumbleTimeout, RUMBLE_MS);
    }

    void stopRumble() {
        handler.removeCallbacks(rumbleTimeout);
        AbstractController usbController = usbSupplier.get();
        if (usbController != null) {
            usbController.rumble((short) 0, (short) 0);
            usbController.rumbleTriggers((short) 0, (short) 0);
        }
        bluetoothRumble.stop();
        if (companionRumbleSink != null) {
            companionRumbleSink.rumble((short) 0, (short) 0);
        }
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.S && vibratorManager != null) {
            vibratorManager.cancel();
        }
        if (vibrator != null) {
            vibrator.cancel();
        }
    }

    @RequiresApi(31)
    private void setLights(int color) {
        InputDevice device = deviceSupplier.get();
        if (device == null || rgbLights.isEmpty()) return;
        try {
            LightState state = new LightState.Builder().setColor(color).build();
            LightsRequest.Builder request = new LightsRequest.Builder();
            for (Light light : rgbLights) {
                request.addLight(light, state);
            }
            if (lightsSession == null) {
                lightsSession = device.getLightsManager().openSession();
            }
            lightsSession.requestLights(request.build());
        } catch (RuntimeException e) {
            LimeLog.warning("Controller lights unavailable: " + e);
        }
    }

    // Closing the session hands the lights back to the system, which restores them.
    @RequiresApi(31)
    private void resetLights() {
        if (lightsSession != null) {
            lightsSession.close();
            lightsSession = null;
        }
    }
}

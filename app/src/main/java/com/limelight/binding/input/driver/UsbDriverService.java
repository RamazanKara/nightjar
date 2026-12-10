package com.limelight.binding.input.driver;

import android.app.PendingIntent;
import android.app.Service;
import android.content.BroadcastReceiver;
import android.content.Context;
import android.content.Intent;
import android.content.IntentFilter;
import android.hardware.usb.UsbDevice;
import android.hardware.usb.UsbDeviceConnection;
import android.hardware.usb.UsbManager;
import android.os.Binder;
import android.os.Build;
import android.os.Handler;
import android.os.IBinder;
import android.view.InputDevice;
import android.widget.Toast;

import androidx.core.content.ContextCompat;

import com.limelight.LimeLog;
import com.limelight.R;
import com.limelight.binding.usb.UsbForwarding;
import com.limelight.preferences.PreferenceConfiguration;
import com.limelight.ui.StreamMessages;

import java.io.File;
import java.util.Collections;
import java.util.HashSet;
import java.util.Set;
import java.util.concurrent.ConcurrentHashMap;
import java.util.concurrent.CopyOnWriteArrayList;
import java.util.concurrent.CopyOnWriteArraySet;
import java.util.concurrent.locks.ReentrantReadWriteLock;

public class UsbDriverService extends Service implements UsbDriverListener {

    private static final String ACTION_USB_PERMISSION =
            "com.limelight.USB_PERMISSION";
    private static final CopyOnWriteArraySet<UsbDriverService> activeServices = new CopyOnWriteArraySet<>();

    private UsbManager usbManager;
    private PreferenceConfiguration prefConfig;
    private volatile boolean started;

    private final UsbEventReceiver receiver = new UsbEventReceiver();
    private final UsbDriverBinder binder = new UsbDriverBinder();

    private final CopyOnWriteArrayList<AbstractController> controllers = new CopyOnWriteArrayList<>();
    private final CopyOnWriteArraySet<AbstractController> readyControllers = new CopyOnWriteArraySet<>();
    private final Set<Integer> claimedControllerIds = ConcurrentHashMap.newKeySet();
    private final ReentrantReadWriteLock reportLock = new ReentrantReadWriteLock();
    private final Set<String> forwardedDevices = Collections.synchronizedSet(new HashSet<>());
    private final Set<String> waveformPermittedDevices = Collections.synchronizedSet(new HashSet<>());

    private volatile UsbDriverListener listener;
    private UsbDriverStateListener stateListener;
    private int nextDeviceId;
    private final Set<Integer> pendingPermissions = new HashSet<>();
    private final Handler handler = new Handler(android.os.Looper.getMainLooper());

    @Override
    public void reportControllerState(int controllerId, int buttonFlags, float leftStickX, float leftStickY,
                                      float rightStickX, float rightStickY, float leftTrigger, float rightTrigger) {
        reportLock.readLock().lock();
        try {
            UsbDriverListener current = listener;
            if (started && current != null && claimedControllerIds.contains(controllerId)) {
                current.reportControllerState(controllerId, buttonFlags, leftStickX, leftStickY, rightStickX, rightStickY, leftTrigger, rightTrigger);
            }
        } finally {
            reportLock.readLock().unlock();
        }
    }

    @Override
    public void reportControllerTouch(int controllerId, byte eventType, int pointerId, float x, float y, float pressure) {
        reportLock.readLock().lock();
        try {
            UsbDriverListener current = listener;
            if (started && current != null && claimedControllerIds.contains(controllerId)) {
                current.reportControllerTouch(controllerId, eventType, pointerId, x, y, pressure);
            }
        } finally {
            reportLock.readLock().unlock();
        }
    }

    @Override
    public void reportControllerTouch(int controllerId, byte eventType, byte touchpad, int pointerId, float x, float y, float pressure) {
        reportLock.readLock().lock();
        try {
            UsbDriverListener current = listener;
            if (started && current != null && claimedControllerIds.contains(controllerId)) {
                current.reportControllerTouch(controllerId, eventType, touchpad, pointerId, x, y, pressure);
            }
        } finally {
            reportLock.readLock().unlock();
        }
    }

    @Override
    public void reportControllerMotion(int controllerId, byte motionType, float x, float y, float z) {
        reportLock.readLock().lock();
        try {
            UsbDriverListener current = listener;
            if (started && current != null && claimedControllerIds.contains(controllerId)) {
                current.reportControllerMotion(controllerId, motionType, x, y, z);
            }
        } finally {
            reportLock.readLock().unlock();
        }
    }

    @Override
    public void reportControllerBattery(int controllerId, byte state, byte percentage) {
        reportLock.readLock().lock();
        try {
            UsbDriverListener current = listener;
            if (started && current != null && claimedControllerIds.contains(controllerId)) {
                current.reportControllerBattery(controllerId, state, percentage);
            }
        } finally {
            reportLock.readLock().unlock();
        }
    }

    private void claimController(AbstractController controller) {
        reportLock.writeLock().lock();
        try {
            controllers.add(controller);
            claimedControllerIds.add(controller.getControllerId());
        } finally {
            reportLock.writeLock().unlock();
        }
    }

    // A controller leaves the claimed set under reportLock's write lock as soon as it is detached,
    // released, or stopped, so no reader thread can deliver input after unclaim returns.
    private void unclaimController(AbstractController controller) {
        reportLock.writeLock().lock();
        try {
            controllers.remove(controller);
            readyControllers.remove(controller);
            claimedControllerIds.remove(controller.getControllerId());
        } finally {
            reportLock.writeLock().unlock();
        }
    }

    private void setListenerLocked(UsbDriverListener next) {
        reportLock.writeLock().lock();
        try {
            listener = next;
        } finally {
            reportLock.writeLock().unlock();
        }
    }

    @Override
    public void deviceRemoved(AbstractController controller) {
        // Keep an open SC26 wireless puck claimed after its linked controller disconnects so
        // powering the controller back on re-announces cleanly without replugging the puck.
        if (controller instanceof SteamController2026Driver
                && ((SteamController2026Driver) controller).isPuckStillOpen()) {
            readyControllers.remove(controller);
        } else {
            // Remove the controller from our list (if not removed already)
            unclaimController(controller);
        }

        // Call through to the client's listener
        LimeLog.info("USB controller detached");
        handler.post(() -> {
            readyControllers.remove(controller);
            UsbDriverListener current = listener;
            if (current != null) {
                current.deviceRemoved(controller);
            }
        });
    }

    @Override
    public void deviceAdded(AbstractController controller) {
        // Call through to the client's listener
        LimeLog.info("USB controller attached");
        handler.post(() -> {
            UsbDriverListener current = listener;
            if (started && controllers.contains(controller)
                    && (!(controller instanceof SteamController2026Driver)
                            || ((SteamController2026Driver) controller).isLinked())) {
                readyControllers.add(controller);
                if (current != null) {
                    current.deviceAdded(controller);
                }
            }
        });
    }

    public class UsbEventReceiver extends BroadcastReceiver {
        @Override
        public void onReceive(Context context, Intent intent) {
            String action = intent.getAction();
            UsbDevice device = intent.getParcelableExtra(UsbManager.EXTRA_DEVICE);
            if (!started || device == null) {
                return;
            }

            // Initial attachment broadcast
            if (UsbManager.ACTION_USB_DEVICE_ATTACHED.equals(action)) {

                // shouldClaimDevice() looks at the kernel's enumerated input
                // devices to make its decision about whether to prompt to take
                // control of the device. The kernel bringing up the input stack
                // may race with this callback and cause us to prompt when the
                // kernel is capable of running the device. Let's post a delayed
                // message to process this state change to allow the kernel
                // some time to bring up the stack.
                handler.postDelayed(new Runnable() {
                    @Override
                    public void run() {
                        // Continue the state machine
                        handleUsbDeviceState(device);
                    }
                }, 1000);
            }
            else if (UsbManager.ACTION_USB_DEVICE_DETACHED.equals(action)) {
                String key = deviceKey(device);
                forwardedDevices.remove(key);
                waveformPermittedDevices.remove(key);
                if (pendingPermissions.remove(device.getDeviceId()) && stateListener != null) {
                    stateListener.onUsbPermissionPromptCompleted();
                }
                for (AbstractController controller : controllers) {
                    if (isControllerForDevice(controller, device)) {
                        // Input stops now; the pad's USB worker finishes releasing it.
                        unclaimController(controller);
                        controller.stop();
                    }
                }
            }
            // Subsequent permission dialog completion intent
            else if (ACTION_USB_PERMISSION.equals(action)) {
                if (!pendingPermissions.remove(device.getDeviceId())) {
                    return;
                }

                // Permission dialog is now closed
                if (stateListener != null) {
                    stateListener.onUsbPermissionPromptCompleted();
                }

                // If we got this far, we've already found we're able to handle this device
                if (intent.getBooleanExtra(UsbManager.EXTRA_PERMISSION_GRANTED, false)) {
                    handleUsbDeviceState(device);
                }
                else if (DualSenseController.canClaimDevice(device)) {
                    LimeLog.info("USB permission denied");
                    showDenied(R.string.usb_dualsense_denied);
                }
                else if (SwitchProController.canClaimDevice(device)) {
                    LimeLog.info("USB permission denied");
                    showDenied(R.string.usb_switch_pro_denied);
                }
            }
        }
    }

    private void showDenied(int resId) {
        showDenied(getString(resId));
    }

    /** A permission refusal: the stream's messages when a stream is up (warnings off keeps it on
     * the status line), else a plain toast, as this service also runs outside one. */
    private void showDenied(String text) {
        handler.post(() -> {
            StreamMessages messages = StreamMessages.activeFor(this);
            if (messages != null) {
                if (prefConfig != null && prefConfig.disableWarnings) messages.note(text);
                else messages.alert(text, Toast.LENGTH_LONG);
            } else {
                Toast.makeText(this, text, Toast.LENGTH_LONG).show();
            }
        });
    }

    public class UsbDriverBinder extends Binder {
        public void setListener(UsbDriverListener listener) {
            setListenerLocked(listener);

            // Report only controllers that finished starting and called deviceAdded().
            if (listener != null) {
                for (AbstractController controller : readyControllers) {
                    listener.deviceAdded(controller);
                }
            }
        }

        public void setStateListener(UsbDriverStateListener stateListener) {
            UsbDriverService.this.stateListener = stateListener;
        }

        public void start() {
            UsbDriverService.this.start();
        }

        public void stop() {
            UsbDriverService.this.stop();
        }

        public void releaseDevice(UsbDevice device) {
            UsbDriverService.this.releaseDevice(device);
        }
    }

    /** Stops and releases {@code device} on any active in-process {@link UsbDriverService} for USB forwarding. */
    public static void releaseActiveDevice(UsbDevice device) {
        if (device == null) return;
        for (UsbDriverService service : activeServices) {
            service.releaseDevice(device);
        }
    }

    /** Waits boundedly off the main thread for any queued USB controller close/interface release on {@code device}. */
    public static boolean awaitDeviceRelease(UsbDevice device, long timeoutMs) {
        if (device == null) return true;
        return AbstractController.awaitUsbWorker(device.getDeviceName(), timeoutMs);
    }

    /** Clears forwarding holds for {@code device} and rechecks it if it is still attached. */
    public static void onForwardingEnded(UsbDevice device) {
        if (device == null) return;
        String key = deviceKey(device);
        for (UsbDriverService service : activeServices) {
            if (service.forwardedDevices.remove(key)) {
                service.recheckDeviceAfterForwarding(device);
            }
        }
    }

    /** Clears all active forwarding holds across active services and rechecks attached USB devices. */
    public static void clearForwardingHolds() {
        for (UsbDriverService service : activeServices) {
            boolean cleared;
            synchronized (service.forwardedDevices) {
                cleared = !service.forwardedDevices.isEmpty();
                service.forwardedDevices.clear();
            }
            if (cleared) {
                service.recheckAttachedDevices();
            }
        }
    }

    /**
     * Triggers any active in-process {@link UsbDriverService} to bind/open a newly permitted
     * DualSense controller with waveform haptics enabled (e.g. after the user granted USB
     * permission from the Waveform Haptics sheet).
     */
    public static boolean claimDualSenseForWaveform(UsbDevice device) {
        if (device == null || !DualSenseController.canClaimDevice(device)) {
            return false;
        }
        boolean dispatched = false;
        for (UsbDriverService service : activeServices) {
            dispatched |= service.claimPermittedDualSenseForWaveform(device);
        }
        return dispatched;
    }

    boolean claimPermittedDualSenseForWaveform(UsbDevice device) {
        if (!started || device == null || !DualSenseController.canClaimDevice(device)) {
            return false;
        }
        String key = deviceKey(device);
        waveformPermittedDevices.add(key);
        handler.post(() -> {
            if (!started || usbManager == null || !usbManager.hasPermission(device)) {
                return;
            }
            if (forwardedDevices.contains(key) || UsbForwarding.isForwardingDevice(device)) {
                return;
            }
            for (AbstractController controller : controllers) {
                if (isControllerForDevice(controller, device)) {
                    if (controller instanceof DualSenseController
                            && !((DualSenseController) controller).isWaveformReady()) {
                        unclaimController(controller);
                        controller.stop();
                        new Thread(() -> {
                            AbstractController.awaitUsbWorker(device.getDeviceName(), 2000L);
                            handler.post(() -> handleUsbDeviceState(device));
                        }, "DualSenseWaveformReopen").start();
                    }
                    return;
                }
            }
            handleUsbDeviceState(device);
        });
        return true;
    }

    private static String deviceKey(UsbDevice device) {
        if (device == null) return "";
        String name = device.getDeviceName();
        return name != null ? "path:" + name : "id:" + device.getDeviceId();
    }

    /** Releases a claimed controller and holds it unclaimed while USB forwarding owns it. */
    public void releaseDevice(UsbDevice device) {
        if (device == null) return;
        forwardedDevices.add(deviceKey(device));
        if (pendingPermissions.remove(device.getDeviceId()) && stateListener != null) {
            stateListener.onUsbPermissionPromptCompleted();
        }
        for (AbstractController controller : controllers) {
            if (isControllerForDevice(controller, device)) {
                unclaimController(controller);
                controller.stop();
            }
        }
    }

    private void recheckDeviceAfterForwarding(UsbDevice device) {
        handler.post(() -> {
            if (!started || device == null || usbManager == null) return;
            UsbDevice attached = device.getDeviceName() != null
                    ? usbManager.getDeviceList().get(device.getDeviceName())
                    : null;
            handleUsbDeviceState(attached != null ? attached : device);
        });
    }

    private void recheckAttachedDevices() {
        handler.post(() -> {
            if (!started || usbManager == null) return;
            for (UsbDevice dev : usbManager.getDeviceList().values()) {
                handleUsbDeviceState(dev);
            }
        });
    }

    private static boolean isControllerForDevice(AbstractController controller, UsbDevice device) {
        return (controller instanceof SteamController2026Driver &&
                ((SteamController2026Driver)controller).getUsbDeviceId() == device.getDeviceId()) ||
                (controller instanceof DualSenseController &&
                ((DualSenseController)controller).getUsbDeviceId() == device.getDeviceId()) ||
                (controller instanceof SwitchProController &&
                ((SwitchProController)controller).getUsbDeviceId() == device.getDeviceId()) ||
                (controller instanceof AbstractXboxController &&
                ((AbstractXboxController)controller).device.getDeviceId() == device.getDeviceId());
    }

    private void handleUsbDeviceState(UsbDevice device) {
        if (!started || device == null || pendingPermissions.contains(device.getDeviceId()) ||
                forwardedDevices.contains(deviceKey(device)) ||
                UsbForwarding.isForwardingDevice(device) ||
                !usbManager.getDeviceList().containsKey(device.getDeviceName())) {
            return;
        }
        for (AbstractController controller : controllers) {
            if (isControllerForDevice(controller, device)) {
                return;
            }
        }

        // Are we able to operate it?
        boolean waveformOverride = DualSenseController.canClaimDevice(device)
                && waveformPermittedDevices.contains(deviceKey(device));
        if (shouldClaimDevice(this, device, prefConfig) || waveformOverride) {
            // Do we have permission yet?
            if (!usbManager.hasPermission(device)) {
                // Let's ask for permission
                try {
                    pendingPermissions.add(device.getDeviceId());
                    // Tell the state listener that we're about to display a permission dialog
                    if (stateListener != null) {
                        stateListener.onUsbPermissionPromptStarting();
                    }

                    int intentFlags = 0;
                    if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.S) {
                        // This PendingIntent must be mutable to allow the framework to populate EXTRA_DEVICE and EXTRA_PERMISSION_GRANTED.
                        intentFlags |= PendingIntent.FLAG_MUTABLE;
                    }

                    // This function is not documented as throwing any exceptions (denying access
                    // is indicated by calling the PendingIntent with a false result). However,
                    // Samsung Knox has some policies which block this request, but rather than
                    // just returning a false result or returning 0 enumerated devices,
                    // they throw an undocumented SecurityException from this call, crashing
                    // the whole app. :(

                    // Use an explicit intent to activate our unexported broadcast receiver, as required on Android 14+
                    Intent i = new Intent(ACTION_USB_PERMISSION);
                    i.setPackage(getPackageName());

                    usbManager.requestPermission(device, PendingIntent.getBroadcast(UsbDriverService.this,
                            device.getDeviceId(), i, intentFlags));
                } catch (SecurityException e) {
                    pendingPermissions.remove(device.getDeviceId());
                    showDenied(this.getText(R.string.error_usb_prohibited).toString());
                    if (stateListener != null) {
                        stateListener.onUsbPermissionPromptCompleted();
                    }
                }
                return;
            }

            // Open the device
            UsbDeviceConnection connection;
            try {
                connection = usbManager.openDevice(device);
            } catch (SecurityException e) {
                LimeLog.warning("USB permission denied");
                reportStartFailed(device.getDeviceId());
                return;
            }
            if (connection == null) {
                LimeLog.warning("Unable to open USB device: "+device.getDeviceName());
                reportStartFailed(device.getDeviceId());
                return;
            }


            AbstractController controller;

            if (SteamController2026Driver.canClaimDevice(device)) {
                controller = new SteamController2026Driver(device, connection, nextDeviceId++, this);
            }
            else if (DualSenseController.canClaimDevice(device)) {
                boolean enableWaveform = waveformOverride
                        || PreferenceConfiguration.readPreferences(this).usbDualSenseHaptics;
                controller = new DualSenseController(device, connection, nextDeviceId++, this,
                        enableWaveform ? usbManager : null);
            }
            else if (SwitchProController.canClaimDevice(device)) {
                controller = new SwitchProController(device, connection, nextDeviceId++, this);
            }
            else if (XboxOneController.canClaimDevice(device)) {
                controller = new XboxOneController(device, connection, nextDeviceId++, this);
            }
            else if (Xbox360Controller.canClaimDevice(device)) {
                controller = new Xbox360Controller(device, connection, nextDeviceId++, this);
            }
            else if (Xbox360WirelessDongle.canClaimDevice(device)) {
                controller = new Xbox360WirelessDongle(device, connection, nextDeviceId++, this);
            }
            else {
                // Unreachable
                return;
            }

            // Claim it at once so a detach or stop during its start finds it. Starting does USB
            // transfers that take seconds on a failing pad; the controller's stop() closes the connection.
            claimController(controller);
            int usbDeviceId = device.getDeviceId();
            controller.startOnUsbWorker(() -> {
                unclaimController(controller);
                reportStartFailed(usbDeviceId);
            });
        }
    }

    private void reportStartFailed(int usbDeviceId) {
        handler.post(() -> {
            UsbDriverListener current = listener;
            if (started && current != null) {
                current.deviceStartFailed(usbDeviceId);
            }
        });
    }

    public static boolean isRecognizedInputDevice(UsbDevice device) {
        // Determine if this VID and PID combo matches an existing input device
        // and defer to the built-in controller support in that case.
        for (int id : InputDevice.getDeviceIds()) {
            InputDevice inputDev = InputDevice.getDevice(id);
            if (inputDev == null) {
                // Device was removed while looping
                continue;
            }

            if (inputDev.getVendorId() == device.getVendorId() &&
                    inputDev.getProductId() == device.getProductId()) {
                return true;
            }
        }

        return false;
    }

    public static boolean kernelSupportsXboxOne() {
        String kernelVersion = System.getProperty("os.version");
        LimeLog.info("Kernel Version: "+kernelVersion);

        if (kernelVersion == null) {
            // We'll assume this is some newer version of Android
            // that doesn't let you read the kernel version this way.
            return true;
        }
        else if (kernelVersion.startsWith("2.") || kernelVersion.startsWith("3.")) {
            // These are old kernels that definitely don't support Xbox One controllers properly
            return false;
        }
        else if (kernelVersion.startsWith("4.4.") || kernelVersion.startsWith("4.9.")) {
            // These aren't guaranteed to have backported kernel patches for proper Xbox One
            // support (though some devices will).
            return false;
        }
        else {
            // The next AOSP common kernel is 4.14 which has working Xbox One controller support
            return true;
        }
    }

    public static boolean kernelSupportsXbox360W() {
        // Check if this kernel is 4.2+ to see if the xpad driver sets Xbox 360 wireless LEDs
        // https://github.com/torvalds/linux/commit/75b7f05d2798ee3a1cc5bbdd54acd0e318a80396
        String kernelVersion = System.getProperty("os.version");
        if (kernelVersion != null) {
            if (kernelVersion.startsWith("2.") || kernelVersion.startsWith("3.") ||
                    kernelVersion.startsWith("4.0.") || kernelVersion.startsWith("4.1.")) {
                // Even if LED devices are present, the driver won't set the initial LED state.
                return false;
            }
        }

        // We know we have a kernel that should set Xbox 360 wireless LEDs, but we still don't
        // know if CONFIG_JOYSTICK_XPAD_LEDS was enabled during the kernel build. Unfortunately
        // it's not possible to detect this reliably due to Android's app sandboxing. Reading
        // /proc/config.gz and enumerating /sys/class/leds are both blocked by SELinux on any
        // relatively modern device. We will assume that CONFIG_JOYSTICK_XPAD_LEDS=y on these
        // kernels and users can override by using the settings option to claim all devices.
        return true;
    }

    public static boolean shouldClaimDevice(Context context, UsbDevice device, PreferenceConfiguration config) {
        return !UsbForwarding.isForwardingDevice(device)
                && !(config != null && config.usbForwarding && UsbForwarding.isAutoForwarded(context, device))
                && shouldClaimDevice(device, config);
    }

    public static boolean shouldClaimDevice(UsbDevice device, PreferenceConfiguration config) {
        // Physical Steam Controller (2026) USB (28de:1302) and wireless puck (28de:1304) are plug-and-play.
        if (SteamController2026Driver.canClaimDevice(device)) {
            return true;
        }
        // Android's InputDevice API cannot apply DualSense adaptive trigger effects.
        if (DualSenseController.canClaimDevice(device)) {
            return config.usbDualSense;
        }
        if (SwitchProController.canClaimDevice(device)) {
            return config.usbSwitchPro;
        }
        boolean claimAllAvailable = config.bindAllUsb;
        return config.usbDriver && (
                ((!kernelSupportsXboxOne() || !isRecognizedInputDevice(device) || claimAllAvailable) && XboxOneController.canClaimDevice(device)) ||
                ((!isRecognizedInputDevice(device) || claimAllAvailable) && Xbox360Controller.canClaimDevice(device)) ||
                // We must not call isRecognizedInputDevice() because wireless controllers don't share the same product ID as the dongle
                ((!kernelSupportsXbox360W() || claimAllAvailable) && Xbox360WirelessDongle.canClaimDevice(device)));
    }

    private void start() {
        reportLock.writeLock().lock();
        try {
            if (started || usbManager == null) {
                return;
            }
            started = true;
        } finally {
            reportLock.writeLock().unlock();
        }
        activeServices.add(this);

        // Register for USB attach broadcasts and permission completions
        IntentFilter filter = new IntentFilter();
        filter.addAction(UsbManager.ACTION_USB_DEVICE_ATTACHED);
        filter.addAction(UsbManager.ACTION_USB_DEVICE_DETACHED);
        filter.addAction(ACTION_USB_PERMISSION);
        ContextCompat.registerReceiver(this, receiver, filter, ContextCompat.RECEIVER_NOT_EXPORTED);

        // Enumerate existing devices
        for (UsbDevice dev : usbManager.getDeviceList().values()) {
            if (shouldClaimDevice(this, dev, prefConfig)) {
                // Start the process of claiming this device
                handleUsbDeviceState(dev);
            }
        }
    }

    private void stop() {
        activeServices.remove(this);
        forwardedDevices.clear();
        waveformPermittedDevices.clear();
        reportLock.writeLock().lock();
        try {
            if (!started) {
                return;
            }
            started = false;
            claimedControllerIds.clear();
        } finally {
            reportLock.writeLock().unlock();
        }
        handler.removeCallbacksAndMessages(null);

        // Stop the attachment receiver
        unregisterReceiver(receiver);
        for (int ignored : pendingPermissions) {
            if (stateListener != null) {
                stateListener.onUsbPermissionPromptCompleted();
            }
        }
        pendingPermissions.clear();

        // Stop all controllers
        for (AbstractController controller : controllers) {
            controller.stop();
        }
        controllers.clear();
        readyControllers.clear();
    }

    @Override
    public void onCreate() {
        super.onCreate();
        this.usbManager = (UsbManager) getSystemService(Context.USB_SERVICE);
        this.prefConfig = PreferenceConfiguration.readPreferences(this);
    }

    @Override
    public void onDestroy() {
        stop();

        // Remove listeners
        setListenerLocked(null);
        stateListener = null;
        handler.removeCallbacksAndMessages(null);
        super.onDestroy();
    }

    @Override
    public boolean onUnbind(Intent intent) {
        setListenerLocked(null);
        stateListener = null;
        stop();
        return false;
    }

    @Override
    public IBinder onBind(Intent intent) {
        return binder;
    }

    public interface UsbDriverStateListener {
        void onUsbPermissionPromptStarting();
        void onUsbPermissionPromptCompleted();
    }
}

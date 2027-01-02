package com.limelight.binding.input.driver;

import android.app.PendingIntent;
import android.app.Service;
import android.content.BroadcastReceiver;
import android.content.Context;
import android.content.Intent;
import android.content.IntentFilter;
import android.hardware.usb.UsbDevice;
import android.hardware.usb.UsbDeviceConnection;
import android.hardware.usb.UsbInterface;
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
import com.limelight.utils.ProblemReport;

import java.io.File;
import java.util.Collections;
import java.util.HashSet;
import java.util.Set;
import java.util.concurrent.ConcurrentHashMap;
import java.util.concurrent.CopyOnWriteArrayList;
import java.util.concurrent.CopyOnWriteArraySet;
import java.util.concurrent.locks.ReentrantReadWriteLock;

/**
 * Bound Android {@link Service} discovering, requesting USB permission for, and managing userspace
 * USB controller drivers and forwarding holds.
 */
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
    // InputDevice gives us only the USB model. Keep the attached devices off the event path
    // so we can leave Android's events alone if another unit of that model is not ours.
    private final CopyOnWriteArraySet<UsbDevice> steamDevices = new CopyOnWriteArraySet<>();
    private final CopyOnWriteArraySet<AbstractController> readyControllers = new CopyOnWriteArraySet<>();
    private final Set<Integer> claimedControllerIds = ConcurrentHashMap.newKeySet();
    private final ReentrantReadWriteLock reportLock = new ReentrantReadWriteLock();
    /** Until each has let go, which can be after this service is gone: then {@link WiredXboxReturn} looks after it. */
    private final Set<AbstractController> takenForRumble = ConcurrentHashMap.newKeySet();
    private final Set<String> forwardedDevices = Collections.synchronizedSet(new HashSet<>());
    private final Set<String> waveformPermittedDevices = Collections.synchronizedSet(new HashSet<>());

    private volatile UsbDriverListener listener;
    private UsbDriverStateListener stateListener;
    /** Set while a stream runs that may take wired Xbox controllers for their vibration ({@link WiredXboxRumble}). */
    private WiredXboxRumble.Asker rumbleAsker;
    /** The stream is in picture-in-picture: until it is back, Android runs what Nightjar takes for its vibration. */
    private boolean rumblePaused;
    private int nextDeviceId;
    private final Set<Integer> pendingPermissions = new HashSet<>();
    private final EightBitDoReceiver receivers = new EightBitDoReceiver();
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
        boolean backToAndroid;
        reportLock.writeLock().lock();
        try {
            controllers.remove(controller);
            readyControllers.remove(controller);
            backToAndroid = takenForRumble.remove(controller);
            claimedControllerIds.remove(controller.getControllerId());
        } finally {
            reportLock.writeLock().unlock();
        }
        if (backToAndroid) {
            WiredXboxReturn.watch(getApplicationContext(), ((AbstractXboxController) controller).device);
        }
    }

    private void setListenerLocked(UsbDriverListener next) {
        reportLock.writeLock().lock();
        try {
            listener = next;
            // A new listener must see each ready pad before its next direct report.
            if (next != null) {
                for (AbstractController controller : readyControllers) {
                    next.deviceAdded(controller);
                }
            }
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
        LimeLog.info("USB controller attached");
        if (!(controller instanceof DualSenseController)) {
            handler.post(() -> announceController(controller));
            return;
        }
        // The DualSense reader has completed Android's handoff delay. Register it on
        // that same thread so its first press cannot overtake a queued attachment.
        reportLock.readLock().lock();
        try {
            announceController(controller);
        } finally {
            reportLock.readLock().unlock();
        }
    }

    private void announceController(AbstractController controller) {
        UsbDriverListener current = listener;
        if (started && controllers.contains(controller)
                && (!(controller instanceof SteamController2026Driver)
                        || ((SteamController2026Driver) controller).isLinked())) {
            readyControllers.add(controller);
            if (current != null) {
                current.deviceAdded(controller);
            }
        }
    }

    // A keyboard can appear before the kernel registers the gamepad.
    private static final long RECEIVER_POLL_MS = 100;

    static boolean waitForGamepad(UsbDevice device, PreferenceConfiguration prefs) {
        return !(prefs.usbDriver && prefs.bindAllUsb) && !isRecognizedInputDevice(device);
    }

    private void checkReceiver(UsbDevice device, long deadline) {
        if (!started) return;
        long left = deadline - android.os.SystemClock.uptimeMillis();
        // The attach broadcast precedes Android's automatic grant. Give it one tick. Without a grant
        // the non-forcing probe below cannot run, and waiting its full second leaves ~70 ms to answer.
        boolean wait = waitForGamepad(device, prefConfig);
        // Android can remove the InputDevice before the USB detach broadcast.
        if (!wait) receivers.stopWaiting(device);
        boolean askEarly = left <= 1000 - RECEIVER_POLL_MS && EightBitDoReceiver.shouldAskEarly(device)
                && !usbManager.hasPermission(device);
        if (!askEarly && left > 0 && wait
                && !(left <= 1000 - EightBitDoReceiver.ANDROID_FIRST_MS && isLeftToUs(device))) {
            handler.postDelayed(() -> checkReceiver(device, deadline), Math.min(left, RECEIVER_POLL_MS));
        } else {
            handleUsbDeviceState(device);
        }
    }

    /**
     * Takes {@code device} as soon as Nightjar may, so Android stops talking to it too. Android can give access a
     * moment after the attach broadcast, so without it the usual second passes before Nightjar asks.
     */
    private void takeOncePermitted(UsbDevice device, long deadline) {
        if (!started) return;
        long left = deadline - android.os.SystemClock.uptimeMillis();
        if (left > 0 && !usbManager.hasPermission(device)) {
            handler.postDelayed(() -> takeOncePermitted(device, deadline), Math.min(left, 100));
        } else {
            handleUsbDeviceState(device);
        }
    }

    /**
     * Whether no driver of Android's runs this 8BitDo pad in Xbox mode. Its receiver changes mode after about a
     * second without the Xbox lights command, so Nightjar takes it before the usual wait for Android is over. A pad
     * Android drives refuses this claim, which takes nothing away from it.
     */
    private boolean isLeftToUs(UsbDevice device) {
        if (!EightBitDoReceiver.isXboxMode(device) || !shouldClaimDevice(this, device, prefConfig)
                || !usbManager.getDeviceList().containsKey(device.getDeviceName())
                || !usbManager.hasPermission(device)) {
            return false;
        }
        UsbDeviceConnection connection = openDevice(device);
        if (connection == null) return false;
        UsbInterface pad = device.getInterface(0);
        boolean free = connection.claimInterface(pad, false);
        if (free) connection.releaseInterface(pad);
        connection.close();
        return free;
    }

    // Android can grant access through its USB attach chooser independently of our PendingIntent.
    // Use the grant straight away, even if the answer to our own request hasn't arrived yet.
    private void checkReceiverGrant(UsbDevice device, long deadline) {
        if (!started || !pendingPermissions.contains(device.getDeviceId())) return;
        if (usbManager.hasPermission(device)) {
            pendingPermissions.remove(device.getDeviceId());
            if (stateListener != null) stateListener.onUsbPermissionPromptCompleted();
            EightBitDoReceiver.record(device, "permission granted before callback");
            handleUsbDeviceState(device);
        } else if (android.os.SystemClock.uptimeMillis() < deadline) {
            handler.postDelayed(() -> checkReceiverGrant(device, deadline), 50);
        }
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
                rememberSteamDevice(device);

                long now = android.os.SystemClock.uptimeMillis();
                boolean returned = receivers.attached(device, android.os.SystemClock.elapsedRealtime());
                if (prefConfig.usbDriver && (AbstractXboxController.hasSeparateHid(device)
                        || EightBitDoReceiver.isXboxMode(device))) {
                    checkReceiver(device, now + 1000);
                } else if (returned && prefConfig.usbDriver && prefConfig.usbSwitchPro) {
                    takeOncePermitted(device, now + 1000);
                } else {
                    handler.postDelayed(() -> handleUsbDeviceState(device), 1000);
                }
            }
            else if (UsbManager.ACTION_USB_DEVICE_DETACHED.equals(action)) {
                steamDevices.remove(device);
                receivers.detached(device, android.os.SystemClock.elapsedRealtime());
                String key = deviceKey(device);
                forwardedDevices.remove(key);
                waveformPermittedDevices.remove(key);
                if (pendingPermissions.remove(device.getDeviceId())) {
                    EightBitDoReceiver.record(device, "detached with permission request pending");
                    if (stateListener != null) stateListener.onUsbPermissionPromptCompleted();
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
                boolean granted = intent.getBooleanExtra(UsbManager.EXTRA_PERMISSION_GRANTED, false);
                EightBitDoReceiver.record(device, granted ? "permission granted" : "permission refused");
                if (granted) {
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
                else if (isWantedForRumble(device)) {
                    LimeLog.info("Controller rumble: no USB access for wired Xbox controller " + WiredXboxRumble.key(device));
                    // Asked at every stream otherwise. Controller test takes it back, as the text says.
                    WiredXboxRumble.remember(UsbDriverService.this, device, false);
                    showDenied(getString(R.string.wired_xbox_rumble_denied, getString(R.string.controller_test_title)));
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
        }

        /** Apply the stream's override before the first scan, including any rumble checks. */
        public void setAutoForwarding(boolean enabled) {
            prefConfig.usbAutoForwarding = enabled;
        }

        public void setStateListener(UsbDriverStateListener stateListener) {
            UsbDriverService.this.stateListener = stateListener;
        }

        /**
         * Before {@link #start()}: this is a stream that sends its controllers and vibrates them, so a wired Xbox
         * controller Android can't make vibrate is taken after a yes, and {@code asker} puts the question. Without
         * this, as in Controller test, such a controller stays with Android.
         */
        public void takeForRumble(WiredXboxRumble.Asker asker) {
            rumbleAsker = asker;
            // Controller test may still have this service running: start() then does nothing.
            if (started) recheckForRumble();
        }

        /** The question was answered: for every attached controller of that model. */
        public void rumbleAnswered() {
            recheckForRumble();
        }

        /** Re-reads USB controller preferences after a prompt turned one on and scans attached devices. */
        public void reloadPreferencesAndScan() {
            boolean keepAutoForwarding = prefConfig != null && prefConfig.usbAutoForwarding;
            prefConfig = PreferenceConfiguration.readPreferences(UsbDriverService.this);
            prefConfig.usbAutoForwarding = keepAutoForwarding;
            recheckAttachedDevices();
        }

        /**
         * In picture-in-picture another app is in front, and the stream plays nothing a controller sends. So Android gets
         * the controllers back that Nightjar runs for their vibration alone, until the stream fills the screen again.
         */
        public void pauseRumble(boolean paused) {
            if (rumblePaused == paused) return;
            rumblePaused = paused;
            if (!paused) {
                recheckForRumble();
                return;
            }
            for (AbstractController controller : takenForRumble) {
                unclaimController(controller);
                controller.stop();
            }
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

    private void recheckForRumble() {
        handler.post(() -> {
            if (!started || usbManager == null) return;
            for (UsbDevice dev : usbManager.getDeviceList().values()) {
                if (isOpenForRumble(dev) || isWantedForRumble(dev) || isHeldForRumble(dev)) handleUsbDeviceState(dev);
            }
        });
    }

    /**
     * Whether a stream's driver has the wired Xbox controller {@code device} or takes it as soon as it runs. In this order:
     * the first needs Android's entry, the second is true once that is gone, as it is when the driver has the controller.
     */
    public static boolean takesXboxPad(Context context, UsbDevice device, PreferenceConfiguration config) {
        return WiredXboxRumble.isWiredXbox(device) && !UsbForwarding.isForwardingDevice(device)
                && (!config.disableRumble && WiredXboxRumble.isWanted(context, device, config)
                        || shouldClaimDevice(context, device, config));
    }

    /** Whether one of our drivers has {@code device} now. */
    static boolean isRunning(UsbDevice device) {
        for (UsbDriverService service : activeServices) {
            for (AbstractController controller : service.controllers) {
                if (isControllerForDevice(controller, device)) return true;
            }
        }
        return false;
    }

    private void rememberSteamDevice(UsbDevice device) {
        if (SteamController2026Driver.isSc26Device(device.getVendorId(), device.getProductId())) {
            steamDevices.add(device);
        }
    }

    /**
     * Whether our drivers have every attached Steam Controller (2026) with these ids, on a cable or behind its wireless
     * puck. The driver takes the controller's own interface alone, so Android keeps the keyboard and the mouse the
     * firmware plays, and their events still arrive whenever that mode comes back for a moment. The stream drops
     * them, as {@code jlobue10/moonlight-android} ({@code Game.java}, GPL-3.0) does.
     */
    public static boolean drivesSteamController(int vendorId, int productId) {
        if (!SteamController2026Driver.isUsbOrPuck(vendorId, productId)) {
            return false;
        }
        boolean found = false;
        for (UsbDriverService service : activeServices) {
            for (UsbDevice device : service.steamDevices) {
                if (device.getProductId() != productId) continue;
                boolean linked = false;
                for (AbstractController controller : service.controllers) {
                    if (controller instanceof SteamController2026Driver) {
                        SteamController2026Driver steam = (SteamController2026Driver) controller;
                        if (steam.usesDevice(device) && steam.isLinked()) {
                            linked = true;
                            break;
                        }
                    }
                }
                if (!linked) return false;
                found = true;
            }
        }
        return found;
    }

    private static boolean isControllerForDevice(AbstractController controller, UsbDevice device) {
        return (controller instanceof SteamController2026Driver &&
                ((SteamController2026Driver)controller).usesDevice(device)) ||
                (controller instanceof GameSirHidController &&
                ((GameSirHidController)controller).getUsbDeviceId() == device.getDeviceId()) ||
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

        if (rumblePaused && (isWantedForRumble(device) || isHeldForRumble(device))) {
            return;
        }

        // Are we able to operate it?
        boolean waveformOverride = DualSenseController.canClaimDevice(device)
                && waveformPermittedDevices.contains(deviceKey(device));
        boolean forDriver = shouldClaimDevice(this, device, prefConfig) || waveformOverride;
        if (!forDriver && isOpenForRumble(device)) {
            rumbleAsker.ask(device);
            return;
        }
        // Or still ours from the stream before, or from a Nightjar that was closed: Android doesn't list it yet.
        boolean forRumble = forDriver ? isHeldForRumble(device) : isWantedForRumble(device);
        if (forDriver || forRumble) {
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

                    EightBitDoReceiver.record(device, "permission requested");
                    usbManager.requestPermission(device, PendingIntent.getBroadcast(UsbDriverService.this,
                            device.getDeviceId(), i, intentFlags));
                    if (EightBitDoReceiver.isComposite310b(device)) {
                        checkReceiverGrant(device, android.os.SystemClock.uptimeMillis() + 1000);
                    }
                } catch (SecurityException e) {
                    EightBitDoReceiver.record(device, "permission request blocked");
                    pendingPermissions.remove(device.getDeviceId());
                    showDenied(this.getText(R.string.error_usb_prohibited).toString());
                    if (stateListener != null) {
                        stateListener.onUsbPermissionPromptCompleted();
                    }
                }
                return;
            }

            if (SteamController2026Driver.canClaimDevice(device)) {
                boolean opened = false;
                for (UsbInterface hidInterface : SteamController2026Driver.findHidInterfaces(device)) {
                    UsbDeviceConnection connection = openDevice(device);
                    if (connection == null) {
                        break;
                    }
                    opened = true;
                    claimAndStart(new SteamController2026Driver(
                            device, hidInterface, connection, nextDeviceId++, this), device);
                }
                if (!opened) {
                    reportStartFailed(device.getDeviceId());
                }
                return;
            }

            // Open the device
            EightBitDoReceiver.record(device, "permission available");
            UsbDeviceConnection connection = openDevice(device);
            EightBitDoReceiver.record(device, connection == null ? "open failed" : "opened");
            if (connection == null) {
                reportStartFailed(device.getDeviceId());
                return;
            }


            AbstractController controller;

            if (GameSirHidController.canClaimDevice(device)) {
                controller = new GameSirHidController(device, connection, nextDeviceId++, this);
            }
            else if (DualSenseController.canClaimDevice(device)) {
                boolean enableWaveform = waveformOverride
                        || PreferenceConfiguration.readPreferences(this).usbDualSenseHaptics;
                controller = new DualSenseController(device, connection, nextDeviceId++, this,
                        enableWaveform ? usbManager : null);
            }
            else if (SwitchProController.canClaimDevice(device)) {
                // Without the Xbox driver nothing here would answer the mode it is waited for.
                controller = new SwitchProController(device, connection, nextDeviceId++, this,
                        prefConfig.usbDriver ? receivers.quietMs(device, android.os.SystemClock.elapsedRealtime()) : 0);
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

            if (forRumble && controller instanceof AbstractXboxController) {
                LimeLog.info("Controller rumble: Nightjar runs wired Xbox controller " + WiredXboxRumble.key(device)
                        + " for this stream");
                ((AbstractXboxController) controller).letGoQuickly();
                takenForRumble.add(controller);
            }
            claimAndStart(controller, device);
        } else if (EightBitDoReceiver.isComposite310b(device)) {
            EightBitDoReceiver.record(device, isRecognizedInputDevice(device)
                    ? "Android gamepad present" : "USB driver disabled or reserved for forwarding");
        }
    }

    /** Whether the person still has to say who runs {@code device} during a stream. */
    private boolean isOpenForRumble(UsbDevice device) {
        return rumbleAsker != null && WiredXboxRumble.answer(this, device) == WiredXboxRumble.Answer.UNASKED
                && WiredXboxRumble.applies(this, device, prefConfig);
    }

    private boolean isWantedForRumble(UsbDevice device) {
        return rumbleAsker != null && WiredXboxRumble.isWanted(this, device, prefConfig);
    }

    /** With "Always use the USB driver" on, the controller is ours by that and needs no way back. */
    private boolean isHeldForRumble(UsbDevice device) {
        return rumbleAsker != null && !prefConfig.bindAllUsb && WiredXboxReturn.isHeld(this, device);
    }

    /** Opens {@code device}, or logs why not and returns null. */
    private UsbDeviceConnection openDevice(UsbDevice device) {
        UsbDeviceConnection connection;
        try {
            connection = usbManager.openDevice(device);
        } catch (SecurityException e) {
            LimeLog.warning("USB permission denied");
            return null;
        }
        if (connection == null) {
            LimeLog.warning("Unable to open USB device: "+device.getDeviceName());
        }
        return connection;
    }

    /** Stable names even in a minified build. Only already enumerated numeric descriptors are read. */
    static String driverSummary(AbstractController controller, UsbDevice device) {
        String driver = controller instanceof SwitchProController ? "Switch Pro" :
                controller instanceof Xbox360WirelessDongle ? "Xbox 360 Wireless" :
                controller instanceof Xbox360Controller ? "Xbox 360" :
                controller instanceof XboxOneController ? "Xbox One" :
                controller instanceof DualSenseController ? "DualSense" :
                controller instanceof GameSirHidController ? "GameSir HID" :
                controller instanceof SteamController2026Driver ? "Steam Controller" : "Unknown";
        StringBuilder out = new StringBuilder(driver);
        for (int i = 0; i < device.getInterfaceCount(); i++) {
            if (i == 16) return out.append(" ...").toString();
            UsbInterface iface = device.getInterface(i);
            out.append(' ').append(iface.getInterfaceClass()).append('/')
                    .append(iface.getInterfaceSubclass()).append('/').append(iface.getInterfaceProtocol()).append('[');
            for (int e = 0; e < iface.getEndpointCount(); e++) {
                if (e == 16) {
                    out.append("...");
                    break;
                }
                if (e > 0) out.append(',');
                out.append(iface.getEndpoint(e).getDirection() == android.hardware.usb.UsbConstants.USB_DIR_IN
                        ? "IN" : "OUT");
            }
            out.append(']');
        }
        return out.toString();
    }

    private void claimAndStart(AbstractController controller, UsbDevice device) {
        // Claim it at once so a detach or stop during its start finds it. Starting does USB
        // transfers that take seconds on a failing pad; the controller's stop() closes the connection.
        claimController(controller);
        try {
            ProblemReport.recordUsbDriver(driverSummary(controller, device));
        } catch (RuntimeException ignored) {
            // Incomplete descriptors must never prevent a controller from starting.
        }
        // From here on isRunning() says so, and a look at its last return leaves the new mark alone.
        if (takenForRumble.contains(controller)) WiredXboxReturn.taken(this, device);
        controller.startOnUsbWorker(() -> {
            unclaimController(controller);
            // The other controllers of a wireless puck keep working without this one.
            for (AbstractController other : controllers) {
                if (isControllerForDevice(other, device)) {
                    return;
                }
            }
            reportStartFailed(device.getDeviceId());
        });
    }

    private void reportStartFailed(int usbDeviceId) {
        handler.post(() -> {
            UsbDriverListener current = listener;
            if (started && current != null) {
                current.deviceStartFailed(usbDeviceId);
            }
        });
    }

    /** A receiver's keyboard or mouse alone is no evidence that Android is running its gamepad. */
    static boolean matchesController(UsbDevice device, InputDevice input) {
        if (input == null || input.getVendorId() != device.getVendorId() ||
                input.getProductId() != device.getProductId()) return false;
        if (!AbstractXboxController.hasSeparateHid(device)) return true;
        if (input.supportsSource(InputDevice.SOURCE_GAMEPAD) || input.supportsSource(InputDevice.SOURCE_JOYSTICK)) {
            return true;
        }
        return !input.supportsSource(InputDevice.SOURCE_KEYBOARD) && !input.supportsSource(InputDevice.SOURCE_MOUSE);
    }

    public static boolean isRecognizedInputDevice(UsbDevice device) {
        for (int id : InputDevice.getDeviceIds()) {
            if (matchesController(device, InputDevice.getDevice(id))) return true;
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

    /** Whether it is a controller Nightjar has a driver of its own for, whatever the settings say. */
    public static boolean drives(UsbDevice device) {
        return SteamController2026Driver.canClaimDevice(device) || GameSirHidController.canClaimDevice(device)
                || DualSenseController.canClaimDevice(device) || SwitchProController.canClaimDevice(device)
                || XboxOneController.canClaimDevice(device) || Xbox360Controller.canClaimDevice(device)
                || Xbox360WirelessDongle.canClaimDevice(device);
    }

    public static boolean shouldClaimDevice(Context context, UsbDevice device, PreferenceConfiguration config) {
        return !UsbForwarding.isForwardingDevice(device)
                && !UsbForwarding.reservedForAuto(context, device, config)
                && shouldClaimDevice(device, config);
    }

    public static boolean shouldClaimDevice(UsbDevice device, PreferenceConfiguration config) {
        // Physical Steam Controller (2026) USB (28de:1302) and wireless puck (28de:1304) are plug-and-play.
        if (SteamController2026Driver.canClaimDevice(device)) {
            return true;
        }
        // GameSir G7 Pro 8K yellow HID mode (3537:10b8) is opt-in only.
        if (GameSirHidController.canClaimDevice(device)) {
            return config.usbDriver && config.bindAllUsb;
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
            rememberSteamDevice(dev);
            if (shouldClaimDevice(this, dev, prefConfig) || isOpenForRumble(dev) || isWantedForRumble(dev)) {
                // Start the process of claiming this device
                handleUsbDeviceState(dev);
            }
        }
    }

    private void stop() {
        activeServices.remove(this);
        steamDevices.clear();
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
        rumbleAsker = null;
        rumblePaused = false;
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

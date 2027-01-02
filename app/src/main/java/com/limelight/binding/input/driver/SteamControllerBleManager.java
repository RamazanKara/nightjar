/**
 * Finds bonded 2026 Steam Controllers over Bluetooth LE and manages a
 * {@link SteamControllerBleDriver} for each while a stream is active, picking up controllers
 * switched on mid-stream via {@link BluetoothDevice#ACTION_ACL_CONNECTED}.
 *
 * <p>Bonded discovery, ACL hotplug tracking, and lizard-mode name matching follow
 * {@code jlobue10/moonlight-android} ({@code SteamControllerBleManager.java}, GPL-3.0).
 */
package com.limelight.binding.input.driver;

import android.Manifest;
import android.annotation.SuppressLint;
import android.bluetooth.BluetoothAdapter;
import android.bluetooth.BluetoothDevice;
import android.bluetooth.BluetoothManager;
import android.bluetooth.BluetoothProfile;
import android.content.BroadcastReceiver;
import android.content.Context;
import android.content.Intent;
import android.content.IntentFilter;
import android.content.pm.PackageManager;
import android.os.Build;
import android.os.Looper;
import android.os.SystemClock;
import android.view.InputDevice;

import androidx.core.content.ContextCompat;

import com.limelight.LimeLog;

import java.util.ArrayList;
import java.util.HashMap;
import java.util.List;
import java.util.Locale;
import java.util.Map;
import java.util.Set;

public final class SteamControllerBleManager {

    private static final String[] NAME_HINTS = {"steam controller", "steam ctrl", "steamcontroller"};
    /** Disjoint from UsbDriverService device IDs. */
    static final int BASE_DEVICE_ID = 0x5C00;

    private final Context context;
    private final UsbDriverListener listener;
    private final boolean motionAllowed;
    private final Map<String, SteamControllerBleDriver> drivers = new HashMap<>();
    private final List<SteamControllerBleDriver> closingDrivers = new ArrayList<>();
    private int nextDeviceId = BASE_DEVICE_ID;
    private BroadcastReceiver aclReceiver;

    public SteamControllerBleManager(Context context, UsbDriverListener listener, boolean motionAllowed) {
        this.context = context.getApplicationContext();
        this.listener = listener;
        this.motionAllowed = motionAllowed;
    }

    /** The runtime permission required on the current Android API level. */
    public static String requiredPermission() {
        return Build.VERSION.SDK_INT >= Build.VERSION_CODES.S
                ? Manifest.permission.BLUETOOTH_CONNECT
                : Manifest.permission.BLUETOOTH;
    }

    public static boolean hasPermission(Context context) {
        return ContextCompat.checkSelfPermission(context, requiredPermission()) == PackageManager.PERMISSION_GRANTED;
    }

    /** Matches a Bluetooth device or lizard-mode {@link InputDevice} name for a Steam Controller. */
    public static boolean looksLikeSteamControllerName(String name) {
        if (name == null) {
            return false;
        }
        String lower = name.toLowerCase(Locale.ROOT);
        for (String hint : NAME_HINTS) {
            if (lower.contains(hint)) {
                return true;
            }
        }
        return false;
    }

    /**
     * Whether {@code device} is how Android sees a Bluetooth Steam Controller: a mouse and keyboard, no gamepad. One
     * without USB numbers goes by its name; with others it is not this one (a controller on USB has the same name).
     */
    public static boolean isSteamControllerInputDevice(InputDevice device) {
        if (device == null || device.isVirtual()) {
            return false;
        }
        if (device.getVendorId() == 0 && device.getProductId() == 0) {
            return looksLikeSteamControllerName(device.getName());
        }
        return device.getVendorId() == SteamController2026Driver.VALVE_VENDOR_ID
                && device.getProductId() == SteamController2026Driver.PRODUCT_ID_BLE;
    }

    /**
     * Checks whether Android currently sees a Bluetooth Steam Controller's lizard-mode
     * {@link InputDevice} (used to avoid prompting for {@code BLUETOOTH_CONNECT} when no Steam
     * Controller is connected or when only a USB/puck Steam Controller is attached).
     */
    public static boolean hasConnectedSteamControllerInputDevice() {
        int[] ids = InputDevice.getDeviceIds();
        if (ids == null) {
            return false;
        }
        for (int id : ids) {
            if (isSteamControllerInputDevice(InputDevice.getDevice(id))) {
                return true;
            }
        }
        return false;
    }

    @SuppressLint("MissingPermission")
    static boolean looksLikeSteamController(BluetoothDevice device) {
        try {
            return device != null && looksLikeSteamControllerName(device.getName());
        } catch (SecurityException ignored) {
            return false;
        }
    }

    @SuppressLint("MissingPermission")
    public synchronized void start() {
        if (!hasPermission(context)) {
            return;
        }
        if (aclReceiver == null) {
            aclReceiver = new BroadcastReceiver() {
                @Override
                public void onReceive(Context c, Intent intent) {
                    String action = intent.getAction();
                    if (BluetoothAdapter.ACTION_STATE_CHANGED.equals(action)) {
                        if (intent.getIntExtra(BluetoothAdapter.EXTRA_STATE, -1) == BluetoothAdapter.STATE_ON) {
                            synchronized (SteamControllerBleManager.this) {
                                if (aclReceiver != null) {
                                    enumerateBonded();
                                }
                            }
                        }
                        return;
                    }
                    if (BluetoothDevice.ACTION_ACL_CONNECTED.equals(action)) {
                        BluetoothDevice device = getBluetoothDeviceExtra(intent);
                        if (device == null || !looksLikeSteamController(device)) {
                            return;
                        }
                        synchronized (SteamControllerBleManager.this) {
                            if (aclReceiver != null) {
                                startDriver(device, true);
                            }
                        }
                    }
                }
            };
            IntentFilter filter = new IntentFilter(BluetoothDevice.ACTION_ACL_CONNECTED);
            filter.addAction(BluetoothAdapter.ACTION_STATE_CHANGED);
            if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU) {
                context.registerReceiver(aclReceiver, filter, Context.RECEIVER_EXPORTED);
            } else {
                context.registerReceiver(aclReceiver, filter);
            }
        }
        enumerateBonded();
        if (!drivers.isEmpty()) {
            LimeLog.info("SteamControllerBle: watching " + drivers.size() + " bonded Steam Controller(s)");
        }
    }

    @SuppressWarnings("deprecation")
    private static BluetoothDevice getBluetoothDeviceExtra(Intent intent) {
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU) {
            return intent.getParcelableExtra(BluetoothDevice.EXTRA_DEVICE, BluetoothDevice.class);
        }
        return intent.getParcelableExtra(BluetoothDevice.EXTRA_DEVICE);
    }

    /** The name of a Steam Controller connected over Bluetooth that Android may show no {@link InputDevice} for, or null. */
    @SuppressLint("MissingPermission")
    public static String connectedName(Context context) {
        BluetoothManager manager = (BluetoothManager) context.getSystemService(Context.BLUETOOTH_SERVICE);
        BluetoothAdapter adapter = manager == null || !hasPermission(context) ? null : manager.getAdapter();
        if (adapter == null || !adapter.isEnabled()) return null;
        try {
            Set<BluetoothDevice> bonded = adapter.getBondedDevices();
            if (bonded == null) return null;
            for (BluetoothDevice device : bonded) {
                if (looksLikeSteamController(device) && isGattConnected(manager, device)) return device.getName();
            }
        } catch (SecurityException ignored) {
        }
        return null;
    }

    @SuppressLint("MissingPermission")
    private void enumerateBonded() {
        BluetoothManager manager = (BluetoothManager) context.getSystemService(Context.BLUETOOTH_SERVICE);
        BluetoothAdapter adapter = manager != null ? manager.getAdapter() : null;
        if (adapter == null || !adapter.isEnabled()) {
            return;
        }
        try {
            Set<BluetoothDevice> bonded = adapter.getBondedDevices();
            if (bonded != null) {
                boolean anyInputDevice = hasConnectedSteamControllerInputDevice();
                for (BluetoothDevice device : bonded) {
                    if (looksLikeSteamController(device)) {
                        boolean connected = anyInputDevice || isGattConnected(manager, device);
                        startDriver(device, connected);
                    }
                }
            }
        } catch (SecurityException e) {
            LimeLog.warning("SteamControllerBle: cannot list bonded devices: " + e.getMessage());
        }
    }

    @SuppressLint("MissingPermission")
    private static boolean isGattConnected(BluetoothManager manager, BluetoothDevice device) {
        if (manager == null || device == null) {
            return false;
        }
        try {
            return manager.getConnectionState(device, BluetoothProfile.GATT) == BluetoothProfile.STATE_CONNECTED;
        } catch (SecurityException | IllegalArgumentException | UnsupportedOperationException ignored) {
            return false;
        }
    }

    private void startDriver(BluetoothDevice device, boolean knownConnected) {
        String address = device.getAddress();
        SteamControllerBleDriver existing = drivers.get(address);
        if (existing != null) {
            if (knownConnected) {
                existing.markKnownConnected();
            }
            if (!existing.isLinkUp() && !existing.start() && knownConnected) {
                existing.scheduleInitialRetry();
            }
            return;
        }
        SteamControllerBleDriver driver = new SteamControllerBleDriver(
                nextDeviceId++, listener, context, device, motionAllowed, knownConnected);
        drivers.put(address, driver);
        if (!driver.start()) {
            if (knownConnected) {
                driver.scheduleInitialRetry();
            } else {
                drivers.remove(address);
                driver.stop();
            }
        }
    }

    /** True while at least one Steam Controller BLE link is ready and streaming input. */
    public synchronized boolean hasLiveLink() {
        for (SteamControllerBleDriver driver : drivers.values()) {
            if (driver.isLinkReady()) {
                return true;
            }
        }
        return false;
    }

    public void stop() {
        List<SteamControllerBleDriver> toStop;
        synchronized (this) {
            if (aclReceiver != null) {
                try {
                    context.unregisterReceiver(aclReceiver);
                } catch (IllegalArgumentException ignored) {
                }
                aclReceiver = null;
            }
            toStop = new ArrayList<>(drivers.values());
            drivers.clear();
            closingDrivers.addAll(toStop);
        }
        for (SteamControllerBleDriver driver : toStop) {
            driver.stop();
        }
        if (Looper.myLooper() != Looper.getMainLooper()) {
            awaitClose(SteamControllerBleDriver.CLOSE_FALLBACK_MS + 250L);
        }
    }

    /** Waits up to {@code timeoutMs} for stopped BLE drivers to drain restore GATT writes and close. */
    public boolean awaitClose(long timeoutMs) {
        List<SteamControllerBleDriver> pending;
        synchronized (this) {
            if (closingDrivers.isEmpty()) {
                return true;
            }
            pending = new ArrayList<>(closingDrivers);
        }
        long deadlineMs = SystemClock.uptimeMillis() + Math.max(0L, timeoutMs);
        boolean allClosed = true;
        for (SteamControllerBleDriver driver : pending) {
            long remainingMs = Math.max(0L, deadlineMs - SystemClock.uptimeMillis());
            if (driver.awaitClose(remainingMs)) {
                synchronized (this) {
                    closingDrivers.remove(driver);
                }
            } else {
                allClosed = false;
            }
        }
        return allClosed;
    }
}

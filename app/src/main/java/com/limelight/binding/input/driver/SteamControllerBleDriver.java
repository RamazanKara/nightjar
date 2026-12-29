/**
 * Direct Android Bluetooth LE ({@link android.bluetooth.BluetoothGatt}) driver for the physical
 * Steam Controller (2026, "Ibex"/"Triton", VID {@code 0x28DE}, PID {@code 0x1303}).
 *
 * <p>Android claims the standard HOGP HID service and only exposes the controller's lizard-mode
 * keyboard and mouse, but Valve's vendor GATT service ({@code 100f6c32-1735-4313-b402-38567131e5f3})
 * remains open to apps. This driver negotiates an MTU of at least 48 bytes, subscribes to state
 * ({@code 0x45}/{@code 0x47}) and battery ({@code 0x43}) notifications, clears digital mappings and
 * disables lizard mode via feature command characteristic {@code 0x100f6c34} (leaving the firmware
 * Steam watchdog enabled), queries firmware attributes ({@code 0x5500_0008}, transport
 * {@code LI_SCATTR_TRANSPORT_BLE}), forwards host {@code 0x5504} haptics to writable output
 * characteristics {@code 0x100f6cb5..0x100f6cbe} (without the leading report ID byte), filters
 * link-owned registers out of host {@code 0x5505} settings, and restores lizard mode and disables
 * persistent CCCD notifications on stop.
 *
 * <p>GATT service/characteristic layout, serialized single-in-flight queue, MTU negotiation,
 * ID-less report framing, keep-alive, and reserved-setting filtering follow
 * {@code jlobue10/moonlight-android} ({@code SteamControllerBle.java}, GPL-3.0), Linux
 * {@code hid-steam} (GPL-2.0+), SDL's {@code SDL_hidapi_steam_triton.c} (zlib), and
 * {@code SteamController-Android} (MIT).
 */
package com.limelight.binding.input.driver;

import android.annotation.SuppressLint;
import android.bluetooth.BluetoothDevice;
import android.bluetooth.BluetoothGatt;
import android.bluetooth.BluetoothGattCallback;
import android.bluetooth.BluetoothGattCharacteristic;
import android.bluetooth.BluetoothGattDescriptor;
import android.bluetooth.BluetoothGattService;
import android.bluetooth.BluetoothProfile;
import android.content.Context;
import android.os.Handler;
import android.os.HandlerThread;
import android.os.Looper;
import android.os.Process;
import android.os.SystemClock;

import com.limelight.LimeLog;
import com.limelight.nvstream.jni.MoonBridge;

import java.util.ArrayDeque;
import java.util.ArrayList;
import java.util.Arrays;
import java.util.List;
import java.util.UUID;

public class SteamControllerBleDriver extends AbstractSteamController2026Driver {

    static final UUID VALVE_SERVICE = UUID.fromString("100f6c32-1735-4313-b402-38567131e5f3");
    private static final long VALVE_UUID_MSB_TAIL = 0x17354313L;
    private static final long VALVE_UUID_LSB = 0xb40238567131e5f3L;

    static final long FEATURE_SHORT = 0x100f6c34L;
    static final long STATE_45_SHORT = 0x100f6c7aL;
    static final long STATE_47_SHORT = 0x100f6c7cL;
    static final long LIZARD_MOUSE_SHORT = 0x100f6c75L;
    static final long LIZARD_KEYBOARD_SHORT = 0x100f6c76L;
    static final long NOTIFY_SHORT_LOW = 0x100f6c75L;
    static final long NOTIFY_SHORT_HIGH = 0x100f6c7cL;
    static final long BATTERY_SHORT = 0x100f6c78L;
    static final long PING_SHORT = 0x100f6c79L;
    static final long WRITE_SHORT_LOW = 0x100f6cb5L;
    static final long WRITE_SHORT_HIGH = 0x100f6cbeL;

    static final int OUTPUT_REPORT_FIRST = 0x80;
    static final int OUTPUT_REPORT_COUNT = (int) (WRITE_SHORT_HIGH - WRITE_SHORT_LOW + 1);

    static final UUID CCCD = UUID.fromString("00002902-0000-1000-8000-00805f9b34fb");
    private static final int DESIRED_MTU = 100;
    private static final int STATE_REPORT_MTU = 48;

    private static final long KEEPALIVE_INTERVAL_MS = 1000L;
    private static final long STALE_CCCD_SCRUB_DELAY_MS = 350L;
    private static final long BATTERY_READ_DELAY_MS = 500L;
    private static final long ATTRIBUTE_QUERY_DELAY_MS = 750L;
    private static final long RECONNECT_DELAY_MS = 2000L;
    private static final int MAX_RECONNECT_ATTEMPTS = 2;
    private static final long WRITE_WATCHDOG_MS = 2000L;
    private static final long SETUP_WATCHDOG_MS = 10_000L;
    static final long FIRST_REPORT_WATCHDOG_MS = 2000L;
    private static final long CONNECT_WATCHDOG_MS = 40_000L;
    static final long WRITE_RETRY_MS = 50L;
    static final int MAX_CLOSING_RETRIES = 3;
    static final long CLOSE_FALLBACK_MS = 2500L;
    private static final long RUMBLE_RESEND_MS = 40L;
    private static final long RUMBLE_HOLD_MS = 500L;
    private static final int MAX_PENDING_WRITES = 32;
    private static final int MAX_PENDING_HOST_SETTINGS = 16;

    private final Context context;
    private final BluetoothDevice device;
    private final boolean motionAllowed;
    private final HandlerThread handlerThread;
    private final Handler handler;

    private volatile BluetoothGatt gatt;
    private boolean connecting;
    private BluetoothGatt earlyLost;
    private BluetoothGatt earlyConnected;
    private boolean linkConnected;
    private boolean mtuRequested;
    private boolean mtuRetried;
    private boolean stateSubscribed;
    private boolean activated;
    private boolean stateReportReceived;
    private boolean firstReportRetried;
    private boolean triedAlternateStateChar;
    private boolean recycling;
    private boolean linkReady;
    private boolean announced;
    private volatile boolean closing;
    private volatile boolean stopped;
    private final Object closeMonitor = new Object();
    private boolean closeCompleted;
    private boolean everConnected;
    private boolean knownConnected;
    private int reconnectAttempts;
    private int shortReportsLogged;

    private volatile BluetoothGattCharacteristic writeChar;
    private BluetoothGattCharacteristic batteryChar;
    private volatile BluetoothGattCharacteristic stateChar;
    private BluetoothGattCharacteristic alternateStateChar;
    private final ArrayDeque<BluetoothGattCharacteristic> pendingSubscriptions = new ArrayDeque<>();
    private final List<BluetoothGattCharacteristic> subscribedChars = new ArrayList<>();
    private final List<BluetoothGattCharacteristic> lizardChars = new ArrayList<>();
    private final List<BluetoothGattCharacteristic> vendorNotifyChars = new ArrayList<>();
    private BluetoothGattDescriptor subscribingDescriptor;
    private final BluetoothGattCharacteristic[] outputChars = new BluetoothGattCharacteristic[OUTPUT_REPORT_COUNT];
    private final boolean[] outputProbed = new boolean[OUTPUT_REPORT_COUNT];
    private final boolean[] outputRetried = new boolean[OUTPUT_REPORT_COUNT];
    private final long[] outputRefusedMs = new long[OUTPUT_REPORT_COUNT];

    private final ArrayDeque<Pending> writeQueue = new ArrayDeque<>();
    private boolean writeBusy;
    private long writeAttempt;
    private long writeRejectedSinceMs = -1L;
    private boolean forceNoResponse;
    private Pending inFlight;
    private boolean inFlightWithResponse;

    private Runnable setupWatchdog;
    private Runnable firstReportWatchdog;
    private Runnable recycleWatchdog;
    private Runnable connectWatchdog;
    private Runnable writeWatchdog;
    private Runnable reconnectTask;

    // Firmware attribute query accumulator (guarded by this).
    private int attributeReadsLeft;
    private byte[] attrReply;
    private byte[] devInfoReply;
    private byte[] unitSerialReply;
    private byte[] boardSerialReply;

    // BLE-specific rumble resend state.
    private byte[] activeRumbleReport;
    private long rumbleDeadlineMs;
    /** The active rumble is an ordinary one, not a Steam haptic. */
    private boolean ordinaryRumble;

    private static final int HAPTIC_POOL_SIZE = 16;
    private static final class HapticPacket {
        final byte[] data = new byte[SteamController2026Driver.FEATURE_REPORT_SIZE];
        int len;
    }

    private final Object hapticLock = new Object();
    private final ArrayDeque<HapticPacket> pendingHaptics = new ArrayDeque<>(HAPTIC_POOL_SIZE);
    private final ArrayDeque<HapticPacket> freeHaptics = new ArrayDeque<>(HAPTIC_POOL_SIZE);
    private boolean hapticDrainPosted;
    private final Runnable drainHapticsRunnable = this::drainHapticsOnHandler;

    private static final class Pending {
        final BluetoothGattCharacteristic ch;
        final BluetoothGattDescriptor descriptor;
        final byte[] bytes;
        final boolean output;
        final boolean hostSettings;
        final boolean read;
        final boolean batteryRead;
        int closingRetries;

        Pending(BluetoothGattCharacteristic ch, byte[] bytes, boolean output, boolean hostSettings, boolean read) {
            this(ch, null, bytes, output, hostSettings, read, false);
        }

        private Pending(BluetoothGattCharacteristic ch, BluetoothGattDescriptor descriptor, byte[] bytes,
                        boolean output, boolean hostSettings, boolean read, boolean batteryRead) {
            this.ch = ch;
            this.descriptor = descriptor;
            this.bytes = bytes;
            this.output = output;
            this.hostSettings = hostSettings;
            this.read = read;
            this.batteryRead = batteryRead;
        }

        static Pending batteryRead(BluetoothGattCharacteristic ch) {
            return new Pending(ch, null, new byte[0], false, false, true, true);
        }

        static Pending disableCccd(BluetoothGattCharacteristic ch, BluetoothGattDescriptor descriptor) {
            return new Pending(ch, descriptor, BluetoothGattDescriptor.DISABLE_NOTIFICATION_VALUE,
                    false, false, false, false);
        }

        static Pending enableCccd(BluetoothGattCharacteristic ch, BluetoothGattDescriptor descriptor) {
            return new Pending(ch, descriptor, BluetoothGattDescriptor.ENABLE_NOTIFICATION_VALUE,
                    false, false, false, false);
        }

        boolean isDescriptorWrite() {
            return descriptor != null;
        }

        boolean isAttributeRead() {
            return read && !batteryRead;
        }

        int id() {
            return bytes.length > 0 ? (bytes[0] & 0xFF) : -1;
        }
    }

    public SteamControllerBleDriver(int deviceId, UsbDriverListener listener, Context context,
                                    BluetoothDevice device, boolean motionAllowed) {
        this(deviceId, listener, context, device, motionAllowed, false);
    }

    public SteamControllerBleDriver(int deviceId, UsbDriverListener listener, Context context,
                                    BluetoothDevice device, boolean motionAllowed, boolean knownConnected) {
        super(deviceId, listener, SteamController2026Driver.VALVE_VENDOR_ID,
                SteamController2026Driver.PRODUCT_ID_BLE,
                device != null ? device.getAddress() : null,
                motionAllowed
                        ? SteamController2026Driver.FULL_CAPABILITIES
                        : (short) (SteamController2026Driver.FULL_CAPABILITIES
                        & ~(MoonBridge.LI_CCAP_ACCEL | MoonBridge.LI_CCAP_GYRO)));
        this.context = context != null ? context.getApplicationContext() : null;
        this.device = device;
        this.motionAllowed = motionAllowed;
        this.knownConnected = knownConnected;
        if (context != null && device != null) {
            this.handlerThread = new HandlerThread("SteamControllerBle-" + deviceId,
                    Process.THREAD_PRIORITY_URGENT_DISPLAY);
            this.handlerThread.start();
            this.handler = new Handler(this.handlerThread.getLooper());
        } else {
            this.handlerThread = null;
            this.handler = null;
        }
        for (int i = 0; i < HAPTIC_POOL_SIZE; i++) {
            freeHaptics.add(new HapticPacket());
        }
    }

    /** Extracts the 32-bit Valve short UUID if {@code uuid} shares Valve's 128-bit base, else -1. */
    static long shortUuid(UUID uuid) {
        if (uuid == null || uuid.getLeastSignificantBits() != VALVE_UUID_LSB) {
            return -1L;
        }
        long msb = uuid.getMostSignificantBits();
        if ((msb & 0xFFFFFFFFL) != VALVE_UUID_MSB_TAIL) {
            return -1L;
        }
        return (msb >>> 32) & 0xFFFFFFFFL;
    }

    /** Maps HID output report ID ({@code 0x80..0x89}) to {@link #outputChars} index, or -1. */
    static int outputCharIndex(int reportId) {
        int idx = reportId - OUTPUT_REPORT_FIRST;
        return (idx >= 0 && idx < OUTPUT_REPORT_COUNT) ? idx : -1;
    }

    /** Strips the leading HID report ID byte from an output report before BLE GATT write. */
    static byte[] stripOutputReportId(byte[] report) {
        if (report == null || report.length <= 1) {
            return new byte[0];
        }
        return Arrays.copyOfRange(report, 1, report.length);
    }

    /**
     * Builds the ID-less BLE GATT {@code 0x87} link setup/keep-alive or teardown restore command.
     * Active link settings intentionally omit {@code SETTING_STEAM_WATCHDOG_ENABLE} ({@code 71})
     * so the firmware lizard-mode safety watchdog remains enabled if the app dies; teardown
     * explicitly restores lizard mode and re-enables the watchdog ({@code 71 = 1}).
     */
    static byte[] buildLinkSettingsCommand(boolean active, boolean imuEnabled) {
        if (active) {
            int imu = imuEnabled ? SteamController2026Driver.IMU_MODE_GYRO_ACCEL : 0;
            return new byte[] {
                    SteamController2026Driver.CMD_SET_SETTINGS_VALUES,
                    6,
                    SteamController2026Driver.SETTING_LIZARD_MODE,
                    0,
                    0,
                    SteamController2026Driver.SETTING_IMU_MODE,
                    (byte) (imu & 0xFF),
                    (byte) ((imu >> 8) & 0xFF),
            };
        }
        return new byte[] {
                SteamController2026Driver.CMD_SET_SETTINGS_VALUES,
                9,
                SteamController2026Driver.SETTING_LIZARD_MODE,
                1,
                0,
                SteamController2026Driver.SETTING_IMU_MODE,
                0,
                0,
                SteamController2026Driver.SETTING_STEAM_WATCHDOG_ENABLE,
                1,
                0,
        };
    }

    /** Builds the ID-less BLE GATT {@code 0xAE} string attribute query padded to {@code 0x15} payload bytes. */
    static byte[] buildStringAttributeQuery(int tag) {
        byte[] cmd = new byte[2 + SteamController2026Driver.STRING_ATTRIBUTE_REQUEST_LENGTH];
        cmd[0] = SteamController2026Driver.CMD_GET_STRING_ATTRIBUTE;
        cmd[1] = (byte) SteamController2026Driver.STRING_ATTRIBUTE_REQUEST_LENGTH;
        cmd[2] = (byte) tag;
        return cmd;
    }

    /** Classifies stop commands so they are never evicted from the bounded BLE write queue. */
    static int stopKey(byte[] b, boolean output) {
        if (b == null || b.length == 0 || !output) {
            return -1;
        }
        int id = b[0] & 0xFF;
        switch (id) {
            case 0x80:
                return b.length >= 10 && b[4] == 0 && b[5] == 0 && b[7] == 0 && b[8] == 0 ? 0x8000 : -1;
            case 0x81:
                return b.length >= 8 && ((b[2] == 0 && b[3] == 0) || (b[6] == 0 && b[7] == 0))
                        ? (0x8100 | (b[1] & 0xFF)) : -1;
            case 0x82:
                return b.length >= 4 && b[2] == 0 ? (0x8200 | (b[1] & 0xFF)) : -1;
            default:
                return -1;
        }
    }

    public String getAddress() {
        return device != null ? device.getAddress() : "";
    }

    public boolean isLinkUp() {
        return gatt != null;
    }

    public synchronized boolean isLinkReady() {
        return linkReady && stateReportReceived && !stopped;
    }

    /** Marks this controller as currently connected so transient initial GATT failures retry. */
    public synchronized void markKnownConnected() {
        knownConnected = true;
    }

    /** Schedules a bounded initial retry when the first {@link #start()} call returns false. */
    public void scheduleInitialRetry() {
        synchronized (this) {
            if (stopped || gatt != null || connecting || !knownConnected) {
                return;
            }
            if (reconnectTask != null || reconnectAttempts >= MAX_RECONNECT_ATTEMPTS) {
                return;
            }
            reconnectAttempts++;
            scheduleReconnectLocked();
        }
    }

    @SuppressLint("MissingPermission")
    @Override
    public boolean start() {
        if (device == null || context == null || handler == null) {
            return false;
        }
        synchronized (this) {
            if (stopped) return false;
            if (connecting || gatt != null) return true;
            connecting = true;
            closing = false;
        }
        LimeLog.info("SteamControllerBle: connecting to " + device.getAddress());
        BluetoothGatt connected = null;
        try {
            connected = device.connectGatt(context, false, gattCallback, BluetoothDevice.TRANSPORT_LE);
        } catch (SecurityException e) {
            LimeLog.warning("SteamControllerBle: no Bluetooth permission: " + e.getMessage());
        }
        BluetoothGatt lost = null;
        BluetoothGatt reached = null;
        boolean published = false;
        synchronized (this) {
            connecting = false;
            if (!stopped) {
                gatt = connected;
                published = true;
                if (connected != null) {
                    if (earlyLost == connected) {
                        lost = connected;
                    } else if (earlyConnected == connected) {
                        reached = connected;
                    } else {
                        armConnectWatchdog(connected);
                    }
                }
                earlyLost = null;
                earlyConnected = null;
            }
        }
        if (published) {
            if (lost != null) {
                onLinkLost(lost);
                return false;
            }
            if (reached != null) {
                onConnected(reached);
            }
            return connected != null;
        }
        if (connected != null) {
            try {
                connected.disconnect();
                connected.close();
            } catch (SecurityException | IllegalStateException ignored) {
            }
        }
        return false;
    }

    @SuppressLint("MissingPermission")
    @Override
    public void stop() {
        BluetoothGatt g;
        boolean restore;
        boolean wasAnnounced;
        List<BluetoothGattCharacteristic> localDisableOnly = null;
        synchronized (this) {
            if (stopped) return;
            stopped = true;
            g = gatt;
            pendingSubscriptions.clear();
            List<BluetoothGattCharacteristic> cccdTargets = new ArrayList<>();
            for (BluetoothGattCharacteristic ch : subscribedChars) {
                if (!cccdTargets.contains(ch)) {
                    cccdTargets.add(ch);
                }
            }
            for (BluetoothGattCharacteristic ch : lizardChars) {
                if (!cccdTargets.contains(ch)) {
                    cccdTargets.add(ch);
                }
            }
            for (BluetoothGattCharacteristic ch : vendorNotifyChars) {
                if (!cccdTargets.contains(ch)) {
                    cccdTargets.add(ch);
                }
            }
            if (g != null && (writeChar != null || !cccdTargets.isEmpty())) {
                writeQueue.clear();
                if (writeChar != null) {
                    BluetoothGattCharacteristic rumbleCh = outputChar(SteamController2026Driver.HAPTIC_RUMBLE_ID & 0xFF);
                    if (rumbleCh != null) {
                        writeQueue.add(new Pending(rumbleCh,
                                SteamController2026Driver.buildRumbleReport((short) 0, (short) 0), true, false, false));
                    }
                    writeQueue.add(new Pending(writeChar,
                            new byte[] {SteamController2026Driver.CMD_LOAD_DEFAULT_SETTINGS, 0}, false, false, false));
                    writeQueue.add(new Pending(writeChar,
                            new byte[] {SteamController2026Driver.CMD_SET_DEFAULT_DIGITAL_MAPPINGS, 0}, false, false, false));
                    writeQueue.add(new Pending(writeChar,
                            buildLinkSettingsCommand(false, false), false, false, false));
                }
                for (BluetoothGattCharacteristic ch : cccdTargets) {
                    BluetoothGattDescriptor cccd = ch.getDescriptor(CCCD);
                    if (cccd != null) {
                        writeQueue.add(Pending.disableCccd(ch, cccd));
                    } else if (subscribedChars.contains(ch)) {
                        if (localDisableOnly == null) {
                            localDisableOnly = new ArrayList<>();
                        }
                        localDisableOnly.add(ch);
                    }
                }
            }
            disarmConnectWatchdog();
            disarmSetupWatchdog();
            disarmFirstReportWatchdog();
            disarmRecycleWatchdog();
            disarmWriteWatchdog();
            cancelReconnectLocked();
            restore = g != null && (!writeQueue.isEmpty() || writeBusy || subscribingDescriptor != null);
            closing = restore;
            recycling = false;
            activated = false;
            wasAnnounced = announced;
            announced = false;
            linkReady = false;
            stateReportReceived = false;
        }
        if (handler != null) {
            handler.removeCallbacks(keepAlive);
            handler.removeCallbacks(rumbleRefresh);
            handler.removeCallbacks(retryFlush);
            handler.removeCallbacks(staleCccdScrub);
            handler.removeCallbacks(batteryRead);
            handler.removeCallbacks(attributeQuery);
        }
        synchronized (hapticLock) {
            hapticDrainPosted = false;
            while (!pendingHaptics.isEmpty()) {
                HapticPacket p = pendingHaptics.pollFirst();
                if (freeHaptics.size() < HAPTIC_POOL_SIZE) {
                    freeHaptics.addLast(p);
                }
            }
        }
        if (wasAnnounced) {
            releaseTouches();
            notifyDeviceRemoved();
        }
        if (restore) {
            synchronized (this) {
                if ((writeBusy || subscribingDescriptor != null) && gatt != null) {
                    armWriteWatchdog(writeAttempt);
                }
            }
            if (handler != null) {
                handler.postDelayed(closeLink, CLOSE_FALLBACK_MS);
            }
        }
        final BluetoothGatt targetGatt = g;
        final List<BluetoothGattCharacteristic> disableOnly = localDisableOnly;
        final boolean doRestore = restore;
        Runnable teardownIo = () -> {
            if (targetGatt != null && disableOnly != null) {
                boolean activeGatt;
                synchronized (SteamControllerBleDriver.this) {
                    activeGatt = gatt == targetGatt;
                }
                if (activeGatt) {
                    for (BluetoothGattCharacteristic ch : disableOnly) {
                        try {
                            targetGatt.setCharacteristicNotification(ch, false);
                        } catch (SecurityException | IllegalStateException ignored) {
                        }
                    }
                }
            }
            if (doRestore) {
                flushWrites();
            } else {
                closeLink.run();
            }
        };
        if (handler != null && Looper.myLooper() != handler.getLooper()) {
            handler.post(teardownIo);
        } else {
            teardownIo.run();
        }
    }

    /**
     * Waits up to {@code timeoutMs} for pending teardown GATT writes and {@link BluetoothGatt#close()}
     * to finish when running off the driver's own {@link HandlerThread}.
     */
    public boolean awaitClose(long timeoutMs) {
        if (handlerThread == null || Looper.myLooper() == handlerThread.getLooper()) {
            synchronized (closeMonitor) {
                return !stopped || closeCompleted || !closing;
            }
        }
        long deadlineMs = SystemClock.uptimeMillis() + Math.max(0L, timeoutMs);
        boolean interrupted = false;
        synchronized (closeMonitor) {
            while (stopped && !closeCompleted) {
                long remainingMs = deadlineMs - SystemClock.uptimeMillis();
                if (remainingMs <= 0L) {
                    break;
                }
                try {
                    closeMonitor.wait(remainingMs);
                } catch (InterruptedException e) {
                    interrupted = true;
                }
            }
            boolean done = !stopped || closeCompleted;
            if (interrupted) {
                Thread.currentThread().interrupt();
            }
            return done;
        }
    }

    final Runnable closeLink = new Runnable() {
        @SuppressLint("MissingPermission")
        @Override
        public void run() {
            if (handler != null) {
                handler.removeCallbacks(this);
                handler.removeCallbacks(retryFlush);
                handler.removeCallbacks(staleCccdScrub);
            }
            BluetoothGatt toClose;
            boolean quitThread;
            synchronized (SteamControllerBleDriver.this) {
                toClose = gatt;
                gatt = null;
                closing = false;
                writeBusy = false;
                inFlight = null;
                subscribingDescriptor = null;
                pendingSubscriptions.clear();
                subscribedChars.clear();
                lizardChars.clear();
                vendorNotifyChars.clear();
                writeQueue.clear();
                disarmConnectWatchdog();
                disarmSetupWatchdog();
                disarmFirstReportWatchdog();
                disarmWriteWatchdog();
                cancelReconnectLocked();
                quitThread = stopped && handlerThread != null;
            }
            try {
                if (toClose != null) {
                    toClose.disconnect();
                    toClose.close();
                }
            } catch (SecurityException | IllegalStateException ignored) {
            } finally {
                synchronized (closeMonitor) {
                    closeCompleted = true;
                    closeMonitor.notifyAll();
                }
                if (quitThread) {
                    handlerThread.quitSafely();
                }
            }
        }
    };

    private void armSetupWatchdog(BluetoothGatt armed) {
        disarmSetupWatchdog();
        setupWatchdog = () -> {
            BluetoothGatt g = gatt;
            if (g == armed && g != null && !announced && !stopped) {
                LimeLog.warning("SteamControllerBle: setup timed out; recycling link");
                onLinkLost(g);
            }
        };
        handler.postDelayed(setupWatchdog, SETUP_WATCHDOG_MS);
    }

    private void disarmSetupWatchdog() {
        if (handler != null && setupWatchdog != null) {
            handler.removeCallbacks(setupWatchdog);
        }
    }

    private void armFirstReportWatchdog(BluetoothGatt armed) {
        disarmFirstReportWatchdog();
        if (handler == null) {
            return;
        }
        firstReportWatchdog = () -> onFirstReportTimeout(armed);
        handler.postDelayed(firstReportWatchdog, FIRST_REPORT_WATCHDOG_MS);
    }

    private void disarmFirstReportWatchdog() {
        if (handler != null && firstReportWatchdog != null) {
            handler.removeCallbacks(firstReportWatchdog);
            firstReportWatchdog = null;
        }
    }

    private static final long RECYCLE_RESTORE_TIMEOUT_MS = 300L;

    private void disarmRecycleWatchdog() {
        if (handler != null && recycleWatchdog != null) {
            handler.removeCallbacks(recycleWatchdog);
            recycleWatchdog = null;
        }
    }

    void onFirstReportTimeout(BluetoothGatt armed) {
        BluetoothGattCharacteristic current;
        BluetoothGattCharacteristic alternate = null;
        boolean retry;
        boolean restoreBeforeRecycle = false;
        synchronized (this) {
            if (stopped || closing || recycling || gatt != armed || stateReportReceived) {
                return;
            }
            current = stateChar;
            if (!firstReportRetried && current != null) {
                firstReportRetried = true;
                retry = true;
                if (alternateStateChar != null && !triedAlternateStateChar) {
                    triedAlternateStateChar = true;
                    alternate = alternateStateChar;
                    stateChar = alternate;
                    if (!subscribedChars.contains(alternate)) {
                        subscribedChars.add(alternate);
                    }
                }
                armFirstReportWatchdog(armed);
            } else {
                retry = false;
                if (writeChar != null) {
                    recycling = true;
                    restoreBeforeRecycle = true;
                    writeQueue.clear();
                    writeQueue.add(new Pending(writeChar,
                            new byte[] {SteamController2026Driver.CMD_LOAD_DEFAULT_SETTINGS, 0}, false, false, false));
                    writeQueue.add(new Pending(writeChar,
                            new byte[] {SteamController2026Driver.CMD_SET_DEFAULT_DIGITAL_MAPPINGS, 0}, false, false, false));
                    writeQueue.add(new Pending(writeChar,
                            buildLinkSettingsCommand(false, false), false, false, false));
                    if (handler != null) {
                        disarmRecycleWatchdog();
                        recycleWatchdog = () -> {
                            synchronized (SteamControllerBleDriver.this) {
                                recycleWatchdog = null;
                            }
                            onLinkLost(armed);
                        };
                        handler.postDelayed(recycleWatchdog, RECYCLE_RESTORE_TIMEOUT_MS);
                    }
                }
            }
        }
        if (!retry) {
            LimeLog.warning("SteamControllerBle: no state reports arrived after subscription retry; recycling link");
            if (restoreBeforeRecycle) {
                flushWrites();
                if (handler == null) {
                    onLinkLost(armed);
                }
            } else {
                onLinkLost(armed);
            }
            return;
        }
        LimeLog.warning("SteamControllerBle: no state reports arrived after subscription; retrying CCCD and activation"
                + (alternate != null ? " on alternate 0x" + Long.toHexString(shortUuid(alternate.getUuid())) : ""));
        BluetoothGattDescriptor currentCccd = current.getDescriptor(CCCD);
        if (currentCccd != null) {
            enqueue(Pending.disableCccd(current, currentCccd));
        }
        BluetoothGattCharacteristic target = alternate != null ? alternate : current;
        BluetoothGattDescriptor targetCccd = target.getDescriptor(CCCD);
        if (targetCccd != null) {
            enqueue(Pending.enableCccd(target, targetCccd));
        }
        enqueueWrite(new byte[] {SteamController2026Driver.CMD_CLEAR_DIGITAL_MAPPINGS, 0});
        enqueueWrite(buildLinkSettingsCommand(true, imuActive));
    }

    private void scheduleReconnectLocked() {
        if (handler == null || stopped) {
            return;
        }
        cancelReconnectLocked();
        reconnectTask = () -> {
            synchronized (this) {
                reconnectTask = null;
                if (stopped || gatt != null) {
                    return;
                }
            }
            if (!start()) {
                synchronized (this) {
                    if (!stopped && gatt == null && (everConnected || knownConnected)
                            && reconnectAttempts < MAX_RECONNECT_ATTEMPTS) {
                        reconnectAttempts++;
                        scheduleReconnectLocked();
                    }
                }
            }
        };
        handler.postDelayed(reconnectTask, RECONNECT_DELAY_MS);
    }

    private void cancelReconnectLocked() {
        if (handler != null && reconnectTask != null) {
            handler.removeCallbacks(reconnectTask);
            reconnectTask = null;
        }
    }

    private void armConnectWatchdog(BluetoothGatt armed) {
        disarmConnectWatchdog();
        connectWatchdog = () -> {
            BluetoothGatt g = gatt;
            boolean pending;
            synchronized (this) {
                pending = g == armed && g != null && !linkConnected && !stopped;
            }
            if (pending) {
                LimeLog.warning("SteamControllerBle: connect timed out; recycling link");
                onLinkLost(g);
            }
        };
        handler.postDelayed(connectWatchdog, CONNECT_WATCHDOG_MS);
    }

    private void disarmConnectWatchdog() {
        if (handler != null && connectWatchdog != null) {
            handler.removeCallbacks(connectWatchdog);
        }
    }

    private void armWriteWatchdog(long attempt) {
        disarmWriteWatchdog();
        if (handler == null) {
            return;
        }
        writeWatchdog = () -> {
            BluetoothGatt expired;
            synchronized (this) {
                if ((!writeBusy && subscribingDescriptor == null) || writeAttempt != attempt) {
                    return;
                }
                expired = gatt;
            }
            LimeLog.warning("SteamControllerBle: GATT write timed out; recycling link");
            if (closing) {
                closeLink.run();
            } else if (expired != null) {
                onLinkLost(expired);
            }
        };
        handler.postDelayed(writeWatchdog, WRITE_WATCHDOG_MS);
    }

    private void disarmWriteWatchdog() {
        if (handler != null && writeWatchdog != null) {
            handler.removeCallbacks(writeWatchdog);
        }
    }

    private final Runnable keepAlive = new Runnable() {
        @Override
        public void run() {
            if (stopped || gatt == null || writeChar == null) {
                return;
            }
            enqueueWrite(new byte[] {SteamController2026Driver.CMD_CLEAR_DIGITAL_MAPPINGS, 0});
            enqueueWrite(buildLinkSettingsCommand(true, imuActive));
            handler.postDelayed(this, KEEPALIVE_INTERVAL_MS);
        }
    };

    final Runnable batteryRead = new Runnable() {
        @Override
        public void run() {
            BluetoothGattCharacteristic ch;
            synchronized (SteamControllerBleDriver.this) {
                if (stopped || gatt == null) {
                    return;
                }
                ch = batteryChar;
            }
            if (ch != null) {
                enqueue(Pending.batteryRead(ch));
            }
        }
    };

    /**
     * Disables any stale non-selected vendor-service notify/indicate CCCDs left persisted in bonded
     * NVRAM (for example by pre-7.5.0 builds that subscribed to every notify characteristic in
     * {@link #VALVE_SERVICE}) without delaying {@link #isLinkReady()}.
     */
    final Runnable staleCccdScrub = new Runnable() {
        @Override
        public void run() {
            List<Pending> stale = null;
            synchronized (SteamControllerBleDriver.this) {
                if (stopped || closing || gatt == null) {
                    return;
                }
                List<BluetoothGattCharacteristic> candidates = new ArrayList<>(vendorNotifyChars);
                for (BluetoothGattCharacteristic ch : lizardChars) {
                    if (!candidates.contains(ch)) {
                        candidates.add(ch);
                    }
                }
                for (BluetoothGattCharacteristic ch : candidates) {
                    if (subscribedChars.contains(ch)) {
                        continue;
                    }
                    BluetoothGattDescriptor cccd = ch.getDescriptor(CCCD);
                    if (cccd != null) {
                        if (stale == null) {
                            stale = new ArrayList<>();
                        }
                        stale.add(Pending.disableCccd(ch, cccd));
                    }
                }
            }
            if (stale != null) {
                for (Pending p : stale) {
                    enqueue(p);
                }
            }
        }
    };

    private final Runnable attributeQuery = new Runnable() {
        @Override
        public void run() {
            BluetoothGattCharacteristic ch = writeChar;
            if (stopped || gatt == null || ch == null) {
                return;
            }
            if ((ch.getProperties() & BluetoothGattCharacteristic.PROPERTY_READ) == 0) {
                return;
            }
            synchronized (SteamControllerBleDriver.this) {
                attributeReadsLeft = 4;
                attrReply = null;
                devInfoReply = null;
                unitSerialReply = null;
                boardSerialReply = null;
            }
            enqueueQuery(ch, new byte[] {SteamController2026Driver.CMD_GET_ATTRIBUTES_VALUES, 0});
            enqueueQuery(ch, new byte[] {SteamController2026Driver.CMD_GET_DEVICE_INFO, 1, 0});
            enqueueQuery(ch, buildStringAttributeQuery(SteamController2026Driver.STRING_ATTR_UNIT_SERIAL));
            enqueueQuery(ch, buildStringAttributeQuery(SteamController2026Driver.STRING_ATTR_BOARD_SERIAL));
        }

        private void enqueueQuery(BluetoothGattCharacteristic ch, byte[] cmd) {
            enqueue(new Pending(ch, cmd, false, false, false));
            enqueue(new Pending(ch, cmd, false, false, true));
        }
    };

    private final Runnable retryFlush = this::flushWrites;

    private final Runnable rumbleRefresh = new Runnable() {
        @Override
        public void run() {
            if (stopped || gatt == null || writeChar == null || activeRumbleReport == null) {
                return;
            }
            long now = SystemClock.uptimeMillis();
            if (now >= rumbleDeadlineMs) {
                activeRumbleReport = null;
                enqueueOutput(SteamController2026Driver.buildRumbleReport((short) 0, (short) 0));
                return;
            }
            enqueueOutput(activeRumbleReport);
            long remaining = Math.max(1L, rumbleDeadlineMs - now);
            handler.postDelayed(this, Math.min(RUMBLE_RESEND_MS, remaining));
        }
    };

    final BluetoothGattCallback gattCallback = new BluetoothGattCallback() {
        @SuppressLint("MissingPermission")
        @Override
        public void onConnectionStateChange(BluetoothGatt g, int status, int newState) {
            if (stopped) {
                if (closing && g == gatt && newState == BluetoothProfile.STATE_DISCONNECTED) {
                    LimeLog.info("SteamControllerBle: disconnected while closing (status=" + status + ")");
                    if (handler != null) {
                        handler.post(closeLink);
                    } else {
                        closeLink.run();
                    }
                }
                return;
            }
            boolean stale;
            synchronized (SteamControllerBleDriver.this) {
                if (g != gatt) {
                    if (connecting && gatt == null) {
                        if (newState == BluetoothProfile.STATE_CONNECTED && status == BluetoothGatt.GATT_SUCCESS) {
                            earlyConnected = g;
                        } else {
                            earlyLost = g;
                            if (earlyConnected == g) earlyConnected = null;
                        }
                    }
                    stale = true;
                } else {
                    stale = false;
                }
            }
            if (stale) {
                return;
            }
            if (newState == BluetoothProfile.STATE_CONNECTED) {
                if (status != BluetoothGatt.GATT_SUCCESS) {
                    onLinkLost(g);
                    return;
                }
                onConnected(g);
            } else if (newState == BluetoothProfile.STATE_DISCONNECTED) {
                LimeLog.info("SteamControllerBle: disconnected (status=" + status + ")");
                onLinkLost(g);
            }
        }

        @SuppressLint("MissingPermission")
        @Override
        public void onMtuChanged(BluetoothGatt g, int mtu, int status) {
            boolean retryMtu;
            synchronized (SteamControllerBleDriver.this) {
                if (stopped || g != gatt || !mtuRequested) {
                    return;
                }
                mtuRequested = false;
                retryMtu = mtu < STATE_REPORT_MTU && !mtuRetried;
                if (retryMtu) {
                    mtuRetried = true;
                    mtuRequested = true;
                }
            }
            LimeLog.info("SteamControllerBle: MTU " + mtu);
            if (mtu < STATE_REPORT_MTU) {
                if (retryMtu) {
                    if (!g.requestMtu(DESIRED_MTU)) {
                        onLinkLost(g);
                    }
                } else {
                    LimeLog.warning("SteamControllerBle: MTU " + mtu + " too small for 45-byte state reports");
                    onLinkLost(g);
                }
                return;
            }
            if (!g.discoverServices()) {
                onLinkLost(g);
            }
        }

        @SuppressLint("MissingPermission")
        @Override
        public void onServicesDiscovered(BluetoothGatt g, int status) {
            if (stopped || g != gatt) {
                return;
            }
            BluetoothGattService service = g.getService(VALVE_SERVICE);
            if (status != BluetoothGatt.GATT_SUCCESS || service == null) {
                LimeLog.warning("SteamControllerBle: Valve GATT service not found (status=" + status + ")");
                onLinkLost(g);
                return;
            }
            synchronized (SteamControllerBleDriver.this) {
                pendingSubscriptions.clear();
                subscribedChars.clear();
                lizardChars.clear();
                vendorNotifyChars.clear();
                subscribingDescriptor = null;
                stateSubscribed = false;
                stateReportReceived = false;
                firstReportRetried = false;
                triedAlternateStateChar = false;
                stateChar = null;
                alternateStateChar = null;
                writeChar = null;
                batteryChar = null;
                Arrays.fill(outputChars, null);
                Arrays.fill(outputProbed, false);
                Arrays.fill(outputRetried, false);
                Arrays.fill(outputRefusedMs, 0L);

                BluetoothGattCharacteristic legacyWrite = null;
                BluetoothGattCharacteristic state45 = null;
                BluetoothGattCharacteristic state47 = null;
                ArrayDeque<BluetoothGattCharacteristic> fallbackNotify = new ArrayDeque<>();
                for (BluetoothGattCharacteristic ch : service.getCharacteristics()) {
                    long shortId = shortUuid(ch.getUuid());
                    int props = ch.getProperties();
                    boolean notify = (props & BluetoothGattCharacteristic.PROPERTY_NOTIFY) != 0;
                    boolean indicate = (props & BluetoothGattCharacteristic.PROPERTY_INDICATE) != 0;
                    boolean writable = (props & (BluetoothGattCharacteristic.PROPERTY_WRITE
                            | BluetoothGattCharacteristic.PROPERTY_WRITE_NO_RESPONSE)) != 0;
                    if ((notify || indicate) && ch.getDescriptor(CCCD) != null
                            && !vendorNotifyChars.contains(ch)) {
                        vendorNotifyChars.add(ch);
                    }
                    if (shortId == LIZARD_MOUSE_SHORT || shortId == LIZARD_KEYBOARD_SHORT) {
                        lizardChars.add(ch);
                    } else if (shortId == STATE_47_SHORT && notify) {
                        state47 = ch;
                    } else if (shortId == STATE_45_SHORT && notify) {
                        state45 = ch;
                    } else if (notify && shortId >= NOTIFY_SHORT_LOW && shortId <= NOTIFY_SHORT_HIGH
                            && shortId != BATTERY_SHORT && shortId != PING_SHORT) {
                        fallbackNotify.add(ch);
                    }
                    if (shortId == BATTERY_SHORT) {
                        batteryChar = ch;
                    }
                    if (shortId == FEATURE_SHORT && writable) {
                        writeChar = ch;
                    } else if (writable && shortId >= WRITE_SHORT_LOW && shortId <= WRITE_SHORT_HIGH) {
                        outputChars[(int) (shortId - WRITE_SHORT_LOW)] = ch;
                        if (legacyWrite == null) {
                            legacyWrite = ch;
                        }
                    }
                }
                if (state47 != null) {
                    stateChar = state47;
                    alternateStateChar = state45;
                } else if (state45 != null) {
                    stateChar = state45;
                }
                if (writeChar == null && legacyWrite != null) {
                    writeChar = legacyWrite;
                }
                if (stateChar != null) {
                    pendingSubscriptions.add(stateChar);
                } else {
                    pendingSubscriptions.addAll(fallbackNotify);
                }
                if (batteryChar != null && (batteryChar.getProperties()
                        & BluetoothGattCharacteristic.PROPERTY_NOTIFY) != 0) {
                    pendingSubscriptions.add(batteryChar);
                }
            }

            boolean anyStateSource;
            synchronized (SteamControllerBleDriver.this) {
                anyStateSource = stateChar != null;
                for (BluetoothGattCharacteristic ch : pendingSubscriptions) {
                    anyStateSource |= carriesState(ch);
                }
            }
            if (writeChar == null || !anyStateSource) {
                onLinkLost(g);
                return;
            }
            if (!subscribeNext(g)) {
                onReady(g);
            }
        }

        @Override
        public void onDescriptorWrite(BluetoothGatt g, BluetoothGattDescriptor descriptor, int status) {
            if (g != gatt) {
                return;
            }
            boolean teardownComplete = false;
            boolean drainNext = false;
            boolean wasSetup = false;
            boolean wasQueueDescriptor = false;
            boolean isStopped;
            synchronized (SteamControllerBleDriver.this) {
                if (g != gatt) {
                    return;
                }
                if (subscribingDescriptor == descriptor) {
                    subscribingDescriptor = null;
                    wasSetup = true;
                }
                isStopped = stopped;
                if (isStopped) {
                    if (!closing) {
                        writeBusy = false;
                        return;
                    }
                    if (inFlight != null && inFlight.isDescriptorWrite()) {
                        inFlight = null;
                        writeRejectedSinceMs = -1L;
                        disarmWriteWatchdog();
                        writeBusy = false;
                        teardownComplete = writeQueue.isEmpty();
                        drainNext = !teardownComplete;
                    } else if (wasSetup && !writeBusy) {
                        disarmWriteWatchdog();
                        teardownComplete = writeQueue.isEmpty();
                        drainNext = !teardownComplete;
                    }
                } else if (!wasSetup && inFlight != null && inFlight.isDescriptorWrite()) {
                    inFlight = null;
                    writeRejectedSinceMs = -1L;
                    disarmWriteWatchdog();
                    writeBusy = false;
                    wasQueueDescriptor = true;
                } else if (status == BluetoothGatt.GATT_SUCCESS && descriptor != null
                        && carriesState(descriptor.getCharacteristic())) {
                    stateSubscribed = true;
                }
            }
            if (isStopped) {
                if (status != BluetoothGatt.GATT_SUCCESS) {
                    long shortId = (descriptor != null && descriptor.getCharacteristic() != null)
                            ? shortUuid(descriptor.getCharacteristic().getUuid())
                            : -1L;
                    LimeLog.warning("SteamControllerBle: teardown CCCD write failed for 0x"
                            + Long.toHexString(shortId) + " (status=" + status + ")");
                }
                if (teardownComplete) {
                    if (handler != null) {
                        handler.post(closeLink);
                    } else {
                        closeLink.run();
                    }
                } else if (drainNext) {
                    flushWrites();
                }
                return;
            }
            if (wasQueueDescriptor) {
                if (status != BluetoothGatt.GATT_SUCCESS) {
                    long shortId = (descriptor != null && descriptor.getCharacteristic() != null)
                            ? shortUuid(descriptor.getCharacteristic().getUuid())
                            : -1L;
                    LimeLog.warning("SteamControllerBle: stale CCCD disable failed for 0x"
                            + Long.toHexString(shortId) + " (status=" + status + ")");
                }
                flushWrites();
                return;
            }
            if (!subscribeNext(g)) {
                onReady(g);
            }
        }

        @Override
        public void onCharacteristicWrite(BluetoothGatt g, BluetoothGattCharacteristic ch, int status) {
            if (g != gatt) {
                return;
            }
            Pending failed;
            boolean withResponse;
            boolean wasClosing;
            int index = -1;
            synchronized (SteamControllerBleDriver.this) {
                if (g != gatt) {
                    return;
                }
                if (stopped && !closing) {
                    writeBusy = false;
                    return;
                }
                wasClosing = closing;
                failed = inFlight;
                inFlight = null;
                writeRejectedSinceMs = -1L;
                withResponse = inFlightWithResponse;
                if (failed != null && failed.output) {
                    index = outputCharIndex(failed.id());
                    if (index >= 0 && withResponse && !outputProbed[index]) {
                        outputProbed[index] = true;
                    }
                }
            }
            boolean retryWithoutResponse = false;
            boolean retryLater = false;
            if (status != BluetoothGatt.GATT_SUCCESS && failed != null && !wasClosing) {
                boolean peerRefusal = status > 0 && status < 0x80;
                if (failed.output && peerRefusal && index >= 0) {
                    long now = SystemClock.uptimeMillis();
                    synchronized (SteamControllerBleDriver.this) {
                        if (g != gatt) return;
                        boolean again = outputRetried[index] && now - outputRefusedMs[index] < WRITE_WATCHDOG_MS;
                        if (!again) {
                            outputRetried[index] = true;
                            outputRefusedMs[index] = now;
                            outputProbed[index] = false;
                            retryLater = true;
                        }
                    }
                } else if (withResponse && !peerRefusal
                        && (ch.getProperties() & BluetoothGattCharacteristic.PROPERTY_WRITE_NO_RESPONSE) != 0) {
                    retryWithoutResponse = true;
                }
            }
            boolean drained;
            synchronized (SteamControllerBleDriver.this) {
                if (g != gatt) {
                    return;
                }
                disarmWriteWatchdog();
                writeBusy = false;
                if (retryWithoutResponse || retryLater) {
                    forceNoResponse |= retryWithoutResponse;
                    writeQueue.addFirst(failed);
                }
                drained = closing && writeQueue.isEmpty();
            }
            if (drained) {
                if (handler != null) {
                    handler.post(closeLink);
                } else {
                    closeLink.run();
                }
                return;
            }
            if (retryLater) {
                if (handler != null) {
                    handler.removeCallbacks(retryFlush);
                    handler.postDelayed(retryFlush, WRITE_RETRY_MS);
                }
                return;
            }
            flushWrites();
        }

        @SuppressWarnings("deprecation")
        @Override
        public void onCharacteristicRead(BluetoothGatt g, BluetoothGattCharacteristic ch, int status) {
            handleCharacteristicRead(g, ch, ch.getValue(), status);
        }

        @Override
        public void onCharacteristicRead(BluetoothGatt g, BluetoothGattCharacteristic ch, byte[] value, int status) {
            handleCharacteristicRead(g, ch, value, status);
        }

        @SuppressWarnings("deprecation")
        @Override
        public void onCharacteristicChanged(BluetoothGatt g, BluetoothGattCharacteristic ch) {
            handleCharacteristicChanged(g, ch, ch.getValue());
        }

        @Override
        public void onCharacteristicChanged(BluetoothGatt g, BluetoothGattCharacteristic ch, byte[] value) {
            handleCharacteristicChanged(g, ch, value);
        }
    };

    private void handleCharacteristicRead(BluetoothGatt g, BluetoothGattCharacteristic ch, byte[] value, int status) {
        if (g != gatt) {
            return;
        }
        Pending query = null;
        byte[] readyPacket = null;
        boolean drained = false;
        synchronized (this) {
            if (g != gatt) {
                return;
            }
            if (inFlight != null && inFlight.read && inFlight.ch == ch) {
                query = inFlight;
                inFlight = null;
                writeRejectedSinceMs = -1L;
                disarmWriteWatchdog();
                writeBusy = false;
                if (stopped && !closing) {
                    return;
                }
                if (query.isAttributeRead()) {
                    noteAttributeReplyLocked(query, value, status);
                    readyPacket = finishAttributeReadLocked();
                }
                drained = closing && writeQueue.isEmpty();
            }
        }
        if (query == null) {
            if (!stopped && status == BluetoothGatt.GATT_SUCCESS && shortUuid(ch.getUuid()) == BATTERY_SHORT) {
                handleBatteryPayload(value);
            }
            return;
        }
        if (query.batteryRead) {
            if (!stopped && status == BluetoothGatt.GATT_SUCCESS) {
                handleBatteryPayload(value);
            }
        } else if (readyPacket != null) {
            listener.reportSteamAttributes(getControllerId(), readyPacket);
        }
        if (drained) {
            if (handler != null) {
                handler.post(closeLink);
            } else {
                closeLink.run();
            }
            return;
        }
        flushWrites();
    }

    private void noteAttributeReplyLocked(Pending query, byte[] value, int status) {
        if (status != BluetoothGatt.GATT_SUCCESS || value == null || value.length < 2) {
            return;
        }
        int expectedId = query.id();
        if ((value[0] & 0xFF) != expectedId) {
            return;
        }
        byte[] copy = value.clone();
        if (expectedId == (SteamController2026Driver.CMD_GET_ATTRIBUTES_VALUES & 0xFF)) {
            attrReply = copy;
        } else if (expectedId == (SteamController2026Driver.CMD_GET_DEVICE_INFO & 0xFF)) {
            devInfoReply = copy;
        } else if (expectedId == (SteamController2026Driver.CMD_GET_STRING_ATTRIBUTE & 0xFF) && query.bytes.length >= 3) {
            if (query.bytes[2] == SteamController2026Driver.STRING_ATTR_UNIT_SERIAL) {
                unitSerialReply = copy;
            } else if (query.bytes[2] == SteamController2026Driver.STRING_ATTR_BOARD_SERIAL) {
                boardSerialReply = copy;
            }
        }
    }

    private byte[] finishAttributeReadLocked() {
        if (attributeReadsLeft <= 0 || --attributeReadsLeft > 0) {
            return null;
        }
        if (stopped) {
            return null;
        }
        byte[] pkt = SteamController2026Driver.buildAttributesPacketFromBleReplies(
                (byte) 0, attrReply, devInfoReply, unitSerialReply, boardSerialReply);
        if (!SteamController2026Driver.hasValidAttributes(pkt)) {
            return null;
        }
        cachedAttributes = pkt;
        return pkt.clone();
    }

    private void handleCharacteristicChanged(BluetoothGatt g, BluetoothGattCharacteristic ch, byte[] data) {
        if (stopped || closing || recycling || g != gatt || data == null) {
            return;
        }
        long shortId = shortUuid(ch.getUuid());
        if (shortId == BATTERY_SHORT) {
            handleBatteryPayload(data);
        } else if (shortId == PING_SHORT) {
            // Haptic acknowledgement (report 0x44); ignored.
        } else if (data.length >= SteamController2026Driver.INPUT_PAYLOAD_WIRELESS_SIZE && carriesState(ch)) {
            confirmFirstStateReport(g);
            handleStatePayloadAt(data, shortId == STATE_47_SHORT, SystemClock.elapsedRealtimeNanos());
        } else if (shortReportsLogged < 5) {
            shortReportsLogged++;
            LimeLog.warning("SteamControllerBle: short " + data.length + "-byte report on 0x" + Long.toHexString(shortId));
        }
    }

    /** Decodes one ID-less 45-byte BLE state notification ({@code 0x45} or timestamped {@code 0x47}). */
    void handleStatePayloadAt(byte[] payload, boolean timestamped, long nowNs) {
        if (payload == null || payload.length < SteamController2026Driver.INPUT_PAYLOAD_WIRELESS_SIZE) {
            return;
        }
        handleInputPayload(payload, 0, timestamped, nowNs);
    }

    /** Decodes an ID-less BLE battery payload ({@code [chargeState, percent, ...]}). */
    void handleBatteryPayload(byte[] payload) {
        if (payload == null || payload.length < 2) {
            return;
        }
        handleBatteryPayload(payload, 0);
    }

    @SuppressLint("MissingPermission")
    @SuppressWarnings("deprecation")
    private boolean subscribeNext(BluetoothGatt g) {
        BluetoothGattCharacteristic ch;
        synchronized (this) {
            if (stopped || g != gatt) {
                return true;
            }
            ch = pendingSubscriptions.poll();
        }
        if (ch == null) {
            return false;
        }
        boolean notifyOk;
        try {
            notifyOk = g.setCharacteristicNotification(ch, true);
        } catch (SecurityException | IllegalStateException e) {
            notifyOk = false;
        }
        if (!notifyOk) {
            boolean wasStopped;
            synchronized (this) {
                wasStopped = stopped;
            }
            if (!wasStopped) {
                onLinkLost(g);
            } else {
                flushWrites();
            }
            return true;
        }
        BluetoothGattDescriptor cccd = ch.getDescriptor(CCCD);
        if (cccd == null) {
            synchronized (this) {
                if (stopped || g != gatt) {
                    return true;
                }
                if (!subscribedChars.contains(ch)) {
                    subscribedChars.add(ch);
                }
                if (carriesState(ch)) {
                    stateSubscribed = true;
                }
            }
            return subscribeNext(g);
        }
        synchronized (this) {
            if (stopped || g != gatt) {
                return true;
            }
            subscribingDescriptor = cccd;
            if (!subscribedChars.contains(ch)) {
                subscribedChars.add(ch);
            }
        }
        cccd.setValue(BluetoothGattDescriptor.ENABLE_NOTIFICATION_VALUE);
        boolean writeOk;
        try {
            writeOk = g.writeDescriptor(cccd);
        } catch (SecurityException | IllegalStateException e) {
            writeOk = false;
        }
        if (!writeOk) {
            boolean wasStopped;
            synchronized (this) {
                if (subscribingDescriptor == cccd) {
                    subscribingDescriptor = null;
                }
                wasStopped = stopped;
            }
            if (!wasStopped) {
                onLinkLost(g);
            } else {
                flushWrites();
            }
        }
        return true;
    }

    private boolean carriesState(BluetoothGattCharacteristic ch) {
        BluetoothGattCharacteristic selected = stateChar;
        if (selected != null) {
            return ch == selected;
        }
        long shortId = shortUuid(ch.getUuid());
        return shortId >= NOTIFY_SHORT_LOW && shortId <= NOTIFY_SHORT_HIGH
                && shortId != LIZARD_MOUSE_SHORT && shortId != LIZARD_KEYBOARD_SHORT
                && shortId != BATTERY_SHORT && shortId != PING_SHORT;
    }

    @SuppressLint("MissingPermission")
    private void onConnected(BluetoothGatt g) {
        synchronized (this) {
            if (stopped || g != gatt || linkConnected) {
                return;
            }
            everConnected = true;
            linkConnected = true;
            mtuRetried = false;
            mtuRequested = true;
            disarmConnectWatchdog();
            armSetupWatchdog(g);
        }
        LimeLog.info("SteamControllerBle: connected, negotiating MTU");
        g.requestConnectionPriority(BluetoothGatt.CONNECTION_PRIORITY_HIGH);
        if (!g.requestMtu(DESIRED_MTU)) {
            synchronized (this) {
                if (stopped || g != gatt) {
                    return;
                }
                mtuRequested = false;
            }
            if (!g.discoverServices()) {
                onLinkLost(g);
            }
        }
    }

    private void onReady(BluetoothGatt g) {
        if (stopped || g != gatt) {
            return;
        }
        if (!stateSubscribed) {
            LimeLog.warning("SteamControllerBle: state subscription failed");
            onLinkLost(g);
            return;
        }
        synchronized (this) {
            if (activated || stopped || closing || recycling || g != gatt) {
                return;
            }
            activated = true;
            // Subscribed, but keep linkReady/announced false until the first valid 45-byte state
            // report confirms notifications are actually flowing (nightjar#372).
            if (!stateReportReceived) {
                armFirstReportWatchdog(g);
            }
        }
        enqueueWrite(new byte[] {SteamController2026Driver.CMD_CLEAR_DIGITAL_MAPPINGS, 0});
        enqueueWrite(buildLinkSettingsCommand(true, imuActive));
        if (handler != null) {
            handler.removeCallbacks(staleCccdScrub);
            handler.postDelayed(staleCccdScrub, STALE_CCCD_SCRUB_DELAY_MS);
            if (batteryChar != null) {
                handler.removeCallbacks(batteryRead);
                handler.postDelayed(batteryRead, BATTERY_READ_DELAY_MS);
            }
            handler.removeCallbacks(attributeQuery);
            handler.postDelayed(attributeQuery, ATTRIBUTE_QUERY_DELAY_MS);
            handler.removeCallbacks(keepAlive);
            handler.postDelayed(keepAlive, KEEPALIVE_INTERVAL_MS);
        }
    }

    private void confirmFirstStateReport(BluetoothGatt g) {
        boolean announceNow = false;
        synchronized (this) {
            if (stopped || closing || g != gatt || stateReportReceived) {
                return;
            }
            stateReportReceived = true;
            linkReady = true;
            reconnectAttempts = 0;
            disarmSetupWatchdog();
            disarmFirstReportWatchdog();
            if (!announced) {
                announced = true;
                announceNow = true;
                // A level read before the pad was announced reached nobody: read it again.
                if (handler != null && batteryChar != null) {
                    handler.removeCallbacks(batteryRead);
                    handler.postDelayed(batteryRead, BATTERY_READ_DELAY_MS);
                }
            }
        }
        if (announceNow) {
            forgetTouches();
            // The host made a new pad, so it needs the level even when it has not changed.
            resetBatteryState();
            LimeLog.info("SteamControllerBle: ready, reporting as LI_CTYPE_STEAM");
            notifyDeviceAdded();
        }
    }

    @SuppressLint("MissingPermission")
    private void onLinkLost(BluetoothGatt g) {
        boolean wasAnnounced;
        boolean delegateClose = false;
        synchronized (this) {
            if (g == null || g != gatt) {
                return;
            }
            if (stopped) {
                delegateClose = true;
            } else {
                gatt = null;
            }
            linkConnected = false;
            mtuRequested = false;
            earlyLost = null;
            earlyConnected = null;
            disarmConnectWatchdog();
            disarmSetupWatchdog();
            disarmFirstReportWatchdog();
            disarmRecycleWatchdog();
            disarmWriteWatchdog();
            cancelReconnectLocked();
            if (handler != null) {
                handler.removeCallbacks(keepAlive);
                handler.removeCallbacks(rumbleRefresh);
                handler.removeCallbacks(retryFlush);
                handler.removeCallbacks(staleCccdScrub);
                handler.removeCallbacks(batteryRead);
                handler.removeCallbacks(attributeQuery);
            }
            attributeReadsLeft = 0;
            cachedAttributes = null;
            writeQueue.clear();
            writeBusy = false;
            writeRejectedSinceMs = -1L;
            writeChar = null;
            batteryChar = null;
            stateChar = null;
            alternateStateChar = null;
            pendingSubscriptions.clear();
            subscribedChars.clear();
            lizardChars.clear();
            vendorNotifyChars.clear();
            subscribingDescriptor = null;
            stateSubscribed = false;
            activated = false;
            stateReportReceived = false;
            firstReportRetried = false;
            triedAlternateStateChar = false;
            recycling = false;
            Arrays.fill(outputChars, null);
            Arrays.fill(outputProbed, false);
            Arrays.fill(outputRetried, false);
            Arrays.fill(outputRefusedMs, 0L);
            activeRumbleReport = null;
            shortReportsLogged = 0;
            forceNoResponse = false;
            inFlight = null;
            wasAnnounced = announced;
            announced = false;
            linkReady = false;
        }
        synchronized (hapticLock) {
            hapticDrainPosted = false;
            while (!pendingHaptics.isEmpty()) {
                HapticPacket p = pendingHaptics.pollFirst();
                if (freeHaptics.size() < HAPTIC_POOL_SIZE) {
                    freeHaptics.addLast(p);
                }
            }
        }
        if (wasAnnounced) {
            releaseTouches();
            notifyDeviceRemoved();
        }
        if (delegateClose) {
            closeLink.run();
            return;
        }
        try {
            g.close();
        } catch (SecurityException | IllegalStateException ignored) {
        }
        boolean shouldWaitForAcl;
        synchronized (this) {
            shouldWaitForAcl = !stopped && !everConnected && !knownConnected;
            if (!stopped && !shouldWaitForAcl && handler != null && reconnectAttempts < MAX_RECONNECT_ATTEMPTS) {
                reconnectAttempts++;
                scheduleReconnectLocked();
            }
        }
        if (shouldWaitForAcl) {
            LimeLog.info("SteamControllerBle: " + getAddress() + " unreachable; waiting for ACL connect");
        }
    }

    private synchronized BluetoothGattCharacteristic outputChar(int reportId) {
        int index = outputCharIndex(reportId);
        return index >= 0 ? outputChars[index] : null;
    }

    void enqueueWrite(byte[] cmd) {
        BluetoothGattCharacteristic ch = writeChar;
        if (ch != null) {
            enqueue(new Pending(ch, cmd, false, false, false));
        }
    }

    private boolean enqueueOutput(byte[] report) {
        if (report == null || report.length == 0) {
            return false;
        }
        BluetoothGattCharacteristic ch = outputChar(report[0] & 0xFF);
        if (ch == null) {
            return false;
        }
        enqueue(new Pending(ch, report, true, false, false));
        return true;
    }

    private void enqueue(Pending p) {
        byte[] readyPacket = null;
        synchronized (this) {
            if (closing || recycling || stopped || gatt == null || writeChar == null) {
                return;
            }
            int stop = stopKey(p.bytes, p.output);
            if (stop >= 0) {
                writeQueue.removeIf(q -> stopKey(q.bytes, q.output) == stop);
            } else if (p.output && p.id() == (SteamController2026Driver.HAPTIC_RUMBLE_ID & 0xFF)) {
                writeQueue.removeIf(q -> q.output && q.id() == (SteamController2026Driver.HAPTIC_RUMBLE_ID & 0xFF));
            } else if (p.batteryRead) {
                writeQueue.removeIf(q -> q.batteryRead);
            }
            if (!p.output && !p.hostSettings && !p.read && !p.isDescriptorWrite() && p.bytes.length > 0) {
                if (p.bytes[0] == SteamController2026Driver.CMD_SET_SETTINGS_VALUES) {
                    writeQueue.removeIf(q -> !q.output && !q.hostSettings && !q.read && !q.isDescriptorWrite()
                            && q.bytes.length > 0
                            && q.bytes[0] == SteamController2026Driver.CMD_SET_SETTINGS_VALUES);
                } else if (p.bytes[0] == SteamController2026Driver.CMD_CLEAR_DIGITAL_MAPPINGS) {
                    for (Pending q : writeQueue) {
                        if (!q.output && !q.hostSettings && !q.read && !q.isDescriptorWrite()
                                && q.bytes.length > 0
                                && q.bytes[0] == SteamController2026Driver.CMD_CLEAR_DIGITAL_MAPPINGS) {
                            return;
                        }
                    }
                }
            }
            if (p.hostSettings) {
                int count = 0;
                Pending oldest = null;
                for (Pending q : writeQueue) {
                    if (q.hostSettings) {
                        if (oldest == null) oldest = q;
                        count++;
                    }
                }
                if (count >= MAX_PENDING_HOST_SETTINGS && oldest != null) {
                    writeQueue.remove(oldest);
                }
            }
            if (writeQueue.size() >= MAX_PENDING_WRITES) {
                Pending victim = null;
                for (Pending q : writeQueue) {
                    if (!q.hostSettings && !q.isDescriptorWrite() && stopKey(q.bytes, q.output) < 0) {
                        victim = q;
                        break;
                    }
                }
                if (victim != null) {
                    writeQueue.remove(victim);
                    if (victim.isAttributeRead()) {
                        readyPacket = finishAttributeReadLocked();
                    }
                } else {
                    if (p.isAttributeRead()) {
                        readyPacket = finishAttributeReadLocked();
                    }
                    p = null;
                }
            }
            if (p != null) {
                writeQueue.add(p);
            }
        }
        if (readyPacket != null) {
            listener.reportSteamAttributes(getControllerId(), readyPacket);
        }
        flushWrites();
    }

    @SuppressLint("MissingPermission")
    @SuppressWarnings("deprecation")
    private void flushWrites() {
        while (true) {
            BluetoothGatt g;
            Pending p;
            byte[] value;
            boolean noResponse;
            boolean wasClosing;
            long attempt;
            boolean finishClose = false;
            boolean finishRecycle = false;
            synchronized (this) {
                g = gatt;
                if (writeBusy || subscribingDescriptor != null || g == null || (stopped && !closing)) {
                    return;
                }
                p = writeQueue.poll();
                if (p == null) {
                    finishClose = closing;
                    finishRecycle = !closing && recycling;
                    if (!finishClose && !finishRecycle) {
                        return;
                    }
                    value = null;
                    noResponse = false;
                    wasClosing = closing || recycling;
                    attempt = 0L;
                } else {
                    writeBusy = true;
                    attempt = ++writeAttempt;
                    wasClosing = closing || recycling;
                    boolean probe = false;
                    if (p.isDescriptorWrite()) {
                        value = p.bytes;
                    } else if (p.read) {
                        value = null;
                    } else if (p.output) {
                        int index = outputCharIndex(p.id());
                        value = stripOutputReportId(p.bytes);
                        probe = index >= 0 && !outputProbed[index]
                                && (p.ch.getProperties() & BluetoothGattCharacteristic.PROPERTY_WRITE) != 0;
                    } else {
                        value = p.bytes;
                    }
                    // Teardown writes always require ATT Write Response (WRITE_TYPE_DEFAULT) so closeLink
                    // never disconnects while restore commands are still sitting in Android's local TX queue.
                    noResponse = !wasClosing && !p.read && !p.isDescriptorWrite()
                            && (p.output || forceNoResponse) && !probe
                            && (p.ch.getProperties() & BluetoothGattCharacteristic.PROPERTY_WRITE_NO_RESPONSE) != 0;
                    inFlight = p;
                    inFlightWithResponse = !noResponse;
                }
            }
            if (finishClose) {
                if (handler != null) {
                    handler.post(closeLink);
                } else {
                    closeLink.run();
                }
                return;
            }
            if (finishRecycle) {
                onLinkLost(g);
                return;
            }
            boolean accepted = false;
            try {
                if (p.isDescriptorWrite()) {
                    boolean enable = Arrays.equals(value, BluetoothGattDescriptor.ENABLE_NOTIFICATION_VALUE);
                    try {
                        g.setCharacteristicNotification(p.ch, enable);
                    } catch (SecurityException | IllegalStateException ignored) {
                    }
                    p.descriptor.setValue(value);
                    accepted = g.writeDescriptor(p.descriptor);
                } else if (p.read) {
                    accepted = g.readCharacteristic(p.ch);
                } else {
                    p.ch.setWriteType(noResponse
                            ? BluetoothGattCharacteristic.WRITE_TYPE_NO_RESPONSE
                            : BluetoothGattCharacteristic.WRITE_TYPE_DEFAULT);
                    p.ch.setValue(value);
                    accepted = g.writeCharacteristic(p.ch);
                }
            } catch (SecurityException | IllegalStateException ignored) {
            }
            if (accepted) {
                synchronized (this) {
                    if (g != gatt || writeAttempt != attempt || inFlight != p) {
                        return;
                    }
                    writeRejectedSinceMs = -1L;
                    armWriteWatchdog(attempt);
                }
                return;
            }
            boolean expired = false;
            boolean skipped = false;
            boolean boundedRetry = false;
            boolean droppedPreClose = false;
            boolean teardownComplete = false;
            synchronized (this) {
                if (g != gatt || writeAttempt != attempt || inFlight != p || (stopped && !closing)) {
                    return;
                }
                inFlight = null;
                writeBusy = false;
                if (closing && !wasClosing) {
                    // stop() replaced writeQueue with teardown ops while this pre-stop op failed
                    // synchronously; drop it instead of re-queueing ahead of teardown.
                    droppedPreClose = true;
                    writeRejectedSinceMs = -1L;
                    teardownComplete = writeQueue.isEmpty();
                } else if (closing || p.isDescriptorWrite()) {
                    if (p.closingRetries < MAX_CLOSING_RETRIES) {
                        p.closingRetries++;
                        writeQueue.addFirst(p);
                        boundedRetry = true;
                    } else {
                        skipped = true;
                        writeRejectedSinceMs = -1L;
                        teardownComplete = closing && writeQueue.isEmpty();
                    }
                } else {
                    long now = SystemClock.uptimeMillis();
                    if (writeRejectedSinceMs < 0L) writeRejectedSinceMs = now;
                    expired = now - writeRejectedSinceMs >= WRITE_WATCHDOG_MS;
                    writeQueue.addFirst(p);
                }
            }
            if (handler != null) {
                handler.removeCallbacks(retryFlush);
            }
            if (droppedPreClose) {
                if (teardownComplete) {
                    if (handler != null) {
                        handler.post(closeLink);
                    } else {
                        closeLink.run();
                    }
                    return;
                }
                continue;
            }
            if (skipped) {
                if (p.isDescriptorWrite()) {
                    LimeLog.warning("SteamControllerBle: skipping rejected CCCD write for 0x"
                            + Long.toHexString(shortUuid(p.ch.getUuid()))
                            + " after " + MAX_CLOSING_RETRIES + " retries");
                } else {
                    LimeLog.warning("SteamControllerBle: skipping rejected teardown op 0x"
                            + Integer.toHexString(p.id()) + " on 0x"
                            + Long.toHexString(shortUuid(p.ch.getUuid()))
                            + " after " + MAX_CLOSING_RETRIES + " retries");
                }
                if (teardownComplete) {
                    if (handler != null) {
                        handler.post(closeLink);
                    } else {
                        closeLink.run();
                    }
                    return;
                }
                continue;
            }
            if (boundedRetry) {
                if (handler != null) {
                    handler.postDelayed(retryFlush, WRITE_RETRY_MS);
                    return;
                }
                continue;
            }
            if (expired) {
                onLinkLost(g);
            } else if (handler != null) {
                handler.postDelayed(retryFlush, WRITE_RETRY_MS);
            }
            return;
        }
    }

    @Override
    public void steamHaptic(byte[] report) {
        if (stopped || handler == null || report == null || report.length == 0) {
            return;
        }
        int expected = SteamController2026Driver.hapticReportSize(report[0]);
        if (expected == 0 || report.length != expected || report.length > SteamController2026Driver.FEATURE_REPORT_SIZE) {
            return;
        }
        steamHapticActive = true;
        boolean shouldPost = false;
        synchronized (hapticLock) {
            if (stopped) {
                return;
            }
            HapticPacket slot = pendingHaptics.size() >= MAX_PENDING_WRITES
                    ? pendingHaptics.pollFirst()
                    : freeHaptics.pollFirst();
            if (slot == null) {
                slot = new HapticPacket();
            }
            System.arraycopy(report, 0, slot.data, 0, report.length);
            slot.len = report.length;
            pendingHaptics.addLast(slot);
            if (!hapticDrainPosted) {
                hapticDrainPosted = true;
                shouldPost = true;
            }
        }
        if (shouldPost) {
            handler.post(drainHapticsRunnable);
        }
    }

    private void drainHapticsOnHandler() {
        while (true) {
            byte[] copy = null;
            synchronized (hapticLock) {
                if (stopped) {
                    hapticDrainPosted = false;
                    while (!pendingHaptics.isEmpty()) {
                        HapticPacket p = pendingHaptics.pollFirst();
                        if (freeHaptics.size() < HAPTIC_POOL_SIZE) {
                            freeHaptics.addLast(p);
                        }
                    }
                    return;
                }
                HapticPacket next = pendingHaptics.pollFirst();
                if (next == null) {
                    hapticDrainPosted = false;
                    return;
                }
                copy = Arrays.copyOf(next.data, next.len);
                if (freeHaptics.size() < HAPTIC_POOL_SIZE) {
                    freeHaptics.addLast(next);
                }
            }
            if (stopped || gatt == null || writeChar == null) {
                continue;
            }
            if (activeRumbleReport != null && ordinaryRumble) {
                // Steam haptics take over from an ordinary rumble. Its zero would be ignored from
                // here on, so nothing else would stop it.
                handler.removeCallbacks(rumbleRefresh);
                activeRumbleReport = null;
                enqueueOutput(SteamController2026Driver.buildRumbleReport((short) 0, (short) 0));
            }
            if (copy[0] == SteamController2026Driver.HAPTIC_RUMBLE_ID) {
                handler.removeCallbacks(rumbleRefresh);
                if (stopKey(copy, true) >= 0) {
                    activeRumbleReport = null;
                    enqueueOutput(copy);
                } else {
                    activeRumbleReport = copy;
                    ordinaryRumble = false;
                    rumbleDeadlineMs = SystemClock.uptimeMillis() + RUMBLE_HOLD_MS;
                    rumbleRefresh.run();
                }
                continue;
            }
            enqueueOutput(copy);
        }
    }

    @Override
    public void steamSettings(byte command, byte[] triples) {
        if (stopped || handler == null) {
            return;
        }
        final byte[] copy = triples == null ? new byte[0] : triples.clone();
        handler.post(() -> {
            if (stopped || gatt == null || writeChar == null) {
                return;
            }
            if (command == SteamController2026Driver.CMD_LOAD_DEFAULT_SETTINGS) {
                enqueue(new Pending(writeChar,
                        new byte[] {SteamController2026Driver.CMD_LOAD_DEFAULT_SETTINGS, 0}, false, true, false));
                enqueue(new Pending(writeChar, buildLinkSettingsCommand(true, imuActive), false, true, false));
                return;
            }
            if (command != SteamController2026Driver.CMD_SET_SETTINGS_VALUES) {
                return;
            }
            byte[] filtered = SteamController2026Driver.filterHostSettingsTriples(copy);
            if (filtered.length == 0) {
                return;
            }
            byte[] cmd = new byte[2 + filtered.length];
            cmd[0] = SteamController2026Driver.CMD_SET_SETTINGS_VALUES;
            cmd[1] = (byte) filtered.length;
            System.arraycopy(filtered, 0, cmd, 2, filtered.length);
            enqueue(new Pending(writeChar, cmd, false, true, false));
        });
    }

    @Override
    public void setMotionEventState(byte motionType, short reportRateHz) {
        int rate = motionAllowed ? (reportRateHz & 0xFFFF) : 0;
        Boolean wantImu = updateMotionState(motionType, rate);
        if (wantImu != null && handler != null && !stopped) {
            handler.post(() -> enqueueWrite(buildLinkSettingsCommand(true, imuActive)));
        }
    }

    @Override
    public void rumble(short lowFreqMotor, short highFreqMotor) {
        if (stopped || steamHapticActive || handler == null) {
            return;
        }
        handler.post(() -> {
            if (stopped || steamHapticActive || gatt == null || writeChar == null) {
                return;
            }
            handler.removeCallbacks(rumbleRefresh);
            if (lowFreqMotor == 0 && highFreqMotor == 0) {
                if (activeRumbleReport != null) {
                    activeRumbleReport = null;
                    enqueueOutput(SteamController2026Driver.buildRumbleReport((short) 0, (short) 0));
                }
                return;
            }
            activeRumbleReport = SteamController2026Driver.buildRumbleReport(lowFreqMotor, highFreqMotor);
            ordinaryRumble = true;
            // Hosts send ordinary rumble only when it changes, so it lasts until they send zero, or
            // to the limit when they fall silent.
            rumbleDeadlineMs = SystemClock.uptimeMillis() + SteamController2026Driver.RUMBLE_LIMIT_MS;
            rumbleRefresh.run();
        });
    }
}

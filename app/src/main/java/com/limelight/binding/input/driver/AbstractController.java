package com.limelight.binding.input.driver;

import android.os.Process;

import java.util.ArrayList;
import java.util.HashMap;
import java.util.List;
import java.util.Map;
import java.util.concurrent.LinkedBlockingQueue;
import java.util.concurrent.ThreadPoolExecutor;
import java.util.concurrent.TimeUnit;

/**
 * Base class for userspace USB controller drivers managing per-device USB worker serialization
 * and controller input/output capabilities.
 */
public abstract class AbstractController {
    // USB transfers can block for seconds when a pad fails. Each USB device's start and release
    // run in order on that device's own worker, never on the caller's (often the main) thread,
    // so a new driver for the same device starts only after the previous one let it go.
    private static final Map<String, ThreadPoolExecutor> usbWorkers = new HashMap<>();
    // One latch per driver that has claimed the device; a wireless puck has a driver per interface.
    private static final Map<String, List<java.util.concurrent.CountDownLatch>> pendingReleases = new HashMap<>();
    private final ThreadPoolExecutor usbWork;

    private final int deviceId;
    private final int vendorId;
    private final int productId;

    protected final UsbDriverListener listener;

    protected int buttonFlags, supportedButtonFlags;
    protected float leftTrigger, rightTrigger;
    protected float rightStickX, rightStickY;
    protected float leftStickX, leftStickY;
    protected short capabilities;
    protected byte type;

    public int getControllerId() {
        return deviceId;
    }

    public int getVendorId() {
        return vendorId;
    }

    public int getProductId() {
        return productId;
    }

    public int getSupportedButtonFlags() {
        return supportedButtonFlags;
    }

    public short getCapabilities() {
        return capabilities;
    }

    public byte getType() {
        return type;
    }

    protected void setButtonFlag(int buttonFlag, int data) {
        if (data != 0) {
            buttonFlags |= buttonFlag;
        }
        else {
            buttonFlags &= ~buttonFlag;
        }
    }

    protected void reportInput() {
        listener.reportControllerState(deviceId, buttonFlags, leftStickX, leftStickY,
                rightStickX, rightStickY, leftTrigger, rightTrigger);
    }

    // start() may block on USB transfers; the USB service runs it on the device's worker.
    public abstract boolean start();
    // Safe on any thread: stops input at once and leaves blocking USB work to the device's worker.
    public abstract void stop();

    public AbstractController(int deviceId, UsbDriverListener listener, int vendorId, int productId) {
        this(deviceId, listener, vendorId, productId, null);
    }

    protected AbstractController(int deviceId, UsbDriverListener listener, int vendorId, int productId,
                                 String usbDeviceName) {
        this.deviceId = deviceId;
        this.listener = listener;
        this.vendorId = vendorId;
        this.productId = productId;
        this.usbWork = usbDeviceName == null ? newUsbWorker() : usbWorkerFor(usbDeviceName);
    }

    /**
     * A thread that reads or writes this controller's reports. Input runs ahead of background work, as the motion
     * sensors' thread does, and behind the decoder's.
     */
    static Thread reportThread(Runnable work, String name) {
        return new Thread(() -> {
            Process.setThreadPriority(Process.THREAD_PRIORITY_DISPLAY);
            work.run();
        }, name);
    }

    private static ThreadPoolExecutor newUsbWorker() {
        // No thread exists until there is work, and an idle one ends after a second.
        ThreadPoolExecutor worker = new ThreadPoolExecutor(1, 1, 1, TimeUnit.SECONDS,
                new LinkedBlockingQueue<>(), work -> new Thread(work, "USB controller"));
        worker.allowCoreThreadTimeOut(true);
        return worker;
    }

    private static synchronized ThreadPoolExecutor usbWorkerFor(String usbDeviceName) {
        usbWorkers.entrySet().removeIf(entry ->
                !entry.getKey().equals(usbDeviceName)
                        && entry.getValue().getActiveCount() == 0
                        && entry.getValue().getQueue().isEmpty());
        return usbWorkers.computeIfAbsent(usbDeviceName, name -> newUsbWorker());
    }

    protected final void registerPendingRelease(String usbDeviceName, java.util.concurrent.CountDownLatch latch) {
        if (usbDeviceName == null || latch == null) return;
        synchronized (AbstractController.class) {
            pendingReleases.computeIfAbsent(usbDeviceName, name -> new ArrayList<>()).add(latch);
        }
    }

    protected final void clearPendingRelease(String usbDeviceName, java.util.concurrent.CountDownLatch latch) {
        if (usbDeviceName == null) return;
        synchronized (AbstractController.class) {
            List<java.util.concurrent.CountDownLatch> latches = pendingReleases.get(usbDeviceName);
            if (latches != null && latches.remove(latch) && latches.isEmpty()) {
                pendingReleases.remove(usbDeviceName);
            }
        }
    }

    /**
     * Runs {@code work} on the worker of {@code usbDeviceName}, so behind what a driver still does there and before what the
     * next one starts, and waits for it on a background thread. False if it failed or didn't end in time.
     */
    static boolean runOnUsbWorkerOf(String usbDeviceName, Runnable work, long timeoutMs) throws InterruptedException {
        try {
            usbWorkerFor(usbDeviceName).submit(work).get(timeoutMs, TimeUnit.MILLISECONDS);
            return true;
        } catch (java.util.concurrent.ExecutionException | java.util.concurrent.TimeoutException e) {
            com.limelight.LimeLog.warning("USB work on a controller failed: " + e);
            return false;
        }
    }

    /** Waits boundedly on a background thread for any queued USB stop/release work on {@code usbDeviceName}. */
    static boolean awaitUsbWorker(String usbDeviceName, long timeoutMs) {
        if (usbDeviceName == null) return true;
        long deadlineNs = System.nanoTime() + TimeUnit.MILLISECONDS.toNanos(Math.max(0L, timeoutMs));
        ThreadPoolExecutor worker;
        synchronized (AbstractController.class) {
            worker = usbWorkers.get(usbDeviceName);
        }
        if (worker != null) {
            try {
                worker.submit(() -> { }).get(Math.max(0L, timeoutMs), TimeUnit.MILLISECONDS);
            } catch (InterruptedException e) {
                Thread.currentThread().interrupt();
                return false;
            } catch (java.util.concurrent.ExecutionException
                    | java.util.concurrent.TimeoutException
                    | java.util.concurrent.RejectedExecutionException e) {
                return false;
            }
        }
        List<java.util.concurrent.CountDownLatch> latches;
        synchronized (AbstractController.class) {
            latches = new ArrayList<>(pendingReleases.getOrDefault(usbDeviceName, new ArrayList<>()));
        }
        for (java.util.concurrent.CountDownLatch latch : latches) {
            long remainingNs = deadlineNs - System.nanoTime();
            try {
                if (!latch.await(Math.max(0L, remainingNs), TimeUnit.NANOSECONDS)) {
                    return false;
                }
            } catch (InterruptedException e) {
                Thread.currentThread().interrupt();
                return false;
            }
        }
        return true;
    }

    protected final void runOnUsbWorker(Runnable work) {
        usbWork.execute(work);
    }

    // Starts the pad off the caller's thread. A stop() requested meanwhile runs after this start.
    final void startOnUsbWorker(Runnable onFailure) {
        runOnUsbWorker(() -> {
            if (!start()) {
                stop();
                // Queue onFailure behind any stop/release work queued by stop() so interface
                // release and connection close finish before reporting failure or unplug.
                runOnUsbWorker(onFailure);
            }
        });
    }

    public abstract void rumble(short lowFreqMotor, short highFreqMotor);

    public abstract void rumbleTriggers(short leftTrigger, short rightTrigger);

    public static final int AUDIO_CONTROL = DualSenseAudioPacket.CONTROL;

    /** Drop buffered sound and effects without releasing the device or changing its microphone negotiation. */
    public void discardGameOutput() {}

    public void controllerHaptics(int sequence, byte[] pcm) {}
    /** Whether the controller has a speaker this driver can play sound on. */
    public boolean playsSpeaker() { return false; }
    public void controllerAudio(int kind, byte[] payload) {}
    public void bindAudio(com.limelight.nvstream.NvConnection connection, int number) {}
    public void setHeadphoneBufferMs(int bufferMs) {}
    public boolean headphoneAudio(short[] samples, int length, float volume) { return false; }

    /** Fast non-blocking check for whether USB controller headphone audio is currently routed. */
    public boolean isHeadphoneAudioActive() { return false; }

    public void setAdaptiveTriggers(byte eventFlags, byte typeLeft, byte typeRight, byte[] left, byte[] right) {}

    public void setLed(byte r, byte g, byte b) {}

    public void setPlayerNumber(int playerNumber) {}

    public void setMotionEventState(byte motionType, short reportRateHz) {}

    public void steamHaptic(byte[] report) {}

    /** Whether this driver natively replays raw Steam Controller {@code 0x5504} haptic reports. */
    public boolean supportsNativeSteamHaptic() { return false; }

    public void steamSettings(byte command, byte[] triples) {}

    public byte[] readSteamAttributesPacket(byte controllerNumber) { return null; }

    protected void notifyDeviceRemoved() {
        listener.deviceRemoved(this);
    }

    protected void notifyDeviceAdded() {
        listener.deviceAdded(this);
    }
}

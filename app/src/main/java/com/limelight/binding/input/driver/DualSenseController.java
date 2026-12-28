package com.limelight.binding.input.driver;

import android.hardware.usb.UsbConstants;
import android.hardware.usb.UsbDevice;
import android.hardware.usb.UsbDeviceConnection;
import android.hardware.usb.UsbEndpoint;
import android.hardware.usb.UsbInterface;
import android.hardware.usb.UsbManager;
import android.os.SystemClock;

import com.limelight.LimeLog;
import com.limelight.nvstream.jni.MoonBridge;
import com.limelight.nvstream.input.ControllerPacket;

/**
 * Userspace USB HID driver for PlayStation DualSense and DualSense Edge controllers. Supports
 * input, touchpad, IMU motion, adaptive triggers, LEDs, waveform haptics, and controller audio.
 */
public class DualSenseController extends AbstractController {
    private final UsbDevice device;
    private final UsbDeviceConnection connection;
    private final boolean edge;
    private final UsbManager waveformUsbManager;
    private volatile DualSenseHaptics haptics;
    private volatile boolean waveformOpenFinished;
    private final DualSenseReport.Calibration calibration = new DualSenseReport.Calibration();
    private DualSenseReport.Input input = new DualSenseReport.Input();
    private DualSenseReport.Input previous = new DualSenseReport.Input();
    private DualSenseReport.Output output;
    // Guards output and the pending output below. USB writes run on the output thread, outside it.
    private final Object outputLock = new Object();
    private boolean rumblePending, ledPending, playerPending, waveformPending, audioPending, speakerPending;
    private short rumbleLow, rumbleHigh;
    private byte ledRed, ledGreen, ledBlue;
    private int playerNumber;
    private boolean waveformEnabled, audioHeadphones, audioMuted;
    private int triggerSides;
    private byte triggerTypeLeft, triggerTypeRight;
    private final byte[] triggerLeft = new byte[DualSenseReport.EFFECT_SIZE];
    private final byte[] triggerRight = new byte[DualSenseReport.EFFECT_SIZE];
    private UsbInterface hidInterface;
    private UsbEndpoint inEndpoint, outEndpoint;
    private volatile Thread inputThread, outputThread;
    private volatile boolean stopped;
    private boolean batteryReported;
    private boolean waveformReported, triggersReported;
    private volatile java.util.function.Consumer<Boolean> waveformActivityListener;
    private volatile Runnable waveformUiListener;
    private volatile com.limelight.nvstream.NvConnection audioConnection;
    private volatile boolean audioNegotiated, microphoneAccepted, headphonesConnected, hostMicMuted;
    private volatile boolean headphoneAudioActive;
    private volatile int headphoneBufferMs;
    private volatile Object microphoneOwner;
    // A host that sends only speaker PCM (0x5602) and no controller audio state (0x5535), or null.
    private volatile com.limelight.nvstream.NvConnection speakerConnection;
    private volatile int speakerNumber;
    private volatile boolean speakerStarted;
    // Whether the stream's sound is silenced on this device, for whatever reason.
    private static volatile boolean streamMuted;
    private final java.util.ArrayDeque<byte[]> audioControls = new java.util.ArrayDeque<>();
    private int audioNumber, micSequence;
    private volatile int lastAudioFlags = -1;
    private long audioStatusAt, lastAudioPollAt;
    private boolean lastPolledHeadphones;
    private long accelIntervalNs, gyroIntervalNs, lastAccelNs, lastGyroNs;

    public DualSenseController(UsbDevice device, UsbDeviceConnection connection, int deviceId, UsbDriverListener listener, UsbManager waveformUsbManager) {
        super(deviceId, listener, device.getVendorId(), device.getProductId(), device.getDeviceName());
        this.device = device;
        this.waveformUsbManager = waveformUsbManager;
        this.connection = connection;
        edge = device.getProductId() == 0x0DF2;
        type = MoonBridge.LI_CTYPE_PS;
        capabilities = MoonBridge.LI_CCAP_ANALOG_TRIGGERS | MoonBridge.LI_CCAP_RUMBLE |
                MoonBridge.LI_CCAP_TOUCHPAD | MoonBridge.LI_CCAP_ACCEL | MoonBridge.LI_CCAP_GYRO |
                MoonBridge.LI_CCAP_RGB_LED | MoonBridge.LI_CCAP_BATTERY_STATE;
        supportedButtonFlags = DualSenseReport.BUTTONS | (edge ? DualSenseReport.EDGE_BUTTONS : 0);
    }

    private static UsbInterface findHidInterface(UsbDevice device) {
        for (int i = 0; i < device.getInterfaceCount(); i++) {
            UsbInterface iface = device.getInterface(i);
            if (iface.getInterfaceClass() != UsbConstants.USB_CLASS_HID) {
                continue;
            }
            boolean input = false, output = false;
            for (int j = 0; j < iface.getEndpointCount(); j++) {
                UsbEndpoint endpoint = iface.getEndpoint(j);
                if (endpoint.getType() == UsbConstants.USB_ENDPOINT_XFER_INT) {
                    input |= endpoint.getDirection() == UsbConstants.USB_DIR_IN &&
                            endpoint.getMaxPacketSize() >= DualSenseReport.INPUT_SIZE;
                    output |= endpoint.getDirection() == UsbConstants.USB_DIR_OUT;
                }
            }
            if (input && output) {
                return iface;
            }
        }
        return null;
    }

    public static boolean canClaimDevice(UsbDevice device) {
        return device.getVendorId() == 0x054C &&
                (device.getProductId() == 0x0CE6 || device.getProductId() == 0x0DF2) &&
                findHidInterface(device) != null;
    }

    int getUsbDeviceId() {
        return device.getDeviceId();
    }

    public String getUsbDeviceName() {
        return device.getDeviceName();
    }

    public boolean isWaveformReady() {
        DualSenseHaptics playback = haptics;
        return !stopped && playback != null && playback.isReady();
    }

    /** Whether waveform output was asked for and could not be opened, or has ended since. */
    public boolean isWaveformFailed() {
        return !stopped && waveformOpenFinished && !isWaveformReady();
    }

    public boolean isWaveformActive() {
        DualSenseHaptics playback = haptics;
        return !stopped && playback != null && playback.isPlaybackActive();
    }

    public boolean isWaveformTesting() {
        DualSenseHaptics playback = haptics;
        return !stopped && playback != null && playback.isTesting();
    }

    public void testWaveformChannels() {
        DualSenseHaptics playback = haptics;
        if (!stopped && playback != null && playback.isReady()) {
            playback.testChannels();
        }
    }

    public void cancelWaveformTest() {
        DualSenseHaptics playback = haptics;
        if (playback != null) {
            playback.cancelTest();
        }
    }

    public void setWaveformActivityListener(java.util.function.Consumer<Boolean> listener) {
        this.waveformActivityListener = listener;
    }

    /** Registers a UI listener notified when DualSense waveform activity or test pulse state changes. */
    public void setWaveformUiListener(Runnable listener) {
        this.waveformUiListener = listener;
        DualSenseHaptics playback = haptics;
        if (playback != null) {
            playback.setOnTestStateChanged(listener);
        }
    }

    private int readFeature(int reportId, byte[] data) {
        return connection.controlTransfer(0xA1, 0x01, 0x0300 | reportId,
                hidInterface.getId(), data, data.length, 1000);
    }

    // Runs on the device's USB worker: the feature reads below can each take a second on a failing
    // pad. A stop() meanwhile ends it early; the release queued behind it cleans up.
    @Override
    public synchronized boolean start() {
        if (stopped) {
            return false;
        }
        UsbInterface iface = findHidInterface(device);
        if (iface == null || !connection.claimInterface(iface, true)) {
            LimeLog.warning("DualSense USB HID interface could not be claimed");
            return false;
        }
        // Audio remains with Android unless the separate waveform option is enabled.
        hidInterface = iface;
        for (int i = 0; i < iface.getEndpointCount(); i++) {
            UsbEndpoint endpoint = iface.getEndpoint(i);
            if (endpoint.getType() == UsbConstants.USB_ENDPOINT_XFER_INT) {
                if (endpoint.getDirection() == UsbConstants.USB_DIR_IN) {
                    inEndpoint = endpoint;
                }
                else {
                    outEndpoint = endpoint;
                }
            }
        }

        if (stopped) {
            return false;
        }
        byte[] feature = new byte[41];
        calibration.parse(feature, readFeature(0x05, feature));
        feature = new byte[64];
        int size = readFeature(0x20, feature);
        int firmware = size >= 46 && feature[0] == 0x20 ?
                (feature[44] & 0xFF) | ((feature[45] & 0xFF) << 8) : 0;
        output = new DualSenseReport.Output(edge || firmware >= 0x0224);
        if (stopped) {
            return false;
        }
        if (!writeOutput(output.reset())) {
            connection.releaseInterface(hidInterface);
            hidInterface = null;
            return false;
        }
        LimeLog.info("DualSense USB HID ready: firmware=0x" + Integer.toHexString(firmware) +
                ", waveform requested=" + (waveformUsbManager != null));

        // Android needs time to release the detached InputDevice's controller number.
        // Use that same second for audio setup, including any silent timing probe.
        long handoffAt = SystemClock.uptimeMillis() + 1000;
        if (waveformUsbManager != null) {
            try {
                DualSenseUsbAudio audio = DualSenseUsbAudio.open(waveformUsbManager, device);
                if (audio != null) {
                    if (stopped) {
                        audio.close();
                        return false;
                    }
                    haptics = new DualSenseHaptics(audio, this::setWaveformMode);
                    haptics.setHeadphoneBufferMs(headphoneBufferMs);
                    haptics.setOnTestStateChanged(waveformUiListener);
                    capabilities |= MoonBridge.LI_CCAP_HAPTICS_PCM;
                    refreshHeadphoneAudioActive();
                    LimeLog.info("DualSense USB waveform backend ready");
                }
                else LimeLog.warning("DualSense USB waveform output unavailable; ordinary feedback remains enabled");
            }
            catch (SecurityException e) {
                LimeLog.warning("DualSense USB waveform access denied; ordinary feedback remains enabled");
            }
            waveformOpenFinished = true;
        }

        if (stopped) {
            return false;
        }
        startOutput();
        startInput(Math.max(0, handoffAt - SystemClock.uptimeMillis()));
        return true;
    }

    void startInput(long handoffDelayMs) {
        inputThread = reportThread(() -> readInput(handoffDelayMs), "DualSense USB input");
        inputThread.start();
    }

    void startOutput() {
        outputThread = reportThread(this::runOutput, "DualSense USB output");
        outputThread.start();
    }

    // Rumble, lights, trigger effects and audio state go out here, so a slow write never holds the
    // input thread or the caller, which for rumble, LED and triggers is the shared controller lock.
    // Only the newest of each is sent.
    private void runOutput() {
        byte[] reportBuf = new byte[DualSenseReport.Output.REPORT_SIZE];
        try {
            while (true) {
                byte[] report;
                synchronized (outputLock) {
                    while (true) {
                        while (!stopped && !hasPendingOutput()) {
                            outputLock.wait();
                        }
                        if (stopped) {
                            return;
                        }
                        report = nextOutputReport(reportBuf);
                        if (report != null) {
                            break;
                        }
                    }
                }
                writeOutput(report);
            }
        } catch (InterruptedException e) {
            Thread.currentThread().interrupt();
        }
    }

    private boolean hasPendingOutput() {
        return waveformPending || audioPending || speakerPending || triggerSides != 0 || ledPending ||
                playerPending || rumblePending || !audioControls.isEmpty();
    }

    // Builds the next report from what is pending, or null when that report would send nothing.
    private byte[] nextOutputReport(byte[] out) {
        if (waveformPending) {
            waveformPending = false;
            return output.waveformInto(waveformEnabled, out);
        }
        if (audioPending) {
            audioPending = false;
            return output.audioInto(audioHeadphones, audioMuted, out);
        }
        if (speakerPending) {
            speakerPending = false;
            return output.speakerInto(audioHeadphones, out);
        }
        byte[] control = audioControls.pollFirst();
        if (control != null) {
            return output.audioControlInto(control, out);
        }
        if (triggerSides != 0) {
            int sides = triggerSides;
            triggerSides = 0;
            return output.adaptiveTriggersInto((byte) sides, triggerTypeLeft, triggerTypeRight, triggerLeft, triggerRight, out);
        }
        if (ledPending) {
            ledPending = false;
            return output.ledInto(ledRed, ledGreen, ledBlue, out);
        }
        if (playerPending) {
            playerPending = false;
            return output.playerInto(playerNumber, out);
        }
        rumblePending = false;
        return output.rumbleInto(rumbleLow, rumbleHigh, out);
    }

    private void readInput(long handoffDelayMs) {
        try {
            if (handoffDelayMs > 0) Thread.sleep(handoffDelayMs);
            synchronized (this) {
                if (stopped) {
                    return;
                }
                notifyDeviceAdded();
            }

            byte[] data = new byte[DualSenseReport.INPUT_SIZE];
            while (!stopped && !Thread.currentThread().isInterrupted()) {
                long before = SystemClock.uptimeMillis();
                int size = connection.bulkTransfer(inEndpoint, data, data.length, 1000);
                if (size <= 0) {
                    // A fast failure indicates disconnect; an expired read can be retried.
                    if (SystemClock.uptimeMillis() - before < 500) {
                        break;
                    }
                    continue;
                }
                synchronized (this) {
                    if (stopped) {
                        break;
                    }
                    if (!input.parse(data, size, edge)) {
                        continue;
                    }
                    calibration.apply(input);
                    if (headphonesConnected != input.headphones) headphonesChanged(input.headphones);
                    com.limelight.nvstream.NvConnection audioConn = audioConnection;
                    if (audioConn != null && (input.buttons & ControllerPacket.MISC_FLAG) != 0 && (previous.buttons & ControllerPacket.MISC_FLAG) == 0) {
                        audioConn.setMicrophoneMuted(!audioConn.isMicrophoneMuted());
                    }
                    updateAudioState();
                    listener.reportControllerState(getControllerId(), input.buttons,
                            input.leftStickX, input.leftStickY, input.rightStickX, input.rightStickY,
                            input.leftTrigger, input.rightTrigger);
                    input.reportTouchChanges(previous, listener, getControllerId());
                    if (!batteryReported || input.batteryState != previous.batteryState ||
                            input.batteryPercentage != previous.batteryPercentage) {
                        listener.reportControllerBattery(getControllerId(), input.batteryState, input.batteryPercentage);
                        batteryReported = true;
                    }

                    if (accelIntervalNs != 0 || gyroIntervalNs != 0) {
                        long now = SystemClock.elapsedRealtimeNanos();
                        if (accelIntervalNs != 0 && now - lastAccelNs >= accelIntervalNs) {
                            listener.reportControllerMotion(getControllerId(), MoonBridge.LI_MOTION_TYPE_ACCEL,
                                    input.accel[0], input.accel[1], input.accel[2]);
                            lastAccelNs = advanceMotionTimestamp(lastAccelNs, now, accelIntervalNs);
                        }
                        if (gyroIntervalNs != 0 && now - lastGyroNs >= gyroIntervalNs) {
                            listener.reportControllerMotion(getControllerId(), MoonBridge.LI_MOTION_TYPE_GYRO,
                                    input.gyro[0], input.gyro[1], input.gyro[2]);
                            lastGyroNs = advanceMotionTimestamp(lastGyroNs, now, gyroIntervalNs);
                        }
                    }
                    DualSenseReport.Input temp = previous;
                    previous = input;
                    input = temp;
                }
            }
        } catch (InterruptedException e) {
            Thread.currentThread().interrupt();
        } finally {
            stop();
        }
    }

    static long advanceMotionTimestamp(long previous, long now, long interval) {
        return previous == 0 ? now : now - (now - previous) % interval;
    }

    private boolean writeOutput(byte[] report) {
        if (report == null) {
            return false;
        }
        int size = connection.bulkTransfer(outEndpoint, report, report.length, 100);
        if (size != report.length) {
            LimeLog.warning("DualSense output transfer failed: " + size);
            return false;
        }
        return true;
    }

    @Override
    public short getCapabilities() {
        return isWaveformReady() ? capabilities :
                (short)(capabilities & ~MoonBridge.LI_CCAP_HAPTICS_PCM);
    }

    @Override
    public boolean playsSpeaker() {
        return isWaveformReady();
    }

    private void setWaveformMode(boolean enabled) {
        synchronized (outputLock) {
            if (!stopped) {
                waveformEnabled = enabled;
                waveformPending = true;
                // Rumble is not sent while waveform playback owns the motors.
                if (enabled) rumblePending = false;
                outputLock.notifyAll();
            }
        }
        java.util.function.Consumer<Boolean> listener = waveformActivityListener;
        if (listener != null) {
            listener.accept(enabled);
        }
        Runnable uiListener = waveformUiListener;
        if (uiListener != null) {
            uiListener.run();
        }
    }

    /** Clears queued waveform haptics without interrupting headphone or speaker audio. */
    public void stopWaveformHaptics() {
        DualSenseHaptics playback = haptics;
        if (playback != null) playback.stopHaptics();
    }

    /** Sends adaptive trigger off ({@code 0x05}) to both triggers once any trigger effect was sent. */
    public void releaseAdaptiveTriggers() {
        synchronized (outputLock) {
            if (stopped || !triggersReported) return;
            // Both triggers off, as in DualSenseReport.Output.reset(), leaving audio controls and lights intact.
            triggerTypeLeft = triggerTypeRight = 0x05;
            java.util.Arrays.fill(triggerLeft, (byte) 0);
            java.util.Arrays.fill(triggerRight, (byte) 0);
            triggerSides = DualSenseReport.LEFT_TRIGGER | DualSenseReport.RIGHT_TRIGGER;
            outputLock.notifyAll();
        }
    }

    @Override
    public void discardGameOutput() {
        DualSenseHaptics playback = haptics;
        if (playback != null) playback.discardPlayback();
        releaseAdaptiveTriggers();
    }

    @Override
    public void controllerHaptics(int sequence, byte[] pcm) {
        DualSenseHaptics playback = haptics;
        if (!stopped && playback != null && playback.isReady()) {
            if (!waveformReported) {
                waveformReported = true;
                LimeLog.info("DualSense USB first waveform packet received");
            }
            playback.offer(sequence, pcm);
        }
    }

    @Override
    public void setHeadphoneBufferMs(int bufferMs) {
        int clamped = Math.max(0, bufferMs);
        headphoneBufferMs = clamped;
        DualSenseHaptics playback = haptics;
        if (playback != null) {
            playback.setHeadphoneBufferMs(clamped);
        }
    }

    @Override
    public void bindAudio(com.limelight.nvstream.NvConnection conn, int number) {
        DualSenseHaptics playback = haptics;
        if (stopped || !conn.canSendControllerInput() || playback == null || !playback.isReady()) return;
        if (!MoonBridge.hostSupportsControlMessage(DualSenseAudioPacket.CONTROL)) {
            if (speakerConnection != conn || speakerNumber != number) {
                speakerStarted = false;
                playback.restartSpeaker(); // The new stream numbers its sound from the start.
                speakerNumber = number;
                speakerConnection = conn;
            }
            return;
        }
        speakerConnection = null;
        speakerStarted = false;
        if (audioConnection == conn && audioNumber == number) {
            lastAudioFlags = -1;
            updateAudioState();
            return;
        }
        com.limelight.nvstream.NvConnection previousConnection = audioConnection;
        Object previousOwner = microphoneOwner;
        Object owner = new Object();
        synchronized (outputLock) {
            microphoneOwner = owner;
            audioNumber = number;
            audioConnection = conn;
            audioNegotiated = microphoneAccepted = hostMicMuted = false;
        }
        if (previousConnection != null) previousConnection.releaseControllerMicrophone(previousOwner);
        refreshHeadphoneAudioActive();
        playback.microphone(createMicrophoneSink(conn, owner));
        lastAudioFlags = -1;
        updateAudioState();
    }
    private DualSenseHaptics.Microphone createMicrophoneSink(com.limelight.nvstream.NvConnection conn, Object owner) {
        return new DualSenseHaptics.Microphone() {
            public boolean start() { return conn.beginControllerMicrophone(); }
            public void finish() { conn.endControllerMicrophone(); }
            public boolean enabled() { return !stopped && microphoneOwner == owner && microphoneAccepted && !hostMicMuted && conn.controllerMicrophoneEnabled(); }
            public void ready(boolean ready) {
                if (microphoneOwner != owner) return;
                conn.controllerMicrophoneState(owner, microphoneAccepted, ready, hostMicMuted);
            }
            public void closed() {
                if (microphoneOwner == owner) {
                    // An idle worker can be interrupted before ready(false) observes
                    // the last host mute. Publish it before releasing the route.
                    boolean muted = hostMicMuted;
                    // Revoked controller permission may discard route state, but
                    // must not discard the mute choice carried into a reconnect.
                    if (muted) conn.setMicrophoneMuted(true);
                    conn.controllerMicrophoneState(owner, microphoneAccepted, false, muted);
                    retireAudioControls(owner, conn.isMicrophoneMuted());
                }
                conn.releaseControllerMicrophone(owner);
            }
            private byte[] micPacketBuf;

            public void samples(byte[] pcm, int length) {
                if (!enabled() || pcm == null || length <= 0 || length > pcm.length || length > 960 || (length & 3) != 0) {
                    return;
                }
                int total = DualSenseAudioPacket.HEADER_SIZE + length;
                if (micPacketBuf == null || micPacketBuf.length != total) {
                    micPacketBuf = new byte[total];
                }
                if (DualSenseAudioPacket.writePcm(audioNumber, micSequence++, pcm, length, micPacketBuf)) {
                    MoonBridge.sendControllerAudio(DualSenseAudioPacket.MICROPHONE, micPacketBuf);
                }
            }
        };
    }

    // Playback withdrawal ends host controls. Keep the session mute, but let a
    // later local unmute clear the light even while this HID device stays attached.
    private void retireAudioControls(Object owner, boolean sessionMuted) {
        synchronized (outputLock) {
            if (microphoneOwner != owner) return;
            microphoneOwner = null;
            audioNegotiated = microphoneAccepted = hostMicMuted = false;
            audioControls.clear();
            if (stopped || output == null) return;
            audioMuted |= sessionMuted;
            output.releaseHostMicrophone(audioMuted);
            audioPending = true;
            lastAudioFlags = -1;
            outputLock.notifyAll();
        }
    }

    private void updateAudioState() {
        com.limelight.nvstream.NvConnection conn = audioConnection;
        if (conn == null || stopped || !conn.canSendControllerInput()) return;
        long now = SystemClock.uptimeMillis();
        boolean headphones = headphonesConnected;
        // Avoid acquiring NvConnection's lock at 1 kHz unless headphone plug/flags/refresh window changed.
        if (lastAudioFlags >= 0 && headphones == lastPolledHeadphones && now - lastAudioPollAt < 50) {
            return;
        }
        lastPolledHeadphones = headphones;
        lastAudioPollAt = now;
        DualSenseHaptics playback = haptics;
        boolean micPermitted = conn.controllerMicrophonePermitted();
        boolean canPlay = playback != null && playback.isReady();
        boolean controllerMic = micPermitted && canPlay && playback.hasMicrophone();
        boolean hostOrLocalMuted = hostMicMuted || conn.isMicrophoneMuted();
        int flags = (canPlay ? 1 : 0) | (controllerMic ? 2 : 0) |
                (headphones ? 4 : 0) | (hostOrLocalMuted ? 8 : 0);
        if (flags != lastAudioFlags || now - audioStatusAt >= 1000) {
            if (MoonBridge.sendControllerAudio(DualSenseAudioPacket.CONTROL, DualSenseAudioPacket.status(audioNumber, flags))) {
                lastAudioFlags = flags; audioStatusAt = now;
            }
            synchronized (outputLock) {
                if (!stopped) {
                    audioHeadphones = headphones;
                    // The light follows the shared mute, also while another microphone is the one in use.
                    audioMuted = !micPermitted || hostOrLocalMuted;
                    audioPending = true;
                    outputLock.notifyAll();
                }
            }
        }
    }
    @Override
    public void controllerAudio(int kind, byte[] payload) {
        com.limelight.nvstream.NvConnection speakerConn = speakerConnection;
        if (speakerConn != null) {
            speakerAudio(speakerConn, kind, payload);
            return;
        }
        if (stopped || audioConnection == null || !audioConnection.canSendControllerInput() || DualSenseAudioPacket.id(payload) != audioNumber) return;
        DualSenseHaptics playback = haptics;
        if (kind == DualSenseAudioPacket.SPEAKER && DualSenseAudioPacket.validPcm(payload) && playback != null) {
            playback.speaker(DualSenseAudioPacket.sequence(payload), payload, 12, payload.length - 12);
        } else if (kind == DualSenseAudioPacket.CONTROL && DualSenseAudioPacket.validControl(payload)) {
            synchronized (outputLock) {
                if (stopped || microphoneOwner == null || (playback != null && !playback.isReady())) return;
                if (payload[1] == 3) {
                    audioNegotiated = (payload[4] & 1) != 0;
                    microphoneAccepted = (payload[4] & 2) != 0 && playback != null && playback.hasMicrophone();
                    refreshHeadphoneAudioActive();
                } else {
                    if ((payload[5] & 2) != 0) hostMicMuted = (payload[11] & 0x10) != 0;
                    if (audioControls.size() == 32) audioControls.removeFirst();
                    audioControls.addLast(payload.clone());
                    outputLock.notifyAll();
                }
            }
        }
    }
    /** The speaker of a host that sends only its sound follows the stream's mutes: GameLifecycle.silenceControllerSpeaker. */
    public static void muteStreamSound(boolean muted) {
        streamMuted = muted;
    }
    private void speakerAudio(com.limelight.nvstream.NvConnection conn, int kind, byte[] payload) {
        DualSenseHaptics playback = haptics;
        if (stopped || kind != DualSenseAudioPacket.SPEAKER || playback == null || !conn.canSendControllerInput() ||
                !DualSenseAudioPacket.validPcm(payload) || DualSenseAudioPacket.id(payload) != speakerNumber) return;
        if (streamMuted) return;
        if (!speakerStarted) {
            // Only now, so the controller's audio settings stay as they are for a host that never sends sound.
            speakerStarted = true;
            routeSpeaker();
            LimeLog.info("DualSense USB first speaker packet received");
        }
        playback.speaker(DualSenseAudioPacket.sequence(payload), payload, 12, payload.length - 12);
    }
    private void headphonesChanged(boolean connected) {
        headphonesConnected = connected;
        refreshHeadphoneAudioActive();
        if (speakerStarted) routeSpeaker();
    }
    private void routeSpeaker() {
        synchronized (outputLock) {
            if (stopped) return;
            audioHeadphones = headphonesConnected;
            speakerPending = true;
            outputLock.notifyAll();
        }
    }
    private void refreshHeadphoneAudioActive() {
        DualSenseHaptics playback = haptics;
        com.limelight.nvstream.NvConnection conn = audioConnection;
        headphoneAudioActive = !stopped && conn != null && audioNegotiated && headphonesConnected
                && playback != null && playback.isReady();
    }

    @Override
    public boolean isHeadphoneAudioActive() {
        if (!headphoneAudioActive) return false;
        com.limelight.nvstream.NvConnection conn = audioConnection;
        return conn != null && conn.canSendControllerInput() && isWaveformReady();
    }

    @Override
    public boolean headphoneAudio(short[] samples, int length, float volume) {
        DualSenseHaptics playback = haptics;
        com.limelight.nvstream.NvConnection conn = audioConnection;
        if (stopped || conn == null || !conn.canSendControllerInput() || !audioNegotiated ||
                !headphonesConnected || playback == null || !playback.isReady()) return false;
        playback.headphones(samples, length, volume);
        return true;
    }

    @Override
    public void stop() {
        synchronized (outputLock) {
            if (stopped) {
                return;
            }
            stopped = true;
            outputLock.notifyAll();
        }
        refreshHeadphoneAudioActive();
        Thread worker = inputThread;
        if (worker != null) {
            worker.interrupt();
        }
        // The microphone worker publishes the host's mute only when it closes, which can be after
        // the stream has read it for a reconnect. Keep it now.
        com.limelight.nvstream.NvConnection conn = audioConnection;
        if (conn != null && microphoneOwner != null && hostMicMuted) {
            conn.setMicrophoneMuted(true);
        }
        // Releasing the pad waits for a USB read in progress, so never on the caller's thread.
        runOnUsbWorker(this::release);
    }

    private void release() {
        // The worker threads may be using the pad, so join them without holding outputLock.
        // An interrupt cannot end a USB transfer; a read returns within its 1 s timeout, a write
        // within 100 ms.
        for (Thread worker : new Thread[] {inputThread, outputThread}) {
            if (worker != null) {
                worker.interrupt();
                try {
                    worker.join(1500);
                } catch (InterruptedException e) {
                    Thread.currentThread().interrupt();
                }
            }
        }
        DualSenseHaptics playback = haptics;
        if (playback != null) playback.close();
        synchronized (outputLock) {
            if (hidInterface != null) {
                if (output != null) {
                    writeOutput(output.reset());
                }
                if (!connection.releaseInterface(hidInterface)) {
                    LimeLog.warning("Failed to release DualSense HID interface");
                }
                hidInterface = null;
            }
            connection.close();
        }
        notifyDeviceRemoved();
    }

    @Override
    public void rumble(short lowFreqMotor, short highFreqMotor) {
        synchronized (outputLock) {
            if (!stopped) {
                rumbleLow = lowFreqMotor;
                rumbleHigh = highFreqMotor;
                rumblePending = true;
                outputLock.notifyAll();
            }
        }
    }

    @Override
    public void rumbleTriggers(short leftTrigger, short rightTrigger) {
        // Adaptive trigger effects arrive through setAdaptiveTriggers(), not Xbox trigger rumble.
    }

    @Override
    public void setAdaptiveTriggers(byte eventFlags, byte typeLeft, byte typeRight, byte[] left, byte[] right) {
        synchronized (outputLock) {
            if (!stopped) {
                if (!triggersReported) {
                    triggersReported = true;
                    LimeLog.info("DualSense USB first adaptive-trigger packet received");
                }
                int sides = eventFlags & (DualSenseReport.LEFT_TRIGGER | DualSenseReport.RIGHT_TRIGGER);
                boolean leftValid = left != null && left.length == DualSenseReport.EFFECT_SIZE;
                boolean rightValid = right != null && right.length == DualSenseReport.EFFECT_SIZE;
                if (sides == 0 || ((sides & DualSenseReport.LEFT_TRIGGER) != 0 && !leftValid) ||
                        ((sides & DualSenseReport.RIGHT_TRIGGER) != 0 && !rightValid)) {
                    return;
                }
                // Effects for one trigger replace an earlier unsent one; the other trigger's stay.
                if ((sides & DualSenseReport.LEFT_TRIGGER) != 0) {
                    triggerTypeLeft = typeLeft;
                    System.arraycopy(left, 0, triggerLeft, 0, DualSenseReport.EFFECT_SIZE);
                }
                if ((sides & DualSenseReport.RIGHT_TRIGGER) != 0) {
                    triggerTypeRight = typeRight;
                    System.arraycopy(right, 0, triggerRight, 0, DualSenseReport.EFFECT_SIZE);
                }
                triggerSides |= sides;
                outputLock.notifyAll();
            }
        }
    }

    @Override
    public void setLed(byte r, byte g, byte b) {
        synchronized (outputLock) {
            if (!stopped) {
                ledRed = r;
                ledGreen = g;
                ledBlue = b;
                ledPending = true;
                outputLock.notifyAll();
            }
        }
    }

    @Override
    public void setPlayerNumber(int playerNumber) {
        synchronized (outputLock) {
            if (!stopped) {
                this.playerNumber = playerNumber;
                playerPending = true;
                outputLock.notifyAll();
            }
        }
    }

    @Override
    public synchronized void setMotionEventState(byte motionType, short reportRateHz) {
        long interval = reportRateHz == 0 ? 0 : 1000000000L / (reportRateHz & 0xFFFF);
        if (motionType == MoonBridge.LI_MOTION_TYPE_ACCEL) {
            accelIntervalNs = interval;
            lastAccelNs = 0;
        }
        else if (motionType == MoonBridge.LI_MOTION_TYPE_GYRO) {
            gyroIntervalNs = interval;
            lastGyroNs = 0;
        }
    }
}

package com.limelight.binding.audio;

import android.annotation.SuppressLint;
import android.media.AudioDeviceInfo;
import android.media.AudioFormat;
import android.media.AudioRecord;
import android.media.MediaRecorder;
import android.os.Process;

import com.limelight.LimeLog;

import java.util.ArrayList;
import java.util.List;

// Records this device's microphone on its own thread and hands 20 ms frames of 48 kHz mono PCM
// to a sink (MoonBridge.sendMicrophonePcm encodes them as Opus and sends them to the host).
// While muted, recording stops entirely, so the system's microphone indicator goes out too; muting
// and unmuting never touch the stream itself. Echo cancellation, noise suppression and automatic
// gain follow MicProcessing; the manual gain is applied to each frame before it is sent.
public class MicrophoneCapture {
    public static final int SAMPLE_RATE = 48000;
    public static final int FRAME_MS = 20;
    public static final int FRAME_SAMPLES = SAMPLE_RATE * FRAME_MS / 1000;

    public interface FrameSink {
        // Returns a negative value when the frame was not sent.
        int send(short[] pcm, int samples);
    }

    /** Hears about effects the settings asked for that this device lacks, once per microphone open. */
    public interface EffectsListener {
        void missing(List<MicProcessing.Effect> effects);
    }

    /**
     * Hears, once, that capture failed on its own rather than through {@link #stop}. The microphone
     * and its effects are released by then, so the owner can drop this capture and open a fresh one.
     */
    public interface FailureListener {
        void failed(MicrophoneCapture capture);
    }

    private final FrameSink sink;
    private final MicProcessing processing;
    private final MicRoute route;
    private final EffectsListener effectsListener;
    private final FailureListener failureListener;
    // Set when an output device came or went; the capture thread checks the route at its next frame.
    private volatile boolean routeChanged;
    private final Object lock = new Object();
    private Thread thread;
    // Guarded by lock
    private boolean running;
    private boolean muted;
    private volatile boolean failed;

    public MicrophoneCapture(FrameSink sink, boolean muted) {
        this(sink, muted, MicProcessing.DEFAULT, null, null);
    }

    /** {@code route} may be null: the capture then treats the output as this device's speaker. */
    public MicrophoneCapture(FrameSink sink, boolean muted, MicProcessing processing, MicRoute route,
                             EffectsListener effectsListener) {
        this(sink, muted, processing, route, effectsListener, null);
    }

    public MicrophoneCapture(FrameSink sink, boolean muted, MicProcessing processing, MicRoute route,
                             EffectsListener effectsListener, FailureListener failureListener) {
        this.sink = sink;
        this.muted = muted;
        this.processing = processing == null ? MicProcessing.DEFAULT : processing;
        this.route = route;
        this.effectsListener = effectsListener;
        this.failureListener = failureListener;
    }

    public MicProcessing processing() {
        return processing;
    }

    /** Updates the live microphone input device selection and wakes the capture thread. */
    public void setInputSelection(MicRoute.InputMode mode, boolean allowBluetoothMic) {
        if (route != null) {
            route.setSelection(mode, allowBluetoothMic);
            routeChanged = true;
            synchronized (lock) {
                lock.notifyAll();
            }
        }
    }

    /** Returns the active input route resolution, or null if no {@link MicRoute} was attached. */
    public MicRoute.Resolution getRouteResolution() {
        return route != null ? route.resolveCurrentInput() : null;
    }

    public synchronized void start() {
        if (thread != null) {
            if (thread.isAlive()) {
                // Revive the still-running thread from a timed-out stop(): without
                // running = true its loop would exit at the next check and capture
                // would silently stay off for the stream.
                synchronized (lock) {
                    running = true;
                    lock.notifyAll();
                }
                return;
            }
            // A previous capture thread that outlived its stop() join and has now ended
            // (or one that ended on its own): its slot is free to reuse.
            thread = null;
        }
        synchronized (lock) {
            running = true;
        }
        // Automatic echo cancellation and the microphone choice depend on the route.
        if (route != null) {
            route.watch(() -> routeChanged = true);
        }
        thread = new Thread(this::run, "Microphone");
        thread.start();
    }

    public void stop() {
        Thread capture;
        synchronized (this) {
            capture = thread;
        }
        if (capture == null) {
            return;
        }
        if (route != null) {
            route.watch(null);
        }
        synchronized (lock) {
            running = false;
            lock.notifyAll();
        }
        try {
            // A blocking read returns within one frame.
            capture.join(1000);
        } catch (InterruptedException e) {
            Thread.currentThread().interrupt();
        }
        // Only a thread that actually ended gives up its slot. Clearing the reference
        // while a timed-out join left it blocked in read/send would let start() spawn a
        // second capture thread feeding the same sink (garbled, interleaved voice).
        if (!capture.isAlive()) {
            synchronized (this) {
                if (thread == capture) {
                    thread = null;
                }
            }
        }
    }

    public void setMuted(boolean muted) {
        synchronized (lock) {
            if (this.muted == muted) {
                return;
            }
            this.muted = muted;
            lock.notifyAll();
        }
        LimeLog.info(muted ? "Microphone: muted" : "Microphone: unmuted");
    }

    public boolean isMuted() {
        synchronized (lock) {
            return muted;
        }
    }

    // Recording or waiting out a mute; false once capture has failed or stopped.
    public boolean isCapturing() {
        synchronized (lock) {
            return running && !failed;
        }
    }

    // Waits while muted and returns whether capture should go on.
    private boolean awaitUnmuted(AudioRecord record, boolean[] scoActive) throws InterruptedException {
        // The recorder belongs to the capture thread; stop it before taking the lock, so the UI's
        // setMuted() and isCapturing() never wait on a stop() of the recorder.
        synchronized (lock) {
            if (!running || !muted) {
                return running;
            }
        }
        if (record.getRecordingState() == AudioRecord.RECORDSTATE_RECORDING) {
            record.stop();
        }
        if (scoActive[0] && route != null) {
            route.deactivateBluetoothSco();
            scoActive[0] = false;
        }
        // Recheck under the lock: an unmute that came while stopping is not waited on.
        synchronized (lock) {
            while (running && muted) {
                lock.wait();
            }
            return running;
        }
    }

    void awaitZeroReadBackoff(int backoffMs) throws InterruptedException {
        synchronized (lock) {
            if (running && !muted) {
                lock.wait(backoffMs);
            }
        }
    }

    private boolean shouldSend() {
        synchronized (lock) {
            return running && !muted;
        }
    }

    // Reads one whole frame; returns the samples read, or a negative AudioRecord error.
    private int readFrame(AudioRecord record, short[] frame) {
        int offset = 0;
        while (offset < frame.length) {
            int read = record.read(frame, offset, frame.length - offset);
            if (read <= 0) {
                return read < 0 ? read : offset;
            }
            offset += read;
        }
        return offset;
    }

    private boolean privateOutput() {
        return route != null && route.privateOutput();
    }

    /**
     * Records from the microphone the route picks (explicit user selection or the built-in mic
     * under classic Bluetooth A2DP headphones so stereo audio stays intact), or from Android's
     * choice when it picks none.
     */
    private MicRoute.Resolution applyInputRoute(AudioRecord record, boolean[] scoActive, boolean scoFailed) {
        if (route == null) return null;
        MicRoute.Resolution res = route.resolveCurrentInput();
        AudioDeviceInfo device = res.deviceId != 0 ? route.findInputDevice(res.deviceId) : null;
        boolean mutedNow = isMuted();
        if (res.needsBluetoothSco && !mutedNow && !scoFailed) {
            if (!scoActive[0]) {
                scoActive[0] = route.activateBluetoothSco(device);
                if (!scoActive[0]) {
                    LimeLog.warning("Microphone: Bluetooth SCO route unavailable, falling back to default input");
                    device = null;
                }
            }
        } else {
            if (scoActive[0]) {
                route.deactivateBluetoothSco();
                scoActive[0] = false;
            }
            if (res.needsBluetoothSco && scoFailed) {
                device = null;
            }
        }
        if (record.setPreferredDevice(device) && device != null) {
            if (res.a2dpGuardActive) {
                LimeLog.info("Microphone: recording from the built-in microphone so Bluetooth headphones stay in stereo");
            } else {
                LimeLog.info("Microphone: preferred input " + res.resolvedCategory.key
                        + (res.productName.isEmpty() ? "" : " (" + res.productName + ")"));
            }
        }
        return res;
    }

    private void reportRoutedInput(AudioRecord record, int audioSource, MicRoute.Resolution applied, boolean scoActive) {
        AudioDeviceInfo routed = record.getRoutedDevice();
        int routedType = routed != null ? routed.getType() : -1;
        int[] attachedInputs = route != null ? route.attachedInputTypes() : new int[0];
        String summary = AudioDiagnostics.microphoneSummary(
                audioSource == MediaRecorder.AudioSource.VOICE_COMMUNICATION ? "voice" : "plain",
                applied != null ? applied.resolvedCategory.key : "auto",
                scoActive,
                routedType,
                attachedInputs);
        LimeLog.info("Microphone: " + summary);
        com.limelight.utils.ProblemReport.setMicrophoneDiagnostics(summary);
    }

    /** The effects that should be on but are not: missing from the device, or failed to attach. */
    /**
     * What the settings ask for that is not on: the plan's missing effects and the ones Android
     * refused, where echo cancellation counts as on while either canceller the plan wanted runs.
     */
    static List<MicProcessing.Effect> notOn(MicProcessing.Plan plan, List<MicProcessing.Effect> failed, boolean ownOpened) {
        List<MicProcessing.Effect> missing = new ArrayList<>(plan.missing);
        List<MicProcessing.Effect> refused = new ArrayList<>(failed);
        if (plan.ownEchoCanceller) {
            if (ownOpened) refused.remove(MicProcessing.Effect.ECHO_CANCELER);
            else if (!plan.echoCanceler) refused.add(MicProcessing.Effect.ECHO_CANCELER);
        }
        for (MicProcessing.Effect effect : refused) {
            if (!missing.contains(effect)) {
                missing.add(effect);
            }
        }
        return missing;
    }

    // The caller checks RECORD_AUDIO before starting capture.
    private void run() {
        Process.setThreadPriority(Process.THREAD_PRIORITY_URGENT_AUDIO);
        short[] frame = new short[FRAME_SAMPLES];
        long[] counts = new long[2];
        try {
            boolean privateOutput = privateOutput();
            // Each pass opens the microphone for one route. A route change that flips automatic echo
            // cancellation opens it again; the stream and the host never notice.
            while (true) {
                Boolean reopenFor = capture(privateOutput, frame, counts);
                if (reopenFor == null) {
                    return;
                }
                LimeLog.info("Microphone: output is now " + (reopenFor ? "headphones" : "the speaker") +
                        ", reopening with echo cancellation " +
                        (processing.wantsEchoCancellation(reopenFor) ? "on" : "off"));
                privateOutput = reopenFor;
            }
        } catch (InterruptedException e) {
            Thread.currentThread().interrupt();
        } catch (RuntimeException e) {
            // SecurityException when the permission was revoked, IllegalStateException from a
            // record the system took away.
            fail(e.toString());
        } finally {
            LimeLog.info("Microphone: stopped after " + counts[0] + " packets sent" +
                    (counts[1] > 0 ? " (" + counts[1] + " not sent)" : ""));
            if (failed) {
                releaseFailed();
            }
        }
    }

    // Runs on the capture thread once the record and its effects are released. Whichever of this and
    // stop() takes the thread first does the cleanup, so a stop is never reported as a failure.
    private void releaseFailed() {
        synchronized (this) {
            if (thread != Thread.currentThread()) {
                return;
            }
            thread = null;
        }
        if (route != null) {
            route.watch(null);
        }
        synchronized (lock) {
            running = false;
        }
        if (failureListener != null) {
            failureListener.failed(this);
        }
    }

    // Records until capture ends (null) or the route wants a reopen (the new privateOutput state).
    @SuppressLint("MissingPermission")
    private Boolean capture(boolean privateOutput, short[] frame, long[] counts) throws InterruptedException {
        AudioRecord record = null;
        MicEffects effects = new MicEffects();
        EchoCanceller canceller = null;
        final boolean[] scoActive = new boolean[1];
        int activePreferredDeviceId = 0;
        boolean activeNeedsSco = false;
        int failedScoDeviceId = 0;
        try {
            int minBuffer = AudioRecord.getMinBufferSize(SAMPLE_RATE, AudioFormat.CHANNEL_IN_MONO,
                    AudioFormat.ENCODING_PCM_16BIT);
            if (minBuffer <= 0) {
                fail("this device cannot record 48 kHz mono (" + minBuffer + ")");
                return null;
            }
            routeChanged = false;
            MicRoute.Resolution initialRoute = route != null ? route.resolveCurrentInput() : null;
            boolean scoFailed = false;
            if (initialRoute != null && initialRoute.needsBluetoothSco && !isMuted()) {
                AudioDeviceInfo scoDev = route.findInputDevice(initialRoute.deviceId);
                scoActive[0] = route.activateBluetoothSco(scoDev);
                if (!scoActive[0]) {
                    scoFailed = true;
                    failedScoDeviceId = initialRoute.deviceId;
                    LimeLog.warning("Microphone: Bluetooth SCO did not connect before opening AudioRecord; falling back");
                }
            }
            MicProcessing.Plan plan = processing.plan(privateOutput, effects);
            int audioSource = (initialRoute != null && initialRoute.needsBluetoothSco && !scoFailed)
                    ? MediaRecorder.AudioSource.VOICE_COMMUNICATION
                    : plan.source;
            // Nightjar's own canceller hears the stream's sound itself and works on the plain MIC
            // source; VOICE_COMMUNICATION applies the device's, which hears only what the device
            // routes into its echo reference (and is required for classic Bluetooth SCO capture).
            record = new AudioRecord(audioSource, SAMPLE_RATE,
                    AudioFormat.CHANNEL_IN_MONO, AudioFormat.ENCODING_PCM_16BIT,
                    Math.max(minBuffer, FRAME_SAMPLES * 2 * 4));
            if (record.getState() != AudioRecord.STATE_INITIALIZED) {
                fail("could not open the microphone");
                return null;
            }
            MicRoute.Resolution applied = applyInputRoute(record, scoActive, scoFailed);
            if (applied != null) {
                activePreferredDeviceId = applied.deviceId;
                activeNeedsSco = applied.needsBluetoothSco && !scoFailed;
            }
            boolean routedLogged = false;
            List<MicProcessing.Effect> failed = effects.attach(record.getAudioSessionId(), plan);
            if (plan.ownEchoCanceller) canceller = EchoCanceller.open();
            List<MicProcessing.Effect> missing = notOn(plan, failed, canceller != null);
            LimeLog.info("Microphone: started (" + FRAME_MS + " ms frames, " +
                    (audioSource == MediaRecorder.AudioSource.VOICE_COMMUNICATION ? "voice" : "plain") +
                    " source, " + echoCancellers(plan.echoCanceler && !failed.contains(MicProcessing.Effect.ECHO_CANCELER),
                    canceller != null) +
                    ", output " + (privateOutput ? "headphones" : "speaker") + ", " + processing +
                    (missing.isEmpty() ? "" : ", not on this device: " + missing) + ")");
            if (!missing.isEmpty()) {
                LimeLog.warning("Microphone: this device has no " + missing + "; the settings ask for it");
                if (effectsListener != null) {
                    effectsListener.missing(missing);
                }
            }

            int zeroReadBackoffMs = 2;
            while (awaitUnmuted(record, scoActive)) {
                if (routeChanged) {
                    routeChanged = false;
                    MicRoute.Resolution nextRoute = route != null ? route.resolveCurrentInput() : null;
                    boolean now = privateOutput();
                    boolean sameFailedSco = scoFailed
                            && nextRoute != null
                            && nextRoute.needsBluetoothSco
                            && nextRoute.deviceId == failedScoDeviceId;
                    boolean deviceSwitched = !sameFailedSco
                            && nextRoute != null
                            && (nextRoute.deviceId != activePreferredDeviceId
                            || nextRoute.needsBluetoothSco != activeNeedsSco);
                    if (deviceSwitched
                            || processing.wantsEchoCancellation(now) != processing.wantsEchoCancellation(privateOutput)) {
                        return now;
                    }
                    applyInputRoute(record, scoActive, scoFailed);
                }
                if (activeNeedsSco && !scoActive[0] && route != null) {
                    scoActive[0] = route.activateBluetoothSco(route.findInputDevice(activePreferredDeviceId));
                    if (!scoActive[0]) {
                        scoFailed = true;
                        failedScoDeviceId = activePreferredDeviceId;
                        activeNeedsSco = false;
                        record.setPreferredDevice(null);
                        LimeLog.warning("Microphone: Bluetooth SCO unavailable after unmute; falling back to default input");
                    }
                }
                if (record.getRecordingState() != AudioRecord.RECORDSTATE_RECORDING) {
                    record.startRecording();
                    if (record.getRecordingState() != AudioRecord.RECORDSTATE_RECORDING) {
                        fail("recording did not start (is another app using the microphone?)");
                        return null;
                    }
                    if (!routedLogged) {
                        routedLogged = true;
                        reportRoutedInput(record, audioSource, applied, scoActive[0]);
                    }
                    if (canceller != null) canceller.restart();
                }
                int read = readFrame(record, frame);
                if (read < 0) {
                    fail("read failed: " + read);
                    return null;
                }
                // A partial frame comes only from a stop or mute; drop it and back off if silent 0.
                if (read < FRAME_SAMPLES || !shouldSend()) {
                    if (read == 0) {
                        awaitZeroReadBackoff(zeroReadBackoffMs);
                        zeroReadBackoffMs = Math.min(10, zeroReadBackoffMs * 2 + 1);
                    } else {
                        zeroReadBackoffMs = 2;
                    }
                    continue;
                }
                zeroReadBackoffMs = 2;
                // Before the gain: the canceller models the echo the microphone itself picked up.
                if (canceller != null && !canceller.process(frame, FRAME_SAMPLES)) {
                    fail("the echo canceller refused a frame");
                    return null;
                }
                MicGain.apply(frame, FRAME_SAMPLES, processing.gainPercent);
                if (sink.send(frame, FRAME_SAMPLES) >= 0) {
                    counts[0]++;
                } else {
                    counts[1]++;
                }
            }
            return null;
        } finally {
            if (scoActive[0] && route != null) {
                route.deactivateBluetoothSco();
                scoActive[0] = false;
            }
            if (record != null) {
                try {
                    if (record.getRecordingState() == AudioRecord.RECORDSTATE_RECORDING) {
                        record.stop();
                    }
                } catch (IllegalStateException ignored) {
                }
                record.release();
            }
            effects.release();
            if (canceller != null) {
                LimeLog.info("Microphone: echo canceller " + canceller.stats());
                canceller.close();
            }
        }
    }

    /** The echo cancellers on this capture, for the log. */
    static String echoCancellers(boolean android, boolean own) {
        if (android && own) return "echo cancellers Nightjar's and Android's";
        if (own) return "echo canceller Nightjar's";
        return android ? "echo canceller Android's" : "no echo canceller";
    }

    private void fail(String reason) {
        failed = true;
        LimeLog.warning("Microphone: " + reason);
    }
}

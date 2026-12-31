package com.limelight.binding.audio;

import android.media.AudioDeviceInfo;
import android.media.AudioFormat;
import android.media.AudioTrack;
import android.os.Build;

import androidx.annotation.RequiresApi;

import com.limelight.LimeLog;
import com.limelight.nvstream.jni.MoonBridge;
import com.limelight.utils.ProblemReport;

/**
 * Compressed AC3/E-AC3 passthrough {@link AudioTrack} output for {@link AndroidAudioRenderer}.
 * Handles format validation, route-change rebuilds, late-frame dropping, and diagnostics on Android 10+.
 *
 * <p>The way through {@link Spdif} bursts comes from Moonlight V+ (ghjkllasdf-fake, GPL-3.0), commit 0ff7da58 (#617).
 */
final class AudioEncodedOutput {
    /** Each AC3/E-AC3 frame is 1536 samples at 48 kHz (32 ms). */
    static final int ENCODED_FRAME_DURATION_MS = 32;
    /** Late-drop threshold for compressed frames (>= 3 frames / 96 ms, rounded to 100 ms) so 2 queued frames (64 ms) never trigger perpetual drops. */
    static final int LATE_BOUND_MS = Math.max(100, ENCODED_FRAME_DURATION_MS * 3);

    private final AndroidAudioRenderer renderer;
    private final Object muteLock = new Object();
    private volatile AudioTrack track;
    private volatile boolean active;
    private boolean mutedPaused;
    // Monotonic generation incremented on mute/flush/track transitions so a blocking write that
    // started outside muteLock and admitted a frame after pause+flush flushes it before resume.
    private long muteGeneration;
    private int writesInFlight;
    private boolean flushBeforeResume;
    private int codec, bufferBytes;
    volatile boolean spdif;
    private final short[] burst = new short[Spdif.BURST_WORDS];
    // An output that takes no bursts plays them as loud noise. After so many tries in a row without one that does, a
    // few seconds with a screen that switches its mode, the stream goes on with Opus.
    private static final int SPDIF_TRIES = 4;
    // How long a new track waits, silent, for Android to say where it plays.
    private static final int ROUTE_WAIT_MS = 500;
    private long routeWaitUntil;
    private int spdifFailures;
    volatile boolean spdifRefused;
    private boolean spdifRefusalTold;
    volatile Runnable onSpdifRefused;
    // A burst cut short: the rest of it must not start the next one. The audio thread's own.
    private boolean brokenBurst;
    // A passthrough output that cannot be rebuilt says so once per stream, not once a second.
    private boolean failureShown;
    private long nextRecreateAt, nextWriteWarningAt;

    AudioEncodedOutput(AndroidAudioRenderer renderer) {
        this.renderer = renderer;
    }

    boolean isActive() {
        return active;
    }

    int setup(MoonBridge.AudioConfiguration audioConfiguration, int codec) {
        failureShown = false;
        spdifFailures = 0;
        spdifRefusalTold = false;
        active = false;
        synchronized (muteLock) {
            mutedPaused = false;
            flushBeforeResume = false;
            muteGeneration++;
        }
        renderer.channels = audioConfiguration.channelCount;
        renderer.sampleRate = AudioPassthrough.SAMPLE_RATE;
        this.codec = codec;
        if (Build.VERSION.SDK_INT < Build.VERSION_CODES.Q) return failed("needs Android 10 or later");
        if (AudioPassthrough.encoding(codec) == 0 || AudioPassthrough.channelMask(renderer.channels) == 0) {
            return failed(AudioPassthrough.names(codec) + " with " + renderer.channels + " channels is not a passthrough format");
        }
        int result = buildTrack();
        if (result == 0) {
            active = true;
        }
        return result;
    }

    private int buildTrack() {
        // setup checked already; this keeps the route-change rebuild on Android 10 too.
        if (Build.VERSION.SDK_INT < Build.VERSION_CODES.Q) return failed("needs Android 10 or later");
        if (spdif && !renderer.outputTakesSpdif()) return spdifFailed("the output takes no IEC 61937");
        int encoding = spdif ? AudioFormat.ENCODING_IEC61937 : AudioPassthrough.encoding(codec);
        int mask = spdif ? AudioFormat.CHANNEL_OUT_STEREO : AudioPassthrough.channelMask(renderer.channels);
        AudioTrack created;
        try {
            int least = renderer.minEncodedBuffer(mask, encoding);
            if (spdif && least <= 0) return spdifFailed("no buffer for IEC 61937: " + least);
            // Whole bursts, and four of them: a receiver that runs dry goes silent until it finds the format again.
            bufferBytes = spdif ? Math.max(4, (least + Spdif.BURST_BYTES - 1) / Spdif.BURST_BYTES) * Spdif.BURST_BYTES
                    : Math.max(least, 2 * AudioPassthrough.MAX_FRAME_BYTES);
            created = renderer.createEncodedTrack(encoding, mask, bufferBytes);
        } catch (RuntimeException e) {
            synchronized (muteLock) {
                track = null;
                mutedPaused = false;
                flushBeforeResume = false;
                muteGeneration++;
            }
            if (spdif) return spdifFailed(String.valueOf(e.getMessage()));
            return failed("the audio output refused " + AudioPassthrough.names(codec) + ": " + e.getMessage());
        }
        synchronized (muteLock) {
            track = created;
            flushBeforeResume = false;
            muteGeneration++;
            if (renderer.isEffectivelyMuted()) {
                mutedPaused = true;
                renderer.pauseAndFlushEncodedTrack(created);
            } else {
                mutedPaused = false;
            }
        }
        routeWaitUntil = renderer.uptimeMillis() + ROUTE_WAIT_MS;
        LimeLog.info("Audio output: " + AudioPassthrough.names(codec) + (spdif ? " passthrough in IEC 61937, " : " passthrough, ") + renderer.channels + " channels");
        report();
        return 0;
    }

    // The stream starts all the same, silent: play() tries again, and then has it start over with Opus.
    private int spdifFailed(String reason) {
        LimeLog.warning("Audio passthrough: no IEC 61937 track: " + reason);
        if (++spdifFailures >= SPDIF_TRIES) spdifRefused = true;
        return 0;
    }

    // Loud: the log, the problem report and the stream's message line. Returns setup's error.
    private int failed(String reason) {
        LimeLog.severe("Audio passthrough: " + reason);
        ProblemReport.setAudioDiagnostics("AudioTrack passthrough failed: codec=" + AudioPassthrough.names(codec) +
                ", channels=" + renderer.channels + ", " + reason);
        if (!failureShown) {
            failureShown = true;
            MoonBridge.bridgeClDisplayMessage("Audio passthrough failed: " + reason + ". Turn off Audio passthrough to hear Opus.");
        }
        return -1;
    }

    /** Moves the playing track to {@code device}; one that does not take the format ends it, and it is made again. */
    void moveTo(AudioDeviceInfo device) {
        if (spdif && !renderer.outputTakesSpdif()) {
            LimeLog.warning("Audio passthrough: the output picked takes no IEC 61937");
            releaseTrackOnly();
            spdifRefused = true;
            return;
        }
        AudioOutputSupport.moveTrack(track, device);
    }

    private void report() {
        AudioTrack current = track;
        int routed = -1;
        if (current != null) {
            try {
                AudioDeviceInfo device = current.getRoutedDevice();
                if (device != null) routed = device.getType();
            } catch (RuntimeException ignored) {}
        }
        ProblemReport.setAudioDiagnostics("AudioTrack passthrough: codec=" + AudioPassthrough.names(codec) +
                ", channels=" + renderer.channels + (spdif ? " in IEC 61937" : "") + ", bufferBytes=" + bufferBytes +
                ", route=" + AudioDiagnostics.route(routed, new int[0]) + ", " +
                AudioDiagnostics.drops(renderer.lateDropped, renderer.droppedWrites));
    }

    @RequiresApi(Build.VERSION_CODES.Q)
    static AudioTrack createTrack(int encoding, int channelMask, int bufferBytes) {
        return createTrack(encoding, channelMask, bufferBytes, null);
    }

    @RequiresApi(Build.VERSION_CODES.Q)
    static AudioTrack createTrack(int encoding, int channelMask, int bufferBytes, AudioDeviceInfo preferredDevice) {
        AudioTrack created = new AudioTrack.Builder()
                .setAudioFormat(AudioPassthrough.format(encoding, channelMask))
                .setAudioAttributes(AudioPassthrough.attributes())
                .setTransferMode(AudioTrack.MODE_STREAM)
                .setBufferSizeInBytes(bufferBytes)
                .build();
        if (preferredDevice != null) {
            created.setPreferredDevice(preferredDevice);
        }
        return startTrack(created);
    }

    static AudioTrack startTrack(AudioTrack created) {
        try {
            created.play();
        } catch (RuntimeException e) {
            created.release();
            throw e;
        }
        return created;
    }

    /** Immediately silences queued compressed frames when local mute activates off the audio thread. */
    void onLocalMuteChanged() {
        synchronized (muteLock) {
            AudioTrack current = track;
            if (!active && current == null) return;
            if (renderer.isEffectivelyMuted() && !mutedPaused) {
                mutedPaused = true;
                muteGeneration++;
                if (writesInFlight > 0) {
                    flushBeforeResume = true;
                }
                renderer.pauseAndFlushEncodedTrack(current);
            }
        }
    }

    // A lost frame never reaches here: the sink hears a gap, never a broken frame.
    void play(byte[] frame, int length) {
        if (spdif && !spdifRefused) {
            Boolean takes = track == null ? null : renderer.routeTakesSpdif(track);
            if (Boolean.TRUE.equals(takes)) {
                spdifFailures = 0;
            } else if (takes == null) {
                if (track != null && renderer.uptimeMillis() < routeWaitUntil) return;
            } else {
                // Android moved the track on its own.
                releaseTrackOnly();
                spdifFailed("the sound went to an output without it");
            }
        }
        if (spdifRefused) {
            if (!spdifRefusalTold && onSpdifRefused != null) onSpdifRefused.run();
            spdifRefusalTold = true;
            return;
        }
        final long gen;
        final AudioTrack targetTrack;
        synchronized (muteLock) {
            if (renderer.isEffectivelyMuted()) {
                if (!mutedPaused) {
                    mutedPaused = true;
                    muteGeneration++;
                    renderer.pauseAndFlushEncodedTrack(track);
                }
                return;
            }
            if (mutedPaused) {
                if (flushBeforeResume) {
                    flushBeforeResume = false;
                    renderer.pauseAndFlushEncodedTrack(track);
                }
                mutedPaused = false;
                renderer.resumeEncodedTrack(track);
            }
            // Check late-drop before incrementing writesInFlight so dropped frames skip tracking.
            if (renderer.pendingAudioMs() >= LATE_BOUND_MS) {
                renderer.lateDropped++;
                return;
            }
            gen = muteGeneration;
            targetTrack = track;
            writesInFlight++;
        }
        int written = 0;
        boolean mutedDuringWrite = false;
        try {
            written = renderer.writeEncoded(frame, length);
        } finally {
            synchronized (muteLock) {
                writesInFlight--;
                if (muteGeneration != gen || renderer.isEffectivelyMuted()) {
                    mutedDuringWrite = true;
                    AudioTrack current = track;
                    if (current == targetTrack && (current != null || active)) {
                        if (written > 0 || brokenBurst || !mutedPaused) {
                            mutedPaused = true;
                            muteGeneration++;
                            renderer.pauseAndFlushEncodedTrack(current);
                            if (writesInFlight == 0) {
                                flushBeforeResume = false;
                            }
                        } else if (writesInFlight == 0) {
                            flushBeforeResume = false;
                        }
                    } else if (writesInFlight == 0) {
                        flushBeforeResume = false;
                    }
                } else if (brokenBurst && track == targetTrack) {
                    renderer.pauseAndFlushEncodedTrack(targetTrack);
                    if (!renderer.playbackStopping()) renderer.resumeEncodedTrack(targetTrack);
                }
                brokenBurst = false;
            }
        }
        if (written == length) return;
        if (mutedDuringWrite) {
            // Write unblocked because local mute paused and flushed the track concurrently.
            return;
        }
        renderer.droppedWrites++;
        long now = renderer.uptimeMillis();
        if (written == AudioTrack.ERROR_DEAD_OBJECT && now >= nextRecreateAt) {
            // A route change ends a compressed track; the new route may not take the format.
            nextRecreateAt = now + AudioTrackBackend.TRACK_RECREATE_INTERVAL_MS;
            LimeLog.warning("Passthrough AudioTrack disconnected; recreating it");
            releaseTrackOnly();
            buildTrack();
        } else if (now >= nextWriteWarningAt) {
            nextWriteWarningAt = now + AudioTrackBackend.TRACK_RECREATE_INTERVAL_MS;
            LimeLog.warning("Passthrough AudioTrack write failed: " + written + " of " + length + " bytes; dropping the frame");
            report();
        }
    }

    void abortWrite() {
        AudioTrack activeTrack = track;
        if (activeTrack != null) {
            try {
                activeTrack.pause();
                activeTrack.flush();
            } catch (IllegalStateException ignored) {
            }
        }
    }

    // Blocking and whole: a compressed track takes only complete frames.
    int write(byte[] frame, int length) {
        AudioTrack current = track;
        if (current == null) return AudioTrack.ERROR_DEAD_OBJECT;
        if (spdif) {
            if (!Spdif.pack(frame, length, burst)) return 0;
            int offset = 0, written = 0;
            while (offset < burst.length) {
                written = current.write(burst, offset, burst.length - offset, AudioTrack.WRITE_BLOCKING);
                if (written <= 0) break;
                offset += written;
            }
            if (offset == burst.length) return length;
            brokenBurst = offset > 0;
            return written;
        }
        return current.write(frame, 0, length, AudioTrack.WRITE_BLOCKING);
    }

    private void releaseTrackOnly() {
        AudioTrack oldTrack;
        synchronized (muteLock) {
            oldTrack = track;
            track = null;
            mutedPaused = false;
            flushBeforeResume = false;
            muteGeneration++;
        }
        AudioOutputSupport.releaseTrack(oldTrack, "Passthrough AudioTrack was already stopped during release");
    }

    void release() {
        active = false;
        releaseTrackOnly();
    }
}

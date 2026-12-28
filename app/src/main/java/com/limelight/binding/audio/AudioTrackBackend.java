package com.limelight.binding.audio;

import android.content.Context;
import android.media.AudioDeviceInfo;
import android.media.AudioTrack;
import android.os.Build;

import androidx.annotation.RequiresApi;

import com.limelight.LimeLog;
import com.limelight.utils.ProblemReport;

/**
 * PCM {@link AudioTrack} output backend for {@link AndroidAudioRenderer}.
 * Manages track construction, adaptive buffer tuning, dead-track recovery, equalizer sessions,
 * and AudioTrack diagnostics reporting.
 */
final class AudioTrackBackend {
    // A dead track is rebuilt at most this often; every other failure only drops one buffer.
    static final long TRACK_RECREATE_INTERVAL_MS = 1000;
    // If an AudioTrack accepts writes while getPlaybackHeadPosition() stays frozen at 0 for this
    // long (e.g. a stalled Direct HDMI track after an AVR re-lock), recreate it once.
    static final long STALLED_HEAD_RECREATE_MS = 750;
    // Before Android 7.0, write() returns the native status for a dead track (DEAD_OBJECT is -32)
    // instead of ERROR_DEAD_OBJECT. A run of dropped buffers rebuilds the track there too.
    private static final int FAILED_WRITES_BEFORE_RECREATE = 5;

    private final AndroidAudioRenderer renderer;
    private final Context context;
    private final boolean enableAudioFx;
    // Serializes reading/applying local gain against AudioTrack publication in build() and
    // teardown in release() so recreation can never overwrite a concurrent mute/unmute.
    private final Object gainLock = new Object();

    private volatile AudioTrack track;
    // Samples the current AudioTrack accepted; its playback head gives what it still holds.
    private long samplesWritten;
    private long firstWrittenAtMs;
    private boolean headAdvanced;
    private boolean stalledHeadRecreated;
    private boolean audioFxSessionOpen;
    // The stream wants equalizers on its track: from start() until stop(), across track rebuilds.
    private boolean audioFxWanted;
    private long nextRecreateAt, nextWriteWarningAt;
    private int failedWrites;
    // A display mode switch can replace the HDMI sink just after play(), without failing a write.
    private static final int STARTUP_REPORTS = 6;
    private int routeChecks, lastHdmi, retriedHdmi;
    private int listedChannels;
    // What the AudioTrack really got, for the problem report: granted mode, output burst, smallest buffer we allow.
    private int perfMode = -1, outputBurst, floorFrames, minBufferFrames;

    AudioTrackBackend(AndroidAudioRenderer renderer, Context context, boolean enableAudioFx) {
        this.renderer = renderer;
        this.context = context;
        this.enableAudioFx = enableAudioFx;
    }

    AudioTrack current() {
        return track;
    }

    /** Moves the playing track to {@code device}, or back to Android's own choice with null. */
    void moveTo(AudioDeviceInfo device) {
        AudioOutputSupport.moveTrack(track, device);
        beginRouteChecks();
    }

    private void beginRouteChecks() {
        routeChecks = renderer.channels > 2 && !renderer.isPlacedHere() ? STARTUP_REPORTS : 0;
        lastHdmi = retriedHdmi = listedChannels = 0;
        renderer.refreshRoute(-1);
    }

    /** Follow HDMI replacement on the existing surround track. Never stop, flush or change its format. */
    int refreshRoute(String preference, int[][] attached) {
        AudioDeviceInfo routed;
        try {
            routed = track == null ? null : track.getRoutedDevice();
        } catch (RuntimeException unavailable) {
            return -1;
        }
        int type = routed == null ? -1 : routed.getType();
        if (routeChecks == 0) return type;
        int previous = lastHdmi;
        if (routed != null) {
            if (AudioOutputSupport.isHdmi(type)) lastHdmi = routed.getId();
            else if (lastHdmi != 0 && (!AudioOutputSupport.OUTPUT_AUTO.equals(preference)
                    || !AudioOutputSupport.routedToController(context, routed))) lastHdmi = 0;
        }
        int maximum = 0;
        try {
            // Android can include Dolby in these counts. They describe the sink, not the wire format.
            if (routed != null) {
                for (int count : routed.getChannelCounts()) maximum = Math.max(maximum, count);
            }
        } catch (RuntimeException unavailable) {
            // Some devices do not report the new sink's formats while it is connecting.
        }
        if (previous != lastHdmi || maximum != listedChannels) {
            listedChannels = maximum;
            LimeLog.info("AudioTrack: " + renderer.channels + " channels, routed " + AudioDiagnostics.typeName(type)
                    + (maximum == 0 ? ", output channels unknown" : ", output lists up to " + maximum + " channels"));
        }
        // The first buffer report can immediately follow play(). Let Android finish choosing its route.
        if (routeChecks < STARTUP_REPORTS) followHdmi(preference, attached);
        return type;
    }

    private void followHdmi(String preference, int[][] attached) {
        boolean automatic = AudioOutputSupport.OUTPUT_AUTO.equals(preference);
        if (automatic ? lastHdmi == 0 : !AudioOutputSupport.OUTPUT_HDMI.equals(preference)) return;
        int replacement = 0;
        for (int[] output : attached) {
            if (!AudioOutputSupport.isHdmi(output[1])) continue;
            if (output[0] == lastHdmi || output[0] == retriedHdmi) return;
            replacement = output[0];
        }
        if (replacement == 0) return;
        // Automatic normally returns null. Preserve its exception for a USB controller that would
        // take over the sound, and remember the actual choice when more than one HDMI output exists.
        AudioDeviceInfo target = renderer.preferredOutputDevice();
        if (!automatic && (target == null || !AudioOutputSupport.isHdmi(target.getType()))) return;
        if (target != null) replacement = target.getId();
        if (replacement == retriedHdmi || replacement == lastHdmi) return;
        retriedHdmi = replacement;
        LimeLog.info("AudioTrack: requesting the surround output again (" + preference + ")");
        AudioOutputSupport.moveTrack(track, target);
    }

    /** Applies client-side local stream gain ({@code 0.0f..=1.0f}) to the active PCM AudioTrack. */
    void applyCurrentVolume() {
        synchronized (gainLock) {
            AudioTrack current = track;
            if (current == null) return;
            setTrackVolume(current, renderer.effectiveLocalGain());
        }
    }

    private void publishTrackWithCurrentGain(AudioTrack created) {
        synchronized (gainLock) {
            track = created;
            float gain = renderer.effectiveLocalGain();
            if (gain < 1.0f) {
                setTrackVolume(created, gain);
            }
        }
    }

    private static void setTrackVolume(AudioTrack target, float gain) {
        float clamped = Math.max(0.0f, Math.min(1.0f, gain));
        try {
            target.setVolume(clamped);
        } catch (IllegalStateException | UnsupportedOperationException ignored) {
        }
    }

    void delayNextRecreate(long now) {
        nextRecreateAt = now + TRACK_RECREATE_INTERVAL_MS;
    }

    void resetSessionState() {
        stalledHeadRecreated = false;
        nextRecreateAt = 0;
        nextWriteWarningAt = 0;
        failedWrites = 0;
    }

    /** Frames the fixed Sound buffer floor needs, with one output period; 0 for Automatic. */
    private int soundFloorFrames() {
        int period = outputBurst > 0 ? outputBurst : Math.max(1, renderer.samplesPerFrame);
        return AudioBufferPolicy.soundBufferFrames(renderer.sampleRate, renderer.soundBufferMs, period);
    }

    /** Android's spatial sound is slow enough without a full buffer in front of it; returns what the track now holds. */
    @RequiresApi(Build.VERSION_CODES.S)
    private int shortenPlaced(AudioTrack created, int full) {
        floorFrames = Math.max(AudioBufferPolicy.placedTrackFrames(full, renderer.sampleRate, outputBurst),
                Math.min(full, soundFloorFrames()));
        int applied = created.setBufferSizeInFrames(floorFrames);
        if (applied <= 0) return full;
        // Before Android 12 the track would wait for the whole capacity and never start.
        created.setStartThresholdInFrames(applied);
        renderer.bufferPolicy = AudioBufferPolicy.forTrack(
                AudioBufferPolicy.trackStepFrames(false, renderer.samplesPerFrame, outputBurst), full, floorFrames,
                applied, created.getUnderrunCount(), renderer.uptimeMillis(), full);
        return applied;
    }

    int build() {
        renderer.bufferPolicy = null;
        renderer.reservePolicy = null;
        renderer.stallWatch = null;
        renderer.reserveFrames = 0;
        samplesWritten = 0;
        firstWrittenAtMs = 0;
        headAdvanced = false;
        renderer.lastBufferCheckMs = 0;
        int frameBytes = renderer.channels * 2;
        int bytesPerFrame = renderer.samplesPerFrame * frameBytes;
        boolean multichannel = !AudioBufferPolicy.allowTrackLowLatency(renderer.channels);
        int minBytes = Math.max(0, renderer.minBufferBytes());

        // We're not supposed to request less than the minimum
        // buffer size for our buffer, but it appears that we can
        // do this on many devices and it lowers audio latency.
        // We'll try the small buffer size first and if it fails,
        // use the recommended larger buffer size.

        for (int i = 0; i < 4; i++) {
            // 0/1: low-latency small/large buffer; 2/3: standard small/large buffer.
            boolean lowLatency = i < 2;
            int bufferSize = (i % 2 == 0)
                    ? bytesPerFrame * 2
                    : (((Math.max(minBytes, bytesPerFrame * 2) + (bytesPerFrame - 1)) / bytesPerFrame) * bytesPerFrame);

            // Skip low latency options if multichannel (fast mixer is stereo-only), hardware sample
            // rate doesn't match, or audio effects are enabled.
            if (lowLatency && (multichannel || renderer.nativeRate != renderer.sampleRate || enableAudioFx)) continue;

            try {
                int minFrames = minBytes / frameBytes;
                perfMode = -1;
                minBufferFrames = minFrames;
                outputBurst = renderer.outputFramesPerBuffer();
                int soundFloor = soundFloorFrames();
                floorFrames = 0;
                AudioTrack created;
                if (multichannel) {
                    // Multichannel HDMI/AVR (e.g. Shield TV Android 11 DirectOutputThread): allocate at
                    // max(bufferSize, minBufferBytes) aligned to frame size and never shrink below
                    // capacity via setBufferSizeInFrames() or tuneBuffer(), avoiding API < 31
                    // startThreshold deadlocks. Only a track Android places, on 31 and up, is shorter.
                    int minBytesForFloor = Math.max(minBytes, Math.max(minFrames, soundFloor) * frameBytes);
                    int capacityBytes = AudioBufferPolicy.multichannelTrackBufferBytes(bufferSize, minBytesForFloor, frameBytes);
                    bufferSize = capacityBytes;
                    created = renderer.createAudioTrack(renderer.channelConfig, renderer.sampleRate, capacityBytes, false);
                    publishTrackWithCurrentGain(created);
                    renderer.setReserve(capacityBytes / frameBytes);
                    perfMode = renderer.trackPerformanceMode();
                    floorFrames = Math.max(Math.max(renderer.samplesPerFrame * 2, minFrames), soundFloor);
                    int granted = created.getBufferSizeInFrames();
                    if (granted <= 0) granted = capacityBytes / frameBytes;
                    if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.S && renderer.isPlacedHere()) {
                        granted = shortenPlaced(created, granted);
                    }
                    renderer.setReserve(granted);
                } else {
                    // The granted path is unknown until the track exists, so size for the normal mixer,
                    // and leave room for the fixed Sound buffer floor plus one output period.
                    int capacityBytes = Math.max(bufferSize, AudioBufferPolicy.trackCapacityFrames(
                            renderer.samplesPerFrame, Math.max(minFrames, soundFloor), outputBurst) * frameBytes);
                    created = renderer.createAudioTrack(renderer.channelConfig, renderer.sampleRate, capacityBytes, lowLatency);
                    publishTrackWithCurrentGain(created);
                    renderer.setReserve(capacityBytes / frameBytes);
                    // The framework may refuse the fast path. Such a track runs on the normal mixer, whose
                    // period is far above two packets, so the buffer must not go below its own minimum.
                    perfMode = renderer.trackPerformanceMode();
                    floorFrames = Math.max(AudioBufferPolicy.trackFloorFrames(Build.VERSION.SDK_INT, perfMode, lowLatency,
                            renderer.samplesPerFrame, minFrames, outputBurst), soundFloor);
                    boolean fast = AudioBufferPolicy.trackIsFast(Build.VERSION.SDK_INT, perfMode, lowLatency);
                    int actual = created.setBufferSizeInFrames(Math.max(bufferSize / frameBytes, floorFrames));
                    int granted = actual > 0 ? actual : created.getBufferSizeInFrames();
                    renderer.bufferPolicy = AudioBufferPolicy.forTrack(
                            AudioBufferPolicy.trackStepFrames(fast, renderer.samplesPerFrame, outputBurst),
                            created.getBufferCapacityInFrames(), floorFrames,
                            granted, created.getUnderrunCount(), renderer.uptimeMillis(),
                            AudioBufferPolicy.maxReserveFrames(renderer.sampleRate));
                    renderer.setReserve(granted);
                }
                if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.M) {
                    AudioDeviceInfo preferred = renderer.preferredOutputDevice();
                    if (preferred != null) {
                        if (!created.setPreferredDevice(preferred)) {
                            LimeLog.warning("AudioTrack: Android refused the preferred output before playback");
                        }
                    }
                }
                created.play();
                beginRouteChecks();

                // Successfully created working AudioTrack. We're done here.
                LimeLog.info("Audio track configuration: " + bufferSize + " " + lowLatency + ", buffer " + renderer.reserveFrames +
                        " frames (limit " + (renderer.bufferPolicy != null ? renderer.bufferPolicy.limit() : renderer.reserveFrames) + ")" +
                        pathDetails());
                ProblemReport.setAudioDiagnostics(AudioOutputSupport.trackSetupDiagnostics(
                        renderer.sampleRate, renderer.channels, renderer.samplesPerFrame,
                        bufferSize, lowLatency, pathDetails(), renderer.outputDetails()));
                break;
            } catch (Exception e) {
                // Try to release the AudioTrack if we got far enough
                e.printStackTrace();
                AudioTrack failed;
                synchronized (gainLock) {
                    failed = track;
                    track = null;
                }
                try {
                    if (failed != null) {
                        failed.release();
                    }
                } catch (Exception ignored) {}
            }
        }

        if (track == null) {
            // Couldn't create any audio track for playback
            renderer.reserveFrames = 0;
            return -2;
        }

        return 0;
    }

    void abortWrite() {
        AudioTrack active = track;
        if (active != null) {
            try {
                active.pause();
                active.flush();
            } catch (IllegalStateException ignored) {
            }
        }
    }

    int write(short[] audioData, int offset, int length) {
        AudioTrack current = track;
        // A failed recreation leaves no track. Treat that like a dead one so recovery is retried.
        return current == null ? AudioTrack.ERROR_DEAD_OBJECT : current.write(audioData, offset, length);
    }

    // Returns false when the rest of this buffer was dropped. The caller keeps playing the next one.
    boolean writeFully(short[] audioData, int length) {
        int offset = 0;
        boolean recreated = false;
        while (offset < length) {
            int written = renderer.writeAudioTrack(audioData, offset, length - offset);
            if (written > 0 && written <= length - offset) {
                if (samplesWritten == 0) {
                    firstWrittenAtMs = renderer.uptimeMillis();
                }
                offset += written;
                samplesWritten += written;
            }
            else if ((written == AudioTrack.ERROR_DEAD_OBJECT || failedWrites + 1 >= FAILED_WRITES_BEFORE_RECREATE) &&
                    !recreated && renderer.uptimeMillis() >= nextRecreateAt) {
                // A route change can invalidate AudioTrack. Retry only the unwritten samples,
                // at most once per buffer and once a second so a broken output cannot spin on this thread.
                recreated = true;
                failedWrites = 0;
                nextRecreateAt = renderer.uptimeMillis() + TRACK_RECREATE_INTERVAL_MS;
                LimeLog.warning(written == AudioTrack.ERROR_DEAD_OBJECT ?
                        "AudioTrack disconnected; recreating audio output" :
                        "AudioTrack writes keep failing: " + written + "; recreating audio output");
                if (!renderer.recreateAudioTrack()) {
                    LimeLog.warning("Unable to recreate AudioTrack");
                    return false;
                }
            }
            else {
                failedWrites++;
                long now = renderer.uptimeMillis();
                if (now >= nextWriteWarningAt) {
                    nextWriteWarningAt = now + TRACK_RECREATE_INTERVAL_MS;
                    LimeLog.warning("AudioTrack write made no progress or failed: " + written + "; dropping buffer");
                }
                return false;
            }
        }
        failedWrites = 0;
        return true;
    }

    boolean recreate() {
        release();
        if (renderer.setupAudioTrack() != 0) {
            return false;
        }
        // Also after an earlier attempt failed and closed the session with the old track.
        if (audioFxWanted) {
            setAudioFxSession(true);
        }
        return true;
    }

    boolean checkStalledPlaybackHead(long now) {
        AudioTrack current = track;
        if (headAdvanced || current == null || samplesWritten == 0 || stalledHeadRecreated) {
            return false;
        }
        int head;
        try {
            head = current.getPlaybackHeadPosition();
        } catch (RuntimeException e) {
            return false;
        }
        if (head != 0) {
            headAdvanced = true;
            stalledHeadRecreated = false;
            return false;
        }
        long stalledMs = now - firstWrittenAtMs;
        if (stalledMs < STALLED_HEAD_RECREATE_MS || now < nextRecreateAt) {
            return false;
        }
        stalledHeadRecreated = true;
        nextRecreateAt = now + TRACK_RECREATE_INTERVAL_MS;
        LimeLog.warning("AudioTrack playback head stayed at 0 for " + stalledMs +
                " ms after writes; recreating audio output");
        if (!renderer.recreateAudioTrack()) {
            LimeLog.warning("Unable to recreate stalled AudioTrack");
            return false;
        }
        return true;
    }

    int queuedFrames(int channels) {
        AudioTrack current = track;
        if (current == null || channels <= 0) return 0;
        try {
            int head = current.getPlaybackHeadPosition();
            if (head != 0) {
                headAdvanced = true;
                stalledHeadRecreated = false;
            } else if (!headAdvanced) {
                // Playback head has not moved yet (e.g. HDMI AVR re-locking LPCM on reconnect):
                // do not report an unbounded unstarted backlog to dropLate / driftTrim.
                return 0;
            }
            // Both counters wrap at 32 bits alike; the difference stays right.
            return Math.max(0, (int)(samplesWritten / channels) - head);
        } catch (RuntimeException e) {
            return 0;
        }
    }

    void tune(long now) {
        AudioTrack current = track;
        if (current == null) return;
        if (routeChecks > 0) {
            renderer.refreshRoute(-1);
            routeChecks--;
        }
        int underruns = current.getUnderrunCount();
        if (renderer.bufferPolicy != null) {
            int target = renderer.bufferPolicy.sample(underruns, now);
            if (target != current.getBufferSizeInFrames()) {
                int applied = current.setBufferSizeInFrames(target);
                renderer.bufferPolicy.applied(applied);
                renderer.setReserve(applied > 0 ? applied : current.getBufferSizeInFrames());
                LimeLog.info("AudioTrack buffer " + renderer.reserveFrames + " frames, underruns " + underruns);
            }
        }
        report(underruns);
    }

    void reportCurrent() {
        if (track != null) {
            report(track.getUnderrunCount());
        }
    }

    private void report(int underruns) {
        if (routeChecks == 0) renderer.resolveRoute(-1);
        ProblemReport.setAudioDiagnostics(AudioOutputSupport.trackDiagnostics(
                renderer.sampleRate, renderer.channels, renderer.samplesPerFrame,
                track.getBufferSizeInFrames(), track.getBufferCapacityInFrames(), underruns,
                pathDetails(), renderer.outputDetails()));
    }

    String summary() {
        return track != null ? "AudioTrack, underruns " + track.getUnderrunCount() : null;
    }

    void setAudioFxWanted(boolean wanted) {
        audioFxWanted = wanted;
        setAudioFxSession(wanted);
    }

    private void setAudioFxSession(boolean open) {
        if (!enableAudioFx || track == null || audioFxSessionOpen == open) return;
        AudioOutputSupport.sendAudioFxSession(context, track, open);
        audioFxSessionOpen = open;
    }

    void release() {
        setAudioFxSession(false);
        AudioTrack oldTrack;
        synchronized (gainLock) {
            oldTrack = track;
            track = null;
        }
        samplesWritten = 0;
        firstWrittenAtMs = 0;
        headAdvanced = false;
        renderer.bufferPolicy = null;
        AudioOutputSupport.releaseTrack(oldTrack, "AudioTrack was already stopped during release");
    }

    private String pathDetails() {
        return ", perfMode=" + AudioBufferPolicy.perfModeName(perfMode) + ", outputBurst=" + outputBurst +
                ", minBufferFrames=" + minBufferFrames + ", floorFrames=" + floorFrames +
                (listedChannels > 0 ? ", outputListedMaxChannels=" + listedChannels : "") +
                (renderer.passthroughPcm ? ", passthroughPcm=true" : "");
    }
}

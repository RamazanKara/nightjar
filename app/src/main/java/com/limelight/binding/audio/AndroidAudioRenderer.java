package com.limelight.binding.audio;

import android.content.Context;
import android.media.AudioDeviceInfo;
import android.media.AudioFormat;
import android.media.AudioManager;
import android.media.AudioTrack;
import android.os.Build;
import android.os.SystemClock;

import androidx.annotation.RequiresApi;

import com.limelight.LimeLog;
import com.limelight.computers.HostSoundMemory;
import com.limelight.R;
import com.limelight.nvstream.av.audio.AudioRenderer;
import com.limelight.nvstream.jni.MoonBridge;
import com.limelight.utils.ProblemReport;

/**
 * Android audio renderer supporting low-latency native AAudio, PCM {@link AudioTrack} fallback,
 * controller headphone routing, and AC3/E-AC3 passthrough.
 */
public class AndroidAudioRenderer implements AudioRenderer {

    private final Context context;
    private final boolean enableAudioFx;
    private volatile String audioOutputDevice;
    // Another output was picked while the stream plays; the audio thread moves the sound there.
    private volatile boolean outputPicked;
    // Publish ID and generation together so an away-and-back switch cannot look like a stable mode.
    record VideoMode(int id, int generation) {}
    volatile VideoMode videoMode = new VideoMode(0, 0);
    // "Play sound as media": AudioOutputSupport.pcmAttributes.
    private final boolean asMedia;
    // "Sound buffer" fixed floor in ms; 0 for Automatic.
    final int soundBufferMs;
    public interface HeadphoneSink {
        boolean write(short[] pcm, int length, float volume);
        // Lets the audio thread skip AudioService volume reads while no headset route exists.
        default boolean active() { return true; }
    }
    private final HeadphoneSink headphoneSink;
    private final AudioTrackBackend audioTrack;
    private final AudioEncodedOutput encodedOutput;
    private long volumeReadAt;
    private float streamVolume = 1;
    // Client-side local stream gain (0.0f..=1.0f) and quick mute, independent of host software.
    private volatile float localVolume = 1.0f;
    private volatile boolean localMuted;
    // Last gain applied to the AAudio stream so mute/volume transitions ramp smoothly with zero click.
    private float appliedNativeGain = 1.0f;
    private short[] scaledPcm = new short[0];
    private short[] stereo;

    private volatile long nativeAudio;
    private volatile SpatialSound spatialSound;
    // Guards the native output's lifetime against abortNativeAudio, which stop() and cleanup() call
    // without the renderer monitor while a write that holds it waits on a stalled output. Never held
    // across a write.
    private final Object nativeLock = new Object();
    // stop() or cleanup() was called: a write the abort cut short is no disconnect to reopen from.
    private volatile boolean stopRequested;
    // The AudioTrack buffer, or the AAudio device buffer (hardware xruns; its starvation means fallback).
    AudioBufferPolicy bufferPolicy;
    // AAudio only: the jitter reserve in the ring ahead of the stream (network starvation, never fallback).
    AudioBufferPolicy reservePolicy;
    private HostSoundMemory soundMemory;
    AudioBufferPolicy.StallWatch stallWatch;
    // What the output holds at most for jitter, in frames: the ring's reserve or the track's buffer.
    int reserveFrames;
    // The native reserve growth limit last given to the ring's gap classifier.
    int appliedReserveLimit;
    private boolean reserveStarvationShown;
    private int largestReserveFrames;
    // The AAudio underruns the log last showed: each new one is logged, a stall too, which leaves the reserve as it is.
    private int loggedUnderruns;
    long lastBufferCheckMs;
    int channelConfig, sampleRate, samplesPerFrame, channels;
    boolean passthroughPcm;
    private int spdifRouteId = -1;  // The last output that takes bursts.
    private boolean stopped;
    // Buffers that never played, for the problem report: over the 40 ms queue bound, or refused by the output.
    long lateDropped, droppedWrites, nextDropReportAt;
    // Cached at setup: the native rate is a cross-process call and the route changes only with the output.
    int nativeRate;
    private String routes = "unknown";
    private boolean routeResolved;
    private int routeRetries;
    // Clock drift: packets trimmed, and the last one's start, which the next written packet fades in from.
    private final AudioBufferPolicy.DriftTrim driftTrim = new AudioBufferPolicy.DriftTrim();
    private long driftTrimmed;
    // A stall or a drifting clock drops or trims packet after packet; each kind logs one line a second.
    private final AudioDiagnostics.Paced trimLog = new AudioDiagnostics.Paced();
    private final AudioDiagnostics.Paced lateLog = new AudioDiagnostics.Paced();
    private short[] trimHead = new short[0];
    private short[] rawHeadScratch = new short[0];
    private int trimHeadSamples;
    // AAudio reopens after a disconnect: when the last one was, and how many came right after the one before.
    private long lastReopenAt = Long.MIN_VALUE / 2;
    private int quickReopens;
    // Native writes in a row that stalled. A callback that stops for good without an error callback
    // (AAudio still reporting the stream started) stalls every write: after MAX_NATIVE_STALLS
    // (about 300 ms of buffers dropped) the stream is taken for stopped and reopened.
    private int nativeStalls;
    static final int MAX_NATIVE_STALLS = 3;
    // Bounded backoff when AAudio disconnects (e.g. BT/USB-C reconnect): retry before falling back.
    static final int REOPEN_MAX_ATTEMPTS = 3;
    static final long REOPEN_RETRY_DELAY_MS = 100;

    private static native long nativeOpenAudio(int sampleRate, int channels, int channelMask, long concealer, int preferredDeviceId,
                                               boolean placed, boolean media);
    /**
     * nativeWriteAudio's answers: the buffer is in the ring; the AAudio callback took nothing for
     * 100 ms while the stream still runs (a short stall: the rest of the buffer is dropped, the
     * stream and its tuned reserve stay); the stream stopped or disconnected and must be reopened.
     */
    static final int NATIVE_WRITE_DONE = 0, NATIVE_WRITE_STALLED = 1, NATIVE_WRITE_STOPPED = 2;
    // The packed status of nativeAudioDirectSubmit and nativeAudioArraySubmit (bits 0-7 of their
    // jlong results): the write outcomes above, plus the per-packet policy decisions made in the
    // same JNI crossing.
    static final int NATIVE_DIRECT_DONE = 0, NATIVE_DIRECT_STALLED = 1, NATIVE_DIRECT_STOPPED = 2,
            NATIVE_DIRECT_LATE_SKIPPED = 3, NATIVE_DIRECT_LATE_DROPPED = 4,
            NATIVE_DIRECT_DRIFT_TRIMMED = 5, NATIVE_DIRECT_FALLBACK = 6;
    private static final long DIRECT_STATUS_MASK = 0xFFL;
    private static final int DIRECT_QUEUED_SHIFT = 8;
    private static final int DIRECT_ECHO_MS_SHIFT = 40;
    private static final long DIRECT_ECHO_MS_MASK = 0xFFFFFFL;

    private static native int nativeWriteAudio(long handle, short[] samples, int length);
    private static native int nativeWriteAudioDirect(long handle, long pcmPtr, int frames);
    private static native long nativeAudioDirectSubmit(long handle, long pcmPtr, int frames,
            int pendingMs, int reserveFrames, int lateBoundMs, int trimAfterMs,
            boolean wantEchoMs, boolean needsFallback, float gain);
    private static native long nativeAudioArraySubmit(long handle, short[] samples, int length,
            int pendingMs, int reserveFrames, int lateBoundMs, int trimAfterMs, boolean needsFallback);
    private static native void nativeCopyShorts(long pcmPtr, short[] dst, int count);
    // Only the periodic policy sample consumes the window's minimum fill and long pauses.
    private static native int[] nativeAudioStats(long handle, boolean sample);
    private static native int nativeAudioBuffer(long handle, int frames);
    private static native int nativeAudioReserve(long handle, int frames);
    private static native void nativeAudioReserveLimit(long handle, int frames, int normal, int ceiling);
    private static native int nativeAudioLatencyMillis(long handle);
    private static native int nativeAudioQueued(long handle);
    private static native boolean nativeAudioSkipLate(long handle, int frames, int pendingFrames);
    private static native int nativeAudioCheckAndQueued(long handle, int frames, int pendingFrames);
    private static native void nativeAudioSetLocalGain(long handle, float gain);
    private static native void nativeCloseAudio(long handle);
    private static native void nativeAbortAudio(long handle);

    public AndroidAudioRenderer(Context context, boolean enableAudioFx) {
        this(context, enableAudioFx, null, AudioOutputSupport.OUTPUT_AUTO);
    }

    public AndroidAudioRenderer(Context context, boolean enableAudioFx, HeadphoneSink headphoneSink) {
        this(context, enableAudioFx, headphoneSink, AudioOutputSupport.OUTPUT_AUTO);
    }

    public AndroidAudioRenderer(Context context, boolean enableAudioFx, HeadphoneSink headphoneSink, String audioOutputDevice) {
        this(context, enableAudioFx, headphoneSink, audioOutputDevice, false);
    }

    public AndroidAudioRenderer(Context context, boolean enableAudioFx, HeadphoneSink headphoneSink, String audioOutputDevice,
                                boolean asMedia) {
        this(context, enableAudioFx, headphoneSink, audioOutputDevice, asMedia, 0);
    }

    public AndroidAudioRenderer(Context context, boolean enableAudioFx, HeadphoneSink headphoneSink, String audioOutputDevice,
                                boolean asMedia, int soundBufferMs) {
        this.context = context;
        this.enableAudioFx = enableAudioFx;
        this.audioOutputDevice = AudioOutputSupport.normalizeOutputPreference(audioOutputDevice);
        this.asMedia = asMedia;
        this.soundBufferMs = soundBufferMs;
        this.headphoneSink = headphoneSink;
        this.audioTrack = new AudioTrackBackend(this, context, enableAudioFx);
        this.encodedOutput = new AudioEncodedOutput(this);
    }

    /** Picks another output while the stream plays: the next packet moves the sound there. */
    public void setOutputPreference(String preference) {
        String next = AudioOutputSupport.normalizeOutputPreference(preference);
        if (next.equals(audioOutputDevice)) return;
        audioOutputDevice = next;
        outputPicked = true;
    }

    /** The active video display's mode, or zero when it is off. Only the writer acts on changes. */
    public void noteVideoMode(int modeId) {
        VideoMode previous = videoMode;
        if (previous.id() != modeId) videoMode = new VideoMode(modeId, previous.generation() + 1);
    }

    boolean stillUsingOutput(String preference) {
        return !stopRequested && !outputPicked && preference.equals(audioOutputDevice);
    }

    /** Direct eligibility of this PCM format and usage, not the mixer path actually used or the AVR input. */
    int directEligibility(AudioTrack track) {
        if (Build.VERSION.SDK_INT < Build.VERSION_CODES.Q) return -1;
        try {
            if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU) {
                return AudioManager.getDirectPlaybackSupport(track.getFormat(), track.getAudioAttributes())
                        == AudioManager.DIRECT_PLAYBACK_NOT_SUPPORTED ? 0 : 1;
            }
            return AudioTrack.isDirectPlaybackSupported(track.getFormat(), track.getAudioAttributes()) ? 1 : 0;
        } catch (RuntimeException unavailable) {
            return -1;
        }
    }

    // On the audio thread. Another device can play at another rate, so AAudio opens again on it; a track moves as it plays.
    private synchronized void followPickedOutput() {
        outputPicked = false;
        if (stopped || stopRequested) return;
        LimeLog.info("Audio output: moving to preference " + audioOutputDevice);
        if (nativeAudio != 0) {
            closeNativeAudio();
            driftTrim.reset();
            trimHeadSamples = 0;
            if (openNativeAudio()) return;
            fallbackToAudioTrack("AAudio did not open on the output picked");
            return;
        }
        AudioDeviceInfo preferred = preferredOutputDevice();
        audioTrack.moveTo(preferred);
        encodedOutput.moveTo(preferred);
    }

    /** Resolves the preferred output device fresh on each open/reopen for hot-plug safety (nightjar#285). */
    AudioDeviceInfo preferredOutputDevice() {
        return AudioOutputSupport.findPreferredOutputDevice(context, audioOutputDevice);
    }

    /** Dolby Digital goes out in {@link Spdif} bursts. Before the stream starts. */
    public void setSpdif(boolean spdif) {
        encodedOutput.spdif = spdif;
    }

    /** No output of this stream took the bursts before: Opus from the start. */
    public void refuseSpdif() {
        encodedOutput.spdifRefused = true;
    }

    /** Runs once, on the audio thread, when no output takes the bursts: the stream is silent until it starts again. */
    public void setSpdifRefusedListener(Runnable listener) {
        encodedOutput.onSpdifRefused = listener;
    }

    /** Before a track for bursts is made or moved. */
    boolean outputTakesSpdif() {
        return AudioPassthrough.takesSpdif() && preferredOutputSupports(AudioPassthrough.CODEC_AC3, 2);
    }

    /** Where the track plays now, asked before every burst; null while Android doesn't say. Cheap: no call to another process. */
    Boolean routeTakesSpdif(AudioTrack track) {
        if (track == null) return null;
        try {
            AudioDeviceInfo device = track.getRoutedDevice();
            if (device == null) return null;
            if (device.getId() == spdifRouteId) return true;
            boolean takes = AudioPassthrough.routeTakesSpdif(device.getType(), device.getEncodings(),
                    device.getSampleRates(), device.getChannelCounts(), AudioPassthrough::takesSpdif);
            if (takes) spdifRouteId = device.getId();
            return takes;
        } catch (RuntimeException unavailable) {
            return null;
        }
    }

    int minEncodedBuffer(int channelMask, int encoding) {
        return AudioTrack.getMinBufferSize(sampleRate, channelMask, encoding);
    }

    /** The direct playback probe describes Android's media route, before setPreferredDevice(). */
    public boolean preferredOutputSupports(int codec, int channels) {
        if (encodedOutput.spdif && encodedOutput.spdifRefused) return false;
        AudioDeviceInfo device = preferredOutputDevice();
        if (device == null) return AudioOutputSupport.OUTPUT_AUTO.equals(audioOutputDevice);
        try {
            int[] encodings = device.getEncodings(), rates = device.getSampleRates(), counts = device.getChannelCounts();
            return encodedOutput.spdif ? AudioPassthrough.supportsSpdif(encodings, rates, counts)
                    : AudioPassthrough.supportsOutput(codec, channels, encodings, rates, counts);
        } catch (RuntimeException unavailable) {
            return false;
        }
    }

    /** What to say when the output mixes surround down to stereo, 0 for nothing. hostDolby: {@link MoonBridge#getHostDolby}. */
    public int stereoOutputMessage(int channels, int hostDolby) {
        if (channels <= 2 || isSoundPlaced()) return 0;
        int playable = AudioPassthrough.playableCodecs(channels);
        boolean stereo = AudioOutputSupport.playsStereoOnly(context, audioOutputDevice, asMedia,
                (playable & AudioPassthrough.CODEC_PCM) != 0);
        LimeLog.info("Audio output: " + (stereo ? "stereo only" : "surround, or it doesn't say") + " for " + channels
                + " channels; takes " + AudioPassthrough.names(playable) + " directly, the PC offers "
                + AudioPassthrough.names(hostDolby));
        if (!stereo) return 0;
        for (int codec : new int[] {AudioPassthrough.CODEC_AC3, AudioPassthrough.CODEC_EAC3}) {
            if (!preferredOutputSupports(codec, channels)) playable &= ~codec;
        }
        return stereoOnlyMessage(playable, hostDolby);
    }

    /** For an output that plays stereo only: Dolby helps where both the output and the PC have it. */
    static int stereoOnlyMessage(int playable, int hostDolby) {
        return (playable & hostDolby) != 0 ? R.string.audio_output_dolby_only : R.string.audio_output_stereo_only;
    }

    /** Who places this stream's sound around the player, known before {@link #setup}; null with Spatial sound off. */
    public void setSpatialSound(SpatialSound spatialSound) {
        this.spatialSound = spatialSound;
    }

    /** This device or the PC places the sound around the player. */
    public boolean isSoundPlaced() {
        SpatialSound spatial = spatialSound;
        return spatial != null && spatial.by() != SpatialSound.BY_NOBODY;
    }

    /** Stereo made for headphones: Android must not place it again. */
    private boolean isPlacedByPc() {
        SpatialSound spatial = spatialSound;
        return channels == 2 && spatial != null && spatial.by() == SpatialSound.BY_PC;
    }

    /** Surround this device places around the player, through a normal track. */
    boolean isPlacedHere() {
        SpatialSound spatial = spatialSound;
        return channels > 2 && spatial != null && spatial.by() == SpatialSound.BY_DEVICE;
    }

    boolean isPassthroughPcm() {
        long[] stats = new long[MoonBridge.AUDIO_STATS_FIELDS];
        return MoonBridge.getAudioStreamStats(stats)
                && stats[MoonBridge.AUDIO_STAT_CODEC] == MoonBridge.AUDIO_CODEC_PCM;
    }

    AudioTrack createAudioTrack(int channelConfig, int sampleRate, int bufferSize, boolean lowLatency) {
        return AudioOutputSupport.createPcmTrack(channelConfig, sampleRate, bufferSize, lowLatency, passthroughPcm,
                isPlacedByPc(), asMedia);
    }

    @Override
    public synchronized int setup(MoonBridge.AudioConfiguration audioConfiguration, int sampleRate, int samplesPerFrame) {
        this.sampleRate = sampleRate;
        this.samplesPerFrame = samplesPerFrame;
        this.channels = audioConfiguration.channelCount;
        this.passthroughPcm = isPassthroughPcm();
        // A fresh stream re-derives the offset in refreshRoute(); never carry a prior route's delay in.
        AvSyncOffset.clearAvOffset();
        audioTrack.resetSessionState();
        stopped = false;
        stopRequested = false;
        lastBufferCheckMs = 0;
        reserveStarvationShown = false;
        largestReserveFrames = 0;
        appliedReserveLimit = 0;
        loggedUnderruns = 0;
        nativeRate = nativeOutputRate();

        channelConfig = AudioOutputSupport.channelConfig(audioConfiguration.channelCount);
        if (channelConfig == 0) return -1;

        LimeLog.info("Audio channel config: " + String.format("0x%X", channelConfig));

        driftTrim.reset();
        trimHeadSamples = 0;
        quickReopens = 0;
        lastReopenAt = Long.MIN_VALUE / 2;
        com.limelight.ui.UiSoundscape.prepareForStreamAudio();
        if (openAAudio()) return 0;
        return audioTrack.build();
    }

    /** AAudio's stream, 0 when it doesn't open. Package-visible so the choice of the output is testable without one. */
    long openNativeStream(int preferredId) {
        return nativeOpenAudio(sampleRate, channels, channelConfig >>> 2, MoonBridge.audioConcealer(), preferredId, isPlacedByPc(),
                asMedia);
    }

    // AAudio at the stream's rate where useAAudio allows it, with fresh buffer policies; false leaves none open.
    private boolean openAAudio() {
        // Android's rendering takes only a normal track: a low-latency stream goes past it.
        if (isPlacedHere()) {
            LimeLog.info("Audio output: AudioTrack, for Android's spatial sound");
            return false;
        }
        String socManufacturer = Build.VERSION.SDK_INT >= Build.VERSION_CODES.S ? Build.SOC_MANUFACTURER : null;
        if (!AudioBufferPolicy.useAAudio(
                Build.VERSION.SDK_INT, channels, enableAudioFx, sampleRate, nativeRate,
                Build.HARDWARE, Build.BOARD, socManufacturer)) {
            return false;
        }
        // AAudio takes the native positional mask: AudioFormat's, shifted down two bits.
        AudioDeviceInfo preferred = preferredOutputDevice();
        int preferredId = preferred != null ? preferred.getId() : 0;
        if (preferredId > 0) {
            LimeLog.info("Audio output: preference (" + audioOutputDevice + ") requesting device id " +
                    preferredId + " (" + preferred.getProductName() + ", type " + preferred.getType() + ")");
        }
        long opened = openNativeStream(preferredId);
        float initialGain;
        synchronized (nativeLock) {
            nativeAudio = opened;
            initialGain = effectiveLocalGain();
            if (opened != 0) {
                setNativeLocalGain(opened, initialGain);
            }
        }
        if (nativeAudio == 0) return false;
        appliedNativeGain = initialGain;
        int[] stats = nativeAudioStats(nativeAudio, false);
        long now = SystemClock.uptimeMillis();
        lastBufferCheckMs = 0;
        loggedUnderruns = 0;
        bufferPolicy = new AudioBufferPolicy(stats[0], stats[8], stats[4], stats[5], now);
        // Before the first packet: the ring has not primed, so the larger start (or Sound buffer
        // floor) only delays that.
        reservePolicy = AudioBufferPolicy.forReserve(stats[0], stats[1],
                AudioBufferPolicy.reserveStartFrames(stats[0], sampleRate),
                reserveStarvations(stats), now, sampleRate, soundBufferMs);
        refreshRoute(stats[7]);
        int start = nativeAudioReserve(nativeAudio, reservePolicy.frames());
        reservePolicy.applied(start);
        applyReserveLimit();
        stallWatch = new AudioBufferPolicy.StallWatch(stats[STAT_STALLS]);
        stats = nativeAudioStats(nativeAudio, false);
        setReserve(stats[2]);
        LimeLog.info("Audio output: AAudio low latency, burst " + stats[0] + ", reserve " + stats[2] +
                " frames (limit " + reservePolicy.limit() + "), device buffer " + stats[4] + " of " + stats[8]);
        reportNativeAudio(stats);
        return true;
    }

    /**
     * AAudio again on the route the output moved to, re-reading its native rate. Package-visible so the
     * reopen decision is testable without an audio device.
     */
    boolean openNativeAudio() {
        nativeRate = nativeOutputRate();
        return openAAudio();
    }

    void closeNativeAudio() {
        synchronized (nativeLock) {
            if (nativeAudio != 0) nativeCloseAudio(nativeAudio);
            nativeAudio = 0;
        }
    }

    /**
     * Cuts a native write short that waits for room in a stalled output, so stop() and cleanup() do not
     * queue behind its retries on the monitor. The output stays open until cleanup() or a reopen closes it.
     */
    void abortNativeAudio() {
        synchronized (nativeLock) {
            if (nativeAudio != 0) nativeAbortAudio(nativeAudio);
            nativeLock.notifyAll();
        }
    }

    private boolean waitBeforeReopenRetry() {
        synchronized (nativeLock) {
            if (stopRequested) return false;
            try {
                nativeLock.wait(REOPEN_RETRY_DELAY_MS);
            } catch (InterruptedException e) {
                Thread.currentThread().interrupt();
                return false;
            }
            return !stopRequested;
        }
    }

    /**
     * AAudio disconnected, as a route change (headphones, Bluetooth, a USB DAC) does: AAudio again on the
     * new route, keeping low latency, stall concealment and late skips. AudioTrack only when it does not
     * reopen after bounded retries, or keeps dying right after reopening (AudioBufferPolicy.reopenAAudio).
     */
    boolean reopenAudio(String reason) {
        long now = uptimeMillis();
        quickReopens = now - lastReopenAt < AudioBufferPolicy.REOPEN_SETTLE_MS ? quickReopens + 1 : 0;
        lastReopenAt = now;
        if (!AudioBufferPolicy.reopenAAudio(quickReopens)) {
            return fallbackToAudioTrack(reason + " " + quickReopens + " times right after reopening");
        }
        LimeLog.warning(reason + "; reopening AAudio on the current route");
        closeNativeAudio();
        driftTrim.reset();
        for (int attempt = 0; attempt < REOPEN_MAX_ATTEMPTS; attempt++) {
            if (stopRequested) return false;
            if (attempt > 0 && !waitBeforeReopenRetry()) return false;
            if (openNativeAudio()) return true;
        }
        if (stopRequested) return false;
        return fallbackToAudioTrack(reason + " and AAudio did not reopen");
    }

    // For recreation and fallback: the output may have changed since setup(), so read the native rate again.
    int setupAudioTrack() {
        nativeRate = nativeOutputRate();
        return audioTrack.build();
    }

    @Override
    public void playDecodedAudio(short[] audioData, int length) {
        playDecodedAudio(audioData, length, -1);
    }

    /** Plays decoded PCM with the Rust audio queue duration already supplied (-1 reads via JNI). */
    public void playDecodedAudio(short[] audioData, int length, int pendingMs) {
        if (outputPicked) followPickedOutput();
        // AudioService calls run only for a live headset route, and never under the renderer
        // lock that stop() and cleanup() take from other threads.
        boolean headphones = headphoneSink != null && headphoneSink.active();
        if (headphones && uptimeMillis() - volumeReadAt >= 500) {
            streamVolume = AudioOutputSupport.readMusicVolume(context);
            volumeReadAt = uptimeMillis();
        }
        playDecodedAudio(audioData, length, headphones, pendingMs);
    }

    /** Sets client-side local stream volume ({@code 0.0f..=1.0f}) for both AAudio and AudioTrack. */
    public void setLocalVolume(float volume) {
        if (Float.isNaN(volume)) return;
        float clamped = Math.max(0.0f, Math.min(1.0f, volume));
        localVolume = clamped;
        syncNativeLocalGain();
        audioTrack.applyCurrentVolume();
        encodedOutput.onLocalMuteChanged();
    }

    /** Current client-side local stream volume ({@code 0.0f..=1.0f}). */
    public float getLocalVolume() {
        return localVolume;
    }

    /** Toggles client-side local stream mute without touching host-side volume. */
    public void setLocalMuted(boolean muted) {
        localMuted = muted;
        syncNativeLocalGain();
        audioTrack.applyCurrentVolume();
        encodedOutput.onLocalMuteChanged();
    }

    private void syncNativeLocalGain() {
        synchronized (nativeLock) {
            if (nativeAudio != 0) {
                setNativeLocalGain(nativeAudio, effectiveLocalGain());
            }
        }
    }

    void setNativeLocalGain(long handle, float gain) {
        try {
            nativeAudioSetLocalGain(handle, gain);
        } catch (UnsatisfiedLinkError ignored) {
        }
    }

    /** Whether client-side local stream output is muted. */
    public boolean isLocalMuted() {
        return localMuted;
    }

    /** Effective linear local stream gain ({@code 0.0f} when muted, else {@link #getLocalVolume()}). */
    public float effectiveLocalGain() {
        return localMuted ? 0.0f : localVolume;
    }

    /** True when local mute is enabled or linear gain is zero. */
    boolean isEffectivelyMuted() {
        return localMuted || effectiveLocalGain() <= 0.0f;
    }

    /**
     * Whether linear client-side gain scaling is supported by the active audio backend.
     * Compressed AC-3/E-AC-3 passthrough bitstreams cannot be linearly scaled and support mute only.
     */
    public boolean supportsLocalGain() {
        return !encodedOutput.isActive();
    }

    /**
     * Direct native-memory fast path for AAudio (stereo and surround) at steady gain. Crossfades,
     * gain ramps and attenuated echo references use the array path. Returns 1 (or packed echo
     * ms with low bits 11) when
     * handled, 0 for transient fallback to short[], or -1 when AAudio is not active.
     */
    public int playDecodedAudioDirect(long pcmPtr, int length, int pendingMs) {
        if (outputPicked) followPickedOutput();
        if (nativeAudio == 0 || channels <= 0) return -1;
        if ((headphoneSink != null && headphoneSink.active()) || trimHeadSamples > 0) return 0;
        return playDecodedAudioDirectLocked(pcmPtr, length, pendingMs);
    }

    private synchronized int playDecodedAudioDirectLocked(long pcmPtr, int length, int pendingMs) {
        if (stopped) return 1;
        if (nativeAudio == 0 || channels <= 0) return -1;
        float gain = effectiveLocalGain();
        if (trimHeadSamples > 0 || gain != appliedNativeGain) return 0;
        // The direct echo bridge sees the original PCM. AEC needs the attenuated
        // signal that the array path already forwards to it.
        boolean wantEchoMs = sampleRate == EchoCanceller.RATE && EchoCanceller.isActive();
        if (gain < 1.0f && wantEchoMs) return 0;
        int frames = length / channels;
        int pending = pendingMs >= 0 ? pendingMs : pendingAudioMs();
        boolean needsFallback = bufferPolicy != null && bufferPolicy.needsFallback();
        long packed = submitDirectNativeAudio(nativeAudio, pcmPtr, frames, pending, reserveFrames,
                AudioBufferPolicy.LATE_BOUND_MS, AudioBufferPolicy.DriftTrim.TRIM_AFTER_MS,
                wantEchoMs, needsFallback, gain);
        int status = packedStatus(packed);
        int queuedFrames = packedQueuedFrames(packed);
        int echoOutputMs = (int)((packed >>> DIRECT_ECHO_MS_SHIFT) & DIRECT_ECHO_MS_MASK);
        switch (status) {
            case NATIVE_DIRECT_LATE_SKIPPED:
                return 1;
            case NATIVE_DIRECT_LATE_DROPPED:
                onLateDropped(pending, queuedFrames);
                return 1;
            case NATIVE_DIRECT_DRIFT_TRIMMED:
                keepTrimHeadDirect(pcmPtr, length);
                onDriftTrimmed(pending, queuedFrames);
                return 1;
            case NATIVE_DIRECT_FALLBACK:
                if (!fallbackToAudioTrack("AAudio hardware keeps underrunning at its largest device buffer")) {
                    droppedWrites++;
                    return 1;
                }
                return -1;
            case NATIVE_DIRECT_DONE:
                nativeStalls = 0;
                tuneBuffer();
                return wantEchoMs ? (echoOutputMs << 2) | 3 : 1;
            case NATIVE_DIRECT_STALLED:
            case NATIVE_DIRECT_STOPPED:
                if (gain < 1.0f) {
                    // A retry after reopening must play the same attenuated packet.
                    if (scaledPcm.length < length) scaledPcm = new short[length];
                    copyNativeShorts(pcmPtr, scaledPcm, length);
                    scalePcmRamp(scaledPcm, scaledPcm, length, channels, gain, gain);
                    return finishNativeWrite(status, scaledPcm, length, 0, 0, queuedFrames);
                }
                return finishNativeWrite(status, null, length, pcmPtr, frames, queuedFrames);
            default:
                return 1;
        }
    }

    // Completes a native AAudio write (direct when audioData == null); returns 1 if handled, -1 if fallen back to AudioTrack.
    private int finishNativeWrite(int written, short[] audioData, int length, long pcmPtr, int frames, int queuedFrames) {
        if (written == NATIVE_WRITE_DONE) {
            nativeStalls = 0;
            if (audioData != null) {
                echoReference(audioData, length, queuedFrames);
                tuneBuffer();
                return 1;
            }
            tuneBuffer();
            return directPlayedReturnCode(queuedFrames);
        }
        if (stopRequested || (written == NATIVE_WRITE_STALLED && ++nativeStalls < MAX_NATIVE_STALLS)) {
            droppedWrites++;
            return 1;
        }
        boolean stalled = written == NATIVE_WRITE_STALLED;
        nativeStalls = 0;
        if (!reopenAudio(stalled ? "AAudio stopped taking audio" : "AAudio disconnected")) {
            droppedWrites++;
            return 1;
        }
        if (nativeAudio == 0) return -1;
        int retry = audioData != null ? writeNativeAudio(audioData, length) : writeNativeAudioDirect(pcmPtr, frames);
        int result = 1;
        if (retry == NATIVE_WRITE_DONE) {
            int retryQueued = (audioData != null || EchoCanceller.isActive()) ? outputQueuedFrames() : 0;
            if (audioData != null) {
                echoReference(audioData, length, retryQueued);
            } else {
                result = directPlayedReturnCode(retryQueued);
            }
            tuneBuffer();
        } else if (!stopRequested) {
            droppedWrites++;
        }
        return result;
    }

    private synchronized void playDecodedAudio(short[] audioData, int length, boolean headphones, int pendingMsIn) {
        if (stopped || stopRequested) return;
        if (headphones && sampleRate == 48000 && channels >= 2) {
            short[] sound = audioData;
            int count = length;
            if (channels != 2) {
                count = length / channels * 2;
                if (stereo == null || stereo.length < count) stereo = new short[count];
                downmixStereo(audioData, length, channels, stereo);
                sound = stereo;
            }
            if (headphoneSink.write(sound, count, streamVolume * effectiveLocalGain())) {
                // The output this would fade into is not playing.
                trimHeadSamples = 0;
                return;
            }
        }
        // Only queue up to 40 ms of audio beyond the output's reserve. The output's own level counts: after a
        // network stall drained it, the burst that follows refills it instead of being dropped.
        int pendingMs = pendingMsIn >= 0 ? pendingMsIn : pendingAudioMs();
        if (nativeAudio != 0) {
            playNativeArrayAudio(audioData, length, pendingMs);
            return;
        }
        int pendingFrames = (int)((long)Math.max(0, pendingMs) * sampleRate / 1000);
        audioTrack.checkStalledPlaybackHead(uptimeMillis());
        if (stopRequested) return;
        int queuedFrames = outputQueuedFrames();
        if (!AudioBufferPolicy.dropLateForTrack(pendingMs, queuedFrames, reserveFrames, sampleRate)) {
            int trimQueued = Math.min(Math.max(0, queuedFrames), Math.max(0, reserveFrames));
            if (channels > 0 && driftTrim.trim(pendingFrames, trimQueued,
                    reserveFrames, length / channels, sampleRate)) {
                keepTrimHead(audioData, length);
                onDriftTrimmed(pendingMs, trimQueued);
                return;
            }
            if (trimHeadSamples > 0) {
                crossfade(trimHead, trimHeadSamples, audioData, length, channels);
                trimHeadSamples = 0;
            }
            playAudioTrack(audioData, length, queuedFrames);
        } else {
            onLateDropped(pendingMs, queuedFrames);
        }
    }

    // AAudio short[] packet: crossfade first when a trim left a head, then one native crossing makes
    // the same late-skip, late-drop, shared DriftTrim and fallback decisions as the direct path and
    // writes the array into the ring. DriftTrim state lives only in native memory for AAudio.
    private void playNativeArrayAudio(short[] audioData, int length, int pendingMs) {
        short[] rawHead = null;
        int rawHeadSamples = 0;
        if (trimHeadSamples > 0) {
            // If this packet is itself drift-trimmed, its saved head is the packet's own start.
            rawHeadSamples = channels > 0 ? Math.min(length, sampleRate / 200 * channels) : 0;
            if (rawHeadSamples > 0) {
                if (rawHeadScratch.length < rawHeadSamples) rawHeadScratch = new short[rawHeadSamples];
                rawHead = rawHeadScratch;
                System.arraycopy(audioData, 0, rawHead, 0, rawHeadSamples);
            }
            crossfade(trimHead, trimHeadSamples, audioData, length, channels);
        }
        boolean needsFallback = bufferPolicy != null && bufferPolicy.needsFallback();
        float targetGain = effectiveLocalGain();
        short[] submitSamples = audioData;
        if (targetGain < 1.0f || appliedNativeGain < 1.0f) {
            if (scaledPcm.length < length) scaledPcm = new short[length];
            scalePcmRamp(audioData, scaledPcm, length, channels, appliedNativeGain, targetGain);
            appliedNativeGain = targetGain;
            submitSamples = scaledPcm;
        }
        long packed = submitArrayNativeAudio(nativeAudio, submitSamples, length, pendingMs, reserveFrames,
                AudioBufferPolicy.LATE_BOUND_MS, AudioBufferPolicy.DriftTrim.TRIM_AFTER_MS, needsFallback);
        int status = packedStatus(packed);
        int queuedFrames = packedQueuedFrames(packed);
        switch (status) {
            case NATIVE_DIRECT_LATE_SKIPPED:
                return;
            case NATIVE_DIRECT_LATE_DROPPED:
                onLateDropped(pendingMs, queuedFrames);
                return;
            case NATIVE_DIRECT_DRIFT_TRIMMED:
                if (rawHead != null) {
                    if (trimHead.length < rawHeadSamples) trimHead = new short[rawHeadSamples];
                    System.arraycopy(rawHead, 0, trimHead, 0, rawHeadSamples);
                    trimHeadSamples = rawHeadSamples;
                } else {
                    keepTrimHead(audioData, length);
                }
                onDriftTrimmed(pendingMs, queuedFrames);
                return;
            case NATIVE_DIRECT_FALLBACK:
                trimHeadSamples = 0;
                if (!fallbackToAudioTrack("AAudio hardware keeps underrunning at its largest device buffer")) {
                    droppedWrites++;
                    return;
                }
                break;
            default:
                trimHeadSamples = 0;
                if (finishNativeWrite(status, submitSamples, length, 0, 0, queuedFrames) >= 0) return;
                break;
        }
        playAudioTrack(audioData, length, queuedFrames);
    }

    /** Linearly ramps interleaved 16-bit PCM gain per frame to avoid clicks on mute/volume changes. */
    static void scalePcmRamp(short[] src, short[] dst, int length, int channels,
                             float startGain, float endGain) {
        if (length <= 0) return;
        int ch = Math.max(1, channels);
        int frames = length / ch;
        if (startGain <= 0.0f && endGain <= 0.0f) {
            java.util.Arrays.fill(dst, 0, length, (short) 0);
            return;
        }
        if (startGain == endGain || frames <= 1) {
            for (int i = 0; i < length; i++) {
                dst[i] = scaleSample(src[i], endGain);
            }
            return;
        }
        float step = (endGain - startGain) / (frames - 1);
        int idx = 0;
        for (int f = 0; f < frames; f++) {
            float g = startGain + step * f;
            for (int c = 0; c < ch && idx < length; c++, idx++) {
                dst[idx] = scaleSample(src[idx], g);
            }
        }
        for (; idx < length; idx++) {
            dst[idx] = scaleSample(src[idx], endGain);
        }
    }

    private static short scaleSample(short sample, float gain) {
        int scaled = Math.round(sample * gain);
        if (scaled > Short.MAX_VALUE) return Short.MAX_VALUE;
        if (scaled < Short.MIN_VALUE) return Short.MIN_VALUE;
        return (short) scaled;
    }

    private void playAudioTrack(short[] audioData, int length, int queuedFrames) {
        if (writeAudioTrackFully(audioData, length)) {
            echoReference(audioData, length, queuedFrames);
            tuneBuffer();
        } else if (!stopRequested) {
            droppedWrites++;
            reportDrops();
        }
    }

    private static int packedStatus(long packed) {
        return (int)(packed & DIRECT_STATUS_MASK);
    }

    private static int packedQueuedFrames(long packed) {
        return (int)((packed >>> DIRECT_QUEUED_SHIFT) & 0xFFFFFFFFL);
    }

    private void onDriftTrimmed(int pendingMs, int queuedFrames) {
        driftTrimmed++;
        int trims = trimLog.count(uptimeMillis());
        if (trims > 0) {
            LimeLog.info("Audio clock drift: trimmed a packet, pending " + pendingMs + " ms, output " +
                    framesToMs(queuedFrames) + " of " + framesToMs(reserveFrames) + " ms (" + driftTrimmed +
                    " trimmed, " + trims + " since the last line)");
        }
    }

    private void onLateDropped(int pendingMs, int queuedFrames) {
        lateDropped++;
        int drops = lateLog.count(uptimeMillis());
        if (drops > 0) {
            LimeLog.info("Too much pending audio data: " + pendingMs + " ms, output " +
                    framesToMs(queuedFrames) + " of " + framesToMs(reserveFrames) + " ms (" + drops +
                    " dropped since the last line)");
        }
        reportDrops();
    }

    // The trimmed packet's first 5 ms: it continues what already played, so the next packet fades in from it.
    private void keepTrimHead(short[] audioData, int length) {
        int samples = Math.min(length, sampleRate / 200 * channels);
        if (trimHead.length < samples) trimHead = new short[samples];
        System.arraycopy(audioData, 0, trimHead, 0, samples);
        trimHeadSamples = samples;
    }

    private void keepTrimHeadDirect(long pcmPtr, int length) {
        int samples = Math.min(length, sampleRate / 200 * channels);
        if (samples <= 0) return;
        if (trimHead.length < samples) trimHead = new short[samples];
        copyNativeShorts(pcmPtr, trimHead, samples);
        trimHeadSamples = samples;
    }

    /** Fades pcm in from head over the samples both have, whole frames, as the AAudio stall fade-in does. */
    static void crossfade(short[] head, int headSamples, short[] pcm, int length, int channels) {
        AudioOutputSupport.crossfade(head, headSamples, pcm, length, channels);
    }

    private int directPlayedReturnCode(int queuedFrames) {
        if (sampleRate == EchoCanceller.RATE && channels > 0 && EchoCanceller.isActive()) {
            return (Math.max(0, framesToMs(queuedFrames)) << 2) | 3;
        }
        return 1;
    }

    // What the speaker is about to play, for the microphone's echo canceller (a volatile read while none runs).
    private void echoReference(short[] audioData, int length, int queuedFrames) {
        if (sampleRate == EchoCanceller.RATE && channels > 0) {
            EchoCanceller.reference(audioData, length, channels, framesToMs(queuedFrames));
        }
    }

    private int framesToMs(int frames) {
        return AudioOutputSupport.framesToMs(frames, sampleRate);
    }

    // One line per stream for comparing outputs: what was dropped, what starved, how large the reserve got.
    private void logSummary() {
        String output;
        if (nativeAudio != 0) {
            int[] stats = nativeAudioStats(nativeAudio, false);
            output = "AAudio, underruns " + stats[6] + " (stalls " + stats[STAT_STALLS] + "), xruns " + stats[5] +
                    ", jitter gaps " + stats[STAT_JITTER_GAPS] + ", device buffer " + stats[4] +
                    ", concealed " + framesToMs(stats[9]) + " ms, skipped late " + framesToMs(stats[10]) + " ms";
        } else {
            output = audioTrack.summary();
            if (output == null) return;
        }
        LimeLog.info("Audio summary: " + output + ", reserve " + framesToMs(reserveFrames) + " ms (largest " +
                framesToMs(largestReserveFrames) + " ms), " + AudioDiagnostics.drops(lateDropped, droppedWrites) +
                ", drift trims " + driftTrimmed);
    }

    void setReserve(int frames) {
        reserveFrames = Math.max(0, frames);
        largestReserveFrames = Math.max(largestReserveFrames, reserveFrames);
    }

    // Only the playing output can say whether it already covered this loss.
    // Ask before Rust advances Opus, using the same reserve as a normal write.
    public synchronized boolean skipLostSample(int frames, int pendingMs) {
        if (nativeAudio == 0 || stopped || stopRequested || outputPicked ||
                (headphoneSink != null && headphoneSink.active())) return false;
        int pendingFrames = (int) ((long) Math.max(0, pendingMs) * sampleRate / 1000);
        return skipLateNativeAudio(frames, pendingFrames);
    }

    /**
     * Whether this packet's time already went to Opus concealment during a stall and the pendingFrames
     * waiting behind it still fill the reserve without it (aaudio_output.c).
     */
    boolean skipLateNativeAudio(int frames, int pendingFrames) {
        return nativeAudioSkipLate(nativeAudio, frames, pendingFrames);
    }

    int checkLateAndQueuedNativeAudio(int frames, int pendingFrames) {
        return nativeAudioCheckAndQueued(nativeAudio, frames, pendingFrames);
    }

    /** Frames the output holds that are not played yet: the AAudio ring, or the track past its playback head. */
    int outputQueuedFrames() {
        if (nativeAudio != 0) return nativeAudioQueued(nativeAudio);
        return audioTrack.queuedFrames(channels);
    }

    // The periodic report in tuneBuffer() only runs after a played buffer, so drops would not show.
    private void reportDrops() {
        long now = uptimeMillis();
        if (now < nextDropReportAt) return;
        nextDropReportAt = now + 1000;
        if (nativeAudio != 0) {
            reportNativeAudio(nativeAudioStats(nativeAudio, false));
        } else {
            audioTrack.reportCurrent();
        }
    }

    /** AudioTrack.getPerformanceMode(), or -1 where the platform cannot say (before Android 8.0). */
    int trackPerformanceMode() {
        return AudioOutputSupport.trackPerformanceMode(audioTrack.current());
    }

    /** The output's native burst in frames, 0 when the property is missing or invalid. */
    int outputFramesPerBuffer() {
        return AudioOutputSupport.outputFramesPerBuffer(context);
    }

    /** The framework's minimum buffer for this track's format; a surround track's is far above a stereo one's. */
    int minBufferBytes() {
        return AudioTrack.getMinBufferSize(sampleRate, channelConfig, AudioFormat.ENCODING_PCM_16BIT);
    }

    int nativeOutputRate() {
        return AudioTrack.getNativeOutputSampleRate(AudioManager.STREAM_MUSIC);
    }

    /** Device type the AudioTrack is routed to, or -1 while it is not routed yet. */
    int refreshTrackRoute(int[][] attached) {
        return audioTrack.refreshRoute(audioOutputDevice, attached);
    }

    /** {id, type} of every attached output, the fallback when the routed device is unknown. */
    int[][] attachedOutputs() {
        return AudioOutputSupport.attachedOutputs(context);
    }

    // aaudioDeviceId is the AAudio stream's device, 0 or less when unknown. The AudioTrack path asks the track.
    void refreshRoute(int aaudioDeviceId) {
        int[][] attached = attachedOutputs();
        int routed = -1;
        if (nativeAudio != 0) {
            if (aaudioDeviceId > 0) {
                for (int[] device : attached) if (device[0] == aaudioDeviceId) routed = device[1];
            }
        } else {
            routed = refreshTrackRoute(attached);
        }
        int[] types = new int[attached.length];
        for (int i = 0; i < attached.length; i++) types[i] = attached[i][1];
        routes = AudioDiagnostics.route(routed, types);
        routeResolved = routed >= 0;
        routeRetries = 0;
        if (nativeAudio != 0) startWhereItSettled(routed);
        updateAvSyncOffset(routed);
    }

    /** Starts where this PC's streams settled for "Sound buffer: Automatic", and keeps where this one does. */
    public void rememberSound(String hostUuid) {
        soundMemory = new HostSoundMemory(context, hostUuid, AudioBufferPolicy.MAX_RESERVE_MS);
    }

    /** The AAudio stream plays on this kind of output now (-1: unknown). A chosen Sound buffer says what to hold. */
    private void startWhereItSettled(int routedType) {
        if (soundMemory == null || reservePolicy == null || soundBufferMs > 0) return;
        int levelMs = soundMemory.levelMs(routedType < 0 ? "" : AudioDiagnostics.typeName(routedType));
        if (levelMs <= 0) return;
        reservePolicy.startAt(levelMs, sampleRate, uptimeMillis());
        LimeLog.info("Audio reserve: starting at " + levelMs + " ms, where this PC's sound settled before");
    }

    /**
     * Pushes the Bluetooth A/V-sync candidate offset for this route to the video presentation seam:
     * the routed kind decides Bluetooth, the AAudio stream's measured latency (0 = unavailable, every
     * route today) decides how much. Wired and unmeasured routes push 0, which is the unchanged path.
     * The seam latches what it applies at the first presented frame (AvSyncOffset), so a mid-stream
     * route change only changes the candidate for the next stream; this logs that applied offset.
     */
    private void updateAvSyncOffset(int routedType) {
        int measuredMs = measuredLatencyMillis();
        int previousApplied = AvSyncOffset.appliedOffsetMs();
        AvSyncOffset.updateAvOffset(AudioDiagnostics.isBluetoothType(routedType), measuredMs);
        int applied = AvSyncOffset.appliedOffsetMs();
        if (applied != previousApplied) {
            LimeLog.info("Bluetooth A/V sync: video presentation offset " + applied +
                    " ms (measured output latency " + measuredMs + " ms, route " + routes + ")");
        }
    }

    /** The AAudio stream's measured output latency in ms, 0 when unknown (AudioTrack path included). */
    int measuredLatencyMillis() {
        if (nativeAudio == 0) return 0;
        try {
            return Math.max(0, nativeAudioLatencyMillis(nativeAudio));
        } catch (UnsatisfiedLinkError | RuntimeException e) {
            return 0;
        }
    }

    // A track is often not routed yet right after play(); look again in a few reports before giving up.
    void resolveRoute(int aaudioDeviceId) {
        if (!routeResolved && routeRetries < 5) {
            int retries = routeRetries + 1;
            refreshRoute(aaudioDeviceId);
            routeRetries = retries;
        }
    }

    String outputDetails() {
        return ", nativeRate=" + nativeRate + ", route=" + routes + (asMedia ? ", asMedia=true, " : ", ") + AudioDiagnostics.drops(lateDropped, droppedWrites);
    }

    boolean fallbackToAudioTrack(String reason) {
        LimeLog.severe(reason + "; falling back to AudioTrack");
        closeNativeAudio();
        driftTrim.reset();
        audioTrack.delayNextRecreate(uptimeMillis());
        return setupAudioTrack() == 0;
    }

    // STAT_STALLS counts every stall for diagnostics. Only coverable pauses feed the policy.
    static final int STAT_JITTER_GAPS = 11, STAT_STALLS = 12, STAT_JITTER_TARGET = 13,
            STAT_FIRST_PAUSE = 14, STAT_LOWEST_FILL = 15, STAT_SECOND_PAUSE = 16, STAT_LATER_PEAK = 17,
            STAT_HIGHEST_FILL = 18;

    /** A native stats field, or 0 when an older stub returned a shorter array. */
    static int stat(int[] stats, int index) {
        return stats != null && index >= 0 && index < stats.length ? stats[index] : 0;
    }

    /**
     * What starves the AAudio reserve for its growth: the jitter gaps only. A stall it could not grow
     * to cover is concealed; counting every underrun (stats[6]) took the Retroid's reserve from 14 to
     * 32 ms on 37 to 56 ms Wi-Fi stalls without covering the next.
     */
    static int reserveStarvations(int[] stats) {
        return stats[STAT_JITTER_GAPS];
    }

    private void applyReserveLimit() {
        appliedReserveLimit = reservePolicy.limit();
        nativeAudioReserveLimit(nativeAudio, appliedReserveLimit, reservePolicy.maximum, reservePolicy.longMaximum);
    }

    static int sampleReserve(AudioBufferPolicy policy, long now, int[] stats) {
        return policy.sample(stat(stats, STAT_JITTER_GAPS), now, stat(stats, STAT_JITTER_TARGET),
                stat(stats, STAT_FIRST_PAUSE), stat(stats, STAT_SECOND_PAUSE), stat(stats, STAT_LATER_PEAK),
                stats != null && stats.length > STAT_LOWEST_FILL ? stats[STAT_LOWEST_FILL] : -1,
                stat(stats, STAT_HIGHEST_FILL));
    }

    static void downmixStereo(short[] input, int length, int channels, short[] stereo) {
        AudioOutputSupport.downmixStereo(input, length, channels, stereo);
    }

    // Package-visible write/recreation/clock hooks keep recovery testable without an audio device.
    int writeAudioTrack(short[] audioData, int offset, int length) {
        return audioTrack.write(audioData, offset, length);
    }

    int writeNativeAudio(short[] audioData, int length) {
        return nativeWriteAudio(nativeAudio, audioData, length);
    }

    int writeNativeAudioDirect(long pcmPtr, int frames) {
        return nativeWriteAudioDirect(nativeAudio, pcmPtr, frames);
    }

    long submitDirectNativeAudio(long handle, long pcmPtr, int frames, int pendingMs,
                                 int reserveFrames, int lateBoundMs, int trimAfterMs,
                                 boolean wantEchoMs, boolean needsFallback, float gain) {
        return nativeAudioDirectSubmit(handle, pcmPtr, frames, pendingMs, reserveFrames,
                lateBoundMs, trimAfterMs, wantEchoMs, needsFallback, gain);
    }

    long submitArrayNativeAudio(long handle, short[] samples, int length, int pendingMs,
                                int reserveFrames, int lateBoundMs, int trimAfterMs,
                                boolean needsFallback) {
        return nativeAudioArraySubmit(handle, samples, length, pendingMs, reserveFrames,
                lateBoundMs, trimAfterMs, needsFallback);
    }

    void copyNativeShorts(long pcmPtr, short[] dst, int count) {
        nativeCopyShorts(pcmPtr, dst, count);
    }

    int pendingAudioMs() {
        return MoonBridge.getPendingAudioDuration();
    }

    long uptimeMillis() {
        return SystemClock.uptimeMillis();
    }

    boolean recreateAudioTrack() {
        return audioTrack.recreate();
    }

    // Returns false when the rest of this buffer was dropped. The caller keeps playing the next one.
    boolean writeAudioTrackFully(short[] audioData, int length) {
        return audioTrack.writeFully(audioData, length);
    }

    private void tuneBuffer() {
        long now = uptimeMillis();
        if (now - lastBufferCheckMs < 1000) return;
        if (nativeAudio != 0) {
            if (bufferPolicy == null) return;
            lastBufferCheckMs = now;
            boolean due = reservePolicy.sampleDue(now);
            int[] stats = nativeAudioStats(nativeAudio, due);
            // Starvation of the ring is the network's or the decoder's: only the reserve grows for it,
            // and gives the growth back after 30 s clean. Device xruns grow only the device buffer,
            // the callback keeps that one full of whatever it has.
            int reserve = sampleReserve(reservePolicy, now, stats);
            if (due && soundMemory != null && soundBufferMs == 0) {
                soundMemory.second(framesToMs(reservePolicy.neededFrames(now)), reservePolicy.sawLongPause());
            }
            int device = bufferPolicy.sample(stats[5], now);
            boolean resized = reserve != stats[2] || device != stats[4];
            if (reservePolicy.limit() != appliedReserveLimit) {
                applyReserveLimit();
            }
            if (resized) {
                if (reserve != stats[2]) {
                    int applied = nativeAudioReserve(nativeAudio, reserve);
                    reservePolicy.applied(applied);
                    setReserve(applied);
                }
                if (device != stats[4]) bufferPolicy.applied(nativeAudioBuffer(nativeAudio, device));
                stats = nativeAudioStats(nativeAudio, false);
            }
            if (resized || stats[6] != loggedUnderruns) {
                loggedUnderruns = stats[6];
                LimeLog.info("AAudio reserve " + stats[2] + " frames, device buffer " + stats[4] + ", underruns " +
                        stats[6] + ", stalls " + stats[STAT_STALLS] + ", xruns " + stats[5] +
                        ", jitter gaps " + stats[STAT_JITTER_GAPS] + ", last jitter target " +
                        framesToMs(stats[STAT_JITTER_TARGET]) + " ms");
            }
            if (stallWatch.repeating(stats[STAT_STALLS], now) && !reserveStarvationShown) {
                // Loud, but no switch: AudioTrack would starve on the same late audio.
                reserveStarvationShown = true;
                LimeLog.warning("Audio gaps exceed the " + framesToMs(reservePolicy.limit()) +
                        " ms AAudio reserve limit (" +
                        AudioBufferPolicy.StallWatch.STALL_WARN_COUNT + " stalls within a minute), its gaps are concealed");
            }
            reportNativeAudio(stats);
        } else if (audioTrack.current() != null) {
            lastBufferCheckMs = now;
            audioTrack.tune(now);
        }
    }

    private void reportNativeAudio(int[] stats) {
        resolveRoute(stats[7]);
        ProblemReport.setAudioDiagnostics(AudioOutputSupport.nativeDiagnostics(
                sampleRate, channels, samplesPerFrame, stats, outputDetails()));
    }

    @Override
    public synchronized int setupEncoded(MoonBridge.AudioConfiguration audioConfiguration, int codec) {
        stopped = false;
        stopRequested = false;
        // A fresh stream re-derives the offset in refreshRoute(); never carry a prior route's delay in.
        AvSyncOffset.clearAvOffset();
        com.limelight.ui.UiSoundscape.prepareForStreamAudio();
        return encodedOutput.setup(audioConfiguration, codec);
    }

    @RequiresApi(Build.VERSION_CODES.Q)
    AudioTrack createEncodedTrack(int encoding, int channelMask, int bufferBytes) {
        return AudioEncodedOutput.createTrack(encoding, channelMask, bufferBytes, preferredOutputDevice());
    }

    // A lost frame never reaches here: the sink hears a gap, never a broken frame.
    @Override
    public synchronized void playEncodedAudio(byte[] frame, int length) {
        if (outputPicked) followPickedOutput();
        if (stopped) return;
        encodedOutput.play(frame, length);
    }

    // Blocking and whole: a compressed track takes only complete frames.
    int writeEncoded(byte[] frame, int length) {
        return encodedOutput.write(frame, length);
    }

    void pauseAndFlushEncodedTrack(AudioTrack track) {
        if (track == null) return;
        try {
            track.pause();
            track.flush();
        } catch (IllegalStateException ignored) {
        }
    }

    void resumeEncodedTrack(AudioTrack track) {
        if (track == null) return;
        try {
            track.play();
        } catch (IllegalStateException ignored) {
        }
    }

    @Override
    public synchronized void start() {
        // Allow equalizers to attach to this track, including a replacement after disconnect.
        audioTrack.setAudioFxWanted(true);
    }

    /** Wake a blocked writer before the native session waits for its playback thread. */
    public void abortPlayback() {
        stopRequested = true;
        abortNativeAudio();
        audioTrack.abortWrite();
        encodedOutput.abortWrite();
    }

    // abortPlayback wakes writes before stop or cleanup can acquire the renderer monitor.
    boolean playbackStopping() {
        return stopRequested;
    }

    @Override
    public void stop() {
        abortPlayback();
        synchronized (this) {
            stopped = true;
            audioTrack.stopRouteChecks();
            audioTrack.setAudioFxWanted(false);
        }
    }

    @Override
    public void cleanup() {
        abortPlayback();
        cleanupLocked();
    }

    private synchronized void cleanupLocked() {
        stopped = true;
        AvSyncOffset.clearAvOffset();
        logSummary();
        closeNativeAudio();
        reservePolicy = null;
        if (soundMemory != null) soundMemory.close();
        stallWatch = null;
        reserveFrames = 0;
        audioTrack.release();
        encodedOutput.release();
    }
}

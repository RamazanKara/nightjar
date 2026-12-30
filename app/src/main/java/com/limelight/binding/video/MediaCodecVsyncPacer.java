package com.limelight.binding.video;

import java.util.ArrayList;
import java.util.Locale;
import java.util.concurrent.TimeUnit;

import androidx.annotation.RequiresApi;

import android.content.Context;
import android.hardware.display.DisplayManager;
import android.media.MediaCodec;
import android.media.MediaCodec.BufferInfo;
import android.os.Build;
import android.os.Handler;
import android.os.HandlerThread;
import android.os.Process;
import android.view.Choreographer;
import android.view.Display;

import com.limelight.LimeLog;
import com.limelight.binding.audio.AvSyncOffset;
import com.limelight.nvstream.jni.MoonBridge;
import com.limelight.nvstream.jni.NightjarPolicyJni;
import com.limelight.preferences.PreferenceConfiguration;

/**
 * Manages Choreographer vsync tracking, Android 13 frame timelines, display
 * timing updates, fractional V-Sync hold grids, Balanced refresh slots, phase
 * lock reporting, and scheduled release pacing for {@link MediaCodecDecoderRenderer}.
 */
final class MediaCodecVsyncPacer implements WrittenTimes.Screen {
    private final MediaCodecDecoderRenderer r;

    private long nextFrameTimeNanos;
    private int pacingFrameRateMilliHz;
    private long pacingIntervalNs;
    private boolean missedDueVsync;
    private volatile boolean turnRestart;
    // Fractional V-Sync: native hold stamp state and the refresh grid the phase report aims at
    // (0 and 1 without a hold), set where a frame is released as it comes out (holdStampNs).
    // Guarded by r.vsyncMonitor alongside displayTimingGen so a mode switch invalidates both
    // the vsync anchor and the held grid coherently.
    final FramePacingPolicy.HoldStamp holdStamp = new FramePacingPolicy.HoldStamp();
    private final long[] heldReportGridOut = new long[2];
    private volatile long heldAnchorNs;
    private int displayTimingGen;
    private int heldAnchorGen;
    /** The refreshes smoothDisplayNs last logged holding each frame for, 1 before it held any. Decoder thread. */
    private int smoothHoldLogged = 1;
    // At the panel rate the decoder and Choreographer each own a reusable slot.
    private final RefreshSlots.Slot refreshSlot = new RefreshSlots.Slot();
    private final RefreshSlots.Slot vsyncRefreshSlot = new RefreshSlots.Slot();
    private final VsyncTimeline.LatchConflicts latchConflicts = new VsyncTimeline.LatchConflicts();
    private long previousFastReleaseNs;
    private long timelineSampleNs;
    private volatile boolean liveDeadline;
    private final VsyncTimeline.Spacing callbackSpacing = new VsyncTimeline.Spacing();
    /** {@link #callbackSpacing} for the threads that do not hold the monitor. */
    private volatile boolean spacingVerified;
    private volatile boolean slotPlateauLogged;
    private volatile boolean slotSharedLogged;
    volatile HandlerThread choreographerHandlerThread;
    // A renderer handover may start a new looper while an earlier callback is still
    // inside MediaCodec. Keep every live thread until it exits, guarded by this.
    private final ArrayList<HandlerThread> choreographerThreads = new ArrayList<>();
    private boolean waitedForChoreographers;
    private Handler choreographerHandler;
    private DisplayManager.DisplayListener activeDisplayListener;
    /** The display's fixed presentation deadline, kept for the frame timeline log line. */
    private long reportedPresentationDeadlineNs;
    /** The Android 13 frame timeline callback ({@link FrameTimelineCallback}), created on first use. */
    private Object frameTimelineCallback;
    /** The frame timeline deadline last written to the log; -1 before the first. */
    private long loggedDeadlineLeadNs = -1;
    private DisplayManager displayManager;
    private long heldPtsUs;
    /** Balanced was asked for on an external display, which has no vsync here (applyOutputPacingFallback). */
    private volatile boolean externalBalanced;
    /** That mode's hold on direct output; null on the built-in display. */
    volatile ExternalHold externalHold;
    /** What it added to the last frame; -1 for one it did not time. Decoder thread. */
    private long externalHoldNs = -1;
    private boolean externalHoldLogged;
    /**
     * How long a picture takes from here to the compositor, on top of the deadline Android names. A picture that gets a
     * refresh by the clock alone needs it. Android names 15.7 ms at 60 Hz; on a handheld (Android 13) 128 of 135
     * pictures handed over 16 to 16.5 ms before their refresh came one later, and about 2 in 100 of those 17.5 to
     * 18 ms before it. A TV (Android 14) is alike. Android does not tell the app: the handheld reports the time asked
     * for as the time shown.
     */
    static final long BEAT_HANDOFF_NS = 1_700_000;
    /**
     * The rule is for screens up to about 60 Hz. At 120 Hz the handheld's Android evens a slower game out itself for the
     * most part, and the rule showed no gain.
     */
    static final long BEAT_MIN_REFRESH_NS = 16_000_000;
    /** Whether the game's own rhythm ({@link SourceBeat}) was asked for the last picture. Decoder thread. */
    private boolean beatAsked;
    private boolean beatLogged;

    // Immutable cached FramePacingPolicy snapshots so Decoder, Choreographer, and Main threads never
    // tear 64-bit longs or read mismatched key/value pairs.
    private static final class FrameIntervalCache {
        final int fpsMilliHz;
        final long intervalNs;

        FrameIntervalCache(int fpsMilliHz, long intervalNs) {
            this.fpsMilliHz = fpsMilliHz;
            this.intervalNs = intervalNs;
        }
    }

    private static final class ExceedsRefreshCache {
        final int fpsMilliHz;
        final long intervalNs;
        final boolean exceeds;

        ExceedsRefreshCache(int fpsMilliHz, long intervalNs, boolean exceeds) {
            this.fpsMilliHz = fpsMilliHz;
            this.intervalNs = intervalNs;
            this.exceeds = exceeds;
        }
    }

    private static final class BalancedPacesCache {
        final boolean phaseLock;
        final boolean dropLate;
        final int fpsMilliHz;
        final long intervalNs;
        final boolean paces;

        BalancedPacesCache(boolean phaseLock, boolean dropLate, int fpsMilliHz, long intervalNs, boolean paces) {
            this.phaseLock = phaseLock;
            this.dropLate = dropLate;
            this.fpsMilliHz = fpsMilliHz;
            this.intervalNs = intervalNs;
            this.paces = paces;
        }
    }

    private static final class HeldRefreshesCache {
        final long intervalNs;
        final int fpsMilliHz;
        final boolean vrr;
        final boolean fractional;
        final int refreshes;

        HeldRefreshesCache(long intervalNs, int fpsMilliHz, boolean vrr, boolean fractional, int refreshes) {
            this.intervalNs = intervalNs;
            this.fpsMilliHz = fpsMilliHz;
            this.vrr = vrr;
            this.fractional = fractional;
            this.refreshes = refreshes;
        }
    }

    private static final class SchedulesCache {
        final boolean hostFrameTimes;
        final int framePacing;
        final boolean schedules;

        SchedulesCache(boolean hostFrameTimes, int framePacing, boolean schedules) {
            this.hostFrameTimes = hostFrameTimes;
            this.framePacing = framePacing;
            this.schedules = schedules;
        }
    }

    private static final class PyroClockCache {
        final int framePacing;
        final boolean vrr;
        final boolean local;
        final boolean uses;

        PyroClockCache(int framePacing, boolean vrr, boolean local, boolean uses) {
            this.framePacing = framePacing;
            this.vrr = vrr;
            this.local = local;
            this.uses = uses;
        }
    }

    private static final class RefreshSlotsAppliesCache {
        final long frameIntervalNs;
        final long refreshIntervalNs;
        final boolean applies;

        RefreshSlotsAppliesCache(long frameIntervalNs, long refreshIntervalNs, boolean applies) {
            this.frameIntervalNs = frameIntervalNs;
            this.refreshIntervalNs = refreshIntervalNs;
            this.applies = applies;
        }
    }

    private volatile FrameIntervalCache frameIntervalCache;
    private volatile ExceedsRefreshCache exceedsRefreshCache;
    private volatile BalancedPacesCache balancedPacesCache;
    private volatile HeldRefreshesCache heldRefreshesCache;
    private volatile SchedulesCache schedulesCache;
    private volatile PyroClockCache pyroClockCache;
    private volatile RefreshSlotsAppliesCache refreshSlotsAppliesCache;
    // Tracks whether native HoldStamp currently holds non-default state so 1:1 refresh frames skip JNI reset.
    private boolean holdStampActive;
    private int holdStampGen;
    private boolean refreshSlotsActive;
    private boolean previousTargetStamped;

    /**
     * Balanced and Smoothest at the screen's rate: how much earlier than its deadline the PC is told
     * to have the outputs ready. The PC aims so that most are ready 1.5 ms before the time it is
     * told: about 97 in 100 on an even connection, nine in ten on an uneven one. With the real one
     * enough of the others missed their refresh that a picture stood for two, again and again (#291).
     * In milliseconds and no share of the refresh, because what makes an output late (network,
     * encoder, decoder) doesn't get shorter on a faster screen; half a refresh at most. Nothing here
     * is timed by it.
     */
    static final long TURN_ROOM_NS = 2_000_000L;
    /**
     * What the way from here to the compositor takes on top of the deadline Android names: handed over
     * later than that, an output comes a refresh later than planned. At 120 Hz that was so for 98 in 100
     * up to 0.2 ms before the deadline, 60 up to 0.4, 11 up to 0.6 and 3 up to 0.8 on a handheld (Android
     * 13), and for 64, 29, 16 and 2 on a phone (Android 17). At 60 Hz the phone needs less, the handheld
     * about a millisecond in a stream; more than this half would only help there. Android doesn't tell
     * the app, it reports the time asked for as the time shown. The PC is told of it too, or the reserve
     * would stand for outputs that only just miss this earlier time. A game at the stream's own speed pays
     * for it at 60 Hz: 1 to 1.5 ms in Smoothest while it drifts past the deadline, because the reserve
     * comes earlier, and by a model about half a millisecond over whole passes.
     */
    static final long TURN_HANDOFF_NS = 500_000L;
    private volatile long reportedRoomNs;

    private static final long SAFE_LATCH_BOUND = 1L << 59;

    MediaCodecVsyncPacer(MediaCodecDecoderRenderer renderer) {
        this.r = renderer;
    }

    private boolean cachedRefreshSlotsApplies(long frameIntervalNs, long refreshIntervalNs) {
        RefreshSlotsAppliesCache cache = refreshSlotsAppliesCache;
        if (cache != null && cache.frameIntervalNs == frameIntervalNs && cache.refreshIntervalNs == refreshIntervalNs) {
            return cache.applies;
        }
        boolean applies = RefreshSlots.applies(frameIntervalNs, refreshIntervalNs);
        refreshSlotsAppliesCache = new RefreshSlotsAppliesCache(frameIntervalNs, refreshIntervalNs, applies);
        return applies;
    }

    private boolean needsVsyncCallbacks() {
        if (!r.outputVsyncAvailable || r.vulkanRenderer != null) return false;
        if ((r.videoFormat & MoonBridge.VIDEO_FORMAT_MASK_PYROWAVE) != 0) {
            return cachedUsesPyroWaveDisplayClock();
        }
        if (r.prefs.framePacing == PreferenceConfiguration.FRAME_PACING_BALANCED) return true;
        if (r.hostPhaseLock || r.hostFrameTimes || r.prefs.fractionalVsync) return true;
        return !r.prefs.vrr;
    }

    long cachedFrameIntervalNs(int fpsMilliHz) {
        FrameIntervalCache cache = frameIntervalCache;
        if (cache != null && cache.fpsMilliHz == fpsMilliHz) {
            return cache.intervalNs;
        }
        long interval = FramePacingPolicy.frameIntervalNs(fpsMilliHz);
        frameIntervalCache = new FrameIntervalCache(fpsMilliHz, interval);
        return interval;
    }

    long remainingOutputDrainBudgetNs(long elapsedNs, int fpsMilliHz) {
        if (elapsedNs < 0) return 0L;
        long budgetNs = Math.max(cachedFrameIntervalNs(fpsMilliHz), FramePacingPolicy.MIN_OUTPUT_DRAIN_BUDGET_NS);
        return Math.max(0L, budgetNs - elapsedNs);
    }

    boolean hasOutputDrainTimeRemaining(long elapsedNs, int fpsMilliHz) {
        return remainingOutputDrainBudgetNs(elapsedNs, fpsMilliHz) > 0L;
    }

    private boolean cachedSchedulesFrames() {
        boolean hostTimes = r.hostFrameTimes;
        int pacing = r.prefs.framePacing;
        SchedulesCache cache = schedulesCache;
        if (cache != null && cache.hostFrameTimes == hostTimes && cache.framePacing == pacing) {
            return cache.schedules;
        }
        boolean schedules = FramePacingPolicy.schedulesFrames(hostTimes, pacing);
        schedulesCache = new SchedulesCache(hostTimes, pacing, schedules);
        return schedules;
    }

    private boolean cachedUsesPyroWaveDisplayClock() {
        int pacing = r.prefs.framePacing;
        boolean vrr = r.prefs.vrr;
        boolean local = r.outputVsyncAvailable;
        PyroClockCache cache = pyroClockCache;
        if (cache != null && cache.framePacing == pacing && cache.vrr == vrr && cache.local == local) {
            return cache.uses;
        }
        // The presenter's mode is set before the first call and stays for the stream.
        boolean uses = r.usesPyroWaveDisplayClock();
        pyroClockCache = new PyroClockCache(pacing, vrr, local, uses);
        return uses;
    }

    DisplayManager.DisplayListener createDisplayListener() {
        return new DisplayManager.DisplayListener() {
            @Override public void onDisplayAdded(int displayId) { }
            @Override public void onDisplayRemoved(int displayId) { }
            @Override public void onDisplayChanged(int displayId) {
                Display display = r.streamDisplay;
                if (display != null && display.getDisplayId() == displayId) updateDisplayTiming();
            }
        };
    }

    /**
     * The next picture is due at the next vsync, and the ones after it by that. With several refreshes to a picture a late
     * one moves every later turn, and only a turn without a picture starts anew: with a second one waiting there is none,
     * and the turns would stay a refresh later than they have to. Any thread.
     */
    void restartTurns() {
        turnRestart = true;
    }

    void resetPacingOnRecovery() {
        if (r.prefs.framePacing == PreferenceConfiguration.FRAME_PACING_BALANCED) {
            synchronized (r.vsyncMonitor) {
                invalidateHeldTimingLocked();
            }
        }
        nextFrameTimeNanos = 0;
        pacingFrameRateMilliHz = 0;
        pacingIntervalNs = 0;
        missedDueVsync = false;
        ExternalHold hold = externalHold;
        if (hold != null) hold.reset();
        r.sourceBeat.reset();
        if (r.prefs.framePacing == PreferenceConfiguration.FRAME_PACING_MIN_LATENCY) resetLatencyRecovery();
    }

    static long nextVsyncTimeNs(long nowNs, long vsyncNs, long intervalNs, long presentationDeadlineNs) {
        // Before the first callback there is no display phase to align to.
        return NightjarPolicyJni.vsyncTiming(1, nowNs, vsyncNs, intervalNs, presentationDeadlineNs, 0, false);
    }

    // Phase lock: how long a frame ready at readyNs waits for the next latch deadline.
    static long latchSlackNs(long readyNs, long vsyncNs, long intervalNs, long presentationDeadlineNs) {
        if (vsyncNs == 0 || intervalNs <= 0) {
            return -1L;
        }
        if (vsyncNs > 0 && intervalNs <= SAFE_LATCH_BOUND
                && readyNs >= -SAFE_LATCH_BOUND && readyNs <= SAFE_LATCH_BOUND
                && vsyncNs <= SAFE_LATCH_BOUND
                && presentationDeadlineNs >= -SAFE_LATCH_BOUND && presentationDeadlineNs <= SAFE_LATCH_BOUND) {
            // Same phase calculation as vsync::latch_slack_ns. A callback during
            // handoff can move the anchor past the ready time by whole refreshes.
            long since = readyNs + Math.max(0L, presentationDeadlineNs) - vsyncNs;
            return intervalNs - Math.floorMod(since, intervalNs);
        }
        return NightjarPolicyJni.vsyncTiming(2, readyNs, vsyncNs, intervalNs, presentationDeadlineNs, 0, false);
    }

    /** Changes only this stream's preference object, never the saved pacing setting. */
    boolean applyOutputPacingFallback() {
        // Vulkan has its own presentation clock, including actual external-display timestamps.
        // Keep its requested mode before negotiation; conventional fallback still uses this policy.
        boolean isPyroWave = (r.videoFormat & MoonBridge.VIDEO_FORMAT_MASK_PYROWAVE) != 0;
        boolean forcePyroWave = r.videoFormat == 0 && r.prefs.videoFormat == PreferenceConfiguration.FormatOption.FORCE_PYROWAVE;
        if (!FramePacingPolicy.applyOutputPacingFallback(isPyroWave, forcePyroWave, r.outputVsyncAvailable, r.prefs.framePacing)) {
            return false;
        }
        r.prefs.framePacing = PreferenceConfiguration.FRAME_PACING_MIN_LATENCY;
        externalBalanced = true;
        return true;
    }

    /**
     * Whether Balanced, though the stream runs as Low latency on an external display, still keeps two frames
     * out of one refresh there ({@link ExternalHold}): on direct output at a fixed refresh, the only output that
     * tells when a frame was shown.
     */
    boolean holdsForExternalDisplay() {
        return externalBalanced && !r.prefs.vrr && !adaptiveInUse() && !r.wantVulkan && r.vulkanRenderer == null &&
                r.upscaler == null && r.prefs.framePacing == PreferenceConfiguration.FRAME_PACING_MIN_LATENCY;
    }

    /** The same before the stream starts, for the notice that Balanced does nothing on the external display. */
    boolean willHoldForExternalDisplay(int fps, float displayHz) {
        return holdsForExternalDisplay() && !r.prefs.vulkanRender && fps > 0 && displayHz > 0f &&
                cachedRefreshSlotsApplies(cachedFrameIntervalNs(fps * 1000), (long) (1000000000.0 / displayHz));
    }

    /**
     * Whether a slower game is evened out on this screen at all, by the app or by the PC: only on the device's own, at a
     * fixed refresh rate up to about 60 Hz. Not with a stream above that rate, whose pictures don't go by the refreshes:
     * some TVs report 60 Hz and show 120. Not with Vulkan, where nothing follows the screen's rate here, nor with Lowest
     * latency: no device has shown yet that it is worth the wait there. Any thread, without a lock.
     */
    private boolean evensOutSlowerGames() {
        return r.outputVsyncAvailable && r.vsyncIntervalNs >= BEAT_MIN_REFRESH_NS &&
                r.prefs.framePacing != PreferenceConfiguration.FRAME_PACING_MIN_LATENCY &&
                !r.prefs.vrr && !adaptiveInUse() && !r.hostFrameTimes && r.vulkanRenderer == null &&
                !streamExceedsDisplayRefresh();
    }

    /** Whether this stream lets the app do it, by the game's rhythm ({@link #beatDisplayNs}). Any thread, without a lock. */
    private boolean beatFits() {
        return evensOutSlowerGames() && r.sourceBeatEnabled && r.upscaler == null &&
                AvSyncOffset.appliedOffsetMs() == 0;
    }

    /** Whether the PC is to do it for now, because the app can't or finds no rhythm. Any thread. */
    boolean leavesSlowerGamesToPc() {
        return evensOutSlowerGames() && !(beatFits() && r.sourceBeat.keeps());
    }

    /**
     * A game that runs steadily below the screen's rate, 30 fps on 60 Hz for one: the time to release this picture with
     * so that it stays as long as the game meant it to ({@link SourceBeat}), or 0 where the pacing mode's own rule
     * applies. Asked once for every picture, before that rule. Decoder thread.
     */
    long beatDisplayNs(long ptsUs, long releaseNs) {
        long vsyncNs, intervalNs, leadNs;
        boolean grid;
        synchronized (r.vsyncMonitor) {
            grid = beatFits() && r.vsyncTimeNs > 0;
            vsyncNs = r.vsyncTimeNs;
            intervalNs = r.vsyncIntervalNs;
            leadNs = r.vsyncPresentationDeadlineNs + Math.max(BEAT_HANDOFF_NS, writeLeadNs(0));
        }
        int fpsMilliHz = r.streamFrameRateMilliHz;
        long hostUs = grid ? r.hostFrameClock.hostUsFor(ptsUs) : -1;
        if (hostUs < 0 || fpsMilliHz < 1000 || fpsMilliHz > 1_000_000) {
            if (beatAsked) r.sourceBeat.reset();
            beatAsked = false;
            return 0;
        }
        beatAsked = true;
        long previousTargetNs = refreshSlot.vsyncNs != 0 ? refreshSlot.targetNs : 0;
        if (!r.sourceBeat.plan(r.refreshSlots, hostUs * 1000, releaseNs, cachedFrameIntervalNs(fpsMilliHz), vsyncNs,
                intervalNs, leadNs, false, refreshSlot)) {
            return 0;
        }
        if (holdStampActive) holdStampNs(releaseNs, 1, false);
        // Never before the picture that still waits for its refresh.
        refreshSlot.targetNs = Math.max(refreshSlot.targetNs, previousTargetNs + 1);
        refreshSlotsActive = true;
        if (!beatLogged) {
            beatLogged = true;
            LimeLog.info(String.format(Locale.US, "Frame pacing: the game runs steadily below the screen's %.2f Hz, its" +
                    " pictures keep the game's own rhythm and wait one refresh at most for it", 1e9 / intervalNs));
        }
        return refreshSlot.targetNs;
    }

    /** Low latency's release time, or on an external display Balanced's. Decoder thread. */
    long directDisplayNs(long ptsUs, long releaseNs, boolean caughtUp) {
        externalHoldNs = -1;
        if (!holdsForExternalDisplay() || !r.session.frameRenderedListenerSet || AvSyncOffset.appliedOffsetMs() != 0) {
            return latencyDisplayNs(releaseNs, caughtUp);
        }
        int fpsMilliHz = r.streamFrameRateMilliHz;
        long intervalNs = r.vsyncIntervalNs;
        if (intervalNs <= 0 || fpsMilliHz < 1000 || fpsMilliHz > 1_000_000) return releaseNs;
        ExternalHold hold = externalHold;
        if (hold == null) externalHold = hold = new ExternalHold();
        long displayAtNs = hold.releaseNs(ptsUs, releaseNs, intervalNs, cachedFrameIntervalNs(fpsMilliHz));
        externalHoldNs = hold.holdNs();
        if (externalHoldNs != 0 && !externalHoldLogged) {
            externalHoldLogged = true;
            LimeLog.info(String.format(Locale.US, "Frame pacing: external display, frames are due %.2f ms before a" +
                    " refresh of %.2f ms; one that would share a refresh waits for the next, half a refresh on" +
                    " average at most", hold.limitNs() / 1e6, intervalNs / 1e6));
        }
        return displayAtNs;
    }

    /** When a frame directDisplayNs released goes to the screen, for the latency figures. */
    long directHandoffNs(long releaseNs, long displayAtNs) {
        return externalHoldNs >= 0 ? releaseNs + externalHoldNs : refreshSlotHandoffNs(releaseNs, displayAtNs);
    }

    /** Render callback thread. */
    void onFrameShown(long ptsUs, long shownNs) {
        ExternalHold hold = externalHold;
        if (hold != null) hold.shown(ptsUs, shownNs);
    }

    /**
     * Phase lock: reports the slack of a frame ready at readyNs, also with host frame times. The
     * scheduler's hold is the frame's lateness against its host time, which a capture the lock
     * moves keeps; only the vsync the hold lands on follows the new phase, and nothing it decides
     * changes readyNs. Without the report the capture phase drifted across the whole refresh.
     * A picture the decoder gave out heldNs before readyNs may still be written then ({@link WrittenTimes}).
     */
    void reportPhaseSlack(long readyNs, long heldNs) {
        // Adaptive refresh has no fixed latch; an upscaled frame is not display-ready yet.
        // hostPhaseLock is read once at the stream start: with the host not taking reports, the
        // rest, and the bridge's locks, would only run to be turned down
        if (r.stopping || !r.outputVsyncAvailable || !r.hostPhaseLock) return;
        if (r.upscaler != null) {
            r.telemetry.phaseLockOff = "upscaling";
            return;
        }
        // The scheduler gives each frame the first vsync its plan allows. With the cluster right at
        // the latch, ordinary jitter flips frames between two refreshes, so the host keeps it a
        // little earlier there.
        boolean scheduled = cachedSchedulesFrames();
        long roomNs = scheduled ? MediaCodecDecoderRenderer.SCHEDULED_LATCH_ROOM_NS : 0;
        long slackNs, intervalNs;
        // Fractional V-Sync: slack to the refresh each frame's turn comes at, over its hold.
        synchronized (r.vsyncMonitor) {
            if (adaptiveInUse()) {
                r.telemetry.phaseLockOff = "adaptive screen";
                return;
            }
            if (r.vsyncTimeNs == 0 || r.vsyncIntervalNs <= 0) {
                return;
            }
            long writeLeadNs = writeLeadNs(heldNs);
            roomNs += writeLeadNs;
            long anchorNs = heldAnchorNs;
            int refreshes = r.heldAnchorRefreshes;
            if (refreshes <= 1 || anchorNs == 0 || heldAnchorGen != displayTimingGen) {
                intervalNs = r.vsyncIntervalNs;
                if (!scheduled && refreshSlotsActive && wantsTurns()) {
                    roomNs = Math.min(TURN_ROOM_NS + Math.max(turnHandoffNs(intervalNs), writeLeadNs), intervalNs / 2);
                }
                slackNs = latchSlackNs(readyNs, r.vsyncTimeNs, intervalNs, r.vsyncPresentationDeadlineNs + roomNs);
            } else {
                if (r.prefs.framePacing == PreferenceConfiguration.FRAME_PACING_BALANCED && liveDeadline) {
                    roomNs = Math.max(roomNs, BEAT_HANDOFF_NS);
                }
                FramePacingPolicy.heldReportGrid(r.vsyncTimeNs, r.vsyncIntervalNs, anchorNs, refreshes, heldReportGridOut);
                intervalNs = heldReportGridOut[1];
                slackNs = latchSlackNs(readyNs, heldReportGridOut[0], intervalNs, r.vsyncPresentationDeadlineNs + roomNs);
            }
            reportedRoomNs = roomNs;
            // Submit on the same generation used to compute slack. A reset or ARR release
            // must not be followed by a late sample from the previous grid.
            if (slackNs < 0 || !MoonBridge.reportFrameSlack(slackNs, intervalNs)) return;
        }
        queuePhaseFlush();
    }

    /** How much earlier than the real deadline the PC was told to have the outputs ready. */
    long reportedRoomNs() {
        return reportedRoomNs;
    }

    /**
     * Phase lock for Balanced on-vsync pacing: reports when each rendered frame's decoded output
     * became ready against the {@code refreshes * vsyncIntervalNs} Choreographer wakeup grid so
     * host capture stays ahead of the polling tick instead of drifting across the refresh cliff.
     */
    private void reportBalancedPhaseSlack(long readyNs, long callbackFrameTimeNs, int callbackGen) {
        if (readyNs <= 0 || callbackFrameTimeNs <= 0 || r.stopping || !r.outputVsyncAvailable || !r.hostPhaseLock) {
            return;
        }
        if (r.upscaler != null) {
            r.telemetry.phaseLockOff = "upscaling";
            return;
        }
        long slackNs, intervalNs;
        synchronized (r.vsyncMonitor) {
            if (callbackGen != displayTimingGen) return;
            if (adaptiveInUse()) {
                r.telemetry.phaseLockOff = "adaptive screen";
                return;
            }
            int refreshes = heldRefreshes(true);
            if (refreshes <= 1) return;
            FramePacingPolicy.heldReportGrid(callbackFrameTimeNs, r.vsyncIntervalNs,
                    callbackFrameTimeNs, refreshes, heldReportGridOut);
            intervalNs = heldReportGridOut[1];
            reportedRoomNs = MediaCodecDecoderRenderer.SCHEDULED_LATCH_ROOM_NS;
            slackNs = latchSlackNs(readyNs, heldReportGridOut[0], intervalNs, reportedRoomNs);
            if (slackNs < 0 || !MoonBridge.reportFrameSlack(slackNs, intervalNs)) return;
        }
        queuePhaseFlush();
    }

    private void queuePhaseFlush() {
        r.phaseReports++;
        Handler handler = r.latencyHandler;
        if (handler != null && r.telemetry.phaseFlushQueued.compareAndSet(false, true) &&
                !handler.post(r.telemetry.flushPhaseLockReport)) {
            r.telemetry.phaseFlushQueued.set(false);
        }
    }

    // Under vsyncMonitor. A change to either side of the cadence invalidates the
    // decoder's pending HoldStamp and the grid used for phase reports.
    void invalidateHeldTimingLocked() {
        displayTimingGen++;
        heldAnchorNs = 0;
        r.heldAnchorRefreshes = 1;
    }

    void updateDisplayTiming() {
        Display display = r.streamDisplay;
        if (display == null || !display.isValid()) return;
        Display.Mode mode = display.getMode();
        if (mode == null || mode.getRefreshRate() <= 0f) return;
        // ARR capability belongs to the active output mode; a fold or mode change always
        // invalidates the previous fixed-refresh latch estimate until a fresh vsync arrives.
        boolean arrSupported = DisplayFrameRatePolicy.arrDisplay(display);
        float physicalRefreshRate = mode.getRefreshRate();
        r.reconfigure.updateUpscalingFrameRate(physicalRefreshRate);
        long intervalNs, oldIntervalNs;
        synchronized (r.vsyncMonitor) {
            r.outputHasArrSupport = arrSupported;
            r.telemetry.phaseLockOff = adaptiveInUse() ? "adaptive screen" : null;
            intervalNs = (long) (1000000000.0 / physicalRefreshRate);
            oldIntervalNs = r.vsyncIntervalNs;
            r.vsyncIntervalNs = intervalNs;
            r.vsyncPresentationDeadlineNs = display.getPresentationDeadlineNanos();
            reportedPresentationDeadlineNs = r.vsyncPresentationDeadlineNs;
            r.appVsyncOffsetNs = display.getAppVsyncOffsetNanos();
            // Wait for a sample from the new mode before reporting its phase.
            invalidateHeldTimingLocked();
            r.vsyncTimeNs = 0;
            liveDeadline = false;
            // Another change of the same mode, such as its brightness, says nothing against the spacing.
            if (oldIntervalNs != intervalNs) callbackSpacing.reset();
            spacingVerified = callbackSpacing.verified();
            resetLatencySamples();
            if (refreshSlotsActive) {
                r.refreshSlots.reset();
                refreshSlotsActive = false;
            }
            previousTargetStamped = false;
            r.pyroWaveDisplayClock.reset(r.vsyncIntervalNs);
        }
        if (oldIntervalNs != intervalNs) r.frameLatencyStats.onRefreshChange(oldIntervalNs);
        ExternalHold hold = externalHold;
        if (hold != null) hold.reset();
        if (arrSupported && r.prefs.vrr) {
            MoonBridge.releasePhaseLock();
        } else {
            MoonBridge.resetPhaseLock();
        }
        r.framePresenter.cadenceGuard.onStreamOrDisplayCadence(r.streamFrameRateMilliHz, intervalNs);
        r.compositorWatch.resetWindow();
    }

    void doFrame(long frameTimeNanos) {
        onVsync(frameTimeNanos, 0, 0, -1);
    }

    /**
     * Android 13 and newer: the vsync with SurfaceFlinger's own timeline for it. The grid anchor
     * and the latch deadline come from the preferred frame timeline instead of the display's
     * fixed offsets (see {@link VsyncTimeline}); values that cannot be right keep those.
     */
    void onFrameTimeline(long frameTimeNanos, long expectedPresentNs, long deadlineNs) {
        long intervalNs = r.vsyncIntervalNs;
        long anchorNs = VsyncTimeline.anchorNs(expectedPresentNs, frameTimeNanos, intervalNs);
        // A presentation time that cannot be right says nothing about the deadline either.
        long leadNs = anchorNs > 0 ? VsyncTimeline.deadlineLeadNs(expectedPresentNs, deadlineNs, intervalNs) : -1;
        onVsync(frameTimeNanos, anchorNs, anchorNs > 0 ? expectedPresentNs : 0, leadNs);
    }

    /** One vsync: anchorNs (0 = frameTime - appVsyncOffset), expectedPresentNs (0 = none), deadlineLeadNs (< 0 = keep fixed). */
    private void onVsync(long frameTimeNanos, long anchorNs, long expectedPresentNs, long deadlineLeadNs) {
        if (r.stopping || !r.outputVsyncAvailable || r.vulkanRenderer != null) return;

        long callbackVsyncNs, reportedNs;
        int callbackGen;
        synchronized (r.vsyncMonitor) {
            boolean slowed = callbackSpacing.ends(frameTimeNanos, r.vsyncIntervalNs);
            spacingVerified = callbackSpacing.verified();
            if (slowed && r.prefs.framePacing == PreferenceConfiguration.FRAME_PACING_BALANCED) {
                // The held turns were planned on refreshes that no longer come.
                invalidateHeldTimingLocked();
                turnRestart = true;
            }
            callbackGen = displayTimingGen;
            // Keep Choreographer cadence monotonic even when VsyncTimeline.anchorNs steps by a refresh.
            callbackVsyncNs = frameTimeNanos - r.appVsyncOffsetNs;
            r.vsyncTimeNs = anchorNs > 0 ? anchorNs : callbackVsyncNs;
            liveDeadline = anchorNs > 0 && deadlineLeadNs > 0;
            timelineSampleNs = frameTimeNanos;
            if (!liveDeadline || Math.abs(deadlineLeadNs - r.vsyncPresentationDeadlineNs) > r.vsyncIntervalNs / 2) {
                resetLatencySamples();
            }
            if (deadlineLeadNs >= 0) r.vsyncPresentationDeadlineNs = deadlineLeadNs;
            reportedNs = reportedPresentationDeadlineNs;
        }
        if (deadlineLeadNs >= 0 && VsyncTimeline.worthLogging(loggedDeadlineLeadNs, deadlineLeadNs)) {
            loggedDeadlineLeadNs = deadlineLeadNs;
            LimeLog.info(String.format(Locale.US,
                    "Vsync timeline: buffers due %.2f ms before their vsync (the display reports %.2f ms)",
                    deadlineLeadNs / 1e6, reportedNs / 1e6));
        }
        if ((r.videoFormat & MoonBridge.VIDEO_FORMAT_MASK_PYROWAVE) != 0 &&
                cachedUsesPyroWaveDisplayClock()) {
            // This only publishes immutable Java values. No Vulkan call or renderer lock can
            // delay the display callback or race native teardown.
            r.pyroWaveDisplayClock.observe(expectedPresentNs > 0 ? expectedPresentNs : callbackVsyncNs);
        }
        if (r.prefs.framePacing != PreferenceConfiguration.FRAME_PACING_BALANCED ||
                (r.videoFormat & MoonBridge.VIDEO_FORMAT_MASK_PYROWAVE) != 0 ||
                !balancedPacesOnVsync()) {
            // Other modes (and Balanced when 1:1 with phase-lock or exceeding display refresh)
            // render from the decoder thread; this callback only tracks vsync.
            r.recovery.doCodecRecoveryIfRequired(MediaCodecDecoderRenderer.CR_FLAG_CHOREOGRAPHER);
            postVsyncCallback();
            return;
        }

        // Only the Choreographer thread advances the cadence. A rate change starts a new
        // timeline here instead of racing its deadline from a connection/UI callback.
        int fpsMilliHz = r.streamFrameRateMilliHz;
        long intervalNs = r.vsyncIntervalNs;
        if (pacingFrameRateMilliHz != fpsMilliHz || pacingIntervalNs != intervalNs) {
            pacingFrameRateMilliHz = fpsMilliHz;
            pacingIntervalNs = intervalNs;
            nextFrameTimeNanos = 0;
            missedDueVsync = false;
        }

        if (turnRestart) {
            turnRestart = false;
            nextFrameTimeNanos = 0;
        }

        // Don't render unless a new frame is due. This prevents microstutter when streaming
        // at a frame rate that doesn't match the display (such as 60 FPS on 120 Hz): on a whole
        // multiple each frame gets the same number of refreshes, as fractional V-Sync holds them,
        // so the setting does nothing here (SettingRules.fractionalVsyncApplies). Phase lock
        // reports decoder-ready arrival slack against this held render grid (reportBalancedPhaseSlack).
        if (FramePacingPolicy.isFrameDue(nextFrameTimeNanos, callbackVsyncNs, intervalNs)) {
            int nextOutputBuffer;
            boolean waitedBehind;
            synchronized (r.outputBufferQueue) {
                nextOutputBuffer = r.outputBufferQueue.poll();
                waitedBehind = r.bunches.shown(r.nowNs(), !r.outputBufferQueue.isEmpty());
            }
            if (nextOutputBuffer == IntRing.EMPTY) {
                missedDueVsync = true;
            } else {
                long releaseNs = r.nowNs();
                long outputNs = r.frameLatencyStats.getOutputNs(nextOutputBuffer);
                try {
                    if (r.framePresenter.displayQueueDropDue(releaseNs)) {
                        // The cadence goes on as if it was shown: the screen keeps the previous frame.
                        r.framePresenter.dropForDisplayQueue(nextOutputBuffer, releaseNs);
                    } else {
                        long displayAtNs = planRefreshSlot(releaseNs, vsyncRefreshSlot, false);
                        long handoffAtNs = vsyncRefreshSlot.vsyncNs != 0 ?
                                releaseNs + vsyncRefreshSlot.holdNs : displayAtNs;
                        r.framePresenter.releaseOutputFrame(nextOutputBuffer, releaseNs, handoffAtNs, displayAtNs);
                        r.noteFrameRendered();
                    }
                    nextFrameTimeNanos = FramePacingPolicy.nextFrameTimeNsMilliHz(
                            missedDueVsync ? 0L : nextFrameTimeNanos, callbackVsyncNs, intervalNs, fpsMilliHz);
                    missedDueVsync = false;
                    // One that waited behind another was early on purpose: the host must not send later for it.
                    if (!waitedBehind) reportBalancedPhaseSlack(outputNs, frameTimeNanos, callbackGen);
                } catch (IllegalStateException ignored) {
                    // The frame was counted as submitted before the release threw.
                    r.frameLatencyStats.onReleaseFailed(releaseNs);
                    try {
                        // Try to avoid leaking the output buffer by releasing it without rendering
                        r.videoDecoder.releaseOutputBuffer(nextOutputBuffer, false);
                    } catch (IllegalStateException e) {
                        // This will leak nextOutputBuffer, but there's really nothing else we can do
                        LimeLog.severe("Releasing the pacer's output buffer failed: " + e.getClass().getSimpleName() + ": " + e.getMessage());
                        r.recovery.handleDecoderException(e);
                    }
                }
            }
        }

        // Attempt codec recovery even if we have nothing to render right now. Recovery can still
        // be required even if the codec died before giving any output.
        r.recovery.doCodecRecoveryIfRequired(MediaCodecDecoderRenderer.CR_FLAG_CHOREOGRAPHER);

        // Request another callback for next frame
        postVsyncCallback();
    }

    /** Asks for the next vsync, with its frame timeline on Android 13 and newer. Choreographer thread only. */
    private void postVsyncCallback() {
        if (r.stopping || r.vulkanRenderer != null || choreographerHandlerThread == null) return;
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU) {
            if (frameTimelineCallback == null) frameTimelineCallback = FrameTimelineCallback.create(r);
            FrameTimelineCallback.post(frameTimelineCallback);
        } else {
            Choreographer.getInstance().postFrameCallback(r);
        }
    }

    /** Cancels the vsync request. Choreographer thread only. */
    private void removeVsyncCallback() {
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU && frameTimelineCallback != null) {
            FrameTimelineCallback.remove(frameTimelineCallback);
        }
        Choreographer.getInstance().removeFrameCallback(r);
    }

    /** Android 13's vsync callback, kept apart so older versions never load its types. */
    @RequiresApi(Build.VERSION_CODES.TIRAMISU)
    private static final class FrameTimelineCallback implements Choreographer.VsyncCallback {
        private final MediaCodecDecoderRenderer renderer;

        private FrameTimelineCallback(MediaCodecDecoderRenderer renderer) {
            this.renderer = renderer;
        }

        static Object create(MediaCodecDecoderRenderer renderer) {
            return new FrameTimelineCallback(renderer);
        }

        static void post(Object callback) {
            Choreographer.getInstance().postVsyncCallback((FrameTimelineCallback) callback);
        }

        static void remove(Object callback) {
            Choreographer.getInstance().removeVsyncCallback((FrameTimelineCallback) callback);
        }

        @Override
        public void onVsync(Choreographer.FrameData data) {
            Choreographer.FrameTimeline timeline = data.getPreferredFrameTimeline();
            renderer.onFrameTimeline(data.getFrameTimeNanos(), timeline.getExpectedPresentationTimeNanos(),
                    timeline.getDeadlineNanos());
        }
    }

    synchronized void startChoreographerThread() {
        if (r.stopping || choreographerHandlerThread != null) return;
        // Local output tracks vsync for phase-lock reports; only balanced renders here.
        // External output still observes mode changes for upscaling, but cannot use
        // the internal display's callback as an external pacing or phase signal.
        // We use a separate thread to avoid any main thread delays from delaying rendering
        // Balanced pacing presents frames on Choreographer, so give it the same priority as the decoder thread.
        int priority = r.prefs.framePacing == PreferenceConfiguration.FRAME_PACING_BALANCED ?
                Process.THREAD_PRIORITY_URGENT_DISPLAY : Process.THREAD_PRIORITY_DISPLAY;
        HandlerThread thread = new HandlerThread("Video - Choreographer", priority);
        thread.start();
        choreographerThreads.removeIf(t -> !t.isAlive());
        choreographerThreads.add(thread);
        waitedForChoreographers = false;

        r.streamDisplay = r.outputDisplay;
        DisplayManager dm = (DisplayManager) r.context.getSystemService(Context.DISPLAY_SERVICE);
        displayManager = dm;

        // Per-thread delegating listener so an old quitting thread cannot unregister a restarted thread's listener.
        DisplayManager.DisplayListener listener = new DisplayManager.DisplayListener() {
            @Override public void onDisplayAdded(int displayId) { r.displayListener.onDisplayAdded(displayId); }
            @Override public void onDisplayRemoved(int displayId) { r.displayListener.onDisplayRemoved(displayId); }
            @Override public void onDisplayChanged(int displayId) { r.displayListener.onDisplayChanged(displayId); }
        };

        // Start the frame callbacks
        Handler handler = new Handler(thread.getLooper());
        choreographerHandlerThread = thread;
        choreographerHandler = handler;
        activeDisplayListener = listener;
        handler.post(() -> {
            if (choreographerHandlerThread != thread) return;
            dm.registerDisplayListener(listener, handler);
            updateDisplayTiming();
            if (needsVsyncCallbacks()) {
                postVsyncCallback();
            }
        });
    }

    synchronized void quitChoreographerThread() {
        // Post a quit message to the Choreographer looper (if we have one)
        Handler handler = choreographerHandler;
        HandlerThread thread = choreographerHandlerThread;
        DisplayManager dm = displayManager;
        DisplayManager.DisplayListener listener = activeDisplayListener;
        if (handler == null || thread == null) return;
        choreographerHandler = null;
        choreographerHandlerThread = null;
        activeDisplayListener = null;
        handler.post(() -> {
            if (dm != null && listener != null) {
                dm.unregisterDisplayListener(listener);
            }
            // Deregister the frame callback (if registered)
            if (r.outputVsyncAvailable) {
                removeVsyncCallback();
            }
            // Don't allow any further messages to be queued
            thread.quit();
        });
    }

    /** Wait once at stop. Cleanup checks again for callbacks that finished after the deadline. */
    boolean joinChoreographerThread() {
        HandlerThread[] pending;
        synchronized (this) {
            if (waitedForChoreographers || choreographerThreads.isEmpty()) return choreographersEnded();
            waitedForChoreographers = true;
            pending = choreographerThreads.toArray(new HandlerThread[0]);
        }
        // Never hold the lifecycle lock while waiting for a callback. All loopers
        // share one bound so renderer switches cannot multiply the shutdown wait.
        long deadline = System.nanoTime() + TimeUnit.SECONDS.toNanos(2);
        try {
            for (HandlerThread thread : pending) {
                if (thread == Thread.currentThread()) continue;
                TimeUnit.NANOSECONDS.timedJoin(thread, deadline - System.nanoTime());
                if (thread.isAlive()) {
                    LimeLog.severe("Choreographer thread " + thread.getName() +
                            " still running after the 2000 ms shutdown wait");
                }
            }
        } catch (InterruptedException e) {
            LimeLog.severe("Interrupted waiting for the choreographer thread to stop: " +
                    e.getClass().getSimpleName() + ": " + e.getMessage());
            Thread.currentThread().interrupt();
        }
        return choreographersEnded();
    }

    private synchronized boolean choreographersEnded() {
        choreographerThreads.removeIf(thread -> !thread.isAlive());
        return choreographerThreads.isEmpty();
    }

    /**
     * Whether the stream's screen is currently timed as adaptive (ARR). With VRR off, Nightjar
     * pins a fixed display mode and votes the fixed refresh rate ({@code useArr = false},
     * {@code powerSavingsBalanced = false}, {@code CHANGE_FRAME_RATE_ALWAYS}), so ARR-capable
     * panels run fixed-refresh timing (phase lock, latch recovery, display-queue watch, and
     * Fractional V-Sync) unless VRR is on (nightjar#382). Under vsyncMonitor.
     */
    boolean adaptiveInUse() {
        return DisplayFrameRatePolicy.adaptiveInUse(r.outputHasArrSupport, r.prefs.vrr, true);
    }

    /** How often the game presents: the measured content rate once steady, else the stream's. */
    long contentIntervalNs() {
        int milliHz = r.hostFrameClock.contentRateMilliHz();
        return milliHz >= 1000 ? 1_000_000_000_000L / milliHz : cachedFrameIntervalNs(r.streamFrameRateMilliHz);
    }

    int heldRefreshes() {
        return heldRefreshes(r.prefs.fractionalVsync);
    }

    private int heldRefreshes(boolean fractional) {
        long intervalNs = r.vsyncIntervalNs;
        if (intervalNs <= 0) return 1;
        boolean vrr = vrrForHolds(adaptiveInUse());
        int fpsMilliHz = r.streamFrameRateMilliHz;
        HeldRefreshesCache cache = heldRefreshesCache;
        if (cache != null
                && intervalNs == cache.intervalNs
                && fpsMilliHz == cache.fpsMilliHz
                && vrr == cache.vrr
                && fractional == cache.fractional) {
            return cache.refreshes;
        }
        int refreshes = FramePacingPolicy.refreshesPerFrame(1e9 / intervalNs, fpsMilliHz / 1000.0,
                vrr, fractional);
        heldRefreshesCache = new HeldRefreshesCache(intervalNs, fpsMilliHz, vrr, fractional, refreshes);
        return refreshes;
    }

    private boolean vrrForHolds(boolean arr) {
        return r.prefs.vrr || arr;
    }

    boolean holdsNothingForVrr() {
        return vrrForHolds(adaptiveInUse());
    }

    // Guarded by vsyncMonitor. A new timeline must not inherit a pending turn.
    private void resetLatencySamples() {
        previousFastReleaseNs = 0;
        previousTargetStamped = false;
        latchConflicts.reset();
    }

    void resetLatencyRecovery() {
        synchronized (r.vsyncMonitor) {
            resetLatencySamples();
            forgetDecoderSlot();
        }
    }

    void forgetBypassedTurn() {
        synchronized (r.vsyncMonitor) {
            forgetDecoderSlot();
            invalidateHeldTimingLocked();
            r.sourceBeat.reset();
        }
    }

    private void forgetDecoderSlot() {
        previousTargetStamped = false;
        if (refreshSlot.vsyncNs != 0 || refreshSlotsActive) {
            r.refreshSlots.reset();
            refreshSlotsActive = false;
            refreshSlot.vsyncNs = 0;
        }
    }

    long latencyDisplayNs(long releaseNs) {
        return latencyDisplayNs(releaseNs, false);
    }

    /**
     * At 1:1 even a host accepting phase reports can have no spare picture to steer.
     * Keep reporting unpaced readiness, including when two outputs need separate turns.
     */
    long latencyDisplayNs(long releaseNs, boolean caughtUp) {
        if (r.prefs.ultraLowLatency) return ultraDisplayNs(releaseNs);
        int fpsMilliHz = r.streamFrameRateMilliHz;
        long vsyncNs, intervalNs, recoveryLeadNs = 0;
        boolean fast = false, restart = false;
        synchronized (r.vsyncMonitor) {
            // A decoded burst has already shed its stale frames. Start a fresh
            // turn, retaining the previous timestamp floor in fastDisplayNs.
            if (caughtUp) resetLatencySamples();
            vsyncNs = r.vsyncTimeNs;
            intervalNs = r.vsyncIntervalNs;
            if (liveDeadline && r.refreshSlotsEnabled && r.outputVsyncAvailable &&
                    fpsMilliHz >= 1000 && fpsMilliHz <= 1_000_000 &&
                    !r.prefs.vrr && !adaptiveInUse() && r.upscaler == null && r.vulkanRenderer == null &&
                    AvSyncOffset.appliedOffsetMs() == 0) {
                long frameNs = cachedFrameIntervalNs(fpsMilliHz);
                long leadNs = r.vsyncPresentationDeadlineNs;
                // The grid anchor can be nearly a refresh older than the callback
                // it came from. Age the sample by its frame time instead.
                if (intervalNs <= VsyncTimeline.MAX_SHORT_TURN_NS && releaseNs >= vsyncNs &&
                        VsyncTimeline.freshAtPanelRate(releaseNs, timelineSampleNs, intervalNs, leadNs, frameNs)) {
                    // Track the turn of immediate outputs too. Waiting for a run of
                    // collisions loses the first frame of every short crossing.
                    fast = true;
                    long spacingNs = releaseNs - previousFastReleaseNs;
                    restart = previousFastReleaseNs == 0 || spacingNs < intervalNs / 4 ||
                            spacingNs > 2 * intervalNs;
                    previousFastReleaseNs = releaseNs;
                    // A half-millisecond safety margin can move an on-time release
                    // across the latch. Allow 1% of a turn for the codec handoff.
                    recoveryLeadNs = leadNs + intervalNs / 100;
                } else {
                    previousFastReleaseNs = 0;
                    recoveryLeadNs = latchConflicts.recoveryLeadNs(releaseNs, vsyncNs, intervalNs, leadNs, frameNs);
                }
            } else {
                resetLatencySamples();
            }
        }
        if (recoveryLeadNs != 0) {
            if (holdStampActive) holdStampNs(releaseNs, 1, false);
            if (fast) {
                return fastDisplayNs(releaseNs, vsyncNs, intervalNs, recoveryLeadNs, restart);
            }
            return stampRefreshSlot(releaseNs, vsyncNs, intervalNs, recoveryLeadNs, refreshSlot);
        }
        // Intentional exit from fixed-grid recovery (stale timeline, VRR on, or disabled):
        // drop the slot and return immediate releaseNs (covered by MediaCodecPhaseReportTest).
        forgetDecoderSlot();
        return r.hostPhaseLock ? heldDisplayNs(releaseNs) : releaseNs;
    }

    /**
     * Ultra low latency: every output goes to the screen at once. Of two that reach the same refresh Android
     * shows the newer one, and none waits for a turn of its own. {@link #reportPhaseSlack} goes on telling the PC
     * when they were ready.
     */
    private long ultraDisplayNs(long releaseNs) {
        forgetDecoderSlot();
        if (holdStampActive) holdStampNs(releaseNs, 1, false);
        watchShownAtOnce(releaseNs);
        return releaseNs;
    }

    /** Counts what the screen can show of outputs that go out at once. Decoder thread. */
    void watchShownAtOnce(long releaseNs) {
        long vsyncNs, intervalNs, leadNs;
        synchronized (r.vsyncMonitor) {
            boolean grid = r.outputVsyncAvailable && r.vsyncTimeNs != 0 && !adaptiveInUse();
            vsyncNs = grid ? r.vsyncTimeNs : 0;
            intervalNs = r.vsyncIntervalNs;
            leadNs = r.vsyncPresentationDeadlineNs;
        }
        int fpsMilliHz = r.streamFrameRateMilliHz;
        r.shownAtOnce.onPicture(releaseNs, vsyncNs, intervalNs, leadNs,
                fpsMilliHz >= 1000 && fpsMilliHz <= 1_000_000 ? cachedFrameIntervalNs(fpsMilliHz) : 0);
    }

    private long fastDisplayNs(long releaseNs, long vsyncNs, long intervalNs, long leadNs, boolean restart) {
        long previousTurnNs = restart ? 0 : refreshSlot.vsyncNs;
        boolean wasTargetStamped = !restart && previousTargetStamped;
        long previousTargetNs = refreshSlot.vsyncNs != 0 ? refreshSlot.targetNs : 0;
        long slackNs = latchSlackNs(releaseNs, vsyncNs, intervalNs, leadNs);
        // A frame arriving early can still take its predecessor's turn. Keep the
        // claim across jitter, letting the planner shed a sustained offset.
        if (restart) forgetDecoderSlot();
        refreshSlotsActive = true;
        r.refreshSlots.plan(releaseNs, vsyncNs, intervalNs, leadNs, RefreshSlots.BY_CLOCK, refreshSlot);
        if (refreshSlot.vsyncNs == 0) {
            previousTargetStamped = false;
            return releaseNs;
        }
        // A shorter live deadline can move the earliest reachable refresh back
        // under an existing claim. Never hold for two refreshes to preserve it;
        // intentionally abandon the slot to immediate releaseNs (covered by
        // changingDeadlineCannotStretchAOneRefreshHoldIntoTwo).
        if (refreshSlot.holdNs > intervalNs) {
            forgetDecoderSlot();
            return releaseNs;
        }

        // A release just past the predicted latch can still replace the previous
        // buffer. Also on high-refresh panels whose presentation deadline exceeds
        // one refresh (e.g. 10.4 ms lead on 120 Hz / 8.33 ms), a previously stamped
        // turn's targetNs is still ahead of releaseNs when the next turn arrives;
        // clamping to previousTargetNs + 1 would stamp this frame onto the
        // previous turn's vsync and replace it in SurfaceFlinger's queue.
        // Gate on previousTargetStamped (true only when the prior frame emitted the
        // planned vsync - iv/2 target and was not shared) so immediate fallbacks
        // never trigger protection while stamped turns cannot chain-collide.
        boolean atEdge = previousTurnNs != 0 && slackNs > intervalNs - intervalNs / 16 &&
                Math.abs(refreshSlot.vsyncNs - previousTurnNs - intervalNs) < intervalNs / 2;
        boolean protectsPendingHeldTurn = !restart && wasTargetStamped && previousTurnNs != 0 &&
                previousTargetNs >= releaseNs && refreshSlot.vsyncNs > previousTurnNs;
        if (refreshSlot.holdNs == 0 && !atEdge && !protectsPendingHeldTurn) {
            // Return to immediate timestamps without reversing a pending pair,
            // including when a tight burst restarts right after a held frame.
            refreshSlot.targetNs = Math.max(releaseNs, previousTargetNs + 1);
            previousTargetStamped = false;
        } else if (previousTargetNs != 0 && refreshSlot.targetNs <= previousTargetNs) {
            // Enforce monotonic timestamps across held/edge/protected plans too
            // (e.g., when a live presentation-deadline drop pulls the next held
            // target back under a previously emitted floor).
            refreshSlot.targetNs = previousTargetNs + 1;
            previousTargetStamped = false;
        } else {
            previousTargetStamped = !refreshSlot.shared;
        }
        return refreshSlot.targetNs;
    }

    long heldDisplayNs(long releaseNs) {
        // Low latency uses a fractional hold only with host phase lock. Recovery at
        // the panel's own rate uses a separate grid and never enables a fractional hold.
        int refreshes = r.prefs.framePacing == PreferenceConfiguration.FRAME_PACING_MIN_LATENCY
                && !r.hostPhaseLock ? 1 : heldRefreshes();
        long stampNs = holdStampNs(releaseNs, refreshes, false);
        return stampNs != 0 ? stampNs : releaseNs;
    }

    long smoothDisplayNs(long releaseNs) {
        int refreshes = heldRefreshes(true);
        // A 1:1 stream has no fractional hold. Untimed releases in a burst can then
        // land on the same refresh and leave the next one empty. Give each output
        // a turn on the same bounded grid as Balanced, without its queue draining.
        if (refreshes == 1 &&
                r.prefs.framePacing == PreferenceConfiguration.FRAME_PACING_MAX_SMOOTHNESS &&
                !r.hostFrameTimes && !holdsNothingForVrr() && r.vulkanRenderer == null) {
            // Forget a previous fractional cadence when the display changes modes.
            if (holdStampActive) holdStampNs(releaseNs, 1, true);
            long target = planRefreshSlot(releaseNs, refreshSlot, false);
            // Without a usable grid keep MediaCodec's untimed release overload.
            return refreshSlot.vsyncNs != 0 ? target : 0;
        }
        forgetDecoderSlot();
        return holdStampNs(releaseNs, refreshes, true);
    }

    private long holdStampNs(long releaseNs, int refreshes, boolean everyFrame) {
        long vsyncNs, intervalNs, deadlineNs;
        int gen;
        boolean canHold;
        boolean balanced = r.prefs.framePacing == PreferenceConfiguration.FRAME_PACING_BALANCED;
        synchronized (r.vsyncMonitor) {
            vsyncNs = r.vsyncTimeNs;
            intervalNs = r.vsyncIntervalNs;
            deadlineNs = r.vsyncPresentationDeadlineNs;
            gen = displayTimingGen;
            if (balanced && liveDeadline) deadlineNs += BEAT_HANDOFF_NS;
            canHold = refreshes > 1 && vsyncNs != 0 && intervalNs > 0 && r.outputVsyncAvailable;
            if (!canHold && !holdStampActive) {
                heldAnchorNs = 0;
                r.heldAnchorRefreshes = 1;
                heldAnchorGen = gen;
                return 0;
            }
        }
        if (holdStampActive && holdStampGen != gen) {
            // Reset native HoldStamp on its owning decoder thread after a display timing change.
            holdStamp.step(releaseNs, 0, 0, 0, 1, false, false);
            holdStampActive = false;
            // invalidateHeldTimingLocked already cleared the anchor for this generation.
            if (!canHold) return 0;
        }
        if (everyFrame && !balanced && canHold && refreshes != smoothHoldLogged) {
            smoothHoldLogged = refreshes;
            LimeLog.info(String.format(Locale.US,
                    "Smooth pacing: each frame waits for its turn, %d refreshes of %.2f ms", refreshes, intervalNs / 1e6));
        }
        if (!holdStamp.step(releaseNs, vsyncNs, intervalNs, deadlineNs, refreshes, everyFrame, r.outputVsyncAvailable) ||
                holdStamp.out[0] == 0) {
            holdStampActive = false;
            synchronized (r.vsyncMonitor) {
                if (displayTimingGen == gen) {
                    heldAnchorNs = 0;
                    r.heldAnchorRefreshes = 1;
                    heldAnchorGen = gen;
                }
            }
            return 0;
        }
        synchronized (r.vsyncMonitor) {
            if (displayTimingGen != gen) {
                // A display mode switch raced while stepping; drop the stale hold anchor.
                holdStamp.step(releaseNs, 0, 0, 0, 1, false, false);
                holdStampActive = false;
                return 0;
            }
            heldAnchorNs = holdStamp.out[1];
            r.heldAnchorRefreshes = (int) holdStamp.out[2];
            heldAnchorGen = gen;
        }
        holdStampActive = true;
        holdStampGen = gen;
        return holdStamp.out[0];
    }

    boolean keepsBurstForRefreshSlot(long nowNs) {
        if (r.prefs.framePacing != PreferenceConfiguration.FRAME_PACING_BALANCED || r.hostFrameTimes) {
            return false;
        }
        long vsyncNs, intervalNs, deadlineNs;
        boolean grid;
        synchronized (r.vsyncMonitor) {
            grid = r.refreshSlotsEnabled && r.outputVsyncAvailable && r.upscaler == null && !r.prefs.vrr &&
                    r.vsyncTimeNs != 0 && r.vsyncIntervalNs > 0;
            vsyncNs = r.vsyncTimeNs;
            intervalNs = r.vsyncIntervalNs;
            deadlineNs = r.vsyncPresentationDeadlineNs + turnHandoffNs(intervalNs);
        }
        int fpsMilliHz = r.streamFrameRateMilliHz;
        if (!grid || fpsMilliHz < 1000 || fpsMilliHz > 1_000_000 ||
                !cachedRefreshSlotsApplies(cachedFrameIntervalNs(fpsMilliHz), intervalNs)) {
            return false;
        }
        return !r.refreshSlots.earliestClaimed(nowNs, vsyncNs, intervalNs, deadlineNs);
    }

    long refreshSlotHandoffNs(long releaseNs, long displayAtNs) {
        return refreshSlot.vsyncNs != 0 ? releaseNs + refreshSlot.holdNs : displayAtNs;
    }

    long planRefreshSlot(long releaseNs) {
        return planRefreshSlot(releaseNs, refreshSlot, true);
    }

    private long planRefreshSlot(long releaseNs, RefreshSlots.Slot slot, boolean allowHold) {
        long vsyncNs, intervalNs, deadlineNs;
        boolean grid;
        synchronized (r.vsyncMonitor) {
            // VRR off votes a fixed-source refresh even on Android 16 ARR panels; FrameData gives live timing.
            grid = r.refreshSlotsEnabled && r.outputVsyncAvailable && r.upscaler == null && !r.prefs.vrr &&
                    r.vsyncTimeNs != 0 && r.vsyncIntervalNs > 0;
            vsyncNs = r.vsyncTimeNs;
            intervalNs = r.vsyncIntervalNs;
            deadlineNs = r.vsyncPresentationDeadlineNs + (slot == refreshSlot ? turnHandoffNs(intervalNs) : 0);
        }
        int fpsMilliHz = r.streamFrameRateMilliHz;
        if (!grid || fpsMilliHz < 1000 || fpsMilliHz > 1_000_000 ||
                !cachedRefreshSlotsApplies(cachedFrameIntervalNs(fpsMilliHz), intervalNs)) {
            if (refreshSlotsActive) {
                r.refreshSlots.reset();
                refreshSlotsActive = false;
            }
            previousTargetStamped = false;
            slot.vsyncNs = 0;
            slot.shared = false;
            slot.holdNs = 0;
            if (allowHold && stampBalancedOutput(fpsMilliHz, intervalNs)) {
                long target = holdStampNs(releaseNs, heldRefreshes(true), true);
                return target != 0 ? target : releaseNs;
            }
            return allowHold ? heldDisplayNs(releaseNs) : releaseNs;
        }
        if (allowHold && holdStampActive) {
            holdStampNs(releaseNs, 1, false);
        }
        return stampRefreshSlot(releaseNs, vsyncNs, intervalNs, deadlineNs, slot);
    }

    /** Balanced and Smoothest wait for turns of their own, so the PC is asked for their outputs a little earlier. */
    private boolean wantsTurns() {
        return r.prefs.framePacing == PreferenceConfiguration.FRAME_PACING_BALANCED ||
                r.prefs.framePacing == PreferenceConfiguration.FRAME_PACING_MAX_SMOOTHNESS;
    }

    /**
     * They also keep a refresh of reserve while outputs need it. Smoothest does on every screen: who picks it takes
     * delay for even motion. So does Balanced from 120 Hz on (119.88 Hz too). The interval is the one the output is
     * planned with, so a new screen mode counts at once.
     */
    private boolean keepsReserve(long intervalNs) {
        return r.prefs.framePacing == PreferenceConfiguration.FRAME_PACING_MAX_SMOOTHNESS ||
                r.prefs.framePacing == PreferenceConfiguration.FRAME_PACING_BALANCED &&
                        intervalNs <= VsyncTimeline.MAX_SHORT_TURN_NS;
    }

    /**
     * On a slower screen a refresh is longer, up to 16.7 ms for every output of a game that keeps arriving just before
     * the latch. There Balanced keeps it until it has cost 2 ms on average, and goes by the clock until that is made up
     * for.
     */
    private boolean keepsReserveWithinLimit() {
        return r.prefs.framePacing == PreferenceConfiguration.FRAME_PACING_BALANCED && r.refreshSlots.affordsReserve();
    }

    /**
     * In Smoothest it stays for ten seconds after it was needed again. By the distance to the latch it went too early on
     * a screen that also loses outputs well ahead of it (nightjar#450).
     */
    private int reserveRule(long intervalNs) {
        if (r.prefs.framePacing == PreferenceConfiguration.FRAME_PACING_MAX_SMOOTHNESS) return RefreshSlots.AFTER_USE;
        return keepsReserve(intervalNs) || keepsReserveWithinLimit() ? RefreshSlots.WHILE_NEEDED : RefreshSlots.BY_CLOCK;
    }

    /**
     * Where the reserve stays too: a repeat in sight is worth a wait there. In Balanced below 120 Hz it cost a game that
     * drifts past the latch 2 ms (60 Hz, the reserve by the clock). Only where the PC is steered: it brings the outputs
     * that much earlier, so that hardly one waits a refresh longer for it.
     */
    private long turnHandoffNs(long intervalNs) {
        return r.hostPhaseLock && keepsReserve(intervalNs) ? Math.max(TURN_HANDOFF_NS, writeLeadNs(0)) : 0;
    }

    /** How much earlier a picture has to go because it is still being written, half a refresh at most. */
    private long writeLeadNs(long heldNs) {
        return Math.min(r.writtenTimes.leadNs(heldNs, r.vsyncPresentationDeadlineNs), r.vsyncIntervalNs / 2);
    }

    @Override public boolean usesWriteLead() {
        return r.vsyncIntervalNs > 0 && !streamExceedsDisplayRefresh() && !adaptiveInUse() &&
                (r.hostPhaseLock || beatFits());
    }

    @Override public long intervalNs() {
        return r.vsyncIntervalNs;
    }

    @Override public long deadlineNs() {
        return r.vsyncPresentationDeadlineNs;
    }

    private long stampRefreshSlot(long releaseNs, long vsyncNs, long intervalNs, long deadlineNs,
                                  RefreshSlots.Slot slot) {
        refreshSlotsActive = true;
        // The vsync queue has a slot of its own. It releases on the display's own beat, always as far
        // ahead of the latch, so that distance says nothing about the reserve: it goes by the clock.
        int reserve = slot == refreshSlot ? reserveRule(intervalNs) : RefreshSlots.BY_CLOCK;
        r.refreshSlots.plan(releaseNs, vsyncNs, intervalNs, deadlineNs, reserve, slot);
        if (!slotPlateauLogged) {
            slotPlateauLogged = true;
            LimeLog.info(String.format(Locale.US,
                    "Frame pacing: each output takes the next free refresh, one per refresh (%.2f ms, due %.2f ms before it)",
                    intervalNs / 1e6, (intervalNs / 2) / 1e6));
        }
        if (slot.shared && !slotSharedLogged) {
            slotSharedLogged = true;
            LimeLog.info("Frame pacing: a surplus output shares the refresh already claimed, replacing the older buffer there");
        }
        return slot.targetNs;
    }

    /** Whether the stream exceeds the display's reported Choreographer refresh rate (nightjar#231). */
    boolean streamExceedsDisplayRefresh() {
        return streamExceedsDisplayRefresh(r.streamFrameRateMilliHz, r.vsyncIntervalNs);
    }

    private boolean streamExceedsDisplayRefresh(int fpsMilliHz, long intervalNs) {
        ExceedsRefreshCache cache = exceedsRefreshCache;
        if (cache != null && fpsMilliHz == cache.fpsMilliHz && intervalNs == cache.intervalNs) {
            return cache.exceeds;
        }
        boolean exceeds = FramePacingPolicy.streamExceedsDisplayRefresh(fpsMilliHz, intervalNs);
        exceedsRefreshCache = new ExceedsRefreshCache(fpsMilliHz, intervalNs, exceeds);
        return exceeds;
    }

    // A real local FrameTimeline lets MediaCodec queue each picture in advance. A codec
    // echo is neither evidence for nor against the display honoring the requested time.
    // The callbacks have to come at the mode's own rate, or half of the planned turns do not exist.
    private boolean stampBalancedOutput(int fpsMilliHz, long intervalNs) {
        return liveDeadline && spacingVerified && r.refreshSlotsEnabled && r.outputVsyncAvailable && intervalNs > 0 &&
                fpsMilliHz >= 1000 && fpsMilliHz <= 1_000_000 &&
                cachedFrameIntervalNs(fpsMilliHz) * 20 > intervalNs * 21 &&
                r.prefs.framePacing == PreferenceConfiguration.FRAME_PACING_BALANCED &&
                !r.hostFrameTimes && !r.prefs.vrr && r.upscaler == null && r.vulkanRenderer == null &&
                !r.prefs.enableHdr && !r.prefs.frameWarp && !r.prefs.frameGeneration.on() &&
                AvSyncOffset.appliedOffsetMs() == 0 && !r.activity.isInPictureInPictureMode() &&
                heldRefreshes(true) > 1;
    }

    /** Balanced, see FramePacingPolicy.balancedPacesOnVsync. Host frame times keep the vsync callback. */
    boolean balancedPacesOnVsync() {
        long intervalNs = r.vsyncIntervalNs;
        int fpsMilliHz = r.streamFrameRateMilliHz;
        if (streamExceedsDisplayRefresh(fpsMilliHz, intervalNs)) return false;
        if (r.hostFrameTimes) return true;
        if (!r.outputVsyncAvailable) return true;
        if (stampBalancedOutput(fpsMilliHz, intervalNs)) return false;
        boolean phaseLock = r.hostPhaseLock;
        boolean dropLate = true;
        BalancedPacesCache cache = balancedPacesCache;
        if (cache != null
                && phaseLock == cache.phaseLock
                && dropLate == cache.dropLate
                && fpsMilliHz == cache.fpsMilliHz
                && intervalNs == cache.intervalNs) {
            return cache.paces;
        }
        boolean paces = FramePacingPolicy.balancedPacesOnVsync(phaseLock, dropLate, fpsMilliHz, intervalNs);
        balancedPacesCache = new BalancedPacesCache(phaseLock, dropLate, fpsMilliHz, intervalNs, paces);
        return paces;
    }

    ScheduledRelease.Port createReleasePort() {
        return new ReleasePort();
    }

    /** The scheduled release's view of the codec, the clock and the display. */
    private final class ReleasePort implements ScheduledRelease.Port {
        private final BufferInfo info = new BufferInfo();

        @Override public long nanoTime() {
            return System.nanoTime();
        }

        @Override public void timing(ScheduledRelease.Timing out) {
            synchronized (r.vsyncMonitor) {
                out.grid = r.outputVsyncAvailable && r.upscaler == null && !adaptiveInUse() &&
                        r.vsyncTimeNs != 0 && r.vsyncIntervalNs > 0 &&
                        !streamExceedsDisplayRefresh(r.streamFrameRateMilliHz, r.vsyncIntervalNs);
                out.vsyncNs = r.vsyncTimeNs;
                out.intervalNs = r.vsyncIntervalNs;
                out.deadlineNs = r.vsyncPresentationDeadlineNs;
            }
        }

        @Override public long heldPtsUs() {
            return heldPtsUs;
        }

        /** The caller has checked that the held frame may be dropped (the previous one was shown). */
        @Override public boolean replaceHeld(String reason, long basisNs) {
            boolean async = r.asyncMode.isActive();
            int newer = async ? r.asyncMode.pollPendingOutput(info) :
                    r.videoDecoder.dequeueOutputBuffer(info, 0);
            if (newer == MediaCodec.INFO_OUTPUT_FORMAT_CHANGED) {
                // Async pollPendingOutput leaves the format sentinel queued for drainLoop to apply once.
                if (!async) {
                    r.framePresenter.onOutputFormatChanged();
                }
                return false;
            }
            if (newer < 0) return false;
            long nowNs = System.nanoTime();
            r.framePresenter.noteDecoderOutput(newer, info.presentationTimeUs, nowNs);
            r.frameLatencyStats.onOutputDropped(r.heldIndex, reason, nowNs, r.framePresenter.reportsRenderTimes());
            r.videoDecoder.releaseOutputBuffer(r.heldIndex, false);
            r.numFramesOut++;
            r.heldIndex = newer;
            heldPtsUs = info.presentationTimeUs;
            r.framePresenter.noteResidency(r.heldIndex);
            return true;
        }

        @Override public long fallbackPresentNs(long codecPtsUs, long basisNs) {
            return r.hostFrameClock.presentNs(codecPtsUs, basisNs);
        }

        @Override public void release(long releaseNs, long dueNs, boolean planned, long holdNs, boolean late,
                                      int inFlightCount) {
            long nowNs = System.nanoTime();
            long outputNs = r.frameLatencyStats.getOutputNs(r.heldIndex);
            long stampNs = r.framePresenter.prepareStamp(nowNs, releaseNs);
            if (stampNs == MediaCodecFramePresenter.BYPASS) {
                r.inFlight.onRendered(heldPtsUs);
                r.presentScheduler.reset();
                planned = false;
                holdNs = 0;
                releaseNs = nowNs;
            }
            if (r.upscaler == null) {
                r.frameLatencyStats.onScheduledHandedOff(r.heldIndex, planned ? dueNs : 0, holdNs, late, inFlightCount,
                        nowNs, releaseNs, r.framePresenter.reportsRenderTimes());
            } else {
                r.frameLatencyStats.onScheduled(r.heldIndex, planned ? dueNs : 0, holdNs, late, inFlightCount);
                r.framePresenter.countRenderRelease(r.heldIndex, nowNs, releaseNs);
            }
            r.framePresenter.releasePrepared(r.heldIndex, nowNs, stampNs);
            // Sample the final output after any scheduler replacement and before codec handoff.
            // Never report 60 Hz phase slack when the stream runs above the reported display rate.
            if (!streamExceedsDisplayRefresh()) reportPhaseSlack(nowNs, outputNs > 0 ? nowNs - outputNs : 0);
        }
    }

    long releaseScheduled(int index, long ptsUs, boolean droppedBefore) {
        r.heldIndex = index;
        heldPtsUs = ptsUs;
        boolean renderCallbacks = r.framePresenter.reportsRenderTimes();
        return r.scheduledRelease.run(droppedBefore, contentIntervalNs(),
                renderCallbacks && r.session.frameRenderedListenerSet);
    }
}

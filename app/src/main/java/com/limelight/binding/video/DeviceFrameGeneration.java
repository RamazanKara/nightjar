package com.limelight.binding.video;

import android.content.Context;

import com.limelight.R;

import java.util.ArrayDeque;
import java.util.HashSet;
import java.util.Locale;
import java.util.Queue;
import java.util.Set;

/**
 * Frame generation on this device (docs/designs/42-frame-generation.md) as one stream has it: what the renderer
 * says once a second, when it rests because of heat, the notice when the stream has none, and the overlays' line.
 */
final class DeviceFrameGeneration {
    /**
     * What the renderer fills in: state, why it is off, search, GPU time in ns, predicted frames since, fits,
     * width and height searched, 1 when that search stands in for the one asked for.
     */
    static final int NUMBERS = 9;
    static final int TESTING = 0, ON = 1, OFF = 2;
    static final int OFF_UNSUPPORTED = 1, OFF_NO_SEARCH = 2, OFF_TOO_SLOW = 3;
    /** A screen that settles on its refresh rate after the first frames has this long before anything is said. */
    static final long NO_REFRESHES_MS = 5000;
    // frame_gen_api.h
    private static final int SEARCH_QUALCOMM = 1;

    private int state = TESTING;
    private int reason;
    private int search;
    private long gpuNs;
    private long searchedWidth, searchedHeight;
    private int fits = -1;
    private float predictedFps;
    private long updatedMs;
    private long noRefreshesSinceMs;
    private boolean paused, switchedOff;
    /** Every reason this stream has named, and those of them still to be shown. */
    private final Set<Integer> said = new HashSet<>();
    private final Queue<Integer> notices = new ArrayDeque<>();

    DeviceFrameGeneration() {
    }

    /** For the renderer that follows {@code before} in the same stream: what that said is not said again. */
    DeviceFrameGeneration(DeviceFrameGeneration before) {
        if (before == null) return;
        // The renderer before may still be saying something
        synchronized (before) {
            said.addAll(before.said);
        }
    }

    /** The renderer's numbers; between two calls it counted the predicted frames. */
    synchronized void update(long nowMs, long[] numbers) {
        long tookMs = nowMs - updatedMs;
        predictedFps = updatedMs != 0 && tookMs > 0 ? numbers[4] * 1000f / tookMs : 0f;
        updatedMs = nowMs;
        if (reason != 0) return;
        state = (int) numbers[0];
        search = (int) numbers[2];
        gpuNs = numbers[3];
        fits = (int) numbers[5];
        searchedWidth = numbers[6];
        searchedHeight = numbers[7];
        if (switchedOff) return;
        if (state == OFF) {
            say(numbers[1] == OFF_TOO_SLOW ? R.string.frame_generation_reason_slow :
                    numbers[1] == OFF_NO_SEARCH ? R.string.frame_generation_reason_search :
                    R.string.frame_warp_reason_renderer);
            return;
        }
        if (state == ON && numbers[8] != 0) {
            say(search == SEARCH_QUALCOMM ? R.string.frame_generation_instead_chip : R.string.frame_generation_instead_own);
        }
        if (fits != 0) noRefreshesSinceMs = 0;
        else if (noRefreshesSinceMs == 0) noRefreshesSinceMs = nowMs;
        else if (nowMs - noRefreshesSinceMs >= NO_REFRESHES_MS) say(R.string.frame_generation_reason_refreshes);
    }

    /** This stream's renderer cannot have any, for the reason in this string. */
    synchronized void decline(int why) {
        if (reason != 0) return;
        state = OFF;
        reason = why;
        say(why);
    }

    /**
     * The user chose anew during the stream, Off or a way to find the motion. What was said before is said again
     * where it still holds: it answers the new choice.
     */
    synchronized void choose(boolean on) {
        switchedOff = !on;
        said.clear();
        notices.clear();
        noRefreshesSinceMs = 0;
        if (!on) return;
        if (reason != 0) say(reason);
        else if (paused) say(R.string.frame_generation_reason_heat);
    }

    /** Whether the renderer predicts nothing for now: a hot device, or switched off during the stream. */
    synchronized boolean rests() {
        return paused || switchedOff;
    }

    /**
     * It rests on a hot device and goes on once that has cooled down, not at the first degree less. True when this
     * changed that.
     */
    synchronized boolean heat(int thermalLevel) {
        boolean rests = thermalLevel == ThermalMonitor.HOT || paused && thermalLevel != ThermalMonitor.NORMAL;
        if (rests == paused) return false;
        paused = rests;
        if (rests && reason == 0 && !switchedOff) say(R.string.frame_generation_reason_heat);
        return true;
    }

    private void say(int why) {
        if (said.add(why)) notices.add(why);
    }

    /** The reason to tell the user now, each once after the other; 0 for none. */
    synchronized int takeNotice() {
        Integer taken = notices.poll();
        return taken == null ? 0 : taken;
    }

    /** @param fromPcFps the stream's frames shown a second, below 0 while unknown */
    synchronized String overlayLine(Context context, float fromPcFps) {
        if (switchedOff) return null;
        if (paused && reason == 0) return context.getString(R.string.frame_generation_unavailable,
                context.getString(R.string.frame_generation_reason_heat));
        if (state == OFF) return context.getString(R.string.frame_generation_overlay_off);
        if (fits == 0) return context.getString(R.string.frame_generation_overlay_idle);
        if (state != ON || fromPcFps < 0) return null;
        Locale locale = context.getResources().getConfiguration().locale;
        return context.getString(R.string.frame_generation_overlay_shown,
                String.format(locale, "%.0f", fromPcFps + predictedFps), String.format(locale, "%.0f", fromPcFps));
    }

    /** What the Debug overlay adds to that line. */
    synchronized String debugDetail() {
        if (state != ON || rests() || fits == 0) return "";
        return String.format(Locale.US, " (%s at %d × %d, %.1f ms GPU)",
                search == SEARCH_QUALCOMM ? "Qualcomm" : "shader", searchedWidth, searchedHeight, gpuNs / 1e6);
    }
}

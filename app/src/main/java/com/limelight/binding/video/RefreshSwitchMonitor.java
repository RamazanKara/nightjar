package com.limelight.binding.video;

import android.content.Context;
import android.database.ContentObserver;
import android.os.Build;
import android.os.Handler;
import android.os.Looper;
import android.os.PowerManager;
import android.os.SystemClock;
import android.provider.Settings;
import android.view.Display;


import com.limelight.LimeLog;

import java.util.ArrayList;
import java.util.List;

/**
 * Reads the display and the system around it once a second while a stream holds a frame rate vote,
 * and returns the text for the overlay's status line when the screen has not followed the vote for
 * long enough. The decision is {@link RefreshSwitchDiagnosis}; this only gathers its inputs.
 */
public final class RefreshSwitchMonitor {
    private final Context context;
    private final RefreshSwitchDiagnosis.Watcher watcher = new RefreshSwitchDiagnosis.Watcher();
    private RefreshSwitchDiagnosis.Result lastSettled;
    private String logged;
    private static final long LIMIT_RECHECK_MS = 3000;
    private ContentObserver settingsObserver;
    private long limitReadMs;
    private float cachedLimitHz = Float.NaN;

    public RefreshSwitchMonitor(Context context) {
        this.context = context.getApplicationContext() != null ? context.getApplicationContext() : context;
    }

    /** The settled mismatch from the latest {@link #poll}, or null when holding or unsettled. */
    public RefreshSwitchDiagnosis.Result lastSettled() {
        return lastSettled;
    }

    /**
     * @param voteHz the rate last voted on the video surface, null or 0 when there is no vote to
     *               follow (none made yet, or the zero vote that leaves ARR in charge)
     * @param userLimitHz the user's refresh rate setting if it holds this screen, else 0 ({@link UserLimitProof})
     * @return the status line text, or null when the screen follows the vote or it is too soon to say
     */
    public String poll(long nowMs, Display display, Float voteHz, boolean seamlessOnly, float userLimitHz) {
        if (voteHz == null || voteHz <= 0 || Build.VERSION.SDK_INT < Build.VERSION_CODES.R || display == null) {
            watcher.observe(nowMs, null);
            lastSettled = null;
            return null;
        }
        RefreshSwitchDiagnosis.PanelMode active = activeMode(display);
        if (RefreshSwitchDiagnosis.holds(voteHz, active.hz)) {
            watcher.observe(nowMs, null);
            lastSettled = null;
            logged = null;
            return null;
        }
        RefreshSwitchDiagnosis.Result result = RefreshSwitchDiagnosis.diagnose(Build.VERSION.SDK_INT, voteHz,
                seamlessOnly, active, modes(display), conditions(context, userLimitHz));
        RefreshSwitchDiagnosis.Result settled = watcher.observe(nowMs, result);
        lastSettled = settled;
        if (settled == null) {
            if (!result.mismatch()) logged = null;
            return null;
        }
        String line = settled.logLine(seamlessOnly);
        if (!line.equals(logged)) {
            logged = line;
            LimeLog.warning(line);
        }
        return RefreshSwitchDiagnosis.describe(context, settled);
    }

    /** The status line while the votes stay within the user's limit; null when the stream wants no more than that. */
    public String userLimitText(Display display, float wantedHz, float limitHz) {
        if (display == null || wantedHz <= limitHz + DisplayFrameRatePolicy.LIMIT_TOLERANCE_HZ) return null;
        return RefreshSwitchDiagnosis.describe(context, new RefreshSwitchDiagnosis.Result(
                RefreshSwitchDiagnosis.Cause.USER_LIMIT, wantedHz, display.getMode().getRefreshRate(), new float[0], limitHz));
    }

    static RefreshSwitchDiagnosis.PanelMode activeMode(Display display) {
        return panelMode(display.getMode());
    }

    static List<RefreshSwitchDiagnosis.PanelMode> modes(Display display) {
        List<RefreshSwitchDiagnosis.PanelMode> modes = new ArrayList<>();
        for (Display.Mode mode : display.getSupportedModes()) modes.add(panelMode(mode));
        return modes;
    }

    private static RefreshSwitchDiagnosis.PanelMode panelMode(Display.Mode mode) {
        return new RefreshSwitchDiagnosis.PanelMode(mode.getModeId(), mode.getPhysicalWidth(),
                mode.getPhysicalHeight(), mode.getRefreshRate(),
                Build.VERSION.SDK_INT >= Build.VERSION_CODES.S ? mode.getAlternativeRefreshRates() : null);
    }

    /** What may hold the screen below a vote: battery saver, critical heat, the user's peak refresh setting. */
    public static RefreshSwitchDiagnosis.Conditions conditions(Context context) {
        return conditions(context, userLimitHz(context));
    }

    private static RefreshSwitchDiagnosis.Conditions conditions(Context context, float userLimitHz) {
        boolean batterySaver = false;
        boolean thermalCritical = false;
        PowerManager power = (PowerManager) context.getSystemService(Context.POWER_SERVICE);
        if (power != null) {
            batterySaver = power.isPowerSaveMode();
            if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.Q) {
                thermalCritical = power.getCurrentThermalStatus() >= PowerManager.THERMAL_STATUS_CRITICAL;
            }
        }
        return new RefreshSwitchDiagnosis.Conditions(batterySaver, thermalCritical, userLimitHz);
    }

    /** Main thread. Register before reading so a change cannot fall between the two. */
    public void watchUserLimit() {
        if (settingsObserver != null) return;
        cachedLimitHz = Float.NaN;
        settingsObserver = new ContentObserver(new Handler(Looper.getMainLooper())) {
            @Override public void onChange(boolean selfChange) { cachedLimitHz = Float.NaN; }
        };
        try {
            for (String key : new String[]{"peak_refresh_rate", "min_refresh_rate"}) {
                context.getContentResolver().registerContentObserver(Settings.System.getUriFor(key), false, settingsObserver);
            }
        } catch (RuntimeException unavailable) {
            // Keep the periodic read even where the ROM refuses an observer.
            stopWatchingUserLimit();
        }
    }

    public void stopWatchingUserLimit() {
        if (settingsObserver != null) {
            try {
                context.getContentResolver().unregisterContentObserver(settingsObserver);
            } catch (RuntimeException ignored) {
                // A denied registration may have left no observer to remove.
            }
            settingsObserver = null;
        }
        cachedLimitHz = Float.NaN;
    }

    public float userLimitHz() {
        // Some vendors miss a notification, and delivery can wait behind other main-thread work.
        long now = SystemClock.uptimeMillis();
        if (Float.isNaN(cachedLimitHz) || now - limitReadMs >= LIMIT_RECHECK_MS) {
            cachedLimitHz = userLimitHz(context);
            limitReadMs = now;
        }
        return cachedLimitHz;
    }

    /** The user's Smooth display or refresh rate choice as Android goes by it, 0 when there is none or it can't be read. */
    public static float userLimitHz(Context context) {
        try {
            // The keys are not public API, so an absent or unreadable value only means "unknown".
            float peak = Settings.System.getFloat(context.getContentResolver(), "peak_refresh_rate", 0f);
            // The larger of the two counts: a lowest rate above the peak lifts it.
            return peak > 0f ? Math.max(peak, Settings.System.getFloat(context.getContentResolver(), "min_refresh_rate", 0f)) : 0f;
        } catch (RuntimeException ignored) {
            // A vendor ROM may refuse the read; there is no user limit to name then.
            return 0f;
        }
    }
}

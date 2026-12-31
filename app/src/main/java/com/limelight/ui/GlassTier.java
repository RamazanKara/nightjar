package com.limelight.ui;

import android.app.ActivityManager;
import android.content.Context;
import android.content.SharedPreferences;
import android.os.Build;
import android.os.PowerManager;

import com.limelight.BuildConfig;
import com.limelight.nvstream.jni.NightjarJni;
import com.limelight.nvstream.jni.NightjarUiPolicyJni;

/**
 * Android picks a surface tier from current device capabilities and any verdict saved by
 * older builds for this app version and OS. Desktop shares the same landing policy through
 * {@code glass_probe}. {@link #decideMirror} covers devices where the library cannot load.
 */
public enum GlassTier {
    /** Live blur (API 31+). */
    LIVE,
    /** The static ambient, sampled in screen space under the fill: a complete design at no GPU cost. */
    BAKED,
    /** High contrast: an opaque fill and a light rim. */
    SOLID;

    private static final String FILE = "glass_tier";
    private static final String OVERRIDE = "debug_override";
    /** Older Android builds marked the start of a live-surface probe with these keys. */
    static final String GUARD_IN_FLIGHT = "probe_in_flight";
    static final String GUARD_FINGERPRINT = "probe_fingerprint";
    /** The log line for a tripped guard; the policy's {@code GUARD_WARNING}. Never UI text. */
    static final String GUARD_WARNING = "Previous live-surface probe did not finish; using baked surfaces";
    /** The demo's sources, also in a not-debuggable build made for frame-time A/Bs. */
    private static final boolean DEMO = "debug".equals(BuildConfig.BUILD_TYPE);

    /** The policy's key for this tier. */
    String key() {
        return name().toLowerCase(java.util.Locale.ROOT);
    }

    /** A probe left unfinished on this build lands on baked. */
    static GlassTier decide(int api, boolean lowRam, boolean powerSave, boolean hot, boolean highContrast,
                            boolean guardTripped, GlassTier stored) {
        boolean live = api >= Build.VERSION_CODES.S;
        if (NightjarJni.isAvailable()) {
            try {
                GlassTier tier = parse(NightjarUiPolicyJni.tierLand(live, lowRam, powerSave, hot, highContrast,
                        guardTripped, stored == null ? null : stored.key()));
                if (tier != null) return tier;
            } catch (LinkageError ignored) {
                // Falls back to the mirror below.
            }
        }
        return decideMirror(live, lowRam, powerSave, hot, highContrast, guardTripped, stored);
    }

    /** glass_probe::land in Java, pinned to the policy by GlassTierPolicyParityTest. */
    static GlassTier decideMirror(boolean live, boolean lowRam, boolean powerSave, boolean hot,
                                  boolean highContrast, boolean guardTripped, GlassTier stored) {
        if (highContrast) return SOLID;
        if (!live || lowRam || powerSave || hot || guardTripped) return BAKED;
        // Stored high contrast stops applying as soon as the user turns it off.
        return stored == BAKED ? BAKED : LIVE;
    }

    /** Where this device lands right now. Battery saver and heat are read each time and never stored. */
    public static GlassTier land(Context context) {
        Context app = context.getApplicationContext();
        SharedPreferences prefs = app.getSharedPreferences(FILE, Context.MODE_PRIVATE);
        if (DEMO) {
            GlassTier forced = parse(prefs.getString(OVERRIDE, null));
            if (forced != null) return forced;
        }
        String version = versionKey();
        boolean guardTripped = prefs.getBoolean(GUARD_IN_FLIGHT, false)
                && version.equals(prefs.getString(GUARD_FINGERPRINT, null));
        if (guardTripped) {
            com.limelight.LimeLog.warning(GUARD_WARNING);
            // Retire the guard and older verdicts together. Keep the demo override.
            SharedPreferences.Editor editor = prefs.edit();
            for (String key : prefs.getAll().keySet()) {
                if (!OVERRIDE.equals(key)) editor.remove(key);
            }
            editor.putString(version, BAKED.name()).apply();
        }
        ActivityManager activities = (ActivityManager) app.getSystemService(Context.ACTIVITY_SERVICE);
        PowerManager power = (PowerManager) app.getSystemService(Context.POWER_SERVICE);
        boolean hot = Build.VERSION.SDK_INT >= Build.VERSION_CODES.Q && power != null
                && power.getCurrentThermalStatus() >= PowerManager.THERMAL_STATUS_SEVERE;
        return decide(Build.VERSION.SDK_INT, activities != null && activities.isLowRamDevice(),
                power != null && power.isPowerSaveMode(), hot, AppTheme.isHighContrast(context),
                guardTripped, parse(prefs.getString(version, null)));
    }

    /** Debug builds only: pins the tier, for the demo. Null clears it. */
    public static void force(Context context, GlassTier tier) {
        SharedPreferences.Editor editor = context.getApplicationContext()
                .getSharedPreferences(FILE, Context.MODE_PRIVATE).edit();
        if (tier == null) editor.remove(OVERRIDE);
        else editor.putString(OVERRIDE, tier.name());
        editor.apply();
    }

    /** The tier of a stored name or a policy key; null for anything else. */
    static GlassTier parse(String name) {
        if (name == null) return null;
        if ("lens".equalsIgnoreCase(name)) return LIVE;
        for (GlassTier tier : values()) if (tier.name().equalsIgnoreCase(name)) return tier;
        return null;
    }

    /** A saved verdict applies only to the same app version and OS build. Betas share one version code, so by name. */
    static String versionKey() {
        return "v" + BuildConfig.VERSION_NAME + "-" + Build.FINGERPRINT;
    }
}

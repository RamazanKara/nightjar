package com.limelight.update;

import android.content.Context;
import android.content.SharedPreferences;
import android.preference.PreferenceManager;

/** The update switch in Settings, plus when the last check ran and which version was skipped. */
public final class UpdatePrefs {
    /** The Settings switch; new key, on by default. */
    public static final String AUTO_CHECK_PREF_STRING = "checkbox_check_updates";
    public static final boolean DEFAULT_AUTO_CHECK = true;
    /** The Beta releases switch: pre-releases are offered too. Only Nightjar's own updates follow it. */
    public static final String BETA_PREF_STRING = "checkbox_beta_releases";

    // Kept apart from the Settings file so Reset all settings leaves the skipped version alone.
    private static final String STATE_FILE = "update_state";
    private static final String LAST_CHECK = "last_check";
    private static final String LAST_CHECK_BETA = "last_check_beta";
    private static final String SKIPPED_VERSION = "skipped_version";
    private static final String LATEST_VERSION = "latest_version";
    private static final String AWAITING_PERMISSION = "awaiting_install_permission";
    private static final String INSTALL_SESSION = "install_session";

    private final SharedPreferences settings;
    private final SharedPreferences state;

    public UpdatePrefs(Context context) {
        Context app = context.getApplicationContext() != null ? context.getApplicationContext() : context;
        settings = PreferenceManager.getDefaultSharedPreferences(app);
        state = app.getSharedPreferences(STATE_FILE, Context.MODE_PRIVATE);
    }

    public boolean isAutoCheck() {
        return settings.getBoolean(AUTO_CHECK_PREF_STRING, DEFAULT_AUTO_CHECK);
    }

    public boolean isBeta() {
        return settings.getBoolean(BETA_PREF_STRING, false);
    }

    /** When the last check ran; 0 when it did not ask for betas and they are wanted now, so the next one is due. */
    public long lastCheck() {
        return isBeta() && !state.getBoolean(LAST_CHECK_BETA, false) ? 0 : state.getLong(LAST_CHECK, 0);
    }

    /** {@code beta}: whether this check asked for betas. */
    public void markChecked(long nowMs, boolean beta) {
        state.edit().putLong(LAST_CHECK, nowMs).putBoolean(LAST_CHECK_BETA, beta).apply();
    }

    public void recordRelease(ReleaseInfo release, long nowMs, boolean beta) {
        markChecked(nowMs, beta);
        String latest = (release != null && UpdateFlow.isEligibleUpdate(release, "0.0.0", beta)) ? release.version() : "";
        state.edit().putString(LATEST_VERSION, latest).apply();
    }

    public String availableVersion(String currentVersion) {
        String latest = state.getString(LATEST_VERSION, "");
        SemVer version = SemVer.parse(latest);
        // Found as a beta, and Beta releases is off again (headset alpha always follows betas).
        if (version != null && version.isPrerelease() && !isBeta() && !UpdateFlow.isHeadsetAlphaBuild()) return null;
        return SemVer.isNewer(latest, currentVersion) && !latest.equals(skippedVersion()) ? latest : null;
    }

    /** An update the user started waits for Android's install permission. */
    public void awaitInstallPermission() {
        state.edit().putBoolean(AWAITING_PERMISSION, true).apply();
    }

    public boolean awaitsInstallPermission() {
        return state.getBoolean(AWAITING_PERMISSION, false);
    }

    /** The user has its offer again, or there is nothing to offer. */
    public void clearAwaitedPermission() {
        state.edit().remove(AWAITING_PERMISSION).apply();
    }

    /** The install Android was handed and has not answered yet. */
    public void rememberInstall(int sessionId) {
        state.edit().putInt(INSTALL_SESSION, sessionId).apply();
    }

    /** That install's session, or -1. */
    public int unansweredInstall() {
        return state.getInt(INSTALL_SESSION, -1);
    }

    public void forgetInstall() {
        state.edit().remove(INSTALL_SESSION).apply();
    }

    public String skippedVersion() {
        return state.getString(SKIPPED_VERSION, "");
    }

    public void skip(String version) {
        state.edit().putString(SKIPPED_VERSION, SemVer.normalize(version)).apply();
    }
}

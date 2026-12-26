package com.limelight.update;

import android.content.Context;
import android.content.SharedPreferences;
import android.preference.PreferenceManager;

/** The update switch in Settings, plus when the last check ran and which version was skipped. */
public final class UpdatePrefs {
    /** The Settings switch; new key, on by default. */
    public static final String AUTO_CHECK_PREF_STRING = "checkbox_check_updates";
    public static final boolean DEFAULT_AUTO_CHECK = true;

    // Kept apart from the Settings file so Reset all settings leaves the skipped version alone.
    private static final String STATE_FILE = "update_state";
    private static final String LAST_CHECK = "last_check";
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

    public long lastCheck() {
        return state.getLong(LAST_CHECK, 0);
    }

    public void markChecked(long nowMs) {
        state.edit().putLong(LAST_CHECK, nowMs).apply();
    }

    public void recordRelease(ReleaseInfo release, long nowMs) {
        state.edit().putLong(LAST_CHECK, nowMs)
                .putString(LATEST_VERSION, release.isUpdateFor("0.0.0") ? release.version() : "").apply();
    }

    public String availableVersion(String currentVersion) {
        String latest = state.getString(LATEST_VERSION, "");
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

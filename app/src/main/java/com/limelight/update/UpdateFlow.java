package com.limelight.update;

import android.app.Activity;
import android.content.Context;
import android.text.format.Formatter;
import android.view.LayoutInflater;
import android.view.View;
import android.widget.TextView;
import android.widget.Toast;

import androidx.appcompat.app.AlertDialog;

import com.limelight.ui.GlassForm;
import com.limelight.ui.FailureMessage;
import com.limelight.ui.NavigationDialogBuilder;
import com.google.android.material.progressindicator.LinearProgressIndicator;
import com.limelight.BuildConfig;
import com.limelight.LimeLog;
import com.limelight.R;
import com.limelight.utils.UiHelper;
import com.limelight.nvstream.http.ComputerDetails;

import java.io.File;
import java.util.concurrent.atomic.AtomicBoolean;
import java.util.function.BooleanSupplier;
import java.util.function.Consumer;

/** The update screens: the periodic check, the offer, the download progress and the install hand-off. */
public final class UpdateFlow {
    private static final int NOTES_MAX_CHARS = 1200;

    private static final AtomicBoolean checking = new AtomicBoolean();
    private static final AtomicBoolean updating = new AtomicBoolean();
    private static final Object manualWaitLock = new Object();
    private static java.lang.ref.WeakReference<Activity> waitingManualActivity;
    /** The offer waits behind Android's install permission settings. Ends with the app. */
    private static boolean offerWaits;
    /** Where the Settings action asks; a test answers instead. */
    static Source source = UpdateChecker::fetchLatest;
    /** Headset-alpha release lookup; tests can substitute a stub. */
    static HeadsetSource headsetSource = UpdateChecker::fetchLatestHeadsetAlpha;
    /** Test-only override for {@link #isHeadsetAlphaBuild()}. */
    static Boolean headsetAlphaOverride;

    /** Sets a test-only override for {@link #isHeadsetAlphaBuild()}; pass {@code null} to restore. */
    @androidx.annotation.VisibleForTesting
    public static void setHeadsetAlphaOverrideForTest(Boolean value) {
        headsetAlphaOverride = value;
    }

    interface Source {
        ReleaseInfo latest(boolean beta) throws Exception;
    }

    interface HeadsetSource {
        ReleaseInfo latest() throws Exception;
    }

    /** True when this APK is the standalone OpenXR headset alpha ({@code com.butterpollo.client.headset*}). */
    public static boolean isHeadsetAlphaBuild() {
        Boolean override = headsetAlphaOverride;
        if (override != null) {
            return override;
        }
        String id = BuildConfig.APPLICATION_ID;
        return id.endsWith(".headset") || id.contains(".headset.");
    }

    /** Whether {@code release} is eligible to be offered to this build. */
    static boolean isEligibleUpdate(ReleaseInfo release, String currentVersion, boolean beta) {
        if (release == null) {
            return false;
        }
        if (isHeadsetAlphaBuild()) {
            return release.isHeadsetAlphaUpdateFor(currentVersion);
        }
        return release.isUpdateFor(currentVersion, beta);
    }

    /** Whether an automatic check should offer {@code release} to this build. */
    static boolean shouldAutoOffer(ReleaseInfo release, String currentVersion, String skippedVersion, boolean beta) {
        if (release == null) {
            return false;
        }
        if (isHeadsetAlphaBuild()) {
            if (!release.isHeadsetAlphaUpdateFor(currentVersion)) {
                return false;
            }
            String skipped = skippedVersion == null || skippedVersion.isEmpty() ? "" : SemVer.normalize(skippedVersion);
            return !release.version().equals(skipped);
        }
        return UpdatePolicy.shouldOffer(release, currentVersion, skippedVersion, beta);
    }

    private UpdateFlow() {
    }

    private static final class Answer {
        final ReleaseInfo release;
        final boolean beta;

        Answer(ReleaseInfo release, boolean beta) {
            this.release = release;
            this.beta = beta;
        }
    }

    /** The newest release as the Beta releases switch stands: turned while GitHub answers, it is asked again. */
    private static Answer ask(UpdatePrefs prefs, long now) throws Exception {
        if (isHeadsetAlphaBuild()) {
            // Headset alpha updates ONLY to the next headset alpha beta file, never to the ordinary APK.
            ReleaseInfo release = headsetSource.latest();
            ReleaseInfo eligible = (release != null && release.hasHeadsetAlphaApk()) ? release : null;
            prefs.recordRelease(eligible, now, true);
            return new Answer(eligible, true);
        }
        while (true) {
            boolean beta = prefs.isBeta();
            ReleaseInfo release = source.latest(beta);
            if (beta != prefs.isBeta()) continue;
            prefs.recordRelease(release, now, beta);
            return new Answer(release, beta);
        }
    }

    private static void deliverResult(Activity activity, ReleaseInfo offer, int message) {
        if (activity == null || activity.isFinishing() || activity.isDestroyed()) {
            return;
        }
        activity.runOnUiThread(() -> {
            if (activity.isFinishing() || activity.isDestroyed()) {
                return;
            }
            if (offer != null) {
                showOffer(activity, offer);
            } else if (message != 0) {
                Toast.makeText(activity, message, Toast.LENGTH_LONG).show();
            }
        });
    }

    /** Whether the updater exists in this build and install: not from Google Play, not built for a store. */
    public static boolean isAvailable(Context context) {
        return UpdateInstaller.isAvailable(context);
    }

    /**
     * Looks for an update when the automatic check is on and none ran in the last 12 hours. The caller keeps this out
     * of streams (it belongs on the PC list); canShow says whether that screen is still in front when the answer arrives.
     */
    public static void autoCheck(Activity activity, BooleanSupplier canShow) {
        Context app = activity.getApplicationContext();
        if (!isAvailable(app) || updating.get()) {
            return;
        }
        UpdatePrefs prefs = new UpdatePrefs(app);
        long now = System.currentTimeMillis();
        boolean resumed = resumesUpdate(app, prefs);
        if (!(resumed || UpdatePolicy.isCheckDue(prefs.isAutoCheck(), prefs.lastCheck(), now)) ||
                !checking.compareAndSet(false, true)) {
            return;
        }
        new Thread(() -> {
            ReleaseInfo offer = null;
            int manualMessage = 0;
            try {
                // Old downloads go once the app is running again, whether or not that install finished.
                UpdateDownloader.cleanUp(app);
                Answer answer = ask(prefs, now);
                ReleaseInfo release = answer.release;
                boolean beta = answer.beta;
                if (resumed ? isEligibleUpdate(release, BuildConfig.VERSION_NAME, beta)
                        : shouldAutoOffer(release, BuildConfig.VERSION_NAME, prefs.skippedVersion(), beta)) {
                    activity.runOnUiThread(() -> {
                        if (canShow.getAsBoolean() && !activity.isFinishing() && !activity.isDestroyed()) {
                            prefs.clearAwaitedPermission();
                            showOffer(activity, release);
                        }
                    });
                }
                if (isEligibleUpdate(release, BuildConfig.VERSION_NAME, beta)) {
                    offer = release;
                } else {
                    prefs.clearAwaitedPermission();
                    manualMessage = R.string.update_up_to_date;
                }
            } catch (UpdateException.RateLimited e) {
                // Asking again soon would only repeat it.
                LimeLog.info("Update check failed: " + e);
                prefs.markChecked(now, isHeadsetAlphaBuild() || prefs.isBeta());
                prefs.clearAwaitedPermission();
                manualMessage = R.string.update_check_failed;
            } catch (Exception e) {
                // Offline or GitHub is unreachable: stay silent and try again on the next start.
                LimeLog.info("Update check failed: " + e);
                manualMessage = R.string.update_check_failed;
            } finally {
                Activity manual;
                synchronized (manualWaitLock) {
                    manual = waitingManualActivity == null ? null : waitingManualActivity.get();
                    waitingManualActivity = null;
                    checking.set(false);
                }
                deliverResult(manual, offer, manualMessage);
            }
        }, "nightjar-update-check").start();
    }

    /**
     * Whether the user left for Android's install permission and gave it, but the offer that waited behind the settings
     * is gone: Android 11 and later can end the app for that permission. Stays so until a check could show the offer
     * again: this one may find no network.
     */
    static boolean resumesUpdate(Context app, UpdatePrefs prefs) {
        if (!prefs.awaitsInstallPermission()) {
            return false;
        }
        if (offerWaits || UpdateInstaller.needsInstallPermission(app)) {
            prefs.clearAwaitedPermission();
            return false;
        }
        return true;
    }

    /** The Settings action: always asks, shows every newer release (even a skipped one) and says what happened. */
    public static void checkNow(Activity activity) {
        if (updating.get()) {
            return;
        }
        if (!checking.compareAndSet(false, true)) {
            synchronized (manualWaitLock) {
                if (checking.get()) {
                    waitingManualActivity = new java.lang.ref.WeakReference<>(activity);
                    // Already checking: the result below is the feedback, not a per-tap toast.
                    return;
                }
            }
            if (!checking.compareAndSet(false, true)) {
                return;
            }
        }
        // Checking is silent; the outcome (up to date, found, or failed) is delivered below.
        UpdatePrefs prefs = new UpdatePrefs(activity);
        new Thread(() -> {
            int message = 0;
            ReleaseInfo found = null;
            Activity latest = null;
            try {
                Answer answer = ask(prefs, System.currentTimeMillis());
                if (isEligibleUpdate(answer.release, BuildConfig.VERSION_NAME, answer.beta)) {
                    found = answer.release;
                } else {
                    message = R.string.update_up_to_date;
                }
            } catch (Exception e) {
                LimeLog.info("Update check failed: " + e);
                message = R.string.update_check_failed;
            } finally {
                synchronized (manualWaitLock) {
                    // Settings opened again and asked again: the answer is for the screen that waits now.
                    latest = waitingManualActivity == null ? null : waitingManualActivity.get();
                    waitingManualActivity = null;
                    checking.set(false);
                }
            }
            deliverResult(latest != null ? latest : activity, found, message);
        }, "nightjar-update-check").start();
    }

    static void showOffer(Activity activity, ReleaseInfo release) {
        String notes = ReleaseNotes.plain(release.body, NOTES_MAX_CHARS);
        String message = activity.getString(R.string.update_available_message, release.version(), BuildConfig.VERSION_NAME);
        if (!notes.isEmpty()) {
            message += "\n\n" + notes;
        }
        UiHelper.showDialog(activity, new NavigationDialogBuilder(activity)
                .setTitle(R.string.update_available_title)
                .setMessage(message)
                .setPositiveButton(R.string.update_action_update, (dialog, which) -> startUpdate(activity, release))
                .setNegativeButton(R.string.update_action_later, null)
                .setNeutralButton(R.string.update_action_skip, (dialog, which) ->
                        new UpdatePrefs(activity).skip(release.version()))
                .create());
    }

    public static void notifyForStream(Activity activity, ComputerDetails host, BooleanSupplier canShow,
                                       Consumer<String> notice) {
        Context app = activity.getApplicationContext();
        UpdatePrefs prefs = new UpdatePrefs(app);
        if (!prefs.isAutoCheck()) return;
        new Thread(() -> {
            long now = System.currentTimeMillis();
            if (isAvailable(app) && !updating.get() && UpdatePolicy.isCheckDue(true, prefs.lastCheck(), now) &&
                    checking.compareAndSet(false, true)) {
                boolean beta = isHeadsetAlphaBuild() || prefs.isBeta();
                try {
                    if (isHeadsetAlphaBuild()) {
                        ReleaseInfo release = headsetSource.latest();
                        prefs.recordRelease(release != null && release.hasHeadsetAlphaApk() ? release : null, now, true);
                    } else {
                        prefs.recordRelease(UpdateChecker.fetchLatest(beta), now, beta);
                    }
                } catch (UpdateException.RateLimited e) {
                    prefs.markChecked(now, beta);
                } catch (Exception e) {
                    LimeLog.info("Update check failed: " + e);
                } finally {
                    checking.set(false);
                }
            }
            HostUpdateChecker.refresh(app, host.caps);
            activity.runOnUiThread(() -> {
                if (canShow.getAsBoolean() && !activity.isFinishing() && !activity.isDestroyed()) {
                    String inAppOffer = com.limelight.computers.HostMenu.streamUpdateOffer(host);
                    String hostVersion = inAppOffer != null
                            ? inAppOffer
                            : HostUpdateChecker.availableVersion(app, host.uuid, host.caps);
                    String message = streamUpdateMessage(activity, isAvailable(app) ?
                            prefs.availableVersion(BuildConfig.VERSION_NAME) : null,
                            hostVersion, inAppOffer != null);
                    if (!message.isEmpty()) notice.accept(message);
                }
            });
        }, "nightjar-stream-update-check").start();
    }

    static String streamUpdateMessage(Context context, String appVersion, String hostVersion) {
        return streamUpdateMessage(context, appVersion, hostVersion, false);
    }

    static String streamUpdateMessage(Context context, String appVersion, String hostVersion, boolean inAppSupported) {
        String message = appVersion == null ? "" : context.getString(R.string.update_stream_notice, appVersion);
        if (hostVersion != null) {
            if (!message.isEmpty()) message += "\n";
            message += context.getString(
                    inAppSupported ? R.string.host_update_stream_notice_in_app : R.string.host_update_stream_notice,
                    hostVersion);
        }
        return message;
    }

    private static void startUpdate(Activity activity, ReleaseInfo release) {
        Context app = activity.getApplicationContext();
        if (UpdateInstaller.needsInstallPermission(app)) {
            UiHelper.showDialog(activity, new NavigationDialogBuilder(activity)
                    .setTitle(R.string.update_allow_title)
                    .setMessage(R.string.update_allow_message)
                    .setPositiveButton(R.string.update_allow_open, (dialog, which) -> {
                        try {
                            activity.startActivity(UpdateInstaller.installPermissionSettings(app));
                        } catch (android.content.ActivityNotFoundException | SecurityException e) {
                            LimeLog.warning("Install permission settings unavailable: " + e);
                            showError(activity, R.string.update_error_install_blocked, null);
                            return;
                        }
                        // The offer waits behind Android's settings: going back finds the Update button again.
                        offerWaits = true;
                        new UpdatePrefs(app).awaitInstallPermission();
                        showOffer(activity, release);
                    })
                    .setNegativeButton(android.R.string.cancel, null)
                    .create());
            return;
        }
        if (!updating.compareAndSet(false, true)) {
            return;
        }

        UpdateDownloader downloader = new UpdateDownloader();
        DownloadDialog download = downloadDialog(activity, release.version(), downloader::cancel);
        AlertDialog progress = download.dialog;
        TextView status = download.status;
        LinearProgressIndicator bar = download.bar;
        UiHelper.showDialog(activity, progress);

        new Thread(() -> {
            int[] lastPercent = {-1};
            try {
                File apk = downloader.download(app, release, false, (done, total) -> {
                    int percent = total > 0 ? (int) Math.min(100, done * 100 / total) : -1;
                    if (percent == lastPercent[0]) {
                        return;
                    }
                    lastPercent[0] = percent;
                    activity.runOnUiThread(() -> {
                        if (!progress.isShowing()) {
                            return;
                        }
                        if (percent >= 0) {
                            bar.setIndeterminate(false);
                            bar.setProgressCompat(percent, true);
                            status.setText(app.getString(R.string.update_progress,
                                    Formatter.formatShortFileSize(app, done), Formatter.formatShortFileSize(app, total)));
                        }
                    });
                });
                dismissProgressSafely(activity, progress);
                UpdateInstaller.install(app, apk);
            } catch (UpdateException e) {
                dismissProgressSafely(activity, progress);
                if (e.reason != UpdateException.Reason.CANCELLED) {
                    LimeLog.warning("Update failed: " + e);
                    activity.runOnUiThread(() -> showError(activity, errorMessage(e.reason), retryable(e.reason) ? release : null));
                }
            } catch (Exception e) {
                LimeLog.warning("Update failed: " + e);
                dismissProgressSafely(activity, progress);
                activity.runOnUiThread(() -> showError(activity, R.string.update_error_install_start, release));
            } finally {
                updating.set(false);
            }
        }, "nightjar-update").start();
    }

    private static void dismissProgressSafely(Activity activity, AlertDialog progress) {
        if (activity == null || progress == null) return;
        activity.runOnUiThread(() -> {
            if (!activity.isDestroyed() && progress.isShowing()) {
                try {
                    progress.dismiss();
                } catch (IllegalArgumentException ignored) {
                    // Window detached concurrently with Activity teardown.
                }
            }
        });
    }

    /** The download's dialog and the two views its progress changes. */
    static final class DownloadDialog {
        final AlertDialog dialog;
        final TextView status;
        final LinearProgressIndicator bar;

        private DownloadDialog(AlertDialog dialog, TextView status, LinearProgressIndicator bar) {
            this.dialog = dialog;
            this.status = status;
            this.bar = bar;
        }
    }

    /**
     * The download's progress: how much has come over its bar, in a dialog message's type and ink and inside the dialog's
     * padding (dialog_update_progress). On a TV it stands on the sky, as the pairing PIN does: a Shield on Android 11 has no
     * blur, and Settings' rows stood sharp around the panel as if it cut them.
     */
    static DownloadDialog downloadDialog(Activity activity, String version, Runnable cancel) {
        NavigationDialogBuilder builder = new NavigationDialogBuilder(activity);
        if (GlassForm.of(activity) == GlassForm.TELEVISION) builder.ownSurface();
        // The dialog's own context, as its message is inflated in.
        View content = LayoutInflater.from(builder.getContext()).inflate(R.layout.dialog_update_progress, null);
        AlertDialog dialog = builder
                .setTitle(activity.getString(R.string.update_downloading_title, version))
                .setView(content)
                .setNegativeButton(android.R.string.cancel, (shown, which) -> cancel.run())
                .setOnCancelListener(shown -> cancel.run())
                .create();
        return new DownloadDialog(dialog, content.findViewById(R.id.update_status), content.findViewById(R.id.update_bar));
    }

    private static int errorMessage(UpdateException.Reason reason) {
        switch (reason) {
            case NO_APK:
                return R.string.update_error_no_apk;
            case NO_CHECKSUMS:
                return R.string.update_error_no_checksums;
            case CHECKSUM_ENTRY_MISSING:
                return R.string.update_error_checksum_missing;
            case CHECKSUM_MISMATCH:
                return R.string.update_error_checksum_mismatch;
            default:
                return R.string.update_error_download;
        }
    }

    /** A new download can fix these. The others need another release. */
    static boolean retryable(UpdateException.Reason reason) {
        return reason == UpdateException.Reason.DOWNLOAD_FAILED || reason == UpdateException.Reason.CHECKSUM_MISMATCH;
    }

    /** Says why the update stopped. With a release to retry, the dialog starts it again. */
    static void showError(Activity activity, int message, ReleaseInfo retry) {
        if (activity.isFinishing() || activity.isDestroyed()) {
            Toast.makeText(activity.getApplicationContext(), message, Toast.LENGTH_LONG).show();
            return;
        }
        NavigationDialogBuilder builder = FailureMessage.dialog(activity, activity.getString(message));
        builder.setTitle(R.string.update_error_title);
        if (retry == null) {
            builder.setPositiveButton(android.R.string.ok, null);
        } else {
            builder.setPositiveButton(R.string.pair_try_again, (dialog, which) -> startUpdate(activity, retry));
        }
        UiHelper.showDialog(activity, builder.create());
    }
}

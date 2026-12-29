package com.limelight.preferences;

import android.app.Activity;
import android.content.Context;
import android.content.SharedPreferences;
import android.os.Process;
import android.preference.PreferenceManager;
import android.view.Display;

import androidx.appcompat.app.AlertDialog;

import com.limelight.R;
import com.limelight.binding.video.CrashAccounting;
import com.limelight.ui.NavigationDialogBuilder;
import com.limelight.utils.UiHelper;

import java.lang.ref.WeakReference;

/**
 * Asks an older install once whether it wants Balanced, the default frame pacing of a new one. Every install stored
 * Low latency on its first start, so the stored value can't say whether the player chose it: it stays until they answer.
 *
 * <p>Nobody is asked whose settings already say something else: another pacing (Ultra low latency too), a chosen Stream smoothness, or an option
 * that works with Low latency only. The question waits while its answer would change nothing (Variable refresh rate
 * on, a second display) and while a stream runs. Back and B keep Low latency; a dialog that only went away with its
 * screen comes back.
 */
public final class BalancedPacingNotice {
    /** State, not a setting: it is no part of a backup of preferences, a profile or a reset. */
    private static final String PREFS = "balanced_pacing_notice";
    /** Answered, or there was nothing to ask. */
    private static final String DONE = "done";

    private static WeakReference<AlertDialog> shown = new WeakReference<>(null);

    private BalancedPacingNotice() { }

    /** A new install just got its defaults, or the player picked a pacing in Settings: a Low latency held from now on is a choice. */
    static void nothingToAsk(Context context) {
        context.getSharedPreferences(PREFS, Context.MODE_PRIVATE).edit().putBoolean(DONE, true).apply();
    }

    /** Whether the question is answered, or never came up. */
    static boolean settled(Context context) {
        return context.getSharedPreferences(PREFS, Context.MODE_PRIVATE).getBoolean(DONE, false);
    }

    /** Settings of a version before 8.1.3 came back from a backup: their Low latency may be its default again. */
    public static void askAgain(Context context) {
        context.getSharedPreferences(PREFS, Context.MODE_PRIVATE).edit().remove(DONE).apply();
    }

    /** A screen of the app's own is in front: ask here if there is still something to ask. */
    public static void show(Activity activity) {
        SharedPreferences state = activity.getSharedPreferences(PREFS, Context.MODE_PRIVATE);
        if (state.getBoolean(DONE, false)) return;
        SharedPreferences prefs = PreferenceManager.getDefaultSharedPreferences(activity);
        PreferenceMigrations.migrateToNativeDefaults(activity);
        if (state.getBoolean(DONE, false)) return;
        if (!latencyMayBeTheOldDefault(activity, prefs)) {
            state.edit().putBoolean(DONE, true).apply();
            return;
        }
        AlertDialog open = shown.get();
        if (open != null && open.isShowing() || !changesSomethingNow(activity, prefs)) return;
        Runnable done = () -> state.edit().putBoolean(DONE, true).apply();
        AlertDialog dialog = new NavigationDialogBuilder(activity)
                // A press meant for the page behind must not add the delay.
                .startOnCancel()
                .setTitle(R.string.balanced_pacing_title)
                .setMessage(R.string.balanced_pacing_message)
                .setPositiveButton(R.string.balanced_pacing_use, (d, which) -> {
                    SharedPreferences.Editor editor = prefs.edit();
                    FramePacingChoice.save(editor, FramePacingChoice.BALANCED);
                    editor.apply();
                    done.run();
                })
                .setNegativeButton(R.string.balanced_pacing_keep, (d, which) -> done.run())
                .setOnCancelListener(d -> done.run())
                .create();
        // A stray tap beside it is no answer.
        dialog.setCanceledOnTouchOutside(false);
        shown = new WeakReference<>(dialog);
        UiHelper.showDialog(activity, dialog, dismissed -> {
            // Dismissal is posted to the main looper. A replacement may already be showing.
            if (shown.get() == dismissed) shown.clear();
        });
    }

    private static boolean latencyMayBeTheOldDefault(Context context, SharedPreferences prefs) {
        // Reads the value after folding the older switch it replaced.
        if (!FramePacingChoice.LATENCY.equals(PreferenceResolution.storedFramePacing(context))) return false;
        // Both work with Low latency only: who set one wants it.
        if (PreferenceConfiguration.readLowLatencyReleaseMode(prefs) != PreferenceConfiguration.LOW_LATENCY_RELEASE_STANDARD
                || PreferenceConfiguration.readDirectToScreen(prefs) == DirectToScreen.FASTEST) return false;
        return "auto".equals(prefs.getString(SimpleProfile.SMOOTHNESS, "auto"));
    }

    private static boolean changesSomethingNow(Activity activity, SharedPreferences prefs) {
        // A second display gets most frames as they arrive with Balanced too: ask on the device's own.
        if (activity.getWindowManager().getDefaultDisplay().getDisplayId() != Display.DEFAULT_DISPLAY) return false;
        // A stream can go on in picture-in-picture beside the app's own screens.
        return SettingRules.framePacingApplies(activity, prefs)
                && !CrashAccounting.streamActive(activity.getSharedPreferences("DecoderTombstone", Context.MODE_PRIVATE), Process.myPid());
    }
}

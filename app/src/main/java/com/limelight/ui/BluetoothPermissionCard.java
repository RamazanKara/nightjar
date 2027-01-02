/**
 * One card for Android's Nearby devices permission when a connected Bluetooth controller needs it
 * for full use or vibration. Starts with Allow / Not now; if Android shows no system question, the
 * same card updates in place to Open settings / Not now.
 */
package com.limelight.ui;

import android.app.Activity;
import android.content.Context;
import android.content.DialogInterface;
import android.content.pm.PackageManager;
import android.view.ViewGroup;
import android.widget.Button;

import androidx.appcompat.app.AlertDialog;

import com.limelight.R;

public final class BluetoothPermissionCard {
    private final Activity activity;
    private final AlertDialog dialog;
    private final Runnable onAllow;
    private final Runnable onOpenSettings;
    private final Runnable onNotNow;
    private boolean openSettingsState;
    private boolean quietDismiss;
    private boolean userAnswered;

    public static boolean isTelevision(Context context) {
        if (GlassForm.of(context) == GlassForm.TELEVISION) {
            return true;
        }
        PackageManager pm = context.getPackageManager();
        return pm != null && (pm.hasSystemFeature(PackageManager.FEATURE_LEANBACK)
                || pm.hasSystemFeature(PackageManager.FEATURE_TELEVISION));
    }

    public BluetoothPermissionCard(Activity activity, boolean startInOpenSettings,
                                   Runnable onAllow, Runnable onOpenSettings,
                                   Runnable onNotNow, Runnable onClosed) {
        this.activity = activity;
        this.openSettingsState = startInOpenSettings;
        this.onAllow = onAllow;
        this.onOpenSettings = onOpenSettings;
        this.onNotNow = onNotNow;
        int bodyRes = isTelevision(activity)
                ? R.string.bluetooth_controller_permission_body_tv
                : R.string.bluetooth_controller_permission_body;
        int positiveRes = startInOpenSettings
                ? R.string.bluetooth_controller_open_settings
                : R.string.bluetooth_controller_allow;
        dialog = new NavigationDialogBuilder(activity)
                .setTitle(R.string.bluetooth_controller_permission_title)
                .setMessage(bodyRes)
                .setPositiveButton(positiveRes, null)
                .setNegativeButton(R.string.bluetooth_controller_not_now, null)
                .create();
        dialog.setCanceledOnTouchOutside(false);
        Button positive = dialog.getButton(DialogInterface.BUTTON_POSITIVE);
        Button negative = dialog.getButton(DialogInterface.BUTTON_NEGATIVE);
        if (positive != null) {
            positive.setOnClickListener(v -> {
                if (openSettingsState) {
                    this.onOpenSettings.run();
                } else {
                    this.onAllow.run();
                }
            });
        }
        if (negative != null) {
            negative.setOnClickListener(v -> {
                userAnswered = true;
                this.onNotNow.run();
                dialog.dismiss();
            });
        }
        dialog.setOnDismissListener(d -> {
            if (!quietDismiss && !userAnswered && onClosed != null) {
                onClosed.run();
            }
        });
    }

    public void show() {
        if (activity.isFinishing() || activity.isDestroyed()) return;
        if (StreamGlass.overStream(activity)) {
            ActionSheet.keepSystemBarsHidden(dialog, activity);
            StreamGlass.show(dialog);
        } else {
            dialog.show();
        }
    }

    /** Updates the same open card in place when the system shows no permission prompt. */
    public void showOpenSettings() {
        openSettingsState = true;
        Button positive = dialog.getButton(DialogInterface.BUTTON_POSITIVE);
        if (positive != null) {
            positive.setText(R.string.bluetooth_controller_open_settings);
            if (positive.getParent() instanceof ViewGroup) {
                positive.getParent().requestLayout();
            }
            if (!positive.isInTouchMode()) {
                positive.requestFocus();
            }
        }
    }

    public boolean isShowing() {
        return dialog.isShowing();
    }

    public boolean isOpenSettingsState() {
        return openSettingsState;
    }

    /** Dismisses without treating it as a user "Not now" answer (unplug, rotation, or grant). */
    public void dismissQuietly() {
        quietDismiss = true;
        if (dialog.isShowing()) {
            dialog.dismiss();
        }
    }

    public AlertDialog dialog() {
        return dialog;
    }
}

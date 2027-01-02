/**
 * Watches for Bluetooth controllers that need Android's Nearby devices permission while Nightjar is
 * on a launcher screen (outside a stream). Shows one card, updates it in place to Open settings if
 * Android answers without a dialog, dismisses it if the controller disconnects, and preserves its
 * state across rotation. Main thread only.
 */
package com.limelight.binding.input;

import android.Manifest;
import android.content.Context;
import android.content.pm.PackageManager;
import android.hardware.input.InputManager;
import android.os.Build;
import android.os.Bundle;
import android.os.Handler;
import android.os.Looper;

import androidx.annotation.Nullable;
import androidx.annotation.VisibleForTesting;
import androidx.appcompat.app.AppCompatActivity;

import com.limelight.ui.BluetoothPermissionCard;

import java.util.function.BooleanSupplier;

public final class BluetoothControllerPrompt implements InputManager.InputDeviceListener {
    public static final int REQUEST_BLUETOOTH_CONTROLLER = 0x5C28;
    private static final String STATE_OPEN = "bt_controller_prompt_open";
    private static final String STATE_OPEN_SETTINGS = "bt_controller_prompt_settings";

    private final AppCompatActivity activity;
    private final BooleanSupplier readyToShow;
    @Nullable
    private final Runnable onClosed;
    private final Handler handler = new Handler(Looper.getMainLooper());
    private InputManager inputManager;
    private boolean listening;
    private boolean resumed;
    private boolean dismissedForSession;
    private boolean permissionInFlight;
    private boolean leftForeground;
    private boolean restoreOpen;
    private boolean restoreOpenSettings;
    private BluetoothPermissionCard card;

    public BluetoothControllerPrompt(AppCompatActivity activity) {
        this(activity, activity::hasWindowFocus, null);
    }

    public BluetoothControllerPrompt(AppCompatActivity activity, BooleanSupplier readyToShow,
                                     @Nullable Runnable onClosed) {
        this.activity = activity;
        this.readyToShow = readyToShow != null ? readyToShow : activity::hasWindowFocus;
        this.onClosed = onClosed;
    }

    public void restore(@Nullable Bundle savedInstanceState) {
        if (savedInstanceState == null) return;
        restoreOpen = savedInstanceState.getBoolean(STATE_OPEN, false);
        restoreOpenSettings = savedInstanceState.getBoolean(STATE_OPEN_SETTINGS, false);
    }

    public void save(Bundle outState) {
        boolean open = (card != null && card.isShowing()) || restoreOpen;
        if (open) {
            outState.putBoolean(STATE_OPEN, true);
            outState.putBoolean(STATE_OPEN_SETTINGS,
                    card != null && card.isShowing() ? card.isOpenSettingsState() : restoreOpenSettings);
        }
    }

    public void resume() {
        resumed = true;
        if (!listening) {
            inputManager = (InputManager) activity.getSystemService(Context.INPUT_SERVICE);
            if (inputManager != null) {
                inputManager.registerInputDeviceListener(this, handler);
                listening = true;
            }
        }
        evaluate();
    }

    public void pause() {
        resumed = false;
        if (permissionInFlight) {
            leftForeground = true;
        }
        if (listening && inputManager != null) {
            inputManager.unregisterInputDeviceListener(this);
            listening = false;
        }
    }

    public void onWindowFocusChanged(boolean hasFocus) {
        if (!hasFocus && permissionInFlight) {
            leftForeground = true;
        }
    }

    public void destroy() {
        pause();
        if (card != null) {
            card.dismissQuietly();
            card = null;
        }
    }

    public boolean isShowing() {
        return card != null && card.isShowing();
    }

    @VisibleForTesting
    public BluetoothPermissionCard card() {
        return card;
    }

    /** Returns true if {@code requestCode} belonged to this prompt. */
    public boolean onRequestPermissionsResult(int requestCode, String[] permissions, int[] grantResults) {
        if (requestCode != REQUEST_BLUETOOTH_CONTROLLER) {
            return false;
        }
        boolean wasInFlight = permissionInFlight;
        boolean dialogShown = leftForeground;
        permissionInFlight = false;
        leftForeground = false;
        boolean granted = (grantResults != null && grantResults.length > 0
                && grantResults[0] == PackageManager.PERMISSION_GRANTED)
                || BluetoothRumblePermission.hasBluetoothConnect(activity);
        if (granted) {
            BluetoothRumblePermission.granted(activity);
            dismissCardQuietly();
            return true;
        }
        boolean silentDenial = wasInFlight && !dialogShown;
        if (silentDenial) {
            BluetoothRumblePermission.deniedWithoutPrompt(activity);
            if (card != null && card.isShowing()) {
                card.showOpenSettings();
            } else if (!activity.isFinishing() && !activity.isDestroyed()
                    && readyToShow.getAsBoolean()
                    && BluetoothRumblePermission.needsPermission(activity)) {
                openCard(true);
            }
        } else {
            BluetoothRumblePermission.refused(activity);
            BluetoothRumblePermission.answered(activity);
            dismissCardQuietly();
        }
        return true;
    }

    @Override
    public void onInputDeviceAdded(int deviceId) {
        dismissedForSession = false;
        evaluate();
    }

    @Override
    public void onInputDeviceChanged(int deviceId) {
        evaluate();
    }

    @Override
    public void onInputDeviceRemoved(int deviceId) {
        if (card != null && card.isShowing() && !BluetoothRumblePermission.needsPermission(activity)) {
            dismissCardQuietly();
        }
    }

    public void evaluate() {
        if (!resumed || activity.isFinishing() || activity.isDestroyed()
                || Build.VERSION.SDK_INT < Build.VERSION_CODES.S) {
            return;
        }
        if (BluetoothRumblePermission.hasBluetoothConnect(activity)) {
            if (card != null && card.isShowing()) {
                BluetoothRumblePermission.granted(activity);
                dismissCardQuietly();
            }
            restoreOpen = false;
            restoreOpenSettings = false;
            return;
        }
        boolean needed = BluetoothRumblePermission.needsPermission(activity);
        if (card != null && card.isShowing()) {
            if (!needed) {
                dismissCardQuietly();
            }
            return;
        }
        if (!readyToShow.getAsBoolean()) {
            return;
        }
        if (restoreOpen) {
            boolean openSettings = restoreOpenSettings || BluetoothRumblePermission.wasDeniedWithoutPrompt(activity);
            restoreOpen = false;
            restoreOpenSettings = false;
            if (needed) {
                openCard(openSettings);
            }
            return;
        }
        if (dismissedForSession || !needed || !BluetoothRumblePermission.mayAskForController(activity)) {
            return;
        }
        openCard(false);
    }

    private void openCard(boolean startInOpenSettings) {
        if (activity.isFinishing() || activity.isDestroyed()) return;
        boolean directRumble = BluetoothRumblePermission.needsRumblePermission(activity);
        card = new BluetoothPermissionCard(
                activity,
                startInOpenSettings,
                directRumble,
                false,
                this::requestPermission,
                () -> BluetoothRumblePermission.openAppSettings(activity),
                () -> {
                    BluetoothRumblePermission.answered(activity);
                    card = null;
                    notifyClosed();
                },
                () -> {
                    dismissedForSession = true;
                    card = null;
                    notifyClosed();
                });
        card.show();
    }

    private void requestPermission() {
        if (Build.VERSION.SDK_INT < Build.VERSION_CODES.S) return;
        leftForeground = false;
        permissionInFlight = true;
        BluetoothRumblePermission.requestWithoutMarkingAnswered(activity, REQUEST_BLUETOOTH_CONTROLLER);
    }

    private void dismissCardQuietly() {
        if (card != null) {
            card.dismissQuietly();
            card = null;
            notifyClosed();
        }
    }

    private void notifyClosed() {
        if (onClosed != null) {
            handler.post(onClosed);
        }
    }
}

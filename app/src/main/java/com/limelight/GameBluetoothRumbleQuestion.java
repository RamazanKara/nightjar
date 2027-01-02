/**
 * Stream-start card for Android's Nearby devices permission when a connected Bluetooth controller
 * needs it for full use (Bluetooth Steam Controller) or vibration (Bluetooth HID rumble fallback).
 * Never asks in the middle of a running game: asks only at the start of a stream (and outside a
 * stream via {@link com.limelight.binding.input.BluetoothControllerPrompt}). If Android shows no
 * permission dialog, the same card updates in place to Open settings. Main thread.
 */
package com.limelight;

import android.content.Context;
import android.content.pm.PackageManager;
import android.hardware.input.InputManager;
import android.os.Build;
import android.os.Bundle;

import androidx.annotation.Nullable;
import androidx.annotation.VisibleForTesting;

import com.limelight.binding.input.BluetoothRumblePermission;
import com.limelight.ui.BluetoothPermissionCard;

final class GameBluetoothRumbleQuestion implements InputManager.InputDeviceListener {
    private static final String STATE_OPEN = "game_bt_permission_open";
    private static final String STATE_OPEN_SETTINGS = "game_bt_permission_settings";

    private final Game game;
    /** In the stream that runs: a reconnect makes a new stream screen, which must not ask again. */
    private static boolean shown;
    private BluetoothPermissionCard card;
    private InputManager inputManager;
    private boolean listening;
    private boolean restoreOpen;
    private boolean restoreOpenSettings;

    GameBluetoothRumbleQuestion(Game game) {
        this.game = game;
    }

    /** A stream screen is made: one that reconnects goes on with the stream, any other starts one of its own. */
    void streamStarts() {
        if (!game.streamRecovery.isReconnect()) shown = false;
    }

    void restore(@Nullable Bundle savedInstanceState) {
        if (savedInstanceState == null) return;
        restoreOpen = savedInstanceState.getBoolean(STATE_OPEN, false);
        restoreOpenSettings = savedInstanceState.getBoolean(STATE_OPEN_SETTINGS, false);
    }

    void save(Bundle outState) {
        boolean open = (card != null && card.isShowing()) || restoreOpen;
        if (open) {
            outState.putBoolean(STATE_OPEN, true);
            outState.putBoolean(STATE_OPEN_SETTINGS,
                    card != null && card.isShowing() ? card.isOpenSettingsState() : restoreOpenSettings);
        }
    }

    /** Called once at stream start (never mid-game) once controllers are prepared. */
    void onStreamStart() {
        if (game instanceof GameSplitSide
                || game.isFinishing() || game.isDestroyed() || game.usbDriverReleased
                || game.displayedFailureDialog || game.streamMenu != null
                || Build.VERSION.SDK_INT < Build.VERSION_CODES.S
                || game.streamRecovery.isReconnect()) {
            return;
        }
        if (BluetoothRumblePermission.hasBluetoothConnect(game)) {
            restoreOpen = false;
            restoreOpenSettings = false;
            return;
        }
        if (card != null && card.isShowing()) {
            return;
        }
        boolean needed = needsPermissionNow();
        if (restoreOpen) {
            boolean openSettings = restoreOpenSettings || BluetoothRumblePermission.wasDeniedWithoutPrompt(game);
            restoreOpen = false;
            restoreOpenSettings = false;
            if (needed) {
                shown = true;
                openCard(openSettings);
            }
            return;
        }
        // Never interrupt an already running game.
        if (game.connected || shown || !needed || !BluetoothRumblePermission.mayAskForController(game)) {
            return;
        }
        shown = true;
        openCard(false);
    }

    /**
     * Controller classifier hook: only acts while the stream is still starting (before gameplay is
     * connected); never interrupts a running game.
     */
    void ask() {
        if (!game.connected) {
            onStreamStart();
        }
    }

    void onResume() {
        if (game.isFinishing() || game.isDestroyed()) return;
        if (BluetoothRumblePermission.hasBluetoothConnect(game)) {
            if (card != null && card.isShowing()) {
                BluetoothRumblePermission.granted(game);
                dismissCardQuietly();
            }
            return;
        }
        if (card != null && card.isShowing() && !needsPermissionNow()) {
            dismissCardQuietly();
        }
    }

    /** Handles Android's permission callback for the card. Returns true if handled via the card. */
    boolean onRequestPermissionsResult(int[] grantResults, boolean wasInFlight, boolean dialogShown) {
        boolean granted = (grantResults != null && grantResults.length > 0
                && grantResults[0] == PackageManager.PERMISSION_GRANTED)
                || BluetoothRumblePermission.hasBluetoothConnect(game);
        if (granted) {
            dismissCardQuietly();
            return true;
        }
        boolean silentDenial = wasInFlight && !dialogShown;
        if (silentDenial) {
            BluetoothRumblePermission.deniedWithoutPrompt(game);
            if (card != null && card.isShowing()) {
                card.showOpenSettings();
                return true;
            }
            return false;
        }
        BluetoothRumblePermission.refused(game);
        BluetoothRumblePermission.answered(game);
        dismissCardQuietly();
        return true;
    }

    void stop() {
        unregisterInputListener();
        dismissCardQuietly();
    }

    boolean isShowing() {
        return card != null && card.isShowing();
    }

    @VisibleForTesting
    BluetoothPermissionCard card() {
        return card;
    }

    private boolean needsPermissionNow() {
        if (game.prefConfig == null || !game.prefConfig.sendControllers) {
            return false;
        }
        if (game.controllerHandler != null && game.controllerHandler.rumbleNeedsBluetoothPermission()) {
            return true;
        }
        return BluetoothRumblePermission.needsPermission(
                game, game.prefConfig.sendControllers, game.prefConfig.disableRumble);
    }

    private boolean needsDirectRumbleNow() {
        if (game.prefConfig == null || !game.prefConfig.sendControllers || game.prefConfig.disableRumble) {
            return false;
        }
        if (game.controllerHandler != null && game.controllerHandler.rumbleNeedsBluetoothPermission()) {
            return true;
        }
        return BluetoothRumblePermission.needsRumblePermission(game, true, false);
    }

    private void openCard(boolean startInOpenSettings) {
        if (game.isFinishing() || game.isDestroyed()) return;
        boolean directRumble = needsDirectRumbleNow();
        registerInputListener();
        card = new BluetoothPermissionCard(
                game,
                startInOpenSettings,
                directRumble,
                true,
                this::requestPermission,
                () -> BluetoothRumblePermission.openAppSettings(game),
                () -> {
                    BluetoothRumblePermission.answered(game);
                    unregisterInputListener();
                    card = null;
                },
                () -> {
                    unregisterInputListener();
                    card = null;
                });
        card.show(game.menuActions::showStreamDialog);
    }

    private void requestPermission() {
        if (Build.VERSION.SDK_INT < Build.VERSION_CODES.S) return;
        game.btRumbleLeftForeground = false;
        game.btRumblePermissionInFlight = true;
        BluetoothRumblePermission.requestWithoutMarkingAnswered(game, Game.REQUEST_BLUETOOTH_RUMBLE);
    }

    private void dismissCardQuietly() {
        unregisterInputListener();
        if (card != null) {
            card.dismissQuietly();
            card = null;
        }
    }

    private void registerInputListener() {
        if (listening) return;
        inputManager = (InputManager) game.getSystemService(Context.INPUT_SERVICE);
        if (inputManager != null) {
            inputManager.registerInputDeviceListener(this, game.bitrateHandler);
            listening = true;
        }
    }

    private void unregisterInputListener() {
        if (!listening || inputManager == null) return;
        inputManager.unregisterInputDeviceListener(this);
        listening = false;
    }

    @Override
    public void onInputDeviceAdded(int deviceId) {
    }

    @Override
    public void onInputDeviceChanged(int deviceId) {
    }

    @Override
    public void onInputDeviceRemoved(int deviceId) {
        if (card != null && card.isShowing() && !needsPermissionNow()) {
            shown = false;
            dismissCardQuietly();
        }
    }
}

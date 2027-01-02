/**
 * The stream's question whether Nightjar may use Android's permission for nearby devices, for a
 * Bluetooth controller that vibrates only with it: at most once a stream, and never again by
 * itself after an answer. Like {@link GameXboxRumbleQuestion} it waits until the stream has been
 * in front for a moment with nothing over it. Main thread.
 */
package com.limelight;

import android.os.Build;

import com.limelight.binding.input.BluetoothRumblePermission;
import com.limelight.binding.input.InputRumbleThrottle;

final class GameBluetoothRumbleQuestion {
    private static final long FIRST_MS = 3000, AGAIN_MS = 2000;

    private final Game game;
    private final Runnable next = this::askNext;
    private boolean waiting, wasClear;
    /** In the stream that runs: a reconnect makes a new stream screen, which must not ask again. */
    private static boolean shown;

    GameBluetoothRumbleQuestion(Game game) {
        this.game = game;
    }

    /** A stream screen is made: one that reconnects goes on with the stream, any other starts one of its own. */
    void streamStarts() {
        if (!game.streamRecovery.isReconnect()) shown = false;
    }

    /** A controller that lacks the permission is there. */
    void ask() {
        if (waiting || shown || !BluetoothRumblePermission.mayAsk(game)) return;
        waiting = true;
        wasClear = false;
        askIn(FIRST_MS);
    }

    void stop() {
        waiting = false;
        game.bitrateHandler.removeCallbacks(next);
    }

    private void askIn(long ms) {
        game.bitrateHandler.removeCallbacks(next);
        game.bitrateHandler.postDelayed(next, ms);
    }

    private void askNext() {
        if (!waiting || game.isFinishing()) return;
        // Clear twice in a row: the stream may have come up only this moment.
        boolean clear = GameXboxRumbleQuestion.nothingOver(game);
        if (!clear || !wasClear) {
            wasClear = clear;
            askIn(AGAIN_MS);
            return;
        }
        waiting = false;
        if (Build.VERSION.SDK_INT < Build.VERSION_CODES.S || !BluetoothRumblePermission.mayAsk(game)
                || game.controllerHandler == null || !game.controllerHandler.rumbleNeedsBluetoothPermission()) return;
        shown = true;
        int questionRes = InputRumbleThrottle.isAndroid14Tv(game)
                ? R.string.bluetooth_rumble_question_android14_tv
                : R.string.bluetooth_rumble_question;
        GameXboxRumbleQuestion.show(game, R.string.wired_xbox_rumble_title,
                game.getString(questionRes, game.getString(R.string.controller_test_title)),
                R.string.bluetooth_rumble_no, () -> BluetoothRumblePermission.answered(game),
                R.string.bluetooth_rumble_yes, () -> {
                    // Android's own question comes once the stream is in front again.
                    game.streamMenuAction = () -> {
                        game.btRumbleLeftForeground = false;
                        game.btRumblePermissionInFlight = true;
                        BluetoothRumblePermission.request(game, Game.REQUEST_BLUETOOTH_RUMBLE);
                    };
                }, () -> {});
    }
}

package com.limelight;

import android.content.Context;
import android.content.DialogInterface;
import android.hardware.usb.UsbDevice;
import android.hardware.usb.UsbManager;
import android.view.KeyEvent;
import android.widget.Button;

import androidx.appcompat.app.AlertDialog;

import com.limelight.binding.input.driver.WiredXboxRumble;
import com.limelight.ui.NavigationDialogBuilder;

import java.util.ArrayDeque;
import java.util.HashSet;
import java.util.Set;

/**
 * The stream's question whether Nightjar should run a wired Xbox controller that Android can't make vibrate
 * ({@link WiredXboxRumble}), once a stream until a model has its answer. It waits until the stream is in front with
 * nothing over it. Main thread.
 */
final class GameXboxRumbleQuestion implements WiredXboxRumble.Asker {
    /** A stream that has just started gets a moment first. */
    private static final long FIRST_MS = 3000, AGAIN_MS = 2000;
    /** What is pressed for the game is no answer: the question takes none until it can have been read. */
    private static final long READ_MS = 1500;

    private final Game game;
    private final ArrayDeque<UsbDevice> waiting = new ArrayDeque<>();
    /** Shown in the stream that runs: a reconnect makes a new stream screen, which must not ask again. */
    private static final Set<Long> shown = new HashSet<>();
    private final Runnable next = this::askNext;

    GameXboxRumbleQuestion(Game game) {
        this.game = game;
    }

    /** A stream screen is made: one that reconnects goes on with the stream, any other starts one of its own. */
    void streamStarts() {
        if (!game.streamRecovery.isReconnect()) shown.clear();
    }

    /** Whether this stream vibrates controllers at all. */
    boolean allowed() {
        return !game.prefConfig.disableRumble && game.prefConfig.sendControllers;
    }

    @Override public void ask(UsbDevice device) {
        if (shown.contains(model(device))) return;
        for (UsbDevice other : waiting) if (model(other) == model(device)) return;
        waiting.add(device);
        askIn(FIRST_MS);
    }

    void stop() {
        game.bitrateHandler.removeCallbacks(next);
        waiting.clear();
    }

    private static long model(UsbDevice device) {
        return (long) device.getVendorId() << 16 | device.getProductId();
    }

    private void askIn(long ms) {
        game.bitrateHandler.removeCallbacks(next);
        if (!waiting.isEmpty()) game.bitrateHandler.postDelayed(next, ms);
    }

    private void askNext() {
        if (waiting.isEmpty() || game.usbDriverBinder == null || game.isFinishing()) return;
        if (!nothingOver(game)) {
            askIn(AGAIN_MS);
            return;
        }
        UsbDevice device = waiting.poll();
        if (shown.contains(model(device)) || WiredXboxRumble.answer(game, device) != WiredXboxRumble.Answer.UNASKED || !attached(device)
                || !WiredXboxRumble.applies(game, device, game.prefConfig)) {
            askIn(0);
            return;
        }
        shown.add(model(device));
        show(game, R.string.wired_xbox_rumble_title,
                game.getString(R.string.wired_xbox_rumble_question, game.getString(R.string.controller_test_title)),
                R.string.wired_xbox_rumble_no, () -> WiredXboxRumble.remember(game, device, false),
                R.string.wired_xbox_rumble_yes, () -> {
                    WiredXboxRumble.remember(game, device, true);
                    // Once the stream is in front again: Android's own question about USB access may follow.
                    game.streamMenuAction = () -> {
                        if (game.usbDriverBinder != null) game.usbDriverBinder.rumbleAnswered();
                    };
                }, () -> askIn(AGAIN_MS));
    }

    /** Whether the stream is in front and plays, with nothing of Nightjar's over it. */
    static boolean nothingOver(Game game) {
        return game.connected && game.foreground && game.streamMenu == null && !game.isInPictureInPictureMode()
                && !game.streamConnection.launchCurtain.isDown() && game.conn.canSendControllerInput();
    }

    /** Puts a question over the stream that a press meant for the game doesn't answer. {@code closed} runs after any end. */
    static void show(Game game, int title, String message, int noText, Runnable onNo, int yesText, Runnable onYes,
                     Runnable closed) {
        NewPresses presses = new NewPresses();
        AlertDialog question = new NavigationDialogBuilder(game)
                .startOnCancel()
                .setTitle(title)
                .setMessage(message)
                .setCancelable(false)
                .setOnKeyListener(presses)
                .setNegativeButton(noText, (dialog, which) -> {
                    if (presses.moved || !((AlertDialog) dialog).getButton(which).isFocused()) onNo.run();
                })
                .setPositiveButton(yesText, (dialog, which) -> onYes.run()).create();
        Button yes = question.getButton(DialogInterface.BUTTON_POSITIVE), no = question.getButton(DialogInterface.BUTTON_NEGATIVE);
        yes.setEnabled(false);
        no.setEnabled(false);
        yes.setOnFocusChangeListener((view, focused) -> presses.moved |= focused);
        question.setCanceledOnTouchOutside(false);
        game.menuActions.showStreamDialog(question, closed);
        game.bitrateHandler.postDelayed(() -> {
            presses.count = true;
            question.setCancelable(true);
            no.setEnabled(true);
            no.requestFocus();
            yes.setEnabled(true);
        }, READ_MS);
    }

    /**
     * Leaves the question only the buttons that go down once they count: none that is still held for the game. The first one
     * after that is most likely for the game as well. So B only closes the question, and so does A where the focus starts:
     * a no is kept if it was tapped or moved to, which with two buttons leads over the other one.
     */
    private static final class NewPresses implements DialogInterface.OnKeyListener {
        private final Set<Integer> down = new HashSet<>();
        boolean count, moved;

        @Override public boolean onKey(DialogInterface dialog, int key, KeyEvent event) {
            if (event.getAction() == KeyEvent.ACTION_UP) return !down.remove(key);
            if (count && event.getRepeatCount() == 0) down.add(key);
            return !down.contains(key);
        }
    }

    private boolean attached(UsbDevice device) {
        UsbManager usb = (UsbManager) game.getSystemService(Context.USB_SERVICE);
        return usb != null && usb.getDeviceList().containsKey(device.getDeviceName());
    }
}

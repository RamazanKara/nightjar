package com.limelight;

import android.content.BroadcastReceiver;
import android.content.Context;
import android.content.Intent;
import android.content.IntentFilter;
import android.content.pm.PackageManager;
import android.hardware.usb.UsbDevice;
import android.hardware.usb.UsbManager;
import android.os.SystemClock;
import android.view.KeyEvent;
import android.widget.LinearLayout;
import android.widget.TextView;
import android.widget.Toast;

import androidx.core.content.ContextCompat;

import com.limelight.binding.usb.UsbAnswers;
import com.limelight.binding.usb.UsbForwarding;
import com.limelight.binding.usb.UsbTable;
import com.limelight.nativeapi.KnownCapabilities;
import com.limelight.nativeapi.NativeApiClient;
import com.limelight.nativeapi.NativeApiException;
import com.limelight.nativeapi.NativeCapabilities;
import com.limelight.nativeapi.UsbHostState;
import com.limelight.nvstream.http.NvApp;
import com.limelight.ui.ActionSheet;
import com.limelight.ui.InputSource;
import com.limelight.ui.NavigationDialogBuilder;
import com.limelight.ui.UsbDeviceList;
import com.limelight.ui.UsbDeviceMore;
import com.limelight.ui.UsbQuestionCard.Stage;
import com.limelight.ui.UsbQuestionPanel;

import java.util.ArrayList;
import java.util.HashMap;
import java.util.List;
import java.util.Map;
import java.util.function.BooleanSupplier;

/**
 * USB devices during a stream: who comes along goes to the PC, the list "USB devices" in the Control Center, and the question about
 * a wheel, a stick or a tablet plugged in while it runs. One that was there before was asked about on the way here. Main thread.
 */
final class GameUsb {
    /** How long the start of the game waits for the devices that come along, and for somebody in front of Android's question. */
    private static final long AHEAD_MS = 5000, ANSWER_MS = 60000, STEP_MS = 50;
    /** How long it waits to hear what the PC takes, when nobody asked it yet: a shortcut or another app started the game. */
    private static final long TOLD_MS = 2000;
    /** The question waits for a stream that is in front with nothing over it. A game that keeps the devices here asks nothing. */
    private static final long AGAIN_MS = 1000;

    private final Game game;
    private boolean listening;
    /** By usbfs path, since when a device plugged in during this stream has been there. */
    private final Map<String, Long> arrived = new HashMap<>();
    private UsbQuestionPanel question;
    private UsbTable.Row about;
    private Runnable refreshList;
    /** What the launch waits for; null once it went on. */
    private List<UsbDevice> coming;
    private volatile Coming ahead = Coming.ON_THEIR_WAY;
    /** What this connection's launch brings devices under; 0 while it brings none. */
    private volatile long launch;
    private final Runnable look = this::look;
    private final Runnable timeUp = this::closeQuestion;

    /** How the devices the launch waits for stand together. */
    private enum Coming { ON_THEIR_WAY, ANDROID_ASKS, SETTLED }

    private final BroadcastReceiver plugs = new BroadcastReceiver() {
        @Override public void onReceive(Context context, Intent intent) {
            UsbDevice device = intent.getParcelableExtra(UsbManager.EXTRA_DEVICE);
            if (device == null) return;
            if (UsbManager.ACTION_USB_DEVICE_ATTACHED.equals(intent.getAction())) {
                arrived.put(device.getDeviceName(), SystemClock.uptimeMillis());
                lookIn(UsbTable.SETTLED_MS);
            } else {
                arrived.remove(device.getDeviceName());
                if (about != null && about.device.getDeviceName().equals(device.getDeviceName())) closeQuestion();
            }
            if (refreshList != null) refreshList.run();
        }
    };

    GameUsb(Game game) {
        this.game = game;
    }

    private UsbManager manager() {
        return (UsbManager) game.getSystemService(Context.USB_SERVICE);
    }

    /** This stream's forwarding, made the first time it is needed. */
    UsbForwarding forwarding() {
        if (game.usbForwarding == null) {
            game.usbForwarding = new UsbForwarding(game, game.prefConfig, game.conn, text -> game.messages.alert(text, Toast.LENGTH_LONG));
            game.usbForwarding.setOnChanged(this::changed);
            game.usbForwarding.setHeldInputReleaser(() -> game.keyboardInput.releaseKeyboardInput());
            game.usbForwarding.setOnInputTaken(game.screenHold::noteInput);
        }
        return game.usbForwarding;
    }

    /** What the stream plays and its settings are known, and its controllers are not taken yet. */
    void streamStarts() {
        if (!takesDevices()) {
            // What was chosen for the next game waits for that, and what comes along by itself works here.
            game.prefConfig.usbAutoForwarding = false;
            return;
        }
        UsbAnswers.streamStarts(game.streamRecovery.isReconnect(), game.getIntent().getStringExtra(Game.EXTRA_PC_UUID));
    }

    /**
     * On the connection's thread, right before the PC is asked to start the game: who comes along is there when the game looks
     * for it. Nothing is asked and nothing waits when nobody comes along or the PC takes devices only during a stream. It runs
     * again for the start after "Close the running game?", as the PC gave everything back while somebody thought about that.
     * Answers what the launch names ({@link UsbForwarding#newLaunch}).
     */
    long bringAhead(BooleanSupplier givenUp) {
        if (!plays()) return 0;
        List<UsbDevice> plugged = UsbForwarding.comingAlong(game, game.prefConfig);
        String pc = game.getIntent().getStringExtra(Game.EXTRA_PC_UUID);
        if (plugged.isEmpty()) return launch;
        if (KnownCapabilities.of(pc) == null) hearFromPc(givenUp);
        if (!takesAhead(pc)) return launch;
        if (launch == 0) launch = UsbForwarding.newLaunch();
        long named = launch;
        ahead = Coming.ON_THEIR_WAY;
        game.runOnUiThread(() -> {
            if (game.isFinishing()) return;
            coming = plugged;
            forwarding().startAhead(named);
            lookAhead();
        });
        long wait = AHEAD_MS, answer = ANSWER_MS;
        while (!givenUp.getAsBoolean() && wait > 0 && answer > 0) {
            Coming now = ahead;
            if (now == Coming.SETTLED) break;
            try {
                Thread.sleep(STEP_MS);
            } catch (InterruptedException e) {
                Thread.currentThread().interrupt();
                break;
            }
            if (now == Coming.ANDROID_ASKS) answer -= STEP_MS;
            else wait -= STEP_MS;
        }
        game.runOnUiThread(() -> {
            if (coming == null) return;
            // Those that did not work have said why.
            for (UsbDevice device : coming) {
                if (forwarding().stand(device) == UsbTable.Stand.ON_ITS_WAY) {
                    game.messages.alert(game.getString(R.string.usb_not_there_yet, UsbForwarding.name(device)), Toast.LENGTH_LONG);
                }
            }
            coming = null;
        });
        return named;
    }

    private void hearFromPc(BooleanSupplier givenUp) {
        NativeApiClient client = game.conn.nativeApiClient();
        if (client == null) return;
        Thread read = new Thread(() -> {
            try {
                client.capabilities();
            } catch (NativeApiException e) {
                LimeLog.warning("USB: the PC did not say what it takes: " + e.getMessage());
            }
        }, "USB before the launch");
        read.start();
        try {
            for (long wait = TOLD_MS; wait > 0 && read.isAlive() && !givenUp.getAsBoolean(); wait -= STEP_MS) read.join(STEP_MS);
        } catch (InterruptedException e) {
            Thread.currentThread().interrupt();
        }
    }

    /** One side of two brings nothing before its launch: both would reach for the same device. It takes them once it runs. */
    private boolean plays() {
        return takesDevices() && !(game instanceof GameSplitSide);
    }

    /** A game or the desktop. Input alone, a second monitor and the second screen's stream bring nothing along. */
    private boolean takesDevices() {
        return game.app != null && game.app.getRole() == NvApp.Role.STREAM && !game.app.isControlAction()
                && !DualScreen.isSecond(game.getIntent());
    }

    private static boolean takesAhead(String pc) {
        NativeCapabilities known = NativeCapabilities.parseOptional(KnownCapabilities.of(pc));
        return known != null && known.takesUsbAhead();
    }

    private void lookAhead() {
        if (coming == null) return;
        Coming now = Coming.SETTLED;
        for (UsbDevice device : coming) {
            if (forwarding().asksAbout(device)) now = Coming.ANDROID_ASKS;
            else if (now == Coming.SETTLED && forwarding().stand(device) == UsbTable.Stand.ON_ITS_WAY) now = Coming.ON_THEIR_WAY;
        }
        ahead = now;
    }

    /** Once the PC is known to take USB devices: who comes along goes there, and new ones are asked about. */
    void start() {
        if (!game.connected || game.isFinishing() || !game.conn.offersUsbForwarding()) return;
        if (takesDevices()) forwarding().startAuto();
        if (listening || !game.getPackageManager().hasSystemFeature(PackageManager.FEATURE_USB_HOST)) return;
        listening = true;
        IntentFilter filter = new IntentFilter(UsbManager.ACTION_USB_DEVICE_ATTACHED);
        filter.addAction(UsbManager.ACTION_USB_DEVICE_DETACHED);
        ContextCompat.registerReceiver(game, plugs, filter, ContextCompat.RECEIVER_NOT_EXPORTED);
    }

    /** The connection ends, for good or for a reconnect. */
    void stop() {
        closeQuestion();
        coming = null;
        launch = 0;
        game.bitrateHandler.removeCallbacks(look);
        if (listening) game.unregisterReceiver(plugs);
        listening = false;
        refreshList = null;
    }

    // The question

    private void lookIn(long ms) {
        game.bitrateHandler.removeCallbacks(look);
        if (!arrived.isEmpty() && game.prefConfig.usbAutoForwarding && UsbAnswers.asks(game)) game.bitrateHandler.postDelayed(look, ms);
    }

    /** Asks about the first device plugged in during the stream that is due. */
    private void look() {
        if (!listening || question != null || game.isFinishing()) return;
        List<UsbDevice> plugged = new ArrayList<>();
        for (UsbDevice device : UsbForwarding.plugged(manager())) if (arrived.containsKey(device.getDeviceName())) plugged.add(device);
        UsbTable.Row due = null;
        for (UsbTable.Row row : rows(plugged, true)) if (due == null && row.asks) due = row;
        if (due == null) {
            arrived.clear();
            return;
        }
        long there = SystemClock.uptimeMillis() - arrived.get(due.device.getDeviceName());
        if (there < UsbTable.SETTLED_MS) lookIn(UsbTable.SETTLED_MS - there);
        else if (!free()) lookIn(AGAIN_MS);
        else ask(due);
    }

    private boolean free() {
        return game.connected && game.foreground && game.streamMenu == null && !game.isInPictureInPictureMode() && !game.isHidingOverlays
                && !game.streamConnection.launchCurtain.isDown() && !(game instanceof GameSplitSide);
    }

    private void ask(UsbTable.Row row) {
        arrived.remove(row.device.getDeviceName());
        about = row;
        question = new UsbQuestionPanel(game, row.name, game.pcName == null ? "" : game.pcName, this::answer, card -> {
            if (game.modernController != null) game.modernController.stepAside(card);
        });
        question.open();
        game.bitrateHandler.postDelayed(timeUp, UsbTable.CARD_IN_STREAM_MS);
    }

    private void answer(boolean yes) {
        UsbTable.Row row = about;
        if (row == null) return;
        if (!yes) {
            forwarding().keepHere(row);
            closeQuestion();
            return;
        }
        // From here on it stays until the device is on the PC, or says why not.
        game.bitrateHandler.removeCallbacks(timeUp);
        question.show(Stage.WORKING, null);
        forwarding().use(row);
    }

    /** Whether the in-stream wheel, stick or tablet question panel is currently open. */
    boolean isQuestionOpen() {
        return question != null;
    }

    /** Closes it with nothing decided: the device stays in the list. */
    private void closeQuestion() {
        game.bitrateHandler.removeCallbacks(timeUp);
        if (question == null) return;
        question.close();
        question = null;
        about = null;
        lookIn(AGAIN_MS);
        game.bitrateHandler.post(game.usbControllerPrompt::look);
    }

    /** A device stands elsewhere with the PC now. */
    private void changed() {
        lookAhead();
        if (question != null && question.stage() != Stage.ASK) {
            UsbTable.Stand stand = forwarding().stand(about.device);
            if (stand == UsbTable.Stand.FAILED) {
                question.show(Stage.FAILED, forwarding().why(about.device));
                game.bitrateHandler.removeCallbacks(timeUp);
                game.bitrateHandler.postDelayed(timeUp, UsbTable.CARD_IN_STREAM_MS);
            } else if (stand != UsbTable.Stand.ON_ITS_WAY) {
                closeQuestion();
            }
        }
        if (refreshList != null) refreshList.run();
    }

    /** A remote's or keyboard's key while the question is up. A controller's belong to the game. */
    boolean key(KeyEvent event) {
        if (question == null) return false;
        InputSource source = InputSource.of(event);
        return (source == InputSource.REMOTE || source == InputSource.KEYBOARD) && question.key(event, this::closeQuestion);
    }

    /** Something opens over the stream: the question gives way, and the device waits in the list. */
    void giveWay() {
        closeQuestion();
    }

    // The list

    /** Whether the Control Center has "USB devices": the PC takes them, or it says what is missing. */
    boolean listed() {
        return (game.conn.offersUsbForwarding() || game.conn.usbMissing() != 0)
                && game.getPackageManager().hasSystemFeature(PackageManager.FEATURE_USB_HOST);
    }

    private List<UsbTable.Row> rows(List<UsbDevice> devices, boolean ask) {
        UsbForwarding forwarding = forwarding();
        return UsbTable.rows(devices, forwarding.answers(), forwarding::stand, ask, UsbHostState.READY.id(), true);
    }

    void showDevices() {
        if (!game.connected) return;
        if (!game.conn.offersUsbForwarding() && game.conn.usbMissing() != 0) {
            game.menuActions.showStreamDialog(new NavigationDialogBuilder(game).setTitle(R.string.stream_usb_devices)
                    .setMessage(game.conn.usbMissing()).setPositiveButton(android.R.string.ok, null).create());
            return;
        }
        ActionSheet sheet = new ActionSheet(game, game.getText(R.string.stream_usb_devices));
        Context context = sheet.getContext();
        UsbDeviceList list = new UsbDeviceList(context);
        LinearLayout group = sheet.addGroup();
        group.addView(list, new LinearLayout.LayoutParams(LinearLayout.LayoutParams.MATCH_PARENT, LinearLayout.LayoutParams.WRAP_CONTENT));
        TextView none = sheet.addNote(group, game.getText(R.string.usb_none), false);
        List<UsbTable.Row> shown = new ArrayList<>();
        UsbForwarding forwarding = forwarding();
        UsbDeviceList.Listener presses = new UsbDeviceList.Listener() {
            @Override public void press(int index, UsbDeviceList.Press press) {
                if (press == UsbDeviceList.Press.USE) forwarding.use(shown.get(index));
                else if (press == UsbDeviceList.Press.KEEP) forwarding.keepHere(shown.get(index));
                else forwarding.giveBack(shown.get(index).device);
            }

            @Override public void more(int index) {
                UsbTable.Row row = shown.get(index);
                sheet.showActionPage(list.row(index).more, row.name, () -> new UsbDeviceMore(context, row, forwarding.why(row.device),
                        forwarding.answers().along(row.key), () -> forwarding.use(row),
                        game.prefConfig.usbAutoForwarding ? on -> {
                            forwarding.bringAlong(row, on);
                            // Android asks first, and the switch would say yes before the answer.
                            if (on && !forwarding.answers().along(row.key)) sheet.dismiss();
                        } : null).fill(sheet));
            }
        };
        refreshList = () -> {
            shown.clear();
            shown.addAll(rows(UsbForwarding.plugged(manager()), false));
            List<UsbDeviceList.Line> lines = new ArrayList<>();
            for (UsbTable.Row row : shown) lines.add(UsbDeviceList.line(context, row, forwarding.why(row.device)));
            list.show(lines, presses);
            none.setVisibility(lines.isEmpty() ? android.view.View.VISIBLE : android.view.View.GONE);
        };
        refreshList.run();
        if (list.getChildCount() > 0) {
            UsbDeviceList.Row first = list.row(0);
            sheet.setFirstAction(first.action != null ? first.action : first.more);
        }
        game.menuActions.showStreamDialog(sheet, () -> refreshList = null);
    }
}

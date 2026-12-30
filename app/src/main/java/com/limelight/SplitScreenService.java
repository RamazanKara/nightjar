package com.limelight;

import android.app.Service;
import android.content.Intent;
import android.hardware.input.InputManager;
import android.os.Bundle;
import android.os.Handler;
import android.os.IBinder;
import android.os.Looper;
import android.os.Message;
import android.os.Messenger;
import android.os.RemoteException;
import android.view.InputDevice;

import com.limelight.binding.input.ControllerHandler;

import org.json.JSONArray;
import org.json.JSONException;

import java.util.ArrayList;
import java.util.List;

/**
 * Split screen's coordinator, in the app's main process (see {@link SplitScreen}): both sides bind it.
 * It keeps who plays where, with the shared rules, follows the pads that come and go, and gives each
 * side the other's messenger, so a side that receives the other's input hands it straight over. It
 * also tells a side when the other ended, and keeps the bitrate share, the selector open or shut, and
 * the side the one Control Center shows.
 */
public class SplitScreenService extends Service implements InputManager.InputDeviceListener {
    /** Side to here: {@code arg1} the side, {@code replyTo} its messenger, the data its split extras. */
    static final int MSG_HELLO = 1;
    /** Here to a side: the state ({@link #KEY_PLACED}, {@link #KEY_PEER}, {@link #KEY_SHARE}, ...). */
    static final int MSG_STATE = 2;
    /** Side to here: move an input ({@link #KEY_INPUT}) to side {@code arg1}. */
    static final int MSG_PLACE = 3;
    /** Side to here: the first side's bitrate share is {@code arg1} percent. */
    static final int MSG_SHARE = 4;
    /** Side to here: side {@code arg1} has ended. */
    static final int MSG_ENDED = 5;
    /** Side to here: open ({@code arg1} 1) or close (0) the selector on both sides. */
    static final int MSG_SELECTOR = 6;
    /** Here to a side: the other side ended; this one takes the whole screen. */
    static final int MSG_ALONE = 7;
    /** Side to side: an input event ({@link #KEY_EVENT}) that belongs to the receiving side. */
    static final int MSG_INPUT = 8;
    /** Side to here: side {@code arg1}'s Control Center opened ({@code arg2} 1) or closed (0). */
    static final int MSG_PANEL = 9;
    /** Side to here, then here to side {@code arg1}: show that side in the open Control Center, on {@link #KEY_MODULE}. */
    static final int MSG_PANEL_SHOW = 10;

    /** No side: the Control Center is closed. */
    static final int NO_SIDE = -1;

    /** Side to here: cut the screen as {@link #KEY_LAYOUT} says; each side reconnects in its new half. */
    static final int MSG_LAYOUT = 11;
    /** Side to here: side {@code arg1} asks something before its game can start ({@code arg2} 1), or no longer (0). */
    static final int MSG_ASKS = 12;
    /** A TV side shows its own failure dialog (1) or dismissed it (0). Only the remote follows it. */
    static final int MSG_TERMINAL = 13;

    static final String KEY_PLACED = "placed";
    static final String KEY_PEER = "peer";
    static final String KEY_SHARE = "share";
    static final String KEY_SELECTOR = "selector";
    static final String KEY_PADS = "pads";
    static final String KEY_INPUT = "input";
    static final String KEY_EVENT = "event";
    static final String KEY_GAMES = "games";
    static final String KEY_PANEL = "panel";
    static final String KEY_DRIVER = "driver";
    static final String KEY_MODULE = "module";
    static final String KEY_LAYOUT = "layout";
    static final String KEY_ASKS = "asks";
    static final String KEY_TERMINAL = "terminal";
    static final String KEY_PEER_TERMINAL = "peerTerminal";

    private final Messenger[] sides = new Messenger[2];
    private final boolean[] ended = new boolean[2];
    private final boolean[] asks = new boolean[2];
    private final boolean[] terminal = new boolean[2];
    private final Messenger messenger = new Messenger(new Handler(Looper.getMainLooper(), this::handle));
    private JSONArray placed;
    private int share = 50;
    private String layout;
    private boolean selector;
    /** When the split screen served here was started ({@link SplitScreen#EXTRA_STARTED}). */
    private long started;
    private final String[] games = {"", ""};
    /** The side the one Control Center shows, the side whose inputs drive it, and the side it was asked to show next. */
    private int panel = NO_SIDE, driver = NO_SIDE, moving = NO_SIDE;
    private InputManager inputManager;

    @Override
    public void onCreate() {
        super.onCreate();
        com.limelight.nvstream.AutoRateCheck.streamOpened();
        inputManager = getSystemService(InputManager.class);
        if (inputManager != null) inputManager.registerInputDeviceListener(this, null);
    }

    @Override
    public void onDestroy() {
        if (inputManager != null) inputManager.unregisterInputDeviceListener(this);
        com.limelight.nvstream.AutoRateCheck.streamClosed();
        super.onDestroy();
    }

    @Override
    public IBinder onBind(Intent intent) {
        return messenger.getBinder();
    }

    private boolean handle(Message msg) {
        int side = msg.arg1 == 1 ? 1 : 0;
        switch (msg.what) {
            case MSG_HELLO:
                beginAnew(msg.getData().getLong(SplitScreen.EXTRA_STARTED, 0));
                sides[side] = msg.replyTo;
                ended[side] = false;
                asks[side] = false;
                terminal[side] = msg.getData().getBoolean(KEY_TERMINAL);
                watchDeath(side, msg.replyTo);
                games[side] = msg.getData().getString(KEY_GAMES, "");
                if (panel == side) setPanel(NO_SIDE);
                // Made again before it could show the Control Center it was asked for.
                if (moving == side) moving = NO_SIDE;
                if (placed == null) {
                    Bundle data = msg.getData();
                    share = data.getInt(SplitScreen.EXTRA_SHARE, 50);
                    layout = data.getString(SplitScreen.EXTRA_LAYOUT);
                    placed = parse(data.getString(SplitScreen.EXTRA_PLACED));
                    selector = data.getBoolean(SplitScreen.EXTRA_SELECTOR, false);
                }
                if (ended[1 - side]) tell(side, MSG_ALONE, null);
                followPads();
                return true;
            case MSG_PLACE:
                placed = assign(placed, null, msg.getData().getString(KEY_INPUT), side);
                sendState();
                return true;
            case MSG_SHARE:
                share = msg.arg1;
                sendState();
                return true;
            case MSG_LAYOUT:
                layout = msg.getData().getString(KEY_LAYOUT);
                sendState();
                return true;
            case MSG_SELECTOR:
                selector = msg.arg1 == 1;
                sendState();
                return true;
            case MSG_PANEL:
                if (msg.arg2 == 1) {
                    // Opened by a side itself, it is that side's to drive; moved here from the other, it keeps its driver.
                    if (moving != side) driver = NO_SIDE;
                    setPanel(side);
                } else if (panel == side) {
                    setPanel(NO_SIDE);
                } else if (moving == side) {
                    moving = NO_SIDE;
                }
                sendState();
                return true;
            case MSG_PANEL_SHOW:
                if (panel != 1 - side || sides[side] == null) return true;
                moving = side;
                tell(side, MSG_PANEL_SHOW, msg.getData());
                return true;
            case MSG_ASKS:
                asks[side] = msg.arg2 == 1;
                sendState();
                return true;
            case MSG_TERMINAL:
                // A late dismissal from before a reconnect must not clear the new side's dialog.
                if (msg.replyTo != null && msg.replyTo.equals(sides[side])) {
                    terminal[side] = msg.arg2 == 1;
                    sendState();
                }
                return true;
            case MSG_ENDED:
                sideEnded(side);
                return true;
            default:
                return false;
        }
    }

    /**
     * A split screen started in the place of the one before finds this coordinator still at work, as the sides are bound to
     * it all along: with the first of them nothing of the one before holds any more, neither its layout, its share and
     * who played where, nor that a side of it had ended.
     */
    private void beginAnew(long at) {
        if (at <= started) return;
        started = at;
        placed = null;
        setPanel(NO_SIDE);
        for (int side = 0; side < 2; side++) {
            sides[side] = null;
            ended[side] = asks[side] = terminal[side] = false;
            games[side] = "";
        }
    }

    /** The Control Center shows {@code side} now, or closed ({@link #NO_SIDE}); the shared rules say who drives it. */
    private void setPanel(int side) {
        panel = side;
        moving = NO_SIDE;
        driver = SplitScreen.panelDriver(driver, side);
    }

    /** A side whose process goes without saying so (it crashed, or was killed) has ended all the same. */
    private void watchDeath(int side, Messenger to) {
        try {
            to.getBinder().linkToDeath(() -> new Handler(Looper.getMainLooper()).post(() -> {
                if (sides[side] == to) sideEnded(side);
            }), 0);
        } catch (RemoteException e) {
            sideEnded(side);
        }
    }

    private void sideEnded(int side) {
        sides[side] = null;
        ended[side] = true;
        asks[side] = terminal[side] = false;
        setPanel(NO_SIDE);
        if (sides[1 - side] != null) {
            // The other takes the whole screen, and every input with it.
            selector = false;
            tell(1 - side, MSG_ALONE, null);
            sendState();
        } else {
            stopSelf();
        }
    }

    private static JSONArray parse(String json) {
        try {
            return json == null ? new JSONArray() : new JSONArray(json);
        } catch (JSONException e) {
            return new JSONArray();
        }
    }

    /** Asks the shared rules who plays where, after pads came or went or an input moved. */
    private static JSONArray assign(JSONArray placed, int[] present, String input, int side) {
        try {
            org.json.JSONObject request = new org.json.JSONObject().put("op", "assign")
                    .put("placed", placed == null ? new JSONArray() : placed);
            if (present != null) {
                JSONArray ids = new JSONArray();
                for (int id : present) ids.put(id);
                request.put("present", ids);
            }
            if (input != null) request.put("place", new JSONArray().put(input).put(side));
            String answer = com.limelight.nvstream.jni.NightjarPolicyJni.splitScreen(request.toString());
            return new org.json.JSONObject(answer).getJSONArray("placed");
        } catch (JSONException e) {
            return placed;
        }
    }

    /** The pads connected now, with their names, in the order Android lists them. */
    private static List<InputDevice> pads() {
        List<InputDevice> pads = new ArrayList<>();
        for (int id : InputDevice.getDeviceIds()) {
            InputDevice device = InputDevice.getDevice(id);
            if (ControllerHandler.isPlayerPad(device)) pads.add(device);
        }
        return pads;
    }

    private void followPads() {
        List<InputDevice> pads = pads();
        int[] present = new int[pads.size()];
        for (int i = 0; i < present.length; i++) present[i] = pads.get(i).getId();
        placed = assign(placed, present, null, 0);
        sendState();
    }

    private void sendState() {
        JSONArray names = new JSONArray();
        for (InputDevice pad : pads()) names.put(new JSONArray().put(pad.getId()).put(pad.getName()));
        for (int side = 0; side < 2; side++) {
            Bundle data = new Bundle();
            data.putString(KEY_PLACED, placed == null ? "[]" : placed.toString());
            data.putParcelable(KEY_PEER, sides[1 - side]);
            data.putBoolean(KEY_PEER_TERMINAL, terminal[1 - side]);
            data.putInt(KEY_SHARE, share);
            data.putString(KEY_LAYOUT, layout);
            data.putBoolean(KEY_SELECTOR, selector);
            data.putString(KEY_PADS, names.toString());
            data.putStringArray(KEY_GAMES, games);
            data.putInt(KEY_PANEL, panel);
            data.putInt(KEY_DRIVER, driver);
            // Both may ask: one after the other.
            data.putInt(KEY_ASKS, asks[0] ? 0 : asks[1] ? 1 : NO_SIDE);
            tell(side, MSG_STATE, data);
        }
    }

    private void tell(int side, int what, Bundle data) {
        Messenger to = sides[side];
        if (to == null) return;
        Message msg = Message.obtain(null, what);
        if (data != null) msg.setData(data);
        try {
            to.send(msg);
        } catch (RemoteException e) {
            // Its process went: watchDeath tells the rest, of the messenger still kept here.
        }
    }

    @Override public void onInputDeviceAdded(int deviceId) { followPads(); }
    @Override public void onInputDeviceRemoved(int deviceId) { followPads(); }
    @Override public void onInputDeviceChanged(int deviceId) {}
}

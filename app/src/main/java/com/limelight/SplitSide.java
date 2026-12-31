/** Coordinates a player's stream and input with the other half of a split screen. */
package com.limelight;

import android.app.Dialog;
import android.content.ComponentName;
import android.content.Context;
import android.content.Intent;
import android.content.ServiceConnection;
import android.os.Bundle;
import android.os.Handler;
import android.os.IBinder;
import android.os.Looper;
import android.os.Message;
import android.os.Messenger;
import android.os.Parcelable;
import android.os.RemoteException;
import android.view.InputDevice;
import android.view.InputEvent;
import android.view.KeyEvent;
import android.view.MotionEvent;
import android.view.Window;

import com.limelight.binding.input.ControllerHandler;
import com.limelight.binding.input.KeyboardTranslator;

import org.json.JSONArray;
import org.json.JSONException;

import java.lang.reflect.InvocationTargetException;
import java.lang.reflect.Proxy;
import java.util.ArrayList;
import java.util.Collections;
import java.util.HashMap;
import java.util.List;
import java.util.Map;

/**
 * A split screen side's link to the other side, in that side's process (see {@link SplitScreen}): it
 * binds {@link SplitScreenService}, keeps which inputs are this side's, hands the other side's input
 * straight to it, plays the input the other side hands here, tells the stream when the other side ended or
 * the bitrate share moved, and shares the one Control Center with the other side: it shows one side at a time, driven
 * by the inputs of the side that opened it, while the other side's inputs play on. Main thread only, but for
 * {@link #ownsPad}: the connection's thread asks it too, as it prepares the controllers for the game's start
 * ({@code ControllerSlotRouter.prepareControllersForLaunch}).
 */
final class SplitSide implements ServiceConnection {
    /** Who an input belongs to: no side said, so whichever side receives it plays it. */
    static final int ANY = -1;

    private final GameSplitSide game;
    private final int side;
    private final Messenger mine = new Messenger(new Handler(Looper.getMainLooper(), this::handle));
    private Messenger coordinator;
    private Messenger peer;
    private boolean bound;
    /**
     * {input key, side}: "keyboard_mouse" or "pad:<id>", as the shared rules write them. Never changed, only
     * replaced: the connection's thread, which asks {@link #ownsPad}, sees who played before or who plays now, never
     * half a list, in which every pad is nobody's.
     */
    private volatile Map<String, Integer> placed = Collections.emptyMap();
    /** The same as it came, for the next stream's start and for a coordinator made again. */
    private String placedJson;
    /** The connected pads, {id, name}, for the selector. */
    private final List<Object[]> pads = new ArrayList<>();
    private int share;
    private boolean selector;
    private boolean alone;
    private int[] ownPads = new int[0];
    private String[] games = {"", ""};
    /** The side the one Control Center shows and the side whose inputs drive it, or NO_SIDE. */
    private int panel = SplitScreenService.NO_SIDE, driver = SplitScreenService.NO_SIDE;
    private boolean panelMovesHere;
    private boolean peerTerminal;
    /** The side that asks something before its game can start, or NO_SIDE. */
    private int asks = SplitScreenService.NO_SIDE;
    private final SplitDialogInput dialogInput;

    SplitSide(GameSplitSide game) {
        this.game = game;
        this.side = SplitScreen.side(game.getIntent());
        this.dialogInput = new SplitDialogInput(game);
        this.share = game.getIntent().getIntExtra(SplitScreen.EXTRA_SHARE, 50);
        this.alone = game.getIntent().getBooleanExtra(SplitScreen.EXTRA_ALONE, false);
        this.selector = game.getIntent().getBooleanExtra(SplitScreen.EXTRA_SELECTOR, false);
        readPlaced(game.getIntent().getStringExtra(SplitScreen.EXTRA_PLACED));
        ownPads = padsOf(side);
    }

    int side() {
        return side;
    }

    boolean alone() {
        return alone;
    }

    void bind() {
        bound = game.bindService(new Intent(game, SplitScreenService.class), this,
                Context.BIND_AUTO_CREATE | Context.BIND_IMPORTANT);
        if (side == 1) {
            keeping = game.bindService(new Intent(game, SplitKeeper.class), keeper,
                    Context.BIND_AUTO_CREATE | Context.BIND_IMPORTANT);
        }
    }

    private boolean keeping;
    /** {@link SplitKeeper} has nothing to say. */
    private final ServiceConnection keeper = new ServiceConnection() {
        @Override public void onServiceConnected(ComponentName name, IBinder service) {}
        @Override public void onServiceDisconnected(ComponentName name) {}
    };

    /**
     * This side's activity goes. With {@code ended} its stream is over and the other side is told, so
     * it takes the whole screen; otherwise the activity is only made again (a reconnect in place).
     */
    void release(boolean ended) {
        dialogInput.reset();
        if (ended) send(SplitScreenService.MSG_ENDED, side, null);
        else if (game.menuActions.isTerminalDialog()) terminalDialog(false);
        if (bound) {
            game.unbindService(this);
            bound = false;
        }
        if (keeping) {
            game.unbindService(keeper);
            keeping = false;
        }
        coordinator = null;
        peer = null;
    }

    @Override
    public void onServiceConnected(ComponentName name, IBinder service) {
        coordinator = new Messenger(service);
        Bundle hello = new Bundle();
        hello.putInt(SplitScreen.EXTRA_SHARE, share);
        hello.putString(SplitScreen.EXTRA_LAYOUT, SplitScreen.layout(game.getIntent()).key);
        hello.putString(SplitScreen.EXTRA_PLACED, placedJson);
        hello.putBoolean(SplitScreen.EXTRA_SELECTOR, selector);
        hello.putBoolean(SplitScreenService.KEY_TERMINAL, game.tvWindows && game.menuActions.isTerminalDialog());
        hello.putLong(SplitScreen.EXTRA_STARTED, game.getIntent().getLongExtra(SplitScreen.EXTRA_STARTED, 0));
        hello.putString(SplitScreenService.KEY_GAMES, game.getIntent().getStringExtra(Game.EXTRA_APP_NAME));
        Message msg = Message.obtain(null, SplitScreenService.MSG_HELLO, side, 0);
        msg.replyTo = mine;
        msg.setData(hello);
        try {
            coordinator.send(msg);
        } catch (RemoteException e) {
            coordinator = null;
        }
    }

    @Override
    public void onServiceDisconnected(ComponentName name) {
        coordinator = null;
        peer = null;
    }

    /**
     * Has {@code next}, the start of this side's next stream, go on with the split screen as it is now. It was made as the
     * stream dropped, and since then the other side may have ended, or the share, the layout or who plays where changed.
     */
    void carryTo(Intent next) {
        SplitScreen.Layout layout = SplitScreen.layout(game.getIntent());
        int[] full = game.fullSizeNow();
        if (full != null && !java.util.Arrays.equals(full, next.getIntArrayExtra(SplitScreen.EXTRA_FULL_SIZE))
                || next.getBooleanExtra(SplitScreen.EXTRA_ALONE, false) != alone || SplitScreen.layout(next) != layout
                || next.getIntExtra(SplitScreen.EXTRA_SHARE, 50) != share) {
            // What the stream had settled on was for another size or share.
            next.removeExtra(GameRecovery.EXTRA_RECOVERY_MANUAL_BITRATE);
            next.removeExtra(GameRecovery.EXTRA_RECOVERY_AUTO_BITRATE);
            next.removeExtra(GameRecovery.EXTRA_RECOVERY_QUALITY_STEP);
        }
        if (full != null) next.putExtra(SplitScreen.EXTRA_FULL_SIZE, full);
        next.putExtra(SplitScreen.EXTRA_ALONE, alone).putExtra(SplitScreen.EXTRA_LAYOUT, layout.key)
                .putExtra(SplitScreen.EXTRA_SHARE, share).putExtra(SplitScreen.EXTRA_PLACED, placedJson)
                .putExtra(SplitScreen.EXTRA_SELECTOR, selector);
    }

    private void send(int what, int arg1, Bundle data) {
        send(what, arg1, 0, data);
    }

    private void send(int what, int arg1, int arg2, Bundle data) {
        if (coordinator == null) return;
        Message msg = Message.obtain(null, what, arg1, arg2);
        msg.replyTo = mine;
        if (data != null) msg.setData(data);
        try {
            coordinator.send(msg);
        } catch (RemoteException e) {
            coordinator = null;
        }
    }

    /** Moves an input ({@code "keyboard_mouse"} or {@code "pad:<id>"}) to a side. */
    void place(String input, int toSide) {
        Bundle data = new Bundle();
        data.putString(SplitScreenService.KEY_INPUT, input);
        send(SplitScreenService.MSG_PLACE, toSide, data);
    }

    /** The first side's share of the bitrate, in percent; both sides change theirs at once. */
    void setShare(int percent) {
        send(SplitScreenService.MSG_SHARE, percent, null);
    }

    /** Cuts the screen the other way, on both sides. */
    void setLayout(SplitScreen.Layout layout) {
        Bundle data = new Bundle();
        data.putString(SplitScreenService.KEY_LAYOUT, layout.key);
        send(SplitScreenService.MSG_LAYOUT, side, data);
    }

    void setSelector(boolean open) {
        send(SplitScreenService.MSG_SELECTOR, open ? 1 : 0, null);
    }

    int share() {
        return share;
    }

    /** What a side plays, for its name in the Control Center; empty until it said so. */
    String gameOf(int which) {
        return games[which] == null ? "" : games[which];
    }

    /** This side's Control Center opened: the one there is, so the other side's closes. */
    void panelOpened() {
        if (alone) return;
        if (!panelMovesHere) driver = side;
        panelMovesHere = false;
        panel = side;
        send(SplitScreenService.MSG_PANEL, side, 1, null);
    }

    /** This side's Control Center, and whatever it opened, closed. */
    void panelClosed() {
        dialogInput.reset();
        panelMovesHere = false;
        if (panel == side) {
            panel = SplitScreenService.NO_SIDE;
            driver = SplitScreenService.NO_SIDE;
        }
        send(SplitScreenService.MSG_PANEL, side, 0, null);
    }

    /** The TV's focused window may be the other side, and this one may have no gamepad. */
    void terminalDialog(boolean open) {
        if (game.tvWindows && !alone) send(SplitScreenService.MSG_TERMINAL, side, open ? 1 : 0, null);
    }

    /** Asked to show the Control Center, this side cannot: it stays on the other side. */
    void panelStaysThere() {
        if (panelMovesHere) panelClosed();
    }

    /** Shows the other side in the open Control Center, on {@code module}: this side's closes once it does. */
    void showOtherInPanel(String module) {
        Bundle data = new Bundle();
        data.putString(SplitScreenService.KEY_MODULE, module);
        send(SplitScreenService.MSG_PANEL_SHOW, 1 - side, data);
    }

    /** This side asks something before its game can start: until {@link #answered}, every input of either side answers it. */
    void asks(Dialog question) {
        if (alone) return;
        if (game.tvWindows) GameSplitTvSecond.place(game, question.getWindow(), true);
        watch(question);
        send(SplitScreenService.MSG_ASKS, side, 1, null);
    }

    void answered() {
        dialogInput.reset();
        send(SplitScreenService.MSG_ASKS, side, 0, null);
    }

    boolean aSideAsks() {
        return asks != SplitScreenService.NO_SIDE;
    }

    /** The selector or a side's question has every key and controller now. */
    boolean inputTaken() {
        return !alone && (aSideAsks() || selector && peer != null);
    }

    /** Both sides are there: neither is alone, nor still on its way. */
    boolean hasPeer() {
        return !alone && peer != null;
    }

    boolean selectorOpen() {
        return selector;
    }

    /** The Control Center opening or open here is the other side's player's: this side's own plays on under it. */
    boolean otherDrivesPanel() {
        return !alone && (panelMovesHere || panel == side && driver == 1 - side);
    }

    /** "Who plays where" is open, or about to be: until it closes, no key or controller plays. */
    private boolean selectorTakesInput() {
        return !alone && selector && !aSideAsks() && peer != null;
    }

    /** The connected pads, {id, name}, in the order Android lists them. */
    List<Object[]> pads() {
        return pads;
    }

    /** Which side an input plays on, or {@link #ANY}. */
    int sideOf(String input) {
        Integer at = placed.get(input);
        return at == null ? ANY : at;
    }

    private boolean handle(Message msg) {
        switch (msg.what) {
            case SplitScreenService.MSG_STATE:
                readState(msg.getData());
                return true;
            case SplitScreenService.MSG_ALONE:
                takeWholeScreen();
                return true;
            case SplitScreenService.MSG_INPUT:
                play(msg.getData());
                return true;
            case SplitScreenService.MSG_PANEL_SHOW:
                panelMovesHere = true;
                if (!game.menuActions.showStreamMenuOn(msg.getData().getString(SplitScreenService.KEY_MODULE))) panelStaysThere();
                return true;
            default:
                return false;
        }
    }

    private void readState(Bundle data) {
        data.setClassLoader(Messenger.class.getClassLoader());
        boolean taken = inputTaken();
        peer = data.getParcelable(SplitScreenService.KEY_PEER);
        peerTerminal = data.getBoolean(SplitScreenService.KEY_PEER_TERMINAL);
        int newShare = data.getInt(SplitScreenService.KEY_SHARE, share);
        boolean newSelector = data.getBoolean(SplitScreenService.KEY_SELECTOR, false);
        readPlaced(data.getString(SplitScreenService.KEY_PLACED));
        pads.clear();
        try {
            JSONArray list = new JSONArray(data.getString(SplitScreenService.KEY_PADS, "[]"));
            for (int i = 0; i < list.length(); i++) {
                JSONArray pad = list.getJSONArray(i);
                pads.add(new Object[] {pad.getInt(0), pad.getString(1)});
            }
        } catch (JSONException ignored) {
            // No names: the selector names pads by number.
        }
        int[] now = padsOf(side);
        int[] gained = missing(now, ownPads);
        int[] lost = missing(ownPads, now);
        ownPads = now;
        if (game.controllerHandler != null && (gained.length > 0 || lost.length > 0)) {
            game.controllerHandler.padsMoved(gained, lost);
        }
        if (newShare != share) {
            share = newShare;
            if (!alone) game.splitShareChanged();
        }
        String layout = data.getString(SplitScreenService.KEY_LAYOUT);
        if (layout != null && !alone && !layout.equals(SplitScreen.layout(game.getIntent()).key)) {
            game.splitLayoutChanged(SplitScreen.Layout.from(layout));
        }
        selector = newSelector;
        String[] newGames = data.getStringArray(SplitScreenService.KEY_GAMES);
        if (newGames != null && newGames.length == 2) games = newGames;
        panel = data.getInt(SplitScreenService.KEY_PANEL, SplitScreenService.NO_SIDE);
        driver = data.getInt(SplitScreenService.KEY_DRIVER, SplitScreenService.NO_SIDE);
        asks = data.getInt(SplitScreenService.KEY_ASKS, SplitScreenService.NO_SIDE);
        if (inputTaken() != taken) game.splitInputTaken(!taken);
        if (panel == 1 - side) game.menuActions.closeStreamMenu();
        game.splitStateChanged();
    }

    private void readPlaced(String json) {
        placedJson = json;
        Map<String, Integer> now = new HashMap<>();
        try {
            JSONArray list = new JSONArray(json == null ? "[]" : json);
            for (int i = 0; i < list.length(); i++) {
                JSONArray entry = list.getJSONArray(i);
                now.put(entry.getString(0), entry.getInt(1));
            }
        } catch (JSONException ignored) {
            // Nothing placed: each side plays what it receives.
        }
        placed = now;
    }

    private int[] padsOf(int which) {
        List<Integer> ids = new ArrayList<>();
        for (Map.Entry<String, Integer> entry : placed.entrySet()) {
            if (entry.getValue() == which && entry.getKey().startsWith("pad:")) {
                try {
                    ids.add(Integer.parseInt(entry.getKey().substring(4)));
                } catch (NumberFormatException ignored) {
                    // Not a pad of this device.
                }
            }
        }
        int[] out = new int[ids.size()];
        for (int i = 0; i < out.length; i++) out[i] = ids.get(i);
        return out;
    }

    private static int[] missing(int[] from, int[] in) {
        List<Integer> out = new ArrayList<>();
        outer:
        for (int id : from) {
            for (int other : in) if (other == id) continue outer;
            out.add(id);
        }
        int[] result = new int[out.size()];
        for (int i = 0; i < result.length; i++) result[i] = out.get(i);
        return result;
    }

    /** Whether this side plays with a pad: its own, or any once it is alone. */
    boolean ownsPad(int deviceId) {
        if (alone) return true;
        int at = sideOf("pad:" + deviceId);
        // One that just came is nobody's until the coordinator placed it: both sides would tell their PC of it.
        return at == ANY ? !ControllerHandler.isPlayerPad(InputDevice.getDevice(deviceId)) : at == side;
    }

    /** Whether the keyboard and mouse play on this side. */
    boolean ownsKeyboard() {
        int at = sideOf("keyboard_mouse");
        return alone || at == ANY || at == side;
    }

    /**
     * Which side an event belongs to: a pad's, the side it plays on; a keyboard's or mouse's, the side
     * they play on; the touch screen's, the side touched (so this one). {@link #ANY} for anything else, such as the
     * volume keys.
     */
    int ownerOf(InputEvent event) {
        if (alone) return ANY;
        if (game.tvWindows && event instanceof KeyEvent && ControllerHandler.isRemoteControlEvent((KeyEvent) event)) {
            // The TV remote operates the menu in sight even if the keyboard or a gamepad belongs elsewhere.
            if (isForAndroid((KeyEvent) event)) return ANY;
            if (aSideAsks()) return asks;
            if (panel != SplitScreenService.NO_SIDE) return driver;
            // If both failed, answer the focused window first.
            return peerTerminal && !game.menuActions.isTerminalDialog() ? 1 - side : side;
        }
        InputDevice device = event.getDevice();
        if (device == null || device.isVirtual()) return ANY;
        int source = event.getSource();
        if ((source & InputDevice.SOURCE_TOUCHSCREEN) == InputDevice.SOURCE_TOUCHSCREEN) return ANY;
        if (ControllerHandler.isPlayerPad(device)) return sideOf("pad:" + device.getId());
        if ((source & (InputDevice.SOURCE_KEYBOARD | InputDevice.SOURCE_MOUSE | InputDevice.SOURCE_TOUCHPAD
                | InputDevice.SOURCE_MOUSE_RELATIVE)) != 0) {
            if (event instanceof KeyEvent && isForAndroid((KeyEvent) event)) return ANY;
            return sideOf("keyboard_mouse");
        }
        return ANY;
    }

    /** The volume, the camera button and the like: no PC gets them, and only the window that received them acts on them. */
    private static boolean isForAndroid(KeyEvent event) {
        int key = event.getKeyCode();
        return event.isSystem() && key != KeyEvent.KEYCODE_BACK && KeyboardTranslator.translateKeyCode(key) == 0;
    }

    /** The side an input of {@code owner}'s goes to: the one that asks, the Control Center's while it drives that, or its own. */
    private int targetOf(int owner) {
        if (aSideAsks()) return asks;
        return panel != SplitScreenService.NO_SIDE && owner == driver ? panel : owner;
    }

    /** Whether an input of {@code owner}'s that is for this side goes to what is open here (a menu, a dialog, the connecting screen), not to the game. */
    private boolean forDialog(int owner) {
        if (aSideAsks()) return asks == side;
        if (game.menuActions.streamDialogOpen()) return panel != side || owner == driver;
        return game.menuActions.connectingShown();
    }

    /**
     * Takes an event a window here received to where it belongs: the other side's process, or this side's game or
     * open dialog when the other of the two received it. Returns whether it was taken: such an event never plays in
     * the window that received it, even when the other side cannot be reached.
     */
    boolean route(InputEvent event, boolean fromDialog) {
        int owner = ownerOf(event);
        if (owner == ANY) return false;
        // The pointer acts on the window under it.
        boolean pointer = event.isFromSource(InputDevice.SOURCE_CLASS_POINTER);
        if (fromDialog && pointer) return false;
        if ((pointer ? owner : targetOf(owner)) == side) {
            boolean toDialog = forDialog(owner) && !pointer;
            if (!toDialog && !pointer && selectorTakesInput()) return true;
            if (toDialog == fromDialog) return false;
            deliver(event, toDialog);
            return true;
        }
        if (peer != null) {
            Bundle data = new Bundle();
            data.putParcelable(SplitScreenService.KEY_EVENT, (Parcelable) event);
            Message msg = Message.obtain(null, SplitScreenService.MSG_INPUT);
            msg.setData(data);
            try {
                peer.send(msg);
            } catch (RemoteException e) {
                peer = null;
            }
        }
        return true;
    }

    private void play(Bundle data) {
        data.setClassLoader(InputEvent.class.getClassLoader());
        Parcelable event = data.getParcelable(SplitScreenService.KEY_EVENT);
        if (!(event instanceof InputEvent)) return;
        InputEvent input = (InputEvent) event;
        int owner = ownerOf(input);
        boolean pointer = input.isFromSource(InputDevice.SOURCE_CLASS_POINTER);
        boolean toDialog = owner != ANY && forDialog(owner) && !pointer;
        if (!toDialog && !pointer && selectorTakesInput()) return;
        // A forwarded remote key was for a dialog. It may have closed while the event crossed processes.
        if (!toDialog && game.tvWindows && input instanceof KeyEvent && ControllerHandler.isRemoteControlEvent((KeyEvent) input)) return;
        deliver(input, toDialog);
    }

    private void deliver(InputEvent event, boolean toDialog) {
        if (toDialog) {
            dialogInput.send(event);
        } else if (event instanceof KeyEvent) {
            game.playForwardedKey((KeyEvent) event);
        } else if (event instanceof MotionEvent) {
            game.playForwardedMotion((MotionEvent) event);
        }
    }

    // The Control Center reuses its window after a settings picker. Route each input only once.
    private interface RoutedCallback extends Window.Callback {}

    /**
     * Has {@code dialog} ask {@link #route} about each key and stick first: its window gets every controller's while
     * it has the focus, and the side that did not open it plays on.
     */
    void watch(Dialog dialog) {
        Window window = dialog.getWindow();
        if (window == null || window.getCallback() == null) return;
        if (game.tvWindows && com.limelight.ui.ConnectingScreen.of(dialog) != null) {
            GameSplitTvSecond.place(game, window, false);
        }
        Window.Callback own = window.getCallback();
        if (own instanceof RoutedCallback) return;
        window.setCallback((Window.Callback) Proxy.newProxyInstance(RoutedCallback.class.getClassLoader(),
                new Class<?>[] {RoutedCallback.class}, (proxy, method, args) -> {
                    String name = method.getName();
                    if ((name.equals("dispatchKeyEvent") || name.equals("dispatchGenericMotionEvent"))
                            && route((InputEvent) args[0], true)) return true;
                    try {
                        return method.invoke(own, args);
                    } catch (InvocationTargetException e) {
                        throw e.getCause();
                    }
                }));
    }

    /** The other side ended: this one reconnects across the whole screen, at the whole bitrate. */
    private void takeWholeScreen() {
        if (alone) return;
        alone = true;
        game.getIntent().putExtra(SplitScreen.EXTRA_ALONE, true);
        game.splitTakeWholeScreen();
    }
}

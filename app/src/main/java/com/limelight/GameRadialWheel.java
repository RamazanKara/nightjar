/**
 * Stream-session coordinator for the Gamepad "Hold Start" 8-sector radial quick wheel.
 * Bridges {@link StartRadialWheelState}, {@link RadialQuickWheelView}, controller input routing,
 * and {@link Game} actions including the 2-second cancelable disconnect confirmation countdown.
 */
package com.limelight;

import android.os.Build;
import android.os.Handler;
import android.os.Looper;
import android.os.SystemClock;
import android.view.KeyEvent;
import android.view.View;

import com.limelight.binding.input.ControllerHandler;
import com.limelight.binding.input.StartRadialWheelState;
import com.limelight.binding.input.WheelSlots;
import com.limelight.ui.RadialQuickWheelView;
import com.limelight.ui.StreamMenu;

/** Manages the radial quick wheel lifecycle, timers, controller updates, and sector dispatch. */
final class GameRadialWheel implements ControllerHandler.RadialWheelHost {
    private static final long COUNTDOWN_TICK_MS = 50L;

    private final Game game;
    private final Handler mainHandler = new Handler(Looper.getMainLooper());
    private final StartRadialWheelState state = new StartRadialWheelState();
    private final Object holdTimerLock = new Object();
    private RadialQuickWheelView view;
    private Runnable pendingHoldRunnable;
    /**
     * What sits in the places, read on the main thread as the wheel opens: a change elsewhere never moves something under
     * a thumb that is already choosing. Null while the player has the usual eight.
     */
    private volatile WheelSlots.Seat[] places;
    /** Which of {@link #places} do something on this stream now. */
    private volatile boolean[] placesAvailable;

    private final Runnable disconnectTickRunnable = new Runnable() {
        @Override
        public void run() {
            long now = SystemClock.uptimeMillis();
            if (!state.isDisconnectCountdownActive()) {
                return;
            }
            int place = state.selectedSector();
            if (state.pollDisconnectCountdownComplete(now)) {
                hideView();
                if (game.foreground && game.connected && !game.isFinishing() && !game.isDestroyed()) {
                    leaveBy(place);
                }
                return;
            }
            if (view != null) {
                view.setDisconnectCountdown(place, true, state.disconnectRemainingMs(now), state.disconnectProgress(now));
            }
            mainHandler.postDelayed(this, COUNTDOWN_TICK_MS);
        }
    };

    GameRadialWheel(Game game) {
        this.game = game;
    }

    void bindView(RadialQuickWheelView wheelView) {
        this.view = wheelView;
        if (wheelView == null) {
            return;
        }
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.VANILLA_ICE_CREAM) {
            wheelView.setRequestedFrameRate(View.REQUESTED_FRAME_RATE_CATEGORY_NO_PREFERENCE);
        }
        wheelView.setListener(new RadialQuickWheelView.Listener() {
            @Override
            public void onTouchSelectSector(int sectorIndex) {
                if (state.isWheelOpen()) {
                    if (!isPlaceAvailable(sectorIndex)) {
                        return;
                    }
                    dismiss(true);
                    if (countsDown(sectorIndex)) {
                        startDisconnectCountdown(sectorIndex);
                    } else {
                        executePlace(sectorIndex);
                    }
                }
            }

            @Override
            public void onTouchCancel() {
                if (state.isDisconnectCountdownActive()) {
                    cancelDisconnectCountdown();
                } else {
                    dismiss(true);
                }
            }
        });
    }

    boolean isEnabled() {
        return game.prefConfig != null
                && game.prefConfig.gamepadRadialWheel
                && game.foreground
                && game.connected
                && game.streamMenu == null
                && !game.isHidingOverlays
                && !game.keyboardInput.isPcKeyboardVisible();
    }

    @Override
    public boolean isOverlayVisible() {
        return state.isOverlayVisible();
    }

    @Override
    public boolean isWheelOpen() {
        return state.isWheelOpen();
    }

    boolean isDisconnectCountdownActive() {
        return state.isDisconnectCountdownActive();
    }

    @Override
    public boolean continuingDismissedStart(Object owner, boolean repeat) {
        return state.continuingDismissedStart(owner, repeat);
    }

    /** Called by {@link com.limelight.binding.input.ControllerHandler} when Start goes down. */
    @Override
    public StartRadialWheelState.StartDownAction onStartDown(Object owner, boolean repeat) {
        StartRadialWheelState.StartDownAction action = state.onStartDown(isEnabled(), owner, repeat);
        if (action == StartRadialWheelState.StartDownAction.HOLD_START) {
            Runnable hold = new Runnable() {
                @Override
                public void run() {
                    synchronized (holdTimerLock) {
                        if (pendingHoldRunnable != this) {
                            return;
                        }
                        pendingHoldRunnable = null;
                    }
                    if (!isEnabled()) {
                        state.dismiss(true);
                        return;
                    }
                    loadPlaces();
                    if (state.onHoldExpired(owner)) {
                        openWheelUi();
                    }
                }
            };
            synchronized (holdTimerLock) {
                if (pendingHoldRunnable != null) {
                    mainHandler.removeCallbacks(pendingHoldRunnable);
                }
                pendingHoldRunnable = hold;
                mainHandler.postDelayed(hold, StartRadialWheelState.HOLD_DELAY_MS);
            }
        } else if (state.consumeCountdownCanceledByStart()) {
            // Start press canceled an active disconnect countdown (safe from any controller thread).
            cancelDisconnectTimer();
            hideView();
        }
        return action;
    }

    /** Called when another button is pressed while Start is waiting for its hold timer. */
    @Override
    public boolean onChord(Object owner) {
        if (state.onChord(owner)) {
            cancelHoldTimer();
            return true;
        }
        return false;
    }

    /** Called when Start is released. */
    @Override
    public StartRadialWheelState.StartUpAction onStartUp(Object owner) {
        // Another controller's Start leaves the hold of the one that waits for the wheel alone.
        if (state.isOwner(owner)) cancelHoldTimer();
        StartRadialWheelState.StartUpAction action = state.onStartUp(owner);
        if (action == StartRadialWheelState.StartUpAction.COMMIT_SECTOR) {
            int place = state.lastCommittedPlace();
            if (countsDown(place) && isPlaceAvailable(place)) {
                startDisconnectCountdown(place);
            } else {
                hideView();
                if (isPlaceAvailable(place)) {
                    executePlace(place);
                }
            }
        } else if (action == StartRadialWheelState.StartUpAction.CANCEL) {
            hideView();
        }
        return action;
    }

    /** Updates highlighted sector from stick deflection while the wheel is open. */
    @Override
    public void onStickInput(float x, float y) {
        if (state.updateFromStick(x, y)) {
            syncViewSelection();
        }
    }

    /** Updates highlighted sector from D-pad hat axes while the wheel is open. */
    @Override
    public void onHatInput(float hatX, float hatY) {
        if (state.updateFromHat(hatX, hatY)) {
            syncViewSelection();
        }
    }

    /** Updates highlighted sector from digital D-pad or cancels countdown on B/Back. */
    @Override
    public boolean onButtonWhileOverlayVisible(int keyCode, boolean down) {
        if (state.isDisconnectCountdownActive()) {
            if (down && (keyCode == KeyEvent.KEYCODE_BUTTON_B
                    || keyCode == KeyEvent.KEYCODE_BACK
                    || keyCode == KeyEvent.KEYCODE_ESCAPE
                    || keyCode == KeyEvent.KEYCODE_BUTTON_START
                    || (game.prefConfig != null && game.prefConfig.radialWheelUsesGuide()
                        && keyCode == KeyEvent.KEYCODE_BUTTON_MODE))) {
                cancelDisconnectCountdown();
            }
            return true;
        }
        if (!state.isWheelOpen()) {
            return false;
        }
        boolean up = keyCode == KeyEvent.KEYCODE_DPAD_UP || keyCode == KeyEvent.KEYCODE_DPAD_UP_LEFT
                || keyCode == KeyEvent.KEYCODE_DPAD_UP_RIGHT;
        boolean dn = keyCode == KeyEvent.KEYCODE_DPAD_DOWN || keyCode == KeyEvent.KEYCODE_DPAD_DOWN_LEFT
                || keyCode == KeyEvent.KEYCODE_DPAD_DOWN_RIGHT;
        boolean lt = keyCode == KeyEvent.KEYCODE_DPAD_LEFT || keyCode == KeyEvent.KEYCODE_DPAD_UP_LEFT
                || keyCode == KeyEvent.KEYCODE_DPAD_DOWN_LEFT;
        boolean rt = keyCode == KeyEvent.KEYCODE_DPAD_RIGHT || keyCode == KeyEvent.KEYCODE_DPAD_UP_RIGHT
                || keyCode == KeyEvent.KEYCODE_DPAD_DOWN_RIGHT;
        if (up || dn || lt || rt) {
            if (state.updateFromDpadKey(up, dn, lt, rt, down)) {
                syncViewSelection();
            }
        } else if (down && (keyCode == KeyEvent.KEYCODE_BUTTON_B || keyCode == KeyEvent.KEYCODE_BACK)) {
            dismiss(true);
        }
        return true;
    }

    /** Cancels an active 2-second disconnect confirmation countdown. */
    boolean cancelDisconnectCountdown() {
        cancelDisconnectTimer();
        boolean canceled = state.cancelDisconnectCountdown();
        hideView();
        return canceled;
    }

    /** Cleanly dismisses the wheel on pause, disconnect, focus loss, PiP, or menu open. */
    @Override
    public void dismiss(boolean keepSwallowingIfHeld) {
        cancelHoldTimer();
        cancelDisconnectTimer();
        state.dismiss(keepSwallowingIfHeld);
        hideView();
    }

    /** The controller whose Start holds the wheel left: nothing lets that Start go any more. */
    @Override
    public void onOwnerGone(Object owner) {
        if (state.isOwner(owner)) dismiss(false);
    }

    private void openWheelUi() {
        // The hold timer runs on main. Clear touch slots and their resends before neutralizing the host.
        if (game.modernController != null) game.modernController.releaseInput();
        if (game.controllerHandler != null) {
            // Release all held game inputs so zero interference reaches the host while wheel is open.
            game.controllerHandler.releaseInput();
        }
        runOnMain(() -> {
            if (view == null || !state.isWheelOpen()) {
                return;
            }
            WheelSlots.Seat[] own = places;
            boolean[] available = placesAvailable;
            if (own == null || available == null) {
                own = WheelSlots.usual();
                available = new boolean[own.length];
                for (int i = 0; i < own.length; i++) available[i] = isSectorAvailable(own[i].action);
            }
            boolean micMuted = game.conn != null && game.conn.isMicrophoneMuted();
            view.setHoldButton(game.prefConfig != null && game.prefConfig.radialWheelUsesGuide());
            view.showPlaces(own, available, micMuted, game.menuActions.asksToQuitOnLeave());
            view.setSelectedSector(state.selectedSector());
            view.setVisibility(View.VISIBLE);
            view.bringToFront();
        });
    }

    /** Reads the player's places; the usual wheel asks for nothing. */
    private void loadPlaces() {
        if (WheelSlots.saved(game).isEmpty()) {
            places = null;
            placesAvailable = null;
            return;
        }
        com.limelight.nvstream.http.ComputerDetails host = game.conn == null ? null : game.conn.getHostDetails();
        WheelSlots.Seat[] own = WheelSlots.load(game, host == null ? null : host.hostPlatform);
        boolean[] available = new boolean[own.length];
        java.util.function.Predicate<String> tiles = null;
        for (int i = 0; i < own.length; i++) {
            WheelSlots.Seat seat = own[i];
            switch (seat.kind) {
                case ACTION: available[i] = isSectorAvailable(seat.action); break;
                case TILE:
                    if (tiles == null && game.conn != null && game.app != null) tiles = game.menuActions.offeredWheelTiles();
                    available[i] = tiles != null && tiles.test(seat.id);
                    break;
                case KEYS:
                case SHORTCUT:
                    available[i] = seat.keys() != null && game.conn != null && game.conn.canSendInput();
                    break;
                default: break;
            }
        }
        placesAvailable = available;
        places = own;
    }

    private boolean isPlaceAvailable(int place) {
        WheelSlots.Seat[] own = places;
        if (own == null) return isSectorAvailable(StartRadialWheelState.Sector.fromIndex(place));
        if (place < 0 || place >= own.length) return false;
        // The wheel's own actions are asked again, as they are on the usual wheel.
        if (own[place].kind == WheelSlots.Kind.ACTION) return isSectorAvailable(own[place].action);
        boolean[] available = placesAvailable;
        return available != null && available[place];
    }

    /** Disconnect and Quit game, wherever they sit. */
    private boolean countsDown(int place) {
        WheelSlots.Seat[] own = places;
        if (own == null) return place == StartRadialWheelState.Sector.DISCONNECT.index;
        return place >= 0 && place < own.length && own[place].countdown;
    }

    private void executePlace(int place) {
        WheelSlots.Seat[] own = places;
        if (own == null) {
            StartRadialWheelState.Sector sector = StartRadialWheelState.Sector.fromIndex(place);
            if (sector != null) executeSector(sector);
            return;
        }
        WheelSlots.Seat seat = own[place];
        if (seat.kind == WheelSlots.Kind.ACTION) {
            executeSector(seat.action);
            return;
        }
        runOnMain(() -> {
            if (!game.foreground || !game.connected || game.isFinishing() || game.isDestroyed()) {
                return;
            }
            if (seat.kind == WheelSlots.Kind.TILE) {
                game.menuActions.runWheelTile(seat.id);
            } else if (seat.keys() != null && game.conn != null && game.conn.canSendInput()) {
                if (seat.shortcut != null) game.keyboardInput.sendMenuShortcut(seat.shortcut);
                else game.keyboardInput.sendMenuShortcut(seat.keys());
            }
        });
    }

    /** The countdown in {@code place} ran out. */
    private void leaveBy(int place) {
        WheelSlots.Seat[] own = places;
        if (own != null && place >= 0 && place < own.length && own[place].kind == WheelSlots.Kind.TILE) {
            game.menuActions.quitGameFromWheel();
        } else {
            game.menuActions.runMenuShortcut(StreamMenu.Item.DISCONNECT);
        }
    }

    private boolean isSectorAvailable(StartRadialWheelState.Sector sector) {
        if (sector == null) return false;
        switch (sector) {
            case MOUSE_EMULATION:
                return game.conn != null && game.conn.canSendInput() && game.controllerHandler != null
                        && game.controllerHandler.hasControllers();
            case KEYBOARD:
                return game.conn != null && game.conn.canSendInput();
            case HUD_CYCLE:
                return game.app != null && game.app.getRole() != com.limelight.nvstream.http.NvApp.Role.INPUT_ONLY;
            case SCREENSHOT:
                return game.app != null
                        && game.app.getRole() != com.limelight.nvstream.http.NvApp.Role.INPUT_ONLY
                        && StreamScreenshot.isSupported();
            case SAVE_CLIP:
                return game.streamDvr != null && game.streamDvr.isActive();
            case MIC_MUTE:
                return game.conn != null && game.conn.getMicrophoneStatus().canMute();
            default:
                return true;
        }
    }

    private void startDisconnectCountdown(int place) {
        long now = SystemClock.uptimeMillis();
        state.startDisconnectCountdown(place, now);
        cancelDisconnectTimer();
        runOnMain(() -> {
            if (view == null || !state.isDisconnectCountdownActive()) {
                return;
            }
            view.setDisconnectCountdown(place, true, StartRadialWheelState.DISCONNECT_COUNTDOWN_MS, 0f);
            view.setVisibility(View.VISIBLE);
            view.bringToFront();
            mainHandler.postDelayed(disconnectTickRunnable, COUNTDOWN_TICK_MS);
        });
    }

    private void executeSector(StartRadialWheelState.Sector sector) {
        runOnMain(() -> {
            if (!game.foreground || !game.connected || game.isFinishing() || game.isDestroyed()) {
                return;
            }
            if (!isSectorAvailable(sector)) return;
            StreamMenu.Item item;
            switch (sector) {
                case CONTROL_CENTER: game.showStreamMenuFromController(); return;
                case MOUSE_EMULATION: item = StreamMenu.Item.CONTROLLER_MOUSE; break;
                case KEYBOARD: item = StreamMenu.Item.PC_KEYBOARD; break;
                case HUD_CYCLE: item = StreamMenu.Item.OVERLAY; break;
                case SCREENSHOT: item = StreamMenu.Item.SCREENSHOT; break;
                case SAVE_CLIP: item = StreamMenu.Item.SAVE_CLIP; break;
                case MIC_MUTE: item = StreamMenu.Item.MICROPHONE; break;
                default: return; // A way out has its own countdown before leaveBy.
            }
            game.menuActions.runMenuShortcut(item);
        });
    }

    private void syncViewSelection() {
        int sector = state.selectedSector();
        runOnMain(() -> {
            if (view != null && state.isWheelOpen()) {
                view.setSelectedSector(sector);
            }
        });
    }

    private void hideView() {
        runOnMain(() -> {
            if (game.modernController != null) game.modernController.refreshGyro();
            if (view != null) {
                view.setVisibility(View.GONE);
            }
        });
    }

    private void cancelHoldTimer() {
        synchronized (holdTimerLock) {
            Runnable hold = pendingHoldRunnable;
            if (hold != null) {
                mainHandler.removeCallbacks(hold);
                pendingHoldRunnable = null;
            }
        }
    }

    private void cancelDisconnectTimer() {
        mainHandler.removeCallbacks(disconnectTickRunnable);
    }

    private void runOnMain(Runnable action) {
        if (Looper.myLooper() == Looper.getMainLooper()) {
            action.run();
        } else {
            mainHandler.post(action);
        }
    }
}

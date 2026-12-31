package com.limelight;

import android.annotation.SuppressLint;
import android.os.Build;
import android.os.SystemClock;
import android.view.InputDevice;
import android.view.MotionEvent;
import android.view.View;
import android.widget.Toast;

import com.limelight.binding.input.AutomaticMouse;
import com.limelight.binding.input.MouseDeltaAccumulator;
import com.limelight.binding.input.TouchArrivalWatch;
import com.limelight.binding.input.touch.FingerTapGesture;
import com.limelight.binding.input.touch.TouchMode;
import com.limelight.nvstream.http.ComputerDetails;
import com.limelight.nvstream.http.HostCapabilities;
import com.limelight.nvstream.http.NvApp;
import com.limelight.nvstream.jni.MoonBridge;
import com.limelight.preferences.MouseModeChoice;
import com.limelight.ui.HostCursorShapes;
import com.limelight.ui.NavigationDialogBuilder;

/** The stream's pointer input: touch modes and contexts, the trackpad, mice and pens, the desktop pointer, on-screen controls and the mic button. */
final class GameTouchInput {
    private final Game game;
    private final TouchArrivalWatch touchArrivals = new TouchArrivalWatch();

    private final FingerTapGesture fingerTap = new FingerTapGesture();

    private final GameMouseInput mouseInput;
    private final GamePhysicalTouchpad physicalTouchpad;
    private final GameFingerTouchHandler fingerTouch;
    // Set once a physical mouse/touchpad event arrives (covers built-in/DeX pointers where
    // InputDevice.isExternal() may be false), cleared only when an attached external mouse is removed.
    private boolean physicalMouseSeen;
    // Tracks whether an external USB/Bluetooth mouse was attached so unrelated device hotplug
    // (e.g. a Bluetooth controller waking/sleeping) does not clear physicalMouseSeen for built-in/DeX touchpads.
    private boolean hadExternalMouse;

    /** After zooming out the PC keeps reporting its cursor this long: zooming in again soon must not make it flicker. */
    private static final long REPORTS_LINGER_MS = 1000;
    private boolean pointerReports, reportsEnding;
    private final Runnable endPointerReports = () -> {
        reportsEnding = false;
        pointerReports = false;
        updateHostCursorShapes();
    };

    private int desktopHeldButtons;
    private final float[] desktopMotionScale = new float[2];
    private MouseDeltaAccumulator desktopDeltaX = new MouseDeltaAccumulator();
    private MouseDeltaAccumulator desktopDeltaY = new MouseDeltaAccumulator();
    private MouseDeltaAccumulator desktopScrollV = new MouseDeltaAccumulator();
    private MouseDeltaAccumulator desktopScrollH = new MouseDeltaAccumulator();

    GameTouchInput(Game game) {
        this.game = game;
        this.mouseInput = new GameMouseInput(game);
        this.physicalTouchpad = new GamePhysicalTouchpad(game);
        this.fingerTouch = new GameFingerTouchHandler(game, fingerTap);
    }

    // A USB or Bluetooth mouse, not a touchscreen or a virtual device.
    boolean hasExternalMouse() {
        boolean present = mouseInput.hasExternalMouse();
        if (present) {
            hadExternalMouse = true;
        }
        return present;
    }

    /** Whether a physical mouse or touchpad has actually sent input during this stream (nightjar#262). */
    boolean physicalMouseActive() {
        return physicalMouseSeen;
    }

    /** Called when a physical mouse/touchpad event arrives; engages Automatic mouse mode or Local mouse cursor lazily if needed. */
    void notePhysicalMouseUsed() {
        if (physicalMouseSeen || game.prefConfig == null) return;
        hasExternalMouse();
        physicalMouseSeen = true;
        fingerTouch.syncMouseLocalCursor();
        if ((game.prefConfig.mouseMode == MouseModeChoice.AUTOMATIC && game.automaticMouse == null)
                || game.prefConfig.localMouseCursor) {
            updateHostCursorShapes();
        }
        syncCursorVisibility();
    }

    /** Called on the UI thread when input devices are added, changed, or removed. */
    void onInputDevicesChanged() {
        if (game.prefConfig == null) return;
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.CINNAMON_BUN || physicalTouchpad.hasNativeMouseButtons()) {
            physicalTouchpad.cancelIfDisconnected();
        }
        boolean externalMouse = hasExternalMouse();
        boolean externalMouseRemoved = hadExternalMouse && !externalMouse;
        hadExternalMouse = externalMouse;
        if (externalMouseRemoved) {
            physicalMouseSeen = false;
            syncCursorVisibility();
        }
        boolean automaticMode = game.prefConfig.mouseMode == MouseModeChoice.AUTOMATIC;
        boolean localMouse = game.prefConfig.localMouseCursor;
        if (!automaticMode && !localMouse) return;
        if (externalMouseRemoved
                && (game.automaticMouse != null
                    || (localMouse && game.trackpadPointer != null && game.trackpadPointer.isMouseLocalCursor()))) {
            fingerTouch.syncMouseLocalCursor();
            updateHostCursorShapes();
            syncCursorVisibility();
        }
    }

    // The same as Ctrl+Alt+Shift+C: show or hide this device's cursor, capturing input if needed.
    void toggleCursorVisibility() {
        if (game.inputCaptureProvider == null) return;
        if (!game.grabbedInput) {
            setInputGrabState(true);
        }
        game.cursorVisible = !game.cursorVisible;
        syncCursorVisibility();
    }

    /**
     * Keeps Android's system cursor and the drawn local cursor in lockstep across grab changes,
     * cursor-visibility toggles, and PC Keyboard / Desktop Controls overlay transitions.
     */
    void syncCursorVisibility() {
        boolean keyboardVisible = game.keyboardInput != null && (game.keyboardInput.isKeyboardOverlayVisible()
                || game.keyboardInput.isPcKeyboardVisible());
        boolean showSystem = !game.grabbedInput || game.cursorVisible || keyboardVisible;
        if (game.trackpadPointer != null) {
            // Only hide the drawn local cursor for Android's system pointer when a physical mouse
            // is active; touch-only streams never have an Android system cursor (and Desktop Controls'
            // touchpad drives TrackpadPointer directly in Local cursor mode).
            game.trackpadPointer.setSystemCursorVisible(physicalMouseActive() && showSystem);
        }
        if (game.inputCaptureProvider != null && game.grabbedInput) {
            if (showSystem) {
                if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.CINNAMON_BUN || physicalTouchpad.hasNativeMouseButtons()) {
                    physicalTouchpad.cancelTouchpad();
                }
                game.inputCaptureProvider.showCursor();
            } else {
                game.inputCaptureProvider.hideCursor();
            }
        }
    }

    void initializeTouchContexts() {
        fingerTouch.ensureTrackpadPointer(touchMode());
        updateHostCursorShapes();
        physicalTouchpad.initializeContexts();
        fingerTouch.initializeTouchContexts(usesTrackpadGestures());
    }

    /**
     * Asks a host that offers cursor shapes for them while the Local cursor is in use, and stops
     * them when it is not. Without host support the Local cursor stays Nightjar's arrow. In
     * automatic mouse mode the cursor state request asks for the shapes too, once for the stream.
     */
    void updateHostCursorShapes() {
        if (!automaticMouseWanted() && game.automaticMouse != null) {
            stopAutomaticMouseOnUiThread();
        }
        boolean automatic = startAutomaticMouse();
        updateMouseStatus();
        if (game.trackpadPointer != null) {
            game.trackpadPointer.setReportedCursor(!automatic && pointerReports && hostReportsPointer());
        }
        if (automatic) return;
        boolean wanted = game.trackpadPointer != null && game.trackpadPointer.isLocalCursor() && hostSendsCursorShapes();
        boolean atVideoSize = wanted && game.trackpadPointer.isReportedCursor();
        HostCursorShapes current = game.hostCursorShapes;
        if (current != null && wanted && current.atVideoSize() != atVideoSize) {
            // Local cursor and the reported cursor differ in size only; the new request sends the shape again.
            game.hostCursorShapes = null;
            current.close();
            current = null;
        }
        if (wanted == (current != null)) return;
        if (wanted) {
            HostCursorShapes shapes = new HostCursorShapes(game.getResources(), game.findViewById(R.id.localCursor), game.trackpadPointer,
                    () -> game.messages.alert(R.string.stream_cursor_shape_rejected, Toast.LENGTH_LONG), atVideoSize);
            game.hostCursorShapes = shapes;
            if (MoonBridge.sendCursorShapeRequest(true)) {
                LimeLog.info("Host cursor shapes requested");
                return;
            }
            LimeLog.warning("Host cursor shape request could not be sent; keeping the local arrow");
            game.hostCursorShapes = null;
            shapes.close();
            // The PC still draws its cursor into the picture.
            game.trackpadPointer.setReportedCursor(false);
        } else {
            game.hostCursorShapes = null;
            MoonBridge.sendCursorShapeRequest(false);
            current.close();
        }
    }

    private boolean hostSendsCursorShapes() {
        ComputerDetails details = game.conn != null ? game.conn.getHostDetails() : null;
        return game.connected && details != null && details.caps.has(HostCapabilities.Feature.CURSOR_SHAPE) &&
                MoonBridge.hostSupportsControlMessage(MoonBridge.CONTROL_MESSAGE_CURSOR_SHAPE_REQUEST);
    }

    /** Whether the PC can say where its cursor is, for a pointer this device only moves (0x5542). */
    private boolean hostReportsPointer() {
        return followsHere() && hostSendsCursorShapes() &&
                MoonBridge.hostSupportsControlMessage(MoonBridge.CONTROL_MESSAGE_CURSOR_POSITION);
    }

    /** Not for a picture on another display or a session without one. */
    private boolean followsHere() {
        return game.externalPresentation == null && (game.app == null || game.app.getRole() != NvApp.Role.INPUT_ONLY);
    }

    /** Once for the stream: the drawn pointer stays on its spot of the zoomed picture, or the picture follows it. */
    void setUpPointerFollow() {
        game.desktopGestures.setOnTransformChanged(() -> {
            game.trackpadPointer.syncCursor();
            updatePointerReports();
        });
        game.pointerFollow = game.desktopGestures.followPointer(game.trackpadPointer);
        game.pointerFollow.setWhenNeeded(this::updatePointerReports);
        game.pointerFollow.setEnabled(game.prefConfig.zoomFollowsPointer && followsHere());
    }

    /**
     * Asks the PC where its cursor is while the zoomed-in picture follows it, and draws the cursor here meanwhile. Local
     * cursor and automatic mouse mode need no request of their own. Runs on every change of the zoom.
     */
    void updatePointerReports() {
        boolean needed = game.pointerFollow != null && game.pointerFollow.isZoomed() &&
                (pointerReports || !game.trackpadPointer.isPointedDirectly());
        if (needed) {
            if (reportsEnding) {
                reportsEnding = false;
                game.bitrateHandler.removeCallbacks(endPointerReports);
            }
            if (pointerReports) return;
            pointerReports = true;
            updateHostCursorShapes();
        } else if (pointerReports && !reportsEnding) {
            reportsEnding = true;
            game.bitrateHandler.postDelayed(endPointerReports, REPORTS_LINGER_MS);
        }
    }

    /** Whether the pointer's place can be known for the way it is moved now. */
    private boolean pointerPlaceKnown() {
        return followsHere() && (touchMode() == TouchMode.LOCAL_CURSOR || hostReportsPointer()
                || (game.trackpadPointer != null && game.trackpadPointer.isMouseLocalCursor()));
    }

    /** The picture follows the trackpad's pointer, so two fingers scroll on the PC instead of moving the picture. */
    private boolean followsTrackpad() {
        return game.pointerFollow != null && game.pointerFollow.isEnabled() && TouchMode.isRelative(touchMode()) &&
                pointerPlaceKnown() && !game.trackpadPointer.isHiddenByHost();
    }

    /** The Control Center's choice, kept as the setting. */
    void setZoomFollowsPointer(boolean follow) {
        game.prefConfig.zoomFollowsPointer = follow;
        DualScreen.saveSettings(game, editor -> editor.putBoolean(
                com.limelight.preferences.PreferenceConfiguration.ZOOM_FOLLOWS_POINTER_PREF_STRING, follow));
        if (game.pointerFollow != null) game.pointerFollow.setEnabled(follow && followsHere());
        if (follow) {
            game.messages.alert(pointerPlaceKnown() ? R.string.desktop_zoom_follow_help
                    : R.string.desktop_zoom_follow_unavailable, Toast.LENGTH_LONG);
        }
    }

    void stopHostCursorShapes() {
        stopAutomaticMouse();
        HostCursorShapes shapes = game.hostCursorShapes;
        if (shapes == null) return;
        game.hostCursorShapes = null;
        game.runOnUiThread(shapes::close);
    }

    /** Whether the PC can run automatic mouse mode on this stream: it reports its cursor's state, over 0x5540 and 0x5542. */
    private boolean automaticMouseOffered() {
        ComputerDetails details = game.conn != null ? game.conn.getHostDetails() : null;
        return details != null && details.caps.has(HostCapabilities.Feature.AUTOMATIC_MOUSE) &&
                MoonBridge.hostSupportsControlMessage(MoonBridge.CONTROL_MESSAGE_CURSOR_SHAPE_REQUEST) &&
                MoonBridge.hostSupportsControlMessage(MoonBridge.CONTROL_MESSAGE_CURSOR_POSITION);
    }

    /**
     * Automatic mouse mode (docs/designs/30-automatic-mouse-mode.md §5.2) for a physical mouse: the Mouse mode is
     * Automatic (never on a device without pointer capture, MouseModeChoice.offered), a physical mouse/touchpad has
     * actually sent input this stream (so touch-only Trackpad mode and OEM {@code uinput} virtual mouse devices keep
     * host OS cursor compositing active, nightjar#262), the PC offers it, and the stream takes input here, with the
     * pointer on this screen.
     */
    private boolean automaticMouseWanted() {
        boolean inputOnly = game.app != null && game.app.getRole() == NvApp.Role.INPUT_ONLY;
        return game.prefConfig.mouseMode == MouseModeChoice.AUTOMATIC &&
                physicalMouseActive() &&
                game.connected && game.trackpadPointer != null && game.externalPresentation == null && !inputOnly &&
                game.conn != null && game.conn.canSendInput() && automaticMouseOffered();
    }

    /**
     * Starts automatic mouse mode once for the stream: one request for shapes, positions and the cursor state, kept
     * while the mode switches, and the lock carried over from a reconnect. False when it does not apply.
     */
    private boolean startAutomaticMouse() {
        if (game.automaticMouse != null) return true;
        if (!automaticMouseWanted()) return false;
        HostCursorShapes previous = game.hostCursorShapes;
        if (previous != null) {
            game.hostCursorShapes = null;
            previous.close();
        }
        AutomaticMouse mouse = new AutomaticMouse(game.prefConfig.width, game.prefConfig.height);
        mouse.restoreLock(game.getIntent().getIntExtra(Game.EXTRA_MOUSE_MODE_LOCK, 0));
        HostCursorShapes shapes = new HostCursorShapes(game.getResources(), game.findViewById(R.id.localCursor), game.trackpadPointer,
                () -> game.messages.alert(R.string.stream_cursor_shape_rejected, Toast.LENGTH_LONG), true);
        game.trackpadPointer.setAutomaticMouse(mouse, this::updateMouseStatus);
        // Both before the request: the PC's first state and shapes may come straight back.
        game.hostCursorShapes = shapes;
        game.automaticMouse = mouse;
        if (MoonBridge.sendCursorStateRequest(true)) {
            LimeLog.info("Automatic mouse mode: cursor state requested");
            return true;
        }
        LimeLog.warning("Automatic mouse mode: the cursor state request could not be sent; the mouse stays captured");
        game.automaticMouse = null;
        game.hostCursorShapes = null;
        game.trackpadPointer.setAutomaticMouse(null, null);
        shapes.close();
        mouse.close();
        return false;
    }

    /** UI thread: ends automatic mouse mode synchronously before re-evaluating local-cursor shapes. */
    private void stopAutomaticMouseOnUiThread() {
        AutomaticMouse mouse = game.automaticMouse;
        if (mouse == null) return;
        game.automaticMouse = null;
        MoonBridge.sendCursorStateRequest(false);
        HostCursorShapes shapes = game.hostCursorShapes;
        if (shapes != null) {
            game.hostCursorShapes = null;
            shapes.close();
        }
        if (game.trackpadPointer != null) game.trackpadPointer.setAutomaticMouse(null, null);
        mouse.close();
    }

    private void stopAutomaticMouse() {
        AutomaticMouse mouse = game.automaticMouse;
        if (mouse == null) return;
        game.automaticMouse = null;
        MoonBridge.sendCursorStateRequest(false);
        game.runOnUiThread(() -> {
            if (game.trackpadPointer != null) game.trackpadPointer.setAutomaticMouse(null, null);
            mouse.close();
            if (game.messages.status("mouse", null) && game.performanceOverlayView != null) {
                game.overlays.updatePerformanceOverlay();
            }
        });
    }

    /** UI thread: a finger, a pen or a controller moved the PC's cursor without {@link TrackpadPointer}. */
    void noteOtherPointer() {
        if (game.trackpadPointer != null) game.trackpadPointer.noteOtherPointer();
    }

    /** UI thread: the controller mouse sent a relative move. */
    void onControllerMouseMove(int dx, int dy) {
        if (game.trackpadPointer != null) game.trackpadPointer.noteStickMove(dx, dy);
    }

    /** UI thread: the picture's shorter side where the stick is known to move a desktop's pointer, else 0. */
    int controllerMouseLines() {
        if (game.trackpadPointer == null || !game.trackpadPointer.stickMovesDesktop()) return 0;
        return Math.min(game.prefConfig.width, game.prefConfig.height);
    }

    /** UI thread: the PC's cursor state for automatic mouse mode (MoonBridge.bridgeClCursorState). */
    void onCursorState(int flags, int xNorm, int yNorm, int clipLeft, int clipTop, int clipRight, int clipBottom) {
        if (game.automaticMouse == null || game.trackpadPointer == null) return;
        game.trackpadPointer.onCursorState(flags, xNorm, yNorm, clipLeft, clipTop, clipRight, clipBottom);
    }

    /** Whether the mouse mode hotkeys are Nightjar's now: automatic mouse mode runs and has the PC's state. */
    boolean mouseModeHotkeysAvailable() {
        return game.automaticMouse != null && game.trackpadPointer != null &&
                AutomaticMouse.mode(game.trackpadPointer.mouseDecision()) != AutomaticMouse.MODE_FALLBACK;
    }

    /** The mouse mode hotkey: the other mode, locked for the stream. */
    void flipMouseMode() {
        if (game.automaticMouse == null || game.trackpadPointer == null || !game.trackpadPointer.flipAndLockMouseMode()) return;
        rememberMouseModeLock();
        game.messages.alert(lockedToast(game.trackpadPointer.mouseDecision()), Toast.LENGTH_SHORT);
    }

    /** The lock hotkey: the current mode locked for the stream, or automatic again. */
    void toggleMouseModeLock() {
        if (game.automaticMouse == null || game.trackpadPointer == null || !game.trackpadPointer.toggleMouseModeLock()) return;
        rememberMouseModeLock();
        int decision = game.trackpadPointer.mouseDecision();
        game.messages.alert(AutomaticMouse.source(decision) == AutomaticMouse.SOURCE_LOCKED ? lockedToast(decision) :
                R.string.stream_mouse_mode_automatic, Toast.LENGTH_SHORT);
    }

    private static int lockedToast(int decision) {
        return AutomaticMouse.mode(decision) == AutomaticMouse.MODE_ABSOLUTE ?
                R.string.stream_mouse_mode_desktop_locked : R.string.stream_mouse_mode_captured_locked;
    }

    // A lock lasts for the stream, its automatic reconnects included: they start from this screen's intent.
    private void rememberMouseModeLock() {
        AutomaticMouse mouse = game.automaticMouse;
        if (mouse != null) game.getIntent().putExtra(Game.EXTRA_MOUSE_MODE_LOCK, mouse.locked());
    }

    /**
     * The overlay's Mouse line, while the Mouse mode is Automatic: what the mouse is now and why. Runs on the UI
     * thread whenever automatic mouse mode decides anew.
     */
    void updateMouseStatus() {
        String text = null;
        if (game.connected && game.prefConfig.mouseMode == MouseModeChoice.AUTOMATIC) {
            int status = mouseStatus();
            if (status != 0) text = game.getString(status);
        }
        if (game.messages.status("mouse", text) && game.performanceOverlayView != null) {
            game.overlays.updatePerformanceOverlay();
        }
    }

    private int mouseStatus() {
        if (game.automaticMouse == null || game.trackpadPointer == null) {
            // Captured on a PC that can't report its cursor; nothing to say when no mouse is in use
            // or where automatic mode does not apply.
            return (!physicalMouseActive() || automaticMouseOffered()) ? 0 : R.string.stream_mouse_status_unsupported;
        }
        int decision = game.trackpadPointer.mouseDecision();
        boolean locked = AutomaticMouse.source(decision) == AutomaticMouse.SOURCE_LOCKED;
        switch (AutomaticMouse.mode(decision)) {
            case AutomaticMouse.MODE_ABSOLUTE:
                return locked ? R.string.stream_mouse_status_desktop_locked : R.string.stream_mouse_status_automatic_desktop;
            case AutomaticMouse.MODE_RELATIVE:
                return locked ? R.string.stream_mouse_status_captured_locked : R.string.stream_mouse_status_automatic_captured;
            default:
                return R.string.stream_mouse_status_waiting;
        }
    }

    /** The finger touch mode in effect; external displays and tests change the switches directly. */
    int touchMode() {
        if (!game.prefConfig.touchscreenTrackpad) {
            return game.nativeTouchEnabled ? TouchMode.MULTI_TOUCH : TouchMode.DIRECT;
        }
        return game.prefConfig.touchMode == TouchMode.LOCAL_CURSOR || game.prefConfig.touchMode == TouchMode.OFF ||
                game.prefConfig.touchMode == TouchMode.TOUCHPAD ? game.prefConfig.touchMode : TouchMode.TRACKPAD;
    }

    void clickRightMouseButton() {
        fingerTouch.clickRightMouseButton();
    }

    void cancelTouchInput() {
        if (game.desktopGestures != null) game.desktopGestures.cancelTouch();
        cancelHostTouchInput();
        physicalTouchpad.cancelTouchpad();
    }

    // Desktop pan/zoom takes over the host gesture while retaining its own tap candidate.
    void cancelHostTouchInput() {
        fingerTouch.cancelHostTouchInput();
        mouseInput.cancelNativePen();
    }

    /**
     * Switches the touch mode of this stream. {@code persist} also saves it as the setting; in dual-screen
     * mode only the first stream's process does, because the second's copy of the settings can be older
     * than the first's and would write them back.
     */
    void applyTouchMode(int which, boolean persist) {
        cancelTouchInput();
        game.prefConfig.touchMode = which;
        game.prefConfig.touchscreenTrackpad = TouchMode.legacyTrackpad(which);
        game.nativeTouchEnabled = which == TouchMode.MULTI_TOUCH;
        fingerTouch.resetNativeTouchUnsupported();
        initializeTouchContexts();
        if (persist) {
            DualScreen.saveSettings(game, editor -> TouchMode.save(editor, which));
        }
    }

    void showTouchModeDialog() {
        if (game.externalPresentation != null) {
            game.messages.alert(R.string.desktop_touchpad_help, Toast.LENGTH_LONG);
            return;
        }
        String[] modes = game.getResources().getStringArray(R.array.stream_touch_modes);
        game.menuActions.showStreamDialog(new NavigationDialogBuilder(game).setTitle(R.string.stream_touch_mode)
                .setSingleChoiceItems(modes, touchMode(), (dialog, which) -> {
                    applyTouchMode(which, !DualScreen.isSecond(game.getIntent()));
                    DualScreen.mirrorTouchMode(game, which);
                    dialog.dismiss();
                    if (game.nativeTouchEnabled) {
                        game.messages.alert(R.string.stream_native_touch_help, Toast.LENGTH_LONG);
                    } else if (which == TouchMode.OFF) {
                        game.messages.alert(R.string.stream_touch_off_help, Toast.LENGTH_LONG);
                    }
                }).setNegativeButton(android.R.string.cancel, null).create());
    }

    void setOnscreenControlsEnabled(boolean enabled) {
        if (!game.conn.canSendInput()) {
            return;
        }
        game.prefConfig.onscreenController = enabled;
        if (enabled) {
            game.showOnscreenController();
        } else {
            game.hideOnscreenControllers();
        }
        // The microphone button's default place follows the on-screen controller's top row.
        if (game.micButton != null) game.micButton.place();
        if (game.menuButton != null) game.menuButton.place();
        DualScreen.saveSettings(game, editor -> editor.putBoolean("checkbox_show_onscreen_controls", enabled));
        // Hiding controls changes no layout by itself; ask for one so the overlay can move back.
        game.performanceOverlayScroll.requestLayout();
    }

    // Shows the microphone button when its setting is on, the host takes the microphone and input is allowed.
    void updateMicButton() {
        if (game.micButton == null) return;
        game.micButton.setSuppressed(!com.limelight.ui.MicButton.allowed(game.prefConfig.micButton, game.isHidingOverlays,
                game.conn != null && game.conn.canSendInput()));
        game.micButton.place();
    }

    void setMicButtonShown(boolean shown) {
        game.prefConfig.micButton = shown;
        DualScreen.saveSettings(game, editor -> editor.putBoolean(com.limelight.preferences.PreferenceConfiguration.MIC_BUTTON_PREF_STRING, shown));
        updateMicButton();
        game.performanceOverlayScroll.requestLayout();
    }

    // Shows the floating menu button while its setting is on and the overlays are not hidden (picture in picture).
    void updateMenuButton() {
        if (game.menuButton == null) return;
        game.menuButton.setShown(game.prefConfig.floatingMenuButton && !game.isHidingOverlays);
        game.menuButton.place();
    }

    void setMenuButtonShown(boolean shown) {
        game.prefConfig.floatingMenuButton = shown;
        DualScreen.saveSettings(game, editor -> editor.putBoolean(com.limelight.preferences.PreferenceConfiguration.FLOATING_MENU_BUTTON_PREF_STRING, shown));
        updateMenuButton();
        game.performanceOverlayScroll.requestLayout();
    }

    void showControllerLayoutDialog() {
        // A connected gamepad may have kept the controls off the screen; their layout is still editable.
        game.ensureOnscreenControllers();
        // The controller edits in place: drag, pinch and the panel.
        if (game.modernController != null) game.modernController.startEditing();
    }

    /** Opens the quick named touch preset switcher from Control Center (Nightjar #302). */
    void showTouchPresetSwitcherDialog() {
        game.ensureOnscreenControllers();
        if (game.modernController == null) return;
        androidx.appcompat.app.AlertDialog dialog =
                com.limelight.binding.input.pad.PadPresetDialog.createQuickSwitchDialog(game, game.modernController);
        if (dialog != null) game.menuActions.showStreamDialog(dialog);
    }

    void setInputGrabState(boolean grab) {
        if (game.inputCaptureProvider == null) {
            return;
        }
        grab = grab && !game.background.held() && game.conn != null && game.conn.canSendInput();
        // Grab/ungrab the mouse cursor
        if (grab) {
            game.inputCaptureProvider.enableCapture();
        }
        else {
            if (game.coverControls != null) game.coverControls.release();
            if (game.gameTouchControls != null) game.gameTouchControls.releaseInput();
            cancelTouchInput();
            game.keyboardInput.releaseKeyboardInput();
            releaseMouseButtons();
            if (game.modernController != null) {
                game.modernController.releaseInput();
            }
            game.inputCaptureProvider.disableCapture();
        }

        // Grab/ungrab system keyboard shortcuts, unless the user leaves them to Android
        game.setMetaKeyCaptureState(grab && game.sendsSystemKeys());

        game.grabbedInput = grab;
        syncCursorVisibility();
        if (game.controllerHandler != null) {
            game.controllerHandler.setInputEnabled(grab && game.controllersPlay(game.hasWindowFocus()));
        }
        if (grab && game.modernController != null) game.modernController.refreshGyro();
    }

    /** The alternative finger trackpad with the physical touchpad's gestures; Trackpad and Local cursor keep their own. */
    private boolean usesTrackpadGestures() {
        return game.prefConfig.touchscreenTrackpad && touchMode() == TouchMode.TOUCHPAD;
    }

    boolean canSendDesktopInput() {
        return game.foreground && game.connected && game.grabbedInput && (game.desktopWindowFocused || game.dispatchingDesktopTouch) && !game.isFinishing() &&
                game.streamMenu == null && game.conn != null && game.conn.canSendInput() && game.keyboardInput.isKeyboardOverlayVisible();
    }

    void sendDesktopMotion(float dx, float dy) {
        if (!canSendDesktopInput() || !Float.isFinite(dx) || !Float.isFinite(dy)) return;
        if (game.trackpadPointer != null) {
            if (game.streamView.getWidth() <= 0 || game.streamView.getHeight() <= 0) return;
            float zoom = game.trackpadPointer.isLocalCursor() ? game.trackpadPointer.zoomScale() : 1;
            boolean inputOnly = game.app != null && game.app.getRole() == com.limelight.nvstream.http.NvApp.Role.INPUT_ONLY;
            float[] scale = com.limelight.binding.input.touch.RelativeTouchContext.motionScale(
                    game.prefConfig.width, game.prefConfig.height,
                    game.streamView.getWidth(), game.streamView.getHeight(), 1f / zoom, inputOnly, desktopMotionScale);
            dx *= scale[0];
            dy *= scale[1];
            game.trackpadPointer.stopMomentum();
        }
        short x = desktopDelta(desktopDeltaX, dx);
        short y = desktopDelta(desktopDeltaY, dy);
        if (x != 0 || y != 0) {
            if (game.trackpadPointer != null) game.trackpadPointer.moveBy(x, y);
            else game.conn.sendMouseMove(x, y);
        }
    }

    void sendDesktopScroll(float vertical, float horizontal) {
        if (!canSendDesktopInput() || !Float.isFinite(vertical) || !Float.isFinite(horizontal)) return;
        short v = desktopDelta(desktopScrollV, vertical);
        short h = desktopDelta(desktopScrollH, horizontal);
        if (v != 0) game.conn.sendMouseHighResScroll(v);
        if (h != 0) game.conn.sendMouseHighResHScroll(h);
    }

    private static short desktopDelta(MouseDeltaAccumulator accumulator, float value) {
        int delta = accumulator.scale(Math.max(Short.MIN_VALUE, Math.min(Short.MAX_VALUE, value)), 1);
        return (short) Math.max(Short.MIN_VALUE, Math.min(Short.MAX_VALUE, delta));
    }

    void sendDesktopButton(int button, boolean down) {
        if (button < 1 || button > 5 || game.conn == null || (down && !canSendDesktopInput())) return;
        int mask = 1 << button;
        boolean wasDown = (desktopHeldButtons & mask) != 0;
        if (wasDown == down) return;
        if (down) {
            desktopHeldButtons |= mask;
            if (game.trackpadPointer != null) game.trackpadPointer.stopMomentum();
        }
        else desktopHeldButtons &= ~mask;
        // Releases must also run after focus/grab was lost. The connection merges this panel's
        // ownership separately from physical input and per-game touch controls.
        game.conn.sendDesktopMouseButton((byte) button, down);
    }

    void releaseDesktopInput() {
        if (game.keyboardOverlay != null) game.keyboardOverlay.releaseInputs();
        // Also clear ownership if a view was removed or interrupted between its callbacks.
        for (int button = 1; button <= 5; button++) sendDesktopButton(button, false);
        desktopDeltaX = new MouseDeltaAccumulator();
        desktopDeltaY = new MouseDeltaAccumulator();
        desktopScrollV = new MouseDeltaAccumulator();
        desktopScrollH = new MouseDeltaAccumulator();
    }

    private float getStreamViewRelativeNormalizedX(View view, MotionEvent event, int pointerIndex, int sample) {
        return GameNativeTouchSender.getStreamViewRelativeNormalizedX(game, view, event, pointerIndex, sample);
    }

    private float getStreamViewRelativeNormalizedY(View view, MotionEvent event, int pointerIndex, int sample) {
        return GameNativeTouchSender.getStreamViewRelativeNormalizedY(game, view, event, pointerIndex, sample);
    }

    float getStreamViewOffsetY(View view) {
        return GameNativeTouchSender.getStreamViewOffsetY(game, view);
    }

    private void sendNativeTouchpadFrame(MotionEvent event) {
        physicalTouchpad.sendNativeTouchpadFrame(event);
    }

    // Returns true if the event was consumed
    // NB: View is only present if called from a view callback
    boolean handleMotionEvent(View view, MotionEvent event) {
        com.limelight.binding.input.InputArrival.note(game.conn, event);
        game.screenHold.noteInput(event);
        if (game.streamView != null && game.prefConfig != null) {
            game.keyboardInput.noteStreamPress(view, event);
        }
        return routeMotionEvent(view, event);
    }

    private boolean pressedBeside;

    private boolean routeMotionEvent(View view, MotionEvent event) {
        // A button pressed on the magnifier stays its own where the pointer has left it.
        if (game.magnifier.takes(event)) return true;
        if (pressedBesidePicture(view, event)) return true;
        if (game.gameTouchControls != null && game.gameTouchControls.isEditing() &&
                (event.getSource() & InputDevice.SOURCE_CLASS_POINTER) != 0) return true;
        if (game.streamView != null && game.desktopGestures != null && game.prefConfig != null &&
                game.desktopGestures.viewport().isTransformed() && event.getPointerCount() > 0 &&
                (event.getSource() & InputDevice.SOURCE_CLASS_POINTER) != 0 &&
                (!game.prefConfig.touchscreenTrackpad || event.getToolType(0) != MotionEvent.TOOL_TYPE_FINGER)) {
            com.limelight.ui.DesktopViewport viewport = game.desktopGestures.viewport();
            float invScale = 1f / viewport.scale();
            float offsetX = (GameNativeTouchSender.getStreamViewOffsetX(game, view) - viewport.x()) * invScale;
            float offsetY = (GameNativeTouchSender.getStreamViewOffsetY(game, view) - viewport.y()) * invScale;
            return handleMotionEventInternal(view, event, true, invScale, offsetX, offsetY);
        }
        return handleMotionEventInternal(view, event, false, 1f, 0f, 0f);
    }

    private boolean handleMotionEventInternal(View view, MotionEvent event, boolean transformed,
                                              float coordScale, float coordOffsetX, float coordOffsetY) {
        // Pass through mouse/touch/joystick input if we're not grabbing
        if (!game.grabbedInput || game.prefConfig == null) {
            return false;
        }

        int eventSource = event.getSource();
        InputDevice device = event.getDevice();
        int deviceSources = device != null ? device.getSources() : 0;
        if ((eventSource & InputDevice.SOURCE_CLASS_JOYSTICK) != 0) {
            if (game.keyboardInput.isPcKeyboardVisible()) {
                game.keyboardInput.handlePcKeyboardMotion(event);
                return true;
            }
            if (game.controllerHandler != null && game.controllerHandler.handleMotionEvent(event)) {
                return true;
            }
        }
        else if ((deviceSources & InputDevice.SOURCE_CLASS_JOYSTICK) != 0
                && game.controllerHandler != null && game.controllerHandler.tryHandleTouchpadEvent(event)) {
            return true;
        }
        else if ((eventSource & InputDevice.SOURCE_CLASS_POINTER) != 0 ||
                 (eventSource & InputDevice.SOURCE_CLASS_POSITION) != 0 ||
                 (eventSource & InputDevice.SOURCE_MOUSE_RELATIVE) == InputDevice.SOURCE_MOUSE_RELATIVE)
        {
            if (GameMouseInput.isMouseOrNonFingerEvent(event, eventSource)) {
                if (eventSource == InputDevice.SOURCE_TOUCHPAD
                        && GamePhysicalTouchpad.isCapturedClick(Build.VERSION.SDK_INT,
                                event.getActionMasked(), event.getActionButton())) {
                    return physicalTouchpad.handleCapturedClick(event);
                }
                float mouseOffsetX = transformed ? coordOffsetX
                        : (view != null ? GameNativeTouchSender.getStreamViewOffsetX(game, view) : 0f);
                float mouseOffsetY = transformed ? coordOffsetY
                        : (view != null ? GameNativeTouchSender.getStreamViewOffsetY(game, view) : 0f);
                mouseInput.handleMouseOrStylusEvent(transformed || view != null, event, eventSource,
                        physicalTouchpad, coordScale, mouseOffsetX, mouseOffsetY);
                return true;
            }
            if ((eventSource & InputDevice.SOURCE_TOUCHPAD) == InputDevice.SOURCE_TOUCHPAD) {
                return physicalTouchpad.handleFingerEvent(event);
            }
            return fingerTouch.handleFingerEvent(view, event, touchMode(), usesTrackpadGestures(),
                    transformed, coordScale, coordOffsetX, coordOffsetY);
        }

        // Unknown class
        return false;
    }

    // Fingers beside the per-game touch controls reach the stream as one gesture of their own.
    boolean onTouchControlsPassthrough(View view, MotionEvent event) {
        if (game.externalPresentation == null && event.getActionMasked() == MotionEvent.ACTION_DOWN
                && game.overlays.isDebugOverlay() &&
                game.performanceOverlayScroll.getVisibility() == View.VISIBLE) {
            float x = event.getX() + game.gameTouchControls.getX(), y = event.getY() + game.gameTouchControls.getY();
            if (x >= game.performanceOverlayScroll.getX() && x < game.performanceOverlayScroll.getX() + game.performanceOverlayScroll.getWidth() &&
                    y >= game.performanceOverlayScroll.getY() && y < game.performanceOverlayScroll.getY() + game.performanceOverlayScroll.getHeight()) {
                // The debug overlay below scrolls on its own.
                return false;
            }
        }
        return onOverlayTouch(game.gameTouchControls, event);
    }

    @SuppressLint("ClickableViewAccessibility")
    boolean onOverlayTouch(View view, MotionEvent event) {
        if (game.streamView == null) return false;
        // Skip the MotionEvent copy for direct `Game` instances (whose `onTouch` delegates straight
        // to `touchInput.onTouch`) while still letting test subclasses override `game.onTouch`.
        if (game.getClass().getSuperclass() == android.app.Activity.class) {
            return onTouch(view != null ? view : game.streamView, event);
        }
        MotionEvent translated = MotionEvent.obtain(event);
        translated.offsetLocation(GameNativeTouchSender.getStreamViewOffsetX(game, view),
                GameNativeTouchSender.getStreamViewOffsetY(game, view));
        try {
            return game.onTouch(game.streamView, translated);
        } finally {
            translated.recycle();
        }
    }

    @SuppressLint("ClickableViewAccessibility")
    boolean onTouch(View view, MotionEvent event) {
        if (event == null || view == null || game.prefConfig == null) return false;
        com.limelight.binding.input.InputArrival.note(game.conn, event);
        if (event.getActionMasked() == MotionEvent.ACTION_DOWN) {
            // Request this gesture before any recognizer can consume it. The view-level flags
            // alone do not keep Android from batching subsequent moves on every version.
            view.requestUnbufferedDispatch(event);
        }
        if (event.getActionMasked() != MotionEvent.ACTION_MOVE) return routeTouch(view, event);

        // Timestamp receipt, then send the move before collecting history or formatting a log.
        long received = SystemClock.uptimeMillis();
        boolean handled = routeTouch(view, event);
        noteTouchArrivals(event, received, SystemClock.uptimeMillis() - received);
        return handled;
    }

    private boolean routeTouch(View view, MotionEvent event) {
        // Beside the picture only a finger still counts: it moves the pointer as on a touchpad, or taps with others.
        if (event.getActionMasked() == MotionEvent.ACTION_DOWN && besidePicture(view, event)
                && (GameMouseInput.isMouseOrNonFingerEvent(event, event.getSource())
                || !(TouchMode.isRelative(touchMode()) || fingerTouch.sendsNativeTouch()))) return false;
        if (game.streamView != null) {
            game.keyboardInput.noteStreamPress(view, event);
        }
        if (game.desktopGestures != null && game.foreground && game.connected && game.streamMenu == null
                && (game.desktopGestures.enabled()
                || (game.prefConfig.pinchToZoom && !game.nativeTouchEnabled && touchMode() != TouchMode.OFF))) {
            boolean allowRightClick = game.grabbedInput &&
                    TouchMode.isRelative(touchMode()) && fingerTouch.isInTrackpadArea(view, event);
            float offsetX = GameNativeTouchSender.getStreamViewOffsetX(game, view);
            float offsetY = GameNativeTouchSender.getStreamViewOffsetY(game, view);
            boolean scrolls = !game.desktopGestures.enabled() || followsTrackpad();
            game.desktopGestures.holdPicture(fingerTouch.fingerTapPossible(event));
            boolean handled = game.desktopGestures.onTouch(event, offsetX, offsetY,
                    allowRightClick, scrolls);
            if (handled) {
                if (!scrolls) {
                    fingerTouch.handleFingerTapInZoomMode(view, event, touchMode());
                }
                if (game.trackpadPointer != null) game.trackpadPointer.syncCursor();
                return true;
            }
        }
        return routeMotionEvent(view, event);
    }

    /** Above the controls, a pointer that is not on the picture. A captured mouse has no place on the screen. */
    private boolean besidePicture(View view, MotionEvent event) {
        if (view == null || game.streamView == null || !game.streamView.abovePad()
                || (game.inputCaptureProvider != null && game.inputCaptureProvider.eventHasRelativeMouseAxes(event))) return false;
        float x = event.getX() + GameNativeTouchSender.getStreamViewOffsetX(game, view);
        float y = event.getY() + GameNativeTouchSender.getStreamViewOffsetY(game, view);
        return x < 0 || y < 0 || x >= game.streamView.getWidth() || y >= game.streamView.getHeight();
    }

    /**
     * Android tells a mouse button's press apart from the touch: one that began beside the picture stays away from
     * the PC until every button is up. A press during a drag that began on the picture belongs to it.
     */
    private boolean pressedBesidePicture(View view, MotionEvent event) {
        if (event.getButtonState() == 0) pressedBeside = false;
        else if (event.getActionMasked() == MotionEvent.ACTION_BUTTON_PRESS && !mouseInput.holdsButton()
                && (event.getSource() & InputDevice.SOURCE_CLASS_POINTER) != 0 && besidePicture(view, event)) pressedBeside = true;
        return pressedBeside;
    }

    private void noteTouchArrivals(MotionEvent event, long received, long processingMs) {
        for (int i = 0; i < event.getHistorySize(); i++) touchArrivals.sample(event.getHistoricalEventTime(i));
        touchArrivals.sample(event.getEventTime());
        String line = touchArrivals.delivered(received, processingMs);
        if (line != null) {
            android.view.Display display = game.videoOutput != null ? game.videoOutput.getVideoDisplay() : null;
            LimeLog.info(display == null ? line : line + ", display at " + display.getRefreshRate() +
                    " Hz of " + display.getMode().getRefreshRate() + " Hz");
        }
    }

    void updateGameTouchProfile() {
        if (game.gameTouchControls == null || game.app == null || game.app.getRole() != NvApp.Role.STREAM ||
                game.app.isControlAction() || game.recoveryAppId == 0) return;
        String stableId = game.app.getControl() == NvApp.Control.NONE ? game.app.getStableId() : null;
        game.gameTouchControls.setProfile(com.limelight.binding.input.TouchLayout.savedKey(game,
                game.getIntent().getStringExtra(Game.EXTRA_PC_UUID), game.recoveryAppUuid, stableId, game.recoveryAppId));
    }

    void sendCustomMouse(int button, boolean down) {
        mouseInput.sendCustomMouse(button, down);
    }

    void setMouseNavigationButton(int keyCode, boolean down) {
        mouseInput.setNavigationButton(keyCode, down);
    }

    void sendCustomScroll(int vertical, int horizontal) {
        if (game.conn == null) return;
        if (vertical != 0) game.conn.sendMouseHighResScroll((short) vertical);
        if (horizontal != 0) game.conn.sendMouseHighResHScroll((short) horizontal);
    }

    void releaseMouseButtons() {
        mouseInput.releaseMouseButtons();
    }
}

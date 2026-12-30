package com.limelight;

import android.content.SharedPreferences;
import android.view.View;
import android.widget.FrameLayout;

import com.limelight.binding.input.HeldInputState;
import com.limelight.binding.input.pad.ModernController;
import com.limelight.binding.input.pad.PadNamedPresets;
import com.limelight.binding.input.pad.PadVisibility;
import com.limelight.nvstream.http.NvApp;

/**
 * On-screen modern controller creation, visibility policy, physical-controller auto-hide,
 * game-button editing coordination, and pointer touchpad wiring extracted from {@link Game}.
 */
final class GameOnscreenControls {
    private final Game game;
    private final int[] pointerMoveDelta = new int[2];
    private FrameLayout lower;
    private View backdrop;
    private float perMm;
    private final float[] boxes = new float[8];
    private NvApp profileApp;
    private String profileKey;

    GameOnscreenControls(Game game) {
        this.game = game;
    }

    // The on-screen controls' switch, Hide while a controller is connected, Desktop auto-hide (#294), and whether
    // one is here. They also step aside while the game buttons are moved: they lie above those buttons and would
    // take the drags.
    boolean onscreenControlsShown() {
        return settingsShowControls() && !movingGameButtons();
    }

    private boolean settingsShowControls() {
        return game.prefConfig != null && PadVisibility.shouldShow(
                game.prefConfig.onscreenController, game.prefConfig.oscAutoHideOnController, game.physicalControllerConnected,
                game.prefConfig.sendControllers, touchControlsWithPad() || controllerBringsLayout(),
                ModernController.isAutoHideDesktop(game), PadVisibility.isDesktopSession(game.app));
    }

    /** A connected controller has an on-screen layout of its own (#154 / nightjar#282): the player keeps touch beside that pad. */
    private boolean controllerBringsLayout() {
        return game.physicalControllerConnected
                && ModernController.controllerBringsLayout(game, game.controllerModels, gameProfileKey());
    }

    private String gameProfileKey() {
        if (game.app == null) return null;
        // Once for a game: the controls go on saving where they were read.
        if (profileApp != game.app) {
            profileApp = game.app;
            profileKey = PadNamedPresets.savedGameKey(game, game.getIntent().getStringExtra(Game.EXTRA_PC_UUID),
                    game.app.getAppUuid(), game.app.getStableId(), game.app.getAppId());
        }
        return profileKey;
    }

    /**
     * The connected controllers changed: the on-screen controls show the layout saved for one of them, if any, and
     * whether a controller hides them is decided again once one with its own layout came or went. Without such a
     * layout nothing else happens, so the controls show and hide exactly as before.
     */
    void setControllerModels(java.util.List<String[]> models) {
        boolean before = controllerBringsLayout();
        game.controllerModels = models;
        if (game.modernController != null) game.modernController.setControllers(models);
        if (controllerBringsLayout() != before) setPhysicalControllerConnected(game.physicalControllerConnected);
    }

    private boolean movingGameButtons() {
        return game.gameTouchControls != null && game.gameTouchControls.isEditing();
    }

    /**
     * The settings that deliberately use the touch controls together with a physical pad: Only L3/R3 supplements the
     * pad, and, in the one-player-each mode, the on-screen controls can be a player of their own beside it. A pad must
     * not hide them then.
     */
    private boolean touchControlsWithPad() {
        return game.prefConfig.onlyL3R3 || (game.prefConfig.onscreenOwnPlayer && game.prefConfig.multiController);
    }

    /** A physical controller came or went: the on-screen controls follow the Hide while a controller is connected setting. */
    void setPhysicalControllerConnected(boolean connected) {
        game.physicalControllerConnected = connected;
        if (game.prefConfig == null || !game.prefConfig.onscreenController || game.isFinishing()) return;
        if (!game.prefConfig.oscAutoHideOnController) {
            // Nothing hides, but a controller with a layout of its own brings the controls back over the picture.
            updatePlacement();
            return;
        }
        // An open editor is the player's work; it stays until Done or Cancel, even with a controller in hand.
        if (connected && game.modernController != null && game.modernController.isEditing()) return;
        // The settings decide, not a pad's arrival: Only L3/R3, the on-screen controls as their own player, and
        // Controllers Off all keep touch with a pad, and this is where their controls used to disappear.
        if (!game.onscreenControlsShown()) {
            game.hideOnscreenControllers();
        } else if (!game.isHidingOverlays && game.conn != null && game.conn.canSendInput()) {
            game.showOnscreenController();
        }
    }

    /**
     * Moving the game buttons started or ended: the on-screen controls leave while it lasts and come back after, if the
     * settings show them. An open editor of the modern controls stays either way; the controls show once it closes.
     */
    void onGameButtonsEditing() {
        if (game.prefConfig == null || !game.prefConfig.onscreenController || game.isFinishing()) return;
        if (movingGameButtons()) {
            game.hideOnscreenControllers();
        } else if (game.onscreenControlsShown() && !game.isHidingOverlays && game.conn != null && game.conn.canSendInput()) {
            game.showOnscreenController();
        }
        // Ending while the settings keep the controls away, as a pad in hand does, leaves them as they are: they went
        // when the moving began, and hiding them now would close their open editor and drop its draft.
    }

    /** Whether this stream shows controls that belong below the picture, before asking for the room. */
    boolean wantsLowerPad() {
        return settingsWantLowerPad() && !movingGameButtons();
    }

    private boolean settingsWantLowerPad() {
        return game.prefConfig.oscBelow && !game.prefConfig.onlyL3R3
                && game.externalPresentation == null && !SplitScreen.isSide(game.getIntent())
                && game.app != null && game.app.getRole() != NvApp.Role.REMOTE_MONITOR
                && (!game.connected || (game.conn != null && game.conn.canSendInput()))
                && settingsShowControls() && !controllerBringsLayout();
    }

    private float pixelsPerMm() {
        android.util.DisplayMetrics metrics = game.getResources().getDisplayMetrics();
        // Even the smallest 8 mm button gets a 48 dp touch target.
        return Math.max(metrics.xdpi / 25.4f, metrics.density * 6);
    }

    /**
     * The size to start with where the resolution follows the screen: the space above the controls. The saved
     * resolution stays, and a later turn or fold only scales the picture. When the controls leave, the stream asks
     * for its full size (GameVideoReconfigure.onControlsBelow).
     */
    int[] launchSize() {
        if (!game.nativeResolutionStream || game.adaptiveLayout == null || !wantsLowerPad() || controllerHidesThem()) return null;
        android.graphics.Point real = new android.graphics.Point();
        game.getWindowManager().getDefaultDisplay().getRealSize(real);
        // The panel can have more pixels than Android draws the app with.
        float pixels = (float) Math.max(game.prefConfig.width, game.prefConfig.height) / Math.max(1, Math.max(real.x, real.y));
        int[] size = new int[2];
        return game.adaptiveLayout.controlsBelowSize(pixelsPerMm(), pixels, size) ? size : null;
    }

    /** Before the stream has listed its controllers: one that is already connected will hide the controls. */
    private boolean controllerHidesThem() {
        return game.prefConfig.oscAutoHideOnController && !touchControlsWithPad()
                && com.limelight.binding.input.ControllerHandler.hasAttachedController(game);
    }

    /** The frame the controls are in while they are below the picture, else null. */
    View lowerPad() {
        return lower;
    }

    private static void raise(View view) {
        if (view != null) view.bringToFront();
    }

    /** Reuse the controller and editor in a frame confined to the pad, leaving the stream root
     * and all of its other overlays at window size. A turn inside the same mode only moves views. */
    void updatePlacement() {
        if (game.adaptiveLayout == null || game.prefConfig == null || game.streamView == null) return;
        game.videoOutput.reconfigure.onControlsBelow(settingsWantLowerPad());
        if (!game.prefConfig.oscBelow && lower == null) return;
        float mm = pixelsPerMm();
        boolean below = wantsLowerPad() && game.adaptiveLayout.controlsBelow(game.prefConfig.width, game.prefConfig.height, mm, boxes);
        boolean switchFrame = below != (lower != null) || (below && mm != perMm);
        if (game.modernController != null && game.modernController.isEditing() && switchFrame) {
            // Keep the draft with the editor that opened it. A smaller window must still fit Done.
            if (lower == null) return;
            switchFrame = false;
            if (!below) {
                backdrop.setVisibility(View.GONE);
                lower.setLayoutParams(new FrameLayout.LayoutParams(
                        FrameLayout.LayoutParams.MATCH_PARENT, FrameLayout.LayoutParams.MATCH_PARENT));
            }
        }
        FrameLayout root = (FrameLayout) game.streamView.getParent();
        boolean restore = false;
        if (switchFrame) {
            if (game.modernController != null) {
                restore = game.modernController.isShown();
                game.modernController.destroy();
                game.modernController = null;
            }
            if (lower != null) {
                root.removeView(lower);
                root.removeView(backdrop);
                lower = null;
                backdrop = null;
            }
            if (below) {
                perMm = mm;
                // Black directly above video. Game buttons stay visible and the gaps between
                // the pad's controls still deliver touches to the underlying touch surface.
                backdrop = new View(game);
                backdrop.setBackgroundColor(android.graphics.Color.BLACK);
                root.addView(backdrop, root.indexOfChild(game.streamView) + 1);
                lower = new FrameLayout(game);
                root.addView(lower);
            }
        }
        game.streamView.setAbovePad(below ? boxes : null);
        game.messages.setTopNotices(below ? root : null);
        if (below) {
            backdrop.setVisibility(View.VISIBLE);
            FrameLayout.LayoutParams lp = (FrameLayout.LayoutParams) lower.getLayoutParams();
            int left = Math.round(boxes[4]) - root.getPaddingLeft();
            int top = Math.round(boxes[5]) - root.getPaddingTop();
            int width = Math.round(boxes[6]), height = Math.round(boxes[7]);
            if (lp.width != width || lp.height != height || lp.leftMargin != left || lp.topMargin != top) {
                lp.gravity = android.view.Gravity.TOP | android.view.Gravity.LEFT;
                lp.width = width;
                lp.height = height;
                lp.leftMargin = left;
                lp.topMargin = top;
                lower.setLayoutParams(lp);
                backdrop.setLayoutParams(new FrameLayout.LayoutParams(lp));
            }
        }
        if (restore && onscreenControlsShown()) {
            ensureModernController();
            game.modernController.show();
        }
        if (switchFrame) {
            raise(game.micButton);
            raise(game.menuButton);
            raise(game.keyboardOverlay);
            raise(game.pcKeyboard);
            game.magnifier.raise();
        }
    }

    void hideOnscreenControllers() {
        if (game.modernController != null) {
            // Moving the game buttons puts the controls aside only for a while: an open editor of theirs is the
            // player's work and keeps its draft.
            if (!movingGameButtons()) game.modernController.finishEditing(false);
            if (game.modernController != null) game.modernController.hide();
        }
        updatePlacement();
        if (game.micButton != null) game.micButton.place();
        if (game.menuButton != null) game.menuButton.place();
        if (game.performanceOverlayScroll != null) game.performanceOverlayScroll.requestLayout();
    }

    // Creates the on-screen controller, or brings the existing one back.
    void showOnscreenController() {
        if (!game.onscreenControlsShown()) {
            game.hideOnscreenControllers();
            return;
        }
        updatePlacement();
        ensureModernController();
        // The stream may have turned while a pad kept the controls off the screen, so the switch brings this
        // orientation's layout back with the controls, as onConfigurationChanged would have.
        game.modernController.onOrientationChanged();
        game.modernController.show();
        game.magnifier.raise();
        // The controls came back: the microphone and menu buttons follow the top row again, as after hiding.
        game.touchInput.updateMicButton();
        game.touchInput.updateMenuButton();
    }

    /** Builds the on-screen controller without showing it, so its layout can be edited while a gamepad hides it. */
    private void ensureModernController() {
        if (game.modernController != null) return;
        String profile = gameProfileKey();
        String other = game.app == null ? null : com.limelight.binding.input.TouchLayout.otherKey(profile,
                game.getIntent().getStringExtra(Game.EXTRA_PC_UUID), game.app.getAppUuid(), game.app.getStableId(),
                game.app.getAppId());
        game.modernController = new ModernController(game,
                lower != null ? lower : (FrameLayout) game.streamView.getParent(), new HeldInputState.Sink() {
                    // The WASD stick: Windows virtual-key codes, sent like the PC keyboard's keys.
                    @Override public void key(int key, boolean down) { game.keyboardInput.sendOnScreenKey(key, down); }
                    @Override public void mouse(int button, boolean down) {
                        if (game.conn != null) game.touchInput.sendCustomMouse(button, down);
                    }
                    @Override public void gamepad(int buttons, short leftX, short leftY, short rightX, short rightY,
                                                  byte leftTrigger, byte rightTrigger) {
                        // The on-screen gamepad's report.
                        if (game.controllerHandler != null) game.controllerHandler.reportOscState(buttons,
                                leftX, leftY, rightX, rightY, leftTrigger, rightTrigger);
                    }
                }, game.prefConfig, profile, other, lower == null ? 0 : perMm);
        if (game.app != null && !game.app.isMicOnly() && !game.app.isControlAction()) {
            game.modernController.setGyroInput(game.controllerHandler, () ->
                    game.foreground && game.connected && game.grabbedInput && game.desktopWindowFocused
                            && game.hasWindowFocus() && !game.isFinishing() && !game.isDestroyed()
                            && !game.isHidingOverlays && game.streamMenu == null && !game.radialWheel.isOverlayVisible()
                            && !game.keyboardInput.isPcKeyboardVisible()
                            && !movingGameButtons() && game.prefConfig.onscreenController
                            && game.modernController.isShown() && !game.modernController.isEditing()
                            && game.conn != null && game.conn.canSendInput());
        }
        // The layout of a connected controller that has one, before anything listens for layout changes.
        game.modernController.setControllers(game.controllerModels);
        // The Steam Controller trackpads, on touchpad 0 of the on-screen gamepad.
        game.modernController.setTouchSink((type, pointer, x, y, pressure) -> {
            if (game.controllerHandler != null) game.controllerHandler.reportOscTouch(type, pointer, x, y, pressure);
        });
        // The pointer touchpad: the screen touchpad's host-pixel scaling, Trackpad speed, kept fraction and zoom.
        game.modernController.setPointerSink(new ModernController.PointerSink() {
            private int orientation;
            private float referenceX, referenceY;

            @Override public float legacyAimGain(boolean horizontal) {
                int width = game.streamView.getWidth(), height = game.streamView.getHeight();
                if (width <= 0 || height <= 0) return 1;
                // Fit can show a landscape picture in a portrait layout.
                int current = game.modernController.isLandscape() ? 1 : 2;
                if (orientation != current) {
                    SharedPreferences store = PadNamedPresets.store(game);
                    String key = "camera_reference_" + current + "_" + profile;
                    referenceX = store.getFloat(key + "_x", 0);
                    referenceY = store.getFloat(key + "_y", 0);
                    if (referenceX <= 0 || referenceY <= 0) {
                        if (game.prefConfig.width <= 0 || game.prefConfig.height <= 0
                                || game.prefConfig.trackpadSpeed <= 0) return 1;
                        float speed = game.prefConfig.trackpadSpeed / 100f;
                        referenceX = game.prefConfig.width * speed;
                        referenceY = game.prefConfig.height * speed;
                        DualScreen.saveSettings(store, game.getIntent(), editor ->
                                editor.putFloat(key + "_x", referenceX).putFloat(key + "_y", referenceY));
                    }
                    orientation = current;
                }
                // A fold, window resize or backup restore changes the size of one swipe.
                return horizontal ? referenceX / width : referenceY / height;
            }

            @Override public void aim(int dx, int dy) {
                if (game.conn == null) return;
                if (game.trackpadPointer != null) {
                    game.trackpadPointer.stopMomentum();
                    game.trackpadPointer.noteOtherPointer();
                }
                game.conn.sendMouseMove((short) Math.max(Short.MIN_VALUE, Math.min(Short.MAX_VALUE, dx)),
                        (short) Math.max(Short.MIN_VALUE, Math.min(Short.MAX_VALUE, dy)));
            }

            @Override public void move(int dx, int dy) {
                if (game.conn == null || game.streamView.getWidth() <= 0 || game.streamView.getHeight() <= 0) return;
                float zoom = game.trackpadPointer != null && game.trackpadPointer.isLocalCursor() ?
                        game.trackpadPointer.zoomScale() : 1;
                game.pointerMove.setViewport(game.prefConfig.width, game.prefConfig.height, game.streamView.getWidth(),
                        game.streamView.getHeight(), game.prefConfig.trackpadSpeed, zoom);
                if (!game.pointerMove.move(dx, dy, pointerMoveDelta)) return;
                // The same route as the screen touchpad: a local cursor, or the mouse's absolute position, needs
                // trackpadPointer's own bookkeeping, and a plain mouse move is its fallback.
                if (game.trackpadPointer != null) {
                    game.trackpadPointer.stopMomentum();
                    game.trackpadPointer.moveBy((short) pointerMoveDelta[0], (short) pointerMoveDelta[1]);
                } else {
                    game.conn.sendMouseMove((short) pointerMoveDelta[0], (short) pointerMoveDelta[1]);
                }
            }
            @Override public void button(int button, boolean down) {
                if (game.conn == null) return;
                if (down) game.conn.sendMouseButtonDown((byte) button);
                else game.conn.sendMouseButtonUp((byte) button);
            }
            @Override public void scroll(int vertical, int horizontal) {
                game.touchInput.sendCustomScroll(vertical, horizontal);
            }
        });
        game.modernController.setOnLayoutChanged(() -> {
            updatePlacement();
            if (game.modernController == null) return;
            if (game.micButton != null) game.micButton.place();
            if (game.menuButton != null) game.menuButton.place();
            // An editor opened while a gamepad kept the controls off brings them back only if it should; a layout
            // just saved for the connected controller brings them back.
            if (!onscreenControlsShown()) game.modernController.hide();
            else if (!game.modernController.isShown() && !game.modernController.isEditing() && !game.isHidingOverlays
                    && !game.isFinishing() && game.conn != null && game.conn.canSendInput()) game.showOnscreenController();
        });
        game.modernController.refreshLayout();
        // Editing may build the controls while a gamepad keeps them off the screen; the editor itself still shows.
        if (!onscreenControlsShown()) game.modernController.hide();
    }

    /** The on-screen controls exist, whether or not a gamepad is keeping them off the screen. */
    void ensureOnscreenControllers() {
        if (game.prefConfig == null) return;
        ensureModernController();
    }
}

/** Nightjar's stream dialog lifecycle and Control Center actions. */
package com.limelight;

import android.content.Context;
import android.os.Build;
import android.os.SystemClock;
import android.view.KeyEvent;
import android.view.View;
import android.widget.Toast;

import androidx.appcompat.app.AlertDialog;

import com.limelight.binding.video.MediaCodecDecoderRenderer;
import com.limelight.binding.video.PerformanceOverlay;
import com.limelight.nativeapi.NativeSession;
import com.limelight.nvstream.NvConnection;
import com.limelight.nvstream.http.ComputerDetails;
import com.limelight.nvstream.jni.MoonBridge;
import com.limelight.preferences.AppQuitOnLeave;
import com.limelight.ui.ActionSheet;
import com.limelight.ui.ControlCenterFavorites;
import com.limelight.ui.NavigationDialogBuilder;

import org.xmlpull.v1.XmlPullParserException;

import java.io.IOException;
import java.util.function.BooleanSupplier;

/** The stream menu and what it runs: sheet lifecycle, options, controller navigation, leaving or ending the session, and server commands; host-side actions delegate to {@link GameHostActions}. */
final class GameMenuActions {
    private final Game game;
    final GameHostActions hostActions;
    // Stream Doctor 2.0's card, opened by "Why did my stream stutter?".
    private final GameStreamDoctor doctor;

    GameMenuActions(Game game) {
        this.game = game;
        this.hostActions = new GameHostActions(game, this);
        this.doctor = new GameStreamDoctor(game, this, hostActions);
    }

    // The sectioned stream menu while it is open; streamMenu is its sheet or a dialog it opened.
    private com.limelight.ui.StreamMenu streamMenuSheet;
    // A settings picker replaces the dock's window. Only the last picker in a chain returns to the same page.
    private Runnable returnToMenu;
    // Where the Control Center was left, for as long as this stream runs: it reopens on that module and control.
    private final com.limelight.ui.StreamMenu.Session menuSession = new com.limelight.ui.StreamMenu.Session();
    // Whether the system keyboard was open as the stream menu opened.
    private boolean systemKeyboardAtMenu;
    // Whether the current streamMenu is a post-stream / termination prompt that must survive onPause().
    private boolean streamMenuTerminal;

    // A failed request may still have ended the session: the host can drop the stream before the
    // request fails, and the lost transport then takes up to its 10 s timeout to report. The
    // request has only failed once the stream is still connected after that.
    private static final long HOST_EXIT_CONFIRM_MS = 15000;
    private final Runnable hostExitFailed = () -> {
        if (!GameMenuActions.this.game.connected) return;
        if (GameMenuActions.this.game.hostActionInProgress) {
            confirmHostExitFailedLater();
            return;
        }
        GameMenuActions.this.game.hostExitRequested = false;
    };

    boolean isTerminalDialog() {
        return streamMenuTerminal;
    }

    private void setTerminalDialog(boolean terminal) {
        if (streamMenuTerminal == terminal) return;
        streamMenuTerminal = terminal;
        if (splitSide() != null) splitSide().split.terminalDialog(terminal);
    }

    void showStreamDialog(android.app.Dialog dialog) {
        showStreamDialog(dialog, false, null);
    }

    void showStreamDialog(android.app.Dialog dialog, Runnable onDismiss) {
        showStreamDialog(dialog, false, onDismiss);
    }

    void showTerminalDialog(android.app.Dialog dialog) {
        // The stream's last word: no reconnect screen comes over it once a held picture's time is up.
        game.streamRecovery.endHold();
        showStreamDialog(dialog, true, null);
    }

    private void showStreamDialog(android.app.Dialog dialog, boolean terminal, Runnable onDismiss) {
        if (game.streamMenu == dialog) {
            setTerminalDialog(terminal);
            return;
        }
        // On a split screen side it stands over the whole screen. One that says how the stream ended stays in its half.
        if (!terminal && splitSide() != null && !splitSide().splitStage.ready()) {
            // Callers reach for its buttons right after this.
            dialog.create();
            splitSide().splitStage.with(() -> {
                if (game.foreground && game.connected) showStreamDialog(dialog, false, onDismiss);
            });
            return;
        }
        game.usb.giveWay();
        game.keyboardInput.hidePcKeyboard();
        game.keyboardInput.hideKeyboardOverlay();
        game.radialWheel.dismiss(true);
        if (game.streamMenu == null) {
            game.restoreInputAfterMenu = game.grabbedInput;
        }
        // Under a Control Center the other side's player drives, this side's own player plays on.
        if (terminal || splitSide() == null || !splitSide().split.otherDrivesPanel()) game.touchInput.setInputGrabState(false);
        android.app.Dialog previous = game.streamMenu;
        game.streamMenuAction = null;
        if (terminal) returnToMenu = null;
        setTerminalDialog(terminal);
        game.streamMenu = dialog;
        game.suppressPipRefCount++;
        game.videoOutput.updatePipAutoEnter();
        if (previous != null) {
            previous.dismiss();
        }
        // The Control Center is over, whoever drove it: this side's own player answers.
        if (terminal && splitSide() != null) splitSide().split.panelClosed();
        int generation = game.foregroundGeneration;
        var pads = streamMenuSheet != null && streamMenuSheet.sheet() == dialog ? game.controllerHandler : null;
        // USB assignments may run on a worker. Refresh after the whole change, including the two arrivals.
        Runnable playersChanged = () -> game.bitrateHandler.post(this::refreshStreamMenu);
        if (pads != null) pads.addSlotTopologyListener(playersChanged);
        dialog.setOnDismissListener(ignored -> {
            if (pads != null) pads.removeSlotTopologyListener(playersChanged);
            if (onDismiss != null) {
                onDismiss.run();
            }
            boolean wasCurrent = game.streamMenu == dialog;
            if (streamMenuSheet != null && streamMenuSheet.sheet() == dialog) {
                streamMenuSheet = null;
            }
            if (game.streamConnection != null && game.streamConnection.moveWatchDialog == dialog) {
                game.streamConnection.destroyMoveWatch();
            }
            game.suppressPipRefCount--;
            boolean plays = game.foreground && game.connected && !game.isFinishing();
            if (wasCurrent) {
                Runnable resume = returnToMenu;
                returnToMenu = null;
                if (resume != null && plays && game.streamMenuAction == null && generation == game.foregroundGeneration
                        && !game.streamConnection.streamEnding() && (splitSide() == null || splitSide().splitStage.ready())) {
                    // Hand off directly, so the stream never takes input or enters PiP between these windows.
                    resume.run();
                    return;
                }
                game.streamMenu = null;
                setTerminalDialog(false);
            }
            game.videoOutput.updatePipAutoEnter();
            // The stream has the focus again before it runs what was chosen.
            if (splitSide() != null) splitSide().splitStage.leaveIfUnused();
            if (!wasCurrent) {
                return;
            }
            Runnable action = game.streamMenuAction;
            // What the choice opens is part of the same visit to the menu: its driver stays until that closed too.
            if (action == null || !plays) splitPanelClosed();
            game.streamMenuAction = null;
            if (plays) {
                game.lifecycle.rememberMenuInput();
                game.windowFocusActions.add(() -> {
                    game.lifecycle.restoreInput();
                    game.videoOutput.hideSystemUi(1000);
                    if (action != null) {
                        action.run();
                        splitPanelClosed();
                    }
                }, SystemClock.uptimeMillis());
                View decorView = game.getWindow().getDecorView();
                decorView.postDelayed(game.runWindowFocusActions, WindowFocusActionQueue.TIMEOUT_MS);
                if (game.hasWindowFocus()) {
                    decorView.post(game.runWindowFocusActions);
                }
            }
        });
        Runnable show = () -> {
            ActionSheet.keepSystemBarsHidden(dialog, game);
            com.limelight.ui.StreamGlass.show(dialog);
        };
        if (terminal && splitSide() != null) splitSide().splitStage.inHalf(show);
        else show.run();
        if (splitSide() != null) splitSide().split.watch(dialog);
    }

    /** This stream as a split screen side, or null when it has the screen to itself. */
    private GameSplitSide splitSide() {
        return game instanceof GameSplitSide ? (GameSplitSide) game : null;
    }

    // On a split screen side, the one Control Center is free again once nothing of it is open here.
    private void splitPanelClosed() {
        if (splitSide() != null && game.streamMenu == null) splitSide().split.panelClosed();
    }

    /** The stream's open menu or dialog, what the PC asks before the game can start, or the connecting screen; null for none. */
    android.app.Dialog openDialog() {
        if (game.streamMenu != null) return game.streamMenu;
        if (game.streamConnection != null && game.streamConnection.launchConfirmationDialog != null) {
            return game.streamConnection.launchConfirmationDialog;
        }
        return game.spinner == null ? null : game.spinner.dialog();
    }

    /** The Control Center, or a dialog of the stream's, is open here. */
    boolean streamDialogOpen() {
        return game.streamMenu != null && game.streamMenu.isShowing();
    }

    /** The connecting or reconnect screen stands over the stream. */
    boolean connectingShown() {
        return game.spinner != null && game.spinner.dialog().isShowing();
    }

    /** Opens the Control Center on {@code module}, as the other side's left it; false when this side cannot now. */
    boolean showStreamMenuOn(String module) {
        if (!game.foreground || !game.connected || game.streamMenu != null) return false;
        if (module != null) menuSession.openOn(module);
        showStreamMenu(true);
        return true;
    }

    /** Closes the Control Center, and what it opened, without choosing anything: it shows the other side now. */
    void closeStreamMenu() {
        if (returnToMenu != null || streamMenuOpen()) {
            returnToMenu = null;
            if (game.streamMenu != null) game.streamMenu.dismiss();
        }
    }

    /** The stream menu is open: its bitrate slider already shows an applied rate, and a toast would cover its ways out. */
    boolean streamMenuOpen() {
        return streamMenuSheet != null && streamMenuSheet.sheet().isShowing();
    }

    /** The open menu is on the page that says what is wrong with the stream. */
    boolean streamMenuShowsProblems() {
        return streamMenuOpen() && streamMenuSheet.showsProblems();
    }

    /**
     * The stream's bitrate for an open menu's slider: disabled while the PC has not said what it counts it as, usable
     * at the stream's number once it did (or the wait ended without it).
     */
    void showBitrate(int kbps, boolean usable) {
        if (streamMenuSheet != null) streamMenuSheet.showBitrate(kbps, usable);
    }

    /** A controller started, stopped or received the PC's answer while the editor was open. */
    void refreshBitrate() {
        if (streamMenuSheet != null) streamMenuSheet.refreshBitrate();
    }

    /** Applies client-side local stream volume (0..100%) on the active Android audio renderer. */
    void setLocalStreamVolume(int pct) {
        int clamped = Math.max(0, Math.min(100, pct));
        game.localStreamVolumePct = clamped;
        if (clamped > 0 && game.localStreamMuted) {
            game.localStreamMuted = false;
        }
        game.lifecycle.silenceControllerSpeaker();
        com.limelight.binding.audio.AndroidAudioRenderer audio = game.audioRenderer;
        if (audio != null) {
            audio.setLocalVolume(game.lifecycle.streamVolume());
            audio.setLocalMuted(game.localStreamMuted);
        }
    }

    /** Toggles client-side local stream mute without touching host-side volume. */
    void toggleLocalStreamMute() {
        game.localStreamMuted = !game.localStreamMuted;
        game.lifecycle.silenceControllerSpeaker();
        com.limelight.binding.audio.AndroidAudioRenderer audio = game.audioRenderer;
        if (audio != null) {
            audio.setLocalMuted(game.localStreamMuted);
        }
    }

    /** Captures the pure video surface into Pictures/Nightjar (Control Center is closed before capture). */
    void captureStreamScreenshot() {
        if (!game.foreground || !game.connected || game.isFinishing() || game.isDestroyed()) {
            return;
        }
        if (!StreamScreenshot.isSupported()) {
            game.messages.alert(R.string.stream_screenshot_failed, Toast.LENGTH_SHORT);
            return;
        }
        com.limelight.ui.StreamView renderView = game.renderView != null ? game.renderView : game.streamView;
        int viewW = renderView != null ? renderView.getWidth() : 0;
        int viewH = renderView != null ? renderView.getHeight() : 0;
        int[] size = StreamScreenshot.targetSize(game.streamWidth, game.streamHeight, viewW, viewH);
        if (size == null) {
            game.messages.alert(R.string.stream_screenshot_failed, Toast.LENGTH_SHORT);
            return;
        }
        android.view.Surface source = game.videoSurface;
        MediaCodecDecoderRenderer renderer = game.decoderRenderer;
        String appLabel = game.appName != null ? game.appName : (game.app != null ? game.app.getAppName() : null);
        int generation = game.foregroundGeneration;
        // The copy thread reads only volatile state. Activity and view queries stay here.
        BooleanSupplier current = () -> game.foreground && game.connected && generation == game.foregroundGeneration;
        game.magnifier.withoutLens(restoreLens -> {
            // Hiding the lens can take several frames. Never pair an old surface with a new stream.
            if (!current.getAsBoolean() || game.isFinishing() || game.isDestroyed()
                    || source != game.videoSurface || renderer != game.decoderRenderer) {
                restoreLens.run();
                return;
            }
            android.view.Surface fallback = renderView != null && renderView.getSurfaceView() != null
                    ? renderView.getSurfaceView().getHolder().getSurface() : null;
            android.view.Surface target = fallback != null && source != fallback && (source == null || !source.isValid())
                    ? fallback : source;
            StreamScreenshot.capture(game, target, renderer, size[0], size[1], appLabel, current,
                new StreamScreenshot.Callback() {
                    private boolean captured;

                    @Override public void onCaptured() {
                        captured = true;
                        restoreLens.run();
                    }

                    @Override public void onSaved(String filename) {
                        if (game.isFinishing() || game.isDestroyed()) return;
                        if (game.foreground && generation == game.foregroundGeneration) {
                            game.messages.alert(R.string.stream_screenshot_saved, Toast.LENGTH_SHORT);
                        } else {
                            Toast.makeText(game.getApplicationContext(),
                                    R.string.stream_screenshot_saved, Toast.LENGTH_SHORT).show();
                        }
                    }

                    @Override public void onFailed(String reason) {
                        // Saving can fail after the lens has already returned.
                        if (!captured) restoreLens.run();
                        if (game.isFinishing() || game.isDestroyed()) return;
                        if (game.foreground && generation == game.foregroundGeneration) {
                            game.messages.alert(R.string.stream_screenshot_failed, Toast.LENGTH_SHORT);
                        }
                    }
                });
        });
    }

    /** The controller quit combo: leaves the stream like the menu's Disconnect. */
    void leaveStreamFromController() {
        if (!game.foreground || game.isFinishing()) {
            return;
        }
        leaveStream();
    }

    // The user's shortcuts in the stream menu: kept with the app's other shortcuts, pressed on the PC once the
    // menu has closed and the stream has focus again.
    private final com.limelight.ui.StreamMenu.Shortcuts menuShortcuts = new com.limelight.ui.StreamMenu.Shortcuts() {
        @Override public java.util.List<com.limelight.binding.input.KeyboardShortcuts.Shortcut> saved() {
            return com.limelight.binding.input.KeyboardShortcuts.load(game);
        }

        @Override public void save(java.util.List<com.limelight.binding.input.KeyboardShortcuts.Shortcut> shortcuts) {
            com.limelight.binding.input.KeyboardShortcuts.save(game, shortcuts);
        }

        @Override public void send(com.limelight.binding.input.KeyboardShortcuts.Shortcut saved) {
            game.streamMenuAction = () -> game.keyboardInput.sendMenuShortcut(saved);
            if (streamMenuSheet != null) streamMenuSheet.sheet().dismiss();
        }

        @Override public void send(int[] keys) {
            game.streamMenuAction = () -> game.keyboardInput.sendMenuShortcut(keys);
            if (streamMenuSheet != null) streamMenuSheet.sheet().dismiss();
        }
    };

    void showStreamMenu(boolean byController) {
        showStreamMenu(byController, null);
    }

    /** The round button over the stream was tapped: the menu drops down from it, but on a phone. */
    void showStreamMenuFromButton() {
        showStreamMenu(false, null, game.menuButton);
    }

    private void showStreamMenu(boolean byController, com.limelight.ui.StreamMenu.Item shortcut) {
        showStreamMenu(byController, shortcut, null);
    }

    private void showStreamMenu(boolean byController, com.limelight.ui.StreamMenu.Item shortcut, View button) {
        if (game.streamRecovery.endHoldEarly()) return;
        // This side's controller plays on under a Control Center the other side drives: its menu buttons close it.
        if (byController && splitSide() != null && streamMenuOpen()) {
            closeStreamMenu();
            return;
        }
        if (!game.foreground || !game.connected || game.streamMenu != null) {
            return;
        }
        game.keyboardInput.cancelShortcutReleases();
        if (splitSide() != null && !splitSide().splitStage.ready()) {
            SplitStage stage = splitSide().splitStage;
            if (!stage.opening()) stage.with(() -> {
                showStreamMenu(byController, shortcut, button);
                // The stream ended while the screen opened.
                if (game.streamMenu == null && !stage.opening()) splitSide().split.panelStaysThere();
            });
            return;
        }
        game.restoreInputAfterMenu = game.grabbedInput;
        // The menu takes the system keyboard away for as long as it is open; its Keyboard tile then closes it.
        systemKeyboardAtMenu = game.keyboardInput.isSystemKeyboardVisible();
        // Whoever opens the menu knows how; the first-stream hint has done its job.
        game.overlays.dismissStreamMenuHint(true);
        // The audio switches show the host's state as it is now, so they appear once it answers.
        hostActions.resetHostAudio();
        hostActions.resetPrivacyCurtain();
        hostActions.resetSessionDisplays();
        hostActions.quickSuspend.forget();
        doctor.forgetProblems();
        streamMenuSheet = new com.limelight.ui.StreamMenu(game, this::streamMenuOptions, this::onStreamMenuItem,
                hostActions.nativeMenuController(), menuShortcuts, menuSession);
        if (shortcut != null) {
            com.limelight.ui.StreamMenu.Page page = com.limelight.ui.StreamMenu.pageOf(shortcut);
            if (page != null) streamMenuSheet.open(page);
            else streamMenuSheet.openQuality(shortcut);
        }
        streamMenuSheet.sheet().dropFrom(button);
        streamMenuSheet.sheet().setMenuCombo(com.limelight.nvstream.jni.NightjarInputJni.menuComboMask(
                game.prefConfig.gamepadMenuCombo, game.prefConfig.gamepadQuitCombo));
        showStreamDialog(streamMenuSheet.sheet());
        if (splitSide() != null) splitSide().split.panelOpened();
        if (byController) streamMenuSheet.sheet().focusFirstActionFromController();
        hostActions.refreshHostAudio();
        hostActions.refreshPrivacyCurtain();
        hostActions.refreshSessionDisplays();
        hostActions.quickSuspend.refresh();
        hostActions.frameGeneration.refresh();
        readOtherPcs();
        doctor.watchProblems();
    }

    // The stream's size or rate changed: a menu left open names the new ones in its header. UI thread.
    void refreshStreamMenu() {
        if (streamMenuSheet == null) return;
        if (game.streamDvr != null && game.streamDvr.isNotifyingTextOnly()) {
            streamMenuSheet.refreshDvr(game.streamDvr);
            return;
        }
        streamMenuSheet.refresh();
    }

    void onQuickSuspendControl(int requestId, int state, int reason, int suspendedCount, long suspendedSinceUnixMs) {
        if (game.isFinishing() || game.isDestroyed()) return;
        hostActions.quickSuspend.onControlState(requestId, state, reason, suspendedCount, suspendedSinceUnixMs);
    }

    /** The stream's connection ended: what the PC said counts for that one only. */
    void forgetPcStates() {
        returnToMenu = null;
        hostActions.quickSuspend.reset();
        hostActions.frameGeneration.reset();
    }

    boolean isQuickSuspendOfferedForAutoSuspend() {
        return hostActions.quickSuspend.offeredForAutoSuspend();
    }

    boolean isQuickSuspendPaused() {
        return hostActions.quickSuspend.pausedForAutoSuspend();
    }

    boolean suspendForSleep(Runnable onComplete, Runnable onRefused) {
        return hostActions.quickSuspend.suspendForSleep(onComplete, onRefused);
    }

    boolean resumeFromSleep() {
        return hostActions.quickSuspend.resumeFromSleep();
    }

    void onPartyAudioWire(byte[] payload) {
        if (game.isFinishing() || game.isDestroyed()) return;
        hostActions.onPartyAudioWire(payload);
    }

    // What the stream menu offers right now. Host features and permissions decide the rest.
    private com.limelight.ui.StreamMenu.Options streamMenuOptions() {
        com.limelight.ui.StreamMenu.Options options = new com.limelight.ui.StreamMenu.Options(game.app.getRole(), game.conn.getHostDetails());
        options.gameQuitTarget = game.conn.gameQuitTarget();
        options.disconnectQuits = asksToQuitOnLeave();
        options.appName = game.app.getAppName();
        options.cover = game.streamConnection.connectingCover();
        options.bitrateKbps = game.currentBitrate == 0 ? game.prefConfig.bitrate : game.currentBitrate;
        options.bitratePyroWave = game.decoderRenderer != null
                && (game.decoderRenderer.getActiveVideoFormat() & MoonBridge.VIDEO_FORMAT_MASK_PYROWAVE) != 0;
        options.bitrateLimitKbps = game.adaptation.bitrateLimitKbps();
        options.bitrateChange = game.adaptation::applyBitrateFromMenu;
        options.bitrateBusy = game.adaptation.bitrateBusy();
        options.bitrateRestore = game.adaptation::restoreLiveBitrate;
        options.startBitrateText = game.adaptation::startBitrateText;
        options.startBitrateKeep = game.adaptation::keepStartBitrate;
        options.bitrateWaiting = game.adaptation.bitrateWaiting();
        options.canSendInput = game.conn.canSendInput();
        options.nativeHostControl = game.conn.hasNativeHostControl();
        options.nativeRestorePc = game.conn.offersRestorePc();
        options.hostMenu = game.conn.hasNativeCouchMenu();
        options.usbForwarding = game.usb.listed();
        options.imageClipboard = game.conn.hasImageClipboard();
        options.sessionGuests = game.streamGuests != null && game.streamGuests.manages();
        options.microphoneOffered = game.conn.getMicrophoneStatus().canMute();
        options.microphoneMuted = game.conn.isMicrophoneMuted();
        options.audioHapticsAvailable = game.audioHapticsEngine != null;
        options.audioHapticsEnabled = game.audioHapticsEngine != null && game.audioHapticsEngine.getConfig().enabled;
        options.micInputSwitcherAvailable = options.microphoneOffered && game.conn != null;
        options.waveformHapticsAvailable = game.usbWaveformCompanion != null && game.controllerHandler != null;
        options.nightModeOffered = game.conn.offersHostAudio(com.limelight.nativeapi.NativeCapabilities.NIGHT_MODE);
        options.headphoneSurroundOffered = game.conn.offersHostAudio(com.limelight.nativeapi.NativeCapabilities.HEADPHONE_SURROUND);
        options.partyAudioOffered = com.limelight.ui.PartyAudioSheet.hostOffers(game.conn.getHostDetails());
        options.hostAudio = hostActions.hostAudio();
        options.hostAudioUnread = hostActions.hostAudioUnread();
        com.limelight.binding.audio.SpatialSound spatial = game.conn.spatialSound();
        if (spatial != null) {
            options.spatialSound = com.limelight.binding.audio.SpatialSound.text(game.getResources(),
                    spatial.state(options.hostAudio == null ? null
                            : options.hostAudio.get(com.limelight.nativeapi.NativeCapabilities.HEADPHONE_SURROUND)));
            options.spatialSoundByDevice = spatial.by() == com.limelight.binding.audio.SpatialSound.BY_DEVICE;
        }
        options.quickSuspendOffered = hostActions.quickSuspend.offered();
        options.quickSuspendPaused = hostActions.quickSuspend.paused();
        options.splitScreenOffered = game.app.getRole() == com.limelight.nvstream.http.NvApp.Role.STREAM && !DualScreen.isSecond(game.getIntent())
                && game.externalPresentation == null && splitScreenOffered(GameSplitSide.available(game));
        options.split = splitSide() != null && !splitSide().split.alone() ? splitSide().splitOptions() : null;
        options.micButtonAvailable = game.micButton != null;
        options.micButtonShown = game.micButton != null && game.prefConfig.micButton;
        options.menuButtonAvailable = game.menuButton != null;
        options.menuButtonShown = game.menuButton != null && game.prefConfig.floatingMenuButton;
        // The size the decoder was set up for or the host changed to, not the size asked for: the host may lower it
        // (4K to a host without 4K), choose it (native) or change it mid-stream.
        options.streamWidth = game.streamWidth;
        options.streamHeight = game.streamHeight;
        options.streamFps = game.streamFps;
        options.videoFormat = game.decoderRenderer == null ? 0 : game.decoderRenderer.getActiveVideoFormat();
        options.colorLutAvailable = game.decoderRenderer != null && game.decoderRenderer.canToggleColorLut();
        options.colorLutEnabled = game.decoderRenderer != null && game.decoderRenderer.isColorLutSessionEnabled();
        options.hdr = game.streamHdr;
        options.overlayShown = game.prefConfig.enablePerfOverlay;
        options.overlayMode = game.overlayMode;
        options.overlayPosition = game.overlayCorner.key;
        options.overlaySize = game.prefConfig.overlaySize;
        options.overlaySizeChange = game.overlays::setPerformanceOverlaySize;
        options.overlayOpacity = game.prefConfig.overlayOpacity;
        options.overlayOpacityChange = game.overlays::setPerformanceOverlayOpacity;
        options.overlayCustomize = () -> editSetting(game.overlays::showCustomizeHudDialog);
        options.localOutput = game.externalPresentation == null;
        options.mouseConnected = game.touchInput.hasExternalMouse();
        options.controllerMouseAvailable = game.controllerHandler != null && game.controllerHandler.hasControllers();
        options.controllerMouseOn = game.controllerHandler != null && game.controllerHandler.isMouseEmulationActive();
        if (game.controllerHandler != null && com.limelight.nvstream.jni.NightjarInputJni.playersAllowed(
                game.conn.canSendControllerInput() && game.prefConfig.sendControllers
                        && game.app.getRole() != com.limelight.nvstream.http.NvApp.Role.REMOTE_MONITOR
                        && !game.app.isMicOnly() && !game.app.isSpeakersOnly(),
                game.prefConfig.multiController, game.streamRecovery.joinedRunning(), game.controllersOnly())) {
            options.players = game.controllerHandler.players();
        }
        options.cursorVisible = game.cursorVisible;
        options.coverAvailable = game.coverControls != null && game.coverControls.offered();
        options.coverEnabled = options.coverAvailable && game.coverControls.enabled();
        options.onscreenControls = game.prefConfig.onscreenController;
        options.controlsBelow = game.prefConfig.oscBelow;
        boolean isTv = (game.getResources().getConfiguration().uiMode
                & android.content.res.Configuration.UI_MODE_TYPE_MASK)
                == android.content.res.Configuration.UI_MODE_TYPE_TELEVISION;
        options.systemKeys = !isTv && !game.controllersOnly() && game.keyboardInput.hasHardwareKeyboard() ? game.sendsSystemKeys() : null;
        if (!isTv && options.onscreenControls && game.onscreenControlsShown()
                && game.onscreenControls.lowerPad() == null
                && com.limelight.binding.input.pad.PadNamedPresets.hasAny(game)) {
            options.activePadPresetName = game.modernController != null
                    ? game.modernController.activePresetName() : null;
            options.padPresetSwitch = () -> editSetting(game.touchInput::showTouchPresetSwitcherDialog);
        }
        options.gameControls = game.gameTouchControls != null;
        options.keyboardKeysShown = game.keyboardInput.isKeyboardOverlayVisible();
        options.scalingAvailable = game.videoOutput.canScaleLive();
        options.deviceFrameGeneration = splitSide() == null;
        options.deviceFrameGenerationChoice = game.prefConfig.frameGeneration;
        options.picturePositionAvailable = game.safeArea.applies();
        options.flipAvailable = game.safeArea.canFlip();
        options.zoomEnabled = game.desktopGestures != null && game.desktopGestures.enabled();
        options.magnifierOpen = game.magnifier.isOpen();
        options.zoomed = game.desktopGestures != null && game.desktopGestures.viewport().isTransformed();
        options.pictureInPicture = game.videoOutput.canEnterPictureInPicture();
        options.externalDisplays = game.videoOutput.hasPresentationDisplays();
        options.automaticQuality = game.adaptation.showsAdaptiveQuality();
        options.automaticBitrateOn = game.adaptation.automaticBitrateOn();
        options.keepBitrateOn = game.adaptation.keepBitrateShown();
        options.bitrateModeChange = game.adaptation::chooseLiveBitrate;
        options.rateChange = game.rateChanges != null;
        options.frameRateAutomatic = game.adaptiveQuality != null;
        options.rateChangeBitrate = game.rateChanges != null && game.prefConfig.rateChangeBitrate;
        options.webUiAddress = hostActions.hostWebUiUrl() != null;
        options.connection = connectionInfo();
        // What the PC said about this launch and how busy its encoder is, in the words the toast and overlay use.
        options.launchNotice = com.limelight.nvstream.http.LaunchWarning.text(
                game.conn.getLaunchWarningCode(), game.conn.getLaunchWarningMessage(),
                game.getString(R.string.launch_warning_virtual_display_unavailable),
                game.getString(R.string.launch_warning_virtual_display_disabled_by_client),
                game.getString(R.string.launch_warning_split_controllers));
        options.problems = doctor.problemsText();
        options.problemsReconnect = doctor.reconnectHelps();
        options.pictureGone = doctor.pictureGone();
        options.health = doctor.health();
        options.colours = doctor.colours();
        options.colourPress = doctor::press;
        options.encoderLoad = game.overlays.encoderLoad();
        options.dvr = game.streamDvr;
        options.callPaused = game.callNotice.paused();
        options.keepPlayingOffered = game.callNotice.canKeep();
        options.hostUpdateVersion = com.limelight.computers.HostMenu.streamUpdateOffer(game.conn.getHostDetails());
        options.privacyCurtainOffered = hostActions.offersPrivacyCurtain();
        options.privacyCurtainStatus = hostActions.privacyCurtainStatus();
        options.privacyCurtainUnread = hostActions.privacyCurtainUnread();
        options.privacyCurtainBusy = hostActions.privacyCurtainBusy();
        boolean mediaStream = game.app.getRole() != com.limelight.nvstream.http.NvApp.Role.INPUT_ONLY;
        if (mediaStream && game.audioRenderer != null) {
            options.streamVolumePct = game.localStreamVolumePct;
            options.streamAudioMuted = game.localStreamMuted;
            options.streamVolumeSupported = game.audioRenderer.supportsLocalGain();
            options.streamVolumeChange = this::setLocalStreamVolume;
            options.streamMuteAvailable = true;
        }
        options.frameGeneration = hostActions.frameGeneration;
        if (hostActions.offersMonitorSwitch()) {
            options.monitorDisplays = hostActions.sessionDisplays();
        }
        options.screenshotAvailable = mediaStream && StreamScreenshot.isSupported();
        // Open feature-gated Control Center cards strictly from HostCapabilities.
        java.util.Set<String> gates = new java.util.HashSet<>();
        if (options.dvr != null) gates.add("stream_dvr");
        if (options.partyAudioOffered) gates.add("party_audio");
        if (options.quickSuspendOffered) gates.add("quick_suspend");
        if (!gates.isEmpty()) options.gates = gates;
        return options;
    }

    // What the native page says about the stream; values the stream already holds, nothing read from the network.
    private com.limelight.console.ConnectionInfo connectionInfo() {
        if (game.decoderRenderer == null || game.prefConfig == null) return null;
        ComputerDetails details = game.conn.getHostDetails();
        return new com.limelight.console.ConnectionInfo(details.name, game.decoderRenderer.getActiveVideoFormat(),
                game.streamWidth, game.streamHeight, game.streamFps, game.currentBitrate == 0 ? game.prefConfig.bitrate : game.currentBitrate,
                game.wifiDiagnostics != null ? game.wifiDiagnostics.latest() : null,
                com.limelight.console.ConnectionInfo.rttMs(MoonBridge.getEstimatedRttInfo()));
    }

    private void onStreamMenuItem(com.limelight.ui.StreamMenu.Item item) {
        if (switchInPlace(item)) return;
        Runnable action = menuAction(item);
        if (item.editsSetting()) {
            if (action != null) editSetting(action);
            return;
        }
        // Actions that need the stream (keyboard, screenshot, leaving) wait for its window to have focus.
        game.streamMenuAction = action;
        if (streamMenuSheet != null) streamMenuSheet.sheet().dismiss();
    }

    private void editSetting(Runnable action) {
        com.limelight.ui.StreamMenu menu = streamMenuSheet;
        if (menu == null || !menu.sheet().isShowing()) return;
        Runnable refresh = menu.returnToSetting();
        action.run();
        if (game.streamMenu == menu.sheet()) {
            refresh.run();
        } else if (game.streamMenu != null && !streamMenuTerminal) {
            returnToMenu = () -> {
                streamMenuSheet = menu;
                refresh.run();
                showStreamDialog(menu.sheet());
                doctor.watchProblems();
            };
        }
    }

    /** The quick toggles change in place and leave the menu open; false for every other item. */
    private boolean switchInPlace(com.limelight.ui.StreamMenu.Item item) {
        switch (item) {
            case SYSTEM_KEYS: game.lifecycle.toggleSystemKeys(); return true;
            case OVERLAY: game.overlays.togglePerformanceOverlay(); return true;
            case COLOR_LUT: if (game.decoderRenderer != null) game.decoderRenderer.toggleColorLutSession(); return true;
            case MICROPHONE: hostActions.toggleMicrophoneMute(); return true;
            case NIGHT_MODE: hostActions.toggleHostAudio(com.limelight.nativeapi.NativeCapabilities.NIGHT_MODE); return true;
            case HEADPHONE_SURROUND: hostActions.toggleHostAudio(com.limelight.nativeapi.NativeCapabilities.HEADPHONE_SURROUND); return true;
            case PRIVACY_CURTAIN: hostActions.cyclePrivacyCurtain(); return true;
            case STREAM_MUTE: toggleLocalStreamMute(); return true;
            default: return false;
        }
    }

    /** What a menu or wheel item does, or null for one with nothing to do. */
    private Runnable menuAction(com.limelight.ui.StreamMenu.Item item) {
        Runnable action = null;
        ComputerDetails details = game.conn.getHostDetails();
        switch (item) {
            case FIRST_ROW:
                return () -> showStreamDialog(ControlCenterFavorites.create(streamMenuSheet.sheet().getContext(), game));
            case PC_KEYBOARD: {
                boolean open = systemKeyboardAtMenu;
                action = () -> game.keyboardInput.togglePcKeyboard(open);
                break;
            }
            case KEYBOARD: {
                boolean open = systemKeyboardAtMenu;
                action = () -> game.keyboardInput.toggleKeyboard(open);
                break;
            }
            case TOUCH_MODE: action = game.touchInput::showTouchModeDialog; break;
            case MOUSE_CURSOR: action = game.touchInput::toggleCursorVisibility; break;
            case CONTROLLER_MOUSE: action = () -> { if (game.controllerHandler != null) game.controllerHandler.toggleMouseEmulationFromMenu(); }; break;
            case COVER_CONTROLS: action = () -> {
                if (game.coverControls != null) game.coverControls.toggle();
            }; break;
            case CONTROLS_BELOW: action = () -> {
                game.prefConfig.oscBelow = !game.prefConfig.oscBelow;
                DualScreen.saveSettings(game, editor -> editor.putBoolean(
                        com.limelight.preferences.PreferenceConfiguration.OSC_BELOW_PREF_STRING, game.prefConfig.oscBelow));
                game.onscreenControls.updatePlacement();
            }; break;
            case ONSCREEN_CONTROLS: action = () -> game.touchInput.setOnscreenControlsEnabled(!game.prefConfig.onscreenController); break;
            case CONTROLS_LAYOUT: action = game.touchInput::showControllerLayoutDialog; break;
            case MIC_BUTTON: action = () -> game.touchInput.setMicButtonShown(!game.prefConfig.micButton); break;
            case MENU_BUTTON: action = () -> game.touchInput.setMenuButtonShown(!game.prefConfig.floatingMenuButton); break;
            case GAME_CONTROLS: action = game.gameTouchControls == null ? null : game.gameTouchControls::showMenu; break;
            case KEYBOARD_KEYS: action = game.keyboardInput::toggleKeyboardOverlay; break;
            case VIDEO_SCALING: action = game.videoOutput::showVideoScalingDialog; break;
            case DEVICE_FRAME_GENERATION: action = game.deviceFrameGeneration::showMethodDialog; break;
            case FRAME_GENERATION: action = game.deviceFrameGeneration::showUnifiedDialog; break;
            case PICTURE_POSITION: action = () -> showStreamDialog(game.safeArea.createPositionDialog()); break;
            case FLIP_SCREEN: action = () -> game.safeArea.flip(game.externalPresentation != null); break;
            case MAGNIFIER: action = game.magnifier::toggle; break;
            case ZOOM: action = game.videoOutput::showDesktopZoomMenu; break;
            case PICTURE_IN_PICTURE: action = game.videoOutput::enterPictureInPictureNow; break;
            case VIDEO_OUTPUT: action = game.videoOutput::showVideoOutputDialog; break;
            case BITRATE: action = game.adaptation::showBitrateDialog; break;
            case RATE_CHANGE: action = game.adaptation::showRateChangeDialog; break;
            case GAME_FRAME_RATE: action = hostActions.frameGeneration::chooseBase; break;
            case AUTOMATIC_QUALITY: action = game.adaptation::showAdaptiveQualityDialog; break;
            case SERVER_COMMANDS: action = () -> showServerCommands(details); break;
            case CLIPBOARD_SEND: action = () -> transferClipboard(true); break;
            case CLIPBOARD_RECEIVE: action = () -> transferClipboard(false); break;
            case USB_DEVICES: action = game.usb::showDevices; break;
            case CONTROLLER_SETTINGS: action = hostActions::showControllerSettings; break;
            case GUESTS: action = () -> { if (game.streamGuests != null) game.streamGuests.showGuests(); }; break;
            case FILES: action = hostActions::showFiles; break;
            case HOST_WEB_UI: action = hostActions::showHostWebUi; break;
            case HOST_STATUS: action = hostActions::refreshHostStatus; break;
            case HOST_MENU: action = hostActions::openHostMenu; break;
            case UPDATE_HOST: action = this::confirmUpdateHost; break;
            case SWITCH_DISPLAY: action = hostActions::showSwitchDisplayPicker; break;
            case SCREENSHOT: action = this::captureStreamScreenshot; break;
            case SPLIT_SCREEN: action = this::showSplitScreen; break;
            case SPLIT_SELECTOR: action = () -> { if (splitSide() != null) splitSide().split.setSelector(true); }; break;
            case SPLIT_LAYOUT: action = () -> { if (splitSide() != null) splitSide().split.setLayout(splitSide().otherLayout()); }; break;
            case SPLIT_OUTPUT: action = () -> { if (splitSide() != null) splitSide().pickSoundOutput(); }; break;
            case SPLIT_MICROPHONE: action = hostActions::showMicInput; break;
            case KEEP_PLAYING: action = game.lifecycle::keepPlayingDuringCall; break;
            case SUSPEND_GAME:
            case RESUME_GAME: action = () -> hostActions.quickSuspend.choose(item); break;
            case SAVE_CLIP:
            case RECORD: action = () -> { if (game.streamDvr != null) game.streamDvr.choose(item); }; break;
            case PARTY_MIX: action = hostActions::showPartyAudio; break;
            case AUDIO_HAPTICS: action = hostActions::showAudioHaptics; break;
            case MIC_INPUT_DEVICE: action = hostActions::showMicInput; break;
            case WAVEFORM_HAPTICS: action = hostActions::showWaveformHaptics; break;
            case RECONNECT: action = game.streamRecovery::reconnectStream; break;
            case DISCONNECT: action = this::disconnectFromMenu; break;
            case CONFIRM_DISCONNECT: action = this::confirmDisconnect; break;
            case QUIT_GAME: action = this::confirmQuitApp; break;
            case END_HOST_SESSION: action = this::confirmEndHostSession; break;
            case CLOSE_GAME: action = this::confirmCloseGame; break;
            case END_SESSION: action = this::endRemoteSession; break;
            case OVERLAY_OFF: action = game.overlays::hidePerformanceOverlay; break;
            case OVERLAY_TOP_LEFT: action = () -> game.overlays.setPerformanceOverlayPosition(com.limelight.ui.OverlayPlacement.Corner.TOP_LEFT); break;
            case OVERLAY_TOP_RIGHT: action = () -> game.overlays.setPerformanceOverlayPosition(com.limelight.ui.OverlayPlacement.Corner.TOP_RIGHT); break;
            case OVERLAY_BOTTOM_LEFT: action = () -> game.overlays.setPerformanceOverlayPosition(com.limelight.ui.OverlayPlacement.Corner.BOTTOM_LEFT); break;
            case OVERLAY_BOTTOM_RIGHT: action = () -> game.overlays.setPerformanceOverlayPosition(com.limelight.ui.OverlayPlacement.Corner.BOTTOM_RIGHT); break;
            case OVERLAY_MICRO: action = () -> game.overlays.showPerformanceOverlay(PerformanceOverlay.MODE_MICRO); break;
            case OVERLAY_COMPACT: action = () -> game.overlays.showPerformanceOverlay(PerformanceOverlay.MODE_COMPACT); break;
            case OVERLAY_STATISTICS: action = () -> game.overlays.showPerformanceOverlay(PerformanceOverlay.MODE_STATISTICS); break;
            case OVERLAY_DEBUG: action = () -> game.overlays.showPerformanceOverlay(PerformanceOverlay.MODE_DEBUG); break;
            case OVERLAY_COPY: action = game.overlays::copyPerformanceStats; break;
            case STREAM_DIAGNOSTICS: action = game.overlays::showStreamDiagnostics; break;
            case STREAM_HEALTH: action = doctor::show; break;
            case LATENCY_TEST: action = hostActions::runLatencyTest; break;
            case PROBLEM_REPORT:
                action = () -> {
                    com.limelight.utils.ProblemReport.setStreamDiagnostics(game.overlays.buildStreamDiagnosticsText());
                    com.limelight.utils.ProblemReport.show(game);
                };
                break;
            default: break;
        }
        return action;
    }

    /** Says which tiles of the Hold Start wheel the stream offers, as it is at this call. */
    java.util.function.Predicate<String> offeredWheelTiles() {
        com.limelight.ui.StreamMenu.Options options = streamMenuOptions();
        return id -> com.limelight.ui.StreamMenu.offeredTile(game, options, id) != null;
    }

    /** Runs a Control Center tile from the Hold Start wheel: a page opens in the menu, the rest happens at once. */
    void runWheelTile(String id) {
        runMenuShortcut(com.limelight.ui.StreamMenu.offeredTile(game, streamMenuOptions(), id));
    }

    /** Both the built-in wheel and saved tiles dispatch through the menu's handlers. */
    void runMenuShortcut(com.limelight.ui.StreamMenu.Item item) {
        if (item == null || !game.connected || !game.foreground || game.streamMenu != null) return;
        if (com.limelight.ui.StreamMenu.pageOf(item) != null || item == com.limelight.ui.StreamMenu.Item.BITRATE
                || item == com.limelight.ui.StreamMenu.Item.RATE_CHANGE) {
            showStreamMenu(true, item);
            return;
        }
        if (switchInPlace(item)) return;
        systemKeyboardAtMenu = game.keyboardInput.isSystemKeyboardVisible();
        Runnable action = menuAction(item);
        if (action != null) action.run();
    }

    /** The countdown of Quit game on the Hold Start wheel ran out, which was the question. */
    void quitGameFromWheel() {
        if (offeredWheelTiles().test("quit_game")) quitStreamApp();
    }

    /**
     * A USB-driver controller produces no Android key events, so its D-pad, A and B reach the open
     * stream menu or dialog from here: B goes back, A chooses, the D-pad moves the focus.
     */
    void steerStreamMenu(int keyCode) {
        android.app.Dialog dialog = openDialog();
        if (dialog == null || !dialog.isShowing() || dialog.getWindow() == null) return;
        if (keyCode == KeyEvent.KEYCODE_BUTTON_B) {
            dialog.onBackPressed();
            return;
        }
        if (keyCode == KeyEvent.KEYCODE_BUTTON_L2 || keyCode == KeyEvent.KEYCODE_BUTTON_R2
                || keyCode == KeyEvent.KEYCODE_BUTTON_MODE) {
            long now = SystemClock.uptimeMillis();
            KeyEvent down = new KeyEvent(now, now, KeyEvent.ACTION_DOWN, keyCode, 0);
            dialog.dispatchKeyEvent(down);
            dialog.dispatchKeyEvent(KeyEvent.changeAction(down, KeyEvent.ACTION_UP));
            return;
        }
        // Y, X, LB and RB run the tiles that show them, wherever the focus is.
        if (streamMenuSheet != null && dialog == streamMenuSheet.sheet()) {
            if (streamMenuSheet.hotkey(keyCode)) return;
        }
        if (keyCode == KeyEvent.KEYCODE_BUTTON_X || keyCode == KeyEvent.KEYCODE_BUTTON_Y ||
                keyCode == KeyEvent.KEYCODE_BUTTON_L1 || keyCode == KeyEvent.KEYCODE_BUTTON_R1) return;
        View decor = dialog.getWindow().getDecorView();
        View focused = decor.findFocus();
        if (focused == null) {
            if (keyCode == KeyEvent.KEYCODE_DPAD_CENTER
                    && game.spinner != null && dialog == game.spinner.dialog()) {
                View show = dialog.findViewById(R.id.conn_show_screen);
                if (show != null && show.getVisibility() == View.VISIBLE && show.isEnabled()) {
                    long now = SystemClock.uptimeMillis();
                    KeyEvent down = new KeyEvent(now, now, KeyEvent.ACTION_DOWN, keyCode, 0);
                    dialog.dispatchKeyEvent(down);
                    dialog.dispatchKeyEvent(KeyEvent.changeAction(down, KeyEvent.ACTION_UP));
                    return;
                }
            }
            // After touch nothing has focus: the first press shows it, as a D-pad would, and chooses nothing.
            decor.requestFocusFromTouch();
            if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.O) decor.restoreDefaultFocus();
            return;
        }
        if (keyCode == KeyEvent.KEYCODE_DPAD_CENTER && focused.isClickable() && !(focused instanceof android.widget.AdapterView)) {
            focused.performClick();
            return;
        }
        long now = SystemClock.uptimeMillis();
        KeyEvent down = new KeyEvent(now, now, KeyEvent.ACTION_DOWN, keyCode, 0);
        // Lists and buttons handle their own keys; plain rows need the focus search the window would do.
        boolean handled = dialog.dispatchKeyEvent(down);
        dialog.dispatchKeyEvent(KeyEvent.changeAction(down, KeyEvent.ACTION_UP));
        if (handled) return;
        View next = null;
        switch (keyCode) {
            case KeyEvent.KEYCODE_DPAD_UP: next = focused.focusSearch(View.FOCUS_UP); break;
            case KeyEvent.KEYCODE_DPAD_DOWN: next = focused.focusSearch(View.FOCUS_DOWN); break;
            case KeyEvent.KEYCODE_DPAD_LEFT: next = focused.focusSearch(View.FOCUS_LEFT); break;
            case KeyEvent.KEYCODE_DPAD_RIGHT: next = focused.focusSearch(View.FOCUS_RIGHT); break;
            default: break;
        }
        if (next != null) next.requestFocus();
    }

    void showMicrophoneNotice() { hostActions.showMicrophoneNotice(); }

    String wifiText(long stallPeriodMs) { return hostActions.wifiText(stallPeriodMs); }

    void transferClipboard(boolean send) { hostActions.transferClipboard(send); }

    private void transferClipboardImage(boolean send) { hostActions.transferClipboardImage(send); }

    private void confirmQuitApp() {
        confirmHostExit(R.string.stream_quit_game, R.string.stream_quit_game_confirm, this::quitStreamApp);
    }

    private void confirmCloseGame() {
        confirmHostExit(R.string.stream_close_game, R.string.stream_close_game_confirm, this::quitStreamApp);
    }

    private void confirmEndHostSession() {
        confirmHostExit(R.string.stream_end_session, leavesDesktop() ? R.string.stream_end_session_desktop_confirm
                : R.string.stream_end_session_confirm, this::endHostSession);
    }

    private void confirmUpdateHost() {
        if (game.conn == null || game.conn.getHostDetails() == null) return;
        ComputerDetails details = game.conn.getHostDetails();
        String version = com.limelight.computers.HostMenu.streamUpdateOffer(details);
        if (version == null) {
            game.messages.alert(R.string.host_update_none, Toast.LENGTH_LONG);
            return;
        }
        AlertDialog dialog = new NavigationDialogBuilder(game).startOnCancel()
                .setTitle(game.getString(R.string.host_update_title, details.displayName(), version))
                .setMessage(game.getString(R.string.host_update_stream_confirm, version))
                .setNegativeButton(android.R.string.cancel, null)
                .setPositiveButton(R.string.host_update_action, (prompt, which) ->
                        game.streamMenuAction = () -> installHostUpdate(details, version))
                .create();
        showStreamDialog(dialog);
    }

    /** Triggers POST /update/install on the streaming host and leaves the stream cleanly. */
    private void installHostUpdate(ComputerDetails details, String version) {
        if (game.hostActionInProgress || !game.foreground || !game.connected || game.conn == null) return;
        com.limelight.nativeapi.NativeApiClient client = game.conn.nativeApiClient();
        if (client == null) {
            game.messages.alert(R.string.host_update_failed, Toast.LENGTH_LONG);
            return;
        }
        int generation = game.foregroundGeneration;
        final Object actionToken = GameAdaptation.beginHostAction(game);
        Context app = game.getApplicationContext();
        game.hostExitRequested = true;
        new Thread(() -> {
            try {
                com.limelight.nativeapi.NativePcPower.Update update = client.installHostUpdate();
                if (update.offered() == null && !update.inProgress) {
                    game.runOnUiThread(() -> {
                        game.bitrateHandler.removeCallbacks(hostExitFailed);
                        game.hostExitRequested = false;
                        if (game.foreground && generation == game.foregroundGeneration
                                && game.connected && !game.isFinishing()) {
                            game.messages.alert(R.string.host_update_none, Toast.LENGTH_LONG);
                        } else {
                            Toast.makeText(app, R.string.host_update_none, Toast.LENGTH_LONG).show();
                        }
                    });
                    return;
                }
                com.limelight.console.HostFeed.noteStreamEnded(details.uuid);
                String targetVersion = update.offered() != null ? update.offered() : version;
                String toast = update.waitingFor != null && !update.waitingFor.isEmpty()
                        ? app.getString(R.string.host_update_waiting, update.waitingFor)
                        : app.getString(R.string.host_update_started, targetVersion);
                game.runOnUiThread(() -> {
                    Toast.makeText(app, toast, Toast.LENGTH_LONG).show();
                    game.finish();
                });
            } catch (com.limelight.nativeapi.NativeApiException | RuntimeException e) {
                game.runOnUiThread(this::confirmHostExitFailedLater);
                game.adaptation.showHostActionError(e, generation);
            } finally {
                GameAdaptation.endHostAction(game, actionToken);
            }
        }, "Stream host update").start();
    }

    // A controller button in the stream menu that runs Disconnect asks first, as the ways out that end the game do:
    // a stray press must not end the stream.
    private void disconnectFromMenu() {
        // Re-evaluate the live policy after the animation, even if the rendered
        // row belonged to a menu opened before a connection change.
        if (asksToQuitOnLeave()) confirmDisconnect();
        else leaveStream();
    }

    private void confirmDisconnect() {
        if (asksToQuitOnLeave()) {
            confirmHostExit(R.string.stream_leave_and_quit, R.string.stream_leave_and_quit_confirm, this::leaveStream);
            return;
        }
        showStreamDialog(new NavigationDialogBuilder(game).startOnCancel().setTitle(R.string.stream_disconnect)
                .setMessage(leavesDesktop() ? R.string.stream_programs_keep_running : R.string.stream_disconnect_confirm).setNegativeButton(android.R.string.cancel, null)
                .setPositiveButton(R.string.stream_disconnect, (prompt, which) -> game.streamMenuAction = this::disconnectFromMenu).create());
    }

    private void confirmHostExit(int title, int message, Runnable exit) {
        NvConnection shown = game.conn;
        showStreamDialog(hostExitDialog(game, title, message, () -> game.streamMenuAction = () -> {
            if (game.conn == shown) exit.run();
        }));
    }

    /**
     * The confirm for an action that ends the session or the game on the PC: the red of Home's confirms, not the moon (an
     * error-coloured label on the moon was unreadable).
     */
    static AlertDialog hostExitDialog(Context context, int title, int message, Runnable onConfirm) {
        AlertDialog dialog = new NavigationDialogBuilder(context).startOnCancel().setTitle(title)
                .setMessage(message).setNegativeButton(android.R.string.cancel, null)
                .setPositiveButton(title, (prompt, which) -> onConfirm.run()).create();
        com.limelight.utils.UiHelper.markDestructive(dialog);
        return dialog;
    }

    /** Closes the game on the PC (the native Close game, or Quit app on a host without the API) and leaves. */
    private void quitStreamApp() {
        runHostExit("Quit stream app", NvConnection::closeGame);
    }

    /** Ends the stream session on the PC and leaves; the game keeps running. */
    private void endHostSession() {
        runHostExit("End host session", connection -> connection.nativeSessionAction(NativeSession.ActionId.END));
    }

    private interface HostExit {
        void run(NvConnection connection) throws IOException, XmlPullParserException;
    }

    private void runHostExit(String threadName, HostExit exit) {
        NvConnection connection = game.conn;
        if (connection == null || game.hostActionInProgress || !game.foreground || !game.connected) return;
        int generation = game.foregroundGeneration;
        final Object actionToken = GameAdaptation.beginHostAction(game);
        game.hostExitRequested = true;
        new Thread(() -> {
            try {
                exit.run(connection);
                if (connection.getHostDetails() != null) {
                    com.limelight.console.HostFeed.noteStreamEnded(connection.getHostDetails().uuid);
                }
                game.runOnUiThread(() -> {
                    if (game.conn == connection) game.finish();
                });
            } catch (IOException | XmlPullParserException | RuntimeException e) {
                game.runOnUiThread(() -> {
                    if (game.conn != connection) return;
                    confirmHostExitFailedLater();
                    game.adaptation.showHostActionError(e, generation);
                });
            } finally {
                GameAdaptation.endHostAction(game, actionToken);
            }
        }, threadName).start();
    }

    /** The stream shows the PC's desktop: there is no game to quit, and no progress to lose. */
    private boolean leavesDesktop() {
        return game.app != null && game.app.getRole() == com.limelight.nvstream.http.NvApp.Role.STREAM && game.conn != null
                && game.conn.gameQuitTarget().isDesktop();
    }

    /** Leave is called Quit game, and asks first: the game would close with it. */
    boolean asksToQuitOnLeave() {
        return quitsOnLeave() && !leavesDesktop();
    }

    boolean quitsOnLeave() {
        if (game.app == null || game.conn != null && !game.conn.gameQuitTarget().canQuit()) return false;
        boolean chosen = AppQuitOnLeave.isEnabled(game, game.getIntent().getStringExtra(Game.EXTRA_PC_UUID),
                game.app.getAppUuid(), game.app.getStableId(), game.app.getAppId());
        return com.limelight.nvstream.jni.NightjarPolicyJni.exitQuitsOnLeave(chosen, game.app.getRole().ordinal(),
                game.connected, DualScreen.isSecond(game.getIntent()));
    }

    // Whether another PC is paired, for a second side; null until the saved PCs were read, once a stream.
    private Boolean anotherPairedPc;
    private boolean readingOtherPcs;

    // The saved PCs are a file: they are read beside the stream, and the menu shows the offer once it knows.
    // Returns the thread that reads, for its test; null when there is nothing left to read.
    Thread readOtherPcs() {
        if (anotherPairedPc != null || readingOtherPcs || inSplit()) return null;
        readingOtherPcs = true;
        String here = game.getIntent().getStringExtra(Game.EXTRA_PC_UUID);
        android.content.Context context = game.getApplicationContext();
        Thread reader = new Thread(() -> {
            boolean another = anotherPairedPc(context, here);
            game.runOnUiThread(() -> {
                readingOtherPcs = false;
                anotherPairedPc = another;
                if (another) refreshStreamMenu();
            });
        }, "Split screen PCs");
        reader.start();
        return reader;
    }

    /** A side of a split screen that still plays; the side left when the other ended is a stream of its own again. */
    private boolean inSplit() {
        return splitSide() != null && !splitSide().split.alone();
    }

    /** The menu has "Split screen" in a split screen, and wherever a second PC can be added. {@code available}: the device can. */
    boolean splitScreenOffered(boolean available) {
        return inSplit() || available && anotherPcOffered();
    }

    boolean anotherPcOffered() {
        return Boolean.TRUE.equals(anotherPairedPc);
    }

    private static boolean anotherPairedPc(android.content.Context context, String here) {
        com.limelight.computers.ComputerDatabaseManager database = null;
        try {
            database = new com.limelight.computers.ComputerDatabaseManager(context);
            for (ComputerDetails pc : database.getAllComputers()) {
                if (pc.serverCert != null && pc.uuid != null && !pc.uuid.equals(here)) return true;
            }
        } catch (RuntimeException e) {
            com.limelight.LimeLog.warning("Split screen: the saved PCs could not be read: " + e.getMessage());
        } finally {
            if (database != null) database.close();
        }
        return false;
    }

    /** Split screen from the stream menu: a second PC beside this one, which keeps its game on the first side. */
    void showSplitScreen() {
        if (splitSide() != null) {
            if (splitSide().split.alone()) startAsItsOwnStream();
            return;
        }
        android.content.ServiceConnection link = new android.content.ServiceConnection() {
            @Override
            public void onServiceConnected(android.content.ComponentName name, android.os.IBinder service) {
                com.limelight.computers.ComputerManagerService.ComputerManagerBinder manager =
                        (com.limelight.computers.ComputerManagerService.ComputerManagerBinder) service;
                // The saved PCs are a file, and a manager made just now reads it first: not on the stream's own thread.
                new Thread(() -> {
                    java.util.List<ComputerDetails> saved = manager.getSavedComputers();
                    game.runOnUiThread(() -> {
                        if (game.isFinishing() || game.isDestroyed()) unbind();
                        else showSetup(saved, manager);
                    });
                }, "Split screen setup").start();
            }

            private void showSetup(java.util.List<ComputerDetails> saved,
                                   com.limelight.computers.ComputerManagerService.ComputerManagerBinder manager) {
                android.content.Intent stream = game.getIntent();
                String uuid = stream.getStringExtra(Game.EXTRA_PC_UUID);
                ComputerDetails pc = game.conn.getHostDetails();
                for (ComputerDetails one : saved) {
                    if (one.uuid != null && one.uuid.equals(uuid)) pc = one;
                }
                pc = SplitScreenSetup.streaming(pc, stream.getStringExtra(Game.EXTRA_HOST),
                        stream.getIntExtra(Game.EXTRA_PORT, com.limelight.nvstream.http.NvHTTP.DEFAULT_HTTP_PORT),
                        stream.getIntExtra(Game.EXTRA_HTTPS_PORT, 0));
                SplitScreenSetup.showBeside(game, saved, stream.getStringExtra(Game.EXTRA_UNIQUEID), manager,
                        pc, game.app, GameMenuActions.this::leaveForSplitScreen, this::unbind);
            }

            private void unbind() {
                // An activity that is gone took its connections with it.
                if (!game.isDestroyed()) game.unbindService(this);
            }

            @Override
            public void onServiceDisconnected(android.content.ComponentName name) {}
        };
        game.bindService(new android.content.Intent(game, com.limelight.computers.ComputerManagerService.class), link,
                android.content.Context.BIND_AUTO_CREATE);
    }

    /** Ends the stream for split screen to start in its place: the game keeps running, a muted microphone stays muted. */
    void leaveForSplitScreen() {
        game.streamRecovery.rememberMicrophoneMute();
        if (game.connected && game.conn != null) game.conn.announceDisconnect();
        game.finish();
    }

    /**
     * The side left of a split screen runs in a process of its own, which the setup can't ask PCs from: the game keeps
     * running, the stream starts again as any stream does, and that one opens the setup once it plays.
     */
    private void startAsItsOwnStream() {
        game.streamRecovery.rememberMicrophoneMute();
        android.content.Intent own = SplitScreen.ownStream(game.getIntent());
        if (game.connected && game.conn != null) game.conn.announceDisconnect();
        game.finish();
        com.limelight.utils.ServerHelper.startOwnStream(game, own);
    }

    /**
     * Leaves the stream as the player asked. A game set to quit on leave is quit first, while the
     * stream still holds the host connection; a failure is reported because the game stays running.
     */
    void leaveStream() {
        if (com.limelight.console.OpenPlay.isAutoStart(game.getIntent())) {
            com.limelight.console.OpenPlay.streamEnded(game, 0, true);
        }
        // A plain disconnect never waits for a host request; its callbacks check the activity.
        if (!quitsOnLeave()) {
            if (game.conn != null && game.conn.getHostDetails() != null) {
                com.limelight.console.HostFeed.noteStreamEnded(game.conn.getHostDetails().uuid);
            }
            if (game.connected && game.conn != null) game.conn.announceDisconnect();
            game.finish();
            return;
        }
        if (game.hostActionInProgress) {
            game.messages.alert(R.string.stream_bitrate_busy, Toast.LENGTH_SHORT);
            return;
        }
        NvConnection connection = game.conn;
        if (connection == null) return;
        String name = game.appName != null ? game.appName : game.app.getAppName();
        Context context = game.getApplicationContext();
        final Object actionToken = GameAdaptation.beginHostAction(game);
        game.hostExitRequested = true;
        // Quitting on leave is silent progress: the stream ending (or the failure below) is the word.
        new Thread(() -> {
            Exception failure = null;
            try {
                connection.closeGame();
            } catch (IOException | XmlPullParserException | RuntimeException e) {
                failure = e;
            }
            Exception error = failure;
            game.runOnUiThread(() -> {
                GameAdaptation.endHostActionOnUi(game, actionToken);
                if (game.conn != connection) return;
                // A host that ends the stream while it quits cancels the reply, so a failure counts
                // only while the stream is still up.
                if (error != null && game.connected) {
                    LimeLog.warning("Quit on leave failed: " + error.getMessage());
                    Toast.makeText(context, context.getString(R.string.stream_quit_on_leave_failed, name,
                            error.getMessage()), Toast.LENGTH_LONG).show();
                } else if (game.conn != null && game.conn.getHostDetails() != null) {
                    com.limelight.console.HostFeed.noteStreamEnded(game.conn.getHostDetails().uuid);
                }
                game.finish();
            });
        }, "Quit on leave").start();
    }

    private void endRemoteSession() {
        if (game.hostActionInProgress) {
            return;
        }
        final int generation = game.foregroundGeneration;
        final Object actionToken = GameAdaptation.beginHostAction(game);
        game.hostExitRequested = true;
        new Thread(() -> {
            try {
                game.conn.disconnectRemoteSession();
                if (game.conn != null && game.conn.getHostDetails() != null) {
                    com.limelight.console.HostFeed.noteStreamEnded(game.conn.getHostDetails().uuid);
                }
                game.runOnUiThread(game::finish);
            } catch (IOException | XmlPullParserException | RuntimeException e) {
                game.runOnUiThread(this::confirmHostExitFailedLater);
                game.adaptation.showHostActionError(e, generation);
            } finally {
                GameAdaptation.endHostAction(game, actionToken);
            }
        }, "End remote session").start();
    }

    private void confirmHostExitFailedLater() {
        game.bitrateHandler.removeCallbacks(hostExitFailed);
        game.bitrateHandler.postDelayed(hostExitFailed, HOST_EXIT_CONFIRM_MS);
    }

    private void showServerCommands(ComputerDetails details) {
        String[] names = details.serverCommands.subList(0, Math.min(256, details.serverCommands.size())).toArray(new String[0]);
        showStreamDialog(new NavigationDialogBuilder(game).setTitle(R.string.stream_server_commands)
                .setItems(names, (dialog, index) -> {
                    dialog.dismiss();
                    showStreamDialog(new NavigationDialogBuilder(game).startOnCancel().setTitle(names[index])
                            .setMessage(R.string.stream_command_confirm)
                            .setNegativeButton(android.R.string.cancel, null)
                            .setPositiveButton(R.string.stream_command_run, (confirmation, which) -> {
                                if (!game.foreground || !game.connected || game.hostActionInProgress) {
                                    return;
                                }
                                final Object actionToken = GameAdaptation.beginHostAction(game);
                                final int generation = game.foregroundGeneration;
                                new Thread(() -> {
                                    try {
                                        boolean sent = game.conn.sendServerCommand(index, names[index]);
                                        game.runOnUiThread(() -> {
                                            if (game.foreground && generation == game.foregroundGeneration && game.connected && !game.isFinishing()) {
                                                game.messages.alert(sent ? R.string.stream_command_sent : R.string.stream_command_failed, Toast.LENGTH_LONG);
                                            }
                                        });
                                    } catch (IOException | XmlPullParserException | RuntimeException e) {
                                        game.adaptation.showHostActionError(e, generation);
                                    } finally {
                                        GameAdaptation.endHostAction(game, actionToken);
                                    }
                                }, "Server command").start();
                            }).create());
                }).setNegativeButton(android.R.string.cancel, null).create());
    }
}

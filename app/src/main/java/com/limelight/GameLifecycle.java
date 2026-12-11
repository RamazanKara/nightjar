package com.limelight;

import android.annotation.SuppressLint;
import android.annotation.TargetApi;
import android.content.Context;
import android.content.Intent;
import android.content.IntentFilter;
import android.content.res.Configuration;
import android.hardware.display.DisplayManager;
import android.hardware.input.InputManager;
import android.media.AudioAttributes;
import android.media.AudioFocusRequest;
import android.media.AudioManager;
import android.os.Build;
import android.os.Handler;
import android.os.Looper;
import android.view.InputDevice;
import android.view.MotionEvent;
import android.view.View;
import android.view.WindowManager;
import android.widget.Toast;

import com.limelight.mic.MicOnlySession;
import com.limelight.nvstream.http.NvApp;
import com.limelight.ui.StreamOrientation;
import com.limelight.utils.Dialog;
import com.limelight.utils.SpinnerDialog;
import com.limelight.utils.UiHelper;

import java.util.concurrent.CountDownLatch;

/**
 * Activity lifecycle, configuration/PiP transitions, window focus, multi-window handling,
 * system-key reapplication, back navigation, and stop/destroy teardown extracted from {@link Game}.
 */
final class GameLifecycle {
    private final Game game;
    private boolean restoreInputOnResume;
    private boolean wasInPictureInPicture;
    // What followFocusForAudio last told the engine, for tests and the log.
    private boolean backgroundMuted;
    // The other two reasons the stream's sound is silenced, combined with focus loss in
    // followFocusForAudio: a call on this device, and an audio-focus loss. lastInFront is what
    // that method last heard, so the call/focus paths can re-apply the combined state.
    private boolean lastInFront = true;
    // Last top-resumed state heard from Game.onTopResumedActivityChanged, the only source there is:
    // Activity has that callback but no public isTopResumedActivity() getter. False until the first
    // callback, so a window-state change before it mutes rather than plays unseen.
    private boolean topResumedActivity;
    private boolean callMuted;
    private boolean audioFocusMuted;
    // The microphone was unmuted until the call muted it: only then does the call unmute it
    // again, so a user's own mute is never undone by a call ending.
    private boolean mutedMicForCall;
    private AudioManager audioManager;
    private AudioFocusRequest audioFocusRequest;
    // Transient focus is held only while a call is on (requested on entering the call,
    // abandoned on leaving it), never for the whole stream.
    private boolean transientFocusHeld;
    private AudioManager.OnModeChangedListener modeListener;
    private final AudioManager.OnAudioFocusChangeListener focusListener = this::onAudioFocusChange;
    private final Handler mainHandler = new Handler(Looper.getMainLooper());
    private final Runnable callPoll = new Runnable() {
        @Override
        public void run() {
            if (audioManager == null) return;
            onCallMode(audioManager.getMode());
            mainHandler.postDelayed(this, 1000);
        }
    };

    GameLifecycle(Game game) {
        this.game = game;
    }

    @SuppressLint("UnspecifiedRegisterReceiverFlag")
    void registerScreenStateReceiver() {
        if (game.screenStateReceiverRegistered) return;
        IntentFilter filter = new IntentFilter();
        filter.addAction(Intent.ACTION_SCREEN_OFF);
        filter.addAction(Intent.ACTION_USER_PRESENT);
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU) {
            game.registerReceiver(game.screenStateReceiver, filter, Context.RECEIVER_NOT_EXPORTED);
        } else {
            game.registerReceiver(game.screenStateReceiver, filter);
        }
        game.screenStateReceiverRegistered = true;
    }

    void unregisterScreenStateReceiver() {
        if (!game.screenStateReceiverRegistered) return;
        game.screenStateReceiverRegistered = false;
        try {
            game.unregisterReceiver(game.screenStateReceiver);
        } catch (IllegalArgumentException ignored) {
        }
    }

    /** Device screen just turned off via Power/sleep: trigger Quick Suspend before Doze cuts sockets. */
    void onScreenOff() {
        maybeAutoSuspendForSleep(false);
    }

    /** Lock screen dismissed: reconnect a sleep-stopped stream or resume a still-connected quick-wake stream. */
    void onUserPresent() {
        if (game.isFinishing() || game.isDestroyed()) return;
        game.sleepSuspendAttempted = false;
        if (!game.foreground) return;
        if (game.streamRecovery.resumeStoppedStreamIfNeeded(true)) {
            game.recoveryCancelledOnPause = false;
            restoreInputOnResume = false;
            return;
        }
        if (resumeFromSleepIfNeeded()) {
            if (restoreInputOnResume && game.connected) {
                game.touchInput.setInputGrabState(true);
            }
            restoreInputOnResume = false;
            if (game.connected) {
                game.videoOutput.hideSystemUi(150);
            }
            game.overlays.updateHardwareMetricsPolling();
        }
    }

    /**
     * Triggers Quick Suspend when the device is sleeping (never on Home/app switch or PiP).
     * Deduplicated within a single sleep cycle via {@link Game#sleepSuspendAttempted}.
     */
    void maybeAutoSuspendForSleep(boolean isInteractive) {
        if (game.sleepSuspendAttempted) return;
        boolean settingOn = game.prefConfig != null && game.prefConfig.autoQuickSuspend;
        if (!settingOn || game.menuActions == null) return;
        boolean isStreamRole = game.app != null
                && game.app.getRole() == NvApp.Role.STREAM
                && !DualScreen.isSecond(game.getIntent());
        boolean inPip = Build.VERSION.SDK_INT >= Build.VERSION_CODES.O && game.isInPictureInPictureMode();
        if (!AutoQuickSuspendPolicy.shouldAutoSuspend(
                settingOn,
                game.connected,
                game.isFinishing() || game.isDestroyed(),
                isStreamRole,
                game.menuActions.isQuickSuspendOfferedForAutoSuspend(),
                game.menuActions.isQuickSuspendPaused(),
                isInteractive,
                inPip)) {
            return;
        }
        game.sleepSuspendAttempted = true;
        game.autoSuspendedForSleep = true;
        final CountDownLatch latch = new CountDownLatch(1);
        game.pendingSleepSuspend = latch;
        LimeLog.info("Auto Quick Suspend: device sleeping, suspending game on PC");
        boolean queued = game.menuActions.suspendForSleep(latch::countDown, () -> {
            if (game.stoppedStreamResumeIntent == null) {
                game.autoSuspendedForSleep = false;
            }
        });
        if (!queued) {
            game.pendingSleepSuspend = null;
            game.autoSuspendedForSleep = false;
            latch.countDown();
        }
    }

    /** Quick-wake path: screen turned back on and unlocked before onStop() tore down ENet. */
    private boolean resumeFromSleepIfNeeded() {
        if (!game.autoSuspendedForSleep || !game.connected) return false;
        game.autoSuspendedForSleep = false;
        game.pendingSleepSuspend = null;
        LimeLog.info("Auto Quick Suspend: quick wake while still connected, resuming game");
        game.menuActions.resumeFromSleep();
        return true;
    }

    void onConfigurationChanged(Configuration newConfig) {
        game.videoOutput.configureStreamWindow();
        if (game.controllerHandler == null || game.isFinishing()) {
            return;
        }

        // Set requested orientation for possible new screen size
        game.videoOutput.setPreferredOrientationForCurrentDisplay();
        // Attaching a hardware keyboard or switching the IME's language changes the layout.
        game.keyboardInput.reportKeyboardLayout();

        // A fold, rotation or window change may change the native size
        boolean turned = newConfig.orientation != game.lastWindowOrientation;
        game.lastWindowOrientation = newConfig.orientation;
        if (turned) game.videoOutput.noteRotationWithoutReconfigure();
        game.videoOutput.scheduleReconfigureCheck(StreamOrientation.settleMs(game.streamOrientation, game.hostShapesStream, turned,
                StreamReconfigureRequester.SETTLE_MS));

        // The on-screen controller follows its frame's size by itself, but portrait and landscape have their own layouts.
        if (game.modernController != null && game.prefConfig.onscreenController) {
            game.modernController.onOrientationChanged();
        }

        game.videoOutput.applyVideoScaling();

        // Hide on-screen overlays in PiP mode
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.O) {
            boolean inPictureInPicture = game.isInPictureInPictureMode();
            boolean leftPictureInPicture = wasInPictureInPicture && !inPictureInPicture;
            wasInPictureInPicture = inPictureInPicture;
            // Entering or leaving PiP changes whether the stream is in front for audio.
            followFocusForAudioForWindowState();
            if (inPictureInPicture) {
                game.isHidingOverlays = true;
                if (game.gameTouchControls != null) game.gameTouchControls.hideForPip(true);

                if (game.modernController != null) {
                    game.modernController.finishEditing(false);
                    game.modernController.hide();
                }
                game.touchInput.updateMicButton();
                game.touchInput.updateMenuButton();
                if (game.keyboardOverlay != null) {
                    game.keyboardInput.hideKeyboardOverlay();
                }
                game.keyboardInput.hidePcKeyboard();

                game.performanceOverlayScroll.setVisibility(View.GONE);
                game.notificationOverlayView.setVisibility(View.GONE);
                game.overlays.dismissStreamMenuHint(false);
                game.radialWheel.dismiss(false);

                // Disable sensors while in PiP mode
                game.controllerHandler.disableSensors();
                if (game.audioHapticsEngine != null) {
                    game.audioHapticsEngine.setPaused(true);
                }

                if (game.trackpadPointer != null) {
                    game.trackpadPointer.stopMomentum();
                    game.trackpadPointer.setCursorShown(false);
                }
                if (game.desktopGestures != null) {
                    game.desktopGestures.reset();
                }

                // Update GameManager state to indicate we're in PiP (still gaming, but interruptible)
                UiHelper.notifyStreamEnteringPiP(game);
            }
            // Rotation, folding, a keyboard or dark mode also change the configuration; only a real
            // way out of PiP restores what it hid.
            else if (leftPictureInPicture) {
                game.isHidingOverlays = false;
                boolean canSendInput = game.conn != null && game.conn.canSendInput();
                if (game.trackpadPointer != null) game.trackpadPointer.setCursorShown(true);
                // A session without input permission keeps its controls hidden.
                if (game.gameTouchControls != null && canSendInput) game.gameTouchControls.hideForPip(false);

                // Restore overlays to previous state when leaving PiP

                if (game.onscreenControlsShown() && canSendInput) {
                    game.showOnscreenController();
                }
                game.touchInput.updateMicButton();
                game.touchInput.updateMenuButton();

                if (game.prefConfig.enablePerfOverlay && game.app.getRole() != NvApp.Role.INPUT_ONLY) {
                    game.performanceOverlayScroll.setVisibility(View.VISIBLE);
                    game.overlays.reapplyCustomOverlayPosition();
                }

                game.notificationOverlayView.setVisibility(game.requestedNotificationOverlayVisibility);

                // Enable sensors again after exiting PiP
                game.controllerHandler.enableSensors();
                if (game.audioHapticsEngine != null) {
                    game.audioHapticsEngine.setPaused(!game.hasWindowFocus());
                }

                // Update GameManager state to indicate we're out of PiP (gaming, non-interruptible)
                UiHelper.notifyStreamExitingPiP(game);
            }
        }
        game.videoOutput.updateCompositorHeartbeat();
        game.videoOutput.updateHdrMaxBrightness();
        game.overlays.updateHardwareMetricsPolling();
    }

    /**
     * "System keys only in full screen": the grab follows the window. Keys held across the change go up first, so none
     * stays down on the PC once Android takes the keys back.
     */
    void reapplySystemKeys() {
        if (game.prefConfig == null || game.keyboardInput == null) return;
        if (!game.prefConfig.captureSystemKeys || !game.prefConfig.systemKeysFullscreenOnly) return;
        if (game.conn != null && game.touchInput != null) game.keyboardInput.releaseKeyboardInput();
        game.setMetaKeyCaptureState(game.grabbedInput && game.prefConfig.sendsSystemKeys(game.inWindow()));
    }

    void onUserLeaveHint() {
        // PiP is only supported on Oreo and later, and we don't need to manually enter PiP on
        // Android S and later. On Android R, we will use onPictureInPictureRequested() instead.
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.O && Build.VERSION.SDK_INT < Build.VERSION_CODES.R) {
            if (game.autoEnterPip) {
                try {
                    // This has thrown all sorts of weird exceptions on Samsung devices
                    // running Oreo. Just eat them and close gracefully on leave, rather
                    // than crashing.
                    game.enterPictureInPictureMode(game.videoOutput.getPictureInPictureParams(false));
                } catch (Exception e) {
                    LimeLog.severe("Picture-in-picture unavailable: " + e.getClass().getSimpleName() +
                            ": " + e.getMessage());
                }
            }
        }
    }

    @TargetApi(Build.VERSION_CODES.R)
    boolean onPictureInPictureRequested() {
        // Enter PiP when requested unless we're on Android 12 which supports auto-enter.
        if (game.autoEnterPip && Build.VERSION.SDK_INT < Build.VERSION_CODES.S) {
            try {
                game.enterPictureInPictureMode(game.videoOutput.getPictureInPictureParams(false));
            } catch (IllegalStateException | IllegalArgumentException e) {
                LimeLog.warning("Picture-in-picture unavailable");
            }
        }
        return true;
    }

    boolean isDesktopPointerTouch(MotionEvent event) {
        return event.isFromSource(InputDevice.SOURCE_CLASS_POINTER) &&
                event.getActionMasked() != MotionEvent.ACTION_CANCEL &&
                (Build.VERSION.SDK_INT < Build.VERSION_CODES.TIRAMISU ||
                        (event.getFlags() & MotionEvent.FLAG_CANCELED) == 0);
    }

    void onWindowFocusChanged(boolean hasFocus) {
        game.desktopWindowFocused = hasFocus;

        if (!hasFocus) {
            game.radialWheel.dismiss(true);
            game.touchInput.cancelTouchInput();
            game.keyboardInput.releaseKeyboardInput();
            game.touchInput.releaseMouseButtons();
            if (game.modernController != null) {
                game.modernController.releaseInput();
            }
        }
        if (game.controllerHandler != null) {
            game.controllerHandler.setInputEnabled(hasFocus && game.grabbedInput);
        }
        if (game.audioHapticsEngine != null) {
            game.audioHapticsEngine.setPaused(!hasFocus && game.streamMenu == null);
        }

        // We can't guarantee the state of modifiers keys which may have
        // lifted while focus was not on us. Clear the modifier state.
        game.modifierFlags = 0;

        // With Android native pointer capture, capture is lost when focus is lost,
        // so it must be requested again when focus is regained.
        if (game.inputCaptureProvider != null) {
            game.inputCaptureProvider.onWindowFocusChanged(hasFocus);
        }
        // A copy made in another app goes once the stream is back in front.
        if (game.clipboardSync != null) {
            game.clipboardSync.focusChanged(hasFocus);
        }
        if (hasFocus) {
            if (game.connected && game.streamMenu == null) {
                game.videoOutput.hideSystemUi(150);
                if (game.grabbedInput) {
                    game.keyboardInput.rearmMetaKeyCaptureIfEnabled();
                }
            }
            // Let Android finish restoring IME focus before running a menu action.
            game.getWindow().getDecorView().post(game.runWindowFocusActions);
        }
    }

    /**
     * Watches for a call on this device during a stream: while the device is in a call
     * (the same modes MicOnlySession.isCall names), requests transient media audio focus,
     * silences the stream's sound through followFocusForAudio and mutes the microphone,
     * restoring both when the call ends. Focus is requested only for the call itself —
     * holding AUDIOFOCUS_GAIN_TRANSIENT for the whole stream would pause other apps'
     * media for as long as the stream runs. Started from GameStreamUiSetup once the
     * connection exists, released in onDestroy. The second screen plays no sound and
     * takes no microphone, so it watches nothing. Low-latency output flags on the
     * stream's tracks are untouched.
     */
    void startCallAudioWatch() {
        if (audioManager != null || DualScreen.isSecond(game.getIntent())) return;
        audioManager = (AudioManager) game.getSystemService(Context.AUDIO_SERVICE);
        if (audioManager == null) return;
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.S) {
            modeListener = this::onCallMode;
            audioManager.addOnModeChangedListener(
                    androidx.core.content.ContextCompat.getMainExecutor(game), modeListener);
        } else {
            mainHandler.post(callPoll);
        }
        onCallMode(audioManager.getMode());
    }

    /** Releases the call watch: focus abandoned, mode listener/poll stopped, call mutes undone. */
    void stopCallAudioWatch() {
        mainHandler.removeCallbacks(callPoll);
        if (audioManager != null && modeListener != null && Build.VERSION.SDK_INT >= Build.VERSION_CODES.S) {
            audioManager.removeOnModeChangedListener(modeListener);
        }
        modeListener = null;
        abandonTransientAudioFocus();
        audioManager = null;
        restoreMicAfterCall();
        if (callMuted || audioFocusMuted) {
            callMuted = false;
            audioFocusMuted = false;
            applyAudioFrontState(lastInFront);
        }
    }

    private void onAudioFocusChange(int change) {
        // Ducking and transient loss both silence through the one mute path the engine has.
        boolean muted = change == AudioManager.AUDIOFOCUS_LOSS
                || change == AudioManager.AUDIOFOCUS_LOSS_TRANSIENT
                || change == AudioManager.AUDIOFOCUS_LOSS_TRANSIENT_CAN_DUCK;
        if (muted == audioFocusMuted) return;
        audioFocusMuted = muted;
        LimeLog.info(muted ? "Stream audio focus lost: silencing while focus is gone"
                : "Stream audio focus back: sound restored");
        applyAudioFrontState(lastInFront);
    }

    /** Requests transient media focus for a call now starting; never held outside one. */
    private void requestTransientAudioFocus() {
        if (audioManager == null || transientFocusHeld) return;
        try {
            if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.O) {
                audioFocusRequest = new AudioFocusRequest.Builder(AudioManager.AUDIOFOCUS_GAIN_TRANSIENT)
                        .setAudioAttributes(new AudioAttributes.Builder()
                                .setUsage(AudioAttributes.USAGE_MEDIA)
                                .setContentType(AudioAttributes.CONTENT_TYPE_MUSIC)
                                .build())
                        .setOnAudioFocusChangeListener(focusListener)
                        .build();
                audioManager.requestAudioFocus(audioFocusRequest);
            } else {
                audioManager.requestAudioFocus(focusListener, AudioManager.STREAM_MUSIC,
                        AudioManager.AUDIOFOCUS_GAIN_TRANSIENT);
            }
            transientFocusHeld = true;
        } catch (RuntimeException e) {
            audioFocusRequest = null;
            LimeLog.warning("Stream audio focus request failed: " + e);
        }
    }

    /** Abandons the call's transient focus (if held) and forgets any focus-loss mute from it. */
    private void abandonTransientAudioFocus() {
        if (!transientFocusHeld) return;
        transientFocusHeld = false;
        if (audioManager != null) {
            try {
                if (audioFocusRequest != null && Build.VERSION.SDK_INT >= Build.VERSION_CODES.O) {
                    audioManager.abandonAudioFocusRequest(audioFocusRequest);
                } else if (Build.VERSION.SDK_INT < Build.VERSION_CODES.O) {
                    audioManager.abandonAudioFocus(focusListener);
                }
            } catch (RuntimeException ignored) {
            }
        }
        audioFocusRequest = null;
        // We no longer hold (or listen for) focus, so a loss recorded against this
        // request must not keep silencing the stream after the call that held it ended.
        audioFocusMuted = false;
    }

    /**
     * Undoes the call's microphone mute, only when it is still the state on the connection.
     * If the user unmuted during the call (the state no longer equals the call-imposed
     * mute), their toggle stands: nothing is set again (re-setting false would also
     * restart microphone capture needlessly). Limitation: a user who toggles twice
     * during the call and ends muted again is indistinguishable from the call's own
     * mute, so the restore still unmutes; a mute the user set before the call never
     * sets {@code mutedMicForCall} and is never undone.
     */
    private void restoreMicAfterCall() {
        if (!mutedMicForCall) return;
        mutedMicForCall = false;
        if (game.conn != null && game.conn.isMicrophoneMuted()) {
            game.conn.setMicrophoneMuted(false);
        }
    }

    // On the main thread (mode listener executor, or the poll above).
    private void onCallMode(int mode) {
        boolean inCall = MicOnlySession.isCall(mode);
        if (inCall == callMuted) return;
        callMuted = inCall;
        LimeLog.info(inCall ? "A call started on this device: silencing stream audio and the microphone"
                : "The call on this device ended: stream audio and microphone restored");
        if (inCall) {
            requestTransientAudioFocus();
            if (game.conn != null && !game.conn.isMicrophoneMuted()) {
                game.conn.setMicrophoneMuted(true);
                mutedMicForCall = true;
            }
        } else {
            abandonTransientAudioFocus();
            restoreMicAfterCall();
        }
        applyAudioFrontState(lastInFront);
    }

    /**
     * Mute in background: the stream's sound plays as silence while another app is in front (split screen, a
     * freeform window, picture-in-picture or another app over it) and comes back when the stream is in front
     * again. In front is the top resumed activity on Android 10+, where every visible activity is resumed, and
     * the resumed one before. Dialogs, the Control Center and the notification shade leave the stream in front.
     */
    void followFocusForAudio(boolean inFront) {
        // Game's onTopResumedActivityChanged callback lands here, so this is the top-resumed state
        // the window-state form reads. The call/focus re-applies go through applyAudioFrontState
        // instead, so a PiP-masked lastInFront never overwrites it.
        topResumedActivity = inFront;
        // PiP still counts as another app in front even when this activity stays top-resumed there.
        applyAudioFrontState(inFront && !game.isInPictureInPictureMode());
    }

    private void applyAudioFrontState(boolean inFront) {
        lastInFront = inFront;
        boolean muted = (!inFront && game.prefConfig != null && game.prefConfig.muteOnFocusLoss)
                || callMuted || audioFocusMuted;
        // Every screen sets it whenever it gains or loses the front: a stream screen that takes over from another
        // (a recovery hand-off) never trusts an older screen to have cleared it.
        if (!com.limelight.nvstream.jni.NightjarJni.isAvailable()) return;
        if (muted != backgroundMuted) LimeLog.info("Mute in background: " + (muted ? "silenced" : "sound back"));
        backgroundMuted = muted;
        com.limelight.nvstream.jni.NightjarJni.setBackgroundAudioMuted(muted);
    }

    /** The window-state form of {@link #followFocusForAudio}: in front, and not in PiP. */
    private void followFocusForAudioForWindowState() {
        if (Build.VERSION.SDK_INT < Build.VERSION_CODES.Q) return;
        boolean inPip = game.isInPictureInPictureMode();
        applyAudioFrontState(!inPip && topResumedActivity);
    }

    void onMultiWindowModeChanged(boolean isInMultiWindowMode) {
        followFocusForAudioForWindowState();
        reapplySystemKeys();
        game.videoOutput.configureStreamWindow();
        if (game.decoderRenderer == null) {
            return;
        }

        // In multi-window, we don't want to use the full-screen layout
        // flag. It will cause us to collide with the system UI.
        // This function will also be called for PiP so we can cover
        // that case here too.
        if (isInMultiWindowMode) {
            game.getWindow().clearFlags(WindowManager.LayoutParams.FLAG_FULLSCREEN);
        } else {
            game.getWindow().addFlags(WindowManager.LayoutParams.FLAG_FULLSCREEN);
        }

        game.videoOutput.updatePipAutoEnter();
        game.videoOutput.scheduleReconfigureCheck();

        // Correct the system UI visibility flags
        game.videoOutput.hideSystemUi(50);
    }

    void onDestroy() {
        stopCallAudioWatch();
        com.limelight.binding.video.DecoderBenchmark.setStreamActive(false);
        applyAudioFrontState(true);
        DualScreen.end(game);
        game.safeArea.detach();
        if (game.nativeMenuThread != null) game.nativeMenuThread.shutdownNow();
        if (game.streamHealthThread != null) game.streamHealthThread.shutdownNow();
        game.stagedExitController.onDestroy();
        // A message still waiting for its turn would show over the screen after the stream.
        game.messages.dropWaiting();
        game.streamConnection.stopConnection();
        com.limelight.binding.video.CrashAccounting.clearStreamActive(game.tombstonePrefs);
        // Nothing of TV display compatibility outlives the screen, the stream ended or not.
        if (game.videoOutput.compositorHeartbeat != null) {
            game.videoOutput.compositorHeartbeat.stop();
            game.videoOutput.compositorHeartbeat = null;
        }
        game.overlays.teardownExternalOverlay();
        game.overlays.detachPerformanceOverlay();
        game.radialWheel.dismiss(false);
        if (game.streamView != null) {
            game.streamView.setTextInputEnabled(false);
        }
        if (game.externalPresentation != null) {
            if (game.keyboardInput != null) {
                game.keyboardInput.syncExternalDisplayKeyboardCapture(game.externalPresentation.getWindow(), false);
            }
            game.externalPresentation.setOnDismissListener(null);
            game.externalPresentation.dismiss();
            game.externalPresentation = null;
        }
        ((DisplayManager) game.getSystemService(Context.DISPLAY_SERVICE))
                .unregisterDisplayListener(game.inputDisplayListener);
        game.videoOutput.unregisterExternalDisplayListener();
        if (game.streamMenu != null) { game.streamMenu.dismiss(); }
        if (game.spinner != null) { game.spinner.dismiss(); game.spinner = null; }
        SpinnerDialog.closeDialogs(game);
        Dialog.closeDialogs(game);
        game.getWindow().getDecorView().removeCallbacks(game.hideSystemUi);
        game.getWindow().getDecorView().removeCallbacks(game.toggleGrab);
        if (game.pipDisconnectIntent != null) {
            game.unregisterReceiver(game.pipReceiver);
            game.pipDisconnectIntent.cancel();
        }
        unregisterScreenStateReceiver();
        game.overlays.unregisterBatteryReceiver();
        game.bitrateHandler.removeCallbacksAndMessages(null);
        game.keyboardPanHandler.removeCallbacks(game.keyboardPan);
        if (game.legacyKeyboard != null) game.legacyKeyboard.stop();

        game.streamConnection.releaseUsbDriverBinder();
        if (game.audioHapticsEngine != null) {
            game.audioHapticsEngine.stop();
            game.audioHapticsEngine = null;
        }
        if (game.usbWaveformCompanion != null) {
            game.usbWaveformCompanion.stop();
            game.usbWaveformCompanion = null;
        }
        if (game.usbRumbleCompanion != null) {
            game.usbRumbleCompanion.stop();
            game.usbRumbleCompanion = null;
        }
        if (game.controllerHandler != null) {
            game.controllerHandler.destroy();
        }
        if (game.keyboardTranslator != null) {
            InputManager inputManager = (InputManager) game.getSystemService(Context.INPUT_SERVICE);
            inputManager.unregisterInputDeviceListener(game.keyboardTranslator);
            inputManager.unregisterInputDeviceListener(game.pcKeyboardDeviceListener);
        }

        if (game.usbDriverServiceBound) {
            game.unbindService(game.usbDriverServiceConnection);
            game.usbDriverServiceBound = false;
        }

        // Destroy the capture provider
        if (game.inputCaptureProvider != null) {
            game.inputCaptureProvider.destroy();
        }
        LimeLog.info("Stream activity destroyed");
    }

    void onNewIntent(Intent intent) {
        // singleTask can deliver a new shortcut launch to a stream still visible in PiP.
        game.touchInput.setInputGrabState(false);
        game.streamConnection.stopConnection();
        game.streamRecovery.handOff(new Intent(intent));
    }

    void onResume() {
        game.foreground = true;
        if (game.audioHapticsEngine != null) {
            game.audioHapticsEngine.setPaused(false);
        }
        if (Build.VERSION.SDK_INT < Build.VERSION_CODES.Q) applyAudioFrontState(true);
        game.videoOutput.updateCompositorHeartbeat();
        game.videoOutput.updateHdrMaxBrightness();
        game.videoOutput.armHdrRecomposition();
        if (AutoQuickSuspendPolicy.shouldDeferResumeForKeyguard(game.autoSuspendedForSleep, game.isKeyguardLocked())
                && (game.stoppedStreamResumeIntent != null || game.connected)) {
            LimeLog.info("Auto Quick Suspend: deferring resume until device is unlocked");
            return;
        }
        game.sleepSuspendAttempted = false;
        if (game.streamRecovery.resumeStoppedStreamIfNeeded()) {
            game.recoveryCancelledOnPause = false;
            restoreInputOnResume = false;
            return;
        }
        resumeFromSleepIfNeeded();
        if (game.recoveryCancelledOnPause && !game.connected && !game.isFinishing()) {
            game.displayedFailureDialog = true;
            game.streamConnection.stopConnection();
            if (game.spinner != null) { game.spinner.dismiss(); game.spinner = null; }
            game.streamRecovery.showReconnectDialog(R.string.conn_terminated_title,
                    game.getString(R.string.stream_recovery_paused));
        }
        game.recoveryCancelledOnPause = false;
        if (restoreInputOnResume && game.connected) {
            game.touchInput.setInputGrabState(true);
        }
        restoreInputOnResume = false;
        if (game.connected) {
            game.videoOutput.hideSystemUi(150);
        }
        game.overlays.updateHardwareMetricsPolling();
    }

    void onPause() {
        game.radialWheel.dismiss(false);
        if (game.streamView != null) {
            game.streamView.setTextInputEnabled(false);
        }
        game.stylusButtons.releaseAll();
        game.touchInput.releaseDesktopInput();
        if (game.trackpadPointer != null) game.trackpadPointer.stopMomentum();
        if (game.gameTouchControls != null) game.gameTouchControls.releaseInput();
        // Shown again on the next stream unless it was read.
        game.overlays.dismissStreamMenuHint(false);
        game.foreground = false;
        maybeAutoSuspendForSleep(game.isScreenInteractive());
        if (game.audioHapticsEngine != null) {
            game.audioHapticsEngine.setPaused(true);
        }
        if (Build.VERSION.SDK_INT < Build.VERSION_CODES.Q) applyAudioFrontState(false);
        game.videoOutput.updateCompositorHeartbeat();
        game.videoOutput.updateHdrMaxBrightness();
        game.recoveryCancelledOnPause = game.recoveryHandoffInProgress || game.pendingRecovery != null
                || (game.streamRecovery.isRecoveryAttempt() && game.connecting);
        game.streamRecovery.cancelAutomaticRecovery();
        game.overlays.stopHardwareMetricsPolling();
        game.overlays.unregisterBatteryReceiver();
        game.foregroundGeneration++;
        game.streamMenuAction = null;
        game.windowFocusActions.clear();
        game.getWindow().getDecorView().removeCallbacks(game.runWindowFocusActions);
        if (game.pendingConfirmation != null) {
            game.pendingConfirmation.cancel();
            game.launchConfirmationFinished();
        }
        if (game.streamMenu != null && (!game.menuActions.isTerminalDialog() || game.isFinishing())) {
            restoreInputOnResume = game.restoreInputAfterMenu;
            game.streamMenu.dismiss();
        }
        if (game.isFinishing()) {
            // Stop any further input device notifications before we lose focus (and pointer capture)
            if (game.controllerHandler != null) {
                game.controllerHandler.stop();
            }

            // Ungrab input to prevent further input device notifications
            game.touchInput.setInputGrabState(false);
        }
    }

    void onStopAfterLinkGate() {
        game.overlays.unregisterBatteryReceiver();
        if (game.adaptiveLayout != null) game.adaptiveLayout.stop();
        maybeAutoSuspendForSleep(game.isScreenInteractive());
        game.streamRecovery.rememberStreamForResume(true);

        if (game.streamMenu != null) {
            game.streamMenu.dismiss();
        }

        if (game.spinner != null) { game.spinner.dismiss(); game.spinner = null; }
        SpinnerDialog.closeDialogs(game);
        Dialog.closeDialogs(game);

        if (game.modernController != null) {
            game.modernController.finishEditing(false);
            game.modernController.clearTransientPreset();
            game.modernController.hide();
        }
        if (game.micButton != null) game.micButton.setSuppressed(true);
        if (game.menuButton != null) game.menuButton.setShown(false);

        if (game.conn != null) {
            game.displayedFailureDialog = true;
            game.streamConnection.stopConnection();

            // Clear the tombstone count if we terminated normally
            synchronized (game.tombstonePrefs) {
                if (!game.reportedCrash && game.tombstonePrefs.getInt("CrashCount", 0) != 0) {
                    game.tombstonePrefs.edit()
                            .putInt("CrashCount", 0)
                            .putInt("LastNotifiedCrashCount", 0)
                            .remove("CrashHostUuid")
                            .apply();
                }
            }
        }

        if (game.streamRecovery.finishesWhenStopped()) game.finish();
    }

    /**
     * Back: leaves the layout editor (confirming when edits are unsaved), per-game touch controls
     * move mode, Desktop Controls, the PC keyboard or the system keyboard, else opens the menu,
     * focused when a controller or remote sent it. Returns true if consumed.
     */
    boolean onBack(boolean byController) {
        if (game.modernController != null && game.modernController.isEditing()) {
            game.modernController.requestCancelEditing();
        } else if (game.gameTouchControls != null && game.gameTouchControls.isEditing()) {
            game.gameTouchControls.finishEditing(true);
        } else if (game.connected && game.keyboardInput.isKeyboardOverlayVisible()) {
            game.keyboardInput.hideKeyboardOverlay();
        } else if (game.connected && game.keyboardInput.isPcKeyboardVisible()) {
            game.keyboardInput.hidePcKeyboard();
        } else if (game.connected && game.keyboardInput.isSystemKeyboardVisible()) {
            // A touch Back goes to the keyboard itself; a remote's Back reaches the stream first and comes here.
            game.keyboardInput.closeSystemKeyboard();
        } else if (game.connected) {
            if (byController) game.showStreamMenuFromController();
            else game.showStreamMenu();
        } else {
            return false;
        }
        return true;
    }
}

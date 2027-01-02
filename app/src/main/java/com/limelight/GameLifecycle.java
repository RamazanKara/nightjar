package com.limelight;

import android.annotation.SuppressLint;
import android.annotation.TargetApi;
import android.content.Context;
import android.content.Intent;
import android.content.IntentFilter;
import android.content.pm.ActivityInfo;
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
    // The same, also where the engine is not there to be told.
    private boolean soundSilenced;
    // The newest stream's screen, whose state the engine's one mute follows. A reconnect's hand-off
    // destroys the old screen only after the new one started, so the old one must leave the mute alone.
    private static GameLifecycle soundOwner;
    private static final long SOUND_BACK_CHECK_MS = 100;
    // The engine's one mute as the stream screens last set it, for tests: unlike backgroundMuted it outlives a screen.
    static boolean engineMuted;
    // The other two reasons the stream's sound is silenced, combined with focus loss in
    // followFocusForAudio: a call on this device, and an audio-focus loss. lastInFront is what
    // that method last heard, so the call/focus paths can re-apply the combined state.
    private boolean lastInFront = true;
    // Last top-resumed state heard from Game.onTopResumedActivityChanged, the only source there is:
    // Activity has that callback but no public isTopResumedActivity() getter. False until the first
    // callback, so a window-state change before it mutes rather than plays unseen.
    private boolean topResumedActivity;
    private boolean callMuted;
    private boolean awayMuted;
    private boolean audioFocusMuted;
    // The call on this device now: any, and one by phone.
    private boolean inCall;
    private boolean phoneCall;
    // The player chose Keep playing during the call that is on.
    private boolean keepPlaying;
    // The microphone was unmuted until the call muted it: only then does the call unmute it
    // again, so a user's own mute is never undone by a call ending.
    private boolean mutedMicForCall;
    // The connection's microphoneMutes() with the call's own mute. More since then: the player turned the microphone on
    // during the call and off again.
    private int callMute;
    private AudioManager audioManager;
    private AudioFocusRequest audioFocusRequest;
    // Transient focus is held only while a call is on (requested on entering the call,
    // abandoned on leaving it), never for the whole stream.
    private boolean transientFocusHeld;
    private AudioManager.OnModeChangedListener modeListener;
    private com.limelight.binding.audio.SpokenSound spokenSound;
    private boolean spokenOver;
    private final AudioManager.OnAudioFocusChangeListener focusListener = this::onAudioFocusChange;
    private final Handler mainHandler = new Handler(Looper.getMainLooper());
    // Android reported the unlock (ACTION_USER_PRESENT) since the device last went to sleep.
    private boolean unlockedSinceSleep;
    private final Runnable unlockCheck = this::resumeOnceUnlocked;
    private final Runnable callPoll = new Runnable() {
        @Override
        public void run() {
            if (audioManager == null) return;
            int mode = audioManager.getMode();
            onCallMode(mode);
            mainHandler.postDelayed(this, MicOnlySession.callPollMs(mode));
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
        game.videoOutput.pauseDecoderWarmup();
        maybeAutoSuspendForSleep(false);
        game.background.expire();
    }

    /** Lock screen dismissed: reconnect a sleep-stopped stream or resume a still-connected quick-wake stream. */
    void onUserPresent() {
        if (game.isFinishing() || game.isDestroyed()) return;
        game.videoOutput.updatePlaybackState();
        game.sleepSuspendAttempted = false;
        // Not in front yet: onResume then no longer waits, even if the lock screen still counts as shown.
        unlockedSinceSleep = true;
        if (!game.foreground) return;
        mainHandler.removeCallbacks(unlockCheck);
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
        if (!isInteractive) unlockedSinceSleep = false;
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

    /**
     * In front, but the resume waits for the unlock. ACTION_USER_PRESENT alone is not enough to wait for: it can come
     * before this screen is in front, or not at all, and the stream stayed black until it was left (nightjar#444).
     */
    private void resumeOnceUnlocked() {
        if (!game.foreground || !game.autoSuspendedForSleep || game.isFinishing() || game.isDestroyed()) return;
        if (game.isKeyguardLocked()) {
            mainHandler.postDelayed(unlockCheck, AutoQuickSuspendPolicy.UNLOCK_CHECK_MS);
            return;
        }
        LimeLog.info("Auto Quick Suspend: the lock screen is gone, resuming");
        onUserPresent();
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

    /** The configuration the stream's window was last set up for. */
    private Configuration followed;

    /** The stream's window is set up for the current configuration. */
    void followConfiguration() {
        followed = new Configuration(game.getResources().getConfiguration());
    }

    /** Whether {@code now} differs from the configuration followed last in nothing but a physical keyboard. */
    private boolean onlyKeyboardChanged(Configuration now) {
        Configuration before = followed;
        followed = new Configuration(now);
        int changed = before == null ? 0 : before.diff(now);
        return changed != 0 && (changed & ~(ActivityInfo.CONFIG_KEYBOARD | ActivityInfo.CONFIG_KEYBOARD_HIDDEN
                | ActivityInfo.CONFIG_NAVIGATION)) == 0;
    }

    void onConfigurationChanged(Configuration newConfig) {
        // A Bluetooth keyboard that drops out or comes back changes nothing about the picture, so its window is not
        // set up again: on a MediaTek tablet an HDR picture's dark tones changed for a moment each time (nightjar#360).
        if (onlyKeyboardChanged(newConfig)) {
            if (game.controllerHandler != null && !game.isFinishing()) game.keyboardInput.reportKeyboardLayout();
            return;
        }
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
            if (game.usbDriverBinder != null) game.usbDriverBinder.pauseRumble(inPictureInPicture || game.background.held());
            // Entering or leaving PiP changes whether the stream is in front for audio.
            followFocusForAudioForWindowState();
            if (inPictureInPicture) {
                game.darkSecondScreen.dismiss();
                game.isHidingOverlays = true;
                if (game.gameTouchControls != null) game.gameTouchControls.hideForPip(true);

                if (game.modernController != null) {
                    game.modernController.finishEditing(false);
                    if (game.modernController != null) game.modernController.hide();
                }
                game.touchInput.updateMicButton();
                game.touchInput.updateMenuButton();
                if (game.keyboardOverlay != null) {
                    game.keyboardInput.hideKeyboardOverlay();
                }
                game.keyboardInput.hidePcKeyboard();

                game.overlays.setPerformanceOverlayVisible(false);
                game.notificationOverlayView.setVisibility(View.GONE);
                game.overlays.dismissStreamMenuHint(false);
                game.callNotice.refresh();
                game.radialWheel.dismiss(false);
                game.magnifier.onOverlaysHidden();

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
                game.magnifier.onOverlaysHidden();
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
                    game.overlays.setPerformanceOverlayVisible(true);
                    game.overlays.reapplyCustomOverlayPosition();
                }

                game.notificationOverlayView.setVisibility(game.requestedNotificationOverlayVisibility);
                game.callNotice.refresh();

                // Enable sensors again after exiting PiP
                game.controllerHandler.enableSensors();
                if (game.audioHapticsEngine != null) {
                    game.audioHapticsEngine.setPaused(!game.hasWindowFocus());
                }

                // Update GameManager state to indicate we're out of PiP (gaming, non-interruptible)
                UiHelper.notifyStreamExitingPiP(game);
            }
        }
        game.videoOutput.updatePlaybackState();
        game.videoOutput.updateHdrMaxBrightness();
        game.videoOutput.updateHdrWindowColorMode();
        game.overlays.updateHardwareMetricsPolling();
    }

    /**
     * "System keys only in full screen": the grab follows the window. Keys held across the change go up first, so none
     * stays down on the PC once Android takes the keys back.
     */
    void reapplySystemKeys() {
        if (game.prefConfig == null || game.keyboardInput == null) return;
        // Toggled in the stream, the choice does not follow the window.
        if (!game.prefConfig.captureSystemKeys || !game.prefConfig.systemKeysFullscreenOnly
                || game.systemKeysToggled() != null) return;
        if (game.conn != null && game.touchInput != null) game.keyboardInput.releaseKeyboardInput();
        game.setMetaKeyCaptureState(game.grabbedInput && game.sendsSystemKeys());
    }

    /** The hotkey and the Control Center row: system keys to the PC, or kept on this device. */
    void toggleSystemKeys() {
        if (game.controllersOnly()) {
            game.messages.alert(R.string.stream_controllers_only, Toast.LENGTH_SHORT);
            return;
        }
        boolean toPc = !game.sendsSystemKeys();
        // What is held goes up first, an Alt or Win without opening anything on the PC.
        game.keyboardInput.releaseForSystemKeys();
        game.getIntent().putExtra(Game.EXTRA_SYSTEM_KEYS, toPc);
        game.setMetaKeyCaptureState(game.grabbedInput && toPc);
        game.messages.alert(toPc ? R.string.stream_system_keys_to_pc : R.string.stream_system_keys_here, Toast.LENGTH_SHORT);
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
        if (game.keyboardInput != null) {
            game.keyboardInput.setAccessibilityKeyTargetActive(hasFocus);
        }

        if (!hasFocus) {
            if (game.btRumblePermissionInFlight) {
                game.btRumbleLeftForeground = true;
            }
            // Android's own words about its full screen stand over the first game: the line waits until they are read.
            game.overlays.dismissStreamMenuHint(false);
            game.radialWheel.dismiss(true);
            game.touchInput.cancelTouchInput();
            game.keyboardInput.releaseKeyboardInput();
            game.touchInput.releaseMouseButtons();
            if (game.modernController != null) {
                game.modernController.releaseInput();
            }
        }
        if (game.controllerHandler != null) {
            boolean play = game.controllersPlay(hasFocus);
            // Whatever has the focus now may keep the release of what is held.
            if (play && !hasFocus) game.controllerHandler.releaseInput();
            game.controllerHandler.setInputEnabled(play && game.grabbedInput);
        }
        if (hasFocus && game.modernController != null) game.modernController.refreshGyro();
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
            // Back from the Control Center or another window, whose input the stream did not see.
            game.screenHold.noteInput();
            if (game.connected && game.streamMenu == null) {
                game.videoOutput.hideSystemUi(150);
                game.streamConnection.sayWayOut();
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
        // A reconnect in the call in which the player chose Keep playing. Had that call ended, the old screen would
        // have dropped the choice.
        GameLifecycle replaced = soundOwner;
        keepPlaying = replaced != null && replaced != this && replaced.keepPlaying;
        soundOwner = this;
        audioManager = (AudioManager) game.getSystemService(Context.AUDIO_SERVICE);
        if (audioManager == null) return;
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.S) {
            modeListener = this::onCallMode;
            audioManager.addOnModeChangedListener(
                    androidx.core.content.ContextCompat.getMainExecutor(game), modeListener);
        } else {
            mainHandler.post(callPoll);
        }
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.P
                && (game.prefConfig == null || !game.prefConfig.keepPlayingDuringCalls)) {
            spokenSound = new com.limelight.binding.audio.SpokenSound(audioManager, mainHandler, this::onSpokenOver);
        }
        int mode = audioManager.getMode();
        // Ringing hides the call that the old screen knows of and that still goes on.
        if (mode == AudioManager.MODE_RINGTONE && replaced != null && replaced != this && replaced.inCall) {
            mode = replaced.phoneCall ? AudioManager.MODE_IN_CALL : AudioManager.MODE_IN_COMMUNICATION;
        }
        onCallMode(mode);
        // The old screen may have silenced the engine for a call that is over. It no longer gives the sound back, and
        // before Android 10 nothing tells this one that it is in front.
        if (replaced != null) applyAudioFrontState(replaced.lastInFront);
    }

    /** The game's sound goes down while the assistant or a navigation app speaks, and comes back after it. */
    private void onSpokenOver(boolean speaking) {
        spokenOver = speaking;
        com.limelight.binding.audio.AndroidAudioRenderer audio = game.audioRenderer;
        if (audio == null) return;
        audio.setLocalVolume(streamVolume());
        // Dolby Digital goes to the receiver as it is: nothing here can lower it.
        if (speaking && audio.supportsLocalGain()) {
            game.messages.notice(game.getIntent().getStringExtra(Game.EXTRA_PC_UUID), com.limelight.computers.HostNotices.Notice.SPOKEN_OVER,
                    game.getString(R.string.spoken_over_stream));
        }
    }

    /** The stream's volume on this device, from 0 to 1. */
    float streamVolume() {
        return game.localStreamVolumePct / 100f * (spokenOver ? com.limelight.binding.audio.SpokenSound.GAME_VOLUME : 1f);
    }

    /** With the stream: nothing is left to lower, and the volume is whole again. */
    void stopSpokenSound() {
        if (spokenSound != null && Build.VERSION.SDK_INT >= Build.VERSION_CODES.P) spokenSound.stop();
        spokenSound = null;
    }

    /** Releases the call watch: focus abandoned, mode listener/poll stopped, call mutes undone. */
    void stopCallAudioWatch() {
        stopCallAudioWatch(false);
    }

    private void stopCallAudioWatch(boolean tearingDown) {
        mainHandler.removeCallbacks(callPoll);
        if (audioManager != null && modeListener != null && Build.VERSION.SDK_INT >= Build.VERSION_CODES.S) {
            audioManager.removeOnModeChangedListener(modeListener);
        }
        modeListener = null;
        stopSpokenSound();
        abandonTransientAudioFocus();
        audioManager = null;
        if (tearingDown) {
            mutedMicForCall = false;
        } else {
            restoreMicAfterCall();
            game.callNotice.update(false, false);
        }
        inCall = phoneCall = keepPlaying = false;
        if (callMuted || audioFocusMuted) {
            callMuted = false;
            audioFocusMuted = false;
            if (!tearingDown) applyAudioFrontState(lastInFront);
        }
    }

    /**
     * The engine's sound is back for the next stream. This one may play on for seconds while a controller or a USB
     * device is released, so after a call silenced it that waits until {@code latest} for the stream's end.
     */
    private void giveSoundBack(long latest) {
        Thread stopping = game.connectionStopThread;
        if (stopping != null && stopping.isAlive() && android.os.SystemClock.uptimeMillis() < latest) {
            lastInFront = true;
            mainHandler.postDelayed(() -> giveSoundBack(latest), SOUND_BACK_CHECK_MS);
            return;
        }
        awayMuted = false;
        applyAudioFrontState(true);
        if (soundOwner == this) soundOwner = null;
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
     * restart microphone capture needlessly). If they muted it again after that, it
     * stays muted. A mute the user set before the call never sets
     * {@code mutedMicForCall} and is never undone. Nor is that of a controller the
     * PC muted and that left during the call.
     */
    private void restoreMicAfterCall() {
        if (awayMuted || !mutedMicForCall) return;
        mutedMicForCall = false;
        if (game.conn != null && game.conn.isMicrophoneMuted() && game.conn.microphoneMutes() == callMute
                && !game.conn.controllerLeftMuted()) {
            game.conn.setMicrophoneMuted(false);
        }
    }

    /**
     * Whether the next stream of this session starts with the microphone muted. A call's own mute
     * ends with the call, which the next stream watches itself: carried over, it would look like
     * the user's and stay. A controller the PC muted stays muted, also when it did so in the call.
     */
    boolean microphoneMutedForReconnect() {
        return mutedMicForCall && game.conn.microphoneMutes() == callMute
                ? game.conn.isMicrophoneMutedByController() : game.conn.isMicrophoneMutedForReconnect();
    }

    // On the main thread (mode listener executor, or the poll above).
    private void onCallMode(int mode) {
        // The phone rings during a call, which goes on meanwhile.
        if (mode == AudioManager.MODE_RINGTONE && inCall) return;
        boolean phoneCallBegins = !phoneCall && MicOnlySession.isPhoneCall(mode);
        inCall = MicOnlySession.isCall(mode);
        phoneCall = MicOnlySession.isPhoneCall(mode);
        // The choice ends with the call it was made in, and with a phone call that comes in between.
        if (!inCall || phoneCall) keepPlaying = false;
        // The player may have turned the microphone on again during the voice chat before it.
        if (phoneCallBegins && callMuted) muteMicForCall();
        followCall();
    }

    /** Keep playing: a call in another app no longer pauses the sound and the microphone. A phone call always does. */
    void keepPlayingDuringCall() {
        if (!inCall || phoneCall) return;
        LimeLog.info("Keep playing during this call");
        keepPlaying = true;
        followCall();
    }

    private void followCall() {
        boolean keeps = keepPlaying || (game.prefConfig != null && game.prefConfig.keepPlayingDuringCalls);
        boolean paused = inCall && (phoneCall || !keeps);
        if (paused != callMuted) pauseForCall(paused);
        game.callNotice.update(paused && playsOrRecords(), !phoneCall);
    }

    // Without sound and without a microphone there is nothing to say.
    private boolean playsOrRecords() {
        if (game.prefConfig == null) return true;
        boolean plays = !game.prefConfig.muteAudio && (game.app == null || game.app.getRole() != NvApp.Role.INPUT_ONLY);
        return plays || game.prefConfig.enableMic;
    }

    private void pauseForCall(boolean paused) {
        callMuted = paused;
        LimeLog.info(paused ? "A call is on: silencing stream audio and the microphone"
                : "The call ended or the player keeps playing: stream audio and microphone restored");
        if (paused) {
            requestTransientAudioFocus();
            muteMicForCall();
        } else {
            abandonTransientAudioFocus();
            restoreMicAfterCall();
        }
        applyAudioFrontState(lastInFront);
    }

    private void muteMicForCall() {
        if (game.conn == null || game.conn.isMicrophoneMuted()) return;
        game.conn.setMicrophoneMuted(true);
        mutedMicForCall = true;
        callMute = game.conn.microphoneMutes();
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
        if (soundOwner != null && soundOwner != this) return;
        boolean muted = (!inFront && game.prefConfig != null && game.prefConfig.muteOnFocusLoss)
                || awayMuted || callMuted || audioFocusMuted;
        soundSilenced = muted;
        silenceControllerSpeaker();
        // Every screen sets it whenever it gains or loses the front: a stream screen that takes over from another
        // (a recovery hand-off) never trusts an older screen to have cleared it.
        if (!com.limelight.nvstream.jni.NightjarJni.isAvailable()) return;
        if (muted != backgroundMuted) LimeLog.info("Mute in background: " + (muted ? "silenced" : "sound back"));
        backgroundMuted = muted;
        com.limelight.nvstream.jni.NightjarJni.setBackgroundAudioMuted(muted);
        engineMuted = muted;
    }

    /**
     * The controller speaker of a host that sends only its sound plays past the engine and the audio renderer,
     * so everything that silences those reaches it here. Again whenever one of them changes.
     */
    void silenceControllerSpeaker() {
        if (soundOwner != null && soundOwner != this) return;
        com.limelight.binding.input.driver.DualSenseController.muteStreamSound(soundSilenced
                || game.localStreamMuted || game.localStreamVolumePct == 0
                || (game.prefConfig != null && game.prefConfig.muteAudio));
    }

    /** Whether a call on this device keeps the stream silent, which has its own words and way out. */
    boolean callSilencesSound() {
        return callMuted || audioFocusMuted;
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
        game.videoOutput.screens.look();
        game.videoOutput.scheduleReconfigureCheck();

        // Correct the system UI visibility flags
        game.videoOutput.hideSystemUi(50);
    }

    void onDestroy() {
        com.limelight.binding.video.DecoderBenchmark.setStreamActive(game, false);
        DualScreen.end(game);
        game.darkSecondScreen.release();
        game.safeArea.detach();
        if (game.nativeMenuThread != null) game.nativeMenuThread.shutdownNow();
        if (game.streamHealthThread != null) game.streamHealthThread.shutdownNow();
        game.stagedExitController.onDestroy();
        // A message still waiting for its turn would show over the screen after the stream.
        game.messages.dropWaiting();
        game.streamConnection.stopConnection();
        boolean silenced = awayMuted || callSilencesSound();
        stopCallAudioWatch(true);
        giveSoundBack(silenced ? android.os.SystemClock.uptimeMillis() + GameConnection.STOP_REPORT_MS : 0);
        if (game.keyboardInput != null) {
            game.keyboardInput.setAccessibilityKeyTargetActive(false);
            game.keyboardInput.cancelShortcutReleases();
        }
        game.streamConnection.dropAllCovers();
        game.streamConnection.clearVideoActive();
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
        game.streamConnection.dismissConnecting();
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
        game.keyboardPanHandler.removeCallbacksAndMessages(null);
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
        if (game.btHidRumbleCompanion != null) {
            game.btHidRumbleCompanion.stop();
            game.btHidRumbleCompanion = null;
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
        if (game.streamRecovery.handedOffInPlace) return;
        // singleTask can deliver a new shortcut launch to a stream still visible in PiP.
        game.touchInput.setInputGrabState(false);
        game.streamConnection.stopConnection();
        game.streamRecovery.handOff(new Intent(intent));
    }

    // A call and an app switch can overlap. They share the original mute and its generation:
    // neither one can unmute while the other is still active, or override a player's later mute.
    void silenceForAppSwitch() {
        awayMuted = true;
        game.conn.blockMicrophoneUnmute(true);
        muteMicForCall();
        applyAudioFrontState(false);
        restoreInputOnResume |= game.grabbedInput;
        game.touchInput.setInputGrabState(false);
        if (game.controllerHandler != null) {
            game.controllerHandler.setInputEnabled(false);
            game.controllerHandler.holdGameOutput(true);
        }
        if (game.usbDriverBinder != null) game.usbDriverBinder.pauseRumble(true);
        if (game.clipboardSync != null) game.clipboardSync.pauseForAppSwitch();
    }

    void restoreAfterAppSwitch() {
        awayMuted = false;
        game.conn.blockMicrophoneUnmute(false);
        if (!callMuted) restoreMicAfterCall();
        applyAudioFrontState(lastInFront);
        if (game.controllerHandler != null) game.controllerHandler.holdGameOutput(false);
        if (game.usbDriverBinder != null) game.usbDriverBinder.pauseRumble(game.isInPictureInPictureMode());
        if (game.clipboardSync != null) game.clipboardSync.resumeAfterAppSwitch(game.hasWindowFocus());
        restoreInput();
    }

    /** Home can cancel the queued menu action before focus returns. The stream still needs its controls back. */
    void rememberMenuInput() {
        restoreInputOnResume |= game.restoreInputAfterMenu;
        game.restoreInputAfterMenu = false;
    }

    void restoreInput() {
        if (game.background.held()) return;
        if (restoreInputOnResume && game.connected) game.touchInput.setInputGrabState(true);
        restoreInputOnResume = false;
    }

    void onResume() {
        game.foreground = true;
        game.screenHold.noteInput();
        if (game.connected) game.darkSecondScreen.update();
        if (game.streamGuests != null) game.streamGuests.resumed();
        if (game.keyboardInput != null && game.desktopWindowFocused) {
            game.keyboardInput.setAccessibilityKeyTargetActive(true);
        }
        game.background.resume();
        game.callNotice.refresh();
        if (game.audioHapticsEngine != null) {
            game.audioHapticsEngine.setPaused(false);
        }
        game.bluetoothRumbleQuestion.onResume();
        game.usbControllerPrompt.resume();
        if (!game.usbDriverReleased
                && com.limelight.binding.input.BluetoothRumblePermission.hasBluetoothConnect(game)) {
            if (game.steamControllerBleManager != null) {
                game.steamControllerBleManager.start();
            }
            if (game.controllerHandler != null
                    && com.limelight.binding.input.haptics.BluetoothHidRumbleCompanion.hasPermission(game)) {
                if (game.controllerHandler.rumbleNeedsBluetoothPermission()) {
                    com.limelight.binding.input.BluetoothRumblePermission.granted(game);
                    game.controllerHandler.bluetoothPermissionGranted();
                }
                if (game.btHidRumbleCompanion != null) {
                    game.btHidRumbleCompanion.start();
                }
            }
        }
        if (Build.VERSION.SDK_INT < Build.VERSION_CODES.Q) applyAudioFrontState(true);
        game.videoOutput.updatePlaybackState();
        game.videoOutput.updateHdrMaxBrightness();
        game.videoOutput.armHdrRecomposition();
        if (AutoQuickSuspendPolicy.shouldDeferResumeForKeyguard(
                game.autoSuspendedForSleep, !unlockedSinceSleep && game.isKeyguardLocked())
                && (game.stoppedStreamResumeIntent != null || game.connected)) {
            LimeLog.info("Auto Quick Suspend: deferring resume until device is unlocked");
            mainHandler.removeCallbacks(unlockCheck);
            mainHandler.postDelayed(unlockCheck, AutoQuickSuspendPolicy.UNLOCK_CHECK_MS);
            return;
        }
        game.sleepSuspendAttempted = false;
        // The lock screen was asked about just above.
        if (game.streamRecovery.resumeStoppedStreamIfNeeded(true)) {
            game.recoveryCancelledOnPause = false;
            restoreInputOnResume = false;
            return;
        }
        resumeFromSleepIfNeeded();
        if (game.recoveryCancelledOnPause && !game.connected && !game.isFinishing()) {
            game.displayedFailureDialog = true;
            game.streamConnection.stopConnection();
            game.streamConnection.dismissConnecting();
            game.streamRecovery.showReconnectDialog(R.string.conn_terminated_title,
                    game.getString(R.string.stream_recovery_paused));
        }
        game.recoveryCancelledOnPause = false;
        restoreInput();
        if (game.modernController != null) game.modernController.refreshGyro();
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
        game.usbControllerPrompt.pause();
        game.darkSecondScreen.dismiss();
        if (game.btRumblePermissionInFlight) {
            game.btRumbleLeftForeground = true;
        }
        if (game.keyboardInput != null) {
            game.keyboardInput.setAccessibilityKeyTargetActive(false);
        }
        mainHandler.removeCallbacks(unlockCheck);
        game.callNotice.refresh();
        if (game.modernController != null) game.modernController.refreshGyro();
        maybeAutoSuspendForSleep(game.isScreenInteractive());
        if (game.audioHapticsEngine != null) {
            game.audioHapticsEngine.setPaused(true);
        }
        if (Build.VERSION.SDK_INT < Build.VERSION_CODES.Q) applyAudioFrontState(false);
        game.videoOutput.updatePlaybackState();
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
            rememberMenuInput();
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
        game.darkSecondScreen.dismiss();
        if (game.keyboardInput != null) {
            game.keyboardInput.setAccessibilityKeyTargetActive(false);
        }
        game.overlays.unregisterBatteryReceiver();
        if (game.adaptiveLayout != null) game.adaptiveLayout.stop();
        maybeAutoSuspendForSleep(game.isScreenInteractive());
        game.streamRecovery.rememberStreamForResume(true);

        if (game.streamMenu != null) {
            game.streamMenu.dismiss();
        }

        game.streamConnection.dismissConnecting();
        SpinnerDialog.closeDialogs(game);
        Dialog.closeDialogs(game);

        if (game.modernController != null) {
            game.modernController.finishEditing(false);
        }
        if (game.modernController != null) {
            game.modernController.clearTransientPreset();
            game.modernController.hide();
        }
        if (game.micButton != null) game.micButton.setSuppressed(true);
        if (game.menuButton != null) game.menuButton.setShown(false);

        if (game.conn != null) {
            game.displayedFailureDialog = true;
            game.streamConnection.stopConnection();
            game.videoOutput.refresh.releaseHdrMode();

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
     * Back: shows the reconnect screen in place of a held last picture, leaves the layout editor (confirming when edits are unsaved), per-game touch controls
     * move mode, Desktop Controls, the PC keyboard or the system keyboard, else opens the menu,
     * focused when a controller or remote sent it. Returns true if consumed.
     */
    boolean onBack(boolean byController) {
        if (game.streamRecovery.endHoldEarly()) {
            return true;
        } else if (game.modernController != null && game.modernController.isEditing()) {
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

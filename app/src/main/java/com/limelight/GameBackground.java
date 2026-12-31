/** A short app switch keeps the established stream, but never its microphone, sound or controls. */
package com.limelight;

import android.app.ActivityManager;
import android.content.Context;
import android.os.Build;
import android.os.SystemClock;
import android.view.Surface;

import com.limelight.nvstream.http.NvApp;
import com.limelight.pin.PinGate;
import com.limelight.preferences.LinkGate;
import com.limelight.ui.UiSoundscape;

/** Owned by one Game. All callbacks, including the service and SurfaceHolder's, run on the main thread. */
final class GameBackground {
    // Leave room under Android's three-minute short-service deadline for a normal connection stop.
    static final long GRACE_MS = 120_000;
    private final Game game;
    private final Runnable timeout = this::expire;
    private long deadline;
    private boolean stopped;
    private final Runnable lowerBitrate = this::lowerBitrate;
    private boolean detached;
    private Runnable pendingPacket;
    private String packedFailure;
    private ActivityManager.AppTask shownTask;

    GameBackground(Game game) {
        this.game = game;
    }

    boolean held() { return deadline != 0; }

    boolean canHoldForAppSwitch() {
        return game.connected && game.conn != null && !game.streamConnection.streamEnding()
                && game.surfaceCreated && game.videoSurface != null && game.decoderRenderer != null
                && (Build.VERSION.SDK_INT >= Build.VERSION_CODES.UPSIDE_DOWN_CAKE || game.decoderRenderer.canHideOutput())
                && game.decoderRenderer.hasShownVideo() && !game.isInPictureInPictureMode()
                && !game.isFinishing() && !game.isDestroyed() && !game.isChangingConfigurations()
                && !game.displayedFailureDialog && !game.recoveryHandoffInProgress && !game.recoveryCancelledOnPause
                && !game.autoSuspendedForSleep && game.isScreenInteractive() && !game.isKeyguardLocked()
                && game.app != null && game.app.getRole() == NvApp.Role.STREAM && !game.app.isControlAction()
                && !game.app.isSmallStreamInputOnly() && !(game instanceof GameSplitSide)
                && !DualScreen.isSecond(game.getIntent()) && game.prefConfig != null && !game.prefConfig.dualScreen
                && game.externalPresentation == null && !game.outputSwitchPending && (game.usbForwarding == null || !game.usbForwarding.busy())
                && !PinGate.lockOn(game);
    }

    // Surface destruction can be first, before onStop. Only the first callback starts the clock.
    private boolean hold() {
        if (held()) return true;
        if (game.foreground || !canHoldForAppSwitch()) return false;
        deadline = SystemClock.elapsedRealtime() + GRACE_MS;
        if (!GameBackgroundService.start(game, this)) {
            deadline = 0;
            return false;
        }
        game.decoderRenderer.setInView(false);
        game.lifecycle.silenceForAppSwitch();
        game.bitrateHandler.postDelayed(lowerBitrate, 1000);
        game.bitrateHandler.postDelayed(timeout, GRACE_MS);
        showLiveTask();
        return true;
    }

    private void lowerBitrate() {
        // A 0x553C write takes bitrate control until disconnect. Only borrow an already
        // client-held bitrate, never displace the PC's or the player's automatic controller.
        if (held() && !game.foreground && game.connected && game.rateChanges != null
                && game.bitrateKept && game.adaptation.clientTookBitrate && !game.hostActionInProgress
                && !game.adaptation.automaticBitrateOn() && game.adaptiveQuality == null
                && game.rateChanges.lowerWhileAway(game.currentBitrate, SystemClock.uptimeMillis())) {
            game.adaptation.scheduleRateChangeExpiry();
        }
    }

    boolean onStop() {
        if (!hold()) return false;
        stopped = true;
        if (game.adaptiveLayout != null) game.adaptiveLayout.stop();
        return true;
    }

    void onStart() { stopped = false; }

    boolean detachSurface() {
        if (!hold()) return false;
        // Pre-Android 14 SurfaceViews always lose their surface when hidden. If the codec cannot
        // change targets, the caller follows the normal stop and resume-only recovery path.
        detached = game.decoderRenderer.hideOutput();
        return detached;
    }

    boolean attachSurface(Surface surface) {
        if (!detached) return true;
        if (!game.decoderRenderer.showOutput(surface)) {
            expire();
            return false;
        }
        detached = false;
        resume();
        return true;
    }

    // A worker can finish after Home, even before onStop starts the hold.
    void packetFinished(long generation, int result, java.util.function.LongPredicate accept) {
        if (!game.connected || game.streamConnection.streamEnding() || game.isFinishing()
                || game.isDestroyed()) return;
        if (!game.foreground || held()) {
            pendingPacket = () -> packetFinished(generation, result, accept);
            return;
        }
        if (!accept.test(generation)) return;
        if ((result & 2) != 0) {
            game.messages.alert(R.string.doctor_packets_save_failed, android.widget.Toast.LENGTH_LONG);
        }
        // The reconnect without full chroma (resumePending) brings the new packet size too: the next stream takes it.
        if ((result & 1) != 0 && packedFailure == null) game.streamRecovery.reconnectStream(false, true);
    }

    /**
     * Packed full chroma stopped with the stream out of view or covered, where nothing can reconnect: the return does,
     * without it. False in front, without a stream to come back to, or with the next start already on its way.
     */
    boolean keepPackedFailure(String reason) {
        if ((game.foreground && !held()) || !game.connected || game.displayedFailureDialog
                || game.streamConnection.streamEnding() || game.stoppedStreamResumeIntent != null
                || game.pendingRecovery != null || game.recoveryHandoffInProgress) return false;
        LimeLog.warning("Packed full chroma stopped while away: " + reason);
        packedFailure = reason;
        return true;
    }

    private void resumePending() {
        Runnable pending = pendingPacket;
        pendingPacket = null;
        if (pending != null) pending.run();
        String reason = packedFailure;
        packedFailure = null;
        if (reason != null) game.streamRecovery.onPackedChromaFailure(reason);
    }

    private void resumeBitrate() {
        if (game.connected && game.rateChanges != null) {
            game.rateChanges.restoreAfterAway(SystemClock.uptimeMillis());
            game.adaptation.scheduleRateChangeExpiry();
        }
    }

    void resume() {
        if (!game.foreground) return;
        if (!held()) {
            resumeBitrate();
            resumePending();
            return;
        }
        if (SystemClock.elapsedRealtime() >= deadline || !game.connected || game.streamConnection.streamEnding()
                || !game.isScreenInteractive() || game.isKeyguardLocked()) {
            expire();
        } else if (!detached) {
            resumeBitrate();
            clear();
            game.lifecycle.restoreAfterAppSwitch();
            resumePending();
        }
    }

    // The usual stop remembers only the running game, and only if recovery was enabled.
    void expire() {
        if (!held()) return;
        game.streamConnection.playerLeft();
        game.lifecycle.onStopAfterLinkGate();
        // On a slow return the timeout can catch us waiting for a replacement surface.
        if (game.foreground) game.bitrateHandler.post(game.streamRecovery::resumeStoppedStreamIfNeeded);
    }

    // The notification leaves the stream. It never gives permission to quit a game on the PC.
    void leave() {
        if (!held()) return;
        game.streamConnection.playerLeft();
        game.displayedFailureDialog = true;
        game.stoppedStreamResumeIntent = null;
        if (game.connected && game.conn != null) game.conn.announceDisconnect();
        game.streamConnection.stopConnection();
        game.finish();
    }

    void stopping() {
        pendingPacket = null;
        if (packedFailure != null) {
            // Ended before the player came back: whatever starts this stream again leaves full chroma out.
            packedFailure = null;
            game.getIntent().putExtra(Game.EXTRA_PACKED_OFF, true);
            if (game.stoppedStreamResumeIntent != null) game.stoppedStreamResumeIntent.putExtra(Game.EXTRA_PACKED_OFF, true);
        }
        if (!held()) return;
        clear();
        // onStop deferred these while the stream was alive. A return already took the gate again.
        if (stopped) {
            UiSoundscape.resumeAfterStream(game);
            LinkGate.release(game, game);
        }
    }

    private void clear() {
        deadline = 0;
        if (game.decoderRenderer != null) game.decoderRenderer.setInView(true);
        game.bitrateHandler.removeCallbacks(lowerBitrate);
        detached = false;
        game.bitrateHandler.removeCallbacks(timeout);
        GameBackgroundService.stop(game, this);
        if (shownTask != null) {
            try {
                shownTask.setExcludeFromRecents(true);
            } catch (RuntimeException ignored) {
                // The system can remove the task itself.
            }
            shownTask = null;
        }
    }

    // A standalone stream normally hides its task. Keep a way back even if notifications are off.
    // A stream started in the library's task already has one and must never change its visibility.
    private void showLiveTask() {
        if (!game.isTaskRoot()) return;
        try {
            ActivityManager manager = (ActivityManager) game.getSystemService(Context.ACTIVITY_SERVICE);
            for (ActivityManager.AppTask task : manager.getAppTasks()) {
                ActivityManager.RecentTaskInfo info = task.getTaskInfo();
                if (info.id == game.getTaskId() && game.getComponentName().equals(info.baseActivity)) {
                    task.setExcludeFromRecents(false);
                    shownTask = task;
                    break;
                }
            }
        } catch (RuntimeException unavailable) {
            LimeLog.info("The live stream could not be shown in Recents");
        }
    }
}

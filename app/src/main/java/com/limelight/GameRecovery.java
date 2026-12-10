package com.limelight;

import com.limelight.binding.video.PackedFallback;
import com.limelight.binding.video.MediaCodecDecoderRenderer;
import com.limelight.nvstream.AdaptiveQualityController;
import com.limelight.nvstream.NvConnection;
import com.limelight.nvstream.http.ComputerDetails;
import com.limelight.nvstream.http.NvApp;
import com.limelight.nvstream.http.NvHTTP;
import com.limelight.nvstream.jni.MoonBridge;
import com.limelight.nvstream.jni.NightjarJni;
import com.limelight.nvstream.jni.NightjarPolicyJni;
import com.limelight.utils.LaunchSource;
import com.limelight.ui.NavigationDialogBuilder;
import android.content.ComponentName;
import android.content.Intent;
import android.os.SystemClock;
import android.widget.Toast;

/** Getting a dropped or stopped stream back: automatic recovery and reconnects, the trip budget, resuming a stopped stream, the packed-chroma fallback, the route to the host and the reconnect dialog. */
final class GameRecovery {
    private final Game game;

    GameRecovery(Game game) {
        this.game = game;
    }

    private long connectedAt = -1;
    // How long the stream had been connected when the user's trip began, carried by its resume.
    private long connectedBeforeTrip;

    // Volatile: a recovery's route wait on its worker stops when this changes.
    private volatile int recoveryGeneration;

    // The replacement stream a queued recovery will start; a packed-chroma failure meanwhile marks it.
    private Intent pendingRecoveryIntent;

    private static final String EXTRA_OUTPUT_RESUME_ONLY = "rubylight.outputResumeOnly";

    // This start joins the game the PC runs, also another device's. Only the press that asked for it does.
    static final String EXTRA_JOIN_RUNNING = Game.EXTRA_JOIN_RUNNING;

    private static final String EXTRA_RECOVERY_ATTEMPTS = "RecoveryAttempts";

    private boolean reconnectResumesOnly;

    private static final String EXTRA_RECOVERY_STARTED = "RecoveryStarted";

    // An earlier connection of this automatic reconnect chain showed video (videoStarted).
    private static final String EXTRA_RECOVERY_VIDEO = "RecoveryVideoShown";

    // The bitrate an automatic reconnect keeps (putSessionBitrate): one the player set in the stream menu, or
    // the rate automatic bitrate had cut to.
    static final String EXTRA_RECOVERY_MANUAL_BITRATE = "rubylight.recoveryManualBitrate";
    static final String EXTRA_RECOVERY_AUTO_BITRATE = "rubylight.recoveryAutoBitrate";
    // The step automatic quality had reached, {width, height, fps}, which an automatic reconnect returns to.
    static final String EXTRA_RECOVERY_QUALITY_STEP = "rubylight.recoveryQualityStep";

    // The packet size a reconnect carries and the network that negotiated it (NvConnection.resumePacketSize
    // and resumePacketNetwork): a resume-only start keeps the size only on that network.
    static final String EXTRA_RECOVERY_PACKET_SIZE = "rubylight.recoveryPacketSize";
    static final String EXTRA_RECOVERY_PACKET_NETWORK = "rubylight.recoveryPacketNetwork";

    // On a resume after the user's own trip away: the failure budget {attempts, started, left at,
    // connected for} as the trip began, which the resumed activity starts with.
    private static final String EXTRA_TRIP_BUDGET = "rubylight.tripBudget";

    void rememberMicrophoneMute() {
        if (game.conn != null && (game.connected || game.connecting)) {
            game.getIntent().putExtra(Game.EXTRA_MICROPHONE_MUTED, game.conn.isMicrophoneMutedForReconnect());
        }
    }

    void restoreMicrophoneMute() {
        // This is session state, applied before controller binding or native capture can start.
        game.conn.setMicrophoneMuted(game.getIntent().getBooleanExtra(Game.EXTRA_MICROPHONE_MUTED, false));
    }

    /** The stream started again, {@code why} (a {@link LaunchSource}); the log keeps the start that opened it. */
    private Intent createStreamHandoffIntent(String why) {
        rememberMicrophoneMute();
        Intent again = LaunchSource.put(new Intent(game.getIntent()), LaunchSource.again(why, game.getIntent()));
        // The game this start replaced may be long gone: another device's could be running by now.
        again.removeExtra(Game.EXTRA_REPLACED_APP_NAME);
        // Only a resume after the user's trip carries them; any other start spends the budget it has.
        again.removeExtra(EXTRA_TRIP_BUDGET);
        again.removeExtra(Game.EXTRA_TRIP_RESUME_STARTED);
        // Only the press that asked for it joins: a recovery checks what it finds.
        again.removeExtra(EXTRA_JOIN_RUNNING);
        putSessionBitrate(again, false);
        if (game.conn != null) {
            again.putExtra(EXTRA_RECOVERY_PACKET_SIZE, game.conn.resumePacketSize())
                    .putExtra(EXTRA_RECOVERY_PACKET_NETWORK, game.conn.resumePacketNetwork());
        }
        return again;
    }

    private Intent createReconnectIntent() {
        return createReconnectIntent(game.outputSwitchPending);
    }

    /** {@code resumeOnly}: joins the running game or fails, as an output change does; it never starts one. */
    private Intent createReconnectIntent(boolean resumeOnly) {
        Intent retry = createStreamHandoffIntent(LaunchSource.RECONNECT);
        retry.removeExtra(EXTRA_RECOVERY_ATTEMPTS);
        retry.removeExtra(EXTRA_RECOVERY_STARTED);
        retry.removeExtra(Game.EXTRA_RECOVERY_MEDIA_FAILURE);
        retry.removeExtra(EXTRA_RECOVERY_VIDEO);
        retry.removeExtra(EXTRA_OUTPUT_RESUME_ONLY);
        if (resumeOnly) {
            if (game.app == null || game.app.isControlAction()) return null;
            if (game.app.getRole() == NvApp.Role.STREAM) {
                // Output changes only move the existing stream. Resolve Resume/Running
                // Game tiles to the actual game so a changed host session is rejected
                // by NvConnection's existing resume-only checks, never launched/quit.
                int resumeId = game.recoveryAppId != 0 ? game.recoveryAppId :
                        game.app.getControl() == NvApp.Control.NONE ? game.app.getAppId() : 0;
                if (resumeId == 0) return null;
                retry.putExtra(Game.EXTRA_APP_ID, resumeId)
                        .putExtra(Game.EXTRA_APP_UUID, game.recoveryAppId != 0 ? game.recoveryAppUuid : game.app.getAppUuid())
                        .putExtra(EXTRA_OUTPUT_RESUME_ONLY, true);
            }
            // Remote Monitor retains its dedicated view-only host operation.
        }
        return retry;
    }

    void reconnectStream() {
        reconnectStream(false, game.outputSwitchPending);
    }

    /**
     * {@code behindPin}: the new stream waits behind the PIN screen. This screen is gone by then, since it cannot start
     * anything once that screen has stopped it, and leaving the PIN screen without the PIN goes back to the library.
     * {@code resumeOnly}: see {@link #createReconnectIntent}.
     */
    void reconnectStream(boolean behindPin, boolean resumeOnly) {
        if (game.recoveryHandoffInProgress || game.isFinishing() || game.isDestroyed()) return;
        startReconnect(behindPin, createReconnectIntent(resumeOnly), resumeOnly);
    }

    /**
     * Stream here too: the new stream joins the game the PC runs, also another device's, through a {@code /resume} that
     * fails if no game runs. {@code appId} and {@code appUuid} name that game when the PC said; otherwise the one this
     * stream showed. With neither there is nothing to name, as for a resume-only start.
     */
    void joinRunningGame(boolean behindPin, int appId, String appUuid) {
        if (game.recoveryHandoffInProgress || game.isFinishing() || game.isDestroyed()) return;
        Intent retry = null;
        int joinId = appId != 0 ? appId : game.recoveryAppId != 0 ? game.recoveryAppId :
                game.app != null && game.app.getControl() == NvApp.Control.NONE ? game.app.getAppId() : 0;
        if (joinId != 0) {
            retry = createReconnectIntent(false)
                    .putExtra(Game.EXTRA_APP_ID, joinId)
                    .putExtra(Game.EXTRA_APP_UUID, appId != 0 ? appUuid : game.recoveryAppId != 0 ? game.recoveryAppUuid : game.app.getAppUuid())
                    .putExtra(EXTRA_JOIN_RUNNING, true);
        }
        startReconnect(behindPin, retry, true);
    }

    /** Once per press: a screen the system re-creates from this intent checks what it finds. */
    boolean isJoinRunningStream() {
        boolean join = game.getIntent().getBooleanExtra(EXTRA_JOIN_RUNNING, false);
        game.getIntent().removeExtra(EXTRA_JOIN_RUNNING);
        joinedRunning = join;
        return join;
    }

    // What isJoinRunningStream found for this start, for a restart of the same start.
    private boolean joinedRunning;

    /** The user left while a press waited for the PC: the Reconnect prompt on the way back stands in for it, and like it never starts a game. */
    void leftDuringPress() {
        game.recoveryCancelledOnPause = true;
        reconnectResumesOnly = true;
    }

    private void reconnectFromPrompt() {
        if (reconnectResumesOnly) {
            reconnectStream(com.limelight.pin.PinGate.needsPinForStream(game, game.getIntent().getStringExtra(Game.EXTRA_PC_UUID)), true);
        } else {
            reconnectStream();
        }
    }

    /** How long a new start waits for the old connection to end before it says so instead of waiting on. */
    long stopWaitMs = 10_000;

    private void startReconnect(boolean behindPin, final Intent retry, boolean resumeOnly) {
        startReconnect(behindPin, retry, resumeOnly, game.getString(R.string.stream_reconnecting));
    }

    private void startReconnect(boolean behindPin, final Intent retry, boolean resumeOnly, String connectingText) {
        game.stoppedStreamResumeIntent = null;
        if (retry == null) {
            // A press names a game that is gone; an output change ends as quietly as it did.
            if (resumeOnly && !game.outputSwitchPending) {
                game.messages.alert(R.string.stream_recovery_session_changed, Toast.LENGTH_LONG);
            }
            game.streamConnection.stopConnection();
            game.finish();
            return;
        }
        game.displayedFailureDialog = true;
        game.touchInput.setInputGrabState(false);
        game.streamConnection.stopConnection();
        retry.putExtra(Game.EXTRA_MICROPHONE_MUTED, game.getIntent().getBooleanExtra(Game.EXTRA_MICROPHONE_MUTED, false));
        final Thread stopping = game.connectionStopThread;
        final int generation = game.foregroundGeneration;
        final int recovery = recoveryGeneration;
        game.spinner = game.streamConnection.showConnecting(connectingText);
        game.recoveryHandoffInProgress = true;
        final long stopWait = stopWaitMs;
        new Thread(() -> {
            if (stopping != null) {
                try {
                    // Bounded: an old connection that never ends must not keep this screen up for good.
                    stopping.join(stopWait);
                } catch (InterruptedException e) {
                    Thread.currentThread().interrupt();
                    return;
                }
            }
            game.runOnUiThread(() -> {
                if (game.foreground && generation == game.foregroundGeneration && recovery == recoveryGeneration &&
                        !game.isFinishing() && !game.isDestroyed()) {
                    game.recoveryHandoffInProgress = false;
                    if (stopping != null && stopping.isAlive()) {
                        // Never overlap the native global connection with a previous stop.
                        LimeLog.warning("The previous connection did not end within " + stopWait + " ms; not starting over it");
                        if (game.spinner != null) { game.spinner.dismiss(); game.spinner = null; }
                        showReconnectDialog(R.string.conn_error_title, game.getString(R.string.stream_stop_timeout));
                        return;
                    }
                    handOff(behindPin ? com.limelight.pin.PinLockActivity.forResume(game, retry, game.pcName) : retry);
                }
            });
        }, "Stream reconnect").start();
    }

    /**
     * Replaces this stream screen with {@code next}: a new stream, or the PIN screen in front of one. A stream alone in
     * its task (a shortcut's or a frontend's, or one an earlier hand-off started) in split screen or another window
     * that is not picture-in-picture starts {@code next} in that task and finishes after. Finishing first emptied the
     * task, so Android closed split screen and put the new stream's task behind the home screen: its stream stopped as
     * it was paused, or Android removed the task before it started, as it does with a task excluded from Recents
     * there (Retroid, Android 13). Anywhere else this screen finishes first, as before, so the singleTask start makes a
     * new stream rather than handing this one a new intent.
     */
    void handOff(Intent next) {
        boolean multiWindow = game.isInMultiWindowMode();
        boolean pictureInPicture = game.isInPictureInPictureMode();
        boolean inPlace = handsOffInPlace(game.isTaskRoot(), multiWindow, pictureInPicture);
        Intent start = handOffIntent(next, game.getComponentName(), inPlace);
        if (inPlace) {
            game.startActivity(start);
            game.finishNow();
        } else {
            game.finishNow();
            game.startActivity(start);
        }
    }

    /** Whether {@link #handOff} starts the next screen in this stream's own task before this one finishes. */
    static boolean handsOffInPlace(boolean taskRoot, boolean multiWindow, boolean pictureInPicture) {
        return NightjarPolicyJni.recoveryHandOffInPlace(taskRoot, multiWindow, pictureInPicture);
    }

    /**
     * In place, a new stream clears this stream's task and becomes its root (CLEAR_TASK needs NEW_TASK; without it the
     * singleTask start would hand this screen a new intent). The PIN screen just starts on top of this one.
     */
    static Intent handOffIntent(Intent next, ComponentName stream, boolean inPlace) {
        if (inPlace && stream != null && stream.equals(next.getComponent())) {
            next.addFlags(Intent.FLAG_ACTIVITY_NEW_TASK | Intent.FLAG_ACTIVITY_CLEAR_TASK);
        }
        return next;
    }

    boolean isRecoveryAttempt() {
        return NightjarPolicyJni.recoveryIsAttempt(
                game.getIntent().getIntExtra(EXTRA_RECOVERY_ATTEMPTS, 0), isTripResume());
    }

    boolean isResumeOnlyStream() {
        return NightjarPolicyJni.recoveryIsResumeOnly(
                game.getIntent().getIntExtra(EXTRA_RECOVERY_ATTEMPTS, 0),
                isTripResume(),
                game.getIntent().getBooleanExtra(EXTRA_OUTPUT_RESUME_ONLY, false));
    }

    void cancelAutomaticRecovery() {
        recoveryGeneration++;
        game.recoveryHandoffInProgress = false;
        if (game.pendingRecovery != null) game.bitrateHandler.removeCallbacks(game.pendingRecovery);
        game.pendingRecovery = null;
        pendingRecoveryIntent = null;
        game.bitrateHandler.removeCallbacks(game.recoveryTimeout);
    }

    /** {@code userTrip}: the user left (Home, Files, a lock), so no connection failure caused this stop. */
    void rememberStreamForResume(boolean userTrip) {
        boolean keepsStreamAlive = game.prefConfig != null
                && AutoQuickSuspendPolicy.keepsStreamAliveAcrossSleep(
                        game.prefConfig.autoReconnect, game.autoSuspendedForSleep);
        if (!NightjarPolicyJni.recoveryCanRememberResume(
                game.stoppedStreamResumeIntent != null,
                keepsStreamAlive,
                game.connected,
                game.displayedFailureDialog,
                game.isFinishing() || game.isDestroyed(),
                game.recoveryCancelledOnPause,
                game.recoveryHandoffInProgress,
                game.recoveryAppId,
                game.app != null && game.app.getRole() == NvApp.Role.STREAM,
                game.app != null && game.app.isControlAction())) return;
        // Count only time actually connected, never time spent locked or in another app.
        long now = SystemClock.elapsedRealtime();
        long[] reset = NightjarPolicyJni.recoveryResetAfterStableConnection(
                game.recoveryAttempts, game.recoveryStartedAt, now, connectedAt);
        game.recoveryAttempts = (int) reset[0];
        game.recoveryStartedAt = reset[1];
        long connectedFor = connectedAt >= 0 ? now - connectedAt : 0;
        connectedAt = -1;
        game.stoppedStreamResumeIntent = createStreamHandoffIntent(LaunchSource.RETURN)
                .putExtra(Game.EXTRA_APP_ID, game.recoveryAppId).putExtra(Game.EXTRA_APP_UUID, game.recoveryAppUuid);
        // A failure already reported as the user left is a failure: its resume spends the budget.
        if (userTrip && !game.streamTerminated) {
            game.stoppedStreamResumeIntent.putExtra(EXTRA_TRIP_BUDGET,
                    new long[] {game.recoveryAttempts, game.recoveryStartedAt, now, connectedFor});
        }
    }

    boolean isTripResume() {
        return game.getIntent().hasExtra(Game.EXTRA_TRIP_RESUME_STARTED);
    }

    /**
     * The failure budget this activity starts with (onCreate). A resume after the user's trip takes
     * the budget recorded as the trip began, the time since leaving not counted, so a failure while
     * it starts up continues that budget; any other start takes the one its intent carries. The
     * time connected before the trip still counts toward the 30 s that earns a new budget.
     */
    void readRecoveryBudget(long now) {
        long[] trip = game.getIntent().getLongArrayExtra(EXTRA_TRIP_BUDGET);
        if (trip == null) {
            game.recoveryAttempts = Math.max(0, Math.min(NightjarPolicyJni.RECOVERY_MAX_ATTEMPTS,
                    game.getIntent().getIntExtra(EXTRA_RECOVERY_ATTEMPTS, 0)));
            game.recoveryStartedAt = Math.max(0L, game.getIntent().getLongExtra(EXTRA_RECOVERY_STARTED, 0));
            return;
        }
        long[] after = NightjarPolicyJni.recoveryAfterUserTrip((int) trip[0], trip[1], trip[2], now);
        game.recoveryAttempts = (int) after[0];
        game.recoveryStartedAt = after[1];
        connectedBeforeTrip = NightjarPolicyJni.recoveryTripConnectedBefore(game.recoveryAttempts, trip[3]);
        game.getIntent().removeExtra(EXTRA_TRIP_BUDGET);
        game.getIntent().putExtra(EXTRA_RECOVERY_ATTEMPTS, game.recoveryAttempts)
                .putExtra(EXTRA_RECOVERY_STARTED, game.recoveryStartedAt);
    }

    /**
     * The stream connected (connectionStarted): stability counts from here, after the time connected
     * before a trip, and the startup deadline ends.
     */
    void onStreamConnected(long now) {
        connectedAt = now - connectedBeforeTrip;
        game.bitrateHandler.removeCallbacks(game.recoveryTimeout);
    }

    // Without stream recovery, leaving the stream (Home, closing PiP) ends it, as it always did.
    // With recovery on, or after an automatic Quick Suspend for sleep, the activity stays to resume.
    boolean finishesWhenStopped() {
        return game.prefConfig == null
                || !AutoQuickSuspendPolicy.keepsStreamAliveAcrossSleep(
                        game.prefConfig.autoReconnect, game.autoSuspendedForSleep)
                || (game.stoppedStreamResumeIntent == null && !game.recoveryCancelledOnPause);
    }

    boolean resumeStoppedStreamIfNeeded() {
        return resumeStoppedStreamIfNeeded(false);
    }

    boolean resumeStoppedStreamIfNeeded(boolean unlocked) {
        if (game.stoppedStreamResumeIntent == null || !game.foreground || game.isFinishing() || game.isDestroyed()) return false;
        if (!unlocked && AutoQuickSuspendPolicy.shouldDeferResumeForKeyguard(
                game.autoSuspendedForSleep, game.isKeyguardLocked())) {
            LimeLog.info("Auto Quick Suspend: deferring reconnect until device is unlocked");
            return false;
        }
        Intent retry = game.stoppedStreamResumeIntent;
        game.stoppedStreamResumeIntent = null;
        boolean fromAutoSleep = game.autoSuspendedForSleep;
        game.autoSuspendedForSleep = false;
        game.sleepSuspendAttempted = false;
        // After the user's own trip the resume skips the failure budget; after a failure it spends it.
        if (!queueAutomaticRecovery(retry, fromAutoSleep, retry.hasExtra(EXTRA_TRIP_BUDGET))) {
            game.displayedFailureDialog = true;
            if (game.spinner != null) { game.spinner.dismiss(); game.spinner = null; }
            showReconnectDialog(R.string.conn_terminated_title, gaveUpText(gaveUpCause(lastFailureCause,
                    game.getString(R.string.stream_recovery_unreachable))));
        }
        return true;
    }

    /** Why the stream this activity keeps for resuming ended, in the words its failure dialog would have used. */
    String lastFailureCause;

    /** The cause a recovery that gives up names: the last failure's, else that the PC could not be reached. */
    static String gaveUpCause(String lastFailure, String unreachable) {
        return NightjarPolicyJni.recoveryGaveUpCause(lastFailure, unreachable);
    }

    boolean tryAutomaticRecovery() {
        return tryAutomaticRecovery(false);
    }

    /**
     * Packed full chroma stopped working: reconnect once without it for the rest of the session,
     * whether or not automatic reconnection is on (this is not a lost connection). False when this
     * session already runs without it or cannot reconnect now; the caller then ends the stream.
     */
    boolean reconnectWithoutPackedChroma(String reason) {
        return reconnectWithoutPackedChroma("Packed full chroma stopped: " + reason, game.getString(PackedFallback.toast()));
    }

    boolean reconnectWithoutPackedChroma(String logLine, String toast) {
        boolean unpacked = game.getIntent().getBooleanExtra(Game.EXTRA_PACKED_OFF, false);
        boolean canReconnect = game.foreground && !game.isFinishing() && !game.isDestroyed();
        if (PackedFallback.onFailure(unpacked, canReconnect) != PackedFallback.Action.RECONNECT_WITHOUT_PACKED) return false;
        LimeLog.warning(logLine);
        if (!tryAutomaticRecovery(true)) return false;
        if (game.prefConfig != null && game.prefConfig.disableWarnings) game.messages.note(toast);
        else game.messages.alert(toast, Toast.LENGTH_LONG);
        return true;
    }

    /**
     * The PC refused full chroma in the handshake right after this start's launch: this same start
     * is made again without it, once per session. Unlike {@link #reconnectWithoutPackedChroma} it is
     * no recovery: the new start launches (or resumes, or joins) exactly as this one would have, and
     * finds a game this one launched running, so it resumes it. Said every time, as the restart is
     * slower than a stream that did not ask. False when this session already runs without full
     * chroma or cannot start again now; the caller then shows the failure.
     */
    boolean restartWithoutPackedChroma(String logLine, String toast) {
        boolean unpacked = game.getIntent().getBooleanExtra(Game.EXTRA_PACKED_OFF, false);
        boolean canRestart = game.foreground && !game.isFinishing() && !game.isDestroyed() &&
                !game.displayedFailureDialog && !game.recoveryHandoffInProgress && game.pendingRecovery == null;
        if (PackedFallback.onFailure(unpacked, canRestart) != PackedFallback.Action.RECONNECT_WITHOUT_PACKED) return false;
        LimeLog.warning(logLine);
        rememberMicrophoneMute();
        Intent again = LaunchSource.put(new Intent(game.getIntent()), LaunchSource.again(LaunchSource.RECONNECT, game.getIntent()))
                .putExtra(Game.EXTRA_PACKED_OFF, true);
        // Read and cleared when this start was configured; the same press still stands.
        if (joinedRunning) again.putExtra(EXTRA_JOIN_RUNNING, true);
        startReconnect(false, again, false, game.getString(R.string.conn_establishing_msg));
        if (game.prefConfig != null && game.prefConfig.disableWarnings) game.messages.note(toast);
        else game.messages.alert(toast, Toast.LENGTH_LONG);
        return true;
    }

    // Runs on the render thread: only decides on the UI thread; the stream ends from a worker if it cannot reconnect.
    void onPackedChromaFailure(String reason) {
        game.runOnUiThread(() -> {
            if (game.isFinishing() || game.isDestroyed() || reconnectWithoutPackedChroma(reason)) return;
            // Whatever happens next (a queued recovery, a resume, the Reconnect dialog), copies of this
            // activity's intent keep the mark, so no later reconnect asks for packed chroma again.
            game.getIntent().putExtra(Game.EXTRA_PACKED_OFF, true);
            if ((game.pendingRecovery != null || game.recoveryHandoffInProgress) && pendingRecoveryIntent != null) {
                // A recovery is already on its way (the failure came with a lost connection): its
                // replacement stream starts without packed chroma instead of a dialog over it.
                LimeLog.warning("Packed full chroma stopped during a recovery: " + reason);
                pendingRecoveryIntent.putExtra(Game.EXTRA_PACKED_OFF, true);
                return;
            }
            if (game.stoppedStreamResumeIntent != null) {
                // Left in the background and kept for resuming: it resumes without packed chroma.
                LimeLog.warning("Packed full chroma stopped while the stream waits to resume: " + reason);
                game.stoppedStreamResumeIntent.putExtra(Game.EXTRA_PACKED_OFF, true);
                return;
            }
            if (game.displayedFailureDialog) return;
            endStreamAfterPackedFailure(reason);
        });
    }

    // connectionTerminated tests the network and asks the PC (blocking calls), so never on the UI thread.
    private void endStreamAfterPackedFailure(String reason) {
        new Thread(() -> {
            if (game.isFinishing() || game.isDestroyed() || game.displayedFailureDialog) return;
            MoonBridge.markStartFailureReported(game);
            game.displayMessage("Packed full-chroma presentation stopped: " + reason);
            game.connectionTerminated(-1);
        }, "Packed chroma end").start();
    }

    boolean tryAutomaticRecovery(boolean packedOff) {
        return tryAutomaticRecovery(packedOff, false);
    }

    /** {@code immediate}: no delay before the attempt (it still spends one); a network came back. */
    boolean tryAutomaticRecovery(boolean packedOff, boolean immediate) {
        if (game.prefConfig == null || (!packedOff && !game.prefConfig.autoReconnect) || game.displayedFailureDialog ||
                (!game.connected && !game.connecting) || !game.foreground || game.isFinishing() || game.isDestroyed() ||
                game.app == null || game.app.getRole() != NvApp.Role.STREAM || game.app.isControlAction()) return false;
        int resumeId = game.recoveryAppId != 0 ? game.recoveryAppId :
                game.app.getControl() == NvApp.Control.NONE ? game.app.getAppId() : 0;
        String resumeUuid = game.recoveryAppId != 0 ? game.recoveryAppUuid : game.app.getAppUuid();
        if (resumeId == 0 && packedOff) {
            // Full chroma refused before connectionStarted resolved a Resume or Running Game tile:
            // resume the game the PC reported running, as connectionStarted would, else repeat the tile.
            ComputerDetails host = game.conn != null ? game.conn.getHostDetails() : null;
            if (host != null && host.runningGameId != 0) {
                resumeId = host.runningGameId;
                resumeUuid = host.runningGameUuid;
            } else {
                resumeId = game.app.getAppId();
            }
        }
        if (resumeId == 0) return false;
        Intent retry = createStreamHandoffIntent(LaunchSource.RECOVERY)
                .putExtra(Game.EXTRA_APP_ID, resumeId).putExtra(Game.EXTRA_APP_UUID, resumeUuid);
        if (packedOff) retry.putExtra(Game.EXTRA_PACKED_OFF, true);
        putSessionBitrate(retry, true);
        // Only a drop after video marks the chain; a restart before it (packed chroma) carries what it had.
        if (videoStarted()) retry.putExtra(EXTRA_RECOVERY_VIDEO, true);
        return queueAutomaticRecovery(retry, packedOff, false, immediate);
    }

    /**
     * The bitrate this stream settled on, for the next start of it (desktop's Streaming::reconnect_plan does the
     * same): a bitrate the player set starts every reconnect, with automatic bitrate off as it was; on an
     * {@code automatic} reconnect, a rate automatic bitrate had cut to is where it starts again, below the same
     * ceiling it may climb back to. Loss-based bitrate (the client-hint controller) carries its cut the same way, and
     * automatic quality the step it had reached. A Foundation PC's own controller cannot be told where to start, so
     * its cut is not carried.
     */
    void putSessionBitrate(Intent retry, boolean automatic) {
        retry.removeExtra(EXTRA_RECOVERY_MANUAL_BITRATE);
        retry.removeExtra(EXTRA_RECOVERY_AUTO_BITRATE);
        retry.removeExtra(EXTRA_RECOVERY_QUALITY_STEP);
        boolean hint = game.rateChanges != null && game.rateChanges.automaticOn();
        int autoStart = NightjarPolicyJni.recoveryReconnectBitrateStart(
                automatic,
                game.adaptiveBitrate != null || game.pyroWaveBitrate != null || hint,
                game.sessionManualBitrate > 0,
                game.currentBitrate);
        if (game.sessionManualBitrate > 0) {
            retry.putExtra(EXTRA_RECOVERY_MANUAL_BITRATE, game.sessionManualBitrate);
        } else if (autoStart > 0) {
            retry.putExtra(EXTRA_RECOVERY_AUTO_BITRATE, autoStart);
        }
        AdaptiveQualityController quality = game.adaptiveQuality;
        if (automatic && quality != null && quality.current() != quality.ceiling()) {
            AdaptiveQualityController.Target step = quality.current();
            retry.putExtra(EXTRA_RECOVERY_QUALITY_STEP, new int[] {step.width, step.height, step.fps});
        }
    }

    /** The step automatic quality had reached before an automatic reconnect, {width, height, fps}, once; null without one. */
    int[] takeQualityStep() {
        int[] step = game.getIntent().getIntArrayExtra(EXTRA_RECOVERY_QUALITY_STEP);
        game.getIntent().removeExtra(EXTRA_RECOVERY_QUALITY_STEP);
        return step != null && step.length == 3 ? step : null;
    }

    /** Before the stream's configuration is built: a reconnect starts at the bitrate the player set. */
    void restoreSessionBitrate() {
        int manual = game.getIntent().getIntExtra(EXTRA_RECOVERY_MANUAL_BITRATE, 0);
        if (manual <= 0 || game.prefConfig == null) return;
        game.sessionManualBitrate = manual;
        game.prefConfig.bitrate = manual;
        // Set by the player, not the default for the stream's size: no link test lowers it.
        game.prefConfig.automaticBitrate = false;
    }

    /** The rate automatic bitrate had cut to before an automatic reconnect, once; 0 without one. */
    int takeAutomaticBitrateStart() {
        int kbps = game.getIntent().getIntExtra(EXTRA_RECOVERY_AUTO_BITRATE, 0);
        game.getIntent().removeExtra(EXTRA_RECOVERY_AUTO_BITRATE);
        return kbps;
    }

    /** Where automatic bitrate's first claim starts: the encoder's rate, or the earlier cut when that is lower. */
    static int automaticBitrateStart(int encoderKbps, int resumeKbps) {
        return NightjarPolicyJni.recoveryAutomaticBitrateStart(encoderKbps, resumeKbps);
    }

    /**
     * Whether video started: this connection showed a frame, or an earlier one of its automatic
     * reconnect chain did. A reconnect after a real drop that has no frame yet when it drops again
     * keeps reconnecting within the budget; a stream that never had video does not reconnect
     * (Moonlight V+ PC 6792aeed).
     */
    boolean videoStarted() {
        MediaCodecDecoderRenderer videoRenderer = game.decoderRenderer;
        return (videoRenderer != null && videoRenderer.hasReceivedVideo())
                || game.getIntent().getBooleanExtra(EXTRA_RECOVERY_VIDEO, false);
    }

    /**
     * Whether a lost connection would reconnect on its own now: what tryAutomaticRecovery
     * checks, and an attempt left in the budget. Spends nothing.
     */
    boolean recoversAutomatically() {
        int resumeId = game.app == null ? 0 : (game.recoveryAppId != 0 ? game.recoveryAppId :
                game.app.getControl() == NvApp.Control.NONE ? game.app.getAppId() : 0);
        return NightjarPolicyJni.recoveryCanAutoRecover(
                game.prefConfig != null && game.prefConfig.autoReconnect,
                game.displayedFailureDialog,
                game.connected,
                game.foreground,
                videoStarted(),
                game.isFinishing() || game.isDestroyed(),
                game.recoveryHandoffInProgress || game.pendingRecovery != null,
                game.app != null && game.app.getRole() == NvApp.Role.STREAM,
                game.app != null && game.app.isControlAction(),
                resumeId != 0,
                game.recoveryAttempts,
                game.recoveryStartedAt,
                SystemClock.elapsedRealtime(),
                connectedAt);
    }

    private boolean queueAutomaticRecovery(final Intent retry, boolean ignoreAutoReconnectSetting) {
        return queueAutomaticRecovery(retry, ignoreAutoReconnectSetting, false);
    }

    private boolean queueAutomaticRecovery(final Intent retry, boolean ignoreAutoReconnectSetting, boolean tripResume) {
        return queueAutomaticRecovery(retry, ignoreAutoReconnectSetting, tripResume, false);
    }

    /**
     * {@code tripResume}: the resume after the user's own trip. It is never counted or refused by
     * the failure budget: a fixed delay and a deadline of its own from the return.
     * {@code immediate}: no delay. Every recovery waits for a route to the PC before it starts.
     */
    private boolean queueAutomaticRecovery(final Intent retry, boolean ignoreAutoReconnectSetting, boolean tripResume,
                                           boolean immediate) {
        if (game.prefConfig == null || (!ignoreAutoReconnectSetting && !game.prefConfig.autoReconnect) || !game.foreground || game.isFinishing() || game.isDestroyed() ||
                game.recoveryHandoffInProgress || game.pendingRecovery != null) return false;
        long now = SystemClock.elapsedRealtime();
        long delay;
        final long deadlineFrom;
        if (tripResume) {
            delay = NightjarPolicyJni.RECOVERY_TRIP_RESUME_DELAY_MS;
            deadlineFrom = now;
            retry.putExtra(Game.EXTRA_TRIP_RESUME_STARTED, now);
        } else {
            long[] step = NightjarPolicyJni.recoveryNextDelay(
                    game.recoveryAttempts, game.recoveryStartedAt, now, connectedAt);
            delay = step[0];
            game.recoveryAttempts = (int) step[1];
            game.recoveryStartedAt = step[2];
            if (delay < 0) {
                game.recoveryBudgetExhausted = true;
                return false;
            }
            if (immediate) delay = 0;
            deadlineFrom = game.recoveryStartedAt;
            retry.putExtra(EXTRA_RECOVERY_ATTEMPTS, game.recoveryAttempts)
                    .putExtra(EXTRA_RECOVERY_STARTED, game.recoveryStartedAt);
        }
        final long windowMs = NightjarPolicyJni.RECOVERY_WINDOW_MS;
        final String routeHost = game.getIntent().getStringExtra(Game.EXTRA_HOST);
        final int routePort = game.getIntent().getIntExtra(Game.EXTRA_PORT, NvHTTP.DEFAULT_HTTP_PORT);

        game.displayedFailureDialog = true;
        game.touchInput.setInputGrabState(false);
        game.streamConnection.stopConnection();
        if (game.spinner != null) game.spinner.dismiss();
        game.spinner = game.streamConnection.showConnecting(tripResume ?
                game.getString(R.string.stream_reconnecting) :
                game.getString(R.string.stream_recovery_attempt, game.recoveryAttempts, NightjarPolicyJni.RECOVERY_MAX_ATTEMPTS));
        retry.putExtra(Game.EXTRA_MICROPHONE_MUTED, game.getIntent().getBooleanExtra(Game.EXTRA_MICROPHONE_MUTED, false));
        pendingRecoveryIntent = retry;
        final int generation = game.foregroundGeneration;
        final int recovery = recoveryGeneration;
        // Keep this true after the delayed callback hands off to its teardown worker. A
        // pause/resume in that interval must still replace the spinner with manual recovery.
        game.recoveryHandoffInProgress = true;
        game.pendingRecovery = () -> {
            game.pendingRecovery = null;
            if (!game.foreground || generation != game.foregroundGeneration || recovery != recoveryGeneration || game.isFinishing() || game.isDestroyed()) return;
            final Thread stopping = game.connectionStopThread;
            new Thread(() -> {
                try {
                    // Never overlap the native global connection with a previous stop.
                    if (stopping != null) stopping.join(10000);
                    waitForRouteToHost(routeHost, routePort, deadlineFrom + windowMs, recovery);
                } catch (InterruptedException interrupted) {
                    Thread.currentThread().interrupt();
                    return;
                }
                game.runOnUiThread(() -> {
                    if (!game.foreground || generation != game.foregroundGeneration || recovery != recoveryGeneration || game.isFinishing() || game.isDestroyed()) return;
                    if ((stopping != null && stopping.isAlive()) ||
                            SystemClock.elapsedRealtime() - deadlineFrom >= windowMs) {
                        game.recoveryHandoffInProgress = false;
                        if (game.spinner != null) { game.spinner.dismiss(); game.spinner = null; }
                        showReconnectDialog(R.string.conn_terminated_title,
                                gaveUpText(game.getString(R.string.stream_recovery_unreachable)));
                        return;
                    }
                    game.recoveryHandoffInProgress = false;
                    handOff(retry);
                });
            }, "Automatic stream recovery").start();
        };
        game.bitrateHandler.postDelayed(game.pendingRecovery, delay);
        return true;
    }

    /**
     * On a recovery's worker: delegates route wait to {@code nightjar_core::route::wait_for_route}
     * via {@link NightjarJni}.
     */
    private void waitForRouteToHost(String host, int port, long deadline, int recovery) throws InterruptedException {
        if (host == null) return;
        NightjarJni.ensureLibraryLoaded();
        NightjarJni.routeWait(host, port, deadline, new NightjarJni.RouteWaitCallback() {
            @Override public long nowMs() { return SystemClock.elapsedRealtime(); }
            @Override public String probe(String h, int p) { return routeProbe.problem(h, p); }
            @Override public boolean isCancelled() {
                return recovery != recoveryGeneration || game.isFinishing() || game.isDestroyed();
            }
            @Override public boolean sleep(long ms) {
                try {
                    Thread.sleep(Math.max(0, ms));
                    return true;
                } catch (InterruptedException e) {
                    Thread.currentThread().interrupt();
                    return false;
                }
            }
            @Override public void logInfo(String line) { LimeLog.info(line); }
            @Override public void logWarn(String line) { LimeLog.warning(line); }
        });
        if (Thread.currentThread().isInterrupted()) {
            throw new InterruptedException();
        }
    }

    // A recovery's route check toward the PC (tests replace it).
    private Game.RouteProbe routeProbe = NightjarJni::routeProblem;

    /**
     * What an automatic recovery that gives up says, as desktop's recovery_gave_up: why its last attempt failed,
     * then that it stopped and the game was not quit.
     */
    String gaveUpText(String cause) {
        return gaveUpText(cause, game.getString(R.string.stream_recovery_stopped));
    }

    static String gaveUpText(String cause, String stopped) {
        return NightjarPolicyJni.recoveryGaveUpText(cause, stopped);
    }

    void showReconnectDialog(int title, String message) {
        if (title != R.string.conn_error_title) {
            // A stream that was running and ended: its message speaks of Reconnect, and this is no failed start.
            game.menuActions.showTerminalDialog(new NavigationDialogBuilder(game).setTitle(title).setMessage(message)
                    .setCancelable(false)
                    .setNegativeButton(R.string.stream_disconnect, (dialog, which) -> game.finish())
                    .setPositiveButton(R.string.stream_reconnect, (dialog, which) -> reconnectFromPrompt()).create());
            return;
        }
        android.content.Intent intent = game.getIntent();
        com.limelight.ui.ConnectingScreen screen = com.limelight.ui.ConnectingScreen.failure(game, intent.getStringExtra(Game.EXTRA_APP_NAME),
                intent.getStringExtra(Game.EXTRA_PC_NAME), game.streamConnection.connectingCover(), game.getString(title), message,
                new com.limelight.ui.ConnectingScreen.Failure() {
                    @Override public void onTryAgain() {
                        reconnectFromPrompt();
                    }

                    @Override public CharSequence testNetwork() {
                        int result = com.limelight.nvstream.jni.MoonBridge.testClientConnectivity(com.limelight.utils.ServerHelper.CONNECTION_TEST_SERVER, 443,
                                com.limelight.nvstream.jni.MoonBridge.ML_PORT_FLAG_ALL);
                        return game.getString(result == com.limelight.nvstream.jni.MoonBridge.ML_TEST_RESULT_INCONCLUSIVE ? R.string.nettest_text_unknown
                                : result == 0 ? R.string.nettest_text_clear : R.string.nettest_text_blocked);
                    }

                    @Override public void onBack() {
                        game.finish();
                    }

                    @Override public CharSequence streamSettings() {
                        return com.limelight.ui.ConnectingScreen.settingsLine(game, game.prefConfig.width, game.prefConfig.height,
                                game.prefConfig.fps, game.prefConfig.bitrate);
                    }

                    // Settings over the failed start would leave a stopped stream behind them: this start ends here, and
                    // Back from Settings is the library the game was started from.
                    @Override public void onStreamSettings() {
                        game.startActivities(settingsAfterFailedStart(game, game.getIntent(), game.isTaskRoot()));
                        game.finish();
                    }
                });
        // After the stream ran only the menu's small copy is held: the panel reads the cover at its own size again.
        game.streamConnection.readCoverInto(screen);
        game.menuActions.showTerminalDialog(screen.dialog());
        screen.showFailure();
    }

    /**
     * Settings at the stream's size after a failed start. A game's shortcut starts the stream alone in its task: with
     * nothing under it, the PC's library goes under Settings, so Back reaches it rather than leaving the app.
     */
    static android.content.Intent[] settingsAfterFailedStart(android.content.Context context, android.content.Intent start, boolean alone) {
        android.content.Intent settings = com.limelight.preferences.StreamSettings.atStreamSize(context);
        String uuid = start == null ? null : start.getStringExtra(Game.EXTRA_PC_UUID);
        if (!alone || uuid == null || uuid.isEmpty()) return new android.content.Intent[] {settings};
        android.content.Intent library = new android.content.Intent(context, AppView.class)
                .putExtra(AppView.UUID_EXTRA, uuid)
                .putExtra(AppView.NAME_EXTRA, start.getStringExtra(Game.EXTRA_PC_NAME));
        return new android.content.Intent[] {library, settings};
    }
}

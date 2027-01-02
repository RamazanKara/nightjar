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
import com.limelight.preferences.StreamLayers;
import com.limelight.utils.LaunchSource;
import com.limelight.ui.ConnectingScreen;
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
    private static final String EXTRA_GUARDED_RESUME = "rubylight.guardedResume";

    // This start joins the game the PC runs, also another device's. Only the press that asked for it does.
    static final String EXTRA_JOIN_RUNNING = Game.EXTRA_JOIN_RUNNING;

    private static final String EXTRA_RECOVERY_ATTEMPTS = "RecoveryAttempts";

    // This recovery chain began when the PC's host restarted for a Windows session switch: its
    // starts may launch the stream's game again (Windows ended it with the old session), not
    // only resume it. Carried by every attempt of the chain until one shows video.
    static final String EXTRA_RECOVERY_RELAUNCH = "rubylight.recoveryRelaunch";

    // The stream that just ended did so for a Windows session switch on the PC (noteTermination).
    private boolean endedForSessionSwitch;

    private boolean reconnectResumesOnly;
    /** This screen started the next one in its own task, see {@link #handOff}. */
    boolean handedOffInPlace;

    private static final String EXTRA_RECOVERY_STARTED = "RecoveryStarted";

    // An earlier connection of this automatic reconnect chain showed video (videoStarted).
    private static final String EXTRA_RECOVERY_VIDEO = "RecoveryVideoShown";
    // On a start that goes back to a stream: every automatic one, and a pressed one after video.
    private static final String EXTRA_RECONNECT = "Reconnect";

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
            game.getIntent().putExtra(Game.EXTRA_MICROPHONE_MUTED, game.lifecycle.microphoneMutedForReconnect());
        }
    }

    void restoreMicrophoneMute() {
        // This is session state, applied before controller binding or native capture can start.
        game.conn.setMicrophoneMuted(game.getIntent().getBooleanExtra(Game.EXTRA_MICROPHONE_MUTED, false));
    }

    // Permission to pause another game belongs to a single press, even if the connection
    // failed before the host answered. Every handoff can only rejoin the requested game.
    static void consumePauseAndPlay(Intent again) {
        if (again.hasExtra(Game.EXTRA_PAUSE_AND_PLAY)) {
            again.removeExtra(Game.EXTRA_PAUSE_AND_PLAY);
            again.putExtra(EXTRA_GUARDED_RESUME, true);
        }
    }

    /** The stream started again, {@code why} (a {@link LaunchSource}); the log keeps the start that opened it. */
    private Intent createStreamHandoffIntent(String why) {
        rememberMicrophoneMute();
        Intent again = LaunchSource.put(new Intent(game.getIntent()), LaunchSource.again(why, game.getIntent()));
        consumePauseAndPlay(again);
        // The game this start replaced may be long gone: another device's could be running by now.
        again.removeExtra(Game.EXTRA_REPLACED_APP_NAME);
        // Only a resume after the user's trip carries them; any other start spends the budget it has.
        again.removeExtra(EXTRA_TRIP_BUDGET);
        again.removeExtra(Game.EXTRA_TRIP_RESUME_STARTED);
        // Only the press that asked for it joins: a recovery checks what it finds.
        again.removeExtra(EXTRA_JOIN_RUNNING);
        // Only tryAutomaticRecovery hands it on: a return or an output change never starts a game.
        again.removeExtra(EXTRA_RECOVERY_RELAUNCH);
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
            // The library's name belongs to the game this stream started, not to another device's.
            if (game.app == null || joinId != game.app.getAppId()) retry.removeExtra(Game.EXTRA_APP_STABLE_ID);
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

    boolean joinedRunning() { return joinedRunning; }

    /** The user left while a press waited for the PC: the Reconnect prompt on the way back stands in for it, and like it never starts a game. */
    void leftDuringPress() {
        game.recoveryCancelledOnPause = true;
        reconnectResumesOnly = true;
    }

    private void reconnectFromPrompt() {
        // A retry must not turn a join or a resume into permission to launch or replace a game.
        if (reconnectResumesOnly || isResumeOnlyStream() || joinedRunning) {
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
                game.messages.alertForce(R.string.stream_recovery_session_changed, Toast.LENGTH_LONG);
            }
            game.streamConnection.stopConnection();
            game.finish();
            return;
        }
        // A pause during teardown replaces this hand-off with a manual prompt.
        reconnectResumesOnly = resumeOnly;
        game.displayedFailureDialog = true;
        game.touchInput.setInputGrabState(false);
        game.streamConnection.stopConnection();
        // Try again after a start that never showed video is still a first connect.
        retry.putExtra(Game.EXTRA_MICROPHONE_MUTED, game.getIntent().getBooleanExtra(Game.EXTRA_MICROPHONE_MUTED, false))
                .putExtra(EXTRA_RECONNECT, videoStarted() || isReconnect());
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
                        game.streamConnection.dismissConnecting();
                        showFailure(R.string.conn_error_title, game.getString(R.string.stream_stop_timeout), Actions.RETRY);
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
        if (game.usesExternalXrSurface() && game.handleXrStreamEnded(-1)) {
            // An OpenXR Big Screen session reconnects in-place on its existing Activity and
            // render thread instead of starting a second Activity over XR_RENDER_EXECUTOR.
            return;
        }
        if (game instanceof GameSplitSide && SplitScreen.isSide(next)) {
            // A split screen side starts over where it is: a new activity would leave its half, and the other
            // side would take the whole screen. Its stop has already ended (startReconnect waited for it).
            ((GameSplitSide) game).remake(next);
            return;
        }
        boolean multiWindow = game.isInMultiWindowMode();
        boolean pictureInPicture = game.isInPictureInPictureMode();
        // The next screen shows the picture this one holds, so nothing may move between the two. Android slides from one
        // task to another whatever the app asks for, and leaves out only an animation inside a task.
        boolean held = RecoveryHold.goesWith(next);
        boolean inPlace = handsOffInPlace(game.isTaskRoot(), multiWindow || held, pictureInPicture);
        Intent start = handOffIntent(next, game.getComponentName(), inPlace);
        if (inPlace) {
            // Up to Android 10 this screen gets the start as a new intent too, before its task is cleared.
            handedOffInPlace = true;
            game.startActivity(start);
            game.finishNow();
        } else {
            game.finishNow();
            game.startActivity(start);
        }
        if (held) game.overridePendingTransition(0, 0);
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

    boolean isReconnect() {
        return isRecoveryAttempt() || game.getIntent().getBooleanExtra(EXTRA_RECONNECT, false);
    }

    boolean isRecoveryAttempt() {
        return NightjarPolicyJni.recoveryIsAttempt(
                game.getIntent().getIntExtra(EXTRA_RECOVERY_ATTEMPTS, 0), isTripResume());
    }

    String attemptText(boolean tripResume) {
        return tripResume ? game.getString(R.string.stream_reconnecting) :
                game.getString(R.string.stream_recovery_attempt, game.recoveryAttempts,
                        NightjarPolicyJni.RECOVERY_MAX_ATTEMPTS);
    }

    boolean isResumeOnlyStream() {
        if (game.getIntent().getBooleanExtra(EXTRA_GUARDED_RESUME, false)) return true;
        // After a Windows session switch the game is usually gone with the old session: start it again.
        if (game.getIntent().getBooleanExtra(EXTRA_RECOVERY_RELAUNCH, false)) return false;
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
        // Losing the PC before the first picture after the return is a drop, not a start that never worked.
        if (videoStarted()) game.stoppedStreamResumeIntent.putExtra(EXTRA_RECOVERY_VIDEO, true);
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
        GameVideoRecovery.connected(game);
        game.bitrateHandler.removeCallbacks(game.recoveryTimeout);
        String host = game.getIntent().getStringExtra(Game.EXTRA_HOST);
        if (host == null) return;
        // Whether the PC answers a route check here, which decides if a recovery waits for a silent one.
        NightjarJni.ensureLibraryLoaded();
        NightjarJni.routeStreamStarted(host, game.getIntent().getIntExtra(Game.EXTRA_PORT, NvHTTP.DEFAULT_HTTP_PORT),
                game.getIntent().getIntExtra(Game.EXTRA_HTTPS_PORT, 0), !isRecoveryAttempt());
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
            game.streamConnection.dismissConnecting();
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
        game.messages.alert(toast, Toast.LENGTH_LONG);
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
        consumePauseAndPlay(again);
        // Read and cleared when this start was configured; the same press still stands.
        if (joinedRunning) again.putExtra(EXTRA_JOIN_RUNNING, true);
        startReconnect(false, again, false, game.getString(R.string.conn_establishing_msg));
        game.messages.alert(toast, Toast.LENGTH_LONG);
        return true;
    }

    // Runs on the render thread: only decides on the UI thread; the stream ends from a worker if it cannot reconnect.
    void onPackedChromaFailure(String reason) {
        game.runOnUiThread(() -> {
            if (game.isFinishing() || game.isDestroyed() || reconnectWithoutPackedChroma(reason)) return;
            if (!game.getIntent().getBooleanExtra(Game.EXTRA_PACKED_OFF, false) && game.background.keepPackedFailure(reason)) return;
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

    /** Called on the audio thread: no output takes the optical sound any more, so the stream starts again with Opus. */
    void onSpdifRefused() {
        game.runOnUiThread(() -> {
            if (game.isFinishing() || game.isDestroyed()) return;
            LimeLog.warning("Audio passthrough: no output takes IEC 61937, starting again with Opus");
            // Every later start copies this intent; one that is already on its way has its copy.
            game.getIntent().putExtra(Game.EXTRA_SPDIF_OFF, true);
            if (game.stoppedStreamResumeIntent != null) {
                game.stoppedStreamResumeIntent.putExtra(Game.EXTRA_SPDIF_OFF, true);
            } else if ((game.pendingRecovery != null || game.recoveryHandoffInProgress) && pendingRecoveryIntent != null) {
                pendingRecoveryIntent.putExtra(Game.EXTRA_SPDIF_OFF, true);
            } else if (!tryAutomaticRecovery(Game.EXTRA_SPDIF_OFF, false, null)) {
                game.displayMessage("Audio passthrough failed. Turn off Audio passthrough to hear Opus.");
            }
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

    /** The stream ended with {@code errorCode}: whether its recovery may start the game again (a Windows session switch). */
    void noteTermination(int errorCode) {
        endedForSessionSwitch = NightjarPolicyJni.recoveryRelaunchesAfter(errorCode);
        if (endedForSessionSwitch) LimeLog.info("The PC's host restarts for a Windows session switch: the stream reconnects and starts its game again");
    }

    /**
     * Whether the next recovery start may launch the game: this stream ended for a session switch, or it is an
     * attempt of such a chain that has not shown video itself.
     */
    private boolean relaunchesNext() {
        // This screen's own decoder: videoStarted() also reads the chain's mark that an earlier
        // screen had video, which every attempt after the first carries.
        MediaCodecDecoderRenderer renderer = game.decoderRenderer;
        boolean ownVideo = renderer != null && renderer.hasReceivedVideo();
        return endedForSessionSwitch
                || (game.getIntent().getBooleanExtra(EXTRA_RECOVERY_RELAUNCH, false) && !ownVideo);
    }

    // The last picture of the stream that dropped, held for this reconnect; null while none is.
    private RecoveryHold hold;
    // Copies the video surface in place of PixelCopy (tests). Android 7 has no such class, so none is named here.
    StreamScreenshot.PixelCopier holdCopier;
    // What the hold wrote in the banner; the new stream may write its own there before its first picture.
    private String holdNotice;
    // The drop the running hold is for was a lost connection (the reconnect screen's word after it).
    private boolean holdDropped;
    // The route check's last word for the PC (silent, or no network), kept for the reconnect screen a hold hands over to.
    private int routeWord;
    private final Runnable holdExpired = this::holdExpired;
    private final Runnable holdPoll = this::pollHeldFirstFrame;

    /**
     * A stream that showed video dropped: hold its last picture (RecoveryHold), copied from the video surface before
     * the connection stops. Not without a picture to hold here: on Android 7, with the video on another display, or
     * under the connecting screen a launch curtain keeps up, the reconnect screen comes at once.
     */
    private void beginHoldIfVideo() {
        // An attempt that failed before its own first picture: still the drop this hold began with.
        if (hold != null) return;
        MediaCodecDecoderRenderer renderer = game.decoderRenderer;
        android.view.Surface surface = game.videoSurface;
        com.limelight.ui.StreamView view = game.streamView;
        if (!StreamScreenshot.isSupported() || renderer == null || !renderer.hasReceivedVideo()
                || game.externalPresentation != null || game.spinner != null
                || surface == null || !surface.isValid()
                || view == null || view.getWidth() <= 0 || view.getHeight() <= 0) return;
        float scale = Math.min(1f, 1920f / Math.max(view.getWidth(), view.getHeight()));
        RecoveryHold begun = new RecoveryHold();
        hold = begun;
        try {
            android.graphics.Bitmap copy = android.graphics.Bitmap.createBitmap(
                    Math.max(1, Math.round(view.getWidth() * scale)),
                    Math.max(1, Math.round(view.getHeight() * scale)),
                    android.graphics.Bitmap.Config.ARGB_8888);
            StreamScreenshot.PixelCopier copier = holdCopier != null ? holdCopier : StreamScreenshot.copierFor(renderer);
            copier.copy(surface, copy, result -> {
                if (hold != begun) return;
                if (result != android.view.PixelCopy.SUCCESS) {
                    LimeLog.info("No last picture to hold: PixelCopy error " + result);
                    holdExpired();
                    return;
                }
                copy.setHasAlpha(false);
                begun.picture = view.heldPicture(copy);
                showHold();
            }, game.bitrateHandler);
        } catch (OutOfMemoryError | IllegalArgumentException | IllegalStateException e) {
            LimeLog.warning("No last picture to hold: " + e);
            hold = null;
        }
    }

    /** From this screen's onCreate, first of all: the picture the stream screen before it handed on for this reconnect. */
    void takeHold() {
        hold = RecoveryHold.take(game.getIntent());
    }

    boolean holdsPicture() {
        return hold != null;
    }

    /** While a hold runs: the held picture and the banner in place of the reconnect screen. */
    void showHold() {
        if (hold == null) return;
        game.bitrateHandler.removeCallbacks(holdExpired);
        if (hold.picture == null) {
            // The copy is on its way, and until then the screen still shows the picture itself.
            game.bitrateHandler.postDelayed(holdExpired, RecoveryHold.COPY_MS);
            return;
        }
        if (game.externalPresentation != null) {
            // This screen's video goes to a display that came in between.
            holdExpired();
            return;
        }
        game.bitrateHandler.postDelayed(holdExpired, hold.remainingMs());
        if (game.streamView != null) game.streamView.holdPicture(hold.picture);
        if (game.notificationOverlayView != null) {
            boolean sessionSwitch = endedForSessionSwitch
                    || game.getIntent().getBooleanExtra(EXTRA_RECOVERY_RELAUNCH, false);
            holdNotice = game.getString(sessionSwitch
                    ? R.string.stream_recovery_session_switch : R.string.stream_recovery_hold);
            game.notificationOverlayView.setText(holdNotice);
            game.requestedNotificationOverlayVisibility = android.view.View.VISIBLE;
            // Picture-in-picture hides it, and shows it again on the way out.
            if (!game.isHidingOverlays) game.notificationOverlayView.setVisibility(android.view.View.VISIBLE);
        }
        pollHeldFirstFrame();
    }

    /**
     * The new stream's first picture on the screen ends the hold: looked for once a refresh, so the held one covers it
     * for no longer than that. A stream that stopped gets no more pictures.
     */
    private void pollHeldFirstFrame() {
        if (hold == null || game.streamView == null || game.displayedFailureDialog || game.isFinishing() || game.isDestroyed()) return;
        MediaCodecDecoderRenderer renderer = game.decoderRenderer;
        if (renderer != null && renderer.hasShownVideo()) {
            endHold();
            return;
        }
        game.streamView.removeCallbacks(holdPoll);
        game.streamView.postOnAnimation(holdPoll);
    }

    /** The hold ran out with no stream back, or there is no picture: the reconnect screen, as without a hold. */
    private void holdExpired() {
        if (hold == null) return;
        endHold();
        if (game.isFinishing() || game.isDestroyed() || game.connected) return;
        int word = routeWord != 0 ? routeWord : holdDropped ? R.string.lost_connection : R.string.conn_stage_finding;
        game.spinner = game.streamConnection.showConnecting(game.getString(word), attemptText(false));
        if (game.spinner != null) game.spinner.followsLostStream();
    }

    /**
     * Back or the menu while a held picture stands where the stream was: the reconnect screen with its Cancel, now
     * rather than after {@link RecoveryHold#HOLD_MS}. The reconnect goes on. False without a hold, and once the stream
     * is back, where both do what they always do.
     */
    boolean endHoldEarly() {
        if (hold == null || game.connected) return false;
        holdExpired();
        return true;
    }

    /** Ends the hold: the held picture and its banner go, but not a notice of the stream's own that took its place. */
    void endHold() {
        if (hold == null) return;
        hold = null;
        game.bitrateHandler.removeCallbacks(holdExpired);
        if (game.streamView != null) {
            game.streamView.removeCallbacks(holdPoll);
            game.streamView.holdPicture(null);
        }
        if (game.notificationOverlayView != null
                && game.notificationOverlayView.getText().toString().equals(holdNotice)) {
            game.requestedNotificationOverlayVisibility = android.view.View.GONE;
            game.notificationOverlayView.setVisibility(android.view.View.GONE);
        }
    }

    /** {@code immediate}: no delay before the attempt (it still spends one); a network came back. */
    boolean tryAutomaticRecovery(boolean packedOff, boolean immediate) {
        return tryAutomaticRecovery(packedOff ? Game.EXTRA_PACKED_OFF : null, immediate, null);
    }

    /** Called only for a local decoder or renderer failure, never for a host or network error. */
    boolean tryVideoRecovery() {
        int[] picture = GameVideoRecovery.plan(game, joinedRunning);
        return picture != null && tryAutomaticRecovery(null, false, picture);
    }

    /** {@code off}: the extra of what the next start does without; that is no lost connection, so no setting holds it back. */
    private boolean tryAutomaticRecovery(String off, boolean immediate, int[] picture) {
        if (game.prefConfig == null || (off == null && !game.prefConfig.autoReconnect) || game.displayedFailureDialog ||
                (!game.connected && !game.connecting) || !game.foreground || game.isFinishing() || game.isDestroyed() ||
                game.app == null || game.app.getRole() != NvApp.Role.STREAM || game.app.isControlAction()) return false;
        int resumeId = game.recoveryAppId != 0 ? game.recoveryAppId :
                game.app.getControl() == NvApp.Control.NONE ? game.app.getAppId() : 0;
        String resumeUuid = game.recoveryAppId != 0 ? game.recoveryAppUuid : game.app.getAppUuid();
        if (resumeId == 0 && off != null) {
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
        if (off != null) retry.putExtra(off, true);
        putSessionBitrate(retry, true);
        // Only a drop after video marks the chain; a restart before it (packed chroma) carries what it had.
        if (videoStarted()) retry.putExtra(EXTRA_RECOVERY_VIDEO, true);
        if (picture != null) {
            GameVideoRecovery.prepare(retry, picture);
        } else if (relaunchesNext() && !retry.getBooleanExtra(EXTRA_GUARDED_RESUME, false)) {
            retry.putExtra(EXTRA_RECOVERY_RELAUNCH, true);
        }
        return queueAutomaticRecovery(retry, off != null, false, immediate);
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
     * Whether the player still waits for this connection's first picture, also after a return or a reconnect:
     * one that lost the PC says so and stays.
     */
    boolean waitsForFirstPicture() {
        return (game.decoderRenderer == null || !game.decoderRenderer.hasReceivedVideo())
                && game.app != null && game.app.getRole() != NvApp.Role.INPUT_ONLY && !game.app.isControlAction();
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
        // A restart for a media error, full chroma or a trip away says nothing about reachability.
        boolean dropped = game.connected && !tripResume && !ignoreAutoReconnectSetting
                && !retry.getBooleanExtra(Game.EXTRA_RECOVERY_MEDIA_FAILURE, false);

        // Even the first queued recovery is a resume, before the next activity has its attempt extras.
        reconnectResumesOnly = true;
        // A drop after video holds the last frame with a banner (RecoveryHold) before the
        // reconnect screen; the capture has to come before the connection stops. Not after a
        // network loss the stream already told of (`immediate`, the network came back): its
        // reconnect screen says it waits for the network, and offers Cancel.
        boolean holds = !tripResume && !immediate;
        if (holds) beginHoldIfVideo();
        // Snapshot what failed before stopConnection clears the connection and session settings.
        final StreamLayers.Result layers = game.prefConfig == null ? null : game.prefConfig.layers;
        final int trialBitrate = layers == null ? 0 : GameStreamTips.trialBitrate(game);
        game.displayedFailureDialog = true;
        game.touchInput.setInputGrabState(false);
        game.streamConnection.stopConnection();
        if (holds && hold != null) {
            holdDropped = dropped;
            routeWord = 0;
            showHold();
        } else {
            game.spinner = game.streamConnection.showConnecting(
                    game.getString(dropped ? R.string.lost_connection : R.string.conn_stage_finding), attemptText(tripResume));
            if (game.spinner != null) game.spinner.followsLostStream();
        }
        retry.putExtra(Game.EXTRA_MICROPHONE_MUTED, game.getIntent().getBooleanExtra(Game.EXTRA_MICROPHONE_MUTED, false))
                .putExtra(EXTRA_RECONNECT, true);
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
                    if (layers != null && recoveryGeneration == recovery && (stopping == null || !stopping.isAlive())) {
                        GameVideoRecovery.restoreTrial(game.getApplicationContext(), retry, layers, trialBitrate);
                    }
                    waitForRouteToHost(routeHost, routePort, deadlineFrom + windowMs, recovery);
                } catch (InterruptedException interrupted) {
                    Thread.currentThread().interrupt();
                    return;
                }
                game.runOnUiThread(() -> {
                    if (!game.foreground || generation != game.foregroundGeneration || recovery != recoveryGeneration || game.isFinishing() || game.isDestroyed()) return;
                    boolean stopTimedOut = stopping != null && stopping.isAlive();
                    if (stopTimedOut || SystemClock.elapsedRealtime() - deadlineFrom >= windowMs) {
                        game.recoveryHandoffInProgress = false;
                        game.streamConnection.dismissConnecting();
                        if (stopTimedOut) {
                            showFailure(R.string.conn_terminated_title, game.getString(R.string.stream_stop_timeout), Actions.RETRY);
                        } else {
                            showReconnectDialog(R.string.conn_terminated_title,
                                    gaveUpText(game.getString(R.string.stream_recovery_unreachable)));
                        }
                        return;
                    }
                    game.recoveryHandoffInProgress = false;
                    if (hold != null && hold.picture != null) {
                        hold.handOver(retry.addFlags(Intent.FLAG_ACTIVITY_NO_ANIMATION));
                    }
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
            private int shown;
            @Override public long nowMs() { return SystemClock.elapsedRealtime(); }
            @Override public String probe(String h, int p) {
                String problem = routeProbe.problem(h, p);
                if (problem != null) {
                    show(NightjarJni.ROUTE_SILENT.equals(problem)
                            ? R.string.party_audio_waiting : R.string.open_play_waiting_network);
                }
                return problem;
            }
            // A missing route after silence changes the word, silence after a missing route does not: a PC
            // that is off alternates between the two.
            private void show(int word) {
                if (shown == word || shown == R.string.open_play_waiting_network) return;
                shown = word;
                game.runOnUiThread(() -> {
                    if (isCancelled() || !game.recoveryHandoffInProgress) return;
                    routeWord = word;
                    if (game.spinner != null) game.spinner.setWord(game.getString(word));
                });
            }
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

    private enum Actions { BACK, SETTINGS, RETRY, ALL }

    /** A changed session needs a fresh choice in the library. Repeating the old launch can target a different game. */
    private static Actions startupActions(int reason, boolean decoderFailed, boolean exhausted) {
        // The PC itself may answer again soon, on the network the stream ran on.
        if (reason == R.string.pc_another_answers && exhausted) return Actions.ALL;
        if (reason == R.string.startup_not_paired || reason == R.string.pc_another_answers
                || reason == R.string.startup_app_missing
                || reason == R.string.startup_resume_missing || reason == R.string.stream_recovery_session_changed
                || reason == R.string.startup_confirmation_rejected || reason == R.string.startup_confirmation_timed_out
                || reason == R.string.startup_launch_cancelled || reason == R.string.input_only_other_game
                || reason == R.string.guest_game_ended || reason == R.string.guest_blocked
                || reason == R.string.guest_leave_first
                || reason == R.string.guest_nothing_to_join) return Actions.BACK;
        if (decoderFailed) return Actions.BACK;
        if (reason == R.string.startup_host_resolution_unsupported
                || reason == R.string.startup_device_resolution_unsupported) return Actions.SETTINGS;
        if (reason == R.string.startup_invalid_host || reason == R.string.startup_permission_denied
                || reason == R.string.continue_here_browser_stream || reason == R.string.stream_stop_timeout
                || reason == R.string.startup_resume_failed || reason == R.string.startup_launch_failed
                || reason == R.string.startup_session_owner || reason == R.string.startup_app_minimized
                || reason == R.string.startup_quit_failed || reason == R.string.startup_other_account
                || reason == R.string.guest_denied || reason == R.string.guest_unanswered
                || reason == R.string.guest_full || reason == R.string.guest_removed
                || reason == R.string.guest_time_ended) return Actions.RETRY;
        return Actions.ALL;
    }

    void showUnavailableStart(int reason) {
        showFailure(R.string.conn_error_title, game.getString(reason), Actions.BACK);
    }

    void showStartupFailure(String message, boolean decoderFailed, boolean exhausted) {
        int reason = game.conn == null ? 0 : game.conn.getStartupFailureMessage();
        // The PC did answer: nothing is wrong with the connection.
        int title = reason == R.string.startup_other_account ? R.string.startup_other_account_title
                : exhausted ? R.string.conn_terminated_title : R.string.conn_error_title;
        showFailure(title, message, startupActions(reason, decoderFailed, exhausted));
    }

    /** A guest's place in the game ended: what happened, and Reconnect only where asking again can lead anywhere. */
    void showGuestEnded(int text) {
        showFailure(R.string.conn_terminated_title, game.getString(text), startupActions(text, false, false));
    }

    void showReconnectDialog(int title, String message) {
        showFailure(title, message, Actions.ALL);
    }

    void showVideoFailure(String message) {
        showFailure(R.string.conn_terminated_title, message, Actions.RETRY);
    }

    private void showFailure(int title, String message, Actions actions) {
        Intent intent = game.getIntent();
        ConnectingScreen screen = ConnectingScreen.failure(game, intent.getStringExtra(Game.EXTRA_APP_NAME),
                intent.getStringExtra(Game.EXTRA_PC_NAME), game.streamConnection.connectingCover(), game.getString(title), message,
                new ConnectingScreen.Failure() {
                    @Override public int retryLabel() {
                        if (actions != Actions.ALL && actions != Actions.RETRY) return 0;
                        return title == R.string.conn_terminated_title ? R.string.stream_reconnect : R.string.pair_try_again;
                    }

                    @Override public void onTryAgain() {
                        reconnectFromPrompt();
                    }

                    @Override public boolean offerNetworkTest() {
                        return actions == Actions.ALL;
                    }

                    @Override public CharSequence testNetwork() {
                        int result = MoonBridge.testClientConnectivity(com.limelight.utils.ServerHelper.CONNECTION_TEST_SERVER,
                                443, MoonBridge.ML_PORT_FLAG_ALL);
                        return game.getString(result == MoonBridge.ML_TEST_RESULT_INCONCLUSIVE ? R.string.nettest_text_unknown
                                : result == 0 ? R.string.nettest_text_clear : R.string.nettest_text_blocked);
                    }

                    @Override public void onBack() {
                        game.finish();
                    }

                    @Override public CharSequence streamSettings() {
                        if ((actions != Actions.ALL && actions != Actions.SETTINGS) || game.prefConfig == null) return null;
                        return ConnectingScreen.settingsLine(game, game.prefConfig.width, game.prefConfig.height,
                                game.prefConfig.fps, game.prefConfig.bitrate);
                    }

                    // Settings over the failed start would leave a stopped stream behind them: this start ends here, and
                    // Back from Settings is the library the game was started from.
                    @Override public void onStreamSettings() {
                        game.startActivities(settingsAfterFailedStart(game, game.getIntent(), game.isTaskRoot()));
                        game.finish();
                    }
                });
        if (screen == null) return;
        // After the stream ran only the menu's small copy is held: the panel reads the cover at its own size again.
        game.streamConnection.readCoverInto(screen);
        game.menuActions.showTerminalDialog(screen.dialog());
        screen.showFailure();
        if (title == R.string.conn_terminated_title || isReconnect()) screen.followsLostStream();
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

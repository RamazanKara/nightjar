/**
 * Stream connection lifecycle coordinator: surface bind/teardown, startup stage reporting,
 * network loss/return recovery, and delegation to {@link GameTerminationFlow} and
 * {@link NightjarSessionJni}.
 */
package com.limelight;

import android.content.Context;
import android.content.Intent;
import android.content.SharedPreferences;
import android.content.pm.PackageManager;
import android.content.res.Configuration;
import android.graphics.Bitmap;
import android.net.ConnectivityManager;
import android.os.Build;
import android.os.Bundle;
import android.os.Handler;
import android.os.Looper;
import android.os.SystemClock;
import android.view.Display;
import android.view.Surface;
import android.view.View;
import android.widget.TextView;
import android.widget.Toast;

import androidx.annotation.VisibleForTesting;
import androidx.appcompat.app.AlertDialog;

import com.limelight.binding.audio.AndroidAudioRenderer;
import com.limelight.binding.audio.SilentAudioRenderer;
import com.limelight.binding.video.DiscardingDecoderRenderer;
import com.limelight.binding.video.DisplayCapsReporter;
import com.limelight.binding.video.FramePacingPolicy;
import com.limelight.binding.video.RefreshSwitchMonitor;
import com.limelight.console.GameClips;
import com.limelight.console.OpenPlay;
import com.limelight.console.SetupCard;
import com.limelight.nativeapi.NativeApiClient;
import com.limelight.nvstream.av.audio.AudioRenderer;
import com.limelight.nvstream.av.video.VideoDecoderRenderer;
import com.limelight.nvstream.http.ComputerDetails;
import com.limelight.nvstream.http.HostCapabilities;
import com.limelight.nvstream.http.LaunchConfirmation;
import com.limelight.nvstream.http.NvApp;
import com.limelight.nvstream.jni.MoonBridge;
import com.limelight.nvstream.jni.NightjarPolicyJni;
import com.limelight.nvstream.jni.NightjarSessionJni;
import com.limelight.preferences.ControllerMapLayers;
import com.limelight.preferences.ControllersChoice;
import com.limelight.preferences.PreferenceConfiguration;
import com.limelight.ui.ConnectingScreen;
import com.limelight.ui.LaunchCurtainController;
import com.limelight.ui.StreamMenuHint;
import com.limelight.utils.ClipboardSync;
import com.limelight.utils.ShortcutHelper;
import com.limelight.utils.UiHelper;
import com.limelight.utils.WifiDiagnostics;
import com.limelight.utils.WifiDirectListening;
import com.limelight.utils.WifiFacts;

import java.net.InetAddress;
import java.util.Collections;
import java.util.Set;
import java.util.WeakHashMap;

final class GameConnection {
    // The stream screens whose video is on or starting. A reconnect's old screen ends only after the new one started,
    // and a second screen can end while the first streams on.
    private static final Set<GameConnection> videoActive = Collections.newSetFromMap(new WeakHashMap<>());
    private final Game game;
    private final String wakeRelayToken = com.limelight.computers.WakeRelayHost.newStreamToken();
    private boolean wakeRelayStreaming;
    AlertDialog launchConfirmationDialog;
    private boolean streamNetworkLost;
    private volatile Boolean androidTv;
    volatile Bitmap connectingCover;
    volatile Bitmap menuCover;
    HostLossWatch hostLossWatch;
    private Runnable openPlaySettled;
    private GameClips.Session clips;
    volatile boolean streamFailed;
    /** A final access notice already explains the host's graceful goodbye. */
    volatile boolean accessEnded;
    /** The stream did not start, or ended with an error: no stream tip follows it. */
    private volatile boolean endedWithError;
    volatile String movedAwayTo;
    long moveWatchHandle;
    Runnable moveWatchTask;
    android.app.Dialog moveWatchDialog;

    static final long STOP_REPORT_MS = 10_000;
    static final long USB_DETACH_WAIT_MS = 500;
    static final long BLE_CLOSE_WAIT_MS = 3000;
    static final long CONTROLLER_BACK_MS = 1500;
    private final Runnable sayControllerLost = this::sayControllerLost;
    /** What {@link #tellSlowerGames} last told this connection's PC, null before. Main thread. */
    private Boolean toldLeftToPc;
    @VisibleForTesting static final int MOVE_WATCH_READS = 50;

    final LaunchCurtainController launchCurtain;

    GameConnection(Game game) {
        this.game = game;
        launchCurtain = new LaunchCurtainController(game, LaunchCurtainController.NATIVE, screen -> {
            if (game.spinner == screen) game.spinner = null;
            screen.dismiss();
            // Keep wide hero artwork alive until the launch curtain lifts so Showcase never flashes.
            dropConnectingCover();
            game.videoOutput.screens.look();
        }, text -> game.messages.alert(text, Toast.LENGTH_LONG),
                () -> LaunchCurtainController.dismissOnHost(game.conn != null ? game.conn.nativeApiClient() : null));
    }

    void destroyMoveWatch() {
        if (moveWatchTask != null) {
            game.bitrateHandler.removeCallbacks(moveWatchTask);
            moveWatchTask = null;
        }
        moveWatchDialog = null;
        if (moveWatchHandle != 0) {
            long handle = moveWatchHandle;
            moveWatchHandle = 0;
            NightjarSessionJni.moveWatchDestroy(handle);
        }
    }

    void onCreate(Bundle savedInstanceState) {
        if (!GameStreamUiSetup.onCreate(game, this, savedInstanceState)) {
            streamFailed = true;
            game.finish();
        }
    }

    /** A new connection: the PC knows nothing of what an earlier one was told. */
    @VisibleForTesting void requestHostTiming() {
        toldLeftToPc = null;
        tellSlowerGames();
    }

    /**
     * Asks the PC for its timing of each picture, and says with it whether this device leaves evening out a game slower
     * than the stream to the PC: when the stream starts, and again when that changed. Main thread.
     */
    void tellSlowerGames() {
        ComputerDetails host = game.conn == null ? null : game.conn.getHostDetails();
        if (host == null || !host.caps.has(HostCapabilities.Feature.HOST_TIMING)
                || !MoonBridge.hostSupportsControlMessage(MoonBridge.CONTROL_MESSAGE_HOST_TIMING)) {
            return;
        }
        boolean leftToPc = game.decoderRenderer != null && game.decoderRenderer.leavesSlowerGamesToPc();
        if (toldLeftToPc != null && toldLeftToPc == leftToPc
                || !MoonBridge.sendHostTimingRequest(true, game.prefConfig.framePacing, leftToPc)) {
            return;
        }
        if (leftToPc || toldLeftToPc != null) {
            LimeLog.info(leftToPc ? "Slower games: left to the PC, which may repeat their pictures"
                    : "Slower games: no longer left to the PC");
        }
        toldLeftToPc = leftToPc;
    }

    private void requestLinkNotice() {
        game.linkNotice = null;
        game.linkLoweredTold = false;
        if (game.conn == null || !MoonBridge.hostSupportsControlMessage(MoonBridge.CONTROL_MESSAGE_LINK_NOTICE)) {
            return;
        }
        MoonBridge.sendLinkNoticeRequest(true);
    }

    private void startClipboardSync() {
        if (game.clipboardSync != null) { game.clipboardSync.stop(); game.clipboardSync = null; }
        if (game.conn == null || !game.conn.askedForClipboardSync()) return;
        final com.limelight.nvstream.NvConnection conn = game.conn;
        ClipboardSync.ImageTransport transport = conn.hasImageClipboard()
                ? new ClipboardSync.ImageTransport() {
                    @Override public com.limelight.nvstream.http.NvHTTP.ClipboardBlobRef uploadBlob(
                            String mime, java.io.File file, com.limelight.nvstream.http.TransferCancel cancel) throws Exception {
                        return conn.uploadClipboardBlob(mime, file, cancel);
                    }
                    @Override public String downloadBlob(
                            String id, java.io.File dest, com.limelight.nvstream.http.TransferCancel cancel) throws Exception {
                        return conn.downloadClipboardBlob(id, dest, cancel);
                    }
                }
                : null;
        game.clipboardSync = ClipboardSync.forStream(
                game,
                text -> game.messages.alert(text, Toast.LENGTH_LONG),
                conn.hasImageClipboard(),
                transport,
                // Also for the side that is left when the other ends: what that PC copied may still be here.
                game instanceof GameSplitSide);
        if (game.background.held()) game.clipboardSync.pauseForAppSwitch();
        game.clipboardSync.connectionStarted(game.hasWindowFocus());
    }

    int streamFrameRate(float displayRefreshRate) {
        int fps = game.prefConfig.fps;
        if (game.prefConfig.framePacing != PreferenceConfiguration.FRAME_PACING_CAP_FPS) return fps;
        float limitHz = FramePacingPolicy.limitRefreshHz(
                game.desiredRefreshRate, displayRefreshRate, fps, RefreshSwitchMonitor.conditions(game));
        int limited = FramePacingPolicy.limitedFrameRate(fps, limitHz);
        if (limited == FramePacingPolicy.LIMIT_ABOVE_SCREEN) {
            game.prefConfig.framePacing = PreferenceConfiguration.FRAME_PACING_BALANCED;
            LimeLog.info("Using drop mode for FPS > Hz");
            return fps;
        }
        if (limited == FramePacingPolicy.LIMIT_BOGUS_SCREEN) {
            game.prefConfig.framePacing = PreferenceConfiguration.FRAME_PACING_BALANCED;
            LimeLog.info("Bogus refresh rate: " + Math.round(limitHz));
            return fps;
        }
        if (limited != fps) LimeLog.info("Adjusting FPS target for screen to " + limited);
        return limited;
    }

    boolean isAndroidTv() {
        Boolean tv = androidTv;
        if (tv == null) {
            tv = game.getPackageManager().hasSystemFeature(PackageManager.FEATURE_TELEVISION)
                    || game.getPackageManager().hasSystemFeature(PackageManager.FEATURE_LEANBACK);
            androidTv = tv;
        }
        return tv;
    }

    private boolean streamsOverWifi() {
        WifiFacts facts = game.wifiDiagnostics.latest();
        return game.connected && facts != null && facts.onWifi();
    }

    private void tellWifiDirectStopped() {
        if (!game.connected) return;
        game.messages.follow(game.getString(R.string.stream_wifi_direct_stopped));
        game.messages.follow(game.getString(R.string.stream_wifi_direct_miracast));
    }

    boolean streamEnding() { return game.streamTerminated || game.exiting || game.connectionStopThread != null; }

    void noteVideoDisplay(Display display, boolean removed) {
        game.videoDisplayOff = removed || !display.isValid() || display.getState() != Display.STATE_ON;
        AndroidAudioRenderer audio = game.audioRenderer;
        if (audio != null) audio.noteVideoMode(game.videoDisplayOff ? 0 : display.getMode().getModeId());
        game.stagedExit.onDisplayChanged(SystemClock.uptimeMillis());
    }

    ConnectingScreen showConnecting(String word) {
        return showConnecting(word, null);
    }

    /** Puts the connecting screen away, or the last picture a reconnect holds in its place. */
    void dismissConnecting() {
        if (game.spinner != null) {
            game.spinner.dismiss();
            game.spinner = null;
        }
        game.streamRecovery.endHold();
    }

    ConnectingScreen showConnecting(String word, String detail) {
        dismissConnecting();
        Intent intent = game.getIntent();
        ConnectingScreen screen = ConnectingScreen.show(game, intent.getStringExtra(Game.EXTRA_APP_NAME),
                intent.getStringExtra(Game.EXTRA_PC_NAME), word,
                detail, () -> {
                    // Stop the route wait and any queued hand-off before the activity goes away.
                    game.streamRecovery.cancelAutomaticRecovery();
                    game.finish();
                });
        if (screen == null) return null;
        // While its window has the focus, it gets the other side's controllers too.
        if (game instanceof GameSplitSide) ((GameSplitSide) game).split.watch(screen.dialog());
        if (game.streamRecovery.isReconnect()) screen.followsLostStream();
        GameStreamUiSetup.readCoverInto(game, this, screen);
        return screen;
    }

    // Until the Control Center was opened once here, a first connect says how to open it. Called once the app and
    // the button settings are read, which the first screen is built ahead of.
    // On a TV it says first, at every start, that no controller is connected: in time to fetch one.
    void showMenuHint(ConnectingScreen screen) {
        if (screen == null || game.streamRecovery.isReconnect() || !leavesByMenu()) return;
        String controller = missesController(game.overlays.hasController())
                ? game.getString(R.string.stream_no_controller) : "";
        // Back cancels the start while this screen is up: the line says where it is for.
        String menu = StreamMenuHint.seen(game) ? ""
                : game.getString(R.string.stream_menu_hint_connecting, game.overlays.streamMenuHintText());
        screen.showMenuHint(controller + (controller.isEmpty() || menu.isEmpty() ? "" : "\n") + menu);
    }

    /** A game's picture in the main window: there the menu is the way out. */
    boolean leavesByMenu() {
        return !DualScreen.isSecond(game.getIntent())
                && game.app.getRole() != NvApp.Role.INPUT_ONLY && !game.app.isControlAction();
    }

    /** Over the first game, how to get to the menu and out: once connected, and again when what stood over it is gone. */
    void sayWayOut() {
        if (!game.connected || !StreamMenuHint.due(game)) return;
        game.bitrateHandler.removeCallbacks(game.showStreamMenuHint);
        game.bitrateHandler.postDelayed(game.showStreamMenuHint, 1500);
    }

    /** Whether someone on the sofa has only the remote for a game: no controller, nor touch controls in its place. */
    private boolean missesController(boolean connected) {
        return (game.getResources().getConfiguration().uiMode & Configuration.UI_MODE_TYPE_MASK)
                == Configuration.UI_MODE_TYPE_TELEVISION
                && game.prefConfig != null && !game.prefConfig.onscreenController
                && game.app != null && game.app.getRole() == NvApp.Role.STREAM
                && !DualScreen.isSecond(game.getIntent())
                && ControllersChoice.missesOne(game.prefConfig.sendControllers, connected);
    }

    /** The first controller came or the last one went, on the main thread. */
    void controllerPresenceChanged(boolean connected) {
        game.bitrateHandler.removeCallbacks(sayControllerLost);
        // Also while the launch curtain keeps that screen over the running stream.
        showMenuHint(game.spinner);
        // The USB driver takes a controller over from Android, which is away for a moment then.
        if (game.connected && !connected) game.bitrateHandler.postDelayed(sayControllerLost, CONTROLLER_BACK_MS);
    }

    private void sayControllerLost() {
        if (game.connected && game.foreground && !game.isFinishing() && missesController(game.physicalControllerConnected)) {
            game.messages.alert(R.string.stream_controller_lost, Toast.LENGTH_LONG);
        }
    }

    void readCoverInto(ConnectingScreen screen) { GameStreamUiSetup.readCoverInto(game, this, screen); }
    Bitmap connectingCover() { Bitmap full = connectingCover; return full != null ? full : menuCover; }
    void dropConnectingCover() { connectingCover = null; }
    void dropAllCovers() { connectingCover = null; menuCover = null; }

    void stageStarting(final String stage) { showStage(stageText(stage)); }

    void showStage(int words) {
        game.runOnUiThread(() -> {
            if (game.spinner == null || !game.connecting) return;
            String text = game.getString(words);
            // A replacement activity keeps the retry number through every stage of this attempt.
            if (game.streamRecovery.isRecoveryAttempt()) game.spinner.setWord(text);
            else game.spinner.setStage(text);
        });
    }

    static int stageText(String stage) {
        String key = NightjarSessionJni.stageTextKey(stage);
        if (key == null) return R.string.conn_starting;
        switch (key) {
            case "finding_pc": return R.string.conn_stage_finding;
            case "setting_up_stream": return R.string.conn_stage_setup;
            case "starting_stream": return R.string.conn_stage_stream;
            case "starting_video": return R.string.conn_stage_video;
            case "starting_audio": return R.string.conn_stage_audio;
            case "connecting_input": return R.string.conn_stage_input;
            default: return R.string.conn_starting;
        }
    }

    // Instant Replay on the Control Center's Clips, once the native capabilities say the host offers it. UI thread.
    private void startStreamDvr() {
        if (!game.connected || game.isFinishing()) return;
        game.streamDvr = null;
        boolean announced = MoonBridge.hostSupportsControlMessage(MoonBridge.CONTROL_MESSAGE_STREAM_DVR);
        if (!com.limelight.ui.StreamMenuDvrSection.offered(
                com.limelight.ui.StreamMenuDvrSection.hostOffers(game.conn.getHostDetails()), announced, game.app.getRole())) return;
        game.streamDvr = new com.limelight.ui.StreamMenuDvrSection(game, MoonBridge::sendStreamDvr,
                text -> game.messages.alert(text, Toast.LENGTH_LONG), SystemClock::elapsedRealtime);
        game.streamDvr.setOnChange(game.menuActions::refreshStreamMenu);
        game.streamDvr.start();
        if (clips == null && !(game instanceof GameSplitSide)) clips = GameClips.begin(game.conn, game.app);
    }

    private void startStreamGuests() {
        if (!game.connected || game.isFinishing() || game.streamGuests != null
                || !game.conn.offersSessionGuests() || game.app.getRole() != NvApp.Role.STREAM) {
            return;
        }
        NativeApiClient client = game.conn.nativeApiClient();
        if (client == null) return;
        game.streamGuests = new StreamGuests(game, client);
        game.streamGuests.start(game.conn.mayInviteGuests(),
                MoonBridge.hostSupportsControlMessage(MoonBridge.CONTROL_MESSAGE_GUESTS_CHANGED));
    }

    private void startHostLossWatch() {
        if (hostLossWatch != null) hostLossWatch.stop();
        hostLossWatch = null;
        if (game.conn == null) return;
        if (!MoonBridge.hostLossAvailable()) {
            LimeLog.warning("A PC that shuts down is told only by the recovery running out: libnightjar_core.so did not load");
            return;
        }
        InetAddress host = HostLossWatch.parse(MoonBridge.getHostAddress());
        if (host == null) {
            LimeLog.warning("A PC that shuts down is told only by the recovery running out: the stream's address is unknown");
            return;
        }
        ConnectivityManager connectivity = (ConnectivityManager) game.getSystemService(Context.CONNECTIVITY_SERVICE);
        hostLossWatch = new HostLossWatch(connectivity, host, game.conn.hostHttpsPort());
    }

    private void endPlayback() {
        if (game.coverControls != null) {
            game.coverControls.stop();
            game.coverControls = null;
        }
        game.videoOutput.stopDecoderWarmup();
        launchCurtain.end();
    }

    // The main thread owns the live set and starts each attempt. A cancelled worker
    // must not put a cleared marker back or replace the next stream's host.
    private static long nextAttempt;
    private static long markedAttempt; // guarded by the shared DecoderTombstone preferences
    private volatile long videoAttempt;

    Runnable markVideoActive() {
        videoActive.add(this);
        long attempt = videoAttempt = ++nextAttempt;
        SharedPreferences tombstone = game.tombstonePrefs;
        String host = game.getIntent().getStringExtra(Game.EXTRA_PC_UUID);
        return () -> {
            if (tombstone == null) return;
            synchronized (tombstone) {
                if (videoAttempt != attempt || markedAttempt >= attempt) return;
                com.limelight.binding.video.CrashAccounting.markStreamActive(tombstone, host, android.os.Process.myPid());
                markedAttempt = attempt;
            }
        };
    }

    void clearVideoActive() {
        videoAttempt = 0;
        videoActive.remove(this);
        if (videoActive.isEmpty()) {
            com.limelight.binding.video.CrashAccounting.clearStreamActive(game.tombstonePrefs);
        }
    }

    /** Known before the stream is taken down, which is when Home is in front again. */
    void setEndedWithError(boolean failed) {
        endedWithError = failed;
        com.limelight.tips.StreamTips.failed(failed);
    }

    private void wakeRelayStreaming(boolean active) {
        if (wakeRelayStreaming == active) return;
        wakeRelayStreaming = active;
        com.limelight.computers.WakeRelayHost.noteStreaming(game, wakeRelayToken, active);
    }

    void stopConnection() {
        com.limelight.ui.UiSoundscape.releaseForStream(game);
        wakeRelayStreaming(false);
        game.background.stopping();
        if (game.attemptedConnection && game.decoderRenderer != null
                && game.videoOutput.keepsLayerOverVideo()) {
            // Stop feeding the decoder before the layer over the video goes, so a TV whose
            // firmware has the compositor fault never reconfigures composition under new frames.
            game.decoderRenderer.prepareForStop();
        }
        if (game.conn != null) {
            ComputerDetails details = game.conn.getHostDetails();
            if (details != null && details.uuid != null) {
                com.limelight.console.HostFeed.noteStreamEnded(details.uuid);
            }
        }
        // The bitrate, the renderer and the settings are still the stream's.
        if (game.connecting || game.connected || endedWithError) game.streamTips.stop(endedWithError);
        destroyMoveWatch();
        endPlayback();
        game.menuActions.hostActions.stopSpatialSound();
        if (hostLossWatch != null) hostLossWatch.stop();
        if (openPlaySettled != null) game.bitrateHandler.removeCallbacks(openPlaySettled);
        game.adaptation.stopFoundationAbr();
        if (game.keyboardInput != null) game.keyboardInput.releaseKeyboardInput();
        else game.stylusButtons.releaseAll();
        game.touchInput.releaseDesktopInput();
        if (game.trackpadPointer != null) game.trackpadPointer.stopMomentum();
        game.streamRecovery.rememberMicrophoneMute();
        game.streamRecovery.cancelAutomaticRecovery();
        if (game.gameTouchControls != null) game.gameTouchControls.releaseInput();
        game.overlays.stopHardwareMetricsPolling();
        game.audioRenderer = null;
        game.lifecycle.stopSpokenSound();
        game.screenHold.stop();
        game.darkSecondScreen.dismiss();
        if (game.lowLatencyWifiLock != null && game.lowLatencyWifiLock.isHeld()) game.lowLatencyWifiLock.release();
        if (game.highPerfWifiLock != null && game.highPerfWifiLock.isHeld()) game.highPerfWifiLock.release();
        game.streamMenuAction = null;
        game.windowFocusActions.clear();
        game.getWindow().getDecorView().removeCallbacks(game.runWindowFocusActions);
        game.bitrateHandler.removeCallbacks(game.updateBitrate);
        game.bitrateHandler.removeCallbacks(game.updateRateChangeBitrate);
        game.bitrateHandler.removeCallbacks(game.expireRateChanges);
        if (game.rateChanges != null) game.rateChanges.stopAutomatic();
        game.rateChanges = null;
        game.linkNotice = null;
        game.linkLoweredTold = false;
        game.adaptation.clientTookBitrate = false;
        game.bitrateHandler.removeCallbacks(game.checkReconfigure);
        game.bitrateHandler.removeCallbacks(game.updateQuality);
        game.videoOutput.screens.stop();
        game.videoOutput.clearDecoderActions();
        if (game.adaptiveQuality != null) game.adaptiveQuality.close();
        game.adaptiveQuality = null;
        game.pendingQualityTarget = null;
        if (game.adaptiveBitrate != null) game.adaptiveBitrate.close();
        game.adaptiveBitrate = null;
        game.qualityAutoBitrate = false;
        game.bitrateHandler.removeCallbacks(game.adaptation.sampleStreamHealth);
        game.bitrateHandler.removeCallbacks(game.videoOutput.pollContentRateVote);
        game.videoOutput.stopRefreshSwitchPolling();
        if (game.wifiDiagnostics != null) game.wifiDiagnostics.stop();
        if (game.pyroWaveBitrate != null) game.pyroWaveBitrate.close();
        game.pyroWaveBitrate = null;
        game.displayCapsReporter = null;
        game.touchInput.stopHostCursorShapes();
        final java.util.concurrent.CountDownLatch pendingSleepSuspend = game.takePendingSleepSuspend();
        game.menuActions.forgetPcStates();
        if (game.clipboardSync != null) { game.clipboardSync.stop(); game.clipboardSync = null; }
        if (game.streamGuests != null) { game.streamGuests.stop(); game.streamGuests = null; }
        if (game.audioHapticsEngine != null) { game.audioHapticsEngine.stop(); game.audioHapticsEngine = null; }
        if (game.usbWaveformCompanion != null) { game.usbWaveformCompanion.stop(); game.usbWaveformCompanion = null; }
        if (game.usbRumbleCompanion != null) { game.usbRumbleCompanion.stop(); game.usbRumbleCompanion = null; }
        if (game.btHidRumbleCompanion != null) { game.btHidRumbleCompanion.stop(); game.btHidRumbleCompanion = null; }
        game.usb.stop();
        com.limelight.binding.usb.UsbForwarding detaching = game.usbForwarding;
        if (detaching != null) { detaching.stop(); game.usbForwarding = null; }
        com.limelight.binding.input.driver.SteamControllerBleManager stoppingBle = releaseUsbDriverBinder(true);
        clearVideoActive();
        if (game.connecting || game.connected) {
            game.connecting = game.connected = false;
            if (game.modernController != null) game.modernController.refreshGyro();
            game.videoOutput.updatePipAutoEnter();
            game.videoOutput.updateCompositorHeartbeat();
            if (game.controllerHandler != null) game.controllerHandler.stop();
            if (game.lifecycle.microphoneMutedForReconnect()) game.getIntent().putExtra(Game.EXTRA_MICROPHONE_MUTED, true);
            UiHelper.notifyStreamEnded(game);
            com.limelight.nvstream.NvConnection stoppingConn = game.conn;
            GameClips.Session played = clips;
            int expected = game.streamDvr == null ? 0 : game.streamDvr.expectedAtStop();
            clips = null;
            Thread stopping = new Thread(() -> {
                if (pendingSleepSuspend != null) {
                    try {
                        if (!pendingSleepSuspend.await(AutoQuickSuspendPolicy.STOP_WAIT_MS,
                                java.util.concurrent.TimeUnit.MILLISECONDS)) {
                            LimeLog.warning("Auto Quick Suspend: suspend request still running after "
                                    + AutoQuickSuspendPolicy.STOP_WAIT_MS + " ms; stopping stream");
                        }
                    } catch (InterruptedException e) {
                        Thread.currentThread().interrupt();
                    }
                }
                if (detaching != null && !detaching.awaitDetaches(USB_DETACH_WAIT_MS)) {
                    LimeLog.warning("USB: detaches still running when the stream stopped");
                }
                if (stoppingBle != null && !stoppingBle.awaitClose(BLE_CLOSE_WAIT_MS)) {
                    LimeLog.warning("SteamControllerBle: restore writes still running when the stream stopped");
                }
                stoppingConn.stop();
                if (played != null) played.ended(expected);
            }, "Stop stream");
            game.connectionStopThread = stopping;
            stopping.start();
            LimeLog.info("Stream stopping");
            new Handler(Looper.getMainLooper()).postDelayed(() -> {
                String stuck = stuckStopReport(stopping);
                if (stuck != null) LimeLog.severe(stuck);
            }, STOP_REPORT_MS);
        } else if (stoppingBle != null) {
            if (Looper.myLooper() != Looper.getMainLooper()) {
                if (!stoppingBle.awaitClose(BLE_CLOSE_WAIT_MS)) {
                    LimeLog.warning("SteamControllerBle: restore writes still running when the stream stopped");
                }
            } else {
                Thread stopping = new Thread(() -> {
                    if (!stoppingBle.awaitClose(BLE_CLOSE_WAIT_MS)) {
                        LimeLog.warning("SteamControllerBle: restore writes still running when the stream stopped");
                    }
                }, "Stop BLE");
                if (game.connectionStopThread == null || !game.connectionStopThread.isAlive()) {
                    game.connectionStopThread = stopping;
                }
                stopping.start();
            }
        }
    }

    static String stuckStopReport(Thread stopping) {
        if (!stopping.isAlive()) return NightjarSessionJni.sessionStuckStopReport(false, "");
        StringBuilder lines = new StringBuilder();
        for (StackTraceElement frame : stopping.getStackTrace()) lines.append("\n  at ").append(frame);
        return NightjarSessionJni.sessionStuckStopReport(true, lines.toString());
    }

    void releaseUsbDriverBinder() {
        releaseUsbDriverBinder(false);
    }

    private com.limelight.binding.input.driver.SteamControllerBleManager releaseUsbDriverBinder(boolean deferAwait) {
        game.usbDriverReleased = true;
        game.xboxRumbleQuestion.stop();
        game.bluetoothRumbleQuestion.stop();
        game.usbControllerPrompt.destroy();
        com.limelight.binding.input.driver.SteamControllerBleManager bleManager = game.steamControllerBleManager;
        if (bleManager != null) {
            game.steamControllerBleManager = null;
            bleManager.stop();
            if (!deferAwait) {
                if (Looper.myLooper() != Looper.getMainLooper()) {
                    bleManager.awaitClose(BLE_CLOSE_WAIT_MS);
                } else {
                    Thread stopping = new Thread(() -> bleManager.awaitClose(BLE_CLOSE_WAIT_MS), "Stop BLE");
                    if (game.connectionStopThread == null || !game.connectionStopThread.isAlive()) {
                        game.connectionStopThread = stopping;
                    }
                    stopping.start();
                }
            }
        }
        if (game.usbDriverBinder != null) {
            game.usbDriverBinder.setListener(null);
            game.usbDriverBinder.setStateListener(null);
            game.usbDriverBinder.stop();
            game.usbDriverBinder = null;
        }
        return bleManager;
    }

    void streamMoved(String device) {
        LimeLog.info("The resume stopped: the stream moved to " + device);
        movedAwayTo = device;
    }

    void stageFailed(final String stage, final int portFlags, final int errorCode) {
        GameTerminationFlow.stageFailed(game, this, stage, portFlags, errorCode);
    }

    void connectionTerminated(final int reportedErrorCode) {
        // Stop immediately, even when recovery checks delay stopConnection or a dialog skips it.
        game.runOnUiThread(this::endPlayback);
        GameTerminationFlow.connectionTerminated(game, this, reportedErrorCode);
    }

    /** Whether the PC or this device already steers the bitrate, so lowering it by hand is no advice. */
    private boolean bitrateIsAutomatic() {
        return game.prefConfig.automaticBitrate || game.adaptiveQuality != null
                || game.adaptation.isAdaptiveBitrateEnabled() || game.adaptation.isRateChangeBitrateOn();
    }

    void connectionStatusUpdate(final int connectionStatus) {
        game.runOnUiThread(() -> {
            if (!game.connected || game.isFinishing() || game.isDestroyed()) return;
            game.poorConnection = connectionStatus == MoonBridge.CONN_STATUS_POOR;
            if (game.prefConfig.disableWarnings || streamNetworkLost) return;
            if (connectionStatus == MoonBridge.CONN_STATUS_POOR) {
                game.notificationOverlayView.setText(game.getResources().getString(
                        game.prefConfig.bitrate > 5000 && !bitrateIsAutomatic() ? R.string.slow_connection_msg : R.string.poor_connection_msg));
                game.requestedNotificationOverlayVisibility = View.VISIBLE;
            } else if (connectionStatus == MoonBridge.CONN_STATUS_OKAY) {
                game.requestedNotificationOverlayVisibility = View.GONE;
            }
            if (!game.isHidingOverlays) game.notificationOverlayView.setVisibility(game.requestedNotificationOverlayVisibility);
        });
    }

    void streamNetworkLost() {
        game.runOnUiThread(() -> {
            if (!game.connected || game.displayedFailureDialog || game.isFinishing() || game.isDestroyed()) return;
            streamNetworkLost = true;
            boolean promises = game.streamRecovery.recoversAutomatically()
                    && game.prefConfig.networkGraceSeconds * 1000 <= NightjarPolicyJni.RECOVERY_PEER_TIMEOUT_MS;
            game.notificationOverlayView.setText(game.getString(
                    promises ? R.string.stream_network_lost_reconnecting : R.string.stream_network_lost));
            game.requestedNotificationOverlayVisibility = View.VISIBLE;
            if (!game.isHidingOverlays) game.notificationOverlayView.setVisibility(View.VISIBLE);
        });
    }

    void streamNetworkReturned(final int change, final boolean metered) {
        game.runOnUiThread(() -> {
            if (streamNetworkLost) {
                streamNetworkLost = false;
                game.requestedNotificationOverlayVisibility = View.GONE;
                if (!game.isHidingOverlays) game.notificationOverlayView.setVisibility(View.GONE);
            }
            if (!game.connected || game.displayedFailureDialog || game.isFinishing() || game.isDestroyed()
                    || game.prefConfig == null || !game.streamRecovery.videoStarted()
                    || !NightjarPolicyJni.recoveryReconnectsAtOnce(
                            change == MoonBridge.NETWORK_CANNOT_CONTINUE, metered,
                            game.prefConfig.roamingMetered, game.prefConfig.autoReconnect,
                            game.prefConfig.networkGraceSeconds * 1000)) {
                return;
            }
            LimeLog.info("The network is back on another address the stream did not roam to: reconnecting now");
            if (!game.streamRecovery.tryAutomaticRecovery(false, true)) {
                LimeLog.warning("The network is back, but no automatic reconnection is possible now");
            }
        });
    }

    void playerLeft() {
        if (streamFailed || !OpenPlay.isAutoStart(game.getIntent())) return;
        if (game.streamRecovery.isRecoveryAttempt() && !game.connected) return;
        OpenPlay.streamEnded(game, 0, true);
    }

    void automaticStartStopped() { OpenPlay.streamEnded(game, 0, true); }

    void connectionStarted() {
        game.runOnUiThread(() -> {
            if (!game.connecting || game.isFinishing() || game.isDestroyed()) return;
            if (OpenPlay.isAutoStart(game.getIntent())) {
                if (openPlaySettled != null) game.bitrateHandler.removeCallbacks(openPlaySettled);
                openPlaySettled = OpenPlay.settleAfter(game, game.bitrateHandler);
            }
            game.connected = true;
            GameClips.streamStarted();
            // It says how to start a game: they have.
            SetupCard.dismiss(game);
            if (game.getIntent().getBooleanExtra(SplitScreen.EXTRA_OPEN_SETUP, false)) {
                game.getIntent().removeExtra(SplitScreen.EXTRA_OPEN_SETUP);
                game.menuActions.showSplitScreen();
            }
            // Stays over the stream while the game starts on the PC, when the launch has a curtain.
            if (game.spinner != null) {
                game.spinner.setDetail(null);
                game.spinner.setOnMenuListener(game::showStreamMenuFromController);
                launchCurtain.hold(game.spinner);
            } else {
                // A reconnect under its last picture has no connecting screen: the curtain takes the picture's place.
                launchCurtain.hold(() -> {
                    game.spinner = showConnecting(game.getString(R.string.launch_curtain_starting));
                    if (game.spinner != null) game.spinner.setOnMenuListener(game::showStreamMenuFromController);
                    return game.spinner;
                });
            }
            if (!launchCurtain.isDown()) dropConnectingCover();
            game.videoOutput.startDecoderWarmup();
            game.videoOutput.updatePlaybackState();
            startHostLossWatch();
            game.conn.refreshNativeHostControl(() -> game.runOnUiThread(() -> {
                game.usb.start();
                startStreamGuests();
                startStreamDvr();
            }));
            game.menuActions.hostActions.watchSpatialSound();
            game.getIntent().removeExtra(Game.EXTRA_RECOVERY_MEDIA_FAILURE);
            game.bitrateHandler.removeCallbacks(game.adaptation.sampleStreamHealth);
            game.bitrateHandler.postDelayed(game.adaptation.sampleStreamHealth, 1000);
            game.streamTips.start();
            game.bitrateHandler.removeCallbacks(game.videoOutput.pollContentRateVote);
            if (game.prefConfig.contentRateFrameRate) game.bitrateHandler.postDelayed(game.videoOutput.pollContentRateVote, 1000);
            game.videoOutput.startRefreshSwitchPolling();
            if (game.wifiDiagnostics == null) game.wifiDiagnostics = new WifiDiagnostics(game);
            game.wifiDiagnostics.start();
            game.wifiDirect = WifiDirectListening.create(game, isAndroidTv(), this::streamsOverWifi,
                    () -> game.runOnUiThread(this::tellWifiDirectStopped));
            game.streamRecovery.onStreamConnected(SystemClock.elapsedRealtime());
            game.recoveryAppId = game.app.getControl() == NvApp.Control.NONE
                    ? game.app.getAppId() : game.conn.getHostDetails().runningGameId;
            game.recoveryAppUuid = game.app.getControl() == NvApp.Control.NONE
                    ? game.app.getAppUuid() : game.conn.getHostDetails().runningGameUuid;
            game.controllerHandler.setMapScope(ControllerMapLayers.Scope.played(
                    game.getIntent().getStringExtra(Game.EXTRA_PC_UUID), game.app, game.conn.getHostDetails()));
            game.touchInput.updateGameTouchProfile();
            game.magnifier.onStreamReady();
            game.controllerHandler.resendControllerArrivals();
            game.overlays.updateHardwareMetricsPolling();
            LimeLog.info("Stream connected");
            game.connecting = false;
            DualScreen.start(game);
            game.darkSecondScreen.update();
            if (android.os.Build.VERSION.SDK_INT >= 34 && !game.prefConfig.dualScreen &&
                    game.conn.canSendInput() && game.app.getRole() != com.limelight.nvstream.http.NvApp.Role.INPUT_ONLY &&
                    !DualScreen.isSecond(game.getIntent()) && !SplitScreen.isSide(game.getIntent()) &&
                    game.externalPresentation == null && game.videoOutput.getVideoDisplay().getDisplayId() == android.view.Display.DEFAULT_DISPLAY) {
                game.coverControls = new com.limelight.binding.input.pad.CoverControls(game, game.controllerHandler::reportCoverState,
                        game.prefConfig, () -> game.grabbedInput && game.connected && game.conn != null && game.conn.canSendInput()
                                && !game.isFinishing() && !game.isDestroyed());
            }
            if (!game.streamRecovery.isRecoveryAttempt()) {
                if (!game.prefConfig.disableWarnings) {
                    com.limelight.update.UpdateFlow.notifyForStream(game, game.conn.getHostDetails(),
                            () -> game.foreground && game.connected, text -> game.messages.alert(text, Toast.LENGTH_LONG));
                }
                // The PC's setup fallback, once per launch: a recovery's resume does not repeat it.
                // When warnings are hidden (default), launch warnings stay in the status line only.
                String warningCode = game.conn.getLaunchWarningCode();
                String warning = com.limelight.nvstream.http.LaunchWarning.text(
                        warningCode, game.conn.getLaunchWarningMessage(),
                        game.getString(R.string.launch_warning_virtual_display_unavailable),
                        game.getString(R.string.launch_warning_virtual_display_disabled_by_client),
                        game.getString(R.string.launch_warning_split_controllers));
                if (warning != null) {
                    if (com.limelight.nvstream.http.LaunchWarning.alert(warningCode, game.prefConfig.disableWarnings)) {
                        game.messages.alert(warning, Toast.LENGTH_LONG);
                    } else {
                        game.messages.note(warning);
                    }
                }
            }
            if (game.app.getRole() != NvApp.Role.INPUT_ONLY && !game.app.isControlAction()) {
                if (game.app.getRole() == NvApp.Role.STREAM && !DualScreen.isSecond(game.getIntent())) {
                    StreamMenuHint.suggestGameMode(game, game.messages);
                }
                game.displayCapsReporter = new DisplayCapsReporter(MoonBridge::sendDisplayCaps);
                game.videoOutput.reportDisplayCaps();
            }
            game.videoOutput.startReconfigureTracking();
            requestHostTiming();
            requestLinkNotice();
            game.keyboardInput.requestTextInput();
            startClipboardSync();
            game.touchInput.updateHostCursorShapes();
            game.touchInput.updateMicButton();
            if (!game.conn.canSendInput()) {
                if (game.gameTouchControls != null) game.gameTouchControls.hideForPip(true);
                if (game.modernController != null) game.modernController.hide();
                game.onscreenControls.updatePlacement();
                if (game.micButton != null) game.micButton.setSuppressed(true);
                game.controllerHandler.stop();
                game.touchInput.setInputGrabState(false);
            }
            if (game.app.isSmallStreamInputOnly() && game.externalPresentation == null) {
                ((TextView) game.findViewById(R.id.inputOnlyStatus)).setText(game.getString(
                        R.string.input_only_small_stream_status, NightjarPolicyJni.INPUT_ONLY_ESTIMATED_KBPS / 1000f));
            }
            game.findViewById(R.id.inputOnlyStatus).setVisibility(
                    game.app.getRole() == NvApp.Role.INPUT_ONLY || game.externalPresentation != null ? View.VISIBLE : View.GONE);
            if (game.decoderRenderer != null) game.conn.noteActiveFormat(game.decoderRenderer.getActiveVideoFormat());
            game.currentBitrate = game.app.isSmallStreamInputOnly() ? game.prefConfig.bitrate : game.conn.getStartBitrateKbps();
            game.overlays.notePyroWaveFallback();
            game.adaptation.startStreamBitrate();
            if (game instanceof GameSplitSide) ((GameSplitSide) game).splitStreamStarted();
            game.videoOutput.whenDecoderReady("start", game.adaptation::startAdaptiveQuality);
            game.videoOutput.updatePipAutoEnter();
            if (!game.conn.getHostDetails().hasPermission(ComputerDetails.PERMISSION_INPUT)) {
                game.messages.alert(R.string.stream_input_denied, Toast.LENGTH_LONG);
            }
            game.bitrateHandler.postDelayed(() -> {
                if (game.foreground && game.connected && game.streamMenu == null && !game.isFinishing()) {
                    game.touchInput.setInputGrabState(true);
                }
            }, 500);
            game.screenHold.start();
            UiHelper.notifyStreamConnected(game);
            game.videoOutput.hideSystemUi(1000);
            game.callNotice.refresh();
            sayWayOut();
        });
        // The saved PC key and display name belong to this device. Only the live host
        // knows whether this stream may publish a game shortcut or TV card.
        if (game.conn == null) return;
        ComputerDetails live = game.conn.getHostDetails();
        ComputerDetails computer = new ComputerDetails();
        computer.pairState = live.pairState;
        computer.permission = live.permission;
        computer.name = game.pcName;
        computer.uuid = game.getIntent().getStringExtra(Game.EXTRA_PC_UUID);
        ShortcutHelper shortcutHelper = new ShortcutHelper(game);
        shortcutHelper.reportComputerShortcutUsed(computer);
        if (game.appName != null) {
            shortcutHelper.reportGameLaunched(computer, game.app, game.getIntent().getStringExtra(Game.EXTRA_APP_ART_KEY));
        }
    }

    void displayMessage(final String message) {
        game.runOnUiThread(() -> {
            game.connectionErrorMessage = message;
            if (game.connected) game.messages.alert(message, Toast.LENGTH_LONG);
        });
    }

    void launchConfirmationRequired(LaunchConfirmation confirmation) {
        GameMoveFlow.launchConfirmationRequired(game, this, confirmation);
    }

    void launchConfirmationFinished() {
        game.runOnUiThread(() -> {
            game.pendingConfirmation = null;
            if (launchConfirmationDialog != null) { launchConfirmationDialog.dismiss(); launchConfirmationDialog = null; }
            if (game instanceof GameSplitSide) ((GameSplitSide) game).split.answered();
        });
    }

    void launchActionCompleted(String message) {
        game.runOnUiThread(() -> {
            if (!game.isFinishing()) {
                game.messages.alertForce(message, Toast.LENGTH_LONG);
                game.finish();
            }
        });
    }

    void displayTransientMessage(final String message) {
        game.runOnUiThread(() -> {
            if (game.prefConfig.disableWarnings) game.messages.note(message);
            else game.messages.countedNotice(message);
        });
    }

    void startConnectionOnSurface() {
        if (!game.surfaceCreated || game.isFinishing() || game.isDestroyed()) return;
        if (!game.attemptedConnection) {
            if (game.streamRecovery.isRecoveryAttempt()) {
                long deadlineFrom = game.streamRecovery.isTripResume()
                        ? game.getIntent().getLongExtra(Game.EXTRA_TRIP_RESUME_STARTED, 0) : game.recoveryStartedAt;
                long remaining = NightjarPolicyJni.RECOVERY_WINDOW_MS - (SystemClock.elapsedRealtime() - deadlineFrom);
                if (remaining <= 0) {
                    game.attemptedConnection = true;
                    dismissConnecting();
                    game.streamRecovery.showReconnectDialog(
                            R.string.conn_terminated_title, game.getString(R.string.stream_recovery_exhausted));
                    return;
                }
                game.bitrateHandler.postDelayed(game.recoveryTimeout, remaining);
            }
            game.attemptedConnection = true;
            game.connecting = true;
            game.videoOutput.updateCompositorHeartbeat();
            LimeLog.info("Stream starting");
            UiHelper.notifyStreamConnecting(game);
            int targetWidth = game.xrVideoWidth > 0 ? game.xrVideoWidth : game.renderView.getWidth();
            int targetHeight = game.xrVideoHeight > 0 ? game.xrVideoHeight : game.renderView.getHeight();
            game.decoderRenderer.setRenderTarget(game.videoSurface, targetWidth, targetHeight);
            game.decoderRenderer.setVideoView(game.usesExternalXrSurface() ? null : game.renderView.getSurfaceView());
            Renderers renderers = renderers(game.app.isSmallStreamInputOnly(), game.prefConfig.muteAudio,
                    game.decoderRenderer, game, game.prefConfig.enableAudioFx,
                    game.prefConfig.usbDualSenseHaptics ? game.controllerHandler.headphoneAudioSink() : null,
                    game.prefConfig.audioOutputDevice, game.prefConfig.soundAsMedia, game.prefConfig.soundBufferMs);
            AndroidAudioRenderer androidAudio = renderers.audio instanceof AndroidAudioRenderer
                    ? (AndroidAudioRenderer) renderers.audio : null;
            if (androidAudio != null) {
                androidAudio.setSpdif(game.prefConfig.audioPassthroughSpdif);
                androidAudio.setSpdifRefusedListener(game.streamRecovery::onSpdifRefused);
                if (game.getIntent().getBooleanExtra(Game.EXTRA_SPDIF_OFF, false)) androidAudio.refuseSpdif();
                androidAudio.rememberSound(game.getIntent().getStringExtra(Game.EXTRA_PC_UUID));
                androidAudio.noteVideoMode(game.videoOutput.getVideoDisplay().getMode().getModeId());
                androidAudio.setLocalVolume(game.lifecycle.streamVolume());
                androidAudio.setLocalMuted(game.localStreamMuted);
            }
            game.audioRenderer = androidAudio;
            wakeRelayStreaming(true);
            game.lifecycle.silenceControllerSpeaker();
            game.conn.start(renderers.audio, renderers.video, game,
                    game.app.isSmallStreamInputOnly() ? null : markVideoActive());
        }
    }

    static final class Renderers {
        final AudioRenderer audio;
        final VideoDecoderRenderer video;
        Renderers(AudioRenderer audio, VideoDecoderRenderer video) { this.audio = audio; this.video = video; }
    }

    static Renderers renderers(boolean inputOnly, boolean muteAudio, VideoDecoderRenderer decoder,
            Context context, boolean audioFx, AndroidAudioRenderer.HeadphoneSink headphones) {
        return renderers(inputOnly, muteAudio, decoder, context, audioFx, headphones, "auto", false, 0);
    }

    static Renderers renderers(boolean inputOnly, boolean muteAudio, VideoDecoderRenderer decoder,
            Context context, boolean audioFx, AndroidAudioRenderer.HeadphoneSink headphones, String audioOutputDevice,
            boolean soundAsMedia) {
        return renderers(inputOnly, muteAudio, decoder, context, audioFx, headphones, audioOutputDevice,
                soundAsMedia, 0);
    }

    static Renderers renderers(boolean inputOnly, boolean muteAudio, VideoDecoderRenderer decoder,
            Context context, boolean audioFx, AndroidAudioRenderer.HeadphoneSink headphones, String audioOutputDevice,
            boolean soundAsMedia, int soundBufferMs) {
        if (inputOnly) return new Renderers(new SilentAudioRenderer(), new DiscardingDecoderRenderer());
        if (muteAudio) return new Renderers(new SilentAudioRenderer(), decoder);
        return new Renderers(new AndroidAudioRenderer(context, audioFx, headphones, audioOutputDevice, soundAsMedia,
                soundBufferMs), decoder);
    }

    void configureVideoSurface(Surface surface) {
        game.videoSurface = surface;
        game.appSurfaceFrameRateVote = null;
        game.surfaceCreated = true;
        if (!game.background.attachSurface(surface)) {
            game.streamRecovery.resumeStoppedStreamIfNeeded();
            return;
        }
        if (game.streamRecovery.resumeStoppedStreamIfNeeded()) return;
        game.videoOutput.updatePlaybackState();
        LimeLog.info("Video surface: SurfaceView, pacing: " + game.prefConfig.framePacing);
        game.videoOutput.voteSurfaceFrameRate(surface);
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.CINNAMON_BUN) surface.setProducerThrottlingEnabled(false);
    }

    void destroyVideoSurface() {
        if (!game.surfaceCreated) return;
        boolean parked = game.background.detachSurface();
        game.surfaceCreated = false;
        game.videoSurface = null;
        game.appSurfaceFrameRateVote = null;
        game.videoOutput.updatePlaybackState();
        if (parked) return;
        if (game.attemptedConnection && game.decoderRenderer != null) game.decoderRenderer.prepareForStop();
        if (game.exiting) {
            return;
        }
        if (game.externalPresentation != null && !game.isFinishing() && !game.isDestroyed()) {
            game.videoOutput.returnVideoToDevice();
            return;
        }
        if (game.attemptedConnection) {
            game.lifecycle.maybeAutoSuspendForSleep(game.isScreenInteractive());
            game.streamRecovery.rememberStreamForResume(true);
            game.displayedFailureDialog = true;
            stopConnection();
            if (game.streamRecovery.finishesWhenStopped()) game.finish();
        }
    }
}

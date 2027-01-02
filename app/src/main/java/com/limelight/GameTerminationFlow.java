/**
 * Startup failure and stream termination evaluation, port tests, and recovery/dialog
 * routing extracted from {@link GameConnection}, calling {@link NightjarSessionJni}.
 */
package com.limelight;

import android.content.Context;
import android.widget.Toast;

import com.limelight.binding.video.DecoderSetupFailure;
import com.limelight.binding.video.MediaCodecDecoderRenderer;
import com.limelight.binding.video.PackedFallback;
import com.limelight.nativeapi.NativeApiClient;
import com.limelight.nativeapi.NativeGuests;
import com.limelight.nvstream.NvConnection;
import com.limelight.nvstream.http.NvApp;
import com.limelight.nvstream.jni.MoonBridge;
import com.limelight.nvstream.jni.NightjarPolicyJni;
import com.limelight.nvstream.jni.NightjarSessionJni;
import com.limelight.utils.NetworkGrace;
import com.limelight.utils.ServerHelper;

final class GameTerminationFlow {
    private GameTerminationFlow() {}

    /** The {@link NightjarSessionJni#noPictureKey} of a PC that nothing from this device reaches. */
    private static final String BLOCKED = "blocked";

    /**
     * The PC's HTTP port, which its stream's ports are counted from: the one it names itself, as a router may forward
     * another port to it. Until it answered, the one dialled.
     */
    static int httpPort(Game game) {
        com.limelight.nvstream.http.ComputerDetails pc = game.conn == null ? null : game.conn.getHostDetails();
        if (pc != null && pc.externalPort != 0) return pc.externalPort;
        return game.getIntent().getIntExtra(Game.EXTRA_PORT, com.limelight.nvstream.http.NvHTTP.DEFAULT_HTTP_PORT);
    }

    static void stageFailed(Game game, GameConnection conn, final String stage,
            final int portFlags, final int errorCode) {
        LimeLog.info("Stream failed");
        com.limelight.ui.UiSoundscape.releaseForStream(game);
        if (game.conn != null && game.conn.getStartupFailureMessage() == R.string.device_access_ended) {
            game.runOnUiThread(() -> {
                if (game.isFinishing() || game.isDestroyed() || game.displayedFailureDialog) return;
                conn.dismissConnecting();
                game.displayedFailureDialog = true;
                conn.stopConnection();
                showAccessEnded(game);
            });
            return;
        }
        conn.streamFailed = true;
        conn.setEndedWithError(true);
        if (game.usesExternalXrSurface() && !game.hostExitRequested) {
            game.runOnUiThread(() -> {
                if (!game.isFinishing() && !game.isDestroyed()) game.handleXrStreamEnded(errorCode);
            });
            return;
        }
        final boolean packedRefused = NightjarSessionJni.isPacked444Refused(errorCode);
        final boolean transientRecoveryFailure = !packedRefused && game.streamRecovery.isRecoveryAttempt()
                && (NightjarPolicyJni.recoveryTransientStartup(stage, portFlags, errorCode)
                        || (game.conn != null && game.conn.wasRefusedWhileClosing()));
        // Something answered at the PC's address, so no port is in question.
        final boolean anotherPc = game.conn != null
                && game.conn.getStartupFailureMessage() == R.string.pc_another_answers;
        final int portTestResult = portFlags == 0 || anotherPc || transientRecoveryFailure || packedRefused
                ? MoonBridge.ML_TEST_RESULT_INCONCLUSIVE
                : MoonBridge.testClientConnectivity(ServerHelper.CONNECTION_TEST_SERVER, 443, portFlags);
        final String hostRefusal = !packedRefused && !transientRecoveryFailure
                && NightjarPolicyJni.exitRefusedInHandshake(stage) && game.conn != null
                ? nullIfEmpty(game.conn.hostFailureReason()) : null;
        if (hostRefusal != null) LimeLog.severe("The PC reported: " + hostRefusal);

        game.runOnUiThread(() -> {
            if (game.isFinishing() || game.isDestroyed()) return;
            final String movedTo = conn.movedAwayTo;
            if (movedTo != null) {
                conn.dismissConnecting();
                game.displayedFailureDialog = true;
                conn.stopConnection();
                GameMoveFlow.showMovedPrompt(game, movedTo,
                        game.conn != null ? game.conn.nativeApiClient() : null);
                return;
            }
            if (packedRefused && game.conn != null && PackedFallback.restartsAsTheSameStart(
                    game.app == null || game.app.getControl() != NvApp.Control.NONE || game.app.isMicOnly())) {
                String why = "Full chroma refused at stream start (" + Game.terminationDescription(errorCode)
                        + (game.connectionErrorMessage != null ? "): " + game.connectionErrorMessage : ")");
                if (game.streamRecovery.restartWithoutPackedChroma(why, game.getString(PackedFallback.refusedToast(stage)))) return;
            } else if (packedRefused && game.streamRecovery.reconnectWithoutPackedChroma(
                    "Full chroma refused at stream start (" + Game.terminationDescription(errorCode)
                            + (game.connectionErrorMessage != null ? "): " + game.connectionErrorMessage : ")"),
                    game.getString(PackedFallback.refusedToast(stage)))) {
                return;
            }
            game.recoveryBudgetExhausted = false;
            DecoderSetupFailure decoderFailure = game.decoderRenderer == null ? null : game.decoderRenderer.getSetupFailure();
            if (!packedRefused && hostRefusal == null && !game.hostExitRequested
                    && Game.isDecoderStageFailure(decoderFailure, stage) && game.streamRecovery.tryVideoRecovery()) return;
            if (transientRecoveryFailure && game.streamRecovery.tryAutomaticRecovery()) return;
            final boolean recoveryExhausted = transientRecoveryFailure && game.recoveryBudgetExhausted;
            conn.dismissConnecting();
            if (!game.displayedFailureDialog && !game.foreground) {
                game.displayedFailureDialog = true;
                conn.stopConnection();
                game.finish();
                return;
            }
            if (!game.displayedFailureDialog && game.foreground && !game.isFinishing()) {
                game.displayedFailureDialog = true;
                LimeLog.severe(stage + " failed: " + errorCode);
                int failureKind = NightjarSessionJni.classifyStartupFailure(
                        decoderFailure != null, stage, game.connectionErrorMessage != null, errorCode);
                boolean decoderFailed = failureKind == NightjarSessionJni.STARTUP_DECODER_FAILURE;
                // Only a blocked or unreachable PC leaves its ports in question. One that says why it gave up was reached.
                boolean blocked = failureKind == NightjarSessionJni.STARTUP_STREAM_BLOCKED && hostRefusal == null;
                boolean portsInQuestion = blocked || failureKind == NightjarSessionJni.STARTUP_CONNECTION_FAILED
                        || failureKind == NightjarSessionJni.STARTUP_CONNECTION_MESSAGE;
                String dialogText = failureKind == NightjarSessionJni.STARTUP_STREAM_BLOCKED && !blocked
                        ? game.getString(R.string.startup_not_started, Game.errorCodeText(errorCode))
                        : Game.startupFailureText(game, decoderFailure, stage, game.connectionErrorMessage, errorCode);
                if (hostRefusal != null && !decoderFailed) {
                    dialogText = NightjarSessionJni.withPcWords(dialogText,
                            game.getResources().getString(R.string.host_failure_reason, hostRefusal));
                }
                if (portFlags != 0 && portsInQuestion && !anotherPc) {
                    dialogText += "\n\n" + game.getResources().getString(R.string.check_ports_msg) + "\n"
                            + MoonBridge.stringifyPortFlags(portFlags, "\n", httpPort(game));
                }
                if (portTestResult != MoonBridge.ML_TEST_RESULT_INCONCLUSIVE && portTestResult != 0) {
                    dialogText += "\n\n" + game.getResources().getString(R.string.nettest_text_blocked);
                }
                if (game.app.isSmallStreamInputOnly()) {
                    dialogText += "\n\n" + game.getString(R.string.input_only_small_stream_refused);
                }
                if (recoveryExhausted) dialogText = game.streamRecovery.gaveUpText(dialogText);
                int guestText = NativeGuests.noticeText(hostRefusal);
                if (guestText != 0) dialogText = game.getString(guestText);
                conn.stopConnection();
                game.streamRecovery.showStartupFailure(dialogText, decoderFailed, recoveryExhausted);
            }
        });
    }

    private static void showAccessEnded(Game game) {
        game.stoppedStreamResumeIntent = null;
        game.autoSuspendedForSleep = false;
        game.menuActions.showTerminalDialog(com.limelight.ui.StreamMessages.accessEndedDialog(game));
    }

    static void connectionTerminated(Game game, GameConnection conn, final int toldErrorCode) {
        LimeLog.info("Stream disconnected");
        game.streamTerminated = true;
        final boolean exitRequested = game.hostExitRequested;
        conn.streamFailed |= !exitRequested;
        if (game.usesExternalXrSurface() && !exitRequested) {
            game.runOnUiThread(() -> {
                if (!game.isFinishing() && !game.isDestroyed()) game.handleXrStreamEnded(toldErrorCode);
            });
            return;
        }
        // Before a reconnect: the PC may have ended the stream itself meanwhile, such as a guest's.
        final boolean askAfterSilence = toldErrorCode == -1 && !exitRequested && game.conn != null && MoonBridge.hostGaveUp();
        final String silenceReason = askAfterSilence ? game.conn.hostFailureReason() : null;
        final int reportedErrorCode = askAfterSilence
                ? NightjarPolicyJni.exitCodeAfterSilence(silenceReason) : toldErrorCode;
        if (reportedErrorCode == MoonBridge.ML_ERROR_GRACEFUL_TERMINATION) {
            LimeLog.info("Connection terminated: the PC ended the stream");
        } else if (exitRequested) {
            LimeLog.info("Connection terminated after this device ended the session: "
                    + Game.terminationDescription(reportedErrorCode));
        } else {
            LimeLog.severe("Connection terminated: " + Game.terminationDescription(reportedErrorCode));
        }
        final HostLossWatch hostLoss = conn.hostLossWatch;
        final boolean hostGone = !exitRequested && game.connected && hostLoss != null
                && NightjarPolicyJni.recoveryTransportTermination(reportedErrorCode)
                && hostLoss.afterGoodbye() == HostLossWatch.GOODBYE_GONE;
        final boolean endedSession = !hostGone && !exitRequested && game.connected
                && NightjarPolicyJni.recoveryTransportTermination(reportedErrorCode)
                && game.conn != null && game.conn.hasEndedSession(game.streamRecovery.recoversAutomatically());
        if (endedSession) LimeLog.info("Connection terminated: the PC ended the previous session");

        boolean autoReconnect = game.prefConfig != null && game.prefConfig.autoReconnect;
        boolean videoStarted = game.streamRecovery.videoStarted();
        int[] pre = NightjarSessionJni.sessionEvaluateTermination(
                reportedErrorCode, exitRequested, hostGone, endedSession, false, false, videoStarted, autoReconnect);
        final int errorCode = pre[0];
        conn.setEndedWithError(!exitRequested && errorCode != MoonBridge.ML_ERROR_GRACEFUL_TERMINATION);
        final boolean mayHaveMoved = !conn.accessEnded && !hostGone && !exitRequested
                && (reportedErrorCode == MoonBridge.ML_ERROR_GRACEFUL_TERMINATION
                        || NightjarPolicyJni.recoveryTransientTermination(reportedErrorCode))
                && pre[1] != 0 && game.conn != null;
        final boolean recoveryFollows = pre[2] != 0 && autoReconnect;

        final String movedTo = mayHaveMoved ? game.conn.streamMovedTo(recoveryFollows) : null;
        final NativeApiClient moveClient = movedTo != null ? game.conn.nativeApiClient() : null;
        if (movedTo != null) LimeLog.info("Connection terminated: the stream moved to " + movedTo);
        final boolean noPictureYet = !videoStarted && game.streamRecovery.waitsForFirstPicture();
        final boolean keepsWhy = noPictureYet && game.conn != null && game.conn.keepsFailureReason();
        final String answer = !exitRequested && NightjarPolicyJni.exitHostMaySayWhy(errorCode, keepsWhy)
                && game.conn != null ? silenceReason != null ? silenceReason : game.conn.hostFailureReason() : null;
        final String hostFailure = nullIfEmpty(answer);
        if (hostFailure != null) LimeLog.severe("The PC reported: " + hostFailure);
        final String noPicture = noPictureYet ? NightjarSessionJni.noPictureKey(errorCode, keepsWhy, answer) : null;
        final boolean guestEnded = NativeGuests.ended(hostFailure);

        int[] eval = NightjarSessionJni.sessionEvaluateTermination(
                reportedErrorCode, exitRequested, hostGone, endedSession, movedTo != null, guestEnded, videoStarted, autoReconnect);
        final boolean transientFailure = !guestEnded
                && NightjarPolicyJni.continueHereRecovers(
                        NightjarPolicyJni.recoveryRecoversTermination(errorCode, videoStarted), movedTo != null)
                && eval[3] != 0;
        final boolean skipPortTest = eval[4] != 0;
        final boolean keepRecoveryMediaFailure = eval[5] != 0;
        // The PC was asked: its ports matter only where nothing reaches it, and there is nothing left to test.
        final int portFlags = noPicture == null ? MoonBridge.getPortFlagsFromTerminationErrorCode(errorCode)
                : BLOCKED.equals(noPicture)
                        ? MoonBridge.getPortFlagsFromTerminationErrorCode(MoonBridge.ML_ERROR_NO_VIDEO_TRAFFIC) : 0;
        final int portTestResult = skipPortTest || noPicture != null
                ? MoonBridge.ML_TEST_RESULT_INCONCLUSIVE
                : MoonBridge.testClientConnectivity(ServerHelper.CONNECTION_TEST_SERVER, 443, portFlags);

        game.runOnUiThread(() -> {
            if (game.isFinishing() || game.isDestroyed()) return;
            if (conn.accessEnded) {
                endTerminatedStream(game, conn, errorCode, null, null, false, false, null, false, null, 0,
                        MoonBridge.ML_TEST_RESULT_INCONCLUSIVE);
                return;
            }
            if (errorCode == MoonBridge.ML_ERROR_GRACEFUL_TERMINATION && game.stoppedStreamResumeIntent != null) {
                game.stoppedStreamResumeIntent = null;
                game.autoSuspendedForSleep = false;
                if (movedTo != null) {
                    game.displayedFailureDialog = true;
                    GameMoveFlow.showMovedPrompt(game, movedTo, moveClient);
                    return;
                }
                game.finish();
                return;
            }
            if (keepRecoveryMediaFailure) game.getIntent().putExtra(Game.EXTRA_RECOVERY_MEDIA_FAILURE, true);
            game.recoveryBudgetExhausted = false;
            game.streamRecovery.noteTermination(errorCode);
            if (localVideoFailure(errorCode) && !exitRequested && !hostGone && !endedSession && !guestEnded
                    && movedTo == null && game.streamRecovery.tryVideoRecovery()) return;
            if (transientFailure && game.streamRecovery.tryAutomaticRecovery()) return;
            final boolean recoveryExhausted = transientFailure && game.recoveryBudgetExhausted;
            final NvConnection connection = game.conn;
            if (recoveryFollows && mayHaveMoved && connection != null
                    && connection.offersContinueHere() && !game.displayedFailureDialog) {
                new Thread(() -> {
                    final String late = connection.streamMovedTo(false);
                    final NativeApiClient lateClient = late != null ? connection.nativeApiClient() : null;
                    if (late != null) LimeLog.info("Connection terminated: the stream moved to " + late);
                    game.runOnUiThread(() -> {
                        if (game.isFinishing() || game.isDestroyed()) return;
                        endTerminatedStream(game, conn, errorCode, late, lateClient,
                                NightjarPolicyJni.continueHereRecovers(transientFailure, late != null),
                                recoveryExhausted && late == null, hostFailure, noPictureYet, noPicture,
                                portFlags, portTestResult);
                    });
                }, "Stream move").start();
                return;
            }
            endTerminatedStream(game, conn, errorCode, movedTo, moveClient, transientFailure, recoveryExhausted,
                    hostFailure, noPictureYet, noPicture, portFlags, portTestResult);
        });
    }

    // The key terminationMessage renders for a code. Android's code space is not the shared
    // classifier's, so the codes this app and its Rust engine actually emit are read first,
    // as desktop's termination_text does for -1: nightjar-core reports a lost connection as
    // -1 (termination::DISCONNECTED, also FAILED) or the socket's errno, and this app's Java
    // emitters report their own failures under MoonBridge.CLIENT_ERROR_* (the Vulkan renderer
    // is -105 here, where the classifier reads -105 as Disconnected and -106 as
    // VulkanRenderer). Every other code still delegates to the classifier (ML_ERROR_*
    // -100..-104, decoder -107, host-gone -108, and the PC's own reasons).
    static String terminationKeyFor(int errorCode) {
        if (NightjarPolicyJni.recoveryTransportTermination(errorCode)) return "disconnected";
        if (errorCode == MoonBridge.CLIENT_ERROR_VULKAN_RENDERER) return "vulkan_renderer";
        // -106 here is the packed-4:4:4 refusal (Java CLIENT_ERROR_PACKED_444_REFUSED and
        // nightjar-core's PACKED_444_REFUSED agree), never the classifier's VulkanRenderer:
        // no Android emitter sends the classifier's -106 (its Vulkan renderer is Java and
        // reports -105 above), and a packed refusal normally ends at stream start
        // (stageFailed restarts without it), so this only keeps a stray termination
        // code from being told as a renderer failure.
        if (errorCode == MoonBridge.CLIENT_ERROR_PACKED_444_REFUSED) return "packed_444_refused";
        String key = NightjarSessionJni.terminationTextKey(errorCode);
        return key == null ? "unexpected" : key;
    }

    private static String nullIfEmpty(String reason) {
        return reason == null || reason.isEmpty() ? null : reason;
    }

    private static boolean localVideoFailure(int errorCode) {
        return errorCode == MoonBridge.CLIENT_ERROR_DECODER || errorCode == MoonBridge.CLIENT_ERROR_VULKAN_RENDERER;
    }

    static String terminationMessage(Game game, int errorCode) {
        switch (terminationKeyFor(errorCode)) {
            case "host_gone":
            case "disconnected":
                String lost = game.getString(R.string.lost_connection);
                if (game.prefConfig != null && NetworkGrace.mayHaveGivenUp(game.prefConfig.networkGraceSeconds, errorCode)) {
                    lost += "\n\n" + game.getString(R.string.network_grace_gave_up, game.prefConfig.networkGraceSeconds);
                }
                return lost;
            case "no_video_traffic": return noVideoText(game, game.conn != null && game.conn.sentJumboUntested());
            case "no_video_frame":
                MediaCodecDecoderRenderer frames = game.decoderRenderer;
                return game.getResources().getString(frames != null && frames.isPyroWaveHlgLost()
                        ? R.string.stream_hdr_pyrowave_hlg_lost : R.string.no_frame_received_error);
            case "unexpected_early": return game.getResources().getString(R.string.early_stop_error);
            case "protected_content": return game.getResources().getString(R.string.early_termination_error);
            case "frame_conversion": return game.getResources().getString(R.string.frame_conversion_error);
            case "vulkan_renderer":
                MediaCodecDecoderRenderer renderer = game.decoderRenderer;
                String failure = renderer != null ? renderer.getVulkanFailure() : null;
                return game.getResources().getString(R.string.vulkan_renderer_failed,
                        failure != null ? failure : game.getResources().getString(R.string.vulkan_failure_unknown));
            case "packed_444_refused": return game.getResources().getString(R.string.sharp_color_unavailable_pc);
            case "decoder":
                MediaCodecDecoderRenderer decoder = game.decoderRenderer;
                String reason = decoder != null ? decoder.getDecoderFailure() : null;
                return game.getResources().getString(decoder != null && decoder.decoderFailedWithVulkan()
                                ? R.string.decoder_failed_vulkan : R.string.decoder_failed,
                        reason != null ? reason : game.getResources().getString(R.string.vulkan_failure_unknown));
            default:
                return game.getResources().getString(R.string.stream_ended_by_pc_error, Game.errorCodeText(errorCode));
        }
    }

    static String noVideoText(Context context, boolean jumboUntested) {
        String text = context.getString(R.string.no_video_received_error);
        // The pass is used up, so the next start tests again.
        return jumboUntested ? text + "\n\n" + context.getString(R.string.jumbo_untested_no_video) : text;
    }

    /** {@link NightjarSessionJni#noPictureKey}'s answer in words. */
    private static String noPictureText(Game game, String noPicture) {
        switch (noPicture) {
            case BLOCKED: return game.getString(R.string.no_picture_blocked);
            case "pc_failed": return game.getString(R.string.no_picture_pc_failed);
            case "no_answer":
                return (game.pcName == null ? game.getString(R.string.lost_connection)
                        : game.getString(R.string.open_play_no_answer, game.pcName))
                        + "\n" + game.getString(R.string.console_pc_off_body);
            default: return game.getString(R.string.no_picture_lost);
        }
    }

    /**
     * What the page of an ended stream says. Its first paragraph, which it shows at once, holds what happened, the PC's own
     * words and what to do; ports and tests come after it.
     *
     * @param noPicture {@link NightjarSessionJni#noPictureKey}, null where the code says it best
     */
    static String endText(Game game, int errorCode, String noPicture, String hostFailure, int portFlags, boolean portTestBlocked) {
        int guestText = NativeGuests.noticeText(hostFailure);
        if (guestText != 0) return game.getString(guestText);
        boolean blocked = BLOCKED.equals(noPicture);
        String text = noPicture == null ? terminationMessage(game, errorCode) : noPictureText(game, noPicture);
        String said = hostFailure == null ? null : game.getString(R.string.host_failure_reason, hostFailure);
        if (said != null && !blocked) text = NightjarSessionJni.withPcWords(text, said);
        if (said == null && noPicture != null && game.conn != null && game.conn.sentJumboUntested()) {
            text += "\n\n" + game.getString(R.string.jumbo_untested_no_video);
        }
        if (portTestBlocked) text += "\n\n" + game.getString(R.string.nettest_text_blocked);
        if (portFlags != 0) {
            text += "\n\n" + game.getString(R.string.check_ports_msg) + "\n"
                    + MoonBridge.stringifyPortFlags(portFlags, "\n", httpPort(game));
        }
        // The text says it already, in words that help.
        return said != null && blocked ? text + "\n\n" + said : text;
    }

    private static void endTerminatedStream(Game game, GameConnection conn, int errorCode, String movedTo,
            NativeApiClient moveClient, boolean transientFailure, boolean recoveryExhausted, String hostFailure,
            boolean noPictureYet, String noPicture, int portFlags, int portTestResult) {
        if (!game.foreground && transientFailure) game.streamRecovery.rememberStreamForResume(false);
        game.screenHold.stop();
        game.darkSecondScreen.dismiss();
        if (game.controllerHandler != null) game.controllerHandler.stop();
        game.touchInput.setInputGrabState(false);

        if (!game.displayedFailureDialog) {
            game.displayedFailureDialog = true;
            conn.stopConnection();
            if (conn.accessEnded) {
                showAccessEnded(game);
                return;
            }
            if (movedTo != null) {
                GameMoveFlow.showMovedPrompt(game, movedTo, moveClient);
                return;
            }
            if (errorCode != MoonBridge.ML_ERROR_GRACEFUL_TERMINATION) {
                boolean portTestBlocked = portTestResult != MoonBridge.ML_TEST_RESULT_INCONCLUSIVE && portTestResult != 0;
                String message = endText(game, errorCode, noPicture, hostFailure, portFlags, portTestBlocked);
                int guestText = NativeGuests.noticeText(hostFailure);
                game.streamRecovery.lastFailureCause = message;
                if (recoveryExhausted) message = game.streamRecovery.gaveUpText(message);
                boolean graceGaveUp = game.prefConfig != null
                        && NetworkGrace.mayHaveGivenUp(game.prefConfig.networkGraceSeconds, errorCode);
                boolean needsAction = game.stoppedStreamResumeIntent != null
                        || hostFailure != null
                        || localVideoFailure(errorCode)
                        // Closing after the 10 s this takes looked like the app closing itself (nightjar#366).
                        || (NightjarPolicyJni.recoveryTransportTermination(errorCode)
                                && game.streamRecovery.waitsForFirstPicture())
                        || NightjarPolicyJni.exitTerminationNeedsAction(
                                errorCode, portTestBlocked, graceGaveUp, recoveryExhausted);
                if (game.foreground && guestText != 0) {
                    game.streamRecovery.showGuestEnded(guestText);
                } else if (game.foreground && localVideoFailure(errorCode)) {
                    game.streamRecovery.showVideoFailure(message);
                } else if (game.foreground && needsAction) {
                    // Without a single picture the stream never started, for the player.
                    game.streamRecovery.showReconnectDialog(noPictureYet && !recoveryExhausted
                            ? R.string.conn_error_title : R.string.conn_terminated_title, message);
                } else if (game.foreground) {
                    // A stream-ending error is the stream's last word: it goes through the stream's
                    // messages (which keep a showing message past the screen going), warnings off
                    // or not, forced past the alert cooldown so the same text shown by an earlier
                    // retry alert does not swallow it.
                    game.messages.alertForce(terminationMessage(game, errorCode), Toast.LENGTH_LONG);
                    game.finish();
                } else if (game.stoppedStreamResumeIntent == null) {
                    game.finish();
                }
            } else {
                game.finish();
            }
        }
    }
}

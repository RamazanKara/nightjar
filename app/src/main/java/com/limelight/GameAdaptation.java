package com.limelight;

import com.limelight.binding.video.LinkNoticeStatus;
import com.limelight.binding.video.MediaCodecDecoderRenderer;
import com.limelight.computers.HostCapabilityCache;
import com.limelight.nvstream.AdaptiveBitrateController;
import com.limelight.nvstream.AdaptiveQualityController;
import com.limelight.nvstream.NvConnection;
import com.limelight.nvstream.PyroWaveBitrateController;
import com.limelight.nvstream.RateChangeResult;
import com.limelight.nvstream.StreamConfiguration;
import com.limelight.nvstream.http.ComputerDetails;
import com.limelight.nvstream.http.HostCapabilities;
import com.limelight.nvstream.http.NvApp;
import com.limelight.nvstream.jni.MoonBridge;
import com.limelight.preferences.AppStreamSettings;
import com.limelight.preferences.AutoBitrateChoice;
import com.limelight.preferences.PreferenceConfiguration;
import com.limelight.preferences.StartBitrate;
import com.limelight.preferences.StreamLayers;
import com.limelight.ui.BitrateSlider;
import com.limelight.ui.NavigationDialogBuilder;
import androidx.appcompat.app.AlertDialog;
import android.os.SystemClock;
import android.text.InputType;
import android.widget.EditText;
import android.widget.LinearLayout;
import android.widget.Toast;
import com.limelight.nvstream.jni.NightjarPolicyJni;
import com.limelight.ui.StreamMenuModel.LiveBitrate;
import org.xmlpull.v1.XmlPullParserException;
import java.io.IOException;
import java.math.BigDecimal;

/** Adapting the stream to the link: auto bitrate and Foundation ABR, adaptive quality, stream health sampling, the bitrate and rate change dialogs. */
final class GameAdaptation {
    private final Game game;
    final GameRateChangeControl rateChange;
    final GameAdaptiveQuality quality;

    GameAdaptation(Game game) {
        this.game = game;
        this.rateChange = new GameRateChangeControl(game, this);
        this.quality = new GameAdaptiveQuality(game, this);
    }

    // Claims of the host's encoder bitrate that failed in a row. Some hosts report 0 for good.
    private static final int MAX_BITRATE_CLAIM_FAILURES = 6;
    private static final java.util.Map<Game, java.util.Set<Object>> activeHostActions = new java.util.WeakHashMap<>();

    static Object beginHostAction(Game game) {
        Object token = new Object();
        synchronized (activeHostActions) {
            activeHostActions.computeIfAbsent(game, ignored -> new java.util.HashSet<>()).add(token);
            game.hostActionInProgress = true;
        }
        return token;
    }

    static void endHostAction(Game game, Object token) {
        game.runOnUiThread(() -> endHostActionOnUi(game, token));
    }

    static void endHostActionOnUi(Game game, Object token) {
        synchronized (activeHostActions) {
            java.util.Set<Object> tokens = activeHostActions.get(game);
            boolean remaining = false;
            if (tokens != null) {
                tokens.remove(token);
                remaining = !tokens.isEmpty();
                if (!remaining) {
                    activeHostActions.remove(game);
                }
            }
            game.hostActionInProgress = remaining;
        }
        if (!game.hostActionInProgress && game.adaptation != null) game.adaptation.finishRestore();
    }

    private int adaptiveBitrateClaimFailures;
    // Set once any client bitrate write succeeded on this RTSP session, making the PC's 0x5538 controllers stand back.
    boolean clientTookBitrate;
    private boolean triedSmootherRate;
    // The stream menu's Undo while it waits for the PC's answer to what was set before it: who is to set the bitrate, and the rate that
    // is still to go out (0 for none). Null for nothing waiting.
    private LiveBitrate undoMode;
    private int undoKbps;
    // A bitrate set over HTTP that the PC has not answered.
    private boolean manualSending;
    // A Foundation Sunshine PC's own bitrate controller, on in place of this device's.
    private com.limelight.nvstream.http.FoundationAbr foundationAbr;

    final Runnable sampleStreamHealth = new Runnable() {
        @Override public void run() {
            if (!game.connected || game.decoderRenderer == null || game.app.getRole() == NvApp.Role.INPUT_ONLY) return;
            boolean bitrateFollowsHeat = isAdaptiveBitrateEnabled() || isRateChangeBitrateOn();
            game.decoderRenderer.setHeatEffects(heatHoldsBitrate(game.prefConfig.thermalProtection, bitrateFollowsHeat),
                    heatEasesLoad(game.prefConfig.thermalProtection, bitrateFollowsHeat, game.adaptiveQuality != null));
            if (game.decoderRenderer.takeHeatNotice() && !game.prefConfig.disableWarnings) {
                game.messages.alert(R.string.stream_device_hot, Toast.LENGTH_LONG);
            }
            game.decoderRenderer.setStreamBitrateKbps(game.currentBitrate == 0 ? game.prefConfig.bitrate : game.currentBitrate);
            game.streamConnection.tellSlowerGames();
            if (game.foreground && !game.hostActionInProgress) {
                // A hanging decoder holds the locks this sample reads for seconds: never on the main thread.
                MediaCodecDecoderRenderer renderer = game.decoderRenderer;
                int fps = game.streamFps;
                com.limelight.utils.WifiDirectListening wifiDirect = game.wifiDirect;
                if (!streamHealthSampler().sample(() -> {
                    long rtt = MoonBridge.getEstimatedRttInfo();
                    com.limelight.utils.StreamHealth.Sample taken = renderer.healthSample(SystemClock.uptimeMillis(),
                            fps, rtt == -1 ? -1 : (float) (rtt & 0xffffffffL));
                    if (wifiDirect != null) wifiDirect.second(taken.receivedFps, renderer.worstLateMs());
                    return taken;
                }, sample -> {
                    game.streamHealth.add(sample);
                    com.limelight.utils.WifiFacts wifi = game.wifiDiagnostics == null ? null : game.wifiDiagnostics.latest();
                    int kbps = game.currentBitrate == 0 ? game.prefConfig.bitrate : game.currentBitrate;
                    int link = wifi == null ? 0 : wifi.rxMbps > 0 ? wifi.rxMbps : wifi.linkMbps;
                    boolean weak = wifi != null && (wifi.weakSignal() || (link > 0 && kbps >= link * 1000L));
                    packetOperation(weak ? 0 : kbps, false);
                    game.streamTips.sample(sample);
                    if (sample.fresh && sample.lossPercent > 0) smoothNetworkLoss();
                })) {
                    renderer.skipHealthSample();
                    LimeLog.info("Stream health: the last sample is still running; this one is skipped");
                }
            } else {
                game.decoderRenderer.skipHealthSample();
            }
            game.bitrateHandler.postDelayed(this, 1000);
        }
    };

    void packetOperation(int kbps, boolean change) {
        long generation = NightjarPolicyJni.packetGeneration();
        if (generation == 0 || game.isFinishing()) return;
        streamHealthSampler();
        try {
            game.streamHealthThread.execute(() -> {
                int result = NightjarPolicyJni.packetOperation(generation, kbps, change);
                if (result == 0) return;
                game.runOnUiThread(() -> {
                    if (game.isFinishing() || game.isDestroyed()
                            || NightjarPolicyJni.packetGeneration() != generation) return;
                    if ((result & 2) != 0) {
                        game.messages.alert(R.string.doctor_packets_save_failed, Toast.LENGTH_LONG);
                    }
                    if ((result & 1) != 0) game.streamRecovery.reconnectStream(false, true);
                });
            });
        } catch (java.util.concurrent.RejectedExecutionException stopped) {
            // The session ended while its health worker was shutting down.
        }
    }

    private com.limelight.utils.StreamHealthSampler streamHealthSampler;

    private com.limelight.utils.StreamHealthSampler streamHealthSampler() {
        if (streamHealthSampler == null) {
            game.streamHealthThread = java.util.concurrent.Executors.newSingleThreadExecutor(task -> {
                Thread thread = new Thread(task, "Stream health");
                thread.setDaemon(true);
                return thread;
            });
            streamHealthSampler = new com.limelight.utils.StreamHealthSampler(game.streamHealthThread, game.bitrateHandler::post);
        }
        return streamHealthSampler;
    }

    // Once a second: this second's loss and frame rate for a Foundation PC's controller, and the
    // report every three seconds (FoundationAbr).
    private final Runnable foundationAbrTick = new Runnable() {
        @Override
        public void run() {
            com.limelight.nvstream.http.FoundationAbr abr = foundationAbr;
            if (!game.connected || abr == null) return;
            float[] rates = game.decoderRenderer.getFrameRates();
            abr.add(game.decoderRenderer.getMeasuredFrameLossPercent(), rates.length > 1 ? Math.max(0, rates[1]) : 0);
            long rttInfo = MoonBridge.getEstimatedRttInfo();
            org.json.JSONObject feedback = abr.due(SystemClock.uptimeMillis(), rttInfo == -1 ? 0 : rttInfo >>> 32);
            if (feedback != null) {
                NvConnection connection = game.conn;
                new Thread(() -> {
                    org.json.JSONObject action = null;
                    try {
                        action = connection.sendFoundationAbrFeedback(feedback);
                    } catch (IOException e) {
                        LimeLog.warning("The PC's automatic bitrate report failed: " + e.getMessage());
                    }
                    org.json.JSONObject answer = action;
                    game.runOnUiThread(() -> {
                        if (foundationAbr != abr) return;
                        int kbps = abr.answered(answer);
                        if (kbps > 0) {
                            LimeLog.info("The PC set " + kbps + " kbps: " + answer.optString("reason"));
                            game.currentBitrate = kbps;
                        }
                    });
                }, "FoundationAbr").start();
            }
            game.bitrateHandler.postDelayed(this, 1000);
        }
    };

    /** The heat the bitrate and quality controllers react to: none unless Thermal protection is on. */
    int adaptationThermalLevel() {
        return com.limelight.binding.video.ThermalMonitor.forAdaptation(game.prefConfig.thermalProtection,
                game.decoderRenderer.getThermalLevel());
    }

    /** Warm stops a bitrate controller from raising it. Automatic quality has no bitrate to hold. */
    static boolean heatHoldsBitrate(boolean thermalProtection, boolean adaptiveBitrate) {
        return thermalProtection && adaptiveBitrate;
    }

    /** Heat acts only through Thermal protection and a controller that follows it: automatic bitrate or quality. */
    static boolean heatEasesLoad(boolean thermalProtection, boolean adaptiveBitrate, boolean adaptiveQuality) {
        return thermalProtection && (adaptiveBitrate || adaptiveQuality);
    }

    /** Whether the PC took a takeover's bitrate and so stands back (it does for any bitrate it applied or clamped). */
    static boolean takeoverHeld(int bitrateStatus) {
        return bitrateStatus == RateChangeResult.STATUS_APPLIED || bitrateStatus == RateChangeResult.STATUS_CLAMPED;
    }

    /**
     * Whether a PC's report that it lowered the bitrate is told to the player now: the first time in the stream, with
     * the performance overlay (which has its own line) not showing, and not with "Never: keep my bitrate".
     */
    static boolean tellLinkLowered(boolean told, boolean overlayShowing, boolean keepBitrate) {
        return !told && !overlayShowing && !keepBitrate;
    }

    /**
     * Whether automatic quality turns on the busy-network controller for its session: not under Never or while the PC
     * keeps the bitrate (it then steps only the resolution and frame rate), nor on a PC that already steers and reports
     * link bitrate over 0x5538, nor after a bitrate the player set or with another controller already running.
     */
    static boolean qualityTakesBitrate(boolean held, boolean supported, boolean busyOn, boolean hintOn, int manualKbps) {
        return qualityTakesBitrate(held, supported, busyOn, hintOn, manualKbps, false);
    }

    static boolean qualityTakesBitrate(boolean held, boolean supported, boolean busyOn, boolean hintOn,
                                       int manualKbps, boolean hostLinkNotice) {
        return com.limelight.nvstream.jni.NightjarPolicyJni.qualityTakesBitrate(
                held, supported, busyOn, hintOn, manualKbps != 0, hostLinkNotice);
    }

    static boolean hostLinkHasRoom(LinkNoticeStatus status) {
        if (status == null) {
            return com.limelight.nvstream.jni.NightjarPolicyJni.qualityHostLinkHasRoom(0, 0, 0);
        }
        return com.limelight.nvstream.jni.NightjarPolicyJni.qualityHostLinkHasRoom(
                status.state, status.currentKbps, status.ceilingKbps);
    }

    boolean hostLinkHasRoomBeforeQualityReduction() {
        return hostLinkHasRoomBeforeQualityReduction(
                MoonBridge.hostSupportsControlMessage(MoonBridge.CONTROL_MESSAGE_LINK_NOTICE));
    }

    boolean hostLinkHasRoomBeforeQualityReduction(boolean hostLinkNotice) {
        boolean effectiveHostLink = hostLinkNotice && !clientTookBitrate;
        if (!com.limelight.nvstream.jni.NightjarPolicyJni.qualityHostSteersLinkBitrate(
                effectiveHostLink, bitrateHeld(), game.bitrateKept, game.sessionManualBitrate != 0,
                isAdaptiveBitrateEnabled(), isRateChangeBitrateOn())) {
            return false;
        }
        return hostLinkHasRoom(game.linkNotice);
    }

    boolean automaticBitrateOn() {
        return isAdaptiveBitrateEnabled() || isRateChangeBitrateOn();
    }

    /** A selection is applied to the live controller, never to the last state drawn by the menu. */
    void chooseLiveBitrate(LiveBitrate mode) {
        if (!game.connected || game.conn == null || game.isFinishing() || game.streamConnection.streamEnding()
                || game.app.getRole() == NvApp.Role.INPUT_ONLY) return;
        boolean nativeRates = game.rateChanges != null && game.app.getRole() == NvApp.Role.STREAM;
        if (undoMode != null) {
            // Newer than the Undo that still waits: who sets the bitrate is this choice's now. Keep sends a rate of its own.
            undoMode = mode == LiveBitrate.KEEP ? null : mode;
            if (undoMode != null) {
                finishRestore();
                return;
            }
        }
        if (mode == LiveBitrate.KEEP) {
            if (nativeRates && !keepBitrateShown()) keepBitrateFromMenu(true);
            return;
        }
        if (mode == LiveBitrate.MANUAL) {
            if (isRateChangeBitrateOn()) rateChange.setRateChangeBitrateEnabled(false);
            if (isAdaptiveBitrateEnabled()) setAdaptiveBitrateEnabled(false, true);
            if (nativeRates && bitrateHeld()) keepBitrateFromMenu(false);
            return;
        }
        if (automaticBitrateOn()) return;
        boolean hint = nativeRates && game.prefConfig.rateChangeBitrate;
        if (!hint && !supportsAdaptiveBitrate()) return;
        if ((!hint && game.hostActionInProgress) || (nativeRates && game.rateChanges.menuBusy())) {
            game.messages.alert(R.string.stream_bitrate_busy, Toast.LENGTH_SHORT);
            return;
        }
        if (nativeRates && bitrateHeld()) rateChange.releaseForAuto();
        if (hint) {
            // The client hint follows this stream only.
            rateChange.setRateChangeBitrateEnabled(true);
            game.messages.alert(R.string.summary_rate_change_bitrate, Toast.LENGTH_LONG);
        } else {
            setAdaptiveBitrateEnabled(true, true);
            game.messages.alert(game.pyroWaveBitrate != null ? R.string.stream_pyrowave_bitrate_help :
                    R.string.stream_auto_bitrate_help, Toast.LENGTH_LONG);
        }
    }

    /**
     * The stream menu's Undo: who sets the bitrate, and the rate they had ({@code kbps}, 0 to leave it to them). It counts over a change
     * the PC has not answered yet. What cannot go out before that answer goes out with it, whether the menu is still open or not.
     */
    void restoreLiveBitrate(LiveBitrate mode, int kbps) {
        undoMode = null;
        if (mode != LiveBitrate.AUTO && (automaticBitrateOn() || keepBitrateShown() != (mode == LiveBitrate.KEEP))) {
            chooseLiveBitrate(mode);
        }
        // With a request on its way the rate shown now may not stay: the one to bring back goes out after it all the same.
        boolean onItsWay = game.rateChanges != null ? game.rateChanges.nextExpiryMs() > 0 : game.hostActionInProgress;
        int now = game.currentBitrate == 0 ? game.prefConfig.bitrate : game.currentBitrate;
        undoKbps = onItsWay || kbps != now ? Math.min(kbps, mostKbps()) : 0;
        undoMode = mode;
        finishRestore();
    }

    /** Goes on with an Undo that waits, once the PC is done with what was asked before it. */
    void finishRestore() {
        LiveBitrate mode = undoMode;
        // Live rate changes run in the order they went out, so one need not wait for another. Over HTTP it does.
        if (mode == null || (game.rateChanges == null && game.hostActionInProgress)) return;
        undoMode = null;
        if (!game.connected || game.conn == null || game.isFinishing() || game.streamConnection.streamEnding()) return;
        int kbps = undoKbps;
        undoKbps = 0;
        if (kbps > 0 && game.rateChanges != null) rateChange.applyBitrateFromMenu(kbps);
        else if (kbps > 0) sendManualBitrate(kbps);
        if (mode == LiveBitrate.AUTO) {
            boolean hint = game.rateChanges != null && game.prefConfig.rateChangeBitrate;
            if ((!hint && game.hostActionInProgress) || (game.rateChanges != null && game.rateChanges.menuBusy())) {
                // Automatic bitrate starts from the rate the PC answers.
                undoMode = mode;
                return;
            }
            chooseLiveBitrate(mode);
        }
        game.menuActions.refreshBitrate();
    }

    /** Something else set the bitrate, or the stream started again: an Undo that still waits is out of date. */
    void dropRestore() {
        undoMode = null;
    }

    /** A bitrate the player set, or an Undo of one, is still on its way: the stream's own may be about to change. */
    boolean bitrateBusy() {
        return undoMode != null || manualSending || (game.rateChanges != null && game.rateChanges.menuBusy());
    }

    /**
     * The PC runs at {@code kbps}, set over HTTP by the Stream Doctor or automatic bitrate: a late answer to an earlier
     * rate change doesn't change what is shown.
     */
    void bitrateOverHttp(int kbps) {
        game.currentBitrate = kbps;
        if (game.rateChanges != null) game.rateChanges.bitrateSet();
        game.menuActions.refreshBitrate();
    }

    void applyHealthBitrate(boolean undo) {
        applyHealthBitrate(undo, false);
    }

    /** A PC with live changes but no controller can use the doctor's reversible step once. */
    private void smoothNetworkLoss() {
        if (triedSmootherRate || clientTookBitrate || !game.connected || !game.foreground
                || game.conn == null || game.isFinishing() || game.hostActionInProgress
                || game.menuActions.streamMenuOpen() || !game.prefConfig.automaticBitrate
                || game.streamRecovery.isRecoveryAttempt() || game.streamRecovery.isJoinRunningStream()
                || game.app.getRole() != NvApp.Role.STREAM || game.app.isMicOnly() || pyroWave()
                || DualScreen.isSecond(game.getIntent()) || SplitScreen.isSide(game.getIntent())
                || hostRunsAbr() || game.adaptiveQuality != null || game.healthOriginalBitrate > 0) return;
        if (qualityTakesBitrate(bitrateHeld(), supportsAdaptiveBitrate(),
                isAdaptiveBitrateEnabled(), isRateChangeBitrateOn(), game.sessionManualBitrate,
                MoonBridge.hostSupportsControlMessage(MoonBridge.CONTROL_MESSAGE_LINK_NOTICE))
                && game.streamHealth.sustainedLoss(SystemClock.uptimeMillis())) {
            applyHealthBitrate(false, true);
        }
    }

    /** Only the first confirmed reduction, independent of warnings about a poor connection. */
    void noteSmootherRate(int before, int applied) {
        if (applied <= 0 || applied >= before || !game.foreground || !game.connected || game.isFinishing()) return;
        boolean overlay = game.performanceOverlayScroll != null
                && game.performanceOverlayScroll.getVisibility() == android.view.View.VISIBLE;
        if (!tellLinkLowered(game.linkLoweredTold, overlay, bitrateHeld())) return;
        game.linkLoweredTold = true;
        game.messages.alert(game.getString(R.string.stream_auto_smoother, applied / 1000.0), Toast.LENGTH_SHORT);
    }

    private void applyHealthBitrate(boolean undo, boolean automatic) {
        if (!game.foreground || !game.connected || game.hostActionInProgress || !supportsAdaptiveBitrate() ||
                !Game.healthTrialAllowed(isAdaptiveBitrateEnabled(), isRateChangeBitrateOn(), game.adaptiveQuality != null)) return;
        if (undo && (game.healthOriginalBitrate <= 0 || game.currentBitrate != game.healthTrialBitrate)) return;
        final int original = game.healthOriginalBitrate;
        triedSmootherRate = true;
        final int expectedTrial = game.healthTrialBitrate;
        final int generation = game.foregroundGeneration;
        final NvConnection connection = game.conn;
        final Object actionToken = beginHostAction(game);
        new Thread(() -> {
            try {
                // The saved preference/current display value may be a transport budget including
                // FEC/audio, or may predate host adaptation. Only the live encoder rate is a baseline.
                int previous = connection.refreshHostDetails().encoderBitrateKbps;
                if (previous <= 0) throw new IOException(game.getString(R.string.health_bitrate_unavailable));
                if (automatic && (previous <= 500 || !game.foreground || generation != game.foregroundGeneration
                        || game.sessionManualBitrate > 0 || bitrateHeld() || clientTookBitrate
                        || game.adaptiveQuality != null || isAdaptiveBitrateEnabled() || isRateChangeBitrateOn())) return;
                if ((undo && previous != expectedTrial) || (!undo && previous <= 500)) {
                    game.runOnUiThread(() -> {
                        if (!game.connected || game.conn != connection || game.isFinishing() || isAdaptiveBitrateEnabled() || game.adaptiveQuality != null) return;
                        bitrateOverHttp(previous);
                        game.healthOriginalBitrate = game.healthTrialBitrate = 0;
                        if (game.foreground && generation == game.foregroundGeneration) {
                            game.messages.alert(undo ? R.string.health_trial_replaced : R.string.health_bitrate_minimum, Toast.LENGTH_LONG);
                        }
                    });
                    return;
                }
                if (!game.connected || game.conn != connection) return;
                int target = undo ? original : Math.max(500, (int) ((long) previous * 4 / 5));
                int applied = connection.setBitrate(target);
                game.runOnUiThread(() -> {
                    if (!game.connected || game.conn != connection || game.isFinishing()) return;
                    clientTookBitrate = true;
                    if (isAdaptiveBitrateEnabled() || game.adaptiveQuality != null) return;
                    bitrateOverHttp(applied);
                    game.healthOriginalBitrate = undo ? 0 : previous;
                    game.healthTrialBitrate = undo ? 0 : applied;
                    if (game.foreground && generation == game.foregroundGeneration) {
                        if (automatic) noteSmootherRate(previous, applied);
                        else game.messages.alert(game.getString(R.string.stream_bitrate_applied, applied / 1000.0), Toast.LENGTH_LONG);
                    }
                });
            } catch (IOException | XmlPullParserException | RuntimeException e) {
                if (automatic) LimeLog.warning("Automatic bitrate trial skipped: " + e);
                else showHostActionError(e, generation);
            } finally {
                endHostAction(game, actionToken);
            }
        }, "Stream doctor bitrate trial").start();
    }

    void showBitrateDialog() {
        com.google.android.material.textfield.TextInputLayout field = new com.google.android.material.textfield.TextInputLayout(game);
        field.setBoxBackgroundMode(com.google.android.material.textfield.TextInputLayout.BOX_BACKGROUND_OUTLINE);
        field.setHint(game.getString(R.string.stream_bitrate));
        int padding = Math.round(24 * game.getResources().getDisplayMetrics().density);
        LinearLayout fields = new LinearLayout(game);
        fields.setOrientation(LinearLayout.VERTICAL);
        fields.setPadding(padding, 0, padding, 0);
        EditText input = new com.google.android.material.textfield.TextInputEditText(game);
        input.setMinHeight(Math.round(48 * game.getResources().getDisplayMetrics().density));
        input.setSingleLine(true);
        BitrateSlider.moveFocusOnUpDown(input);
        field.addView(input);
        input.setInputType(InputType.TYPE_CLASS_NUMBER | InputType.TYPE_NUMBER_FLAG_DECIMAL);
        int bitrateKbps = game.currentBitrate == 0 ? game.prefConfig.bitrate : game.currentBitrate;
        input.setText(BigDecimal.valueOf(bitrateKbps, 3).stripTrailingZeros().toPlainString());
        input.selectAll();
        AlertDialog bitrateDialog = new NavigationDialogBuilder(game).setTitle(R.string.stream_bitrate)
                .setMessage(R.string.stream_bitrate_help).setView(fields)
                .setNegativeButton(android.R.string.cancel, null)
                .setPositiveButton(android.R.string.ok, null).create();
        field.setHelperText(BitrateSlider.limitText(game, bitrateLimitKbps()));
        fields.addView(field);
        game.menuActions.showStreamDialog(bitrateDialog);
        bitrateDialog.getButton(AlertDialog.BUTTON_POSITIVE).setOnClickListener(view -> {
            final int kbps;
            try {
                kbps = new BigDecimal(input.getText().toString().trim().replace(',', '.'))
                        .movePointRight(3).intValueExact();
                if (kbps < 500 || kbps > mostKbps()) {
                    throw new NumberFormatException();
                }
            } catch (NumberFormatException | ArithmeticException e) {
                field.setError(game.getString(R.string.stream_bitrate_invalid, mostKbps() / 1000));
                return;
            }
            if (game.hostActionInProgress) {
                game.messages.alert(R.string.stream_bitrate_busy, Toast.LENGTH_SHORT);
                return;
            }
            if (!game.foreground || !game.connected || game.hostActionInProgress) {
                return;
            }
            bitrateDialog.dismiss();
            sendManualBitrate(kbps);
        });
    }

    /** This device's limit on the stream's bitrate: the one for mobile data where the stream started on it, else 0 for none. */
    int bitrateLimitKbps() {
        return StreamRateChanges.clientLimitKbps(game.prefConfig.layers == null ? null : game.prefConfig.layers.network,
                game.prefConfig.mobileBitrateLimit);
    }

    /** The highest bitrate the stream menu and its dialogs take: the codec's, within {@link #bitrateLimitKbps}. */
    int mostKbps() {
        int most = StreamConfiguration.maxBitrateKbps(pyroWave()), limit = bitrateLimitKbps();
        return limit > 0 ? Math.min(limit, most) : most;
    }

    // The stream menu's slider settled: as the matching dialog's OK, on whichever path this stream changes its bitrate.
    // Answers the rate the slider is to show: a rate not sent snaps it back to the one applied. The PC does not know this
    // device's limit for mobile data, so no more than that goes out.
    int applyBitrateFromMenu(int kbps) {
        int applied = game.currentBitrate == 0 ? game.prefConfig.bitrate : game.currentBitrate;
        // A step from a page that has since closed must never displace a newly selected controller.
        if (automaticBitrateOn()) return applied;
        kbps = Math.min(kbps, mostKbps());
        if (undoMode != null && game.rateChanges == null && game.hostActionInProgress) {
            // Newer than the Undo that still waits, so it goes out in its place.
            undoMode = LiveBitrate.MANUAL;
            undoKbps = kbps;
            return kbps;
        }
        undoMode = null;
        if (game.rateChanges != null) {
            return rateChange.applyBitrateFromMenu(kbps);
        }
        if (game.hostActionInProgress) {
            game.messages.alert(R.string.stream_bitrate_busy, Toast.LENGTH_SHORT);
            return applied;
        }
        if (!game.foreground || !game.connected) return applied;
        sendManualBitrate(kbps);
        return kbps;
    }

    /** The settings the next start of this game would use, on the network and screen this stream started on. */
    PreferenceConfiguration nextStart() {
        String pc = game.getIntent().getStringExtra(Game.EXTRA_PC_UUID);
        StreamLayers.Result started = game.prefConfig.layers;
        return PreferenceConfiguration.readPreferences(game, pc, HostCapabilityCache.load(game, pc),
                AppStreamSettings.profileUuid(game.app), AppStreamSettings.profileStableId(game.app),
                AppStreamSettings.profileId(game.app), started == null ? null : started.network,
                started == null ? null : started.screen, started == null ? null : started.startProfile());
    }

    /**
     * What stands under the slider once the player set the bitrate, as desktop's {@code Streaming::start_bitrate}: the offer
     * to keep it for the next streams, or that they start with it. Null without a set one, or where a start would not take it
     * or would take it for something else: a split screen side's is its share of the whole screen's.
     */
    CharSequence startBitrateText() {
        int kbps = game.sessionManualBitrate;
        if (kbps <= 0 || kbps != game.currentBitrate || !rateChange.countsAsStart()
                || DualScreen.isSecond(game.getIntent()) || SplitScreen.isSide(game.getIntent())) return null;
        PreferenceConfiguration next = nextStart();
        if (!StartBitrate.keepable(next, pyroWave())) return null;
        return next.bitrate == kbps ? game.getString(R.string.stream_bitrate_kept, BitrateSlider.text(game, kbps))
                : game.getString(R.string.stream_bitrate_keep);
    }

    void keepStartBitrate() {
        int kbps = game.sessionManualBitrate;
        PreferenceConfiguration next = nextStart();
        if (startBitrateText() == null || next.bitrate == kbps) return;
        StartBitrate.keep(game, next, game.getIntent().getStringExtra(Game.EXTRA_PC_UUID), game.app, kbps);
        LimeLog.info("The next streams start with " + kbps + " kbps, kept in "
                + next.layers.bitrateLayer);
    }

    private boolean pyroWave() {
        return game.decoderRenderer != null
                && (game.decoderRenderer.getActiveVideoFormat() & MoonBridge.VIDEO_FORMAT_MASK_PYROWAVE) != 0;
    }

    private void sendManualBitrate(int kbps) {
        // A manual bitrate stops automatic bitrate for this session only; the saved choice stays.
        final boolean restoreAuto = isAdaptiveBitrateEnabled();
        final boolean prevQualityAuto = game.qualityAutoBitrate;
        final NvConnection connection = game.conn;
        setAdaptiveBitrateEnabled(false, false);
        game.qualityAutoBitrate = false;
        final Object actionToken = beginHostAction(game);
        final int generation = game.foregroundGeneration;
        manualSending = true;
        new Thread(() -> {
            try {
                int applied = connection.setBitrate(kbps);
                game.runOnUiThread(() -> {
                    manualSending = false;
                    if (!game.connected || game.conn != connection || game.isFinishing()) {
                        return;
                    }
                    clientTookBitrate = true;
                    game.currentBitrate = applied;
                    game.sessionManualBitrate = applied;
                    game.healthOriginalBitrate = game.healthTrialBitrate = 0;
                    game.menuActions.refreshBitrate();
                    // The open menu's slider shows the rate it asked for; one the host changed is news.
                    boolean onSlider = applied == kbps && game.menuActions.streamMenuOpen();
                    if (game.foreground && generation == game.foregroundGeneration && !onSlider) {
                        game.messages.alert(game.getString(R.string.stream_bitrate_applied, applied / 1000.0), Toast.LENGTH_LONG);
                    }
                });
            } catch (IOException | XmlPullParserException | RuntimeException e) {
                game.runOnUiThread(() -> {
                    manualSending = false;
                    if (game.connected && game.conn == connection && !game.isFinishing()
                            && restoreAuto && !isAdaptiveBitrateEnabled() && game.sessionManualBitrate == 0) {
                        game.qualityAutoBitrate = prevQualityAuto;
                        setAdaptiveBitrateEnabled(true, false);
                    }
                    if (game.connected && game.conn == connection && !game.isFinishing()) game.menuActions.refreshBitrate();
                });
                showHostActionError(e, generation);
            } finally {
                endHostAction(game, actionToken);
            }
        }, "Stream bitrate").start();
    }

    // Automatic bitrate on a PC without Rubylight's runtime bitrate: a Foundation Sunshine PC runs
    // its own controller (as Moonlight V+ asks it to); other PCs answer 404 and nothing changes.
    boolean foundationAbrAtStart() {
        ComputerDetails details = game.conn.getHostDetails();
        return game.connected && game.app != null && game.app.getRole() == NvApp.Role.STREAM &&
                details.caps.mayProbeFoundationAbr() &&
                AutoBitrateChoice.isOn(game, game.getIntent().getStringExtra(Game.EXTRA_PC_UUID));
    }

    void startFoundationAbr() {
        NvConnection connection = game.conn;
        int maxKbps = game.currentBitrate == 0 ? game.prefConfig.bitrate : game.currentBitrate;
        new Thread(() -> {
            try {
                int initial = connection.startFoundationAbr(maxKbps);
                game.runOnUiThread(() -> {
                    if (initial < 0) {
                        LimeLog.info("The PC has no automatic bitrate");
                        return;
                    }
                    if (!game.connected || game.isFinishing() || game.conn != connection) {
                        // The stream ended while the PC turned it on: stopFoundationAbr had nothing to stop.
                        sendFoundationAbrStop(connection);
                        return;
                    }
                                if (foundationAbr != null) foundationAbr.close();
                    foundationAbr = new com.limelight.nvstream.http.FoundationAbr(initial, maxKbps, SystemClock.uptimeMillis());
                    game.currentBitrate = foundationAbr.currentKbps();
                    LimeLog.info("The PC's automatic bitrate is on: " + game.currentBitrate + " kbps, at most " + maxKbps + " kbps");
                    game.bitrateHandler.postDelayed(foundationAbrTick, 1000);
                });
            } catch (IOException e) {
                LimeLog.warning("The PC did not start its automatic bitrate: " + e.getMessage());
                // Loud, as on desktop: the stream keeps its bitrate and the user should know why.
                game.runOnUiThread(() -> {
                    if (game.connected && !game.isFinishing() && game.conn == connection) {
                        game.messages.alert(game.getString(R.string.stream_host_abr_failed, e.getMessage()), Toast.LENGTH_LONG);
                    }
                });
            }
        }, "FoundationAbr").start();
    }

    // Turns a Foundation PC's controller off at the stream's end (V+ PC's stopSunshineAbr).
    void stopFoundationAbr() {
        if (foundationAbr == null) return;
        foundationAbr.close(); foundationAbr = null;
        game.bitrateHandler.removeCallbacks(foundationAbrTick);
        sendFoundationAbrStop(game.conn);
    }

    private static void sendFoundationAbrStop(NvConnection connection) {
        new Thread(() -> {
            try {
                connection.stopFoundationAbr();
            } catch (IOException e) {
                LimeLog.warning("The PC's automatic bitrate did not stop: " + e.getMessage());
            }
        }, "FoundationAbr").start();
    }

    /** A Foundation PC's own controller changes the bitrate of this stream. */
    boolean hostRunsAbr() {
        return foundationAbr != null;
    }

    boolean supportsAdaptiveBitrate() {
        ComputerDetails details = game.conn.getHostDetails();
        return game.app.getRole() != NvApp.Role.INPUT_ONLY && details.caps.has(HostCapabilities.Feature.RUNTIME_BITRATE) &&
                details.encoderBitrateSupported &&
                details.hasPermission(ComputerDetails.PERMISSION_VIEW | ComputerDetails.PERMISSION_LAUNCH);
    }

    boolean isAdaptiveBitrateEnabled() {
        return game.adaptiveBitrate != null || game.pyroWaveBitrate != null;
    }

    /** Whether the stream starts with automatic bitrate: Lower it sooner, this PC's choice or else the Settings value. */
    boolean autoBitrateAtStart() {
        return supportsAdaptiveBitrate() &&
                AutoBitrateChoice.isOn(game, game.getIntent().getStringExtra(Game.EXTRA_PC_UUID));
    }

    void setAdaptiveBitrateEnabled(boolean enabled, boolean remember) {
        // Automatic bitrate on again: a reconnect starts from the saved bitrate with it.
        if (enabled) game.sessionManualBitrate = 0;
        if (remember) {
            // This PC's Lower bitrate: Lower it sooner while on, The PC decides when turned off.
            AutoBitrateChoice.setForPc(game, game.getIntent().getStringExtra(Game.EXTRA_PC_UUID),
                    enabled ? AutoBitrateChoice.SOONER : AutoBitrateChoice.PC);
            // The person chose it themselves; Automatic quality no longer owns it.
            game.qualityAutoBitrate = false;
        }
        game.bitrateHandler.removeCallbacks(game.updateBitrate);
        if (game.adaptiveBitrate != null) {
            game.adaptiveBitrate.close();
            game.adaptiveBitrate = null;
        }
        if (game.pyroWaveBitrate != null) {
            game.pyroWaveBitrate.close();
            game.pyroWaveBitrate = null;
        }
        game.adaptiveBitrateRetryAt = 0;
        adaptiveBitrateClaimFailures = 0;
        if (enabled) {
            game.healthOriginalBitrate = game.healthTrialBitrate = 0;
            if ((game.decoderRenderer.getActiveVideoFormat() & MoonBridge.VIDEO_FORMAT_MASK_PYROWAVE) != 0) {
                game.pyroWaveBitrate = new PyroWaveBitrateController(0, 0, game.streamFps,
                        SystemClock.uptimeMillis());
            } else {
                game.adaptiveBitrate = new AdaptiveBitrateController(0, 0, game.streamFps, SystemClock.uptimeMillis(),
                        game.prefConfig.width, game.prefConfig.height, adaptiveBitrateCodec());
            }
            // The preference includes FEC/audio, while runtime changes use encoder Kbps.
            // Read the actual encoder budget, then claim ownership at that same bitrate.
            applyAdaptiveBitrate(0);
            game.bitrateHandler.postDelayed(game.updateBitrate, 1000);
        }
    }

    // The codec sets how many bits a picture of this size needs, which the built-in floor follows.
    private AdaptiveBitrateController.Codec adaptiveBitrateCodec() {
        if (game.decoderRenderer == null) return null;
        int format = game.decoderRenderer.getActiveVideoFormat();
        if ((format & MoonBridge.VIDEO_FORMAT_MASK_AV1) != 0) return AdaptiveBitrateController.Codec.AV1;
        if ((format & MoonBridge.VIDEO_FORMAT_MASK_H265) != 0) return AdaptiveBitrateController.Codec.HEVC;
        return AdaptiveBitrateController.Codec.H264;
    }

    void applyAdaptiveBitrate(int target) {
        AdaptiveBitrateController controller = game.adaptiveBitrate;
        PyroWaveBitrateController pyroController = game.pyroWaveBitrate;
        // After an automatic reconnect, the first claim starts from the rate automatic bitrate had cut to,
        // and the stream's start bitrate stays the ceiling it may climb back to.
        final int resumeKbps = target == 0 ? game.streamRecovery.takeAutomaticBitrateStart() : 0;
        final NvConnection connection = game.conn;
        final Object actionToken = beginHostAction(game);
        new Thread(() -> {
            try {
                ComputerDetails details = target == 0 ? connection.refreshHostDetails() : null;
                if (details != null && (details.encoderBitrateKbps <= 0 || details.initialEncoderBitrateKbps <= 0)) {
                    // A host without the bitrate fields will not start sending them on a retry.
                    throw details.encoderBitrateSupported ?
                            new IOException("Host did not report the stream's encoder bitrate") :
                            new EncoderBitrateUnsupported();
                }
                // Claim bitrate ownership on hosts with their own controller, without probing a new rate.
                int applied = connection.setBitrate(details == null ? target : com.limelight.nvstream.jni.NightjarPolicyJni.recoveryAutomaticBitrateStart(details.encoderBitrateKbps, resumeKbps));
                game.runOnUiThread(() -> {
                    if (game.connected && game.conn == connection && !game.isFinishing()) {
                        clientTookBitrate = true;
                        if (game.adaptiveBitrate == controller && game.pyroWaveBitrate == pyroController) {
                            if (details == null) noteSmootherRate(game.currentBitrate, applied);
                            bitrateOverHttp(applied);
                            game.adaptiveBitrateRetryAt = 0;
                            adaptiveBitrateClaimFailures = 0;
                            long now = SystemClock.uptimeMillis();
                            if (details != null) {
                                // The bitrate the stream started at (the bitrate setting, after profiles) is the
                                // ceiling; the built-in floor applies.
                                int ceiling = Math.max(details.initialEncoderBitrateKbps, applied);
                                if (controller != null) {
                                    controller.close();
                                    game.adaptiveBitrate = new AdaptiveBitrateController(ceiling, applied, game.streamFps, now,
                                            game.prefConfig.width, game.prefConfig.height, adaptiveBitrateCodec());
                                }
                                if (pyroController != null) {
                                    pyroController.close();
                                    game.pyroWaveBitrate = new PyroWaveBitrateController(ceiling, applied, game.streamFps, now);
                                }
                            } else {
                                if (controller != null) controller.applied(target, applied, now);
                                if (pyroController != null) pyroController.applied(target, applied, now);
                            }
                        }
                    }
                });
            } catch (IOException | XmlPullParserException | RuntimeException e) {
                LimeLog.warning("Automatic bitrate update failed: " + e);
                game.runOnUiThread(() -> {
                    if (game.conn != connection || game.isFinishing() || game.isDestroyed()) return;
                    if (game.adaptiveBitrate == controller && game.pyroWaveBitrate == pyroController) {
                        if (target == 0 && (e instanceof EncoderBitrateUnsupported ||
                                ++adaptiveBitrateClaimFailures >= MAX_BITRATE_CLAIM_FAILURES)) {
                            // Without the encoder's bitrate there is nothing to adapt from: stop
                            // retrying for this stream and leave the PC's saved choice alone.
                            LimeLog.warning("Automatic bitrate: the host reports no encoder bitrate; off for this stream");
                            game.qualityAutoBitrate = false;
                            setAdaptiveBitrateEnabled(false, false);
                            game.menuActions.refreshBitrate();
                            if (game.foreground && game.connected && !game.isFinishing()) {
                                game.messages.alert(R.string.stream_auto_bitrate_unavailable, Toast.LENGTH_LONG);
                            }
                            return;
                        }
                        boolean firstFailure = game.adaptiveBitrateRetryAt == 0;
                        game.adaptiveBitrateRetryTarget = target;
                        game.adaptiveBitrateRetryAt = SystemClock.uptimeMillis() + 5000;
                        if (controller != null) controller.suspend();
                        if (pyroController != null) pyroController.suspend();
                        if (firstFailure && game.foreground && game.connected && !game.isFinishing()) {
                            game.messages.alert(R.string.stream_auto_bitrate_failed, Toast.LENGTH_LONG);
                        }
                    }
                });
            } finally {
                endHostAction(game, actionToken);
            }
        }, "Automatic bitrate").start();
    }

    private static final class EncoderBitrateUnsupported extends IOException {
        EncoderBitrateUnsupported() {
            super("Host does not support runtime bitrate changes");
        }
    }

    void showHostActionError(Exception error, int generation) {
        game.runOnUiThread(() -> {
            if (game.foreground && generation == game.foregroundGeneration && game.connected && !game.isFinishing()) {
                game.messages.alert(game.getString(R.string.stream_host_action_failed, error.getMessage()), Toast.LENGTH_LONG);
            }
        });
    }

    void showRateChangeDialog() { rateChange.showRateChangeDialog(); }
    void onRateChange(RateChangeResult result) { rateChange.onRateChange(result); }
    void startStreamBitrate() { rateChange.startStreamBitrate(); }
    void startStreamBitrate(StreamRateChanges changes) { rateChange.startStreamBitrate(changes); }
    boolean bitrateWaiting() { return rateChange.bitrateWaiting(); }
    void pcLowered() { rateChange.pcLowered(); }
    void streamBitrateKnown(StreamRateChanges stream, int kbps) { rateChange.streamBitrateKnown(stream, kbps); }
    boolean keepBitrateShown() { return rateChange.keepBitrateShown(); }
    void keepBitrateFromMenu(boolean on) { rateChange.keepBitrateFromMenu(on); }
    int keepKbps() { return rateChange.keepKbps(); }
    boolean bitrateHeld() { return rateChange.bitrateHeld(); }
    void noteLinkLowered(LinkNoticeStatus status) { rateChange.noteLinkLowered(status); }
    void scheduleRateChangeExpiry() { rateChange.scheduleRateChangeExpiry(); }
    boolean isRateChangeBitrateOn() { return rateChange.isRateChangeBitrateOn(); }

    AdaptiveQualityController.Mode qualityMode() { return quality.qualityMode(); }
    boolean showsAdaptiveQuality() { return quality.showsAdaptiveQuality(); }
    boolean supportsAdaptiveQuality() { return quality.supportsAdaptiveQuality(); }
    void startAdaptiveQuality() { quality.startAdaptiveQuality(); }
    boolean applyAdaptiveQuality(AdaptiveQualityController.Target target, long now) { return quality.applyAdaptiveQuality(target, now); }
    int qualityCeilingFrameRateMilliHz() { return quality.qualityCeilingFrameRateMilliHz(); }
    boolean applyAdaptiveQuality(AdaptiveQualityController.Target target, long now, int ceilingMilliHz) { return quality.applyAdaptiveQuality(target, now, ceilingMilliHz); }
    void applyQualityChoice() { quality.applyQualityChoice(); }
    void stopAdaptiveQualityWithError() { quality.stopAdaptiveQualityWithError(); }
    void showAdaptiveQualityDialog() { quality.showAdaptiveQualityDialog(); }
}

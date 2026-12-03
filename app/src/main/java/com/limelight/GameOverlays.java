package com.limelight;

import com.limelight.binding.audio.MicrophoneStatus;
import com.limelight.binding.video.HdrPolicy;
import com.limelight.binding.video.PerformanceOverlay;
import com.limelight.computers.HostNotices;
import com.limelight.nvstream.AdaptiveQualityController;
import com.limelight.nvstream.http.HardwareMetrics;
import com.limelight.nvstream.http.NvApp;
import com.limelight.nvstream.jni.MoonBridge;
import com.limelight.preferences.PreferenceConfiguration;
import android.content.Context;
import android.content.ClipData;
import android.content.ClipboardManager;
import android.text.TextUtils;
import android.graphics.Rect;
import android.os.SystemClock;
import android.view.Display;
import android.view.View;
import android.widget.TextView;
import android.widget.Toast;

/** The stream's on-screen overlays: the performance overlay and its hardware metrics, the stream menu hint and the notices of the stream. */
final class GameOverlays {
    private final Game game;

    GameOverlays(Game game) {
        this.game = game;
    }

    private CharSequence debugPerformanceText = "";
    private CharSequence statisticsPerformanceText = "";
    private CharSequence compactPerformanceText = "";
    private CharSequence microPerformanceText = "";
    // The look last given to the overlay's views (Micro's size, the opacity), so a second's update leaves them alone.
    private Boolean styledMicro;
    private int styledOpacity = -1;

    private final Runnable expireStreamMenuHint = () -> dismissStreamMenuHint(true);
    private HardwareMetrics hardwareMetrics;
    private boolean hardwareMetricsPolling;
    private int hardwareMetricsGeneration;
    private long hardwareMetricsSampleTimestamp = Long.MIN_VALUE;
    private long hardwareMetricsFreshUntil;
    private final Runnable expireHardwareMetrics = () -> {
        hardwareMetrics = null;
        updatePerformanceOverlay();
    };
    private boolean batteryReceiverRegistered;
    private String cachedBatteryText;
    private final android.content.BroadcastReceiver batteryReceiver = new android.content.BroadcastReceiver() {
        @Override
        public void onReceive(Context context, android.content.Intent intent) {
            updateCachedBattery(intent);
        }
    };

    /**
     * Keeps passive 1 Hz HUD views from casting Android 15+ small-view 30/60 Hz frame-rate votes
     * while the video surface or ARR governs the display refresh rate.
     */
    void applyPassiveFrameRateCategory() {
        if (android.os.Build.VERSION.SDK_INT < android.os.Build.VERSION_CODES.VANILLA_ICE_CREAM) {
            return;
        }
        setNoFrameRatePreference(game.performanceOverlayScroll);
        if (game.performanceOverlayView != null) {
            setNoFrameRatePreference(game.performanceOverlayView);
            android.view.View row = game.performanceOverlayView.getParent() instanceof View
                    ? (View) game.performanceOverlayView.getParent() : null;
            setNoFrameRatePreference(row);
            if (row != null) {
                setNoFrameRatePreference(row.findViewById(R.id.performanceOverlayColumn2));
            }
        }
        setNoFrameRatePreference(game.streamMenuHint);
        setNoFrameRatePreference(game.notificationOverlayView);
    }

    private static void setNoFrameRatePreference(View view) {
        if (view != null && android.os.Build.VERSION.SDK_INT >= android.os.Build.VERSION_CODES.VANILLA_ICE_CREAM) {
            view.setRequestedFrameRate(View.REQUESTED_FRAME_RATE_CATEGORY_NO_PREFERENCE);
        }
    }

    void unregisterBatteryReceiver() {
        if (!batteryReceiverRegistered) {
            return;
        }
        batteryReceiverRegistered = false;
        try {
            game.unregisterReceiver(batteryReceiver);
        } catch (IllegalArgumentException ignored) {
        }
    }

    void showPerformanceOverlay(String mode) {
        setPerformanceOverlayMode(mode);
        if (!game.prefConfig.enablePerfOverlay) togglePerformanceOverlay();
    }

    // Off from the menu: the same switch the settings' Off writes, the mode kept for the next time.
    void hidePerformanceOverlay() {
        if (game.prefConfig.enablePerfOverlay) togglePerformanceOverlay();
    }

    // Once, on the first stream: how to open the stream menu with this device's own inputs.
    void showStreamMenuHint() {
        if (!game.foreground || !game.connected || game.isFinishing() || game.streamMenu != null || game.streamMenuHint == null ||
                game.isHidingOverlays || com.limelight.ui.StreamMenuHint.seen(game)) {
            return;
        }
        boolean controller = com.limelight.ui.StreamMenuHint.hasGamepad() ||
                (game.controllerHandler != null && game.controllerHandler.hasUsbControllers());
        String text = com.limelight.ui.StreamMenuHint.text(game, controller);
        game.streamMenuHint.setText(text);
        game.streamMenuHint.setContentDescription(text + " " + game.getString(R.string.stream_menu_hint_close));
        game.streamMenuHint.setOnClickListener(view -> dismissStreamMenuHint(true));
        game.streamMenuHint.setVisibility(View.VISIBLE);
        placeStreamMenuHint();
        game.bitrateHandler.removeCallbacks(expireStreamMenuHint);
        game.bitrateHandler.postDelayed(expireStreamMenuHint, com.limelight.ui.StreamMenuHint.SHOW_MS);
    }

    /**
     * Puts the first-stream hint where it stands clear of the performance overlay: below it when that takes the
     * top and shares the hint's columns, at the top otherwise. Nothing while the hint is not up.
     */
    private void placeStreamMenuHint() {
        if (game.streamMenuHint != null && game.streamMenuHint.getVisibility() == View.VISIBLE &&
                game.performanceOverlayScroll != null) {
            com.limelight.ui.StreamMenuHint.place(game.streamMenuHint, game.performanceOverlayScroll);
        }
    }

    void dismissStreamMenuHint(boolean read) {
        game.bitrateHandler.removeCallbacks(game.showStreamMenuHint);
        game.bitrateHandler.removeCallbacks(expireStreamMenuHint);
        if (game.streamMenuHint != null) game.streamMenuHint.setVisibility(View.GONE);
        if (read) com.limelight.ui.StreamMenuHint.markSeen(game);
    }

    /**
     * Says which profile and own values this stream started with, and loudly what could not be
     * used. A profile picked for the network is announced; the overlay always lists the layers.
     */
    void showStreamLayers(PreferenceConfiguration config, boolean firstStart) {
        com.limelight.preferences.StreamLayers.Result layers = config.layers;
        if (layers == null) return;
        for (String problem : com.limelight.preferences.StreamLayersText.problems(game, layers)) {
            game.messages.alert(problem, Toast.LENGTH_LONG);
        }
        config.layersText = com.limelight.preferences.StreamLayersText.applied(game, layers);
        if (config.layersText == null) return;
        if (firstStart && layers.reason == com.limelight.preferences.StreamLayers.Reason.NETWORK) {
            game.messages.countedNotice(config.layersText);
        } else {
            game.messages.note(config.layersText);
        }
    }

    void togglePerformanceOverlay() {
        if (game.app.getRole() == NvApp.Role.INPUT_ONLY) {
            return;
        }
        game.prefConfig.enablePerfOverlay = !game.prefConfig.enablePerfOverlay;
        game.performanceOverlayScroll.setVisibility(game.prefConfig.enablePerfOverlay && !game.isHidingOverlays ? View.VISIBLE : View.GONE);
        // A hidden overlay lays out no bounds to hear about; the hint returns to the top here.
        placeStreamMenuHint();
        boolean shown = game.prefConfig.enablePerfOverlay;
        DualScreen.saveSettings(game, editor -> editor.putBoolean("checkbox_enable_perf_overlay", shown));
        updateHardwareMetricsPolling();
    }

    boolean isPerformanceOverlayVisible() {
        return game.performanceOverlayScroll != null && game.performanceOverlayScroll.getVisibility() == View.VISIBLE;
    }

    boolean isDebugOverlay() {
        return PerformanceOverlay.MODE_DEBUG.equals(game.overlayMode);
    }

    private void setPerformanceOverlayMode(String mode) {
        game.overlayMode = PerformanceOverlay.normalizeMode(mode);
        String saved = game.overlayMode;
        DualScreen.saveSettings(game, editor -> editor.putString("performance_overlay_mode", saved));
        game.performanceOverlayScroll.scrollTo(0, 0);
        updatePerformanceOverlay();
        // The compact line leaves the host's hardware readings out; the other modes poll them.
        updateHardwareMetricsPolling();
    }

    /** The overlay's opacity in percent, from the Control Center: shown at once and saved like its corner. */
    void setPerformanceOverlayOpacity(int percent) {
        int opacity = Math.max(PerformanceOverlay.OPACITY_MIN, Math.min(100, percent));
        game.prefConfig.overlayOpacity = opacity;
        DualScreen.saveSettings(game, editor -> editor.putInt("performance_overlay_opacity", opacity));
        styleOverlay(PerformanceOverlay.MODE_MICRO.equals(game.overlayMode));
    }

    /**
     * Micro's smaller box (tighter padding, tabular figures) and the opacity: the panel's alpha scaled by it, the text by
     * less (PerformanceOverlay.textAlpha). The corner, its margin and the cutout insets stay as they are.
     */
    private void styleOverlay(boolean micro) {
        int opacity = game.prefConfig != null ? game.prefConfig.overlayOpacity : PerformanceOverlay.OPACITY_DEFAULT;
        if (Boolean.valueOf(micro).equals(styledMicro) && opacity == styledOpacity) return;
        float density = game.getResources().getDisplayMetrics().density;
        if (!Boolean.valueOf(micro).equals(styledMicro)) {
            int horizontal = Math.round((micro ? 5 : 8) * density);
            int vertical = Math.round((micro ? 2 : 4) * density);
            for (TextView column : new TextView[] {game.performanceOverlayView, secondOverlayColumn()}) {
                column.setPadding(horizontal, column.getPaddingTop(), horizontal, column.getPaddingBottom());
                column.setFontFeatureSettings(micro ? "tnum" : null);
            }
            View scroll = game.performanceOverlayScroll;
            scroll.setPadding(scroll.getPaddingLeft(), vertical, scroll.getPaddingRight(), vertical);
        }
        if (opacity != styledOpacity) {
            if (game.performanceOverlayScroll.getBackground() instanceof com.limelight.ui.GlassPanelDrawable panel) {
                panel.setOpacityScale(opacity / 100f);
            } else if (game.performanceOverlayScroll.getBackground() != null) {
                game.performanceOverlayScroll.getBackground().mutate().setAlpha(Math.round(255 * opacity / 100f));
            }
            float text = PerformanceOverlay.textAlpha(opacity);
            game.performanceOverlayView.setAlpha(text);
            secondOverlayColumn().setAlpha(text);
        }
        styledMicro = micro;
        styledOpacity = opacity;
    }

    void setPerformanceOverlayPosition(com.limelight.ui.OverlayPlacement.Corner corner) {
        game.overlayCorner = corner;
        game.prefConfig.overlayPosition = corner.key;
        DualScreen.saveSettings(game, editor -> editor.putString("performance_overlay_position", corner.key));
        // Move it now; a hidden overlay is placed by the next layout once it shows.
        android.view.ViewGroup parent = (android.view.ViewGroup) game.performanceOverlayScroll.getParent();
        int margin = Math.round(8 * game.getResources().getDisplayMetrics().density);
        com.limelight.ui.OverlayPlacement.Spot spot = com.limelight.ui.OverlayPlacement.place(
                game.performanceOverlayScroll, parent, this::collectOverlayObstacles, margin, corner);
        if (spot != null) alignOverlayText(spot);
        // The hint may have been stepped below the old spot; put it beside or under the new one.
        placeStreamMenuHint();
    }

    void attachOverlayPlacement(android.view.ViewGroup parent) {
        com.limelight.ui.OverlayPlacement.attach(game.performanceOverlayScroll, parent,
                this::collectOverlayObstacles, () -> game.overlayCorner, this::alignOverlayText);
        // New statistics change the overlay's size, and its corner moves it; the hint follows both after the
        // layout that says where the overlay went, so the two never sit on each other.
        game.performanceOverlayScroll.addOnLayoutChangeListener((view, left, top, right, bottom,
                oldLeft, oldTop, oldRight, oldBottom) -> placeStreamMenuHint());
    }

    // Lines of different widths hug the side the overlay sits on. Set only when the side changes.
    private void alignOverlayText(com.limelight.ui.OverlayPlacement.Spot spot) {
        int side = spot == com.limelight.ui.OverlayPlacement.Spot.TOP_END ||
                spot == com.limelight.ui.OverlayPlacement.Spot.BOTTOM_END ? android.view.Gravity.END : android.view.Gravity.START;
        if ((game.performanceOverlayView.getGravity() & android.view.Gravity.RELATIVE_HORIZONTAL_GRAVITY_MASK) != side) {
            game.performanceOverlayView.setGravity(android.view.Gravity.TOP | side);
            secondOverlayColumn().setGravity(android.view.Gravity.TOP | side);
        }
    }

    void updatePerformanceOverlay() {
        // Micro is Compact's line without its labels: it shows, waits and is described as Compact does.
        boolean micro = PerformanceOverlay.MODE_MICRO.equals(game.overlayMode);
        boolean compact = micro || PerformanceOverlay.MODE_COMPACT.equals(game.overlayMode);
        styleOverlay(micro);
        CharSequence compactLine = micro ? microPerformanceText
                : compact && game.prefConfig != null && game.prefConfig.compactOverlayDeviceInfo
                ? PerformanceOverlay.withCompactDeviceInfo(compactPerformanceText, compactBatteryText(), compactClockText())
                : compactPerformanceText;
        CharSequence text = compact ? compactLine : hardwarePerformanceText(isDebugOverlay());
        if (PerformanceOverlay.MODE_STATISTICS.equals(game.overlayMode) && text.length() != 0) {
            text = PerformanceOverlay.withStatusLine(game, text, game.messages.notes());
        }
        if (text.length() == 0) {
            text = compact ? "● " + game.getString(R.string.overlay_compact_waiting) : game.getString(R.string.stats_waiting);
        }
        text = PerformanceOverlay.withLinkNotice(game, text, game.linkNotice);
        showOverlayText(text, micro ? PerformanceOverlay.MICRO_TEXT_SP : compact ? 13 : isDebugOverlay() ? 11 : 12, !compact);
        CharSequence description = compact
                ? PerformanceOverlay.describeCompact(game, compactLine, game.linkNotice) : null;
        if (!TextUtils.equals(game.performanceOverlayView.getContentDescription(), description)) {
            game.performanceOverlayView.setContentDescription(description);
        }
    }

    private String compactBatteryText() {
        if (game.foreground && !game.isFinishing() && !game.isDestroyed()) {
            if (!batteryReceiverRegistered) {
                android.content.Intent sticky = game.registerReceiver(batteryReceiver,
                        new android.content.IntentFilter(android.content.Intent.ACTION_BATTERY_CHANGED));
                batteryReceiverRegistered = true;
                updateCachedBattery(sticky);
            }
            return cachedBatteryText;
        }
        if (!game.isFinishing() && !game.isDestroyed()) {
            updateCachedBattery(game.registerReceiver(null,
                    new android.content.IntentFilter(android.content.Intent.ACTION_BATTERY_CHANGED)));
        }
        return cachedBatteryText;
    }

    private void updateCachedBattery(android.content.Intent battery) {
        if (battery != null && battery.hasExtra(android.os.BatteryManager.EXTRA_PRESENT)
                && !battery.getBooleanExtra(android.os.BatteryManager.EXTRA_PRESENT, true)) {
            cachedBatteryText = null;
            return;
        }
        if (battery != null && battery.getBooleanExtra(android.os.BatteryManager.EXTRA_PRESENT, false)) {
            int level = battery.getIntExtra(android.os.BatteryManager.EXTRA_LEVEL, -1);
            int scale = battery.getIntExtra(android.os.BatteryManager.EXTRA_SCALE, -1);
            if (level >= 0 && scale > 0) {
                int pct = Math.max(0, Math.min(100, (level * 100) / scale));
                cachedBatteryText = pct + "%";
                return;
            }
        }
        android.os.BatteryManager bm = (android.os.BatteryManager) game.getSystemService(android.content.Context.BATTERY_SERVICE);
        if (bm != null) {
            int cap = bm.getIntProperty(android.os.BatteryManager.BATTERY_PROPERTY_CAPACITY);
            if (cap > 0 && cap <= 100) {
                cachedBatteryText = cap + "%";
                return;
            }
            if (cap == 0 && battery != null && battery.getBooleanExtra(android.os.BatteryManager.EXTRA_PRESENT, false)) {
                cachedBatteryText = "0%";
                return;
            }
        }
        cachedBatteryText = null;
    }

    private String compactClockText() {
        return android.text.format.DateFormat.getTimeFormat(game).format(new java.util.Date());
    }

    private TextView secondOverlayColumn() {
        return ((View) game.performanceOverlayView.getParent()).findViewById(R.id.performanceOverlayColumn2);
    }

    // Only Debug mode scrolls (on touchscreens): Compact and Statistics always fit on screen via OverlayFit.
    private boolean overlayCanScroll() {
        return isDebugOverlay()
                && game.getPackageManager().hasSystemFeature(android.content.pm.PackageManager.FEATURE_TOUCHSCREEN)
                && !game.getPackageManager().hasSystemFeature(android.content.pm.PackageManager.FEATURE_LEANBACK);
    }

    private void showOverlayText(CharSequence text, float textSp, boolean mayBeLong) {
        com.limelight.ui.OverlayFit.show(game.performanceOverlayView, secondOverlayColumn(), game.performanceOverlayScroll, text,
                textSp, mayBeLong, overlayCanScroll());
    }

    // The on-screen gamepad, its layout button, per-game buttons and the key toolbar stay uncovered.
    private void collectOverlayObstacles(java.util.List<Rect> out) {
        View parent = (View) game.performanceOverlayScroll.getParent();
        if (game.modernController != null && game.prefConfig.onscreenController) game.modernController.collectVisibleBounds(out);
        if (game.micButton != null) com.limelight.ui.OverlayPlacement.addVisible(game.micButton, parent, out);
        if (game.menuButton != null) com.limelight.ui.OverlayPlacement.addVisible(game.menuButton, parent, out);
        if (game.gameTouchControls != null) game.gameTouchControls.collectVisibleBounds(parent, out);
        if (game.keyboardInput.isKeyboardOverlayVisible()) com.limelight.ui.OverlayPlacement.addVisible(game.keyboardOverlay, parent, out);
        if (game.keyboardInput.isPcKeyboardVisible()) com.limelight.ui.OverlayPlacement.addVisible(game.pcKeyboard, parent, out);
        // The poor-connection warning sits top right: the overlay keeps out of its way.
        com.limelight.ui.OverlayPlacement.addVisible(game.notificationOverlayView, parent, out);
    }

    private CharSequence hardwarePerformanceText(boolean debug) {
        HardwareMetrics fresh = SystemClock.uptimeMillis() < hardwareMetricsFreshUntil ? hardwareMetrics : null;
        return PerformanceOverlay.withHardwareMetrics(game, debug ? debugPerformanceText : statisticsPerformanceText, fresh, debug);
    }

    /**
     * The PC's video encoder load for the Control Center's Picture page, as the statistics overlay words it: the
     * busiest card's, null while the PC reports none. Nothing is polled for it; it is known while the overlay asks.
     */
    String encoderLoad() {
        HardwareMetrics fresh = SystemClock.uptimeMillis() < hardwareMetricsFreshUntil ? hardwareMetrics : null;
        if (fresh == null) return null;
        Double busiest = null;
        for (HardwareMetrics.Gpu gpu : fresh.gpus) {
            Double load = gpu.metrics.get("gpu_encoder_percent");
            if (load != null && (busiest == null || load > busiest)) busiest = load;
        }
        return busiest == null ? null : String.format(game.getResources().getConfiguration().locale, "%.1f", busiest);
    }

    void updateHardwareMetricsPolling() {
        if (!game.foreground || !game.connected || game.conn == null || game.isFinishing() || game.isDestroyed() || game.isHidingOverlays ||
                game.performanceOverlayScroll == null || game.performanceOverlayScroll.getVisibility() != View.VISIBLE ||
                PerformanceOverlay.MODE_COMPACT.equals(game.overlayMode) || PerformanceOverlay.MODE_MICRO.equals(game.overlayMode)) {
            stopHardwareMetricsPolling();
            return;
        }
        if (hardwareMetricsPolling) return;
        int generation = ++hardwareMetricsGeneration;
        hardwareMetricsPolling = game.conn.startHardwareMetricsPolling(metrics -> game.bitrateHandler.post(() ->
                receiveHardwareMetrics(generation, metrics)));
    }

    private void receiveHardwareMetrics(int generation, HardwareMetrics metrics) {
        if (!hardwareMetricsPolling || generation != hardwareMetricsGeneration) return;
        long now = SystemClock.uptimeMillis();
        if (metrics != null) {
            if (metrics.sampledAtUnixMs != hardwareMetricsSampleTimestamp) {
                hardwareMetricsSampleTimestamp = metrics.sampledAtUnixMs;
                hardwareMetricsFreshUntil = now + Math.max(5000, metrics.intervalMs * 2L);
            }
            if (now >= hardwareMetricsFreshUntil) metrics = null;
        }
        hardwareMetrics = metrics;
        game.bitrateHandler.removeCallbacks(expireHardwareMetrics);
        if (metrics != null) game.bitrateHandler.postAtTime(expireHardwareMetrics, hardwareMetricsFreshUntil);
        updatePerformanceOverlay();
        // An open Control Center shows the encoder load beside the picture's settings.
        game.menuActions.refreshStreamMenu();
    }

    void stopHardwareMetricsPolling() {
        hardwareMetricsGeneration++;
        if (hardwareMetricsPolling && game.conn != null) game.conn.stopHardwareMetricsPolling();
        hardwareMetricsPolling = false;
        game.bitrateHandler.removeCallbacks(expireHardwareMetrics);
        if (hardwareMetrics != null) {
            hardwareMetrics = null;
            updatePerformanceOverlay();
        }
    }

    void copyPerformanceStats() {
        CharSequence text = hardwarePerformanceText(true);
        if (text.length() == 0) {
            game.messages.alert(R.string.overlay_empty, Toast.LENGTH_LONG);
            return;
        }
        ClipboardManager clipboard = (ClipboardManager) game.getSystemService(Context.CLIPBOARD_SERVICE);
        clipboard.setPrimaryClip(ClipData.newPlainText(game.getString(R.string.overlay_copy),
                text));
        game.messages.alert(R.string.overlay_copied, Toast.LENGTH_SHORT);
    }

    // The reason HDR was left off although the setting is on: the status line each stream
    // and a message once per PC (notice does both).
    void refuseHdr(HdrPolicy.Refusal refusal) {
        int text;
        switch (refusal) {
            case MODE_WITHOUT_HDR10: text = R.string.stream_hdr_mode_unsupported; break;
            case DECODER_WITHOUT_HDR10: text = R.string.stream_hdr_decoder_unsupported; break;
            case DISPLAY_WITHOUT_HDR10: text = R.string.stream_hdr_display_unsupported; break;
            case HLG_NEEDS_DIRECT_OUTPUT: text = R.string.stream_hdr_hlg_needs_direct_output; break;
            default: return;
        }
        LimeLog.warning("HDR requested but not used: " + refusal);
        hostNotice(HostNotices.Notice.HDR_UNAVAILABLE, text);
    }

    void hostNotice(HostNotices.Notice notice, int text) {
        game.messages.notice(game.getIntent().getStringExtra(Game.EXTRA_PC_UUID), notice, game.getString(text));
    }

    // PyroWave was chosen and the stream runs another codec: say once for the PC why, and which.
    void notePyroWaveFallback() {
        if (game.decoderRenderer == null) return;
        boolean chosen = game.prefConfig.videoFormat == PreferenceConfiguration.FormatOption.FORCE_PYROWAVE;
        int format = game.decoderRenderer.getActiveVideoFormat();
        String pc = game.getIntent().getStringExtra(Game.EXTRA_PC_UUID);
        if (!PyroWaveFallback.fellBack(chosen, format)) {
            if (chosen && format != 0) HostNotices.reset(game, pc, HostNotices.Notice.PYROWAVE_FALLBACK);
            return;
        }
        String codec = PyroWaveFallback.codecName(format);
        int reason = game.decoderRenderer.getPyroWaveDropReason();
        boolean hdrLossSaid = (format & MoonBridge.VIDEO_FORMAT_MASK_10BIT) != 0 &&
                game.decoderRenderer.pyroWaveHdrFailureReason() != 0;
        PyroWaveFallback.Notice notice = PyroWaveFallback.notice(reason, hdrLossSaid);
        String text;
        switch (notice) {
            case PC: text = game.getString(R.string.host_pyrowave_unavailable, codec); break;
            case PC_WITHOUT_HDR: text = game.getString(R.string.stream_pyrowave_no_hdr_on_pc, codec); break;
            case FULL_CHROMA:
                text = game.getString(R.string.stream_pyrowave_full_chroma, codec, game.getString(R.string.title_packed_444));
                break;
            case DEVICE: text = game.getString(R.string.stream_pyrowave_device_unavailable, codec, game.getString(reason)); break;
            default: text = null;
        }
        LimeLog.warning("PyroWave was chosen, but the stream uses " + codec + ": " + (text != null ? text :
                hdrLossSaid ? "PyroWave HDR failed on this device (announced)" : "no known reason"));
        if (text != null) game.messages.notice(pc, HostNotices.Notice.PYROWAVE_FALLBACK, text);
    }

    void onPerfUpdate(final String video, final String network, final String decode, final CharSequence statisticsText,
                      final CharSequence compactText, final CharSequence microText) {
        game.runOnUiThread(new Runnable() {
            @Override
            public void run() {
                if (!game.connected || game.isFinishing() || game.isDestroyed()) {
                    return;
                }
                String displayLine = displayRefreshOverlayLine();
                String networkText = !game.adaptation.isAdaptiveBitrateEnabled() ? network : network + "\n" +
                        game.getString(R.string.stream_auto_bitrate_status, game.currentBitrate / 1000.0);
                if (game.adaptiveQuality != null) {
                    AdaptiveQualityController.Target quality = game.adaptiveQuality.current();
                    networkText += "\n" + game.getString(R.string.quality_status,
                            game.getResources().getStringArray(R.array.adaptive_quality_names)[game.adaptation.qualityMode().ordinal()],
                            quality.width, quality.height, quality.fps);
                } else if (game.qualityStatus != null) {
                    networkText += "\n" + game.qualityStatus;
                }
                MicrophoneStatus micStatus = game.conn.getMicrophoneStatus();
                if (micStatus.label != 0) {
                    networkText += "\n" + game.getString(micStatus.label);
                }
                for (String note : game.messages.notes()) {
                    if (!note.equals(game.qualityStatus)) networkText += "\n" + note;
                }
                networkText += "\n" + game.menuActions.wifiText(game.streamHealth.stallPeriodMs());
                float[] warpNumbers = new float[MoonBridge.FRAME_WARP_STATUS_NUMBERS];
                String warpLine = PerformanceOverlay.frameWarpText(game, MoonBridge.frameWarpStatus(warpNumbers),
                        warpNumbers);
                debugPerformanceText = PerformanceOverlay.debugText(game,
                        video + displayLine + (warpLine != null ? "\n" + warpLine : ""), networkText, decode);
                statisticsPerformanceText = warpLine != null ? TextUtils.concat(statisticsText, "\n", warpLine) :
                        statisticsText;
                compactPerformanceText = compactText;
                microPerformanceText = microText;
                updatePerformanceOverlay();
            }
        });
    }

    private String displayRefreshOverlayLine() {
        if (!game.prefConfig.vrr) return "";
        Display display = game.videoOutput.getVideoDisplay();
        float modeRefreshRate = display.getMode().getRefreshRate();
        return "\n" + game.getString(R.string.perf_overlay_vrr, modeRefreshRate, display.getRefreshRate(),
                game.useArr ? "ARR" : game.getString(R.string.perf_overlay_vrr_max_hz));
    }
}

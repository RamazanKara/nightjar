package com.limelight;

import com.limelight.binding.audio.MicrophoneStatus;
import com.limelight.binding.video.HdrPolicy;
import com.limelight.binding.video.PerformanceHudConfig;
import com.limelight.binding.video.PerformanceOverlay;
import com.limelight.computers.HostNotices;
import com.limelight.nvstream.AdaptiveQualityController;
import com.limelight.nvstream.http.HardwareMetrics;
import com.limelight.nvstream.http.NvApp;
import com.limelight.nvstream.jni.MoonBridge;
import com.limelight.preferences.OverlaySizeChoice;
import com.limelight.preferences.PreferenceConfiguration;
import com.limelight.ui.StreamMessages;
import android.content.Intent;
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

    private static final class RawPerfSnapshot {
        final String video;
        final String network;
        final String decode;
        final CharSequence statisticsText;
        final CharSequence compactText;
        final CharSequence microText;

        RawPerfSnapshot(String video, String network, String decode,
                        CharSequence statisticsText, CharSequence compactText, CharSequence microText) {
            this.video = video;
            this.network = network;
            this.decode = decode;
            this.statisticsText = statisticsText;
            this.compactText = compactText;
            this.microText = microText;
        }
    }

    private CharSequence debugPerformanceText = "";
    private CharSequence statisticsPerformanceText = "";
    private CharSequence compactPerformanceText = "";
    private CharSequence microPerformanceText = "";
    private PerformanceHudConfig hudConfig = PerformanceHudConfig.defaults();
    private volatile PerformanceHudConfig.Snapshot latestSnapshot;
    private volatile RawPerfSnapshot latestRawPerf;
    private volatile boolean perfOverlayVisible;
    private RawPerfSnapshot materializedRawPerf;
    private com.limelight.ui.OverlayDragController dragController;
    // The look last given to the overlay's views (Micro's size, style, HDR contrast, opacity), so a second's update leaves them alone.
    private Boolean styledMicro;
    private PerformanceHudConfig.Style styledHudStyle;
    private Boolean styledHdrContrast;
    private int styledOpacity = -1;
    private Runnable detachOverlayPlacement;
    private View attachedOverlayScroll;
    private View.OnLayoutChangeListener overlayLayoutListener;
    private View.OnLayoutChangeListener customPosParentLayoutListener;
    private android.view.ViewGroup customPosParent;
    private android.view.ViewTreeObserver.OnPreDrawListener pendingCustomPosPreDraw;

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
    private volatile boolean perfOverlayDirtyWhileHidden;
    private java.text.DateFormat cachedTimeFormat;
    private java.util.Locale cachedTimeFormatLocale;
    private long cachedTimeFormatAtMs;
    private final java.util.Date cachedClockDate = new java.util.Date();
    private boolean batteryReceiverRegistered;
    private String cachedBatteryText;
    private final android.content.BroadcastReceiver batteryReceiver = new android.content.BroadcastReceiver() {
        @Override
        public void onReceive(Context context, android.content.Intent intent) {
            updateCachedBattery(intent);
        }
    };

    /**
     * Keeps passive HUD, touch, cursor, and overlay views from casting Android 15+ small-view
     * 30/60 Hz frame-rate votes while the video surface or ARR governs the display refresh rate.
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
        setNoFrameRatePreference(game.findViewById(R.id.callNotice));
        setNoFrameRatePreference(game.findViewById(R.id.callNoticeText));
        setNoFrameRatePreference(game.findViewById(R.id.callNoticeKeep));
        setNoFrameRatePreference(game.notificationOverlayView);
        setNoFrameRatePreference(game.findViewById(R.id.backgroundTouchView));
        setNoFrameRatePreference(game.findViewById(R.id.localCursor));
        setNoFrameRatePreference(game.findViewById(R.id.overlaySnapGuides));
        setNoFrameRatePreference(game.gameTouchControls);
        if (game.modernController != null) {
            game.modernController.applyPassiveFrameRateCategory();
        }
        setNoFrameRatePreference(game.micButton);
        setNoFrameRatePreference(game.menuButton);
        setNoFrameRatePreference(game.findViewById(R.id.inputOnlyStatus));
    }

    private static void setNoFrameRatePreference(View view) {
        if (view != null && android.os.Build.VERSION.SDK_INT >= android.os.Build.VERSION_CODES.VANILLA_ICE_CREAM) {
            view.setRequestedFrameRate(View.REQUESTED_FRAME_RATE_CATEGORY_NO_PREFERENCE);
        }
    }

    void unregisterBatteryReceiver() {
        cachedTimeFormat = null;
        cachedTimeFormatLocale = null;
        cachedTimeFormatAtMs = 0L;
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

    // A pad that looks like a TV remote counts once the stream takes it, on its first gamepad button.
    boolean hasController() {
        return game.physicalControllerConnected || com.limelight.ui.StreamMenuHint.hasGamepad() ||
                (game.controllerHandler != null && game.controllerHandler.hasUsbControllers());
    }

    // How to open the stream menu with the inputs in hand and the chosen button combination.
    String streamMenuHintText() {
        return com.limelight.ui.StreamMenuHint.text(game, hasController(),
                game.prefConfig.gamepadMenuCombo, game.prefConfig.gamepadQuitCombo);
    }

    // Once, on the first stream: how to open the stream menu with this device's own inputs.
    void showStreamMenuHint() {
        if ((game.prefConfig != null && game.prefConfig.disableWarnings)
                || !game.foreground || !game.connected || game.isFinishing() || game.streamMenu != null || game.streamMenuHint == null ||
                game.isHidingOverlays || game.callNotice.showing() || com.limelight.ui.StreamMenuHint.seen(game)) {
            return;
        }
        String text = streamMenuHintText();
        game.streamMenuHint.setText(text);
        game.streamMenuHint.setContentDescription(text + " " + game.getString(R.string.stream_menu_hint_close));
        game.streamMenuHint.setOnClickListener(view -> dismissStreamMenuHint(true));
        game.streamMenuHint.setVisibility(View.VISIBLE);
        placeStreamMenuHint();
        game.bitrateHandler.removeCallbacks(expireStreamMenuHint);
        game.bitrateHandler.postDelayed(expireStreamMenuHint, com.limelight.ui.StreamMenuHint.SHOW_MS);
    }

    /**
     * Binds the performance overlay to the active video display: the external HDMI {@link com.limelight.ui.StreamPresentation}
     * when Video output renders there (nightjar#265), or the activity's own window otherwise.
     */
    void bindPerformanceOverlay() {
        detachPerformanceOverlay();
        View localScroll = game.findViewById(R.id.performanceOverlayScroll);
        boolean external = game.externalPresentation != null;
        if (external) {
            if (localScroll != null) {
                localScroll.setVisibility(View.GONE);
            }
            game.performanceOverlayScroll = game.externalPresentation.performanceOverlayScroll();
            game.performanceOverlayView = game.externalPresentation.performanceOverlayView();
        } else {
            game.performanceOverlayScroll = localScroll;
            game.performanceOverlayView = game.findViewById(R.id.performanceOverlay);
        }
        if (game.performanceOverlayScroll == null || game.performanceOverlayView == null) {
            perfOverlayVisible = false;
            return;
        }
        perfOverlayVisible = game.performanceOverlayScroll.getVisibility() == View.VISIBLE;
        hudConfig = PerformanceHudConfig.load(game);
        applyPassiveFrameRateCategory();
        com.limelight.ui.StreamGlass.dressHud(game.performanceOverlayScroll);
        // AdaptiveLayout disables clipChildren on android.R.id.content while streaming; clipToOutline keeps
        // the ScrollView's HWUI RenderNode clipped to its rounded GlassPanelDrawable bounds (nightjar#238).
        game.performanceOverlayScroll.setClipToOutline(true);
        android.view.ViewGroup parent = external
                ? game.externalPresentation.overlayContainer()
                : (game.streamView != null ? (android.view.ViewGroup) game.streamView.getParent()
                        : (android.view.ViewGroup) game.performanceOverlayScroll.getParent());
        if (external) {
            dragController = null;
            game.performanceOverlayScroll.setOnTouchListener(null);
        } else {
            com.limelight.ui.OverlaySnapGuideView guides = game.findViewById(R.id.overlaySnapGuides);
            dragController = new com.limelight.ui.OverlayDragController(
                    game.performanceOverlayScroll, parent, guides,
                    new com.limelight.ui.OverlayDragController.Callback() {
                        @Override
                        public boolean allowVerticalScrollFirst() {
                            return isDebugOverlay() && overlayCanScroll();
                        }

                        @Override
                        public void onDragCommitted(float normX, float normY) {
                            hudConfig = hudConfig.withCustomPosition(normX, normY);
                            DualScreen.saveSettings(game, editor ->
                                    PerformanceHudConfig.saveCustomPosition(editor, normX, normY));
                            boolean rtl = androidx.core.view.ViewCompat.getLayoutDirection(parent)
                                    == androidx.core.view.ViewCompat.LAYOUT_DIRECTION_RTL;
                            alignOverlayText(com.limelight.ui.OverlayDragController.alignmentSpotForNormalizedX(normX, rtl));
                            placeStreamMenuHint();
                        }

                        @Override
                        public boolean onUntrackedTouch(View view, android.view.MotionEvent event) {
                            return !isDebugOverlay() && game.touchInput.onOverlayTouch(view, event);
                        }
                    });
            game.performanceOverlayScroll.setOnTouchListener(dragController::onTouch);
        }
        styledMicro = null;
        styledHudStyle = null;
        styledHdrContrast = null;
        styledOpacity = -1;
        if (parent != null) {
            attachOverlayPlacement(parent);
        }
    }

    /** Cleanly removes placement listeners from the current performance overlay host. */
    void detachPerformanceOverlay() {
        if (detachOverlayPlacement != null) {
            detachOverlayPlacement.run();
            detachOverlayPlacement = null;
        }
        if (attachedOverlayScroll != null && overlayLayoutListener != null) {
            attachedOverlayScroll.removeOnLayoutChangeListener(overlayLayoutListener);
        }
        clearPendingCustomPosPreDraw();
        if (customPosParent != null && customPosParentLayoutListener != null) {
            customPosParent.removeOnLayoutChangeListener(customPosParentLayoutListener);
        }
        attachedOverlayScroll = null;
        overlayLayoutListener = null;
        customPosParent = null;
        customPosParentLayoutListener = null;
    }

    /**
     * Tears down the external HDMI presentation overlay on disconnect/destroy so no placement listeners
     * or dangling presentation views outlive the external display.
     */
    void teardownExternalOverlay() {
        if (game.externalPresentation == null) {
            return;
        }
        boolean boundToExternal = game.performanceOverlayScroll == game.externalPresentation.performanceOverlayScroll();
        detachPerformanceOverlay();
        game.externalPresentation.performanceOverlayScroll().setVisibility(View.GONE);
        if (boundToExternal) {
            View localScroll = game.findViewById(R.id.performanceOverlayScroll);
            TextView localView = game.findViewById(R.id.performanceOverlay);
            game.performanceOverlayScroll = localScroll;
            game.performanceOverlayView = localView;
            if (localScroll != null) {
                localScroll.setVisibility(View.GONE);
            }
            perfOverlayVisible = false;
            styledMicro = null;
            styledOpacity = -1;
        } else {
            perfOverlayVisible = game.performanceOverlayScroll != null
                    && game.performanceOverlayScroll.getVisibility() == View.VISIBLE;
        }
    }

    /**
     * Puts the first-stream hint, or what a call says in its place, where it stands clear of the performance overlay
     * and visible on-screen controls: below them when they share the hint's columns at the top, at the top otherwise.
     */
    void placeStreamMenuHint() {
        placeStreamMenuHint(game.streamMenuHint);
        placeStreamMenuHint(game.findViewById(R.id.callNotice));
    }

    private void placeStreamMenuHint(View hint) {
        if (hint != null && hint.getVisibility() == View.VISIBLE) {
            View localOverlay = game.externalPresentation == null
                    ? game.performanceOverlayScroll
                    : game.findViewById(R.id.performanceOverlayScroll);
            if (localOverlay != null) {
                com.limelight.ui.StreamMenuHint.place(hint, localOverlay, this::collectOverlayObstacles);
            }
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
        if (firstStart && layers.reason == com.limelight.preferences.StreamLayers.Reason.NETWORK
                && !config.disableWarnings) {
            game.messages.countedNotice(config.layersText);
        } else {
            game.messages.note(config.layersText);
        }
    }

    /** Cycles Performance HUD through Off -> Mini -> Standard -> Detailed -> Classic -> Off (radial quick wheel). */
    void cyclePerformanceOverlay() {
        if (game.app != null && game.app.getRole() == NvApp.Role.INPUT_ONLY) {
            return;
        }
        if (!game.prefConfig.enablePerfOverlay) {
            applyHudConfig(hudConfig.withStyle(PerformanceHudConfig.Style.MINI));
            togglePerformanceOverlay();
            return;
        }
        if (hudConfig.style == PerformanceHudConfig.Style.CLASSIC) {
            applyHudConfig(hudConfig.withStyle(PerformanceHudConfig.Style.STANDARD));
            togglePerformanceOverlay();
            return;
        }
        applyHudConfig(hudConfig.withStyle(hudConfig.style.next()));
    }

    /** Applies and persists updated 4-style / per-metric / HDR-contrast / drag-reset HUD settings live. */
    void applyHudConfig(PerformanceHudConfig next) {
        if (next == null) {
            return;
        }
        boolean positionReset = hudConfig.customPositionEnabled && !next.customPositionEnabled;
        hudConfig = next;
        if (next.styleCustomized && isDebugOverlay()) {
            game.overlayMode = PerformanceOverlay.MODE_COMPACT;
            DualScreen.saveSettings(game, editor -> {
                next.save(editor);
                editor.putString("performance_overlay_mode", game.overlayMode);
            });
        } else {
            DualScreen.saveSettings(game, next::save);
        }
        styledMicro = null;
        styledHudStyle = null;
        styledHdrContrast = null;
        styledOpacity = -1;
        updateDisplayedIntervals();
        if (positionReset && game.performanceOverlayScroll != null && game.performanceOverlayScroll.getParent() instanceof android.view.ViewGroup parent) {
            attachOverlayPlacement(parent);
            setPerformanceOverlayPosition(game.overlayCorner);
        }
        updatePerformanceOverlay();
        updateHardwareMetricsPolling();
    }

    /** Opens the interactive Performance HUD customization dialog over the running stream. */
    void showCustomizeHudDialog() {
        androidx.appcompat.app.AlertDialog dialog = com.limelight.ui.PerformanceHudDialog.create(
                game, hudConfig, this::applyHudConfig);
        game.menuActions.showStreamDialog(dialog);
    }

    /** Receives structured live telemetry snapshots for 4-style and per-metric HUD formatting. */
    void onPerfSnapshot(PerformanceHudConfig.Snapshot snapshot) {
        if (!game.connected || game.isFinishing() || game.isDestroyed()) {
            return;
        }
        latestSnapshot = snapshot;
    }

    void setPerformanceOverlayVisible(boolean visible) {
        // A quick PiP visit can invalidate the displayed interval between telemetry ticks.
        if (!visible && hudConfig.style == PerformanceHudConfig.Style.DETAILED) perfOverlayDirtyWhileHidden = true;
        perfOverlayVisible = visible;
        updateDisplayedIntervals();
        if (game.performanceOverlayScroll != null) {
            game.performanceOverlayScroll.setVisibility(visible ? View.VISIBLE : View.GONE);
        }
    }

    /** Called on a HUD change and when playback pauses, resumes or loses its surface. */
    void updateDisplayedIntervals() {
        if (game.decoderRenderer == null) return;
        game.decoderRenderer.setDisplayedIntervalsEnabled(game.connected && game.foreground && game.surfaceCreated
                && perfOverlayVisible && !isDebugOverlay() && hudConfig.style == PerformanceHudConfig.Style.DETAILED
                && hudConfig.hasMetric(PerformanceHudConfig.METRIC_FPS));
    }

    void togglePerformanceOverlay() {
        if (game.app.getRole() == NvApp.Role.INPUT_ONLY) {
            return;
        }
        game.prefConfig.enablePerfOverlay = !game.prefConfig.enablePerfOverlay;
        boolean visibleNow = game.prefConfig.enablePerfOverlay && !game.isHidingOverlays;
        setPerformanceOverlayVisible(visibleNow);
        if (visibleNow) {
            reapplyCustomOverlayPosition();
            updatePerformanceOverlay();
        }
        // A hidden overlay lays out no bounds to hear about; the hint returns to the top here.
        placeStreamMenuHint();
        boolean shown = game.prefConfig.enablePerfOverlay;
        DualScreen.saveSettings(game, editor -> editor.putBoolean("checkbox_enable_perf_overlay", shown));
        updateHardwareMetricsPolling();
    }

    boolean isPerformanceOverlayVisible() {
        View scroll = game.performanceOverlayScroll;
        boolean visible = scroll != null && scroll.getVisibility() == View.VISIBLE;
        perfOverlayVisible = visible;
        return visible;
    }

    boolean isDebugOverlay() {
        return PerformanceOverlay.MODE_DEBUG.equals(game.overlayMode);
    }

    private void setPerformanceOverlayMode(String mode) {
        game.overlayMode = PerformanceOverlay.normalizeMode(mode);
        String saved = game.overlayMode;
        if (hudConfig != null && hudConfig.styleCustomized) {
            hudConfig = hudConfig.withoutStyleCustomization();
            PerformanceHudConfig cleared = hudConfig;
            DualScreen.saveSettings(game, editor -> {
                editor.putString("performance_overlay_mode", saved);
                cleared.save(editor);
            });
        } else {
            DualScreen.saveSettings(game, editor -> editor.putString("performance_overlay_mode", saved));
        }
        updateDisplayedIntervals();
        game.performanceOverlayScroll.scrollTo(0, 0);
        updatePerformanceOverlay();
        // The compact line leaves the host's hardware readings out; the other modes poll them.
        updateHardwareMetricsPolling();
    }

    /** The overlay's opacity in percent, from the Control Center: shown at once and saved like its corner. */
    void setPerformanceOverlayOpacity(int percent) {
        int opacity = Math.max(PerformanceOverlay.OPACITY_MIN, Math.min(100, percent));
        game.prefConfig.overlayOpacity = opacity;
        DualScreen.saveSettings(game, editor -> editor.putInt("performance_overlay_panel_opacity", opacity));
        boolean customHud = hudConfig != null && !hudConfig.isDefaultContentPresentation() && !isDebugOverlay();
        styleOverlay(PerformanceOverlay.MODE_MICRO.equals(game.overlayMode), customHud);
    }

    /** The overlay's size in percent, 0 for Automatic, from the Control Center: shown at once and saved. */
    void setPerformanceOverlaySize(int percent) {
        game.prefConfig.overlaySize = percent;
        DualScreen.saveSettings(game, editor -> OverlaySizeChoice.save(editor, percent));
        updatePerformanceOverlay();
    }

    /**
     * Micro's smaller box (tighter padding) and the opacity: the panel is as opaque as it says, the text fades
     * less (PerformanceOverlay.textAlpha). The corner, its margin and the cutout insets stay as they are.
     */
    private void styleOverlay(boolean micro, boolean customHud) {
        if (game.performanceOverlayScroll == null || game.performanceOverlayView == null) return;
        int opacity = game.prefConfig != null ? game.prefConfig.overlayOpacity : PerformanceOverlay.OPACITY_DEFAULT;
        PerformanceHudConfig.Style hudStyle = customHud && hudConfig != null
                ? hudConfig.style : PerformanceHudConfig.Style.STANDARD;
        boolean hdrContrast = hudConfig != null && hudConfig.hdrContrast;
        if (Boolean.valueOf(micro).equals(styledMicro) && hudStyle == styledHudStyle
                && Boolean.valueOf(hdrContrast).equals(styledHdrContrast) && opacity == styledOpacity) {
            return;
        }
        View panel = game.performanceOverlayScroll;
        TextView first = game.performanceOverlayView, second = secondOverlayColumn();
        if (!Boolean.valueOf(micro).equals(styledMicro) || hudStyle != styledHudStyle) {
            com.limelight.ui.StatsPanel.pad(panel, micro || hudStyle == PerformanceHudConfig.Style.MINI, first, second);
        }
        if (opacity != styledOpacity || !Boolean.valueOf(hdrContrast).equals(styledHdrContrast)) {
            boolean highContrast = com.limelight.ui.AppTheme.isHighContrast(game);
            float fill = hudConfig != null
                    ? hudConfig.panelOpacity(opacity, highContrast)
                    : (highContrast ? 1f : Math.max(PerformanceOverlay.OPACITY_MIN, Math.min(100, opacity)) / 100f);
            float words = hudConfig != null
                    ? hudConfig.textAlpha(opacity, highContrast)
                    : PerformanceOverlay.textAlpha(opacity, highContrast);
            com.limelight.ui.StatsPanel.opacity(panel, fill, words, hdrContrast, first, second);
        }
        styledMicro = micro;
        styledHudStyle = hudStyle;
        styledHdrContrast = hdrContrast;
        styledOpacity = opacity;
    }

    void setPerformanceOverlayPosition(com.limelight.ui.OverlayPlacement.Corner corner) {
        game.overlayCorner = corner;
        game.prefConfig.overlayPosition = corner.key;
        if (hudConfig != null && hudConfig.customPositionEnabled) {
            hudConfig = hudConfig.withoutCustomPosition();
            DualScreen.saveSettings(game, editor -> {
                editor.putString("performance_overlay_position", corner.key);
                PerformanceHudConfig.clearCustomPosition(editor);
            });
        } else {
            DualScreen.saveSettings(game, editor -> editor.putString("performance_overlay_position", corner.key));
        }
        // Move it now; a hidden overlay is placed by the next layout once it shows.
        android.view.ViewGroup parent = (android.view.ViewGroup) game.performanceOverlayScroll.getParent();
        java.util.List<android.graphics.Rect> probe = new java.util.ArrayList<>();
        collectOverlayObstacles(probe);
        int margin = Math.round((probe.isEmpty() ? 12 : 8) * game.performanceOverlayScroll.getResources().getDisplayMetrics().density);
        com.limelight.ui.OverlayPlacement.Spot spot = com.limelight.ui.OverlayPlacement.place(
                game.performanceOverlayScroll, parent, this::collectOverlayObstacles, margin, corner);
        if (spot != null) alignOverlayText(spot);
        // The hint may have been stepped below the old spot; put it beside or under the new one.
        placeStreamMenuHint();
    }

    void attachOverlayPlacement(android.view.ViewGroup parent) {
        detachPerformanceOverlay();
        int customMargin = Math.round(10f * game.performanceOverlayScroll.getResources().getDisplayMetrics().density);
        java.util.function.BooleanSupplier customOrDragging = () ->
                (dragController != null && dragController.isDragging())
                        || (hudConfig != null && hudConfig.customPositionEnabled && game.externalPresentation == null);
        detachOverlayPlacement = com.limelight.ui.OverlayPlacement.attach(game.performanceOverlayScroll, parent,
                this::collectOverlayObstacles, () -> game.overlayCorner, this::alignOverlayText, customOrDragging);
        customPosParent = parent;
        customPosParentLayoutListener = (v, l, t, r, b, ol, ot, or, ob) -> {
            if ((r - l) == (or - ol) && (b - t) == (ob - ot)) {
                return;
            }
            applyCustomOverlayPositionIfNeeded(parent, customMargin);
        };
        parent.addOnLayoutChangeListener(customPosParentLayoutListener);
        // New statistics change the overlay's size, and its corner moves it; the hint follows both after the
        // layout that says where the overlay went, so the two never sit on each other.
        attachedOverlayScroll = game.performanceOverlayScroll;
        overlayLayoutListener = (view, left, top, right, bottom, oldLeft, oldTop, oldRight, oldBottom) -> {
            if ((right - left) != (oldRight - oldLeft) || (bottom - top) != (oldBottom - oldTop)) {
                applyCustomOverlayPositionIfNeeded(parent, customMargin);
            }
            placeStreamMenuHint();
        };
        game.performanceOverlayScroll.addOnLayoutChangeListener(overlayLayoutListener);
        reapplyCustomOverlayPosition();
    }

    /**
     * Re-applies persisted normalized free-drag HUD coordinates whenever the overlay transitions
     * back to {@link View#VISIBLE} (e.g. after toggle or exiting PiP) so orientation/fold changes
     * that occurred while hidden never leave the HUD stranded off-screen.
     */
    void reapplyCustomOverlayPosition() {
        if ((perfOverlayDirtyWhileHidden || latestRawPerf != materializedRawPerf) && isPerformanceOverlayVisible()) {
            updatePerformanceOverlay();
        }
        if (hudConfig == null || !hudConfig.customPositionEnabled || game.externalPresentation != null) {
            return;
        }
        View overlay = game.performanceOverlayScroll;
        if (overlay == null || overlay.getVisibility() != View.VISIBLE
                || !(overlay.getParent() instanceof android.view.ViewGroup parent)) {
            return;
        }
        int customMargin = Math.round(10f * overlay.getResources().getDisplayMetrics().density);
        if (applyCustomOverlayPositionIfNeeded(parent, customMargin)) {
            placeStreamMenuHint();
        }
        clearPendingCustomPosPreDraw();
        // Schedule a one-shot pre-draw pass too so newly shown overlays or pending orientation/PiP
        // layout passes clamp cleanly before the first rendered frame.
        android.view.ViewTreeObserver vto = overlay.getViewTreeObserver();
        if (vto.isAlive()) {
            android.view.ViewTreeObserver.OnPreDrawListener listener = new android.view.ViewTreeObserver.OnPreDrawListener() {
                @Override
                public boolean onPreDraw() {
                    if (pendingCustomPosPreDraw == this) {
                        pendingCustomPosPreDraw = null;
                    }
                    android.view.ViewTreeObserver current = overlay.getViewTreeObserver();
                    if (current.isAlive()) {
                        current.removeOnPreDrawListener(this);
                    }
                    if (applyCustomOverlayPositionIfNeeded(parent, customMargin)) {
                        placeStreamMenuHint();
                    }
                    return true;
                }
            };
            pendingCustomPosPreDraw = listener;
            vto.addOnPreDrawListener(listener);
        }
    }

    private void clearPendingCustomPosPreDraw() {
        if (pendingCustomPosPreDraw != null && attachedOverlayScroll != null) {
            android.view.ViewTreeObserver vto = attachedOverlayScroll.getViewTreeObserver();
            if (vto.isAlive()) {
                vto.removeOnPreDrawListener(pendingCustomPosPreDraw);
            }
        }
        pendingCustomPosPreDraw = null;
    }

    private boolean applyCustomOverlayPositionIfNeeded(android.view.ViewGroup parent, int marginPx) {
        if (hudConfig == null || !hudConfig.customPositionEnabled || game.externalPresentation != null) {
            return false;
        }
        if (dragController != null && dragController.isDragging()) {
            return false;
        }
        if (com.limelight.ui.OverlayDragController.applyNormalizedPosition(
                game.performanceOverlayScroll, parent, hudConfig.customNormX, hudConfig.customNormY, marginPx)) {
            boolean rtl = androidx.core.view.ViewCompat.getLayoutDirection(parent)
                    == androidx.core.view.ViewCompat.LAYOUT_DIRECTION_RTL;
            alignOverlayText(com.limelight.ui.OverlayDragController.alignmentSpotForNormalizedX(
                    hudConfig.customNormX, rtl));
            return true;
        }
        return false;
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
        if (!isPerformanceOverlayVisible()) {
            perfOverlayDirtyWhileHidden = true;
            return;
        }
        perfOverlayDirtyWhileHidden = false;
        materializeLatestPerf(false);
        // Micro is Compact's line without its labels: it shows, waits and is described as Compact does.
        boolean micro = PerformanceOverlay.MODE_MICRO.equals(game.overlayMode);
        boolean compact = micro || PerformanceOverlay.MODE_COMPACT.equals(game.overlayMode);
        boolean customHud = hudConfig != null && !hudConfig.isDefaultContentPresentation() && !isDebugOverlay();
        styleOverlay(micro, customHud);
        if (customHud && latestSnapshot != null) {
            HardwareMetrics fresh = SystemClock.uptimeMillis() < hardwareMetricsFreshUntil ? hardwareMetrics : null;
            boolean deviceInfo = hudConfig.style == PerformanceHudConfig.Style.STANDARD
                    && game.prefConfig != null && game.prefConfig.compactOverlayDeviceInfo;
            CharSequence formatted = hudConfig.format(game, latestSnapshot, fresh,
                    deviceInfo ? compactBatteryText() : null,
                    deviceInfo ? compactClockText() : null);
            boolean singleLineStyle = hudConfig.style == PerformanceHudConfig.Style.MINI
                    || hudConfig.style == PerformanceHudConfig.Style.STANDARD;
            if (formatted.length() == 0) {
                formatted = singleLineStyle ? "● " + game.getString(R.string.overlay_compact_waiting)
                        : game.getString(R.string.stats_waiting);
            }
            formatted = PerformanceOverlay.withLinkNotice(game, formatted, game.linkNotice);
            float sp = hudConfig.style == PerformanceHudConfig.Style.MINI ? 10f
                    : hudConfig.style == PerformanceHudConfig.Style.CLASSIC ? 11.5f
                    : singleLineStyle ? 13f : 12f;
            showOverlayText(formatted, sp, !singleLineStyle);
            CharSequence description = singleLineStyle
                    ? PerformanceOverlay.describeCompact(game, formatted, game.linkNotice) : null;
            if (!TextUtils.equals(game.performanceOverlayView.getContentDescription(), description)) {
                game.performanceOverlayView.setContentDescription(description);
            }
            return;
        }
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
        java.util.Locale locale = game.getResources().getConfiguration().locale;
        long nowUptime = SystemClock.uptimeMillis();
        if (cachedTimeFormat == null
                || !java.util.Objects.equals(locale, cachedTimeFormatLocale)
                || nowUptime - cachedTimeFormatAtMs >= 60_000L) {
            cachedTimeFormat = android.text.format.DateFormat.getTimeFormat(game);
            cachedTimeFormatLocale = locale;
            cachedTimeFormatAtMs = nowUptime;
        }
        cachedClockDate.setTime(System.currentTimeMillis());
        return cachedTimeFormat.format(cachedClockDate);
    }

    private TextView secondOverlayColumn() {
        return ((View) game.performanceOverlayView.getParent()).findViewById(R.id.performanceOverlayColumn2);
    }

    // Only Debug mode scrolls (on touchscreens): Compact, Statistics, and external HDMI output always fit on screen via OverlayFit.
    private boolean overlayCanScroll() {
        return isDebugOverlay()
                && game.externalPresentation == null
                && game.getPackageManager().hasSystemFeature(android.content.pm.PackageManager.FEATURE_TOUCHSCREEN)
                && !game.getPackageManager().hasSystemFeature(android.content.pm.PackageManager.FEATURE_LEANBACK);
    }

    private void showOverlayText(CharSequence text, float textSp, boolean mayBeLong) {
        com.limelight.ui.StatsPanel.face(!mayBeLong, styledHudStyle == PerformanceHudConfig.Style.CLASSIC,
                game.performanceOverlayView, secondOverlayColumn());
        com.limelight.ui.OverlayFit.show(game.performanceOverlayView, secondOverlayColumn(), game.performanceOverlayScroll, text,
                OverlaySizeChoice.textSp(textSp, game.prefConfig != null ? game.prefConfig.overlaySize : 0), mayBeLong, overlayCanScroll());
    }

    // The on-screen gamepad, its layout button, per-game buttons and the key toolbar stay uncovered.
    private void collectOverlayObstacles(java.util.List<Rect> out) {
        if (game.externalPresentation != null) return;
        View parent = (View) game.performanceOverlayScroll.getParent();
        if (game.onscreenControls.lowerPad() != null) {
            com.limelight.ui.OverlayPlacement.addVisible(game.onscreenControls.lowerPad(), parent, out);
        } else if (game.modernController != null && game.prefConfig.onscreenController) {
            game.modernController.collectVisibleBounds(out);
        }
        if (game.micButton != null) com.limelight.ui.OverlayPlacement.addVisible(game.micButton, parent, out);
        if (game.menuButton != null) com.limelight.ui.OverlayPlacement.addVisible(game.menuButton, parent, out);
        if (game.gameTouchControls != null) game.gameTouchControls.collectVisibleBounds(parent, out);
        if (game.keyboardInput.isKeyboardOverlayVisible()) com.limelight.ui.OverlayPlacement.addVisible(game.keyboardOverlay, parent, out);
        if (game.keyboardInput.isPcKeyboardVisible()) com.limelight.ui.OverlayPlacement.addVisible(game.pcKeyboard, parent, out);
        // The poor-connection warning sits top right: the overlay keeps out of its way.
        com.limelight.ui.OverlayPlacement.addVisible(game.notificationOverlayView, parent, out);
    }

    private CharSequence hardwarePerformanceText(boolean debug) {
        if (!debug && hudConfig != null && !hudConfig.hasMetric(PerformanceHudConfig.METRIC_HOST_HW)) {
            return statisticsPerformanceText;
        }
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
        boolean customWantsHw = hudConfig != null && !hudConfig.isDefaultContentPresentation()
                && hudConfig.hasMetric(PerformanceHudConfig.METRIC_HOST_HW);
        boolean modeWantsHw = !PerformanceOverlay.MODE_COMPACT.equals(game.overlayMode)
                && !PerformanceOverlay.MODE_MICRO.equals(game.overlayMode)
                && (hudConfig == null || hudConfig.hasMetric(PerformanceHudConfig.METRIC_HOST_HW));
        if (!game.foreground || !game.connected || game.conn == null || game.isFinishing() || game.isDestroyed() || game.isHidingOverlays ||
                !isPerformanceOverlayVisible() ||
                (!modeWantsHw && !customWantsHw)) {
            stopHardwareMetricsPolling();
            return;
        }
        if (hardwareMetricsPolling) return;
        if (perfOverlayDirtyWhileHidden) {
            updatePerformanceOverlay();
        }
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
        materializeLatestPerf(true);
        CharSequence text = hardwarePerformanceText(true);
        if (text.length() == 0) {
            game.messages.alert(R.string.overlay_empty, Toast.LENGTH_LONG);
            return;
        }
        String copied = text.toString();
        ClipboardManager clipboard = (ClipboardManager) game.getSystemService(Context.CLIPBOARD_SERVICE);
        clipboard.setPrimaryClip(ClipData.newPlainText(game.getString(R.string.overlay_copy), copied));
        boolean synced = game.clipboardSync != null && game.clipboardSync.sendText(copied);
        game.messages.alert(synced ? R.string.overlay_copied_synced : R.string.overlay_copied, Toast.LENGTH_SHORT);
    }

    /** Formats a copyable plain-text Stream & device diagnostics snapshot for Control Center and ProblemReport. */
    static String formatStreamDiagnostics(String clientVersion, int androidSdk, String deviceModel, String hardware,
                                          String engineSummary, String hostName, String hostVersion,
                                          String hostGitCommit, String hostOs, String hostGpu, String hostGpuDriver,
                                          String pictureCheck, String appName, CharSequence debugStats) {
        StringBuilder out = new StringBuilder();
        out.append("Client\n");
        out.append("  Nightjar: ").append(clientVersion).append(" (Android API ").append(androidSdk).append(")\n");
        if (deviceModel != null && !deviceModel.trim().isEmpty()) {
            out.append("  Device: ").append(deviceModel.trim());
            if (hardware != null && !hardware.trim().isEmpty()) {
                out.append(" (").append(hardware.trim()).append(')');
            }
            out.append('\n');
        }
        if (engineSummary != null && !engineSummary.trim().isEmpty()) {
            out.append("  Engine: ").append(engineSummary.trim()).append('\n');
        }
        out.append("\nHost\n");
        if (hostName != null && !hostName.trim().isEmpty()) {
            out.append("  PC: ").append(hostName.trim()).append('\n');
        }
        if (hostVersion != null && !hostVersion.trim().isEmpty()) {
            out.append("  Version: ").append(hostVersion.trim());
            if (hostGitCommit != null && !hostGitCommit.trim().isEmpty()) {
                out.append(" (").append(hostGitCommit.trim()).append(')');
            }
            out.append('\n');
        }
        if (hostOs != null && !hostOs.trim().isEmpty()) {
            out.append("  OS: ").append(hostOs.trim()).append('\n');
        }
        if (hostGpu != null && !hostGpu.trim().isEmpty()) {
            out.append("  GPU: ").append(hostGpu.trim()).append('\n');
        }
        if (hostGpuDriver != null && !hostGpuDriver.trim().isEmpty()) {
            out.append("  Driver: ").append(hostGpuDriver.trim()).append('\n');
        }
        out.append(pictureCheck).append("\nStream\n");
        if (appName != null && !appName.trim().isEmpty()) {
            out.append("  App: ").append(appName.trim()).append('\n');
        }
        if (debugStats != null && debugStats.length() > 0) {
            for (String line : debugStats.toString().split("\n")) {
                if (!line.trim().isEmpty()) {
                    out.append("  ").append(line).append('\n');
                }
            }
        }
        return out.toString();
    }

    /** How the picture's size and rates compare, for the report alone: read when it is opened. */
    private String pictureCheck() {
        if (game.decoderRenderer == null || game.renderView == null ||
                game.app == null || game.app.getRole() == NvApp.Role.INPUT_ONLY) {
            return "";
        }
        int[] launched = {game.videoOutput.launchWidth, game.videoOutput.launchHeight};
        int[] asked = {game.reconfigureRequester.width(), game.reconfigureRequester.height()};
        int fpsMillihz = game.reconfigureRequester.fpsMillihz();
        return game.decoderRenderer.pictureCheck(launched, asked,
                game.renderView.drawnSize(game.videoOutput.getVideoDisplay()),
                fpsMillihz > 0 ? fpsMillihz / 1000f : game.streamFps,
                game.currentBitrate == 0 ? game.prefConfig.bitrate : game.currentBitrate,
                game.linkNotice == null ? 0 : game.linkNotice.currentKbps);
    }

    String buildStreamDiagnosticsText() {
        materializeLatestPerf(true);
        com.limelight.nvstream.http.ComputerDetails details = game.conn != null ? game.conn.getHostDetails() : null;
        String pcUuid = details != null ? details.uuid : game.getIntent().getStringExtra(Game.EXTRA_PC_UUID);
        com.limelight.nativeapi.NativeCapabilities caps =
                com.limelight.nativeapi.NativeCapabilities.parseOptional(com.limelight.nativeapi.KnownCapabilities.of(pcUuid));
        String hostName = details != null ? details.displayName() : game.getIntent().getStringExtra(Game.EXTRA_PC_NAME);
        String hostVersion = caps != null && caps.hostVersion != null ? caps.hostVersion
                : (details != null && details.caps != null ? details.caps.hostVersion() : null);
        String appName = game.app != null ? game.app.getAppName() : game.getIntent().getStringExtra(Game.EXTRA_APP_NAME);
        String deviceModel = android.os.Build.MANUFACTURER + " " + android.os.Build.MODEL;
        return formatStreamDiagnostics(
                BuildConfig.VERSION_NAME,
                android.os.Build.VERSION.SDK_INT,
                deviceModel,
                android.os.Build.HARDWARE,
                com.limelight.nvstream.jni.StreamEngine.summary(),
                hostName,
                hostVersion,
                caps != null ? caps.hostGitCommit : null,
                caps != null ? caps.hostOs : null,
                caps != null ? caps.hostGpu : null,
                caps != null ? caps.hostGpuDriver : null,
                pictureCheck(),
                appName,
                // Kept current only while the overlay is on.
                game.prefConfig.enablePerfOverlay ? hardwarePerformanceText(true) : "");
    }

    void showStreamDiagnostics() {
        String text = buildStreamDiagnosticsText();
        com.limelight.utils.ProblemReport.setStreamDiagnostics(text);
        android.widget.ScrollView scroll = new android.widget.ScrollView(game);
        TextView view = new TextView(game);
        int pad = Math.round(16f * game.getResources().getDisplayMetrics().density);
        view.setPadding(pad, pad / 2, pad, pad / 2);
        view.setTypeface(android.graphics.Typeface.MONOSPACE);
        view.setTextSize(android.util.TypedValue.COMPLEX_UNIT_SP, 12f);
        view.setTextIsSelectable(true);
        view.setText(text);
        scroll.addView(view);
        androidx.appcompat.app.AlertDialog dialog = new com.limelight.ui.NavigationDialogBuilder(game)
                .setTitle(R.string.stream_diagnostics)
                .setView(scroll)
                .setPositiveButton(R.string.diagnostics_copy, (d, which) -> {
                    ClipboardManager clipboard = (ClipboardManager) game.getSystemService(Context.CLIPBOARD_SERVICE);
                    clipboard.setPrimaryClip(ClipData.newPlainText(game.getString(R.string.stream_diagnostics), text));
                    boolean synced = game.clipboardSync != null && game.clipboardSync.sendText(text);
                    game.messages.alert(synced ? R.string.diagnostics_copied_synced : R.string.diagnostics_copied, Toast.LENGTH_SHORT);
                })
                .setNeutralButton(R.string.report_problem, (d, which) -> com.limelight.utils.ProblemReport.show(game))
                .setNegativeButton(android.R.string.ok, null)
                .create();
        game.menuActions.showStreamDialog(dialog);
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

    // GameRecovery copies the launch intent on reconnect. A fresh launch has its own intent.
    private static final String EXTRA_PYROWAVE_TOLD = "rubylight.pyrowaveFallbackShown";

    void notePyroWaveFallback() {
        if (game.decoderRenderer == null) return;
        notePyroWaveFallback(game, game.getIntent(), game.messages,
                game.prefConfig.videoFormat == PreferenceConfiguration.FormatOption.FORCE_PYROWAVE,
                game.decoderRenderer.getActiveVideoFormat(), game.decoderRenderer.getPyroWaveDropReason(),
                game.decoderRenderer.pyroWaveHdrFailureReason());
    }

    static void notePyroWaveFallback(Context context, Intent launch, StreamMessages messages,
                                     boolean chosen, int format, int reason, int hdrFailure) {
        if (!PyroWaveFallback.fellBack(chosen, format)) return;
        String codec = PyroWaveFallback.codecName(format);
        boolean hdrFailed = (format & MoonBridge.VIDEO_FORMAT_MASK_10BIT) != 0 && hdrFailure != 0;
        String text;
        switch (PyroWaveFallback.notice(reason, hdrFailed)) {
            case PC: text = context.getString(R.string.host_pyrowave_unavailable, codec); break;
            case PC_WITHOUT_HDR: text = context.getString(R.string.stream_pyrowave_no_hdr_on_pc, codec); break;
            case FULL_CHROMA:
                text = context.getString(R.string.stream_pyrowave_full_chroma, codec, context.getString(R.string.title_packed_444));
                break;
            case DEVICE: text = context.getString(R.string.stream_pyrowave_device_unavailable, codec, context.getString(reason)); break;
            default: text = "PyroWave → " + codec;
        }
        LimeLog.warning("PyroWave was chosen, but the stream uses " + codec + ": " + text);
        if (launch.getBooleanExtra(EXTRA_PYROWAVE_TOLD, false)) {
            messages.note(text);
        } else {
            messages.follow(text, () -> launch.putExtra(EXTRA_PYROWAVE_TOLD, true));
        }
    }

    void onPerfUpdate(final String video, final String network, final String decode, final CharSequence statisticsText,
                      final CharSequence compactText, final CharSequence microText) {
        if (!game.connected || game.isFinishing() || game.isDestroyed()) {
            return;
        }
        latestRawPerf = new RawPerfSnapshot(video, network, decode, statisticsText, compactText, microText);
        boolean visible = android.os.Looper.myLooper() == android.os.Looper.getMainLooper()
                ? isPerformanceOverlayVisible()
                : perfOverlayVisible;
        if (!visible) {
            perfOverlayDirtyWhileHidden = true;
            return;
        }
        game.runOnUiThread(() -> {
            if (!game.connected || game.isFinishing() || game.isDestroyed()) {
                return;
            }
            if (!isPerformanceOverlayVisible()) {
                perfOverlayDirtyWhileHidden = true;
                return;
            }
            updatePerformanceOverlay();
        });
    }

    private void materializeLatestPerf(boolean force) {
        RawPerfSnapshot snap = latestRawPerf;
        if (snap == null || (!force && snap == materializedRawPerf)) {
            return;
        }
        String displayLine = displayRefreshOverlayLine();
        String networkText = !game.adaptation.isAdaptiveBitrateEnabled() ? snap.network : snap.network + "\n" +
                game.getString(R.string.stream_auto_bitrate_status, game.currentBitrate / 1000.0);
        if (game.adaptiveQuality != null) {
            AdaptiveQualityController.Target quality = game.adaptiveQuality.current();
            networkText += "\n" + game.getString(R.string.quality_status,
                    game.getResources().getStringArray(R.array.adaptive_quality_names)[game.adaptation.qualityMode().ordinal()],
                    quality.width, quality.height, quality.fps);
        } else if (game.qualityStatus != null) {
            networkText += "\n" + game.qualityStatus;
        }
        MicrophoneStatus micStatus = game.conn != null
                ? game.conn.getMicrophoneStatus() : MicrophoneStatus.OFF;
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
                snap.video + displayLine + (warpLine != null ? "\n" + warpLine : ""), networkText, snap.decode);
        statisticsPerformanceText = warpLine != null
                ? TextUtils.concat(snap.statisticsText, "\n", warpLine) : snap.statisticsText;
        compactPerformanceText = snap.compactText;
        microPerformanceText = snap.microText;
        materializedRawPerf = snap;
    }

    private String displayRefreshOverlayLine() {
        if (game.prefConfig == null || !game.prefConfig.vrr) return "";
        Display display = game.videoOutput != null ? game.videoOutput.getVideoDisplay() : null;
        if (display == null) return "";
        float modeRefreshRate = display.getMode().getRefreshRate();
        return "\n" + game.getString(R.string.perf_overlay_vrr, modeRefreshRate, display.getRefreshRate(),
                game.useArr ? "ARR" : game.getString(R.string.perf_overlay_vrr_max_hz));
    }
}

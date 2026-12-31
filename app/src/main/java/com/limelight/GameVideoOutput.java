/** Nightjar's stream display, video sizing and window configuration. */
package com.limelight;

import com.limelight.binding.input.touch.TouchMode;
import com.limelight.binding.video.DecoderCpuWarmup;
import com.limelight.binding.video.DisplayCapsReporter;
import com.limelight.binding.video.DisplayFrameRatePolicy;
import com.limelight.binding.video.HdrPolicy;
import com.limelight.binding.video.StreamResizePolicy;
import com.limelight.binding.video.TclTvPolicy;
import com.limelight.binding.video.UpscalingPolicy;
import com.limelight.nvstream.http.HostCapabilities;
import com.limelight.nvstream.http.NvApp;
import com.limelight.nvstream.jni.MoonBridge;
import com.limelight.preferences.HostDisplayChoice;
import com.limelight.preferences.PreferenceConfiguration;
import com.limelight.preferences.StreamRate;
import com.limelight.preferences.StreamScreen;
import com.limelight.ui.NavigationDialogBuilder;
import com.limelight.ui.PictureInPicturePolicy;
import com.limelight.ui.StreamOrientation;
import com.limelight.ui.VideoScaling;
import com.limelight.utils.HdrBrightness;
import com.limelight.utils.HdrCalibrationStore;
import android.annotation.TargetApi;
import androidx.core.view.ViewCompat;
import androidx.core.view.WindowCompat;
import android.app.PictureInPictureParams;
import android.app.PendingIntent;
import android.app.RemoteAction;
import android.content.Context;
import android.content.Intent;
import android.content.IntentFilter;
import android.content.pm.PackageManager;
import android.content.res.Configuration;
import android.graphics.Point;
import android.graphics.Rect;
import android.graphics.drawable.Icon;
import android.media.MediaFormat;
import android.os.Build;
import android.os.Handler;
import android.util.Rational;
import android.view.Display;
import android.view.Surface;
import android.view.View;
import android.view.WindowManager;
import android.widget.TextView;
import android.widget.Toast;

/** Where and how the video is shown: the output display and window shape, picture-in-picture, scaling and zoom, orientation, the stream's size and reconfiguration, refresh rate votes and switches, HDR status and the display's capabilities. */
final class GameVideoOutput {
    private final Game game;
    final GameVideoReconfigure reconfigure;
    final GameVideoRefresh refresh;
    final GameScreenChange screens;
    private DecoderCpuWarmup decoderWarmup;

    GameVideoOutput(Game game) {
        this.game = game;
        this.reconfigure = new GameVideoReconfigure(game, this);
        this.refresh = new GameVideoRefresh(game, this);
        this.screens = new GameScreenChange(game);
    }

    int launchWidth, launchHeight;
    // The start size is the space above the on-screen controls: a turn or fold scales the picture.
    boolean padLaunchSize;
    // The shape the stream would have started in without them.
    boolean fullSizeLandscape;
    // The screen's own resolution when the stream was asked for; null until then.
    String launchPanel;

    boolean orientationNoticeShown;
    private Boolean television;
    private String tclSoftwareVersion;
    // The layer or dot over the video, from keepsLayerOverVideo or the CompositorWatch; null while there is none.
    com.limelight.ui.CompositorHeartbeat compositorHeartbeat;
    boolean autoCompositorKeepalive;
    boolean autoCompositorPulse;
    boolean autoCompositorViewFallback;
    boolean surfaceControlKeepaliveTried;
    private String compositorDebugMode;
    private final Runnable endCompositorPulse = () -> {
        autoCompositorPulse = false;
        updateCompositorHeartbeat();
    };
    // UI actions that read the decoder's limits or ask for a size and met a decoder rebuild, in the
    // order they were asked for; one per key, a newer one taking the older one's place.
    final java.util.LinkedHashMap<String, Runnable> decoderActions = new java.util.LinkedHashMap<>();
    String displaySignature = "";

    // Flags ARR showing about half the rendered frames (see checkArrRate).
    final DisplayFrameRatePolicy.ArrHalfRateCheck arrHalfRate =
            new DisplayFrameRatePolicy.ArrHalfRateCheck();
    // Whether the vote above allowed only seamless switches (the content rate vote, and every vote on API 30).
    boolean appSurfaceSeamlessOnly;

    final Runnable pollRefreshSwitch = new Runnable() {
        @Override public void run() {
            if (!game.connected || game.isFinishing()) return;
            refresh.pollRefreshSwitchTick();
            game.bitrateHandler.postDelayed(this, 1000);
        }
    };
    final Runnable pollContentRateVote = new Runnable() {
        @Override public void run() {
            if (!game.connected || game.isFinishing()) return;
            refresh.voteContentRate();
            game.bitrateHandler.postDelayed(this, 1000);
        }
    };

    static final String EXTRA_OUTPUT_DISPLAY = "rubylight.outputDisplay";

    // Reports the output's HDR capabilities to Rubylight 2.2.0+ hosts. Keep luminance fixed on
    // that output: brightness changes must not reconfigure HDR on older hosts.
    void reportDisplayCaps() {
        if (!game.connected || game.displayCapsReporter == null ||
                !MoonBridge.hostSupportsControlMessage(MoonBridge.CONTROL_MESSAGE_DISPLAY_CAPS)) {
            return;
        }
        Display display = getVideoDisplay();
        boolean displayHdr = false;
        float maxNits = 0, maxAverageNits = 0, minNits = 0;
        // getHdrCapabilities() returns null on some devices (Lenovo Mirage Solo, Android 8.0).
        Display.HdrCapabilities hdrCaps = display.getHdrCapabilities();
        if (hdrCaps != null) {
            // HLG alone makes this an HDR output only while the stream is HLG: never for a PQ stream.
            displayHdr = HdrPolicy.reportsHdrOutput(hdrCaps.getSupportedHdrTypes(), game.decoderRenderer != null ?
                    game.decoderRenderer.getStreamTransfer() : MediaFormat.COLOR_TRANSFER_ST2084);
            maxNits = hdrCaps.getDesiredMaxLuminance();
            maxAverageNits = hdrCaps.getDesiredMaxAverageLuminance();
            minNits = hdrCaps.getDesiredMinLuminance();
        }
        String output = Integer.toString(display.getDisplayId());
        Display.Mode mode = display.getMode();
        // Foldable panels can share a logical display ID. Pixel geometry distinguishes them
        // without reacting to brightness, rotation, or an automatic refresh-rate change.
        output += ":" + Math.min(mode.getPhysicalWidth(), mode.getPhysicalHeight()) + "x" +
                Math.max(mode.getPhysicalWidth(), mode.getPhysicalHeight());
        HdrCalibrationStore.Volume calibrated = HdrCalibrationStore.getForCurrentDisplay(game);
        DisplayCapsReporter.Caps sent = calibrated != null
                ? game.displayCapsReporter.updateCalibrated(output, game.streamHdr && displayHdr,
                        calibrated.peakNits, calibrated.maxFallNits, calibrated.minNits())
                : game.displayCapsReporter.update(output, game.streamHdr && displayHdr,
                        maxNits, maxAverageNits, minNits, hdrSdrRatio(display));
        if (sent != null) {
            LimeLog.info("Display luminance sent to host: " + sent);
        }
    }

    // Android's HDR/SDR ratio (API 34+; the larger of the current and highest on Android 16), for
    // an output that reports no peak. NaN when there is none.
    private static float hdrSdrRatio(Display display) {
        if (Build.VERSION.SDK_INT < 34 || !display.isHdrSdrRatioAvailable()) {
            return Float.NaN;
        }
        float current = display.getHdrSdrRatio();
        float highest = Build.VERSION.SDK_INT >= 36 ? display.getHighestHdrSdrRatio() : current;
        return HdrBrightness.bestHdrSdrRatio(current, highest);
    }

    // The output's luminance for the launch query of hosts other than Rubylight (Rubylight takes
    // the DisplayCaps control message instead), as Moonlight V+ sends it. Null when unknown.
    static HdrBrightness launchLuminance(Display display) {
        float maxNits = Float.NaN, maxAverageNits = Float.NaN, minNits = Float.NaN;
        Display.HdrCapabilities hdrCaps = display.getHdrCapabilities();
        if (hdrCaps != null) {
            maxNits = hdrCaps.getDesiredMaxLuminance();
            maxAverageNits = hdrCaps.getDesiredMaxAverageLuminance();
            minNits = hdrCaps.getDesiredMinLuminance();
        }
        return HdrBrightness.fromDisplay(maxNits, minNits, maxAverageNits, hdrSdrRatio(display));
    }

    private Display getActivityDisplay() {
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.R) {
            try {
                Display d = game.getDisplay();
                if (d != null && d.isValid()) {
                    return d;
                }
            } catch (UnsupportedOperationException ignored) {
                // Activity context may not yet be associated with a display.
            }
        }
        return game.getWindowManager().getDefaultDisplay();
    }

    Display getVideoDisplay() {
        // The intent describes the next output while a reconnect is in progress. Keep
        // reporting capabilities for the surface that this activity actually renders.
        if (game.renderView != null) {
            return game.externalPresentation == null ? getActivityDisplay() :
                    game.externalPresentation.getDisplay();
        }
        int requested = game.getIntent().getIntExtra(EXTRA_OUTPUT_DISPLAY, Display.DEFAULT_DISPLAY);
        if (requested != Display.DEFAULT_DISPLAY) {
            for (Display display : ((android.hardware.display.DisplayManager)game.getSystemService(Context.DISPLAY_SERVICE))
                    .getDisplays(android.hardware.display.DisplayManager.DISPLAY_CATEGORY_PRESENTATION)) {
                if (display.getDisplayId() == requested && display.isValid()) return display;
            }
        }
        return getActivityDisplay();
    }

    android.view.Window getVideoWindow() {
        return game.externalPresentation == null ? game.getWindow() : game.externalPresentation.getWindow();
    }

    void initializeVideoOutput() {
        Display display = getVideoDisplay();
        game.renderView = game.streamView;
        if (display.getDisplayId() != getActivityDisplay().getDisplayId()) {
            com.limelight.ui.StreamPresentation presentation = null;
            try {
                presentation = new com.limelight.ui.StreamPresentation(game, display);
                game.externalPresentation = presentation;
                game.renderView = presentation.videoView();
                presentation.setOnDismissListener(ignored -> {
                    game.overlays.teardownExternalOverlay();
                    if (game.keyboardInput != null) {
                        game.keyboardInput.syncExternalDisplayKeyboardCapture(
                                game.externalPresentation != null ? game.externalPresentation.getWindow() : null, false);
                    }
                    if (!game.isFinishing() && !game.isDestroyed() && !game.outputSwitchPending) returnVideoToDevice();
                });
                presentation.show();
                if (game.keyboardInput != null) {
                    game.keyboardInput.syncExternalDisplayKeyboardCapture(presentation.getWindow(), true);
                }
                game.prefConfig.touchscreenTrackpad = true;
                // The phone is the touchpad; a pointer drawn on it would not match the external screen.
                if (game.prefConfig.touchMode != TouchMode.OFF && game.prefConfig.touchMode != TouchMode.TOUCHPAD) {
                    game.prefConfig.touchMode = TouchMode.TRACKPAD;
                }
                game.nativeTouchEnabled = false;
                TextView hint = game.findViewById(R.id.inputOnlyStatus);
                hint.setText(R.string.desktop_touchpad_help); hint.setVisibility(View.VISIBLE);
                // Device orientation and window changes must not resize the external video.
                if (game.nativeResolutionStream && !game.prefConfig.followScreen(display)) {
                    Point size = new Point(); display.getRealSize(size);
                    if (size.x > 0 && size.y > 0) { game.prefConfig.width = size.x; game.prefConfig.height = size.y; }
                }
                game.nativeResolutionStream = false;
                updateDisplayRefreshConfig(display);
                // External display uses its own presentation window; keep the phone window default.
                updateHdrWindowColorMode();
                return;
            } catch (WindowManager.InvalidDisplayException | SecurityException | IllegalArgumentException e) {
                if (presentation != null) {
                    presentation.setOnDismissListener(null);
                    presentation.dismiss();
                }
                game.externalPresentation = null; game.renderView = game.streamView;
                game.getIntent().removeExtra(EXTRA_OUTPUT_DISPLAY);
                changeOutputScreen(game.getIntent(), null);
                game.messages.alert(R.string.desktop_display_unavailable, Toast.LENGTH_LONG);
            }
        }
        game.getIntent().removeExtra(EXTRA_OUTPUT_DISPLAY);
        // A hot-unplug can happen between reading preferences and creating the
        // presentation. Do not retain the missing monitor's VRR/FPS launch values.
        updateDisplayRefreshConfig(getVideoDisplay());
        game.streamView.initializeSurface();
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.UPSIDE_DOWN_CAKE && !(game instanceof GameSplitSide)
                && !DualScreen.isSecond(game.getIntent())) {
            // Keep the actual decoder target while the attached window is briefly invisible.
            game.streamView.getSurfaceView().setSurfaceLifecycle(
                    android.view.SurfaceView.SURFACE_LIFECYCLE_FOLLOWS_ATTACHMENT);
        }
    }

    void updateDisplayRefreshConfig(Display display) {
        StreamRate rate = StreamRate.apply(game.prefConfig, display, game.requestedFrameRate);
        game.panelMaxRefreshRate = rate.panelMaxHz;
        game.useArr = rate.adaptive;
        game.vrrRefreshRate = rate.vrrHz;
        game.fpsFollowsDisplay = DisplayFrameRatePolicy.fpsFollowsDisplay(game.prefConfig.vrr,
                game.prefConfig.fps, DisplayFrameRatePolicy.maxRefreshRate(display));
    }

    /** A change of video output keeps the network but selects a profile for the new screen. */
    void changeOutputScreen(Intent intent, Display display) {
        intent.removeExtra(Game.EXTRA_STREAM_PROFILE);
        StreamScreen.putForOutputDisplay(game, display, intent);
    }

    void returnVideoToDevice() {
        game.overlays.teardownExternalOverlay();
        if (game.outputSwitchPending || game.isFinishing() || game.isDestroyed()) return;
        game.outputSwitchPending = true;
        game.getIntent().removeExtra(EXTRA_OUTPUT_DISPLAY);
        changeOutputScreen(game.getIntent(), null);
        if (game.foreground && game.conn != null) game.streamRecovery.reconnectStream();
        else {
            game.streamRecovery.rememberStreamForResume(true);
            if (game.stoppedStreamResumeIntent != null) {
                game.stoppedStreamResumeIntent.removeExtra(EXTRA_OUTPUT_DISPLAY);
                changeOutputScreen(game.stoppedStreamResumeIntent, null);
                game.displayedFailureDialog = true;
                game.streamConnection.stopConnection();
            } else game.finish();
        }
    }

    void showDesktopZoomMenu() {
        boolean enabled = game.desktopGestures.enabled();
        boolean zoomed = game.desktopGestures.viewport().isTransformed();
        if (!enabled && !zoomed) {
            toggleDesktopZoom();
            return;
        }
        CharSequence[] choices = {
                game.getString(enabled ? R.string.desktop_zoom_disable : R.string.desktop_zoom_enable),
                game.getString(R.string.desktop_zoom_reset),
        };
        game.menuActions.showStreamDialog(new NavigationDialogBuilder(game)
                .setTitle(R.string.stream_tile_zoom)
                .setItems(choices, (dialog, which) -> {
                    dialog.dismiss();
                    if (which == 0) {
                        toggleDesktopZoom();
                    } else {
                        game.desktopGestures.reset();
                        if (game.trackpadPointer != null) game.trackpadPointer.syncCursor();
                    }
                })
                .setNegativeButton(android.R.string.cancel, null)
                .create());
    }

    void toggleDesktopZoom() {
        game.desktopGestures.setEnabled(!game.desktopGestures.enabled());
        if (game.trackpadPointer != null) game.trackpadPointer.syncCursor();
        if (game.desktopGestures.enabled()) game.messages.alert(R.string.desktop_zoom_help, Toast.LENGTH_LONG);
    }

    boolean hasPresentationDisplays() {
        return presentationDisplays().length > 0;
    }

    // Some devices also advertise the active rear touch surface as a video destination.
    private Display[] presentationDisplays() {
        Display[] displays = ((android.hardware.display.DisplayManager) game.getSystemService(Context.DISPLAY_SERVICE))
                .getDisplays(android.hardware.display.DisplayManager.DISPLAY_CATEGORY_PRESENTATION);
        if (game.coverControls == null || displays.length == 0) return displays;
        return java.util.Arrays.stream(displays).filter(d -> !game.coverControls.owns(d)).toArray(Display[]::new);
    }

    // An external display appearing mid-stream. Registered next to Game's input display
    // listener (whose onDisplayAdded is empty): if the added display is the output the user
    // already chose (the intent extra a reconnect carries) and the video is not on an external
    // display yet, switch to it the same way the output dialog does, by reconnecting.
    private final android.hardware.display.DisplayManager.DisplayListener externalDisplayListener =
            new android.hardware.display.DisplayManager.DisplayListener() {
                @Override public void onDisplayAdded(int displayId) {
                    onExternalDisplayAdded(displayId);
                }
                @Override public void onDisplayRemoved(int displayId) {}
                @Override public void onDisplayChanged(int displayId) {}
            };
    private boolean externalDisplayListenerRegistered;

    void registerExternalDisplayListener() {
        if (externalDisplayListenerRegistered) return;
        ((android.hardware.display.DisplayManager) game.getSystemService(Context.DISPLAY_SERVICE))
                .registerDisplayListener(externalDisplayListener, game.bitrateHandler);
        externalDisplayListenerRegistered = true;
    }

    void unregisterExternalDisplayListener() {
        if (!externalDisplayListenerRegistered) return;
        ((android.hardware.display.DisplayManager) game.getSystemService(Context.DISPLAY_SERVICE))
                .unregisterDisplayListener(externalDisplayListener);
        externalDisplayListenerRegistered = false;
    }

    private void onExternalDisplayAdded(int displayId) {
        if (game.externalPresentation != null || game.outputSwitchPending || game.isFinishing()
                || game.isDestroyed()) return;
        int requested = game.getIntent().getIntExtra(EXTRA_OUTPUT_DISPLAY, Display.DEFAULT_DISPLAY);
        if (displayId != requested) return;
        android.hardware.display.DisplayManager manager =
                (android.hardware.display.DisplayManager) game.getSystemService(Context.DISPLAY_SERVICE);
        android.view.Display display = manager.getDisplay(displayId);
        if (display == null || !display.isValid() || (game.coverControls != null && game.coverControls.owns(display))
                || (display.getFlags() & Display.FLAG_PRESENTATION) == 0) return;
        LimeLog.info("External display " + displayId + " appeared: switching the stream's output to it");
        game.outputSwitchPending = true;
        changeOutputScreen(game.getIntent(), display);
        game.streamRecovery.reconnectStream();
    }

    // The view changes its scaling at once. An upscaler or PyroWave sets its own output rectangle
    // when the stream starts, so for those the choice waits for the next stream.
    boolean canScaleLive() {
        return game.externalPresentation == null && game.decoderRenderer != null &&
                game.prefConfig.upscalingMode == UpscalingPolicy.Mode.OFF &&
                (game.decoderRenderer.getActiveVideoFormat() & MoonBridge.VIDEO_FORMAT_MASK_PYROWAVE) == 0;
    }

    void showVideoScalingDialog() {
        if (!canScaleLive()) return;
        game.menuActions.showStreamDialog(new NavigationDialogBuilder(game).setTitle(R.string.video_scaling_title)
                .setSingleChoiceItems(R.array.video_scaling_modes, game.prefConfig.videoScaling, (dialog, which) -> {
                    dialog.dismiss();
                    setVideoScaling(which);
                }).setNegativeButton(android.R.string.cancel, null).create());
    }

    private void setVideoScaling(int mode) {
        if (mode == game.prefConfig.videoScaling || !canScaleLive()) return;
        game.prefConfig.setVideoScaling(mode);
        DualScreen.saveSettings(game, editor -> VideoScaling.save(editor, mode));
        applyVideoScaling();
        // The new scaling mode can change which edges the picture uses.
        configureStreamWindow();
        updatePipAutoEnter();
    }

    /** Sizes the video view for the scaling mode; picture-in-picture always shows the whole stream. */
    void applyVideoScaling() {
        if (game.renderView == null || game.prefConfig == null) return;
        int mode = game.prefConfig.videoScaling;
        if (game.renderView == game.streamView && Build.VERSION.SDK_INT >= Build.VERSION_CODES.O && game.isInPictureInPictureMode()) {
            mode = VideoScaling.forPictureInPicture(mode);
        }
        game.renderView.setVideoScaling(mode, game.prefConfig.videoAlignment, game.prefConfig.width, game.prefConfig.height);
    }

    boolean canEnterPictureInPicture() {
        return Build.VERSION.SDK_INT >= Build.VERSION_CODES.O && game.prefConfig != null &&
                game.prefConfig.enablePip && game.externalPresentation == null &&
                game.app != null && game.app.getRole() != NvApp.Role.INPUT_ONLY &&
                game.getPackageManager().hasSystemFeature(PackageManager.FEATURE_PICTURE_IN_PICTURE);
    }

    void startDecoderWarmup() {
        stopDecoderWarmup();
        if (game.prefConfig != null && !"off".equals(game.prefConfig.decoderCpuWarmup)
                && game.app != null && game.app.getRole() != NvApp.Role.INPUT_ONLY) {
            decoderWarmup = new DecoderCpuWarmup(game, game.prefConfig.decoderCpuWarmup);
        }
    }

    void stopDecoderWarmup() {
        if (decoderWarmup != null) {
            decoderWarmup.close();
            decoderWarmup = null;
        }
    }

    void pauseDecoderWarmup() {
        if (decoderWarmup != null) decoderWarmup.setActive(false);
    }

    void updatePlaybackState() {
        if (android.os.Looper.myLooper() != android.os.Looper.getMainLooper()) {
            game.runOnUiThread(this::updatePlaybackState);
            return;
        }
        game.overlays.updateDisplayedIntervals();
        if (decoderWarmup != null) {
            decoderWarmup.setActive(game.connected && game.foreground && game.surfaceCreated
                    && !game.isInPictureInPictureMode() && !game.isFinishing() && !game.isDestroyed()
                    && game.isScreenInteractive() && !game.isKeyguardLocked());
        }
        updateCompositorHeartbeat();
        // Paused, in front again, or in and out of picture-in-picture.
        screens.look();
    }

    /**
     * Starts, moves or ends the layer over the video: kept for the whole stream on the TVs of
     * {@link #keepsLayerOverVideo}, from before the connection starts, because the first pictures show before
     * the stream counts as connected; elsewhere while the CompositorWatch asks for it. It sits in the window that
     * holds the video (an external display's while the video is there). Paused, in picture-in-picture, input only
     * or after the stream it is gone.
     */
    void updateCompositorHeartbeat() {
        if (android.os.Looper.myLooper() != android.os.Looper.getMainLooper()) {
            game.runOnUiThread(this::updateCompositorHeartbeat);
            return;
        }
        android.view.ViewParent parent = game.renderView == null ? null : game.renderView.getParent();
        android.view.ViewGroup holder = parent instanceof android.view.ViewGroup ? (android.view.ViewGroup) parent : null;
        android.view.SurfaceView surfaceView = game.renderView == null ? null : game.renderView.getSurfaceView();
        boolean activeWindow = game.foreground && !game.isInPictureInPictureMode()
                && (surfaceView == null || game.surfaceCreated);
        if (!activeWindow && game.decoderRenderer != null) {
            game.decoderRenderer.resetCompositorWatchWindow();
            if (!game.decoderRenderer.isCompositorKeepaliveLockedOn()) {
                autoCompositorKeepalive = false;
                autoCompositorPulse = false;
                autoCompositorViewFallback = false;
                surfaceControlKeepaliveTried = false;
                game.bitrateHandler.removeCallbacks(endCompositorPulse);
            }
        }
        String debugMode = compositorDebugMode();
        boolean debugOff = "off".equals(debugMode);
        boolean debugSc1 = "sc1".equals(debugMode);
        boolean debugSc10 = "sc10".equals(debugMode);
        boolean debugView10 = "view10".equals(debugMode);
        boolean debugForced = debugSc1 || debugSc10 || debugView10;
        boolean steady = keepsLayerOverVideo();
        boolean keepalive = !debugOff && (debugForced || steady || autoCompositorKeepalive || autoCompositorPulse);
        boolean preferView = debugView10 || (!debugForced && !steady && autoCompositorViewFallback);
        long intervalMs = debugSc10
                ? com.limelight.ui.CompositorHeartbeat.INTERVAL_MS
                : com.limelight.ui.CompositorHeartbeat.STREAM_INTERVAL_MS;
        boolean show = holder != null && keepalive && refresh.refreshHeartbeat == null
                && (game.connected || steady && game.connecting) && activeWindow && !game.isDestroyed()
                && (game.app == null || game.app.getRole() != NvApp.Role.INPUT_ONLY);
        if (compositorHeartbeat != null
                && (!show || !compositorHeartbeat.matchesStreamTarget(holder, surfaceView, preferView, intervalMs))) {
            compositorHeartbeat.stop();
            compositorHeartbeat = null;
        }
        if (show && compositorHeartbeat == null) {
            compositorHeartbeat = preferView
                    ? com.limelight.ui.CompositorHeartbeat.forManualStream(holder)
                    : com.limelight.ui.CompositorHeartbeat.forStream(holder, surfaceView, intervalMs);
            compositorHeartbeat.start();
            String trigger = debugForced
                    ? "debug:" + debugMode
                    : steady
                    ? "tv:steady"
                    : autoCompositorViewFallback
                    ? "auto:view_fallback"
                    : autoCompositorKeepalive
                    ? "auto:keep_on"
                    : "auto:pulse";
            LimeLog.info("Compositor keepalive active: layer=" + compositorHeartbeat.describe()
                    + ", trigger=" + trigger);
        }
        if (steady && compositorHeartbeat != null) {
            compositorHeartbeat.keepOnScreen();
        }
        if (show && !debugForced && autoCompositorKeepalive && !preferView && compositorHeartbeat != null) {
            surfaceControlKeepaliveTried = true;
        }
        if (refresh.refreshHeartbeat != null && !refresh.canKeepRefreshHeartbeat()) {
            refresh.stopRefreshHeartbeat();
        }
    }

    /**
     * TVs with MediaTek's own display software keep the transparent layer from the stream's start to its end: those
     * whose hardware says {@code mt5896}, such as TCL's C6K, and newer ones that say {@code mtktv}, from several
     * makers (nightjar#379). While the video is the only layer the display driver can queue empty overlay frames; the
     * next new layer, whatever it is, waits until that queue is worked off, and the picture stands still with it. So
     * this layer must not be a late one. TCL's versions with MediaTek's fix are known (T653T01 V655, T653T02 V339):
     * those keep the watch. An unreadable or unrecognised version keeps the layer, as does every other maker's.
     *
     * <p>Any second layer can cost these TVs up to a refresh of delay, so MediaTek's other TV chips (mt58.., mt9...)
     * wait until the watch finds that they need it. Its sticks and boxes (mt8...), phones and tablets (mt6...) are
     * no such TVs.
     */
    boolean keepsLayerOverVideo() {
        boolean mediaTek = "mt5896".equalsIgnoreCase(Build.HARDWARE) || "mtktv".equalsIgnoreCase(Build.HARDWARE);
        if (!mediaTek || !isTelevision() || !"auto".equals(compositorDebugMode())) return false;
        if (!"TCL".equalsIgnoreCase(Build.MANUFACTURER)) return true;
        if (tclSoftwareVersion == null) tclSoftwareVersion = TclTvPolicy.readSoftwareVersion();
        return TclTvPolicy.keepsCompositorLayer(tclSoftwareVersion);
    }

    /** The stream report's line about that layer, empty on every other device. */
    String steadyLayerSummary() {
        if (!keepsLayerOverVideo()) return "";
        return "TV display: " + (compositorHeartbeat == null ? "no layer over the video right now"
                : "layer over the video for the whole stream, " + compositorHeartbeat.describe())
                + " (" + Build.MANUFACTURER + " " + Build.HARDWARE.toUpperCase(java.util.Locale.ROOT) + ")";
    }

    /**
     * Resolves {@code debug.nightjar.compositor} once per stream activity for A/B sweeps:
     * {@code auto} (default), {@code off}, {@code sc1} (1000 ms SurfaceControl), {@code sc10}
     * (100 ms SurfaceControl), or {@code view10} (100 ms opaque 1 dp View).
     */
    String compositorDebugMode() {
        if (compositorDebugMode == null) {
            String raw = com.limelight.binding.video.MediaCodecHelper.debugProperty("compositor");
            if ("off".equals(raw) || "sc1".equals(raw) || "sc10".equals(raw) || "view10".equals(raw)) {
                compositorDebugMode = raw;
                LimeLog.info("debug.nightjar.compositor=" + raw + " (override active)");
            } else {
                compositorDebugMode = "auto";
            }
        }
        return compositorDebugMode;
    }

    void pulseCompositorKeepalive(long durationMs) {
        if (android.os.Looper.myLooper() != android.os.Looper.getMainLooper()) {
            game.runOnUiThread(() -> pulseCompositorKeepalive(durationMs));
            return;
        }
        autoCompositorPulse = true;
        game.bitrateHandler.removeCallbacks(endCompositorPulse);
        game.bitrateHandler.postDelayed(endCompositorPulse, durationMs);
        updateCompositorHeartbeat();
    }

    void setAutoCompositorKeepalive(boolean active) {
        if (android.os.Looper.myLooper() != android.os.Looper.getMainLooper()) {
            game.runOnUiThread(() -> setAutoCompositorKeepalive(active));
            return;
        }
        if (autoCompositorKeepalive && compositorHeartbeat != null && !autoCompositorViewFallback) {
            surfaceControlKeepaliveTried = true;
        }
        // If the 1000 ms stream keepalive already ran and CompositorWatch stopped and retries,
        // escalate to the 100 ms opaque 1 dp View keepalive (VIEW_BLACK, Nightjar #219).
        boolean nextFallback = active && surfaceControlKeepaliveTried;
        if (autoCompositorKeepalive == active && autoCompositorViewFallback == nextFallback) {
            return;
        }
        autoCompositorKeepalive = active;
        autoCompositorViewFallback = nextFallback;
        updateCompositorHeartbeat();
    }

    void clearAutoCompositorKeepalive() {
        if (android.os.Looper.myLooper() != android.os.Looper.getMainLooper()) {
            game.runOnUiThread(this::clearAutoCompositorKeepalive);
            return;
        }
        autoCompositorKeepalive = false;
        autoCompositorPulse = false;
        autoCompositorViewFallback = false;
        surfaceControlKeepaliveTried = false;
        game.bitrateHandler.removeCallbacks(endCompositorPulse);
        updateCompositorHeartbeat();
    }

    void enterPictureInPictureNow() {
        if (Build.VERSION.SDK_INT < Build.VERSION_CODES.O || !canEnterPictureInPicture() || !game.connected) return;
        try {
            game.enterPictureInPictureMode(getPictureInPictureParams(false));
        } catch (IllegalStateException | IllegalArgumentException e) {
            LimeLog.warning("Picture-in-picture unavailable");
        }
    }

    void showVideoOutputDialog() {
        Display[] displays = presentationDisplays();
        String[] labels = new String[displays.length + 1]; labels[0] = game.getString(R.string.desktop_output_device);
        for (int i = 0; i < displays.length; i++) labels[i + 1] = displays[i].getName();
        game.menuActions.showStreamDialog(new NavigationDialogBuilder(game).setTitle(R.string.desktop_output)
                .setItems(labels, (dialog, which) -> {
                    int id = which == 0 ? Display.DEFAULT_DISPLAY : displays[which - 1].getDisplayId();
                    if (id == game.getIntent().getIntExtra(EXTRA_OUTPUT_DISPLAY, Display.DEFAULT_DISPLAY)) return;
                    Display chosen = which == 0 ? null : displays[which - 1];
                    game.streamMenuAction = () -> {
                        game.outputSwitchPending = true;
                        game.getIntent().putExtra(EXTRA_OUTPUT_DISPLAY, id);
                        changeOutputScreen(game.getIntent(), chosen);
                        game.streamRecovery.reconnectStream();
                    };
                }).setNegativeButton(android.R.string.cancel, null).create());
        if (displays.length == 0) game.messages.alert(R.string.desktop_display_unavailable, Toast.LENGTH_LONG);
    }

    void setPreferredOrientationForCurrentDisplay() {
        // The TV owns the orientation of both panes. Android 8 also rejects a lock on a translucent activity.
        if (game instanceof GameSplitSide && ((GameSplitSide) game).tvWindows) return;
        boolean freeWindow = game.getIntent().getIntExtra(EXTRA_OUTPUT_DISPLAY, Display.DEFAULT_DISPLAY) != Display.DEFAULT_DISPLAY ||
                game.isInMultiWindowMode();
        boolean largeScreen = game.getResources().getConfiguration().smallestScreenWidthDp >= 600 ||
                game.getPackageManager().hasSystemFeature("android.hardware.type.pc");
        boolean squarish = !freeWindow && !largeScreen &&
                PreferenceConfiguration.isSquarishScreen(getActivityDisplay());
        PreferenceConfiguration config = game.prefConfig != null ? game.prefConfig : new PreferenceConfiguration();
        game.setRequestedOrientation(game.safeArea.requested(StreamOrientation.requested(game.streamOrientation, freeWindow, largeScreen, squarish,
                config.onscreenController, game.keepsRequestedShape, config.width, config.height), freeWindow));
    }

    // A host that draws the stream on its virtual display starts it in the shape the Orientation
    // setting gives the window; any other host keeps the size and the video is scaled into it.
    void startInWindowShape(HostCapabilities caps, boolean mediaStream) {
        HostDisplayChoice display = game.prefConfig.hostDisplay == null || !caps.has(HostCapabilities.Feature.HOST_DISPLAY_MODES) ?
                HostDisplayChoice.HOST_DEFAULT : game.prefConfig.hostDisplay.forRole(game.app.getRole());
        // Half of a shared screen has its shape from split screen, not from the Orientation setting.
        game.hostShapesStream = mediaStream && !SplitScreen.sharesScreen(game.getIntent()) && game.externalPresentation == null && game.app.getRole() == NvApp.Role.STREAM &&
                caps.has(HostCapabilities.Feature.VIRTUAL_DISPLAY) && display.requestsVirtualDisplay(
                        game.prefConfig.virtualDisplay || caps.virtualDisplayDefault());
        game.streamOrientation = StreamOrientation.forStream(game.streamOrientation, game.hostShapesStream,
                game.prefConfig.resolutionFollowsScreen && !game.prefConfig.dualScreen && !game.inWindow(),
                game.getResources().getConfiguration().smallestScreenWidthDp >= 600,
                Build.VERSION.SDK_INT >= Build.VERSION_CODES.R &&
                        game.getPackageManager().hasSystemFeature(PackageManager.FEATURE_SENSOR_HINGE_ANGLE));
        boolean windowPortrait = game.getResources().getConfiguration().orientation == Configuration.ORIENTATION_PORTRAIT;
        int[] size = StreamOrientation.launchSize(game.streamOrientation, game.hostShapesStream, windowPortrait,
                game.prefConfig.width, game.prefConfig.height);
        if (size[0] != game.prefConfig.width || size[1] != game.prefConfig.height) {
            LimeLog.info("Orientation " + StreamOrientation.value(game.streamOrientation) + ": stream request turned to " +
                    size[0] + "x" + size[1]);
            game.prefConfig.width = size[0];
            game.prefConfig.height = size[1];
        }
        int[] abovePad = mediaStream ? game.onscreenControls.launchSize() : null;
        padLaunchSize = abovePad != null;
        reconfigure.controlsBelow = padLaunchSize;
        if (padLaunchSize) {
            fullSizeLandscape = game.prefConfig.width >= game.prefConfig.height;
            game.prefConfig.width = abovePad[0];
            game.prefConfig.height = abovePad[1];
            LimeLog.info("Controls below the picture: stream request " + abovePad[0] + "x" + abovePad[1]);
        }
        launchWidth = game.prefConfig.width;
        launchHeight = game.prefConfig.height;
        launchPanel = PreferenceConfiguration.nativeResolution(game);
    }

    // What the decoder's maximum covers from the start (see StreamResizePolicy.coveringSize), after
    // startInWindowShape: the turned launch size with Rotate on a host that shapes the stream, and
    // on a foldable (hinge sensor) streaming its own resolution, its panels (coveringPanels).
    int[] coveringStreamSize() {
        boolean turns = StreamOrientation.followsRotation(game.streamOrientation, game.hostShapesStream);
        int[][] panels = null;
        if (game.nativeResolutionStream && game.externalPresentation == null && Build.VERSION.SDK_INT >= Build.VERSION_CODES.R &&
                game.getPackageManager().hasSystemFeature(PackageManager.FEATURE_SENSOR_HINGE_ANGLE)) {
            panels = foldPanels(getVideoDisplay());
        }
        return StreamResizePolicy.coveringSize(launchWidth, launchHeight, turns, panels);
    }

    // A foldable's (hinge sensor) panels' own sizes, the panel not in use included; null elsewhere.
    int[][] foldPanelSizes() {
        if (Build.VERSION.SDK_INT < Build.VERSION_CODES.R ||
                !game.getPackageManager().hasSystemFeature(PackageManager.FEATURE_SENSOR_HINGE_ANGLE)) {
            return null;
        }
        return PreferenceConfiguration.panelSizes(foldPanels(getActivityDisplay()));
    }

    // The panel sizes a fold or unfold may move the stream to: the video display's modes and, from
    // Android 16 QPR2, every built-in display's, the panel not in use included.
    @androidx.annotation.RequiresApi(Build.VERSION_CODES.R)
    int[][] foldPanels(Display video) {
        java.util.Map<Integer, Display> byId = new java.util.LinkedHashMap<>();
        java.util.Set<Integer> builtInIds = new java.util.HashSet<>();
        byId.put(video.getDisplayId(), video);
        android.hardware.display.DisplayManager manager =
                (android.hardware.display.DisplayManager) game.getSystemService(Context.DISPLAY_SERVICE);
        if (manager != null) {
            for (Display display : manager.getDisplays()) byId.putIfAbsent(display.getDisplayId(), display);
            if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.BAKLAVA &&
                    Build.VERSION.SDK_INT_FULL >= Build.VERSION_CODES_FULL.BAKLAVA_1) {
                for (Display display : manager.getDisplays(android.hardware.display.DisplayManager.DISPLAY_CATEGORY_BUILT_IN_DISPLAYS)) {
                    builtInIds.add(display.getDisplayId());
                    byId.putIfAbsent(display.getDisplayId(), display);
                }
            }
        }
        java.util.List<Display> displays = new java.util.ArrayList<>(byId.values());
        int[] ids = new int[displays.size()];
        boolean[] builtIn = new boolean[ids.length];
        int[][][] modes = new int[ids.length][][];
        StringBuilder seen = new StringBuilder();
        for (int i = 0; i < ids.length; i++) {
            Display display = displays.get(i);
            ids[i] = display.getDisplayId();
            builtIn[i] = builtInIds.contains(ids[i]);
            Display.Mode[] supported = display.getSupportedModes();
            java.util.Set<String> sizes = new java.util.LinkedHashSet<>();
            modes[i] = new int[supported.length][];
            for (int m = 0; m < supported.length; m++) {
                modes[i][m] = new int[] {supported[m].getPhysicalWidth(), supported[m].getPhysicalHeight()};
                sizes.add(modes[i][m][0] + "x" + modes[i][m][1]);
            }
            seen.append(i == 0 ? "" : ", ").append("display ").append(ids[i]).append(builtIn[i] ? " built in " : " ")
                    .append(sizes);
        }
        LimeLog.info("Fold panels from " + seen);
        return StreamResizePolicy.coveringPanels(video.getDisplayId(), ids, builtIn, modes);
    }

    @TargetApi(Build.VERSION_CODES.O)
    PictureInPictureParams getPictureInPictureParams(boolean autoEnter) {
        int[] ratio = PictureInPicturePolicy.aspectRatio(game.prefConfig.width, game.prefConfig.height);
        Rect source = new Rect();
        game.streamView.getGlobalVisibleRect(source);
        PictureInPictureParams.Builder builder =
                new PictureInPictureParams.Builder()
                        .setAspectRatio(new Rational(ratio[0], ratio[1]))
                        .setSourceRectHint(source);

        if (game.pipDisconnectIntent == null) {
            String action = game.getPackageName() + ".PIP_DISCONNECT." + java.util.UUID.randomUUID();
            androidx.core.content.ContextCompat.registerReceiver(game, game.pipReceiver, new IntentFilter(action),
                    androidx.core.content.ContextCompat.RECEIVER_NOT_EXPORTED);
            game.pipDisconnectIntent = PendingIntent.getBroadcast(game, 0,
                    new Intent(action).setPackage(game.getPackageName()), PendingIntent.FLAG_IMMUTABLE);
        }
        RemoteAction disconnect = new RemoteAction(Icon.createWithResource(game, R.drawable.ic_close),
                game.getString(R.string.stream_disconnect), game.getString(R.string.pip_disconnect_description), game.pipDisconnectIntent);
        disconnect.setEnabled(game.connected && game.app.getRole() != NvApp.Role.INPUT_ONLY);
        builder.setActions(java.util.Collections.singletonList(disconnect));

        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.S) {
            builder.setAutoEnterEnabled(autoEnter);
            builder.setSeamlessResizeEnabled(true);
        }

        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU) {
            if (game.appName != null) {
                builder.setTitle(game.appName);
                if (game.pcName != null) {
                    builder.setSubtitle(game.pcName);
                }
            }
            else if (game.pcName != null) {
                builder.setTitle(game.pcName);
            }
        }

        return builder.build();
    }

    void updatePipAutoEnter() {
        if (game.prefConfig == null || !game.prefConfig.enablePip || game.isFinishing() || game.isDestroyed() ||
                !game.getPackageManager().hasSystemFeature(PackageManager.FEATURE_PICTURE_IN_PICTURE)) {
            return;
        }

        boolean autoEnter = game.externalPresentation == null && PictureInPicturePolicy.shouldAutoEnter(game.connected, game.app.getRole(), game.suppressPipRefCount,
                game.isInMultiWindowMode());

        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.S) {
            try {
                game.setPictureInPictureParams(getPictureInPictureParams(autoEnter));
            } catch (IllegalStateException | IllegalArgumentException e) {
                LimeLog.warning("Picture-in-picture unavailable");
            }
        }
        else {
            game.autoEnterPip = autoEnter;
        }
    }

    private boolean shouldIgnoreInsetsForResolution(int width, int height) {
        Display display = getActivityDisplay();
        for (Display.Mode candidate : display.getSupportedModes()) {
            // Ignore insets if this is an exact match for the display resolution
            if ((width == candidate.getPhysicalWidth() && height == candidate.getPhysicalHeight()) ||
                    (height == candidate.getPhysicalWidth() && width == candidate.getPhysicalHeight())) {
                return true;
            }
        }

        // The panel as the window manager reports it right now, for devices whose mode list
        // describes a different (or scaled) size than the screen the stream fills.
        android.graphics.Point real = new android.graphics.Point();
        getActivityDisplay().getRealSize(real);
        if ((width == real.x && height == real.y) || (width == real.y && height == real.x)) {
            return true;
        }
        // A stream in the panel's own shape at another size (a scaled native size, or a PC profile's
        // "match screen" size) is drawn for the whole panel too: keeping the cutout clear would only
        // shrink it and leave a strip. The cutout-safe Native entry is narrower by the cutout and
        // keeps its strip.
        return PreferenceConfiguration.hasPanelShape(game, width, height, PANEL_SHAPE_TOLERANCE);
    }

    // Rounding a scaled panel size to even pixels moves its shape by well under this; leaving out a
    // camera cutout (54 px of a Fold's 2184, 80 px of a phone's 2400) moves it by 2-3%.
    private static final double PANEL_SHAPE_TOLERANCE = 0.005;

    boolean isWindowedStream() {
        // A split screen side reports multi-window mode, but it is half of a full-screen task: a stream
        // like any other, with the system bars hidden.
        if (SplitScreen.isSide(game.getIntent())) return false;
        return game.isInMultiWindowMode() && !game.windowCoversDisplay();
    }

    /** A free-form or pop-up window maximised to the whole display reports multi-window mode too. */
    boolean windowCoversDisplay() {
        androidx.window.layout.WindowMetricsCalculator calculator =
                androidx.window.layout.WindowMetricsCalculator.getOrCreate();
        return calculator.computeCurrentWindowMetrics(game).getBounds()
                .equals(calculator.computeMaximumWindowMetrics(game).getBounds());
    }

    /** These streams use the whole panel on every edge, whatever the position of the cutout. */
    boolean usesFullDisplayForVideo() {
        return game.prefConfig != null && !VideoScaling.keepsCornersClear(game.prefConfig.videoScaling) && (VideoScaling.coversArea(game.prefConfig.videoScaling) ||
                game.prefConfig.resolutionFollowsScreen || shouldIgnoreInsetsForResolution(game.prefConfig.width, game.prefConfig.height));
    }

    /** Compare aspect ratios before reserving any strip beside the camera. */
    boolean fitsFullWidth(int width, int height) {
        PreferenceConfiguration video = game.prefConfig;
        return video != null && video.videoScaling == VideoScaling.FIT && video.height > 0 &&
                width > 0 && height > 0 && (long) video.width * height >= (long) video.height * width;
    }

    void configureStreamWindow() {
        // Let AdaptiveLayout own the safe area. Combining framework cutout avoidance with
        // root padding cropped the video twice on older Android versions, and DEFAULT is
        // treated as ALWAYS on Android 15+ regardless of the raw layout attribute.
        WindowCompat.setDecorFitsSystemWindows(game.getWindow(), false);
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.P) {
            WindowManager.LayoutParams attributes = game.getWindow().getAttributes();
            attributes.layoutInDisplayCutoutMode = Build.VERSION.SDK_INT >= Build.VERSION_CODES.R ?
                    WindowManager.LayoutParams.LAYOUT_IN_DISPLAY_CUTOUT_MODE_ALWAYS :
                    WindowManager.LayoutParams.LAYOUT_IN_DISPLAY_CUTOUT_MODE_SHORT_EDGES;
            game.getWindow().setAttributes(attributes);
        }
        View root = game.findViewById(android.R.id.content);
        if (root != null) ViewCompat.requestApplyInsets(root);
        updateHdrMaxBrightness();
        updateHdrWindowColorMode();
    }

    /**
     * Whether an HDR picture is actively reaching the display: HDR was requested, a 10-bit format
     * was negotiated, the host explicitly confirmed HDR on (never null/pending), and Vulkan is not
     * tone-mapping it down to SDR.
     */
    boolean isActiveHdrPicture() {
        if (!game.streamHdr || game.decoderRenderer == null) return false;
        int format = game.decoderRenderer.getActiveVideoFormat();
        return (format & MoonBridge.VIDEO_FORMAT_MASK_10BIT) != 0
                && Boolean.TRUE.equals(game.decoderRenderer.getHostHdrReport())
                && !game.decoderRenderer.isVulkanHdrToneMapped();
    }

    /**
     * Raises window brightness to maximum while an HDR stream is active in the foreground when
     * {@code checkbox_hdr_max_brightness} is enabled, and restores system brightness otherwise.
     */
    void updateHdrMaxBrightness() {
        android.view.Window window = getVideoWindow();
        if (window == null || game.prefConfig == null) return;
        boolean inPip = Build.VERSION.SDK_INT >= Build.VERSION_CODES.O && game.isInPictureInPictureMode();
        boolean maximize = game.prefConfig.hdrMaxBrightness && isActiveHdrPicture() && game.foreground && !inPip;
        float target = maximize ? 1.0f : WindowManager.LayoutParams.BRIGHTNESS_OVERRIDE_NONE;
        WindowManager.LayoutParams attrs = window.getAttributes();
        if (attrs != null && attrs.screenBrightness != target) {
            attrs.screenBrightness = target;
            window.setAttributes(attrs);
            LimeLog.info(maximize
                    ? "HDR screen brightness override applied (1.0)"
                    : "HDR screen brightness override restored");
        }
    }

    /**
     * Switches the activity window between {@code COLOR_MODE_HDR} and {@code COLOR_MODE_DEFAULT}
     * on Android 14+ when {@code checkbox_hdr_window_color_mode} is enabled. Independent of
     * {@code foreground} so brief pauses do not recreate the HWUI surface twice, and leaves
     * external presentations (and the phone window while presenting externally) at default.
     */
    void updateHdrWindowColorMode() {
        if (Build.VERSION.SDK_INT < Build.VERSION_CODES.UPSIDE_DOWN_CAKE || game.prefConfig == null) {
            return;
        }
        android.view.Window window = game.getWindow();
        if (window == null) return;
        boolean inPip = game.isInPictureInPictureMode();
        boolean wantHdr = game.prefConfig.hdrWindowColorMode
                && game.externalPresentation == null
                && isActiveHdrPicture()
                && !inPip;
        int target = wantHdr
                ? android.content.pm.ActivityInfo.COLOR_MODE_HDR
                : android.content.pm.ActivityInfo.COLOR_MODE_DEFAULT;
        WindowManager.LayoutParams attrs = window.getAttributes();
        int current = attrs != null ? attrs.getColorMode() : android.content.pm.ActivityInfo.COLOR_MODE_DEFAULT;
        if (current != target) {
            window.setColorMode(target);
            Display display = getVideoDisplay();
            boolean ratioAvailable = display != null && display.isHdrSdrRatioAvailable();
            LimeLog.info("HDR window color mode: " + (wantHdr ? "hdr" : "default")
                    + " (hdrSdrRatioAvailable=" + ratioAvailable + ")");
        }
    }

    /** Sample the display and window throughout a stream that requested HDR, including transitions to SDR. */
    void sampleHdrDiagnostics() {
        if (!game.streamHdr || game.decoderRenderer == null) return;
        game.decoderRenderer.sampleHdrDisplay(getVideoDisplay(), getVideoWindow());
    }

    /**
     * Whether the stream may take the lowest refresh that fits its frame rate instead of the top whole
     * multiple (60 Hz instead of 120 for 60 fps) and vote its own rate: Lower refresh rate alone, whose
     * Off keeps the top rate. Moonlight let its FPS-capped and smoothest pacings lower it too; those
     * pacings show every frame, each for two refreshes at twice the frame rate. The display mode
     * choice, the surface votes and, through the chosen mode, Balanced with FPS limit's cap
     * (FramePacingPolicy.limitedFrameRate) follow this. A top rate that would judder still gives way
     * without it (60 Hz for 60 fps on a 90 Hz screen, DisplayModeChoice).
     */
    boolean mayReduceRefreshRate() {
        // Frame generation fills the refreshes that a lower rate would take away
        return game.prefConfig.reduceRefreshRate && !game.prefConfig.generatesFrames(true);
    }

    boolean isTelevision() {
        if (television == null) {
            PackageManager pm = game.getPackageManager();
            television = pm.hasSystemFeature(PackageManager.FEATURE_TELEVISION)
                    || pm.hasSystemFeature(PackageManager.FEATURE_LEANBACK);
        }
        return television;
    }

    void hideSystemUi(int delay) {
        Handler h = game.getWindow().getDecorView().getHandler();
        if (h != null) {
            h.removeCallbacks(game.hideSystemUi);
            h.postDelayed(game.hideSystemUi, delay);
        }
    }

    // Frames of a new size came out of the decoder: scale, letterbox, touch and picture-in-picture
    // now follow that size.
    void applyStreamSize(int width, int height) {
        game.streamWidth = width;
        game.streamHeight = height;
        if (game.isFinishing() || game.isDestroyed()) {
            return;
        }
        // A stream menu left open names the new size in its header.
        game.menuActions.refreshStreamMenu();
        if (width == game.prefConfig.width && height == game.prefConfig.height) {
            return;
        }
        LimeLog.info("Stream now " + width + "x" + height + " (was " + game.prefConfig.width + "x" + game.prefConfig.height + ")");
        game.prefConfig.width = width;
        game.prefConfig.height = height;
        if (game.adaptiveBitrate != null) game.adaptiveBitrate.setStreamSize(width, height);
        configureStreamWindow();
        if (game.prefConfig.upscalingMode == UpscalingPolicy.Mode.OFF) {
            game.renderView.getHolder().setFixedSize(width, height);
        }
        applyVideoScaling();
        if (game.trackpadPointer != null) {
            game.trackpadPointer.setReferenceSize(width, height);
            game.trackpadPointer.syncCursor();
        }
        if (game.prefConfig.touchscreenTrackpad && game.conn != null) {
            // Trackpad motion is scaled to the stream size.
            game.touchInput.cancelTouchInput();
            game.touchInput.initializeTouchContexts();
        }
        setPreferredOrientationForCurrentDisplay();
        updatePipAutoEnter();
    }

    float prepareDisplayForRendering() { return refresh.prepareDisplayForRendering(); }
    void logDisplayRefreshPolicy(Display display) { refresh.logDisplayRefreshPolicy(display); }
    void logDisplayRefreshPolicy(Display display, boolean arrSupported) { refresh.logDisplayRefreshPolicy(display, arrSupported); }
    void voteSurfaceFrameRate(Surface surface) { refresh.voteSurfaceFrameRate(surface); }
    void startRefreshSwitchPolling() { refresh.startRefreshSwitchPolling(); }
    void stopRefreshSwitchPolling() { refresh.stopRefreshSwitchPolling(); }
    void armHdrRecomposition() { refresh.armHdrRecomposition(); }
    void invalidateHdrCapabilitiesCache(int displayId) { refresh.invalidateHdrCapabilitiesCache(displayId); }
    private void checkHdrStatus() { refresh.checkHdrStatus(); }
    private void voteContentRate() { refresh.voteContentRate(); }

    void scheduleReconfigureCheck() { reconfigure.scheduleReconfigureCheck(); }
    void scheduleReconfigureCheck(long settleMs) { reconfigure.scheduleReconfigureCheck(settleMs); }
    void noteRotationWithoutReconfigure() { reconfigure.noteRotationWithoutReconfigure(); }
    void startReconfigureTracking() { reconfigure.startReconfigureTracking(); }
    void listenForRebuilds() { reconfigure.listenForRebuilds(); }
    void whenDecoderReady(String key, Runnable action) { reconfigure.whenDecoderReady(key, action); }
    void dropDecoderAction(String key) { reconfigure.dropDecoderAction(key); }
    void clearDecoderActions() { reconfigure.clearDecoderActions(); }
    void checkStreamReconfigure() { reconfigure.checkStreamReconfigure(); }
    boolean requestStreamReconfigure(int[] request) { return reconfigure.requestStreamReconfigure(request); }
    boolean requestManualStreamReconfigure(int[] request) { return reconfigure.requestManualStreamReconfigure(request); }
    void setStreamFrameRate(int fpsMillihz) { reconfigure.setStreamFrameRate(fpsMillihz); }
    private String displaySignature() { return reconfigure.displaySignature(); }
    void onDisplayModesChanged() { reconfigure.onDisplayModesChanged(); }
    void onPaneLaidOut(View pane) { reconfigure.onPaneLaidOut(pane); }
}

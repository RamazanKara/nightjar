/**
 * Android stream view initialization, preferences/HDR/decoder wiring, touch controls,
 * USB driver binding, and connecting-screen artwork helpers extracted from {@link GameConnection}.
 */
package com.limelight;

import android.app.Service;
import android.content.Context;
import android.content.Intent;
import android.graphics.Bitmap;
import android.hardware.input.InputManager;
import android.media.AudioManager;
import android.net.ConnectivityManager;
import android.net.wifi.WifiManager;
import android.os.Build;
import android.os.Bundle;
import android.os.SystemClock;
import android.preference.PreferenceManager;
import android.util.DisplayMetrics;
import android.view.Display;
import android.view.View;
import android.view.Window;
import android.view.WindowManager;
import android.widget.FrameLayout;
import android.widget.Toast;

import com.limelight.binding.PlatformBinding;
import com.limelight.binding.input.ControllerHandler;
import com.limelight.binding.input.HeldInputState;
import com.limelight.binding.input.KeyboardTranslator;
import com.limelight.binding.input.TouchLayout;
import com.limelight.binding.input.UnbufferedInputDispatch;
import com.limelight.binding.input.capture.InputCaptureManager;
import com.limelight.binding.input.touch.TouchMode;
import com.limelight.binding.input.driver.SteamControllerBleManager;
import com.limelight.binding.input.driver.UsbDriverService;
import com.limelight.binding.video.CrashAccounting;
import com.limelight.binding.video.CrashListener;
import com.limelight.binding.video.DecoderBenchmark;
import com.limelight.binding.video.DisplayFrameRatePolicy;
import com.limelight.binding.video.HdrFormatPolicy;
import com.limelight.binding.video.HdrPolicy;
import com.limelight.binding.video.MediaCodecDecoderRenderer;
import com.limelight.binding.video.MediaCodecHelper;
import com.limelight.binding.video.PackedFallback;
import com.limelight.binding.video.PerformanceOverlay;
import com.limelight.binding.video.Sdr10Policy;
import com.limelight.binding.video.TclTvPolicy;
import com.limelight.binding.video.VulkanRendererBridge;
import com.limelight.computers.HostCapabilityCache;
import com.limelight.computers.HostNotices;
import com.limelight.grid.assets.DiskAssetLoader;
import com.limelight.nvstream.NvConnection;
import com.limelight.nvstream.StreamConfiguration;
import com.limelight.nvstream.http.ComputerDetails;
import com.limelight.nvstream.http.HostCapabilities;
import com.limelight.nvstream.http.NvApp;
import com.limelight.nvstream.http.NvHTTP;
import com.limelight.nvstream.jni.MoonBridge;
import com.limelight.nvstream.jni.NightjarPolicyJni;
import com.limelight.preferences.EmulatedControllerPolicy;
import com.limelight.preferences.HdrFormatChoice;
import com.limelight.preferences.ControllerMapLayers;
import com.limelight.preferences.ControllersChoice;
import com.limelight.preferences.GlPreferences;
import com.limelight.preferences.AppStreamSettings;
import com.limelight.preferences.PreferenceConfiguration;
import com.limelight.preferences.StreamLayers;
import com.limelight.preferences.StreamScreen;
import com.limelight.ui.AdaptiveLayout;
import com.limelight.ui.ConnectingScreen;
import com.limelight.ui.DesktopGestures;
import com.limelight.ui.GameTouchControls;
import com.limelight.ui.LegacyKeyboardInsets;
import com.limelight.ui.MenuButton;
import com.limelight.ui.MicButton;
import com.limelight.ui.OverlayPlacement;
import com.limelight.ui.StreamGlass;
import com.limelight.utils.HdrBrightness;
import com.limelight.utils.HdrCalibrationStore;
import com.limelight.utils.LaunchSource;
import com.limelight.utils.RedactedLog;
import com.limelight.utils.UiHelper;

import java.io.ByteArrayInputStream;
import java.io.File;
import java.security.cert.CertificateException;
import java.security.cert.CertificateFactory;
import java.security.cert.X509Certificate;

final class GameStreamUiSetup {
    private GameStreamUiSetup() {}

    /** Recovery and DualScreen copy the intent into the new activity, including across processes. */
    static PreferenceConfiguration streamPreferences(Game game, HostCapabilities cachedCaps,
                                                       StreamLayers.Network startNetwork) {
        PreferenceConfiguration config = PreferenceConfiguration.readPreferences(
                game, game.getIntent().getStringExtra(Game.EXTRA_PC_UUID), cachedCaps,
                AppStreamSettings.profileUuid(game.app), AppStreamSettings.profileStableId(game.app),
                AppStreamSettings.profileId(game.app), game.app.getAppName(), startNetwork,
                startNetwork == null ? null : StreamScreen.from(game.getIntent()),
                startNetwork == null ? null : game.getIntent().getStringExtra(Game.EXTRA_STREAM_PROFILE));
        game.getIntent().putExtra(Game.EXTRA_STREAM_NETWORK, config.layers.network.name());
        if (config.layers.screen != null) config.layers.screen.putInto(game.getIntent());
        game.getIntent().putExtra(Game.EXTRA_STREAM_PROFILE, config.layers.startProfile());
        return config;
    }

    /**
     * Preserves an explicit fractional stream rate (e.g. 120.04 -> 12004) in RTSP ANNOUNCE
     * {@code clientRefreshRateX100} when it matches the negotiated integer frame rate, instead of
     * overwriting it with Android's rounded nominal display refresh rate (#119).
     */
    static int clientRefreshRateX100(int launchRefreshRateX100, int chosenFrameRate, float desiredRefreshRate) {
        if (launchRefreshRateX100 > 0 && (launchRefreshRateX100 + 50) / 100 == chosenFrameRate) {
            return launchRefreshRateX100;
        }
        return Math.round(desiredRefreshRate * 100);
    }

    /**
     * The rate x 100 the screen can show this stream at: what the app asks it for, which with VRR can
     * be a rate chosen in Settings, and never more than the screen has.
     */
    static int screenRateX100(float askedHz, float panelMaxHz) {
        return Math.round(100 * (panelMaxHz > 0 ? Math.min(askedHz, panelMaxHz) : askedHz));
    }

    static boolean onCreate(Game game, GameConnection conn, Bundle savedInstanceState) {
        game.grabbedInput = false;
        game.streamRecovery.takeHold();
        if (savedInstanceState != null) {
            LimeLog.info("Stream restored after process death");
            game.messages.alert(R.string.stream_restore_help, Toast.LENGTH_LONG);
            return false;
        }
        if (!Game.isValidLaunch(
                game.getIntent().getStringExtra(Game.EXTRA_HOST),
                game.getIntent().getIntExtra(Game.EXTRA_PORT, NvHTTP.DEFAULT_HTTP_PORT),
                game.getIntent().getStringExtra(Game.EXTRA_UNIQUEID),
                game.getIntent().getIntExtra(Game.EXTRA_APP_ID, StreamConfiguration.INVALID_APP_ID),
                game.getIntent().getStringExtra(Game.EXTRA_APP_UUID))) {
            return false;
        }

        UiHelper.setLocale(game);
        game.requestWindowFeature(Window.FEATURE_NO_TITLE);
        game.getWindow().addFlags(WindowManager.LayoutParams.FLAG_FULLSCREEN);
        game.getWindow().getDecorView().setSystemUiVisibility(
                View.SYSTEM_UI_FLAG_LAYOUT_STABLE
                        | View.SYSTEM_UI_FLAG_LAYOUT_HIDE_NAVIGATION
                        | View.SYSTEM_UI_FLAG_LAYOUT_FULLSCREEN);
        game.getWindow().addFlags(WindowManager.LayoutParams.FLAG_LAYOUT_IN_SCREEN);
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.R
                && TclTvPolicy.disablesMinimalPostProcessing(TclTvPolicy.readSoftwareVersion(),
                        Build.HARDWARE, Build.BOARD)) {
            // The stream window asks the TV for minimal post-processing (ALLM / game mode) in the
            // manifest. TCL's G15 firmware before V048.000462 corrupts pictures above 1080p with it.
            game.getWindow().setPreferMinimalPostProcessing(false);
            LimeLog.info("TV game mode left off: this TCL G15 firmware corrupts video above 1080p");
        }
        game.getWindow().getDecorView().setOnSystemUiVisibilityChangeListener(game);
        game.setVolumeControlStream(AudioManager.STREAM_MUSIC);
        game.setContentView(R.layout.activity_game);
        game.streamRecovery.readRecoveryBudget(SystemClock.elapsedRealtime());
        boolean recovering = game.streamRecovery.isRecoveryAttempt();
        // An automatic reconnect within its hold shows the last frame and a banner instead
        // (RecoveryHold, shown once the overlay views exist below).
        final boolean holdingLastFrame = game.streamRecovery.holdsPicture();
        if (!holdingLastFrame) {
            game.spinner = conn.showConnecting(game.getString(recovering ? R.string.conn_stage_finding : R.string.conn_establishing_title),
                    recovering ? game.streamRecovery.attemptText(game.streamRecovery.isTripResume()) : null);
        } else {
            readCoverInto(game, conn, null);
        }

        StreamLayers.Network startNetwork = null;
        String seenNetwork = game.getIntent().getStringExtra(Game.EXTRA_STREAM_NETWORK);
        if (seenNetwork != null) {
            try { startNetwork = StreamLayers.Network.valueOf(seenNetwork); }
            catch (IllegalArgumentException ignored) {}
        }
        game.appName = game.getIntent().getStringExtra(Game.EXTRA_APP_NAME);
        int appId = game.getIntent().getIntExtra(Game.EXTRA_APP_ID, StreamConfiguration.INVALID_APP_ID);
        boolean appSupportsHdr = game.getIntent().getBooleanExtra(Game.EXTRA_APP_HDR, false);
        game.app = new NvApp(game.appName != null ? game.appName : "app", appId, appSupportsHdr);
        game.app.setAppUuid(game.getIntent().getStringExtra(Game.EXTRA_APP_UUID));
        game.app.setStableId(game.getIntent().getStringExtra(Game.EXTRA_APP_STABLE_ID));
        game.app.setMonitorResume(game.getIntent().getBooleanExtra(Game.EXTRA_MONITOR_RESUME, false));
        game.app.setSmallStreamInputOnly(game.getIntent().getBooleanExtra(Game.EXTRA_SMALL_STREAM_INPUT_ONLY, false));
        HostCapabilities cachedCaps = HostCapabilityCache.load(game, game.getIntent().getStringExtra(Game.EXTRA_PC_UUID));
        game.app.setHostCapabilities(cachedCaps);
        game.prefConfig = streamPreferences(game, cachedCaps, startNetwork);
        if (game.usesExternalXrSurface()) {
            // OpenXR xrWaitFrame/xrEndFrame owns headset scanout pacing; immediate MediaCodec release
            // prevents future-dated SurfaceFlinger timestamps from filling the 4-buffer SurfaceSwapchain pool.
            game.prefConfig.framePacing = PreferenceConfiguration.FRAME_PACING_MIN_LATENCY;
            game.prefConfig.lowLatencyReleaseMode = PreferenceConfiguration.LOW_LATENCY_RELEASE_IMMEDIATE;
            game.prefConfig.vrr = false;
            // OpenXR SDR swapchains expect full-range 0..255 sRGB (unexpanded limited-range Y=16..235
            // turns pure black into #101010 grey and clips white to #ebebeb).
            game.prefConfig.fullRange = true;
            int[] xrSize = PreferenceConfiguration.resolveHeadsetStreamSize(
                    game.prefConfig.width, game.prefConfig.height, game.prefConfig.resolutionFollowsScreen);
            if (xrSize[0] != game.prefConfig.width || xrSize[1] != game.prefConfig.height) {
                game.prefConfig.width = xrSize[0];
                game.prefConfig.height = xrSize[1];
                game.prefConfig.resolutionFollowsScreen = false;
            }
        }
        if (DualScreen.isSecond(game.getIntent())) {
            DualScreen.configureSecond(game.prefConfig, game.getWindowManager().getDefaultDisplay());
        }
        if (SplitScreen.isSide(game.getIntent())) {
            SplitScreen.configureSide(game.prefConfig, game.getIntent());
        }
        game.usb.streamStarts();
        GameDeviceFrameGeneration.apply(game.prefConfig, game.getIntent());
        game.tombstonePrefs = DualScreen.crashRecord(game);
        CrashAccounting.promoteUncleanStreamExit(game.tombstonePrefs, android.os.Process.myPid());
        GameVideoRecovery.apply(game, game.tombstonePrefs);
        conn.showMenuHint(game.spinner);
        game.prefConfig.packed444 = PackedFallback.effective(
                game.prefConfig.packed444, game.getIntent().getBooleanExtra(Game.EXTRA_PACKED_OFF, false));
        HdrPolicy.setDebugHlgOnly(BuildConfig.DEBUG, game.prefConfig.debugHdrHlgOnly);
        game.overlays.showStreamLayers(game.prefConfig, startNetwork == null);
        game.streamRecovery.restoreSessionBitrate();
        game.requestedFrameRate = game.prefConfig.fps;
        Display streamDisplay = game.videoOutput.getVideoDisplay();
        game.videoOutput.updateDisplayRefreshConfig(streamDisplay);
        RedactedLog.addSecret(game.getIntent().getStringExtra(Game.EXTRA_PC_NAME));
        RedactedLog.addSecret(game.getIntent().getStringExtra(Game.EXTRA_HOST));
        LimeLog.info(LaunchSource.describe(game.getIntent()));
        LimeLog.info("Stream request: " + game.prefConfig.width + "x" + game.prefConfig.height + " at "
                + game.prefConfig.fps + " fps (resolution " + game.prefConfig.resolutionSource()
                + (game.prefConfig.vrr ? ", VRR at the panel's " + game.vrrRefreshRate + " Hz" : "") + ")");
        LimeLog.info("PC's own stream values: "
                + (game.prefConfig.pcSettings == null ? "none" : game.prefConfig.pcSettings));
        if (game.prefConfig.layers != null) LimeLog.info("Stream settings layers: " + StreamLayers.describe(game.prefConfig.layers));

        game.nativeResolutionStream = game.prefConfig.streamFollowsScreen(
                PreferenceConfiguration.nativeResolution(streamDisplay), game.videoOutput.foldPanelSizes());
        game.keepsRequestedShape = game.nativeResolutionStream
                || PreferenceConfiguration.isNativeResolution(game.prefConfig.width, game.prefConfig.height);
        game.fpsFollowsDisplay = DisplayFrameRatePolicy.fpsFollowsDisplay(
                game.prefConfig.vrr, game.prefConfig.fps,
                DisplayFrameRatePolicy.maxRefreshRate(game.videoOutput.getVideoDisplay()));
        game.nativeTouchEnabled = game.prefConfig.touchMode == TouchMode.MULTI_TOUCH;
        game.streamOrientation = game.prefConfig.streamOrientation;
        game.lastWindowOrientation = game.getResources().getConfiguration().orientation;
        game.lifecycle.followConfiguration();

        game.videoOutput.setPreferredOrientationForCurrentDisplay();
        game.videoOutput.configureStreamWindow();
        game.streamView = game.findViewById(R.id.surfaceView);
        game.videoOutput.initializeVideoOutput();
        game.streamView.setOnGenericMotionListener(game);
        game.streamView.addOnLayoutChangeListener((v, l, t, r, b, ol, ot, or, ob) -> {
            if (game.trackpadPointer != null) game.trackpadPointer.syncCursor();
        });
        game.streamView.setOnKeyListener(game);
        game.streamView.setInputCallbacks(game);
        game.safeArea.attach(game.streamView);
        game.adaptiveLayout = AdaptiveLayout.attach(game, game.findViewById(android.R.id.content));
        game.adaptiveLayout.setInsetsObserver(game.keyboardInput::onWindowInsets);
        if (Build.VERSION.SDK_INT < Build.VERSION_CODES.R) {
            game.legacyKeyboard = new LegacyKeyboardInsets(
                    game, game.findViewById(android.R.id.content), game.keyboardInput::onKeyboardInsets);
            game.legacyKeyboard.start();
        }
        game.streamView.addOnLayoutChangeListener((view, left, top, right, bottom, oldLeft, oldTop, oldRight, oldBottom) -> {
            if (game.connected) game.videoOutput.updatePipAutoEnter();
        });
        game.findViewById(android.R.id.content).addOnLayoutChangeListener(
                (view, left, top, right, bottom, oldLeft, oldTop, oldRight, oldBottom) -> game.videoOutput.onPaneLaidOut(view));

        View content = game.findViewById(android.R.id.content);
        View backgroundTouchView = game.findViewById(R.id.backgroundTouchView);
        backgroundTouchView.setOnTouchListener(game);
        backgroundTouchView.setOnGenericMotionListener(game);
        AdaptiveLayout.expandTouchSurface(content, backgroundTouchView);
        Window window = game.getWindow();
        UnbufferedInputDispatch.enable(
                window != null ? window.getDecorView() : null,
                game.streamView,
                backgroundTouchView);

        game.notificationOverlayView = game.findViewById(R.id.notificationOverlay);
        if (holdingLastFrame) game.streamRecovery.showHold();
        game.streamMenuHint = game.findViewById(R.id.streamMenuHint);
        game.streamMenuHint.getViewTreeObserver().addOnGlobalLayoutListener(() ->
                game.overlays.placeStreamMenuHint());
        StreamGlass.dressHud(game.streamMenuHint, game.findViewById(R.id.callNotice), game.notificationOverlayView);
        game.overlayMode = PerformanceOverlay.normalizeMode(PreferenceManager.getDefaultSharedPreferences(game)
                .getString("performance_overlay_mode", PerformanceOverlay.MODE_COMPACT));
        game.overlayCorner = OverlayPlacement.Corner.parse(game.prefConfig.overlayPosition);
        game.overlays.bindPerformanceOverlay();
        game.radialWheel.bindView(game.findViewById(R.id.radialQuickWheel));

        game.inputCaptureProvider = InputCaptureManager.getInputCaptureProvider(game);
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.O) {
            game.streamView.setOnCapturedPointerListener((view, motionEvent) ->
                    game.touchInput.handleMotionEvent(view, motionEvent));
        }

        ConnectivityManager connMgr = (ConnectivityManager) game.getSystemService(Context.CONNECTIVITY_SERVICE);
        String metered = com.limelight.preferences.MeteredNotice.take(
                game, game.prefConfig, com.limelight.preferences.StreamNetwork.read(game, false).metered);
        if (metered != null) game.messages.alert(metered, Toast.LENGTH_LONG);

        game.pcName = game.getIntent().getStringExtra(Game.EXTRA_PC_NAME);
        String host = game.getIntent().getStringExtra(Game.EXTRA_HOST);
        int port = game.getIntent().getIntExtra(Game.EXTRA_PORT, NvHTTP.DEFAULT_HTTP_PORT);
        int httpsPort = game.getIntent().getIntExtra(Game.EXTRA_HTTPS_PORT, 0);
        String uniqueId = game.getIntent().getStringExtra(Game.EXTRA_UNIQUEID);
        byte[] derCertData = game.getIntent().getByteArrayExtra(Game.EXTRA_SERVER_CERT);

        boolean mediaStream = game.app.getRole() != NvApp.Role.INPUT_ONLY && !game.app.isControlAction();
        game.videoOutput.startInWindowShape(cachedCaps, mediaStream);

        X509Certificate serverCert = null;
        try {
            if (derCertData != null) {
                serverCert = (X509Certificate) CertificateFactory.getInstance("X.509")
                        .generateCertificate(new ByteArrayInputStream(derCertData));
            }
        } catch (CertificateException e) {
            LimeLog.severe("Stream certificate unreadable: " + e.getClass().getSimpleName() + ": " + e.getMessage());
        }
        if (appId == StreamConfiguration.INVALID_APP_ID && game.app.getAppUuid().isEmpty()) return false;

        // Wi-Fi locks, taken only now that the launch is valid and its role known, each lock
        // guarded on its own: a refused lock (an OEM power saver) must not cost the other one
        // or the stream.
        WifiManager wifiMgr = (WifiManager) game.getApplicationContext().getSystemService(Context.WIFI_SERVICE);
        if (wifiMgr != null) {
            try {
                game.highPerfWifiLock = wifiMgr.createWifiLock(
                        WifiManager.WIFI_MODE_FULL_HIGH_PERF, BuildConfig.BRAND_NAME + " High Perf Lock");
                game.highPerfWifiLock.setReferenceCounted(false);
                game.highPerfWifiLock.acquire();
            } catch (RuntimeException e) {
                game.highPerfWifiLock = null;
                LimeLog.warning("High-performance Wi-Fi lock refused: " + e);
            }
            if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.Q) {
                try {
                    game.lowLatencyWifiLock = wifiMgr.createWifiLock(
                            WifiManager.WIFI_MODE_FULL_LOW_LATENCY, BuildConfig.BRAND_NAME + " Low Latency Lock");
                    game.lowLatencyWifiLock.setReferenceCounted(false);
                    game.lowLatencyWifiLock.acquire();
                } catch (RuntimeException e) {
                    game.lowLatencyWifiLock = null;
                    LimeLog.warning("Low-latency Wi-Fi lock refused: " + e);
                }
            }
        }

        GlPreferences glPrefs = GlPreferences.readPreferences(game);
        MediaCodecHelper.initialize(game, glPrefs.glRenderer);
        VulkanRendererBridge.setAppContext(game);

        boolean willStreamHdr = false;
        // Headset OpenXR swapchains are 8-bit SDR today; never negotiate HDR10/HLG into them (point 4).
        if (mediaStream && game.prefConfig.enableHdr && !game.usesExternalXrSurface()) {
            HdrPolicy.Refusal refusal = hdrRefusal(game, cachedCaps == null ? 0 : cachedCaps.hdrFormats());
            willStreamHdr = refusal == HdrPolicy.Refusal.NONE;
            if (!willStreamHdr) game.overlays.refuseHdr(refusal);
        }
        if (mediaStream && game.prefConfig.enablePerfOverlay) {
            game.overlays.setPerformanceOverlayVisible(true);
            game.overlays.updatePerformanceOverlay();
        }

        game.decoderRenderer = createDecoderRenderer(
                game, conn, connMgr, willStreamHdr, glPrefs.glRenderer, mediaStream);

        if (willStreamHdr) {
            HdrPolicy.Refusal refusal = HdrPolicy.decoderRefusal(
                    game.decoderRenderer.isHevcMain10Hdr10Supported(),
                    game.decoderRenderer.isAv1Main10Supported(),
                    game.decoderRenderer.isPyroWaveSupported());
            if (refusal != HdrPolicy.Refusal.NONE) { willStreamHdr = false; game.overlays.refuseHdr(refusal); }
        }
        game.streamHdr = willStreamHdr;
        game.videoOutput.updateHdrMaxBrightness();
        game.videoOutput.updateHdrWindowColorMode();
        game.videoOutput.sampleHdrDiagnostics();

        if (mediaStream && game.prefConfig.pyroWaveUnavailable) {
            game.messages.notice(game.getIntent().getStringExtra(Game.EXTRA_PC_UUID),
                    HostNotices.Notice.PYROWAVE_UNAVAILABLE,
                    game.getString(R.string.host_pyrowave_unavailable,
                            game.getResources().getStringArray(R.array.host_profile_codecs)[game.prefConfig.videoFormat.ordinal()]));
        } else if (mediaStream && game.prefConfig.videoFormat == PreferenceConfiguration.FormatOption.FORCE_PYROWAVE
                && game.decoderRenderer.isPyroWaveSupported()) {
            HostNotices.reset(game, game.getIntent().getStringExtra(Game.EXTRA_PC_UUID), HostNotices.Notice.PYROWAVE_UNAVAILABLE);
        }
        if (mediaStream && game.prefConfig.videoFormat == PreferenceConfiguration.FormatOption.FORCE_HEVC
                && !game.decoderRenderer.isHevcSupported()) {
            game.overlays.hostNotice(HostNotices.Notice.CODEC_UNAVAILABLE, R.string.stream_hevc_decoder_missing);
        }
        if (mediaStream && game.prefConfig.videoFormat == PreferenceConfiguration.FormatOption.FORCE_AV1
                && !game.decoderRenderer.isAv1Supported()) {
            game.overlays.hostNotice(HostNotices.Notice.CODEC_UNAVAILABLE, R.string.stream_av1_decoder_missing);
        }

        boolean sdr10Hevc = mediaStream && game.decoderRenderer.isHevcMain10Supported();
        boolean sdr10Av1 = mediaStream && game.decoderRenderer.isAv1Main10SdrSupported();
        Sdr10Policy.Refusal sdr10Refusal = Sdr10Policy.refusal(
                mediaStream, game.prefConfig.enableSdr10Bit, willStreamHdr, sdr10Hevc, sdr10Av1,
                game.prefConfig.videoFormat == PreferenceConfiguration.FormatOption.FORCE_PYROWAVE, false);
        game.streamSdr10 = !game.usesExternalXrSurface()
                && Sdr10Policy.formats(sdr10Refusal, sdr10Hevc, sdr10Av1) != 0;
        game.decoderRenderer.setSdr10Requested(game.streamSdr10);
        if (Sdr10Policy.worthSaying(sdr10Refusal)) {
            LimeLog.warning("10-bit SDR enabled but not used: " + sdr10Refusal);
            int reason = sdr10Refusal == Sdr10Policy.Refusal.PYROWAVE ? R.string.stream_sdr10_reason_pyrowave
                    : sdr10Refusal == Sdr10Policy.Refusal.PACKED_444 ? R.string.stream_sdr10_reason_packed
                    : R.string.stream_sdr10_reason_decoder;
            game.messages.notice(game.getIntent().getStringExtra(Game.EXTRA_PC_UUID), HostNotices.Notice.SDR10_UNAVAILABLE,
                    game.getString(R.string.stream_sdr10_unavailable, game.getString(reason)));
        }
        int supportedVideoFormats = mediaStream
                ? game.decoderRenderer.getSupportedVideoFormats(willStreamHdr, game.streamSdr10)
                : MoonBridge.VIDEO_FORMAT_H264;

        int gamepadMask = ControllerHandler.getAttachedControllerMask(game);
        int connectedControllers = Integer.bitCount(gamepadMask & 0xFFFF);
        if (!game.prefConfig.multiController) gamepadMask = 1;
        if (!game.prefConfig.sendControllers) gamepadMask = 0;
        if (game.prefConfig.onscreenController) gamepadMask |= 1;
        boolean secondScreen = DualScreen.isSecond(game.getIntent());
        if (secondScreen) gamepadMask = 0;

        LimeLog.info("Controllers: " + ControllersChoice.key(game.prefConfig.sendControllers, game.prefConfig.multiController)
                + " from main settings, " + connectedControllers + " connected, gamepad mask 0x"
                + Integer.toHexString(gamepadMask) + (secondScreen ? " (second screen)" : ""));
        if (game.controllersOff == null) {
            game.controllersOff = new ControllersChoice.OffNotice(game.prefConfig.sendControllers, secondScreen);
        }
        game.sayControllersOff(connectedControllers);

        float displayRefreshRate = mediaStream ? game.videoOutput.prepareDisplayForRendering()
                : (game.desiredRefreshRate = game.getWindowManager().getDefaultDisplay().getRefreshRate());
        int chosenFrameRate = conn.streamFrameRate(displayRefreshRate);
        if (mediaStream && game.decoderRenderer.applyOutputPacingFallback()
                && !game.decoderRenderer.willHoldForExternalDisplay(chosenFrameRate, displayRefreshRate)
                && game.prefConfig.videoFormat != PreferenceConfiguration.FormatOption.FORCE_PYROWAVE) {
            game.messages.note(game.getString(R.string.desktop_pacing_fallback));
        }
        game.streamFps = chosenFrameRate;
        game.streamPanelHz = game.vrrRefreshRate;

        byte forcedControllerType = EmulatedControllerPolicy.forcedControllerType(game.prefConfig.emulatedController);
        int playStationGamepadMask = forcedControllerType == MoonBridge.LI_CTYPE_PS
                ? gamepadMask
                : forcedControllerType != MoonBridge.LI_CTYPE_UNKNOWN
                ? 0
                : ControllerHandler.getAttachedPlayStationMask(game);

        boolean smallStream = game.app.isSmallStreamInputOnly();
        int launchRefreshRateX100 = smallStream ? 0 : game.prefConfig.launchRefreshRateX100;
        int streamRefreshRate = smallStream ? NightjarPolicyJni.INPUT_ONLY_SMALL_FPS : chosenFrameRate;
        StreamConfiguration config = new StreamConfiguration.Builder()
                .setResolution(smallStream ? NightjarPolicyJni.INPUT_ONLY_SMALL_WIDTH : game.prefConfig.width,
                        smallStream ? NightjarPolicyJni.INPUT_ONLY_SMALL_HEIGHT : game.prefConfig.height)
                .setLaunchRefreshRate(smallStream ? NightjarPolicyJni.INPUT_ONLY_SMALL_FPS : game.prefConfig.fps)
                .setLaunchRefreshRateX100(launchRefreshRateX100)
                .setRefreshRate(streamRefreshRate)
                .setApp(game.app)
                .setShortcutTitle(game.getIntent().getStringExtra(Game.EXTRA_SHORTCUT_TITLE))
                .setPauseAndPlay(game.getIntent().getStringExtra(Game.EXTRA_PAUSE_AND_PLAY))
                .setResumeOnly(game.streamRecovery.isResumeOnlyStream())
                .setAutomaticReconnect(game.streamRecovery.isRecoveryAttempt())
                // The second screen comes back with the first one, which starts the game for both.
                .setReturnsAfterSessionSwitch(game.prefConfig.autoReconnect && !DualScreen.isSecond(game.getIntent()))
                .setResumePacketSize(game.getIntent().getIntExtra(GameRecovery.EXTRA_RECOVERY_PACKET_SIZE, -1),
                        game.getIntent().getLongExtra(GameRecovery.EXTRA_RECOVERY_PACKET_NETWORK, 0))
                .setJoinRunning(game.streamRecovery.isJoinRunningStream())
                .setAllowIdleSessionEnd(!game.getIntent().getBooleanExtra(Game.EXTRA_RECOVERY_MEDIA_FAILURE, false))
                .setNeverReplace(com.limelight.console.OpenPlay.isAutoStart(game.getIntent()))
                .setStartBitrate(game.prefConfig, smallStream, mediaStream && game.sessionManualBitrate <= 0
                        && !DualScreen.isSecond(game.getIntent()) && !SplitScreen.isSide(game.getIntent()))
                .setBitrateLimit(game.adaptation.bitrateLimitKbps())
                .setFecChoice(game.prefConfig.fecChoice).setRateChange(!smallStream)
                .setOtherScreen(mediaStream && !smallStream ? game.videoOutput.screens.otherScreenAtLaunch() : null)
                .setHdrStaticOnly(game.prefConfig.hdrFormat == HdrFormatChoice.HDR10)
                .setMovedPicture(mediaStream && game.prefConfig.frameWarp, mediaStream && game.prefConfig.motionCover)
                .setEnableSops(false)
                .enableLocalAudioPlayback(smallStream || game.prefConfig.playHostAudio)
                .setMaxPacketSize(1392).setRemoteConfiguration(StreamConfiguration.STREAM_CFG_AUTO)
                .setSupportedVideoFormats(supportedVideoFormats).setSdr10Bit(game.streamSdr10)
                .setPacked444(mediaStream && game.prefConfig.packed444)
                .setSharpColor(mediaStream && game.prefConfig.enableYuv444,
                        game.prefConfig.videoFormat == PreferenceConfiguration.FormatOption.FORCE_PYROWAVE)
                .setAttachedGamepadMask(gamepadMask)
                .setPlayStationGamepadMask(playStationGamepadMask)
                .setEmulatedController(game.prefConfig.emulatedController)
                .setClientRefreshRateX100(clientRefreshRateX100(launchRefreshRateX100, streamRefreshRate, game.desiredRefreshRate))
                .setScreenRateX100(mediaStream && !smallStream
                        ? screenRateX100(game.desiredRefreshRate, game.panelMaxRefreshRate) : 0)
                .setVirtualDisplay(!smallStream && game.prefConfig.virtualDisplay, game.prefConfig.virtualDisplayScale)
                .setVirtualDisplayDpi(game.prefConfig.virtualDisplayDpi)
                .setImageEnhancements(game.prefConfig.rtxHdr, game.prefConfig.rtxVideo)
                .setVrr(!smallStream && game.prefConfig.vrr).setClipboardSync(game.prefConfig.clipboardSync)
                .setHostIdentity(game.getIntent().getStringExtra(Game.EXTRA_PC_UUID),
                        game.getIntent().getStringExtra(Game.EXTRA_SERVER_ID))
                .setHostDisplay(game.prefConfig.hostDisplay)
                .setAudioConfiguration(smallStream ? MoonBridge.AUDIO_CONFIGURATION_STEREO : game.prefConfig.audioConfiguration)
                .setSpatialSound(game.prefConfig.spatialSound && !smallStream && !game.prefConfig.muteAudio,
                        game.prefConfig.audioOutputDevice, game.prefConfig.soundAsMedia)
                .setColorSpace(game.decoderRenderer.getPreferredColorSpace())
                .setColorRange(game.decoderRenderer.getPreferredColorRange())
                .setPersistGamepadsAfterDisconnect(!game.prefConfig.multiController)
                .setHdrCalibration(smallStream ? null : HdrCalibrationStore.getForCurrentDisplay(game))
                .setDisplayLuminance(smallStream ? null : launchLuminanceWithCalibration(game, game.videoOutput.getVideoDisplay()))
                .build();

        game.conn = new NvConnection(
                game.getApplicationContext().createConfigurationContext(game.getResources().getConfiguration()),
                new ComputerDetails.AddressTuple(host, port), httpsPort, uniqueId, config,
                PlatformBinding.getCryptoProvider(game), serverCert);
        game.conn.setBeforeLaunch(game.usb::bringAhead);
        game.conn.prefetch();
        // From here the stream (connecting) counts as active for the decoder benchmark's
        // deferral, and a call on this device gets the lifecycle's audio/mic watch.
        if (mediaStream) DecoderBenchmark.setStreamActive(game, true);
        // The session's own mute comes first: restored after the watch, it would undo the mute of a
        // call that is already on.
        game.streamRecovery.restoreMicrophoneMute();
        game.lifecycle.startCallAudioWatch();
        game.conn.setMicrophoneNoticeListener(() -> game.runOnUiThread(game.menuActions::showMicrophoneNotice));
        game.controllerHandler = new ControllerHandler(game, game.conn, game, game.prefConfig,
                ControllerMapLayers.Scope.of(game.getIntent().getStringExtra(Game.EXTRA_PC_UUID), game.app));
        game.controllerHandler.setControllerAddedListener(() -> game.sayControllersOff(1));
        game.controllerHandler.setPresenceListener(game::setPhysicalControllerConnected);
        game.physicalControllerConnected = game.controllerHandler.hasExternalControllers();
        if (DualScreen.isSecond(game.getIntent())) game.controllerHandler.stop();
        game.controllerHandler.setRadialWheelHost(game.radialWheel);
        game.controllerHandler.setPadShortcutHost(new ControllerHandler.PadShortcutHost() {
            @Override public boolean takesPadShortcuts() { return game.keyboardInput.takesPadShortcuts(); }
            @Override public void sendPadShortcut(com.limelight.binding.input.KeyboardShortcuts.Shortcut saved) {
                game.keyboardInput.sendPadShortcut(saved);
            }
            @Override public void sendPadShortcut(int[] keys) { game.keyboardInput.sendPadShortcut(keys); }
        });
        game.conn.setControllerPreparation(() -> {
            // The PC has just said what it runs, which a Resume tile goes back to.
            game.controllerHandler.setMapScope(ControllerMapLayers.Scope.played(
                    game.getIntent().getStringExtra(Game.EXTRA_PC_UUID), game.app, game.conn.getHostDetails()));
            return game.controllerHandler.prepareControllersForLaunch();
        });
        if (game.usesExternalXrSurface()) {
            final X509Certificate certRef = serverCert;
            final boolean hdrRef = willStreamHdr;
            final String glRendererRef = glPrefs.glRenderer;
            final boolean mediaRef = mediaStream;
            game.xrReconnectFactory = () -> {
                game.decoderRenderer = createDecoderRenderer(
                        game, conn, connMgr, hdrRef, glRendererRef, mediaRef);
                game.conn = new NvConnection(
                        game.getApplicationContext().createConfigurationContext(game.getResources().getConfiguration()),
                        new ComputerDetails.AddressTuple(host, port), httpsPort, uniqueId, config,
                        PlatformBinding.getCryptoProvider(game), certRef);
                game.conn.setBeforeLaunch(game.usb::bringAhead);
                game.conn.prefetch();
                game.conn.setMicrophoneNoticeListener(() -> game.runOnUiThread(game.menuActions::showMicrophoneNotice));
                if (game.controllerHandler != null) game.controllerHandler.stop();
                game.controllerHandler = new ControllerHandler(game, game.conn, game, game.prefConfig,
                        ControllerMapLayers.Scope.of(game.getIntent().getStringExtra(Game.EXTRA_PC_UUID), game.app));
                game.controllerHandler.setPresenceListener(game::setPhysicalControllerConnected);
                game.conn.setControllerPreparation(() -> {
                    game.controllerHandler.setMapScope(ControllerMapLayers.Scope.played(
                            game.getIntent().getStringExtra(Game.EXTRA_PC_UUID), game.app, game.conn.getHostDetails()));
                    return game.controllerHandler.prepareControllersForLaunch();
                });
            };
        }
        ((android.hardware.display.DisplayManager) game.getSystemService(Context.DISPLAY_SERVICE))
                .registerDisplayListener(game.inputDisplayListener, game.bitrateHandler);
        game.videoOutput.registerExternalDisplayListener();
        game.keyboardTranslator = new KeyboardTranslator();
        InputManager inputManager = (InputManager) game.getSystemService(Context.INPUT_SERVICE);
        inputManager.registerInputDeviceListener(game.keyboardTranslator, null);
        inputManager.registerInputDeviceListener(game.pcKeyboardDeviceListener, null);
        game.touchInput.initializeTouchContexts();
        game.desktopGestures = new DesktopGestures(game, game.streamView,
                game.touchInput::cancelHostTouchInput, game.touchInput::clickRightMouseButton);
        game.trackpadPointer.setViewport(game.desktopGestures.viewport());
        game.desktopGestures.setOnTransformChanged(() -> {
            if (game.trackpadPointer != null) game.trackpadPointer.syncCursor();
        });
        if (game.app.getRole() != NvApp.Role.REMOTE_MONITOR) {
            String profile = TouchLayout.savedKey(game, game.getIntent().getStringExtra(Game.EXTRA_PC_UUID),
                    game.app.getAppUuid(), game.app.getStableId(), game.app.getAppId());
            game.gameTouchControls = new GameTouchControls(game, profile, new HeldInputState.Sink() {
                @Override public void key(int key, boolean down) { game.keyboardInput.sendCustomKey(key, down); }
                @Override public void mouse(int button, boolean down) { game.touchInput.sendCustomMouse(button, down); }
                @Override public void gamepad(int buttons, short lx, short ly, short rx, short ry, byte lt, byte rt) {
                    if (game.controllerHandler != null) game.controllerHandler.reportLayoutGamepadState(buttons, lx, ly, rx, ry, lt, rt);
                }
            }, () -> game.foreground && game.connected && game.grabbedInput && game.streamMenu == null
                    && game.conn != null && game.conn.canSendInput(),
                    game.menuActions::showStreamDialog);
            game.gameTouchControls.setStreamTouchListener(game.touchInput::onTouchControlsPassthrough);
            game.gameTouchControls.setGestureCancelListener(game.touchInput::cancelTouchInput);
            game.gameTouchControls.setEditingListener(game::onGameButtonsEditing);
            FrameLayout parent = (FrameLayout) game.streamView.getParent();
            parent.addView(game.gameTouchControls,
                    new FrameLayout.LayoutParams(FrameLayout.LayoutParams.MATCH_PARENT, FrameLayout.LayoutParams.MATCH_PARENT));
            AdaptiveLayout.expandTouchSurface(parent, game.gameTouchControls);
            game.gameTouchControls.setSafeInsets(parent.getPaddingLeft(), parent.getPaddingTop(),
                    parent.getPaddingRight(), parent.getPaddingBottom());
        }
        // Which controllers are connected, once the game buttons are in the frame: a controller with its own on-screen
        // layout may show the controls now, and they must land above the game buttons, as the next line puts them.
        game.controllerHandler.setModelListener(game::setControllerModels);
        if (game.prefConfig.onscreenController && game.app.getRole() != NvApp.Role.REMOTE_MONITOR) game.showOnscreenController();
        if (game.prefConfig.enableMic && game.app.getRole() != NvApp.Role.REMOTE_MONITOR) {
            game.micButton = new MicButton(game, new MicButton.Host() {
                @Override public boolean offered() { return game.conn != null && game.conn.getMicrophoneStatus().canMute(); }
                @Override public boolean muted() { return game.conn != null && game.conn.isMicrophoneMuted(); }
                @Override public void setMuted(boolean muted) { if (game.conn != null) game.conn.setMicrophoneMuted(muted); }
                @Override public float topRowBottom() {
                    return game.modernController != null && game.prefConfig.onscreenController
                            ? game.modernController.topRowBottom() : Float.NaN;
                }
            });
            ((FrameLayout) game.streamView.getParent()).addView(game.micButton, game.micButton.layoutParams());
            game.touchInput.updateMicButton();
            game.conn.setMicrophoneStateListener(() -> game.runOnUiThread(() -> {
                if (!game.isFinishing() && !game.isDestroyed()) {
                    game.touchInput.updateMicButton();
                }
            }));
        }
        if (MenuButton.offered(game)) {
            game.menuButton = new MenuButton(game, new MenuButton.Host() {
                @Override public void open() { game.menuActions.showStreamMenuFromButton(); }
                @Override public float topRowBottom() {
                    return game.modernController != null && game.prefConfig.onscreenController
                            ? game.modernController.topRowBottom() : Float.NaN;
                }
            });
            ((FrameLayout) game.streamView.getParent()).addView(game.menuButton, game.menuButton.layoutParams());
            game.touchInput.updateMenuButton();
        }
        if (game.overlays != null) {
            game.overlays.applyPassiveFrameRateCategory();
        }
        // Always bind UsbDriverService for primary streams so plug-and-play Steam Controller (2026)
        // USB devices work with zero extra settings; UsbDriverService.shouldClaimDevice still gates
        // Xbox/DualSense/Switch Pro behind their existing preferences.
        // The driver's service lives in the main process: a stream in a process of its own never binds it.
        boolean askBluetoothRumble = false;
        if (!DualScreen.isSecond(game.getIntent()) && !SplitScreen.isSide(game.getIntent())
                && game.app.getRole() != NvApp.Role.REMOTE_MONITOR) {
            game.usbDriverReleased = false;
            game.usbDriverServiceBound = game.bindService(
                    new Intent(game, UsbDriverService.class), game.usbDriverServiceConnection, Service.BIND_AUTO_CREATE);
            game.controllerHandler.usbDriverBound = game.usbDriverServiceBound;
            java.util.function.Predicate<android.hardware.usb.UsbDevice> isDeviceForwarded =
                    com.limelight.binding.usb.UsbForwarding::isForwardingDevice;
            game.usbWaveformCompanion = new com.limelight.binding.input.haptics.UsbWaveformCompanion(
                    game,
                    game.controllerHandler,
                    isDeviceForwarded);
            game.usbWaveformCompanion.start();
            game.usbRumbleCompanion = new com.limelight.binding.input.haptics.UsbRumbleCompanion(
                    game,
                    game.controllerHandler,
                    isDeviceForwarded);
            game.usbRumbleCompanion.start();
            if (mediaStream && !game.prefConfig.muteAudio) {
                game.audioHapticsEngine = new com.limelight.binding.audio.AudioHapticsEngine(
                        game, game.controllerHandler);
                game.audioHapticsEngine.updateConfig(new com.limelight.binding.audio.AudioHapticsEngine.Config(
                        game.prefConfig.audioHaptics,
                        game.prefConfig.audioHapticsScene,
                        game.prefConfig.audioHapticsTarget,
                        game.prefConfig.audioHapticsIntensity,
                        game.prefConfig.audioHapticsNoiseGate));
            }
            if (game.prefConfig.sendControllers) {
                if (com.limelight.binding.input.haptics.BluetoothHidRumbleCompanion.isBuildSupported()) {
                    game.btHidRumbleCompanion = new com.limelight.binding.input.haptics.BluetoothHidRumbleCompanion(
                            game, game.controllerHandler);
                    if (com.limelight.binding.input.haptics.BluetoothHidRumbleCompanion.hasPermission(game)) {
                        game.btHidRumbleCompanion.start();
                    }
                }
                game.steamControllerBleManager = new SteamControllerBleManager(
                        game, game.controllerHandler, game.prefConfig.gamepadMotionSensors);
                if (SteamControllerBleManager.hasPermission(game)) {
                    game.steamControllerBleManager.start();
                }
                askBluetoothRumble = true;
            }
        }
        if (mediaStream && !game.decoderRenderer.isAvcSupported()) {
            conn.dismissConnecting();
            com.limelight.ui.UiSoundscape.suspendForStream(game);
            com.limelight.ui.UiSoundscape.releaseForStream(game);
            conn.streamFailed = true;
            conn.setEndedWithError(true);
            game.displayedFailureDialog = true;
            game.streamRecovery.showUnavailableStart(R.string.stream_h264_decoder_missing);
            return true;
        }
        game.renderView.getHolder().addCallback(game);
        game.grabbedInput = true;
        if (askBluetoothRumble) {
            game.bluetoothRumbleQuestion.onStreamStart();
        }
        return true;
    }

    /** Reads the game's cover for {@code screen}, and a small copy for the menu; without a screen only the copy. */
    private static MediaCodecDecoderRenderer createDecoderRenderer(
            Game game, GameConnection conn, ConnectivityManager connMgr,
            boolean willStreamHdr, String glRenderer, boolean mediaStream) {
        MediaCodecDecoderRenderer dr = new MediaCodecDecoderRenderer(
                game, game.prefConfig, new CrashListener() {
                    @Override public void notifyCrash(Exception e) {
                        CrashAccounting.Verdict verdict = CrashAccounting.classify(
                                conn.streamEnding(), conn.isAndroidTv(), game.videoDisplayOff);
                        if (verdict != CrashAccounting.Verdict.COUNT) {
                            LimeLog.warning("Decoder failure not counted as a crash ("
                                    + (verdict == CrashAccounting.Verdict.DISPLAY_LOST ? "display lost" : "stream ending")
                                    + "): " + e);
                            return;
                        }
                        LimeLog.severe("Decoder crash counted: " + e);
                        synchronized (game.tombstonePrefs) {
                            if (game.reportedCrash) return;
                            game.reportedCrash = true;
                            CrashAccounting.recordGiveUp(game.tombstonePrefs, game.getIntent().getStringExtra(Game.EXTRA_PC_UUID));
                        }
                    }
                },
                game.tombstonePrefs.getInt("CrashCount", 0), connMgr.isActiveNetworkMetered(),
                willStreamHdr, glRenderer, game, game.videoOutput.getVideoDisplay(),
                willStreamHdr ? game.videoOutput.refresh.modeHdrTypes(game.videoOutput.getVideoDisplay()) : null);
        dr.setPackedFailureListener(game.streamRecovery::onPackedChromaFailure);
        if (game.usesExternalXrSurface()) {
            dr.setExternalXrSurface(true);
        }
        if (mediaStream) dr.setCoveringSize(game.videoOutput.coveringStreamSize());
        dr.setStreamSizeListener(new MediaCodecDecoderRenderer.StreamSizeListener() {
            @Override public void onStreamSizeChanged(int width, int height) {
                game.runOnUiThread(() -> {
                    game.videoOutput.applyStreamSize(width, height);
                    if (game.usesExternalXrSurface()) {
                        game.onXrVideoSizeChanged(width, height);
                    }
                });
            }
            @Override public void onDecodedSize(int decodedWidth, int decodedHeight, int shownWidth, int shownHeight) {
                game.runOnUiThread(() -> {
                    if (!game.isFinishing() && !game.isDestroyed()) {
                        game.streamView.setDecodedPadding(decodedWidth, decodedHeight, shownWidth, shownHeight);
                        if (game.usesExternalXrSurface() && shownWidth > 0 && shownHeight > 0) {
                            game.onXrVideoSizeChanged(shownWidth, shownHeight);
                        }
                    }
                });
            }
        });
        return dr;
    }

    static void readCoverInto(Game game, GameConnection conn, ConnectingScreen screen) {
        if (screen != null && conn.connectingCover != null) { screen.showCover(conn.connectingCover); return; }
        Intent intent = game.getIntent();
        Bitmap fromStage = screen == null ? null : com.limelight.console.GameLaunchArt.take(intent);
        if (fromStage != null) {
            conn.connectingCover = fromStage;
            screen.showCover(fromStage);
        }
        String uuid = intent.getStringExtra(Game.EXTRA_PC_UUID);
        String art = intent.getStringExtra(Game.EXTRA_APP_ART_KEY);
        if (uuid == null || art == null) return;
        DisplayMetrics window = game.getResources().getDisplayMetrics();
        int menuWidth = game.getResources().getDimensionPixelSize(R.dimen.stream_menu_cover_width);
        int menuHeight = game.getResources().getDimensionPixelSize(R.dimen.stream_menu_cover_height);
        new Thread(() -> {
            File file = new DiskAssetLoader(game).getFile(uuid, art);
            Bitmap cover = file.exists()
                    ? ConnectingScreen.readCover(file.getPath(), window.widthPixels, window.heightPixels) : null;
            if (cover == null) return;
            Bitmap scaledMenu = conn.menuCover == null ? menuCover(cover, menuWidth, menuHeight) : null;
            game.runOnUiThread(() -> {
                if (game.isFinishing() || game.isDestroyed()) {
                    if (scaledMenu != null && scaledMenu != cover) scaledMenu.recycle();
                    cover.recycle();
                    return;
                }
                if (conn.menuCover == null && scaledMenu != null) {
                    conn.menuCover = scaledMenu;
                } else if (scaledMenu != null && scaledMenu != cover) {
                    scaledMenu.recycle();
                }
                boolean shown = fromStage == null && screen != null && !screen.isDismissed();
                if (!game.connected && shown) {
                    conn.connectingCover = cover;
                }
                if (shown) {
                    screen.showCover(cover);
                } else if (conn.menuCover != cover && conn.connectingCover != cover) {
                    cover.recycle();
                }
            });
        }, "Connecting cover").start();
    }

    /** Why the screen gets no HDR, in the mode the stream will use; NONE where it does. */
    static HdrPolicy.Refusal hdrRefusal(Game game, int hostHdrFormats) {
        Display display = game.videoOutput.getVideoDisplay();
        HdrPolicy.Refusal refusal = HdrPolicy.displayRefusal(Build.VERSION.SDK_INT, true,
                game.videoOutput.refresh.streamHdrTypes(display), HdrPolicy.anyModeHdrTypes(display),
                // Masked as the pick is: HLG cannot stand in under "HDR10 only".
                HdrFormatPolicy.masked(hostHdrFormats, game.prefConfig.hdrFormat),
                MediaCodecDecoderRenderer.vulkanSurface(game.prefConfig, false));
        // prepareDisplayForRendering switches to the mode with HDR.
        return refusal == HdrPolicy.Refusal.MODE_WITHOUT_HDR10 && game.videoOutput.refresh.pinHdrMode(display)
                ? HdrPolicy.Refusal.NONE : refusal;
    }

    private static HdrBrightness launchLuminanceWithCalibration(Game game, Display display) {
        HdrCalibrationStore.Volume calibrated = HdrCalibrationStore.getForCurrentDisplay(game);
        if (calibrated != null) {
            return calibrated.toHdrBrightness();
        }
        return GameVideoOutput.launchLuminance(display);
    }

    private static Bitmap menuCover(Bitmap cover, int width, int height) {
        float scale = Math.max((float) width / cover.getWidth(), (float) height / cover.getHeight());
        if (scale >= 1f) return cover;
        try {
            return Bitmap.createScaledBitmap(
                    cover, Math.max(1, Math.round(cover.getWidth() * scale)),
                    Math.max(1, Math.round(cover.getHeight() * scale)), true);
        } catch (OutOfMemoryError e) {
            LimeLog.warning("No memory for the stream menu's cover: " + e);
            return null;
        }
    }
}

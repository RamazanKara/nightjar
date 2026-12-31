package com.limelight;

import com.limelight.binding.video.Android15ArrCompat;
import com.limelight.binding.video.DisplayFrameRatePolicy;
import com.limelight.binding.video.DisplayModeChoice;
import com.limelight.binding.video.DisplayRefreshDiagnostics;
import com.limelight.binding.video.HdrFormatPolicy;
import com.limelight.binding.video.HdrPolicy;
import com.limelight.binding.video.HdrRecomposition;
import com.limelight.binding.video.PerformanceOverlay;
import com.limelight.binding.video.RefreshSwitchDiagnosis;
import com.limelight.binding.video.RefreshSwitchMonitor;
import com.limelight.binding.video.RefusedRefreshRate;
import com.limelight.binding.video.Sdr10Policy;
import com.limelight.binding.video.UpscalingPolicy;
import com.limelight.binding.video.UserLimitProof;
import com.limelight.computers.HostNotices;
import com.limelight.nvstream.http.NvApp;
import com.limelight.nvstream.jni.MoonBridge;
import com.limelight.preferences.PreferenceConfiguration;
import com.limelight.ui.CompositorHeartbeat;
import com.limelight.ui.StreamGlass;
import android.hardware.display.DisplayManager;
import android.os.Build;
import android.os.Looper;
import android.os.SystemClock;
import android.view.Display;
import android.view.Surface;
import android.view.View;
import android.view.ViewGroup;
import android.view.ViewParent;
import android.view.Window;
import android.view.WindowManager;

import androidx.annotation.ChecksSdkIntAtLeast;
import androidx.annotation.RequiresApi;

/** Display refresh-rate selection, surface and content-rate votes, refresh-switch/ARR/HDR/Vulkan status polling, and Vulkan HDR recomposition. */
final class GameVideoRefresh {
    private final Game game;
    private final GameVideoOutput output;

    private final DisplayRefreshDiagnostics displayRefreshDiagnostics = new DisplayRefreshDiagnostics();
    // Follows the content rate measured from the host's frame times (checkbox_content_rate_frame_rate).
    private final DisplayFrameRatePolicy.ContentRateVote contentRateVote =
            new DisplayFrameRatePolicy.ContentRateVote();
    // Tells why the screen did not follow the vote (see RefreshSwitchDiagnosis); created once connected.
    private RefreshSwitchMonitor refreshSwitchMonitor;
    // Fallback recovery for pinned phone displays (e.g. OriginOS/ColorOS AMOLED LTPO) that drop
    // back to 60 Hz after UI views go idle (#168): stage 1 re-applies the pinned mode and frame
    // rate vote; stage 2 starts a UI compositor heartbeat if the display stays dropped or drops again;
    // stage 3 pauses after an ineffective heartbeat and re-arms after REFRESH_RECOVERY_COOLDOWN_MS.
    // Once two such rounds failed, the stream takes a lower rate that fits it (RefusedRefreshRate), if there is one.
    private static final long REFRESH_RECOVERY_COOLDOWN_MS = 18_000L;
    // Once stage 1 brought the rate back and it held this long, a later drop is a new one and starts at stage 1 again.
    private static final long REFRESH_RECOVERY_FORGET_MS = 30_000L;
    private int refreshRecoveryStage;
    private float refreshRecoveryVoteHz;
    private long refreshRecoveryAtMs;
    private boolean refreshRecoveredAfterReapply;
    private long refreshHeldSinceMs = -1L;
    private final RefusedRefreshRate refusedRate = new RefusedRefreshRate();
    CompositorHeartbeat refreshHeartbeat;
    // Android's own refresh rate limit, once it has held a screen below the vote: there it drops a wish above it whole,
    // it doesn't lower it. Votes for that screen stay within it. 0 until then, and for everybody without a limit: a
    // vendor's system can leave an old value in the setting that holds nobody back.
    private float userLimitHz;
    private int userLimitDisplayId = Display.INVALID_DISPLAY;
    // Whether the setting really holds the device's screen: one that ran above it isn't held, whatever keeps it low later.
    // For the whole process, because a reconnect starts a new stream screen, perhaps while the display idles at 60 Hz.
    static UserLimitProof userLimitProof = new UserLimitProof();
    private String callbackProbeTarget;
    private boolean rememberedProbe;
    private long startupDeadlineMs;
    // One GPU composition of the Vulkan renderer's HDR picture each time it starts or the stream comes back to the front,
    // as opening the stream menu gives it: some screens show it as SDR until then (HdrRecomposition).
    private final HdrRecomposition hdrRecomposition = new HdrRecomposition();
    private boolean hdrRecompositionUnavailableLogged;
    private Boolean sdr10LastHostHdr;
    private HdrPolicy.Status lastHdrStatus = HdrPolicy.Status.QUIET;
    private int cachedHdrDisplayId = Display.INVALID_DISPLAY;
    private int[] cachedDisplayHdrTypes;
    private boolean hasCachedDisplayHdrTypes;
    // The mode this stream pins for HDR (pinHdrMode); null where it runs in the mode it would get anyway.
    private Display.Mode hdrPin;

    GameVideoRefresh(Game game, GameVideoOutput output) {
        this.game = game;
        this.output = output;
    }

    private static DisplayModeChoice.Mode choiceOf(Display.Mode mode) {
        return new DisplayModeChoice.Mode(mode.getPhysicalWidth(), mode.getPhysicalHeight(), mode.getRefreshRate());
    }

    private static DisplayModeChoice.Mode[] choicesOf(Display.Mode[] modes) {
        DisplayModeChoice.Mode[] choices = new DisplayModeChoice.Mode[modes.length];
        for (int i = 0; i < modes.length; i++) choices[i] = choiceOf(modes[i]);
        return choices;
    }

    /**
     * Whether HDR depends on the mode the stream picks: Android 14 and later list HDR for each mode, and only a TV or a
     * screen on a cable has modes that differ in it. Not where the TV's own settings keep HDR off.
     */
    @ChecksSdkIntAtLeast(api = Build.VERSION_CODES.UPSIDE_DOWN_CAKE)
    private boolean hdrDependsOnMode(Display display) {
        if (Build.VERSION.SDK_INT < Build.VERSION_CODES.UPSIDE_DOWN_CAKE || game.prefConfig.vrr
                || !(output.isTelevision() || game.externalPresentation != null)) {
            return false;
        }
        boolean hdr = false, sdr = false;
        for (Display.Mode mode : display.getSupportedModes()) {
            if (showsHdr10(mode)) hdr = true;
            else sdr = true;
        }
        return hdr && sdr && (!showsHdr10(display.getMode()) || HdrPolicy.hasHdr10(HdrPolicy.displayHdrTypes(display)));
    }

    /**
     * The mode the stream runs in when HDR has no say. One of the same size is only voted for, not pinned, and Android
     * follows the vote where the switch is seamless or its "Match content frame rate" setting allows every switch.
     */
    @RequiresApi(Build.VERSION_CODES.UPSIDE_DOWN_CAKE)
    private Display.Mode expectedMode(Display display) {
        Display.Mode current = display.getMode();
        Display.Mode chosen = chooseMode(display);
        if (chosen.getPhysicalWidth() != current.getPhysicalWidth()
                || chosen.getPhysicalHeight() != current.getPhysicalHeight()
                || game.getSystemService(DisplayManager.class).getMatchContentFrameRateUserPreference()
                        == DisplayManager.MATCH_CONTENT_FRAMERATE_ALWAYS) {
            return chosen;
        }
        for (float hz : current.getAlternativeRefreshRates()) {
            if (Math.abs(hz - chosen.getRefreshRate()) < 0.01f) return chosen;
        }
        return current;
    }

    /**
     * The kinds of HDR of the mode the stream runs in, which need not be the mode the screen is in now; null where no
     * mode differs in them and the screen itself is to be asked.
     */
    int[] modeHdrTypes(Display display) {
        if (!hdrDependsOnMode(display)) return null;
        return HdrPolicy.effectiveHdrTypes((hdrPin != null ? hdrPin : expectedMode(display)).getSupportedHdrTypes());
    }

    int[] streamHdrTypes(Display display) {
        int[] types = modeHdrTypes(display);
        return types != null ? types : HdrPolicy.displayHdrTypes(display);
    }

    /**
     * Picks another mode of the same size for HDR where the one the stream would run in shows none, perhaps at a lower
     * refresh rate. Only for a player who turned HDR on: Auto never switches a mode for it. False where none fits.
     * From Moonlight V+ (qiin2333, GPL-3.0), commit ff50acee (#502).
     */
    boolean pinHdrMode(Display display) {
        hdrPin = game.prefConfig.hdrChosen && hdrDependsOnMode(display) ? otherHdrMode(display, expectedMode(display)) : null;
        return hdrPin != null;
    }

    /** The stream stopped: the screen goes back to its own mode, though a window on it may stay. */
    void releaseHdrMode() {
        if (hdrPin == null || game.exiting) return;  // A staged exit gives the mode back itself, once the picture is gone.
        hdrPin = null;
        DisplayFrameRatePolicy.applyWindowDisplayMode(output.getVideoWindow(), 0, 0f, false);
    }

    @RequiresApi(Build.VERSION_CODES.UPSIDE_DOWN_CAKE)
    private Display.Mode otherHdrMode(Display display, Display.Mode expected) {
        Display.Mode[] supported = display.getSupportedModes();
        boolean[] hdr = new boolean[supported.length];
        for (int i = 0; i < supported.length; i++) hdr[i] = showsHdr10(supported[i]);
        int chosen = DisplayModeChoice.chooseHdr(choiceOf(expected), choicesOf(supported), hdr,
                game.prefConfig.width, game.prefConfig.height, game.prefConfig.fps,
                PreferenceConfiguration.isNativeResolution(game.prefConfig.width, game.prefConfig.height),
                output.mayReduceRefreshRate());
        return chosen < 0 ? null : supported[chosen];
    }

    /** The mode for the stream's size and rate, without a look at HDR. */
    private Display.Mode chooseMode(Display display) {
        Display.Mode[] supported = display.getSupportedModes();
        int chosen = DisplayModeChoice.choose(choiceOf(display.getMode()), choicesOf(supported),
                game.prefConfig.width, game.prefConfig.height, game.prefConfig.fps, game.prefConfig.vrr,
                PreferenceConfiguration.isNativeResolution(game.prefConfig.width, game.prefConfig.height),
                output.mayReduceRefreshRate());
        return chosen >= 0 ? supported[chosen] : display.getMode();
    }

    @RequiresApi(Build.VERSION_CODES.UPSIDE_DOWN_CAKE)
    private static boolean showsHdr10(Display.Mode mode) {
        return HdrPolicy.hasHdr10(HdrPolicy.effectiveHdrTypes(mode.getSupportedHdrTypes()));
    }

    float prepareDisplayForRendering() {
        Display display = output.getVideoDisplay();
        boolean television = output.isTelevision();
        float displayRefreshRate;
        boolean arrSupported = DisplayFrameRatePolicy.arrDisplay(display);
        game.useArr = DisplayFrameRatePolicy.useAdaptiveRefreshRate(
                Build.VERSION.SDK_INT, game.prefConfig.vrr, arrSupported);
        game.vrrRefreshRate = DisplayFrameRatePolicy.vrrRefreshRate(game.prefConfig.vrr, game.useArr,
                game.requestedFrameRate, game.panelMaxRefreshRate,
                DisplayFrameRatePolicy.maxRefreshRate(display), game.prefConfig.unlockFps);
        if (game.prefConfig.vrr) {
            DisplayFrameRatePolicy.ArrState arr =
                    DisplayFrameRatePolicy.arrState(Build.VERSION.SDK_INT, true, arrSupported);
            LimeLog.info(game.useArr ? "VRR: ARR (Android automatic policy)" : "VRR: max Hz (ARR unavailable: " + arr + ")");
        }

        if (game.useArr && Build.VERSION.SDK_INT >= Build.VERSION_CODES.BAKLAVA) {
            // Leave refresh-rate selection to Android's automatic ARR policy, but disable
            // power-savings frame-rate balancing so One UI / Android 16 ARR does not throttle
            // an active controller-only stream down after ~5 s.
            DisplayFrameRatePolicy.applyWindowDisplayMode(output.getVideoWindow(), 0, 0f, false);
            displayRefreshRate = game.vrrRefreshRate;
        } else {
            Display.Mode currentMode = display.getMode();
            LimeLog.info("Current display mode: " + currentMode.getPhysicalWidth() + "x" +
                    currentMode.getPhysicalHeight() + "x" + currentMode.getRefreshRate());
            for (Display.Mode mode : display.getSupportedModes()) {
                LimeLog.info("Examining display mode: " + mode.getPhysicalWidth() + "x" +
                        mode.getPhysicalHeight() + "x" + mode.getRefreshRate());
            }
            if (!game.streamHdr) hdrPin = null;  // The decoder has none.
            Display.Mode bestMode = hdrPin != null ? hdrPin : chooseMode(display);
            // Only Android 14 and later tell the kinds of HDR of each mode, so only there is one pinned.
            if (hdrPin != null && Build.VERSION.SDK_INT >= Build.VERSION_CODES.UPSIDE_DOWN_CAKE) {
                int pinned = Math.round(hdrPin.getRefreshRate()), expected = Math.round(expectedMode(display).getRefreshRate());
                if (pinned < expected) {
                    game.messages.notice(game.getIntent().getStringExtra(Game.EXTRA_PC_UUID),
                            HostNotices.Notice.HDR_LOWERS_REFRESH, game.getString(R.string.stream_hdr_lowers_refresh,
                                    String.valueOf(pinned), String.valueOf(expected)));
                }
            }
            LimeLog.info("Best display mode: " + bestMode.getPhysicalWidth() + "x" +
                    bestMode.getPhysicalHeight() + "x" + bestMode.getRefreshRate());
            if (hdrPin != null) {
                // Pinned, since a vote names only a rate and could end in a mode without HDR.
                DisplayFrameRatePolicy.applyWindowDisplayMode(output.getVideoWindow(), hdrPin.getModeId(), 0f, false);
            } else {
                DisplayFrameRatePolicy.configureWindowDisplayMode(
                        output.getVideoWindow(), currentMode, bestMode,
                        television, game.externalPresentation != null);
            }
            displayRefreshRate = bestMode.getRefreshRate();
        }
        // VRR asks for the screen's top rate, or the rate chosen in Settings when that is higher,
        // never the current mode's rate the platform happens to list (nightjar#231).
        if (game.prefConfig.vrr) displayRefreshRate = game.vrrRefreshRate;
        applyRequestedFrameRate(game.useArr ? View.REQUESTED_FRAME_RATE_CATEGORY_DEFAULT : displayRefreshRate);
        if (game.useArr) {
            stopRefreshHeartbeat();
            resetRefreshRecovery();
        }
        logDisplayRefreshPolicy(display, arrSupported);

        if (game.prefConfig.upscalingMode == UpscalingPolicy.Mode.OFF) {
            // Keep decoder buffers at stream resolution; the compositor scales them to the view.
            game.renderView.getHolder().setFixedSize(game.prefConfig.width, game.prefConfig.height);
        }
        output.applyVideoScaling();
        game.desiredRefreshRate = displayRefreshRate;
        return television ? displayRefreshRate : Math.min(output.getVideoDisplay().getRefreshRate(), displayRefreshRate);
    }

    void logDisplayRefreshPolicy(Display display) {
        logDisplayRefreshPolicy(display, DisplayFrameRatePolicy.arrDisplay(display));
    }

    void logDisplayRefreshPolicy(Display display, boolean arrSupported) {
        WindowManager.LayoutParams attributes = output.getVideoWindow().getAttributes();
        String changed = displayRefreshDiagnostics.update(Build.VERSION.SDK_INT, display.getDisplayId(),
                display.getMode().getModeId(),
                arrSupported, game.prefConfig.vrr, game.useArr,
                attributes.preferredDisplayModeId,
                attributes.preferredRefreshRate, game.appSurfaceFrameRateVote);
        if (changed != null) LimeLog.info(changed);
    }

    void refreshSurfaceFrameRateVote() {
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.R && game.surfaceCreated && game.videoSurface != null &&
                game.videoSurface.isValid()) {
            voteSurfaceFrameRate(game.videoSurface);
        }
    }

    void voteSurfaceFrameRate(Surface surface) {
        if (game.useArr && Build.VERSION.SDK_INT >= Build.VERSION_CODES.S) {
            // The stream rate, seamless only: ARR's steps are seamless, and a 0 vote would leave
            // the game at Android's 60 Hz default for games (see arrVote). arrHalfRate watches for it.
            int exactRate = game.decoderRenderer == null ? 0 : game.decoderRenderer.getStreamFrameRateMilliHz();
            float streamHz = exactRate > 0 ? exactRate / 1000f : game.prefConfig.fps;
            // Predicted frames take a refresh between two of the stream's
            boolean pyroWave = game.decoderRenderer != null &&
                    (game.decoderRenderer.getActiveVideoFormat() & MoonBridge.VIDEO_FORMAT_MASK_PYROWAVE) != 0;
            boolean twice = game.prefConfig.generatesFrames(pyroWave) && 2f * streamHz <= game.panelMaxRefreshRate + 0.5f;
            float vote = DisplayFrameRatePolicy.arrVote(twice ? 2f * streamHz : streamHz, game.panelMaxRefreshRate);
            DisplayFrameRatePolicy.applyWindowDisplayMode(output.getVideoWindow(), 0, 0f, false);
            stopRefreshHeartbeat();
            resetRefreshRecovery();
            applyRequestedFrameRate(View.REQUESTED_FRAME_RATE_CATEGORY_DEFAULT);
            applySurfaceFrameRate(surface, vote, Surface.CHANGE_FRAME_RATE_ONLY_IF_SEAMLESS);
            output.arrHalfRate.reset();
            LimeLog.info("VRR: ARR vote " + vote + " Hz (stream rate, seamless only)");
            logDisplayRefreshPolicy(output.getVideoDisplay());
            return;
        }

        noteScreenRate(SystemClock.uptimeMillis(), output.getVideoDisplay());
        applySurfaceFrameRate(surface, baseSurfaceFrameRate(), Surface.CHANGE_FRAME_RATE_ALWAYS);
        // The base vote replaced any content rate vote; make it again.
        contentRateVote.invalidate();
        logDisplayRefreshPolicy(output.getVideoDisplay());
    }

    // The rate a VRR stream asks for; the panel maximum until the stream's setup resolved it.
    private float vrrRate() {
        return game.vrrRefreshRate > 0 ? game.vrrRefreshRate : game.panelMaxRefreshRate;
    }

    private float userLimit() {
        Display display = output.getVideoDisplay();
        return userLimitHz > 0f && display != null && display.getDisplayId() == userLimitDisplayId ? userLimitHz : 0f;
    }

    // The lower rate this stream has taken because the screen refused a faster one, else 0.
    private float takenRate() {
        return refusedRate.takenHz(game.prefConfig.fps, output.getVideoDisplay());
    }

    private float rateLimit() {
        float user = userLimit(), taken = takenRate();
        return user > 0f && taken > 0f ? Math.min(user, taken) : Math.max(user, taken);
    }

    private float withinRateLimit(float frameRate) {
        return DisplayFrameRatePolicy.withinUserLimit(frameRate, rateLimit(),
                game.prefConfig.vrr ? 0 : game.prefConfig.fps, output.getVideoDisplay());
    }

    // The vote for the stream before the content rate is known, or when it is not followed.
    private float baseSurfaceFrameRate() {
        // A vote for the stream's own rate would pull the screen off the mode with HDR.
        if (hdrPin != null) return hdrPin.getRefreshRate();
        return withinRateLimit(wantedSurfaceFrameRate());
    }

    private float wantedSurfaceFrameRate() {
        float desiredFrameRate;

        // Android will pick the lowest matching refresh rate for a given frame rate value, so we want
        // to report the true FPS value if refresh rate reduction is enabled. We also report the true
        // FPS value if there's no suitable matching refresh rate. In that case, Android could try to
        // select a lower refresh rate that avoids uneven pull-down (ex: 30 Hz for a 60 FPS stream on
        // a display that maxes out at 50 Hz).
        if (game.prefConfig.vrr) {
            desiredFrameRate = vrrRate();
        }
        else if (output.mayReduceRefreshRate() || game.desiredRefreshRate < game.prefConfig.fps) {
            int exactRate = game.decoderRenderer == null ? 0 : game.decoderRenderer.getStreamFrameRateMilliHz();
            desiredFrameRate = exactRate > 0 ? exactRate / 1000f : game.prefConfig.fps;
        }
        else {
            // Otherwise, we will pretend that our frame rate matches the refresh rate we picked in
            // prepareDisplayForRendering(). This will usually be the highest refresh rate that our
            // frame rate evenly divides into, which ensures the lowest possible display latency.
            desiredFrameRate = game.desiredRefreshRate;
        }
        return desiredFrameRate;
    }

    private void applySurfaceFrameRate(Surface surface, float frameRate, int changeStrategy) {
        // Tell the OS about our frame rate to allow it to adapt the display refresh rate appropriately
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.S) {
            // The stream's own vote changes the rate even if it's not seamless, since on TVs and
            // external outputs prepareDisplayForRendering() will not set the display mode on S+ if
            // it only differs by the refresh rate. It depends on us to trigger the switch here.
            surface.setFrameRate(frameRate,
                    Surface.FRAME_RATE_COMPATIBILITY_FIXED_SOURCE,
                    changeStrategy);
            game.appSurfaceFrameRateVote = frameRate;
            output.appSurfaceSeamlessOnly = changeStrategy == Surface.CHANGE_FRAME_RATE_ONLY_IF_SEAMLESS;
        }
        else if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.R) {
            // No strategy on API 30: the two-argument vote only ever switches seamlessly.
            surface.setFrameRate(frameRate,
                    Surface.FRAME_RATE_COMPATIBILITY_FIXED_SOURCE);
            game.appSurfaceFrameRateVote = frameRate;
            output.appSurfaceSeamlessOnly = true;
        }
        if (!game.useArr) {
            applyRequestedFrameRate(frameRate);
            syncWindowDisplayMode(frameRate, output.appSurfaceSeamlessOnly);
        }
    }

    private void applyRequestedFrameRate(float frameRate) {
        if (Build.VERSION.SDK_INT < Build.VERSION_CODES.VANILLA_ICE_CREAM) return;
        if (game.renderView != null) {
            game.renderView.setVideoRequestedFrameRate(frameRate);
        }
        Window window = output.getVideoWindow();
        View decor = window == null ? null : window.getDecorView();
        if (decor != null) {
            decor.setRequestedFrameRate(frameRate);
        }
        if (refreshHeartbeat != null) {
            refreshHeartbeat.setRequestedFrameRate(frameRate);
        }
        if (game.overlays != null) {
            game.overlays.applyPassiveFrameRateCategory();
        }
    }

    void syncWindowDisplayMode(float targetHz, boolean seamlessOnly) {
        DisplayFrameRatePolicy.syncWindowDisplayMode(output.getVideoWindow(), output.getVideoDisplay(),
                targetHz, rateLimit(), output.mayReduceRefreshRate(), seamlessOnly, game.useArr,
                output.isTelevision(), game.externalPresentation != null,
                Build.VERSION.SDK_INT >= Build.VERSION_CODES.O && game.isInPictureInPictureMode());
    }

    void startRefreshSwitchPolling() {
        if (refreshSwitchMonitor == null) {
            refreshSwitchMonitor = new RefreshSwitchMonitor(game);
        }
        refreshSwitchMonitor.watchUserLimit();
        if (game.videoSurface != null && game.videoSurface.isValid()) {
            // Re-apply the surface frame-rate vote after Vulkan/PyroWave swapchain creation binds the ANativeWindow (nightjar#168).
            voteSurfaceFrameRate(game.videoSurface);
        }
        // Adding a new composition layer several seconds into playback can interrupt the picture.
        // Only retry at startup after this exact output has already recovered in two streams.
        // Exclude recoveries that follow a later mode switch or judder episode.
        startupDeadlineMs = SystemClock.uptimeMillis() + 15_000;
        if ("auto".equals(output.compositorDebugMode()) && !output.keepsLayerOverVideo()) {
            String target = tvCompositorTarget();
            if (target != null && TvCompositorHistory.proven(game.tombstonePrefs, target, System.currentTimeMillis())
                    && game.decoderRenderer.startRememberedCompositorProbe()) {
                callbackProbeTarget = target;
                rememberedProbe = true;
                output.setAutoCompositorKeepalive(true);
            }
        } else {
            if (output.keepsLayerOverVideo()) game.decoderRenderer.keepCompositorLayerFromStart();
            output.updateCompositorHeartbeat();
        }
        game.bitrateHandler.removeCallbacks(output.pollRefreshSwitch);
        game.bitrateHandler.postDelayed(output.pollRefreshSwitch, 1000);
    }

    void stopRefreshSwitchPolling() {
        callbackProbeTarget = null;
        rememberedProbe = false;
        game.bitrateHandler.removeCallbacks(output.pollRefreshSwitch);
        output.clearAutoCompositorKeepalive();
        stopRefreshHeartbeat();
        resetRefreshRecovery();
        if (refreshSwitchMonitor != null) {
            refreshSwitchMonitor.stopWatchingUserLimit();
            refreshSwitchMonitor.poll(0, null, null, false, 0f);
            refreshSwitchMonitor = null;
        }
        output.arrHalfRate.reset();
        invalidateHdrCapabilitiesCache(Display.INVALID_DISPLAY);
        game.messages.status("refresh", null);
        game.messages.status("arr", null);
        game.messages.status("hdr", null);
    }

    void pollRefreshSwitchTick() {
        checkRefreshSwitch();
        checkArrRate();
        checkHdrStatus();
        checkHdrRecomposition();
        checkVulkanPace();
        checkCompositorWatch();
    }

    // When the screen has stayed off the rate voted for, says why on the overlay's status line
    // and, on pinned non-ARR non-TV displays, attempts pin re-application and UI heartbeat recovery.
    private void checkRefreshSwitch() {
        if (refreshHeartbeat != null && !canKeepRefreshHeartbeat()) {
            stopRefreshHeartbeat();
        }
        if (refreshSwitchMonitor == null) return;
        long nowMs = SystemClock.uptimeMillis();
        Display display = output.getVideoDisplay();
        noteScreenRate(nowMs, display);
        if (userLimit() > 0f) keepUserLimit(userLimitProof.limitHz(), display);
        Float voteHz = game.surfaceCreated && !game.useArr ? game.appSurfaceFrameRateVote : null;
        if (voteHz != null && voteHz > 0f && display != null &&
                refusedRate.look(nowMs, voteHz, game.prefConfig.fps, display)) {
            refreshSurfaceFrameRateVote();
            voteHz = game.appSurfaceFrameRateVote;
        }
        String text = refreshSwitchMonitor.poll(nowMs, display, voteHz, output.appSurfaceSeamlessOnly, userLimitProof.limitHz());
        RefreshSwitchDiagnosis.Result settled = refreshSwitchMonitor.lastSettled();
        if (text == null && voteHz != null && userLimit() > 0f && Math.abs(voteHz - baseSurfaceFrameRate()) < 0.01f) {
            // The screen follows the lower vote now. Why it's lower, and the way out, stay on the status line, but not
            // while the vote follows the game: that one is lower for the game's sake.
            text = refreshSwitchMonitor.userLimitText(display, wantedSurfaceFrameRate(), userLimit());
        }
        if (game.messages.status("refresh", text)) game.overlays.updatePerformanceOverlay();
        if (settled != null && settled.cause == RefreshSwitchDiagnosis.Cause.USER_LIMIT &&
                userLimitProof.holds(settled.limitHz, settled.activeHz)) {
            keepUserLimit(settled.limitHz, display);
            return;
        }
        recoverPinnedRefresh(nowMs, display, voteHz, settled);
    }

    private void noteScreenRate(long nowMs, Display display) {
        if (display == null) return;
        // Newer Android doesn't hold external screens to the user's limit.
        boolean external = game.externalPresentation != null || display.getDisplayId() != Display.DEFAULT_DISPLAY;
        float limit = refreshSwitchMonitor == null ? RefreshSwitchMonitor.userLimitHz(game) : refreshSwitchMonitor.userLimitHz();
        userLimitProof.note(nowMs, external, limit, display.getMode().getRefreshRate());
    }

    /** Votes again when the limit is new, or was changed while the stream runs. */
    private void keepUserLimit(float limitHz, Display display) {
        if (display == null || limitHz == userLimit()) return;
        userLimitHz = limitHz;
        userLimitDisplayId = display.getDisplayId();
        refreshSurfaceFrameRateVote();
        LimeLog.info("Android's refresh rate limit: " + (limitHz > 0f ? limitHz + " Hz" : "none") + ", vote now " +
                game.appSurfaceFrameRateVote + " Hz, without a limit " + wantedSurfaceFrameRate() + " Hz");
    }

    boolean canKeepRefreshHeartbeat() {
        return game.connected && game.foreground && !game.isFinishing() && !game.isDestroyed()
                && !game.useArr
                && (game.app == null || game.app.getRole() != NvApp.Role.INPUT_ONLY)
                && (Build.VERSION.SDK_INT < Build.VERSION_CODES.O || !game.isInPictureInPictureMode());
    }

    private boolean canRecoverPinnedRefresh(RefreshSwitchDiagnosis.Result settled) {
        if (settled == null || output.appSurfaceSeamlessOnly || !canKeepRefreshHeartbeat()) return false;
        if (settled.activeHz >= settled.voteHz - 0.5f) return false;
        if (!game.prefConfig.vrr) {
            int exactRate = game.decoderRenderer == null ? 0 : game.decoderRenderer.getStreamFrameRateMilliHz();
            float streamHz = exactRate > 0 ? exactRate / 1000f : game.prefConfig.fps;
            if (streamHz > 0f && settled.activeHz >= streamHz - 0.5f &&
                    DisplayModeChoice.isRefreshRateGoodMatch(settled.activeHz, Math.round(streamHz))) {
                // Already at a clean multiple of the stream rate (e.g. 60 Hz for 60 fps on a 120 Hz
                // OEM panel): fighting the OS back to 120 Hz only causes 120<->60 Hz oscillation (#168).
                return false;
            }
        }
        if (settled.cause != RefreshSwitchDiagnosis.Cause.UNEXPLAINED &&
                settled.cause != RefreshSwitchDiagnosis.Cause.NEEDS_MATCH_SETTING) {
            return false;
        }
        return DisplayFrameRatePolicy.syncsWindowDisplayModeWithVote(
                game.useArr, output.isTelevision(), game.externalPresentation != null);
    }

    private void recoverPinnedRefresh(long nowMs, Display display, Float voteHz, RefreshSwitchDiagnosis.Result settled) {
        if (voteHz == null || voteHz <= 0f || takenRate() > 0f) {
            stopRefreshHeartbeat();
            resetRefreshRecovery();
            return;
        }
        if (refreshRecoveryVoteHz > 0f && Math.abs(voteHz - refreshRecoveryVoteHz) > 0.01f) {
            stopRefreshHeartbeat();
            resetRefreshRecovery();
        }
        if (refreshRecoveryStage == 3) {
            if (nowMs - refreshRecoveryAtMs < REFRESH_RECOVERY_COOLDOWN_MS) {
                return;
            }
            refreshRecoveryStage = 0;
            refreshRecoveryAtMs = 0L;
            refreshRecoveredAfterReapply = false;
            LimeLog.info("Refresh drop recovery: cooldown elapsed, re-arming recovery for " + voteHz + " Hz");
        }
        if (refreshRecoveryStage != 1 || display == null ||
                !RefreshSwitchDiagnosis.holds(voteHz, display.getMode().getRefreshRate())) {
            refreshHeldSinceMs = -1L;
        } else if (settled == null) {
            refreshRecoveredAfterReapply = true;
            if (refreshHeldSinceMs < 0L) refreshHeldSinceMs = nowMs;
            if (nowMs - refreshHeldSinceMs >= REFRESH_RECOVERY_FORGET_MS) {
                resetRefreshRecovery();
                LimeLog.info("Refresh drop recovery: the display held " + voteHz + " Hz, the next drop starts over");
            }
        }
        if (settled == null) return;
        if (!canRecoverPinnedRefresh(settled)) return;
        if (refreshRecoveryStage == 0) {
            reapplyPinnedDisplayMode(voteHz);
            refreshRecoveryStage = 1;
            refreshRecoveryVoteHz = voteHz;
            refreshRecoveryAtMs = nowMs;
            refreshRecoveredAfterReapply = false;
            LimeLog.info("Refresh drop recovery: re-applying pinned display mode for " + voteHz + " Hz");
        } else if ((refreshRecoveryStage == 1 &&
                (refreshRecoveredAfterReapply || nowMs - refreshRecoveryAtMs >= RefreshSwitchDiagnosis.Watcher.SETTLE_MS)) ||
                (refreshRecoveryStage == 2 && refreshHeartbeat == null)) {
            startRefreshHeartbeat(voteHz, nowMs);
        } else if (refreshRecoveryStage == 2 && refreshHeartbeat != null &&
                nowMs - refreshRecoveryAtMs >= RefreshSwitchDiagnosis.Watcher.SETTLE_MS) {
            // The system policy ignored or overrode even the active Choreographer heartbeat (e.g.
            // OriginOS LTPO 60 Hz lock without touch, nightjar#168): pause and retry after cooldown
            // instead of either spinning constantly or giving up for the entire session.
            stopRefreshHeartbeat();
            refreshRecoveryStage = 3;
            refreshRecoveryAtMs = nowMs;
            LimeLog.info("Refresh drop recovery: pausing UI compositor heartbeat after the display remained at " +
                    settled.activeHz + " Hz (vote " + voteHz + " Hz)");
            takeLowerRate(voteHz, display);
        }
    }

    private void takeLowerRate(float refusedHz, Display display) {
        if (game.prefConfig.vrr) return;  // It asks for the screen's top rate, whatever the stream's is.
        float takenHz = refusedRate.tryFailed(refusedHz, game.prefConfig.fps, display);
        if (takenHz <= 0f) return;
        refreshSurfaceFrameRateVote();
        LimeLog.info("Refresh drop recovery: the screen doesn't stay at " + refusedHz + " Hz, asking for " + takenHz +
                " Hz until the stream ends");
    }

    private void reapplyPinnedDisplayMode(float voteHz) {
        syncWindowDisplayMode(voteHz, false);
        Window window = output.getVideoWindow();
        if (window != null) {
            // Re-commit attributes even when preferredDisplayModeId is unchanged so the window manager
            // re-evaluates the pinned mode after an OEM idle refresh drop.
            window.setAttributes(window.getAttributes());
        }
        if (game.videoSurface != null && game.videoSurface.isValid()) {
            applySurfaceFrameRate(game.videoSurface, voteHz, Surface.CHANGE_FRAME_RATE_ALWAYS);
        } else {
            applyRequestedFrameRate(voteHz);
        }
    }

    private void startRefreshHeartbeat(float voteHz, long nowMs) {
        if (Looper.myLooper() != Looper.getMainLooper()) {
            game.runOnUiThread(() -> startRefreshHeartbeat(voteHz, nowMs));
            return;
        }
        if (!canKeepRefreshHeartbeat()) return;
        ViewParent parent = game.renderView == null ? null : game.renderView.getParent();
        ViewGroup holder = parent instanceof ViewGroup ? (ViewGroup) parent : null;
        if (holder == null) return;
        if (refreshHeartbeat != null && refreshHeartbeat.holder() != holder) {
            refreshHeartbeat.stop();
            refreshHeartbeat = null;
        }
        if (refreshHeartbeat == null) {
            output.updateCompositorHeartbeat();
            refreshHeartbeat = CompositorHeartbeat.forRefreshRecovery(holder);
            refreshHeartbeat.setRequestedFrameRate(voteHz);
            refreshHeartbeat.start();
            output.updateCompositorHeartbeat();
            LimeLog.info("Refresh drop recovery: starting UI compositor heartbeat to hold " + voteHz + " Hz");
        }
        refreshRecoveryStage = 2;
        refreshRecoveryAtMs = nowMs;
        reapplyPinnedDisplayMode(voteHz);
    }

    void stopRefreshHeartbeat() {
        if (refreshHeartbeat == null) return;
        if (Looper.myLooper() != Looper.getMainLooper()) {
            game.runOnUiThread(this::stopRefreshHeartbeat);
            return;
        }
        refreshHeartbeat.stop();
        refreshHeartbeat = null;
        output.updateCompositorHeartbeat();
    }

    private void resetRefreshRecovery() {
        refreshRecoveryStage = 0;
        refreshRecoveryVoteHz = 0f;
        refreshRecoveryAtMs = 0L;
        refreshRecoveredAfterReapply = false;
        refreshHeldSinceMs = -1L;
    }

    // Under ARR the refresh switch check above cannot tell what the screen runs at, so watch what it
    // shows: about half the rendered frames for 3 s, with the display at about half the stream rate,
    // means Android holds the stream at half its rate.
    private void checkArrRate() {
        if (!game.useArr || game.decoderRenderer == null) return;
        float[] rates = game.decoderRenderer.getFrameRates();
        float rendered = PerformanceOverlay.renderedFps(rates);
        float presented = PerformanceOverlay.presentedFps(rates);
        Display display = output.getVideoDisplay();
        float displayHz = display == null ? 0 : display.getRefreshRate();
        int exactRate = game.decoderRenderer.getStreamFrameRateMilliHz();
        float streamHz = exactRate > 0 ? exactRate / 1000f : game.prefConfig.fps;
        boolean was = output.arrHalfRate.flagged();
        boolean flagged = output.arrHalfRate.update(SystemClock.uptimeMillis(), rendered, presented, displayHz, streamHz);
        if (flagged && !was) {
            LimeLog.warning("VRR: ARR shows " + presented + " of " + rendered + " fps rendered for " +
                    DisplayFrameRatePolicy.ArrHalfRateCheck.HOLD_MS / 1000 +
                    " s, display at " + displayHz + " Hz: the screen is held at half the stream rate (vote " +
                    game.appSurfaceFrameRateVote + " Hz)");
        } else if (!flagged && was) {
            LimeLog.info("VRR: ARR shows the rendered frames again (" + presented + " of " + rendered + " fps)");
        }
        String text = flagged ? game.getString(R.string.stream_vrr_arr_half_rate, Math.round(presented), Math.round(rendered)) : null;
        if (game.messages.status("arr", text)) game.overlays.updatePerformanceOverlay();
    }

    // Render through Vulkan can't keep up on this display: say so once per PC and on the status line.
    // The renderer stays on and the setting stays; turning it off is the user's choice.
    private void checkVulkanPace() {
        if (game.decoderRenderer != null && game.decoderRenderer.takeVulkanBehind()) {
            game.overlays.hostNotice(HostNotices.Notice.VULKAN_BEHIND, R.string.stream_vulkan_behind);
        }
    }

    /**
     * The output {@link TvCompositorHistory} remembers, null when nothing can be learned or used now. The firmware is
     * in it because an update can bring another display software, the mode because the TV composes each in its own way
     * (size and rate; its id is only a number that can change). The app's version is not: every remembered start is
     * checked with fresh callbacks, and an app update must not ask for the evidence again.
     */
    private String tvCompositorTarget() {
        if (Build.VERSION.SDK_INT < Build.VERSION_CODES.Q || game.tombstonePrefs == null
                || game.decoderRenderer == null || game.renderView == null || !game.surfaceCreated
                || !game.connected || !game.foreground || game.isInPictureInPictureMode()
                || game.externalPresentation != null || game.app == null || game.app.getRole() != NvApp.Role.STREAM
                || refreshHeartbeat != null || (game.overlays != null && game.overlays.isPerformanceOverlayVisible())
                || !output.isTelevision() || game.tombstonePrefs.getInt("CrashCount", 0) != 0) return null;
        android.view.SurfaceView surface = game.renderView.getSurfaceView();
        android.view.SurfaceControl control = surface == null ? null : surface.getSurfaceControl();
        if (control == null || !control.isValid()) return null;
        String decoder = game.decoderRenderer.directCompositorTarget();
        Display display = output.getVideoDisplay();
        if (decoder == null || display == null || !display.isValid()
                || display.getDisplayId() != Display.DEFAULT_DISPLAY) return null;
        Display.Mode mode = display.getMode();
        return Build.FINGERPRINT + "|" + mode.getPhysicalWidth() + "x" + mode.getPhysicalHeight() + "@" + mode.getRefreshRate()
                + "|" + decoder;
    }

    private boolean transparentLayerRunning() {
        CompositorHeartbeat layer = output.compositorHeartbeat;
        return layer != null && layer.running() && layer.usesSurfaceControl();
    }

    private void checkCompositorWatch() {
        if (game.decoderRenderer == null || !game.connected || game.isDestroyed()
                || (game.app != null && game.app.getRole() == NvApp.Role.INPUT_ONLY)) {
            return;
        }
        android.view.SurfaceView surfaceView = game.renderView == null ? null : game.renderView.getSurfaceView();
        if (!game.foreground || game.isInPictureInPictureMode() || (surfaceView != null && !game.surfaceCreated)) {
            game.decoderRenderer.resetCompositorWatchWindow();
            if (!game.decoderRenderer.isCompositorKeepaliveLockedOn()) {
                output.clearAutoCompositorKeepalive();
            }
            return;
        }
        boolean overlayVisible = (game.overlays != null && game.overlays.isPerformanceOverlayVisible())
                || refreshHeartbeat != null;
        boolean steady = output.keepsLayerOverVideo();
        if (steady || !"auto".equals(output.compositorDebugMode())) {
            // Beside a layer that stays, the watch only says what it sees.
            game.decoderRenderer.pollCompositorKeepaliveAction(overlayVisible, !steady);
            logCompositorWatchEvents();
            output.updateCompositorHeartbeat();
            return;
        }
        if (rememberedProbe && (!transparentLayerRunning() || !callbackProbeTarget.equals(tvCompositorTarget()))) {
            if (!transparentLayerRunning()) TvCompositorHistory.forget(game.tombstonePrefs, callbackProbeTarget);
            game.decoderRenderer.resetCompositorWatchWindow();
            output.clearAutoCompositorKeepalive();
            rememberedProbe = false;
            callbackProbeTarget = null;
        }
        int action = game.decoderRenderer.pollCompositorKeepaliveAction(overlayVisible, false);
        logCompositorWatchEvents();
        if (action == com.limelight.binding.video.CompositorWatch.ACTION_PULSE) {
            output.pulseCompositorKeepalive(500L);
        } else if (action == com.limelight.binding.video.CompositorWatch.ACTION_KEEP_ON) {
            if (!output.surfaceControlKeepaliveTried && SystemClock.uptimeMillis() < startupDeadlineMs) {
                callbackProbeTarget = tvCompositorTarget();
            }
            output.setAutoCompositorKeepalive(true);
        } else if (action == com.limelight.binding.video.CompositorWatch.ACTION_STOP) {
            // A display change or a decoder restart also ends the probe, and says nothing against the record.
            if (rememberedProbe && game.decoderRenderer.rememberedCompositorProbeFailed()) {
                TvCompositorHistory.forget(game.tombstonePrefs, callbackProbeTarget);
            }
            if (overlayVisible || rememberedProbe) {
                output.clearAutoCompositorKeepalive();
            } else {
                output.setAutoCompositorKeepalive(false);
            }
            callbackProbeTarget = null;
            rememberedProbe = false;
        } else if (callbackProbeTarget != null && game.decoderRenderer.isCompositorKeepaliveLockedOn()) {
            if (!rememberedProbe && game.decoderRenderer.isCallbackRecoveryLocked()
                    && transparentLayerRunning() && callbackProbeTarget.equals(tvCompositorTarget())) {
                TvCompositorHistory.recordRecovery(game.tombstonePrefs, callbackProbeTarget, System.currentTimeMillis());
            }
            callbackProbeTarget = null;
            rememberedProbe = false;
        }
    }

    private void logCompositorWatchEvents() {
        String event;
        while ((event = game.decoderRenderer.takeCompositorWatchEvent()) != null) {
            LimeLog.info(event);
        }
    }

    /** The stream window is in front again (onResume). */
    void armHdrRecomposition() {
        hdrRecomposition.arm();
    }

    void checkHdrRecomposition() {
        if (game.decoderRenderer == null || Build.VERSION.SDK_INT < Build.VERSION_CODES.S) return;
        boolean inFront = game.foreground && game.hasWindowFocus() && game.streamMenu == null &&
                game.externalPresentation == null && !game.isInPictureInPictureMode();
        if (!hdrRecomposition.take(game.decoderRenderer.isVulkanHdrOutput(), inFront)) return;
        if (StreamGlass.recompose(game, HdrRecomposition.DURATION_MS)) {
            hdrRecompositionUnavailableLogged = false;
            LimeLog.info("Vulkan HDR output: one GPU composition asked of the system");
        } else {
            hdrRecomposition.arm();
            if (!hdrRecompositionUnavailableLogged) {
                hdrRecompositionUnavailableLogged = true;
                LimeLog.info("Vulkan HDR output: no GPU composition asked, the system's window blur is off");
            }
        }
    }

    void invalidateHdrCapabilitiesCache(int displayId) {
        if (displayId == Display.INVALID_DISPLAY || displayId == cachedHdrDisplayId) {
            cachedHdrDisplayId = Display.INVALID_DISPLAY;
            cachedDisplayHdrTypes = null;
            hasCachedDisplayHdrTypes = false;
        }
    }

    private int[] displayHdrTypes(Display display) {
        if (display == null) return null;
        int displayId = display.getDisplayId();
        if (hasCachedDisplayHdrTypes && displayId == cachedHdrDisplayId) {
            return cachedDisplayHdrTypes;
        }
        int[] types = HdrPolicy.displayHdrTypes(display);
        cachedHdrDisplayId = displayId;
        cachedDisplayHdrTypes = types;
        hasCachedDisplayHdrTypes = true;
        return types;
    }

    // HDR was granted and then not delivered: say so on the status line for as long as it lasts,
    // and log it. A refusal before the stream is already noted by refuseHdr, not repeated here.
    void checkHdrStatus() {
        String text = null;
        if (game.streamHdr && game.decoderRenderer != null) {
            int format = game.decoderRenderer.getActiveVideoFormat();
            HdrPolicy.Status status = format == 0 ? HdrPolicy.Status.WAITING : HdrPolicy.drawnStatus(HdrPolicy.status(true,
                    (format & MoonBridge.VIDEO_FORMAT_MASK_10BIT) != 0, game.decoderRenderer.getHostHdrReport(),
                    game.decoderRenderer.getHdrMetadataState(), game.decoderRenderer.getDecodedTransfer(),
                    game.decoderRenderer.getStreamTransfer(), HdrPolicy.hlgOnly(displayHdrTypes(output.getVideoDisplay()))),
                    game.decoderRenderer.isVulkanHdrToneMapped());
            int res = Game.hdrStatusText(status, game.decoderRenderer.isPyroWaveHlgNeedingHostUpdate(),
                    game.decoderRenderer.isPyroWaveHlgRefusedByDisplay());
            if (status == HdrPolicy.Status.SHOWN_AS_SDR) {
                text = game.getString(res, HdrFormatPolicy.baseLayerName(game.decoderRenderer.getAnnouncedHdrFormat()));
            } else if (res != 0) {
                text = game.getString(res);
            }
            // The window took HLG before the stream but does not show it as HLG (the renderer and
            // MediaCodecDecoderRenderer log why).
            if (game.decoderRenderer.isPyroWaveHlgLost()) text = game.getString(R.string.stream_hdr_pyrowave_hlg_lost);
            // Plain words, once per PC, for what the Vulkan renderer cannot show of this screen's HDR.
            boolean forFrameWarp = game.decoderRenderer.vulkanForFrameWarp();
            int limit = Game.vulkanHdrLimitText(game.decoderRenderer.takeVulkanHdrLimit(), forFrameWarp);
            // Motion cover and frame generation bring the renderer the same way.
            if (limit != 0 && forFrameWarp && !game.prefConfig.frameWarp) {
                limit = game.prefConfig.motionCover ? R.string.stream_hdr_motion_cover_no_dolby_vision :
                        R.string.stream_hdr_frame_generation_no_dolby_vision;
            }
            if (limit != 0) {
                game.overlays.hostNotice(forFrameWarp ? HostNotices.Notice.FRAME_WARP_HDR_LIMIT :
                        HostNotices.Notice.VULKAN_HDR_LIMIT, limit);
            }
            // Once per stream on the status line (and once per PC as a message): the output window
            // refused HDR10+, so the picture keeps HDR10's static metadata alone.
            if (game.decoderRenderer.takeVulkanHdr10PlusRefused()) {
                LimeLog.warning("HDR10+ refused by the Vulkan renderer's window");
                game.overlays.hostNotice(HostNotices.Notice.VULKAN_HDR10_PLUS_REFUSED, R.string.stream_hdr_vulkan_no_hdr10_plus);
            }
            // And for what PyroWave cannot carry; Dolby Vision names what the stream is instead.
            int pyroWaveLimit = Game.pyroWaveHdrLimitText(game.decoderRenderer.takePyroWaveHdrLimit());
            if (pyroWaveLimit != 0) {
                game.messages.notice(game.getIntent().getStringExtra(Game.EXTRA_PC_UUID), HostNotices.Notice.PYROWAVE_HDR_LIMIT,
                        game.getString(pyroWaveLimit, HdrFormatPolicy.baseLayerName(game.decoderRenderer.getAnnouncedHdrFormat())));
            }
            if (status != lastHdrStatus) {
                lastHdrStatus = status;
                if (res != 0) LimeLog.warning("HDR requested but " + status);
            }
        }
        if (game.streamSdr10 && game.decoderRenderer != null) {
            int format = game.decoderRenderer.getActiveVideoFormat();
            boolean tenBit = (format & MoonBridge.VIDEO_FORMAT_MASK_10BIT) != 0;
            Boolean report = game.decoderRenderer.getHostHdrReport();
            if (Sdr10Policy.status(tenBit, report) == Sdr10Policy.Status.HOST_HDR) {
                text = game.getString(R.string.stream_sdr10_host_hdr);
            }
            Sdr10Policy.HostHdrStep step = Sdr10Policy.hostHdrStep(tenBit, report, sdr10LastHostHdr);
            if (step == Sdr10Policy.HostHdrStep.SAY) {
                LimeLog.warning("10-bit SDR requested but the PC sends HDR");
                game.overlays.hostNotice(HostNotices.Notice.SDR10_HOST_HDR, R.string.stream_sdr10_host_hdr);
            } else if (step == Sdr10Policy.HostHdrStep.REARM) {
                // The PC's display is in SDR now; if it goes to HDR again, say so again.
                HostNotices.reset(game, game.getIntent().getStringExtra(Game.EXTRA_PC_UUID), HostNotices.Notice.SDR10_HOST_HDR);
            }
            if (tenBit && report != null) sdr10LastHostHdr = report;
        }
        if (game.messages.status("hdr", text)) game.overlays.updatePerformanceOverlay();
        output.updateHdrMaxBrightness();
        output.updateHdrWindowColorMode();
        output.sampleHdrDiagnostics();
    }

    private boolean followsContentRate() {
        return DisplayFrameRatePolicy.followsContentRate(Build.VERSION.SDK_INT,
                game.prefConfig.contentRateFrameRate,
                MoonBridge.hostSupportsControlMessage(MoonBridge.CONTROL_MESSAGE_CLOCK_SYNC),
                game.useArr, game.prefConfig.vrr);
    }

    // Moves the surface's frame rate vote to the rate the game presents at once that held steady,
    // seamless modes only, so a vote never blanks the screen during the stream.
    void voteContentRate() {
        if (!game.surfaceCreated || game.videoSurface == null || !game.videoSurface.isValid() || game.decoderRenderer == null ||
                hdrPin != null || !followsContentRate()) {
            return;
        }
        long now = SystemClock.uptimeMillis();
        int contentMilliHz = game.decoderRenderer.getContentRateMilliHz();
        if (contentRateVote.withdraw(now, contentMilliHz)) {
            // The game no longer holds a rate: back to the vote the stream would make.
            if (keepsVrrVote(baseSurfaceFrameRate())) return;
            applySurfaceFrameRate(game.videoSurface, baseSurfaceFrameRate(), Surface.CHANGE_FRAME_RATE_ONLY_IF_SEAMLESS);
            LimeLog.info("Content frame rate vote withdrawn");
            logDisplayRefreshPolicy(output.getVideoDisplay());
            return;
        }
        float contentHz = contentRateVote.next(now, contentMilliHz);
        if (contentHz <= 0) return;
        // With VRR (no ARR here) the base vote is the panel maximum. With a lower refresh rate allowed
        // the vote is as without VRR. Otherwise it goes lower only when the game's rate would judder at
        // the maximum, to a seamless multiple of it: even frame timing for a little more wait for the
        // next refresh (about 1.4 ms on average for 90 Hz instead of 120, not measured).
        float vote = game.prefConfig.vrr ?
                DisplayFrameRatePolicy.vrrContentVote(contentHz, withinRateLimit(vrrRate()),
                        output.mayReduceRefreshRate(),
                        DisplayFrameRatePolicy.seamlessRates(output.getVideoDisplay())) :
                DisplayFrameRatePolicy.contentVote(contentHz,
                        baseSurfaceFrameRate(), output.mayReduceRefreshRate(), withinRateLimit(game.panelMaxRefreshRate));
        if (keepsVrrVote(vote)) return;
        applySurfaceFrameRate(game.videoSurface, vote, Surface.CHANGE_FRAME_RATE_ONLY_IF_SEAMLESS);
        LimeLog.info("Content frame rate vote: " + vote + " Hz (game at " + contentHz + " Hz)");
        logDisplayRefreshPolicy(output.getVideoDisplay());
    }

    /** Structured display-pacing and OEM 60 Hz clamp diagnostic for Stream Doctor 2.0 (#116, #168, #197). */
    Android15ArrCompat.DisplayPacingSignal displayPacingSignal() {
        Display display = output.getVideoDisplay();
        float activeHz = display == null ? 0f : display.getRefreshRate();
        float votedHz = game.appSurfaceFrameRateVote != null ? game.appSurfaceFrameRateVote : game.desiredRefreshRate;
        int exactRate = game.decoderRenderer == null ? 0 : game.decoderRenderer.getStreamFrameRateMilliHz();
        float streamHz = exactRate > 0 ? exactRate / 1000f : game.prefConfig.fps;
        RefreshSwitchDiagnosis.Result settled = refreshSwitchMonitor == null ? null : refreshSwitchMonitor.lastSettled();
        return Android15ArrCompat.buildSignal(
                Build.VERSION.SDK_INT, Build.MANUFACTURER, Build.BRAND,
                game.useArr, output.arrHalfRate.flagged(),
                votedHz, activeHz, streamHz, refreshRecoveryStage, settled);
    }

    // With VRR a content vote that equals the vote in force (the panel maximum the stream started
    // with) is not made again: re-voting it seamless-only would change the reason the status line
    // gives when the screen never reached that rate (a TV that needs Match content frame rate).
    private boolean keepsVrrVote(float vote) {
        return game.prefConfig.vrr && game.appSurfaceFrameRateVote != null && Math.abs(vote - game.appSurfaceFrameRateVote) < 0.01f;
    }
}

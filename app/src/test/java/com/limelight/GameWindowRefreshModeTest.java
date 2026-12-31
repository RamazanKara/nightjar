package com.limelight;

import android.app.Application;
import android.content.pm.PackageManager;
import android.graphics.SurfaceTexture;
import android.media.MediaFormat;
import android.os.Build;
import android.os.Looper;
import android.provider.Settings;
import android.view.Display;
import android.view.Surface;
import android.view.SurfaceHolder;
import android.view.View;
import android.view.WindowManager;
import com.limelight.binding.video.HdrPolicy;

import com.limelight.binding.video.MediaCodecDecoderRenderer;
import com.limelight.binding.video.MediaCodecHelper;
import com.limelight.binding.video.RefreshSwitchDiagnosis;
import com.limelight.binding.video.RefreshSwitchMonitorTest;
import com.limelight.preferences.PreferenceConfiguration;
import com.limelight.ui.StreamMessages;
import com.limelight.ui.StreamView;

import org.junit.Test;
import org.junit.runner.RunWith;
import org.robolectric.Robolectric;
import org.robolectric.RobolectricTestRunner;
import org.robolectric.RuntimeEnvironment;
import org.robolectric.Shadows;
import org.robolectric.annotation.Config;
import org.robolectric.shadow.api.Shadow;
import org.robolectric.shadows.ShadowDisplay;
import org.robolectric.shadows.ShadowSurfaceView;
import org.robolectric.shadows.ShadowSystemClock;
import org.robolectric.util.ReflectionHelpers;

import java.time.Duration;

import static org.junit.Assert.*;

/**
 * Window-level display mode pinning, Android 15 frame-rate power-savings opt-out and video view
 * requested frame rate across phones, Android TV, seamless content-rate steps, Android 16 ARR and
 * foldable panel switches.
 */
@RunWith(RobolectricTestRunner.class)
@Config(sdk = 35, application = Application.class, shadows = GameFrameRateTest.ReconfigureBridge.class,
        instrumentedPackages = "com.limelight.nvstream.jni")
public class GameWindowRefreshModeTest {
    /** Each test is a process of its own for what the last streams showed about Android's limit. */
    @org.junit.Before
    public void forgetTheScreensOfEarlierStreams() {
        GameVideoRefresh.userLimitProof = new com.limelight.binding.video.UserLimitProof();
    }

    @Test
    @Config(sdk = 35, shadows = {GameFrameRateTest.FrameRateSurface.class, RefreshSwitchMonitorTest.FakePanel.class})
    public void android15PhonePinsWindowModeAndDisablesPowerSavingsThrottleEvenWhenAlreadyAt120Hz() {
        // Issue #168: realme RMX3867 (API 35, 60/120.00001 Hz) starts at mode 2 (120 Hz) from touch
        // boost; leaving preferredDisplayModeId=0 and power-savings balanced=true let the panel drop
        // back to 60 Hz 1 s after UI views went idle.
        Display.Mode m60 = RefreshSwitchMonitorTest.mode(1, 60f, 120.00001f);
        Display.Mode m120 = RefreshSwitchMonitorTest.mode(2, 120.00001f, 60f);
        for (Display.Mode initial : new Display.Mode[] {m120, m60}) {
            PreferenceConfiguration prefs = new PreferenceConfiguration();
            prefs.width = 2400;
            prefs.height = 1080;
            prefs.fps = 120;
            prefs.framePacing = PreferenceConfiguration.FRAME_PACING_MIN_LATENCY;
            try (PanelFixture fx = PanelFixture.open(prefs, initial, m60, m120)) {
                fx.prepareDisplay();
                WindowManager.LayoutParams attrs = fx.activity.getWindow().getAttributes();
                assertEquals("initial mode " + initial.getModeId(), 2, attrs.preferredDisplayModeId);
                assertEquals("initial mode " + initial.getModeId(), 120.00001f, attrs.preferredRefreshRate, 0f);
                assertFalse("initial mode " + initial.getModeId(), attrs.isFrameRatePowerSavingsBalanced());

                GameFrameRateTest.FrameRateSurface vote = Shadow.extract(fx.surface);
                fx.vote();
                assertEquals(120.00001f, vote.frameRate, 0f);
                assertEquals(Surface.FRAME_RATE_COMPATIBILITY_FIXED_SOURCE, vote.compatibility);
                assertEquals(Surface.CHANGE_FRAME_RATE_ALWAYS, vote.strategy);
                assertEquals(2, fx.activity.getWindow().getAttributes().preferredDisplayModeId);
                assertEquals(120.00001f, fx.activity.getWindow().getAttributes().preferredRefreshRate, 0f);
                assertEquals(120.00001f, fx.streamView.getChildAt(0).getRequestedFrameRate(), 0f);
                assertEquals(120.00001f, fx.streamView.getRequestedFrameRate(), 0f);
                assertEquals(120.00001f, fx.activity.getWindow().getDecorView().getRequestedFrameRate(), 0f);
            }
        }
    }

    @Test
    @Config(sdk = 35, shadows = {GameFrameRateTest.FrameRateSurface.class, RefreshSwitchMonitorTest.FakePanel.class})
    public void seamlessContentRateVotesUpdateThePinnedWindowModeWithoutBlankingNonSeamlessPanels() {
        Display.Mode m60 = RefreshSwitchMonitorTest.mode(1, 60f, 90f, 120f);
        Display.Mode m90 = RefreshSwitchMonitorTest.mode(2, 90f, 60f, 120f);
        Display.Mode m120 = RefreshSwitchMonitorTest.mode(3, 120f, 60f, 90f);
        PreferenceConfiguration prefs = new PreferenceConfiguration();
        prefs.videoFormat = PreferenceConfiguration.FormatOption.AUTO;
        prefs.width = 2400;
        prefs.height = 1080;
        prefs.fps = 120;
        prefs.vrr = true;
        try (PanelFixture fx = PanelFixture.open(prefs, m120, m60, m90, m120)) {
            ReflectionHelpers.setStaticField(MediaCodecHelper.class, "initialized", true);
            ContentRateRenderer renderer = new ContentRateRenderer(fx.activity, prefs);
            ReflectionHelpers.setField(fx.activity, "decoderRenderer", renderer);
            ReflectionHelpers.setField(fx.activity, "panelMaxRefreshRate", 120f);
            fx.prepareDisplay();
            assertEquals(3, fx.activity.getWindow().getAttributes().preferredDisplayModeId);

            fx.attachSurface();
            fx.vote();
            assertEquals(3, fx.activity.getWindow().getAttributes().preferredDisplayModeId);

            // VRR without ARR steps down seamlessly to 90 Hz: the window pin moves with it.
            renderer.contentMilliHz = 90_000;
            ReflectionHelpers.callInstanceMethod(fx.activity.videoOutput, "voteContentRate");
            assertEquals(2, fx.activity.getWindow().getAttributes().preferredDisplayModeId);
            assertEquals(90f, fx.activity.getWindow().getAttributes().preferredRefreshRate, 0f);
            assertEquals(90f, fx.streamView.getChildAt(0).getRequestedFrameRate(), 0f);

            // Withdrawing returns seamlessly to 120 Hz.
            RefreshSwitchMonitorTest.FakePanel.set(m90, m60, m90, m120);
            ShadowSystemClock.advanceBy(Duration.ofSeconds(3));
            renderer.contentMilliHz = 0;
            ReflectionHelpers.callInstanceMethod(fx.activity.videoOutput, "voteContentRate");
            assertEquals(3, fx.activity.getWindow().getAttributes().preferredDisplayModeId);
            assertEquals(120f, fx.activity.getWindow().getAttributes().preferredRefreshRate, 0f);
            assertEquals(120f, fx.streamView.getChildAt(0).getRequestedFrameRate(), 0f);

            // Non-seamless panel: Lower refresh rate content vote must not force a blanking mode pin.
            Display.Mode ns60 = RefreshSwitchMonitorTest.mode(1, 60f);
            Display.Mode ns120 = RefreshSwitchMonitorTest.mode(2, 120f);
            RefreshSwitchMonitorTest.FakePanel.set(ns120, ns60, ns120);
            prefs.vrr = false;
            prefs.reduceRefreshRate = true;
            prefs.contentRateFrameRate = true;
            fx.vote();
            assertEquals(2, fx.activity.getWindow().getAttributes().preferredDisplayModeId);
            ShadowSystemClock.advanceBy(Duration.ofSeconds(3));
            renderer.contentMilliHz = 60_000;
            ReflectionHelpers.callInstanceMethod(fx.activity.videoOutput, "voteContentRate");
            assertEquals(2, fx.activity.getWindow().getAttributes().preferredDisplayModeId);
        }
    }

    @Test
    @Config(sdk = 35, shadows = {GameFrameRateTest.FrameRateSurface.class, RefreshSwitchMonitorTest.FakePanel.class})
    public void androidTvKeepsSetFrameRateOnlyForSameResolutionRefreshSwitches() {
        Shadows.shadowOf(RuntimeEnvironment.getApplication().getPackageManager())
                .setSystemFeature(PackageManager.FEATURE_LEANBACK, true);
        Display.Mode m60 = RefreshSwitchMonitorTest.mode(1, 60f);
        Display.Mode m120 = RefreshSwitchMonitorTest.mode(2, 120f);
        PreferenceConfiguration prefs = new PreferenceConfiguration();
        prefs.width = 1920;
        prefs.height = 1080;
        prefs.fps = 120;
        try (PanelFixture fx = PanelFixture.openWithFakeHolder(prefs, m60, m60, m120)) {
            fx.prepareDisplay();
            assertEquals(0, fx.activity.getWindow().getAttributes().preferredDisplayModeId);
            assertEquals(0f, fx.activity.getWindow().getAttributes().preferredRefreshRate, 0f);

            fx.vote();
            assertEquals(0, fx.activity.getWindow().getAttributes().preferredDisplayModeId);
        }
    }

    @Test
    @Config(sdk = 36, shadows = {GameFrameRateTest.FrameRateSurface.class, RefreshSwitchMonitorTest.FakePanel.class})
    public void android16ArrClearsPinnedWindowModeAndKeepsPowerSavingsBalanced() {
        Display.Mode m60 = RefreshSwitchMonitorTest.mode(1, 60f, 120f);
        Display.Mode m120 = RefreshSwitchMonitorTest.mode(2, 120f, 60f);
        PreferenceConfiguration prefs = new PreferenceConfiguration();
        prefs.vrr = true;
        prefs.fps = 120;
        try (PanelFixture fx = PanelFixture.open(prefs, m120, m60, m120)) {
            ReflectionHelpers.setField(fx.activity, "panelMaxRefreshRate", 120f);
            // Non-ARR vote first pins the window mode and disables power-savings throttling.
            fx.vote();
            assertEquals(2, fx.activity.getWindow().getAttributes().preferredDisplayModeId);
            assertFalse(fx.activity.getWindow().getAttributes().isFrameRatePowerSavingsBalanced());
            assertEquals(120f, fx.streamView.getChildAt(0).getRequestedFrameRate(), 0f);

            // Switching to ARR clears the window pin while keeping power-savings frame-rate
            // balancing disabled so One UI / Android 16 ARR does not throttle active game streams.
            ReflectionHelpers.setField(fx.activity, "useArr", true);
            fx.vote();
            assertEquals(0, fx.activity.getWindow().getAttributes().preferredDisplayModeId);
            assertEquals(0f, fx.activity.getWindow().getAttributes().preferredRefreshRate, 0f);
            assertFalse(fx.activity.getWindow().getAttributes().isFrameRatePowerSavingsBalanced());
            assertEquals(View.REQUESTED_FRAME_RATE_CATEGORY_DEFAULT,
                    fx.streamView.getChildAt(0).getRequestedFrameRate(), 0f);
            assertEquals(View.REQUESTED_FRAME_RATE_CATEGORY_DEFAULT, fx.streamView.getRequestedFrameRate(), 0f);
            assertEquals(View.REQUESTED_FRAME_RATE_CATEGORY_DEFAULT,
                    fx.activity.getWindow().getDecorView().getRequestedFrameRate(), 0f);
        }
    }

    @Test
    @Config(sdk = 35, shadows = {GameFrameRateTest.FrameRateSurface.class, RefreshSwitchMonitorTest.FakePanel.class})
    public void panelChangeClearsStalePinnedModeIdWhenTheNewPanelLacksTheVotedRate() {
        Display.Mode inner60 = RefreshSwitchMonitorTest.mode(1, 60f, 120f);
        Display.Mode inner120 = RefreshSwitchMonitorTest.mode(2, 120f, 60f);
        PreferenceConfiguration prefs = new PreferenceConfiguration();
        prefs.width = 1920;
        prefs.height = 1080;
        prefs.fps = 120;
        try (PanelFixture fx = PanelFixture.openWithFakeHolder(prefs, inner120, inner60, inner120)) {
            fx.prepareDisplay();
            fx.vote();
            assertEquals(2, fx.activity.getWindow().getAttributes().preferredDisplayModeId);

            // Fold to a 60 Hz-only cover screen whose mode list has only id=1 (no mode 2).
            Display.Mode cover60 = RefreshSwitchMonitorTest.mode(1, 60f);
            RefreshSwitchMonitorTest.FakePanel.set(cover60, cover60);
            ReflectionHelpers.callInstanceMethod(fx.activity.videoOutput, "onDisplayModesChanged");
            assertEquals(0, fx.activity.getWindow().getAttributes().preferredDisplayModeId);
            assertEquals(0f, fx.activity.getWindow().getAttributes().preferredRefreshRate, 0f);
        }
    }

    @Test
    @Config(sdk = 35, shadows = {GameFrameRateTest.FrameRateSurface.class, RefreshSwitchMonitorTest.FakePanel.class})
    public void foldingFrom120HzTo60HzWithVrrLowersVrrRefreshRateAndVote() {
        Display.Mode inner60 = RefreshSwitchMonitorTest.mode(1, 60f, 120f);
        Display.Mode inner120 = RefreshSwitchMonitorTest.mode(2, 120f, 60f);
        PreferenceConfiguration prefs = new PreferenceConfiguration();
        prefs.width = 1920;
        prefs.height = 1080;
        prefs.fps = 120;
        prefs.vrr = true;
        try (PanelFixture fx = PanelFixture.openWithFakeHolder(prefs, inner120, inner60, inner120)) {
            ReflectionHelpers.setField(fx.activity, "requestedFrameRate", 120);
            ReflectionHelpers.setField(fx.activity, "panelMaxRefreshRate", 120f);
            fx.prepareDisplay();
            fx.attachSurface();
            GameFrameRateTest.FrameRateSurface vote = Shadow.extract(fx.surface);
            fx.vote();
            assertEquals(120f, (float) ReflectionHelpers.getField(fx.activity, "vrrRefreshRate"), 0f);
            assertEquals(120f, vote.frameRate, 0f);

            // Fold to a 60 Hz-only cover screen: vrrRefreshRate must drop to 60 Hz, not stay pinned at 120 Hz.
            Display.Mode cover60 = RefreshSwitchMonitorTest.mode(1, 60f);
            RefreshSwitchMonitorTest.FakePanel.set(cover60, cover60);
            ReflectionHelpers.callInstanceMethod(fx.activity.videoOutput, "onDisplayModesChanged");
            assertEquals(60f, (float) ReflectionHelpers.getField(fx.activity, "vrrRefreshRate"), 0f);
            assertEquals(60f, vote.frameRate, 0f);
        }
    }

    private static final int[] SDR = {};

    /** A 4K TV whose 120 Hz mode has no HDR: only a player who turned HDR on gets the 60 Hz mode that has it. */
    @Test
    @Config(sdk = 35, shadows = {GameFrameRateTest.FrameRateSurface.class, RefreshSwitchMonitorTest.FakePanel.class})
    public void hdrTurnedOnTakesTheTvModeThatShowsIt() {
        Display.Mode sdr120 = RefreshSwitchMonitorTest.mode(1, 3840, 2160, 120f, SDR);
        Display.Mode hdr60 = RefreshSwitchMonitorTest.mode(2, 3840, 2160, 60f);
        assertEquals("HDR, mode 2", tvStream(true, true, false, sdr120, sdr120, hdr60));
        assertEquals("Auto keeps the rate", "SDR, mode 0", tvStream(true, false, false, sdr120, sdr120, hdr60));
        assertEquals("a phone picks its modes itself", "SDR, mode 1", tvStream(false, true, false, sdr120, sdr120, hdr60));
        assertEquals("VRR keeps the rate", "SDR, mode 0", tvStream(true, true, true, sdr120, sdr120, hdr60));
        Display.Mode hdr24 = RefreshSwitchMonitorTest.mode(3, 3840, 2160, 24f);
        assertEquals("not worth 24 Hz", "SDR, mode 0", tvStream(true, true, false, sdr120, sdr120, hdr24));
        Display.Mode menu60 = RefreshSwitchMonitorTest.mode(4, 3840, 2160, 60f, SDR);
        Display.Mode hdr120 = RefreshSwitchMonitorTest.mode(5, 3840, 2160, 120f);
        assertEquals("Auto takes no other mode, not even a faster one", "SDR, mode 0",
                tvStream(true, false, false, menu60, menu60, hdr120));
        assertEquals("turned on", "HDR, mode 5", tvStream(true, true, false, menu60, menu60, hdr120));
        Display.Mode sdr1080 = RefreshSwitchMonitorTest.mode(6, 1920, 1080, 60f, SDR);
        assertEquals("the stream's mode shows it already: nothing is pinned", "HDR, mode 0",
                tvStream(true, true, false, hdr60, hdr60, sdr1080));
    }

    /** The votes, the decoder and the HDR format go by the mode with HDR while it is pinned, and it goes with the stream. */
    @Test
    @Config(sdk = 35, shadows = {GameFrameRateTest.FrameRateSurface.class, RefreshSwitchMonitorTest.FakePanel.class})
    public void nothingPullsTheTvOffTheModeWithHdr() {
        Display.Mode sdr120 = RefreshSwitchMonitorTest.mode(1, 3840, 2160, 120f, SDR);
        int[] kinds = {Display.HdrCapabilities.HDR_TYPE_HDR10, Display.HdrCapabilities.HDR_TYPE_HDR10_PLUS};
        Display.Mode hdr60 = RefreshSwitchMonitorTest.mode(2, 3840, 2160, 60f, kinds);
        Shadows.shadowOf(RuntimeEnvironment.getApplication().getPackageManager())
                .setSystemFeature(PackageManager.FEATURE_LEANBACK, true);
        try (PanelFixture fx = PanelFixture.open(tvPrefs(true, false), sdr120, sdr120, hdr60)) {
            GameVideoRefresh refresh = fx.activity.videoOutput.refresh;
            fx.activity.streamHdr = GameStreamUiSetup.hdrRefusal(fx.activity, 0) == HdrPolicy.Refusal.NONE;
            assertArrayEquals("before the TV has switched", kinds,
                    refresh.modeHdrTypes(fx.activity.videoOutput.getVideoDisplay()));
            fx.prepareDisplay();
            fx.attachSurface();
            fx.vote();
            assertEquals("the pinned mode's rate, not the stream's", 60f,
                    Shadow.<GameFrameRateTest.FrameRateSurface>extract(fx.surface).frameRate, 0f);
            assertEquals(2, fx.activity.getWindow().getAttributes().preferredDisplayModeId);
            fx.activity.exiting = true;
            refresh.releaseHdrMode();
            assertEquals("a staged exit gives it back itself", 2, fx.activity.getWindow().getAttributes().preferredDisplayModeId);
            fx.activity.exiting = false;
            refresh.releaseHdrMode();
            assertEquals(0, fx.activity.getWindow().getAttributes().preferredDisplayModeId);
        }
    }

    /** The menu's mode says nothing about HDR where the stream switches to another. */
    @Test
    @Config(sdk = 35, shadows = {GameFrameRateTest.FrameRateSurface.class, RefreshSwitchMonitorTest.FakePanel.class})
    public void hdrGoesByTheModeTheStreamRunsIn() {
        Display.Mode menu = RefreshSwitchMonitorTest.mode(1, 1920, 1080, 60f, SDR);
        Display.Mode hdr60 = RefreshSwitchMonitorTest.mode(2, 3840, 2160, 60f);
        assertEquals("a menu without HDR", "HDR, mode 2", tvStream(true, false, false, menu, menu, hdr60));
        // 120 Hz is a seamless switch here, so the vote for it is followed.
        Display.Mode sdr120 = RefreshSwitchMonitorTest.mode(3, 3840, 2160, 120f, SDR, 60f);
        Display.Mode near120 = RefreshSwitchMonitorTest.mode(4, 3840, 2160, 60f, 120f);
        assertEquals("the 120 Hz mode has none", "SDR, mode 0", tvStream(true, false, false, near120, near120, sdr120));
        assertEquals("HDR turned on", "HDR, mode 4", tvStream(true, true, false, near120, near120, sdr120));
        assertEquals("the screen won't follow the vote: as ever", "HDR, mode 0",
                tvStream(true, false, false, hdr60, hdr60, sdr120));
        assertEquals("a single mode", "HDR, mode 0", tvStream(true, true, false, hdr60, hdr60));
    }

    /** Before Android 14 nobody can tell which mode shows HDR: the screen's word counts, and no mode is picked for it. */
    @Test
    @Config(sdk = 33, shadows = {GameFrameRateTest.FrameRateSurface.class, RefreshSwitchMonitorTest.FakePanel.class})
    public void beforeAndroid14TheScreenDecidesOnHdr() {
        Display.Mode hdr60 = RefreshSwitchMonitorTest.mode(1, 3840, 2160, 60f);
        assertEquals("HDR, mode 0", tvStream(true, true, false, hdr60, hdr60, RefreshSwitchMonitorTest.mode(2, 3840, 2160, 120f)));
    }

    /** Whether a 4K stream at 120 fps is HDR, decided as GameStreamUiSetup does, and the mode the window asks for. */
    private static String tvStream(boolean tv, boolean chosen, boolean vrr, Display.Mode current, Display.Mode... modes) {
        Shadows.shadowOf(RuntimeEnvironment.getApplication().getPackageManager())
                .setSystemFeature(PackageManager.FEATURE_LEANBACK, tv);
        try (PanelFixture fx = PanelFixture.open(tvPrefs(chosen, vrr), current, modes)) {
            Display display = fx.activity.videoOutput.getVideoDisplay();
            // As Android does: the screen's own list is that of its current mode.
            int[] now = Build.VERSION.SDK_INT >= 34 ? current.getSupportedHdrTypes()
                    : new int[] {Display.HdrCapabilities.HDR_TYPE_HDR10};
            Shadow.<ShadowDisplay>extract(display).setDisplayHdrCapabilities(display.getDisplayId(), 1000f, 400f, 0f, now);
            fx.activity.streamHdr = GameStreamUiSetup.hdrRefusal(fx.activity, 0) == HdrPolicy.Refusal.NONE;
            fx.prepareDisplay();
            return (fx.activity.streamHdr ? "HDR" : "SDR") + ", mode "
                    + fx.activity.getWindow().getAttributes().preferredDisplayModeId;
        }
    }

    private static PreferenceConfiguration tvPrefs(boolean hdrChosen, boolean vrr) {
        PreferenceConfiguration prefs = new PreferenceConfiguration();
        prefs.width = 3840;
        prefs.height = 2160;
        prefs.fps = 120;
        prefs.enableHdr = true;
        prefs.hdrChosen = hdrChosen;
        prefs.vrr = vrr;
        return prefs;
    }

    /** nightjar#168: a Vulkan or PyroWave swapchain drops the window's vote, so a connected stream votes again. */
    @Test
    @Config(sdk = 35, shadows = {GameFrameRateTest.FrameRateSurface.class, RefreshSwitchMonitorTest.FakePanel.class})
    public void theSurfaceVoteIsMadeAgainOnceTheRendererHasItsSwapchain() {
        Display.Mode m60 = RefreshSwitchMonitorTest.mode(1, 60f);
        Display.Mode m120 = RefreshSwitchMonitorTest.mode(2, 120f);
        try (PanelFixture fx = PanelFixture.openForRecovery(120, 120f, m120, m60, m120)) {
            fx.prepareDisplay();
            fx.attachSurface();
            fx.vote();
            GameFrameRateTest.FrameRateSurface vote = Shadow.extract(fx.surface);
            vote.frameRate = 0f;
            ReflectionHelpers.callInstanceMethod(fx.activity.videoOutput, "startRefreshSwitchPolling");
            assertEquals(120f, vote.frameRate, 0f);
            assertEquals(Surface.CHANGE_FRAME_RATE_ALWAYS, vote.strategy);
        }
    }

    @Test
    @Config(sdk = 35, shadows = {GameFrameRateTest.FrameRateSurface.class, RefreshSwitchMonitorTest.FakePanel.class})
    public void pinnedPhoneRefreshDropReappliesPinThenStartsFallbackHeartbeatAndStopsOnTeardown() {
        // Issue #168: OriginOS AMOLED (e.g. iQOO 11s, 60/144 Hz without seamless alternatives) drops
        // to 60 Hz after UI views go idle; stage 1 re-applies the pin, stage 2 starts a UI heartbeat.
        Display.Mode m60 = RefreshSwitchMonitorTest.mode(1, 60f);
        Display.Mode m144 = RefreshSwitchMonitorTest.mode(2, 144f);
        try (PanelFixture fx = PanelFixture.openForRecovery(120, 144f, m144, m60, m144)) {
            fx.prepareDisplay();
            fx.attachSurface();
            fx.vote();
            ReflectionHelpers.callInstanceMethod(fx.activity.videoOutput, "startRefreshSwitchPolling");

            // Display drops to 60 Hz while idle.
            RefreshSwitchMonitorTest.FakePanel.set(m60, m60, m144);
            GameFrameRateTest.FrameRateSurface voteShadow = Shadow.extract(fx.surface);
            voteShadow.frameRate = 0f;
            fx.activity.videoOutput.refresh.pollRefreshSwitchTick();
            assertNull("Not settled yet", fx.activity.videoOutput.refresh.refreshHeartbeat);

            // After settle window: stage 1 re-applies window mode pin and frame rate vote (no heartbeat yet).
            ShadowSystemClock.advanceBy(Duration.ofMillis(RefreshSwitchDiagnosis.Watcher.SETTLE_MS));
            fx.activity.videoOutput.refresh.pollRefreshSwitchTick();
            assertEquals(144f, voteShadow.frameRate, 0f);
            assertEquals(2, fx.activity.getWindow().getAttributes().preferredDisplayModeId);
            assertNull(fx.activity.videoOutput.refresh.refreshHeartbeat);

            // Still stuck at 60 Hz after another settle window: stage 2 starts fallback UI heartbeat.
            ShadowSystemClock.advanceBy(Duration.ofMillis(RefreshSwitchDiagnosis.Watcher.SETTLE_MS));
            fx.activity.videoOutput.refresh.pollRefreshSwitchTick();
            assertNotNull(fx.activity.videoOutput.refresh.refreshHeartbeat);
            assertTrue(fx.activity.videoOutput.refresh.refreshHeartbeat.running());
            assertEquals(144f, fx.activity.videoOutput.refresh.refreshHeartbeat.dot().getRequestedFrameRate(), 0f);
            assertEquals(3, fx.holder.getChildCount());

            // Teardown removes the fallback heartbeat dot cleanly.
            ReflectionHelpers.callInstanceMethod(fx.activity.videoOutput, "stopRefreshSwitchPolling");
            assertNull(fx.activity.videoOutput.refresh.refreshHeartbeat);
            Shadows.shadowOf(Looper.getMainLooper()).idle();
            assertEquals(2, fx.holder.getChildCount());
        }
    }

    @Test
    @Config(sdk = 35, shadows = {GameFrameRateTest.FrameRateSurface.class, RefreshSwitchMonitorTest.FakePanel.class})
    public void refreshDropRecoveryStartsHeartbeatImmediatelyOnSecondDropAfterReapplyAndStopsInBackground() {
        Display.Mode m60 = RefreshSwitchMonitorTest.mode(1, 60f);
        Display.Mode m144 = RefreshSwitchMonitorTest.mode(2, 144f);
        try (PanelFixture fx = PanelFixture.openForRecovery(120, 144f, m144, m60, m144)) {
            fx.prepareDisplay();
            fx.attachSurface();
            fx.vote();
            ReflectionHelpers.callInstanceMethod(fx.activity.videoOutput, "startRefreshSwitchPolling");

            // First drop settles -> stage 1 re-applies pin.
            RefreshSwitchMonitorTest.FakePanel.set(m60, m60, m144);
            fx.activity.videoOutput.refresh.pollRefreshSwitchTick();
            ShadowSystemClock.advanceBy(Duration.ofMillis(RefreshSwitchDiagnosis.Watcher.SETTLE_MS));
            fx.activity.videoOutput.refresh.pollRefreshSwitchTick();
            assertNull(fx.activity.videoOutput.refresh.refreshHeartbeat);

            // Re-apply temporarily restores 144 Hz, then idle drops it to 60 Hz a second time.
            RefreshSwitchMonitorTest.FakePanel.set(m144, m60, m144);
            ShadowSystemClock.advanceBy(Duration.ofSeconds(1));
            fx.activity.videoOutput.refresh.pollRefreshSwitchTick();
            RefreshSwitchMonitorTest.FakePanel.set(m60, m60, m144);
            ShadowSystemClock.advanceBy(Duration.ofSeconds(1));
            fx.activity.videoOutput.refresh.pollRefreshSwitchTick();
            ShadowSystemClock.advanceBy(Duration.ofMillis(RefreshSwitchDiagnosis.Watcher.SETTLE_MS));
            fx.activity.videoOutput.refresh.pollRefreshSwitchTick();
            assertNotNull(fx.activity.videoOutput.refresh.refreshHeartbeat);
            assertTrue(fx.activity.videoOutput.refresh.refreshHeartbeat.running());
            assertEquals(144f, fx.activity.videoOutput.refresh.refreshHeartbeat.dot().getRequestedFrameRate(), 0f);

            // Moving out of foreground stops the fallback heartbeat on the next tick.
            ReflectionHelpers.setField(fx.activity, "foreground", false);
            ShadowSystemClock.advanceBy(Duration.ofSeconds(1));
            fx.activity.videoOutput.refresh.pollRefreshSwitchTick();
            assertNull(fx.activity.videoOutput.refresh.refreshHeartbeat);
            Shadows.shadowOf(Looper.getMainLooper()).idle();
            assertEquals(2, fx.holder.getChildCount());

            // Returning to foreground does not stay wedged at stage 2: a subsequent drop restarts
            // the fallback heartbeat cleanly (and even a transient missing parent does not wedge it).
            fx.holder.removeView(fx.streamView);
            ReflectionHelpers.setField(fx.activity, "foreground", true);
            ShadowSystemClock.advanceBy(Duration.ofSeconds(1));
            fx.activity.videoOutput.refresh.pollRefreshSwitchTick();
            assertNull("No parent holder yet; must stay retryable", fx.activity.videoOutput.refresh.refreshHeartbeat);

            fx.holder.addView(fx.streamView);
            ShadowSystemClock.advanceBy(Duration.ofSeconds(1));
            fx.activity.videoOutput.refresh.pollRefreshSwitchTick();
            assertNotNull(fx.activity.videoOutput.refresh.refreshHeartbeat);
            assertTrue(fx.activity.videoOutput.refresh.refreshHeartbeat.running());
            assertEquals(3, fx.holder.getChildCount());

            // Pausing stops the fallback heartbeat immediately via updateCompositorHeartbeat().
            ReflectionHelpers.setField(fx.activity, "foreground", false);
            fx.activity.videoOutput.updateCompositorHeartbeat();
            assertNull(fx.activity.videoOutput.refresh.refreshHeartbeat);
            Shadows.shadowOf(Looper.getMainLooper()).idle();
            assertEquals(2, fx.holder.getChildCount());
        }
    }

    /** A drop that stage 1 ended, then the seconds the screen holds the rate (a look at each), then the next drop. */
    private static void dropAgainAfterHolding(PanelFixture fx, Display.Mode m60, Display.Mode m144, int... heldSeconds) {
        begin(fx);
        RefreshSwitchMonitorTest.FakePanel.set(m60, m60, m144);
        settle(fx);
        assertEquals(1, recoveryStage(fx));
        for (int i = 0; i < heldSeconds.length; i++) {
            if (i > 0) {
                RefreshSwitchMonitorTest.FakePanel.set(m60, m60, m144);
                lookAgain(fx);
            }
            RefreshSwitchMonitorTest.FakePanel.set(m144, m60, m144);
            // The first look starts the hold.
            for (int second = 0; second <= heldSeconds[i]; second++) lookAgain(fx);
        }
        RefreshSwitchMonitorTest.FakePanel.set(m60, m60, m144);
        GameFrameRateTest.FrameRateSurface vote = Shadow.extract(fx.surface);
        vote.frameRate = 0f;
        lookAgain(fx);
        ShadowSystemClock.advanceBy(Duration.ofMillis(RefreshSwitchDiagnosis.Watcher.SETTLE_MS));
        fx.activity.videoOutput.refresh.pollRefreshSwitchTick();
        assertVotes(fx, 144f, "Every stage votes again");
    }

    private static int recoveryStage(PanelFixture fx) {
        return ReflectionHelpers.getField(fx.activity.videoOutput.refresh, "refreshRecoveryStage");
    }

    @Test
    @Config(sdk = 35, shadows = {GameFrameRateTest.FrameRateSurface.class, RefreshSwitchMonitorTest.FakePanel.class})
    public void aDropAfterThirtySecondsAtTheRateStartsRecoveryOver() {
        Display.Mode m60 = RefreshSwitchMonitorTest.mode(1, 60f);
        Display.Mode m144 = RefreshSwitchMonitorTest.mode(2, 144f);
        try (PanelFixture fx = PanelFixture.openForRecovery(120, 144f, m144, m60, m144)) {
            dropAgainAfterHolding(fx, m60, m144, 30);
            assertEquals(1, recoveryStage(fx));
            assertNull("The pinned mode is tried first", fx.activity.videoOutput.refresh.refreshHeartbeat);

            // It didn't help this time: the heartbeat still follows.
            ShadowSystemClock.advanceBy(Duration.ofMillis(RefreshSwitchDiagnosis.Watcher.SETTLE_MS));
            fx.activity.videoOutput.refresh.pollRefreshSwitchTick();
            assertEquals(2, recoveryStage(fx));
            assertNotNull(fx.activity.videoOutput.refresh.refreshHeartbeat);
        }
    }

    @Test
    @Config(sdk = 35, shadows = {GameFrameRateTest.FrameRateSurface.class, RefreshSwitchMonitorTest.FakePanel.class})
    public void aDropWithinThirtySecondsAtTheRateGoesOnToTheHeartbeat() {
        Display.Mode m60 = RefreshSwitchMonitorTest.mode(1, 60f);
        Display.Mode m144 = RefreshSwitchMonitorTest.mode(2, 144f);
        // The second time a short dip lies between: only an unbroken hold counts.
        for (int[] held : new int[][] {{29}, {20, 20}}) {
            try (PanelFixture fx = PanelFixture.openForRecovery(120, 144f, m144, m60, m144)) {
                dropAgainAfterHolding(fx, m60, m144, held);
                assertEquals(2, recoveryStage(fx));
                assertNotNull(fx.activity.videoOutput.refresh.refreshHeartbeat);
            }
        }
    }

    @Test
    @Config(sdk = 35, shadows = {GameFrameRateTest.FrameRateSurface.class, RefreshSwitchMonitorTest.FakePanel.class})
    public void refreshDropRecoveryDoesNotEngageOnAndroidTvOrBatterySaver() {
        Display.Mode m60 = RefreshSwitchMonitorTest.mode(1, 60f);
        Display.Mode m120 = RefreshSwitchMonitorTest.mode(2, 120f);
        try {
            // Case 1: Battery saver caps the display to 60 Hz; Case 2: Android TV does not pin window modes.
            for (boolean tv : new boolean[] {false, true}) {
                Shadows.shadowOf((android.os.PowerManager) RuntimeEnvironment.getApplication()
                        .getSystemService(android.content.Context.POWER_SERVICE)).setIsPowerSaveMode(!tv);
                Shadows.shadowOf(RuntimeEnvironment.getApplication().getPackageManager())
                        .setSystemFeature(PackageManager.FEATURE_LEANBACK, tv);
                try (PanelFixture fx = PanelFixture.openForRecovery(120, 0f, m60, m60, m120)) {
                    ReflectionHelpers.setField(fx.activity, "desiredRefreshRate", 120f);
                    fx.attachSurface();
                    fx.vote();
                    ReflectionHelpers.callInstanceMethod(fx.activity.videoOutput, "startRefreshSwitchPolling");
                    fx.activity.videoOutput.refresh.pollRefreshSwitchTick();
                    ShadowSystemClock.advanceBy(Duration.ofMillis(RefreshSwitchDiagnosis.Watcher.SETTLE_MS * 2));
                    fx.activity.videoOutput.refresh.pollRefreshSwitchTick();
                    ShadowSystemClock.advanceBy(Duration.ofMillis(RefreshSwitchDiagnosis.Watcher.SETTLE_MS * 2));
                    fx.activity.videoOutput.refresh.pollRefreshSwitchTick();
                    assertNull(tv ? "Android TV" : "Battery saver", fx.activity.videoOutput.refresh.refreshHeartbeat);
                }
            }
        } finally {
            Shadows.shadowOf((android.os.PowerManager) RuntimeEnvironment.getApplication()
                    .getSystemService(android.content.Context.POWER_SERVICE)).setIsPowerSaveMode(false);
            Shadows.shadowOf(RuntimeEnvironment.getApplication().getPackageManager())
                    .setSystemFeature(PackageManager.FEATURE_LEANBACK, false);
        }
    }

    @Test
    @Config(sdk = 35, shadows = {GameFrameRateTest.FrameRateSurface.class, RefreshSwitchMonitorTest.FakePanel.class})
    public void refreshHeartbeatTakesPrecedenceOverKeepaliveAndRestoresKeepaliveOnStop() {
        Display.Mode m60 = RefreshSwitchMonitorTest.mode(1, 60f);
        Display.Mode m144 = RefreshSwitchMonitorTest.mode(2, 144f);
        try (PanelFixture fx = PanelFixture.openForRecovery(120, 144f, m144, m60, m144)) {
            fx.stopKeepaliveOnClose = true;
            fx.prepareDisplay();
            fx.attachSurface();
            fx.vote();
            fx.activity.videoOutput.setAutoCompositorKeepalive(true);
            Shadows.shadowOf(Looper.getMainLooper()).idle();
            assertNotNull("TV keepalive starts before #168 activates", fx.activity.videoOutput.compositorHeartbeat);
            assertTrue(fx.activity.videoOutput.compositorHeartbeat.running());

            ReflectionHelpers.callInstanceMethod(fx.activity.videoOutput, "startRefreshSwitchPolling");
            RefreshSwitchMonitorTest.FakePanel.set(m60, m60, m144);
            GameFrameRateTest.FrameRateSurface voteShadow = Shadow.extract(fx.surface);
            voteShadow.frameRate = 0f;
            fx.activity.videoOutput.refresh.pollRefreshSwitchTick();
            ShadowSystemClock.advanceBy(Duration.ofMillis(RefreshSwitchDiagnosis.Watcher.SETTLE_MS));
            fx.activity.videoOutput.refresh.pollRefreshSwitchTick();
            ShadowSystemClock.advanceBy(Duration.ofMillis(RefreshSwitchDiagnosis.Watcher.SETTLE_MS));
            fx.activity.videoOutput.refresh.pollRefreshSwitchTick();

            assertNotNull("#168 refreshHeartbeat should start cleanly even with keepalive enabled",
                    fx.activity.videoOutput.refresh.refreshHeartbeat);
            assertTrue(fx.activity.videoOutput.refresh.refreshHeartbeat.running());
            assertNull("Keepalive should yield while #168 refreshHeartbeat owns the workaround",
                    fx.activity.videoOutput.compositorHeartbeat);

            // If the OS stays locked at 60 Hz for another settle window despite the heartbeat,
            // recovery pauses the heartbeat instead of burning CPU/oscillating forever (nightjar#168),
            // then re-arms after the bounded cooldown if the drop persists.
            ShadowSystemClock.advanceBy(Duration.ofMillis(RefreshSwitchDiagnosis.Watcher.SETTLE_MS));
            fx.activity.videoOutput.refresh.pollRefreshSwitchTick();
            Shadows.shadowOf(Looper.getMainLooper()).idle();
            assertNull("Ineffective #168 refreshHeartbeat should stop after another settle window",
                    fx.activity.videoOutput.refresh.refreshHeartbeat);
            assertEquals(3, (int) ReflectionHelpers.getField(fx.activity.videoOutput.refresh, "refreshRecoveryStage"));
            assertNotNull("Keepalive should resume once #168 refreshHeartbeat stops",
                    fx.activity.videoOutput.compositorHeartbeat);
            assertTrue(fx.activity.videoOutput.compositorHeartbeat.running());

            ShadowSystemClock.advanceBy(Duration.ofMillis(18_000L));
            fx.activity.videoOutput.refresh.pollRefreshSwitchTick();
            Shadows.shadowOf(Looper.getMainLooper()).idle();
            assertEquals("Recovery should re-arm after cooldown on a persistent drop",
                    1, (int) ReflectionHelpers.getField(fx.activity.videoOutput.refresh, "refreshRecoveryStage"));

            ReflectionHelpers.callInstanceMethod(fx.activity.videoOutput, "stopRefreshSwitchPolling");
            Shadows.shadowOf(Looper.getMainLooper()).idle();
            assertNull(fx.activity.videoOutput.refresh.refreshHeartbeat);
        }
    }

    @Test
    @Config(sdk = 35, shadows = {GameFrameRateTest.FrameRateSurface.class, RefreshSwitchMonitorTest.FakePanel.class})
    public void refreshRecoveryDoesNotFight60HzStepDownOn60FpsStream() {
        // Issue #168 (vivo iQOO Z7): a 60 fps stream votes 120 Hz by default, and OriginOS steps
        // the panel down to 60 Hz. Fighting it back to 120 Hz caused 120<->60 Hz oscillation.
        Display.Mode m60 = RefreshSwitchMonitorTest.mode(3, 60f, 120.00001f);
        Display.Mode m120 = RefreshSwitchMonitorTest.mode(1, 120.00001f, 60f);
        try (PanelFixture fx = PanelFixture.openForRecovery(60, 0f, m120, m120, m60)) {
            fx.prepareDisplay();
            fx.attachSurface();
            fx.vote();
            ReflectionHelpers.callInstanceMethod(fx.activity.videoOutput, "startRefreshSwitchPolling");
            RefreshSwitchMonitorTest.FakePanel.set(m60, m120, m60);
            fx.activity.videoOutput.refresh.pollRefreshSwitchTick();
            ShadowSystemClock.advanceBy(Duration.ofMillis(RefreshSwitchDiagnosis.Watcher.SETTLE_MS * 2));
            fx.activity.videoOutput.refresh.pollRefreshSwitchTick();
            ShadowSystemClock.advanceBy(Duration.ofMillis(RefreshSwitchDiagnosis.Watcher.SETTLE_MS * 2));
            fx.activity.videoOutput.refresh.pollRefreshSwitchTick();

            assertNull("60 Hz already matches a 60 fps stream; recovery must not start heartbeat",
                    fx.activity.videoOutput.refresh.refreshHeartbeat);
            assertEquals(0, (int) ReflectionHelpers.getField(fx.activity.videoOutput.refresh, "refreshRecoveryStage"));
        }
    }

    /** A tablet with 30 to 165 Hz, Android's own limit at 120 Hz and a stream at 165 fps (seen on nightjar#320). */
    private static Display.Mode[] tabletModes() {
        float[] rates = {30f, 60f, 120f, 144f, 165f};
        Display.Mode[] modes = new Display.Mode[rates.length];
        for (int i = 0; i < rates.length; i++) modes[i] = RefreshSwitchMonitorTest.mode(i + 1, rates[i], rates);
        return modes;
    }

    private static void userLimit(float hz) {
        Settings.System.putFloat(RuntimeEnvironment.getApplication().getContentResolver(), "peak_refresh_rate", hz);
        Shadows.shadowOf(Looper.getMainLooper()).idle();
    }

    private static void lowestRate(float hz) {
        Settings.System.putFloat(RuntimeEnvironment.getApplication().getContentResolver(), "min_refresh_rate", hz);
        Shadows.shadowOf(Looper.getMainLooper()).idle();
    }

    private static void begin(PanelFixture fx) {
        fx.prepareDisplay();
        fx.attachSurface();
        fx.vote();
        ReflectionHelpers.callInstanceMethod(fx.activity.videoOutput, "startRefreshSwitchPolling");
    }

    private static void settle(PanelFixture fx) {
        fx.activity.videoOutput.refresh.pollRefreshSwitchTick();
        ShadowSystemClock.advanceBy(Duration.ofMillis(RefreshSwitchDiagnosis.Watcher.SETTLE_MS));
        fx.activity.videoOutput.refresh.pollRefreshSwitchTick();
    }

    /** The next look, a second later. */
    private static void lookAgain(PanelFixture fx) {
        ShadowSystemClock.advanceBy(Duration.ofSeconds(1));
        fx.activity.videoOutput.refresh.pollRefreshSwitchTick();
    }

    private static void assertAsks(PanelFixture fx, float hz, int modeId, String because) {
        GameFrameRateTest.FrameRateSurface vote = Shadow.extract(fx.surface);
        assertEquals(because, hz, vote.frameRate, 0f);
        assertEquals(because, Surface.CHANGE_FRAME_RATE_ALWAYS, vote.strategy);
        assertEquals(because, modeId, fx.activity.getWindow().getAttributes().preferredDisplayModeId);
        assertEquals(because, hz, fx.activity.getWindow().getAttributes().preferredRefreshRate, 0f);
    }

    private static void assertVotes(PanelFixture fx, float hz, String because) {
        GameFrameRateTest.FrameRateSurface vote = Shadow.extract(fx.surface);
        assertEquals(because, hz, vote.frameRate, 0f);
    }

    /** The game now holds this rate, and the next vote for it is due. */
    private static void contentRate(PanelFixture fx, int milliHz) {
        ContentRateRenderer renderer = new ContentRateRenderer(fx.activity, fx.activity.prefConfig);
        renderer.contentMilliHz = milliHz;
        ShadowSystemClock.advanceBy(Duration.ofSeconds(3));
        ReflectionHelpers.setField(fx.activity, "decoderRenderer", renderer);
        ReflectionHelpers.callInstanceMethod(fx.activity.videoOutput, "voteContentRate");
        ReflectionHelpers.setField(fx.activity, "decoderRenderer", null);
    }

    private static com.limelight.ui.StreamPresentation onAnotherDisplay(Game game) {
        int id = org.robolectric.shadows.ShadowDisplayManager.addDisplay("w1920dp-h1080dp");
        return new com.limelight.ui.StreamPresentation(game,
                game.getSystemService(android.hardware.display.DisplayManager.class).getDisplay(id));
    }

    private static String limitNote(PanelFixture fx, String wanted, String active, String limit) {
        return fx.activity.getString(R.string.refresh_diag_user_limit, wanted, active, limit);
    }

    @Test
    @Config(sdk = 35, shadows = {GameFrameRateTest.FrameRateSurface.class, RefreshSwitchMonitorTest.FakePanel.class})
    public void aStreamAboveAndroidsOwnLimitAsksForTheHighestRateWithinItAndHoldsThat() {
        Display.Mode[] modes = tabletModes();
        userLimit(120f);
        try (PanelFixture fx = PanelFixture.openForRecovery(165, 165f, modes[1], modes)) {
            StreamMessages messages = ReflectionHelpers.getField(fx.activity, "messages");
            begin(fx);
            assertAsks(fx, 165f, 5, "the stream's own rate first");

            // Android drops a wish above its limit whole: the screen stays at 60 Hz.
            settle(fx);
            assertAsks(fx, 120f, 3, "then the highest rate within the limit");

            RefreshSwitchMonitorTest.FakePanel.set(modes[2], modes);
            fx.activity.videoOutput.refresh.pollRefreshSwitchTick();
            assertEquals(java.util.Collections.singletonList(limitNote(fx, "165", "120", "120")), messages.notes());

            // Idle drops it again: the recovery holds the 120 Hz like any other rate.
            RefreshSwitchMonitorTest.FakePanel.set(modes[1], modes);
            settle(fx);
            assertAsks(fx, 120f, 3, "asked for again");
            settle(fx);
            assertNotNull(fx.activity.videoOutput.refresh.refreshHeartbeat);
            assertEquals(120f, fx.activity.videoOutput.refresh.refreshHeartbeat.dot().getRequestedFrameRate(), 0f);

            // Raised while the stream runs, as the note says.
            RefreshSwitchMonitorTest.FakePanel.set(modes[2], modes);
            userLimit(165f);
            fx.activity.videoOutput.refresh.pollRefreshSwitchTick();
            assertAsks(fx, 165f, 5, "the limit was raised");
            RefreshSwitchMonitorTest.FakePanel.set(modes[4], modes);
            fx.activity.videoOutput.refresh.pollRefreshSwitchTick();
            assertTrue(messages.notes().isEmpty());
        } finally {
            userLimit(0f);
        }
    }

    @Test
    @Config(sdk = 35, shadows = {GameFrameRateTest.FrameRateSurface.class, RefreshSwitchMonitorTest.FakePanel.class})
    public void withoutALimitThatHoldsTheScreenTheVoteStaysTheStreams() {
        Display.Mode[] modes = tabletModes();
        // None, the screen's top rate, no upper end, and an old value the system doesn't go by.
        for (float limit : new float[] {0f, 165f, Float.POSITIVE_INFINITY, 120f}) {
            userLimit(limit);
            boolean stale = limit == 120f;
            try (PanelFixture fx = PanelFixture.openForRecovery(165, 165f, modes[stale ? 4 : 1], modes)) {
                begin(fx);
                for (int i = 0; i < 2; i++) {
                    settle(fx);
                    assertAsks(fx, 165f, 5, "limit " + limit);
                }
                assertEquals("the recovery acts as before", !stale, fx.activity.videoOutput.refresh.refreshHeartbeat != null);
            } finally {
                userLimit(0f);
            }
        }
    }

    @Test
    @Config(sdk = 35, shadows = {GameFrameRateTest.FrameRateSurface.class, RefreshSwitchMonitorTest.FakePanel.class})
    public void withinTheLimitAnEvenRateGoesBeforeAFasterOneAndNoWindowModeAboveItIsPinned() {
        Display.Mode m60 = RefreshSwitchMonitorTest.mode(1, 60f, 90f, 120f), m90 = RefreshSwitchMonitorTest.mode(2, 90f, 60f, 120f),
                m120 = RefreshSwitchMonitorTest.mode(3, 120f, 60f, 90f);
        userLimit(90f);
        try (PanelFixture fx = PanelFixture.openForRecovery(60, 120f, m90, m60, m90, m120)) {
            begin(fx);
            assertAsks(fx, 120f, 3, "a 60 fps stream asks for 120 Hz where it can");
            settle(fx);
            assertAsks(fx, 60f, 1, "90 Hz would show 60 fps unevenly, and 120 is above the limit");
        } finally {
            userLimit(0f);
        }
    }

    @Test
    @Config(sdk = 35, shadows = {GameFrameRateTest.FrameRateSurface.class, RefreshSwitchMonitorTest.FakePanel.class})
    public void aLowestRateAboveThePeakLiftsTheLimit() {
        // Android goes by the larger of its two settings.
        Display.Mode[] modes = tabletModes();
        userLimit(60f);
        lowestRate(120f);
        try (PanelFixture fx = PanelFixture.openForRecovery(165, 165f, modes[2], modes)) {
            begin(fx);
            for (int i = 0; i < 2; i++) {
                settle(fx);
                assertAsks(fx, 120f, 3, "held at 120 Hz, not at the 60 of the other setting");
            }
        } finally {
            userLimit(0f);
            lowestRate(0f);
        }
    }

    @Test
    @Config(sdk = 35, shadows = {GameFrameRateTest.FrameRateSurface.class, RefreshSwitchMonitorTest.FakePanel.class})
    public void aScreenThatRanAboveTheSettingIsntHeldByIt() {
        // An old value nobody goes by, on a phone that drops to 60 Hz when nobody touches it (#168).
        Display.Mode m60 = RefreshSwitchMonitorTest.mode(1, 60f, 120f), m120 = RefreshSwitchMonitorTest.mode(2, 120f, 60f);
        userLimit(60f);
        try {
            try (PanelFixture fx = PanelFixture.openForRecovery(120, 0f, m120, m60, m120)) {
                begin(fx);
                lookAgain(fx);
                // A look at a monitor says nothing about the phone's own screen.
                fx.activity.externalPresentation = onAnotherDisplay(fx.activity);
                lookAgain(fx);
                fx.activity.externalPresentation = null;
                assertStaysAt120AsWithoutALimit(fx, m60, m60, m120);
            }
            // A reconnect starts a new stream screen, here while the display idles at 60 Hz.
            try (PanelFixture fx = PanelFixture.openForRecovery(120, 0f, m60, m60, m120)) {
                begin(fx);
                assertStaysAt120AsWithoutALimit(fx, m60, m60, m120);

                // Set anew, it counts again.
                userLimit(0f);
                lookAgain(fx);
                userLimit(60f);
                settle(fx);
                assertAsks(fx, 60f, 1, "the new setting holds the screen");
            }
        } finally {
            userLimit(0f);
        }
    }

    private static void assertStaysAt120AsWithoutALimit(PanelFixture fx, Display.Mode now, Display.Mode... modes) {
        RefreshSwitchMonitorTest.FakePanel.set(now, modes);
        StreamMessages messages = ReflectionHelpers.getField(fx.activity, "messages");
        for (int i = 0; i < 2; i++) {
            settle(fx);
            assertAsks(fx, 120f, 2, "a touch brings 120 Hz back");
            assertFalse(messages.notes().toString(), messages.notes().contains(limitNote(fx, "120", "60", "60")));
        }
        assertNotNull("the recovery for idle drops acts", fx.activity.videoOutput.refresh.refreshHeartbeat);
    }

    @Test
    @Config(sdk = 35, shadows = {GameFrameRateTest.FrameRateSurface.class, RefreshSwitchMonitorTest.FakePanel.class})
    public void aMomentAboveTheLimitDoesntUndoIt() {
        // Android's lock screen with the fingerprint sensor under the display, just before the stream comes back.
        Display.Mode[] modes = tabletModes();
        userLimit(120f);
        try (PanelFixture fx = PanelFixture.openForRecovery(165, 165f, modes[4], modes)) {
            begin(fx);
            RefreshSwitchMonitorTest.FakePanel.set(modes[1], modes);
            settle(fx);
            assertAsks(fx, 120f, 3, "the highest rate within the limit all the same");
        } finally {
            userLimit(0f);
        }
    }

    @Test
    @Config(sdk = 35, shadows = {GameFrameRateTest.FrameRateSurface.class, RefreshSwitchMonitorTest.FakePanel.class})
    public void aLimitSetDuringTheStreamCountsOnceTheScreenFollowsIt() {
        Display.Mode m60 = RefreshSwitchMonitorTest.mode(1, 60f, 120f), m120 = RefreshSwitchMonitorTest.mode(2, 120f, 60f);
        userLimit(120f);
        try (PanelFixture fx = PanelFixture.openForRecovery(120, 0f, m120, m60, m120)) {
            begin(fx);
            settle(fx);
            userLimit(60f);
            fx.activity.videoOutput.refresh.pollRefreshSwitchTick();
            assertAsks(fx, 120f, 2, "not before the screen shows it");
            RefreshSwitchMonitorTest.FakePanel.set(m60, m60, m120);
            settle(fx);
            assertAsks(fx, 60f, 1, "the screen follows the new limit");
        } finally {
            userLimit(0f);
        }
    }

    @Test
    @Config(sdk = 35, shadows = {GameFrameRateTest.FrameRateSurface.class, RefreshSwitchMonitorTest.FakePanel.class})
    public void anExternalScreenIsntHeldToTheLimit() {
        // A 120 Hz monitor on a phone limited to 60, whose switch takes longer than the check waits.
        Display.Mode m60 = RefreshSwitchMonitorTest.mode(1, 60f, 120f), m120 = RefreshSwitchMonitorTest.mode(2, 120f, 60f);
        userLimit(60f);
        try (PanelFixture fx = PanelFixture.openForRecovery(120, 120f, m60, m60, m120)) {
            fx.activity.desiredRefreshRate = 120f;
            fx.activity.externalPresentation = onAnotherDisplay(fx.activity);
            fx.attachSurface();
            fx.vote();
            ReflectionHelpers.callInstanceMethod(fx.activity.videoOutput, "startRefreshSwitchPolling");
            for (int i = 0; i < 2; i++) {
                settle(fx);
                assertVotes(fx, 120f, "the monitor keeps its time to switch");
            }
        } finally {
            userLimit(0f);
        }
    }

    @Test
    @Config(sdk = 35, shadows = {GameFrameRateTest.FrameRateSurface.class, RefreshSwitchMonitorTest.FakePanel.class})
    public void theLimitStaysWithTheScreenItHolds() {
        Display.Mode[] modes = tabletModes();
        userLimit(120f);
        try (PanelFixture fx = PanelFixture.openForRecovery(165, 165f, modes[1], modes)) {
            begin(fx);
            settle(fx);
            assertAsks(fx, 120f, 3, "the tablet's own screen");
            fx.activity.externalPresentation = onAnotherDisplay(fx.activity);
            fx.vote();
            assertVotes(fx, 165f, "a monitor");
            settle(fx);
            assertVotes(fx, 165f, "a monitor that stays behind");
            fx.activity.externalPresentation = null;
            fx.vote();
            assertAsks(fx, 120f, 3, "back on the tablet");
        } finally {
            userLimit(0f);
        }
    }

    @Test
    @Config(sdk = 35, shadows = {GameFrameRateTest.FrameRateSurface.class, RefreshSwitchMonitorTest.FakePanel.class})
    public void votesForTheGameStayWithinTheLimitAndTheStatusLineDoesntBlameItForThem() {
        ReflectionHelpers.setStaticField(MediaCodecHelper.class, "initialized", true);
        Display.Mode[] modes = tabletModes();
        userLimit(120f);
        try (PanelFixture fx = PanelFixture.openForRecovery(165, 165f, modes[1], modes)) {
            StreamMessages messages = ReflectionHelpers.getField(fx.activity, "messages");
            fx.activity.prefConfig.contentRateFrameRate = true;
            begin(fx);
            settle(fx);
            RefreshSwitchMonitorTest.FakePanel.set(modes[2], modes);
            contentRate(fx, 144_000);
            assertVotes(fx, 120f, "a game at 144 fps, above the limit");
            fx.activity.videoOutput.refresh.pollRefreshSwitchTick();
            assertEquals(java.util.Collections.singletonList(limitNote(fx, "165", "120", "120")), messages.notes());

            // With a lower refresh rate allowed the screen follows the game: no longer the limit's doing.
            fx.activity.prefConfig.reduceRefreshRate = true;
            contentRate(fx, 60_000);
            assertVotes(fx, 60f, "a game at 60 fps");
            RefreshSwitchMonitorTest.FakePanel.set(modes[1], modes);
            fx.activity.videoOutput.refresh.pollRefreshSwitchTick();
            assertTrue(messages.notes().toString(), messages.notes().isEmpty());
        } finally {
            userLimit(0f);
        }
    }

    @Test
    @Config(sdk = 35, shadows = {GameFrameRateTest.FrameRateSurface.class, RefreshSwitchMonitorTest.FakePanel.class})
    public void withVrrTheHighestRateWithinTheLimitCountsEvenOrNot() {
        ReflectionHelpers.setStaticField(MediaCodecHelper.class, "initialized", true);
        float[] rates = {60f, 80f, 100f, 120f};
        Display.Mode[] modes = new Display.Mode[rates.length];
        for (int i = 0; i < rates.length; i++) modes[i] = RefreshSwitchMonitorTest.mode(i + 1, rates[i], rates);
        userLimit(100f);
        try (PanelFixture fx = PanelFixture.openForRecovery(60, 120f, modes[0], modes)) {
            StreamMessages messages = ReflectionHelpers.getField(fx.activity, "messages");
            fx.activity.prefConfig.vrr = true;
            fx.activity.vrrRefreshRate = 120f;
            begin(fx);
            assertAsks(fx, 120f, 4, "the screen's top rate first");
            settle(fx);
            assertAsks(fx, 100f, 3, "100 Hz isn't even for 60 fps");
            RefreshSwitchMonitorTest.FakePanel.set(modes[2], modes);
            fx.activity.videoOutput.refresh.pollRefreshSwitchTick();
            assertEquals(java.util.Collections.singletonList(limitNote(fx, "120", "100", "100")), messages.notes());

            contentRate(fx, 60_000);
            assertVotes(fx, 60f, "a game at 60 fps doesn't get its 120 Hz above the limit");
            contentRate(fx, 40_000);
            assertVotes(fx, 80f, "a game at 40 fps gets twice its rate");
            RefreshSwitchMonitorTest.FakePanel.set(modes[1], modes);
            fx.activity.videoOutput.refresh.pollRefreshSwitchTick();
            assertTrue(messages.notes().toString(), messages.notes().isEmpty());
        } finally {
            userLimit(0f);
        }
    }

    @Test
    @Config(sdk = 35, shadows = {GameFrameRateTest.FrameRateSurface.class, RefreshSwitchMonitorTest.FakePanel.class})
    public void theRateWithinTheLimitIsEvenByTheSameMeasureAsEverywhere() {
        float[][] cases = {
                // stream, limit, wanted, then the screen's modes
                {60f, 90f, 59.94f, 59.94f, 90f, 119.88f},
                // Without an even rate the highest one, as on a 90 Hz screen without a limit.
                {120f, 90f, 90f, 60f, 90f, 120f},
                {165f, 120f, 120f, 60f, 90f, 120f, 165f},
        };
        for (float[] c : cases) {
            Display.Mode[] modes = new Display.Mode[c.length - 3];
            for (int i = 0; i < modes.length; i++) modes[i] = RefreshSwitchMonitorTest.mode(i + 1, c[i + 3]);
            try (PanelFixture fx = PanelFixture.open(new PreferenceConfiguration(), modes[0], modes)) {
                assertEquals(java.util.Arrays.toString(c), c[2], com.limelight.binding.video.DisplayFrameRatePolicy.withinUserLimit(
                        c[c.length - 1], c[1], Math.round(c[0]), fx.activity.videoOutput.getVideoDisplay()), 0f);
            }
        }
    }

    /** The HONOR tablet: 60, 90 and 120 Hz, and it goes to 60 or 90 by itself whatever is asked for. */
    private static final float[] TABLET = {60f, 90f, 120.00001f};

    private static Display.Mode[] modesAt(float... rates) {
        Display.Mode[] modes = new Display.Mode[rates.length];
        for (int i = 0; i < rates.length; i++) modes[i] = RefreshSwitchMonitorTest.mode(i + 1, rates[i], rates);
        return modes;
    }

    /** One whole try of the recovery at the screen's present rate: asked again, the heartbeat, the pause and its end. */
    private static void tryInVain(PanelFixture fx) {
        settle(fx);
        for (int i = 0; i < 6; i++) lookAgain(fx);
        assertNull("the try is over", fx.activity.videoOutput.refresh.refreshHeartbeat);
        ShadowSystemClock.advanceBy(Duration.ofSeconds(18));
    }

    /** From here on every vote of ours shows: whatever the screen does, none may come. */
    private static void assertAsksForNothingMore(PanelFixture fx, Display.Mode[] modes, int... ids) {
        GameFrameRateTest.FrameRateSurface vote = Shadow.extract(fx.surface);
        vote.frameRate = -1f;
        for (int round = 0; round < 3; round++) {
            for (int id : ids) {
                RefreshSwitchMonitorTest.FakePanel.set(modes[id - 1], modes);
                for (int i = 0; i < 25; i++) {
                    lookAgain(fx);
                    assertNull(fx.activity.videoOutput.refresh.refreshHeartbeat);
                }
            }
        }
        assertVotes(fx, -1f, "no vote of ours any more");
    }

    @Test
    @Config(sdk = 35, shadows = {GameFrameRateTest.FrameRateSurface.class, RefreshSwitchMonitorTest.FakePanel.class})
    public void aScreenThatRefusesARateTwiceIsAskedForOneThatFitsTheStreamAndLeftAlone() {
        Display.Mode[] modes = modesAt(TABLET);
        try (PanelFixture fx = PanelFixture.openForRecovery(60, 120f, modes[2], modes)) {
            begin(fx);
            RefreshSwitchMonitorTest.FakePanel.set(modes[1], modes);
            tryInVain(fx);
            assertAsks(fx, 120.00001f, 3, "after the first try");
            // By itself at 60 for a while, where 60 fps look even: no try.
            RefreshSwitchMonitorTest.FakePanel.set(modes[0], modes);
            for (int i = 0; i < 20; i++) lookAgain(fx);
            assertNull(fx.activity.videoOutput.refresh.refreshHeartbeat);
            RefreshSwitchMonitorTest.FakePanel.set(modes[1], modes);
            tryInVain(fx);
            assertAsks(fx, 60f, 1, "after the second one, though the screen ran at 90 too");
            // Followed, for longer than a rate has to stay, or not: nothing more from us.
            assertAsksForNothingMore(fx, modes, 1, 1, 2, 3, 2);
            fx.vote();
            assertAsks(fx, 60f, 1, "a new surface in the same stream");
        }
        // The next stream asks for the best rate again, also while the screen is still at 60 Hz.
        RefreshSwitchMonitorTest.FakePanel.set(modes[0], modes);
        try (PanelFixture fx = PanelFixture.openForRecovery(60, 120f, modes[0], modes)) {
            begin(fx);
            assertAsks(fx, 120.00001f, 3, "the next stream");
        }
    }

    @Test
    @Config(sdk = 35, shadows = {GameFrameRateTest.FrameRateSurface.class, RefreshSwitchMonitorTest.FakePanel.class})
    public void aScreenThatOnlyDipsKeepsItsRate() {
        Display.Mode[] modes = modesAt(TABLET);
        try (PanelFixture fx = PanelFixture.openForRecovery(60, 120f, modes[2], modes)) {
            begin(fx);
            // Back at the first try, then at the second one after a first in vain, each time for longer.
            for (int before = 0; before < 2; before++) {
                RefreshSwitchMonitorTest.FakePanel.set(modes[1], modes);
                for (int i = 0; i < before; i++) tryInVain(fx);
                settle(fx);
                RefreshSwitchMonitorTest.FakePanel.set(modes[2], modes);
                for (int i = 0; i < 40; i++) lookAgain(fx);
                assertAsks(fx, 120.00001f, 3, "back after " + before + " tries in vain");
            }
            // It dips once more: that is a first try again.
            RefreshSwitchMonitorTest.FakePanel.set(modes[1], modes);
            tryInVain(fx);
            assertAsks(fx, 120.00001f, 3, "tries that lie far apart don't add up");
        }
    }

    @Test
    @Config(sdk = 35, shadows = {GameFrameRateTest.FrameRateSurface.class, RefreshSwitchMonitorTest.FakePanel.class})
    public void aRateThatComesBackForAMomentOnlyIsRefusedAllTheSame() {
        Display.Mode[] modes = modesAt(TABLET);
        try (PanelFixture fx = PanelFixture.openForRecovery(60, 120f, modes[2], modes)) {
            begin(fx);
            RefreshSwitchMonitorTest.FakePanel.set(modes[1], modes);
            tryInVain(fx);
            RefreshSwitchMonitorTest.FakePanel.set(modes[2], modes);
            for (int i = 0; i < 10; i++) lookAgain(fx);
            RefreshSwitchMonitorTest.FakePanel.set(modes[1], modes);
            tryInVain(fx);
            assertAsks(fx, 60f, 1, "ten seconds at 120 Hz, as after a touch");
        }
    }

    @Test
    @Config(sdk = 35, shadows = {GameFrameRateTest.FrameRateSurface.class, RefreshSwitchMonitorTest.FakePanel.class})
    public void aScreenThatHoldsNeitherRateIsLeftAloneToo() {
        // 50 fps are even at none of the three: the fastest rate the screen did run at, and then it doesn't hold that either.
        Display.Mode[] modes = modesAt(TABLET);
        try (PanelFixture fx = PanelFixture.openForRecovery(50, 120f, modes[2], modes)) {
            begin(fx);
            assertAsks(fx, 120.00001f, 3, "at first");
            RefreshSwitchMonitorTest.FakePanel.set(modes[1], modes);
            tryInVain(fx);
            tryInVain(fx);
            assertAsks(fx, 90f, 2, "after two tries");
            assertAsksForNothingMore(fx, modes, 1, 2, 1, 1, 3);
        }
    }

    @Test
    @Config(sdk = 35, shadows = {GameFrameRateTest.FrameRateSurface.class, RefreshSwitchMonitorTest.FakePanel.class})
    public void noStreamIsGivenARateBelowItsOwn() {
        float[][] cases = {{120f, 60f, 90f, 120f}, {90f, 60f, 90f}};
        for (float[] c : cases) {
            Display.Mode[] modes = modesAt(java.util.Arrays.copyOfRange(c, 1, c.length));
            int top = modes.length;
            try (PanelFixture fx = PanelFixture.openForRecovery((int) c[0], c[0], modes[top - 1], modes)) {
                begin(fx);
                RefreshSwitchMonitorTest.FakePanel.set(modes[top - 2], modes);
                for (int i = 0; i < 3; i++) {
                    tryInVain(fx);
                    assertAsks(fx, c[0], top, c[0] + " fps, try " + i);
                }
                // Then the tries go on as before (#168): a touch may bring the rate back any time.
                settle(fx);
                assertNotNull(c[0] + " fps", fx.activity.videoOutput.refresh.refreshHeartbeat);
            }
        }
    }

    @Test
    @Config(sdk = 35, shadows = {GameFrameRateTest.FrameRateSurface.class, RefreshSwitchMonitorTest.FakePanel.class})
    public void aStreamThatIsEvenAtTheScreensOwnChoiceNeedsNoTry() {
        // 30 fps at 60 and 90 Hz; 60 fps on a 60 and 90 Hz screen asks for 60 from the start.
        Object[][] cases = {{30, modesAt(TABLET), 120.00001f, 3}, {60, modesAt(60f, 90f), 60f, 1}};
        for (Object[] c : cases) {
            Display.Mode[] modes = (Display.Mode[]) c[1];
            try (PanelFixture fx = PanelFixture.openForRecovery((int) c[0], modes.length == 2 ? 90f : 120f, modes[modes.length - 1], modes)) {
                begin(fx);
                assertAsks(fx, (float) c[2], (int) c[3], c[0] + " fps");
                assertAsksForNothingMore(fx, modes, 2, 1, 2);
            }
        }
    }

    @Test
    @Config(sdk = 35, shadows = {GameFrameRateTest.FrameRateSurface.class, RefreshSwitchMonitorTest.FakePanel.class})
    public void withVrrTheScreensTopRateIsAskedForAsBefore() {
        Display.Mode[] modes = modesAt(TABLET);
        try (PanelFixture fx = PanelFixture.openForRecovery(60, 120f, modes[2], modes)) {
            fx.activity.prefConfig.vrr = true;
            begin(fx);
            RefreshSwitchMonitorTest.FakePanel.set(modes[1], modes);
            for (int i = 0; i < 3; i++) {
                tryInVain(fx);
                assertVotes(fx, 120f, "try " + i);
            }
        }
    }

    @Test
    @Config(sdk = 35, shadows = {GameFrameRateTest.FrameRateSurface.class, RefreshSwitchMonitorTest.FakePanel.class})
    public void theOtherSideOfAFoldableIsAskedAnew() {
        Display.Mode[] modes = modesAt(TABLET);
        try (PanelFixture fx = PanelFixture.openForRecovery(60, 120f, modes[2], modes)) {
            begin(fx);
            RefreshSwitchMonitorTest.FakePanel.set(modes[1], modes);
            tryInVain(fx);
            tryInVain(fx);
            assertAsks(fx, 60f, 1, "the side that refuses 120 Hz");
            Display.Mode cover60 = RefreshSwitchMonitorTest.mode(1, 904, 2316, 60f), cover120 = RefreshSwitchMonitorTest.mode(3, 904, 2316, 120f);
            RefreshSwitchMonitorTest.FakePanel.set(cover60, cover60, cover120);
            // Android's word of the fold, without the check for another picture size, then the next look.
            ReflectionHelpers.setField(fx.activity, "connected", false);
            ReflectionHelpers.callInstanceMethod(fx.activity.videoOutput, "onDisplayModesChanged");
            ReflectionHelpers.setField(fx.activity, "connected", true);
            assertEquals("the window", 3, fx.activity.getWindow().getAttributes().preferredDisplayModeId);
            lookAgain(fx);
            assertVotes(fx, 120.00001f, "the other side has refused nothing");
            assertEquals("the window still", 3, fx.activity.getWindow().getAttributes().preferredDisplayModeId);
        }
    }

    @Test
    @Config(sdk = 35, shadows = {GameFrameRateTest.FrameRateSurface.class, RefreshSwitchMonitorTest.FakePanel.class})
    public void aStreamThatBecomesFasterThanTheRateTakenStartsAnew() {
        Display.Mode[] modes = modesAt(TABLET);
        try (PanelFixture fx = PanelFixture.openForRecovery(60, 120f, modes[2], modes); RatesTaken taken = new RatesTaken()) {
            begin(fx);
            RefreshSwitchMonitorTest.FakePanel.set(modes[1], modes);
            tryInVain(fx);
            tryInVain(fx);
            assertAsks(fx, 60f, 1, "60 fps");
            lookAgain(fx);
            streamRate(fx, 120);
            for (int i = 0; i < 4; i++) {
                assertAsks(fx, 120.00001f, 3, "120 fps after " + i + " tries");
                tryInVain(fx);
            }
            assertEquals("no word of a rate that wasn't taken", 1, taken.lines);
            // 90 fps: its first try counts as the first one, whatever failed before.
            streamRate(fx, 60);
            assertAsks(fx, 60f, 1, "60 fps again");
            lookAgain(fx);
            streamRate(fx, 90);
            for (int i = 0; i < 3; i++) lookAgain(fx);
            RefreshSwitchMonitorTest.FakePanel.set(modes[0], modes);
            tryInVain(fx);
            assertAsks(fx, 120.00001f, 3, "90 fps after the first try");
            tryInVain(fx);
            assertAsks(fx, 90f, 2, "90 fps after the second one");
            assertEquals(2, taken.lines);
            assertAsksForNothingMore(fx, modes, 1, 2, 1);
        }
    }

    /** What a change of the stream's frame rate does to the vote. */
    private static void streamRate(PanelFixture fx, int fps) {
        fx.activity.prefConfig.fps = fps;
        fx.activity.videoOutput.refresh.refreshSurfaceFrameRateVote();
    }

    /** The log's lines about a rate the stream has taken, from here on. */
    private static final class RatesTaken extends java.util.logging.Handler implements AutoCloseable {
        private final java.util.logging.Logger logger = java.util.logging.Logger.getLogger(LimeLog.class.getName());
        int lines;

        RatesTaken() {
            logger.addHandler(this);
        }

        @Override public void publish(java.util.logging.LogRecord record) {
            if (record.getMessage().contains("Hz until the stream ends")) lines++;
        }

        @Override public void flush() {}

        @Override public void close() {
            logger.removeHandler(this);
        }
    }

    @Test
    @Config(sdk = 35, shadows = {GameFrameRateTest.FrameRateSurface.class, RefreshSwitchMonitorTest.FakePanel.class})
    public void aRateAboveTheVoteIsNoneTheScreenSettledFor() {
        Display.Mode[] modes = modesAt(60f, 90f, 120.00001f, 144f);
        try (PanelFixture fx = PanelFixture.openForRecovery(60, 144f, modes[2], modes)) {
            begin(fx);
            assertAsks(fx, 120.00001f, 3, "144 Hz would be uneven");
            RefreshSwitchMonitorTest.FakePanel.set(modes[3], modes);
            lookAgain(fx);
            RefreshSwitchMonitorTest.FakePanel.set(modes[1], modes);
            tryInVain(fx);
            tryInVain(fx);
            assertAsks(fx, 60f, 1, "the screen ran at 144 too");
        }
    }

    @Test
    public void fractionalLaunchRefreshRateIsPreservedInClientRefreshRateX100() {
        // Issue #119: explicit fractional stream rate (e.g. 120.04 on nominal 120.0 Hz Fold7)
        // must survive into RTSP clientRefreshRateX100 instead of being overwritten with 12000.
        assertEquals(12004, GameStreamUiSetup.clientRefreshRateX100(12004, 120, 120.0f));
        assertEquals(11988, GameStreamUiSetup.clientRefreshRateX100(11988, 120, 120.0f));
        assertEquals(5994, GameStreamUiSetup.clientRefreshRateX100(5994, 60, 120.0f));
        // Unset launchRefreshRateX100 or a stream clamped to a different integer rate keeps desiredRefreshRate.
        assertEquals(12000, GameStreamUiSetup.clientRefreshRateX100(0, 120, 120.0f));
        assertEquals(5994, GameStreamUiSetup.clientRefreshRateX100(0, 60, 59.94f));
        assertEquals(6000, GameStreamUiSetup.clientRefreshRateX100(12004, 60, 60.0f));
    }

    @Test
    public void thePcIsToldTheScreensRateAndNeverMoreThanTheScreenHas() {
        assertEquals(12000, GameStreamUiSetup.screenRateX100(120f, 120f));
        assertEquals(5994, GameStreamUiSetup.screenRateX100(59.94f, 120f));
        // VRR asks for the rate chosen in Settings when that is above the screen's.
        assertEquals(9000, GameStreamUiSetup.screenRateX100(144f, 90f));
        assertEquals(6000, GameStreamUiSetup.screenRateX100(60f, 0f));
    }

    @Test
    @Config(sdk = 36, shadows = {GameFrameRateTest.FrameRateSurface.class, RefreshSwitchMonitorTest.FakePanel.class})
    public void passiveHudOverlaysOptOutOfFrameRateVotingAcrossPinnedAndArrModes() {
        Display.Mode m60 = RefreshSwitchMonitorTest.mode(1, 60f, 120f);
        Display.Mode m120 = RefreshSwitchMonitorTest.mode(2, 120f, 60f);
        PreferenceConfiguration prefs = new PreferenceConfiguration();
        prefs.width = 2400;
        prefs.height = 1080;
        prefs.fps = 120;
        prefs.vrr = true;
        try (PanelFixture fx = PanelFixture.openWithGameLayout(prefs, m120, m60, m120)) {
            ReflectionHelpers.setField(fx.activity, "panelMaxRefreshRate", 120f);
            // Pinned non-ARR 120 Hz mode: video view votes 120 Hz, passive HUD views vote NO_PREFERENCE.
            fx.vote();
            assertEquals(120f, fx.streamView.getChildAt(0).getRequestedFrameRate(), 0f);
            assertPassiveOverlaysNoPreference(fx.activity);

            // Android 16 ARR mode: video view resets to DEFAULT while passive HUD views stay NO_PREFERENCE.
            ReflectionHelpers.setField(fx.activity, "useArr", true);
            fx.vote();
            assertEquals(View.REQUESTED_FRAME_RATE_CATEGORY_DEFAULT, fx.streamView.getChildAt(0).getRequestedFrameRate(), 0f);
            assertPassiveOverlaysNoPreference(fx.activity);
        }
    }

    /** Scoped Game + FakePanel + SurfaceTexture/Surface fixture owning teardown across all panel tests. */
    private static final class PanelFixture implements AutoCloseable {
        final Game activity;
        final StreamView streamView;
        final android.widget.FrameLayout holder;
        final SurfaceTexture texture;
        final Surface surface;
        final boolean stopPolling;
        boolean stopKeepaliveOnClose;

        private PanelFixture(Game activity, StreamView streamView, android.widget.FrameLayout holder,
                             boolean stopPolling) {
            this.activity = activity;
            this.streamView = streamView;
            this.holder = holder;
            this.stopPolling = stopPolling;
            this.texture = new SurfaceTexture(0);
            this.surface = new Surface(texture);
        }

        static PanelFixture open(PreferenceConfiguration prefs, Display.Mode current, Display.Mode... modes) {
            RefreshSwitchMonitorTest.FakePanel.set(current, modes);
            Game activity = Robolectric.buildActivity(Game.class).get();
            StreamView view = new StreamView(activity);
            view.initializeSurface();
            ReflectionHelpers.setField(activity, "prefConfig", prefs);
            ReflectionHelpers.setField(activity, "streamView", view);
            ReflectionHelpers.setField(activity, "renderView", view);
            return new PanelFixture(activity, view, null, false);
        }

        static PanelFixture openWithFakeHolder(PreferenceConfiguration prefs, Display.Mode current,
                                               Display.Mode... modes) {
            RefreshSwitchMonitorTest.FakePanel.set(current, modes);
            Game activity = Robolectric.buildActivity(Game.class).get();
            ReflectionHelpers.setField(activity, "prefConfig", prefs);
            SurfaceHolder fakeHolder = new ShadowSurfaceView.FakeSurfaceHolder();
            StreamView view = new StreamView(activity) {
                @Override public SurfaceHolder getHolder() { return fakeHolder; }
            };
            ReflectionHelpers.setField(activity, "streamView", view);
            ReflectionHelpers.setField(activity, "renderView", view);
            return new PanelFixture(activity, view, null, false);
        }

        static PanelFixture openForRecovery(int fps, float panelMaxHz, Display.Mode current, Display.Mode... modes) {
            RefreshSwitchMonitorTest.FakePanel.set(current, modes);
            Game activity = Robolectric.buildActivity(Game.class).get();
            PreferenceConfiguration prefs = new PreferenceConfiguration();
            prefs.width = 2400;
            prefs.height = 1080;
            prefs.fps = fps;
            android.widget.FrameLayout holder = new android.widget.FrameLayout(activity);
            StreamView view = new StreamView(activity);
            view.initializeSurface();
            holder.addView(view);
            attachOverlayViews(activity, holder);
            ReflectionHelpers.setField(activity, "prefConfig", prefs);
            ReflectionHelpers.setField(activity, "streamView", view);
            ReflectionHelpers.setField(activity, "renderView", view);
            ReflectionHelpers.setField(activity, "connected", true);
            ReflectionHelpers.setField(activity, "foreground", true);
            if (panelMaxHz > 0f) {
                ReflectionHelpers.setField(activity, "panelMaxRefreshRate", panelMaxHz);
            }
            return new PanelFixture(activity, view, holder, true);
        }

        static PanelFixture openWithGameLayout(PreferenceConfiguration prefs, Display.Mode current,
                                               Display.Mode... modes) {
            RefreshSwitchMonitorTest.FakePanel.set(current, modes);
            Game activity = Robolectric.buildActivity(Game.class).get();
            activity.setContentView(R.layout.activity_game);
            StreamView view = activity.findViewById(R.id.surfaceView);
            view.initializeSurface();
            ReflectionHelpers.setField(activity, "prefConfig", prefs);
            ReflectionHelpers.setField(activity, "streamView", view);
            ReflectionHelpers.setField(activity, "renderView", view);
            ReflectionHelpers.setField(activity, "performanceOverlayView", activity.findViewById(R.id.performanceOverlay));
            ReflectionHelpers.setField(activity, "performanceOverlayScroll", activity.findViewById(R.id.performanceOverlayScroll));
            ReflectionHelpers.setField(activity, "streamMenuHint", activity.findViewById(R.id.streamMenuHint));
            ReflectionHelpers.setField(activity, "notificationOverlayView", activity.findViewById(R.id.notificationOverlay));
            return new PanelFixture(activity, view, null, false);
        }

        void prepareDisplay() {
            ReflectionHelpers.callInstanceMethod(activity.videoOutput, "prepareDisplayForRendering");
        }

        void attachSurface() {
            ReflectionHelpers.setField(activity, "videoSurface", surface);
            ReflectionHelpers.setField(activity, "surfaceCreated", true);
        }

        void vote() {
            ReflectionHelpers.callInstanceMethod(activity.videoOutput, "voteSurfaceFrameRate",
                    ReflectionHelpers.ClassParameter.from(Surface.class, surface));
        }

        @Override
        public void close() {
            if (stopKeepaliveOnClose) {
                ReflectionHelpers.setField(activity, "connected", false);
                activity.videoOutput.updateCompositorHeartbeat();
            }
            if (stopPolling) {
                ReflectionHelpers.callInstanceMethod(activity.videoOutput, "stopRefreshSwitchPolling");
                Shadows.shadowOf(Looper.getMainLooper()).idle();
            }
            RefreshSwitchMonitorTest.FakePanel.clear();
            surface.release();
            texture.release();
        }
    }

    private static void assertPassiveOverlaysNoPreference(Game activity) {
        float none = View.REQUESTED_FRAME_RATE_CATEGORY_NO_PREFERENCE;
        assertEquals(none, ((View) activity.findViewById(R.id.performanceOverlayScroll)).getRequestedFrameRate(), 0f);
        assertEquals(none, ((View) activity.findViewById(R.id.performanceOverlay)).getRequestedFrameRate(), 0f);
        assertEquals(none, ((View) activity.findViewById(R.id.performanceOverlayColumn2)).getRequestedFrameRate(), 0f);
        assertEquals(none, ((View) activity.findViewById(R.id.streamMenuHint)).getRequestedFrameRate(), 0f);
        assertEquals(none, ((View) activity.findViewById(R.id.notificationOverlay)).getRequestedFrameRate(), 0f);
        assertEquals(none, ((View) activity.findViewById(R.id.backgroundTouchView)).getRequestedFrameRate(), 0f);
        assertEquals(none, ((View) activity.findViewById(R.id.localCursor)).getRequestedFrameRate(), 0f);
        assertEquals(none, ((View) activity.findViewById(R.id.overlaySnapGuides)).getRequestedFrameRate(), 0f);
        assertEquals(none, ((View) activity.findViewById(R.id.inputOnlyStatus)).getRequestedFrameRate(), 0f);
    }

    private static void attachOverlayViews(Game activity, android.widget.FrameLayout holder) {
        android.widget.ScrollView scroll = new android.widget.ScrollView(activity);
        android.widget.LinearLayout row = new android.widget.LinearLayout(activity);
        android.widget.TextView col1 = new android.widget.TextView(activity);
        android.widget.TextView col2 = new android.widget.TextView(activity);
        col2.setId(R.id.performanceOverlayColumn2);
        row.addView(col1);
        row.addView(col2);
        scroll.addView(row);
        holder.addView(scroll);
        ReflectionHelpers.setField(activity, "performanceOverlayView", col1);
        ReflectionHelpers.setField(activity, "performanceOverlayScroll", scroll);
    }

    private static final class ContentRateRenderer extends MediaCodecDecoderRenderer {
        int contentMilliHz;

        ContentRateRenderer(Game activity, PreferenceConfiguration prefs) {
            super(activity, prefs, null, 0, false, false, "", null);
            ReflectionHelpers.setField(this, "refreshRate", prefs.fps);
            ReflectionHelpers.setField(this, "configuredFormat", MediaFormat.createVideoFormat("video/avc", 1280, 720));
        }

        @Override public int getContentRateMilliHz() {
            return contentMilliHz;
        }
    }
}

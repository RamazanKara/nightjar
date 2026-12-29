/**
 * Unit tests for opt-in Android 14+ {@code COLOR_MODE_HDR} window management and Vulkan HDR
 * recomposition retry on {@link Game}.
 */
package com.limelight;

import android.app.Application;
import android.content.Context;
import android.content.Intent;
import android.content.pm.ActivityInfo;
import android.preference.PreferenceManager;
import android.view.Display;
import android.view.WindowManager;

import com.limelight.binding.video.VulkanRendererBridge;
import com.limelight.computers.HostCapabilityCache;
import com.limelight.nvstream.http.TestHosts;
import com.limelight.nvstream.jni.MoonBridge;
import com.limelight.ui.StreamPresentation;

import org.junit.After;
import org.junit.Test;
import org.junit.runner.RunWith;
import org.robolectric.Robolectric;
import org.robolectric.RobolectricTestRunner;
import org.robolectric.RuntimeEnvironment;
import org.robolectric.Shadows;
import org.robolectric.annotation.Config;
import org.robolectric.annotation.Implementation;
import org.robolectric.annotation.Implements;
import org.robolectric.util.ReflectionHelpers;

import static org.junit.Assert.assertEquals;
import static org.junit.Assert.assertNotNull;

@RunWith(RobolectricTestRunner.class)
@Config(sdk = 34, application = Application.class,
        shadows = {
                PcViewLifecycleTest.NoNativeMoonBridge.class,
                GameHdrWindowColorModeTest.ToneMappedVulkan.class
        },
        instrumentedPackages = {"com.limelight.nvstream.jni", "com.limelight.binding.video"})
public class GameHdrWindowColorModeTest {
    @Implements(value = VulkanRendererBridge.class, isInAndroidSdk = false)
    public static class ToneMappedVulkan {
        static boolean toneMapped;

        @Implementation protected boolean isHdrToneMapped() {
            return toneMapped;
        }
        @Implementation protected String getRendererText() {
            return "Vulkan HDR10";
        }
        @Implementation protected void setHdrMode(boolean enabled, byte[] metadata) {}
    }

    private static void setBlurEnabledForTest(Boolean enabled) throws ClassNotFoundException {
        ReflectionHelpers.setStaticField(Class.forName("com.limelight.ui.MenuBlurWindow"), "enabledForTest", enabled);
    }

    @After
    public void tearDown() throws ClassNotFoundException {
        ToneMappedVulkan.toneMapped = false;
        setBlurEnabledForTest(null);
        PreferenceManager.getDefaultSharedPreferences(RuntimeEnvironment.getApplication()).edit().clear().commit();
    }

    public static class FocusedGame extends Game {
        @Override public boolean hasWindowFocus() { return true; }
    }

    @SuppressWarnings("deprecation")
    private static <T extends Game> T created(Class<T> cls, boolean colorModeEnabled) {
        Context context = RuntimeEnvironment.getApplication();
        Display display = context.getSystemService(WindowManager.class).getDefaultDisplay();
        Shadows.shadowOf(display).setDisplayHdrCapabilities(display.getDisplayId(), 1600, 800, 0.005f,
                Display.HdrCapabilities.HDR_TYPE_HDR10, Display.HdrCapabilities.HDR_TYPE_HDR10_PLUS);
        PreferenceManager.getDefaultSharedPreferences(context).edit()
                .putBoolean("checkbox_enable_hdr", true)
                .putBoolean("checkbox_hdr_window_color_mode", colorModeEnabled)
                .commit();
        HostCapabilityCache.save(context, "pc", TestHosts.caps(TestHosts.serverInfo("rubylight-30-serverinfo.xml")));
        Intent intent = new Intent(context, cls)
                .putExtra(Game.EXTRA_HOST, "192.0.2.1")
                .putExtra(Game.EXTRA_UNIQUEID, "device")
                .putExtra(Game.EXTRA_PC_UUID, "pc")
                .putExtra(Game.EXTRA_APP_ID, 11);
        T game = Robolectric.buildActivity(cls, intent).create().get();
        assertNotNull(game.decoderRenderer);
        return game;
    }

    private static Game created(boolean colorModeEnabled) {
        return created(Game.class, colorModeEnabled);
    }

    private static int countLog(String needle) {
        return LimeLog.getRedactedLog().split(java.util.regex.Pattern.quote(needle), -1).length - 1;
    }

    @Test
    public void settingOffLeavesWindowAtDefaultEvenInActiveHdr() {
        Game game = created(false);
        game.streamHdr = true;
        ReflectionHelpers.setField(game.decoderRenderer, "videoFormat", MoonBridge.VIDEO_FORMAT_H265_MAIN10);
        game.setHdrMode(true, null);
        assertEquals(ActivityInfo.COLOR_MODE_DEFAULT, game.getWindow().getAttributes().getColorMode());
    }

    @Test
    public void api34FollowsConfirmedTenBitHdrIgnoresPauseAndRestoresOnSdrPipToneMapOrExternal() {
        Game game = created(true);
        game.streamHdr = true;
        ReflectionHelpers.setField(game.decoderRenderer, "videoFormat", MoonBridge.VIDEO_FORMAT_H265_MAIN10);

        String hdrMsg = "HDR window color mode: hdr (hdrSdrRatioAvailable=";
        String defMsg = "HDR window color mode: default (hdrSdrRatioAvailable=";
        int hdrBefore = countLog(hdrMsg);
        int defBefore = countLog(defMsg);

        // Null host report stays default.
        game.videoOutput.refresh.checkHdrStatus();
        assertEquals(ActivityInfo.COLOR_MODE_DEFAULT, game.getWindow().getAttributes().getColorMode());
        assertEquals(hdrBefore, countLog(hdrMsg));

        // Confirmed 10-bit HDR turns COLOR_MODE_HDR on once.
        game.setHdrMode(true, null);
        assertEquals(ActivityInfo.COLOR_MODE_HDR, game.getWindow().getAttributes().getColorMode());
        assertEquals(hdrBefore + 1, countLog(hdrMsg));

        // Repeated 1 Hz polls do not re-apply or spam logs.
        game.videoOutput.refresh.checkHdrStatus();
        assertEquals(hdrBefore + 1, countLog(hdrMsg));

        // Pause and resume (foreground flip) do not churn window color mode.
        game.foreground = false;
        game.videoOutput.updateHdrWindowColorMode();
        assertEquals(ActivityInfo.COLOR_MODE_HDR, game.getWindow().getAttributes().getColorMode());
        game.foreground = true;
        game.videoOutput.updateHdrWindowColorMode();
        assertEquals(ActivityInfo.COLOR_MODE_HDR, game.getWindow().getAttributes().getColorMode());
        assertEquals(hdrBefore + 1, countLog(hdrMsg));
        assertEquals(defBefore, countLog(defMsg));

        // Host SDR switches back to default; HDR on switches back to HDR.
        game.setHdrMode(false, null);
        assertEquals(ActivityInfo.COLOR_MODE_DEFAULT, game.getWindow().getAttributes().getColorMode());
        assertEquals(defBefore + 1, countLog(defMsg));

        game.setHdrMode(true, null);
        assertEquals(ActivityInfo.COLOR_MODE_HDR, game.getWindow().getAttributes().getColorMode());
        assertEquals(hdrBefore + 2, countLog(hdrMsg));

        // 8-bit negotiated format resets to default via the 1 Hz status poll.
        ReflectionHelpers.setField(game.decoderRenderer, "videoFormat", MoonBridge.VIDEO_FORMAT_H265);
        game.videoOutput.refresh.checkHdrStatus();
        assertEquals(ActivityInfo.COLOR_MODE_DEFAULT, game.getWindow().getAttributes().getColorMode());
        ReflectionHelpers.setField(game.decoderRenderer, "videoFormat", MoonBridge.VIDEO_FORMAT_H265_MAIN10);
        game.videoOutput.refresh.checkHdrStatus();
        assertEquals(ActivityInfo.COLOR_MODE_HDR, game.getWindow().getAttributes().getColorMode());

        // Vulkan tone-mapping to SDR resets to default via the 1 Hz status poll.
        VulkanRendererBridge vulkan = ReflectionHelpers.callConstructor(VulkanRendererBridge.class,
                ReflectionHelpers.ClassParameter.from(long.class, 1L));
        ReflectionHelpers.setField(game.decoderRenderer, "vulkanRenderer", vulkan);
        ToneMappedVulkan.toneMapped = true;
        game.videoOutput.refresh.checkHdrStatus();
        assertEquals(ActivityInfo.COLOR_MODE_DEFAULT, game.getWindow().getAttributes().getColorMode());
        ToneMappedVulkan.toneMapped = false;
        game.videoOutput.refresh.checkHdrStatus();
        assertEquals(ActivityInfo.COLOR_MODE_HDR, game.getWindow().getAttributes().getColorMode());

        // Picture-in-picture resets to default via the lifecycle configuration callback.
        ReflectionHelpers.setField(Shadows.shadowOf(game), "isInPictureInPictureMode", true);
        game.lifecycle.onConfigurationChanged(game.getResources().getConfiguration());
        assertEquals(ActivityInfo.COLOR_MODE_DEFAULT, game.getWindow().getAttributes().getColorMode());
        ReflectionHelpers.setField(Shadows.shadowOf(game), "isInPictureInPictureMode", false);
        game.lifecycle.onConfigurationChanged(game.getResources().getConfiguration());
        assertEquals(ActivityInfo.COLOR_MODE_HDR, game.getWindow().getAttributes().getColorMode());

        // External presentation keeps both the presentation window and the phone window at default.
        Display display = game.getSystemService(WindowManager.class).getDefaultDisplay();
        StreamPresentation presentation = new StreamPresentation(game, display);
        game.externalPresentation = presentation;
        game.videoOutput.updateHdrWindowColorMode();
        assertEquals(ActivityInfo.COLOR_MODE_DEFAULT, game.getWindow().getAttributes().getColorMode());
        assertEquals(ActivityInfo.COLOR_MODE_DEFAULT, presentation.getWindow().getAttributes().getColorMode());
    }

    @Test
    @Config(sdk = 33)
    public void api33NeverSwitchesWindowColorMode() {
        Game game = created(true);
        game.streamHdr = true;
        ReflectionHelpers.setField(game.decoderRenderer, "videoFormat", MoonBridge.VIDEO_FORMAT_H265_MAIN10);
        game.setHdrMode(true, null);
        assertEquals(ActivityInfo.COLOR_MODE_DEFAULT, game.getWindow().getAttributes().getColorMode());
    }

    @Test
    public void checkHdrRecompositionRetriesWhenBlurTurnsOnAndLogsUnavailableOnce() throws ClassNotFoundException {
        Game game = created(FocusedGame.class, false);
        game.foreground = true;
        game.streamHdr = true;
        ReflectionHelpers.setField(game.decoderRenderer, "videoFormat", MoonBridge.VIDEO_FORMAT_H265_MAIN10);
        VulkanRendererBridge vulkan = ReflectionHelpers.callConstructor(VulkanRendererBridge.class,
                ReflectionHelpers.ClassParameter.from(long.class, 1L));
        ReflectionHelpers.setField(game.decoderRenderer, "vulkanRenderer", vulkan);
        game.setHdrMode(true, null);
        String unavailable = "Vulkan HDR output: no GPU composition";
        String requested = "Vulkan HDR output: one GPU composition";
        int unavailableBefore = countLog(unavailable);
        int requestedBefore = countLog(requested);

        // The connecting dialog initially covers the stream. Model its dismissal before polling.
        setBlurEnabledForTest(false);
        game.videoOutput.refresh.checkHdrRecomposition();
        assertEquals(unavailableBefore, countLog(unavailable));
        game.streamConnection.dismissConnecting();
        game.streamMenu = null;
        game.videoOutput.refresh.checkHdrRecomposition();
        game.videoOutput.refresh.checkHdrRecomposition();
        assertEquals(unavailableBefore + 1, countLog(unavailable));
        assertEquals(requestedBefore, countLog(requested));

        // A later poll can use blur once it becomes available, without another resume.
        setBlurEnabledForTest(true);
        game.videoOutput.refresh.checkHdrRecomposition();
        game.videoOutput.refresh.checkHdrRecomposition();
        assertEquals(requestedBefore + 1, countLog(requested));
    }
}

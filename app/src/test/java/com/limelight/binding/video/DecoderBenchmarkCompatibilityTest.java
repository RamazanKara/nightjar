package com.limelight.binding.video;

import android.app.Application;
import android.content.Context;
import android.preference.PreferenceManager;

import com.limelight.preferences.PreferenceConfiguration;
import com.limelight.utils.DeviceResults;

import org.junit.Test;
import org.junit.runner.RunWith;
import org.robolectric.RobolectricTestRunner;
import org.robolectric.RuntimeEnvironment;
import org.robolectric.annotation.Config;
import org.robolectric.shadows.MediaCodecInfoBuilder;
import org.robolectric.util.ReflectionHelpers;
import org.robolectric.util.ReflectionHelpers.ClassParameter;

import static org.junit.Assert.*;

@RunWith(RobolectricTestRunner.class)
@Config(sdk = 34, application = Application.class)
public class DecoderBenchmarkCompatibilityTest {
    private static String key(int mode) {
        return ReflectionHelpers.callStaticMethod(DecoderBenchmark.class, "key",
                ClassParameter.from(int.class, mode));
    }

    @Test
    public void xringResultIdentifiesTheBoostAndClearingTheOptInInvalidatesIt() {
        Application app = RuntimeEnvironment.getApplication();
        android.content.SharedPreferences prefs = PreferenceManager.getDefaultSharedPreferences(app);
        prefs.edit().putString(PreferenceConfiguration.CUSTOM_DECODER_FLAGS_PREF_STRING, "nightjar.xring-hevc=1").commit();
        String key = ReflectionHelpers.callStaticMethod(DecoderBenchmark.class, "key", ClassParameter.from(Context.class, app));
        android.content.SharedPreferences stored = app.getSharedPreferences("decoder_benchmark", Context.MODE_PRIVATE);
        stored.edit().clear().putString("key", key).putLong("c2.xring.hevc.decoder|video/hevc", 5800L)
                .putBoolean("xringBoost", true).commit();
        assertEquals("HEVC XRing 5.8 ms", DecoderBenchmark.summary(app));
        stored.edit().putBoolean("xringBoost", false).commit();
        assertEquals("HEVC 5.8 ms", DecoderBenchmark.summary(app));
        prefs.edit().clear().commit();
        assertNull(DecoderBenchmark.summary(app));
    }

    @Test
    public void storedMeasurementsMatchCurrentKeyAndRejectStaleKey() {
        Application app = RuntimeEnvironment.getApplication();
        String name = "c2.amlogic.hevc.decoder";
        android.media.MediaCodecInfo decoder = MediaCodecInfoBuilder.newBuilder().setName(name).build();
        app.getSharedPreferences("decoder_benchmark", Context.MODE_PRIVATE).edit().clear()
                .putString("key", key(PreferenceConfiguration.HEVC_LOW_LATENCY_AUTO))
                .putLong(name + "|video/hevc", 2500L).commit();
        assertEquals(2500L, DecoderBenchmark.result(app, decoder, "video/hevc"));
        assertNotNull(DecoderBenchmark.summary(app));
        DeviceResults results = new DeviceResults();
        DecoderBenchmark.addTo(app, results);
        assertTrue(results.decoderBenchmarkMeasured);
        assertEquals(1, results.decoders.size());

        // Switching the HEVC low-latency setting invalidates stored measurements.
        PreferenceManager.getDefaultSharedPreferences(app).edit()
                .putString(PreferenceConfiguration.HEVC_LOW_LATENCY_MODE_PREF_STRING, "on")
                .putBoolean(PreferenceConfiguration.DISABLE_HEVC_LOW_LATENCY_PREF_STRING, false)
                .commit();
        assertEquals(0L, DecoderBenchmark.result(app, decoder, "video/hevc"));
        assertNull(DecoderBenchmark.summary(app));
        PreferenceManager.getDefaultSharedPreferences(app).edit().clear().commit();

        app.getSharedPreferences("decoder_benchmark", Context.MODE_PRIVATE).edit()
                .putString("key", "stale-key").commit();
        assertEquals(0L, DecoderBenchmark.result(app, decoder, "video/hevc"));
        assertNull(DecoderBenchmark.summary(app));
        DeviceResults stale = new DeviceResults();
        DecoderBenchmark.addTo(app, stale);
        assertFalse(stale.decoderBenchmarkMeasured);
        assertEquals(0, stale.decoders.size());
    }

    /** HEVC gives its pictures out first and has them written last: up to Android 12 Automatic goes by the second. */
    @Test
    @Config(sdk = 32, shadows = com.limelight.PcViewLifecycleTest.NoNativeMoonBridge.class,
            instrumentedPackages = "com.limelight.nvstream.jni")
    public void automaticGoesByTheTimeUntilAPictureIsWritten() throws Exception {
        Application app = RuntimeEnvironment.getApplication();
        android.content.SharedPreferences stored = writtenLateByHevc(app);
        try (org.robolectric.android.controller.ActivityController<android.app.Activity> activity =
                     org.robolectric.Robolectric.buildActivity(android.app.Activity.class).create()) {
            assertNull("HEVC is left out", stream(activity.get()).hevcDecoder);
            assertEquals(4000L, DecoderBenchmark.writtenLagUs(app, "c2.acme.hevc.decoder", "video/hevc"));
            assertEquals("the settings and the export say what they always said", "H.264 2.5 ms \u00b7 HEVC 2.0 ms",
                    DecoderBenchmark.summary(app));

            // The stream starts with it: less for a smaller picture than the test's, the same for a larger one.
            MediaCodecDecoderRenderer renderer = stream(activity.get());
            renderer.configuredFormat = android.media.MediaFormat.createVideoFormat("video/hevc", 1920, 1080);
            renderer.videoDecoder = android.media.MediaCodec.createByCodecName("c2.acme.hevc.decoder");
            renderer.initialWidth = 1920;
            renderer.initialHeight = 1080;
            assertEquals("no output fence: what comes out is written", 0L,
                    (long) ReflectionHelpers.callInstanceMethod(renderer, "benchmarkedLagNs"));
            // nightjar#379: a decoder never asked for the fence, such as a MediaTek TV's, is never measured either.
            assertFalse("no questions on the video's surface", renderer.measuresWrites());
            renderer.configuredFormat.setInteger("vendor.qti-ext-output-fence.enable", 1);
            assertTrue(renderer.measuresWrites());
            long[] expected = {4_000_000L, 1_777_777L, 4_000_000L};
            int[] heights = {1080, 720, 2160};
            for (int i = 0; i < heights.length; i++) {
                renderer.initialWidth = heights[i] * 16 / 9;
                renderer.initialHeight = heights[i];
                assertEquals(expected[i], (long) ReflectionHelpers.callInstanceMethod(renderer, "benchmarkedLagNs"));
            }
            renderer.videoDecoder.release();
            renderer.videoDecoder = null;

            // Not known of one of them: the two kinds of time don't compare.
            stored.edit().remove(DecoderBenchmark.WRITTEN_PREFIX + "video/avc|c2.acme.avc.decoder").commit();
            assertNotNull(stream(activity.get()).hevcDecoder);
            assertEquals(0L, DecoderBenchmark.writtenLagUs(app, "c2.acme.avc.decoder", "video/avc"));

            stored.edit().putString("key", "stale-key").commit();
            assertEquals(0L, DecoderBenchmark.writtenLagUs(app, "c2.acme.hevc.decoder", "video/hevc"));
        } finally {
            MediaCodecHelper.forgetCodecList();
        }
    }

    /** From Android 13 on the screen takes a picture that is still being written: HEVC isn't given up for it. */
    @Test
    @Config(shadows = com.limelight.PcViewLifecycleTest.NoNativeMoonBridge.class,
            instrumentedPackages = "com.limelight.nvstream.jni")
    public void whereAnOpenPictureIsShownAutomaticGoesByWhenItIsGivenOut() {
        writtenLateByHevc(RuntimeEnvironment.getApplication());
        try (org.robolectric.android.controller.ActivityController<android.app.Activity> activity =
                     org.robolectric.Robolectric.buildActivity(android.app.Activity.class).create()) {
            assertNotNull(stream(activity.get()).hevcDecoder);
        } finally {
            MediaCodecHelper.forgetCodecList();
        }
    }

    private static android.content.SharedPreferences writtenLateByHevc(Application app) {
        ReflectionHelpers.setStaticField(MediaCodecHelper.class, "initialized", true);
        MediaCodecHelper.forgetCodecList();
        android.media.MediaCodecInfo avc = decoder("c2.acme.avc.decoder", "video/avc");
        android.media.MediaCodecInfo hevc = decoder("c2.acme.hevc.decoder", "video/hevc");
        org.robolectric.shadows.ShadowMediaCodecList.addCodec(avc);
        org.robolectric.shadows.ShadowMediaCodecList.addCodec(hevc);
        android.content.SharedPreferences stored = app.getSharedPreferences("decoder_benchmark", Context.MODE_PRIVATE);
        stored.edit().clear().putString("key", key(PreferenceConfiguration.HEVC_LOW_LATENCY_AUTO))
                .putLong("c2.acme.avc.decoder|video/avc", 2500L)
                .putLong("c2.acme.hevc.decoder|video/hevc", 2000L)
                .putLong(DecoderBenchmark.WRITTEN_PREFIX + "video/avc|c2.acme.avc.decoder", 2800L)
                .putLong(DecoderBenchmark.WRITTEN_PREFIX + "video/hevc|c2.acme.hevc.decoder", 6000L).commit();
        return stored;
    }

    private static MediaCodecDecoderRenderer stream(android.app.Activity activity) {
        PreferenceConfiguration prefs = new PreferenceConfiguration();
        prefs.videoFormat = PreferenceConfiguration.FormatOption.AUTO;
        return new MediaCodecDecoderRenderer(activity, prefs, null, 0, false, false, "", null);
    }

    private static android.media.MediaCodecInfo decoder(String name, String mime) {
        java.util.Map<String, java.util.List<String>> parameters =
                ReflectionHelpers.getStaticField(MediaCodecHelper.class, "vendorParameterCache");
        parameters.put(name, new java.util.ArrayList<>());
        return MediaCodecInfoBuilder.newBuilder().setName(name).setIsHardwareAccelerated(true).setCapabilities(
                MediaCodecInfoBuilder.CodecCapabilitiesBuilder.newBuilder()
                        .setMediaFormat(android.media.MediaFormat.createVideoFormat(mime, 1920, 1080))
                        .setProfileLevels(new android.media.MediaCodecInfo.CodecProfileLevel[0])
                        .setColorFormats(new int[] {
                                android.media.MediaCodecInfo.CodecCapabilities.COLOR_FormatYUV420Flexible}).build()).build();
    }

    @Test
    public void autoKeyKeepsExistingFormat() {
        assertTrue(key(PreferenceConfiguration.HEVC_LOW_LATENCY_AUTO).endsWith("|hevc-low-latency-off=false"));
        assertTrue(key(PreferenceConfiguration.HEVC_LOW_LATENCY_OFF).endsWith("|hevc-low-latency-off=true"));
        assertTrue(key(PreferenceConfiguration.HEVC_LOW_LATENCY_ON)
                .endsWith("|hevc-low-latency-off=false|hevc-low-latency-on"));
    }

    @Test
    public void summaryRespectsMediaTekModeAndQuarantineAndInterruptedRemeasureClearsStaleEntries() {
        Application app = RuntimeEnvironment.getApplication();
        PreferenceManager.getDefaultSharedPreferences(app).edit().clear().commit();
        VendorKeyHangs.clear(app);
        android.content.SharedPreferences stored = app.getSharedPreferences("decoder_benchmark", Context.MODE_PRIVATE);
        String oldKey = key(PreferenceConfiguration.HEVC_LOW_LATENCY_AUTO);
        stored.edit().clear()
                .putString("key", oldKey)
                .putBoolean("complete", true)
                .putLong("c2.mtk.avc.decoder|video/avc", 2000L)
                .putLong("c2.mtk.hevc.decoder|video/hevc", 3000L)
                .putLong("c2.mtk.av1.decoder|video/av01", 4000L)
                .commit();
        assertNotNull(DecoderBenchmark.summary(app));

        // Switching MediaTek mode invalidates summary() as well as result().
        PreferenceManager.getDefaultSharedPreferences(app).edit()
                .putString(PreferenceConfiguration.MTK_LOW_LATENCY_MODE_PREF_STRING, "off")
                .commit();
        assertNull(DecoderBenchmark.summary(app));

        // AV1's own setting does too, and its Auto keeps the measurements made before it existed.
        PreferenceManager.getDefaultSharedPreferences(app).edit().clear()
                .putString(PreferenceConfiguration.AV1_LOW_LATENCY_MODE_PREF_STRING, "auto").commit();
        assertNotNull(DecoderBenchmark.summary(app));
        PreferenceManager.getDefaultSharedPreferences(app).edit()
                .putString(PreferenceConfiguration.AV1_LOW_LATENCY_MODE_PREF_STRING, "off").commit();
        assertNull(DecoderBenchmark.summary(app));
        PreferenceManager.getDefaultSharedPreferences(app).edit().clear()
                .putString(PreferenceConfiguration.MTK_LOW_LATENCY_MODE_PREF_STRING, "off").commit();

        // Interrupted remeasurement under the new key (only H.264 finishes before a stream starts)
        // must drop previous-generation HEVC/AV1 timings atomically.
        String newKey = oldKey + "|mtk-low-latency-off";
        android.content.SharedPreferences.Editor editor = DecoderBenchmark.beginGeneration(stored, false);
        editor.putLong("c2.mtk.avc.decoder|video/avc", 2100L);
        DecoderBenchmark.commitGeneration(editor, newKey, false, true, false);

        assertEquals(newKey, stored.getString("key", ""));
        assertFalse(stored.getBoolean("complete", true));
        assertEquals(2100L, stored.getLong("c2.mtk.avc.decoder|video/avc", 0L));
        assertEquals(0L, stored.getLong("c2.mtk.hevc.decoder|video/hevc", 0L));
        assertEquals(0L, stored.getLong("c2.mtk.av1.decoder|video/av01", 0L));
        assertNotNull(DecoderBenchmark.summary(app));
        assertTrue(DecoderBenchmark.summary(app).contains("H.264"));
        assertFalse(DecoderBenchmark.summary(app).contains("HEVC"));

        // Recording a vendor hang quarantine invalidates summary() too.
        VendorKeyHangs.record(app, VendorKeyHangs.key("c2.mtk.hevc.decoder", "video/hevc"),
                java.util.Collections.singletonList("vendor.mtk.vdec.low-latency.mode=1"));
        assertNull(DecoderBenchmark.summary(app));

        VendorKeyHangs.clear(app);
        PreferenceManager.getDefaultSharedPreferences(app).edit().clear().commit();
    }
}

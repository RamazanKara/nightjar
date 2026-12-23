package com.limelight.binding.video;

import android.app.Application;
import android.media.MediaCodecInfo;
import android.media.MediaCodecInfo.CodecCapabilities;
import android.media.MediaCodecInfo.CodecProfileLevel;
import android.media.MediaFormat;
import android.os.Build;

import com.limelight.preferences.PreferenceConfiguration;

import org.junit.Before;
import org.junit.Test;
import org.junit.runner.RunWith;
import org.robolectric.RobolectricTestRunner;
import org.robolectric.annotation.Config;
import org.robolectric.shadows.MediaCodecInfoBuilder;
import org.robolectric.shadows.MediaCodecInfoBuilder.CodecCapabilitiesBuilder;
import org.robolectric.shadows.ShadowSystemProperties;
import org.robolectric.util.ReflectionHelpers;

import java.util.Arrays;
import java.util.List;
import java.util.Map;

import static org.junit.Assert.*;

/**
 * Which decoder tuning keys each decoder name gets. The vendor sets follow Artemis (ClassicOldSong's
 * Moonlight fork, GPL-3.0) and the derflacco fork moonlight-noir (GPL-3.0); every key goes only to
 * the decoders it belongs to.
 */
@RunWith(RobolectricTestRunner.class)
@Config(sdk = 28, application = Application.class)
public class DecoderTuningKeysTest {
    private static final String HEVC = "video/hevc";
    private static final String DOLBY_DECODER = "c2.dolby.vision.decoder";
    private static final String[] QTI_KEYS = {
            "vendor.qti-ext-dec-low-latency.enable", "vendor.qti-ext-dec-picture-order.enable",
            "vendor.qti-ext-output-sw-fence-enable.value", "vendor.qti-ext-output-fence.enable",
            "vendor.qti-ext-output-fence.fence_type"};
    private static final String[] TEGRA_KEYS = {
            "media.low-latency.enable", "vendor.low-latency.enable", "disable-output-reorder",
            "vendor.nvidia.disable-output-reorder"};
    private static final String[] MTK_KEYS = {
            "vendor.mtk.vdec.low-latency.mode", "vendor.mtk.vdec.cpu.boost.mode", "vendor.mtk.vdec.cpu.boost.mode.value",
            "vendor.mtk.vdec.dvfs.mode", "vendor.mtk.vdec.dvfs.level", "vendor.mtk.vdec.disable-idle",
            "vendor.mtk.vdec.vsync.adjust.enable", "vendor.mtk.vdec.preload.frame.count", "vendor.mtk.vdec.input.max.queue.depth",
            "vendor.mtk.vdec.output.max.queue.depth", "vendor.mtk.vdec.bq.guard.interval.time",
            "vendor.mtk.vdec.buffer.fetch.timeout.ms", "vendor.mtk.vdec.buffer.fetch.timeout.ms.value",
            "vendor.mtk.vdec.bq.guard.interval.time.value"};
    // Not sent: the derflacco fork's Artemide_Experimental_Async branch removed the skip and drop keys (its 359f83c3),
    // and pq never existed on that branch.
    private static final String[] MTK_DROPPED_KEYS = {
            "vendor.mtk.vdec.pq", "vendor.mtk.vdec.nvop.skip", "vendor.mtk.vdec.skip.mode",
            "vendor.mtk.vdec.drop.nonref.frame", "vendor.mtk.vdec.frame-drop.policy"};

    @Before
    public void setUp() {
        ReflectionHelpers.setStaticField(MediaCodecHelper.class, "initialized", true);
    }

    @Test
    public void snapdragonDecodersGetOnlyTheQualcommKeys() {
        for (String name : new String[] {"c2.qti.hevc.decoder.low_latency", "c2.qti.hevc.decoder", "c2.qcom.hevc.decoder",
                "OMX.qcom.video.decoder.hevc"}) {
            MediaFormat format = tune(name, 0, true);
            assertKeys(name, format, QTI_KEYS);
            assertEquals(name, Short.MAX_VALUE, format.getInteger(MediaFormat.KEY_OPERATING_RATE));
            assertFalse(name, format.containsKey(MediaFormat.KEY_PRIORITY));
            assertAbsent(name, format, TEGRA_KEYS);
            assertAbsent(name, format, MTK_KEYS);
            assertAbsent(name, format, "vendor.rtc-ext-dec-low-latency.enable", "vendor.low-latency.enable");
            // The OMX layer reads vdec-lowlatency only on OMX decoders that aren't Qualcomm's.
            assertFalse(name, format.containsKey("vdec-lowlatency"));
        }
    }

    @Test
    public void tegraDecodersGetTheNvidiaKeysByName() {
        for (String name : new String[] {"OMX.Nvidia.h265.decode", "c2.nvidia.hevc.decoder"}) {
            MediaFormat format = tune(name, 0, false);
            assertKeys(name, format, TEGRA_KEYS);
            assertAbsent(name, format, QTI_KEYS);
            assertAbsent(name, format, MTK_KEYS);
            assertEquals(name, name.startsWith("OMX"), format.containsKey("vdec-lowlatency"));
        }
    }

    @Test
    public void tegraKeysFollowTheFallbackLadderAndTheVendorSwitch() {
        for (int attempt = 0; attempt <= 5; attempt++) {
            MediaFormat format = tune("OMX.Nvidia.h265.decode", attempt, false);
            for (String key : TEGRA_KEYS) {
                assertEquals("try " + attempt + " " + key, attempt < 4, format.containsKey(key));
            }
        }
        MediaFormat off = MediaFormat.createVideoFormat(HEVC, 1920, 1080);
        MediaCodecHelper.setDecoderLowLatencyOptions(off, decoder("OMX.Nvidia.h265.decode"), 0, true, false, false, false);
        assertAbsent("vendor switch off", off, TEGRA_KEYS);
    }

    @Test
    public void noMediaTekPresetCarriesTheDroppedKeysAndEveryLevelIsOne() {
        for (Map<String, Integer> preset : Arrays.asList(VendorLowLatencyKeys.MEDIATEK,
                VendorLowLatencyKeys.MEDIATEK_SHORT, VendorLowLatencyKeys.MEDIATEK_AV1)) {
            for (String key : MTK_DROPPED_KEYS) {
                assertFalse(key, preset.containsKey(key));
                assertFalse(key, VendorLowLatencyKeys.KNOWN.containsKey(key));
            }
            for (String level : new String[] {"vendor.mtk.vdec.cpu.boost.mode", "vendor.mtk.vdec.cpu.boost.mode.value",
                    "vendor.mtk.vdec.dvfs.mode", "vendor.mtk.vdec.dvfs.level"}) {
                assertEquals(level, Integer.valueOf(1), preset.get(level));
            }
        }
        // Some MediaTek builds read only the ".value" names of the wait keys: each twin carries the value of
        // its plain name in the same map, so the shorter first try sends 2 and the full preset 4.
        for (Map<String, Integer> preset : Arrays.asList(VendorLowLatencyKeys.MEDIATEK, VendorLowLatencyKeys.MEDIATEK_SHORT)) {
            for (String twin : new String[] {"vendor.mtk.vdec.buffer.fetch.timeout.ms", "vendor.mtk.vdec.bq.guard.interval.time"}) {
                assertNotNull(twin + ".value", preset.get(twin + ".value"));
                assertEquals(twin + ".value", preset.get(twin), preset.get(twin + ".value"));
            }
        }
        assertEquals(Integer.valueOf(4), VendorLowLatencyKeys.MEDIATEK.get("vendor.mtk.vdec.buffer.fetch.timeout.ms.value"));
        assertEquals(Integer.valueOf(2), VendorLowLatencyKeys.MEDIATEK_SHORT.get("vendor.mtk.vdec.bq.guard.interval.time.value"));
        assertFalse(VendorLowLatencyKeys.MEDIATEK_AV1.containsKey("vendor.mtk.vdec.buffer.fetch.timeout.ms.value"));
        assertFalse(VendorLowLatencyKeys.MEDIATEK.containsKey("vendor.mtk.vdec.ultra-low-latency"));
        assertEquals(15, VendorLowLatencyKeys.MEDIATEK.size());
        assertEquals(8, VendorLowLatencyKeys.MEDIATEK_AV1.size());
    }

    @Test
    public void mediaTekDecodersGetTheWholePresetByName() {
        for (String name : new String[] {"c2.mtk.hevc.decoder", "OMX.MTK.VIDEO.DECODER.HEVC"}) {
            MediaFormat format = tune(name, 0, false);
            assertKeys(name, format, MTK_KEYS);
            assertEquals(name, 0, format.getInteger("vendor.mtk.vdec.vsync.adjust.enable"));
            // Boost and clock levels are 1, the mild value.
            for (String level : new String[] {"vendor.mtk.vdec.cpu.boost.mode", "vendor.mtk.vdec.cpu.boost.mode.value",
                    "vendor.mtk.vdec.dvfs.mode", "vendor.mtk.vdec.dvfs.level"}) {
                assertEquals(name + " " + level, 1, format.getInteger(level));
            }
            // Try 0 asks for the shorter queues (Moonlight V+).
            assertEquals(name, 2, format.getInteger("vendor.mtk.vdec.buffer.fetch.timeout.ms"));
            assertAbsent(name, format, MTK_DROPPED_KEYS);
            // The rate and priority pair sits behind the performance hints.
            assertAbsent(name, format, MediaFormat.KEY_OPERATING_RATE, MediaFormat.KEY_PRIORITY);
            MediaFormat hinted = tune(name, 0, true);
            assertEquals(name, Short.MAX_VALUE, hinted.getInteger(MediaFormat.KEY_OPERATING_RATE));
            // The real-time priority next to the top rate is what crashes decoders after start().
            assertFalse(name, hinted.containsKey(MediaFormat.KEY_PRIORITY));
            assertTrue(name, format.containsKey("vdec-lowlatency"));
            assertAbsent(name, format, QTI_KEYS);
            assertAbsent(name, format, TEGRA_KEYS);
            assertAbsent(name, format, "vendor.mtk.vdec.ultra-low-latency");
        }
    }

    @Test
    public void mediaTekPresetDropsOutOnTheFallbackTries() {
        for (int attempt = 0; attempt <= 4; attempt++) {
            MediaFormat format = tune("c2.mtk.hevc.decoder", attempt, true);
            for (String key : MTK_KEYS) {
                assertEquals("try " + attempt + " " + key, attempt < 2, format.containsKey(key));
            }
            assertEquals("try " + attempt, attempt < 3, format.containsKey(MediaFormat.KEY_OPERATING_RATE));
        }
        assertAbsent("vendor switch off", tuneWithoutVendorKeys("c2.mtk.hevc.decoder"), MTK_KEYS);
    }

    @Test
    public void mediaTekLadderGoesFromTheMostToTheLeastRiskyFormat() {
        String[] queues = {"vendor.mtk.vdec.input.max.queue.depth", "vendor.mtk.vdec.output.max.queue.depth",
                "vendor.mtk.vdec.buffer.fetch.timeout.ms", "vendor.mtk.vdec.bq.guard.interval.time",
                "vendor.mtk.vdec.preload.frame.count"};
        // Try 0 the shorter queues with KEY_LOW_LATENCY, try 1 the full preset without it.
        int[][] expected = {{2, 2, 2, 2, 0}, {3, 3, 4, 4, 1}};
        // (MediaFormat.getKeys needs API 29, so the candidates are listed.)
        java.util.Set<String> candidates = new java.util.LinkedHashSet<>(VendorLowLatencyKeys.MEDIATEK.keySet());
        candidates.addAll(VendorLowLatencyKeys.KNOWN.keySet());
        candidates.add(MediaFormat.KEY_LOW_LATENCY);
        candidates.add(MediaFormat.KEY_OPERATING_RATE);
        candidates.add("vdec-lowlatency");
        for (String name : new String[] {"c2.mtk.hevc.decoder", "OMX.MTK.VIDEO.DECODER.HEVC"}) {
            for (int attempt = 0; attempt < 2; attempt++) {
                MediaFormat format = tune(name, attempt, true);
                for (int i = 0; i < queues.length; i++) {
                    assertEquals(name + " try " + attempt + " " + queues[i], expected[attempt][i], format.getInteger(queues[i]));
                }
                assertEquals(name + " try " + attempt, attempt == 0, format.containsKey(MediaFormat.KEY_LOW_LATENCY));
            }
            // Every try sends the keys of the try before or fewer, and a value changes only
            // toward the full preset: a fallback is never stricter.
            MediaFormat previous = tune(name, 0, true);
            for (int attempt = 1; attempt <= 5; attempt++) {
                MediaFormat format = tune(name, attempt, true);
                for (String key : candidates) {
                    if (!format.containsKey(key)) continue;
                    String what = name + " try " + attempt + " " + key;
                    assertTrue(what + " added", previous.containsKey(key));
                    int value = format.getInteger(key);
                    assertTrue(what + " = " + value + " after " + previous.getInteger(key),
                            value == previous.getInteger(key) ||
                                    Integer.valueOf(value).equals(VendorLowLatencyKeys.MEDIATEK.get(key)));
                }
                previous = format;
            }
        }
    }

    @Test
    public void mediaTekFirstTryAsksForShorterQueuesAndTheFallbackForTheFullPreset() {
        assertSame(VendorLowLatencyKeys.MEDIATEK_SHORT, VendorLowLatencyKeys.mediaTekKeys(0, HEVC));
        for (int attempt = 1; attempt <= 3; attempt++) {
            assertSame("try " + attempt, VendorLowLatencyKeys.MEDIATEK, VendorLowLatencyKeys.mediaTekKeys(attempt, HEVC));
        }
        // Same keys; only the five queue knobs differ, and each is shorter than the full preset's.
        assertEquals(VendorLowLatencyKeys.MEDIATEK.keySet(), VendorLowLatencyKeys.MEDIATEK_SHORT.keySet());
        java.util.Set<String> differing = new java.util.TreeSet<>();
        for (Map.Entry<String, Integer> full : VendorLowLatencyKeys.MEDIATEK.entrySet()) {
            int shortValue = VendorLowLatencyKeys.MEDIATEK_SHORT.get(full.getKey());
            if (shortValue != full.getValue()) {
                differing.add(full.getKey());
                assertTrue(full.getKey(), shortValue < full.getValue());
            }
        }
        assertEquals(new java.util.TreeSet<>(Arrays.asList("vendor.mtk.vdec.input.max.queue.depth",
                "vendor.mtk.vdec.output.max.queue.depth", "vendor.mtk.vdec.buffer.fetch.timeout.ms",
                "vendor.mtk.vdec.bq.guard.interval.time", "vendor.mtk.vdec.buffer.fetch.timeout.ms.value",
                "vendor.mtk.vdec.bq.guard.interval.time.value", "vendor.mtk.vdec.preload.frame.count")), differing);

        // A MediaTek decoder whose try 0 failed gets the whole full preset on try 1.
        for (String name : new String[] {"c2.mtk.hevc.decoder", "OMX.MTK.VIDEO.DECODER.HEVC"}) {
            MediaFormat retry = tune(name, 1, false);
            for (Map.Entry<String, Integer> key : VendorLowLatencyKeys.MEDIATEK.entrySet()) {
                assertEquals(name + " try 1 " + key.getKey(), (int) key.getValue(), retry.getInteger(key.getKey()));
            }
            MediaFormat first = tune(name, 0, false);
            for (Map.Entry<String, Integer> key : VendorLowLatencyKeys.MEDIATEK_SHORT.entrySet()) {
                assertEquals(name + " try 0 " + key.getKey(), (int) key.getValue(), first.getInteger(key.getKey()));
            }
        }
        // Other decoders get neither preset.
        assertAbsent("Snapdragon", tune("c2.qti.hevc.decoder", 0, false), "vendor.mtk.vdec.input.max.queue.depth",
                "vendor.mtk.vdec.preload.frame.count");
    }

    @Test
    public void mediaTekAv1GetsOnlyTheSwitches() {
        // Issue 56: a MediaTek AV1 decoder showed rainbow colours for whole streams with the
        // shorter queues and again with the full preset, reported no error, and the PC saw no loss.
        for (int attempt = 0; attempt <= 3; attempt++) {
            assertSame("try " + attempt, VendorLowLatencyKeys.MEDIATEK_AV1,
                    VendorLowLatencyKeys.mediaTekKeys(attempt, "video/av01"));
        }
        assertTrue(VendorLowLatencyKeys.MEDIATEK_AV1.containsKey("vendor.mtk.vdec.low-latency.mode"));
        for (String name : new String[] {"c2.mtk.av1.decoder", "OMX.MTK.VIDEO.DECODER.AV1"}) {
            MediaFormat format = MediaFormat.createVideoFormat("video/av01", 3840, 2160);
            assertTrue(MediaCodecHelper.setDecoderLowLatencyOptions(format, decoder(name), 0, true, true, false, false));
            for (Map.Entry<String, Integer> key : VendorLowLatencyKeys.MEDIATEK_AV1.entrySet()) {
                assertEquals(name + " try 0 " + key.getKey(), (int) key.getValue(), format.getInteger(key.getKey()));
            }
            assertAbsent(name, format, "vendor.mtk.vdec.preload.frame.count", "vendor.mtk.vdec.buffer.fetch.timeout.ms",
                    "vendor.mtk.vdec.bq.guard.interval.time", "vendor.mtk.vdec.input.max.queue.depth",
                    "vendor.mtk.vdec.output.max.queue.depth", "vendor.mtk.vdec.buffer.fetch.timeout.ms.value",
                    "vendor.mtk.vdec.bq.guard.interval.time.value");
            assertAbsent(name, format, MTK_DROPPED_KEYS);
        }
        // H.264 and HEVC keep the queue keys.
        assertSame(VendorLowLatencyKeys.MEDIATEK, VendorLowLatencyKeys.mediaTekKeys(1, "video/hevc"));
    }

    @Test
    @Config(sdk = 25)
    public void mediaTekPresetNeedsVendorKeySupport() {
        // Fire OS 6 OMX.MTK builds on Android 7.1 have no vendor format keys.
        assertAbsent("Android 7.1", tune("OMX.MTK.VIDEO.DECODER.HEVC", 0, false), MTK_KEYS);
    }

    @Test
    @Config(sdk = 34)
    public void androidTwelveSendsTheMediaTekPresetEvenWhenTheDecoderListsLess() {
        MediaCodecInfo decoder = decoder("c2.mtk.hevc.decoder", "vendor.mtk.vdec.low-latency.mode");
        MediaFormat format = MediaFormat.createVideoFormat(HEVC, 1920, 1080);
        assertTrue(MediaCodecHelper.setDecoderLowLatencyOptions(format, decoder, 0, true, true, false, false));
        assertKeys("preset", format, MTK_KEYS);
        assertAbsent("preset", format, MTK_DROPPED_KEYS);
    }

    @Test
    public void snapdragonDecodersGetTheForkExtrasOnTheFirstTriesOnly() {
        for (String name : new String[] {"c2.qti.hevc.decoder.low_latency", "OMX.qcom.video.decoder.hevc"}) {
            MediaFormat first = tune(name, 0, false);
            // The fork's picture-order 0 left the Snapdragon 8 Gen 2 decoder without output.
            assertEquals(name, 1, first.getInteger("vendor.qti-ext-dec-picture-order.enable"));
            // Its frame drop is off by default: the decoder may drop a picture the screen never sees.
            assertAbsent(name, first, "vendor.qti-ext-dec-frame-drop.enable");
            assertEquals(name, name.startsWith("OMX"), first.containsKey("vendor.qti-ext-dec-dpb-output-delay.enable"));
            assertEquals(name, name.startsWith("OMX"), first.containsKey("vendor.qti-ext-dec-picture-type.enable"));
            MediaFormat third = tune(name, 3, false);
            assertAbsent(name, third, "vendor.qti-ext-dec-frame-drop.enable", "vendor.qti-ext-dec-dpb-output-delay.enable",
                    "vendor.qti-ext-dec-picture-type.enable");
        }
        assertAbsent("mtk", tune("c2.mtk.hevc.decoder", 0, false), "vendor.qti-ext-dec-frame-drop.enable");
        assertAbsent("exynos", tune("c2.exynos.hevc.decoder", 0, false), "vendor.qti-ext-dec-frame-drop.enable");
    }

    @Test
    public void theQtiFrameDropSwitchAddsTheKeyForAnAbRun() {
        try {
            ShadowSystemProperties.override("debug.nightjar.qti_frame_drop", "1");
            for (String name : new String[] {"c2.qti.hevc.decoder.low_latency", "OMX.qcom.video.decoder.hevc"}) {
                assertEquals(name, 1, tune(name, 0, false).getInteger("vendor.qti-ext-dec-frame-drop.enable"));
            }
            ShadowSystemProperties.override("debug.nightjar.qti_frame_drop", "0");
            assertAbsent("off again", tune("c2.qti.hevc.decoder.low_latency", 0, false),
                    "vendor.qti-ext-dec-frame-drop.enable");
        } finally {
            ShadowSystemProperties.reset();
        }
        assertAbsent("unset", tune("c2.qti.hevc.decoder.low_latency", 0, false),
                "vendor.qti-ext-dec-frame-drop.enable");
    }

    @Test
    public void tegraDecodersGetTheTopRateOnlyBehindThePerformanceHints() {
        assertAbsent("hints off", tune("OMX.Nvidia.h265.decode", 0, false), MediaFormat.KEY_OPERATING_RATE, MediaFormat.KEY_PRIORITY);
        MediaFormat format = tune("OMX.Nvidia.h265.decode", 0, true);
        assertEquals(Short.MAX_VALUE, format.getInteger(MediaFormat.KEY_OPERATING_RATE));
        assertFalse(format.containsKey(MediaFormat.KEY_PRIORITY));
        // With the vendor switch off, the generic non-Qualcomm priority hint is all it gets.
        MediaFormat off = MediaFormat.createVideoFormat(HEVC, 1920, 1080);
        MediaCodecHelper.setDecoderLowLatencyOptions(off, decoder("OMX.Nvidia.h265.decode"), 0, true, false, true, false);
        assertFalse(off.containsKey(MediaFormat.KEY_OPERATING_RATE));
        assertEquals(0, off.getInteger(MediaFormat.KEY_PRIORITY));
    }

    @Test
    public void referenceFrameInvalidationCoversMediaTekAndCodec2Snapdragon() {
        MediaCodecHelper.addMediaTekAndQcomRefFrameInvalidation();
        for (String name : new String[] {"c2.mtk.avc.decoder", "OMX.MTK.VIDEO.DECODER.AVC"}) {
            assertTrue(name, MediaCodecHelper.decoderSupportsRefFrameInvalidationAvc(name, 1080));
        }
        for (String name : new String[] {"c2.mtk.hevc.decoder", "OMX.MTK.VIDEO.DECODER.HEVC", "c2.qcom.hevc.decoder"}) {
            assertTrue(name, MediaCodecHelper.decoderSupportsRefFrameInvalidationHevc(decoder(name), false, false, false));
        }
        assertFalse(MediaCodecHelper.decoderSupportsRefFrameInvalidationAvc("c2.acme.avc.decoder", 1080));
        assertFalse(MediaCodecHelper.decoderSupportsRefFrameInvalidationHevc(decoder("c2.acme.hevc.decoder"), false, false, false));
    }

    @Test
    @Config(sdk = 34)
    public void aMediaTekSwitchFromTheForkMarksAReferenceInvalidationDecoder() {
        MediaCodecInfo decoder = decoder("c2.acme.hevc.decoder", "vendor.mtk.vdec.early.output.enable");
        assertTrue(MediaCodecHelper.decoderSupportsRefFrameInvalidationHevc(decoder, false, true, false));
        assertFalse(MediaCodecHelper.decoderSupportsRefFrameInvalidationHevc(decoder, false, false, false));
    }

    @Test
    @Config(sdk = 34)
    public void mediaTekDelayKnobsAreNoEvidenceAndAv1SelectionIsUnchanged() {
        for (String knob : new String[] {"vendor.mtk.vdec.buffer.fetch.timeout.ms", "vendor.mtk.vdec.output.delay.frames",
                "vendor.mtk.vdec.dpb.output.delay.frames"}) {
            MediaCodecInfo decoder = decoder("c2.acme.hevc.decoder", knob);
            assertFalse(knob, MediaCodecHelper.decoderSupportsRefFrameInvalidationHevc(decoder, false, true, false));
        }
        // The fork's RFI switches do not make a decoder pass the AV1 whitelist.
        MediaCodecInfo mtkSwitch = decoder("c2.acme.av1.decoder", "vendor.mtk.vdec.early.output.enable");
        assertFalse(MediaCodecHelper.isDecoderWhitelistedForAv1(mtkSwitch));
        // A known low-latency switch still does.
        assertTrue(MediaCodecHelper.isDecoderWhitelistedForAv1(
                decoder("c2.acme.av1.decoder", "vendor.low-latency.enable")));
    }

    @Test
    @Config(sdk = 33)
    public void theRetroidDecoderGetsExactlyThisKeySet() {
        MediaCodecInfo decoder = decoder("c2.qti.hevc.decoder.low_latency", QTI_KEYS);
        MediaFormat format = MediaFormat.createVideoFormat(HEVC, 1920, 1080);
        assertTrue(MediaCodecHelper.setDecoderLowLatencyOptions(format, decoder, 0, true, true, true, false));
        java.util.Set<String> expected = new java.util.HashSet<>(Arrays.asList(QTI_KEYS));
        expected.addAll(Arrays.asList(MediaFormat.KEY_MIME, MediaFormat.KEY_WIDTH, MediaFormat.KEY_HEIGHT,
                MediaFormat.KEY_LOW_LATENCY, MediaFormat.KEY_OPERATING_RATE));
        assertEquals(expected, format.getKeys());
    }

    private static final String[] QTI_EXTRAS = {"vendor.qti-ext-dec-info-misr.disable",
            "vendor.qti-ext-dec-instant-decode.enable", "vendor.qti-ext-dec-error-correction.conceal"};

    @Test
    @Config(sdk = 33)
    public void snapdragonExtrasFollowTheDeclaredKeysAndTheLadder() {
        String[] declared = Arrays.copyOf(QTI_KEYS, QTI_KEYS.length + QTI_EXTRAS.length);
        System.arraycopy(QTI_EXTRAS, 0, declared, QTI_KEYS.length, QTI_EXTRAS.length);
        MediaCodecInfo decoder = decoder("c2.qti.hevc.decoder", declared);
        for (int attempt = 0; attempt <= 5; attempt++) {
            MediaFormat format = MediaFormat.createVideoFormat(HEVC, 1920, 1080);
            MediaCodecHelper.setDecoderLowLatencyOptions(format, decoder, attempt, true, true, false, false);
            // The first try only: a decoder that rejects one of them keeps the confirmed keys.
            for (String key : QTI_EXTRAS) {
                assertEquals("try " + attempt + " " + key, attempt == 0, format.containsKey(key));
            }
            for (String key : QTI_KEYS) {
                assertEquals("try " + attempt + " " + key,
                        attempt < 4 || (attempt == 4 && VendorLowLatencyKeys.isCoreSwitch(key)), format.containsKey(key));
            }
            // Never the picture-order value that hung the Retroid.
            if (format.containsKey("vendor.qti-ext-dec-picture-order.enable")) {
                assertEquals(1, format.getInteger("vendor.qti-ext-dec-picture-order.enable"));
            }
        }
        MediaFormat off = MediaFormat.createVideoFormat(HEVC, 1920, 1080);
        MediaCodecHelper.setDecoderLowLatencyOptions(off, decoder, 0, true, false, false, false);
        assertAbsent("vendor switch off", off, QTI_EXTRAS);
    }

    @Test
    public void snapdragonExtrasAreNeverSentByName() {
        // Android 9: the decoder cannot list its parameters, so only the name-matched set goes.
        for (String name : new String[] {"c2.qti.hevc.decoder", "OMX.qcom.video.decoder.hevc"}) {
            MediaFormat format = MediaFormat.createVideoFormat(HEVC, 1920, 1080);
            MediaCodecHelper.setDecoderLowLatencyOptions(format, decoder(name, QTI_EXTRAS), 0, true, true, true, false);
            assertKeys(name, format, "vendor.qti-ext-dec-low-latency.enable");
            assertAbsent(name, format, QTI_EXTRAS);
        }
    }

    @Test
    @Config(sdk = 33)
    public void snapdragonExtrasStayOffDecodersThatDoNotDeclareThem() {
        MediaFormat format = MediaFormat.createVideoFormat(HEVC, 1920, 1080);
        MediaCodecHelper.setDecoderLowLatencyOptions(format, decoder("c2.qti.hevc.decoder.low_latency", QTI_KEYS),
                0, true, true, true, false);
        assertAbsent("undeclared", format, QTI_EXTRAS);
    }

    private static MediaFormat dolbyFormat() {
        return MediaFormat.createVideoFormat(HdrFormatPolicy.MIME_DOLBY_VISION, 1920, 1200);
    }

    @Test
    @Config(sdk = 31)
    public void genericDolbyVisionOnQtiUsesTheSnapdragonFallbacks() {
        ReflectionHelpers.setStaticField(Build.class, "SOC_MANUFACTURER", "QTI");
        MediaCodecInfo decoder = decoder(DOLBY_DECODER, QTI_KEYS[0], QTI_EXTRAS[1]);
        for (int attempt = 0; attempt <= 5; attempt++) {
            MediaFormat format = dolbyFormat();
            String label = "try " + attempt;
            assertEquals(label, attempt < 5, MediaCodecHelper.setDecoderLowLatencyOptions(
                    format, decoder, attempt, true, true, true, false));
            assertEquals(label, attempt == 0, format.containsKey(MediaFormat.KEY_LOW_LATENCY));
            assertEquals(label, attempt == 0, format.containsKey(QTI_EXTRAS[1]));
            assertAbsent(label, format, QTI_EXTRAS[0], QTI_EXTRAS[2], MediaFormat.KEY_PRIORITY);
            assertEquals(label, attempt < 5, format.containsKey(QTI_KEYS[0]));
            if (attempt < 3) {
                assertEquals(label, Short.MAX_VALUE, format.getInteger(MediaFormat.KEY_OPERATING_RATE));
                for (String key : QTI_KEYS) assertEquals(label + " " + key, 1, format.getInteger(key));
            } else {
                assertAbsent(label, format, MediaFormat.KEY_OPERATING_RATE);
                assertAbsent(label, format, Arrays.copyOfRange(QTI_KEYS, 1, QTI_KEYS.length));
            }
        }
    }

    @Test
    @Config(sdk = 33)
    public void genericDolbyVisionHonorsHangQuarantineAndRateSafeguards() {
        ReflectionHelpers.setStaticField(Build.class, "SOC_MANUFACTURER", "  qUaLcOmM  ");
        MediaCodecInfo decoder = decoder("C2.Dolby.Vision.Decoder");
        MediaFormat first = dolbyFormat();
        MediaCodecHelper.setDecoderLowLatencyOptions(first, decoder, 0, true, true, true, false);
        assertKeys("no declared parameters", first, QTI_KEYS);
        assertAbsent("no declared parameters", first, QTI_EXTRAS);
        List<String> added = MediaCodecHelper.vendorAddedKeys(MediaCodecHelper.requestedTuningKeys(first, null),
                dolbyFormat(), decoder, 0, true, true, PreferenceConfiguration.HEVC_LOW_LATENCY_AUTO, null);
        assertTrue(added.contains("operating-rate=32767"));
        assertFalse(added.contains("low-latency=1"));

        MediaFormat quarantined = dolbyFormat();
        MediaCodecHelper.setDecoderLowLatencyOptions(quarantined, decoder, 0, true, false, true, false);
        assertAbsent("quarantined", quarantined, QTI_KEYS);
        assertFalse(quarantined.containsKey(MediaFormat.KEY_OPERATING_RATE));
        assertEquals(0, quarantined.getInteger(MediaFormat.KEY_PRIORITY));
        assertEquals(1, quarantined.getInteger(MediaFormat.KEY_LOW_LATENCY));

        MediaFormat noHints = dolbyFormat();
        MediaCodecHelper.setDecoderLowLatencyOptions(noHints, decoder, 0, true, true, false, false);
        assertAbsent("hints off", noHints, MediaFormat.KEY_PRIORITY, MediaFormat.KEY_OPERATING_RATE);
        assertKeys("hints off", noHints, QTI_KEYS);
        MediaCodecHelper.setAdreno620(true);
        try {
            MediaFormat guarded = dolbyFormat();
            MediaCodecHelper.setDecoderLowLatencyOptions(guarded, decoder, 0, true, true, true, false);
            assertFalse(guarded.containsKey(MediaFormat.KEY_OPERATING_RATE));
        } finally {
            MediaCodecHelper.setAdreno620(false);
        }
    }

    @Test
    @Config(sdk = 30)
    public void genericDolbyVisionBeforeAndroidTwelveKeepsTheStandardHints() {
        MediaFormat format = dolbyFormat();
        MediaCodecHelper.setDecoderLowLatencyOptions(format, decoder(DOLBY_DECODER), 0, true, true, true, false);
        assertAbsent("Android 11", format, QTI_KEYS);
        assertFalse(format.containsKey(MediaFormat.KEY_OPERATING_RATE));
        assertEquals(0, format.getInteger(MediaFormat.KEY_PRIORITY));
    }

    @Test
    @Config(sdk = 33)
    public void genericDolbyVisionRequiresConfirmedSocAndDolbyVisionMime() {
        MediaCodecInfo decoder = decoder(DOLBY_DECODER, QTI_KEYS);
        for (String manufacturer : new String[] {null, "", "unknown", "MediaTek", "not Qualcomm", "QTI-other"}) {
            ReflectionHelpers.setStaticField(Build.class, "SOC_MANUFACTURER", manufacturer);
            MediaFormat format = dolbyFormat();
            MediaCodecHelper.setDecoderLowLatencyOptions(format, decoder, 0, true, true, true, false);
            assertAbsent(manufacturer, format, QTI_KEYS);
            assertFalse(manufacturer, format.containsKey(MediaFormat.KEY_OPERATING_RATE));
        }
        ReflectionHelpers.setStaticField(Build.class, "SOC_MANUFACTURER", "Qualcomm Technologies, Inc.");
        MediaFormat format = dolbyFormat();
        MediaCodecHelper.setDecoderLowLatencyOptions(format, decoder, 0, true, true, true, false);
        assertKeys("Qualcomm", format, QTI_KEYS);
        MediaFormat hevc = MediaFormat.createVideoFormat(HEVC, 1920, 1200);
        MediaCodecHelper.setDecoderLowLatencyOptions(hevc, decoder, 0, true, true, true, false);
        assertAbsent("HEVC", hevc, QTI_KEYS);
        assertFalse(hevc.containsKey(MediaFormat.KEY_OPERATING_RATE));
    }

    @Test
    @Config(sdk = 33)
    public void otherDolbyVisionDecodersNeverGetTheSnapdragonExtrasEvenOnQti() {
        ReflectionHelpers.setStaticField(Build.class, "SOC_MANUFACTURER", "QTI");
        String[] declared = Arrays.copyOf(QTI_KEYS, QTI_KEYS.length + QTI_EXTRAS.length);
        System.arraycopy(QTI_EXTRAS, 0, declared, QTI_KEYS.length, QTI_EXTRAS.length);
        for (String name : new String[] {"c2.dolby.decoder.hevc", "c2.dolby.decoder.dvhe"}) {
            MediaFormat format = dolbyFormat();
            MediaCodecHelper.setDecoderLowLatencyOptions(format, decoder(name, declared), 0, true, true, true, false);
            // Dolby's decoder declares the Snapdragon extension keys on the Lenovo Legion Tab Y700
            // but does not implement them; setting them broke the picture (issue 129).
            assertAbsent(name, format, QTI_KEYS);
            assertAbsent(name, format, QTI_EXTRAS);
            assertAbsent(name, format, "vendor.qti-ext-dec-frame-drop.enable", MediaFormat.KEY_OPERATING_RATE);
            assertEquals(name, 1, format.getInteger(MediaFormat.KEY_LOW_LATENCY));
        }
    }

    @Test
    @Config(sdk = 33)
    public void eachSnapdragonDecoderLogsTheExtrasItDeclaresOnce() {
        List<String> lines = new java.util.ArrayList<>();
        java.util.logging.Handler handler = new java.util.logging.Handler() {
            @Override public void publish(java.util.logging.LogRecord record) {
                if (record.getMessage().contains("Snapdragon extras")) lines.add(record.getMessage());
            }
            @Override public void flush() {}
            @Override public void close() {}
        };
        java.util.logging.Logger logger = java.util.logging.Logger.getLogger(com.limelight.LimeLog.class.getName());
        logger.addHandler(handler);
        try {
            MediaCodecInfo some = decoder("c2.qti.log-test.decoder", QTI_EXTRAS[0], QTI_EXTRAS[2], QTI_KEYS[0]);
            MediaCodecInfo none = decoder("c2.qti.log-test-none.decoder", QTI_KEYS);
            for (int attempt = 0; attempt <= 2; attempt++) {
                for (MediaCodecInfo decoder : new MediaCodecInfo[] {some, some, none}) {
                    MediaCodecHelper.setDecoderLowLatencyOptions(MediaFormat.createVideoFormat(HEVC, 1920, 1080),
                            decoder, attempt, true, true, false, false);
                }
            }
            assertEquals(Arrays.asList(
                    "c2.qti.log-test.decoder declares Snapdragon extras: [" + QTI_EXTRAS[0] + ", " + QTI_EXTRAS[2] + "]",
                    "c2.qti.log-test-none.decoder declares Snapdragon extras: []"), lines);
            // Not for other vendors' decoders.
            MediaCodecHelper.setDecoderLowLatencyOptions(MediaFormat.createVideoFormat(HEVC, 1920, 1080),
                    decoder("c2.acme.log-test.decoder", QTI_EXTRAS), 0, true, true, false, false);
            assertEquals(2, lines.size());
        } finally {
            logger.removeHandler(handler);
        }
    }

    @Test
    public void otherChipsKeepTheirOwnKeysAndNothingFromTheNewSets() {
        String[][] cases = {
                {"c2.exynos.hevc.decoder", "vendor.rtc-ext-dec-low-latency.enable"},
                {"OMX.hisi.video.decoder.hevc", "vendor.hisi-ext-low-latency-video-dec.video-scene-for-low-latency-req"},
                // Codec2 Amlogic HEVC decoders get no low-latency flags on Auto (MediaCodecHevcLowLatencyTest).
                {"c2.amlogic.avc.decoder", "vendor.low-latency.enable"},
        };
        for (String[] c : cases) {
            MediaFormat format = MediaFormat.createVideoFormat(c[0].contains(".avc.") ? "video/avc" : HEVC, 1920, 1080);
            MediaCodecHelper.setDecoderLowLatencyOptions(format, decoder(c[0]), 0, true, true, false, false);
            assertEquals(c[0], 1, format.getInteger(c[1]));
            assertAbsent(c[0], format, QTI_KEYS);
            assertAbsent(c[0], format, MTK_KEYS);
            assertAbsent(c[0], format, "media.low-latency.enable", "disable-output-reorder", "vendor.nvidia.disable-output-reorder");
        }
        assertFalse(tune("c2.exynos.hevc.decoder", 0, false).containsKey("vendor.low-latency.enable"));
    }

    private static final String[] EXYNOS_KEYS = {
            "vendor.rtc-ext-dec-low-latency.enable"};

    @Test
    public void exynosDecodersGetTheWholePresetForEveryCodec() {
        for (String name : new String[] {"c2.exynos.h264.decoder", "c2.exynos.hevc.decoder", "c2.exynos.av1.decoder",
                "OMX.Exynos.avc.dec", "OMX.Exynos.HEVC.Decoder"}) {
            MediaFormat format = tune(name, 0, false);
            assertKeys(name, format, EXYNOS_KEYS);
            assertEquals(name, 1, format.getInteger("vendor.rtc-ext-dec-low-latency.enable"));
            assertAbsent(name, format, "vendor.rtc-ext-dec-output-queue-depth.value");
            assertAbsent(name, format, "vendor.sec-dec-output.delay");
            assertAbsent(name, format, QTI_KEYS);
            assertAbsent(name, format, TEGRA_KEYS);
            assertAbsent(name, format, MTK_KEYS);
            assertAbsent(name, format, MediaFormat.KEY_OPERATING_RATE, VendorLowLatencyKeys.GOOGLE_FRAME_RATE);
        }
    }

    @Test
    @Config(sdk = 34)
    public void androidTwelveSendsTheExynosPresetEvenWhenTheDecoderListsLessOrNothing() {
        // The Galaxy A37 lists the switch for H.264 only (issue 26); HEVC lists no vendor key.
        MediaCodecInfo avc = decoder("c2.exynos.h264.decoder", "vendor.rtc-ext-dec-low-latency.enable");
        MediaCodecInfo hevc = decoder("c2.exynos.hevc.decoder", "vendor.acme.unrelated.value");
        for (MediaCodecInfo info : new MediaCodecInfo[] {avc, hevc}) {
            MediaFormat format = MediaFormat.createVideoFormat(HEVC, 1920, 1080);
            assertTrue(MediaCodecHelper.setDecoderLowLatencyOptions(format, info, 0, true, true, false, false));
            assertKeys(info.getName(), format, EXYNOS_KEYS); assertAbsent(info.getName(), format, "vendor.rtc-ext-dec-output-queue-depth.value", "vendor.sec-dec-output.delay");
        }
    }

    @Test
    public void exynosPresetFollowsTheFallbackLadderAndTheVendorSwitch() {
        for (int attempt = 0; attempt <= 5; attempt++) {
            MediaFormat format = tune("c2.exynos.hevc.decoder", attempt, false);
            // The queue and delay keys are never sent; the switch stays through the fourth try.
            assertEquals("try " + attempt, attempt < 4, format.containsKey("vendor.rtc-ext-dec-low-latency.enable"));
            assertEquals("try " + attempt, false, format.containsKey("vendor.rtc-ext-dec-output-queue-depth.value"));
            assertEquals("try " + attempt, false, format.containsKey("vendor.sec-dec-output.delay"));
        }
        assertAbsent("vendor switch off", tuneWithoutVendorKeys("c2.exynos.hevc.decoder"), EXYNOS_KEYS);
        MediaFormat blocked = MediaFormat.createVideoFormat(HEVC, 1920, 1080);
        MediaCodecHelper.setDecoderLowLatencyOptions(blocked, decoder("c2.exynos.hevc.decoder"), 0, true, true, false, true);
        assertAbsent("HEVC override", blocked, EXYNOS_KEYS);
    }

    @Test
    public void exynosKeysAreNotSentToOtherChips() {
        for (String name : new String[] {"c2.qti.hevc.decoder", "OMX.qcom.video.decoder.hevc", "c2.mtk.hevc.decoder",
                "OMX.MTK.VIDEO.DECODER.HEVC", "OMX.Nvidia.h265.decode", "c2.google.hevc.decoder", "c2.android.hevc.decoder"}) {
            MediaFormat format = tune(name, 0, true);
            assertAbsent(name, format, "vendor.rtc-ext-dec-output-queue-depth.value", "vendor.sec-dec-output.delay");
            assertAbsent(name, format, "vendor.rtc-ext-dec-low-latency.enable");
        }
    }

    @Test
    public void tensorDecodersRunAtTheirMostAndTheStreamRateCountsAtLeast() {
        for (String name : new String[] {"c2.google.hevc.decoder", "c2.google.h264.decoder", "c2.google.av1.decoder"}) {
            MediaFormat format = tune(name, 0, true);
            assertEquals(name, 120, format.getInteger(MediaFormat.KEY_OPERATING_RATE));
            assertEquals(name, 0, format.getInteger(MediaFormat.KEY_PRIORITY));
            assertAbsent(name, format, EXYNOS_KEYS);
            assertAbsent(name, format, QTI_KEYS);
            assertAbsent(name, format, MTK_KEYS);
            // The frame rate key is Android 16 (API 36) and newer.
            assertFalse(name, format.containsKey(VendorLowLatencyKeys.GOOGLE_FRAME_RATE));
        }
        MediaFormat fast = MediaFormat.createVideoFormat(HEVC, 1920, 1080);
        fast.setInteger(MediaFormat.KEY_FRAME_RATE, 240);
        MediaCodecHelper.setDecoderLowLatencyOptions(fast, decoder("c2.google.hevc.decoder"), 0, true, true, true, false);
        assertEquals(240, fast.getInteger(MediaFormat.KEY_OPERATING_RATE));
    }

    @Test
    public void tensorKeysFollowTheFallbackLadderAndTheVendorSwitch() {
        for (int attempt = 0; attempt <= 3; attempt++) {
            MediaFormat format = tune("c2.google.hevc.decoder", attempt, true);
            assertEquals("try " + attempt, attempt < 2, format.containsKey(MediaFormat.KEY_OPERATING_RATE));
            // The performance hints give every non-Qualcomm decoder priority 0 through try 2.
            assertEquals("try " + attempt, attempt < 3, format.containsKey(MediaFormat.KEY_PRIORITY));
        }
        assertAbsent("vendor switch off", tuneWithoutVendorKeys("c2.google.hevc.decoder"),
                MediaFormat.KEY_OPERATING_RATE, MediaFormat.KEY_PRIORITY, VendorLowLatencyKeys.GOOGLE_FRAME_RATE);
    }

    @Test
    @Config(sdk = 35)
    public void tensorDecodersGetTheirFrameRateKeyOnAndroidSixteenOnTheFirstTryOnly() {
        // Robolectric has no API 36 yet, so the level is raised on the Build class itself.
        int before = android.os.Build.VERSION.SDK_INT;
        ReflectionHelpers.setStaticField(android.os.Build.VERSION.class, "SDK_INT", 36);
        try {
            MediaFormat first = tune("c2.google.hevc.decoder", 0, true);
            assertEquals(120, first.getInteger(VendorLowLatencyKeys.GOOGLE_FRAME_RATE));
            assertFalse(tune("c2.google.hevc.decoder", 1, true).containsKey(VendorLowLatencyKeys.GOOGLE_FRAME_RATE));
            assertFalse(tune("c2.exynos.hevc.decoder", 0, true).containsKey(VendorLowLatencyKeys.GOOGLE_FRAME_RATE));
        } finally {
            ReflectionHelpers.setStaticField(android.os.Build.VERSION.class, "SDK_INT", before);
        }
    }

    @Test
    public void tensorRateAndPriorityNeedThePerformanceHints() {
        MediaFormat format = tune("c2.google.hevc.decoder", 0, false);
        assertAbsent("hints off", format, MediaFormat.KEY_OPERATING_RATE, MediaFormat.KEY_PRIORITY,
                VendorLowLatencyKeys.GOOGLE_FRAME_RATE);
    }

    @Test
    public void tensorOperatingRateStaysWithinWhatTheDecoderDeclares() {
        // Below the 120 floor the decoder's own ceiling wins; the floor needs a decoder that reaches it.
        assertEquals(60, MediaCodecHelper.googleOperatingRate(60, 60.0));
        assertEquals(60, MediaCodecHelper.googleOperatingRate(30, 60.0));
        assertEquals(60, MediaCodecHelper.googleOperatingRate(90, 60.0));
        assertEquals(120, MediaCodecHelper.googleOperatingRate(60, 120.0));
        // Above it the decoder's maximum sets the rate, capped at 960.
        assertEquals(480, MediaCodecHelper.googleOperatingRate(60, 480.0));
        assertEquals(480, MediaCodecHelper.googleOperatingRate(240, 480.0));
        assertEquals(960, MediaCodecHelper.googleOperatingRate(60, 2000.0));
        // No capabilities for the size: the stream's rate, at least 120.
        assertEquals(120, MediaCodecHelper.googleOperatingRate(60, null));
        assertEquals(240, MediaCodecHelper.googleOperatingRate(240, null));
    }

    @Test
    public void chipsetTuningIsAutomaticOnTryZeroAndLimitedToItsDecoders() {
        // Automatic try-0 probing under vendorLowLatency (guarded by VendorKeyHangs auto-quarantine).
        assertEquals(1, tune("c2.mtk.hevc.decoder", 0, true).getInteger("vdec-lowlatency"));
        assertFalse(tune("c2.mtk.hevc.decoder", 1, true).containsKey("vdec-lowlatency"));
        MediaFormat exynos = tune("c2.exynos.hevc.decoder", 0, true);
        assertEquals(120, exynos.getInteger(MediaFormat.KEY_OPERATING_RATE));
        assertEquals(0, exynos.getInteger(MediaFormat.KEY_PRIORITY));
        // Later tries fall back to the default ladder.
        MediaFormat exynosRetry = tune("c2.exynos.hevc.decoder", 1, true);
        assertFalse(exynosRetry.containsKey(MediaFormat.KEY_OPERATING_RATE));
        assertEquals(0, exynosRetry.getInteger(MediaFormat.KEY_PRIORITY));
        // The Exynos rate needs the performance hints, like Tensor's.
        assertFalse(tune("c2.exynos.hevc.decoder", 0, false).containsKey(MediaFormat.KEY_OPERATING_RATE));

        for (String name : new String[] {"c2.qti.hevc.decoder", "c2.google.hevc.decoder", "c2.android.hevc.decoder",
                "c2.acme.hevc.decoder"}) {
            assertFalse(name, tune(name, 0, true).containsKey("vdec-lowlatency"));
        }
        assertFalse(tune("c2.qti.hevc.decoder", 0, true).containsKey(MediaFormat.KEY_PRIORITY));

        // The vendor switch and the HEVC override still win.
        MediaFormat vendorOff = MediaFormat.createVideoFormat(HEVC, 1920, 1080);
        MediaCodecHelper.setDecoderLowLatencyOptions(vendorOff, decoder("c2.mtk.hevc.decoder"), 0, true, false, true, false);
        assertFalse(vendorOff.containsKey("vdec-lowlatency"));
        MediaFormat hevcOff = MediaFormat.createVideoFormat(HEVC, 1920, 1080);
        MediaCodecHelper.setDecoderLowLatencyOptions(hevcOff, decoder("c2.exynos.hevc.decoder"), 0, true, true, true, true);
        assertFalse(hevcOff.containsKey(MediaFormat.KEY_OPERATING_RATE));
    }

    @Test
    public void unknownDecodersGetOnlyTheStandardKey() {
        MediaFormat format = tune("c2.acme.hevc.decoder", 0, false);
        assertEquals(1, format.getInteger(MediaFormat.KEY_LOW_LATENCY));
        assertAbsent("acme", format, QTI_KEYS);
        assertAbsent("acme", format, TEGRA_KEYS);
        assertAbsent("acme", format, MTK_KEYS);
        assertFalse(format.containsKey("vdec-lowlatency"));
    }

    @Test
    public void standardLowLatencyKeyIsSentBeforeAndroidEleven() {
        // Some vendor builds read it before Android 11; older frameworks ignore it.
        assertEquals(1, tune("c2.acme.hevc.decoder", 0, false).getInteger(MediaFormat.KEY_LOW_LATENCY));
        assertFalse(tune("c2.acme.hevc.decoder", 1, false).containsKey(MediaFormat.KEY_LOW_LATENCY));
    }

    @Test
    public void requestedAndDroppedKeysAreListedForTheReport() {
        MediaFormat first = tune("c2.mtk.hevc.decoder", 0, false);
        MediaFormat last = tune("c2.mtk.hevc.decoder", 4, false);
        List<String> firstKeys = MediaCodecHelper.requestedTuningKeys(first, null);
        List<String> lastKeys = MediaCodecHelper.requestedTuningKeys(last, null);
        assertTrue(firstKeys.contains("vendor.mtk.vdec.dvfs.mode=1"));
        assertTrue(firstKeys.contains("vendor.mtk.vdec.vsync.adjust.enable=0"));
        assertTrue(firstKeys.contains("low-latency=1"));
        assertTrue(lastKeys.isEmpty());
        List<String> dropped = MediaCodecHelper.droppedTuningKeys(firstKeys, lastKeys);
        assertTrue(dropped.contains("vendor.mtk.vdec.dvfs.mode=1"));
        assertTrue(MediaCodecHelper.droppedTuningKeys(firstKeys, firstKeys).isEmpty());
    }

    @Test
    public void hdrStaticInfoIsNotWrittenAsNullBeforeAndroidTen() {
        // Fire OS 7 (Android 9) OMX decoders may refuse a null entry; a fresh format must stay clean.
        MediaFormat fresh = MediaFormat.createVideoFormat(HEVC, 1920, 1080);
        MediaCodecDecoderRenderer.applyHdrStaticInfo(fresh, null);
        assertFalse(fresh.containsKey(MediaFormat.KEY_HDR_STATIC_INFO));
        java.nio.ByteBuffer info = java.nio.ByteBuffer.allocate(25);
        MediaCodecDecoderRenderer.applyHdrStaticInfo(fresh, info);
        assertSame(info, fresh.getByteBuffer(MediaFormat.KEY_HDR_STATIC_INFO));
    }

    private static MediaFormat tuneWithoutVendorKeys(String name) {
        MediaFormat format = MediaFormat.createVideoFormat(HEVC, 1920, 1080);
        MediaCodecHelper.setDecoderLowLatencyOptions(format, decoder(name), 0, true, false, false, false);
        return format;
    }

    private static MediaFormat tune(String name, int attempt, boolean performanceHints) {
        MediaFormat format = MediaFormat.createVideoFormat(HEVC, 1920, 1080);
        MediaCodecHelper.setDecoderLowLatencyOptions(format, decoder(name), attempt, true, true, performanceHints, false);
        return format;
    }

    private static void assertKeys(String label, MediaFormat format, String... keys) {
        for (String key : keys) {
            assertTrue(label + " should have " + key, format.containsKey(key));
        }
    }

    private static void assertAbsent(String label, MediaFormat format, String... keys) {
        for (String key : keys) {
            assertFalse(label + " should not have " + key, format.containsKey(key));
        }
    }

    @Test
    public void experimentalLabelCoversVendorsWeCannotRun() {
        assertTrue(MediaCodecHelper.isExperimentalVendorDecoder("c2.mtk.hevc.decoder"));
        assertTrue(MediaCodecHelper.isExperimentalVendorDecoder("OMX.MTK.VIDEO.DECODER.HEVC"));
        assertTrue(MediaCodecHelper.isExperimentalVendorDecoder("OMX.Nvidia.h264.decode"));
        assertTrue(MediaCodecHelper.isExperimentalVendorDecoder("OMX.amlogic.hevc.decoder.awesome"));
        assertTrue(MediaCodecHelper.isExperimentalVendorDecoder("c2.qcom.hevc.decoder"));
        assertTrue(MediaCodecHelper.isExperimentalVendorDecoder("c2.exynos.h264.decoder"));
        assertTrue(MediaCodecHelper.isExperimentalVendorDecoder("OMX.Exynos.avc.dec"));
        assertTrue(MediaCodecHelper.isExperimentalVendorDecoder("c2.google.hevc.decoder"));
        assertFalse(MediaCodecHelper.isExperimentalVendorDecoder("c2.qti.hevc.decoder.low_latency"));
        assertFalse(MediaCodecHelper.isExperimentalVendorDecoder("c2.android.hevc.decoder"));
    }

    private static MediaCodecInfo decoder(String name, String... declaredVendorParameters) {
        Map<String, List<String>> parameters = ReflectionHelpers.getStaticField(
                MediaCodecHelper.class, "vendorParameterCache");
        parameters.put(name, Arrays.asList(declaredVendorParameters));
        MediaFormat capabilities = MediaFormat.createVideoFormat(HEVC, 1920, 1080);
        return MediaCodecInfoBuilder.newBuilder().setName(name).setIsHardwareAccelerated(true).setIsSoftwareOnly(false)
                .setCapabilities(
                CodecCapabilitiesBuilder.newBuilder().setMediaFormat(capabilities)
                        .setProfileLevels(new CodecProfileLevel[0])
                        .setColorFormats(new int[] {CodecCapabilities.COLOR_FormatYUV420Flexible}).build()).build();
    }
}

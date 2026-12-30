package com.limelight.binding.video;

import android.app.Activity;
import android.app.Application;
import android.media.MediaCodec;
import android.media.MediaCodecInfo;
import android.media.MediaCodecInfo.CodecCapabilities;
import android.media.MediaCodecInfo.CodecProfileLevel;
import android.media.MediaCrypto;
import android.media.MediaFormat;
import android.os.Build;
import android.os.Bundle;
import android.view.Surface;

import com.limelight.nvstream.jni.MoonBridge;
import com.limelight.preferences.PreferenceConfiguration;

import org.junit.After;
import org.junit.Before;
import org.junit.Test;
import org.junit.runner.RunWith;
import org.robolectric.Robolectric;
import org.robolectric.RobolectricTestRunner;
import org.robolectric.RuntimeEnvironment;
import org.robolectric.android.controller.ActivityController;
import org.robolectric.annotation.Config;
import org.robolectric.annotation.Implementation;
import org.robolectric.annotation.Implements;
import org.robolectric.shadows.MediaCodecInfoBuilder;
import org.robolectric.shadows.MediaCodecInfoBuilder.CodecCapabilitiesBuilder;
import org.robolectric.shadows.ShadowMediaCodec;
import org.robolectric.shadows.ShadowSystemClock;
import org.robolectric.util.ReflectionHelpers;

import java.time.Duration;
import java.util.ArrayList;
import java.util.Arrays;
import java.util.Collections;
import java.util.List;
import java.util.Map;
import java.util.Set;

import static org.junit.Assert.*;

/** What only MediaTek decoders get: the keys of TVs and the RFI exclusion. */
@RunWith(RobolectricTestRunner.class)
@Config(sdk = 34, application = Application.class,
        shadows = {com.limelight.PcViewLifecycleTest.NoNativeMoonBridge.class, MediaTekDecoderTest.FakeCodec.class},
        instrumentedPackages = "com.limelight.nvstream.jni")
public class MediaTekDecoderTest {
    private static final String HEVC = "video/hevc";
    private static final String C2 = "c2.mtk.hevc.decoder";
    private static final String GAME_MODE = "vendor.mtk-codec2.game-mode";
    private static final String TV_LOW_LATENCY = "vendor.mtk-codec2.low-latency-mode";
    private static final int AUTO = PreferenceConfiguration.MTK_LOW_LATENCY_AUTO;
    private static final int BOOST = PreferenceConfiguration.MTK_LOW_LATENCY_BOOST;
    private static final int FULL_RATE = PreferenceConfiguration.MTK_LOW_LATENCY_TV_FULL_RATE;

    /** Notes what it is configured with and refuses the keys a test names. */
    @Implements(MediaCodec.class)
    public static class FakeCodec extends ShadowMediaCodec {
        static final List<MediaFormat> configured = new ArrayList<>();
        static String[] refused = {};
        static int released;
        static boolean refusesParameters;
        static Exception probeFailure;
        static int probes;
        static final List<Bundle> parameters = new ArrayList<>();

        static void reset() {
            configured.clear();
            parameters.clear();
            refusesParameters = false;
            probeFailure = null;
            probes = 0;
            refused = new String[0];
            released = 0;
        }

        @Implementation public void configure(MediaFormat format, Surface surface, MediaCrypto crypto, int flags) {
            configured.add(format);
            for (String key : refused) {
                if (format.containsKey(key)) throw new IllegalArgumentException(key);
            }
        }
        @Implementation public void setParameters(Bundle params) {
            parameters.add(params);
            if (refusesParameters) throw new IllegalStateException("parameters");
        }
        @Implementation public List<String> getSupportedVendorParameters() {
            probes++;
            if (probeFailure != null) FakeCodec.<RuntimeException>raise(probeFailure);
            return Collections.emptyList();
        }
        /** Android throws a decoder it cannot open as an IOException, which this method does not declare. */
        @SuppressWarnings("unchecked")
        private static <E extends Exception> void raise(Exception failure) throws E {
            throw (E) failure;
        }
        @Implementation public String getName() {
            return C2;
        }
        @Implementation public MediaFormat getInputFormat() {
            return format();
        }
        @Implementation public void setVideoScalingMode(int mode) {}
        @Implementation public void setOnFrameRenderedListener(MediaCodec.OnFrameRenderedListener listener,
                                                               android.os.Handler handler) {}
        @Implementation public void start() {}
        @Implementation public void stop() {}
        @Implementation public void release() {
            released++;
        }
    }

    @Before
    public void setUp() {
        ReflectionHelpers.setStaticField(MediaCodecHelper.class, "initialized", true);
        FakeCodec.reset();
        MediaCodecHelper.setTelevision(true);
        forgetProbes();
    }

    @After
    public void tearDown() {
        MediaCodecHelper.setTelevision(false);
        ReflectionHelpers.setStaticField(MediaCodecCapabilities.class, "mediaTekHevcRfiHangs", false);
        forgetProbes();
    }

    /** What decoders list is kept for the whole process. A failed probe in another test would hide the keys set here. */
    private static void forgetProbes() {
        ReflectionHelpers.<Map<String, List<String>>>getStaticField(MediaCodecHelper.class, "vendorParameterCache").clear();
        ReflectionHelpers.<Set<String>>getStaticField(MediaCodecHelper.class, "unprobeableDecoders").clear();
        ReflectionHelpers.<Map<String, Long>>getStaticField(MediaCodecHelper.class, "busyUntilMs").clear();
    }

    @Test
    public void aTvDecoderGetsRealTimePriorityInPlaceOfTheTopRate() {
        for (int attempt = 0; attempt < 3; attempt++) {
            MediaFormat format = tune(C2, attempt, AUTO);
            assertFalse("try " + attempt, format.containsKey(MediaFormat.KEY_OPERATING_RATE));
            assertEquals("try " + attempt, 0, format.getInteger(MediaFormat.KEY_PRIORITY));
        }
        // What it lists decides about the other keys, as before.
        assertTrue(tune(C2, 0, AUTO).containsKey("vendor.mtk.vdec.low-latency.mode"));
        assertFalse(tune(C2, 0, AUTO, TV_LOW_LATENCY).containsKey("vendor.mtk.vdec.low-latency.mode"));
    }

    @Test
    public void otherDevicesAndDecodersKeepTheirRate() {
        MediaFormat omx = tune("OMX.MTK.VIDEO.DECODER.HEVC", 0, AUTO);
        assertEquals(Short.MAX_VALUE, omx.getInteger(MediaFormat.KEY_OPERATING_RATE));
        assertFalse(omx.containsKey(MediaFormat.KEY_PRIORITY));
        assertEquals(Short.MAX_VALUE, tune(C2, 0, BOOST).getInteger(MediaFormat.KEY_OPERATING_RATE));

        for (String name : new String[] {"c2.qti.hevc.decoder", "c2.exynos.hevc.decoder", "c2.google.hevc.decoder",
                "c2.amlogic.hevc.decoder", "OMX.Nvidia.h265.decode"}) {
            for (int mode : new int[] {AUTO, FULL_RATE}) {
                MediaCodecHelper.setTelevision(true);
                List<String> tv = keys(tune(name, 0, mode));
                MediaCodecHelper.setTelevision(false);
                assertEquals(name, keys(tune(name, 0, AUTO)), tv);
            }
        }
        MediaCodecHelper.setTelevision(false);
        MediaFormat phone = tune(C2, 0, AUTO);
        assertEquals(Short.MAX_VALUE, phone.getInteger(MediaFormat.KEY_OPERATING_RATE));
        assertFalse(phone.containsKey(MediaFormat.KEY_PRIORITY));
        assertEquals("a phone treats the TV choice as Auto", keys(phone), keys(tune(C2, 0, FULL_RATE)));
    }

    @Test
    public void fullFrameRateSendsTheGameKeysAndTheStreamsRateOnlyWhenChosen() {
        MediaFormat format = tune(C2, 0, FULL_RATE);
        assertEquals(Arrays.asList(TV_LOW_LATENCY + "=1", GAME_MODE + "=1", "operating-rate=60", "priority=0"), keys(format));
        assertEquals(Arrays.asList(TV_LOW_LATENCY + "=1", GAME_MODE + "=1", "priority=0"), keys(tune(C2, 1, FULL_RATE)));
        assertEquals(Collections.singletonList("priority=0"), keys(tune(C2, 2, FULL_RATE)));
        assertEquals(Collections.emptyList(), keys(tune(C2, 3, FULL_RATE)));
        for (int mode : new int[] {AUTO, BOOST, PreferenceConfiguration.MTK_LOW_LATENCY_OFF}) {
            assertFalse(tune(C2, 0, mode, TV_LOW_LATENCY, GAME_MODE).containsKey(GAME_MODE));
        }
        assertTrue(MediaCodecReconfigure.streamRateIsOperatingRate(format));
        assertFalse(MediaCodecReconfigure.streamRateIsOperatingRate(tune(C2, 0, BOOST)));
    }

    @Test
    public void aStreamStartsOnATvDecoderThatRefusesTheGameKeys() {
        FakeCodec.refused = new String[] {GAME_MODE};
        try (ActivityController<Activity> activity = Robolectric.buildActivity(Activity.class).create()) {
            assertEquals(0, stream(activity.get(), FULL_RATE, 60).initializeDecoder(false));
        }
        assertEquals(3, FakeCodec.configured.size());
        assertEquals(Arrays.asList(TV_LOW_LATENCY + "=1", GAME_MODE + "=1", "operating-rate=60", "priority=0"),
                keys(FakeCodec.configured.get(0)));
        assertEquals(Collections.singletonList("priority=0"), keys(FakeCodec.configured.get(2)));
        assertEquals("each refused decoder is released", 2, FakeCodec.released);
    }

    @Test
    public void aRateChangePreservesCustomFrameRateForDecoderRestartsUnlessFlagsWereDropped() {
        for (String flags : new String[] {"frame-rate=30", "-frame-rate", "frame-rate=30;vendor.test.reject=1"}) {
            FakeCodec.reset();
            FakeCodec.refused = new String[] {"vendor.test.reject"};
            try (ActivityController<Activity> activity = Robolectric.buildActivity(Activity.class).create()) {
                MediaCodecDecoderRenderer renderer = stream(activity.get(), FULL_RATE, 30);
                renderer.prefs.customDecoderFlags = flags;
                assertEquals(0, renderer.initializeDecoder(false));
                renderer.setStreamFrameRateMilliHz(60_000);
                assertFalse(renderer.reconfigure.applyStreamChanges());
                MediaFormat restart = renderer.configuredFormat;
                assertEquals(60, restart.getInteger(MediaFormat.KEY_OPERATING_RATE));
                if (flags.startsWith("-")) assertFalse(restart.containsKey(MediaFormat.KEY_FRAME_RATE));
                else assertEquals(flags.contains("reject") ? 60 : 30, restart.getInteger(MediaFormat.KEY_FRAME_RATE));
            }
        }
    }

    @Test
    public void onlyAnAcceptedCustomOperatingRateStopsTrackingTheStream() {
        for (boolean reject : new boolean[] {false, true}) {
            FakeCodec.reset();
            if (reject) FakeCodec.refused = new String[] {"vendor.test.reject"};
            try (ActivityController<Activity> activity = Robolectric.buildActivity(Activity.class).create()) {
                MediaCodecDecoderRenderer renderer = stream(activity.get(), FULL_RATE, 30);
                // Even an override equal to the initial frame rate is a fixed user choice.
                renderer.prefs.customDecoderFlags = "operating-rate=30;vendor.test.reject=1";
                assertEquals(0, renderer.initializeDecoder(false));
                assertTrue(FakeCodec.configured.get(0).containsKey("vendor.test.reject"));
                assertEquals(!reject, renderer.configuredFormat.containsKey("vendor.test.reject"));
                FakeCodec.parameters.clear();
                renderer.setStreamFrameRateMilliHz(60_000);
                assertFalse(renderer.reconfigure.applyStreamChanges());
                assertEquals(60, renderer.configuredFormat.getInteger(MediaFormat.KEY_FRAME_RATE));
                assertEquals(reject ? 60 : 30, renderer.configuredFormat.getInteger(MediaFormat.KEY_OPERATING_RATE));
                assertEquals(reject ? 1 : 0, FakeCodec.parameters.size());
            }
        }
    }

    @Test
    public void aRunningDecoderFollowsTheStreamsRateOnlyWithTheFullFrameRateChoice() {
        for (int mode : new int[] {FULL_RATE, AUTO, BOOST}) {
            for (boolean refuses : new boolean[] {false, true}) {
                FakeCodec.reset();
                try (ActivityController<Activity> activity = Robolectric.buildActivity(Activity.class).create()) {
                    MediaCodecDecoderRenderer renderer = stream(activity.get(), mode, 30);
                    assertEquals(0, renderer.initializeDecoder(false));
                    MediaFormat running = FakeCodec.configured.get(FakeCodec.configured.size() - 1);
                    FakeCodec.parameters.clear();
                    FakeCodec.refusesParameters = refuses;

                    renderer.setStreamFrameRateMilliHz(29_970);
                    assertFalse(renderer.reconfigure.applyStreamChanges());
                    assertTrue("the same rate is not sent again", FakeCodec.parameters.isEmpty());
                    renderer.setStreamFrameRateMilliHz(60_000);
                    assertFalse("no restart", renderer.reconfigure.applyStreamChanges());

                    assertEquals(60, running.getInteger(MediaFormat.KEY_FRAME_RATE));
                    if (mode == FULL_RATE) {
                        assertEquals(60, running.getInteger(MediaFormat.KEY_OPERATING_RATE));
                        assertEquals(1, FakeCodec.parameters.size());
                        assertEquals(60f, FakeCodec.parameters.get(0).getFloat(MediaFormat.KEY_OPERATING_RATE), 0);
                    } else {
                        assertTrue("mode " + mode, FakeCodec.parameters.isEmpty());
                    }
                }
            }
        }
    }

    @Test
    public void aBusyDecoderIsAskedForItsKeysAgainABrokenOneIsNot() {
        for (Exception failure : new Exception[] {codecException(MediaCodec.CodecException.ERROR_INSUFFICIENT_RESOURCE),
                codecException(MediaCodec.CodecException.ERROR_RECLAIMED), new java.io.IOException("could not open")}) {
            forgetProbes();
            FakeCodec.probes = 0;
            FakeCodec.probeFailure = failure;
            assertNull(MediaCodecHelper.getIntegerVendorParameters(C2));
            assertNull(MediaCodecHelper.getIntegerVendorParameters(C2));
            assertEquals("not again for every key of one start", 1, FakeCodec.probes);
            FakeCodec.probeFailure = null;
            ShadowSystemClock.advanceBy(Duration.ofSeconds(11));
            assertNotNull("asked again later", MediaCodecHelper.getIntegerVendorParameters(C2));
        }
        for (RuntimeException failure : new RuntimeException[] {codecException(-1), new IllegalStateException("broken")}) {
            forgetProbes();
            FakeCodec.probes = 0;
            FakeCodec.probeFailure = failure;
            assertNull(MediaCodecHelper.getIntegerVendorParameters(C2));
            ShadowSystemClock.advanceBy(Duration.ofSeconds(11));
            assertNull(MediaCodecHelper.getIntegerVendorParameters(C2));
            assertEquals("a broken one stays out", 1, FakeCodec.probes);
        }
    }

    private static MediaCodec.CodecException codecException(int error) {
        return ReflectionHelpers.callConstructor(MediaCodec.CodecException.class,
                ReflectionHelpers.ClassParameter.from(int.class, error), ReflectionHelpers.ClassParameter.from(int.class, 0),
                ReflectionHelpers.ClassParameter.from(String.class, "test"));
    }

    private static MediaCodecDecoderRenderer stream(Activity activity, int mode, int fps) {
        PreferenceConfiguration prefs = new PreferenceConfiguration();
        prefs.videoFormat = PreferenceConfiguration.FormatOption.AUTO;
        prefs.mtkLowLatencyMode = mode;
        MediaCodecDecoderRenderer renderer = new MediaCodecDecoderRenderer(activity, prefs, null, 0, false, true, "", null);
        ReflectionHelpers.setField(renderer, "hevcDecoder", decoder(C2, TV_LOW_LATENCY, GAME_MODE));
        ReflectionHelpers.setField(renderer, "videoFormat", MoonBridge.VIDEO_FORMAT_H265);
        ReflectionHelpers.setField(renderer, "initialWidth", 1920);
        ReflectionHelpers.setField(renderer, "initialHeight", 1080);
        ReflectionHelpers.setField(renderer, "refreshRate", fps);
        return renderer;
    }

    @Test
    public void amazonsDevicesKeepHevcReferenceInvalidationOnTheseChips() {
        String maker = Build.MANUFACTURER;
        try {
            for (String name : new String[] {"Amazon", "amazon", "Xiaomi"}) {
                ReflectionHelpers.setStaticField(Build.class, "MANUFACTURER", name);
                MediaCodecCapabilities.initializeDeviceRules(RuntimeEnvironment.getApplication(), "PowerVR Rogue GE8300",
                        new ArrayList<>(), new ArrayList<>());
                boolean hangs = ReflectionHelpers.getStaticField(MediaCodecCapabilities.class, "mediaTekHevcRfiHangs");
                assertEquals(name, name.equals("Xiaomi"), hangs);
            }
        } finally {
            ReflectionHelpers.setStaticField(Build.class, "MANUFACTURER", maker);
        }
    }

    @Test
    public void hevcReferenceInvalidationStaysOffWhereItHangsMediaTekDecoders() {
        for (String gpu : new String[] {"PowerVR Rogue GE8100", "PowerVR Rogue GE8300", "PowerVR Rogue GE8320"}) {
            assertTrue(gpu, MediaCodecCapabilities.isPowerVrGe8(gpu));
        }
        for (String gpu : new String[] {null, "Mali-G57", "PowerVR Rogue GX6250", "PowerVR Rogue GE9215", "Adreno (TM) 740"}) {
            assertFalse("" + gpu, MediaCodecCapabilities.isPowerVrGe8(gpu));
        }
        // A listed low-latency switch otherwise turns it on.
        MediaCodecInfo mediaTek = decoder(C2, "vendor.mtk.vdec.low-latency.mode");
        assertTrue(MediaCodecHelper.decoderSupportsRefFrameInvalidationHevc(mediaTek, true, true, false));
        ReflectionHelpers.setStaticField(MediaCodecCapabilities.class, "mediaTekHevcRfiHangs", true);
        assertFalse(MediaCodecHelper.decoderSupportsRefFrameInvalidationHevc(mediaTek, true, true, false));
        assertTrue(MediaCodecHelper.decoderSupportsRefFrameInvalidationHevc(
                decoder("c2.qti.hevc.decoder", "vendor.qti-ext-dec-low-latency.enable"), true, true, false));
    }

    private static List<String> keys(MediaFormat format) {
        List<String> keys = new ArrayList<>(MediaCodecHelper.requestedTuningKeys(format, null));
        Collections.sort(keys, Collections.reverseOrder());
        // The TV keys first, then the plain ones in order.
        List<String> vendor = new ArrayList<>(), plain = new ArrayList<>();
        for (String key : keys) (key.startsWith("vendor.") ? vendor : plain).add(key);
        Collections.reverse(plain);
        vendor.addAll(plain);
        return vendor;
    }

    private static MediaFormat format() {
        MediaFormat format = MediaFormat.createVideoFormat(HEVC, 1920, 1080);
        format.setInteger(MediaFormat.KEY_FRAME_RATE, 60);
        return format;
    }

    private static MediaFormat tune(String name, int attempt, int mode, String... declared) {
        MediaFormat format = format();
        MediaCodecHelper.setDecoderLowLatencyOptions(format, decoder(name, declared), attempt, true, true, true,
                PreferenceConfiguration.HEVC_LOW_LATENCY_AUTO, mode);
        return format;
    }

    private static MediaCodecInfo decoder(String name, String... declared) {
        Map<String, List<String>> parameters = ReflectionHelpers.getStaticField(
                MediaCodecHelper.class, "vendorParameterCache");
        parameters.put(name, Arrays.asList(declared));
        return MediaCodecInfoBuilder.newBuilder().setName(name).setIsHardwareAccelerated(true).setIsSoftwareOnly(false)
                .setCapabilities(CodecCapabilitiesBuilder.newBuilder()
                        .setMediaFormat(MediaFormat.createVideoFormat(HEVC, 1920, 1080))
                        .setProfileLevels(new CodecProfileLevel[0])
                        .setColorFormats(new int[] {CodecCapabilities.COLOR_FormatYUV420Flexible}).build()).build();
    }
}

package com.limelight.binding.video;

import android.app.Activity;
import android.app.Application;
import android.media.MediaCodec;
import android.media.MediaCodecInfo;
import android.media.MediaCodecInfo.CodecCapabilities;
import android.media.MediaCodecInfo.CodecProfileLevel;
import android.media.MediaFormat;
import android.os.Bundle;
import android.view.Display;
import android.view.WindowManager;

import com.limelight.PcViewLifecycleTest;
import com.limelight.nvstream.jni.MoonBridge;
import com.limelight.preferences.HdrFormatChoice;
import com.limelight.preferences.PreferenceConfiguration;

import org.junit.After;
import org.junit.Before;
import org.junit.Test;
import org.junit.runner.RunWith;
import org.robolectric.Robolectric;
import org.robolectric.RobolectricTestRunner;
import org.robolectric.Shadows;
import org.robolectric.android.controller.ActivityController;
import org.robolectric.annotation.Config;
import org.robolectric.annotation.Implementation;
import org.robolectric.annotation.Implements;
import org.robolectric.shadows.MediaCodecInfoBuilder;
import org.robolectric.shadows.MediaCodecInfoBuilder.CodecCapabilitiesBuilder;
import org.robolectric.shadows.ShadowMediaCodec;
import org.robolectric.shadows.ShadowMediaCodecList;
import org.robolectric.util.ReflectionHelpers;

import java.io.IOException;
import java.nio.ByteBuffer;
import java.util.ArrayList;
import java.util.Arrays;
import java.util.List;
import java.util.Map;

import static org.junit.Assert.*;

/**
 * Direct-surface HDR10+ output without Vulkan (nightjar#272): decoder HDR10+ profile preference,
 * {@code KEY_PROFILE} configuration with fallback, {@code KEY_HDR10_PLUS_INFO} output inspection,
 * runtime {@code PARAMETER_KEY_HDR10_PLUS_INFO} forwarding, and overlay labeling.
 */
@RunWith(RobolectricTestRunner.class)
@Config(sdk = 29, application = Application.class,
        shadows = {PcViewLifecycleTest.NoNativeMoonBridge.class, MediaCodecDirectHdr10PlusTest.FakeCodec.class},
        instrumentedPackages = "com.limelight.nvstream.jni")
public class MediaCodecDirectHdr10PlusTest {
    private static final String HEVC_HDR10 = "c2.qti.hevc.decoder.hdr10";
    private static final String HEVC_HDR10_PLUS = "c2.qti.hevc.decoder.low_latency";
    private static final String AV1_HDR10 = "c2.qti.av1.decoder.hdr10";
    private static final String AV1_HDR10_PLUS = "c2.qti.av1.decoder.low_latency";

    private static final byte[] HDR10_PLUS_T35_A = {
            (byte) 0xB5, 0x00, 0x3C, 0x00, 0x01, 0x04, 0x11, 0x22, 0x33
    };
    private static final byte[] HDR10_PLUS_T35_B = {
            (byte) 0xB5, 0x00, 0x3C, 0x00, 0x01, 0x04, 0x44, 0x55, 0x66
    };

    @Implements(MediaCodec.class)
    public static class FakeCodec extends ShadowMediaCodec {
        static final List<Bundle> parameters = new ArrayList<>();
        static final List<MediaFormat> configuredFormats = new ArrayList<>();
        static boolean refuseHdr10PlusProfile;
        static RuntimeException refuseParameters;
        static int dequeueIndex = 0;
        static String lastName;
        static ByteBuffer inputBuffer = ByteBuffer.allocate(256);

        @Implementation public static MediaCodec createByCodecName(String name) throws IOException {
            lastName = name;
            return MediaCodec.createDecoderByType("video/avc");
        }

        @Implementation public String getName() { return lastName; }

        @Implementation public void configure(MediaFormat format, android.view.Surface surface,
                                              android.media.MediaCrypto crypto, int flags) {
            configuredFormats.add(format);
            if (refuseHdr10PlusProfile && MediaCodecSession.isHdr10PlusProfile(format)) {
                throw new IllegalArgumentException("unsupported HDR10+ profile");
            }
        }

        @Implementation public void start() {}
        @Implementation public void setVideoScalingMode(int mode) {}
        @Implementation public void setOnFrameRenderedListener(MediaCodec.OnFrameRenderedListener listener,
                                                               android.os.Handler handler) {}
        @Implementation public MediaFormat getInputFormat() {
            return configuredFormats.isEmpty() ? MediaFormat.createVideoFormat("video/hevc", 1920, 1080) :
                    configuredFormats.get(configuredFormats.size() - 1);
        }

        @Implementation public void setParameters(Bundle params) {
            if (refuseParameters != null) throw refuseParameters;
            parameters.add(params);
        }

        @Implementation public int dequeueInputBuffer(long timeoutUs) {
            return dequeueIndex;
        }

        @Implementation public ByteBuffer getInputBuffer(int index) {
            inputBuffer.clear();
            return inputBuffer;
        }

        @Implementation public void queueInputBuffer(int index, int offset, int size, long ptsUs, int flags) {}
        @Implementation public void release() {}
    }

    @Before
    public void setUp() {
        FakeCodec.parameters.clear();
        FakeCodec.configuredFormats.clear();
        FakeCodec.refuseHdr10PlusProfile = false;
        FakeCodec.refuseParameters = null;
        FakeCodec.dequeueIndex = 0;
        FakeCodec.inputBuffer = ByteBuffer.allocate(256);
        ReflectionHelpers.setStaticField(MediaCodecHelper.class, "initialized", true);
        MediaCodecHelper.forgetCodecList();
        ShadowMediaCodecList.addCodec(decoder("c2.qti.avc.decoder", "video/avc", CodecProfileLevel.AVCProfileHigh));
        ShadowMediaCodecList.addCodec(decoder(HEVC_HDR10, "video/hevc", CodecProfileLevel.HEVCProfileMain10HDR10));
        ShadowMediaCodecList.addCodec(decoder(HEVC_HDR10_PLUS, "video/hevc",
                CodecProfileLevel.HEVCProfileMain10HDR10, CodecProfileLevel.HEVCProfileMain10HDR10Plus));
        ShadowMediaCodecList.addCodec(decoder(AV1_HDR10, "video/av01", CodecProfileLevel.AV1ProfileMain10HDR10));
        ShadowMediaCodecList.addCodec(decoder(AV1_HDR10_PLUS, "video/av01",
                CodecProfileLevel.AV1ProfileMain10HDR10, CodecProfileLevel.AV1ProfileMain10HDR10Plus));
    }

    @After
    public void tearDown() {
        MediaCodecHelper.forgetCodecList();
    }

    private static MediaCodecInfo decoder(String name, String mime, int... profiles) {
        CodecProfileLevel[] levels = new CodecProfileLevel[profiles.length];
        for (int i = 0; i < profiles.length; i++) {
            levels[i] = new CodecProfileLevel();
            levels[i].profile = profiles[i];
            levels[i].level = 0;
        }
        return MediaCodecInfoBuilder.newBuilder().setName(name).setIsHardwareAccelerated(true)
                .setIsSoftwareOnly(false).setCapabilities(
                        CodecCapabilitiesBuilder.newBuilder()
                                .setMediaFormat(MediaFormat.createVideoFormat(mime, 3840, 2160))
                                .setProfileLevels(levels)
                                .setColorFormats(new int[] {CodecCapabilities.COLOR_FormatYUV420Flexible}).build())
                .build();
    }

    private static void setDisplayHdrTypes(Activity activity, int... types) {
        Display display = activity.getSystemService(WindowManager.class).getDefaultDisplay();
        Shadows.shadowOf(display).setDisplayHdrCapabilities(display.getDisplayId(), 1000, 500, 0.05f, types);
    }

    private static MediaCodecDecoderRenderer createRenderer(Activity activity, HdrFormatChoice hdrChoice) {
        PreferenceConfiguration prefs = new PreferenceConfiguration();
        prefs.videoFormat = PreferenceConfiguration.FormatOption.AUTO;
        prefs.hdrFormat = hdrChoice;
        return new MediaCodecDecoderRenderer(activity, prefs, null, 0, false, true, "", null);
    }

    /** Wraps an ST 2094-40 T.35 payload in an HEVC Annex B prefix SEI NAL unit followed by a slice. */
    private static byte[] hevcAuWithHdr10Plus(byte[] t35) {
        byte[] au = new byte[4 + 2 + 2 + t35.length + 1 + 6];
        int p = 0;
        au[p++] = 0; au[p++] = 0; au[p++] = 0; au[p++] = 1;
        au[p++] = (byte) (39 << 1); au[p++] = 1; // PREFIX_SEI_NUT
        au[p++] = 4; // user_data_registered_itu_t_t35
        au[p++] = (byte) t35.length;
        System.arraycopy(t35, 0, au, p, t35.length);
        p += t35.length;
        au[p++] = (byte) 0x80; // rbsp_trailing_bits
        au[p++] = 0; au[p++] = 0; au[p++] = 0; au[p++] = 1;
        au[p++] = (byte) (1 << 1); au[p++] = 1; // TRAIL_R slice
        return au;
    }

    /** Wraps an ST 2094-40 T.35 payload in an AV1 metadata OBU followed by a frame OBU. */
    private static byte[] av1TuWithHdr10Plus(byte[] t35) {
        int payloadLen = 1 + t35.length + 1;
        byte[] tu = new byte[2 + payloadLen + 3];
        int p = 0;
        tu[p++] = (byte) ((5 << 3) | 0x02); // OBU_METADATA with obu_has_size_field=1
        tu[p++] = (byte) payloadLen;
        tu[p++] = 4; // METADATA_TYPE_ITUT_T35
        System.arraycopy(t35, 0, tu, p, t35.length);
        p += t35.length;
        tu[p++] = (byte) 0x80; // trailing_bits
        tu[p++] = (byte) ((6 << 3) | 0x02); // OBU_FRAME
        tu[p++] = 1;
        tu[p++] = 0x00;
        return tu;
    }

    /** A TV that still has to switch to the stream's mode says nothing of HDR yet: what the mode shows counts. */
    @Test
    public void theStreamsModeCountsBeforeTheTvHasSwitchedToIt() {
        try (ActivityController<Activity> activity = Robolectric.buildActivity(Activity.class).create()) {
            setDisplayHdrTypes(activity.get());
            PreferenceConfiguration prefs = new PreferenceConfiguration();
            prefs.videoFormat = PreferenceConfiguration.FormatOption.AUTO;
            Display display = activity.get().getSystemService(WindowManager.class).getDefaultDisplay();
            int[] mode = {Display.HdrCapabilities.HDR_TYPE_HDR10, Display.HdrCapabilities.HDR_TYPE_HDR10_PLUS};
            assertEquals(HEVC_HDR10_PLUS, new MediaCodecDecoderRenderer(activity.get(), prefs, null, 0, false, true, "",
                    null, display, mode).hevcDecoder.getName());
            assertEquals("the screen itself", HEVC_HDR10, new MediaCodecDecoderRenderer(activity.get(), prefs, null, 0,
                    false, true, "", null, display, null).hevcDecoder.getName());
        }
    }

    @Test
    public void decoderSelectionPrefersHdr10PlusProfilesOnHdr10PlusDisplays() {
        try (ActivityController<Activity> activity = Robolectric.buildActivity(Activity.class).create()) {
            setDisplayHdrTypes(activity.get(),
                    Display.HdrCapabilities.HDR_TYPE_HDR10, Display.HdrCapabilities.HDR_TYPE_HDR10_PLUS);
            MediaCodecDecoderRenderer hdr10PlusRenderer = createRenderer(activity.get(), HdrFormatChoice.AUTO);
            assertEquals(HEVC_HDR10_PLUS, hdr10PlusRenderer.hevcDecoder.getName());
            assertEquals(AV1_HDR10_PLUS, hdr10PlusRenderer.av1Decoder.getName());

            // Explicit "HDR10 only" keeps HDR10-first selection.
            MediaCodecDecoderRenderer hdr10Only = createRenderer(activity.get(), HdrFormatChoice.HDR10);
            assertEquals(HEVC_HDR10, hdr10Only.hevcDecoder.getName());
            assertEquals(AV1_HDR10, hdr10Only.av1Decoder.getName());

            // Display without HDR10+ keeps HDR10-first selection.
            setDisplayHdrTypes(activity.get(), Display.HdrCapabilities.HDR_TYPE_HDR10);
            MediaCodecDecoderRenderer hdr10Display = createRenderer(activity.get(), HdrFormatChoice.AUTO);
            assertEquals(HEVC_HDR10, hdr10Display.hevcDecoder.getName());
            assertEquals(AV1_HDR10, hdr10Display.av1Decoder.getName());
        }
    }

    @Test
    public void configureRequestsHdr10PlusProfileAndFallsBackIfDecoderRefusesIt() {
        try (ActivityController<Activity> activity = Robolectric.buildActivity(Activity.class).create()) {
            setDisplayHdrTypes(activity.get(),
                    Display.HdrCapabilities.HDR_TYPE_HDR10, Display.HdrCapabilities.HDR_TYPE_HDR10_PLUS);
            MediaCodecDecoderRenderer renderer = createRenderer(activity.get(), HdrFormatChoice.AUTO);
            ReflectionHelpers.setField(renderer, "videoFormat", MoonBridge.VIDEO_FORMAT_H265_MAIN10);
            ReflectionHelpers.setField(renderer, "initialWidth", 2388);
            ReflectionHelpers.setField(renderer, "initialHeight", 1080);
            ReflectionHelpers.setField(renderer, "refreshRate", 120);

            assertEquals(0, renderer.initializeDecoder(false));
            assertEquals(CodecProfileLevel.HEVCProfileMain10HDR10Plus,
                    FakeCodec.configuredFormats.get(0).getInteger(MediaFormat.KEY_PROFILE));
            assertTrue(renderer.directHdr10Plus);
            assertTrue(renderer.directHdr10PlusProfileSupported);

            // If a decoder rejects KEY_PROFILE = HEVCProfileMain10HDR10Plus, configure retries cleanly without it.
            FakeCodec.configuredFormats.clear();
            FakeCodec.refuseHdr10PlusProfile = true;
            assertEquals(0, renderer.initializeDecoder(false));
            assertTrue(renderer.hdr10PlusProfileRefused);
            MediaFormat accepted = FakeCodec.configuredFormats.get(FakeCodec.configuredFormats.size() - 1);
            assertFalse(accepted.containsKey(MediaFormat.KEY_PROFILE));
        }
    }

    /** With the output fence a Snapdragon decoder hands pictures out without their HDR10+ data, but sooner. */
    @Test
    public void theOutputFenceGoesOnlyWhereHdr10PlusWithMoreDelayIsChosen() {
        int[] plus = {Display.HdrCapabilities.HDR_TYPE_HDR10, Display.HdrCapabilities.HDR_TYPE_HDR10_PLUS};
        int[] plain = {Display.HdrCapabilities.HDR_TYPE_HDR10};
        HdrFormatChoice chosen = HdrFormatChoice.HDR10_PLUS;
        assertFalse("HDR10+ from the PC to the screen", fenceAsked(plus, chosen, HdrFormatPolicy.PQ, null));
        assertTrue("a screen without HDR10+", fenceAsked(plain, chosen, HdrFormatPolicy.PQ, null));
        assertTrue("a PC that names no HDR formats", fenceAsked(plus, chosen, 0, null));
        assertTrue("the PC shows SDR", fenceAsked(plus, chosen, HdrFormatPolicy.PQ, false));
        for (HdrFormatChoice other : HdrFormatChoice.values()) {
            if (other != chosen) assertTrue(other.name(), fenceAsked(plus, other, HdrFormatPolicy.PQ, null));
        }
    }

    /** Automatic keeps the short delay on a decoder that loses HDR10+ for it, and the overlay says what is shown. */
    @Test
    @Config(sdk = 34)
    public void automaticIsHdr10WhereTheDecoderLosesHdr10PlusAtItsFastest() {
        Map<String, List<String>> declared = ReflectionHelpers.getStaticField(MediaCodecHelper.class, "vendorParameterCache");
        List<String> older = Arrays.asList("vendor.qti-ext-dec-low-latency.enable", "vendor.qti-ext-dec-picture-order.enable");
        List<String> newer = Arrays.asList("vendor.qti-ext-dec-picture-order.enable",
                "vendor.qti-ext-output-fence.enable", "vendor.qti-ext-output-fence.fence_type");
        String[] decoders = {HEVC_HDR10, HEVC_HDR10_PLUS, AV1_HDR10, AV1_HDR10_PLUS};
        try {
            for (String decoder : decoders) declared.put(decoder, older);
            assertFalse(MediaCodecHelper.hdr10PlusAddsDelay());
            assertEquals("as before", "HDR10+", overlayWithHdr10PlusFromThePc(HdrFormatChoice.AUTO));

            for (String decoder : decoders) declared.put(decoder, newer);
            assertTrue(MediaCodecHelper.hdr10PlusAddsDelay());
            assertEquals("HDR10", overlayWithHdr10PlusFromThePc(HdrFormatChoice.AUTO));
            assertEquals("HDR10", overlayWithHdr10PlusFromThePc(HdrFormatChoice.NO_DOLBY_VISION));
            assertEquals("HDR10+", overlayWithHdr10PlusFromThePc(HdrFormatChoice.HDR10_PLUS));
        } finally {
            for (String decoder : decoders) declared.remove(decoder);
        }
    }

    private static String overlayWithHdr10PlusFromThePc(HdrFormatChoice choice) {
        FakeCodec.parameters.clear();
        try (ActivityController<Activity> activity = Robolectric.buildActivity(Activity.class).create()) {
            setDisplayHdrTypes(activity.get(),
                    Display.HdrCapabilities.HDR_TYPE_HDR10, Display.HdrCapabilities.HDR_TYPE_HDR10_PLUS);
            MediaCodecDecoderRenderer renderer = createRenderer(activity.get(), choice);
            ReflectionHelpers.setField(renderer, "videoFormat", MoonBridge.VIDEO_FORMAT_H265_MAIN10);
            ReflectionHelpers.setField(renderer, "initialWidth", 1920);
            ReflectionHelpers.setField(renderer, "initialHeight", 1080);
            ReflectionHelpers.setField(renderer, "refreshRate", 120);
            ReflectionHelpers.setField(renderer, "currentHdrMode", Boolean.TRUE);
            renderer.announcedHdrFormat = HdrFormatPolicy.PQ;
            renderer.pickHdrFormat(HdrFormatPolicy.PQ, MoonBridge.VIDEO_FORMAT_H265_MAIN10, false, false);
            assertEquals(0, renderer.initializeDecoder(false));
            byte[] picture = hevcAuWithHdr10Plus(HDR10_PLUS_T35_A);
            MediaCodecHdrControl.noteDirectHdr10Plus(renderer, null, picture, picture.length);
            return ReflectionHelpers.callStaticMethod(MediaCodecOverlayReport.class, "describeHdr",
                    ReflectionHelpers.ClassParameter.from(MediaCodecDecoderRenderer.class, renderer));
        }
    }

    private static boolean fenceAsked(int[] screen, HdrFormatChoice choice, int hostFormats, Boolean hdrNow) {
        FakeCodec.configuredFormats.clear();
        try (ActivityController<Activity> activity = Robolectric.buildActivity(Activity.class).create()) {
            setDisplayHdrTypes(activity.get(), screen);
            MediaCodecDecoderRenderer renderer = createRenderer(activity.get(), choice);
            ReflectionHelpers.setField(renderer, "videoFormat", MoonBridge.VIDEO_FORMAT_H265_MAIN10);
            ReflectionHelpers.setField(renderer, "initialWidth", 1920);
            ReflectionHelpers.setField(renderer, "initialHeight", 1080);
            ReflectionHelpers.setField(renderer, "refreshRate", 120);
            ReflectionHelpers.setField(renderer, "currentHdrMode", hdrNow);
            renderer.pickHdrFormat(hostFormats, MoonBridge.VIDEO_FORMAT_H265_MAIN10, false, false);
            assertEquals(0, renderer.initializeDecoder(false));
            MediaFormat format = FakeCodec.configuredFormats.get(0);
            assertTrue("decode-order output stays", format.containsKey("vendor.qti-ext-dec-picture-order.enable"));
            boolean fence = format.containsKey("vendor.qti-ext-output-fence.enable");
            assertEquals(fence, format.containsKey("vendor.qti-ext-output-fence.fence_type"));
            assertEquals(fence, VendorLowLatencyKeys.asksForOutputFence(format));
            return fence;
        }
    }

    @Test
    public void directHdr10PlusForwardsChangedMetadataAndReportsOverlayWithoutVulkan() {
        try (ActivityController<Activity> activity = Robolectric.buildActivity(Activity.class).create()) {
            setDisplayHdrTypes(activity.get(),
                    Display.HdrCapabilities.HDR_TYPE_HDR10, Display.HdrCapabilities.HDR_TYPE_HDR10_PLUS);
            MediaCodecDecoderRenderer renderer = createRenderer(activity.get(), HdrFormatChoice.AUTO);
            ReflectionHelpers.setField(renderer, "videoFormat", MoonBridge.VIDEO_FORMAT_H265_MAIN10);
            ReflectionHelpers.setField(renderer, "initialWidth", 2388);
            ReflectionHelpers.setField(renderer, "initialHeight", 1080);
            ReflectionHelpers.setField(renderer, "refreshRate", 120);
            ReflectionHelpers.setField(renderer, "currentHdrMode", Boolean.TRUE);
            assertEquals(0, renderer.initializeDecoder(false));

            // Before any HDR10+ metadata arrives, overlay stays plain "HDR".
            assertFalse(MediaCodecHdrControl.directPassesHdr10Plus(renderer));
            assertEquals("HDR", HdrFormatPolicy.overlayWord(renderer.announcedHdrFormat, renderer.dolbyVisionActive,
                    MediaCodecHdrControl.directPassesHdr10Plus(renderer)));

            // First frame with HDR10+ SEI forwards PARAMETER_KEY_HDR10_PLUS_INFO and activates "HDR10+" label.
            byte[] auA = hevcAuWithHdr10Plus(HDR10_PLUS_T35_A);
            MediaCodecHdrControl.noteDirectHdr10Plus(renderer, null, auA, auA.length);
            assertEquals(1, FakeCodec.parameters.size());
            assertArrayEquals(HDR10_PLUS_T35_A,
                    FakeCodec.parameters.get(0).getByteArray(MediaCodec.PARAMETER_KEY_HDR10_PLUS_INFO));
            assertTrue(MediaCodecHdrControl.directPassesHdr10Plus(renderer));
            assertEquals("HDR10+", HdrFormatPolicy.overlayWord(renderer.announcedHdrFormat, renderer.dolbyVisionActive,
                    MediaCodecHdrControl.directPassesHdr10Plus(renderer)));

            // Identical metadata on the next frame skips redundant setParameters calls.
            MediaCodecHdrControl.noteDirectHdr10Plus(renderer, null, auA, auA.length);
            assertEquals(1, FakeCodec.parameters.size());

            // Changed metadata forwards the new T.35 payload.
            byte[] auB = hevcAuWithHdr10Plus(HDR10_PLUS_T35_B);
            MediaCodecHdrControl.noteDirectHdr10Plus(renderer, null, auB, auB.length);
            assertEquals(2, FakeCodec.parameters.size());
            assertArrayEquals(HDR10_PLUS_T35_B,
                    FakeCodec.parameters.get(1).getByteArray(MediaCodec.PARAMETER_KEY_HDR10_PLUS_INFO));

            // The PC stops measuring: frames without metadata are static HDR10.
            byte[] slice = java.util.Arrays.copyOfRange(auB, auB.length - 6, auB.length);
            MediaCodecHdrControl.noteDirectHdr10Plus(renderer, null, slice, slice.length);
            assertEquals(2, FakeCodec.parameters.size());
            assertFalse(MediaCodecHdrControl.directPassesHdr10Plus(renderer));
        }
    }

    @Test
    public void refusedRuntimeHdr10PlusParameterDoesNotCrashAndOutputFormatConfirmsHdr10Plus() {
        try (ActivityController<Activity> activity = Robolectric.buildActivity(Activity.class).create()) {
            setDisplayHdrTypes(activity.get(),
                    Display.HdrCapabilities.HDR_TYPE_HDR10, Display.HdrCapabilities.HDR_TYPE_HDR10_PLUS);
            MediaCodecDecoderRenderer renderer = createRenderer(activity.get(), HdrFormatChoice.AUTO);
            ReflectionHelpers.setField(renderer, "videoFormat", MoonBridge.VIDEO_FORMAT_AV1_MAIN10);
            ReflectionHelpers.setField(renderer, "initialWidth", 2388);
            ReflectionHelpers.setField(renderer, "initialHeight", 1080);
            ReflectionHelpers.setField(renderer, "refreshRate", 120);
            ReflectionHelpers.setField(renderer, "currentHdrMode", Boolean.TRUE);
            assertEquals(0, renderer.initializeDecoder(false));
            assertEquals(CodecProfileLevel.AV1ProfileMain10HDR10Plus,
                    FakeCodec.configuredFormats.get(0).getInteger(MediaFormat.KEY_PROFILE));

            FakeCodec.refuseParameters = new UnsupportedOperationException("not supported");
            byte[] tuA = av1TuWithHdr10Plus(HDR10_PLUS_T35_A);
            MediaCodecHdrControl.noteDirectHdr10Plus(renderer, null, tuA, tuA.length);
            assertTrue(renderer.directHdr10PlusParamRefused);
            assertFalse(renderer.directHdr10PlusParamApplied);
            assertTrue(FakeCodec.parameters.isEmpty());
            // In-band HDR10+ decoder profile still reports HDR10+ active once metadata is seen in stream.
            assertTrue(MediaCodecHdrControl.directPassesHdr10Plus(renderer));

            // Subsequent metadata changes do not retry refused setParameters.
            FakeCodec.refuseParameters = null;
            byte[] tuB = av1TuWithHdr10Plus(HDR10_PLUS_T35_B);
            MediaCodecHdrControl.noteDirectHdr10Plus(renderer, null, tuB, tuB.length);
            assertTrue(FakeCodec.parameters.isEmpty());

            // Output format carrying KEY_HDR10_PLUS_INFO independently confirms direct HDR10+.
            renderer.directHdr10PlusProfileSupported = false;
            renderer.directHdr10PlusNoted = null;
            assertFalse(MediaCodecHdrControl.directPassesHdr10Plus(renderer));
            MediaFormat output = MediaFormat.createVideoFormat("video/raw", 2388, 1080);
            output.setByteBuffer(MediaFormat.KEY_HDR10_PLUS_INFO, ByteBuffer.wrap(HDR10_PLUS_T35_A));
            renderer.framePresenter.onOutputFormatChanged(output);
            assertTrue(renderer.directHdr10PlusOutputConfirmed);
            assertTrue(MediaCodecHdrControl.directPassesHdr10Plus(renderer));
            assertEquals("hdr10+ direct (refused/out)", MediaCodecOverlayReport.describeDirectHdr10Plus(renderer));
            checkReturnToStaticHdr(renderer, tuA, 3);
            byte[] present = renderer.directHdr10PlusNoted;
            MediaCodecHdrControl.noteDirectHdr10Plus(renderer, null, tuB, tuB.length);
            assertSame("in-band delivery needs no payload copy", present, renderer.directHdr10PlusNoted);
            assertEquals(0, FakeCodec.parameters.size());
        }
    }

    private static void checkReturnToStaticHdr(MediaCodecDecoderRenderer renderer, byte[] dynamic, int sliceSize) {
        byte[] plain = java.util.Arrays.copyOfRange(dynamic, dynamic.length - sliceSize, dynamic.length);
        // Some decoders never send another format change.
        MediaCodecHdrControl.noteDirectHdr10Plus(renderer, null, plain, plain.length);
        assertFalse(MediaCodecHdrControl.directPassesHdr10Plus(renderer));
        assertNull(MediaCodecOverlayReport.describeDirectHdr10Plus(renderer));
        renderer.framePresenter.onOutputFormatChanged(MediaFormat.createVideoFormat("video/raw", 2388, 1080));
        assertFalse(MediaCodecHdrControl.directPassesHdr10Plus(renderer));
        MediaCodecHdrControl.noteDirectHdr10Plus(renderer, ByteBuffer.wrap(dynamic), null, dynamic.length);
        assertTrue(MediaCodecHdrControl.directPassesHdr10Plus(renderer));
        renderer.framePresenter.onOutputFormatChanged(outputWith(2388, new byte[0]));
        assertFalse(MediaCodecHdrControl.directPassesHdr10Plus(renderer));
        MediaCodecHdrControl.noteDirectHdr10Plus(renderer, null, dynamic, dynamic.length);
        assertTrue(MediaCodecHdrControl.directPassesHdr10Plus(renderer));
    }

    @Test
    public void aFormatThatBringsOnlyThePicturesHdr10PlusDataIsNotLookedAtAgain() {
        // A TCL TV's decoder announced a new format for almost every picture of an HDR stream.
        try (ActivityController<Activity> activity = Robolectric.buildActivity(Activity.class).create()) {
            setDisplayHdrTypes(activity.get(), Display.HdrCapabilities.HDR_TYPE_HDR10_PLUS);
            MediaCodecDecoderRenderer renderer = createRenderer(activity.get(), HdrFormatChoice.AUTO);
            List<String> sizes = new ArrayList<>();
            renderer.setStreamSizeListener(new MediaCodecDecoderRenderer.StreamSizeListener() {
                @Override public void onStreamSizeChanged(int width, int height) { }
                @Override public void onDecodedSize(int decodedWidth, int decodedHeight, int shownWidth, int shownHeight) {
                    sizes.add(decodedWidth + "x" + decodedHeight);
                }
            });
            MediaFormat first = outputWith(1920, HDR10_PLUS_T35_A), second = outputWith(1920, HDR10_PLUS_T35_B);
            renderer.framePresenter.onOutputFormatChanged(first);
            renderer.framePresenter.onOutputFormatChanged(second);
            assertEquals(1, sizes.size());
            assertSame("the overlay reads the newest", second, renderer.outputFormat);

            MediaFormat wider = outputWith(2560, HDR10_PLUS_T35_B);
            renderer.framePresenter.onOutputFormatChanged(wider);
            assertEquals(2, sizes.size());
            MediaFormat otherColors = outputWith(2560, HDR10_PLUS_T35_B);
            otherColors.setInteger(MediaFormat.KEY_COLOR_TRANSFER, MediaFormat.COLOR_TRANSFER_SDR_VIDEO);
            renderer.framePresenter.onOutputFormatChanged(otherColors);
            assertEquals(3, sizes.size());
            // Without HDR10+ data every announcement counts, as before.
            renderer.framePresenter.onOutputFormatChanged(MediaFormat.createVideoFormat("video/raw", 2560, 1080));
            renderer.framePresenter.onOutputFormatChanged(MediaFormat.createVideoFormat("video/raw", 2560, 1080));
            assertEquals(5, sizes.size());
        }
    }

    private static MediaFormat outputWith(int width, byte[] hdr10Plus) {
        MediaFormat format = MediaFormat.createVideoFormat("video/raw", width, 1080);
        format.setInteger(MediaFormat.KEY_COLOR_TRANSFER, MediaFormat.COLOR_TRANSFER_ST2084);
        format.setByteBuffer(MediaFormat.KEY_HDR_STATIC_INFO, ByteBuffer.allocate(25));
        format.setByteBuffer(MediaFormat.KEY_HDR10_PLUS_INFO, ByteBuffer.wrap(hdr10Plus));
        return format;
    }

    @Test
    public void recentStreamDiagnosticsDescribeDirectHdr10PlusVsStandardHdr10() {
        try (ActivityController<Activity> activity = Robolectric.buildActivity(Activity.class).create()) {
            setDisplayHdrTypes(activity.get(),
                    Display.HdrCapabilities.HDR_TYPE_HDR10, Display.HdrCapabilities.HDR_TYPE_HDR10_PLUS);
            MediaCodecDecoderRenderer renderer = createRenderer(activity.get(), HdrFormatChoice.AUTO);
            ReflectionHelpers.setField(renderer, "videoFormat", MoonBridge.VIDEO_FORMAT_H265_MAIN10);
            ReflectionHelpers.setField(renderer, "initialWidth", 2388);
            ReflectionHelpers.setField(renderer, "initialHeight", 1080);
            ReflectionHelpers.setField(renderer, "refreshRate", 120);
            ReflectionHelpers.setField(renderer, "currentHdrMode", Boolean.TRUE);
            assertEquals(0, renderer.initializeDecoder(false));

            // Standard HDR10 stream (no ST 2094-40 metadata): diagnostics stay clean (null).
            assertNull(MediaCodecOverlayReport.describeDirectHdr10Plus(renderer));

            // Direct HDR10+ SEI applied via PARAMETER_KEY_HDR10_PLUS_INFO + profile + output confirmation.
            byte[] auA = hevcAuWithHdr10Plus(HDR10_PLUS_T35_A);
            MediaCodecHdrControl.noteDirectHdr10Plus(renderer, null, auA, auA.length);
            assertEquals("hdr10+ direct (sei/param/profile)", MediaCodecOverlayReport.describeDirectHdr10Plus(renderer));

            MediaFormat output = MediaFormat.createVideoFormat("video/raw", 2388, 1080);
            output.setByteBuffer(MediaFormat.KEY_HDR10_PLUS_INFO, ByteBuffer.wrap(HDR10_PLUS_T35_A));
            renderer.framePresenter.onOutputFormatChanged(output);
            assertEquals("hdr10+ direct (sei/param/profile/out)", MediaCodecOverlayReport.describeDirectHdr10Plus(renderer));
            checkReturnToStaticHdr(renderer, auA, 6);
            assertEquals(2, FakeCodec.parameters.size());
        }
    }

    @Test
    public void packedFullChromaAsksForHdr10PlusOnlyWhereItCanBeShown() {
        try (ActivityController<Activity> activity = Robolectric.buildActivity(Activity.class).create()) {
            setDisplayHdrTypes(activity.get(),
                    Display.HdrCapabilities.HDR_TYPE_HDR10, Display.HdrCapabilities.HDR_TYPE_HDR10_PLUS);
            MediaCodecDecoderRenderer renderer = createRenderer(activity.get(), HdrFormatChoice.AUTO);
            assertEquals(0, renderer.hdrFormatRequest(0));
            renderer.setPacked444(true);
            assertEquals(HdrFormatPolicy.PACKED_HDR10_PLUS, renderer.hdrFormatRequest(0));
            assertEquals(HdrFormatPolicy.PQ | HdrFormatPolicy.PACKED_HDR10_PLUS,
                    renderer.hdrFormatRequest(HdrFormatPolicy.PQ));
            // 10-bit SDR has no HDR metadata.
            renderer.setSdr10Requested(true);
            assertEquals(0, renderer.hdrFormatRequest(0));

            MediaCodecDecoderRenderer hdr10Only = createRenderer(activity.get(), HdrFormatChoice.HDR10);
            hdr10Only.setPacked444(true);
            assertEquals(0, hdr10Only.hdrFormatRequest(0));

            setDisplayHdrTypes(activity.get(), Display.HdrCapabilities.HDR_TYPE_HDR10);
            MediaCodecDecoderRenderer plainScreen = createRenderer(activity.get(), HdrFormatChoice.AUTO);
            plainScreen.setPacked444(true);
            assertEquals(0, plainScreen.hdrFormatRequest(0));

            // The engine's answer is a flag beside the format, never part of it.
            renderer.setAnnouncedHdrFormat(HdrFormatPolicy.PQ | HdrFormatPolicy.PACKED_HDR10_PLUS);
            assertEquals(HdrFormatPolicy.PQ, renderer.getAnnouncedHdrFormat());
            assertTrue(renderer.packedHdr10Plus);
            renderer.setAnnouncedHdrFormat(0);
            assertFalse(renderer.packedHdr10Plus);
        }
    }

    @Test
    public void aPcThatStopsMeasuringLeavesNoOldVulkanSceneBehind() {
        try (ActivityController<Activity> activity = Robolectric.buildActivity(Activity.class).create()) {
            MediaCodecDecoderRenderer renderer = createRenderer(activity.get(), HdrFormatChoice.AUTO);
            ReflectionHelpers.setField(renderer, "videoFormat", MoonBridge.VIDEO_FORMAT_H265_MAIN10);
            List<byte[]> noted = new ArrayList<>();
            VulkanRendererBridge vulkan = new VulkanRendererBridge(0L) {
                @Override public void noteHdr10Plus(long hostPtsUs, byte[] t35) {
                    noted.add(t35);
                }
            };
            byte[] au = hevcAuWithHdr10Plus(HDR10_PLUS_T35_A);
            renderer.vulkanHelper.noteVulkanHdr10Plus(vulkan, 1000, null, au, au.length);
            assertEquals(1, noted.size());
            assertArrayEquals(HDR10_PLUS_T35_A, noted.get(0));

            byte[] slice = java.util.Arrays.copyOfRange(au, au.length - 6, au.length);
            renderer.vulkanHelper.noteVulkanHdr10Plus(vulkan, 2000, null, slice, slice.length);
            assertEquals(2, noted.size());
            assertNull(noted.get(1));
            renderer.vulkanHelper.noteVulkanHdr10Plus(vulkan, 3000, null, slice, slice.length);
            assertEquals("no repeated clear", 2, noted.size());
        }
    }

    @Test
    public void aPackedFramesHdr10PlusIsTakenFromItsDecoder() {
        try (ActivityController<Activity> activity = Robolectric.buildActivity(Activity.class).create()) {
            MediaCodecDecoderRenderer renderer = createRenderer(activity.get(), HdrFormatChoice.AUTO);
            ReflectionHelpers.setField(renderer, "videoFormat", MoonBridge.VIDEO_FORMAT_H265_MAIN10);
            byte[] au = hevcAuWithHdr10Plus(HDR10_PLUS_T35_A);
            int[] unit = renderer.vulkanHelper.takePackedHdr10Plus(1000, null, au, au.length);
            assertEquals(0, unit[0]);
            assertEquals("the slice is all that is left", 6, HdrBitstream.putLength(au.length, unit));
            byte[] slice = java.util.Arrays.copyOfRange(au, au.length - 6, au.length);
            assertNull(renderer.vulkanHelper.takePackedHdr10Plus(2000, null, slice, slice.length));

            ReflectionHelpers.setField(renderer, "videoFormat", MoonBridge.VIDEO_FORMAT_AV1_MAIN10);
            byte[] tu = av1TuWithHdr10Plus(HDR10_PLUS_T35_B);
            assertNotNull(renderer.vulkanHelper.takePackedHdr10Plus(3000, null, tu, tu.length));
        }
    }
}

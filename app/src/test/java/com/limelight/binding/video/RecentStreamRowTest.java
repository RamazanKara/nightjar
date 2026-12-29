package com.limelight.binding.video;

import android.app.Activity;
import android.app.Application;
import android.graphics.SurfaceTexture;
import android.media.MediaCodecInfo;
import android.media.MediaFormat;
import android.opengl.EGL14;
import android.os.Handler;
import android.os.HandlerThread;
import android.view.Display;
import android.view.Surface;

import com.limelight.nvstream.jni.MoonBridge;
import com.limelight.preferences.HdrFormatChoice;
import com.limelight.preferences.PreferenceConfiguration;
import com.limelight.utils.RecentStreams;
import com.limelight.utils.WiredLink;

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
import org.robolectric.shadows.ShadowBuild;
import org.robolectric.shadows.ShadowSystemClock;
import org.robolectric.util.ReflectionHelpers;
import org.robolectric.util.ReflectionHelpers.ClassParameter;

import java.time.Duration;

import static org.junit.Assert.assertEquals;
import static org.junit.Assert.assertFalse;
import static org.junit.Assert.assertNull;
import static org.junit.Assert.assertSame;
import static org.junit.Assert.assertTrue;

/** A finished stream leaves one row in the report, with what the renderer saw and no address. */
@RunWith(RobolectricTestRunner.class)
@Config(sdk = 34, application = Application.class,
        shadows = {KeyframeSafetyNetWiringTest.QueueingCodec.class, RecentStreamRowTest.BufferBridge.class},
        instrumentedPackages = "com.limelight.nvstream.jni")
public class RecentStreamRowTest {
    /** No native library, and what the engine says about the video socket. */
    @Implements(value = MoonBridge.class, isInAndroidSdk = false)
    public static class BufferBridge {
        static long info = -1;

        @Implementation protected static void __staticInitializer__() { }
        @Implementation protected static long getVideoReceiveBufferInfo() {
            return info;
        }
        @Implementation protected static long getDecoderDrops() {
            return 0;
        }
    }

    /** Vulkan's renderer with HDR10+ on the screen; stopped, it answers nothing any more. */
    @Implements(value = VulkanRendererBridge.class, isInAndroidSdk = false)
    public static class StoppingVulkan {
        private boolean stopped;

        @Implementation protected int getHdr10PlusState() {
            return stopped ? VulkanRendererBridge.HDR10_PLUS_NONE : VulkanRendererBridge.HDR10_PLUS_PASSED;
        }
        @Implementation protected boolean stop() {
            stopped = true;
            return true;
        }
        @Implementation protected String getDiagnosticsText() {
            return null;
        }
        @Implementation protected int takePresentedFrames() {
            return 0;
        }
    }

    /** Vulkan's renderer itself, but for what only its native side can say. */
    @Implements(value = VulkanRendererBridge.class, isInAndroidSdk = false)
    public static class CountingVulkan {
        @Implementation protected int getHdr10PlusState() { return VulkanRendererBridge.HDR10_PLUS_NONE; }
        @Implementation protected String getDiagnosticsText() { return "Vulkan output test"; }
    }

    /** Its native side, which still shows a picture, drops some and misses an image while it stops. */
    private static final class CountingOps implements VulkanRendererBridge.NativeOps {
        private int presented = 89;
        private long[] counts = {3, 2, 1, 0, 1};

        @Override public void stop(long handle) {
            presented++;
            for (int i = 0; i < 4; i++) counts[i]++;
        }
        @Override public int takePresentedFrames(long handle) {
            int taken = presented;
            presented = 0;
            return taken;
        }
        @Override public boolean takeDrawCounts(long handle, long[] out) {
            System.arraycopy(counts, 0, out, 0, counts.length);
            counts = new long[] {0, 0, 0, 0, 1};
            return true;
        }
        @Override public void loadLibrary() { }
        @Override public boolean probe(String hooksDir, String driverDir, String driverName) { return true; }
        @Override public boolean probedHdrColorSpaces() { return false; }
        @Override public String lastError() { return ""; }
        @Override public long create(Surface output, int streamWidth, int streamHeight, int streamFps, int framePacing,
                                     int jitterBuffer, int ditherMode, int colorspace, boolean fullRange, boolean tenBit,
                                     boolean hlg, float displayRefreshHz, String codec, String decoderName,
                                     String traceDirectory, boolean frontBuffer, long frameWarpApi, long frameGenApi,
                                     String customHooksDir, String customDriverDir, String customDriverName) {
            return 1;
        }
        @Override public Surface getDecoderSurface(long handle) { return null; }
        @Override public void destroy(long handle) { }
    }

    private ActivityController<Activity> activity;
    private SurfaceTexture texture;
    private Surface surface;
    private MediaCodecDecoderRenderer renderer;
    private int frame;

    @Before
    public void setUp() {
        ReflectionHelpers.setStaticField(MediaCodecHelper.class, "initialized", true);
        // Another test may have left its decoder's vendor parameters here, and these rows name the keys they allow.
        java.util.Map<String, java.util.List<String>> parameters =
                ReflectionHelpers.getStaticField(MediaCodecHelper.class, "vendorParameterCache");
        parameters.clear();
        RecentStreams.clear();
        BufferBridge.info = -1;
        VulkanRendererBridge.nativeOps = VulkanRendererBridge.DEFAULT_NATIVE_OPS;
        activity = Robolectric.buildActivity(Activity.class).create();
        texture = new SurfaceTexture(0);
        surface = new Surface(texture);
    }

    @After
    public void tearDown() {
        VulkanRendererBridge.nativeOps = VulkanRendererBridge.DEFAULT_NATIVE_OPS;
        surface.release();
        texture.release();
        activity.close();
    }

    private void stream(String model, String decoder, int bytes) {
        ShadowBuild.setModel(model);
        PreferenceConfiguration prefs = new PreferenceConfiguration();
        prefs.videoFormat = PreferenceConfiguration.FormatOption.FORCE_HEVC;
        renderer = new MediaCodecDecoderRenderer(activity.get(), prefs, null, 0, false, false, "", null);
        ReflectionHelpers.setField(renderer, "renderTarget", surface);
        ReflectionHelpers.setField(renderer, "videoFormat", MoonBridge.VIDEO_FORMAT_H265);
        ReflectionHelpers.setField(renderer, "initialWidth", 3840);
        ReflectionHelpers.setField(renderer, "initialHeight", 2160);
        ReflectionHelpers.setField(renderer, "refreshRate", 60);
        ReflectionHelpers.setField(renderer, "streamStartMs", 0L);
        ReflectionHelpers.setField(renderer, "streamStartUptimeMs", android.os.SystemClock.uptimeMillis());
        configure(decoder, true);
        submit(bytes, MoonBridge.FRAME_TYPE_IDR);
        submit(64, MoonBridge.FRAME_TYPE_PFRAME);
        submit(bytes / 2, MoonBridge.FRAME_TYPE_IDR);
        ShadowSystemClock.advanceBy(Duration.ofMillis(97_000));
    }

    private void configure(String decoder, boolean lowLatencyFlag) {
        MediaFormat format = MediaFormat.createVideoFormat("video/hevc", 3840, 2160);
        if (lowLatencyFlag) format.setInteger(MediaFormat.KEY_LOW_LATENCY, 1);
        ReflectionHelpers.callInstanceMethod(renderer, "tryConfigureDecoder",
                ClassParameter.from(MediaCodecInfo.class, MediaCodecInfoBuilder.newBuilder().setName(decoder).build()),
                ClassParameter.from(MediaFormat.class, format),
                ClassParameter.from(boolean.class, true));
    }

    private void submit(int bytes, int frameType) {
        frame++;
        renderer.submitDecodeUnit(new byte[bytes], bytes, MoonBridge.BUFFER_TYPE_PICDATA, frame, frameType, (char) 0,
                frame * 16_000L, frame * 16_000L, frame * 16_000_000L, frame * 16_000L);
    }

    @Test
    public void theRowSaysWhatTheStreamWas() {
        RecentStreams.noteLink(new WiredLink.Hints(1000, false));
        stream("AFTNE4E43F", "c2.mtk.hevc.decoder", 512);
        renderer.cleanup();
        String section = RecentStreams.section();
        for (String part : new String[] {"1970-01-01T00:00:00Z 97 s", "c2.mtk.hevc.decoder video/hevc", "3840x2160 60 fps",
                "HDR off", "engine Rust", "low latency on", "vendor on", "RFI off", "keyframe net on",
                "frames in 3 ", "keyframes 2, largest 512 B", "climbs 0, settled 0, repairs climb 0 end 0 quiet 0 limit 0",
                "gap frames 0", "held 0 frames 0 ms", "input waits 0", "input buffer 4096 B", "receive buffer unknown",
                "hottest normal, thermal protection off", "link wired 1000 Mbps"}) {
            assertTrue(part + " in " + section, section.contains(part));
        }
        assertFalse("SDR row omits HDR display diagnostics", section.contains(" | display hdr "));
        assertFalse("SDR row omits HDR metadata state", section.contains(" | hdr meta "));
    }

    @Test
    public void hdrRowIncludesDisplayHdrSnapshotAndMetadataStateWithinWrapBudget() {
        stream("AFTNE4E43F", "c2.mtk.hevc.decoder", 512);
        screen(Display.HdrCapabilities.HDR_TYPE_HDR10, Display.HdrCapabilities.HDR_TYPE_HDR10_PLUS);
        renderer.prefs.enableHdr = true;
        renderer.videoFormat = MoonBridge.VIDEO_FORMAT_H265_MAIN10;
        renderer.currentHdrMode = true;
        renderer.hdrStaticMetadataState.set(HdrDisplayDiagnostics.StaticMetadataState.PARAM_SEEN);
        renderer.sampleHdrDisplay(renderer.outputDisplay, activity.get().getWindow());
        renderer.cleanup();
        String section = RecentStreams.section();
        assertTrue(section, section.contains(" | display hdr HDR10/HDR10+ nits 1000/500/0.05"));
        assertTrue(section, section.contains("window default brightness system"));
        assertTrue(section, section.contains(" | hdr meta parameter sent (seen in decoder output)"));
        for (String part : section.split(" \\| ")) {
            assertTrue("part exceeds 250-char budget (" + part.length() + "): " + part, part.length() < 250);
        }
    }

    /** What a row written now says after "picture". */
    private String picture() {
        RecentStreams.clear();
        renderer.streamStartMs = 0;
        MediaCodecOverlayReport.addRecentStreamRow(renderer);
        String section = RecentStreams.section();
        int start = section.indexOf(" | picture ");
        assertTrue(section, start >= 0);
        start += " | picture ".length();
        return section.substring(start, section.indexOf(" | ", start));
    }

    private void screen(int... hdrTypes) {
        Display display = renderer.outputDisplay;
        Shadows.shadowOf(display).setDisplayHdrCapabilities(display.getDisplayId(), 1000, 500, 0.05f, hdrTypes);
    }

    /** A packed 4:4:4 stream with HDR10+ on both sides, whose presenter hands over with {@code hdr10Plus}. */
    private void packedStream(PackedHdr10Plus hdr10Plus) throws Exception {
        stream("AFTNE4E43F", "c2.mtk.hevc.decoder", 512);
        screen(Display.HdrCapabilities.HDR_TYPE_HDR10, Display.HdrCapabilities.HDR_TYPE_HDR10_PLUS);
        renderer.videoFormat = MoonBridge.VIDEO_FORMAT_H265_MAIN10;
        renderer.packing = new Packed444(1, 3200, 2880, 2, 0);
        renderer.packedHdr10Plus = true;
        renderer.currentHdrMode = true;
        renderer.upscaler = presenter(hdr10Plus);
    }

    private static PackedHdr10Plus handOver() {
        return new PackedHdr10Plus(new PackedHdr10Plus.Window() {
            @Override public int set(byte[] t35) { return 0; }
            @Override public void close() { }
        });
    }

    /** The presenter without its GPU surface: the row only asks for its HDR10+ state, and it can be closed. */
    private static GlesUpscaler presenter(PackedHdr10Plus hdr10Plus) throws Exception {
        HandlerThread thread = new HandlerThread("NoGpuPresenter");
        thread.start();
        GlesUpscaler presenter = MediaCodecPhaseReportTest.unconstructed(GlesUpscaler.class);
        ReflectionHelpers.setField(presenter, "hdr10Plus", hdr10Plus);
        ReflectionHelpers.setField(presenter, "thread", thread);
        ReflectionHelpers.setField(presenter, "handler", new Handler(thread.getLooper()));
        ReflectionHelpers.setField(presenter, "display", EGL14.EGL_NO_DISPLAY);
        return presenter;
    }

    private void endPackedStream() {
        renderer.vulkanHelper.closeUpscaler(true);
        renderer.cleanup();
    }

    // nightjar#360: packed 4:4:4 with HDR10+ worked, and the report said "HDR on" and no more.
    @Test
    public void theRowSaysPackedFullChromaAndItsHdrFormatOrWhyItHasLess() throws Exception {
        PackedHdr10Plus handedOver = handOver();
        packedStream(handedOver);
        assertEquals("4:4:4 (packed) 10-bit, HDR10, no HDR10+ in the stream", picture());
        screen(Display.HdrCapabilities.HDR_TYPE_HDR10);
        assertEquals("4:4:4 (packed) 10-bit, HDR10, this screen reports no HDR10+", picture());
        renderer.prefs.hdrFormat = HdrFormatChoice.HDR10;
        assertEquals("4:4:4 (packed) 10-bit, HDR10 (HDR10 only is chosen)", picture());

        renderer.prefs.hdrFormat = HdrFormatChoice.AUTO;
        screen(Display.HdrCapabilities.HDR_TYPE_HDR10, Display.HdrCapabilities.HDR_TYPE_HDR10_PLUS);
        handedOver.note(1000, new byte[] {1});
        handedOver.present(1000, true);
        assertEquals("4:4:4 (packed) 10-bit, HDR10+", picture());

        renderer.videoFormat = MoonBridge.VIDEO_FORMAT_H265;
        renderer.currentHdrMode = false;
        renderer.codecSelector.packedHdrDrop = MediaCodecDecoderRenderer.ISSUE_HOST_NO_TEN_BIT;
        assertEquals("4:4:4 (packed) 8-bit, SDR, HDR off: host doesn't offer 10-bit full chroma", picture());
        endPackedStream();
    }

    // The row is written after the last picture, which often is the PC's desktop without any metadata.
    @Test
    public void theRowNamesTheHdr10PlusAPackedStreamHadBeforeItsLastPictures() throws Exception {
        PackedHdr10Plus handedOver = handOver();
        packedStream(handedOver);
        handedOver.note(1000, new byte[] {1});
        handedOver.present(1000, true);
        handedOver.note(2000, null);
        handedOver.present(2000, true);
        assertEquals(PackedHdr10Plus.State.NONE, handedOver.state());
        assertEquals("4:4:4 (packed) 10-bit, HDR10+", picture());
        endPackedStream();
    }

    @Test
    public void theRowNamesTheHdr10PlusAPackedStreamHadBeforeItsDecoderRestarted() throws Exception {
        PackedHdr10Plus handedOver = handOver();
        packedStream(handedOver);
        handedOver.note(1000, new byte[] {1});
        handedOver.present(1000, true);
        // The restart builds a new presenter (MediaCodecRecovery).
        renderer.vulkanHelper.closeUpscaler(true);
        renderer.upscaler = presenter(handOver());
        assertEquals("4:4:4 (packed) 10-bit, HDR10+", picture());
        endPackedStream();
    }

    /** A 10-bit stream on the direct way, whose decoder takes the PC's HDR10+. */
    private void directHdr10PlusStream() {
        stream("AFTNE4E43F", "c2.mtk.hevc.decoder", 512);
        screen(Display.HdrCapabilities.HDR_TYPE_HDR10, Display.HdrCapabilities.HDR_TYPE_HDR10_PLUS);
        renderer.videoFormat = MoonBridge.VIDEO_FORMAT_H265_MAIN10;
        renderer.currentHdrMode = true;
        renderer.directHdr10Plus = true;
        renderer.directHdr10PlusNoted = new byte[] {1};
        renderer.directHdr10PlusParamApplied = true;
    }

    @Test
    public void theRowNamesTheHdr10PlusAStreamHadBeforeThePcSwitchedHdrOffAndOn() {
        directHdr10PlusStream();
        renderer.setHdrMode(false, null);
        renderer.setHdrMode(true, null);
        assertNull(renderer.directHdr10PlusNoted);
        assertEquals("4:2:0 10-bit, HDR10+", picture());
        // Only of its own stream.
        assertEquals("4:2:0 10-bit, HDR10, no HDR10+ in the stream", picture());
        renderer.cleanup();
    }

    @Test
    public void theRowNamesTheHdr10PlusAStreamHadBeforeItsDecoderRestarted() {
        directHdr10PlusStream();
        configure("c2.mtk.hevc.decoder", true);
        assertNull(renderer.directHdr10PlusNoted);
        assertTrue(renderer.directHdr10Plus);
        assertEquals("4:2:0 10-bit, HDR10+", picture());
        renderer.cleanup();
    }

    /** What the row says of a stream whose PC goes back to SDR before it ends, for example once the game is closed. */
    private String pictureAfterTheSwitchToSdr() {
        renderer.setHdrMode(false, null);
        assertEquals(Boolean.FALSE, renderer.currentHdrMode);
        String picture = picture();
        String section = RecentStreams.section();
        assertTrue(section, section.contains(" 60 fps HDR on"));
        return picture;
    }

    @Test
    public void theRowNamesTheHdrAStreamHadBeforeThePcEndedItInSdr() {
        directHdr10PlusStream();
        renderer.hdrStaticMetadataState.set(HdrDisplayDiagnostics.StaticMetadataState.PARAM_SEEN);
        assertEquals("4:2:0 10-bit, HDR10+, SDR at the end", pictureAfterTheSwitchToSdr());
        assertTrue(RecentStreams.section().contains("hdr meta parameter sent (seen in decoder output), SDR at the end"));
        // Only of its own stream: this one never had HDR.
        assertEquals("4:2:0 10-bit, SDR (the PC reports SDR)", picture());
        assertFalse(RecentStreams.section().contains("hdr meta parameter sent"));
        assertTrue(RecentStreams.section(), RecentStreams.section().contains(" 60 fps HDR off"));

        // The reason why it was not HDR10+ is what a report is read for.
        renderer.setHdrMode(true, null);
        assertEquals("4:2:0 10-bit, HDR10, no HDR10+ in the stream, SDR at the end", pictureAfterTheSwitchToSdr());

        // The switch gives the Dolby Vision decoder up; until then the stream had it.
        renderer.setHdrMode(true, null);
        renderer.announcedHdrFormat = HdrFormatPolicy.DV_81;
        renderer.dolbyVisionActive = true;
        assertEquals("4:2:0 10-bit, Dolby Vision 8.1, SDR at the end", pictureAfterTheSwitchToSdr());
        assertTrue(renderer.dolbyVisionFailed);

        // A second report of SDR takes nothing back, and HDR again at the end is no SDR at the end.
        renderer.announcedHdrFormat = HdrFormatPolicy.HLG;
        renderer.setHdrMode(true, null);
        renderer.setHdrMode(false, null);
        renderer.setHdrMode(false, null);
        assertEquals("4:2:0 10-bit, HLG, SDR at the end", picture());
        renderer.setHdrMode(true, null);
        renderer.setHdrMode(false, null);
        renderer.setHdrMode(true, null);
        assertEquals("4:2:0 10-bit, HLG", picture());
        renderer.cleanup();
    }

    @Test
    public void theRowNamesTheHdrAPackedStreamHadBeforeThePcEndedItInSdr() throws Exception {
        PackedHdr10Plus handedOver = handOver();
        packedStream(handedOver);
        // No GPU surface behind this presenter that could follow the switch.
        ReflectionHelpers.setField(renderer.upscaler, "paused", true);
        handedOver.note(1000, new byte[] {1});
        handedOver.present(1000, true);
        assertEquals("4:4:4 (packed) 10-bit, HDR10+, SDR at the end", pictureAfterTheSwitchToSdr());
        endPackedStream();
    }

    @Test
    public void theRowNamesTheHdrAPyroWaveStreamHadBeforeThePcEndedItInSdr() {
        stream("AFTNE4E43F", "c2.mtk.hevc.decoder", 512);
        renderer.videoFormat = MoonBridge.VIDEO_FORMAT_PYROWAVE_MAIN10_444;
        renderer.currentHdrMode = true;
        assertEquals("4:4:4 10-bit, HDR10, SDR at the end", pictureAfterTheSwitchToSdr());
        renderer.cleanup();
    }

    @Test
    public void theRowSaysWhichHdrFormatAStreamHadAndWhyNotTheOneAskedFor() {
        stream("AFTNE4E43F", "c2.mtk.hevc.decoder", 512);
        screen(Display.HdrCapabilities.HDR_TYPE_HDR10, Display.HdrCapabilities.HDR_TYPE_HDR10_PLUS);
        assertEquals("4:2:0 8-bit, SDR", picture());

        renderer.videoFormat = MoonBridge.VIDEO_FORMAT_H265_MAIN10;
        renderer.currentHdrMode = null;
        assertEquals("4:2:0 10-bit, no HDR report from the PC", picture());
        renderer.currentHdrMode = false;
        assertEquals("4:2:0 10-bit, SDR (the PC reports SDR)", picture());
        renderer.codecSelector.sdr10 = true;
        assertEquals("10-bit SDR is what was asked for", "4:2:0 10-bit, SDR", picture());
        renderer.codecSelector.sdr10 = false;

        renderer.currentHdrMode = true;
        renderer.directHdr10Plus = true;
        assertEquals("4:2:0 10-bit, HDR10, no HDR10+ in the stream", picture());
        // The PC sent it, the decoder did not take it: the row's own HDR10+ part says that.
        renderer.directHdr10PlusNoted = new byte[] {1};
        assertEquals("4:2:0 10-bit, HDR10", picture());
        assertTrue(RecentStreams.section(), RecentStreams.section().contains("| hdr10+ direct inactive (sei)"));
        renderer.directHdr10PlusParamApplied = true;
        assertEquals("4:2:0 10-bit, HDR10+", picture());
        renderer.directHdr10Plus = false;

        renderer.announcedHdrFormat = HdrFormatPolicy.HLG;
        assertEquals("4:2:0 10-bit, HLG", picture());
        renderer.announcedHdrFormat = 0;
        screen(Display.HdrCapabilities.HDR_TYPE_HDR10);
        assertEquals("4:2:0 10-bit, HDR10, this screen reports no HDR10+", picture());
        renderer.prefs.hdrFormat = HdrFormatChoice.HDR10;
        assertEquals("4:2:0 10-bit, HDR10 (HDR10 only is chosen)", picture());
        renderer.cleanup();
    }

    @Test
    @Config(shadows = StoppingVulkan.class)
    public void theRowStillKnowsTheHdr10PlusOfAVulkanRendererThatStopped() {
        stream("AFTNE4E43F", "c2.mtk.hevc.decoder", 512);
        screen(Display.HdrCapabilities.HDR_TYPE_HDR10, Display.HdrCapabilities.HDR_TYPE_HDR10_PLUS);
        renderer.videoFormat = MoonBridge.VIDEO_FORMAT_H265_MAIN10;
        renderer.currentHdrMode = true;
        renderer.vulkanHdr10Plus = true;
        renderer.vulkanRenderer = new VulkanRendererBridge(0);
        renderer.prepareForStop();
        // A second stop asks a renderer that no longer answers.
        renderer.prepareForStop();
        assertEquals("4:2:0 10-bit, HDR10+", picture());
        renderer.vulkanRenderer = null;
        renderer.cleanup();
    }

    @Test
    @Config(shadows = CountingVulkan.class)
    public void theRowSaysWhyVulkanWasChosenAndWhatItNeverShowed() {
        stream("AFTNE4E43F", "c2.mtk.hevc.decoder", 512);
        renderer.numFramesOut = 100;
        VulkanRendererBridge.nativeOps = new CountingOps();
        VulkanRendererBridge vulkan = renderer.vulkanRenderer = new VulkanRendererBridge(1);
        renderer.vulkanHelper.report.chosenBy(VulkanStreamReport.reasons(true, true, false, false, false, false));
        assertEquals("setting + Frame Warp", renderer.vulkanHelper.report.started(true));
        renderer.prepareForStop();
        // A second stop takes what the first one left, and nothing is counted twice.
        renderer.prepareForStop();
        assertFalse(vulkan.takeDrawCounts(new long[VulkanStreamReport.COUNTS]));
        picture();
        String section = RecentStreams.section();
        for (String part : new String[] {" out 100 rendered 90 ",
                " | dropped failed_draw 2, pacer_skip 3, queue_overflow 4, other 1 | ",
                " | Vulkan chosen by setting + Frame Warp, VK_GOOGLE_display_timing active, acquire timeouts 1 | " +
                        "Vulkan output test | "}) {
            assertTrue(part + " in " + section, section.contains(part));
        }
        renderer.vulkanRenderer = null;
        // Only of its own stream.
        picture();
        assertFalse(RecentStreams.section(), RecentStreams.section().contains("Vulkan"));
        renderer.cleanup();
    }

    @Test
    public void vulkansReasonsAndDisplayTimingAreNamed() {
        assertEquals("setting", VulkanStreamReport.reasons(true, false, false, false, false, true));
        assertEquals("motion cover + frame generation + HDR color LUT",
                VulkanStreamReport.reasons(false, false, true, true, true, true));
        assertEquals("color LUT", VulkanStreamReport.reasons(false, false, false, false, true, false));

        VulkanStreamReport report = new VulkanStreamReport();
        report.chosenBy(VulkanStreamReport.FULL_RANGE);
        assertNull("Chosen, but it never ran", report.takeRowPart());
        report.started(false);
        assertEquals("Vulkan chosen by SDR full range fallback, VK_GOOGLE_display_timing unavailable, acquire timeouts 0",
                report.takeRowPart());
        report.started(true);
        assertTrue(report.takeRowPart().contains("VK_GOOGLE_display_timing available, not used"));
    }

    @Test
    public void theRowSaysWhy444WasNotUsed() {
        stream("AFTNE4E43F", "c2.mtk.hevc.decoder", 512);
        renderer.setNative444(false);
        renderer.setWithout444("this device decodes none");
        assertEquals("4:2:0 8-bit (4:4:4 not used: this device decodes none), SDR", picture());
        // Offered to the PC, which chose otherwise.
        renderer.prefs.enableYuv444 = true;
        renderer.setNative444(true);
        renderer.setWithout444(null);
        assertEquals("4:2:0 8-bit (4:4:4 not used: the PC chose 4:2:0), SDR", picture());
        renderer.videoFormat = MoonBridge.VIDEO_FORMAT_H265_REXT8_444;
        assertEquals("4:4:4 8-bit, SDR", picture());
        renderer.cleanup();
    }

    // The two things the first report from that TV has to judge the input hold by.
    @Test
    public void theRowSaysHowLongFramesWereHeldAndWhatTheSystemGranted() {
        stream("AFTNE4E43F", "c2.mtk.hevc.decoder", 512);
        KeyframeSafetyNet.Counts counts = ReflectionHelpers.getField(renderer, "repairCounts");
        counts.heldFrames = 310;
        counts.heldNs = 2_500_000_000L;
        ReflectionHelpers.callInstanceMethod(renderer, "noteVideoReceiveBuffer",
                ClassParameter.from(long.class, (16_384L * 1024 << 32) | 208 * 1024));
        // The session is gone before the row is written: what it said stays.
        ReflectionHelpers.callInstanceMethod(renderer, "noteVideoReceiveBuffer", ClassParameter.from(long.class, -1L));
        renderer.cleanup();
        String section = RecentStreams.section();
        assertTrue(section, section.contains("held 310 frames 2500 ms"));
        assertTrue(section, section.contains("receive buffer granted 208 of 16384 KiB"));
    }

    @Test
    public void theOnceASecondTickAsksTheEngine() {
        stream("AFTNE4E43F", "c2.mtk.hevc.decoder", 512);
        Runnable tick = ReflectionHelpers.getField(renderer, "updateLatencyStats");
        ReflectionHelpers.setField(renderer, "latencyHandler", new android.os.Handler(android.os.Looper.getMainLooper()));
        tick.run();
        BufferBridge.info = (456L * 1024 << 32) | 77 * 1024;
        tick.run();
        BufferBridge.info = -1;
        tick.run();
        // No latency thread of its own to stop.
        ReflectionHelpers.setField(renderer, "latencyHandler", null);
        renderer.cleanup();
        String section = RecentStreams.section();
        assertTrue(section, section.contains("receive buffer granted 77 of 456 KiB"));
    }

    @Test
    public void whatTheSystemGrantedReachesTheReportOnce() {
        stream("AFTNE4E43F", "c2.mtk.hevc.decoder", 512);
        // Sizes of its own: the report's log outlives a test.
        long info = (789L * 1024 << 32) | 123 * 1024;
        for (int i = 0; i < 3; i++) {
            ReflectionHelpers.callInstanceMethod(renderer, "noteVideoReceiveBuffer", ClassParameter.from(long.class, info));
        }
        String log = com.limelight.LimeLog.getRedactedLog();
        String line = "Video receive buffer: the system granted 123 KiB of the 789 KiB asked";
        assertTrue(log, log.contains(line));
        assertEquals(log, log.indexOf(line), log.lastIndexOf(line));
    }

    // nightjar#119: eight judder rows, none saying its pacing or why 2-3% of the frames were not shown.
    @Test
    public void theRowSaysHowFramesWerePacedAndWhyTheyWereDropped() {
        stream("AFTNE4E43F", "c2.mtk.hevc.decoder", 512);
        PreferenceConfiguration prefs = ReflectionHelpers.getField(renderer, "prefs");
        prefs.framePacing = PreferenceConfiguration.FRAME_PACING_BALANCED;
        ReflectionHelpers.setField(renderer, "hostPhaseLock", true);
        ReflectionHelpers.setField(renderer, "balancedOnOutput", 2700L);
        ReflectionHelpers.setField(renderer, "balancedOnVsync", 3L);
        FrameLatencyStats stats = ReflectionHelpers.getField(renderer, "frameLatencyStats");
        stats.onDropReason(101, "catch_up");
        stats.onDropReason(102, "replaced");
        stats.onDropReason(103, "catch_up");
        // Ten out, four shown: three with a reason, three without one.
        ReflectionHelpers.setField(renderer, "numFramesOut", 10);
        VideoStats global = ReflectionHelpers.getField(renderer, "globalVideoStats");
        VideoStats window = ReflectionHelpers.getField(renderer, "activeWindowVideoStats");
        ReflectionHelpers.setField(global, "totalFramesRendered", 0);
        ReflectionHelpers.setField(window, "totalFramesRendered", 4);
        ReflectionHelpers.setField(renderer, "phaseReports", 2650L);
        ReflectionHelpers.setField(renderer, "outputHasArrSupport", true);
        renderer.cleanup();
        String section = RecentStreams.section();
        for (String part : new String[] {"out 10 rendered 4", "| pacing balanced (release passes as outputs came out 2700, " +
                "outputs queued for vsync 3), PC frame times off, client phase reporting on (host steering unconfirmed), report batches 2650, ARR screen on, " +
                "VRR off, vsync ",
                "| dropped catch_up 2, replaced 1, other 3 |"}) {
            assertTrue(part + " in " + section, section.contains(part));
        }
        String log = com.limelight.LimeLog.getRedactedLog();
        assertTrue(log, log.contains("Stream summary: "));
        assertTrue(log, log.contains("client phase reporting on (host steering unconfirmed), report batches 2650"));
        assertTrue(log, log.contains("| dropped catch_up 2, replaced 1, other 3 |"));
    }

    @Test
    public void adaptiveDisplayReleaseTakesPrecedenceOverEarlierReportBatches() {
        stream("AFTNE4E43F", "c2.mtk.hevc.decoder", 512);
        renderer.prefs.phaseLock = true;
        renderer.prefs.vrr = true;
        renderer.outputHasArrSupport = true;
        renderer.hostPhaseLock = true;
        renderer.phaseReports = 42;
        renderer.cleanup();
        String section = RecentStreams.section();
        assertTrue(section, section.contains("client phase reporting off (adaptive screen), report batches 42"));
    }

    @Test
    public void theRowSaysWhenPhaseLockIsOffInSettings() {
        stream("AFTNE4E43F", "c2.mtk.hevc.decoder", 512);
        PreferenceConfiguration prefs = ReflectionHelpers.getField(renderer, "prefs");
        prefs.phaseLock = false;
        ReflectionHelpers.setField(renderer, "hostPhaseLock", false);
        renderer.cleanup();
        String section = RecentStreams.section();
        assertTrue(section, section.contains("client phase reporting off (off in settings), report batches 0"));
    }

    @Test
    public void theRowSaysWhichPicturesNobodySawAndWhatTheScreenDid() {
        stream("AFTNE4E43F", "c2.mtk.hevc.decoder", 512);
        long interval = 8_333_333L, vsync = 5_000_000_000L, lead = 10_000_000L;
        ReflectionHelpers.setField(renderer, "vsyncIntervalNs", interval);
        RefreshSlots.Slot slot = new RefreshSlots.Slot();
        // Three that could make the same refresh, then one after four refreshes without a new one.
        for (long release : new long[] {vsync, vsync + 100_000L, vsync + 200_000L, vsync + 6 * interval}) {
            renderer.refreshSlots.plan(release, vsync, interval, lead, RefreshSlots.WHILE_NEEDED, slot);
        }
        for (int i = 0; i < 3; i++) {
            long output = vsync + i * interval;
            renderer.frameLatencyStats.onDecoderInput(900 + i, 900L + i, output - 3, output - 2, output - 1, (char) 0);
            renderer.frameLatencyStats.onDecoderOutput(i, 900L + i, output);
            renderer.frameLatencyStats.onOutputHandedOff(i, output, output + interval, true);
            renderer.frameLatencyStats.onFrameRendered(900L + i, output + 2 * interval, output + 3 * interval);
        }
        renderer.cleanup();
        String section = RecentStreams.section();
        assertTrue(section, section.contains("| planned for the screen 4: 1 nobody saw (the next one took their refresh), " +
                "0 of them to give a spare refresh back; 1 times no new one was ready, so 4 refreshes showed the one before again |"));
        assertTrue(section, section.contains("| on the screen 3: stood 1 refresh 2, 2 0, 3 or more 0, a refresh or more after their plan 0 |"));
        assertFalse("a word everybody read as harmless", section.contains("shared"));
    }

    @Test
    public void pacingDropsOverlayLineFormatsDropsAndUnseenPictures() {
        assertNull(MediaCodecOverlayReport.formatPacingDropsLine("none", 0));
        assertNull(MediaCodecOverlayReport.formatPacingDropsLine(null, 0));
        assertNull(MediaCodecOverlayReport.formatPacingDropsLine("", 0));
        assertNull(MediaCodecOverlayReport.formatPacingDropsLine("none", -1));
        assertEquals("Discarded before display: catch_up 4",
                MediaCodecOverlayReport.formatPacingDropsLine("catch_up 4", 0));
        assertEquals("Discarded before display: catch_up 4, replaced 1 | never seen 2",
                MediaCodecOverlayReport.formatPacingDropsLine("catch_up 4, replaced 1", 2));
        assertEquals("Never seen: 3, the next one took their refresh",
                MediaCodecOverlayReport.formatPacingDropsLine("none", 3));
        assertEquals("Never seen: 1, the next one took their refresh",
                MediaCodecOverlayReport.formatPacingDropsLine(null, 1));
    }

    @Test
    public void lowestLatencyWithNothingDroppedSaysSo() {
        stream("AFTNE4E43F", "c2.mtk.hevc.decoder", 512);
        ReflectionHelpers.setField(renderer, "numFramesOut", 0);
        renderer.cleanup();
        String section = RecentStreams.section();
        assertTrue(section, section.contains("| pacing low latency, PC frame times off, client phase reporting off (other PC), report batches 0"));
        assertFalse("no Vulkan renderer", section.contains("Vulkan renderer"));
        assertTrue(section, section.contains("| dropped none |"));
    }

    @Test
    public void ultraLowLatencySaysWhatNobodySaw() {
        stream("AFTNE4E43F", "c2.mtk.hevc.decoder", 512);
        renderer.prefs.ultraLowLatency = true;
        for (long ms : new long[] {1_002, 1_018, 1_034, 1_040, 1_068}) {
            renderer.shownAtOnce.onPicture(ms * 1_000_000L, 1_000_000_000L, 16_666_667L, 2_000_000L, 16_666_667L);
        }
        renderer.cleanup();
        String section = RecentStreams.section();
        assertTrue(section, section.contains("| pacing ultra low latency, PC frame times off"));
        assertTrue(section, section.contains("| sent to the screen at once 5: 1 nobody saw (the next one took their refresh); " +
                "1 times no new one was ready, so 1 refreshes showed the one before again |"));
        assertFalse(section, section.contains("planned for the screen"));
    }

    @Test
    public void anotherDecoderShowsItsNetOffAndCleaningUpTwiceAddsOneRow() {
        stream("AFTMM", "c2.mtk.hevc.decoder", 128);
        renderer.cleanup();
        renderer.cleanup();
        String section = RecentStreams.section();
        assertTrue(section, section.contains("keyframe net off"));
        assertFalse("no repairs to tell of", section.contains("climbs"));
        assertTrue(section, section.indexOf("c2.mtk.hevc.decoder") == section.lastIndexOf("c2.mtk.hevc.decoder"));
    }

    @Test
    public void theRowSaysTheModeTheDecoderGotNotTheSwitch() {
        stream("AFTNE4E43F", "c2.mtk.hevc.decoder", 128);
        // The retry after a rejected configure has no flag, with the switch still on.
        configure("c2.mtk.hevc.decoder", false);
        renderer.cleanup();
        String section = RecentStreams.section();
        assertTrue(section, section.contains("low latency off"));
        assertTrue(section, section.contains("keyframe net off"));
    }

    @Test
    public void theCountsLastThroughADecoderRestartAndEndWithTheRow() {
        stream("AFTNE4E43F", "c2.mtk.hevc.decoder", 128);
        KeyframeSafetyNet.Counts counts = ReflectionHelpers.getField(renderer, "repairCounts");
        counts.limitRepairs = 2;
        configure("c2.mtk.hevc.decoder", true);
        assertSame(counts, ReflectionHelpers.getField(renderer, "repairCounts"));
        renderer.cleanup();
        assertTrue(RecentStreams.section(), RecentStreams.section().contains("limit 2"));
        assertNull("the next stream starts over", ReflectionHelpers.getField(renderer, "repairCounts"));
    }

    @Test
    public void theRowSaysTheHottestLevelAndWhetherProtectionWasOn() {
        stream("AFTMM", "c2.mtk.hevc.decoder", 128);
        ReflectionHelpers.setField(renderer, "hottestThermalLevel", ThermalMonitor.HOT);
        ReflectionHelpers.<PreferenceConfiguration>getField(renderer, "prefs").thermalProtection = true;
        renderer.cleanup();
        assertTrue(RecentStreams.section(), RecentStreams.section().contains("hottest hot, thermal protection on"));
        assertEquals(ThermalMonitor.NORMAL, (int) ReflectionHelpers.<Integer>getField(renderer, "hottestThermalLevel"));
    }


    @Test
    public void theRowSaysFullRangeAndTheOutputsColorRange() {
        stream("TB375FC", "c2.mtk.hevc.decoder.lowlatency", 128);
        ReflectionHelpers.<PreferenceConfiguration>getField(renderer, "prefs").fullRange = true;
        MediaFormat output = MediaFormat.createVideoFormat("video/raw", 2944, 1840);
        output.setInteger(MediaFormat.KEY_COLOR_FORMAT, 2130708361);
        output.setInteger(MediaFormat.KEY_COLOR_STANDARD, MediaFormat.COLOR_STANDARD_BT709);
        output.setInteger(MediaFormat.KEY_COLOR_TRANSFER, MediaFormat.COLOR_TRANSFER_SDR_VIDEO);
        output.setInteger(MediaFormat.KEY_COLOR_RANGE, MediaFormat.COLOR_RANGE_LIMITED);
        ReflectionHelpers.setField(renderer, "outputFormat", output);
        renderer.cleanup();
        String section = RecentStreams.section();
        assertTrue(section, section.contains("HDR off full range"));
        assertTrue(section, section.contains("output 2944x1840 color 2130708361 standard 1 transfer 3 range 2"));
    }

    @Test
    public void theRowIncludesHostFrameTimeSummaryAfterStop() {
        stream("AFTNE4E43F", "c2.mtk.hevc.decoder", 512);
        ReflectionHelpers.setField(renderer, "hostFrameTimes", true);
        HostFrameClock clock = new HostFrameClock(new HostFrameClock.Bridge() {
            boolean running;
            @Override public void start(int minIntervalUs, boolean adaptive) { running = true; }
            @Override public void stop() { running = false; }
            @Override public void reset() { }
            @Override public boolean schedule(long hostUs, long readyNs, long[] out) {
                out[0] = readyNs + 5_000_000L;
                out[1] = 5_000;
                out[2] = -1;
                return true;
            }
            @Override public boolean stats(long[] out) {
                if (!running) return false;
                out[0] = 2;
                out[1] = 1;
                out[2] = -1;
                return true;
            }
            @Override public boolean offset(long[] out) { return false; }
            @Override public void probe() { }
            @Override public boolean scheduleOnGrid(long hostUs, long readyNs, long anchorNs, long intervalNs,
                    long leadNs, long slackNs, long[] out) {
                out[0] = readyNs + 2_000_000L;
                out[1] = anchorNs + intervalNs;
                out[2] = 1;
                out[3] = 1;
                out[4] = 2_000;
                out[5] = -1;
                out[6] = 1_500;
                return true;
            }
            @Override public void observe(long hostUs) { }
            @Override public int contentRate() { return 0; }
        }, 60_000);
        clock.start(120, true, false);
        clock.onQueued(1_000, 90_000_000L);
        clock.onQueued(1_001, 90_011_111L);
        clock.presentNs(1_000, 1_000_000_000L);
        clock.presentOnGrid(1_001, 1_011_111_000L, 1_000_000_000L, 8_333_333L, 2_000_000L, 0L,
                new HostFrameClock.GridPlan());
        ReflectionHelpers.setField(renderer, "hostFrameClock", clock);
        renderer.cleanup();
        String section = RecentStreams.section();
        assertTrue(section, section.contains("PC frame times on (avg hold 3.5 ms, late 1/2),"));
    }

    @Test
    public void diagnosticSummaryAndVendorStatusReportRealState() {
        stream("TCL-MT9689", "c2.mtk.hevc.decoder", 512);
        // Healthy SDR limited BT.709 with listener active reports nothing.
        MediaFormat good = MediaFormat.createVideoFormat("video/raw", 3840, 2160);
        good.setInteger(MediaFormat.KEY_COLOR_RANGE, MediaFormat.COLOR_RANGE_LIMITED);
        good.setInteger(MediaFormat.KEY_COLOR_STANDARD, MediaFormat.COLOR_STANDARD_BT709);
        good.setInteger(MediaFormat.KEY_COLOR_TRANSFER, MediaFormat.COLOR_TRANSFER_SDR_VIDEO);
        ReflectionHelpers.setField(renderer, "outputFormat", good);
        ReflectionHelpers.setField(renderer.session, "frameRenderedListenerSet", true);
        assertEquals("", renderer.diagnosticSummary());
        assertEquals("on", MediaCodecOverlayReport.describeVendor(renderer));

        // Vulkan on MediaTek reports vendor off (vulkan), never falsely on, and beats a cached hang.
        ReflectionHelpers.setField(renderer.session, "vendorLowLatencyOffReason", "vulkan");
        ReflectionHelpers.setField(renderer, "fullRangeFallbackAttempted", true);
        ReflectionHelpers.setField(renderer, "fullRangeVulkanPending", true);
        assertEquals("off (vulkan)", MediaCodecOverlayReport.describeVendor(renderer));
        assertFalse(renderer.diagnosticSummary().contains("Vulkan is drawing"));
        assertFalse(renderer.diagnosticSummary().contains("full color range"));

        ReflectionHelpers.setField(renderer.session, "vendorLowLatencyOffReason", "setting");
        assertEquals("off (setting)", MediaCodecOverlayReport.describeVendor(renderer));
        assertTrue(renderer.diagnosticSummary().contains("MediaTek decoder tuning = Off"));
        assertFalse(renderer.diagnosticSummary().contains("debug.nightjar.mtk_preset"));

        ReflectionHelpers.setField(renderer.session, "vendorLowLatencyOffReason", "override");
        assertTrue(renderer.diagnosticSummary().contains("debug.nightjar.mtk_preset"));

        ReflectionHelpers.setField(renderer.session, "vendorLowLatencyOffReason", "hevc_off");
        assertTrue(renderer.diagnosticSummary().contains("HEVC low-latency flags disabled"));

        ReflectionHelpers.setField(renderer.session, "vendorLowLatencyOffReason", "fallback");
        assertTrue(renderer.diagnosticSummary().contains("configure fallback"));

        // Unspecified color-standard (0) and transfer (0) are ignored, not flagged as mismatches.
        ReflectionHelpers.setField(renderer.session, "vendorLowLatencyOffReason", null);
        MediaFormat unspecified = MediaFormat.createVideoFormat("video/raw", 3840, 2160);
        unspecified.setInteger(MediaFormat.KEY_COLOR_STANDARD, 0);
        unspecified.setInteger(MediaFormat.KEY_COLOR_TRANSFER, 0);
        ReflectionHelpers.setField(renderer, "outputFormat", unspecified);
        assertEquals("", renderer.diagnosticSummary());

        // HDR PQ vs HLG transfer mismatch, BT.2020 standard mismatch, and HDR range mismatch are surfaced;
        // Dolby Vision stays separate.
        ReflectionHelpers.setField(renderer, "currentHdrMode", Boolean.TRUE);
        ReflectionHelpers.setField(renderer, "announcedHdrFormat", HdrFormatPolicy.PQ);
        MediaFormat hlgMismatch = MediaFormat.createVideoFormat("video/raw", 3840, 2160);
        hlgMismatch.setInteger(MediaFormat.KEY_COLOR_TRANSFER, MediaFormat.COLOR_TRANSFER_HLG);
        hlgMismatch.setInteger(MediaFormat.KEY_COLOR_STANDARD, MediaFormat.COLOR_STANDARD_BT709);
        hlgMismatch.setInteger(MediaFormat.KEY_COLOR_RANGE, MediaFormat.COLOR_RANGE_FULL);
        ReflectionHelpers.setField(renderer, "outputFormat", hlgMismatch);
        String hdrSummary = renderer.diagnosticSummary();
        assertTrue(hdrSummary, hdrSummary.contains("PQ (ST 2084)"));
        assertTrue(hdrSummary, hdrSummary.contains("HLG"));
        assertTrue(hdrSummary, hdrSummary.contains("HDR stream expects BT.2020"));
        assertTrue(hdrSummary, hdrSummary.contains("requested HDR limited range"));
        ReflectionHelpers.setField(renderer, "dolbyVisionActive", true);
        assertEquals("", renderer.diagnosticSummary());
        ReflectionHelpers.setField(renderer, "dolbyVisionActive", false);
        ReflectionHelpers.setField(renderer, "currentHdrMode", Boolean.FALSE);

        // Output mismatch + dead callback listener are both surfaced.
        ReflectionHelpers.setField(renderer.session, "vendorLowLatencyOffReason", "vulkan");
        MediaFormat mismatch = MediaFormat.createVideoFormat("video/raw", 3840, 2160);
        mismatch.setInteger(MediaFormat.KEY_COLOR_RANGE, MediaFormat.COLOR_RANGE_FULL);
        mismatch.setInteger(MediaFormat.KEY_COLOR_STANDARD, MediaFormat.COLOR_STANDARD_BT601_NTSC);
        mismatch.setInteger(MediaFormat.KEY_COLOR_TRANSFER, MediaFormat.COLOR_TRANSFER_ST2084);
        ReflectionHelpers.setField(renderer, "outputFormat", mismatch);
        ReflectionHelpers.setField(renderer.session, "frameRenderedListenerSet", false);
        String summary = renderer.diagnosticSummary();
        assertTrue(summary, summary.contains("full range"));
        assertTrue(summary, summary.contains("BT.601 NTSC"));
        assertTrue(summary, summary.contains("PQ (ST 2084)"));
        assertTrue(summary, summary.contains("OnFrameRendered"));

        renderer.cleanup();
        assertTrue(RecentStreams.section(), RecentStreams.section().contains("vendor off (vulkan)"));
    }

    @Test
    public void vendorStatusReflectsRealSessionConfigureOutcomes() {
        // Software decoder with no applicable vendor keys succeeds on try 0 as "none", not "fallback".
        stream("TCL-MT9689", "c2.android.hevc.decoder", 512);
        MediaCodecInfo swInfo = MediaCodecInfoBuilder.newBuilder().setName("c2.android.hevc.decoder").build();
        boolean swVendor = renderer.session.prepareVendorLowLatency(swInfo, "video/hevc");
        MediaFormat swFmt = MediaFormat.createVideoFormat("video/hevc", 1920, 1080);
        renderer.session.recordTryKeys(swFmt, swInfo, "video/hevc", 0, swVendor, null);
        renderer.session.onConfigureTrySucceeded(swInfo, "video/hevc", swFmt, 0, false, false);
        assertEquals("off (none)", MediaCodecOverlayReport.describeVendor(renderer));
        assertFalse(renderer.diagnosticSummary().contains("configure fallback"));

        // MediaTek decoder with Settings = Off reports "setting" (not "override" or "fallback").
        renderer.prefs.mtkLowLatencyMode = PreferenceConfiguration.MTK_LOW_LATENCY_OFF;
        MediaCodecInfo mtkInfo = MediaCodecInfoBuilder.newBuilder().setName("c2.mtk.hevc.decoder").build();
        boolean mtkVendor = renderer.session.prepareVendorLowLatency(mtkInfo, "video/hevc");
        MediaFormat mtkOffFmt = MediaFormat.createVideoFormat("video/hevc", 1920, 1080);
        renderer.session.recordTryKeys(mtkOffFmt, mtkInfo, "video/hevc", 0, mtkVendor, null);
        renderer.session.onConfigureTrySucceeded(mtkInfo, "video/hevc", mtkOffFmt, 0, false, false);
        assertEquals("off (setting)", MediaCodecOverlayReport.describeVendor(renderer));
        assertTrue(renderer.diagnosticSummary().contains("MediaTek decoder tuning = Off"));

        // MediaTek decoder that asked for vendor keys on try 0 and succeeded without them on try 3 reports "fallback".
        renderer.prefs.mtkLowLatencyMode = PreferenceConfiguration.MTK_LOW_LATENCY_AUTO;
        boolean mtkVendorOn = renderer.session.prepareVendorLowLatency(mtkInfo, "video/hevc");
        MediaFormat try0 = MediaFormat.createVideoFormat("video/hevc", 1920, 1080);
        MediaCodecSession.lowLatencyOptions(try0, mtkInfo, 0, renderer.prefs, mtkVendorOn);
        java.util.List<String> firstKeys = renderer.session.recordTryKeys(try0, mtkInfo, "video/hevc", 0, mtkVendorOn, null);
        MediaFormat try3 = MediaFormat.createVideoFormat("video/hevc", 1920, 1080);
        MediaCodecSession.lowLatencyOptions(try3, mtkInfo, 3, renderer.prefs, mtkVendorOn);
        renderer.session.recordTryKeys(try3, mtkInfo, "video/hevc", 3, mtkVendorOn, firstKeys);
        renderer.session.onConfigureTrySucceeded(mtkInfo, "video/hevc", try3, 3, false, false);
        assertEquals("off (fallback)", MediaCodecOverlayReport.describeVendor(renderer));
        assertTrue(renderer.diagnosticSummary().contains("configure fallback"));
    }

    @Test
    public void aStreamThatNeverStartedLeavesNoRow() {
        ShadowBuild.setModel("AFTMM");
        PreferenceConfiguration prefs = new PreferenceConfiguration();
        prefs.videoFormat = PreferenceConfiguration.FormatOption.FORCE_HEVC;
        new MediaCodecDecoderRenderer(activity.get(), prefs, null, 0, false, false, "", null).cleanup();
        assertTrue(RecentStreams.section(), RecentStreams.section().contains("None finished"));
        assertFalse(RecentStreams.section().contains("engine"));
    }
}

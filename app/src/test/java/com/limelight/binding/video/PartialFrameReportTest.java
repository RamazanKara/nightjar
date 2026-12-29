package com.limelight.binding.video;

import android.app.Activity;
import android.app.Application;
import android.media.MediaCodec;
import android.media.MediaCodecInfo;
import android.media.MediaCodecInfo.CodecCapabilities;
import android.media.MediaCodecInfo.CodecProfileLevel;
import android.media.MediaFormat;

import com.limelight.LimeLog;
import com.limelight.PcViewLifecycleTest;
import com.limelight.nvstream.jni.MoonBridge;
import com.limelight.preferences.PreferenceConfiguration;
import com.limelight.utils.ProblemReport;
import com.limelight.utils.RedactedLog;

import org.junit.Before;
import org.junit.Test;
import org.junit.runner.RunWith;
import org.robolectric.Robolectric;
import org.robolectric.RobolectricTestRunner;
import org.robolectric.android.controller.ActivityController;
import org.robolectric.annotation.Config;
import org.robolectric.shadows.MediaCodecInfoBuilder;
import org.robolectric.shadows.MediaCodecInfoBuilder.CodecCapabilitiesBuilder;
import org.robolectric.shadows.ShadowMediaCodecList;
import org.robolectric.util.ReflectionHelpers;
import org.robolectric.util.ReflectionHelpers.ClassParameter;

import java.util.ArrayList;
import java.util.List;
import java.util.Map;
import java.util.logging.Handler;
import java.util.logging.LogRecord;
import java.util.logging.Logger;

import static org.junit.Assert.*;

/** The log and the problem report say which decoders would take a picture in parts (FEATURE_PartialFrame). */
@RunWith(RobolectricTestRunner.class)
@Config(sdk = 34, application = Application.class, shadows = PcViewLifecycleTest.NoNativeMoonBridge.class,
        instrumentedPackages = "com.limelight.nvstream.jni")
public class PartialFrameReportTest {
    private static final String LINE = "Decoders that take a picture in parts (partial-frame): " +
            "H.264 no (c2.acme.avc.decoder), HEVC yes (c2.acme.hevc.decoder), AV1 none chosen";

    @Before public void setUp() {
        ReflectionHelpers.setStaticField(MediaCodecHelper.class, "initialized", true);
    }

    private static MediaCodecInfo decoder(String name, String mime, boolean partialFrame) {
        // No vendor parameters listed, so no codec is opened to ask for them.
        Map<String, List<String>> parameters = ReflectionHelpers.getStaticField(MediaCodecHelper.class, "vendorParameterCache");
        parameters.put(name, new ArrayList<>());
        MediaFormat capabilities = MediaFormat.createVideoFormat(mime, 1920, 1080);
        capabilities.setFeatureEnabled(CodecCapabilities.FEATURE_PartialFrame, partialFrame);
        return MediaCodecInfoBuilder.newBuilder().setName(name).setIsHardwareAccelerated(true).setCapabilities(
                CodecCapabilitiesBuilder.newBuilder().setMediaFormat(capabilities)
                        .setProfileLevels(new CodecProfileLevel[0])
                        .setColorFormats(new int[] {CodecCapabilities.COLOR_FormatYUV420Flexible}).build()).build();
    }

    @Test public void theLogAndTheProblemReportNameEachDecoder() throws Exception {
        List<String> log = new ArrayList<>();
        Handler lines = new Handler() {
            @Override public void publish(LogRecord record) { log.add(record.getMessage()); }
            @Override public void flush() {}
            @Override public void close() {}
        };
        Logger logger = Logger.getLogger(LimeLog.class.getName());
        logger.addHandler(lines);
        MediaCodecHelper.forgetCodecList();
        ShadowMediaCodecList.addCodec(decoder("c2.acme.avc.decoder", "video/avc", false));
        ShadowMediaCodecList.addCodec(decoder("c2.acme.hevc.decoder", "video/hevc", true));
        MediaCodec codec = null;
        try (ActivityController<Activity> activity = Robolectric.buildActivity(Activity.class).create()) {
            PreferenceConfiguration prefs = new PreferenceConfiguration();
            prefs.videoFormat = PreferenceConfiguration.FormatOption.FORCE_HEVC;
            MediaCodecDecoderRenderer renderer = new MediaCodecDecoderRenderer(activity.get(), prefs,
                    null, 0, false, false, "", null);
            assertTrue(log.toString(), log.contains(LINE));
            assertEquals("the shared log keeps the line", LINE, ReflectionHelpers.<String>callStaticMethod(
                    RedactedLog.class, "redact", ClassParameter.from(String.class, LINE)));

            renderer.videoFormat = MoonBridge.VIDEO_FORMAT_H265;
            renderer.videoDecoder = codec = MediaCodec.createByCodecName("c2.acme.hevc.decoder");
            renderer.configuredFormat = MediaFormat.createVideoFormat("video/hevc", 1920, 1080);
            renderer.telemetry.updateDecoderDiagnostics();
            java.util.function.Supplier<String> diagnostics =
                    ReflectionHelpers.getStaticField(ProblemReport.class, "decoderDiagnostics");
            renderer.telemetry.inputPressure.copies.incrementAndGet();
            String report = diagnostics.get();
            assertTrue(report, report.contains("handoff copies=1"));
            assertTrue(report, report.contains('\n' + LINE));
            assertFalse("not in the overlay", renderer.telemetry.decoderDiagnostics.contains("partial-frame"));
        } finally {
            if (codec != null) codec.release();
            logger.removeHandler(lines);
            MediaCodecHelper.forgetCodecList();
        }
    }

    @Test public void aDecoderThatFailsToAnswerIsNamedAsUnknown() {
        // Asked for a type it doesn't have, as buggy codecs answer for their own.
        assertEquals("Decoders that take a picture in parts (partial-frame): H.264 unknown " +
                        "(c2.acme.hevc.decoder: IllegalArgumentException), HEVC none chosen, AV1 none chosen",
                MediaCodecCapabilities.describePartialFrames(
                        decoder("c2.acme.hevc.decoder", "video/hevc", true), null, null));
    }
}

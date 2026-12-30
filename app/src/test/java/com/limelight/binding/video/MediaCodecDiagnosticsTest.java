package com.limelight.binding.video;

import android.app.Activity;
import android.app.Application;
import android.hardware.display.DisplayManager;
import android.view.Display;

import com.limelight.preferences.PreferenceConfiguration;

import org.junit.Test;
import org.junit.runner.RunWith;
import org.robolectric.Robolectric;
import org.robolectric.RobolectricTestRunner;
import org.robolectric.android.controller.ActivityController;
import org.robolectric.annotation.Config;
import org.robolectric.shadows.ShadowDisplayManager;
import org.robolectric.util.ReflectionHelpers;
import org.robolectric.util.ReflectionHelpers.ClassParameter;

import java.io.BufferedWriter;
import java.io.File;
import java.io.RandomAccessFile;
import java.nio.charset.StandardCharsets;
import java.nio.file.Files;
import java.util.concurrent.CountDownLatch;
import java.util.concurrent.TimeUnit;

import static org.junit.Assert.*;

@RunWith(RobolectricTestRunner.class)
@Config(sdk = 29, application = Application.class)
public class MediaCodecDiagnosticsTest {
    @Test
    public void phaseTimingFollowsTheActiveDisplayModeAndDiscardsTheOldPhase() {
        try (ActivityController<Activity> activity = Robolectric.buildActivity(Activity.class).create()) {
            ReflectionHelpers.setStaticField(MediaCodecHelper.class, "initialized", true);
            PreferenceConfiguration prefs = new PreferenceConfiguration();
            prefs.upscalingMode = UpscalingPolicy.Mode.OFF;
            prefs.videoFormat = PreferenceConfiguration.FormatOption.AUTO;
            MediaCodecDecoderRenderer renderer = new MediaCodecDecoderRenderer(activity.get(), prefs,
                    null, 0, false, false, "", null);
            Display display = activity.get().getWindowManager().getDefaultDisplay();
            ReflectionHelpers.setField(renderer, "streamDisplay", display);
            int activeMode = display.getMode().getModeId();
            for (int hz : new int[] {120, 60, 90}) {
                Display.Mode mode = ReflectionHelpers.callConstructor(Display.Mode.class,
                        ClassParameter.from(int.class, activeMode), ClassParameter.from(int.class, 1080),
                        ClassParameter.from(int.class, 1920), ClassParameter.from(float.class, (float) hz));
                ShadowDisplayManager.setSupportedModes(display.getDisplayId(), mode);
                ReflectionHelpers.setField(renderer, "vsyncTimeNs", 1000000000L);
                DisplayManager.DisplayListener listener = ReflectionHelpers.getField(renderer, "displayListener");
                listener.onDisplayChanged(display.getDisplayId());
                assertEquals((long) (1000000000.0 / hz),
                        (long) ReflectionHelpers.getField(renderer, "vsyncIntervalNs"));
                assertEquals(0L, (long) ReflectionHelpers.getField(renderer, "vsyncTimeNs"));
            }
        }
    }

    @Test
    public void lastStreamToFinishPublishesOnlyItsOwnRows() throws Exception {
        try (ActivityController<Activity> activity = Robolectric.buildActivity(Activity.class).create()) {
            ReflectionHelpers.setStaticField(MediaCodecHelper.class, "initialized", true);
            MediaCodecDecoderRenderer first = new MediaCodecDecoderRenderer(activity.get(), new PreferenceConfiguration(),
                    null, 0, false, false, "", null);
            MediaCodecDecoderRenderer second = new MediaCodecDecoderRenderer(activity.get(), new PreferenceConfiguration(),
                    null, 0, false, false, "", null);
            File out = new File(activity.get().getFilesDir(), MediaCodecDecoderRenderer.LATENCY_CSV_NAME);
            first.telemetry.recording.open(false);
            first.telemetry.recording.writer.write("first\n");
            second.telemetry.recording.open(false);
            second.telemetry.recording.writer.write("second\n");
            first.telemetry.recording.publish();
            assertEquals(FrameLatencyStats.CSV_HEADER + "first\n", new String(Files.readAllBytes(out.toPath()), StandardCharsets.UTF_8));
            second.telemetry.recording.writer.write("last\n");
            second.telemetry.recording.publish();
            assertEquals(FrameLatencyStats.CSV_HEADER + "second\nlast\n", new String(Files.readAllBytes(out.toPath()), StandardCharsets.UTF_8));
        }
    }

    @Test
    public void endingDoesNotWaitForFlashAndAnImmediateExportSeesTheFinishedRecording() throws Exception {
        try (ActivityController<Activity> activity = Robolectric.buildActivity(Activity.class).create()) {
            ReflectionHelpers.setStaticField(MediaCodecHelper.class, "initialized", true);
            MediaCodecDecoderRenderer renderer = new MediaCodecDecoderRenderer(activity.get(), new PreferenceConfiguration(),
                    null, 0, false, false, "", null);
            CountDownLatch blocked = new CountDownLatch(1);
            CountDownLatch release = new CountDownLatch(1);
            CountDownLatch exported = new CountDownLatch(1);
            LatencyRecording earlier = new LatencyRecording(activity.get());
            earlier.finish(writer -> {
                blocked.countDown();
                try {
                    release.await(10, TimeUnit.SECONDS);
                } catch (InterruptedException stopped) {
                    Thread.currentThread().interrupt();
                }
                return 0;
            });
            try {
                assertTrue(blocked.await(5, TimeUnit.SECONDS));
                renderer.frameLatencyStats.onDecoderInput(1, 123, 1000000, 1500000, 2000000, (char) 0);
                renderer.frameLatencyStats.discard(123, "stream_ended");
                LatencyRecording first = renderer.telemetry.recording;
                renderer.telemetry.finishRecording();
                assertNotSame(first, renderer.telemetry.recording);
                assertFalse(first.recordingFile(".tmp").exists());
                renderer.frameLatencyStats.onDecoderInput(2, 456, 3000000, 3500000, 4000000, (char) 0);
                renderer.frameLatencyStats.discard(456, "next_stream");
                LatencyRecording.afterPublication(exported::countDown);
                assertEquals(1, exported.getCount());
            } finally {
                release.countDown();
            }
            assertTrue(exported.await(5, TimeUnit.SECONDS));
            File out = new File(activity.get().getFilesDir(), MediaCodecDecoderRenderer.LATENCY_CSV_NAME);
            String csv = new String(Files.readAllBytes(out.toPath()), StandardCharsets.UTF_8);
            assertTrue(csv.contains(",stream_ended,"));
            assertFalse(csv.contains("next_stream"));
            assertTrue(renderer.frameLatencyStats.hasCompletedFrames());
        }
    }

    @Test
    public void latencyCaptureRotatesOnlyWhenNewCompletedFramesAreAvailable() throws Exception {
        try (ActivityController<Activity> activity = Robolectric.buildActivity(Activity.class).create()) {
            ReflectionHelpers.setStaticField(MediaCodecHelper.class, "initialized", true);
            PreferenceConfiguration prefs = new PreferenceConfiguration();
            prefs.upscalingMode = UpscalingPolicy.Mode.OFF;
            prefs.videoFormat = PreferenceConfiguration.FormatOption.AUTO;
            MediaCodecDecoderRenderer renderer = new MediaCodecDecoderRenderer(activity.get(), prefs,
                    null, 0, false, false, "", null);
            File capture = renderer.telemetry.recording.recordingFile(".tmp");
            renderer.telemetry.recording.open(false);
            BufferedWriter writer = renderer.telemetry.recording.writer;
            writer.flush();
            try {
                try (RandomAccessFile file = new RandomAccessFile(capture, "rw")) {
                    file.setLength(LatencyRecording.MAX_BYTES);
                }
                // The renderer counts what it writes rather than asking the file system.
                renderer.telemetry.recording.bytes = LatencyRecording.MAX_BYTES;
                renderer.telemetry.flushLatencyCsv();
                assertEquals(LatencyRecording.MAX_BYTES, capture.length());

                FrameLatencyStats stats = ReflectionHelpers.getField(renderer, "frameLatencyStats");
                stats.onDecoderInput(1, 123, 1000000, 1500000, 2000000, (char) 0);
                stats.discard(123, "stream_ended");
                renderer.telemetry.flushLatencyCsv();
                String csv = new String(Files.readAllBytes(capture.toPath()), StandardCharsets.UTF_8);
                assertTrue(csv.startsWith(FrameLatencyStats.CSV_HEADER));
                assertTrue(csv.contains(",stream_ended,"));
                assertTrue(capture.length() < 4096);
            } finally {
                renderer.telemetry.recording.close();
            }
        }
    }

    @Test
    public void hdrRestartsReachProblemReportsAsSuchNotAsCodecFailures() {
        try (ActivityController<Activity> activity = Robolectric.buildActivity(Activity.class).create()) {
            ReflectionHelpers.setStaticField(MediaCodecHelper.class, "initialized", true);
            PreferenceConfiguration prefs = new PreferenceConfiguration();
            prefs.videoFormat = PreferenceConfiguration.FormatOption.AUTO;
            MediaCodecDecoderRenderer renderer = new MediaCodecDecoderRenderer(activity.get(), prefs,
                    null, 0, false, true, "", null);
            ReflectionHelpers.setField(renderer, "videoFormat", com.limelight.nvstream.jni.MoonBridge.VIDEO_FORMAT_H265_MAIN10);
            java.util.concurrent.atomic.AtomicInteger recovery = ReflectionHelpers.getField(renderer, "codecRecoveryType");
            byte[] metadata = new byte[26];
            // The PC's display goes from SDR to HDR during the 10-bit stream; the decoder restarts once
            // for it (metadata alone on a running HDR stream is a parameter instead).
            ReflectionHelpers.setField(renderer, "currentHdrMode", Boolean.FALSE);
            renderer.setHdrMode(true, metadata);
            assertEquals("restart", 2, recovery.get());
            assertTrue(com.limelight.LimeLog.getRedactedLog().contains("Decoder restart requested: HDR metadata"));
            recovery.set(0);
            renderer.setHdrMode(true, metadata);
            assertEquals("The same report again needs no restart", 0, recovery.get());
        }
    }

    @Test
    public void av1FailureReportsFrameStagesInsteadOfPreSpsErrorAndRolloverKeepsPreviousCsv() throws Exception {
        try (ActivityController<Activity> activity = Robolectric.buildActivity(Activity.class).create()) {
            ReflectionHelpers.setStaticField(MediaCodecHelper.class, "initialized", true);
            PreferenceConfiguration prefs = new PreferenceConfiguration();
            MediaCodecDecoderRenderer renderer = new MediaCodecDecoderRenderer(activity.get(), prefs,
                    null, 0, false, true, "", null);
            renderer.videoFormat = com.limelight.nvstream.jni.MoonBridge.VIDEO_FORMAT_AV1_MAIN8;
            renderer.refreshRate = 60;
            renderer.numVpsIn = 0;
            renderer.numSpsIn = 0;
            renderer.numPpsIn = 0;

            String preIFrame = MediaCodecOverlayReport.formatRendererException(renderer, new RuntimeException("boom"), "\n");
            assertTrue(preIFrame.startsWith("PreIFrameErrorFormat:"));

            renderer.numFramesIn = 3;
            String preConfig = MediaCodecOverlayReport.formatRendererException(renderer, new RuntimeException("boom"), "\n");
            assertTrue(preConfig.startsWith("PreOutputConfigErrorFormat:"));

            // a rollover right before stream end with empty .tmp must preserve .prev as the final CSV.
            java.io.File files = activity.get().getFilesDir();
            java.io.File prev = renderer.telemetry.recording.recordingFile(".prev");
            java.io.File out = new java.io.File(files, MediaCodecDecoderRenderer.LATENCY_CSV_NAME);
            prev.delete();
            out.delete();
            renderer.telemetry.recording.open(false);
            java.nio.file.Files.write(prev.toPath(),
                    (FrameLatencyStats.CSV_HEADER + "1,2,3\n").getBytes(java.nio.charset.StandardCharsets.UTF_8));
            renderer.telemetry.recording.bytes = FrameLatencyStats.CSV_HEADER.length();
            renderer.telemetry.recording.publish();
            String finalCsv = new String(java.nio.file.Files.readAllBytes(out.toPath()),
                    java.nio.charset.StandardCharsets.UTF_8);
            assertTrue(finalCsv.contains("1,2,3"));
        }
    }

    @Test
    public void codecRecoveryFlushResetsDisplayQueueConfiguredCacheSoWatchReenables() throws Exception {
        try (ActivityController<Activity> activity = Robolectric.buildActivity(Activity.class).create()) {
            ReflectionHelpers.setStaticField(MediaCodecHelper.class, "initialized", true);
            PreferenceConfiguration prefs = new PreferenceConfiguration();
            prefs.framePacing = PreferenceConfiguration.FRAME_PACING_MIN_LATENCY;
            prefs.vrr = false;
            MediaCodecDecoderRenderer renderer = new MediaCodecDecoderRenderer(activity.get(), prefs,
                    null, 0, false, false, "", null);
            renderer.vsyncIntervalNs = 16_683_000L;
            renderer.streamFrameRateMilliHz = 60_000;
            renderer.session.frameRenderedListenerSet = true;
            renderer.videoDecoder = android.media.MediaCodec.createByCodecName("c2.android.hevc.decoder");
            renderer.videoDecoder.configure(
                    android.media.MediaFormat.createVideoFormat("video/hevc", 1920, 1080),
                    null, null, 0);
            renderer.videoDecoder.start();

            // Prime DisplayQueueWatch: enabled=true, refreshNs=16_683_000L.
            assertFalse(renderer.framePresenter.displayQueueDropDue(100_000_000_000L));
            assertTrue((boolean) ReflectionHelpers.getField(renderer.framePresenter, "displayQueueConfigured"));
            assertTrue((boolean) ReflectionHelpers.getField(renderer.framePresenter, "lastDqConfiguredEnabled"));
            assertEquals(16_683_000L,
                    (long) ReflectionHelpers.getField(renderer.framePresenter, "lastDqConfiguredRefreshNs"));

            // Trigger a codec flush via MediaCodecRecovery: must reset MediaCodecFramePresenter's cache too.
            renderer.codecRecoveryType.set(MediaCodecDecoderRenderer.CR_RECOVERY_TYPE_FLUSH);
            renderer.codecRecoveryThreadQuiescedFlags =
                    MediaCodecDecoderRenderer.CR_FLAG_ALL & ~MediaCodecDecoderRenderer.CR_FLAG_INPUT_THREAD;
            assertTrue(renderer.recovery.doCodecRecoveryIfRequired(MediaCodecDecoderRenderer.CR_FLAG_INPUT_THREAD));
            assertFalse("flush must reset cached enabled flag so watch re-enables",
                    (boolean) ReflectionHelpers.getField(renderer.framePresenter, "lastDqConfiguredEnabled"));
            assertEquals(0L,
                    (long) ReflectionHelpers.getField(renderer.framePresenter, "lastDqConfiguredRefreshNs"));

            // After flush, displayQueueDropDue re-enables DisplayQueueWatch cleanly.
            long renderNs = 200_000_000_000L;
            long refreshNs = 16_683_000L;
            long ms = 1_000_000L;
            assertFalse(renderer.framePresenter.displayQueueDropDue(renderNs));
            assertTrue((boolean) ReflectionHelpers.getField(renderer.framePresenter, "lastDqConfiguredEnabled"));
            assertEquals(refreshNs,
                    (long) ReflectionHelpers.getField(renderer.framePresenter, "lastDqConfiguredRefreshNs"));

            // Verify the watch is actually enabled in native (a steady deep wait triggers a probe drop).
            boolean dropped = false;
            for (int i = 0; i < 60 * 15; i++) {
                renderNs += refreshNs;
                long handoffNs = renderNs - 60 * ms;
                if (renderer.framePresenter.displayQueueDropDue(handoffNs)) {
                    dropped = true;
                    break;
                }
                renderer.framePresenter.displayQueue.onRendered(60 * ms, renderNs);
            }
            assertTrue("DisplayQueueWatch must be active after codec flush recovery", dropped);
            renderer.videoDecoder.release();
        }
    }

    @Test
    public void enablingPerformanceOverlayMidStreamDoesNotReportFalseCsvRowsLost() {
        try (ActivityController<Activity> activity = Robolectric.buildActivity(Activity.class).create()) {
            ReflectionHelpers.setStaticField(MediaCodecHelper.class, "initialized", true);
            PreferenceConfiguration prefs = new PreferenceConfiguration();
            prefs.enablePerfOverlay = false;
            Overlay overlay = new Overlay();
            overlay.debug = true;
            MediaCodecDecoderRenderer renderer = new MediaCodecDecoderRenderer(activity.get(), prefs,
                    null, 0, false, false, "", overlay);
            renderer.telemetry.thermalMonitor = new ThermalMonitor(activity.get());
            renderer.latencyHandler = new android.os.Handler(android.os.Looper.getMainLooper());
            try {
                // Simulate >68 s of streaming at 60 fps (>4096 completed frames) while live CSV is off.
                renderer.frameLatencyStats.setLiveCsvCaptureEnabled(false);
                for (int i = 0; i < 5000; i++) {
                    long base = (i + 1L) * 16_000_000L;
                    renderer.frameLatencyStats.onDecoderInput(i, i, base, base, base + 1_000_000L, (char) 0);
                    renderer.frameLatencyStats.onDecoderOutput(0, i, base + 3_000_000L);
                    renderer.frameLatencyStats.onOutputHandedOff(0, base + 4_000_000L, base + 4_000_000L, false);
                }
                assertEquals("evictions while live CSV is off must not count as backlog loss",
                        0L, renderer.frameLatencyStats.getCsvRowsLost());

                // Also verify that even if pre-enable evictions had accumulated before open, enabling
                // the overlay mid-stream resets csvRowsLost and never shows a bogus backlog warning.
                renderer.frameLatencyStats.setLiveCsvCaptureEnabled(true);
                for (int i = 5000; i < 5200; i++) {
                    long base = (i + 1L) * 16_000_000L;
                    renderer.frameLatencyStats.onDecoderInput(i, i, base, base, base + 1_000_000L, (char) 0);
                    renderer.frameLatencyStats.onDecoderOutput(0, i, base + 3_000_000L);
                    renderer.frameLatencyStats.onOutputHandedOff(0, base + 4_000_000L, base + 4_000_000L, false);
                }
                assertTrue(renderer.frameLatencyStats.getCsvRowsLost() > 0L);

                prefs.enablePerfOverlay = true;
                renderer.telemetry.updateLatencyCsvAndOverlay();
                assertNotNull(renderer.telemetry.recording.writer);
                assertEquals("opening live CSV mid-stream must clear pre-enable ring eviction count",
                        0L, renderer.frameLatencyStats.getCsvRowsLost());
                assertFalse("overlay must not show false CSV backlog warning: " + renderer.telemetry.latencyOverlay,
                        renderer.telemetry.latencyOverlay.contains("backlog"));

                // Genuine backlog overflow AFTER live CSV is active must still be counted.
                for (int i = 5200; i < 10_000; i++) {
                    long base = (i + 1L) * 16_000_000L;
                    renderer.frameLatencyStats.onDecoderInput(i, i, base, base, base + 1_000_000L, (char) 0);
                    renderer.frameLatencyStats.onDecoderOutput(0, i, base + 3_000_000L);
                    renderer.frameLatencyStats.onOutputHandedOff(0, base + 4_000_000L, base + 4_000_000L, false);
                }
                assertTrue("real backlog overflow while live CSV is active must still count",
                        renderer.frameLatencyStats.getCsvRowsLost() > 0L);
            } finally {
                renderer.latencyHandler.removeCallbacksAndMessages(null);
                renderer.telemetry.recording.close();
            }
        }
    }

    @Test
    public void onlyTheDebugOverlayWritesTheTimingsDuringTheStream() {
        try (ActivityController<Activity> activity = Robolectric.buildActivity(Activity.class).create()) {
            ReflectionHelpers.setStaticField(MediaCodecHelper.class, "initialized", true);
            PreferenceConfiguration prefs = new PreferenceConfiguration();
            prefs.enablePerfOverlay = true;
            Overlay overlay = new Overlay();
            MediaCodecDecoderRenderer renderer = new MediaCodecDecoderRenderer(activity.get(), prefs,
                    null, 0, false, false, "", overlay);
            renderer.telemetry.thermalMonitor = new ThermalMonitor(activity.get());
            renderer.latencyHandler = new android.os.Handler(android.os.Looper.getMainLooper());
            File capture = renderer.telemetry.recording.recordingFile(".tmp");
            try {
                renderer.telemetry.updateLatencyCsvAndOverlay();
                assertNull("an overlay to glance at writes no file", renderer.telemetry.recording.writer);
                assertFalse(capture.exists());
                assertFalse("and that is no failure: " + renderer.telemetry.latencyOverlay,
                        renderer.telemetry.latencyOverlay.contains(activity.get().getString(
                                com.limelight.R.string.latency_csv_failed)));

                overlay.debug = true;
                renderer.telemetry.updateLatencyCsvAndOverlay();
                assertNotNull(renderer.telemetry.recording.writer);
                assertTrue(capture.exists());
            } finally {
                renderer.latencyHandler.removeCallbacksAndMessages(null);
                renderer.telemetry.recording.close();
            }
        }
    }

    /** The overlay on the stream's screen. */
    private static final class Overlay implements PerfOverlayListener {
        boolean debug;

        @Override public void onPerfUpdate(String video, String network, String decode, CharSequence statisticsText,
                                           CharSequence compactText, CharSequence microText) {}

        @Override public boolean isDebugOverlay() {
            return debug;
        }
    }

    @Test
    public void audioDiagnosticsLineFormatsOpusPcmAndBitstreams() {
        assertEquals("Audio: Opus · 0.128 Mbps · stereo · 48 kHz · 16-bit",
                MediaCodecOverlayReport.formatAudioDiagnosticsLine(
                        com.limelight.nvstream.jni.MoonBridge.AUDIO_CODEC_OPUS, 128, 2, 48_000, 16));
        assertEquals("Audio: PCM · 1.536 Mbps · 5.1 · 48 kHz · 16-bit",
                MediaCodecOverlayReport.formatAudioDiagnosticsLine(
                        com.limelight.nvstream.jni.MoonBridge.AUDIO_CODEC_PCM, 1536, 6, 48_000, 16));
        assertEquals("Audio: E-AC-3 · 0.64 Mbps · 5.1 · 48 kHz",
                MediaCodecOverlayReport.formatAudioDiagnosticsLine(
                        com.limelight.nvstream.jni.MoonBridge.AUDIO_CODEC_EAC3, 640, 6, 48_000, 0));
        assertEquals(null, MediaCodecOverlayReport.formatAudioDiagnosticsLine(0, 0, 0, 0, 0));
    }

    @Test
    public void liveLatencyCsvCachesDebugSwitchAcrossTicksWhileKeepingOverlayToggleLive() {
        try (ActivityController<Activity> activity = Robolectric.buildActivity(Activity.class).create()) {
            ReflectionHelpers.setStaticField(MediaCodecHelper.class, "initialized", true);
            PreferenceConfiguration prefs = new PreferenceConfiguration();
            prefs.enablePerfOverlay = false;
            Overlay overlay = new Overlay();
            overlay.debug = true;
            MediaCodecDecoderRenderer renderer = new MediaCodecDecoderRenderer(activity.get(), prefs,
                    null, 0, false, false, "", overlay);
            try {
                org.robolectric.shadows.ShadowSystemProperties.override("debug.nightjar.latency_csv", "0");
                assertFalse(renderer.telemetry.liveLatencyCsvEnabled());

                // Changing the system property mid-stream must not take effect at 1 Hz once cached.
                org.robolectric.shadows.ShadowSystemProperties.override("debug.nightjar.latency_csv", "1");
                assertFalse(renderer.telemetry.liveLatencyCsvEnabled());

                // Toggling the user overlay preference mid-stream still takes effect immediately.
                prefs.enablePerfOverlay = true;
                assertTrue(renderer.telemetry.liveLatencyCsvEnabled());
                prefs.enablePerfOverlay = false;
                assertFalse(renderer.telemetry.liveLatencyCsvEnabled());

                // A new stream start re-reads debug.nightjar.latency_csv once.
                renderer.telemetry.startLatencyThread();
                assertTrue(renderer.telemetry.liveLatencyCsvEnabled());
            } finally {
                renderer.telemetry.stopLatencyThread();
                org.robolectric.shadows.ShadowSystemProperties.reset();
            }
        }
    }
}

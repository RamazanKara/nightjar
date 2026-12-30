package com.limelight.binding.video;

import android.annotation.TargetApi;
import android.content.Context;
import android.content.SharedPreferences;
import android.content.res.AssetFileDescriptor;
import android.graphics.ImageFormat;
import android.graphics.SurfaceTexture;
import android.hardware.HardwareBuffer;
import android.media.Image;
import android.media.ImageReader;
import android.media.MediaCodec;
import android.media.MediaCodecInfo;
import android.media.MediaExtractor;
import android.media.MediaFormat;
import android.os.Build;
import android.preference.PreferenceManager;
import android.view.Surface;

import com.limelight.BuildConfig;
import com.limelight.LimeLog;
import com.limelight.preferences.GlPreferences;
import com.limelight.preferences.PreferenceConfiguration;
import com.limelight.utils.DeviceResults;

import java.nio.ByteBuffer;
import java.util.ArrayList;
import java.util.Arrays;
import java.util.Collections;
import java.util.List;
import java.util.Locale;
import java.util.Map;
import java.util.Set;
import java.util.WeakHashMap;
import java.util.concurrent.locks.LockSupport;

/**
 * Times each hardware decoder on a short 1080p60 game-like clip with the same low-latency
 * settings a stream uses, once per phone and app version, so Automatic can skip codecs that
 * decode measurably slower here than another. Two times each: until the decoder gave the picture
 * out, which the settings and the export show, and until it was written ({@link WrittenTimes}),
 * which Automatic goes by up to Android 12.
 */
public final class DecoderBenchmark {
    static final String[] MIMES = {"video/avc", "video/hevc", "video/av01"};
    static final String[] CODEC_NAMES = {"H.264", "HEVC", "AV1"};
    private static final String[] CLIPS = {"bench/h264.mp4", "bench/hevc.mp4", "bench/av1.mp4"};
    public static final int CLIP_WIDTH = 1920;
    public static final int CLIP_HEIGHT = 1080;
    public static final int CLIP_FPS = 60;
    // Recorded beside each result so shared results show which low-latency switches the decoder offers.
    static final String FEATURE_PREFIX = "lowlatency|";
    static final String VENDOR_KEYS_PREFIX = "vendorkeys|";
    static final String WRITTEN_PREFIX = "written|";
    private static final String PREFS = "decoder_benchmark";
    private static final int ROUNDS = 3;
    private static final long TIMEOUT_US = 200_000;
    // A codec is only skipped when it is clearly slower: both margins must be exceeded.
    static final float SLOWER_RATIO = 1.15f;
    static final int SLOWER_US = 700;

    private static volatile boolean running;
    // The screens with a stream up: the benchmark's decodes would compete with it, so it defers (checked on
    // entry and before each codec; the live stream sets it in GameStreamUiSetup/GameLifecycle). A reconnect's
    // old screen goes only after the new one started, and a second screen can end while the first streams on.
    private static final Set<Object> streams =
            Collections.synchronizedSet(Collections.newSetFromMap(new WeakHashMap<>()));

    private DecoderBenchmark() {}

    /** Marks this screen's stream active/inactive for {@link #runIfNeeded}'s deferral. */
    public static void setStreamActive(Object screen, boolean active) {
        if (active) streams.add(screen);
        else streams.remove(screen);
    }

    public static boolean isStreamActive() {
        return !streams.isEmpty();
    }

    /**
     * Starts the benchmark in the background unless this build already measured this phone.
     * Measurements are per codec: a codec measured under the current key is kept and only
     * unmeasured ones retry, and the generation key is written only once at least one codec
     * has a real (non-zero, consumed) result.
     */
    public static void runIfNeeded(Context context) {
        if (Build.VERSION.SDK_INT < Build.VERSION_CODES.Q || running) return;
        if (isStreamActive()) {
            LimeLog.info("Decoder benchmark deferred while a stream is active");
            return;
        }
        Context app = context.getApplicationContext();
        int hevcLowLatencyMode = hevcLowLatencyMode(app);
        int mtkLowLatencyMode = mtkLowLatencyMode(app);
        int av1LowLatencyMode = av1LowLatencyMode(app);
        CustomDecoderFlags customFlags = customDecoderFlags(app);
        String benchmarkKey = key(app);
        String glRenderer = GlPreferences.readPreferences(app).glRenderer;
        // Decoder lists depend on the GPU; Game records it on the first stream.
        if (glRenderer == null || glRenderer.isEmpty()) return;
        SharedPreferences stored = prefs(app);
        boolean keyMatches = stored.getString("key", "").equals(benchmarkKey);
        if (keyMatches && stored.getBoolean("complete", false)) {
            // Already measured: still warm the codec caches off the main thread so the first
            // stream's renderer construction does not pay the MediaCodecList stall.
            MediaCodecHelper.warmUpAsync(app, glRenderer);
            return;
        }
        running = true;
        Thread thread = new Thread(() -> {
            boolean measuredAny = false;
            boolean complete = true;
            try {
                MediaCodecHelper.initialize(app, glRenderer);
                SharedPreferences.Editor editor = beginGeneration(stored, keyMatches);
                for (int i = 0; i < MIMES.length; i++) {
                    MediaCodecInfo decoder = MediaCodecHelper.findProbableSafeDecoder(MIMES[i], -1);
                    if (decoder == null) continue;
                    String entry = decoder.getName() + "|" + MIMES[i];
                    if (keyMatches && stored.getLong(entry, 0) > 0) {
                        measuredAny = true;
                        continue;
                    }
                    if (isStreamActive()) {
                        LimeLog.info("Decoder benchmark deferred mid-run while a stream is active");
                        complete = false;
                        break;
                    }
                    boolean av1 = "video/av01".equals(MIMES[i]);
                    boolean av1Off = av1 && av1LowLatencyMode == PreferenceConfiguration.AV1_LOW_LATENCY_OFF;
                    // The keys a stream would start this decoder with (MediaCodecSession.prepareVendorLowLatency).
                    List<String> hung = av1 && av1LowLatencyMode != PreferenceConfiguration.AV1_LOW_LATENCY_AUTO ? null :
                            VendorKeyHangs.recorded(app, VendorKeyHangs.key(decoder.getName(), MIMES[i]));
                    boolean quarantined = hung != null;
                    boolean androidFlag = !av1Off && (hung == null || !hung.contains(VendorKeyHangs.ANDROID_FLAG));
                    long[] times = measure(app, decoder, MIMES[i], CLIPS[i], hevcLowLatencyMode, mtkLowLatencyMode,
                            androidFlag, !quarantined && !av1Off, customFlags, true);
                    if (times[0] == 0) {
                        // The pictures didn't come through an image reader: only when they are given out, as before.
                        times = measure(app, decoder, MIMES[i], CLIPS[i], hevcLowLatencyMode, mtkLowLatencyMode,
                                androidFlag, !quarantined && !av1Off, customFlags, false);
                    }
                    long us = times[0];
                    LimeLog.info("Decoder benchmark " + decoder.getName() +
                            (av1Off ? " (AV1 low-latency flags off)" : quarantined ? " (vendor keys quarantined)" : "") +
                            ": " + (us > 0 ? us + " us/frame, " + (times[1] > 0 ? "written after " + times[1] + " us" :
                                    "not known when written") : "failed"));
                    if (us > 0) {
                        measuredAny = true;
                        editor.putLong(entry, us);
                        if (VendorLowLatencyKeys.isXringHevc(decoder.getName())) {
                            editor.putBoolean("xringBoost", times[2] == 1);
                        }
                        String suffix = MIMES[i] + "|" + decoder.getName();
                        if (times[1] > 0) editor.putLong(WRITTEN_PREFIX + suffix, times[1]);
                        else editor.remove(WRITTEN_PREFIX + suffix);
                        editor.putBoolean(FEATURE_PREFIX + suffix,
                                MediaCodecHelper.decoderSupportsAndroidRLowLatency(decoder, MIMES[i]));
                        if (quarantined) {
                            editor.putString(VENDOR_KEYS_PREFIX + suffix, "");
                        } else {
                            List<String> params = MediaCodecHelper.getIntegerVendorParameters(decoder.getName());
                            if (params != null) {
                                editor.putString(VENDOR_KEYS_PREFIX + suffix,
                                        String.join(",", VendorLowLatencyKeys.reportedCapabilities(decoder.getName(), params)));
                            }
                        }
                    } else {
                        complete = false;
                        // No stale entry from an older generation may read as measured once
                        // the new key is written below.
                        editor.remove(entry);
                        editor.remove(WRITTEN_PREFIX + MIMES[i] + "|" + decoder.getName());
                        editor.remove(FEATURE_PREFIX + MIMES[i] + "|" + decoder.getName());
                        editor.remove(VENDOR_KEYS_PREFIX + MIMES[i] + "|" + decoder.getName());
                    }
                }
                if (!measuredAny) complete = false;
                commitGeneration(editor, benchmarkKey, keyMatches, measuredAny, complete);
            } catch (Exception e) {
                LimeLog.warning("Decoder benchmark failed: " + e);
            } finally {
                running = false;
            }
        }, "Decoder benchmark");
        thread.setPriority(Thread.MIN_PRIORITY);
        thread.start();
    }

    static SharedPreferences.Editor beginGeneration(SharedPreferences stored, boolean keyMatches) {
        SharedPreferences.Editor editor = stored.edit();
        if (!keyMatches) {
            // Clear stale previous-generation codec timings atomically when publishing a new key
            // so an interrupted remeasurement never leaves old entries under the new generation.
            editor.clear();
        }
        return editor;
    }

    static void commitGeneration(SharedPreferences.Editor editor, String benchmarkKey,
                                 boolean keyMatches, boolean measuredAny, boolean complete) {
        if (measuredAny) {
            editor.putString("key", benchmarkKey).putBoolean("complete", complete).apply();
        } else if (keyMatches) {
            editor.putBoolean("complete", false).apply();
        }
    }

    /** Median decode time per frame in microseconds, or 0 when unmeasured. */
    public static long result(Context context, MediaCodecInfo decoder, String mime) {
        return decoder == null ? 0 : stored(context, decoder.getName() + "|" + mime);
    }

    private static long stored(Context context, String entry) {
        SharedPreferences prefs = prefs(context);
        return prefs.getString("key", "").equals(key(context)) ? prefs.getLong(entry, 0) : 0;
    }

    /**
     * What Automatic compares, for these decoders in the order of MIMES, 0 for unmeasured ones: the median time until
     * the decoder gave a picture out. Up to Android 12 a picture that is still being written waits for the next refresh
     * ({@link WrittenTimes#leadNs}), so there it is the time until it was written, where that is known of every measured
     * one. From Android 13 on that would drop a codec for a difference nobody sees.
     */
    static long[] times(Context context, MediaCodecInfo... decoders) {
        long[] givenOut = new long[decoders.length], written = new long[decoders.length];
        boolean allWritten = Build.VERSION.SDK_INT < Build.VERSION_CODES.TIRAMISU;
        for (int i = 0; i < decoders.length; i++) {
            givenOut[i] = result(context, decoders[i], MIMES[i]);
            if (givenOut[i] == 0) continue;
            written[i] = stored(context, WRITTEN_PREFIX + MIMES[i] + "|" + decoders[i].getName());
            allWritten &= written[i] > 0;
        }
        return allWritten ? written : givenOut;
    }

    /** How long after this decoder gave a picture out it was written; 0 when that is not known. */
    static long writtenLagUs(Context context, String decoder, String mime) {
        long written = stored(context, WRITTEN_PREFIX + mime + "|" + decoder);
        return written == 0 ? 0 : Math.max(0, written - stored(context, decoder + "|" + mime));
    }

    /**
     * Index into MIMES of codecs that are clearly slower than the fastest usable one.
     * H.264 is never skipped, and with HDR it does not count because it can't carry HDR.
     */
    static boolean[] slower(long[] us, boolean hdr) {
        long best = Long.MAX_VALUE;
        for (int i = hdr ? 1 : 0; i < us.length; i++) {
            if (us[i] > 0) best = Math.min(best, us[i]);
        }
        boolean[] skip = new boolean[us.length];
        if (best == Long.MAX_VALUE) return skip;
        for (int i = 1; i < us.length; i++) {
            skip[i] = us[i] > 0 && us[i] > best * SLOWER_RATIO && us[i] - best > SLOWER_US;
        }
        return skip;
    }

    /** "H.264 2.1 ms · HEVC 2.4 ms · AV1 4.0 ms", or null before the first measurement. */
    public static String summary(Context context) {
        SharedPreferences prefs = prefs(context);
        if (!prefs.getString("key", "").equals(key(context))) return null;
        List<String> parts = new ArrayList<>();
        for (String entry : prefs.getAll().keySet()) {
            for (int i = 0; i < MIMES.length; i++) {
                if (entry.endsWith("|" + MIMES[i])) {
                    String label = CODEC_NAMES[i];
                    if (i == 1 && prefs.getBoolean("xringBoost", false)) label += " XRing";
                    parts.add(label + String.format(Locale.US, " %.1f ms", prefs.getLong(entry, 0) / 1000f));
                }
            }
        }
        Collections.sort(parts);
        return parts.isEmpty() ? null : String.join(" · ", parts);
    }

    /** Adds this build's measurements on this phone to a shareable results export. */
    public static void addTo(Context context, DeviceResults results) {
        SharedPreferences prefs = prefs(context);
        results.clipWidth = CLIP_WIDTH;
        results.clipHeight = CLIP_HEIGHT;
        results.clipFps = CLIP_FPS;
        results.decoderBenchmarkMeasured = prefs.getString("key", "").equals(key(context));
        if (results.decoderBenchmarkMeasured) results.decoders.addAll(decoders(prefs.getAll()));
    }

    /** Stored results in codec order; low-latency details are null when they were not recorded. */
    static List<DeviceResults.Decoder> decoders(Map<String, ?> stored) {
        List<DeviceResults.Decoder> decoders = new ArrayList<>();
        for (int i = 0; i < MIMES.length; i++) {
            String suffix = "|" + MIMES[i];
            List<String> names = new ArrayList<>();
            for (Map.Entry<String, ?> entry : stored.entrySet()) {
                String key = entry.getKey();
                if (key.endsWith(suffix) && key.length() > suffix.length() && entry.getValue() instanceof Long) {
                    names.add(key.substring(0, key.length() - suffix.length()));
                }
            }
            Collections.sort(names);
            for (String name : names) {
                Object feature = stored.get(FEATURE_PREFIX + MIMES[i] + "|" + name);
                Object keys = stored.get(VENDOR_KEYS_PREFIX + MIMES[i] + "|" + name);
                List<String> keyList = null;
                if (keys instanceof String) {
                    keyList = new ArrayList<>();
                    for (String key : ((String) keys).split(",")) {
                        if (!key.isEmpty()) keyList.add(key);
                    }
                }
                decoders.add(new DeviceResults.Decoder(CODEC_NAMES[i], MIMES[i], name,
                        (Long) stored.get(name + suffix),
                        feature instanceof Boolean ? (Boolean) feature : null, keyList));
            }
        }
        return decoders;
    }

    private static SharedPreferences prefs(Context context) {
        return context.getSharedPreferences(PREFS, Context.MODE_PRIVATE);
    }

    private static int hevcLowLatencyMode(Context context) {
        return PreferenceConfiguration.readHevcLowLatencyMode(PreferenceManager.getDefaultSharedPreferences(context));
    }

    private static int mtkLowLatencyMode(Context context) {
        return PreferenceConfiguration.readMtkLowLatencyMode(PreferenceManager.getDefaultSharedPreferences(context));
    }

    private static int av1LowLatencyMode(Context context) {
        return PreferenceConfiguration.readAv1LowLatencyMode(PreferenceManager.getDefaultSharedPreferences(context));
    }

    private static CustomDecoderFlags customDecoderFlags(Context context) {
        return CustomDecoderFlags.parse(PreferenceConfiguration.readCustomDecoderFlags(
                PreferenceManager.getDefaultSharedPreferences(context)));
    }

    private static String quarantinedKey(Context context) {
        List<String> decoders = VendorKeyHangs.recordedDecoders(context);
        return decoders.isEmpty() ? "" : String.join(",", decoders);
    }

    // AV1's Auto and empty custom flags keep the key they had before those settings existed, so earlier measurements stay valid.
    private static String key(Context context) {
        int av1 = av1LowLatencyMode(context);
        String customSig = customDecoderFlags(context).canonicalSignature();
        return key(hevcLowLatencyMode(context), mtkLowLatencyMode(context), quarantinedKey(context)) +
                (av1 == PreferenceConfiguration.AV1_LOW_LATENCY_OFF ? "|av1-low-latency-off" :
                        av1 == PreferenceConfiguration.AV1_LOW_LATENCY_ON ? "|av1-low-latency-on" : "") +
                (customSig.isEmpty() ? "" : "|custom-flags=" + customSig);
    }

    // Auto and Off keep the key they had before On existed, so earlier measurements stay valid.
    private static String key(int hevcLowLatencyMode) {
        return key(hevcLowLatencyMode, PreferenceConfiguration.MTK_LOW_LATENCY_AUTO, "");
    }

    // MediaTek Auto keeps the legacy key so earlier measurements stay valid.
    private static String key(int hevcLowLatencyMode, int mtkLowLatencyMode) {
        return key(hevcLowLatencyMode, mtkLowLatencyMode, "");
    }

    private static String key(int hevcLowLatencyMode, int mtkLowLatencyMode, String quarantinedDecoders) {
        String base = Build.FINGERPRINT + "|" + BuildConfig.VERSION_CODE + "|hevc-low-latency-off=" +
                (hevcLowLatencyMode == PreferenceConfiguration.HEVC_LOW_LATENCY_OFF) +
                (hevcLowLatencyMode == PreferenceConfiguration.HEVC_LOW_LATENCY_ON ? "|hevc-low-latency-on" : "");
        if (mtkLowLatencyMode == PreferenceConfiguration.MTK_LOW_LATENCY_BOOST) {
            base = base + "|mtk-low-latency-boost";
        } else if (mtkLowLatencyMode == PreferenceConfiguration.MTK_LOW_LATENCY_OFF) {
            base = base + "|mtk-low-latency-off";
        } else if (mtkLowLatencyMode == PreferenceConfiguration.MTK_LOW_LATENCY_TV_FULL_RATE) {
            base = base + "|mtk-low-latency-tv-full-rate";
        }
        if (quarantinedDecoders != null && !quarantinedDecoders.isEmpty()) {
            base = base + "|vendor-hangs=" + quarantinedDecoders;
        }
        return base;
    }

    // Feeds one frame at a time and waits for it, as a low-latency stream does. The median until the decoder gave
    // it out and, with writtenTimes, until it was written: an image reader hands over only a finished picture.
    @TargetApi(Build.VERSION_CODES.Q)
    private static long[] measure(Context context, MediaCodecInfo decoder, String mime, String clip,
                                int hevcLowLatencyMode, int mtkLowLatencyMode, boolean androidLowLatency,
                                boolean vendorLowLatency, CustomDecoderFlags customFlags, boolean writtenTimes) {
        String how = decoder.getName() + (writtenTimes ? " with an image reader" : "");
        MediaExtractor extractor = new MediaExtractor();
        MediaCodec codec = null;
        SurfaceTexture texture = null;
        ImageReader reader = null;
        Surface surface = null;
        try (AssetFileDescriptor fd = context.getAssets().openFd(clip)) {
            extractor.setDataSource(fd.getFileDescriptor(), fd.getStartOffset(), fd.getLength());
            extractor.selectTrack(0);
            MediaFormat baseFormat = extractor.getTrackFormat(0);
            List<ByteBuffer> frames = new ArrayList<>();
            ByteBuffer sample = ByteBuffer.allocate(4 << 20);
            int size;
            while ((size = extractor.readSampleData(sample, 0)) >= 0) {
                ByteBuffer frame = ByteBuffer.allocate(size);
                sample.limit(size);
                frame.put(sample).flip();
                frames.add(frame);
                sample.clear();
                extractor.advance();
            }
            if (frames.isEmpty()) return new long[3];

            int width = baseFormat.getInteger(MediaFormat.KEY_WIDTH), height = baseFormat.getInteger(MediaFormat.KEY_HEIGHT);
            if (writtenTimes) {
                reader = ImageReader.newInstance(width, height, ImageFormat.PRIVATE, 3, HardwareBuffer.USAGE_GPU_SAMPLED_IMAGE);
                surface = reader.getSurface();
            } else {
                texture = new SurfaceTexture(false);
                texture.setDefaultBufferSize(width, height);
                surface = new Surface(texture);
            }
            customFlags = customFlags.forDecoder(decoder.getName(), mime, CLIP_FPS,
                    vendorLowLatency && !MediaCodecLowLatencyOptions.omitsHevcLowLatencyFlags(
                            mime, decoder.getName(), hevcLowLatencyMode));
            boolean customActive = customFlags.hasEntries();
            boolean xringBoost = customFlags.xringFallback != null;
            for (int tryNumber = 0;; tryNumber++) {
                MediaFormat format = new MediaFormat(baseFormat);
                boolean newFormat = MediaCodecHelper.setDecoderLowLatencyOptions(format, decoder, tryNumber, androidLowLatency,
                        vendorLowLatency, true, hevcLowLatencyMode, mtkLowLatencyMode, false);
                if (customActive) {
                    customFlags.apply(format);
                }
                codec = MediaCodec.createByCodecName(decoder.getName());
                try {
                    codec.configure(format, surface, null, 0);
                    codec.start();
                    break;
                } catch (IllegalArgumentException | IllegalStateException e) {
                    codec.release();
                    codec = null;
                    if (customFlags.xringFallback != null) {
                        xringBoost = false;
                        customFlags = customFlags.xringFallback;
                        customActive = customFlags.hasEntries();
                        tryNumber = -1;
                        continue;
                    }
                    if (!newFormat) {
                        if (customActive) {
                            customActive = false;
                            tryNumber = -1;
                            continue;
                        }
                        throw e;
                    }
                }
            }

            MediaCodec.BufferInfo info = new MediaCodec.BufferInfo();
            List<Long> samples = new ArrayList<>(), written = new ArrayList<>();
            long pts = 0;
            for (int round = 0; round < ROUNDS; round++) {
                // The clip starts with its only keyframe; flush so each round decodes it again.
                if (round > 0) codec.flush();
                for (int i = 0; i < frames.size(); i++) {
                    ByteBuffer frame = frames.get(i);
                    int input = codec.dequeueInputBuffer(TIMEOUT_US);
                    if (input < 0) return gaveUp(how, "no input buffer", round, i);
                    ByteBuffer buffer = codec.getInputBuffer(input);
                    buffer.clear();
                    buffer.put(frame.duplicate());
                    long start = System.nanoTime();
                    codec.queueInputBuffer(input, 0, frame.remaining(), pts, 0);
                    pts += 16_667;
                    int output;
                    do {
                        output = codec.dequeueOutputBuffer(info, TIMEOUT_US);
                    } while (output == MediaCodec.INFO_OUTPUT_FORMAT_CHANGED || output == MediaCodec.INFO_OUTPUT_BUFFERS_CHANGED);
                    if (output < 0) return gaveUp(how, "no picture", round, i);
                    long elapsed = (System.nanoTime() - start) / 1000;
                    codec.releaseOutputBuffer(output, true);
                    // Consume the rendered frame so the queue never backs up and throttles the
                    // decode being timed.
                    long writtenNs = 0;
                    if (reader != null) {
                        writtenNs = takeWritten(reader);
                        if (writtenNs == 0) return gaveUp(how, "picture never written", round, i);
                    } else {
                        try {
                            texture.updateTexImage();
                        } catch (RuntimeException ignored) {
                            // No frame was queued for this output; nothing to discard.
                        }
                    }
                    // Round one warms up clocks and caches, and keyframes are rare in a stream.
                    if (round > 0 && i > 0) {
                        samples.add(elapsed);
                        if (writtenNs != 0) written.add((writtenNs - start) / 1000);
                    }
                }
            }
            return new long[] {median(samples), median(written), xringBoost ? 1 : 0};
        } catch (Exception e) {
            LimeLog.warning("Decoder benchmark " + how + " failed: " + e);
            return new long[3];
        } finally {
            if (codec != null) {
                try {
                    codec.stop();
                } catch (Exception ignored) {
                }
                codec.release();
            }
            if (surface != null) surface.release();
            if (texture != null) texture.release();
            if (reader != null) reader.close();
            extractor.release();
        }
    }

    private static long[] gaveUp(String how, String what, int round, int frame) {
        LimeLog.warning("Decoder benchmark " + how + ": " + what + " in round " + (round + 1) + ", frame " + (frame + 1));
        return new long[3];
    }

    /** Waits for the next picture and gives it back at once: when it was written, or 0 when none came. */
    private static long takeWritten(ImageReader reader) {
        long endNs = System.nanoTime() + TIMEOUT_US * 1000;
        do {
            // Returns the picture only once its fence has opened (BufferItemConsumer's waitForFence).
            Image image = reader.acquireNextImage();
            if (image != null) {
                long nowNs = System.nanoTime();
                image.close();
                return nowNs;
            }
            LockSupport.parkNanos(50_000);
        } while (System.nanoTime() < endNs);
        return 0;
    }

    private static long median(List<Long> values) {
        if (values.isEmpty()) return 0;
        Long[] sorted = values.toArray(new Long[0]);
        Arrays.sort(sorted);
        return sorted[sorted.length / 2];
    }
}

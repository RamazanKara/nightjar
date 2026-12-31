package com.limelight.binding.video;

import android.media.MediaFormat;

import java.util.ArrayList;
import java.util.Arrays;
import java.util.Collection;
import java.util.Collections;
import java.util.LinkedHashMap;
import java.util.List;
import java.util.Locale;
import java.util.Map;

/**
 * Vendor decoder keys that cut decode latency, matched against what a codec actually exposes.
 * Android 12+ lists a codec's vendor parameters, so only keys the decoder declares are sent.
 */
final class VendorLowLatencyKeys {
    // Known keys and the value that enables the low-latency behaviour.
    static final Map<String, Integer> KNOWN;
    // Keys sent to NVIDIA decoders by name, declared or not.
    static final Map<String, Integer> TEGRA;
    // The whole MediaTek preset, set on MediaTek decoders by name. Experimental: no MediaTek device here.
    static final Map<String, Integer> MEDIATEK;
    // The MediaTek preset for the first configure try: the same keys with shorter queues and waits, no preload.
    static final Map<String, Integer> MEDIATEK_SHORT;
    // The MediaTek preset with vendor.mtk.vdec.ultra-low-latency=1 for opt-in A/B runs only (debug.nightjar.mtk_preset=ull).
    static final Map<String, Integer> MEDIATEK_ULL;
    // The MediaTek preset for AV1: the low-latency, boost and clock switches only, no queue,
    // wait or preload keys.
    static final Map<String, Integer> MEDIATEK_AV1;
    // The Samsung Exynos preset, set on Exynos decoders by name. Experimental: no Exynos device here.
    static final Map<String, Integer> EXYNOS;
    // The Exynos preset for the Exynos 1380: the low-latency switch alone (exynosKeys).
    static final Map<String, Integer> EXYNOS_1380;
    // Google Codec2 frame rate key, read by Android 16 (API 36) and newer, the level Moonlight X gates it on. Experimental: no Tensor device here.
    static final String GOOGLE_FRAME_RATE = "vendor.google.frame-rate.value";
    // MediaTek switches whose presence on a decoder shows it handles low-latency streams (reference
    // frame invalidation); they are detected for HEVC RFI only, never set. Delay and timeout
    // knobs (buffer.fetch.timeout.ms, the output delay frame counts) are no evidence of that.
    static final String[] MEDIATEK_DETECT_ONLY = {
            "vendor.mtk.vdec.low-latency.strict.enable", "vendor.mtk.vdec.early.output.enable",
            "vendor.mtk.vdec.no.reorder.enable", "vendor.mtk.vdec.disable.reorder",
            "vendor.mtk.vdec.no.clock.adjust"};
    // Snapdragon keys from Moonlight V+ that are sent only when the decoder declares them
    // (Android 12 and newer), never by name, and on the first configure try only: no Snapdragon
    // here has confirmed them, and a Snapdragon key the decoder accepted has hung the Retroid
    // before (picture-order = 0).
    static final Collection<String> QUALCOMM_DECLARED_ONLY = Collections.unmodifiableList(Arrays.asList(
            "vendor.qti-ext-dec-info-misr.disable", "vendor.qti-ext-dec-instant-decode.enable",
            "vendor.qti-ext-dec-error-correction.conceal"));
    private static final String PICTURE_ORDER = "vendor.qti-ext-dec-picture-order.enable";
    // With either of them a Snapdragon decoder may give a picture out before it is written.
    private static final String SOFTWARE_OUTPUT_FENCE = "vendor.qti-ext-output-sw-fence-enable.value";
    private static final String OUTPUT_FENCE = "vendor.qti-ext-output-fence.enable";
    private static final String OUTPUT_FENCE_TYPE = "vendor.qti-ext-output-fence.fence_type";
    // Even unrelated decoders can list these keys. On the Lenovo Legion Tab Y700,
    // c2.dolby.decoder.hevc declares picture-order and the output-fence pair, but they
    // broke the picture into white line segments (issue 129).
    private static final String QUALCOMM_EXT_PREFIX = "vendor.qti-ext";
    // The prefixes of MediaCodecHelper.qualcommDecoderPrefixes, repeated here so the filter is
    // independent of that class's initialization.
    private static final String[] QUALCOMM_DECODER_PREFIXES = {"omx.qcom", "c2.qti", "c2.qcom"};

    static {
        Map<String, Integer> known = new LinkedHashMap<>();
        // Qualcomm (OMX and Codec2): low-latency mode, decode-order output.
        known.put("vendor.qti-ext-dec-low-latency.enable", 1);
        known.put(PICTURE_ORDER, 1);
        // Snapdragon 8 Gen 2 and newer hold output behind a fence; a software fence releases it sooner.
        known.put(SOFTWARE_OUTPUT_FENCE, 1);
        known.put(OUTPUT_FENCE, 1);
        known.put(OUTPUT_FENCE_TYPE, 1);
        // Moonlight V+ (qiin2333/moonlight-vplus, GPL-3.0) also asks Snapdragon decoders to skip
        // the per-frame MISR checksum, to decode without output batching and to conceal a lost
        // slice instead of waiting for an IDR. Unlike V+ they go only to decoders that declare
        // them (QUALCOMM_DECLARED_ONLY), so they are never sent by name.
        known.put("vendor.qti-ext-dec-info-misr.disable", 1);
        known.put("vendor.qti-ext-dec-instant-decode.enable", 1);
        known.put("vendor.qti-ext-dec-error-correction.conceal", 1);
        // Samsung Exynos and Google Tensor.
        known.put("vendor.rtc-ext-dec-low-latency.enable", 1);
        // HiSilicon Kirin.
        known.put("vendor.hisi-ext-low-latency-video-dec.video-scene-for-low-latency-req", 1);
        // Amlogic and other generic vendor stacks.
        known.put("vendor.low-latency.enable", 1);
        // MediaTek Codec2.
        known.put("vendor.mtk.vdec.low-latency.mode", 1);
        known.put("vendor.mtk.vdec.low-latency.mode.value", 1);
        // Boost and clock level 1, the mild one: Artemis and the derflacco fork both send 1 (the
        // fork withdrew its stronger profile, which used 2).
        known.put("vendor.mtk.vdec.cpu.boost.mode", 1);
        known.put("vendor.mtk.vdec.cpu.boost.mode.value", 1);
        // Keep the clocks up and let the app pace output; both from Artemis's MediaTek preset.
        known.put("vendor.mtk.vdec.dvfs.mode", 1);
        known.put("vendor.mtk.vdec.dvfs.level", 1);
        known.put("vendor.mtk.vdec.disable-idle", 1);
        known.put("vendor.mtk.vdec.vsync.adjust.enable", 0);
        // NVIDIA Tegra.
        known.put("vendor.nvidia.disable-output-reorder", 1);
        known.put("vendor.nvidia.disable-output-reorder.value", 1);
        KNOWN = Collections.unmodifiableMap(known);

        // Tegra (Shield) decoders take these at configure time without listing them, so they are
        // set by decoder name. Artemis sets the same four.
        Map<String, Integer> tegra = new LinkedHashMap<>();
        tegra.put("media.low-latency.enable", 1);
        tegra.put("vendor.low-latency.enable", 1);
        tegra.put("disable-output-reorder", 1);
        tegra.put("vendor.nvidia.disable-output-reorder", 1);
        TEGRA = Collections.unmodifiableMap(tegra);

        // The MediaTek preset of Artemis (ClassicOldSong) with the key list of the derflacco
        // fork's Artemide_Experimental_Async branch at 32e38f0e (GPL-3.0, whose "Artemide"
        // releases are built from it): mild boost and clock level 1, queues, waits, preload,
        // output paced by the app, and the ".value" twins of the two waits, which some MediaTek
        // builds read instead of the plain names. The frame skip and drop keys (nvop.skip,
        // skip.mode, drop.nonref.frame, frame-drop.policy) are not sent: that branch removed them
        // in its 359f83c3. The picture-quality key pq is not sent either: it never existed on
        // that branch. The values below (level 1, preload 1, depth 3, 4 ms) are those of the one
        // preset its 8dc03f3f put in place of a stronger and a milder one; the fork's first try
        // sends the MEDIATEK_SHORT values.
        Map<String, Integer> mtk = new LinkedHashMap<>();
        for (Map.Entry<String, Integer> entry : known.entrySet()) {
            if (entry.getKey().startsWith("vendor.mtk.")) {
                mtk.put(entry.getKey(), entry.getValue());
            }
        }
        MEDIATEK_AV1 = Collections.unmodifiableMap(new LinkedHashMap<>(mtk));
        mtk.put("vendor.mtk.vdec.preload.frame.count", 1);
        mtk.put("vendor.mtk.vdec.buffer.fetch.timeout.ms", 4);
        mtk.put("vendor.mtk.vdec.buffer.fetch.timeout.ms.value", 4);
        mtk.put("vendor.mtk.vdec.bq.guard.interval.time", 4);
        mtk.put("vendor.mtk.vdec.bq.guard.interval.time.value", 4);
        mtk.put("vendor.mtk.vdec.input.max.queue.depth", 3);
        mtk.put("vendor.mtk.vdec.output.max.queue.depth", 3);
        MEDIATEK = Collections.unmodifiableMap(mtk);

        // Moonlight V+ (qiin2333/moonlight-vplus, GPL-3.0) tiers this preset by configure try, not
        // by SoC: queue depth 2, 2 ms fetch and guard waits and no preload once a try has failed,
        // depth 1 after that. Each of its fallbacks is stricter than the try before; here the ladder
        // goes from the most to the least risky format, so the shorter queues go first, on try 0,
        // and try 1 relaxes to the full preset with the same keys.
        Map<String, Integer> mtkShort = new LinkedHashMap<>(mtk);
        mtkShort.put("vendor.mtk.vdec.preload.frame.count", 0);
        mtkShort.put("vendor.mtk.vdec.buffer.fetch.timeout.ms", 2);
        mtkShort.put("vendor.mtk.vdec.buffer.fetch.timeout.ms.value", 2);
        mtkShort.put("vendor.mtk.vdec.bq.guard.interval.time", 2);
        mtkShort.put("vendor.mtk.vdec.bq.guard.interval.time.value", 2);
        mtkShort.put("vendor.mtk.vdec.input.max.queue.depth", 2);
        mtkShort.put("vendor.mtk.vdec.output.max.queue.depth", 2);
        MEDIATEK_SHORT = Collections.unmodifiableMap(mtkShort);

        Map<String, Integer> mtkUll = new LinkedHashMap<>(mtkShort);
        mtkUll.put("vendor.mtk.vdec.ultra-low-latency", 1);
        MEDIATEK_ULL = Collections.unmodifiableMap(mtkUll);

        // Moonlight X (MoreOrLessSoftware's mlsoft-x branch, GPL-3.0) sends all three to every
        // Exynos decoder, H.264, HEVC and AV1: the low-latency switch, the shortest output queue
        // and no output delay. The switch is declared by H.264 decoders only (issue 26), so the
        // preset goes by name like the MediaTek one.
        Map<String, Integer> exynos = new LinkedHashMap<>();
        exynos.put("vendor.rtc-ext-dec-low-latency.enable", 1);
        exynos.put("vendor.rtc-ext-dec-output-queue-depth.value", 2);
        exynos.put("vendor.sec-dec-output.delay", 0);
        EXYNOS = Collections.unmodifiableMap(exynos);
        // Measured key by key on a Galaxy Tab S9 FE (SM-X510) by harleybong (nightjar 455): the
        // queue and delay keys cost this chip about 3 ms a picture in H.264 and 2 ms in HEVC.
        EXYNOS_1380 = Collections.singletonMap("vendor.rtc-ext-dec-low-latency.enable", 1);
    }

    private VendorLowLatencyKeys() {}

    /**
     * Keys to set for a decoder exposing these integer vendor parameters: every known key it
     * declares, plus any other integer switch whose name says it enables low latency. Qualcomm's
     * extension keys are left out unless the decoder name is Qualcomm's, even when the decoder
     * declares them (issue 129).
     */
    static Map<String, Integer> forSupported(String decoderName, Collection<String> integerParams) {
        return forSupported(isQualcommDecoder(decoderName), integerParams);
    }

    // Only configuration can additionally confirm a Qualcomm-backed Dolby Vision decoder.
    static Map<String, Integer> forSupported(boolean qualcomm, Collection<String> integerParams) {
        Map<String, Integer> keys = new LinkedHashMap<>();
        for (Map.Entry<String, Integer> known : KNOWN.entrySet()) {
            if ((qualcomm || !isQualcommExt(known.getKey())) &&
                    containsIgnoreCase(integerParams, known.getKey())) {
                keys.put(known.getKey(), known.getValue());
            }
        }
        for (String param : integerParams) {
            if ((qualcomm || !isQualcommExt(param)) && !containsIgnoreCase(keys.keySet(), param)
                    && looksLikeLowLatencySwitch(param)) {
                keys.put(param, 1);
            }
        }
        return keys;
    }

    /** Whether a codec name is one of Qualcomm's, matched by prefix like the rest of the code. */
    static boolean isQualcommDecoder(String decoderName) {
        if (decoderName == null) {
            return false;
        }
        String lower = decoderName.toLowerCase(Locale.ROOT);
        for (String prefix : QUALCOMM_DECODER_PREFIXES) {
            if (lower.startsWith(prefix)) {
                return true;
            }
        }
        return false;
    }

    private static boolean isQualcommExt(String key) {
        return key.toLowerCase(Locale.ROOT).startsWith(QUALCOMM_EXT_PREFIX);
    }

    /**
     * Every known Snapdragon key except QUALCOMM_DECLARED_ONLY, set on Qualcomm decoders whether
     * or not they declare it.
     */
    static Map<String, Integer> qualcommKeys() {
        Map<String, Integer> keys = new LinkedHashMap<>();
        for (Map.Entry<String, Integer> known : KNOWN.entrySet()) {
            if (known.getKey().startsWith("vendor.qti-ext-") && !QUALCOMM_DECLARED_ONLY.contains(known.getKey())) {
                keys.put(known.getKey(), known.getValue());
            }
        }
        return keys;
    }

    /** The QUALCOMM_DECLARED_ONLY keys among a decoder's integer vendor parameters, for the log. */
    static List<String> declaredQualcommExtras(Collection<String> integerParams) {
        List<String> declared = new ArrayList<>();
        for (String key : QUALCOMM_DECLARED_ONLY) {
            if (containsIgnoreCase(integerParams, key)) {
                declared.add(key);
            }
        }
        return declared;
    }

    /**
     * Whether this MediaTek configure target is AV1, including Dolby Vision Profile 10 decoders
     * ({@code c2.mtk.dvav1*}) whose MIME type is {@code video/dolby-vision} rather than
     * {@code video/av01}.
     */
    static boolean isMediaTekAv1(String mimeType, String decoderName) {
        if ("video/av01".equals(mimeType)) {
            return true;
        }
        if (decoderName == null) {
            return false;
        }
        String lower = decoderName.toLowerCase(Locale.ROOT);
        return (lower.startsWith("c2.mtk.") || lower.startsWith("omx.mtk."))
                && (lower.contains("av1") || lower.contains("dvav1"));
    }

    /**
     * The whole MediaTek preset for a configure try, set by name whether or not the decoder lists
     * it: the shorter queues on try 0, the full preset after that. AV1 (and AV1 Dolby Vision) gets
     * only the switches (MEDIATEK_AV1) on every try: a MediaTek AV1 decoder on a Fire TV showed
     * rainbow colours for whole streams with the shorter queues and again with the full preset,
     * without reporting a single error and with no loss on the PC's side, so no fallback try ran
     * (issue 56).
     */
    static Map<String, Integer> mediaTekKeys(int tryNumber, String mimeType) {
        return mediaTekKeys(tryNumber, mimeType, null);
    }

    static Map<String, Integer> mediaTekKeys(int tryNumber, String mimeType, String decoderName) {
        if (isMediaTekAv1(mimeType, decoderName)) {
            return MEDIATEK_AV1;
        }
        return tryNumber == 0 ? MEDIATEK_SHORT : MEDIATEK;
    }

    static boolean isMediaTekDetectOnly(Collection<String> integerParams) {
        for (String key : MEDIATEK_DETECT_ONLY) {
            if (containsIgnoreCase(integerParams, key)) {
                return true;
            }
        }
        return false;
    }

    /**
     * The TV Codec2 decoder's own game keys, only for the full frame rate choice of MediaTek decoder
     * tuning: owners of TCL C6K TVs report the whole frame rate with them, in place of Android's
     * low-latency key and with the stream's rate as the operating rate (moonlight-android 1406;
     * Punktfunk's mtk-tv profile sends the same set). They stay out of Auto: on our MT9689 the
     * game mode raised decode time to 47 to 66 ms.
     */
    static final Map<String, Integer> MEDIATEK_TV_GAME;
    static {
        Map<String, Integer> keys = new LinkedHashMap<>();
        keys.put("vendor.mtk-codec2.game-mode", 1);
        keys.put("vendor.mtk-codec2.low-latency-mode", 1);
        MEDIATEK_TV_GAME = Collections.unmodifiableMap(keys);
    }

    /** A MediaTek Codec2 decoder. */
    static boolean isMediaTekCodec2(String decoderName) {
        return decoderName != null && decoderName.toLowerCase(Locale.ROOT).startsWith("c2.mtk.");
    }

    /**
     * Whether a MediaTek Codec2 decoder exposes the TV {@code vendor.mtk-codec2.*} parameter family
     * without any mobile {@code vendor.mtk.vdec.low-latency*} parameter. MediaTek Android TVs
     * (measured on MT9689 / Android 14) ignore the mobile {@code vendor.mtk.vdec.*} preset and
     * OMX {@code vdec-lowlatency}, while {@code KEY_OPERATING_RATE=32767} leaves {@code priority=-1}
     * instead of real-time {@code priority=0}.
     */
    static boolean isMediaTekTvCodec2(Collection<String> integerParams) {
        if (integerParams == null || integerParams.isEmpty()) {
            return false;
        }
        boolean hasMtkCodec2 = false;
        for (String param : integerParams) {
            String lower = param.toLowerCase(Locale.ROOT);
            if (lower.startsWith("vendor.mtk.vdec.low-latency")) {
                return false;
            }
            if (lower.startsWith("vendor.mtk-codec2.")) {
                hasMtkCodec2 = true;
            }
        }
        return hasMtkCodec2;
    }

    /**
     * Detects whether a decoder exposes a vendor low-latency capability parameter (for AV1
     * whitelisting and HEVC RFI when Android's {@code FEATURE_LowLatency} is absent), separate
     * from writable keys in {@link #forSupported}. Returns the matched parameter name or null.
     */
    static String detectLowLatencyParameter(String decoderName, Collection<String> integerParams) {
        if (integerParams == null || integerParams.isEmpty()) {
            return null;
        }
        for (String key : forSupported(decoderName, integerParams).keySet()) {
            if (isCoreSwitch(key)) {
                return key;
            }
        }
        return mediaTekTvLowLatencyIndicator(integerParams);
    }

    private static String mediaTekTvLowLatencyIndicator(Collection<String> integerParams) {
        if (!isMediaTekTvCodec2(integerParams)) {
            return null;
        }
        for (String param : integerParams) {
            if ("vendor.mtk-codec2.low-latency-mode".equalsIgnoreCase(param)) {
                return param;
            }
        }
        return null;
    }

    // XRing keys from KafuuChino657, qiin2333/moonlight-vplus #1062 (GPL-3.0). Kept out of KNOWN:
    // these are capabilities for an opt-in comparison, never automatic stream flags.
    static boolean isXringHevc(String decoder) {
        return "c2.xring.hevc.decoder".equalsIgnoreCase(decoder);
    }

    static List<String> xringHevcKeys(String decoder, Collection<String> integerParams) {
        if (!isXringHevc(decoder) || integerParams == null) {
            return Collections.emptyList();
        }
        List<String> keys = new ArrayList<>();
        for (String key : integerParams) {
            if ("vendor.xiaomi-hyperos.codec.boost.value".equals(key)
                    || "vendor.x.vdec.idr-output-immediately.value".equals(key)
                    || "vendor.x.ext.vdec.vpp.disabled.value".equals(key)) {
                keys.add(key);
            }
        }
        return keys;
    }

    /**
     * Declared low-latency vendor parameters for diagnostics and benchmark metadata: writable
     * switches from {@link #forSupported} plus any detection-only capability indicator,
     * excluding filtered hooks such as {@code vendor.START.*}.
     */
    static List<String> reportedCapabilities(String decoderName, Collection<String> integerParams) {
        List<String> caps = new ArrayList<>(forSupported(decoderName, integerParams).keySet());
        caps.addAll(xringHevcKeys(decoderName, integerParams));
        String tvIndicator = mediaTekTvLowLatencyIndicator(integerParams);
        if (tvIndicator != null && !containsIgnoreCase(caps, tvIndicator)) {
            caps.add(tvIndicator);
        }
        return caps;
    }

    static boolean isKnown(String key) {
        return containsIgnoreCase(KNOWN.keySet(), key);
    }

    /** Whether a decoder set up with this format was asked for its output fence. */
    static boolean asksForOutputFence(MediaFormat format) {
        return format.containsKey(SOFTWARE_OUTPUT_FENCE) || format.containsKey(OUTPUT_FENCE);
    }

    /**
     * Whether a decoder loses each picture's HDR10+ data at its fastest: newer Snapdragon ones do, once the output
     * fence and decode-order output are both on. They name both; an older one is not known to.
     */
    static boolean losesHdr10PlusWithFence(String decoderName, Collection<String> integerParams) {
        return integerParams != null && isQualcommDecoder(decoderName) && containsIgnoreCase(integerParams, PICTURE_ORDER) &&
                (containsIgnoreCase(integerParams, OUTPUT_FENCE) || containsIgnoreCase(integerParams, SOFTWARE_OUTPUT_FENCE));
    }

    /** Whether this format turns on both, see {@link #losesHdr10PlusWithFence}. */
    static boolean asksForFenceInDecodeOrder(MediaFormat format) {
        return asksForOutputFence(format) && format.containsKey(PICTURE_ORDER);
    }

    /**
     * Leaves out what makes a Snapdragon decoder give pictures out early, so that their HDR10+ data stays with them.
     * From Moonlight V+ (qiin2333/moonlight-vplus, GPL-3.0), commit 83e7c81e (#507).
     */
    @androidx.annotation.RequiresApi(android.os.Build.VERSION_CODES.Q)
    static void dropOutputFence(MediaFormat format) {
        for (String key : new String[] {SOFTWARE_OUTPUT_FENCE, OUTPUT_FENCE, OUTPUT_FENCE_TYPE}) format.removeKey(key);
    }

    /** The Exynos preset for the chip Android names ({@code Build.SOC_MODEL}; null below Android 12). */
    static Map<String, Integer> exynosKeys(String socModel) {
        return "s5e8835".equalsIgnoreCase(socModel) ? EXYNOS_1380 : EXYNOS;
    }

    /** Keys that only switch the low-latency mode itself, kept on the last fallback try. */
    static boolean isCoreSwitch(String key) {
        String lower = key.toLowerCase(Locale.ROOT);
        return lower.contains("low-latency") || lower.contains("lowlatency") || lower.contains("low_latency");
    }

    static boolean looksLikeLowLatencySwitch(String param) {
        String lower = param.toLowerCase(Locale.ROOT);
        if (!lower.startsWith("vendor.") || !isCoreSwitch(lower)) {
            return false;
        }
        // Skip inverted, status and ultra modes; ultra-low-latency trades stability for little gain.
        // Also skip Tencent START Cloud Gaming's app-specific vendor.START.* hook exposed on
        // MediaTek TVs: in exploratory debug-APK sweeps on TCL Smart TV Pro (MT9689, Android 14),
        // vendor.START.low-latency.enable=1 raised Codec2 output.delay from 24-25 to 40 and slowed
        // 1080p60 HEVC/AV1 decode (p50 and p95) and 4K60 HEVC median decode (client/docs/measurements.md).
        // (MediaTek TV's vendor.mtk-codec2.game-mode=1 is also intentionally not added: the driver
        // disables vendor.mtk-codec2.low-latency-mode ~1 s into the stream, pushing decode to 47-66 ms.)
        if (lower.startsWith("vendor.start.")
                || lower.contains("disable") || lower.contains("rdy") || lower.contains("ultra")
                || lower.contains("status") || lower.contains("support")) {
            return false;
        }
        return lower.endsWith(".enable") || lower.endsWith(".value") || lower.endsWith(".mode")
                || lower.endsWith(".req") || lower.endsWith("-req");
    }

    private static boolean containsIgnoreCase(Collection<String> values, String wanted) {
        for (String value : values) {
            if (value.equalsIgnoreCase(wanted)) {
                return true;
            }
        }
        return false;
    }
}

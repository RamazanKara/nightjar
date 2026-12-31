package com.limelight.preferences;

import android.content.Context;
import android.content.SharedPreferences;
import android.media.MediaCodecInfo;
import android.media.MediaCodecList;
import android.os.Build;
import android.preference.PreferenceManager;

import com.limelight.binding.video.DisplayFrameRatePolicy;
import com.limelight.binding.video.HdrPolicy;

/**
 * The simple settings layer: what the stream should favour, how much picture quality it may spend, and
 * whether HDR may be used. The choices are read and written through nightjar-policy's {@code simple_profile}
 * (see {@link SimpleProfileModel}); this class gathers this device's measured capabilities, reads the concrete
 * settings the app already has, and writes the profile back into them. Nothing here changes a stream until a
 * choice is made, so a user who never opens Settings keeps the defaults they had.
 */
public final class SimpleProfile {
    /** What the stream should favour: smoothest, balanced or lowest-delay. */
    static final String SMOOTHNESS = "simple_smoothness";
    /** Picture quality: auto, best or save-data. */
    static final String PICTURE = "simple_picture";
    /** HDR: auto or off. */
    static final String HDR = "simple_hdr";
    /** The player's variable-refresh-rate opt-in before a Smoothest choice turned VRR off, and what the
     *  simple layer last wrote, so turning Balanced back on restores it. */
    static final String VRR_OPT_IN = "simple_vrr_opt_in";
    static final String VRR_LAST = "simple_vrr_last";
    /** The values a row can take, in the order of its picker. */
    static final String[] SMOOTHNESS_VALUES = {"auto", "smoothest", "balanced", "lowest-delay"};
    static final String[] PICTURE_VALUES = {"auto", "best", "save-data"};
    static final String[] HDR_VALUES = {"auto", "off"};

    private SimpleProfile() { }

    /** The choice stored for {@code key}, or the recommended one when nothing (valid) is stored. */
    static String read(SharedPreferences prefs, String key) {
        if (SMOOTHNESS.equals(key)) {
            return known(prefs.getString(key, "auto"), SMOOTHNESS_VALUES, "auto");
        }
        if (PICTURE.equals(key)) {
            return known(prefs.getString(key, "auto"), PICTURE_VALUES, "auto");
        }
        if (HDR.equals(key)) {
            return known(prefs.getString(key, "auto"), HDR_VALUES, "auto");
        }
        return "auto";
    }

    private static String known(String value, String[] values, String fallback) {
        for (String offered : values) if (offered.equals(value)) return value;
        return fallback;
    }

    private static SimpleProfileModel.Capabilities cachedCapabilities;
    /**
     * The device's hardware decoders: Android's list does not change while the app runs, so it is read
     * once for the process, on a worker when the Settings screen opens, and not on every resume.
     */
    private static volatile Codecs cachedCodecs;

    /** Drops the measured capabilities: Settings resumes, a stored preference changes, or a choice
     *  is applied; the rows then share one fresh decoder scan for that visit. */
    static void forgetCapabilities() { cachedCapabilities = null; }

    /** Reads the decoder list on a worker thread, so the first Settings screen meets it ready. */
    static void warmCapabilities() {
        if (cachedCodecs != null) return;
        Thread scan = new Thread(SimpleProfile::codecs, "decoder-scan");
        scan.setDaemon(true);
        scan.start();
    }

    /** Tests only: a device's decoder list does not change while the app runs. */
    static void forgetCodecs() {
        cachedCodecs = null;
    }

    /** What this device and its paired PCs measured, for the mapping. Cached until a stored
     *  preference changes or Settings resumes, so one visit shares one decoder scan. */
    static SimpleProfileModel.Capabilities capabilities(Context context) {
        if (cachedCapabilities != null) return cachedCapabilities;
        android.view.Display display = PreferenceConfiguration.activeDisplay(context);
        int refresh = display == null ? 60 : DisplayFrameRatePolicy.streamFrameRate(
                DisplayFrameRatePolicy.maxRefreshRate(display));
        String nativeResolution = PreferenceConfiguration.nativeResolution(context);
        int width = 1280, height = 720;
        if (nativeResolution != null) {
            width = PreferenceConfiguration.getWidthFromResolutionString(nativeResolution);
            height = PreferenceConfiguration.getHeightFromResolutionString(nativeResolution);
        }
        boolean hdr = display != null && HdrPolicy.offersHdr10(context, display);
        // VRR stays the player's opt-in. Balanced, Smoothest, and Low delay turn it off in the
        // settings; the opt-in key keeps the value Auto restores, including after the player changed
        // VRR in Display.
        SharedPreferences prefs = PreferenceManager.getDefaultSharedPreferences(context);
        boolean offered = DisplayFrameRatePolicy.vrrOffered(context);
        boolean currentVrr = prefs.getBoolean(PreferenceConfiguration.VRR_PREF_STRING, false);
        boolean lastWritten = prefs.getBoolean(VRR_LAST, currentVrr);
        boolean optIn = prefs.contains(VRR_OPT_IN) ? prefs.getBoolean(VRR_OPT_IN, false) : lastWritten;
        if (currentVrr != lastWritten) optIn = currentVrr;
        boolean vrr = offered && optIn;
        Codecs codecs = codecs();
        // The PCs' HDR and codec offers are settled when a stream negotiates; the settings screen does
        // not know them, and leaving them unknown never rules anything out.
        SimpleProfileModel.Capabilities capabilities = new SimpleProfileModel.Capabilities(width, height,
                refresh, hdr, vrr, true, codecs.hevc, codecs.av1, codecs.hdr,
                null, null, null);
        cachedCapabilities = capabilities;
        return capabilities;
    }

    /** Whether this screen can show HDR10 at all; the simple HDR row shows only then. */
    static boolean hdrOffered(Context context) {
        android.view.Display display = PreferenceConfiguration.activeDisplay(context);
        return display != null && HdrPolicy.offersHdr10(context, display);
    }

    /** First start uses the same HDR decision as choosing Auto. Skip the decoder scan on SDR screens. */
    static boolean automaticHdr(Context context) {
        if (PreferenceConfiguration.isShieldAtvFirmwareWithBrokenHdr()
                || !com.limelight.nvstream.jni.NightjarJni.isAvailable() || !hdrOffered(context)) return false;
        SimpleProfileModel.Values values = SimpleProfileModel.values("auto", "auto", "auto", capabilities(context));
        return values != null && values.hdr;
    }

    static final class Codecs {
        boolean hevc, av1, hdr;
    }

    /**
     * The hardware decoders this device has, from what Android lists. No vendor or model is consulted; a codec
     * counts only when a decoder that is not software supports it, and HDR only when that decoder's profile is a
     * 10-bit HDR one. The decoder benchmark is a decode time, not a sustained rate, so it does not cap the stream.
     */
    static Codecs codecs() {
        Codecs known = cachedCodecs;
        if (known != null) return known;
        synchronized (SimpleProfile.class) {
            if (cachedCodecs == null) rememberCodecs(scanCodecs());
            // A read that failed is not kept: the next visit asks Android again.
            return cachedCodecs != null ? cachedCodecs : new Codecs();
        }
    }

    /** Keeps a decoder list for the rest of the run; a failed read (null) is retried on the next visit. */
    static Codecs rememberCodecs(Codecs scanned) {
        if (scanned != null) cachedCodecs = scanned;
        return scanned != null ? scanned : new Codecs();
    }

    /** The decoder list, or null when Android would not list it. */
    private static Codecs scanCodecs() {
        Codecs codecs = new Codecs();
        try {
            MediaCodecList list = new MediaCodecList(MediaCodecList.REGULAR_CODECS);
            for (MediaCodecInfo info : list.getCodecInfos()) {
                if (info.isEncoder() || !hardware(info)) continue;
                String[] types = info.getSupportedTypes();
                for (String type : types) {
                    if ("video/hevc".equals(type)) codecs.hevc = true;
                    else if ("video/av01".equals(type)) codecs.av1 = true;
                    else continue;
                    if (!codecs.hdr && hdr10(info, type)) codecs.hdr = true;
                }
            }
        } catch (RuntimeException e) {
            com.limelight.LimeLog.warning("Simple settings: the decoder list could not be read: " + e);
            return null;
        }
        return codecs;
    }

    private static boolean hardware(MediaCodecInfo info) {
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.Q) return info.isHardwareAccelerated();
        String name = info.getName().toLowerCase(java.util.Locale.ROOT);
        return !name.startsWith("omx.google.") && !name.startsWith("c2.android.") && !name.contains("software");
    }

    private static boolean hdr10(MediaCodecInfo info, String mime) {
        try {
            for (MediaCodecInfo.CodecProfileLevel level : info.getCapabilitiesForType(mime).profileLevels) {
                if (HdrPolicy.isHdr10Profile(mime, level.profile)) return true;
            }
        } catch (RuntimeException ignored) {
            // A decoder that does not answer for this codec does not count for it.
        }
        return false;
    }

    /** The simple choices these settings are, {smoothness, picture, hdr}; null for Custom. */
    static String[] chosen(Context context) {
        return SimpleProfileModel.chosen(capabilities(context), current(context));
    }

    /**
     * Whether the stream's settings are what Recommended writes with its three choices on Auto: none of them is the
     * player's own. False as well when the model cannot answer.
     */
    public static boolean allAuto(Context context) {
        String[] chosen = chosen(context);
        if (chosen == null) return false;
        for (String choice : chosen) {
            if (!"auto".equals(choice)) return false;
        }
        return true;
    }

    /**
     * The choice {@code key} currently matches on its own, or {@code null} when that row's
     * advanced settings match none of its choices (so only that row reads as Custom).
     */
    static String rowChoice(Context context, String key) {
        SharedPreferences prefs = PreferenceManager.getDefaultSharedPreferences(context);
        SimpleProfileModel.Capabilities caps = capabilities(context);
        SimpleProfileModel.Current cur = current(context);
        if (HDR.equals(key)) {
            String[] all = SimpleProfileModel.chosen(caps, cur);
            return all != null ? all[2] : effectiveHdr(prefs);
        }
        if (SMOOTHNESS.equals(key)) {
            String stored = read(prefs, SMOOTHNESS);
            SimpleProfileModel.Values wanted = SimpleProfileModel.values(stored, "auto", "off", caps);
            // Settings stored while Low latency was the default keep it, and still read as Auto
            // (simple_profile::values_beside).
            boolean keptLatency = "auto".equals(stored) && FramePacingChoice.LATENCY.equals(cur.pacing);
            return wanted != null && matchesSmoothness(wanted, cur, keptLatency) ? stored : null;
        }
        if (PICTURE.equals(key)) {
            String stored = read(prefs, PICTURE);
            SimpleProfileModel.Values wanted = SimpleProfileModel.values("auto", stored, "off", caps);
            return wanted != null && matchesPicture(wanted, cur) ? stored : null;
        }
        return null;
    }

    private static boolean matchesSmoothness(SimpleProfileModel.Values wanted, SimpleProfileModel.Current cur,
                                             boolean keptLatency) {
        if (cur.pacing == null || !wanted.pacing.equals(cur.pacing) && !keptLatency) return false;
        if (wanted.vrr != cur.vrr) return false;
        if (cur.fractionalVsync != null && wanted.fractionalVsync != cur.fractionalVsync) return false;
        return wanted.latencySwitches == cur.latencySwitches
                && wanted.reduceRefresh == cur.reduceRefresh
                && wanted.contentRate == cur.contentRate;
    }

    private static boolean matchesPicture(SimpleProfileModel.Values wanted, SimpleProfileModel.Current cur) {
        if (cur.adaptiveQuality == null || !wanted.adaptiveQuality.equals(cur.adaptiveQuality)) return false;
        boolean bitrateMatches = wanted.bitrateMilli == 1000
                ? cur.bitrateMilli == null
                : (cur.bitrateMilli != null && cur.bitrateMilli == wanted.bitrateMilli);
        return bitrateMatches
                && wanted.codec.equals(cur.codec)
                && wanted.adaptiveBitrate == cur.adaptiveBitrate;
    }

    /** {@code key} is Custom when the settings match no choice of the row. */
    static boolean custom(Context context, String key) {
        return rowChoice(context, key) == null;
    }

    /** The HDR choice the stream is using: Auto while its switch asks for HDR, Off while it does not. */
    static String effectiveHdr(SharedPreferences prefs) {
        boolean streamed = prefs.getBoolean(PreferenceConfiguration.ENABLE_HDR_PREF_STRING,
                PreferenceConfiguration.DEFAULT_ENABLE_HDR)
                && !PreferenceConfiguration.isShieldAtvFirmwareWithBrokenHdr();
        return streamed ? "auto" : "off";
    }

    /** Applies {@code value} to {@code key}, keeping the other two choices. */
    static boolean apply(Context context, String key, String value) {
        SharedPreferences prefs = PreferenceManager.getDefaultSharedPreferences(context);
        // The settings may equal a profile the stored choices do not name (a profile the player
        // matched by hand, or the app's defaults): a change starts from what the rows show.
        String smoothness = rowChoice(context, SMOOTHNESS);
        if (smoothness == null) smoothness = read(prefs, SMOOTHNESS);
        String picture = rowChoice(context, PICTURE);
        if (picture == null) picture = read(prefs, PICTURE);
        // A pick in one row keeps the stream's own HDR choice: only the HDR row may change it.
        String hdr = rowChoice(context, HDR);
        if (hdr == null) hdr = effectiveHdr(prefs);
        if (SMOOTHNESS.equals(key)) smoothness = value;
        else if (PICTURE.equals(key)) picture = value;
        else if (HDR.equals(key)) hdr = value;
        else return false;
        return apply(context, prefs, smoothness, picture, hdr, key);
    }

    /** Writes the recommended profile: the one "Back to recommended" takes. */
    public static boolean applyRecommended(Context context) {
        SimpleProfileModel.Capabilities caps = capabilities(context);
        String[] recommended = SimpleProfileModel.recommended(caps);
        if (recommended == null) return false;
        return apply(context, PreferenceManager.getDefaultSharedPreferences(context),
                recommended[0], recommended[1], recommended[2], null);
    }

    /**
     * Writes either the full recommended profile ({@code scopeKey == null}) or only the keys
     * belonging to one Recommended row so changing HDR or Stream smoothness never silently wipes
     * a user's manual bitrate, resolution, or frame rate (Rubylight #184).
     */
    private static boolean apply(Context context, SharedPreferences prefs, String smoothness, String picture,
                                 String hdr, String scopeKey) {
        SimpleProfileModel.Capabilities caps = capabilities(context);
        SimpleProfileModel.Values values = SimpleProfileModel.values(smoothness, picture, hdr, caps);
        String nativeResolution = PreferenceConfiguration.nativeResolution(context);
        if (values == null || nativeResolution == null) return false;
        boolean full = scopeKey == null;
        boolean writeSmoothness = full || SMOOTHNESS.equals(scopeKey);
        boolean writePicture = full || PICTURE.equals(scopeKey);
        boolean writeHdr = full || HDR.equals(scopeKey);

        SharedPreferences.Editor editor = prefs.edit()
                .putString(SMOOTHNESS, smoothness)
                .putString(PICTURE, picture)
                .putString(HDR, hdr);

        String defaultFps = Integer.toString(values.fps == null ? caps.refreshHz : values.fps);
        if (full || !prefs.contains(PreferenceConfiguration.RESOLUTION_PREF_STRING)) {
            editor.putString(PreferenceConfiguration.RESOLUTION_PREF_STRING, nativeResolution)
                    .putBoolean(PreferenceConfiguration.RESOLUTION_FOLLOWS_SCREEN_PREF_STRING, true);
        }
        if (full || !prefs.contains(PreferenceConfiguration.FPS_PREF_STRING)) {
            editor.putString(PreferenceConfiguration.FPS_PREF_STRING, defaultFps)
                    .putString(TipSettings.AUTO_FPS, defaultFps);
        }

        if (writeSmoothness) {
            // Android's stored value for the Smoothest pacing is "smoothness" (FramePacingChoice).
            String pacing = "smoothest".equals(values.pacing) ? "smoothness" : values.pacing;
            // Remember the player's VRR before Balanced/Smoothest/Low delay turns it off; Auto
            // restores it, also after the player changed VRR in Display since the last choice.
            boolean currentVrr = prefs.getBoolean(PreferenceConfiguration.VRR_PREF_STRING, false);
            boolean lastWritten = prefs.getBoolean(VRR_LAST, currentVrr);
            boolean optIn = prefs.contains(VRR_OPT_IN) ? prefs.getBoolean(VRR_OPT_IN, false) : lastWritten;
            if (currentVrr != lastWritten) optIn = currentVrr;
            boolean writeVrr = values.vrr && DisplayFrameRatePolicy.vrrOffered(context);
            editor.putString(PreferenceConfiguration.FRAME_PACING_PREF_STRING, pacing)
                    .putString(TipSettings.AUTO_PACING, "auto".equals(smoothness) ? pacing : null)
                    .putBoolean(PreferenceConfiguration.VRR_PREF_STRING, writeVrr)
                    .putBoolean(PreferenceConfiguration.FRACTIONAL_VSYNC_PREF_STRING, values.fractionalVsync)
                    .putBoolean(VRR_OPT_IN, optIn)
                    .putBoolean(VRR_LAST, writeVrr)
                    .putBoolean("checkbox_reduce_refresh_rate", values.reduceRefresh)
                    .putBoolean(PreferenceConfiguration.CONTENT_RATE_FRAME_RATE_PREF_STRING, values.contentRate);
            // Phone performance hints is opt-in and off by default,
            // so Recommended profiles do not turn it on behind the player's back.
        }

        if (writePicture) {
            String activeResolution = full ? nativeResolution
                    : prefs.getString(PreferenceConfiguration.RESOLUTION_PREF_STRING, nativeResolution);
            String activeFps = full ? defaultFps
                    : prefs.getString(PreferenceConfiguration.FPS_PREF_STRING, defaultFps);
            int bitrate = PreferenceConfiguration.getDefaultBitrate(activeResolution, activeFps) * values.bitrateMilli / 1000;
            // Lower it sooner that Save data wrote, before this choice replaces it.
            boolean saveDataLowering = "save-data".equals(prefs.getString(PICTURE, null))
                    && AutoBitrateChoice.SOONER.equals(AutoBitrateChoice.read(prefs));
            editor.putInt(PreferenceConfiguration.BITRATE_PREF_STRING, bitrate)
                    .putBoolean(PreferenceConfiguration.BITRATE_USER_SET_PREF_STRING, values.bitrateMilli != 1000)
                    .putString(PreferenceConfiguration.VIDEO_FORMAT_PREF_STRING, codec(values.codec))
                    .putString("adaptive_quality_mode", "save-power".equals(values.adaptiveQuality) ? "battery" : "off");
            // A choice that turns Nightjar's own lowering on (Save data) sets Lower bitrate to Lower it sooner, and one
            // that leaves Save data takes that back to The PC decides. The page does not show that row, so every other
            // choice leaves it (an earlier Never: keep my bitrate too).
            if (values.adaptiveBitrate || saveDataLowering) {
                editor.putString(AutoBitrateChoice.SETTINGS_KEY,
                                values.adaptiveBitrate ? AutoBitrateChoice.SOONER : AutoBitrateChoice.PC)
                        .remove(AutoBitrateChoice.RETIRED_BUSY).remove(AutoBitrateChoice.RETIRED_LOST)
                        .remove(AutoBitrateChoice.RETIRED_KEEP);
            }
        }

        // Persist the effective HDR switch without flipping it when another row was picked.
        if (writeHdr) {
            if ("auto".equals(hdr)) editor.putBoolean(TipSettings.AUTO_HDR, values.hdr);
            else editor.remove(TipSettings.AUTO_HDR);
        }
        editor.putBoolean(PreferenceConfiguration.ENABLE_HDR_PREF_STRING,
                writeHdr ? values.hdr
                        : prefs.getBoolean(PreferenceConfiguration.ENABLE_HDR_PREF_STRING,
                                PreferenceConfiguration.DEFAULT_ENABLE_HDR));
        if (full) {
            editor.putString(PreferenceConfiguration.RTX_HDR_PREF_STRING, HostStreamProfile.RTX_ENHANCE_HOST)
                    .putString(PreferenceConfiguration.RTX_VIDEO_PREF_STRING, HostStreamProfile.RTX_ENHANCE_HOST);
        }

        editor.apply();
        cachedCapabilities = null;
        if (writePicture) {
            AutoBitrateChoice.clearPcChoices(context);
        }
        return true;
    }

    private static String codec(String codec) {
        if ("hevc".equals(codec)) return "forceh265";
        if ("av1".equals(codec)) return "forceav1";
        if ("h264".equals(codec)) return "neverh265";
        return "auto";
    }

    /** The stream's current advanced settings, as the mapping compares them. */
    static SimpleProfileModel.Current current(Context context) {
        SharedPreferences prefs = PreferenceManager.getDefaultSharedPreferences(context);
        android.view.Display display = PreferenceConfiguration.activeDisplay(context);
        int panelRate = display == null ? 60 : DisplayFrameRatePolicy.streamFrameRate(
                DisplayFrameRatePolicy.maxRefreshRate(display));
        String nativeResolution = PreferenceConfiguration.nativeResolution(context);
        String storedResolution = prefs.getString(PreferenceConfiguration.RESOLUTION_PREF_STRING,
                PreferenceConfiguration.DEFAULT_RESOLUTION);
        boolean nativeSize = nativeResolution != null && (prefs.getBoolean(
                PreferenceConfiguration.RESOLUTION_FOLLOWS_SCREEN_PREF_STRING, false) ||
                nativeResolution.equals(storedResolution));
        int storedFps;
        try {
            storedFps = Integer.parseInt(prefs.getString(PreferenceConfiguration.FPS_PREF_STRING,
                    PreferenceConfiguration.DEFAULT_FPS));
        } catch (NumberFormatException e) {
            storedFps = panelRate;
        }
        Integer fps = storedFps == panelRate ? null : storedFps;
        String pacing = pacing(FramePacingChoice.read(prefs));
        // Phone performance hints is opt-in (off by default in preferences.xml and PreferenceReader),
        // so its state does not mark the Recommended Smoothness row as Custom.
        boolean latencySwitches = true;
        Integer bitrateMilli = null;
        if (prefs.getBoolean(PreferenceConfiguration.BITRATE_USER_SET_PREF_STRING, false)) {
            String res = (nativeSize && nativeResolution != null) ? nativeResolution
                    : storedResolution.contains("x") ? storedResolution : PreferenceConfiguration.DEFAULT_RESOLUTION;
            int defaultBitrate = PreferenceConfiguration.getDefaultBitrate(res, Integer.toString(storedFps));
            int stored = prefs.getInt(PreferenceConfiguration.BITRATE_PREF_STRING, defaultBitrate);
            bitrateMilli = defaultBitrate <= 0 ? null : (int) Math.round(stored * 1000.0 / defaultBitrate);
        }
        String storedCodec = prefs.getString(PreferenceConfiguration.VIDEO_FORMAT_PREF_STRING,
                PreferenceConfiguration.DEFAULT_VIDEO_FORMAT);
        // PyroWave has no simple profile: H.264 cannot match one either, so those settings read as Custom.
        String codec = "auto".equals(storedCodec) ? "auto" : "forceh265".equals(storedCodec) ? "hevc"
                : "forceav1".equals(storedCodec) ? "av1" : "h264";
        String qualityMode = prefs.getString("adaptive_quality_mode", "off");
        String quality = "battery".equals(qualityMode) ? "save-power" : "off".equals(qualityMode) ? "off" : null;
        boolean vrr = DisplayFrameRatePolicy.vrrOffered(context)
                && prefs.getBoolean(PreferenceConfiguration.VRR_PREF_STRING, false);
        // The stream and this row read the same switch, seeded from Auto only on a fresh install.
        boolean hdr = prefs.getBoolean(PreferenceConfiguration.ENABLE_HDR_PREF_STRING,
                PreferenceConfiguration.DEFAULT_ENABLE_HDR)
                && !PreferenceConfiguration.isShieldAtvFirmwareWithBrokenHdr();
        boolean fractionalVsync = prefs.getBoolean(PreferenceConfiguration.FRACTIONAL_VSYNC_PREF_STRING,
                PreferenceConfiguration.DEFAULT_FRACTIONAL_VSYNC);
        return new SimpleProfileModel.Current(nativeSize, fps, pacing,
                vrr, null, fractionalVsync, latencySwitches,
                true, false, true,
                prefs.getBoolean("checkbox_reduce_refresh_rate", false),
                prefs.getBoolean(PreferenceConfiguration.CONTENT_RATE_FRAME_RATE_PREF_STRING, false),
                bitrateMilli, codec, hdr,
                AutoBitrateChoice.SOONER.equals(AutoBitrateChoice.read(prefs)), quality,
                read(prefs, SMOOTHNESS), read(prefs, PICTURE), read(prefs, HDR));
    }

    private static String pacing(String choice) {
        switch (choice) {
            case FramePacingChoice.LATENCY: return "latency";
            case FramePacingChoice.BALANCED: return "balanced";
            case FramePacingChoice.SMOOTHNESS: return "smoothest";
            default: return null;
        }
    }
}

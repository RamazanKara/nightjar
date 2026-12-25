package com.limelight.preferences;

import android.content.Context;
import android.view.Display;

import com.limelight.R;
import com.limelight.binding.video.DisplayModeChoice;
import com.limelight.computers.HostCapabilityCache;
import com.limelight.tips.TipCalls;

import org.json.JSONException;
import org.json.JSONObject;

import java.util.ArrayList;
import java.util.Arrays;
import java.util.List;

/**
 * The settings a stream tip ({@link com.limelight.tips.TipCalls}) compares and changes. It writes one value of one PC's
 * own layer, the one {@link HostStreamSettings} edits, and can put back exactly what stood there, a value or none.
 */
public final class TipSettings {
    /** The values a tip changes, and those that influence what it compares. */
    private static final HostStreamProfile.Field[] FIELDS = {
            HostStreamProfile.Field.CODEC, HostStreamProfile.Field.BITRATE, HostStreamProfile.Field.REFRESH,
            HostStreamProfile.Field.PACING, HostStreamProfile.Field.HDR, HostStreamProfile.Field.RESOLUTION,
            HostStreamProfile.Field.VRR, HostStreamProfile.Field.HDR_FORMAT, HostStreamProfile.Field.SDR_10BIT,
            HostStreamProfile.Field.YUV444, HostStreamProfile.Field.UPSCALING, HostStreamProfile.Field.FRAME_WARP,
            HostStreamProfile.Field.VULKAN_RENDER, HostStreamProfile.Field.FRAME_GENERATION};
    static final int[] PACINGS = {
            PreferenceConfiguration.FRAME_PACING_MIN_LATENCY, PreferenceConfiguration.FRAME_PACING_BALANCED,
            PreferenceConfiguration.FRAME_PACING_CAP_FPS, PreferenceConfiguration.FRAME_PACING_MAX_SMOOTHNESS};
    /** The tips' names for the pacings, in the same order. */
    private static final String[] PACING_NAMES = {"latency", "balanced", "capped", "smoothest"};

    /** The bits of a PC's {@code ServerCodecModeSupport}, as nightjar-core's sdp.rs names them. */
    private static final int HOST_H264 = 0x1, HOST_HEVC = 0x100, HOST_HEVC_10BIT = 0x200, HOST_AV1 = 0x10000,
            HOST_AV1_10BIT = 0x20000;

    private TipSettings() { }

    /** What a change replaced: this PC's one value before it, which may be none, and the value written. */
    public static final class Undo {
        public final String pc;
        final HostStreamProfile.Field field;
        /** {@link HostStreamProfile#serialize} of a set with only this field. */
        final String before, written;

        private Undo(String pc, HostStreamProfile.Field field, String before, String written) {
            this.pc = pc;
            this.field = field;
            this.before = before;
            this.written = written;
        }

        /** As kept by the stream tips' file; null for none or one this version cannot read. */
        public static Undo of(JSONObject json) {
            if (json == null) return null;
            try {
                return new Undo(json.getString("pc"), HostStreamProfile.Field.valueOf(json.getString("field")),
                        json.getString("before"), json.getString("written"));
            } catch (JSONException | IllegalArgumentException e) {
                return null;
            }
        }

        public JSONObject json() throws JSONException {
            return new JSONObject().put("pc", pc).put("field", field.name()).put("before", before).put("written", written);
        }
    }

    /** The {@link FramePacingChoice} each of them stands for. */
    private static final String[] PACING_CHOICES = {FramePacingChoice.LATENCY, FramePacingChoice.BALANCED,
            FramePacingChoice.CAP_FPS, FramePacingChoice.SMOOTHNESS};

    /**
     * The tips' name for a stream's pacing; {@code other} while Variable refresh rate leaves none to choose, and
     * for Ultra low latency: whoever picks that has decided already.
     */
    public static String pacing(PreferenceConfiguration config) {
        for (int i = 0; i < PACINGS.length; i++) {
            if (!config.vrr && !config.ultraLowLatency && PACINGS[i] == config.framePacing) return PACING_NAMES[i];
        }
        return "other";
    }

    /** The settings in force for a PC without any game's own, on the network and screen a stream started on. */
    public static PreferenceConfiguration forPc(Context context, String pcUuid, StreamLayers.Network network,
                                                StreamScreen screen) {
        return PreferenceConfiguration.readPreferences(context, pcUuid, HostCapabilityCache.load(context, pcUuid),
                null, 0, network, screen);
    }

    /**
     * A mark of the settings a tip compares and of those that influence them: equal marks, equal settings. A setting
     * added later is left out while it is off, so that what streams measured before the update still counts.
     */
    public static String mark(PreferenceConfiguration config) {
        return TipCalls.mark("settings", String.valueOf(config.videoFormat),
                config.resolutionFollowsScreen ? "screen" : config.width + "x" + config.height,
                config.fps + "/" + config.launchRefreshRateX100,
                config.automaticBitrate ? "auto" : String.valueOf(config.bitrate), String.valueOf(config.mobileBitrateLimit),
                pacing(config), String.valueOf(config.lowLatencyReleaseMode), String.valueOf(config.reduceRefreshRate),
                config.enableHdr + "/" + config.hdrFormat + "/" + config.enableSdr10Bit + "/" + config.enableYuv444,
                config.autoBitrate + "/" + config.keepBitrate, String.valueOf(config.adaptiveQualityMode),
                String.valueOf(config.thermalProtection), String.valueOf(config.vulkanRender),
                String.valueOf(config.frameWarp) + (config.frameGeneration.on() ? "/" + config.frameGeneration.value : ""),
                String.valueOf(config.upscalingMode));
    }

    /** Whether the game brought a value of its own for one of these: its stream does not show what the PC's settings do. */
    public static boolean gameSetsOne(StreamLayers.Result layers) {
        if (layers == null) return false;
        for (HostStreamProfile.Field field : FIELDS) {
            if (layers.source(field) == StreamLayers.Source.GAME) return true;
        }
        return false;
    }

    /** The codecs both this device's hardware and a PC with these {@code ServerCodecModeSupport} bits can use. */
    public static List<String> codecs(int hostModes, boolean hdr) {
        SimpleProfile.Codecs device = SimpleProfile.codecs();
        List<String> both = new ArrayList<>();
        if (!hdr && (hostModes & HOST_H264) != 0) both.add("h264");
        if (device.hevc && (hostModes & (hdr ? HOST_HEVC_10BIT : HOST_HEVC)) != 0) both.add("hevc");
        if (device.av1 && (hostModes & (hdr ? HOST_AV1_10BIT : HOST_AV1)) != 0) both.add("av1");
        return both;
    }

    /** What can be suggested for a PC on the network and screen of {@code context} now, but for what only a stream knows. */
    public static TipCalls.Here here(Context context, String pcUuid) {
        PreferenceConfiguration config = forPc(context, pcUuid, null, null);
        TipCalls.Here here = new TipCalls.Here();
        here.settings = mark(config);
        int panel = Math.round(PreferenceConfiguration.panelMaxRefreshRate(context));
        for (String preset : context.getResources().getStringArray(R.array.fps_values)) {
            int rate = Integer.parseInt(preset);
            // As the setting offers them: 119 Hz shows 120 pictures a second.
            if (rate <= 60 || panel >= rate - 2) here.frameRates.add(rate);
        }
        if (panel > 0 && !here.frameRates.contains(panel)) here.frameRates.add(panel);
        here.screenHz.addAll(screenHz(PreferenceConfiguration.activeDisplay(context)));
        here.vrr = config.vrr;
        if (!config.vrr) here.pacings.addAll(Arrays.asList(PACING_NAMES));
        here.usualKbps = config.automaticBitrateKbps();
        return here;
    }

    private static List<Integer> screenHz(Display display) {
        if (display == null) return new ArrayList<>();
        List<DisplayModeChoice.Mode> modes = new ArrayList<>();
        for (Display.Mode mode : display.getSupportedModes()) modes.add(choice(mode));
        return screenHz(choice(display.getMode()), modes);
    }

    private static DisplayModeChoice.Mode choice(Display.Mode mode) {
        return new DisplayModeChoice.Mode(mode.getPhysicalWidth(), mode.getPhysicalHeight(), mode.getRefreshRate());
    }

    /** The refresh rates a stream can have without a smaller picture: those of the modes as large as the current one. */
    static List<Integer> screenHz(DisplayModeChoice.Mode current, List<DisplayModeChoice.Mode> modes) {
        List<Integer> rates = new ArrayList<>();
        rates.add(Math.round(current.refreshHz));
        for (DisplayModeChoice.Mode mode : modes) {
            int rate = Math.round(mode.refreshHz);
            if (mode.width == current.width && mode.height == current.height && !rates.contains(rate)) rates.add(rate);
        }
        return rates;
    }

    /** Writes the change into the PC's own settings. Null when it cannot be written; then nothing changed. */
    public static Undo apply(Context context, String pcUuid, TipCalls.Change change) {
        HostStreamProfile value = new HostStreamProfile();
        HostStreamProfile.Field field = fill(value, change);
        if (field == null) return null;
        HostStreamProfile own = own(context, pcUuid);
        Undo undo = new Undo(pcUuid, field, only(field, own), only(field, value));
        own.take(field, value);
        return own.saveNow(context, pcUuid) ? undo : null;
    }

    /**
     * Whether the value a change wrote is still the PC's own. A later change by hand is the player's, and stays.
     */
    public static boolean stands(Context context, Undo undo) {
        return only(undo.field, own(context, undo.pc)).equals(undo.written);
    }

    /** Puts back what the change replaced, if its value still stands. False when that could not be written. */
    public static boolean restore(Context context, Undo undo) {
        if (!stands(context, undo)) return true;
        HostStreamProfile own = own(context, undo.pc);
        own.take(undo.field, HostStreamProfile.deserializeLenient(undo.before));
        return own.saveNow(context, undo.pc);
    }

    /** Whether {@code undo} is about the same setting of the same PC as this change. */
    public static boolean covers(Undo undo, String pcUuid, TipCalls.Change change) {
        return undo != null && undo.pc.equals(pcUuid) && undo.field == fill(new HostStreamProfile(), change);
    }

    private static HostStreamProfile own(Context context, String pcUuid) {
        return HostStreamProfile.deserializeLenient(HostStreamProfile.raw(context, pcUuid));
    }

    private static String only(HostStreamProfile.Field field, HostStreamProfile from) {
        HostStreamProfile one = new HostStreamProfile();
        one.take(field, from);
        return one.serialize();
    }

    /** The change's new value in {@code value}, and its field; null for a change this version does not know. */
    private static HostStreamProfile.Field fill(HostStreamProfile value, TipCalls.Change change) {
        try {
            switch (change.setting) {
                case "codec":
                    value.codec = codec(String.valueOf(change.to));
                    return value.codec == null ? null : HostStreamProfile.Field.CODEC;
                case "bitrate":
                    value.bitrate = HostStreamProfile.requireRange(((Number) change.to).intValue(), 500,
                            HostStreamProfile.MAX_BITRATE_KBPS);
                    return HostStreamProfile.Field.BITRATE;
                case "frame_rate":
                    value.refreshRateX100 = HostStreamProfile.requireRange(((Number) change.to).intValue() * 100, 100, 100000);
                    return HostStreamProfile.Field.REFRESH;
                case "pacing":
                    int at = Arrays.asList(PACING_NAMES).indexOf(String.valueOf(change.to));
                    if (at < 0) return null;
                    value.pacing = PACING_CHOICES[at];
                    return HostStreamProfile.Field.PACING;
                case "hdr":
                    value.hdr = (Boolean) change.to;
                    return HostStreamProfile.Field.HDR;
                default:
                    return null;
            }
        } catch (ClassCastException | IllegalArgumentException e) {
            return null;
        }
    }

    private static PreferenceConfiguration.FormatOption codec(String name) {
        switch (name) {
            case "h264": return PreferenceConfiguration.FormatOption.FORCE_H264;
            case "hevc": return PreferenceConfiguration.FormatOption.FORCE_HEVC;
            case "av1": return PreferenceConfiguration.FormatOption.FORCE_AV1;
            default: return null;
        }
    }
}

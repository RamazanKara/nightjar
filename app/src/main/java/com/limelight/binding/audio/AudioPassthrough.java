package com.limelight.binding.audio;

import android.annotation.SuppressLint;
import android.media.AudioAttributes;
import android.media.AudioDeviceInfo;
import android.media.AudioFormat;
import android.media.AudioManager;
import android.media.AudioTrack;
import android.os.Build;

import androidx.annotation.RequiresApi;

import java.util.function.BooleanSupplier;

/**
 * Which passthrough formats the current audio route plays without mixing, as the
 * {@code x-rl-audio} codec bits of rubylight_protocol::audio_ext. The Rust engine asks a Rubylight
 * PC for one of them and keeps Opus when there is none, so a stream never picks a format the
 * output would play as silence.
 *
 * <p>The part for {@link Spdif} bursts comes from Moonlight V+ (ghjkllasdf-fake, GPL-3.0), commit 0ff7da58 (#617).
 */
public final class AudioPassthrough {
    public static final int CODEC_PCM = 2;
    public static final int CODEC_AC3 = 4;
    public static final int CODEC_EAC3 = 8;

    /** The setting's choice of AC3 inside {@link Spdif} bursts. */
    public static final String SPDIF_FORMAT = "ac3_spdif";

    /** The host's PCM, AC3 and E-AC3 all run at 48 kHz. */
    static final int SAMPLE_RATE = 48000;
    /** The largest AC3 or E-AC3 frame the Rust engine hands on, in bytes. */
    static final int MAX_FRAME_BYTES = 4096;

    private AudioPassthrough() {
    }

    interface DirectPlayback {
        boolean supports(int encoding, int channelMask);
    }

    /** {@link AudioManager#getDirectPlaybackSupport}'s answer: its DIRECT_PLAYBACK_* bits. */
    interface DirectSupport {
        int support(int encoding, int channelMask);
    }

    /** Unknown saved values keep the native Automatic ordering. */
    public static int selectedCodec(String format) {
        if ("ac3".equals(format) || SPDIF_FORMAT.equals(format)) return CODEC_AC3;
        if ("eac3".equals(format)) return CODEC_EAC3;
        return 0;
    }

    /** Restrict the route's actual capabilities. Dolby is negotiable only in stereo or 5.1. */
    public static int requestedCodecs(int playable, int selected, int channels) {
        if (selected == 0) return playable;
        return channels == 2 || channels == 6 ? playable & selected : 0;
    }

    /** Whether the route takes {@link Spdif} bursts, so AC3 in place of {@link #playableCodecs}. */
    @SuppressLint("NewApi") // select() asks getDirectPlaybackSupport only on Android 13 and later.
    public static boolean takesSpdif() {
        if (Build.VERSION.SDK_INT < Build.VERSION_CODES.Q) return false;
        return takesSpdif(select(Build.VERSION.SDK_INT, AudioPassthrough::directPlayback, AudioPassthrough::directSupport));
    }

    static boolean takesSpdif(DirectPlayback direct) {
        return direct.supports(AudioFormat.ENCODING_IEC61937, AudioFormat.CHANNEL_OUT_STEREO);
    }

    /** Require the preferred device to name the encoding. Empty rate/count lists allow any. */
    static boolean supportsOutput(int codec, int channels, int[] encodings, int[] rates, int[] counts) {
        return takes(encoding(codec), channels, encodings, rates, counts);
    }

    /** As above for {@link Spdif} bursts, which are stereo whatever they carry. */
    static boolean supportsSpdif(int[] encodings, int[] rates, int[] counts) {
        return takes(AudioFormat.ENCODING_IEC61937, 2, encodings, rates, counts);
    }

    /**
     * Whether the output a track really plays on takes bursts. A digital one that doesn't name them is asked through
     * {@code direct}; anything else, a speaker or Bluetooth, would play them as noise.
     */
    static boolean routeTakesSpdif(int type, int[] encodings, int[] rates, int[] counts, BooleanSupplier direct) {
        return supportsSpdif(encodings, rates, counts)
                || (type == AudioDeviceInfo.TYPE_LINE_DIGITAL || AudioOutputSupport.isHdmi(type)) && direct.getAsBoolean();
    }

    private static boolean takes(int encoding, int channels, int[] encodings, int[] rates, int[] counts) {
        return contains(encodings, encoding)
                && (rates.length == 0 || contains(rates, SAMPLE_RATE))
                && (counts.length == 0 || contains(counts, channels));
    }

    private static boolean contains(int[] values, int wanted) {
        for (int value : values) if (value == wanted) return true;
        return false;
    }

    /** The codecs the route plays for {@code channels}; 0 before Android 10, which cannot tell. */
    @SuppressLint("NewApi") // select() asks getDirectPlaybackSupport only on Android 13 and later.
    public static int playableCodecs(int channels) {
        if (Build.VERSION.SDK_INT < Build.VERSION_CODES.Q) {
            return playableCodecs(Build.VERSION.SDK_INT, channels, null);
        }
        return playableCodecs(Build.VERSION.SDK_INT, channels,
                select(Build.VERSION.SDK_INT, AudioPassthrough::directPlayback, AudioPassthrough::directSupport));
    }

    /**
     * How to ask the route: AudioManager.getDirectPlaybackSupport from Android 13, where
     * AudioTrack.isDirectPlaybackSupported is deprecated, and the old call before. Any direct mode
     * counts, offload as well as bitstream, as the old call counted either.
     */
    static DirectPlayback select(int sdk, DirectPlayback legacy, DirectSupport modern) {
        if (sdk < Build.VERSION_CODES.TIRAMISU) return legacy;
        return (encoding, channelMask) ->
                modern.support(encoding, channelMask) != AudioManager.DIRECT_PLAYBACK_NOT_SUPPORTED;
    }

    static int playableCodecs(int sdk, int channels, DirectPlayback direct) {
        int mask = channelMask(channels);
        if (sdk < Build.VERSION_CODES.Q || mask == 0) return 0;
        int codecs = 0;
        // Multichannel PCM only where the route takes it as is: an HDMI ARC soundbar gets the
        // stream as AC3 or E-AC3 instead of a stereo downmix.
        if (direct.supports(AudioFormat.ENCODING_PCM_16BIT, mask)) codecs |= CODEC_PCM;
        if (direct.supports(AudioFormat.ENCODING_AC3, mask)) codecs |= CODEC_AC3;
        if (direct.supports(AudioFormat.ENCODING_E_AC3, mask)) codecs |= CODEC_EAC3;
        return codecs;
    }

    /** The codec bits as text for logs: "PCM, AC3", or "none". */
    public static String names(int codecs) {
        StringBuilder text = new StringBuilder();
        if ((codecs & CODEC_PCM) != 0) text.append("PCM");
        if ((codecs & CODEC_AC3) != 0) text.append(text.length() > 0 ? ", " : "").append("AC3");
        if ((codecs & CODEC_EAC3) != 0) text.append(text.length() > 0 ? ", " : "").append("E-AC3");
        return text.length() > 0 ? text.toString() : "none";
    }

    /** AudioFormat's encoding for AC3 or E-AC3, 0 for any other codec. */
    static int encoding(int codec) {
        switch (codec) {
            case CODEC_AC3: return AudioFormat.ENCODING_AC3;
            case CODEC_EAC3: return AudioFormat.ENCODING_E_AC3;
            default: return 0;
        }
    }

    /** The output channel mask for the stream's channel count, 0 when passthrough has none. */
    static int channelMask(int channels) {
        switch (channels) {
            case 2: return AudioFormat.CHANNEL_OUT_STEREO;
            case 6: return AudioFormat.CHANNEL_OUT_5POINT1;
            case 8: return AudioFormat.CHANNEL_OUT_7POINT1_SURROUND;
            case Surround714.CHANNELS: return Surround714.channelMask();
            default: return 0;
        }
    }

    /** Media rather than game usage: the route's decoders and passthrough paths are set up for it. */
    static AudioAttributes attributes() {
        return new AudioAttributes.Builder()
                .setUsage(AudioAttributes.USAGE_MEDIA)
                .setContentType(AudioAttributes.CONTENT_TYPE_MOVIE)
                .build();
    }

    static AudioFormat format(int encoding, int channelMask) {
        return new AudioFormat.Builder()
                .setEncoding(encoding)
                .setSampleRate(SAMPLE_RATE)
                .setChannelMask(channelMask)
                .build();
    }

    @RequiresApi(Build.VERSION_CODES.Q)
    private static boolean directPlayback(int encoding, int channelMask) {
        try {
            return AudioTrack.isDirectPlaybackSupported(format(encoding, channelMask), attributes());
        } catch (RuntimeException e) {
            return false;
        }
    }

    @RequiresApi(Build.VERSION_CODES.TIRAMISU)
    private static int directSupport(int encoding, int channelMask) {
        try {
            return AudioManager.getDirectPlaybackSupport(format(encoding, channelMask), attributes());
        } catch (RuntimeException e) {
            return AudioManager.DIRECT_PLAYBACK_NOT_SUPPORTED;
        }
    }
}

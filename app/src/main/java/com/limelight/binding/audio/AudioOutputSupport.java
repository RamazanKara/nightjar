package com.limelight.binding.audio;

import android.content.Context;
import android.content.Intent;
import android.content.pm.PackageManager;
import android.hardware.usb.UsbConstants;
import android.hardware.usb.UsbDevice;
import android.hardware.usb.UsbInterface;
import android.hardware.usb.UsbManager;
import android.media.AudioAttributes;
import android.media.AudioDeviceInfo;
import android.media.AudioFormat;
import android.media.AudioManager;
import android.media.AudioProfile;
import android.media.AudioTrack;
import android.media.audiofx.AudioEffect;
import android.os.Build;

import com.limelight.LimeLog;

import java.util.ArrayList;
import java.util.Arrays;
import java.util.Collections;
import java.util.HashSet;
import java.util.List;
import java.util.Locale;
import java.util.Set;

/**
 * Stateless PCM format, track factory, routing query, mixing, and diagnostics formatting helpers
 * shared by {@link AndroidAudioRenderer} and its output backends.
 */
final class AudioOutputSupport {
    static final String OUTPUT_AUTO = "auto";
    static final String OUTPUT_HDMI = "hdmi";
    static final String OUTPUT_SPEAKER = "speaker";
    static final String OUTPUT_BLUETOOTH = "bluetooth";
    static final String OUTPUT_USB = "usb";

    private static final int SONY_USB_VID = 0x054C;
    // Standard Android AudioDeviceInfo type constants for newer APIs, defined explicitly for API 21+ safety.
    private static final int TYPE_USB_HEADSET = 22;
    private static final int TYPE_BLE_HEADSET = 26;
    private static final int TYPE_BLE_SPEAKER = 27;
    private static final int TYPE_HDMI_EARC = 29;

    /** Lightweight snapshot of an output {@link AudioDeviceInfo} for pure device selection & tests. */
    static final class OutputDevice {
        final int id;
        final int type;
        final String productName;

        OutputDevice(int id, int type, String productName) {
            this.id = id;
            this.type = type;
            this.productName = productName;
        }
    }

    private AudioOutputSupport() {
    }

    /** Has a playing track use {@code device}, or Android's own choice with null. */
    static boolean moveTrack(AudioTrack track, AudioDeviceInfo device) {
        if (track == null) return false;
        try {
            if (track.setPreferredDevice(device)) return true;
            LimeLog.warning("Audio output: Android refused to move the track");
        } catch (RuntimeException released) {
            LimeLog.warning("Audio output: the track could not move");
        }
        return false;
    }

    /** Normalizes a stored {@code audio_output_device} preference value to one of the supported modes. */
    static String normalizeOutputPreference(String value) {
        if (value == null) return OUTPUT_AUTO;
        switch (value) {
            case OUTPUT_HDMI:
            case OUTPUT_SPEAKER:
            case OUTPUT_BLUETOOTH:
            case OUTPUT_USB:
                return value;
            default:
                return OUTPUT_AUTO;
        }
    }

    private static OutputDevice[] describeOutputs(AudioDeviceInfo[] devices) {
        OutputDevice[] snapshots = new OutputDevice[devices.length];
        for (int i = 0; i < devices.length; i++) {
            CharSequence product = devices[i].getProductName();
            snapshots[i] = new OutputDevice(devices[i].getId(), devices[i].getType(),
                    product != null ? product.toString() : null);
        }
        return snapshots;
    }

    /** Apply Automatic's controller exception to the device Android actually picked during HDMI re-lock. */
    static boolean routedToController(Context context, AudioDeviceInfo routed) {
        if (!isUsbOutputType(routed.getType()) || context == null) return false;
        try {
            AudioManager manager = context.getSystemService(AudioManager.class);
            if (manager == null) return false;
            OutputDevice[] outputs = describeOutputs(manager.getDevices(AudioManager.GET_DEVICES_OUTPUTS));
            SonyControllerUsbInfo usb = sonyControllerUsbInfo(context);
            boolean generic = shouldUseGenericControllerHeuristic(outputs, usb.attached, usb.productNames);
            for (OutputDevice output : outputs) {
                if (output.id == routed.getId()) return isControllerUsbAudio(output, generic, usb.productNames);
            }
        } catch (RuntimeException unavailable) {
            // An unrecognized USB device might be headphones. Leave it alone.
        }
        return false;
    }

    /** Resolves the preferred Android {@link AudioDeviceInfo} for playback, or {@code null} for system default. */
    static AudioDeviceInfo findPreferredOutputDevice(Context context, String preference) {
        if (context == null) {
            return null;
        }
        try {
            AudioManager manager = (AudioManager) context.getSystemService(Context.AUDIO_SERVICE);
            if (manager == null) return null;
            AudioDeviceInfo[] devices = manager.getDevices(AudioManager.GET_DEVICES_OUTPUTS);
            if (devices == null || devices.length == 0) return null;
            OutputDevice[] snapshots = describeOutputs(devices);
            PackageManager pm = context.getPackageManager();
            boolean isTv = pm != null && (pm.hasSystemFeature(PackageManager.FEATURE_TELEVISION)
                    || pm.hasSystemFeature(PackageManager.FEATURE_LEANBACK));
            SonyControllerUsbInfo sonyUsb = sonyControllerUsbInfo(context);
            int targetId = resolvePreferredDeviceId(preference, isTv, sonyUsb.attached, sonyUsb.productNames, snapshots);
            if (targetId <= 0) return null;
            for (AudioDeviceInfo device : devices) {
                if (device.getId() == targetId) {
                    return device;
                }
            }
        } catch (RuntimeException e) {
            LimeLog.warning("Could not resolve preferred audio output device: " + e.getMessage());
        }
        return null;
    }

    /**
     * Pure output device resolver shared by AAudio, AudioTrack, and encoded passthrough (nightjar#285).
     * Returns the selected {@link AudioDeviceInfo#getId()}, or {@code 0} for system default ({@code AAUDIO_UNSPECIFIED}).
     */
    static int resolvePreferredDeviceId(String preference, boolean isTv,
                                        boolean sonyControllerUsbAudioAttached, OutputDevice[] outputs) {
        return resolvePreferredDeviceId(preference, isTv, sonyControllerUsbAudioAttached,
                Collections.emptySet(), outputs);
    }

    /**
     * Pure output device resolver accepting normalized Sony USB controller product names from
     * {@link UsbDevice#getProductName()} so real USB DACs/headsets alongside a DualSense are never
     * misclassified as controller audio (nightjar#285).
     */
    static int resolvePreferredDeviceId(String preference, boolean isTv,
                                        boolean sonyControllerUsbAudioAttached,
                                        Set<String> sonyUsbProductNames, OutputDevice[] outputs) {
        if (outputs == null || outputs.length == 0) {
            return 0;
        }
        Set<String> normalizedSonyNames = normalizeProductNames(sonyUsbProductNames);
        boolean useGenericHeuristic = shouldUseGenericControllerHeuristic(
                outputs, sonyControllerUsbAudioAttached, normalizedSonyNames);
        String mode = normalizeOutputPreference(preference);
        switch (mode) {
            case OUTPUT_HDMI:
                return findFirstByTypePriority(outputs,
                        TYPE_HDMI_EARC, AudioDeviceInfo.TYPE_HDMI_ARC, AudioDeviceInfo.TYPE_HDMI);
            case OUTPUT_SPEAKER:
                return findFirstByTypePriority(outputs, AudioDeviceInfo.TYPE_BUILTIN_SPEAKER);
            case OUTPUT_BLUETOOTH:
                return findFirstByTypePriority(outputs,
                        AudioDeviceInfo.TYPE_BLUETOOTH_A2DP, TYPE_BLE_HEADSET, TYPE_BLE_SPEAKER,
                        AudioDeviceInfo.TYPE_BLUETOOTH_SCO);
            case OUTPUT_USB: {
                int nonControllerUsb = findUsbDevice(outputs, useGenericHeuristic, normalizedSonyNames, false);
                if (nonControllerUsb != 0) return nonControllerUsb;
                return findUsbDevice(outputs, useGenericHeuristic, normalizedSonyNames, true);
            }
            case OUTPUT_AUTO:
            default: {
                // Only intervene in Automatic mode when a game-controller USB audio interface (such as
                // DualSense / DS5Dongle / DualShock 4) would otherwise hijack Android's default route.
                boolean hasControllerUsb = false;
                for (OutputDevice device : outputs) {
                    if (isControllerUsbAudio(device, useGenericHeuristic, normalizedSonyNames)) {
                        hasControllerUsb = true;
                        break;
                    }
                }
                if (!hasControllerUsb) {
                    return 0;
                }
                // Preserve real headsets/DACs when present alongside a USB controller.
                int wiredOrBt = findFirstByTypePriority(outputs,
                        AudioDeviceInfo.TYPE_WIRED_HEADPHONES, AudioDeviceInfo.TYPE_WIRED_HEADSET,
                        AudioDeviceInfo.TYPE_BLUETOOTH_A2DP, TYPE_BLE_HEADSET, TYPE_BLE_SPEAKER);
                if (wiredOrBt != 0) {
                    return wiredOrBt;
                }
                int nonControllerUsb = findUsbDevice(outputs, useGenericHeuristic, normalizedSonyNames, false);
                if (nonControllerUsb != 0) {
                    return nonControllerUsb;
                }
                // Prefer HDMI whenever attached (Fire TV Stick / Android TV / docked devices), else speaker.
                int hdmi = findFirstByTypePriority(outputs,
                        TYPE_HDMI_EARC, AudioDeviceInfo.TYPE_HDMI_ARC, AudioDeviceInfo.TYPE_HDMI);
                if (hdmi != 0) {
                    return hdmi;
                }
                int speaker = findFirstByTypePriority(outputs, AudioDeviceInfo.TYPE_BUILTIN_SPEAKER);
                if (speaker != 0) {
                    return speaker;
                }
                return isTv ? findFirstByTypePriority(outputs, AudioDeviceInfo.TYPE_LINE_DIGITAL) : 0;
            }
        }
    }

    /** Whether {@code device} looks like a USB game-controller audio interface (DualSense/DS5Dongle/DS4). */
    static boolean isControllerUsbAudio(OutputDevice device, boolean useGenericHeuristic,
                                        Set<String> sonyUsbProductNames) {
        if (isExplicitControllerUsbAudio(device, sonyUsbProductNames)) {
            return true;
        }
        return useGenericHeuristic && isGenericControllerUsbAudio(device);
    }

    private static boolean isExplicitControllerUsbAudio(OutputDevice device, Set<String> sonyUsbProductNames) {
        if (device == null || !isUsbOutputType(device.type)) {
            return false;
        }
        String name = normalizeProductName(device.productName);
        if (name.contains("dualsense") || name.contains("ds5") || name.contains("dualshock")
                || name.contains("wireless controller") || name.contains("playstation")) {
            return true;
        }
        return !name.isEmpty() && sonyUsbProductNames != null && sonyUsbProductNames.contains(name);
    }

    private static boolean isGenericControllerUsbAudio(OutputDevice device) {
        if (device == null || !isUsbOutputType(device.type)) {
            return false;
        }
        String name = normalizeProductName(device.productName);
        return name.isEmpty() || name.contains("usb") || name.contains("audio")
                || name.contains("sony") || name.contains("controller");
    }

    private static boolean shouldUseGenericControllerHeuristic(OutputDevice[] outputs,
                                                               boolean sonyControllerUsbAudioAttached,
                                                               Set<String> sonyUsbProductNames) {
        if (!sonyControllerUsbAudioAttached) {
            return false;
        }
        int usbOutputCount = 0;
        for (OutputDevice device : outputs) {
            if (device == null || !isUsbOutputType(device.type)) continue;
            if (isExplicitControllerUsbAudio(device, sonyUsbProductNames)) {
                return false;
            }
            usbOutputCount++;
        }
        // Only apply the generic "usb"/"audio" heuristic when no explicitly-named controller audio
        // device matched AND there is only a single USB audio output attached, so real USB DACs or
        // headsets attached alongside a controller are never skipped.
        return usbOutputCount == 1;
    }

    private static String normalizeProductName(String productName) {
        return productName == null ? "" : productName.trim().toLowerCase(Locale.ROOT);
    }

    private static Set<String> normalizeProductNames(Set<String> rawNames) {
        if (rawNames == null || rawNames.isEmpty()) {
            return Collections.emptySet();
        }
        Set<String> normalized = new HashSet<>(rawNames.size());
        for (String name : rawNames) {
            String clean = normalizeProductName(name);
            if (!clean.isEmpty()) {
                normalized.add(clean);
            }
        }
        return normalized;
    }

    private static boolean isUsbOutputType(int type) {
        return type == AudioDeviceInfo.TYPE_USB_DEVICE
                || type == TYPE_USB_HEADSET
                || type == AudioDeviceInfo.TYPE_USB_ACCESSORY;
    }

    private static int findFirstByTypePriority(OutputDevice[] outputs, int... types) {
        for (int targetType : types) {
            for (OutputDevice device : outputs) {
                if (device != null && device.type == targetType && device.id > 0) {
                    return device.id;
                }
            }
        }
        return 0;
    }

    private static int findUsbDevice(OutputDevice[] outputs, boolean useGenericHeuristic,
                                     Set<String> sonyUsbProductNames, boolean allowController) {
        int[] usbTypes = {TYPE_USB_HEADSET, AudioDeviceInfo.TYPE_USB_DEVICE, AudioDeviceInfo.TYPE_USB_ACCESSORY};
        for (int targetType : usbTypes) {
            for (OutputDevice device : outputs) {
                if (device == null || device.type != targetType || device.id <= 0) continue;
                boolean controller = isControllerUsbAudio(device, useGenericHeuristic, sonyUsbProductNames);
                if (allowController || !controller) {
                    return device.id;
                }
            }
        }
        return 0;
    }

    private static final class SonyControllerUsbInfo {
        static final SonyControllerUsbInfo NONE = new SonyControllerUsbInfo(false, Collections.emptySet());
        final boolean attached;
        final Set<String> productNames;

        SonyControllerUsbInfo(boolean attached, Set<String> productNames) {
            this.attached = attached;
            this.productNames = productNames;
        }
    }

    /** Checks attached USB devices for Sony (VID 0x054C) controllers/dongles exposing a USB Audio interface. */
    private static SonyControllerUsbInfo sonyControllerUsbInfo(Context context) {
        try {
            UsbManager usbManager = (UsbManager) context.getSystemService(Context.USB_SERVICE);
            if (usbManager == null) return SonyControllerUsbInfo.NONE;
            java.util.HashMap<String, UsbDevice> list = usbManager.getDeviceList();
            if (list == null || list.isEmpty()) return SonyControllerUsbInfo.NONE;
            boolean attached = false;
            Set<String> productNames = null;
            for (UsbDevice device : list.values()) {
                if (device == null || device.getVendorId() != SONY_USB_VID) continue;
                boolean hasAudio = false;
                boolean hasHid = false;
                for (int i = 0; i < device.getInterfaceCount(); i++) {
                    UsbInterface iface = device.getInterface(i);
                    if (iface == null) continue;
                    int cls = iface.getInterfaceClass();
                    if (cls == UsbConstants.USB_CLASS_AUDIO) hasAudio = true;
                    else if (cls == UsbConstants.USB_CLASS_HID) hasHid = true;
                }
                if (!hasAudio) continue;
                int pid = device.getProductId();
                if (pid == 0x05C4 || pid == 0x09CC || pid == 0x0BA0 || pid == 0x0CE6 || pid == 0x0DF2 || hasHid) {
                    attached = true;
                    String productName = normalizeProductName(device.getProductName());
                    if (!productName.isEmpty()) {
                        if (productNames == null) productNames = new HashSet<>();
                        productNames.add(productName);
                    }
                }
            }
            if (attached) {
                return new SonyControllerUsbInfo(true,
                        productNames == null ? Collections.emptySet() : productNames);
            }
        } catch (RuntimeException ignored) {
        }
        return SonyControllerUsbInfo.NONE;
    }

    static int channelConfig(int channelCount) {
        switch (channelCount) {
            case 2: return AudioFormat.CHANNEL_OUT_STEREO;
            case 4: return AudioFormat.CHANNEL_OUT_QUAD;
            case 6: return AudioFormat.CHANNEL_OUT_5POINT1;
            case 8:
                // AudioFormat.CHANNEL_OUT_7POINT1_SURROUND isn't available until Android 6.0,
                // yet the CHANNEL_OUT_SIDE_LEFT and CHANNEL_OUT_SIDE_RIGHT constants were added
                // in 5.0, so just hardcode the constant so we can work on Lollipop.
                return 0x000018fc; // AudioFormat.CHANNEL_OUT_7POINT1_SURROUND
            case Surround714.CHANNELS:
                // 7.1.4 in the decoder's order FL FR C LFE RL RR SL SR TFL TFR TBL TBR; Android 12L+.
                int mask = Surround714.channelMask();
                if (mask == 0) {
                    LimeLog.severe("7.1.4 needs Android 12L or later");
                }
                return mask;
            default:
                LimeLog.severe("Decoder returned unhandled channel count");
                return 0;
        }
    }

    /**
     * What Android is told the stream's sound is. {@code asMedia}: for Bluetooth LE Audio earbuds ("Play sound as
     * media", nightjar#441). Android may open their microphone channel for game sound, on some versions only once the
     * app has recorded since the phone started, and lowers all sound to 32 kHz for it. The microphone permission plays no
     * part. Media sound doesn't ask for that channel, but a recording from the earbuds does, and newer versions may still
     * see a game in an app of that category in front.
     *
     * <p>The content type keeps Android from moving a media track with 100 ms or more of buffer to its power-saving
     * output, which plays later ({@code AudioTrack.shouldEnablePowerSaving}). For media nothing else reads it.
     */
    static AudioAttributes pcmAttributes(boolean passthroughPcm, boolean legacyLowLatency, boolean asMedia) {
        if (passthroughPcm && !legacyLowLatency) {
            return AudioPassthrough.attributes();
        }
        AudioAttributes.Builder builder = new AudioAttributes.Builder();
        if (passthroughPcm) {
            builder.setUsage(AudioAttributes.USAGE_MEDIA)
                    .setContentType(AudioAttributes.CONTENT_TYPE_MOVIE);
        } else if (asMedia) {
            builder.setUsage(AudioAttributes.USAGE_MEDIA)
                    .setContentType(AudioAttributes.CONTENT_TYPE_SONIFICATION);
        } else {
            builder.setUsage(AudioAttributes.USAGE_GAME);
        }
        if (legacyLowLatency) {
            builder.setFlags(AudioAttributes.FLAG_LOW_LATENCY);
        }
        return builder.build();
    }

    static AudioTrack createPcmTrack(int channelConfig, int sampleRate, int bufferSize, boolean lowLatency) {
        return createPcmTrack(channelConfig, sampleRate, bufferSize, lowLatency, false, false, false);
    }

    static AudioTrack createPcmTrack(int channelConfig, int sampleRate, int bufferSize,
                                     boolean lowLatency, boolean passthroughPcm, boolean placed, boolean asMedia) {
        // Android's fast mixer is stereo-only; never request low latency on multichannel tracks.
        boolean useLowLatency = lowLatency && channelConfig == AudioFormat.CHANNEL_OUT_STEREO;
        AudioFormat format = new AudioFormat.Builder()
                .setEncoding(AudioFormat.ENCODING_PCM_16BIT)
                .setSampleRate(sampleRate)
                .setChannelMask(channelConfig)
                .build();

        if (Build.VERSION.SDK_INT < Build.VERSION_CODES.O) {
            return new AudioTrack(pcmAttributes(passthroughPcm, useLowLatency, asMedia), format, bufferSize,
                    AudioTrack.MODE_STREAM, AudioManager.AUDIO_SESSION_ID_GENERATE);
        }
        AudioAttributes attributes = pcmAttributes(passthroughPcm, false, asMedia);
        if (placed && Build.VERSION.SDK_INT >= Build.VERSION_CODES.S_V2) {
            attributes = new AudioAttributes.Builder(attributes).setIsContentSpatialized(true)
                    .setSpatializationBehavior(AudioAttributes.SPATIALIZATION_BEHAVIOR_NEVER).build();
        }
        AudioTrack.Builder trackBuilder = new AudioTrack.Builder()
                .setAudioFormat(format)
                .setAudioAttributes(attributes)
                .setTransferMode(AudioTrack.MODE_STREAM)
                .setBufferSizeInBytes(bufferSize);
        if (useLowLatency) trackBuilder.setPerformanceMode(AudioTrack.PERFORMANCE_MODE_LOW_LATENCY);
        return trackBuilder.build();
    }

    /** Fades pcm in from head over the samples both have, whole frames, as the AAudio stall fade-in does. */
    static void crossfade(short[] head, int headSamples, short[] pcm, int length, int channels) {
        if (channels <= 0) return;
        int frames = Math.min(headSamples, length) / channels;
        for (int i = 0; i < frames * channels; i++) {
            int step = i / channels;
            pcm[i] = (short)((pcm[i] * step + head[i] * (frames - step)) / frames);
        }
    }

    static void downmixStereo(short[] input, int length, int channels, short[] stereo) {
        for (int frame = 0; frame < length / channels; frame++) {
            for (int side = 0; side < 2; side++) {
                // The decoder supplies FL FR C LFE RL RR [SL SR]; four channels are quad, FL FR RL RR,
                // with neither C nor LFE. Mixing their index 2 as a centre gave both ears the left rear
                // and lost the right one.
                int base = frame * channels;
                float mix = input[base + side];
                int firstSurround;
                if (channels == 4) {
                    firstSurround = 2 + side;
                } else {
                    if (channels >= 3) mix += 0.7071f * input[base + 2];
                    // The subwoofer's channel, 9 dB down on each side.
                    if (channels >= 6) mix += 0.3536f * input[base + 3];
                    firstSurround = 4 + side;
                }
                for (int c = firstSurround; c < channels; c += 2) mix += 0.7071f * input[base + c];
                stereo[frame * 2 + side] = (short)Math.max(-32768, Math.min(32767, Math.round(mix)));
            }
        }
    }

    static int framesToMs(int frames, int sampleRate) {
        return sampleRate > 0 ? (int)(frames * 1000L / sampleRate) : 0;
    }

    static float readMusicVolume(Context context) {
        AudioManager manager = (AudioManager)context.getSystemService(Context.AUDIO_SERVICE);
        return manager.getStreamVolume(AudioManager.STREAM_MUSIC) /
                (float)Math.max(1, manager.getStreamMaxVolume(AudioManager.STREAM_MUSIC));
    }

    /** AudioTrack.getPerformanceMode(), or -1 where the platform cannot say (before Android 8.0). */
    static int trackPerformanceMode(AudioTrack current) {
        if (current == null || Build.VERSION.SDK_INT < Build.VERSION_CODES.O) return -1;
        try {
            return current.getPerformanceMode();
        } catch (RuntimeException e) {
            return -1;
        }
    }

    /** The output's native burst in frames, 0 when the property is missing or invalid. */
    static int outputFramesPerBuffer(Context context) {
        if (context == null) return 0;
        try {
            AudioManager manager = (AudioManager)context.getSystemService(Context.AUDIO_SERVICE);
            return AudioBufferPolicy.parseFrames(manager.getProperty(AudioManager.PROPERTY_OUTPUT_FRAMES_PER_BUFFER));
        } catch (RuntimeException e) {
            return 0;
        }
    }

    static boolean isHdmi(int type) {
        return type == AudioDeviceInfo.TYPE_HDMI || type == AudioDeviceInfo.TYPE_HDMI_ARC || type == TYPE_HDMI_EARC;
    }

    /** {id, type} of every attached output, the fallback when the routed device is unknown. */
    static int[][] attachedOutputs(Context context) {
        if (context == null) return new int[0][];
        try {
            AudioManager manager = (AudioManager)context.getSystemService(Context.AUDIO_SERVICE);
            AudioDeviceInfo[] devices = manager.getDevices(AudioManager.GET_DEVICES_OUTPUTS);
            int[][] attached = new int[devices.length][];
            for (int i = 0; i < devices.length; i++) attached[i] = new int[] {devices[i].getId(), devices[i].getType()};
            return attached;
        } catch (RuntimeException e) {
            return new int[0][];
        }
    }

    /**
     * Every output the stream's sound can go to has two channels at most, and Android places no surround there.
     * directPcm: the route takes the stream's channels as PCM without Android's mixer.
     */
    static boolean playsStereoOnly(Context context, String preference, boolean asMedia, boolean directPcm) {
        if (context == null) return false;
        try {
            AudioManager manager = (AudioManager)context.getSystemService(Context.AUDIO_SERVICE);
            if (manager == null) return false;
            AudioAttributes sound = pcmAttributes(false, false, asMedia);
            AudioDeviceInfo chosen = findPreferredOutputDevice(context, preference);
            boolean knowsRoute = Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU;
            List<AudioDeviceInfo> route = knowsRoute ? manager.getAudioDevicesForAttributes(sound)
                    : Arrays.asList(manager.getDevices(AudioManager.GET_DEVICES_OUTPUTS));
            // directPcm is about Android's own route, which a chosen output needn't be.
            boolean direct = directPcm && (chosen == null
                    || knowsRoute && route.stream().allMatch(output -> output.getId() == chosen.getId()));
            List<AudioDeviceInfo> outputs = new ArrayList<>(chosen != null ? Collections.singletonList(chosen) : route);
            outputs.removeIf(output -> isForCalls(output.getType()));
            PackageManager pm = context.getPackageManager();
            boolean tv = pm.hasSystemFeature(PackageManager.FEATURE_TELEVISION)
                    || pm.hasSystemFeature(PackageManager.FEATURE_LEANBACK);
            if (direct && !outputs.stream().allMatch(output -> hasTwoSpeakers(output.getType(), tv))) return false;
            return stereoOnly(outputs.stream().mapToInt(AudioOutputSupport::pcmChannels).toArray())
                    && (SpatialSound.read(context, preference, sound) & SpatialSound.RENDERS) == 0;
        } catch (RuntimeException e) {
            LimeLog.warning("Could not read the audio output's channels: " + e.getMessage());
            return false;
        }
    }

    /** Before Android 13 a phone lists these among its outputs, though a stream never plays there. */
    static boolean isForCalls(int type) {
        return type == AudioDeviceInfo.TYPE_BUILTIN_EARPIECE || type == AudioDeviceInfo.TYPE_TELEPHONY;
    }

    /**
     * An output that can't have more than two speakers. Phones take 5.1 PCM directly for these too (Qualcomm's
     * direct_pcm) and mix it down in the sound chip; anywhere else a direct 5.1 path means surround.
     */
    static boolean hasTwoSpeakers(int type, boolean tv) {
        return SpatialSound.kind(type) == SpatialSound.HEADPHONES
                || !tv && (type == AudioDeviceInfo.TYPE_BUILTIN_SPEAKER || type == 24); // 24: the speaker at a safe volume
    }

    /** {@code most}: each output's channels, 0 where it doesn't say, which leaves the answer open. */
    static boolean stereoOnly(int[] most) {
        for (int channels : most) if (channels < 1 || channels > 2) return false;
        return most.length > 0;
    }

    /** The most PCM channels an output lists, 0 when it lists none. Before Android 12 Dolby's count is among them. */
    private static int pcmChannels(AudioDeviceInfo output) {
        int most = 0;
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.S) {
            for (AudioProfile profile : output.getAudioProfiles()) {
                if (profile.getFormat() != AudioFormat.ENCODING_PCM_16BIT) continue;
                for (int mask : profile.getChannelMasks()) most = Math.max(most, Integer.bitCount(mask));
                for (int mask : profile.getChannelIndexMasks()) most = Math.max(most, Integer.bitCount(mask));
            }
            return most;
        }
        for (int count : output.getChannelCounts()) most = Math.max(most, count);
        return most;
    }

    static void sendAudioFxSession(Context context, AudioTrack track, boolean open) {
        Intent i = new Intent(open ? AudioEffect.ACTION_OPEN_AUDIO_EFFECT_CONTROL_SESSION :
                AudioEffect.ACTION_CLOSE_AUDIO_EFFECT_CONTROL_SESSION);
        i.putExtra(AudioEffect.EXTRA_AUDIO_SESSION, track.getAudioSessionId());
        i.putExtra(AudioEffect.EXTRA_PACKAGE_NAME, context.getPackageName());
        if (open) i.putExtra(AudioEffect.EXTRA_CONTENT_TYPE, AudioEffect.CONTENT_TYPE_GAME);
        context.sendBroadcast(i);
    }

    static void releaseTrack(AudioTrack oldTrack, String stoppedWarning) {
        if (oldTrack == null) return;
        try {
            // Immediately drop pending data, but still release an already invalidated track.
            oldTrack.pause();
            oldTrack.flush();
        } catch (IllegalStateException e) {
            LimeLog.warning(stoppedWarning);
        } finally {
            oldTrack.release();
        }
    }

    static String trackSetupDiagnostics(int sampleRate, int channels, int samplesPerFrame,
                                        int bufferSize, boolean lowLatency,
                                        String pathDetails, String outputDetails) {
        return "AudioTrack: rate=" + sampleRate + ", channels=" + channels +
                ", packetFrames=" + samplesPerFrame + ", bufferBytes=" + bufferSize + ", lowLatency=" + lowLatency +
                pathDetails + outputDetails;
    }

    static String trackDiagnostics(int sampleRate, int channels, int samplesPerFrame,
                                   int bufferFrames, int capacityFrames, int underruns,
                                   String pathDetails, String outputDetails) {
        return "AudioTrack: rate=" + sampleRate + ", channels=" + channels +
                ", packetFrames=" + samplesPerFrame + ", bufferFrames=" + bufferFrames +
                ", capacityFrames=" + capacityFrames + ", underruns=" + underruns +
                pathDetails + outputDetails;
    }

    static String nativeDiagnostics(int sampleRate, int channels, int samplesPerFrame,
                                    int[] stats, String outputDetails) {
        return "AAudio: rate=" + sampleRate + ", channels=" + channels +
                ", packetFrames=" + samplesPerFrame + ", burstFrames=" + stats[0] +
                ", reserveFrames=" + stats[2] + ", capacityFrames=" + stats[1] +
                ", hardwareFrames=" + stats[4] + ", hardwareUnderruns=" + stats[5] + ", softwareUnderruns=" + stats[6] +
                outputDetails;
    }
}

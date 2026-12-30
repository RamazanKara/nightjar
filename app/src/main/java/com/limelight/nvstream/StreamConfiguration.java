package com.limelight.nvstream;

import com.limelight.nvstream.http.FecChoice;
import com.limelight.nvstream.http.NvApp;
import com.limelight.nvstream.jni.MoonBridge;
import com.limelight.preferences.HostDisplayChoice;
import com.limelight.preferences.PreferenceConfiguration;
import com.limelight.nvstream.jni.NightjarPolicyJni;
import com.limelight.utils.HdrBrightness;
import com.limelight.utils.HdrCalibrationStore;

/**
 * Stream launch configuration and {@link Builder} describing the target app, video mode,
 * bitrate, codecs, HDR, audio, and display options.
 */
public class StreamConfiguration {
    public static final int INVALID_APP_ID = 0;

    public static final int STREAM_CFG_LOCAL = 0;
    public static final int STREAM_CFG_REMOTE = 1;
    public static final int STREAM_CFG_AUTO = 2;

    // Highest bitrate the client asks for conventional hardware codecs (H.264/HEVC/AV1),
    // staying safely inside NVENC's u32 averageBitRate bps ceiling.
    public static final int MAX_BITRATE_KBPS = 2000000;
    // Highest bitrate the client asks for PyroWave (8 Gbps, e.g. 1440p240 or 4K120/240 over 10 GbE).
    public static final int PYROWAVE_MAX_BITRATE_KBPS = 8000000;

    public static int maxBitrateKbps(boolean pyrowave) {
        return pyrowave ? PYROWAVE_MAX_BITRATE_KBPS : MAX_BITRATE_KBPS;
    }
    
    private NvApp app;
    private String pauseAndPlay;
    private int width, height;
    private int refreshRate;
    private int launchRefreshRate;
    private int launchRefreshRateX100;
    private int clientRefreshRateX100;
    private int screenRateX100;
    private boolean virtualDisplay;
    private int virtualDisplayScale = 100;
    // The virtual display's Windows scale (rlDisplayScale); 0 keeps the PC's own.
    private int virtualDisplayDpi;
    // RTX HDR and RTX Video enhancement for this stream (rlRtxHdr, rlRtxVideo); null follows the PC's app setting.
    private Boolean rtxHdr;
    private Boolean rtxVideo;
    // Emulated controller profile for this stream (list_emulated_controller); null/"auto" follows the PC's setting.
    private String emulatedController;
    private boolean vrr;
    // Asks a Rubylight PC for clipboard sync (0x5508).
    private boolean clipboardSync;
    // The PC's display choice as saved for the PC the stream was started from; null: look it up.
    private HostDisplayChoice hostDisplay;
    String hostKey;
    String serverId;
    // The video FEC to ask a PC that lets the client choose; null sends nothing.
    private FecChoice fecChoice;
    private boolean hdrStaticOnly;
    private boolean frameWarp;
    private boolean motionCover;
    private boolean spatialSound;
    private String audioOutputDevice;
    private boolean soundAsMedia;
    private boolean rateChange;
    // A foldable's screen that is not in use, {width, height} in the stream's orientation; null for none.
    private int[] otherScreen;
    private HdrBrightness displayLuminance;
    private HdrCalibrationStore.Volume hdrCalibration;
    private int bitrate;
    // The bitrate is the automatic one: a new stream may time the link and start lower.
    private boolean probeFirstBitrate;
    // The user did not choose the bitrate, so a PyroWave stream starts at PyroWave's own default.
    private boolean automaticBitrate;
    boolean measuredStart;
    // This client's cap on the bitrate (the mobile data limit), 0 for none; PyroWave's start stays under it.
    private int bitrateLimitKbps;
    private boolean sops;
    private boolean playLocalAudio;
    private int maxPacketSize;
    private int resumePacketSize;
    private long resumePacketNetwork;
    private int remote;
    private MoonBridge.AudioConfiguration audioConfiguration;
    private int supportedVideoFormats;
    // The 10-bit formats offered are for 10-bit SDR, not HDR: the launch does not ask for HDR.
    private boolean sdr10Bit;
    // Packed 4:4:4 as this session may use it (off for a session reconnected after the GPU path failed);
    // NvConnection decides before the launch whether it does (SharpColor).
    private boolean packed444;
    // Sharper colored text is Automatic: NvConnection picks native 4:4:4, packed or neither (SharpColor).
    private boolean sharpColor;
    // PyroWave is the chosen codec, whose 4:4:4 is its own.
    private boolean pyroWaveChosen;
    private int attachedGamepadMask;
    private int playStationGamepadMask;
    private int colorRange;
    private int colorSpace;
    private boolean persistGamepadsAfterDisconnect;
    private boolean resumeOnly;
    String shortcutTitle;
    private boolean joinRunning;
    private boolean allowIdleSessionEnd = true;
    private boolean automaticReconnect;
    private boolean returnsAfterSessionSwitch;
    private boolean neverReplace;

    public static class Builder {
        private StreamConfiguration config = new StreamConfiguration();
        
        /** Opaque offer for this one launch, never a setting or permission to replace a game. */
        public StreamConfiguration.Builder setPauseAndPlay(String generation) {
            config.pauseAndPlay = generation;
            return this;
        }

        public StreamConfiguration.Builder setApp(NvApp app) {
            config.app = app;
            return this;
        }

        /** Null for ordinary starts, empty for a shortcut without a name, which starts by its UUID or its number alone. */
        public StreamConfiguration.Builder setShortcutTitle(String title) {
            config.shortcutTitle = title;
            return this;
        }

        /** Recovery must never launch, replace or terminate an application. */
        public StreamConfiguration.Builder setResumeOnly(boolean resumeOnly) {
            config.resumeOnly = resumeOnly;
            return this;
        }

        /**
         * The packet size the session negotiated and the network it did so on (Network.getNetworkHandle). A
         * resume-only start on that network keeps it (0 asks for normal packets); on another network, or with
         * a negative size (the default), it probes jumbo as a launch does.
         */
        public StreamConfiguration.Builder setResumePacketSize(int resumePacketSize, long network) {
            config.resumePacketSize = resumePacketSize;
            config.resumePacketNetwork = network;
            return this;
        }

        /** Nobody pressed anything: another game running on the PC ends the start, it is never closed for it. */
        public StreamConfiguration.Builder setNeverReplace(boolean neverReplace) {
            config.neverReplace = neverReplace;
            return this;
        }

        /** Joins whatever game the PC runs, also another device's: {@code /resume} starts nothing, and fails when no game runs. */
        public StreamConfiguration.Builder setJoinRunning(boolean joinRunning) {
            config.joinRunning = joinRunning;
            return this;
        }

        /** Nobody pressed anything: a lost stream comes back by itself. */
        public StreamConfiguration.Builder setAutomaticReconnect(boolean automaticReconnect) {
            config.automaticReconnect = automaticReconnect;
            return this;
        }

        /** This stream reconnects by itself, so a Windows session switch on the PC may bring it back with its game. */
        public StreamConfiguration.Builder setReturnsAfterSessionSwitch(boolean returns) {
            config.returnsAfterSessionSwitch = returns;
            return this;
        }

        /** A retry after an explicit media failure must still report that the session was lost. */
        public StreamConfiguration.Builder setAllowIdleSessionEnd(boolean allow) {
            config.allowIdleSessionEnd = allow;
            return this;
        }
        
        public StreamConfiguration.Builder setRemoteConfiguration(int remote) {
            config.remote = remote;
            return this;
        }
        
        public StreamConfiguration.Builder setResolution(int width, int height) {
            config.width = width;
            config.height = height;
            return this;
        }
        
        public StreamConfiguration.Builder setRefreshRate(int refreshRate) {
            config.refreshRate = refreshRate;
            return this;
        }

        public StreamConfiguration.Builder setLaunchRefreshRate(int refreshRate) {
            config.launchRefreshRate = refreshRate;
            return this;
        }

        public StreamConfiguration.Builder setLaunchRefreshRateX100(int refreshRateX100) {
            config.launchRefreshRateX100 = refreshRateX100;
            return this;
        }
        
        /** The resolved Auto or chosen budget, shared by a page preview and the actual start. */
        public Builder setStartBitrate(PreferenceConfiguration prefs, boolean small, boolean freshPicture) {
            return setBitrate(small ? NightjarPolicyJni.INPUT_ONLY_SMALL_BITRATE_KBPS : prefs.bitrate)
                    .setProbeFirstBitrate(false)
                    .setAutomaticBitrate(!small && prefs.automaticBitrate)
                    .setMeasuredStart(freshPicture && !prefs.keepBitrate);
        }

        public StreamConfiguration.Builder setBitrate(int bitrate) {
            config.bitrate = bitrate;
            return this;
        }
        
        /** The bitrate above is automatic, so a new stream times the link first and starts no higher than it holds. */
        public StreamConfiguration.Builder setProbeFirstBitrate(boolean probe) {
            config.probeFirstBitrate = probe;
            return this;
        }

        /** The bitrate above is the automatic one for a conventional codec; PyroWave starts at its own. */
        public StreamConfiguration.Builder setAutomaticBitrate(boolean automatic) {
            config.automaticBitrate = automatic;
            return this;
        }

        /** The stream may use earlier speed measurements. This never runs a new probe. */
        public StreamConfiguration.Builder setMeasuredStart(boolean measured) {
            config.measuredStart = measured;
            return this;
        }

        /** This client's cap on the bitrate, 0 for none: PyroWave's default or floor never starts above it. */
        public StreamConfiguration.Builder setBitrateLimit(int kbps) {
            config.bitrateLimitKbps = kbps;
            return this;
        }

        /** "HDR10 only": asks a PC that can for a stream without HDR10+ and HDR Vivid. */
        public StreamConfiguration.Builder setHdrStaticOnly(boolean staticOnly) {
            config.hdrStaticOnly = staticOnly;
            return this;
        }

        /** Place this stream's sound around the player ({@code binding.audio.SpatialSound}), who listens on the preferred output. */
        public StreamConfiguration.Builder setSpatialSound(boolean spatialSound, String audioOutputDevice, boolean soundAsMedia) {
            config.spatialSound = spatialSound;
            config.audioOutputDevice = audioOutputDevice;
            config.soundAsMedia = soundAsMedia;
            return this;
        }

        /** Frame Warp and "Smooth over lost frames": what draws the picture moved, with a PC that offers it. */
        public StreamConfiguration.Builder setMovedPicture(boolean frameWarp, boolean motionCover) {
            config.frameWarp = frameWarp;
            config.motionCover = motionCover;
            return this;
        }

        public StreamConfiguration.Builder setFecChoice(FecChoice choice) {
            config.fecChoice = choice;
            return this;
        }

        /** Asks for mid-stream rate changes (0x553C), which only the Rust engine sends. */
        public StreamConfiguration.Builder setRateChange(boolean rateChange) {
            config.rateChange = rateChange;
            return this;
        }

        /**
         * A foldable's other screen, {width, height} in the stream's orientation, for a PC whose
         * virtual display can take that size during the stream (0x555E); null asks for nothing.
         */
        public StreamConfiguration.Builder setOtherScreen(int[] size) {
            config.otherScreen = size == null ? null : size.clone();
            return this;
        }

        /** The output's luminance for hosts that read it at launch; null leaves it to the host. */
        public StreamConfiguration.Builder setDisplayLuminance(HdrBrightness luminance) {
            config.displayLuminance = luminance;
            return this;
        }

        /** Calibrated per-display HDR volume sent to capability-advertising hosts at launch. */
        public StreamConfiguration.Builder setHdrCalibration(HdrCalibrationStore.Volume volume) {
            config.hdrCalibration = volume;
            return this;
        }

        public StreamConfiguration.Builder setEnableSops(boolean enable) {
            config.sops = enable;
            return this;
        }
        
        public StreamConfiguration.Builder enableLocalAudioPlayback(boolean enable) {
            config.playLocalAudio = enable;
            return this;
        }
        
        public StreamConfiguration.Builder setMaxPacketSize(int maxPacketSize) {
            config.maxPacketSize = maxPacketSize;
            return this;
        }

        public StreamConfiguration.Builder setAttachedGamepadMask(int attachedGamepadMask) {
            config.attachedGamepadMask = attachedGamepadMask;
            return this;
        }

        // The PlayStation controllers' slots (psmap); the launch masks them by the gamepad mask.
        public StreamConfiguration.Builder setPlayStationGamepadMask(int playStationGamepadMask) {
            config.playStationGamepadMask = playStationGamepadMask;
            return this;
        }

        public StreamConfiguration.Builder setPersistGamepadsAfterDisconnect(boolean value) {
            config.persistGamepadsAfterDisconnect = value;
            return this;
        }

        public StreamConfiguration.Builder setClientRefreshRateX100(int refreshRateX100) {
            config.clientRefreshRateX100 = refreshRateX100;
            return this;
        }

        /** The rate x 100 the screen shows the stream at, apart from the stream's own; 0 when it shows none. */
        public StreamConfiguration.Builder setScreenRateX100(int screenRateX100) {
            config.screenRateX100 = screenRateX100;
            return this;
        }

        public StreamConfiguration.Builder setVirtualDisplay(boolean enabled, int scale) {
            config.virtualDisplay = enabled;
            config.virtualDisplayScale = scale;
            return this;
        }

        public StreamConfiguration.Builder setVirtualDisplayDpi(int percent) {
            config.virtualDisplayDpi = percent;
            return this;
        }

        public StreamConfiguration.Builder setImageEnhancements(Boolean rtxHdr, Boolean rtxVideo) {
            config.rtxHdr = rtxHdr;
            config.rtxVideo = rtxVideo;
            return this;
        }

        public StreamConfiguration.Builder setEmulatedController(String emulatedController) {
            config.emulatedController = emulatedController;
            return this;
        }

        public StreamConfiguration.Builder setVrr(boolean enabled) {
            config.vrr = enabled;
            return this;
        }

        public StreamConfiguration.Builder setClipboardSync(boolean enabled) {
            config.clipboardSync = enabled;
            return this;
        }

        public StreamConfiguration.Builder setHostIdentity(String hostKey, String serverId) {
            config.hostKey = hostKey;
            config.serverId = serverId;
            return this;
        }

        public StreamConfiguration.Builder setHostDisplay(HostDisplayChoice choice) {
            config.hostDisplay = choice;
            return this;
        }

        public StreamConfiguration.Builder setAudioConfiguration(MoonBridge.AudioConfiguration audioConfig) {
            config.audioConfiguration = audioConfig;
            return this;
        }
        
        public StreamConfiguration.Builder setSupportedVideoFormats(int supportedVideoFormats) {
            config.supportedVideoFormats = supportedVideoFormats;
            return this;
        }

        public StreamConfiguration.Builder setSdr10Bit(boolean sdr10Bit) {
            config.sdr10Bit = sdr10Bit;
            return this;
        }

        /** Whether this stream may ask for packed 4:4:4: the session's choice, not the saved setting. */
        public StreamConfiguration.Builder setPacked444(boolean packed444) {
            config.packed444 = packed444;
            return this;
        }

        /** Sharper colored text is Automatic, and whether PyroWave is the chosen codec. */
        public StreamConfiguration.Builder setSharpColor(boolean sharpColor, boolean pyroWaveChosen) {
            config.sharpColor = sharpColor;
            config.pyroWaveChosen = pyroWaveChosen;
            return this;
        }

        public StreamConfiguration.Builder setColorRange(int colorRange) {
            config.colorRange = colorRange;
            return this;
        }

        public StreamConfiguration.Builder setColorSpace(int colorSpace) {
            config.colorSpace = colorSpace;
            return this;
        }

        public StreamConfiguration build() {
            return config;
        }
    }
    
    private StreamConfiguration() {
        // Set default attributes
        this.app = new NvApp("Steam");
        this.width = 1280;
        this.height = 720;
        this.refreshRate = 60;
        this.launchRefreshRate = 60;
        this.bitrate = 10000;
        this.maxPacketSize = 1024;
        this.resumePacketSize = -1;
        this.remote = STREAM_CFG_AUTO;
        this.sops = true;
        this.audioConfiguration = new MoonBridge.AudioConfiguration(2, 0x3);
        this.supportedVideoFormats = MoonBridge.VIDEO_FORMAT_H264;
        this.attachedGamepadMask = 0;
    }
    
    public int getWidth() {
        return width;
    }
    
    public int getHeight() {
        return height;
    }
    
    public int getRefreshRate() {
        return refreshRate;
    }

    public int getLaunchRefreshRate() {
        return launchRefreshRate;
    }

    public int getLaunchRefreshRateX100() {
        return launchRefreshRateX100;
    }
    
    public int getBitrate() {
        return bitrate;
    }
    
    public boolean probesFirstBitrate() {
        return probeFirstBitrate;
    }

    public boolean isAutomaticBitrate() {
        return automaticBitrate;
    }

    public int getBitrateLimitKbps() {
        return bitrateLimitKbps;
    }

    public boolean getHdrStaticOnly() {
        return hdrStaticOnly;
    }

    public boolean getSpatialSound() {
        return spatialSound;
    }

    public String getAudioOutputDevice() {
        return audioOutputDevice;
    }

    public boolean getSoundAsMedia() {
        return soundAsMedia;
    }

    public boolean getMotionCover() {
        return motionCover;
    }

    /** Whether the picture will be drawn moved, by a PC that offers Frame Warp and motion cover as given. */
    public boolean movesPicture(boolean frameWarpOffered, boolean motionCoverOffered) {
        return (frameWarp && frameWarpOffered) || (motionCover && motionCoverOffered);
    }

    public FecChoice getFecChoice() {
        return fecChoice;
    }

    public boolean getRateChange() {
        return rateChange;
    }

    public int[] getOtherScreen() {
        return otherScreen == null ? null : otherScreen.clone();
    }

    public HdrBrightness getDisplayLuminance() {
        return displayLuminance;
    }

    public HdrCalibrationStore.Volume getHdrCalibration() {
        return hdrCalibration;
    }

    public int getMaxPacketSize() {
        return maxPacketSize;
    }

    public String getPauseAndPlay() { return pauseAndPlay; }

    public NvApp getApp() {
        return app;
    }

    public int getResumePacketSize() {
        return resumePacketSize;
    }

    public long getResumePacketNetwork() {
        return resumePacketNetwork;
    }

    public boolean isNeverReplace() {
        return neverReplace;
    }

    public boolean isResumeOnly() {
        return resumeOnly;
    }

    public boolean isJoinRunning() {
        return joinRunning;
    }

    public boolean isAutomaticReconnect() {
        return automaticReconnect;
    }

    public boolean getReturnsAfterSessionSwitch() {
        return returnsAfterSessionSwitch;
    }

    public boolean isIdleSessionEndAllowed() {
        return allowIdleSessionEnd;
    }
    
    public boolean getSops() {
        return sops;
    }
    
    public boolean getPlayLocalAudio() {
        return playLocalAudio;
    }
    
    public int getRemote() {
        return remote;
    }

    public MoonBridge.AudioConfiguration getAudioConfiguration() {
        return audioConfiguration;
    }

    /** The audio this host is asked for once its serverinfo is read (Surround714.forHost). */
    public void setHostAudioConfiguration(MoonBridge.AudioConfiguration audioConfig) {
        this.audioConfiguration = audioConfig;
    }
    
    public int getSupportedVideoFormats() {
        return supportedVideoFormats;
    }

    public boolean isSdr10Bit() {
        return sdr10Bit;
    }

    public boolean isPacked444() {
        return packed444;
    }

    public boolean isSharpColor() {
        return sharpColor;
    }

    public boolean isPyroWaveChosen() {
        return pyroWaveChosen;
    }

    /** Sharper colored text's pick before the launch: packed or not, and the formats it leaves. */
    void applySharpColor(boolean packed, int formats, boolean sdr10) {
        packed444 = packed;
        supportedVideoFormats = formats;
        sdr10Bit = sdr10;
    }

    public int getAttachedGamepadMask() {
        return attachedGamepadMask;
    }

    public int getPlayStationGamepadMask() {
        return playStationGamepadMask;
    }

    public boolean getPersistGamepadsAfterDisconnect() {
        return persistGamepadsAfterDisconnect;
    }

    public int getClientRefreshRateX100() {
        return clientRefreshRateX100;
    }

    public int getScreenRateX100() {
        return screenRateX100;
    }

    public boolean getVirtualDisplay() {
        return virtualDisplay;
    }

    public int getVirtualDisplayScale() {
        return virtualDisplayScale;
    }

    public int getVirtualDisplayDpi() {
        return virtualDisplayDpi;
    }

    public Boolean getRtxHdr() {
        return rtxHdr;
    }

    public Boolean getRtxVideo() {
        return rtxVideo;
    }

    public String getEmulatedController() {
        return emulatedController;
    }

    public boolean getVrr() {
        return vrr;
    }

    public boolean getClipboardSync() {
        return clipboardSync;
    }

    public HostDisplayChoice getHostDisplay() {
        return hostDisplay;
    }

    public int getColorRange() {
        return colorRange;
    }

    public int getColorSpace() {
        return colorSpace;
    }
}

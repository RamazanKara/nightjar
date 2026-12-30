package com.limelight.preferences;

import org.junit.Test;
import com.limelight.binding.video.UpscalingPolicy;

import static org.junit.Assert.*;

public class HostStreamProfileTest {
    private static HostStreamProfile legacy(String value) {
        return HostStreamProfile.deserialize(value);
    }

    @Test
    public void oldProfilesStillReadWithEveryValueTheyStored() {
        HostStreamProfile profile = legacy("1920,1080,5994,45500,100,AUTO,false,false,false,false");
        assertNull(profile.vrr);
        assertNull(profile.upscalingMode);
        assertEquals(Boolean.FALSE, profile.nativeResolution);
        assertEquals(Integer.valueOf(5994), profile.refreshRateX100);
        assertEquals(Boolean.TRUE, legacy("1920,1080,5994,45500,100,AUTO,false,false,false,false,true").vrr);
        HostStreamProfile upscaled = legacy("1920,1080,5994,45500,100,AUTO,false,false,false,false,,FSR1,70");
        assertNull(upscaled.vrr);
        assertEquals(UpscalingPolicy.Mode.FSR1, upscaled.upscalingMode);
        assertEquals(Integer.valueOf(70), upscaled.upscalingSharpness);
    }

    /** A layer's Variable refresh rate is a single switch; legacy real_vrr keys are ignored cleanly. */
    @Test
    public void aLayersVariableRefreshRateIsASingleBooleanAndIgnoresLegacyRealVrr() {
        HostStreamProfile own = new HostStreamProfile();
        own.vrr = true;
        assertEquals("v2;vrr=true", own.serialize());
        HostStreamProfile read = HostStreamProfile.deserialize(own.serialize());
        assertEquals(Boolean.TRUE, read.vrr);
        assertEquals("one value", 1, read.count());

        own.vrr = false;
        assertEquals("v2;vrr=false", own.serialize());
        own.vrr = null;
        assertTrue(own.isEmpty());

        // Legacy serialized profiles carrying real_vrr deserialize cleanly.
        HostStreamProfile legacyFastest = HostStreamProfile.deserialize("v2;vrr=true;real_vrr=false");
        assertEquals(Boolean.TRUE, legacyFastest.vrr);
        HostStreamProfile merged = new HostStreamProfile();
        merged.take(HostStreamProfile.Field.VRR, legacyFastest);
        assertEquals(Boolean.TRUE, merged.vrr);

        assertTrue(HostStreamProfile.deserialize("v2;real_vrr=false").isEmpty());
    }

    @Test
    public void invalidUpscalingProfilesAreRejected() {
        String prefix = "1280,720,6000,10000,100,AUTO,false,false,false,false,";
        for (String suffix : new String[] {"true,FSR1,-1", "true,FSR1,101", "true,FSR1", "true,unknown,50"}) {
            assertThrows(IllegalArgumentException.class, () -> HostStreamProfile.deserialize(prefix + suffix));
        }
        for (String value : new String[] {"v2;upscaling=FSR1:", "v2;upscaling=FSR1:101", "v2;sharpness=101", "v2;hdr=yes",
                "v2;bitrate=499", "v2;res=1x1", "v2;res=native2", "v2;codec=UNKNOWN", "v2;nokey"}) {
            assertThrows(value, IllegalArgumentException.class, () -> HostStreamProfile.deserialize(value));
        }
    }

    @Test
    public void sharpnessAndUpscalingModeOverrideIndependently() {
        PreferenceConfiguration config = new PreferenceConfiguration();
        config.upscalingMode = UpscalingPolicy.Mode.FSR1;
        config.upscalingSharpness = 50;
        HostStreamProfile sharpness = HostStreamProfile.deserialize("v2;sharpness=70");
        assertFalse(sharpness.isEmpty());
        sharpness.copy().applyTo(config);
        assertEquals(UpscalingPolicy.Mode.FSR1, config.upscalingMode);
        assertEquals(70, config.upscalingSharpness);
        config.upscalingMode = UpscalingPolicy.Mode.SGSR1;
        sharpness.applyTo(config);
        assertEquals(UpscalingPolicy.Mode.SGSR1, config.upscalingMode);
        HostStreamProfile.deserialize("v2;upscaling=FSR1").applyTo(config);
        assertEquals(UpscalingPolicy.Mode.FSR1, config.upscalingMode);
        assertEquals(70, config.upscalingSharpness);
        HostStreamProfile.deserialize("v2;upscaling=SGSR1:30").applyTo(config);
        assertEquals(UpscalingPolicy.Mode.SGSR1, config.upscalingMode);
        assertEquals(30, config.upscalingSharpness);
        // The removed Temporal choice reads as SGSR.
        HostStreamProfile.deserialize("v2;upscaling=SGSR2:40").applyTo(config);
        assertEquals(UpscalingPolicy.Mode.SGSR1, config.upscalingMode);
        assertEquals(40, config.upscalingSharpness);
    }

    @Test
    public void unsetValuesFollowTheGlobalSettings() {
        PreferenceConfiguration config = new PreferenceConfiguration();
        config.width = 2184;
        config.height = 1968;
        config.resolutionFollowsScreen = true;
        config.fps = 120;
        config.bitrate = 150000;
        config.vrr = true;
        config.enableHdr = true;
        config.videoFormat = PreferenceConfiguration.FormatOption.FORCE_AV1;
        HostStreamProfile profile = new HostStreamProfile();
        assertTrue(profile.isEmpty());
        assertEquals("v2", profile.serialize());
        profile.bitrate = 80000;
        HostStreamProfile.deserialize(profile.serialize()).applyTo(config);
        assertEquals(80000, config.bitrate);
        assertEquals(2184, config.width);
        assertTrue(config.resolutionFollowsScreen);
        assertTrue(config.vrr);
        assertTrue(config.enableHdr);
        assertEquals(PreferenceConfiguration.FormatOption.FORCE_AV1, config.videoFormat);
    }

    @Test
    public void ownValuesSurviveStorageAndOverrideTheGlobalOnes() {
        HostStreamProfile profile = new HostStreamProfile();
        profile.nativeResolution = false;
        profile.width = 1600;
        profile.height = 2560;
        profile.refreshRateX100 = 11988;
        profile.bitrate = 280000;
        profile.renderScale = 150;
        profile.codec = PreferenceConfiguration.FormatOption.FORCE_PYROWAVE;
        profile.virtualDisplay = profile.hdr = profile.fullRange = profile.yuv444 = true;
        profile.vrr = false;
        profile.upscalingMode = UpscalingPolicy.Mode.SGSR1;
        profile.upscalingSharpness = 30;
        HostStreamProfile restored = HostStreamProfile.deserialize(profile.serialize());
        assertEquals(profile.serialize(), restored.serialize());
        PreferenceConfiguration config = new PreferenceConfiguration();
        config.vrr = true;
        config.resolutionFollowsScreen = true;
        restored.applyTo(config);
        assertEquals(1600, config.width);
        assertEquals(2560, config.height);
        assertFalse(config.resolutionFollowsScreen);
        assertEquals(11988, config.launchRefreshRateX100);
        assertEquals(120, config.fps);
        assertEquals(280000, config.bitrate);
        assertEquals(150, config.virtualDisplayScale);
        assertEquals(PreferenceConfiguration.FormatOption.FORCE_PYROWAVE, config.videoFormat);
        assertTrue(config.virtualDisplay);
        assertTrue(config.enableHdr);
        assertTrue(config.fullRange);
        assertTrue(config.enableYuv444);
        assertFalse(config.vrr);
        assertEquals(UpscalingPolicy.Mode.SGSR1, config.upscalingMode);
        assertEquals(30, config.upscalingSharpness);
    }

    @Test
    public void ownSwitchesCanTurnGlobalOnesOff() {
        PreferenceConfiguration config = new PreferenceConfiguration();
        config.virtualDisplay = config.enableHdr = config.fullRange = config.enableYuv444 = config.vrr = true;
        HostStreamProfile.deserialize("v2;virtual=false;hdr=false;full_range=false;yuv444=false;vrr=false").applyTo(config);
        assertFalse(config.virtualDisplay);
        assertFalse(config.enableHdr);
        assertFalse(config.fullRange);
        assertFalse(config.enableYuv444);
        assertFalse(config.vrr);
    }

    @Test
    public void oldProfilesKeepOnlyTheValuesThatDifferFromTheGlobalOnes() {
        PreferenceConfiguration global = new PreferenceConfiguration();
        global.resolutionFollowsScreen = true;
        global.width = 2184;
        global.height = 1968;
        global.fps = 120;
        global.bitrate = 150000;
        global.virtualDisplayScale = 100;
        global.videoFormat = PreferenceConfiguration.FormatOption.AUTO;
        global.vrr = false;
        // A native profile saved with every other value copied: nothing of its own is left.
        assertEquals("", HostStreamProfile.migrateToOverrides(
                "2184,1968,12000,150000,100,AUTO,false,false,false,false,false,OFF,50,native", global));
        // Before the native marker existed, profiles stored the resolved screen size.
        assertEquals("", HostStreamProfile.migrateToOverrides(
                "2184,1968,12000,150000,100,AUTO,false,false,false,false,false,OFF,50", global));
        // PyroWave and its bitrate were chosen for the PC; the stale VRR copy follows the global switch.
        assertEquals("v2;bitrate=800000;codec=FORCE_PYROWAVE", HostStreamProfile.migrateToOverrides(
                "2184,1968,12000,800000,100,FORCE_PYROWAVE,false,false,false,false,true,OFF,50,native", global));
        // A fixed size stays fixed.
        assertEquals("v2;res=2560x1440", HostStreamProfile.migrateToOverrides(
                "2560,1440,12000,150000,100,AUTO,false,false,false,false", global));
        // Converted profiles are left alone.
        assertNull(HostStreamProfile.migrateToOverrides("v2;bitrate=800000", global));
    }

    @Test
    public void newerEntriesAreIgnoredAndEmptyProfilesSerializeAsTheFormatOnly() {
        HostStreamProfile profile = HostStreamProfile.deserialize("v2;hdr=true;future=1");
        assertEquals(Boolean.TRUE, profile.hdr);
        assertEquals("v2;hdr=true", profile.serialize());
        assertTrue(HostStreamProfile.deserialize("v2").isEmpty());
    }

    @Test
    public void fractionalRefreshIsExactAndAcceptsLocalizedDecimalSeparator() {
        assertEquals(5994, HostStreamProfile.parseRefreshRate("59.94"));
        assertEquals(11988, HostStreamProfile.parseRefreshRate("119,88"));
        assertEquals(24000, HostStreamProfile.parseRefreshRate(" 240 "));
        assertEquals("59.94", HostStreamProfile.formatRefreshRate(5994));
        assertEquals("120", HostStreamProfile.formatRefreshRate(12000));
    }

    @Test
    public void bitrateIsEnteredInMbpsAndStoredInKbps() {
        int pyroWave = HostStreamProfile.PYROWAVE_MAX_BITRATE_KBPS;
        assertEquals(280000, HostStreamProfile.parseBitrateMbps("280", pyroWave));
        assertEquals(10500, HostStreamProfile.parseBitrateMbps("10,5", pyroWave));
        assertEquals(500, HostStreamProfile.parseBitrateMbps(" 0.5 ", pyroWave));
        assertEquals(1600000, HostStreamProfile.parseBitrateMbps("1600", pyroWave));
        assertEquals(8000000, HostStreamProfile.parseBitrateMbps("8000", pyroWave));
        assertEquals("10", HostStreamProfile.formatBitrateMbps(10000));
        assertEquals("12.345", HostStreamProfile.formatBitrateMbps(12345));
        for (String value : new String[] {"0.4", "8000.001", "1.0005", "NaN", ""}) {
            assertThrows(value, IllegalArgumentException.class, () -> HostStreamProfile.parseBitrateMbps(value, pyroWave));
        }
    }

    @Test
    public void invalidRefreshCannotBeSilentlyRoundedOrOverflow() {
        for (String value : new String[] {"59.999", "0", "1000.01", "NaN", "Infinity", "2147483648", ""}) {
            assertThrows(value, IllegalArgumentException.class, () -> HostStreamProfile.parseRefreshRate(value));
        }
    }

    @Test
    public void malformedAndOutOfRangeStoredValuesAreRejected() {
        for (String value : new String[] {
                "1280,720,6000", "1280,720,6000,10000,100,UNKNOWN,false,false,false,false",
                "0,720,6000,10000,100,AUTO,false,false,false,false",
                "1280,16385,6000,10000,100,AUTO,false,false,false,false",
                "1280,720,6000,499,100,AUTO,false,false,false,false",
                "1280,720,6000,8000001,100,AUTO,false,false,false,false",
                "v2;bitrate=8000001",
                "1280,720,6000,10000,201,AUTO,false,false,false,false"}) {
            assertThrows(IllegalArgumentException.class, () -> HostStreamProfile.deserialize(value));
        }
        assertEquals(Integer.valueOf(8000000), HostStreamProfile.deserialize("v2;bitrate=8000000").bitrate);
    }

    @Test
    public void nativeProfilesRoundTrip() {
        HostStreamProfile read = HostStreamProfile.deserialize("v2;res=native;codec=FORCE_PYROWAVE");
        assertEquals(Boolean.TRUE, read.nativeResolution);
        assertEquals("v2;res=native;codec=FORCE_PYROWAVE", read.serialize());
        PreferenceConfiguration config = new PreferenceConfiguration();
        read.applyTo(config);
        assertTrue(config.resolutionFollowsScreen);
        assertEquals(Boolean.TRUE, HostStreamProfile.deserialize(
                "2184,1968,12000,80000,100,AUTO,false,false,false,false,native").nativeResolution);
    }

    @Test
    public void profilesStuckAt1080pBecomeNativeOnce() {
        String stuck = "1920,1080,12000,150000,100,FORCE_PYROWAVE,true,false,false,true,true,OFF,50";
        String migrated = HostStreamProfile.migrateToNative(stuck);
        assertEquals(stuck + ",native", migrated);
        assertNull(HostStreamProfile.migrateToNative(migrated));
        assertNull(HostStreamProfile.migrateToNative("2560,1440,12000,150000,100,AUTO,false,false,false,false"));
    }
    @Test
    public void framePacingIsAValueOfItsOwnThatOlderBuildsSkip() {
        HostStreamProfile profile = HostStreamProfile.deserialize("v2;bitrate=20000;pacing=cap-fps");
        assertEquals("cap-fps", profile.pacing);
        assertEquals("v2;bitrate=20000;pacing=cap-fps", profile.serialize());
        assertEquals(2, profile.count());
        PreferenceConfiguration config = new PreferenceConfiguration();
        profile.applyTo(config);
        assertEquals(PreferenceConfiguration.FRAME_PACING_CAP_FPS, config.framePacing);
        assertThrows(IllegalArgumentException.class, () -> HostStreamProfile.deserialize("v2;pacing=fast"));
        // A value from a newer build is left to the layers below.
        assertEquals("v2;hdr=true", HostStreamProfile.deserialize("v2;hdr=true;future=1").serialize());
    }

    @Test
    public void aPcCanHaveItsOwnDisplayScaleApartFromItsRenderScale() {
        HostStreamProfile profile = HostStreamProfile.deserialize("v2;scale=100;dpi=200");
        assertEquals(Integer.valueOf(200), profile.displayScale);
        assertEquals("v2;scale=100;dpi=200", profile.serialize());
        PreferenceConfiguration config = new PreferenceConfiguration();
        config.virtualDisplayScale = 150;
        profile.applyTo(config);
        assertEquals(100, config.virtualDisplayScale);
        assertEquals(200, config.virtualDisplayDpi);
        // "PC's own" set for one PC overrides a scale chosen for all PCs.
        config.virtualDisplayDpi = 150;
        HostStreamProfile.deserialize("v2;dpi=0").applyTo(config);
        assertEquals(0, config.virtualDisplayDpi);
        // Unset, the PC follows the setting for all PCs.
        config.virtualDisplayDpi = 150;
        HostStreamProfile.deserialize("v2;hdr=true").applyTo(config);
        assertEquals(150, config.virtualDisplayDpi);
        // A scale Windows does not offer would fail the launch: it reads as the PC's own, and
        // the PC's other values stay.
        for (String unknown : new String[] {"130", "275", "600", "junk"}) {
            HostStreamProfile kept = HostStreamProfile.deserialize("v2;bitrate=20000;dpi=" + unknown + ";hdr=true");
            assertEquals(unknown, Integer.valueOf(0), kept.displayScale);
            assertEquals(unknown, Integer.valueOf(20000), kept.bitrate);
            assertEquals(unknown, Boolean.TRUE, kept.hdr);
        }
    }

    @Test
    public void aStoredDisplayScaleOutsideTheChoicesKeepsThePcsOwn() {
        assertEquals(0, PreferenceConfiguration.virtualDisplayDpi("0"));
        assertEquals(175, PreferenceConfiguration.virtualDisplayDpi("175"));
        assertEquals(500, PreferenceConfiguration.virtualDisplayDpi("500"));
        assertEquals(0, PreferenceConfiguration.virtualDisplayDpi("130"));
        assertEquals(0, PreferenceConfiguration.virtualDisplayDpi("600"));
        assertEquals(0, PreferenceConfiguration.virtualDisplayDpi("-100"));
        assertEquals(0, PreferenceConfiguration.virtualDisplayDpi("junk"));
    }

    @Test
    public void aPcsImageEnhancementChoicesRoundTripAndOverrideTheAppSetting() {
        HostStreamProfile profile = HostStreamProfile.deserialize("v2;rtx_hdr=on;rtx_video=off");
        assertEquals(HostStreamProfile.RTX_ENHANCE_ON, profile.rtxHdr);
        assertEquals(HostStreamProfile.RTX_ENHANCE_OFF, profile.rtxVideo);
        assertEquals("v2;rtx_hdr=on;rtx_video=off", profile.serialize());
        PreferenceConfiguration config = new PreferenceConfiguration();
        assertNull(config.rtxHdr);
        assertNull(config.rtxVideo);
        profile.applyTo(config);
        assertEquals(Boolean.TRUE, config.rtxHdr);
        assertEquals(Boolean.FALSE, config.rtxVideo);

        // Explicit "host" overrides an outer "on"/"off" layer back to the PC's own setting (null).
        HostStreamProfile hostOverride = HostStreamProfile.deserialize("v2;rtx_hdr=host;rtx_video=host");
        assertEquals(HostStreamProfile.RTX_ENHANCE_HOST, hostOverride.rtxHdr);
        assertEquals(HostStreamProfile.RTX_ENHANCE_HOST, hostOverride.rtxVideo);
        assertEquals("v2;rtx_hdr=host;rtx_video=host", hostOverride.serialize());
        hostOverride.applyTo(config);
        assertNull(config.rtxHdr);
        assertNull(config.rtxVideo);

        // Legacy persisted true/false/1/0 tokens remain readable and normalize to on/off.
        HostStreamProfile legacyBool = HostStreamProfile.deserialize("v2;rtx_hdr=true;rtx_video=false");
        assertEquals(HostStreamProfile.RTX_ENHANCE_ON, legacyBool.rtxHdr);
        assertEquals(HostStreamProfile.RTX_ENHANCE_OFF, legacyBool.rtxVideo);
        assertEquals("v2;rtx_hdr=on;rtx_video=off", legacyBool.serialize());

        HostStreamProfile legacyNum = HostStreamProfile.deserialize("v2;rtx_hdr=1;rtx_video=0");
        assertEquals(HostStreamProfile.RTX_ENHANCE_ON, legacyNum.rtxHdr);
        assertEquals(HostStreamProfile.RTX_ENHANCE_OFF, legacyNum.rtxVideo);

        assertThrows(IllegalArgumentException.class, () -> HostStreamProfile.deserialize("v2;rtx_hdr=maybe"));
        assertThrows(IllegalArgumentException.class, () -> HostStreamProfile.deserialize("v2;rtx_video=2"));

        // Unset, they inherit from the layer below.
        assertTrue(HostStreamProfile.deserialize("v2").isEmpty());
        assertFalse(HostStreamProfile.deserialize("v2;rtx_video=true").isEmpty());
        assertFalse(HostStreamProfile.deserialize("v2;rtx_hdr=host").isEmpty());
    }

    @Test
    public void keepOnlyDifferencesFromPrunesMatchingRtxEnhancementsAndKeepsOverrides() {
        PreferenceConfiguration global = new PreferenceConfiguration();
        global.rtxHdr = null; // host
        global.rtxVideo = Boolean.TRUE; // on

        HostStreamProfile matching = HostStreamProfile.deserialize("v2;rtx_hdr=host;rtx_video=on");
        matching.keepOnlyDifferencesFrom(global);
        assertNull(matching.rtxHdr);
        assertNull(matching.rtxVideo);
        assertTrue(matching.isEmpty());

        HostStreamProfile differing = HostStreamProfile.deserialize("v2;rtx_hdr=on;rtx_video=host");
        differing.keepOnlyDifferencesFrom(global);
        assertEquals(HostStreamProfile.RTX_ENHANCE_ON, differing.rtxHdr);
        assertEquals(HostStreamProfile.RTX_ENHANCE_HOST, differing.rtxVideo);

        global.rtxHdr = Boolean.TRUE;
        global.rtxVideo = Boolean.FALSE;
        HostStreamProfile mixed = HostStreamProfile.deserialize("v2;rtx_hdr=host;rtx_video=off");
        mixed.keepOnlyDifferencesFrom(global);
        assertEquals(HostStreamProfile.RTX_ENHANCE_HOST, mixed.rtxHdr);
        assertNull(mixed.rtxVideo);
    }

    @Test
    public void everyFieldCanBeCopiedAloneAndFallsThroughWhenUnset() {
        HostStreamProfile full = HostStreamProfile.deserialize("v2;res=1920x1080;refresh=6000;bitrate=20000;" +
                "scale=150;dpi=175;codec=FORCE_AV1;virtual=true;hdr=true;full_range=true;yuv444=true;vrr=false;" +
                "upscaling=FSR1;sharpness=60;pacing=balanced;rtx_hdr=true;rtx_video=false;hdr_format=hdr10;host_audio=true;mute_audio=false;gamepad=steam;" +
                "sdr10=true;frame_warp=true;frame_generation=own;vulkan_render=true;osc=false;osc_below=true;gyro_fallback=true;touch_mode=2;audio=51;" +
                "usb_auto_forwarding=false");
        assertEquals(HostStreamProfile.Field.values().length, full.count());
        HostStreamProfile copy = new HostStreamProfile();
        for (HostStreamProfile.Field field : HostStreamProfile.Field.values()) {
            assertTrue(field.name(), full.has(field));
            assertFalse(field.name(), copy.has(field));
            copy.take(field, full);
            assertTrue(field.name(), copy.has(field));
        }
        assertEquals(full.serialize(), copy.serialize());
        for (HostStreamProfile.Field field : HostStreamProfile.Field.values()) {
            copy.take(field, new HostStreamProfile());
        }
        assertTrue(copy.isEmpty());
    }

    @Test
    public void lenientDeserializeKeepsValidFieldsAndSkipsUnknownOrCorruptTokens() {
        HostStreamProfile profile = HostStreamProfile.deserializeLenient(
                "v2;bitrate=30000;res=99999x1;hdr=maybe;fps=bad;unknown_key=value;yuv444=true");
        assertEquals(Integer.valueOf(30000), profile.bitrate);
        assertEquals(Boolean.TRUE, profile.yuv444);
        assertNull(profile.hdr);
        assertNull(profile.width);
    }

    @Test
    public void clearVideoCrashFieldsClearsHdrChromaAndScaleWhileKeepingAudioOrBitrate() {
        HostStreamProfile profile = HostStreamProfile.deserialize(
                "v2;bitrate=40000;hdr=true;yuv444=true;full_range=true;codec=FORCE_AV1;scale=125;"
                        + "vrr=true;real_vrr=true;upscaling=FSR1;sharpness=70;pacing=balanced;"
                        + "host_times=true;newest=false;virtual=true;host_audio=true;gamepad=steam");
        assertTrue(profile.clearVideoCrashFields());
        assertNull(profile.hdr);
        assertNull(profile.yuv444);
        assertNull(profile.fullRange);
        assertNull(profile.codec);
        assertNull(profile.vrr);
        assertNull(profile.upscalingMode);
        assertNull(profile.upscalingSharpness);
        assertNull(profile.pacing);
        assertEquals(Integer.valueOf(40000), profile.bitrate);
        assertEquals(Integer.valueOf(125), profile.renderScale);
        assertEquals(Boolean.TRUE, profile.virtualDisplay);
        assertEquals(Boolean.TRUE, profile.playHostAudio);
        assertEquals("steam", profile.emulatedController);
        assertFalse(profile.clearVideoCrashFields());
    }

    @Test
    public void muteOverrideCanUndoInheritedMuteWithoutChangingHostPlayback() {
        PreferenceConfiguration config = new PreferenceConfiguration();
        config.muteAudio = true;
        config.playHostAudio = true;
        HostStreamProfile own = HostStreamProfile.deserialize("v2;mute_audio=false");
        assertEquals("v2;mute_audio=false", own.serialize());
        own.applyTo(config);
        assertFalse(config.muteAudio);
        assertTrue(config.playHostAudio);
        own.keepOnlyDifferencesFrom(config);
        assertTrue(own.isEmpty());
    }

    @Test
    public void playHostAudioOverridesRoundTripAndFollowLayers() {
        HostStreamProfile own = new HostStreamProfile();
        own.playHostAudio = true;
        assertFalse(own.isEmpty());
        assertTrue(own.has(HostStreamProfile.Field.PLAY_HOST_AUDIO));
        assertEquals(1, own.count());
        assertEquals("v2;host_audio=true", own.serialize());

        HostStreamProfile restored = HostStreamProfile.deserialize(own.serialize());
        assertEquals(Boolean.TRUE, restored.playHostAudio);
        PreferenceConfiguration config = new PreferenceConfiguration();
        config.playHostAudio = false;
        restored.applyTo(config);
        assertTrue(config.playHostAudio);

        HostStreamProfile off = HostStreamProfile.deserialize("v2;host_audio=false");
        off.applyTo(config);
        assertFalse(config.playHostAudio);

        HostStreamProfile merged = new HostStreamProfile();
        merged.take(HostStreamProfile.Field.PLAY_HOST_AUDIO, restored);
        assertEquals(Boolean.TRUE, merged.playHostAudio);

        PreferenceConfiguration global = new PreferenceConfiguration();
        global.playHostAudio = true;
        restored.keepOnlyDifferencesFrom(global);
        assertNull(restored.playHostAudio);
        assertTrue(restored.isEmpty());
    }

    @Test
    public void emulatedControllerOverridesRoundTripPruneAndNormalizeAliases() {
        HostStreamProfile own = new HostStreamProfile();
        own.emulatedController = EmulatedControllerPolicy.STEAM;
        assertFalse(own.isEmpty());
        assertTrue(own.has(HostStreamProfile.Field.EMULATED_CONTROLLER));
        assertEquals(1, own.count());
        assertEquals("v2;gamepad=steam", own.serialize());

        HostStreamProfile restored = HostStreamProfile.deserialize(own.serialize());
        assertEquals("steam", restored.emulatedController);
        PreferenceConfiguration config = new PreferenceConfiguration();
        config.emulatedController = "auto";
        restored.applyTo(config);
        assertEquals("steam", config.emulatedController);

        // Aliases normalize on parse; explicit auto stays non-empty so it can clear an outer layer.
        HostStreamProfile alias = HostStreamProfile.deserialize("v2;gamepad=vhf_steam");
        assertEquals("steam", alias.emulatedController);
        assertEquals("v2;gamepad=steam", alias.serialize());

        HostStreamProfile autoOverride = HostStreamProfile.deserialize("v2;gamepad=auto");
        assertFalse(autoOverride.isEmpty());
        assertEquals("auto", autoOverride.emulatedController);
        autoOverride.applyTo(config);
        assertEquals("auto", config.emulatedController);

        assertThrows(IllegalArgumentException.class, () -> HostStreamProfile.deserialize("v2;gamepad=bogus"));

        PreferenceConfiguration global = new PreferenceConfiguration();
        global.emulatedController = "xbox";
        autoOverride.keepOnlyDifferencesFrom(global);
        assertEquals("auto", autoOverride.emulatedController);
        global.emulatedController = "auto";
        autoOverride.keepOnlyDifferencesFrom(global);
        assertNull(autoOverride.emulatedController);
        assertTrue(autoOverride.isEmpty());
    }

    @Test
    public void extendedPerGameOverridesRoundTripApplyAndPrune() {
        HostStreamProfile own = new HostStreamProfile();
        own.sdr10bit = true;
        own.frameWarp = true;
        own.onscreenController = false;
        own.oscBelow = true;
        own.gamepadMotionFallback = true;
        own.touchMode = 2;
        own.audioConfig = "51";
        assertEquals(7, own.count());

        String serialized = own.serialize();
        HostStreamProfile restored = HostStreamProfile.deserialize(serialized);
        assertEquals(Boolean.TRUE, restored.sdr10bit);
        assertEquals(Boolean.TRUE, restored.frameWarp);
        assertEquals(Boolean.FALSE, restored.onscreenController);
        assertEquals(Boolean.TRUE, restored.oscBelow);
        assertEquals(Boolean.TRUE, restored.gamepadMotionFallback);
        assertEquals(Integer.valueOf(2), restored.touchMode);
        assertEquals("51", restored.audioConfig);

        PreferenceConfiguration config = new PreferenceConfiguration();
        restored.applyTo(config);
        assertTrue(config.enableSdr10Bit);
        assertTrue(config.frameWarp);
        assertFalse(config.onscreenController);
        assertTrue(config.oscBelow);
        assertTrue(config.gamepadMotionSensorsFallbackToDevice);
        assertEquals(2, config.touchMode);
        assertEquals(com.limelight.nvstream.jni.MoonBridge.AUDIO_CONFIGURATION_51_SURROUND, config.audioConfiguration);

        // Video crash reset clears video-affecting sdr10bit and frameWarp but keeps control/audio fields.
        assertTrue(restored.clearVideoCrashFields());
        assertNull(restored.sdr10bit);
        assertNull(restored.frameWarp);
        assertEquals("51", restored.audioConfig);

        assertThrows(IllegalArgumentException.class, () -> HostStreamProfile.deserialize("v2;audio=99"));
        assertThrows(IllegalArgumentException.class, () -> HostStreamProfile.deserialize("v2;touch_mode=9"));
    }

    @Test
    public void vulkanRenderOverridesRoundTripApplyPruneAndClearOnCrashReset() {
        HostStreamProfile own = new HostStreamProfile();
        assertNull(own.vulkanRender);
        assertFalse(own.has(HostStreamProfile.Field.VULKAN_RENDER));

        own.vulkanRender = true;
        assertFalse(own.isEmpty());
        assertTrue(own.has(HostStreamProfile.Field.VULKAN_RENDER));
        assertEquals(1, own.count());
        assertEquals("v2;vulkan_render=true", own.serialize());

        HostStreamProfile restored = HostStreamProfile.deserialize(own.serialize());
        assertEquals(Boolean.TRUE, restored.vulkanRender);

        // Overrides global off -> on.
        PreferenceConfiguration config = new PreferenceConfiguration();
        config.vulkanRender = false;
        restored.applyTo(config);
        assertTrue(config.vulkanRender);

        // Explicit false overrides global on -> off.
        HostStreamProfile off = HostStreamProfile.deserialize("v2;vulkan_render=false");
        assertEquals("v2;vulkan_render=false", off.serialize());
        off.applyTo(config);
        assertFalse(config.vulkanRender);

        // Unset (null) inherits global setting untouched.
        config.vulkanRender = true;
        new HostStreamProfile().applyTo(config);
        assertTrue(config.vulkanRender);

        // take() copies both set and unset states.
        HostStreamProfile taken = new HostStreamProfile();
        taken.take(HostStreamProfile.Field.VULKAN_RENDER, restored);
        assertEquals(Boolean.TRUE, taken.vulkanRender);
        taken.take(HostStreamProfile.Field.VULKAN_RENDER, new HostStreamProfile());
        assertNull(taken.vulkanRender);

        // keepOnlyDifferencesFrom prunes matching global values and keeps differing ones.
        PreferenceConfiguration global = new PreferenceConfiguration();
        global.vulkanRender = false;
        HostStreamProfile diff = HostStreamProfile.deserialize("v2;vulkan_render=true");
        diff.keepOnlyDifferencesFrom(global);
        assertEquals(Boolean.TRUE, diff.vulkanRender);
        global.vulkanRender = true;
        diff.keepOnlyDifferencesFrom(global);
        assertNull(diff.vulkanRender);
        assertTrue(diff.isEmpty());

        // Invalid boolean is rejected strictly and skipped leniently.
        assertThrows(IllegalArgumentException.class, () -> HostStreamProfile.deserialize("v2;vulkan_render=yes"));
        HostStreamProfile lenient = HostStreamProfile.deserializeLenient("v2;bitrate=30000;vulkan_render=yes");
        assertEquals(Integer.valueOf(30000), lenient.bitrate);
        assertNull(lenient.vulkanRender);

        // Crash reset clears vulkan_render while preserving non-video overrides.
        HostStreamProfile crash = HostStreamProfile.deserialize("v2;vulkan_render=true;host_audio=true");
        assertTrue(crash.clearVideoCrashFields());
        assertNull(crash.vulkanRender);
        assertEquals(Boolean.TRUE, crash.playHostAudio);
        assertFalse(crash.clearVideoCrashFields());
    }
}

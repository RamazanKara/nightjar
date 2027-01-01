package com.limelight.preferences;

import android.app.Application;
import android.content.Context;
import android.content.SharedPreferences;
import android.preference.PreferenceManager;

import org.junit.After;
import org.junit.Test;
import org.junit.runner.RunWith;
import org.robolectric.RuntimeEnvironment;
import org.robolectric.annotation.Config;

import java.util.Arrays;
import java.util.Collections;
import java.util.HashMap;
import java.util.HashSet;
import java.util.Map;

import static org.junit.Assert.*;

@RunWith(org.robolectric.RobolectricTestRunner.class)
@Config(sdk = 28, application = Application.class,
        shadows = com.limelight.PcViewLifecycleTest.NoNativeMoonBridge.class,
        instrumentedPackages = "com.limelight.nvstream.jni")
public class StreamProfilesTest {
    private final Application app = RuntimeEnvironment.getApplication();

    @After
    public void clear() {
        for (String name : new String[] {StreamProfiles.PREFERENCES, "AppStreamSettings", "HostStreamProfiles"}) {
            app.getSharedPreferences(name, Context.MODE_PRIVATE).edit().clear().commit();
        }
        PreferenceManager.getDefaultSharedPreferences(app).edit().clear().commit();
    }

    private static HostStreamProfile values(String serialized) {
        return HostStreamProfile.deserialize(serialized);
    }

    @Test
    public void gameProfileOnlyReplacesTheAutomaticChoice() {
        String desk = StreamProfiles.create(app, "Desk", values("v2;bitrate=10000"));
        String couch = StreamProfiles.create(app, "Couch", values("v2;bitrate=30000;refresh=12000"));
        StreamProfiles.setActive(app, desk);
        PreferenceConfiguration main = new PreferenceConfiguration();
        AppStreamSettings.save(app, "pc", "game", 7, values("v2;bitrate=20000"));
        assertEquals(desk, StreamLayers.resolve(PreferenceReader.layerInput(app, main, "pc", "game", 7)).profileId);
        AppStreamSettings.chooseProfile(app, "pc", "game", 7, "Game", couch);
        assertNull(AppStreamSettings.profile(app, "other", "game", null, 7));
        assertNull(AppStreamSettings.profile(app, "pc", "other", null, 7));
        assertEquals(couch, AppStreamSettings.profile(app, "pc", "", "game", 9));
        assertEquals(couch, StreamLayers.resolve(PreferenceReader.layerInput(app, main, "pc", "", null, 7, "Game", null)).profileId);
        assertEquals(desk, StreamLayers.resolve(PreferenceReader.layerInput(app, main, "pc", "", null, 7, "Other", null)).profileId);
        StreamProfiles.rename(app, couch, "Living room");
        StreamLayers.Input in = PreferenceReader.layerInput(app, main, "pc", "game", 7);
        in.pcValues = "v2;refresh=6000;bitrate=5000";
        StreamLayers.Result result = StreamLayers.resolve(in);
        assertEquals("Living room", result.profileName);
        assertEquals(Integer.valueOf(6000), result.values.refreshRateX100);
        assertEquals(Integer.valueOf(20000), result.values.bitrate);
        try {
            PreferenceReader.pinnedProfile = desk;
            assertEquals(desk, StreamLayers.resolve(PreferenceReader.layerInput(app, main, "pc", "game", 7)).profileId);
        } finally {
            PreferenceReader.pinnedProfile = null;
        }
        assertEquals(couch, StreamLayers.resolve(PreferenceReader.layerInput(app, main, "pc", "game", 7)).profileId);
        StreamProfiles.delete(app, couch);
        StreamProfiles.create(app, "Living room", new HostStreamProfile());
        result = StreamLayers.resolve(PreferenceReader.layerInput(app, main, "pc", "game", 7));
        assertEquals(desk, result.profileId);
        assertTrue(result.problems.isEmpty());
    }

    @Test
    public void profilesKeepTheirOrderNamesAndValues() {
        String home = StreamProfiles.create(app, " Home 4K120 ", values("v2;res=3840x2160;refresh=12000"));
        String hotel = StreamProfiles.create(app, "Hotel", values("v2;bitrate=10000;pacing=smoothness"));
        StreamProfiles.Snapshot profiles = StreamProfiles.load(app);
        assertEquals(Arrays.asList(home, hotel), Arrays.asList(profiles.names.keySet().toArray()));
        assertEquals("Home 4K120", profiles.name(home));
        assertEquals("smoothness", profiles.valuesOrEmpty(hotel).pacing);

        StreamProfiles.rename(app, hotel, "Travel");
        StreamProfiles.saveValues(app, hotel, values("v2;bitrate=8000"));
        profiles = StreamProfiles.load(app);
        assertEquals("Travel", profiles.name(hotel));
        assertEquals(Integer.valueOf(8000), profiles.valuesOrEmpty(hotel).bitrate);
        assertNull(profiles.valuesOrEmpty(hotel).pacing);
    }

    @Test
    public void deletingAProfileClearsEveryChoiceThatNamesIt() {
        String home = StreamProfiles.create(app, "Home", new HostStreamProfile());
        String mobile = StreamProfiles.create(app, "Mobile", values("v2;bitrate=5000"));
        StreamProfiles.setActive(app, mobile);
        StreamProfiles.setAuto(app, true);
        StreamProfiles.setRule(app, StreamLayers.Network.MOBILE, mobile);
        StreamProfiles.setRule(app, StreamLayers.Network.HOME_WIFI, home);
        StreamProfiles.delete(app, mobile);

        StreamProfiles.Snapshot profiles = StreamProfiles.load(app);
        assertFalse(profiles.exists(mobile));
        assertNull(profiles.activeId);
        assertNull(profiles.rule(StreamLayers.Network.MOBILE));
        assertEquals(home, profiles.rule(StreamLayers.Network.HOME_WIFI));
        assertEquals(Collections.singleton(home), profiles.names.keySet());
        assertNull(profiles.rawValues(mobile));
        // A new profile never reuses the deleted one's ID, so old references can't point at it.
        String next = StreamProfiles.create(app, "Next", new HostStreamProfile());
        assertNotEquals(mobile, next);
    }

    @Test
    public void namesMustBeFilledShortAndUnique() {
        StreamProfiles.create(app, "Hotel", new HostStreamProfile());
        StreamProfiles.Snapshot profiles = StreamProfiles.load(app);
        String hotel = profiles.names.keySet().iterator().next();
        assertEquals(StreamProfiles.NameProblem.EMPTY, profiles.checkName("  ", null));
        assertEquals(StreamProfiles.NameProblem.TAKEN, profiles.checkName(" hotel ", null));
        assertNull(profiles.checkName("HOTEL", hotel));
        assertEquals(StreamProfiles.NameProblem.TOO_LONG, profiles.checkName("x".repeat(StreamProfiles.MAX_NAME + 1), null));
        assertNull(profiles.checkName("x".repeat(StreamProfiles.MAX_NAME), null));
        assertEquals("Hotel 2", profiles.freeName("Hotel"));
        assertEquals("Lake", profiles.freeName("Lake"));
        String longName = "y".repeat(StreamProfiles.MAX_NAME + 5);
        assertEquals(StreamProfiles.MAX_NAME, profiles.freeName(longName).length());
    }

    @Test
    public void unreadableOrPartialStoresAreReadAsFarAsTheyGo() {
        Map<String, Object> stored = new HashMap<>();
        stored.put(StreamProfiles.ORDER, "1,2,1,3");
        stored.put(StreamProfiles.NAME + "1", "One");
        stored.put(StreamProfiles.VALUES + "1", "v2;hdr=maybe");
        stored.put(StreamProfiles.NAME + "2", "Two");
        stored.put(StreamProfiles.ACTIVE, "");
        stored.put(StreamProfiles.HOME_WIFI, new HashSet<>(Arrays.asList("Home", "Attic")));
        StreamProfiles.Snapshot profiles = StreamProfiles.Snapshot.from(stored);
        assertEquals(Arrays.asList("1", "2"), Arrays.asList(profiles.names.keySet().toArray()));
        assertTrue(profiles.valuesOrEmpty("1").isEmpty());
        assertEquals("v2", profiles.rawValues("2"));
        assertNull(profiles.activeId);
        assertFalse(profiles.auto);
        assertEquals(new HashSet<>(Arrays.asList("Home", "Attic")), profiles.homeWifi);
    }

    @Test
    public void aGameIsStoredPerPcUnderItsUuidAndId() {
        AppStreamSettings.save(app, "pc1", "game", 7, values("v2;bitrate=30000"));
        assertEquals(Integer.valueOf(30000), AppStreamSettings.load(app, "pc1", "game", 7).bitrate);
        assertEquals(Integer.valueOf(30000), AppStreamSettings.load(app, "pc1", null, 7).bitrate);
        // A known UUID decides alone, as IDs can be reused for another game.
        assertTrue(AppStreamSettings.load(app, "pc1", "other", 7).isEmpty());
        assertTrue(AppStreamSettings.load(app, "pc2", "game", 7).isEmpty());
        AppStreamSettings.save(app, "pc2", "game", 7, values("v2;hdr=true"));
        AppStreamSettings.forget(app, "pc1");
        assertTrue(AppStreamSettings.load(app, "pc1", "game", 7).isEmpty());
        assertEquals(Boolean.TRUE, AppStreamSettings.load(app, "pc2", "game", 7).hdr);
        AppStreamSettings.save(app, "pc2", "game", 7, new HostStreamProfile());
        assertNull(AppStreamSettings.raw(app, "pc2", "game", 7));
        assertEquals(Collections.singletonMap("pc2/uuid:game", ""),
                app.getSharedPreferences("AppStreamSettings", Context.MODE_PRIVATE).getAll());
        AppStreamSettings.forget(app, "pc2");
        assertTrue(app.getSharedPreferences("AppStreamSettings", Context.MODE_PRIVATE).getAll().isEmpty());
    }

    @Test
    public void homeLaunchOnNativeHostResolvesPerGameHdrByStableIdWithIdFallback() {
        // Global HDR off; per-game HDR on saved from PC tab under uuid + old id.
        PreferenceManager.getDefaultSharedPreferences(app).edit()
                .putBoolean(SettingsCatalogGen.ENABLE_HDR_PREF_STRING, false).commit();
        AppStreamSettings.save(app, "pc1", "game-uuid", 7, values("v2;hdr=true"));

        // Home launch on a native host has empty appUuid and install_id in stableId, even if numeric ID changed.
        PreferenceConfiguration byStableId = PreferenceConfiguration.readPreferences(app, "pc1",
                com.limelight.nvstream.http.HostCapabilities.UNKNOWN, "", "game-uuid", 99,
                StreamLayers.Network.OTHER, null);
        assertTrue("stableId matches uuid entry when numeric id changed", byStableId.enableHdr);
        assertEquals(StreamLayers.Source.GAME, byStableId.layers.source(HostStreamProfile.Field.HDR));

        // If the numeric id entry was overwritten by another game, the uuid entry still wins via stableId.
        app.getSharedPreferences("AppStreamSettings", Context.MODE_PRIVATE).edit()
                .putString("pc1/id:7", "v2;hdr=false").commit();
        assertEquals(Boolean.TRUE, HostStreamProfile.deserialize(
                AppStreamSettings.raw(app, "pc1", "", "game-uuid", 7)).hdr);

        // If the numeric id entry is missing altogether, the uuid entry still wins via stableId.
        app.getSharedPreferences("AppStreamSettings", Context.MODE_PRIVATE).edit()
                .remove("pc1/id:7").commit();
        assertEquals(Boolean.TRUE, HostStreamProfile.deserialize(
                AppStreamSettings.raw(app, "pc1", "", "game-uuid", 7)).hdr);

        // A host app without an explicit uuid in apps.json has only pc/id:<id> saved; a synthesized v5 stableId
        // must fall back to pc/id:<id> when no pc/uuid:<v5> entry exists.
        AppStreamSettings.save(app, "pc1", "", 12, values("v2;hdr=true"));
        PreferenceConfiguration fallbackById = PreferenceConfiguration.readPreferences(app, "pc1",
                com.limelight.nvstream.http.HostCapabilities.UNKNOWN, "", "synthesized-v5-uuid", 12,
                StreamLayers.Network.OTHER, null);
        assertTrue("synthesized stableId falls back to numeric id entry", fallbackById.enableHdr);

        // Explicit non-empty appUuid still decides alone and never consults stableId or id.
        PreferenceConfiguration explicitMismatch = PreferenceConfiguration.readPreferences(app, "pc1",
                com.limelight.nvstream.http.HostCapabilities.UNKNOWN, "other-uuid", "game-uuid", 7,
                StreamLayers.Network.OTHER, null);
        assertFalse(explicitMismatch.enableHdr);

        // Remote Monitor never carries a stableId into AppStreamSettings.
        com.limelight.nvstream.http.NvApp monitor = new com.limelight.nvstream.http.NvApp("Monitor", 2147483501, false);
        monitor.setStableId("game-uuid");
        monitor.setMonitorResume(true);
        assertEquals(com.limelight.nvstream.http.NvApp.Role.REMOTE_MONITOR, monitor.getRole());
        assertEquals("", AppStreamSettings.profileStableId(monitor));
    }

    @Test
    public void anUpgradeWithPcValuesStreamsExactlyAsBeforeAndWritesNothingNew() {
        SharedPreferences main = PreferenceManager.getDefaultSharedPreferences(app);
        main.edit().putString("list_resolution", "1920x1080").putString("list_fps", "60")
                .putInt("seekbar_bitrate_kbps", 20000).putBoolean("bitrate_user_set", true)
                .putBoolean(PreferenceConfiguration.RESOLUTION_FOLLOWS_SCREEN_PREF_STRING, false).commit();
        String pcValues = "v2;res=2560x1440;refresh=12000;bitrate=45000;codec=FORCE_HEVC;hdr=true";
        app.getSharedPreferences("HostStreamProfiles", Context.MODE_PRIVATE).edit().putString("pc", pcValues).commit();
        PreferenceConfiguration.readPreferences(app);
        PreferenceConfiguration.migratePcProfilesToOverrides(app);
        Map<String, ?> before = new HashMap<>(main.getAll());

        PreferenceConfiguration expected = PreferenceConfiguration.readPreferences(app);
        HostStreamProfile.deserialize(pcValues).applyTo(expected);
        PreferenceConfiguration config = PreferenceConfiguration.readPreferences(app, "pc",
                com.limelight.nvstream.http.HostCapabilities.UNKNOWN, "game", 3, StreamLayers.Network.MOBILE);

        assertEquals(expected.width, config.width);
        assertEquals(expected.height, config.height);
        assertEquals(expected.fps, config.fps);
        assertEquals(expected.launchRefreshRateX100, config.launchRefreshRateX100);
        assertEquals(expected.bitrate, config.bitrate);
        assertEquals(expected.videoFormat, config.videoFormat);
        assertEquals(expected.enableHdr, config.enableHdr);
        assertEquals(expected.framePacing, config.framePacing);
        assertTrue(config.fromPcProfile);
        assertEquals(pcValues, config.pcSettings);
        assertTrue(config.layers.problems.isEmpty());
        assertNull(config.layers.profileId);
        assertEquals(pcValues, app.getSharedPreferences("HostStreamProfiles", Context.MODE_PRIVATE).getString("pc", null));
        assertEquals(before, main.getAll());
        assertTrue(app.getSharedPreferences(StreamProfiles.PREFERENCES, Context.MODE_PRIVATE).getAll().isEmpty());
        assertTrue(app.getSharedPreferences("AppStreamSettings", Context.MODE_PRIVATE).getAll().isEmpty());
    }

    @Test
    public void wifiBitrateOnlyAppliesToStreamsStartedOnWifi() {
        String wired = StreamProfiles.create(app, "Wired", values("v2;bitrate=100000"));
        String wifi = StreamProfiles.create(app, "Wi-Fi", values("v2;bitrate=25000"));
        StreamProfiles.setActive(app, wired);
        StreamProfiles.setRule(app, StreamLayers.Network.WIFI, wifi);
        StreamProfiles.setAuto(app, true);

        assertEquals(25000, PreferenceConfiguration.readPreferences(app, "pc",
                com.limelight.nvstream.http.HostCapabilities.UNKNOWN, "game", 3, StreamLayers.Network.WIFI).bitrate);
        assertEquals(100000, PreferenceConfiguration.readPreferences(app, "pc",
                com.limelight.nvstream.http.HostCapabilities.UNKNOWN, "game", 3, StreamLayers.Network.OTHER).bitrate);
        assertEquals(wired, StreamProfiles.load(app).activeId);
    }

    @Test
    public void aStreamGetsTheProfileTheGameAndTheMobileLimit() {
        PreferenceConfiguration.readPreferences(app);
        PreferenceManager.getDefaultSharedPreferences(app).edit().putInt("seekbar_bitrate_kbps", 40000)
                .putBoolean("bitrate_user_set", true).putString(PreferenceConfiguration.MOBILE_BITRATE_PREF_STRING, "15000")
                .putString("frame_pacing", "latency").commit();
        String travel = StreamProfiles.create(app, "Travel", values("v2;pacing=balanced;hdr=true"));
        StreamProfiles.setAuto(app, true);
        StreamProfiles.setRule(app, StreamLayers.Network.MOBILE, travel);
        AppStreamSettings.save(app, "pc", "game", 3, values("v2;hdr=false"));

        PreferenceConfiguration mobile = PreferenceConfiguration.readPreferences(app, "pc",
                com.limelight.nvstream.http.HostCapabilities.UNKNOWN, "game", 3, StreamLayers.Network.MOBILE);
        assertEquals(15000, mobile.bitrate);
        assertEquals(PreferenceConfiguration.FRAME_PACING_BALANCED, mobile.framePacing);
        assertFalse(mobile.enableHdr);
        assertEquals("Travel", mobile.layers.profileName);

        PreferenceConfiguration wifi = PreferenceConfiguration.readPreferences(app, "pc",
                com.limelight.nvstream.http.HostCapabilities.UNKNOWN, "game", 3, StreamLayers.Network.WIFI);
        assertEquals(40000, wifi.bitrate);
        assertEquals(PreferenceConfiguration.FRAME_PACING_MIN_LATENCY, wifi.framePacing);
        assertNull(wifi.layers.profileId);
    }

    // The bitrate is automatic, and a new stream may be link-tested, only when nobody chose it:
    // not in the main settings, a profile, this PC or this game. The mobile data limit is not a choice.
    @Test
    public void theBitrateIsAutomaticUntilALayerOrTheUserSetsIt() {
        PreferenceConfiguration.readPreferences(app);
        SharedPreferences main = PreferenceManager.getDefaultSharedPreferences(app);
        main.edit().putString(PreferenceConfiguration.MOBILE_BITRATE_PREF_STRING, "15000").commit();
        assertTrue(PreferenceConfiguration.readPreferences(app).automaticBitrate);
        assertTrue(PreferenceConfiguration.readPreferences(app, "pc",
                com.limelight.nvstream.http.HostCapabilities.UNKNOWN, "game", 3, StreamLayers.Network.MOBILE).automaticBitrate);

        AppStreamSettings.save(app, "pc", "game", 3, values("v2;bitrate=30000"));
        assertFalse(PreferenceConfiguration.readPreferences(app, "pc",
                com.limelight.nvstream.http.HostCapabilities.UNKNOWN, "game", 3, StreamLayers.Network.WIFI).automaticBitrate);
        assertTrue("another game", PreferenceConfiguration.readPreferences(app, "pc",
                com.limelight.nvstream.http.HostCapabilities.UNKNOWN, "other", 4, StreamLayers.Network.WIFI).automaticBitrate);

        main.edit().putInt("seekbar_bitrate_kbps", 40000).putBoolean("bitrate_user_set", true).commit();
        assertFalse(PreferenceConfiguration.readPreferences(app).automaticBitrate);
    }

    @Test
    public void aBitrateNobodyChoseFollowsTheSizeALayerSets() {
        PreferenceConfiguration.readPreferences(app);
        SharedPreferences main = PreferenceManager.getDefaultSharedPreferences(app);
        main.edit().putString("list_resolution", "1920x1080").putString("list_fps", "60")
                .putBoolean(PreferenceConfiguration.RESOLUTION_FOLLOWS_SCREEN_PREF_STRING, false)
                .putString(PreferenceConfiguration.MOBILE_BITRATE_PREF_STRING, "15000").commit();
        int small = PreferenceConfiguration.getDefaultBitrate("1920x1080", "60");
        int large = PreferenceConfiguration.getDefaultBitrate("3840x2160", "120");
        assertTrue(large > small && small > 15000);
        assertEquals(small, PreferenceConfiguration.readPreferences(app).bitrate);
        values("v2;res=3840x2160;refresh=12000").save(app, "pc");

        PreferenceConfiguration wifi = PreferenceConfiguration.readPreferences(app, "pc",
                com.limelight.nvstream.http.HostCapabilities.UNKNOWN, "game", 3, StreamLayers.Network.WIFI);
        assertEquals(3840, wifi.width);
        assertEquals(120, wifi.fps);
        assertTrue(wifi.automaticBitrate);
        assertEquals(large, wifi.bitrate);
        assertFalse(wifi.layers.bitrateLimited);

        PreferenceConfiguration mobile = PreferenceConfiguration.readPreferences(app, "pc",
                com.limelight.nvstream.http.HostCapabilities.UNKNOWN, "game", 3, StreamLayers.Network.MOBILE);
        assertEquals(15000, mobile.bitrate);
        assertTrue(mobile.layers.bitrateLimited);

        // A chosen bitrate stays what was chosen.
        main.edit().putInt("seekbar_bitrate_kbps", 20000).putBoolean("bitrate_user_set", true).commit();
        assertEquals(20000, PreferenceConfiguration.readPreferences(app, "pc",
                com.limelight.nvstream.http.HostCapabilities.UNKNOWN, "game", 3, StreamLayers.Network.WIFI).bitrate);
    }

    /** A phone's hotspot seldom carries the default bitrate, with a profile, PC or game values or without any. */
    @Test
    public void aBitrateNobodyChoseIsAQuarterOnAMeteredNetwork() {
        PreferenceConfiguration.readPreferences(app);
        SharedPreferences main = PreferenceManager.getDefaultSharedPreferences(app);
        main.edit().putString("list_resolution", "3840x2160").putString("list_fps", "60")
                .putBoolean(PreferenceConfiguration.RESOLUTION_FOLLOWS_SCREEN_PREF_STRING, false).commit();
        int usual = PreferenceConfiguration.getDefaultBitrate("3840x2160", "60");
        assertTrue(usual > 60000);

        PreferenceConfiguration wifi = onNetwork(StreamLayers.Network.WIFI);
        assertEquals(usual, wifi.bitrate);
        assertFalse(wifi.layers.bitrateLowered);
        PreferenceConfiguration mobile = onNetwork(StreamLayers.Network.MOBILE);
        assertEquals(usual / 4, mobile.bitrate);
        assertTrue(mobile.automaticBitrate && mobile.layers.bitrateLowered);
        assertFalse(mobile.layers.bitrateLimited);
        assertEquals("the settings show the usual one", usual, PreferenceConfiguration.readPreferences(app).bitrate);

        // A limit above the quarter does nothing and is not named; one below it counts.
        main.edit().putString(PreferenceConfiguration.MOBILE_BITRATE_PREF_STRING, "50000").commit();
        mobile = onNetwork(StreamLayers.Network.MOBILE);
        assertEquals(usual / 4, mobile.bitrate);
        assertFalse(mobile.layers.bitrateLimited);
        assertEquals(StreamLayers.Source.MAIN, mobile.layers.source(HostStreamProfile.Field.BITRATE));
        main.edit().putString(PreferenceConfiguration.MOBILE_BITRATE_PREF_STRING, "10000").commit();
        mobile = onNetwork(StreamLayers.Network.MOBILE);
        assertEquals(10000, mobile.bitrate);
        assertTrue(mobile.layers.bitrateLimited);
        assertFalse(mobile.layers.bitrateLowered);
        assertEquals(StreamLayers.Source.MOBILE_LIMIT, mobile.layers.source(HostStreamProfile.Field.BITRATE));

        // The size and rate a layer sets count, and a small stream keeps 5 Mbps.
        main.edit().remove(PreferenceConfiguration.MOBILE_BITRATE_PREF_STRING).commit();
        values("v2;res=1280x720;refresh=6000").save(app, "pc");
        assertEquals(5000, onNetwork(StreamLayers.Network.MOBILE).bitrate);

        // Chosen in the main settings, chosen for this PC: as chosen.
        main.edit().putInt("seekbar_bitrate_kbps", 40000).putBoolean("bitrate_user_set", true).commit();
        mobile = onNetwork(StreamLayers.Network.MOBILE);
        assertEquals(40000, mobile.bitrate);
        assertFalse(mobile.layers.bitrateLowered);
        main.edit().remove("seekbar_bitrate_kbps").remove("bitrate_user_set").commit();
        values("v2;bitrate=30000").save(app, "pc");
        assertEquals(30000, onNetwork(StreamLayers.Network.MOBILE).bitrate);
    }

    /** Its picture breaks up far above what a quarter would be. */
    @Test
    public void pyroWaveKeepsItsBitrateOnAMeteredNetwork() {
        PreferenceConfiguration.readPreferences(app);
        values("v2;codec=FORCE_PYROWAVE").save(app, "pc");
        PreferenceConfiguration mobile = onNetwork(StreamLayers.Network.MOBILE);
        assertEquals(PreferenceConfiguration.FormatOption.FORCE_PYROWAVE, mobile.videoFormat);
        assertEquals(mobile.automaticBitrateKbps(), mobile.bitrate);
        assertFalse(mobile.layers.bitrateLowered);
    }

    private PreferenceConfiguration onNetwork(StreamLayers.Network network) {
        return PreferenceConfiguration.readPreferences(app, "pc",
                com.limelight.nvstream.http.HostCapabilities.UNKNOWN, "game", 3, network);
    }

    @Test
    public void aLayerThatTurnsVrrOffGetsItsPacingBack() {
        PreferenceConfiguration.readPreferences(app);
        PreferenceManager.getDefaultSharedPreferences(app).edit().putString("frame_pacing", "balanced").commit();
        PreferenceConfiguration config = PreferenceConfiguration.readPreferences(app);
        config.vrr = true;
        for (String layer : new String[] {"smoothness", "ultra"}) {
            PreferenceReader.applyLayeredFramePacing(app, config, layer);
            assertEquals(PreferenceConfiguration.FRAME_PACING_MIN_LATENCY, config.framePacing);
            assertFalse(layer, config.ultraLowLatency);
        }
        config.vrr = false;
        PreferenceReader.applyLayeredFramePacing(app, config, null);
        assertEquals(PreferenceConfiguration.FRAME_PACING_BALANCED, config.framePacing);
        PreferenceReader.applyLayeredFramePacing(app, config, "ultra");
        assertEquals(PreferenceConfiguration.FRAME_PACING_MIN_LATENCY, config.framePacing);
        assertTrue(config.ultraLowLatency);
        PreferenceReader.applyLayeredFramePacing(app, config, "smoothness");
        assertEquals(PreferenceConfiguration.FRAME_PACING_MAX_SMOOTHNESS, config.framePacing);
        assertFalse(config.ultraLowLatency);
    }

    @Test
    public void aMobileLimitOutsideTheChoicesIsReadSafely() {
        assertEquals(0, PreferenceConfiguration.mobileBitrateLimit("0"));
        assertEquals(0, PreferenceConfiguration.mobileBitrateLimit("junk"));
        assertEquals(0, PreferenceConfiguration.mobileBitrateLimit("100"));
        assertEquals(5000, PreferenceConfiguration.mobileBitrateLimit("5000"));
        assertEquals(HostStreamProfile.MAX_BITRATE_KBPS, PreferenceConfiguration.mobileBitrateLimit("99999999"));
    }

    @Test
    public void switchingProfilesAndScreensAppliesVulkanRenderWithoutChangingGlobalDefault() {
        PreferenceConfiguration.readPreferences(app);
        SharedPreferences main = PreferenceManager.getDefaultSharedPreferences(app);
        main.edit()
                .putBoolean(PreferenceConfiguration.VULKAN_RENDER_PREF_STRING, false)
                .putString(PreferenceConfiguration.UPSCALING_PREF_STRING, "fsr1")
                .commit();
        String tv = StreamProfiles.create(app, "TV", values("v2;vulkan_render=true;res=2560x1440;refresh=6000"));
        String tablet = StreamProfiles.create(app, "Tablet", values("v2;bitrate=80000"));
        StreamScreen tvScreen = StreamScreen.external("Xiaomi TV");
        StreamProfiles.keepForScreen(app, tvScreen, tv);
        StreamProfiles.keepForScreen(app, StreamScreen.builtIn(), tablet);

        // Docked to TV: screen profile enables Vulkan without mutating global checkbox_vulkan_render.
        PreferenceConfiguration docked = PreferenceConfiguration.readPreferences(app, "pc",
                com.limelight.nvstream.http.HostCapabilities.UNKNOWN, "game", 1,
                StreamLayers.Network.HOME_WIFI, tvScreen);
        assertTrue(docked.vulkanRender);
        assertEquals("TV", docked.layers.profileName);
        assertFalse(main.getBoolean(PreferenceConfiguration.VULKAN_RENDER_PREF_STRING, false));

        // Undocked to built-in tablet screen: Tablet profile leaves vulkan_render unset -> inherits global false.
        PreferenceConfiguration undocked = PreferenceConfiguration.readPreferences(app, "pc",
                com.limelight.nvstream.http.HostCapabilities.UNKNOWN, "game", 1,
                StreamLayers.Network.HOME_WIFI, StreamScreen.builtIn());
        assertFalse(undocked.vulkanRender);
        assertEquals("Tablet", undocked.layers.profileName);
        assertEquals(com.limelight.binding.video.UpscalingPolicy.Mode.FSR1, undocked.upscalingMode);

        // Switching active profile manually on an unknown screen switches vulkanRender cleanly too.
        StreamProfiles.setActive(app, tv);
        assertTrue(PreferenceConfiguration.readPreferences(app, "pc",
                com.limelight.nvstream.http.HostCapabilities.UNKNOWN, "game", 1,
                StreamLayers.Network.HOME_WIFI, null).vulkanRender);
        StreamProfiles.setActive(app, null);
        assertFalse(PreferenceConfiguration.readPreferences(app, "pc",
                com.limelight.nvstream.http.HostCapabilities.UNKNOWN, "game", 1,
                StreamLayers.Network.HOME_WIFI, null).vulkanRender);

        // Crash safety reset clears vulkan_render across named profiles, crashed PC profile, and game overrides.
        values("v2;vulkan_render=true;host_audio=true").save(app, "pc");
        AppStreamSettings.save(app, "pc", "game", 1, values("v2;vulkan_render=true;host_audio=true"));
        app.getSharedPreferences("DecoderTombstone", Context.MODE_PRIVATE).edit()
                .putString("CrashHostUuid", "pc").commit();
        PreferenceConfiguration.resetStreamingSettings(app);
        assertNull("Named profile vulkan_render cleared on crash reset",
                StreamProfiles.load(app).valuesOrEmpty(tv).vulkanRender);
        assertNull("Crashed PC profile cleared on crash reset", HostStreamProfile.load(app, "pc"));
        HostStreamProfile gameAfter = AppStreamSettings.load(app, "pc", "game", 1);
        assertNull("Game vulkan_render cleared on crash reset", gameAfter.vulkanRender);
        assertEquals("Non-video game override preserved", Boolean.TRUE, gameAfter.playHostAudio);
        app.getSharedPreferences("DecoderTombstone", Context.MODE_PRIVATE).edit().clear().commit();
    }

    @Test
    public void aFoldablesPanelTakesAProfileWithoutTheOtherPanelLosingTheBuiltInOne() {
        String both = StreamProfiles.create(app, "Both", values("v2;bitrate=80000"));
        String inner = StreamProfiles.create(app, "Inner", values("v2;bitrate=90000"));
        StreamScreen panel = StreamScreen.builtInPanel("2176x1812");
        StreamScreen cover = StreamScreen.builtInPanel("2316x904");
        StreamProfiles.keepForScreen(app, StreamScreen.builtIn(), both);
        StreamProfiles.keepForScreen(app, panel, inner);
        assertEquals(inner, StreamLayers.screenProfile(StreamProfiles.load(app), panel));
        assertEquals(both, StreamLayers.screenProfile(StreamProfiles.load(app), cover));
    }

    @Test public void gameProfileUpgradeClearAndKeepBitrate() {
        String active = StreamProfiles.create(app, "Desk", values("v2;bitrate=10000"));
        String chosen = StreamProfiles.create(app, "Couch", values("v2;bitrate=30000"));
        StreamProfiles.setActive(app, active);
        SharedPreferences old = app.getSharedPreferences("AppStreamSettings", Context.MODE_PRIVATE);
        old.edit().putString("pc/uuid:stable", "v2;refresh=6000").apply();
        AppStreamSettings.chooseProfile(app, "pc", "stable", 7, "Game", chosen);
        PreferenceConfiguration next = new PreferenceConfiguration();
        next.layers = StreamLayers.resolve(PreferenceReader.layerInput(app, next, "pc", "stable", 9));
        StartBitrate.keep(app, next, "pc", new com.limelight.nvstream.http.NvApp("Game", 9, false), 22000);
        assertEquals(Integer.valueOf(22000), values(StreamProfiles.load(app).rawValues(chosen)).bitrate);
        assertEquals(Integer.valueOf(10000), values(StreamProfiles.load(app).rawValues(active)).bitrate);
        AppStreamSettings.chooseProfile(app, "pc", "stable", 9, "Game", null);
        assertNull(AppStreamSettings.profile(app, "pc", "", null, 7));
        assertEquals("v2;refresh=6000", AppStreamSettings.raw(app, "pc", "stable", 9));
    }

    @Test public void gameProfileRejectsAReusedIdOnSync() {
        String id = StreamProfiles.create(app, "Couch", new HostStreamProfile());
        AppStreamSettings.chooseProfile(app, "pc", "game", 7, "Game", id);
        app.getSharedPreferences(StreamProfiles.PREFERENCES, Context.MODE_PRIVATE)
                .edit().putString(StreamProfiles.NAME + id, "Other").apply();
        assertNull(AppStreamSettings.profile(app, "pc", "game", null, 7));
    }

    @Test public void gameProfileNumericOwnership() throws Exception {
        java.util.Map<String, String> ids = new java.util.HashMap<>();
        for (String name : new String[]{"Desk", "Couch"}) ids.put(name, StreamProfiles.create(app, name, new HostStreamProfile()));
        try (java.util.Scanner cases = new java.util.Scanner(getClass().getResourceAsStream("/game-profile-cases.txt"), "UTF-8")) {
            while (cases.hasNextLine()) {
                String line = cases.nextLine();
                String[] row = line.split(" ");
                String uuid = "-".equals(row[1]) ? "" : row[1];
                int id = Integer.parseInt(row[2]);
                String choice = ids.get(row[4]);
                if ("save".equals(row[0])) AppStreamSettings.chooseProfile(app, "pc", uuid, id, row[3], choice);
                else assertEquals(line, choice, AppStreamSettings.profile(app, "pc", uuid, null, id, row[3], StreamProfiles.saved(app)));
            }
        }
    }

    @Test public void gameProfileIgnoresUuidCaseAndMovesOldSpelling() {
        String desk = StreamProfiles.create(app, "Desk", values("v2;bitrate=10000"));
        String couch = StreamProfiles.create(app, "Couch", values("v2;bitrate=30000"));
        PreferenceConfiguration main = new PreferenceConfiguration();
        SharedPreferences prefs = app.getSharedPreferences("AppStreamSettings", Context.MODE_PRIVATE);

        AppStreamSettings.chooseProfile(app, "pc", "T-PORTAL", 11, "Portal", couch);
        assertEquals(couch, AppStreamSettings.profile(app, "pc", "", "t-portal", 11));
        assertEquals(couch, AppStreamSettings.profile(app, "pc", "T-PORTAL", null, 11));
        assertEquals(couch, StreamLayers.resolve(
                PreferenceReader.layerInput(app, main, "pc", "", "t-portal", 11, "Portal", null)).profileId);
        assertTrue(prefs.contains("profile/pc/uuid:t-portal"));
        assertFalse(prefs.contains("profile/pc/uuid:T-PORTAL"));

        // An already-saved choice under an older upper/mixed-case key is still read.
        prefs.edit().clear()
                .putString("profile/pc/uuid:T-PORTAL", couch + "\nT-PORTAL\nCouch")
                .putString("profile/pc/id:11:Portal", couch + "\nT-PORTAL\nCouch")
                .commit();
        assertEquals(couch, AppStreamSettings.profile(app, "pc", "", "t-portal", 11));
        assertEquals(couch, AppStreamSettings.profile(app, "pc", "T-PORTAL", null, 11));
        assertEquals(couch, StreamLayers.resolve(
                PreferenceReader.layerInput(app, main, "pc", "", "t-portal", 11, "Portal", null)).profileId);

        // Next write moves it to lowercase and removes the old spelling.
        AppStreamSettings.chooseProfile(app, "pc", "t-portal", 11, "Portal", desk);
        assertFalse(prefs.contains("profile/pc/uuid:T-PORTAL"));
        assertTrue(prefs.contains("profile/pc/uuid:t-portal"));
        assertEquals(desk, AppStreamSettings.profile(app, "pc", "", "t-portal", 11));
        assertEquals(desk, AppStreamSettings.profile(app, "pc", "T-PORTAL", null, 11));

        // Clearing by number+title removes an old-case UUID entry too.
        prefs.edit().clear()
                .putString("profile/pc/uuid:T-PORTAL", couch + "\nT-PORTAL\nCouch")
                .putString("profile/pc/id:11:Portal", couch + "\nT-PORTAL\nCouch")
                .commit();
        AppStreamSettings.chooseProfile(app, "pc", "", 11, "Portal", null);
        assertFalse(prefs.contains("profile/pc/uuid:T-PORTAL"));
        assertFalse(prefs.contains("profile/pc/id:11:Portal"));
        assertNull(AppStreamSettings.profile(app, "pc", "T-PORTAL", null, 11));
        assertNull(AppStreamSettings.profile(app, "pc", "", "t-portal", 11));
    }
}

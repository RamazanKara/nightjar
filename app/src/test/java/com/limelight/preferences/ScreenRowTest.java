package com.limelight.preferences;

import static org.junit.Assert.assertEquals;
import static org.junit.Assert.assertFalse;
import static org.junit.Assert.assertNull;
import static org.junit.Assert.assertTrue;

import android.app.Application;
import android.content.Context;
import android.content.SharedPreferences;
import android.preference.ListPreference;
import android.preference.PreferenceManager;
import android.view.Display;

import com.limelight.binding.video.DisplayFrameRatePolicy;
import com.limelight.nvstream.http.HostCapabilities;

import org.junit.After;
import org.junit.Before;
import org.junit.Test;
import org.junit.runner.RunWith;
import org.robolectric.RobolectricTestRunner;
import org.robolectric.RuntimeEnvironment;
import org.robolectric.android.controller.ActivityController;
import org.robolectric.annotation.Config;
import org.robolectric.shadows.ShadowDisplay;
import org.robolectric.shadows.ShadowDisplayManager;
import org.robolectric.util.ReflectionHelpers;

/** Quick settings → Screen says what the next stream asks for (nightjar#522), on a phone with 3120 × 1440 at 120 Hz. */
@RunWith(RobolectricTestRunner.class)
@Config(sdk = 29, application = Application.class,
        shadows = com.limelight.PcViewLifecycleTest.NoNativeMoonBridge.class,
        instrumentedPackages = "com.limelight.nvstream.jni")
public class ScreenRowTest {
    private static final String OWN = "3120 × 1440 at 120 Hz";
    private final Application app = RuntimeEnvironment.getApplication();
    private final SharedPreferences prefs = PreferenceManager.getDefaultSharedPreferences(app);

    @Before
    public void aFreshInstall() {
        clear();
        screen(3120, 1440, 120);
        PreferenceMigrations.keepEarlierPacing(app);
        PreferenceConfiguration.readPreferences(app);
    }

    @After
    public void clear() {
        DisplayFrameRatePolicy.vrrOfferedOverride = null;
        DisplayFrameRatePolicy.arrScreenOverride = null;
        prefs.edit().clear().commit();
        for (String name : new String[] {StreamProfiles.PREFERENCES, "HostStreamProfiles"}) {
            app.getSharedPreferences(name, Context.MODE_PRIVATE).edit().clear().commit();
        }
        SimpleProfile.forgetCapabilities();
    }

    private static void screen(int width, int height, float hz) {
        Display display = ShadowDisplay.getDefaultDisplay();
        ShadowDisplayManager.setSupportedModes(display.getDisplayId(), ReflectionHelpers.callConstructor(Display.Mode.class,
                ReflectionHelpers.ClassParameter.from(int.class, display.getMode().getModeId()),
                ReflectionHelpers.ClassParameter.from(int.class, height),
                ReflectionHelpers.ClassParameter.from(int.class, width),
                ReflectionHelpers.ClassParameter.from(float.class, hz)));
    }

    /** As the pickers under Video store a choice. */
    private void choose(String resolution, String fps) {
        SharedPreferences.Editor editor = prefs.edit();
        if (resolution != null) {
            editor.putString(PreferenceConfiguration.RESOLUTION_PREF_STRING, resolution)
                    .putBoolean(PreferenceConfiguration.RESOLUTION_FOLLOWS_SCREEN_PREF_STRING, false);
        }
        if (fps != null) editor.putString(PreferenceConfiguration.FPS_PREF_STRING, fps).remove(TipSettings.AUTO_FPS);
        editor.commit();
    }

    private String row() {
        return ScreenRow.value(app);
    }

    @Test
    public void untouchedSettingsShowTheScreensOwnValues() {
        assertEquals(OWN, row());
        choose("3120x1440", "120");
        assertEquals("the same values chosen by hand", OWN, row());
    }

    @Test
    public void valuesChosenUnderVideoShowAsCustom() {
        choose("2560x1440", "60");
        assertEquals("Custom · 2560 × 1440 at 60 fps", row());
        choose("2222x1000", null);
        assertEquals("a typed size", "Custom · 2222 × 1000 at 60 fps", row());
        int[] half = ResolutionSteps.scaled(3120, 1440, 50);
        choose(half[0] + "x" + half[1], "120");
        assertEquals("half of the screen's", "Custom · 1560 × 720 at 120 fps", row());
        choose("3120x1440", "240");
        assertEquals("a rate above the screen's", "Custom · 3120 × 1440 at 240 fps", row());
        assertTrue(SimpleProfile.applyRecommended(app));
        assertEquals("after Reset stream settings", OWN, row());
    }

    @Test
    public void theRowSaysWhatAStreamStartReads() {
        for (String[] choice : new String[][] {{"2560x1440", "60"}, {"1920x1080", "90"}, {"3120x1440", "144"}}) {
            choose(choice[0], choice[1]);
            PreferenceConfiguration start = PreferenceConfiguration.readPreferences(app, "pc", HostCapabilities.UNKNOWN);
            StreamRate.apply(start, ShadowDisplay.getDefaultDisplay(), start.fps);
            assertEquals("Custom · " + start.width + " × " + start.height + " at " + start.fps + " fps", row());
        }
    }

    @Test
    public void withVrrTheStreamRunsAtTheScreensRateWhateverVideoSays() {
        DisplayFrameRatePolicy.vrrOfferedOverride = true;
        DisplayFrameRatePolicy.arrScreenOverride = true;
        prefs.edit().putBoolean(PreferenceConfiguration.VRR_PREF_STRING, true).commit();
        choose(null, "60");
        assertEquals(OWN, row());
        choose("1920x1080", null);
        assertTrue(row(), row().startsWith("Custom · 1920 × 1080 at "));
        assertFalse(row(), row().endsWith(" 60 fps"));
    }

    @Test
    public void aFoldableFollowsThePanelInUse() {
        screen(2184, 1968, 120);
        assertEquals("2184 × 1968 at 120 Hz", row());
        // Nobody chose 120: a slower screen gets it asked all the same, and it is still not the player's own value.
        screen(1920, 1080, 60);
        assertEquals("1920 × 1080 at 120 Hz", row());
        choose("2184x1968", null);
        assertEquals("a fixed size stays on the other panel", "Custom · 2184 × 1968 at 120 fps", row());
    }

    @Test
    public void aProfileInUseShowsItsValuesAndItsName() {
        choose("2560x1440", "60");
        StreamProfiles.setActive(app, StreamProfiles.create(app, "Travel",
                HostStreamProfile.deserialize("v2;res=1280x720;refresh=3000")));
        assertEquals("Custom · 1280 × 720 at 30 fps · profile Travel", row());
        StreamProfiles.setActive(app, StreamProfiles.create(app, "Films", HostStreamProfile.deserialize("v2;hdr=true")));
        assertEquals("a profile that leaves size and rate alone", "Custom · 2560 × 1440 at 60 fps", row());
        StreamProfiles.setActive(app, StreamProfiles.create(app, "Desk",
                HostStreamProfile.deserialize("v2;res=native;refresh=12000")));
        assertEquals("a profile that asks for the screen's own", OWN, row());
    }

    /** nightjar#525: Video's rows keep the main settings' values and say what the profile uses instead. */
    @Test
    public void theRowsOfVideoSayWhatTheProfileUses() {
        choose("2560x1440", "60");
        StreamProfiles.setActive(app, StreamProfiles.create(app, "Travel",
                HostStreamProfile.deserialize("v2;res=1280x720;refresh=3000;hdr=true")));
        try (ActivityController<StreamSettings> controller = SettingsStructureTest.startPreferences(null)) {
            StreamSettings.SettingsFragment video = SettingsStructureTest.open(controller.get(), "video");
            assertEquals("Profile Travel uses 1280 × 720 instead. Change it under Profiles.", note(video, "list_resolution"));
            assertEquals("Profile Travel uses 30 fps instead. Change it under Profiles.", note(video, "list_fps"));
            // This screen has no HDR, so the page leaves its row out.
            assertEquals("Profile Travel uses On instead. Change it under Profiles.",
                    ProfileNotes.of(app).at("checkbox_enable_hdr"));
            assertNull(ProfileNotes.of(app).at("video_format"));
            assertFalse(note(video, "seekbar_bitrate_kbps"), note(video, "seekbar_bitrate_kbps").contains("Travel"));
            assertEquals("2560x1440", ((ListPreference) video.findPreference("list_resolution")).getValue());
            controller.pause();
            StreamProfiles.setActive(app, null);
            controller.resume();
            SettingsStructureTest.settle(controller.get());
            for (String key : new String[] {"list_resolution", "list_fps"}) {
                assertFalse(key, note(video, key).contains("Travel"));
            }
        }
    }

    private static String note(StreamSettings.SettingsFragment page, String key) {
        CharSequence summary = page.findPreference(key).getSummary();
        String text = summary == null ? "" : summary.toString();
        return text.substring(text.lastIndexOf('\n') + 1);
    }

    @Test
    public void onePcsOwnValuesStayOnItsOwnPage() {
        HostStreamProfile.deserialize("v2;res=1280x720;refresh=3000").save(app, "pc");
        assertEquals(OWN, row());
        PreferenceConfiguration start = PreferenceConfiguration.readPreferences(app, "pc", HostCapabilities.UNKNOWN);
        assertEquals("a stream from that PC", "1280x720x30", start.width + "x" + start.height + "x" + start.fps);
    }

    @Test
    public void theRowIsUpToDateAfterComingBackFromVideo() {
        try (ActivityController<StreamSettings> controller = SettingsStructureTest.startPreferences(null)) {
            StreamSettings screen = controller.get();
            assertEquals(OWN, summary(screen));
            StreamSettings.SettingsFragment video = SettingsStructureTest.open(screen, "video");
            pick((ListPreference) video.findPreference("list_resolution"), "2560x1440");
            pick((ListPreference) video.findPreference("list_fps"), "60");
            assertEquals("Custom · 2560 × 1440 at 60 fps", summary(screen));
            // A profile switched on its own page.
            String travel = StreamProfiles.create(app, "Travel", HostStreamProfile.deserialize("v2;refresh=3000"));
            controller.pause();
            StreamProfiles.setActive(app, travel);
            controller.resume();
            SettingsStructureTest.settle(screen);
            assertEquals("Custom · 2560 × 1440 at 30 fps · profile Travel",
                    ((StreamSettings.SettingsFragment) SettingsStructureTest.shown(screen))
                            .findPreference("simple_screen").getSummary().toString());
        }
    }

    /** Chooses as the picker does: its listener first, which also stops following the screen's size. */
    private static void pick(ListPreference list, String value) {
        assertTrue(list.getOnPreferenceChangeListener().onPreferenceChange(list, value));
        list.setValue(value);
    }

    private static String summary(StreamSettings screen) {
        return SettingsStructureTest.open(screen, SettingsEssentials.SECTION)
                .getPreferenceScreen().findPreference("simple_screen").getSummary().toString();
    }
}

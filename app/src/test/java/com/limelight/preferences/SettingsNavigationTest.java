package com.limelight.preferences;

import android.app.Application;
import android.preference.Preference;
import android.preference.PreferenceGroup;
import androidx.appcompat.widget.SearchView;
import com.limelight.R;
import java.util.concurrent.TimeUnit;
import org.junit.Test;
import org.junit.runner.RunWith;
import org.robolectric.Robolectric;
import org.robolectric.android.controller.ActivityController;
import org.robolectric.annotation.Config;
import org.robolectric.shadows.ShadowLooper;
import static org.junit.Assert.*;

@RunWith(org.robolectric.RobolectricTestRunner.class)
@Config(sdk = 28, application = Application.class,
        shadows = com.limelight.PcViewLifecycleTest.NoNativeMoonBridge.class,
        instrumentedPackages = "com.limelight.nvstream.jni")
public class SettingsNavigationTest {
    /** These tests walk the whole list of sections: More settings is open, as for a user who chose it. */
    @org.junit.Before
    public void openMoreSettings() {
        StreamSettings.rememberRail(org.robolectric.RuntimeEnvironment.getApplication(), true);
    }

    @Test
    public void preferenceHelpKeysSurviveTheFrameworksInitialListBinding() {
        ActivityController<StreamSettings> controller = Robolectric.buildActivity(StreamSettings.class).setup().visible();
        try {
            StreamSettings screen = controller.get();
            screen.showSection(null);
            settle(screen);
            android.view.View root = screen.findViewById(android.R.id.content);
            root.measure(android.view.View.MeasureSpec.makeMeasureSpec(1080, android.view.View.MeasureSpec.EXACTLY),
                    android.view.View.MeasureSpec.makeMeasureSpec(2400, android.view.View.MeasureSpec.EXACTLY));
            root.layout(0, 0, 1080, 2400);
            root.getViewTreeObserver().dispatchOnGlobalLayout();
            android.app.Fragment rootFragment = screen.getFragmentManager().findFragmentById(R.id.settings_sections);
            if (rootFragment == null) rootFragment = screen.getFragmentManager().findFragmentById(R.id.stream_settings);
            android.widget.ListView list = (android.widget.ListView) rootFragment.getView()
                    .findViewById(android.R.id.list);
            int presets = StreamSettings.RootFragment.positionOf(list, "stream_presets");
            assertTrue(presets >= 0);
            list.setSelection(presets);
            list.requestFocusFromTouch();
            assertEquals(presets, list.getSelectedItemPosition());
            root.measure(android.view.View.MeasureSpec.makeMeasureSpec(1080, android.view.View.MeasureSpec.EXACTLY),
                    android.view.View.MeasureSpec.makeMeasureSpec(2400, android.view.View.MeasureSpec.EXACTLY));
            root.layout(0, 0, 1080, 2400);
            list.measure(android.view.View.MeasureSpec.makeMeasureSpec(1080, android.view.View.MeasureSpec.EXACTLY),
                    android.view.View.MeasureSpec.makeMeasureSpec(2400, android.view.View.MeasureSpec.EXACTLY));
            list.layout(0, 0, 1080, 2400);
            android.view.View presetRow = list.getSelectedView();
            assertNotNull("the selected row is bound", presetRow);
            assertNotNull("the D-pad's help action survives binding", presetRow.getTag(R.id.preference_help));
            assertTrue(list.dispatchKeyEvent(new android.view.KeyEvent(android.view.KeyEvent.ACTION_DOWN,
                    android.view.KeyEvent.KEYCODE_DPAD_RIGHT)));
            assertTrue(list.dispatchKeyEvent(new android.view.KeyEvent(android.view.KeyEvent.ACTION_UP,
                    android.view.KeyEvent.KEYCODE_DPAD_RIGHT)));
            androidx.appcompat.app.AlertDialog help = (androidx.appcompat.app.AlertDialog)
                    org.robolectric.shadows.ShadowDialog.getLatestDialog();
            assertNotNull(help);
            assertEquals(screen.getString(R.string.stream_presets_help),
                    ((android.widget.TextView) help.findViewById(android.R.id.message)).getText().toString());
            help.dismiss();
        } finally { controller.pause().stop().destroy(); }
    }

    @Test
    public void presetChildrenCannotKeepFocusWhenAnotherSectionIsSelected() {
        ActivityController<StreamSettings> controller = Robolectric.buildActivity(StreamSettings.class).setup().visible();
        try {
            StreamSettings screen = controller.get();
            screen.showSection(null);
            settle(screen);
            android.view.View root = screen.findViewById(android.R.id.content);
            root.measure(android.view.View.MeasureSpec.makeMeasureSpec(1080, android.view.View.MeasureSpec.EXACTLY),
                    android.view.View.MeasureSpec.makeMeasureSpec(2400, android.view.View.MeasureSpec.EXACTLY));
            root.layout(0, 0, 1080, 2400);
            android.widget.ListView list = screen.findViewById(android.R.id.list);
            android.view.View preset = list.getChildAt(StreamSettings.RootFragment.positionOf(list, "stream_presets")
                    - list.getFirstVisiblePosition());
            assertFalse("Preset chips/help must not steal focus from the preference list", preset.hasFocusable());
            assertNotNull("Preset help stays available with D-pad right", preset.getTag(R.id.preference_help));
            assertTrue(list.requestFocusFromTouch());
            int input = StreamSettings.RootFragment.positionOf(list, "input");
            list.setSelection(input);
            root.layout(0, 0, 1080, 2400);
            assertFalse(screen.findViewById(R.id.preset_help).hasFocus());
            assertFalse(preset.findViewById(R.id.preset_help).requestFocus());
            assertEquals("input", ((Preference) list.getSelectedItem()).getKey());
        } finally { controller.pause().stop().destroy(); }
    }

    @Test
    public void openNamesTheSectionAndTheSettingToLandOn() {
        android.content.Context context = org.robolectric.RuntimeEnvironment.getApplication();
        android.content.Intent both = StreamSettings.intent(context, "audio", "list_audio_config");
        assertEquals(StreamSettings.class.getName(), both.getComponent().getClassName());
        assertEquals("audio", both.getStringExtra(StreamSettings.EXTRA_SECTION));
        assertEquals("list_audio_config", both.getStringExtra(StreamSettings.EXTRA_FOCUS_KEY));
        // The section follows from the key when the caller only knows the setting.
        assertEquals("video", StreamSettings.intent(context, null, "checkbox_enable_hdr").getStringExtra(StreamSettings.EXTRA_SECTION));
        assertEquals("audio", StreamSettings.intent(context, null, "list_audio_config").getStringExtra(StreamSettings.EXTRA_SECTION));
        android.content.Intent plain = StreamSettings.intent(context, null, null);
        assertFalse(plain.hasExtra(StreamSettings.EXTRA_SECTION));
        assertFalse(plain.hasExtra(StreamSettings.EXTRA_FOCUS_KEY));
        assertNull(StreamSettings.sectionOfKey(context, "no_such_setting"));
        for (String legacy : new String[] {"lower_bitrate", "automatic_bitrate"}) {
            android.content.Intent migrated = StreamSettings.intent(context, null, legacy);
            assertEquals("video", migrated.getStringExtra(StreamSettings.EXTRA_SECTION));
            assertEquals("seekbar_bitrate_kbps", migrated.getStringExtra(StreamSettings.EXTRA_FOCUS_KEY));
        }
        assertEquals("advanced", StreamSettings.sectionOfKey(context, "video_format"));
    }

    @Test
    public void openStartsSettingsAndDeepLinkScrollsToTheSetting() {
        android.content.Context context = org.robolectric.RuntimeEnvironment.getApplication();
        StreamSettings.open(context, "audio", "list_audio_config");
        android.content.Intent started = org.robolectric.Shadows.shadowOf((Application) context).getNextStartedActivity();
        assertEquals("audio", started.getStringExtra(StreamSettings.EXTRA_SECTION));
        assertTrue("from a non-activity context", (started.getFlags() & android.content.Intent.FLAG_ACTIVITY_NEW_TASK) != 0);
        ActivityController<StreamSettings> controller = Robolectric.buildActivity(StreamSettings.class, started).setup().visible();
        try {
            StreamSettings screen = controller.get();
            settle(screen);
            settle(screen);
            StreamSettings.SettingsFragment fragment = (StreamSettings.SettingsFragment)
                    screen.getFragmentManager().findFragmentById(R.id.stream_settings);
            assertEquals("audio", fragment.getArguments().getString("section"));
            assertEquals(screen.getString(R.string.settings_section_audio),
                    screen.getTitle().toString());
            android.widget.ListView list = (android.widget.ListView) fragment.getView().findViewById(android.R.id.list);
            assertEquals("list_audio_config", ((Preference) list.getSelectedItem()).getKey());
        } finally { controller.pause().stop().destroy(); }
    }

    @Test
    public void anUnknownSectionWithAnUnknownSettingOpensEssentials() {
        android.content.Intent intent = new android.content.Intent(
                (android.content.Context) org.robolectric.RuntimeEnvironment.getApplication(), StreamSettings.class)
                .putExtra(StreamSettings.EXTRA_SECTION, "nope").putExtra(StreamSettings.EXTRA_FOCUS_KEY, "no_such_setting");
        ActivityController<StreamSettings> controller = Robolectric.buildActivity(StreamSettings.class, intent).setup().visible();
        try {
            settle(controller.get());
            assertEquals("essentials", controller.get().section);
            assertNotNull(((StreamSettings.SettingsFragment) SettingsStructureTest.shown(controller.get()))
                    .getPreferenceScreen().findPreference("simple_screen"));
        } finally { controller.pause().stop().destroy(); }
    }

    @Test
    public void anUnknownSectionWithAKnownSettingOpensTheSectionOfTheSetting() {
        android.content.Intent intent = new android.content.Intent(
                (android.content.Context) org.robolectric.RuntimeEnvironment.getApplication(), StreamSettings.class)
                .putExtra(StreamSettings.EXTRA_SECTION, "nope").putExtra(StreamSettings.EXTRA_FOCUS_KEY, "list_audio_config");
        ActivityController<StreamSettings> controller = Robolectric.buildActivity(StreamSettings.class, intent).setup().visible();
        try {
            settle(controller.get());
            android.app.Fragment shown = controller.get().getFragmentManager().findFragmentById(R.id.stream_settings);
            assertTrue(shown instanceof StreamSettings.SettingsFragment);
            assertEquals("audio", shown.getArguments().getString("section"));
        } finally { controller.pause().stop().destroy(); }
        assertEquals("audio", StreamSettings.intent(org.robolectric.RuntimeEnvironment.getApplication(), "nope", "list_audio_config")
                .getStringExtra(StreamSettings.EXTRA_SECTION));
    }

    // The bitrate slider shows, and search finds it, while Automatic bitrate is off (SettingRules.bitrateShown). Set
    // after the first start, whose move to this screen's defaults turns it on.
    private static void chooseOwnBitrate() {
        android.preference.PreferenceManager.getDefaultSharedPreferences(org.robolectric.RuntimeEnvironment.getApplication())
                .edit().putBoolean(PreferenceConfiguration.BITRATE_USER_SET_PREF_STRING, true).commit();
    }

    private static void settle(StreamSettings screen) {
        ShadowLooper.idleMainLooper(150, TimeUnit.MILLISECONDS);
        screen.getFragmentManager().executePendingTransactions();
    }

    @Test
    public void returningFromAResultRestoresSearchAndThenItsOrigin() {
        ActivityController<StreamSettings> controller = Robolectric.buildActivity(StreamSettings.class).setup();
        try {
            chooseOwnBitrate();
            StreamSettings screen = controller.get();
            screen.showSection("input");
            settle(screen);
            SearchView search = screen.findViewById(R.id.settings_search);
            search.setQuery("bitrate", false);
            settle(screen);
            StreamSettings.SettingsFragment fragment = (StreamSettings.SettingsFragment)
                    screen.getFragmentManager().findFragmentById(R.id.stream_settings);
            Preference result = firstResult(fragment.getPreferenceScreen());
            assertNotNull(result);
            result.getOnPreferenceClickListener().onPreferenceClick(result);
            settle(screen);
            assertEquals("", search.getQuery().toString());
            assertEquals(screen.getString(R.string.settings_section_video),
                    screen.getTitle().toString());
            screen.getOnBackPressedDispatcher().onBackPressed();
            settle(screen);
            assertEquals("bitrate", search.getQuery().toString());
            screen.getOnBackPressedDispatcher().onBackPressed();
            settle(screen);
            assertEquals("", search.getQuery().toString());
            assertEquals(screen.getString(R.string.settings_section_input),
                    screen.getTitle().toString());
            assertFalse(screen.isFinishing());
        } finally {
            controller.pause().stop().destroy();
        }
    }

    @Test
    @Config(qualifiers = "w1280dp-h800dp-land-xhdpi")
    public void rotatingWithTheSameWindowRebuildsTheMissingSettingsPanes() {
        ActivityController<StreamSettings> wide = Robolectric.buildActivity(StreamSettings.class).setup();
        settle(wide.get());
        assertTrue(wide.get().twoPane);
        android.os.Bundle state = new android.os.Bundle();
        wide.pause().saveInstanceState(state).stop().destroy();

        // Android can preserve the window across recreation, without another onAttachedToWindow.
        org.robolectric.RuntimeEnvironment.setQualifiers("w800dp-h1280dp-port-xhdpi");
        ActivityController<StreamSettings> narrow = Robolectric.buildActivity(StreamSettings.class)
                .create(state).start().restoreInstanceState(state).postCreate(state).resume().postResume();
        settle(narrow.get());
        assertFalse(narrow.get().twoPane);
        assertTrue(narrow.get().getFragmentManager().findFragmentById(R.id.stream_settings)
                instanceof StreamSettings.RootFragment);
        state = new android.os.Bundle();
        narrow.pause().saveInstanceState(state).stop().destroy();

        org.robolectric.RuntimeEnvironment.setQualifiers("w1280dp-h800dp-land-xhdpi");
        wide = Robolectric.buildActivity(StreamSettings.class)
                .create(state).start().restoreInstanceState(state).postCreate(state).resume().postResume();
        try {
            settle(wide.get());
            assertTrue(wide.get().getFragmentManager().findFragmentById(R.id.settings_sections)
                    instanceof StreamSettings.RootFragment);
            assertTrue(wide.get().getFragmentManager().findFragmentById(R.id.stream_settings)
                    instanceof StreamSettings.SettingsFragment);
        } finally {
            wide.pause().stop().destroy();
        }
    }

    @Test
    public void lastKeystrokeSurvivesRecreationWithoutReplacingRestoredFragmentOnAttach() {
        ActivityController<StreamSettings> controller = Robolectric.buildActivity(StreamSettings.class).setup();
        try {
            chooseOwnBitrate();
            SearchView search = controller.get().findViewById(R.id.settings_search);
            search.setQuery("bitrate", false);
            // Deliberately recreate before the debounced search runs.
            controller.recreate();
            StreamSettings screen = controller.get();
            settle(screen);
            assertEquals("bitrate", ((SearchView) screen.findViewById(R.id.settings_search)).getQuery().toString());
            android.app.Fragment restored = screen.getFragmentManager().findFragmentById(R.id.stream_settings);
            assertTrue(restored instanceof StreamSettings.SettingsFragment);
            screen.onAttachedToWindow();
            settle(screen);
            assertSame(restored, screen.getFragmentManager().findFragmentById(R.id.stream_settings));
            assertNotNull(firstResult(((StreamSettings.SettingsFragment) restored).getPreferenceScreen()));
        } finally {
            controller.pause().stop().destroy();
        }
    }

    @Test
    @Config(qualifiers = "w960dp-h540dp-land-television-xhdpi")
    public void switchingSectionsReusesSettingsFragmentAndCachesDecoderProbe() throws Exception {
        java.util.concurrent.atomic.AtomicInteger probes = new java.util.concurrent.atomic.AtomicInteger();
        StreamSettings.SettingsFragment.DecoderWidthProbe previous = StreamSettings.SettingsFragment.decoderWidthProbe;
        StreamSettings.SettingsFragment.decoderWidthProbe = context -> {
            probes.incrementAndGet();
            return 3840;
        };
        ActivityController<StreamSettings> controller = Robolectric.buildActivity(StreamSettings.class).setup().visible();
        try {
            StreamSettings screen = controller.get();
            settle(screen);
            StreamSettings.SettingsFragment initial = (StreamSettings.SettingsFragment)
                    screen.getFragmentManager().findFragmentById(R.id.stream_settings);
            assertNotNull(initial);
            if (initial.decoderProbe != null) {
                initial.decoderProbe.join(5000);
            }
            settle(screen);

            for (String section : new String[] {"video", "display", "controller", "input", "essentials"}) {
                screen.showSection(section);
                settle(screen);
                StreamSettings.SettingsFragment current = (StreamSettings.SettingsFragment)
                        screen.getFragmentManager().findFragmentById(R.id.stream_settings);
                assertSame("section switch to " + section + " must reuse SettingsFragment in-place", initial, current);
                assertEquals(section, current.getArguments().getString(StreamSettingsFragment.ARG_SECTION));
                android.widget.ListView list = current.getView().findViewById(android.R.id.list);
                if ("controller".equals(section)) {
                    assertEquals(1, list.getHeaderViewsCount());
                    assertNotNull(current.visibleStudio());
                } else {
                    assertEquals(0, list.getHeaderViewsCount());
                    assertNull(current.visibleStudio());
                }
            }
            assertEquals("decoder probe must run only once across section switches", 1, probes.get());
        } finally {
            StreamSettings.SettingsFragment.decoderWidthProbe = previous;
            controller.pause().stop().destroy();
        }
    }

    private static Preference firstResult(PreferenceGroup group) {
        for (int i = 0; i < group.getPreferenceCount(); i++) {
            Preference preference = group.getPreference(i);
            if (preference instanceof PreferenceGroup) {
                Preference found = firstResult((PreferenceGroup) preference);
                if (found != null) return found;
            } else if (("search_result_" + PreferenceConfiguration.BITRATE_PREF_STRING).equals(preference.getKey())) return preference;
        }
        return null;
    }
}

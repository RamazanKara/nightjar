/** Real per-PC, per-game and profile lists, including rendered sources, disclosure and draft editors. */
package com.limelight.preferences;

import android.app.Application;
import android.content.Context;
import android.content.Intent;
import android.preference.Preference;
import android.preference.PreferenceManager;
import android.util.DisplayMetrics;
import android.view.KeyEvent;
import android.view.View;
import android.widget.CompoundButton;
import android.widget.EditText;
import android.widget.ListView;
import android.widget.TextView;

import androidx.appcompat.app.AlertDialog;

import com.limelight.PcViewLifecycleTest;
import com.limelight.R;
import com.limelight.computers.HostCapabilityCache;
import com.limelight.nvstream.http.TestHosts;
import com.limelight.ui.AppTheme;
import com.limelight.ui.ScreenShots;
import com.limelight.ui.TvScreensPreviewTest;

import org.junit.After;
import org.junit.Before;
import org.junit.Test;
import org.junit.runner.RunWith;
import org.robolectric.Robolectric;
import org.robolectric.RobolectricTestRunner;
import org.robolectric.RuntimeEnvironment;
import org.robolectric.android.controller.ActivityController;
import org.robolectric.annotation.Config;
import org.robolectric.annotation.GraphicsMode;
import org.robolectric.shadows.ShadowDialog;
import org.robolectric.shadows.ShadowLooper;
import org.robolectric.util.ReflectionHelpers;

import java.io.File;
import java.io.IOException;

import static org.junit.Assert.*;

@RunWith(RobolectricTestRunner.class)
@Config(sdk = 34, qualifiers = "en-w393dp-h851dp-port-notnight-mdpi", application = Application.class,
        shadows = PcViewLifecycleTest.NoNativeMoonBridge.class, instrumentedPackages = "com.limelight.nvstream.jni")
@GraphicsMode(GraphicsMode.Mode.NATIVE)
public class ScopedStreamSettingsTest {
    private static final String PC = "scoped-pc";
    private final Application app = RuntimeEnvironment.getApplication();
    private ActivityController<HostStreamSettings> controller;
    private HostStreamSettings screen;
    private ListView list;

    @Before public void defaults() {
        PreferenceConfiguration.readPreferences(app);
        PreferenceManager.getDefaultSharedPreferences(app).edit()
                .putString(PreferenceConfiguration.FPS_PREF_STRING, "60")
                .putBoolean(PreferenceConfiguration.RESOLUTION_FOLLOWS_SCREEN_PREF_STRING, true).commit();
        HostCapabilityCache.save(app, PC, TestHosts.rubylightWithDisplayScale());
    }

    @After public void cleanup() {
        if (controller != null) controller.pause().stop().destroy();
        for (String store : new String[]{StreamProfiles.PREFERENCES, "AppStreamSettings", "HostStreamProfiles"}) {
            app.getSharedPreferences(store, Context.MODE_PRIVATE).edit().clear().commit();
        }
        HostCapabilityCache.forget(app, PC);
        PreferenceManager.getDefaultSharedPreferences(app).edit().clear().commit();
        RuntimeEnvironment.setFontScale(1f);
    }

    private Intent pc() {
        return new Intent(app, HostStreamSettings.class).putExtra("host_uuid", PC).putExtra("host_name", "Studio PC");
    }

    private void open(Intent intent) {
        controller = Robolectric.buildActivity(HostStreamSettings.class, intent).setup().visible();
        bind();
    }

    private void bind() {
        screen = controller.get();
        list = screen.findViewById(android.R.id.list);
        DisplayMetrics size = screen.getResources().getDisplayMetrics();
        ScreenShots.fit(screen, size.widthPixels, size.heightPixels);
    }

    private void capture(String name, AlertDialog dialog) throws IOException {
        String output = System.getenv("NIGHTJAR_PREVIEW_OUTPUT");
        if (output == null || output.isBlank()) return;
        DisplayMetrics size = screen.getResources().getDisplayMetrics();
        ScreenShots.capture(screen, dialog, size.widthPixels, size.heightPixels,
                new File(ScreenShots.directory("scoped-settings"), name + ".png"));
    }

    private int position(String key) {
        return StreamSettings.RootFragment.positionOf(list, key);
    }

    private View row(String key) {
        int position = position(key);
        assertTrue("on screen: " + key, position >= 0);
        View row = list.getChildAt(position - list.getFirstVisiblePosition());
        if (row == null) {
            list.setSelection(position);
            bind();
            row = list.getChildAt(position - list.getFirstVisiblePosition());
        }
        assertNotNull(key, row);
        return row;
    }

    private String value(String key) {
        View row = row(key);
        TextView note = row.findViewById(R.id.settings_note);
        String value = ((TextView) row.findViewById(android.R.id.summary)).getText().toString();
        // The value stands on the row's control, whose it is on the line under the name.
        return note == null || note.getVisibility() != View.VISIBLE ? value : value + "\n" + note.getText();
    }

    private void click(String key) {
        assertTrue(list.performItemClick(row(key), position(key), list.getItemIdAtPosition(position(key))));
        ShadowLooper.idleMainLooper();
    }

    private AlertDialog editor(String key) {
        click(key);
        AlertDialog editor = (AlertDialog) ShadowDialog.getLatestDialog();
        assertTrue(editor.isShowing());
        return editor;
    }

    private void choose(AlertDialog picker, int position) {
        ListView choices = picker.getListView();
        assertTrue(choices.performItemClick(null, position, choices.getItemIdAtPosition(position)));
        ShadowLooper.idleMainLooper();
        assertFalse(picker.isShowing());
        bind();
    }

    private void choose(AlertDialog picker, String label) {
        ListView choices = picker.getListView();
        for (int i = 0; i < choices.getCount(); i++) {
            if (label.equals(choices.getItemAtPosition(i).toString())) {
                choose(picker, i);
                return;
            }
        }
        fail("Missing choice " + label);
    }

    @Test public void rateIsOneChoiceAndSaveEvenWhenItEqualsTheDefault() throws IOException {
        open(pc());
        capture("phone", null);
        assertEquals(-1, position("sharpness"));
        assertEquals(-1, position("reset"));
        assertEquals("60 FPS", value("refresh"));
        String spoken = row("refresh").getContentDescription().toString();
        assertTrue(spoken, spoken.contains(screen.getString(R.string.settings_section_video)));
        assertTrue(spoken, spoken.contains(screen.getString(R.string.settings_from_main)));
        AlertDialog rates = editor("refresh");
        assertEquals(0, rates.getListView().getCheckedItemPosition());
        capture("phone-fps", rates);
        assertEquals("30 FPS", rates.getListView().getItemAtPosition(1));
        choose(rates, 1);
        capture("phone-draft", null);
        assertTrue(value("refresh").contains("30 FPS"));
        assertTrue(value("refresh").contains(screen.getString(R.string.settings_custom)));
        assertTrue(position("reset") >= 0);
        assertNull(HostStreamProfile.load(app, PC));
        rates = editor("refresh");
        assertEquals(1, rates.getListView().getCheckedItemPosition());
        choose(rates, 0);
        assertEquals(View.GONE, screen.findViewById(R.id.host_profile_save).getVisibility());
        choose(editor("refresh"), 2);
        assertTrue(value("refresh").contains("60 FPS"));
        assertTrue(value("refresh").contains(screen.getString(R.string.settings_custom)));
        assertTrue(screen.findViewById(R.id.host_profile_save).performClick());
        assertEquals(Integer.valueOf(6000), HostStreamProfile.load(app, PC).refreshRateX100);
    }

    @Test public void resolutionSeparatesFollowingTheScreenFromLockingDimensionsAndCancelling() throws IOException {
        open(pc());
        AlertDialog sizes = editor("resolution");
        capture("phone-resolution", sizes);
        choose(sizes, 1);
        assertEquals(Boolean.TRUE, screen.overrides.nativeResolution);
        assertNull(screen.overrides.width);
        assertTrue(value("resolution").contains(screen.getString(R.string.settings_custom)));
        sizes = editor("resolution");
        choose(sizes, "1280 × 720");
        assertEquals(Boolean.FALSE, screen.overrides.nativeResolution);
        assertEquals(Integer.valueOf(1280), screen.overrides.width);
        sizes = editor("resolution");
        choose(sizes, sizes.getListView().getCount() - 1);
        AlertDialog custom = (AlertDialog) ShadowDialog.getLatestDialog();
        EditText width = custom.findViewById(R.id.host_profile_field_primary);
        width.setText("17");
        custom.getButton(AlertDialog.BUTTON_POSITIVE).performClick();
        assertTrue(custom.isShowing());
        assertEquals(Integer.valueOf(1280), screen.overrides.width);
        width.setText("1600");
        ((EditText) custom.findViewById(R.id.host_profile_field_secondary)).setText("900");
        controller.recreate();
        bind();
        custom = (AlertDialog) ShadowDialog.getLatestDialog();
        assertEquals("1600", ((EditText) custom.findViewById(R.id.host_profile_field_primary)).getText().toString());
        custom.getButton(AlertDialog.BUTTON_POSITIVE).performClick();
        ShadowLooper.idleMainLooper();
        assertEquals(Integer.valueOf(1600), screen.overrides.width);
        assertEquals(Integer.valueOf(900), screen.overrides.height);
        editor("resolution").getButton(AlertDialog.BUTTON_NEGATIVE).performClick();
        ShadowLooper.idleMainLooper();
        assertEquals(Integer.valueOf(1600), screen.overrides.width);
        choose(editor("resolution"), 0);
        assertNull(screen.overrides.nativeResolution);
        assertNull(screen.overrides.width);
        assertNull(screen.overrides.height);
        assertNull(HostStreamProfile.load(app, PC));
    }

    @Test @Config(qualifiers = "en-w720dp-h812dp-port-night-mdpi")
    public void gameShowsProfileAndPcSourcesAndKeepsAdvancedChangesWhenFolded() throws IOException {
        String hotel = StreamProfiles.create(app, "Travel", HostStreamProfile.deserialize("v2;hdr=true;pacing=balanced"));
        StreamProfiles.setActive(app, hotel);
        HostStreamProfile.deserialize("v2;bitrate=45000").save(app, PC);
        AppStreamSettings.save(app, PC, "game", 7, HostStreamProfile.deserialize("v2;full_range=false"));
        open(HostStreamSettings.intentForGame(app, PC, "Studio PC", "game", 7, "Racer"));
        capture("fold-game", null);
        assertTrue(value("bitrate").contains(screen.getString(R.string.layers_from_pc)));
        assertTrue(value("hdr").contains(screen.getString(R.string.layers_from_profile, "Travel")));
        assertTrue(value("pacing").contains(screen.getString(R.string.layers_from_profile, "Travel")));
        assertTrue(value("full_range").contains(screen.getString(R.string.settings_custom)));
        assertTrue("color controls stay together", position("yuv444") >= 0);
        assertEquals(-1, position("sharpness"));
        click("more_video");
        assertTrue(position("upscaling") >= 0);
        assertEquals("it belongs to an upscaler that sharpens", -1, position("sharpness"));
        choose(editor("yuv444"), 2);
        click("more_video");
        bind();
        assertEquals(-1, position("sharpness"));
        assertTrue(value("yuv444").contains(screen.getString(R.string.settings_custom)));
        assertNull(AppStreamSettings.load(app, PC, "game", 7).yuv444);
        assertTrue(screen.findViewById(R.id.host_profile_save).performClick());
        assertEquals(Boolean.FALSE, AppStreamSettings.load(app, PC, "game", 7).yuv444);
    }

    @Test @Config(qualifiers = "de-w393dp-h851dp-port-night-mdpi")
    public void exactRateSurvivesLargeTextAndRecreationAndCancelPreservesTheDraft() throws IOException {
        RuntimeEnvironment.setFontScale(2f);
        open(pc());
        capture("phone-large", null);
        AlertDialog rates = editor("refresh");
        capture("phone-large-fps", rates);
        choose(rates, rates.getListView().getCount() - 1);
        AlertDialog custom = (AlertDialog) ShadowDialog.getLatestDialog();
        ((EditText) custom.findViewById(R.id.host_profile_field_primary)).setText("59,94");
        controller.recreate();
        bind();
        custom = (AlertDialog) ShadowDialog.getLatestDialog();
        custom.getButton(AlertDialog.BUTTON_POSITIVE).performClick();
        ShadowLooper.idleMainLooper();
        assertEquals(Integer.valueOf(5994), screen.overrides.refreshRateX100);
        capture("phone-large-draft", null);
        rates = editor("refresh");
        assertEquals(rates.getListView().getCount() - 1, rates.getListView().getCheckedItemPosition());
        rates.cancel();
        assertEquals(Integer.valueOf(5994), screen.overrides.refreshRateX100);
        assertNull(HostStreamProfile.load(app, PC));
    }

    /** A row that does nothing with the values in effect leaves; a value chosen here keeps its row. */
    @Test @Config(qualifiers = "en-w720dp-h812dp-port-night-mdpi")
    public void rowsComeAndGoWithWhatTheyBelongTo() {
        open(pc());
        click("more_video");
        assertEquals(-1, position("sharpness"));
        screen.overrides = HostStreamProfile.deserialize("v2;upscaling=FSR1");
        update();
        assertTrue(position("sharpness") >= 0);
        screen.overrides = HostStreamProfile.deserialize("v2;upscaling=FSR1;vulkan_render=true");
        update();
        assertEquals(-1, position("sharpness"));
        assertTrue("chosen here", position("upscaling") >= 0);
        screen.overrides = HostStreamProfile.deserialize("v2;vulkan_render=true");
        update();
        assertEquals(-1, position("upscaling"));
    }

    private void update() {
        ((HostStreamSettings.SettingsFragment) screen.getFragmentManager()
                .findFragmentById(R.id.host_profile_settings)).updateSummaries();
        bind();
    }

    @Test @Config(qualifiers = "ja-w960dp-h540dp-land-television-night-xhdpi")
    public void remoteCanUnfoldAndReturnToTheSameProfileRow() throws IOException {
        String id = StreamProfiles.create(app, "Cinema", HostStreamProfile.deserialize("v2;bitrate=20000"));
        open(new Intent(app, HostStreamSettings.class).putExtra(HostStreamSettings.EXTRA_MODE, "PROFILE")
                .putExtra(HostStreamSettings.EXTRA_PROFILE_ID, id));
        TvScreensPreviewTest.leaveTouchMode(screen);
        assertTrue(list.requestFocus());
        capture("tv-initial", null);
        list.setSelection(position("more_video"));
        bind();
        capture("tv-profile", null);
        TvScreensPreviewTest.key(screen, KeyEvent.KEYCODE_DPAD_CENTER);
        bind();
        assertTrue(position("upscaling") >= 0);
        capture("tv-expanded", null);
        assertEquals(position("more_video"), list.getSelectedItemPosition());
        TvScreensPreviewTest.key(screen, KeyEvent.KEYCODE_DPAD_CENTER);
        bind();
        assertEquals(-1, position("upscaling"));
        assertEquals(position("more_video"), list.getSelectedItemPosition());
        list.setSelection(position("refresh"));
        bind();
        choose(editor("refresh"), 1);
        TvScreensPreviewTest.key(screen, KeyEvent.KEYCODE_DPAD_RIGHT);
        bind();
        capture("tv-save", null);
        assertTrue(screen.findViewById(R.id.host_profile_save).hasFocus());
        TvScreensPreviewTest.key(screen, KeyEvent.KEYCODE_DPAD_CENTER);
        assertEquals(Integer.valueOf(3000), StreamProfiles.load(app).valuesOrEmpty(id).refreshRateX100);
    }

    @Test @Config(qualifiers = "de-w851dp-h393dp-land-night-mdpi")
    public void expandedHelpCannotPushTheListOrSaveOffTheLandscapeScreen() throws IOException {
        RuntimeEnvironment.setFontScale(2f);
        open(pc());
        choose(editor("refresh"), 1);
        click("scope");
        bind();
        capture("landscape-large", null);
        TextView details = row("scope").findViewById(android.R.id.summary);
        assertTrue(details.isShown());
        assertTrue(details.getText().toString().contains(screen.getString(R.string.host_profile_footer)));
        assertTrue(list.getHeight() >= screen.getResources().getDimensionPixelSize(R.dimen.touch_target));
        assertTrue(screen.findViewById(R.id.host_profile_save).isShown());
        assertTrue(row("resolution").isShown());
        capture("landscape-large-video", null);
    }

    @Test
    public void aPcsBitrateEndsWhereItsCodecEndsAndKeepsAHigherOneForPyroWave() {
        HostStreamProfile own = new HostStreamProfile();
        own.codec = PreferenceConfiguration.FormatOption.FORCE_PYROWAVE;
        own.bitrate = 5_000_000;
        own.save(app, PC);
        open(pc());
        assertTrue(value("bitrate"), value("bitrate").startsWith("5000 Mbps"));
        AlertDialog bitrate = editor("bitrate");
        assertEquals(screen.getString(R.string.host_profile_invalid_bitrate, 8000), refused(bitrate, "8000.5"));
        bitrate.dismiss();

        screen.overrides.codec = PreferenceConfiguration.FormatOption.FORCE_HEVC;
        ((HostStreamSettings.SettingsFragment) screen.getFragmentManager().findFragmentById(R.id.host_profile_settings)).updateSummaries();
        bind();
        assertTrue(value("bitrate"), value("bitrate").startsWith("2000 Mbps"));
        bitrate = editor("bitrate");
        EditText text = bitrate.findViewById(R.id.host_profile_field_primary);
        assertEquals("2000", text.getText().toString());
        assertEquals(screen.getString(R.string.host_profile_invalid_bitrate, 2000), refused(bitrate, "5000"));
        // Left at the number it showed, nothing was chosen. Any other number counts.
        text.setText("2000");
        bitrate.getButton(AlertDialog.BUTTON_POSITIVE).performClick();
        assertEquals(Integer.valueOf(5_000_000), screen.overrides.bitrate);
        bitrate = editor("bitrate");
        ((EditText) bitrate.findViewById(R.id.host_profile_field_primary)).setText("1500");
        bitrate.getButton(AlertDialog.BUTTON_POSITIVE).performClick();
        assertEquals(Integer.valueOf(1_500_000), screen.overrides.bitrate);
    }

    /** What the editor answers to {@code mbps}, which it does not take. */
    private static String refused(AlertDialog editor, String mbps) {
        EditText field = editor.findViewById(R.id.host_profile_field_primary);
        field.setText(mbps);
        editor.getButton(AlertDialog.BUTTON_POSITIVE).performClick();
        assertTrue(editor.isShowing());
        android.view.ViewParent layout = field.getParent();
        while (!(layout instanceof com.google.android.material.textfield.TextInputLayout)) layout = layout.getParent();
        return String.valueOf(((com.google.android.material.textfield.TextInputLayout) layout).getError());
    }

    @Test @Config(qualifiers = "en-w412dp-h915dp-port-notnight-mdpi")
    public void bitrateEditorUsesTheCurrentDraftAndTypingChoosesCustom() throws IOException {
        RuntimeEnvironment.setFontScale(1.3f);
        PreferenceManager.getDefaultSharedPreferences(app).edit().putBoolean(AppTheme.HIGH_CONTRAST, true).commit();
        open(pc());
        choose(editor("refresh"), 1);
        String rate = value("bitrate");
        AlertDialog bitrate = editor("bitrate");
        capture("phone-bitrate-hc", bitrate);
        CompoundButton inherit = bitrate.findViewById(R.id.host_profile_follow_all);
        assertTrue(inherit.isChecked());
        assertTrue(inherit.getText().toString().contains(rate));
        EditText text = bitrate.findViewById(R.id.host_profile_field_primary);
        assertTrue(text.isEnabled());
        text.setText("42.5");
        assertFalse(inherit.isChecked());
        inherit.performClick();
        assertTrue(inherit.isChecked());
        assertEquals(rate, text.getText() + " Mbps");
        text.setText("42.5");
        bitrate.getButton(AlertDialog.BUTTON_POSITIVE).performClick();
        bind();
        assertEquals(Integer.valueOf(42500), screen.overrides.bitrate);
        assertTrue(value("bitrate").contains(screen.getString(R.string.settings_custom)));
        capture("phone-draft-hc", null);
        assertNull(HostStreamProfile.load(app, PC));
    }

    @Test public void openingNetworkTestsStillReachesTheDisabledTestAndItsReason() {
        open(pc().putExtra(HostStreamSettings.EXTRA_FOCUS_KEY, HostStreamSettings.NETWORK_TESTS_ROW));
        int test = position(HostStreamSettings.NETWORK_TESTS_ROW);
        assertTrue(test >= list.getFirstVisiblePosition() && test <= list.getLastVisiblePosition());
        // The list lets a remote focus disabled preferences so it can read the reason.
        assertFalse(((Preference) list.getItemAtPosition(test)).isEnabled());
        View testRow = row(HostStreamSettings.NETWORK_TESTS_ROW);
        assertFalse(testRow.isEnabled());
        TextView testTitle = testRow.findViewById(android.R.id.title);
        assertFalse(testTitle.isEnabled());
        int disabledTitleAlpha = android.graphics.Color.alpha(testTitle.getCurrentTextColor());
        String spoken = testRow.getContentDescription().toString();
        assertTrue(spoken, spoken.contains(screen.getString(R.string.pc_settings_connection)));
        assertTrue(spoken, spoken.contains(screen.getString(R.string.pc_settings_needs_online)));
        assertTrue(value(HostStreamSettings.NETWORK_TESTS_ROW).contains(screen.getString(R.string.pc_settings_needs_online)));
        android.app.Dialog previous = ShadowDialog.getLatestDialog();
        click(HostStreamSettings.NETWORK_TESTS_ROW);
        assertSame(previous, ShadowDialog.getLatestDialog());

        TextView activeTitle = row("remote_setup").findViewById(android.R.id.title);
        assertTrue(activeTitle.isEnabled());
        assertTrue("disabled Connection test title dims visibly below active rows",
                disabledTitleAlpha < android.graphics.Color.alpha(activeTitle.getCurrentTextColor()));
    }

    @Test public void untouchedGameShowsInheritanceAndDirectLinksUnfoldWithoutChangingTheDraft() {
        open(HostStreamSettings.intentForGame(app, PC, "Studio PC", "game", 7, "Racer")
                .putExtra(HostStreamSettings.EXTRA_FOCUS_KEY, "pacing"));
        assertTrue(position("pacing") >= 0);
        assertTrue(((FoldPreference) list.getItemAtPosition(position("more_video"))).isExpanded());
        assertEquals(screen.getString(R.string.game_settings_note_none), value("preset"));
        assertTrue(screen.overrides.isEmpty());
        assertFalse(screen.findViewById(R.id.host_profile_save).isShown());
    }

    @Test @Config(qualifiers = "de-w720dp-h812dp-port-notnight-mdpi")
    public void largeFoldRetainsThePcSourceAndSeparatesItFromTheGameDraft() throws IOException {
        RuntimeEnvironment.setFontScale(2f);
        HostStreamProfile.deserialize("v2;refresh=5994").save(app, PC);
        open(HostStreamSettings.intentForGame(app, PC, "Studio PC", "game", 7, "Racer"));
        assertTrue(value("refresh").contains(screen.getString(R.string.layers_from_pc)));
        capture("fold-large", null);
        AlertDialog choices = editor("refresh");
        capture("fold-large-fps", choices);
        assertTrue(choices.getListView().getItemAtPosition(0).toString().contains(screen.getString(R.string.layers_from_pc)));
        choose(choices, "59.94 FPS");
        capture("fold-large-draft", null);
        assertTrue(value("refresh").contains(screen.getString(R.string.settings_custom)));
        assertTrue(screen.findViewById(R.id.host_profile_save).isShown());
        assertEquals(Integer.valueOf(5994), screen.overrides.refreshRateX100);
    }

    @Test @Config(qualifiers = "ja-w960dp-h540dp-land-television-night-xhdpi")
    public void largeTelevisionCanChooseAndSaveWithoutScrollingToTheEnd() throws IOException {
        RuntimeEnvironment.setFontScale(2f);
        open(pc());
        TvScreensPreviewTest.leaveTouchMode(screen);
        assertTrue(list.requestFocus());
        list.setSelection(position("refresh"));
        bind();
        TvScreensPreviewTest.key(screen, KeyEvent.KEYCODE_DPAD_CENTER);
        bind();
        AlertDialog rates = (AlertDialog) ShadowDialog.getLatestDialog();
        assertTrue(rates.isShowing());
        // Robolectric puts every new window in touch mode, including this dialog.
        View panel = rates.getWindow().getDecorView();
        Object root = ReflectionHelpers.callInstanceMethod(panel, "getViewRootImpl");
        ReflectionHelpers.callInstanceMethod(root, "ensureTouchMode",
                ReflectionHelpers.ClassParameter.from(boolean.class, false));
        panel.measure(View.MeasureSpec.makeMeasureSpec(1920, View.MeasureSpec.EXACTLY),
                View.MeasureSpec.makeMeasureSpec(1080, View.MeasureSpec.AT_MOST));
        panel.layout(0, 0, panel.getMeasuredWidth(), panel.getMeasuredHeight());
        ShadowLooper.idleMainLooper();
        assertSame(rates.getListView(), rates.getCurrentFocus());
        // A ListView leaving touch mode can consume its first direction to restore the checked row.
        if (rates.getListView().getSelectedItemPosition() == ListView.INVALID_POSITION) {
            press(rates, KeyEvent.KEYCODE_DPAD_DOWN);
        }
        assertEquals(0, rates.getListView().getSelectedItemPosition());
        capture("tv-large-inherit", rates);
        press(rates, KeyEvent.KEYCODE_DPAD_DOWN);
        assertEquals(1, rates.getListView().getSelectedItemPosition());
        capture("tv-large-fps", rates);
        press(rates, KeyEvent.KEYCODE_DPAD_CENTER);
        bind();
        assertFalse(rates.isShowing());
        assertTrue(list.hasFocus());
        TvScreensPreviewTest.key(screen, KeyEvent.KEYCODE_DPAD_RIGHT);
        bind();
        capture("tv-large-draft", null);
        assertTrue(screen.findViewById(R.id.host_profile_save).hasFocus());
        TvScreensPreviewTest.key(screen, KeyEvent.KEYCODE_DPAD_CENTER);
        assertEquals(Integer.valueOf(3000), HostStreamProfile.load(app, PC).refreshRateX100);
    }

    private static void press(AlertDialog dialog, int key) {
        dialog.dispatchKeyEvent(new KeyEvent(KeyEvent.ACTION_DOWN, key));
        dialog.dispatchKeyEvent(new KeyEvent(KeyEvent.ACTION_UP, key));
        ShadowLooper.idleMainLooper();
    }
}

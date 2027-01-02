package com.limelight.preferences;

import android.app.Application;
import android.content.Context;
import android.content.Intent;
import android.os.Looper;
import android.preference.Preference;

import androidx.appcompat.app.AlertDialog;

import com.limelight.PcViewLifecycleTest;
import com.limelight.R;
import com.limelight.computers.HostCapabilityCache;
import com.limelight.nvstream.http.HostCapabilities;
import com.limelight.nvstream.http.TestHosts;
import com.limelight.nvstream.http.NvApp;

import org.junit.After;
import org.junit.Test;
import org.junit.runner.RunWith;
import org.robolectric.Robolectric;
import org.robolectric.RobolectricTestRunner;
import org.robolectric.RuntimeEnvironment;
import org.robolectric.Shadows;
import org.robolectric.android.controller.ActivityController;
import org.robolectric.annotation.Config;
import org.robolectric.shadows.ShadowDialog;

import static org.junit.Assert.assertEquals;
import static org.junit.Assert.assertFalse;
import static org.junit.Assert.assertNotNull;
import static org.junit.Assert.assertNull;
import static org.junit.Assert.assertTrue;

@RunWith(RobolectricTestRunner.class)
@Config(sdk = 28, application = Application.class,
        shadows = PcViewLifecycleTest.NoNativeMoonBridge.class,
        instrumentedPackages = "com.limelight.nvstream.jni")
public class HostStreamSettingsTest {
    private final Application app = RuntimeEnvironment.getApplication();

    @After
    public void clear() {
        for (String name : new String[] {StreamProfiles.PREFERENCES, "AppStreamSettings", "HostStreamProfiles"}) {
            app.getSharedPreferences(name, Context.MODE_PRIVATE).edit().clear().commit();
        }
    }

    private static HostCapabilities rubylightWithNvidiaEnhancements() {
        return TestHosts.caps(TestHosts.serverInfo("rubylight-serverinfo.xml")
                .replace("</root>", "<NvidiaEnhancements>3</NvidiaEnhancements></root>"));
    }

    private static String summary(Preference row) {
        assertNotNull(row);
        return row.getSummary() == null ? "" : row.getSummary().toString();
    }

    private String fromMain(String value) {
        return app.getString(R.string.layers_value_from, value, app.getString(R.string.settings_from_main));
    }

    private String usingMain(String value) {
        return app.getString(R.string.settings_joined, app.getString(R.string.settings_using_main), value);
    }

    private static void click(Preference preference) {
        preference.getOnPreferenceClickListener().onPreferenceClick(preference);
        Shadows.shadowOf(Looper.getMainLooper()).idle();
    }

    @Test
    public void gameSettingsOfferNvidiaEnhancementsAndSavePerGameOverrides() {
        HostCapabilityCache.save(app, "nvidia-pc", rubylightWithNvidiaEnhancements());
        HostStreamProfile.deserialize("v2;rtx_hdr=true").save(app, "nvidia-pc");
        Intent intent = HostStreamSettings.intentForGame(app, "nvidia-pc", "Den PC", "game-uuid", 7, "Racer");
        ActivityController<HostStreamSettings> controller = Robolectric.buildActivity(HostStreamSettings.class, intent).setup();
        try {
            HostStreamSettings screen = controller.get();
            HostStreamSettings.SettingsFragment fragment = (HostStreamSettings.SettingsFragment)
                    screen.getFragmentManager().findFragmentById(R.id.host_profile_settings);
            Preference rtxHdr = fragment.findPreference("rtx_hdr");
            Preference rtxVideo = fragment.findPreference("rtx_video");
            assertNotNull(rtxHdr);
            assertNotNull(rtxVideo);

            String expectedFromPc = app.getString(R.string.layers_value_from,
                    app.getString(R.string.host_profile_on), app.getString(R.string.layers_from_pc));
            assertTrue(summary(rtxHdr), summary(rtxHdr).startsWith(expectedFromPc + "\n"));

            String expectedDefault = fromMain(app.getString(R.string.fec_choice_host));
            assertTrue(summary(rtxVideo), summary(rtxVideo).startsWith(expectedDefault + "\n"));

            click(rtxHdr);
            AlertDialog hdrDialog = (AlertDialog) ShadowDialog.getLatestDialog();
            assertEquals(4, hdrDialog.getListView().getAdapter().getCount());
            assertEquals("the game inherits from the PC layer here", expectedFromPc,
                    hdrDialog.getListView().getAdapter().getItem(0).toString());
            assertEquals(app.getString(R.string.fec_choice_host),
                    hdrDialog.getListView().getAdapter().getItem(1).toString());
            assertEquals(app.getString(R.string.host_profile_on),
                    hdrDialog.getListView().getAdapter().getItem(2).toString());
            assertEquals(app.getString(R.string.host_profile_off),
                    hdrDialog.getListView().getAdapter().getItem(3).toString());
            hdrDialog.getListView().performItemClick(null, 3, 3);
            Shadows.shadowOf(Looper.getMainLooper()).idle();
            assertTrue(summary(rtxHdr), summary(rtxHdr).startsWith(app.getString(R.string.host_profile_off) + "\n"));

            click(rtxVideo);
            AlertDialog videoDialog = (AlertDialog) ShadowDialog.getLatestDialog();
            assertEquals(4, videoDialog.getListView().getAdapter().getCount());
            assertEquals(usingMain(app.getString(R.string.fec_choice_host)),
                    videoDialog.getListView().getAdapter().getItem(0).toString());
            videoDialog.getListView().performItemClick(null, 2, 2);
            Shadows.shadowOf(Looper.getMainLooper()).idle();
            assertTrue(summary(rtxVideo), summary(rtxVideo).startsWith(app.getString(R.string.host_profile_on) + "\n"));

            screen.findViewById(R.id.host_profile_save).performClick();
            HostStreamProfile saved = AppStreamSettings.load(app, "nvidia-pc", "game-uuid", 7);
            assertEquals(HostStreamProfile.RTX_ENHANCE_OFF, saved.rtxHdr);
            assertEquals(HostStreamProfile.RTX_ENHANCE_ON, saved.rtxVideo);
        } finally {
            controller.pause().stop().destroy();
        }
    }

    @Test
    public void liveCapabilityUpdateRebuildsGatedDisplayAndEnhancementRows() {
        HostCapabilityCache.save(app, "upgraded-pc", TestHosts.fixture("sunshine-serverinfo.xml"));
        Intent intent = new Intent(app, HostStreamSettings.class)
                .putExtra("host_uuid", "upgraded-pc")
                .putExtra("host_name", "Desk");
        ActivityController<HostStreamSettings> controller = Robolectric.buildActivity(HostStreamSettings.class, intent).setup();
        try {
            HostStreamSettings screen = controller.get();
            HostStreamSettings.SettingsFragment fragment = (HostStreamSettings.SettingsFragment)
                    screen.getFragmentManager().findFragmentById(R.id.host_profile_settings);
            assertNull(fragment.findPreference("rtx_hdr"));
            assertNull(fragment.findPreference("host_display"));

            com.limelight.nvstream.http.ComputerDetails updated = new com.limelight.nvstream.http.ComputerDetails();
            updated.uuid = "upgraded-pc";
            updated.name = "Desk";
            updated.state = com.limelight.nvstream.http.ComputerDetails.State.ONLINE;
            updated.activeAddress = new com.limelight.nvstream.http.ComputerDetails.AddressTuple("10.0.0.5", 47989);
            updated.caps = TestHosts.caps(TestHosts.serverInfo("rubylight-serverinfo.xml")
                    .replace("</root>", "<NvidiaEnhancements>3</NvidiaEnhancements><DisplayScaleVersion>1</DisplayScaleVersion></root>"));
            screen.showComputer(updated);

            assertNotNull("rtx_hdr rebuilt after live capability upgrade", fragment.findPreference("rtx_hdr"));
            assertNotNull("rtx_video rebuilt after live capability upgrade", fragment.findPreference("rtx_video"));
            assertNotNull("host_display rebuilt after live capability upgrade", fragment.findPreference("host_display"));
            assertNotNull("dpi rebuilt after live capability upgrade", fragment.findPreference("dpi"));
        } finally {
            HostCapabilityCache.forget(app, "upgraded-pc");
            controller.pause().stop().destroy();
        }
    }

    @Test
    public void capabilityRebuildPreservesListScrollPositionAndFocusedPreference() {
        HostCapabilityCache.save(app, "scroll-pc", TestHosts.fixture("sunshine-serverinfo.xml"));
        Intent intent = new Intent(app, HostStreamSettings.class)
                .putExtra("host_uuid", "scroll-pc")
                .putExtra("host_name", "Desk");
        ActivityController<HostStreamSettings> controller = Robolectric.buildActivity(HostStreamSettings.class, intent).setup();
        try {
            HostStreamSettings screen = controller.get();
            HostStreamSettings.SettingsFragment fragment = (HostStreamSettings.SettingsFragment)
                    screen.getFragmentManager().findFragmentById(R.id.host_profile_settings);
            android.widget.ListView listView = fragment.getView().findViewById(android.R.id.list);
            listView.measure(android.view.View.MeasureSpec.makeMeasureSpec(1080, android.view.View.MeasureSpec.EXACTLY),
                    android.view.View.MeasureSpec.makeMeasureSpec(600, android.view.View.MeasureSpec.EXACTLY));
            listView.layout(0, 0, 1080, 600);
            int targetPos = Math.max(1, listView.getCount() - 2);
            listView.setSelectionFromTop(targetPos, -12);
            listView.requestFocus();
            Shadows.shadowOf(Looper.getMainLooper()).idle();
            int firstBefore = listView.getFirstVisiblePosition();
            assertTrue("scrolled past row 0 before rebuild", firstBefore > 0);

            com.limelight.nvstream.http.ComputerDetails updated = new com.limelight.nvstream.http.ComputerDetails();
            updated.uuid = "scroll-pc";
            updated.name = "Desk";
            updated.state = com.limelight.nvstream.http.ComputerDetails.State.ONLINE;
            updated.activeAddress = new com.limelight.nvstream.http.ComputerDetails.AddressTuple("10.0.0.5", 47989);
            updated.caps = TestHosts.caps(TestHosts.serverInfo("rubylight-serverinfo.xml")
                    .replace("</root>", "<NvidiaEnhancements>3</NvidiaEnhancements><DisplayScaleVersion>1</DisplayScaleVersion></root>"));
            screen.showComputer(updated);
            Shadows.shadowOf(Looper.getMainLooper()).idle();

            android.widget.ListView rebuiltList = fragment.getView().findViewById(android.R.id.list);
            assertTrue("scroll position kept near prior row across capability rebuild: was " + firstBefore
                    + ", now " + rebuiltList.getFirstVisiblePosition(),
                    rebuiltList.getFirstVisiblePosition() >= firstBefore - 1);
            assertTrue("list focus kept after rebuild", rebuiltList.hasFocus());
        } finally {
            HostCapabilityCache.forget(app, "scroll-pc");
            controller.pause().stop().destroy();
        }
    }

    @Test
    public void gameCanKeepAutomaticUsbDevicesLocalAndStillAllowManualForwarding() {
        Shadows.shadowOf(app.getPackageManager()).setSystemFeature(android.content.pm.PackageManager.FEATURE_USB_HOST, true);
        Shadows.shadowOf(app).grantPermissions(app.getPackageName() + ".DYNAMIC_RECEIVER_NOT_EXPORTED_PERMISSION");
        Intent intent = HostStreamSettings.intentForGame(app, "pc", "PC", "split", 7, "Split");
        try (ActivityController<HostStreamSettings> controller = Robolectric.buildActivity(HostStreamSettings.class, intent).setup()) {
            HostStreamSettings screen = controller.get();
            HostStreamSettings.SettingsFragment fragment = (HostStreamSettings.SettingsFragment)
                    screen.getFragmentManager().findFragmentById(R.id.host_profile_settings);
            click(fragment.findPreference("usb_auto_forwarding"));
            AlertDialog dialog = (AlertDialog) ShadowDialog.getLatestDialog();
            dialog.getListView().performItemClick(null, 2, 2);
            Shadows.shadowOf(Looper.getMainLooper()).idle();
            screen.findViewById(R.id.host_profile_save).performClick();
            PreferenceConfiguration split = PreferenceConfiguration.readPreferences(
                    app, "pc", HostCapabilities.UNKNOWN, "split", 7, StreamLayers.Network.OTHER);
            assertFalse(split.usbAutoForwarding);
            assertTrue(PreferenceConfiguration.readPreferences(
                    app, "pc", HostCapabilities.UNKNOWN, "solo", 8, StreamLayers.Network.OTHER).usbAutoForwarding);
        }
    }

    @Test
    public void monitorCanMuteLocalAudioWithoutMutingDesktop() {
        NvApp monitor = new NvApp("Remote Monitor", 2147483505, false);
        NvApp resume = new NvApp("Resume", 2147483501, false);
        resume.setMonitorResume(true);
        assertEquals(NvApp.Role.REMOTE_MONITOR, monitor.getRole());
        Intent intent = HostStreamSettings.intentForGame(app, "pc", "PC",
                AppStreamSettings.profileUuid(monitor), AppStreamSettings.profileId(monitor), monitor.getAppName());
        ActivityController<HostStreamSettings> controller = Robolectric.buildActivity(HostStreamSettings.class, intent).setup();
        try {
            HostStreamSettings screen = controller.get();
            HostStreamSettings.SettingsFragment fragment = (HostStreamSettings.SettingsFragment)
                    screen.getFragmentManager().findFragmentById(R.id.host_profile_settings);
            Preference destination = fragment.findPreference("sound_destination");
            assertNotNull(destination);
            click(destination);
            AlertDialog dialog = (AlertDialog) ShadowDialog.getLatestDialog();
            assertEquals(app.getString(R.string.sound_destination_pc),
                    dialog.getListView().getAdapter().getItem(3).toString());
            dialog.getListView().performItemClick(null, 3, 3);
            Shadows.shadowOf(Looper.getMainLooper()).idle();
            assertTrue(summary(destination),
                    summary(destination).startsWith(app.getString(R.string.sound_destination_pc) + "\n"));
            screen.findViewById(R.id.host_profile_save).performClick();
            PreferenceConfiguration monitorResolved = PreferenceConfiguration.readPreferences(
                    app, "pc", HostCapabilities.UNKNOWN, AppStreamSettings.profileUuid(resume),
                    AppStreamSettings.profileId(resume), StreamLayers.Network.OTHER);
            assertTrue(monitorResolved.muteAudio);
            assertTrue(monitorResolved.playHostAudio);
            resume.setMonitorResume(false);
            PreferenceConfiguration nonMonitor = PreferenceConfiguration.readPreferences(
                    app, "pc", HostCapabilities.UNKNOWN, AppStreamSettings.profileUuid(resume),
                    AppStreamSettings.profileId(resume), StreamLayers.Network.OTHER);
            assertFalse(nonMonitor.muteAudio);
            assertFalse(nonMonitor.playHostAudio);
            PreferenceConfiguration desktop = PreferenceConfiguration.readPreferences(
                    app, "pc", HostCapabilities.UNKNOWN, "desktop", 43, StreamLayers.Network.OTHER);
            assertFalse(desktop.muteAudio);
            assertFalse(desktop.playHostAudio);
        } finally {
            controller.pause().stop().destroy();
        }
    }

    @Test
    public void gameSettingsOfferPlayAudioOnPcAndSavePerGameOverride() {
        Intent intent = HostStreamSettings.intentForGame(app, "mirror-pc", "Living Room", "mirror-uuid", 42, "Desktop (Mirror)");
        ActivityController<HostStreamSettings> controller = Robolectric.buildActivity(HostStreamSettings.class, intent).setup();
        try {
            HostStreamSettings screen = controller.get();
            HostStreamSettings.SettingsFragment fragment = (HostStreamSettings.SettingsFragment)
                    screen.getFragmentManager().findFragmentById(R.id.host_profile_settings);
            Preference destination = fragment.findPreference("sound_destination");
            assertNotNull("per-game stream settings must offer Where the sound plays", destination);

            String thisDevice = app.getString(R.string.sound_destination_this_device);
            String both = app.getString(R.string.sound_destination_both);
            String expectedDefault = fromMain(thisDevice);
            assertTrue(summary(destination), summary(destination).startsWith(expectedDefault + "\n"));

            click(destination);
            AlertDialog dialog = (AlertDialog) ShadowDialog.getLatestDialog();
            assertEquals(usingMain(thisDevice),
                    dialog.getListView().getAdapter().getItem(0).toString());
            assertEquals(both, dialog.getListView().getAdapter().getItem(2).toString());
            dialog.getListView().performItemClick(null, 2, 2);
            Shadows.shadowOf(Looper.getMainLooper()).idle();
            assertTrue(summary(destination), summary(destination).startsWith(both + "\n"));

            screen.findViewById(R.id.host_profile_save).performClick();
            HostStreamProfile saved = AppStreamSettings.load(app, "mirror-pc", "mirror-uuid", 42);
            assertEquals(Boolean.TRUE, saved.playHostAudio);
            assertEquals(Boolean.FALSE, saved.muteAudio);

            PreferenceConfiguration resolved = PreferenceConfiguration.readPreferences(
                    app, "mirror-pc", HostCapabilities.UNKNOWN, "mirror-uuid", 42, StreamLayers.Network.OTHER);
            assertTrue("resolved per-game config enables playHostAudio", resolved.playHostAudio);
            assertFalse("resolved per-game config keeps local audio unmuted", resolved.muteAudio);
            PreferenceConfiguration otherGame = PreferenceConfiguration.readPreferences(
                    app, "mirror-pc", HostCapabilities.UNKNOWN, "other-uuid", 99, StreamLayers.Network.OTHER);
            assertEquals("other games keep global default", false, otherGame.playHostAudio);
            assertEquals("other games keep global default", false, otherGame.muteAudio);
        } finally {
            controller.pause().stop().destroy();
        }
    }

    @Test
    public void legacyPerGameHostAudioAndMuteAudioStillCountAndPreservePcSource() {
        AppStreamSettings.save(app, "legacy-pc", "game-host", 1, HostStreamProfile.deserialize("v2;host_audio=true"));
        AppStreamSettings.save(app, "legacy-pc", "game-mute", 2, HostStreamProfile.deserialize("v2;mute_audio=true"));
        HostStreamProfile.deserialize("v2;mute_audio=true").save(app, "pc-mute");

        PreferenceConfiguration hostResolved = PreferenceConfiguration.readPreferences(
                app, "legacy-pc", HostCapabilities.UNKNOWN, "game-host", 1, StreamLayers.Network.OTHER);
        assertTrue(hostResolved.playHostAudio);
        assertFalse(hostResolved.muteAudio);

        PreferenceConfiguration muteResolved = PreferenceConfiguration.readPreferences(
                app, "legacy-pc", HostCapabilities.UNKNOWN, "game-mute", 2, StreamLayers.Network.OTHER);
        assertFalse(muteResolved.playHostAudio);
        assertTrue(muteResolved.muteAudio);

        PreferenceConfiguration otherResolved = PreferenceConfiguration.readPreferences(
                app, "legacy-pc", HostCapabilities.UNKNOWN, "game-other", 3, StreamLayers.Network.OTHER);
        assertFalse(otherResolved.playHostAudio);
        assertFalse(otherResolved.muteAudio);

        Intent mutedGame = HostStreamSettings.intentForGame(app, "legacy-pc", "Legacy", "game-mute", 2, "Muted");
        try (ActivityController<HostStreamSettings> controller = Robolectric.buildActivity(HostStreamSettings.class, mutedGame).setup()) {
            HostStreamSettings screen = controller.get();
            HostStreamSettings.SettingsFragment fragment = (HostStreamSettings.SettingsFragment)
                    screen.getFragmentManager().findFragmentById(R.id.host_profile_settings);
            Preference destination = fragment.findPreference("sound_destination");
            assertTrue(summary(destination),
                    summary(destination).startsWith(app.getString(R.string.sound_destination_muted) + "\n"));
            click(destination);
            AlertDialog dialog = (AlertDialog) ShadowDialog.getLatestDialog();
            assertEquals("legacy (false, true) leaves no segment checked until changed",
                    -1, dialog.getListView().getCheckedItemPosition());
            dialog.dismiss();
        }

        Intent inheritedMute = HostStreamSettings.intentForGame(app, "pc-mute", "Quiet PC", "game-a", 4, "Quiet");
        try (ActivityController<HostStreamSettings> controller = Robolectric.buildActivity(HostStreamSettings.class, inheritedMute).setup()) {
            HostStreamSettings screen = controller.get();
            HostStreamSettings.SettingsFragment fragment = (HostStreamSettings.SettingsFragment)
                    screen.getFragmentManager().findFragmentById(R.id.host_profile_settings);
            Preference destination = fragment.findPreference("sound_destination");
            String expectedFromPc = app.getString(R.string.layers_value_from,
                    app.getString(R.string.sound_destination_muted), app.getString(R.string.layers_from_pc));
            assertTrue(summary(destination), summary(destination).startsWith(expectedFromPc + "\n"));
            click(destination);
            AlertDialog dialog = (AlertDialog) ShadowDialog.getLatestDialog();
            assertEquals(expectedFromPc, dialog.getListView().getAdapter().getItem(0).toString());
            dialog.dismiss();
        }
    }

    @Test
    public void enhancementDialogAllowsOverridingOuterOnLayerBackToHostSetting() {
        android.content.SharedPreferences main = android.preference.PreferenceManager.getDefaultSharedPreferences(app);
        HostCapabilities rtxCaps = rubylightWithNvidiaEnhancements();
        main.edit().putString(PreferenceConfiguration.RTX_HDR_PREF_STRING, HostStreamProfile.RTX_ENHANCE_ON).commit();
        HostCapabilityCache.save(app, "host-override-pc", rtxCaps);
        Intent intent = new Intent(app, HostStreamSettings.class)
                .putExtra("host_uuid", "host-override-pc")
                .putExtra("host_name", "RTX PC");
        ActivityController<HostStreamSettings> controller = Robolectric.buildActivity(HostStreamSettings.class, intent).setup();
        try {
            HostStreamSettings screen = controller.get();
            HostStreamSettings.SettingsFragment fragment = (HostStreamSettings.SettingsFragment)
                    screen.getFragmentManager().findFragmentById(R.id.host_profile_settings);
            Preference rtxHdr = fragment.findPreference("rtx_hdr");
            assertNotNull(rtxHdr);
            assertTrue(summary(rtxHdr), summary(rtxHdr).startsWith(
                    fromMain(app.getString(R.string.host_profile_on)) + "\n"));

            click(rtxHdr);
            AlertDialog dialog = (AlertDialog) ShadowDialog.getLatestDialog();
            dialog.getListView().performItemClick(null, 1, 1);
            Shadows.shadowOf(Looper.getMainLooper()).idle();
            assertTrue(summary(rtxHdr), summary(rtxHdr).startsWith(app.getString(R.string.fec_choice_host) + "\n"));

            screen.findViewById(R.id.host_profile_save).performClick();
            HostStreamProfile saved = HostStreamProfile.load(app, "host-override-pc");
            assertNotNull(saved);
            assertEquals(HostStreamProfile.RTX_ENHANCE_HOST, saved.rtxHdr);
            PreferenceConfiguration resolved = PreferenceConfiguration.readPreferences(app, "host-override-pc", rtxCaps);
            assertNull("PC host override overrides global On back to PC's setting", resolved.rtxHdr);
        } finally {
            controller.pause().stop().destroy();
            HostCapabilityCache.forget(app, "host-override-pc");
            main.edit().clear().commit();
        }
    }

    @Test
    public void profileModeShowsRtxRowsWhenAnySavedPcSupportsThemOrOverrideIsSet() {
        String emptyProfile = StreamProfiles.create(app, "Plain", HostStreamProfile.deserialize("v2;bitrate=20000"));
        String stuckProfile = StreamProfiles.create(app, "Stuck", HostStreamProfile.deserialize("v2;rtx_hdr=on"));
        Intent plainIntent = new Intent(app, HostStreamSettings.class)
                .putExtra(HostStreamSettings.EXTRA_MODE, "PROFILE")
                .putExtra(HostStreamSettings.EXTRA_PROFILE_ID, emptyProfile);
        Intent stuckIntent = new Intent(app, HostStreamSettings.class)
                .putExtra(HostStreamSettings.EXTRA_MODE, "PROFILE")
                .putExtra(HostStreamSettings.EXTRA_PROFILE_ID, stuckProfile);

        // Without any saved RTX PC, plain profile hides RTX rows while a profile with an existing override shows it.
        ActivityController<HostStreamSettings> plainCtrl = Robolectric.buildActivity(HostStreamSettings.class, plainIntent).setup();
        try {
            HostStreamSettings.SettingsFragment fragment = (HostStreamSettings.SettingsFragment)
                    plainCtrl.get().getFragmentManager().findFragmentById(R.id.host_profile_settings);
            assertNull(fragment.findPreference("rtx_hdr"));
            assertNull(fragment.findPreference("rtx_video"));
        } finally {
            plainCtrl.pause().stop().destroy();
        }

        ActivityController<HostStreamSettings> stuckCtrl = Robolectric.buildActivity(HostStreamSettings.class, stuckIntent).setup();
        try {
            HostStreamSettings screen = stuckCtrl.get();
            HostStreamSettings.SettingsFragment fragment = (HostStreamSettings.SettingsFragment)
                    screen.getFragmentManager().findFragmentById(R.id.host_profile_settings);
            Preference rtxHdr = fragment.findPreference("rtx_hdr");
            assertNotNull("profile with existing rtx_hdr override must always show rtx_hdr row", rtxHdr);
            assertNull(fragment.findPreference("rtx_video"));
            click(rtxHdr);
            AlertDialog dialog = (AlertDialog) ShadowDialog.getLatestDialog();
            dialog.getListView().performItemClick(null, 0, 0);
            Shadows.shadowOf(Looper.getMainLooper()).idle();
            screen.findViewById(R.id.host_profile_save).performClick();
            assertNull(HostStreamProfile.deserialize(StreamProfiles.load(app).rawValues(stuckProfile)).rtxHdr);
        } finally {
            stuckCtrl.pause().stop().destroy();
        }

        // Once any saved PC advertises RTX enhancements, profile mode offers both rows even when unset.
        com.limelight.nvstream.http.ComputerDetails pc = new com.limelight.nvstream.http.ComputerDetails();
        pc.uuid = "profile-rtx-pc";
        pc.name = "RTX Desktop";
        com.limelight.computers.ComputerDatabaseManager db = new com.limelight.computers.ComputerDatabaseManager(app);
        try {
            assertTrue(db.updateComputer(pc));
            HostCapabilityCache.save(app, pc.uuid, rubylightWithNvidiaEnhancements());
            ActivityController<HostStreamSettings> withPcCtrl = Robolectric.buildActivity(HostStreamSettings.class, plainIntent).setup();
            try {
                HostStreamSettings screen = withPcCtrl.get();
                HostStreamSettings.SettingsFragment fragment = (HostStreamSettings.SettingsFragment)
                        screen.getFragmentManager().findFragmentById(R.id.host_profile_settings);
                Preference rtxHdr = fragment.findPreference("rtx_hdr");
                Preference rtxVideo = fragment.findPreference("rtx_video");
                assertNotNull(rtxHdr);
                assertNotNull(rtxVideo);
                click(rtxHdr);
                ((AlertDialog) ShadowDialog.getLatestDialog()).getListView().performItemClick(null, 1, 1);
                Shadows.shadowOf(Looper.getMainLooper()).idle();
                screen.findViewById(R.id.host_profile_save).performClick();
                assertEquals(HostStreamProfile.RTX_ENHANCE_HOST,
                        HostStreamProfile.deserialize(StreamProfiles.load(app).rawValues(emptyProfile)).rtxHdr);
            } finally {
                withPcCtrl.pause().stop().destroy();
            }
        } finally {
            HostCapabilityCache.forget(app, pc.uuid);
            db.deleteComputer(pc);
            db.close();
        }
    }

    @Test
    public void emulatedControllerShowsBaseChoicesWithoutCapabilityAndExtendedChoicesWithGamepadOverride() {
        // Sunshine (without GamepadOverrideVersion) offers only Same-as + 5 base choices.
        HostCapabilityCache.save(app, "sunshine-pad-pc", TestHosts.fixture("sunshine-serverinfo.xml"));
        Intent sunshineIntent = HostStreamSettings.intentForGame(app, "sunshine-pad-pc", "Living Room", "game-1", 10, "Hades");
        ActivityController<HostStreamSettings> sunshineCtrl = Robolectric.buildActivity(HostStreamSettings.class, sunshineIntent).setup();
        try {
            HostStreamSettings screen = sunshineCtrl.get();
            HostStreamSettings.SettingsFragment fragment = (HostStreamSettings.SettingsFragment)
                    screen.getFragmentManager().findFragmentById(R.id.host_profile_settings);
            Preference row = fragment.findPreference("emulated_controller");
            assertNotNull("Emulated controller row must be visible on every host", row);
            click(row);
            AlertDialog dialog = (AlertDialog) ShadowDialog.getLatestDialog();
            assertEquals("Same as + 5 base choices", 6, dialog.getListView().getAdapter().getCount());
            assertEquals(app.getString(R.string.emulated_controller_steam),
                    dialog.getListView().getAdapter().getItem(5).toString());
            dialog.getListView().performItemClick(null, 5, 5);
            Shadows.shadowOf(Looper.getMainLooper()).idle();
            assertTrue(summary(row), summary(row).startsWith(app.getString(R.string.emulated_controller_steam) + "\n"));
            screen.findViewById(R.id.host_profile_save).performClick();
            HostStreamProfile saved = AppStreamSettings.load(app, "sunshine-pad-pc", "game-1", 10);
            assertEquals("steam", saved.emulatedController);
        } finally {
            sunshineCtrl.pause().stop().destroy();
            HostCapabilityCache.forget(app, "sunshine-pad-pc");
        }

        // Host advertising GamepadOverrideVersion=1 offers Same-as + 5 base + 6 extended models, and supports explicit Automatic over PC Xbox.
        HostCapabilities overrideCaps = TestHosts.caps(TestHosts.serverInfo("rubylight-serverinfo.xml")
                .replace("</root>", "<GamepadOverrideVersion>1</GamepadOverrideVersion></root>"));
        HostCapabilityCache.save(app, "rl-pad-pc", overrideCaps);
        HostStreamProfile.deserialize("v2;gamepad=xbox").save(app, "rl-pad-pc");
        Intent rlIntent = HostStreamSettings.intentForGame(app, "rl-pad-pc", "Den PC", "game-2", 20, "Aperture");
        ActivityController<HostStreamSettings> rlCtrl = Robolectric.buildActivity(HostStreamSettings.class, rlIntent).setup();
        try {
            HostStreamSettings screen = rlCtrl.get();
            HostStreamSettings.SettingsFragment fragment = (HostStreamSettings.SettingsFragment)
                    screen.getFragmentManager().findFragmentById(R.id.host_profile_settings);
            Preference row = fragment.findPreference("emulated_controller");
            assertNotNull(row);
            String expectedFromPc = app.getString(R.string.layers_value_from,
                    app.getString(R.string.emulated_controller_xbox), app.getString(R.string.layers_from_pc));
            assertTrue(summary(row), summary(row).startsWith(expectedFromPc + "\n"));

            click(row);
            AlertDialog dialog = (AlertDialog) ShadowDialog.getLatestDialog();
            assertEquals("Same as + 11 choices", 12, dialog.getListView().getAdapter().getCount());
            assertEquals(app.getString(R.string.emulated_controller_auto),
                    dialog.getListView().getAdapter().getItem(1).toString());
            assertEquals(app.getString(R.string.emulated_controller_vhf_ds4),
                    dialog.getListView().getAdapter().getItem(8).toString());
            // Pick explicit Automatic to clear the outer PC Xbox override for this game.
            dialog.getListView().performItemClick(null, 1, 1);
            Shadows.shadowOf(Looper.getMainLooper()).idle();
            assertTrue(summary(row), summary(row).startsWith(app.getString(R.string.emulated_controller_auto) + "\n"));
            screen.findViewById(R.id.host_profile_save).performClick();

            HostStreamProfile saved = AppStreamSettings.load(app, "rl-pad-pc", "game-2", 20);
            assertEquals("auto", saved.emulatedController);
            PreferenceConfiguration resolved = PreferenceConfiguration.readPreferences(
                    app, "rl-pad-pc", overrideCaps, "game-2", 20, StreamLayers.Network.OTHER);
            assertEquals("auto", resolved.emulatedController);
        } finally {
            rlCtrl.pause().stop().destroy();
            HostCapabilityCache.forget(app, "rl-pad-pc");
        }
    }

    /** On an Android version without the Vulkan renderer the row is left out, and upscaling keeps acting. */
    @Test
    public void aPcsSettingsLeaveOutVulkanBeforeAndroid10() {
        PreferenceConfiguration.readPreferences(app);
        String tvId = StreamProfiles.create(app, "TV", HostStreamProfile.deserialize("v2;upscaling=FSR1"));
        try (ActivityController<HostStreamSettings> controller = Robolectric.buildActivity(HostStreamSettings.class,
                new Intent(app, HostStreamSettings.class).putExtra(HostStreamSettings.EXTRA_MODE, "PROFILE")
                        .putExtra(HostStreamSettings.EXTRA_PROFILE_ID, tvId)).setup()) {
            HostStreamSettings.SettingsFragment fragment = (HostStreamSettings.SettingsFragment)
                    controller.get().getFragmentManager().findFragmentById(R.id.host_profile_settings);
            click(fragment.findPreference("more_video"));
            android.preference.PreferenceScreen list = fragment.getPreferenceScreen();
            assertNotNull("the further rows are open", list.findPreference("codec"));
            assertNull(list.findPreference("vulkan_render"));
            assertNotNull(list.findPreference("upscaling"));
            assertNotNull(list.findPreference("sharpness"));
        }
    }

    @Test
    @Config(sdk = 30)
    public void profileAndGameSettingsOfferVulkanRenderOverrideWithInheritanceAndReset() {
        PreferenceConfiguration.readPreferences(app);
        android.content.SharedPreferences main = android.preference.PreferenceManager.getDefaultSharedPreferences(app);
        main.edit()
                .putBoolean(PreferenceConfiguration.VULKAN_RENDER_PREF_STRING, false)
                .putString(PreferenceConfiguration.UPSCALING_PREF_STRING, "fsr1")
                .commit();
        try {
            String tvId = StreamProfiles.create(app, "TV", new HostStreamProfile());
            Intent profileIntent = new Intent(app, HostStreamSettings.class)
                    .putExtra(HostStreamSettings.EXTRA_MODE, "PROFILE")
                    .putExtra(HostStreamSettings.EXTRA_PROFILE_ID, tvId);
            ActivityController<HostStreamSettings> profileCtrl =
                    Robolectric.buildActivity(HostStreamSettings.class, profileIntent).setup();
            try {
                HostStreamSettings screen = profileCtrl.get();
                HostStreamSettings.SettingsFragment fragment = (HostStreamSettings.SettingsFragment)
                        screen.getFragmentManager().findFragmentById(R.id.host_profile_settings);
                Preference vulkan = fragment.findPreference("vulkan_render");
                Preference upscaling = fragment.findPreference("upscaling");
                Preference sharpness = fragment.findPreference("sharpness");
                assertNotNull("Profile editor must offer Render through Vulkan", vulkan);
                assertEquals(app.getString(R.string.title_vulkan_render), vulkan.getTitle().toString());
                String inheritedOff = fromMain(app.getString(R.string.host_profile_off));
                assertTrue(summary(vulkan), summary(vulkan).startsWith(inheritedOff + "\n"));
                assertTrue(summary(vulkan), summary(vulkan).contains(app.getString(R.string.summary_vulkan_render)));
                assertTrue("Sharpness stays enabled while Vulkan is off", sharpness.isEnabled());

                // Pick On for the TV profile: summary updates, upscaling notes Vulkan override, sharpness disables.
                click(vulkan);
                AlertDialog dialog = (AlertDialog) ShadowDialog.getLatestDialog();
                assertEquals(3, dialog.getListView().getAdapter().getCount());
                assertEquals(usingMain(app.getString(R.string.host_profile_off)),
                        dialog.getListView().getAdapter().getItem(0).toString());
                assertEquals(app.getString(R.string.host_profile_on),
                        dialog.getListView().getAdapter().getItem(1).toString());
                assertEquals(app.getString(R.string.host_profile_off),
                        dialog.getListView().getAdapter().getItem(2).toString());
                dialog.getListView().performItemClick(null, 1, 1);
                Shadows.shadowOf(Looper.getMainLooper()).idle();
                assertTrue(summary(vulkan), summary(vulkan).startsWith(app.getString(R.string.host_profile_on) + "\n"));
                assertTrue(summary(upscaling), summary(upscaling).contains(app.getString(R.string.vulkan_overrides_upscaling)));
                assertTrue("Sharpness disables while profile turns Vulkan on", !sharpness.isEnabled());

                screen.findViewById(R.id.host_profile_save).performClick();
                assertEquals(Boolean.TRUE, StreamProfiles.load(app).valuesOrEmpty(tvId).vulkanRender);
                assertTrue("Global Vulkan setting stays off",
                        !main.getBoolean(PreferenceConfiguration.VULKAN_RENDER_PREF_STRING, false));
            } finally {
                profileCtrl.pause().stop().destroy();
            }

            // Activate the TV profile and verify game settings inherit On from profile and can override to Off or reset.
            StreamProfiles.setActive(app, tvId);
            Intent gameIntent = HostStreamSettings.intentForGame(app, "pc-vulkan", "Living Room", "game-vk", 55, "Platformer");
            ActivityController<HostStreamSettings> gameCtrl =
                    Robolectric.buildActivity(HostStreamSettings.class, gameIntent).setup();
            try {
                HostStreamSettings screen = gameCtrl.get();
                HostStreamSettings.SettingsFragment fragment = (HostStreamSettings.SettingsFragment)
                        screen.getFragmentManager().findFragmentById(R.id.host_profile_settings);
                Preference vulkan = fragment.findPreference("vulkan_render");
                assertNotNull(vulkan);
                String inheritedFromTv = app.getString(R.string.layers_value_from,
                        app.getString(R.string.host_profile_on), app.getString(R.string.layers_from_profile, "TV"));
                assertTrue(summary(vulkan), summary(vulkan).startsWith(inheritedFromTv + "\n"));

                // Override to Off for this game.
                click(vulkan);
                AlertDialog dialog = (AlertDialog) ShadowDialog.getLatestDialog();
                assertEquals(app.getString(R.string.layers_value_from, app.getString(R.string.host_profile_on),
                        app.getString(R.string.layers_from_profile, "TV")),
                        dialog.getListView().getAdapter().getItem(0).toString());
                dialog.getListView().performItemClick(null, 2, 2);
                Shadows.shadowOf(Looper.getMainLooper()).idle();
                assertTrue(summary(vulkan), summary(vulkan).startsWith(app.getString(R.string.host_profile_off) + "\n"));
                assertTrue("Sharpness re-enables when game turns Vulkan off",
                        fragment.findPreference("sharpness").isEnabled());

                screen.findViewById(R.id.host_profile_save).performClick();
                assertEquals(Boolean.FALSE, AppStreamSettings.load(app, "pc-vulkan", "game-vk", 55).vulkanRender);

                PreferenceConfiguration thisGame = PreferenceConfiguration.readPreferences(
                        app, "pc-vulkan", HostCapabilities.UNKNOWN, "game-vk", 55, StreamLayers.Network.OTHER);
                assertTrue("Per-game Off beats active TV profile On", !thisGame.vulkanRender);
                PreferenceConfiguration otherGame = PreferenceConfiguration.readPreferences(
                        app, "pc-vulkan", HostCapabilities.UNKNOWN, "other-vk", 56, StreamLayers.Network.OTHER);
                assertTrue("Other games still inherit TV profile On", otherGame.vulkanRender);
            } finally {
                gameCtrl.pause().stop().destroy();
            }

            // Resetting the TV profile clears vulkanRender back to inheriting global Off.
            ActivityController<HostStreamSettings> resetCtrl =
                    Robolectric.buildActivity(HostStreamSettings.class, profileIntent).setup();
            try {
                HostStreamSettings screen = resetCtrl.get();
                HostStreamSettings.SettingsFragment fragment = (HostStreamSettings.SettingsFragment)
                        screen.getFragmentManager().findFragmentById(R.id.host_profile_settings);
                click(fragment.findPreference("reset"));
                AlertDialog confirm = (AlertDialog) ShadowDialog.getLatestDialog();
                confirm.getButton(AlertDialog.BUTTON_POSITIVE).performClick();
                Shadows.shadowOf(Looper.getMainLooper()).idle();
                Preference vulkan = fragment.findPreference("vulkan_render");
                String inheritedOff = fromMain(app.getString(R.string.host_profile_off));
                assertTrue(summary(vulkan), summary(vulkan).startsWith(inheritedOff + "\n"));
                assertTrue(fragment.findPreference("sharpness").isEnabled());
                screen.findViewById(R.id.host_profile_save).performClick();
                assertNull(StreamProfiles.load(app).valuesOrEmpty(tvId).vulkanRender);
            } finally {
                resetCtrl.pause().stop().destroy();
            }
        } finally {
            main.edit().clear().commit();
        }
    }

    @Test public void gameProfileFollowsTheStableIdAfterCoverChange() {
        String desk = StreamProfiles.create(app, "Desk", new HostStreamProfile());
        String couch = StreamProfiles.create(app, "Couch", new HostStreamProfile());
        StreamProfiles.setActive(app, desk);
        AppStreamSettings.chooseProfile(app, "pc", "stable", 7, "Game", couch);
        Intent intent = HostStreamSettings.intentForGame(app, "pc", "PC", null, 9, "Game")
                .putExtra(HostStreamSettings.EXTRA_APP_STABLE_ID, "stable");
        try (ActivityController<HostStreamSettings> c = Robolectric.buildActivity(HostStreamSettings.class, intent).setup()) {
            StreamLayers.Result below = org.robolectric.util.ReflectionHelpers.getField(c.get(), "below");
            assertEquals(couch, below.profileId);
        }
    }
}

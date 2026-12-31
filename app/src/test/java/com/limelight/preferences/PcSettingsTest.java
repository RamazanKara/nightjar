package com.limelight.preferences;

import android.app.Application;
import android.content.Intent;
import android.net.Uri;
import android.os.Looper;
import android.preference.Preference;
import android.preference.PreferenceCategory;
import android.preference.PreferenceScreen;
import android.widget.TextView;

import androidx.appcompat.app.AlertDialog;

import com.google.android.material.appbar.MaterialToolbar;
import com.limelight.R;
import com.limelight.computers.HostCapabilityCache;
import com.limelight.nativeapi.HubSyncController;
import com.limelight.nativeapi.NativeApiFixtures;
import com.limelight.nvstream.http.ComputerDetails;
import com.limelight.nvstream.http.HostCapabilities;
import com.limelight.nvstream.http.PairingManager;
import com.limelight.nvstream.http.TestHosts;
import com.limelight.nvstream.wol.WakeTargets;
import com.limelight.outside.GamesOutside;
import com.limelight.ui.HubProfileSheetTest;
import com.limelight.utils.CacheHelper;
import com.limelight.utils.FrontendEntry;
import com.limelight.utils.FrontendExporter;
import com.limelight.utils.FrontendExporterTest.TestDocuments;
import com.limelight.utils.FrontendExportStore;
import com.limelight.utils.FrontendLauncher;
import com.limelight.utils.FrontendSync;

import org.junit.After;
import org.junit.Test;
import org.junit.runner.RunWith;
import org.robolectric.Robolectric;
import org.robolectric.RuntimeEnvironment;
import org.robolectric.Shadows;
import org.robolectric.android.controller.ActivityController;
import org.robolectric.annotation.Config;
import org.robolectric.shadows.ShadowDialog;
import org.robolectric.shadows.ShadowToast;
import org.robolectric.util.ReflectionHelpers;

import java.io.File;
import java.io.OutputStream;
import java.nio.charset.StandardCharsets;
import java.nio.file.Files;
import java.util.ArrayList;
import java.util.List;
import java.util.Map;
import java.util.Set;
import java.util.concurrent.CompletableFuture;
import java.util.concurrent.CountDownLatch;
import java.util.concurrent.TimeUnit;
import java.util.function.BooleanSupplier;

import static org.junit.Assert.*;

/** A PC's settings screen: the PC as its title, its stream values, display, connection and host. */
@RunWith(org.robolectric.RobolectricTestRunner.class)
@Config(sdk = 28, application = Application.class,
        shadows = com.limelight.PcViewLifecycleTest.NoNativeMoonBridge.class,
        instrumentedPackages = "com.limelight.nvstream.jni")
public class PcSettingsTest {
    private final Application app = RuntimeEnvironment.getApplication();

    private ActivityController<HostStreamSettings> open(String uuid, HostCapabilities caps) {
        if (caps != null) {
            HostCapabilityCache.save(app, uuid, caps);
        }
        Intent intent = new Intent(app, HostStreamSettings.class).putExtra("host_uuid", uuid).putExtra("host_name", "Den PC");
        return Robolectric.buildActivity(HostStreamSettings.class, intent).setup();
    }

    /**
     * An export tells the screen that it ended a moment after it saved its result. Without that message, which a test's
     * end would drop, the PC counts as exporting for the tests after it, and their taps open nothing.
     */
    @After
    public void exportsEnd() throws Exception {
        Set<String> running = ReflectionHelpers.getStaticField(HostFrontendExporter.class, "RUNNING_HOSTS");
        await("exports of " + running, running::isEmpty);
        ReflectionHelpers.<Map<String, ?>>getStaticField(HostFrontendExporter.class, "PENDING_RESULTS").clear();
    }

    /** Lets the UI run until {@code ready}, for work that other threads do. */
    private static void await(String what, BooleanSupplier ready) throws InterruptedException {
        long limit = System.nanoTime() + TimeUnit.SECONDS.toNanos(30);
        while (!ready.getAsBoolean()) {
            assertTrue("Still waiting for " + what, System.nanoTime() < limit);
            Thread.sleep(10);
            Shadows.shadowOf(Looper.getMainLooper()).idle();
        }
    }

    private static String latestMessage() {
        TextView text = ShadowDialog.getLatestDialog().findViewById(android.R.id.message);
        return text == null ? "" : text.getText().toString();
    }

    private static HostStreamSettings.SettingsFragment settings(HostStreamSettings screen) {
        return (HostStreamSettings.SettingsFragment) screen.getFragmentManager().findFragmentById(R.id.host_profile_settings);
    }

    private static List<String> groups(HostStreamSettings screen) {
        PreferenceScreen root = settings(screen).getPreferenceScreen();
        List<String> titles = new ArrayList<>();
        for (int i = 0; i < root.getPreferenceCount(); i++) {
            if (root.getPreference(i) instanceof PreferenceCategory) {
                titles.add(root.getPreference(i).getTitle().toString());
            }
        }
        return titles;
    }

    private static Preference row(HostStreamSettings screen, String key) {
        return settings(screen).findPreference(key);
    }

    private static String summary(Preference preference) {
        return preference.getSummary() == null ? "" : preference.getSummary().toString();
    }

    private static void click(Preference preference) {
        preference.getOnPreferenceClickListener().onPreferenceClick(preference);
        Shadows.shadowOf(Looper.getMainLooper()).idle();
    }

    private static ComputerDetails pc(String uuid, HostCapabilities caps, boolean online) {
        ComputerDetails computer = new ComputerDetails();
        computer.uuid = uuid;
        computer.name = "Den PC";
        computer.caps = caps;
        computer.state = online ? ComputerDetails.State.ONLINE : ComputerDetails.State.OFFLINE;
        computer.pairState = PairingManager.PairState.PAIRED;
        computer.activeAddress = online ? new ComputerDetails.AddressTuple("192.0.2.10", 47989) : null;
        computer.httpsPort = 47984;
        return computer;
    }

    @Test
    public void thePcNamesThePageAndItsHostIsTheSubtitle() {
        ActivityController<HostStreamSettings> controller = open("named-pc", TestHosts.rubylight());
        try {
            HostStreamSettings screen = controller.get();
            MaterialToolbar toolbar = screen.findViewById(R.id.host_profile_toolbar);
            assertEquals("Den PC", toolbar.getTitle().toString());
            assertEquals(TestHosts.rubylight().familyLabel(app), toolbar.getSubtitle().toString());
            // Debug only on request or while the PC sets its value, as in Settings (SettingsHideTest).
            assertEquals(List.of(app.getString(R.string.settings_section_video), app.getString(R.string.pc_settings_connection),
                    app.getString(R.string.pc_settings_display), app.getString(R.string.settings_section_audio),
                    app.getString(R.string.settings_section_controller), app.getString(R.string.pc_settings_host)), groups(screen));
        } finally {
            controller.pause().stop().destroy();
        }
    }

    @Test
    public void aHostWithoutDisplayControlsHasNoDisplayGroup() {
        ActivityController<HostStreamSettings> controller = open("sunshine-hub", TestHosts.fixture("sunshine-serverinfo.xml"));
        try {
            assertEquals(List.of(app.getString(R.string.settings_section_video), app.getString(R.string.pc_settings_connection),
                    app.getString(R.string.settings_section_audio), app.getString(R.string.settings_section_controller),
                    app.getString(R.string.pc_settings_host)), groups(controller.get()));
        } finally {
            controller.pause().stop().destroy();
        }
    }

    @Test
    public void streamValuesSayFromMainSettingsUntilThisPcSetsThem() {
        HostStreamProfile profile = new HostStreamProfile();
        profile.bitrate = 45500;
        profile.save(app, "own-bitrate-pc");
        // Where no screen has ARR the VRR row says that instead (VrrOfferedTest).
        com.limelight.binding.video.DisplayFrameRatePolicy.vrrOfferedOverride = true;
        ActivityController<HostStreamSettings> controller = open("own-bitrate-pc", TestHosts.rubylight());
        try {
            HostStreamSettings screen = controller.get();
            String fromMain = app.getString(R.string.settings_from_main);
            for (String key : new String[] {"resolution", "refresh", "codec", "hdr", "vrr"}) {
                assertTrue(key, summary(row(screen, key)).contains(fromMain));
            }
            assertFalse(summary(row(screen, "bitrate")).contains(fromMain));
        } finally {
            controller.pause().stop().destroy();
            com.limelight.binding.video.DisplayFrameRatePolicy.vrrOfferedOverride = null;
        }
    }

    @Test
    public void connectionTestWaitsForThePcAndSaysWhatItMeasures() {
        ActivityController<HostStreamSettings> controller = open("test-pc", TestHosts.rubylight());
        try {
            HostStreamSettings screen = controller.get();
            Preference test = row(screen, "connection_test");
            assertFalse(test.isEnabled());
            assertTrue(summary(test).endsWith(app.getString(R.string.pc_settings_needs_online)));

            screen.showComputer(pc("test-pc", TestHosts.rubylight(), true));
            test = row(screen, "connection_test");
            assertTrue(test.isEnabled());
            assertEquals(app.getString(R.string.pc_settings_test_speed), summary(test));

            screen.showComputer(pc("test-pc", TestHosts.fixture("sunshine-serverinfo.xml"), true));
            assertEquals(app.getString(R.string.pc_settings_test_delay), summary(row(screen, "connection_test")));
        } finally {
            controller.pause().stop().destroy();
        }
    }

    @Test
    public void connectionTestFollowsThePcWhileTheScreenIsInFront() {
        // The manager's copy when the screen opened did not know the PC answers; only the polls after it do.
        List<com.limelight.computers.ComputerManagerListener> listeners = new ArrayList<>();
        List<String> stops = new ArrayList<>();
        ActivityController<HostStreamSettings> controller = open("live-pc", TestHosts.rubylight());
        try {
            HostStreamSettings screen = controller.get();
            org.robolectric.util.ReflectionHelpers.setField(screen, "manager", polling(listeners, stops));
            controller.pause().resume();
            assertEquals("the screen polls while it is in front", 1, listeners.size());
            assertFalse(row(screen, "connection_test").isEnabled());

            listeners.get(0).notifyComputerUpdated(pc("live-pc", TestHosts.rubylight(), true));
            Shadows.shadowOf(Looper.getMainLooper()).idle();
            Preference test = row(screen, "connection_test");
            assertTrue(test.isEnabled());

            listeners.get(0).notifyComputerUpdated(pc("live-pc", TestHosts.rubylight(), true));
            listeners.get(0).notifyComputerUpdated(pc("other-pc", TestHosts.rubylight(), false));
            Shadows.shadowOf(Looper.getMainLooper()).idle();
            assertSame("an unchanged PC keeps the rows, and the focused one", test, row(screen, "connection_test"));
            assertTrue(test.isEnabled());

            listeners.get(0).notifyComputerUpdated(pc("live-pc", TestHosts.rubylight(), false));
            Shadows.shadowOf(Looper.getMainLooper()).idle();
            assertFalse(row(screen, "connection_test").isEnabled());

            controller.pause();
            assertEquals("the list behind polls again once this screen leaves", List.of("stop"), stops);
            controller.resume();
        } finally {
            controller.pause().stop().destroy();
        }
    }

    private static com.limelight.computers.ComputerManagerService.ComputerManagerBinder polling(
            List<com.limelight.computers.ComputerManagerListener> listeners, List<String> stops) {
        return new com.limelight.computers.ComputerManagerService().new ComputerManagerBinder() {
            @Override public boolean isPersistent() { return false; }
            @Override public void startPolling(com.limelight.computers.ComputerManagerListener listener) {
                listeners.add(listener);
            }
            @Override public void stopPolling() { stops.add("stop"); }
        };
    }

    @Test
    public void hostWebUiExplainsLoginThenOpensTheCurrentHostsConsole() {
        ActivityController<HostStreamSettings> controller = open("web-pc", TestHosts.rubylight());
        try {
            HostStreamSettings screen = controller.get();
            assertFalse("No address yet", row(screen, "web_ui").isEnabled());
            ComputerDetails computer = pc("web-pc", TestHosts.rubylight(), true);
            computer.activeAddress = new ComputerDetails.AddressTuple("2001:db8::1", 50000);
            computer.httpsPort = 49995;
            screen.showComputer(computer);
            Preference web = row(screen, "web_ui");
            assertEquals("https://[2001:db8::1]:50001/", summary(web));
            click(web);
            AlertDialog dialog = (AlertDialog) ShadowDialog.getLatestDialog();
            TextView message = dialog.findViewById(android.R.id.message);
            assertEquals(app.getString(R.string.host_administration_help, "https://[2001:db8::1]:50001/"),
                    message.getText().toString());
            assertTrue(message.isTextSelectable());
            assertNull(Shadows.shadowOf(screen).getNextStartedActivity());
            dialog.getButton(AlertDialog.BUTTON_POSITIVE).performClick();
            Shadows.shadowOf(Looper.getMainLooper()).idle();
            Intent browser = Shadows.shadowOf(screen).getNextStartedActivity();
            assertEquals(Intent.ACTION_VIEW, browser.getAction());
            assertEquals("https://[2001:db8::1]:50001/", browser.getDataString());
        } finally {
            controller.pause().stop().destroy();
        }
    }

    @Test
    public void gameStreamHasNoWebUiButExplainsItsEnd() {
        ActivityController<HostStreamSettings> controller = open("gfe-pc", TestHosts.fixture("gamestream-serverinfo.xml"));
        try {
            HostStreamSettings screen = controller.get();
            assertNull(row(screen, "web_ui"));
            assertNotNull(row(screen, "gamestream_eol"));
            assertEquals(app.getString(R.string.pc_settings_details_summary), summary(row(screen, "details")));
        } finally {
            controller.pause().stop().destroy();
        }
    }

    @Test
    public void anUnpairedPcHasNoFrontendExport() {
        ActivityController<HostStreamSettings> controller = open("unpaired-pc", TestHosts.rubylight());
        try {
            HostStreamSettings screen = controller.get();
            assertNotNull(row(screen, "frontend_export"));
            ComputerDetails computer = pc("unpaired-pc", TestHosts.rubylight(), true);
            computer.permission = ComputerDetails.PERMISSION_VIEW;
            screen.showComputer(computer);
            assertNull(row(screen, "frontend_export"));
            assertNull(row(screen, "frontend_favourites"));
            computer.permission = -1;
            computer.pairState = PairingManager.PairState.NOT_PAIRED;
            screen.showComputer(computer);
            assertNull(row(screen, "frontend_export"));
        } finally {
            controller.pause().stop().destroy();
        }
    }

    @Test
    public void aCachedPcCannotOfferAnExportAfterALiveDenial() {
        String uuid = "denied-pc";
        ActivityController<HostStreamSettings> controller = open(uuid, TestHosts.rubylight());
        try {
            HostStreamSettings screen = controller.get();
            Preference export = row(screen, "frontend_export");
            assertNotNull(export);
            ComputerDetails reply = pc(uuid, TestHosts.rubylight(), true);
            reply.permission = ComputerDetails.PERMISSION_VIEW;
            GamesOutside.hostAnswered(reply);
            android.app.Dialog before = ShadowDialog.getLatestDialog();
            click(export);
            assertSame(before, ShadowDialog.getLatestDialog());

            screen.showComputer(pc(uuid, TestHosts.rubylight(), false));
            assertNull(row(screen, "frontend_export"));
            assertNull(row(screen, "frontend_favourites"));
            reply.permission = -1;
            GamesOutside.hostAnswered(reply);
            screen.showComputer(reply);
            assertNotNull(row(screen, "frontend_export"));
            assertNotNull(row(screen, "frontend_favourites"));
        } finally {
            GamesOutside.forgetHost(uuid);
            controller.pause().stop().destroy();
        }
    }

    /** The row leads to what the PC has set itself. Without that it led to an empty page that spoke of synced profiles. */
    @Test
    public void whatThePcHasSetGetsARowOnlyWhenThereIsSomething() throws Exception {
        HostCapabilities caps = NativeApiFixtures.NATIVE_CAPS.withNativeCapabilities("{\"api_version\":1,"
                + "\"host\":{\"name\":\"Den PC\",\"version\":\"8.1.0\",\"unique_id\":\"hub-pc\"},\"features\":[\"hub.sync\"],"
                + "\"permissions\":{\"list\":true,\"view\":true,\"launch\":true,\"host_control\":false}}");
        ComputerDetails computer = pc("hub-pc", caps, true);
        assertTrue(HubSyncController.hasHubSync(computer));
        ActivityController<HostStreamSettings> controller = open("hub-pc", caps);
        try {
            HostStreamSettings screen = controller.get();
            screen.showComputer(computer);
            assertNull(row(screen, "set_on_pc"));

            HubProfileSheetTest.sync("hub-pc", HubProfileSheetTest.overrides(0, "max_bitrate"));
            screen.followComputer(pc("hub-pc", caps, true));
            Preference row = row(screen, "set_on_pc");
            assertEquals(app.getString(R.string.hub_sync_sheet_title), row.getTitle().toString());
            assertEquals(app.getString(R.string.hub_sync_sheet_summary), summary(row));
            click(row);
            com.limelight.ui.ActionSheet sheet = (com.limelight.ui.ActionSheet) ShadowDialog.getLatestDialog();
            assertTrue(sheet.isShowing());
            assertEquals("Den PC", sheet.subtitle().getText().toString());
            sheet.dismiss();

            HubProfileSheetTest.sync("hub-pc", HubProfileSheetTest.overrides());
            screen.followComputer(pc("hub-pc", caps, true));
            assertNull(row(screen, "set_on_pc"));
        } finally {
            controller.pause().stop().destroy();
            HubSyncController.forget(app, "hub-pc");
        }
    }

    @Test
    public void wakeHelpOffersToWakeAnOfflinePcThisDeviceKnows() {
        ActivityController<HostStreamSettings> controller = open("asleep-pc", TestHosts.rubylight());
        try {
            HostStreamSettings screen = controller.get();
            assertEquals(app.getString(R.string.pc_settings_wake_unknown), summary(row(screen, "wake")));
            ComputerDetails computer = pc("asleep-pc", TestHosts.rubylight(), false);
            computer.macAddress = "02:00:00:00:00:01";
            screen.showComputer(computer);
            Preference wake = row(screen, "wake");
            assertEquals(app.getString(R.string.pc_settings_wake_ready), summary(wake));
            click(wake);
            AlertDialog dialog = (AlertDialog) ShadowDialog.getLatestDialog();
            assertEquals(app.getString(R.string.pcview_menu_send_wol),
                    dialog.getButton(AlertDialog.BUTTON_POSITIVE).getText().toString());
            dialog.dismiss();
        } finally {
            controller.pause().stop().destroy();
        }
    }

    @Test
    public void wakeHelpHidesWakeButtonAndShowsDisabledWhenWolIsTurnedOff() {
        android.content.SharedPreferences main = android.preference.PreferenceManager.getDefaultSharedPreferences(app);
        main.edit().putBoolean(PreferenceConfiguration.WAKE_ON_LAN_PREF_STRING, false).commit();
        ActivityController<HostStreamSettings> controller = open("asleep-disabled-pc", TestHosts.rubylight());
        try {
            HostStreamSettings screen = controller.get();
            ComputerDetails computer = pc("asleep-disabled-pc", TestHosts.rubylight(), false);
            computer.macAddress = "02:00:00:00:00:01";
            screen.showComputer(computer);
            Preference wake = row(screen, "wake");
            assertEquals(app.getString(R.string.wol_disabled), summary(wake));
            click(wake);
            AlertDialog dialog = (AlertDialog) ShadowDialog.getLatestDialog();
            assertEquals(app.getString(android.R.string.ok),
                    dialog.getButton(AlertDialog.BUTTON_POSITIVE).getText().toString());
            dialog.dismiss();
        } finally {
            controller.pause().stop().destroy();
            main.edit().remove(PreferenceConfiguration.WAKE_ON_LAN_PREF_STRING).commit();
        }
    }

    @Test
    public void wakeHelpCountsTheMacsAnOfflinePcsWakeListed() throws Exception {
        ActivityController<HostStreamSettings> controller = open("asleep-pc", TestHosts.rubylight());
        try {
            HostStreamSettings screen = controller.get();
            new WakeTargets(app).store("asleep-pc", NativeApiFixtures.wake("02:e0:4c:68:00:01"));
            ComputerDetails computer = pc("asleep-pc", TestHosts.rubylight(), false);
            computer.macAddress = null;
            screen.showComputer(computer);
            assertEquals(app.getString(R.string.pc_settings_wake_ready), summary(row(screen, "wake")));
        } finally {
            controller.pause().stop().destroy();
        }
    }

    @Test
    public void pairedPcWithoutMacDoesNotTellUserToPairAgain() {
        ActivityController<HostStreamSettings> controller = open("paired-no-mac", TestHosts.rubylight());
        try {
            HostStreamSettings screen = controller.get();
            ComputerDetails paired = pc("paired-no-mac", TestHosts.rubylight(), false);
            paired.macAddress = null;
            screen.showComputer(paired);
            assertEquals(app.getString(R.string.pc_settings_wake_needs_mac), summary(row(screen, "wake")));
            assertNotEquals(app.getString(R.string.pc_settings_wake_unknown), summary(row(screen, "wake")));

            ComputerDetails unpaired = pc("paired-no-mac", TestHosts.rubylight(), false);
            unpaired.pairState = PairingManager.PairState.NOT_PAIRED;
            unpaired.macAddress = null;
            screen.showComputer(unpaired);
            assertEquals(app.getString(R.string.pc_settings_wake_unknown), summary(row(screen, "wake")));
        } finally {
            controller.pause().stop().destroy();
        }
    }

    @Test
    public void frontendExportKeepsItsFirstFolderAcrossRecreation() throws Exception {
        try (OutputStream out = CacheHelper.openCacheFileForOutput(app.getCacheDir(), "applist", "export-pc")) {
            out.write("<root status_code=\"200\"><App><AppTitle>Racing Game</AppTitle><ID>2</ID></App></root>"
                    .getBytes(StandardCharsets.UTF_8));
        }
        ActivityController<HostStreamSettings> controller = open("export-pc", TestHosts.rubylight());
        try {
            click(row(controller.get(), "frontend_export"));
            AlertDialog launchers = (AlertDialog) ShadowDialog.getLatestDialog();
            launchers.getListView().performItemClick(null, FrontendLauncher.ES_DE.ordinal(), 0);
            ((AlertDialog) ShadowDialog.getLatestDialog()).getButton(AlertDialog.BUTTON_POSITIVE).performClick();
            Shadows.shadowOf(Looper.getMainLooper()).idle();
            Intent picker = Shadows.shadowOf(controller.get()).getNextStartedActivityForResult().intent;
            assertEquals(Intent.ACTION_OPEN_DOCUMENT_TREE, picker.getAction());
            assertTrue((picker.getFlags() & Intent.FLAG_GRANT_PERSISTABLE_URI_PERMISSION) != 0);
            Shadows.shadowOf(controller.get()).receiveResult(picker, android.app.Activity.RESULT_OK,
                    new Intent().setData(Uri.parse("content://documents/tree/roms")));
            Shadows.shadowOf(Looper.getMainLooper()).idle();

            controller.recreate();
            // The ES-DE folder arrives in the new activity, which still knows the ROMs folder.
            controller.get().onActivityResult(2, android.app.Activity.RESULT_CANCELED, null);
            Shadows.shadowOf(Looper.getMainLooper()).idle();
            assertEquals(app.getString(R.string.frontend_export_working), ShadowToast.getTextOfLatestToast());
        } finally {
            controller.pause().stop().destroy();
        }
    }

    @Test
    public void firstUseExplainsTheInactiveFilterAndWaitsForConsent() throws Exception {
        java.io.File stars = new java.io.File(app.getFilesDir(), "console/console_favourites.json");
        ActivityController<HostStreamSettings> controller = open("first-pc", TestHosts.rubylight());
        try {
            Preference toggle = row(controller.get(), "frontend_favourites");
            assertFalse(toggle.getOnPreferenceChangeListener().onPreferenceChange(toggle, true));
            assertFalse(FrontendExportStore.onlyFavourites(app, "first-pc"));
            assertFalse(stars.exists());
            AlertDialog prompt = (AlertDialog) ShadowDialog.getLatestDialog();
            TextView message = prompt.findViewById(android.R.id.message);
            assertEquals(app.getString(R.string.frontend_favourites_first), message.getText().toString());
            prompt.getButton(AlertDialog.BUTTON_POSITIVE).performClick();
            Shadows.shadowOf(Looper.getMainLooper()).idle();
            assertTrue(FrontendExportStore.onlyFavourites(app, "first-pc"));
            assertEquals("[]", java.nio.file.Files.readString(stars.toPath()));
        } finally {
            controller.pause().stop().destroy();
        }
    }

    @Test
    public void onlyFavouritesIsASwitchOfThePcAndAsksForAStarFirst() throws Exception {
        try (OutputStream out = CacheHelper.openCacheFileForOutput(app.getCacheDir(), "applist", "star-pc")) {
            out.write("<root status_code=\"200\"><App><AppTitle>Game</AppTitle><ID>2</ID></App></root>"
                    .getBytes(StandardCharsets.UTF_8));
        }
        java.io.File stars = new java.io.File(app.getFilesDir(), "console/console_favourites.json");
        java.nio.file.Files.createDirectories(stars.getParentFile().toPath());
        java.nio.file.Files.write(stars.toPath(), "[]".getBytes(StandardCharsets.UTF_8));
        ActivityController<HostStreamSettings> controller = open("star-pc", TestHosts.rubylight());
        try {
            HostStreamSettings screen = controller.get();
            assertFalse(((android.preference.TwoStatePreference) row(screen, "frontend_favourites")).isChecked());
            row(screen, "frontend_favourites").getOnPreferenceChangeListener().onPreferenceChange(row(screen, "frontend_favourites"), true);
            assertTrue(FrontendExportStore.onlyFavourites(app, "star-pc"));
            click(row(screen, "frontend_export"));
            ((AlertDialog) ShadowDialog.getLatestDialog()).getListView()
                    .performItemClick(null, FrontendLauncher.DAIJISHO.ordinal(), 0);
            assertEquals(app.getString(R.string.frontend_export_no_favourites), ShadowToast.getTextOfLatestToast());
        } finally {
            controller.pause().stop().destroy();
        }
    }

    @Test
    public void savedBeaconExportOffersSetupWithoutPickingFoldersAgain() throws Exception {
        try (OutputStream out = CacheHelper.openCacheFileForOutput(app.getCacheDir(), "applist", "beacon-pc")) {
            out.write("<root status_code=\"200\"><App><AppTitle>Game</AppTitle><ID>2</ID></App></root>"
                    .getBytes(StandardCharsets.UTF_8));
        }
        new FrontendExportStore(app, "beacon-pc", FrontendLauncher.BEACON)
                .save(Uri.parse("content://documents/tree/roms"), null);
        ActivityController<HostStreamSettings> controller = open("beacon-pc", TestHosts.rubylight());
        try {
            HostStreamSettings screen = controller.get();
            click(row(screen, "frontend_export"));
            AlertDialog launchers = (AlertDialog) ShadowDialog.getLatestDialog();
            assertEquals("Beacon", launchers.getListView().getAdapter().getItem(0));
            launchers.getListView().performItemClick(null, FrontendLauncher.BEACON.ordinal(), 0);
            AlertDialog actions = (AlertDialog) ShadowDialog.getLatestDialog();
            assertEquals(app.getString(R.string.frontend_export_update), actions.getListView().getAdapter().getItem(0));
            actions.getListView().performItemClick(null, 2, 0);
            AlertDialog setup = (AlertDialog) ShadowDialog.getLatestDialog();
            String command = FrontendLauncher.BEACON.command(screen.getPackageName());
            assertTrue(((TextView) setup.findViewById(android.R.id.message)).getText().toString().contains(command));
            setup.getButton(AlertDialog.BUTTON_NEUTRAL).performClick();
            Shadows.shadowOf(Looper.getMainLooper()).idle();
            android.content.ClipboardManager clipboard = app.getSystemService(android.content.ClipboardManager.class);
            assertEquals(command, clipboard.getPrimaryClip().getItemAt(0).getText().toString());
            assertNull(Shadows.shadowOf(screen).getNextStartedActivityForResult());
        } finally {
            controller.pause().stop().destroy();
        }
    }

    @Test
    public void aSyncedExportSaysSoAndCanBeStopped() throws Exception {
        new FrontendExportStore(app, "sync-pc", FrontendLauncher.BEACON)
                .save(Uri.parse("content://documents/tree/roms"), null);
        ActivityController<HostStreamSettings> controller = open("sync-pc", TestHosts.rubylight());
        try {
            HostStreamSettings screen = controller.get();
            assertEquals(app.getString(R.string.frontend_sync_summary, "Beacon"),
                    row(screen, "frontend_export").getSummary().toString());
            click(row(screen, "frontend_export"));
            ((AlertDialog) ShadowDialog.getLatestDialog()).getListView()
                    .performItemClick(null, FrontendLauncher.BEACON.ordinal(), 0);
            AlertDialog actions = (AlertDialog) ShadowDialog.getLatestDialog();
            assertEquals(app.getString(R.string.frontend_sync_stop), actions.getListView().getAdapter().getItem(3));
            actions.getListView().performItemClick(null, 3, 0);
            Shadows.shadowOf(Looper.getMainLooper()).idle();

            assertNull(new FrontendExportStore(app, "sync-pc", FrontendLauncher.BEACON).romsTree());
            assertEquals(app.getString(R.string.pc_settings_export_summary),
                    row(screen, "frontend_export").getSummary().toString());
        } finally {
            controller.pause().stop().destroy();
        }
    }

    private Uri registerRomsFolder(File root) {
        return registerRomsFolder(root, new TestDocuments());
    }

    private Uri registerRomsFolder(File root, TestDocuments provider) {
        new File(root, "roms").mkdirs();
        provider.root = root;
        android.content.pm.ProviderInfo info = new android.content.pm.ProviderInfo();
        info.authority = "com.limelight.test.grants";
        info.exported = true;
        info.grantUriPermissions = true;
        info.readPermission = "android.permission.MANAGE_DOCUMENTS";
        info.writePermission = "android.permission.MANAGE_DOCUMENTS";
        provider.attachInfo(app, info);
        org.robolectric.shadows.ShadowContentResolver.registerProviderInternal(info.authority, provider);
        return android.provider.DocumentsContract.buildTreeDocumentUri(info.authority, "roms");
    }

    private File launcherGames(String host) throws Exception {
        try (OutputStream out = CacheHelper.openCacheFileForOutput(app.getCacheDir(), "applist", host)) {
            out.write(("<root status_code=\"200\">"
                    + "<App><AppTitle>Game</AppTitle><ID>1</ID><UUID>game</UUID></App>"
                    + "<App><AppTitle>Racing</AppTitle><ID>2</ID><UUID>racing</UUID></App></root>")
                    .getBytes(StandardCharsets.UTF_8));
        }
        File stars = new File(app.getFilesDir(), "console/console_favourites.json");
        Files.createDirectories(stars.getParentFile().toPath());
        return stars;
    }

    private void awaitFilteredExport(HostStreamSettings screen, FrontendExportStore store) throws Exception {
        FrontendExporter exporter = new FrontendExporter(app, screen.computer);
        String expected = FrontendSync.fingerprint(screen.computer.name, exporter.selection().apps, exporter::artKey);
        await("the filtered export", () -> store.failed() || expected.equals(store.fingerprint()));
        assertFalse(store.failed());
        assertEquals(expected, store.fingerprint());
    }

    @Test
    @Config(sdk = 25)
    public void enablingAnEmptyFilterChecksThisPcAndWaitsForConsent() throws Exception {
        String id = "filter-pc";
        File stars = launcherGames(id);
        String other = "{\"host\":\"other\",\"install_id\":\"game\",\"app_id\":1,\"title\":\"Game\"}";
        File root = new File(app.getCacheDir(), "filter");
        Uri roms = registerRomsFolder(root);
        app.getContentResolver().takePersistableUriPermission(roms,
                Intent.FLAG_GRANT_READ_URI_PERMISSION | Intent.FLAG_GRANT_WRITE_URI_PERMISSION);
        FrontendExportStore store = new FrontendExportStore(app, id, FrontendLauncher.BEACON);
        ActivityController<HostStreamSettings> controller = open(id, TestHosts.rubylight());
        try {
            HostStreamSettings screen = controller.get();
            FrontendExporter exporter = new FrontendExporter(app, screen.computer);
            assertEquals(2, exporter.export(exporter.loadApps(), roms, null));
            store.save(roms, null);
            File dir = new File(root, "roms/butterpollo");
            String sibling = FrontendEntry.serializeExport("other", "PC", "game", "Game", 1);
            Files.writeString(new File(dir, "Other.art").toPath(), sibling);
            MaterialSwitchPreference toggle = (MaterialSwitchPreference) row(screen, "frontend_favourites");
            Files.writeString(stars.toPath(), "[" + other + ",{}]");
            toggle.onClick();
            assertFalse(toggle.isChecked());
            assertEquals(app.getString(R.string.frontend_favourites_unreadable), ShadowToast.getTextOfLatestToast());

            for (String snapshot : new String[] {"[" + other + "]", "[]"}) {
                Files.writeString(stars.toPath(), snapshot);
                toggle.onClick();
                AlertDialog prompt = (AlertDialog) ShadowDialog.getLatestDialog();
                assertEquals(app.getString(R.string.frontend_favourites_first),
                        ((TextView) prompt.findViewById(android.R.id.message)).getText().toString());
                prompt.getButton(AlertDialog.BUTTON_NEGATIVE).performClick();
                Shadows.shadowOf(Looper.getMainLooper()).idle();
                assertFalse(toggle.isChecked());
                assertFalse(FrontendExportStore.onlyFavourites(app, id));
                assertEquals(snapshot, Files.readString(stars.toPath()));
                assertTrue(new File(dir, "Game.art").isFile());
                assertTrue(new File(dir, "Racing.art").isFile());
            }

            toggle.onClick();
            ((AlertDialog) ShadowDialog.getLatestDialog()).getButton(AlertDialog.BUTTON_POSITIVE).performClick();
            Shadows.shadowOf(Looper.getMainLooper()).idle();
            assertTrue(toggle.isChecked());
            assertTrue(FrontendExportStore.onlyFavourites(app, id));
            assertFalse(FrontendExportStore.onlyFavourites(app, "other"));
            awaitFilteredExport(screen, store);
            assertArrayEquals(new String[] {"Other.art"}, dir.list());
            assertEquals(sibling, Files.readString(new File(dir, "Other.art").toPath()));
        } finally {
            controller.pause().stop().destroy();
            com.limelight.nativeapi.ConsoleRepository.closeForTests(app.getFilesDir());
        }
    }

    @Test
    @Config(sdk = 25)
    public void aFilterChangeDuringTheFirstExportCatchesUpWithoutAnotherPcEvent() throws Exception {
        String id = "busy-pc";
        File stars = launcherGames(id);
        // The starred game has a new numeric ID and title. Another game reused its old ID.
        Files.writeString(stars.toPath(),
                "[{\"host\":\"busy-pc\",\"install_id\":\"racing\",\"app_id\":1,\"title\":\"Old name\"}]");
        CountDownLatch writing = new CountDownLatch(1);
        CompletableFuture<Void> resume = new CompletableFuture<>();
        File root = new File(app.getCacheDir(), "slow");
        Uri roms = registerRomsFolder(root, new TestDocuments() {
            @Override
            public android.os.ParcelFileDescriptor openDocument(String document, String mode,
                    android.os.CancellationSignal signal) throws java.io.FileNotFoundException {
                if (mode.contains("w") && document.endsWith(".art")) {
                    writing.countDown();
                    resume.join();
                }
                return super.openDocument(document, mode, signal);
            }
        });
        FrontendExportStore store = new FrontendExportStore(app, id, FrontendLauncher.BEACON);
        ActivityController<HostStreamSettings> controller = open(id, TestHosts.rubylight());
        try {
            HostStreamSettings screen = controller.get();
            click(row(screen, "frontend_export"));
            ((AlertDialog) ShadowDialog.getLatestDialog()).getListView()
                    .performItemClick(null, FrontendLauncher.BEACON.ordinal(), 0);
            ((AlertDialog) ShadowDialog.getLatestDialog()).getButton(AlertDialog.BUTTON_POSITIVE).performClick();
            Shadows.shadowOf(Looper.getMainLooper()).idle();
            Intent picker = Shadows.shadowOf(screen).getNextStartedActivityForResult().intent;
            Shadows.shadowOf(screen).receiveResult(picker, android.app.Activity.RESULT_OK,
                    new Intent().setData(roms).addFlags(Intent.FLAG_GRANT_READ_URI_PERMISSION
                            | Intent.FLAG_GRANT_WRITE_URI_PERMISSION));
            Shadows.shadowOf(Looper.getMainLooper()).idle();
            assertTrue(writing.await(30, TimeUnit.SECONDS));
            assertNull(store.romsTree());
            android.app.Dialog last = ShadowDialog.getLatestDialog();
            ShadowToast.reset();
            click(row(screen, "frontend_export"));
            assertEquals("a tap meanwhile gets an answer", app.getString(R.string.frontend_export_working),
                    ShadowToast.getTextOfLatestToast());
            assertSame(last, ShadowDialog.getLatestDialog());
            ((MaterialSwitchPreference) row(screen, "frontend_favourites")).onClick();
            assertTrue(FrontendExportStore.onlyFavourites(app, id));
            resume.complete(null);
            awaitFilteredExport(screen, store);
            assertArrayEquals(new String[] {"Racing.art"}, new File(root, "roms/butterpollo").list());
        } finally {
            resume.complete(null);
            controller.pause().stop().destroy();
            com.limelight.nativeapi.ConsoleRepository.closeForTests(app.getFilesDir());
        }
    }

    @Test
    @Config(sdk = 25)
    public void regrantAfterLastUnstarCanClearAnExistingExport() throws Exception {
        regrantEmptyExport(false);
    }

    @Test
    @Config(sdk = 25)
    public void regrantAfterHidingTheLastGameCanClearAnExistingExport() throws Exception {
        regrantEmptyExport(true);
    }

    private void regrantEmptyExport(boolean hide) throws Exception {
        java.io.File root = java.nio.file.Files.createTempDirectory("regrant").toFile();
        Uri roms = registerRomsFolder(root);
        int flags = Intent.FLAG_GRANT_READ_URI_PERMISSION | Intent.FLAG_GRANT_WRITE_URI_PERMISSION;
        app.getContentResolver().takePersistableUriPermission(roms, flags);
        String id = "recover-pc";
        try (OutputStream out = CacheHelper.openCacheFileForOutput(app.getCacheDir(), "applist", id)) {
            out.write("<root status_code=\"200\"><App><AppTitle>Game</AppTitle><ID>2</ID></App></root>"
                    .getBytes(StandardCharsets.UTF_8));
        }
        ComputerDetails pc = pc(id, TestHosts.rubylight(), true);
        com.limelight.nativeapi.ConsoleRepository stars = new com.limelight.nativeapi.ConsoleRepository(
                app.getFilesDir(), null, null, null, System::currentTimeMillis, null);
        stars.setFavourite(id, "PC", "", 2, "Game", true);
        FrontendExportStore.setOnlyFavourites(app, id, true);
        FrontendExportStore store = new FrontendExportStore(app, id, FrontendLauncher.BEACON);
        com.limelight.utils.FrontendExporter exporter = new com.limelight.utils.FrontendExporter(app, pc);
        exporter.export(exporter.loadApps(), roms, null);
        store.save(roms, null);
        java.io.File tile = new java.io.File(root, "roms/butterpollo/Game.art");
        assertTrue(tile.isFile());
        app.getContentResolver().releasePersistableUriPermission(roms, flags);
        if (hide) new com.limelight.nativeapi.HiddenStore.Preferences(app).set(id, 2, "", true);
        stars.setFavourite(id, "PC", "", 2, "Game", false);
        com.limelight.utils.FrontendSync.favouritesChanged(app, pc);
        await("the sync to lose its folder", store::failed);
        assertTrue(tile.isFile());
        ActivityController<HostStreamSettings> controller = open(id, TestHosts.rubylight());
        try {
            HostStreamSettings screen = controller.get();
            click(row(screen, "frontend_export"));
            ((AlertDialog) ShadowDialog.getLatestDialog()).getListView()
                    .performItemClick(null, FrontendLauncher.BEACON.ordinal(), 0);
            ((AlertDialog) ShadowDialog.getLatestDialog()).getButton(AlertDialog.BUTTON_POSITIVE).performClick();
            Shadows.shadowOf(Looper.getMainLooper()).idle();
            ((AlertDialog) ShadowDialog.getLatestDialog()).getButton(AlertDialog.BUTTON_POSITIVE).performClick();
            Shadows.shadowOf(Looper.getMainLooper()).idle();
            Intent picker = Shadows.shadowOf(screen).getNextStartedActivityForResult().intent;
            Shadows.shadowOf(screen).receiveResult(picker, android.app.Activity.RESULT_OK,
                    new Intent().setData(roms).addFlags(flags));
            Shadows.shadowOf(Looper.getMainLooper()).idle();
            assertTrue(tile.isFile());
            AlertDialog clear = (AlertDialog) ShadowDialog.getLatestDialog();
            assertEquals(app.getString(R.string.frontend_favourites_clear),
                    ((TextView) clear.findViewById(android.R.id.message)).getText().toString());
            clear.getButton(AlertDialog.BUTTON_POSITIVE).performClick();
            await("the cleared export", () -> !store.failed());
            assertFalse(tile.exists());
        } finally {
            controller.pause().stop().destroy();
            com.limelight.nativeapi.ConsoleRepository.closeForTests(app.getFilesDir());
        }
    }

    @Test
    @Config(sdk = 25) // The test folder provider answers the pre-O query format only.
    public void anExportWithoutLastingAccessSaysItCannotSync() throws Exception {
        java.io.File root = java.nio.file.Files.createTempDirectory("export").toFile();
        Uri roms = registerRomsFolder(root);
        try (OutputStream out = CacheHelper.openCacheFileForOutput(app.getCacheDir(), "applist", "grant-pc")) {
            out.write("<root status_code=\"200\"><App><AppTitle>Game</AppTitle><ID>2</ID></App></root>"
                    .getBytes(StandardCharsets.UTF_8));
        }
        // The provider granted only that visit: no persisted permission for the folder.
        FrontendExportStore store = new FrontendExportStore(app, "grant-pc", FrontendLauncher.BEACON);
        store.save(roms, null);
        ActivityController<HostStreamSettings> controller = open("grant-pc", TestHosts.rubylight());
        try {
            HostStreamSettings screen = controller.get();
            click(row(screen, "frontend_export"));
            ((AlertDialog) ShadowDialog.getLatestDialog()).getListView()
                    .performItemClick(null, FrontendLauncher.BEACON.ordinal(), 0);
            ((AlertDialog) ShadowDialog.getLatestDialog()).getListView().performItemClick(null, 0, 0);
            String unavailable = app.getString(R.string.frontend_sync_unavailable, app.getString(R.string.app_name));
            await("the export's result", () -> latestMessage().contains(unavailable));
            String message = latestMessage();
            assertFalse(message.contains(app.getString(R.string.frontend_sync_note, app.getString(R.string.app_name))));
            assertTrue(new java.io.File(root, "roms/butterpollo/Game.art").isFile());
            assertTrue(store.failed());
            assertEquals(app.getString(R.string.frontend_sync_failed_summary, "Beacon"),
                    row(screen, "frontend_export").getSummary().toString());
        } finally {
            controller.pause().stop().destroy();
        }
    }

    @Test
    public void aLostExportFolderIsShownOnThePcAndOffersANewOne() throws Exception {
        new FrontendExportStore(app, "lost-pc", FrontendLauncher.ES_DE)
                .save(Uri.parse("content://documents/tree/roms"), null);
        app.getSharedPreferences("frontend_exports", android.content.Context.MODE_PRIVATE).edit()
                .putBoolean("lost-pc:ES_DE:failed", true).commit();
        ActivityController<HostStreamSettings> controller = open("lost-pc", TestHosts.rubylight());
        try {
            HostStreamSettings screen = controller.get();
            assertEquals(app.getString(R.string.frontend_sync_failed_summary, "ES-DE"),
                    row(screen, "frontend_export").getSummary().toString());
            click(row(screen, "frontend_export"));
            ((AlertDialog) ShadowDialog.getLatestDialog()).getListView()
                    .performItemClick(null, FrontendLauncher.ES_DE.ordinal(), 0);
            AlertDialog lost = (AlertDialog) ShadowDialog.getLatestDialog();
            assertEquals(app.getString(R.string.frontend_sync_failed_message),
                    ((TextView) lost.findViewById(android.R.id.message)).getText().toString());
            assertEquals(app.getString(R.string.frontend_export_pick),
                    lost.getButton(AlertDialog.BUTTON_POSITIVE).getText().toString());
        } finally {
            controller.pause().stop().destroy();
        }
    }

    private static com.limelight.computers.ComputerManagerService.ComputerManagerBinder manager(
            List<String> renamed, List<ComputerDetails> removed) {
        return new com.limelight.computers.ComputerManagerService().new ComputerManagerBinder() {
            @Override public boolean isPersistent() { return false; }
            @Override public void startPolling(com.limelight.computers.ComputerManagerListener listener) { }
            @Override public void stopPolling() { }
            @Override public void renameComputer(String uuid, String alias) { renamed.add(uuid + "=" + alias); }
            @Override public void removeComputer(ComputerDetails computer) { removed.add(computer); }
            @Override public void invalidateStateForComputer(String uuid) { }
            @Override public String getUniqueId() { return null; }
            @Override public void waitForPollingStopped() { }
        };
    }

    @Test
    public void theNameGivenWithRenameIsThePageTitle() {
        com.limelight.computers.HostNames.set(app, "renamed-pc", "Study");
        ActivityController<HostStreamSettings> controller = open("renamed-pc", TestHosts.rubylight());
        try {
            HostStreamSettings screen = controller.get();
            MaterialToolbar toolbar = screen.findViewById(R.id.host_profile_toolbar);
            assertEquals("Study", toolbar.getTitle().toString());
            // The manager's copy has the PC's own name; the alias still wins.
            screen.showComputer(pc("renamed-pc", TestHosts.rubylight(), true));
            assertEquals("Study", toolbar.getTitle().toString());
        } finally {
            controller.pause().stop().destroy();
        }
    }

    @Test
    public void renameFromThePageStoresTheNameAndRetitlesIt() {
        List<String> renamed = new ArrayList<>();
        ActivityController<HostStreamSettings> controller = open("rename-pc", TestHosts.rubylight());
        try {
            HostStreamSettings screen = controller.get();
            org.robolectric.util.ReflectionHelpers.setField(screen, "manager", manager(renamed, new ArrayList<>()));
            click(row(screen, "rename"));
            AlertDialog dialog = (AlertDialog) ShadowDialog.getLatestDialog();
            android.widget.EditText name = dialog.findViewById(R.id.rename_name);
            assertEquals("Den PC", name.getText().toString());
            name.setText("Attic");
            dialog.getButton(AlertDialog.BUTTON_POSITIVE).performClick();
            Shadows.shadowOf(Looper.getMainLooper()).idle();
            assertEquals(List.of("rename-pc=Attic"), renamed);
            MaterialToolbar toolbar = screen.findViewById(R.id.host_profile_toolbar);
            assertEquals("Attic", toolbar.getTitle().toString());
        } finally {
            controller.pause().stop().destroy();
        }
    }

    @Test
    public void removeFromThePageAsksThenRemovesAndLeaves() {
        List<ComputerDetails> removed = new ArrayList<>();
        ActivityController<HostStreamSettings> controller = open("remove-pc", TestHosts.rubylight());
        try {
            HostStreamSettings screen = controller.get();
            org.robolectric.util.ReflectionHelpers.setField(screen, "manager", manager(new ArrayList<>(), removed));
            click(row(screen, "remove"));
            assertTrue("it asks first", removed.isEmpty());
            AlertDialog dialog = (AlertDialog) ShadowDialog.getLatestDialog();
            dialog.getButton(AlertDialog.BUTTON_POSITIVE).performClick();
            Shadows.shadowOf(Looper.getMainLooper()).idle();
            assertEquals(1, removed.size());
            assertEquals("remove-pc", removed.get(0).uuid);
            assertTrue(screen.isFinishing());
        } finally {
            controller.pause().stop().destroy();
        }
    }

    @Test
    public void unpairIsOfferedForAPairedPcThatAnswers() {
        ActivityController<HostStreamSettings> controller = open("unpair-pc", TestHosts.rubylight());
        try {
            HostStreamSettings screen = controller.get();
            assertNull("nothing is known about the PC yet", row(screen, "unpair"));
            screen.showComputer(pc("unpair-pc", TestHosts.rubylight(), false));
            assertNull("an offline PC cannot be asked to forget this device", row(screen, "unpair"));
            screen.showComputer(pc("unpair-pc", TestHosts.rubylight(), true));
            assertNotNull(row(screen, "unpair"));
            ComputerDetails unpaired = pc("unpair-pc", TestHosts.rubylight(), true);
            unpaired.pairState = PairingManager.PairState.NOT_PAIRED;
            screen.showComputer(unpaired);
            assertNull(row(screen, "unpair"));
            assertNotNull("Rename and Remove stay", row(screen, "rename"));
            assertNotNull(row(screen, "remove"));
        } finally {
            controller.pause().stop().destroy();
        }
    }
}

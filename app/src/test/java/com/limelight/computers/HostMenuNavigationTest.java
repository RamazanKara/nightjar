/** PC options across phone, handheld and TV, including keyboard focus and the selected host on Back. */
package com.limelight.computers;

import static com.limelight.computers.HostMenuFixture.button;
import static com.limelight.computers.HostMenuFixture.open;
import static org.junit.Assert.assertEquals;
import static org.junit.Assert.assertFalse;
import static org.junit.Assert.assertNotNull;
import static org.junit.Assert.assertNull;
import static org.junit.Assert.assertSame;
import static org.junit.Assert.assertTrue;
import static org.robolectric.Shadows.shadowOf;

import android.app.Application;
import android.app.Dialog;
import android.content.pm.PackageManager;
import android.os.Looper;
import android.util.DisplayMetrics;
import android.view.KeyEvent;
import android.view.View;
import android.view.ViewGroup;
import android.widget.TextView;

import androidx.appcompat.app.AlertDialog;

import com.google.android.material.button.MaterialButton;
import com.limelight.R;
import com.limelight.grid.PcGridAdapter;
import com.limelight.nativeapi.HostEndpoint;
import com.limelight.nativeapi.KnownCapabilities;
import com.limelight.nativeapi.NativeApiClient;
import com.limelight.nativeapi.NativeApiFixtures;
import com.limelight.nvstream.http.ComputerDetails;
import com.limelight.ui.ActionSheet;
import com.limelight.ui.AppThemeTest;
import com.limelight.ui.ScreenShots;

import org.junit.After;
import org.junit.Test;
import org.junit.runner.RunWith;
import org.robolectric.Robolectric;
import org.robolectric.RobolectricTestRunner;
import org.robolectric.RuntimeEnvironment;
import org.robolectric.annotation.Config;
import org.robolectric.annotation.GraphicsMode;
import org.robolectric.shadows.ShadowDialog;

import java.io.File;
import java.io.IOException;
import java.util.ArrayList;
import java.util.List;
import java.util.concurrent.TimeUnit;

@RunWith(RobolectricTestRunner.class)
@Config(sdk = 34, application = Application.class, qualifiers = "w393dp-h852dp-port-notnight-mdpi")
@GraphicsMode(GraphicsMode.Mode.NATIVE)
public class HostMenuNavigationTest {
    private final List<Integer> chosen = new ArrayList<>();

    @After public void clear() {
        KnownCapabilities.clear();
        RuntimeEnvironment.setFontScale(1f);
    }

    private ActionSheet show(AppThemeTest.Screen screen, boolean powerAllowed) throws Exception {
        return show(screen, powerAllowed, null);
    }

    private ActionSheet show(AppThemeTest.Screen screen, boolean powerAllowed, String usb) throws Exception {
        ComputerDetails pc = NativeApiFixtures.nativeHost("desk", "Studio PC", true);
        String envelope = NativeApiFixtures.ok("{\"api_version\":1,\"host\":{\"version\":\"3.6.0\","
                + "\"name\":\"PC\",\"unique_id\":\"U\"},\"features\":[\"power.hibernate\",\"power.restart\","
                + "\"power.shutdown\",\"session.mic_only\",\"pairing.approve\"],\"permissions\":{\"list\":true,"
                + "\"view\":true,\"launch\":true,\"pairing_approve\":true,\"host_control\":false,"
                + "\"restart_shutdown\":" + powerAllowed + ",\"sleep\":" + powerAllowed + "}"
                + (usb == null ? "" : ",\"usb\":{\"version\":2,\"state\":\"" + usb + "\"}") + "}");
        new NativeApiClient((host, op, argument) -> envelope,
                new HostEndpoint(pc.uuid, "127.0.0.1", 47989, 47984, "pem", "unique", new byte[1], new byte[1]))
                .capabilities();
        ActionSheet sheet = HostMenu.build(screen, pc, PcGridAdapter.RowState.READY, null, chosen::add,
                menu -> menu.addAction(R.drawable.ic_glass_pcs, screen.getString(R.string.console_filter_only_pc)));
        sheet.show();
        settle();
        return sheet;
    }

    private static void settle() {
        shadowOf(Looper.getMainLooper()).idleFor(400, TimeUnit.MILLISECONDS);
    }

    private static void capture(AppThemeTest.Screen screen, Dialog sheet, String name) throws IOException {
        if (System.getenv("NIGHTJAR_PREVIEW_OUTPUT") == null) return;
        DisplayMetrics display = screen.getResources().getDisplayMetrics();
        ScreenShots.capture(screen, sheet, display.widthPixels, display.heightPixels,
                new File(ScreenShots.directory("host-menu"), name + ".png"));
    }

    private static void press(ActionSheet sheet, int key) {
        assertTrue(sheet.dispatchKeyEvent(new KeyEvent(KeyEvent.ACTION_DOWN, key)));
        assertTrue(sheet.dispatchKeyEvent(new KeyEvent(KeyEvent.ACTION_UP, key)));
        settle();
    }

    private static int top(View row) {
        int[] point = new int[2];
        row.getLocationInWindow(point);
        return point[1];
    }

    private static boolean containsText(View view, String expected) {
        if (view instanceof TextView) {
            CharSequence text = ((TextView) view).getText();
            if (text != null && text.toString().contains(expected)) return true;
        }
        if (view instanceof ViewGroup) {
            ViewGroup group = (ViewGroup) view;
            for (int i = 0; i < group.getChildCount(); i++) {
                if (containsText(group.getChildAt(i), expected)) return true;
            }
        }
        return false;
    }

    /** Whether the menu has the row "USB devices" with this second line; 0 for none. */
    private static boolean usbRow(ActionSheet sheet, AppThemeTest.Screen screen, int note) {
        String words = screen.getString(R.string.stream_usb_devices);
        return containsText(sheet.findViewById(android.R.id.content), note == 0 ? words : words + "\n" + screen.getString(note));
    }

    @Test public void pagesKeepTheSameComputerAndReturnToTheOriginalActions() throws Exception {
        try (var controller = Robolectric.buildActivity(AppThemeTest.Screen.class).setup().visible()) {
            AppThemeTest.Screen screen = controller.get();
            ActionSheet sheet = show(screen, false);
            MaterialButton filter = button(sheet, R.string.console_filter_only_pc);
            assertNotNull(filter);
            assertNull(button(sheet, R.string.host_menu_hibernate));
            assertNull(button(sheet, R.string.pcview_menu_delete_pc));
            capture(screen, sheet, "phone-day");
            open(sheet, R.string.files_menu);
            capture(screen, sheet, "files-day");
            assertNotNull(button(sheet, R.string.files_transfers));
            assertNotNull(button(sheet, R.string.folders_title));
            sheet.findViewById(R.id.action_sheet_back).performClick();
            assertSame(filter, button(sheet, R.string.console_filter_only_pc));
            open(sheet, R.string.host_menu_manage);
            capture(screen, sheet, "manage-day");
            assertNotNull(button(sheet, R.string.pcview_menu_unpair_pc));
            sheet.getOnBackPressedDispatcher().onBackPressed();
            assertSame(filter, button(sheet, R.string.console_filter_only_pc));
            MaterialButton power = button(sheet, R.string.control_center_power);
            assertNotNull(power);
            assertTrue(power.getText().toString().contains(screen.getString(R.string.stream_permissions_help)));
            assertFalse(power.getText().toString().contains(screen.getString(R.string.host_details_permissions)));
            open(sheet, R.string.control_center_power);
            capture(screen, sheet, "permissions-day");
            assertTrue(containsText(sheet.findViewById(android.R.id.content),
                    screen.getString(R.string.stream_permissions_help)));
            assertFalse(containsText(sheet.findViewById(android.R.id.content),
                    screen.getString(R.string.host_details_permissions)));
            assertNotNull(button(sheet, R.string.host_administration_menu));
            assertNotNull(button(sheet, R.string.host_menu_hibernate));
            assertNotNull(button(sheet, R.string.host_menu_restart));
            assertNull(button(sheet, R.string.host_menu_shutdown));
            assertTrue(chosen.isEmpty());
            button(sheet, R.string.host_administration_menu).performClick();
            assertEquals(List.of(HostMenu.WEB_UI), chosen);
            assertFalse(sheet.isShowing());
        }
    }

    @Test @Config(qualifiers = "w393dp-h852dp-port-night-mdpi")
    public void usbDevicesAreInThePcsMenuAndSayWhatIsMissing() throws Exception {
        try (var controller = Robolectric.buildActivity(AppThemeTest.Screen.class).setup().visible()) {
            AppThemeTest.Screen screen = controller.get();
            shadowOf(screen.getPackageManager()).setSystemFeature(PackageManager.FEATURE_USB_HOST, true);
            ActionSheet sheet = show(screen, true, null);
            assertFalse(usbRow(sheet, screen, 0));
            sheet.dismiss();
            for (Object[] said : new Object[][] {{"needs_setup", 0}, {"needs_restart", R.string.usb_setup_note_restart},
                    {"ready", 0}}) {
                sheet = show(screen, true, (String) said[0]);
                capture(screen, sheet, "usb-" + said[0] + "-night");
                assertTrue((String) said[0], usbRow(sheet, screen, (int) said[1]));
                sheet.dismiss();
            }

            ComputerDetails pc = NativeApiFixtures.nativeHost("desk", "Studio PC", true);
            new HostActions(screen, new UsbSetupFlowTest.NoPairing()).confirmUsbSetup(pc, () -> { });
            settle();
            AlertDialog ask = (AlertDialog) ShadowDialog.getLatestDialog();
            assertTrue(ask.isShowing());
            capture(screen, ask, "usb-ask-night");
            ask.dismiss();
        }
    }

    @Test @Config(qualifiers = "w960dp-h540dp-land-television-night-xhdpi")
    public void powerStartsOnBackAndControllerBAndEscapeRestoreTheOpener() throws Exception {
        try (var controller = Robolectric.buildActivity(AppThemeTest.Screen.class).setup().visible()) {
            AppThemeTest.Screen screen = controller.get();
            ActionSheet sheet = show(screen, true);
            MaterialButton opener = button(sheet, R.string.control_center_power);
            int minimum = Math.round(72 * screen.getResources().getDisplayMetrics().density);
            assertTrue(opener.getHeight() >= minimum);
            assertTrue(button(sheet, R.string.console_filter_only_pc).getHeight() >= minimum);
            assertTrue(opener.requestFocusFromTouch());
            settle();
            capture(screen, sheet, "tv-night");
            int position = top(opener);
            for (int key : new int[]{KeyEvent.KEYCODE_DPAD_CENTER, KeyEvent.KEYCODE_BUTTON_B, KeyEvent.KEYCODE_ESCAPE}) {
                open(sheet, R.string.control_center_power);
                settle();
                assertSame(sheet.findViewById(R.id.action_sheet_back), sheet.getCurrentFocus());
                // nightjar#445: the header clipped the way back to its own bounds, and only the ring's corners showed.
                com.limelight.ui.FocusRingReach.assertWhole(sheet.getCurrentFocus());
                assertTrue(sheet.getCurrentFocus().getHeight() >= minimum);
                MaterialButton shutdown = button(sheet, R.string.host_menu_shutdown);
                assertNotNull(shutdown);
                assertTrue(shutdown.getHeight() >= minimum);
                if (key == KeyEvent.KEYCODE_DPAD_CENTER) capture(screen, sheet, "power-tv-night");
                press(sheet, key);
                shutdown.performClick();
                assertTrue(sheet.isShowing());
                assertSame(opener, sheet.getCurrentFocus());
                assertEquals(position, top(opener));
                assertTrue(chosen.isEmpty());
            }
            press(sheet, KeyEvent.KEYCODE_ESCAPE);
            assertFalse(sheet.isShowing());
        }
    }

    @Test @Config(qualifiers = "w412dp-h915dp-port-night-mdpi")
    public void anOfflinePcOffersConnectionRecoveryBeforeSettingsAndNoOnlinePages() throws Exception {
        try (var controller = Robolectric.buildActivity(AppThemeTest.Screen.class).setup().visible()) {
            AppThemeTest.Screen screen = controller.get();
            ComputerDetails pc = NativeApiFixtures.nativeHost("offline", "Studio PC", false);
            pc.pinnedAddress = new ComputerDetails.AddressTuple("127.0.0.1", 47989);
            ActionSheet sheet = HostMenu.build(screen, pc, PcGridAdapter.RowState.OFFLINE, null, chosen::add);
            sheet.show();
            settle();
            capture(screen, sheet, "offline-night");
            MaterialButton address = button(sheet, R.string.host_menu_connection_address);
            assertTrue(top(address) < top(button(sheet, R.string.pc_menu_settings)));
            assertNull(button(sheet, R.string.pcview_menu_send_wol));
            assertNull(button(sheet, R.string.files_menu));
            assertNull(button(sheet, R.string.control_center_power));
            open(sheet, R.string.host_menu_manage);
            assertNull(button(sheet, R.string.pcview_menu_unpair_pc));
            assertNull(button(sheet, R.string.host_administration_menu));
            sheet.findViewById(R.id.action_sheet_back).performClick();
            address.performClick();
            assertEquals(List.of(HostMenu.CONNECTION_ADDRESS), chosen);
        }
    }

    @Test
    public void offlineWakeNoteDistinguishesPairedAndUnpairedPcs() {
        try (var controller = Robolectric.buildActivity(AppThemeTest.Screen.class).setup().visible()) {
            AppThemeTest.Screen screen = controller.get();
            ComputerDetails paired = NativeApiFixtures.nativeHost("offline-paired", "Studio PC", false);
            ActionSheet pairedSheet = HostMenu.build(screen, paired, PcGridAdapter.RowState.OFFLINE, null, chosen::add);
            pairedSheet.show();
            settle();
            View pairedRoot = pairedSheet.findViewById(android.R.id.content);
            assertTrue(containsText(pairedRoot, screen.getString(R.string.host_wake_needs_mac)));
            assertFalse(containsText(pairedRoot, screen.getString(R.string.host_wake_needs_pairing)));
            pairedSheet.dismiss();

            ComputerDetails unpaired = new ComputerDetails();
            unpaired.uuid = "offline-unpaired";
            unpaired.name = "Guest PC";
            unpaired.state = ComputerDetails.State.OFFLINE;
            unpaired.pairState = com.limelight.nvstream.http.PairingManager.PairState.NOT_PAIRED;
            ActionSheet unpairedSheet = HostMenu.build(screen, unpaired, PcGridAdapter.RowState.OFFLINE, null, chosen::add);
            unpairedSheet.show();
            settle();
            View unpairedRoot = unpairedSheet.findViewById(android.R.id.content);
            assertTrue(containsText(unpairedRoot, screen.getString(R.string.host_wake_needs_pairing)));
            unpairedSheet.dismiss();
        }
    }

    @Test @Config(qualifiers = "de-w360dp-h800dp-port-night-mdpi")
    public void longLabelsWrapAndThePowerPageIsReachableAtDoubleTextSize() throws Exception {
        RuntimeEnvironment.setFontScale(2f);
        try (var controller = Robolectric.buildActivity(AppThemeTest.Screen.class).setup().visible()) {
            AppThemeTest.Screen screen = controller.get();
            ActionSheet sheet = show(screen, false);
            capture(screen, sheet, "phone-de-large");
            MaterialButton manage = button(sheet, R.string.host_menu_manage);
            assertTrue(manage.getLineCount() > 1);
            for (int i = 0; i < manage.getLineCount(); i++) assertEquals(0, manage.getLayout().getEllipsisCount(i));
            open(sheet, R.string.control_center_power);
            settle();
            capture(screen, sheet, "permissions-de-large");
            MaterialButton locked = button(sheet, R.string.host_menu_restart);
            assertTrue(locked.getLineCount() > 1);
            assertTrue(locked.isClickable() && locked.isFocusable());
            assertEquals(1f, locked.getAlpha(), 0f);
            sheet.dismiss();
        }
    }

    @Test @Config(qualifiers = "ja-w840dp-h393dp-land-night-mdpi")
    public void handheldBackRestoresTheFilesButtonAndItsKeyboardFocus() throws Exception {
        try (var controller = Robolectric.buildActivity(AppThemeTest.Screen.class).setup().visible()) {
            AppThemeTest.Screen screen = controller.get();
            ActionSheet sheet = show(screen, true);
            MaterialButton files = button(sheet, R.string.files_menu);
            assertTrue(files.requestFocusFromTouch());
            settle();
            capture(screen, sheet, "handheld-ja");
            open(sheet, R.string.files_menu);
            settle();
            assertSame(button(sheet, R.string.files_transfers), sheet.getCurrentFocus());
            press(sheet, KeyEvent.KEYCODE_ESCAPE);
            assertSame(files, sheet.getCurrentFocus());
            open(sheet, R.string.files_menu);
            button(sheet, R.string.folders_title).performClick();
            assertEquals(List.of(HostMenu.SHARED_FOLDERS), chosen);
        }
    }
}

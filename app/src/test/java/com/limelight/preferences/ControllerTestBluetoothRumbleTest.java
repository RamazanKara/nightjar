/**
 * What Controller test asks and offers for a Bluetooth controller that vibrates only with the
 * permission for nearby devices: auto-asking once on open, unrecognised Bluetooth metadata without
 * permission, silent TV refusal without a dialog (showing the Settings path + button), and
 * immediate activation when granted in Android Settings while the app stays open.
 */
package com.limelight.preferences;

import static org.junit.Assert.assertEquals;
import static org.junit.Assert.assertFalse;
import static org.junit.Assert.assertNotNull;
import static org.junit.Assert.assertNull;
import static org.junit.Assert.assertTrue;
import static org.robolectric.Shadows.shadowOf;
import static org.robolectric.util.ReflectionHelpers.ClassParameter.from;

import android.Manifest;
import android.app.Application;
import android.content.ComponentName;
import android.content.Context;
import android.content.Intent;
import android.content.pm.PackageManager;
import android.hardware.input.InputManager;
import android.os.Looper;
import android.preference.PreferenceManager;
import android.provider.Settings;
import android.view.InputDevice;
import android.view.View;
import android.view.ViewGroup;
import android.widget.TextView;

import com.limelight.BuildConfig;
import com.limelight.PcViewLifecycleTest;
import com.limelight.R;
import com.limelight.binding.input.BluetoothRumblePermission;
import com.limelight.binding.input.ControllerLights;
import com.limelight.binding.input.ControllerMotors;
import com.limelight.utils.ProblemReport;

import org.junit.After;
import org.junit.Test;
import org.junit.runner.RunWith;
import org.robolectric.Robolectric;
import org.robolectric.RobolectricTestRunner;
import org.robolectric.RuntimeEnvironment;
import org.robolectric.android.controller.ActivityController;
import org.robolectric.annotation.Config;
import org.robolectric.shadows.ShadowInputDevice;
import org.robolectric.util.ReflectionHelpers;

import java.util.ArrayList;

@RunWith(RobolectricTestRunner.class)
@Config(sdk = 34, application = Application.class,
        shadows = {PcViewLifecycleTest.NoNativeMoonBridge.class, ControllerMotors.class, ControllerLights.class},
        instrumentedPackages = "com.limelight.nvstream.jni")
public class ControllerTestBluetoothRumbleTest {
    private static final int REQUEST_NEARBY_DEVICES = 0x5C27;
    private final Application app = RuntimeEnvironment.getApplication();
    private ActivityController<ControllerTestActivity> screen;

    @After
    public void close() {
        if (screen != null) screen.destroy();
        PreferenceManager.getDefaultSharedPreferences(app).edit().clear().commit();
        app.getSharedPreferences("BluetoothRumble", Context.MODE_PRIVATE).edit().clear().commit();
    }

    private void open(int vendor, int product, String name, int androidMotors, boolean external) {
        ControllerMotors.reset();
        ControllerMotors.offered = androidMotors;
        ReflectionHelpers.callStaticMethod(ProblemReport.class, "clearControllerRumbleForTests");
        shadowOf(app).declareComponentUnbindable(
                new ComponentName("com.nvidia.blakepairing", "com.nvidia.blakepairing.AccessoryService"));
        shadowOf(app).denyPermissions(Manifest.permission.BLUETOOTH_CONNECT);
        InputDevice input = ShadowInputDevice.makeInputDeviceNamed(name);
        ReflectionHelpers.setField(input, "mId", 7);
        ReflectionHelpers.setField(input, "mVendorId", vendor);
        ReflectionHelpers.setField(input, "mProductId", product);
        ReflectionHelpers.setField(input, "mIsExternal", external);
        ReflectionHelpers.setField(input, "mSources", InputDevice.SOURCE_GAMEPAD);
        ReflectionHelpers.setField(input, "mMotionRanges", new ArrayList<InputDevice.MotionRange>());
        shadowOf((InputManager) app.getSystemService(Context.INPUT_SERVICE)).addInputDevice(input);
        screen = Robolectric.buildActivity(ControllerTestActivity.class).create().start().resume();
        ReflectionHelpers.callInstanceMethod(screen.get(), "select", from(InputDevice.class, input));
        shadowOf(Looper.getMainLooper()).idle();
    }

    private void open(int vendor, int product, String name, int androidMotors) {
        open(vendor, product, name, androidMotors, true);
    }

    private View buttonWithText(int labelRes) {
        ViewGroup actions = screen.get().findViewById(R.id.controller_test_rumble_actions);
        String target = app.getString(labelRes);
        for (int i = 0; i < actions.getChildCount(); i++) {
            if (target.contentEquals(((TextView) actions.getChildAt(i)).getText())) {
                return actions.getChildAt(i);
            }
        }
        return null;
    }

    private String note() {
        return ((TextView) screen.get().findViewById(R.id.controller_test_rumble_note)).getText().toString();
    }

    private static String report() {
        return ReflectionHelpers.callStaticMethod(ProblemReport.class, "controllerRumbleSection");
    }

    @Test
    public void asksOnceByItselfOnOpeningEvenWithoutBluetoothMetadata() {
        // Without BLUETOOTH_CONNECT, no MAC or BT device list is available (and even with isExternal=false).
        open(0x045E, 0x0B13, "Xbox Wireless Controller", 0, false);
        if (!BuildConfig.BLUETOOTH_HID_RUMBLE) {
            assertNull(shadowOf(screen.get()).getLastRequestedPermission());
            assertNull(buttonWithText(R.string.bluetooth_rumble_yes));
            return;
        }
        assertNotNull("Controller test must ask once by itself on open",
                shadowOf(screen.get()).getLastRequestedPermission());
        assertEquals(Manifest.permission.BLUETOOTH_CONNECT,
                shadowOf(screen.get()).getLastRequestedPermission().requestedPermissions[0]);
        assertTrue(report(), report().contains("route=bt-hid-no-permission"));

        // Re-opening Controller test after the first ask does NOT ask again by itself.
        screen.destroy();
        screen = null;
        open(0x045E, 0x0B13, "Xbox Wireless Controller", 0, false);
        assertNull("must not auto-ask a second time", shadowOf(screen.get()).getLastRequestedPermission());
        View button = buttonWithText(R.string.bluetooth_rumble_yes);
        assertNotNull(button);
        assertTrue("button must be focusable for TV remote / controller", button.isFocusable());
    }

    @Test
    public void refusedWithoutADialogShowsSettingsWayAndOpensAppSettings() {
        open(0x045E, 0x0B13, "Xbox Wireless Controller", 0);
        if (!BuildConfig.BLUETOOTH_HID_RUMBLE) {
            return;
        }
        // Android TV answers DENIED directly without pausing or showing any dialog.
        screen.get().onRequestPermissionsResult(
                REQUEST_NEARBY_DEVICES,
                new String[] {Manifest.permission.BLUETOOTH_CONNECT},
                new int[] {PackageManager.PERMISSION_DENIED});
        shadowOf(Looper.getMainLooper()).idle();

        assertTrue(BluetoothRumblePermission.wasDeniedWithoutPrompt(app));
        assertFalse(BluetoothRumblePermission.mayAsk(app));
        assertFalse(BluetoothRumblePermission.mayAskInTest(app));
        String expectedNote = app.getString(R.string.bluetooth_rumble_settings_note, app.getString(R.string.app_label));
        assertEquals(expectedNote, note());

        View settingsButton = buttonWithText(R.string.bluetooth_rumble_open_settings);
        assertNotNull("must offer button to open app settings", settingsButton);
        assertTrue(settingsButton.isFocusable());
        settingsButton.performClick();
        Intent opened = shadowOf(screen.get()).getNextStartedActivity();
        assertNotNull(opened);
        assertEquals(Settings.ACTION_APPLICATION_DETAILS_SETTINGS, opened.getAction());
    }

    @Test
    public void grantedInSettingsWhileAppIsOpenActivatesWithoutRestartOrReconnect() {
        open(0x045E, 0x0B13, "Xbox Wireless Controller", 0);
        if (!BuildConfig.BLUETOOTH_HID_RUMBLE) {
            return;
        }
        // Simulate silent refusal -> user opens Settings -> grants Nearby devices -> returns to app.
        screen.get().onRequestPermissionsResult(
                REQUEST_NEARBY_DEVICES,
                new String[] {Manifest.permission.BLUETOOTH_CONNECT},
                new int[] {PackageManager.PERMISSION_DENIED});
        assertNotNull(buttonWithText(R.string.bluetooth_rumble_open_settings));

        screen.pause();
        shadowOf(app).grantPermissions(Manifest.permission.BLUETOOTH_CONNECT);
        screen.resume();
        shadowOf(Looper.getMainLooper()).idle();

        assertFalse(BluetoothRumblePermission.wasDeniedWithoutPrompt(app));
        assertNull("settings button clears once permission is granted",
                buttonWithText(R.string.bluetooth_rumble_open_settings));
        assertNull(buttonWithText(R.string.bluetooth_rumble_yes));
        assertTrue("route switches to bt-hid-waiting immediately on resume: " + report(),
                report().contains("route=bt-hid-waiting") || report().contains("route=bt-hid"));
    }

    @Test
    public void otherConfirmedXboxAndSonyAndEightBitDoModelsAlsoAskOnce() {
        if (!BuildConfig.BLUETOOTH_HID_RUMBLE) {
            return;
        }
        int[][] supported = {
                {0x045E, 0x02FD}, // Xbox One S BT
                {0x045E, 0x0B05}, // Xbox Elite 2 BT
                {0x054C, 0x0CE6}, // DualSense
                {0x2DC8, 0x202F}, // 8BitDo Ultimate 3
        };
        for (int[] pair : supported) {
            app.getSharedPreferences("BluetoothRumble", Context.MODE_PRIVATE).edit().clear().commit();
            open(pair[0], pair[1], "Controller", 0);
            assertNotNull("Expected auto-ask for " + Integer.toHexString(pair[1]),
                    shadowOf(screen.get()).getLastRequestedPermission());
            screen.destroy();
            screen = null;
        }
    }

    /** Android shows its question twice at most; from then on only its settings change the answer. */
    @Test
    public void afterARefusalItLeadsToAndroidsSettings() {
        if (!BuildConfig.BLUETOOTH_HID_RUMBLE) {
            return;
        }
        BluetoothRumblePermission.refused(app);
        open(0x045E, 0x0B13, "Xbox Wireless Controller", 0);
        assertNull("must not auto-ask after refusal", shadowOf(screen.get()).getLastRequestedPermission());
        buttonWithText(R.string.bluetooth_rumble_yes).performClick();
        Intent opened = shadowOf(screen.get()).getNextStartedActivity();
        assertNotNull(opened);
        assertEquals(Settings.ACTION_APPLICATION_DETAILS_SETTINGS, opened.getAction());
    }

    @Test
    public void aControllerWithoutAKnownCommandIsOfferedNothingAndNotAsked() {
        // Xbox Adaptive Controller (045E:0B21) has no built-in rumble motors in hid-microsoft / xpadneo.
        open(0x045E, 0x0B21, "Xbox Adaptive Controller", 0);
        assertNull(shadowOf(screen.get()).getLastRequestedPermission());
        assertNull(buttonWithText(R.string.bluetooth_rumble_yes));
        assertEquals(app.getString(R.string.controller_test_not_available), note());
    }

    @Test
    public void aControllerWithAndroidVibratorsKeepsThemAndNeverAsksForBluetoothPermission() {
        open(0x045E, 0x0B13, "Xbox Wireless Controller", 2);
        assertNull(shadowOf(screen.get()).getLastRequestedPermission());
        assertNull(buttonWithText(R.string.bluetooth_rumble_yes));
        assertTrue(report(), report().contains("route=vm-multi"));
    }

    @Test
    public void normalDenialAfterRealDialogDoesNotTriggerSilentDenialPath() {
        open(0x045E, 0x0B13, "Xbox Wireless Controller", 0);
        if (!BuildConfig.BLUETOOTH_HID_RUMBLE) {
            return;
        }
        assertNotNull(shadowOf(screen.get()).getLastRequestedPermission());
        // Real Android permission dialog takes window focus before returning DENIED.
        screen.get().onWindowFocusChanged(false);
        screen.get().onRequestPermissionsResult(
                REQUEST_NEARBY_DEVICES,
                new String[] {Manifest.permission.BLUETOOTH_CONNECT},
                new int[] {PackageManager.PERMISSION_DENIED});
        shadowOf(Looper.getMainLooper()).idle();

        assertFalse("real dialog refusal must not mark deniedWithoutPrompt",
                BluetoothRumblePermission.wasDeniedWithoutPrompt(app));
        assertNotNull("button stays Allow vibration, not Open app settings",
                buttonWithText(R.string.bluetooth_rumble_yes));
        assertNull(buttonWithText(R.string.bluetooth_rumble_open_settings));
    }

    @Test
    public void android14TvWithAndroidVibratorAsksOnceAndUsesNoAndroidCallsWithPermission() {
        shadowOf(app.getPackageManager()).setSystemFeature(PackageManager.FEATURE_LEANBACK, true);
        open(0x045E, 0x0B13, "Xbox Wireless Controller", 2);
        if (!BuildConfig.BLUETOOTH_HID_RUMBLE) {
            assertNull(shadowOf(screen.get()).getLastRequestedPermission());
            assertNull(buttonWithText(R.string.bluetooth_rumble_yes));
            return;
        }
        assertNotNull("Android 14 TV asks once even when Android offers a vibrator",
                shadowOf(screen.get()).getLastRequestedPermission());
        assertEquals(app.getString(R.string.bluetooth_rumble_note_android14_tv), note());
        assertNotNull(buttonWithText(R.string.bluetooth_rumble_yes));
        assertNotNull("keeps Android test buttons until allowed",
                buttonWithText(R.string.controller_test_rumble_all));
        assertTrue(report(), report().contains("route=vm-multi,bt-hid-no-permission"));

        // Grant permission: Controller test switches to direct BT and drops Android vibrators without cancel().
        ControllerMotors.cancelCalls = 0;
        screen.get().onWindowFocusChanged(false);
        shadowOf(app).grantPermissions(Manifest.permission.BLUETOOTH_CONNECT);
        screen.get().onRequestPermissionsResult(
                REQUEST_NEARBY_DEVICES,
                new String[] {Manifest.permission.BLUETOOTH_CONNECT},
                new int[] {PackageManager.PERMISSION_GRANTED});
        shadowOf(Looper.getMainLooper()).idle();

        ControllerTestOutputs outputs = ReflectionHelpers.getField(screen.get(), "outputs");
        assertNull(ReflectionHelpers.getField(outputs, "vibratorManager"));
        assertNull(ReflectionHelpers.getField(outputs, "vibrator"));
        outputs.stopRumble();
        screen.destroy();
        screen = null;
        assertEquals("must never call Android cancel() on direct BT", 0, ControllerMotors.cancelCalls);
        assertTrue(report(), report().contains("route=bt-hid-waiting"));
    }

    @Test
    public void afterNotNowWayStaysOpenInControllerTestForRumbleAndSteamController() {
        BluetoothRumblePermission.answered(app);
        assertFalse(BluetoothRumblePermission.mayAskForController(app));
        // Bluetooth Steam Controller in lizard mode keeps the permission button open in Controller test.
        ControllerMotors.reset();
        shadowOf(app).declareComponentUnbindable(
                new ComponentName("com.nvidia.blakepairing", "com.nvidia.blakepairing.AccessoryService"));
        shadowOf(app).denyPermissions(Manifest.permission.BLUETOOTH_CONNECT);
        InputDevice steamBle = ShadowInputDevice.makeInputDeviceNamed("Steam Controller");
        ReflectionHelpers.setField(steamBle, "mId", 19);
        ReflectionHelpers.setField(steamBle, "mVendorId",
                com.limelight.binding.input.driver.SteamController2026Driver.VALVE_VENDOR_ID);
        ReflectionHelpers.setField(steamBle, "mProductId",
                com.limelight.binding.input.driver.SteamController2026Driver.PRODUCT_ID_BLE);
        ReflectionHelpers.setField(steamBle, "mIsExternal", true);
        ReflectionHelpers.setField(steamBle, "mSources", InputDevice.SOURCE_KEYBOARD | InputDevice.SOURCE_MOUSE);
        ReflectionHelpers.setField(steamBle, "mMotionRanges", new ArrayList<InputDevice.MotionRange>());
        shadowOf((InputManager) app.getSystemService(Context.INPUT_SERVICE)).addInputDevice(steamBle);
        screen = Robolectric.buildActivity(ControllerTestActivity.class).create().start().resume();
        shadowOf(Looper.getMainLooper()).idle();

        View allow = buttonWithText(R.string.bluetooth_controller_allow);
        assertNotNull("Controller test must keep the Nearby devices way open after Not now", allow);
        assertTrue(allow.isFocusable());
    }
}

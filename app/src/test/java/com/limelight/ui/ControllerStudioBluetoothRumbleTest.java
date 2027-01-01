/**
 * Focused test for {@link ControllerStudioCardView}'s three Bluetooth rumble button states:
 * permission missing (offers "Allow vibration", asks, falls back to App Settings on silent denial),
 * permission granted (turns into "Test vibration" in place, including after returning from Settings),
 * and controller that cannot vibrate (keeps "Test vibration (visual only)").
 */
package com.limelight.ui;

import static org.junit.Assert.assertEquals;
import static org.junit.Assert.assertNotNull;
import static org.junit.Assert.assertNull;
import static org.junit.Assert.assertTrue;
import static org.robolectric.Shadows.shadowOf;

import android.Manifest;
import android.app.Activity;
import android.app.Application;
import android.content.Context;
import android.content.Intent;
import android.content.pm.PackageManager;
import android.provider.Settings;
import android.view.InputDevice;

import com.limelight.BuildConfig;
import com.limelight.R;
import com.limelight.binding.input.BluetoothRumblePermission;
import com.limelight.binding.input.ControllerMotors;

import org.junit.After;
import org.junit.Before;
import org.junit.Test;
import org.junit.runner.RunWith;
import org.robolectric.Robolectric;
import org.robolectric.RobolectricTestRunner;
import org.robolectric.RuntimeEnvironment;
import org.robolectric.android.controller.ActivityController;
import org.robolectric.annotation.Config;
import org.robolectric.shadows.ShadowInputDevice;
import org.robolectric.util.ReflectionHelpers;

@RunWith(RobolectricTestRunner.class)
@Config(sdk = 34, application = Application.class, shadows = {ControllerMotors.class})
public class ControllerStudioBluetoothRumbleTest {
    private final Application app = RuntimeEnvironment.getApplication();
    private ActivityController<Activity> host;
    private Activity activity;
    private ControllerStudioCardView card;

    @Before
    public void setUp() {
        ControllerMotors.reset();
        app.getSharedPreferences("BluetoothRumble", Context.MODE_PRIVATE).edit().clear().commit();
        shadowOf(app).denyPermissions(Manifest.permission.BLUETOOTH_CONNECT);
        host = Robolectric.buildActivity(Activity.class).create().start().resume();
        activity = host.get();
        activity.setTheme(R.style.AppTheme);
        card = new ControllerStudioCardView(activity);
    }

    @After
    public void tearDown() {
        if (card != null) card.onDetachedFromWindow();
        if (host != null) host.destroy();
        app.getSharedPreferences("BluetoothRumble", Context.MODE_PRIVATE).edit().clear().commit();
        ControllerMotors.reset();
    }

    private static InputDevice makePad(int vid, int pid, String name) {
        InputDevice dev = ShadowInputDevice.makeInputDeviceNamed(name);
        ReflectionHelpers.setField(dev, "mId", 11);
        ReflectionHelpers.setField(dev, "mVendorId", vid);
        ReflectionHelpers.setField(dev, "mProductId", pid);
        ReflectionHelpers.setField(dev, "mIsExternal", true);
        ReflectionHelpers.setField(dev, "mSources", InputDevice.SOURCE_GAMEPAD);
        return dev;
    }

    @Test
    public void permissionMissingOffersAllowVibrationAsksAndHandlesSilentDenialAndSettingsReturn() {
        InputDevice xbox = makePad(0x045E, 0x0B13, "Xbox Wireless Controller");
        card.setRumbleDevice(xbox);

        if (!BuildConfig.BLUETOOTH_HID_RUMBLE) {
            assertEquals(app.getString(R.string.controller_studio_rumble_visual_only),
                    card.rumbleButton().getText().toString());
            return;
        }

        // State 1: permission missing -> "Allow vibration" (NOT "visual only").
        assertEquals(app.getString(R.string.bluetooth_rumble_yes),
                card.rumbleButton().getText().toString());

        // Clicking asks for BLUETOOTH_CONNECT.
        card.rumbleButton().performClick();
        assertNotNull(shadowOf(activity).getLastRequestedPermission());
        assertEquals(Manifest.permission.BLUETOOTH_CONNECT,
                shadowOf(activity).getLastRequestedPermission().requestedPermissions[0]);

        // Silent denial without losing focus -> switches to "Open app settings" and opens Settings on click.
        card.onBluetoothPermissionResult(
                ControllerStudioCardView.REQUEST_BLUETOOTH_RUMBLE,
                new int[] {PackageManager.PERMISSION_DENIED});
        assertTrue(BluetoothRumblePermission.wasDeniedWithoutPrompt(app));
        assertEquals(app.getString(R.string.bluetooth_rumble_open_settings),
                card.rumbleButton().getText().toString());

        card.rumbleButton().performClick();
        Intent opened = shadowOf(activity).getNextStartedActivity();
        assertNotNull(opened);
        assertEquals(Settings.ACTION_APPLICATION_DETAILS_SETTINGS, opened.getAction());

        // State 2: returning from Android Settings with permission granted -> turns into "Test vibration" in place.
        card.onWindowFocusChanged(false);
        shadowOf(app).grantPermissions(Manifest.permission.BLUETOOTH_CONNECT);
        card.onWindowFocusChanged(true);
        assertEquals(app.getString(R.string.controller_studio_rumble_test),
                card.rumbleButton().getText().toString());
    }

    @Test
    public void grantedViaPromptTurnsIntoNormalTestVibrationWithoutLeavingPage() {
        if (!BuildConfig.BLUETOOTH_HID_RUMBLE) {
            return;
        }
        InputDevice xbox = makePad(0x045E, 0x0B13, "Xbox Wireless Controller");
        card.setRumbleDevice(xbox);
        assertEquals(app.getString(R.string.bluetooth_rumble_yes),
                card.rumbleButton().getText().toString());

        card.rumbleButton().performClick();
        card.onWindowFocusChanged(false);
        shadowOf(app).grantPermissions(Manifest.permission.BLUETOOTH_CONNECT);
        card.onBluetoothPermissionResult(
                ControllerStudioCardView.REQUEST_BLUETOOTH_RUMBLE,
                new int[] {PackageManager.PERMISSION_GRANTED});
        assertEquals(app.getString(R.string.controller_studio_rumble_test),
                card.rumbleButton().getText().toString());
    }

    @Test
    public void controllerThatCannotVibrateKeepsVisualOnlyLabel() {
        InputDevice unsupported = makePad(0x045E, 0x0B21, "Xbox Adaptive Controller");
        card.setRumbleDevice(unsupported);
        assertEquals(app.getString(R.string.controller_studio_rumble_visual_only),
                card.rumbleButton().getText().toString());

        card.rumbleButton().performClick();
        assertNull("must not ask permission for unsupported controller",
                shadowOf(activity).getLastRequestedPermission());
    }
}

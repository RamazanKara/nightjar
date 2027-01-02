/**
 * Route table for {@link PadRumbleRoute}: Android's own vibrators always win when offered
 * (including on TCL Android 14 TVs, paced by {@link InputRumbleThrottle}); the Bluetooth HID
 * fallback activates only when Android offers no vibrator for a known controller.
 */
package com.limelight.binding.input;

import static org.junit.Assert.assertEquals;
import static org.junit.Assert.assertTrue;
import static org.robolectric.Shadows.shadowOf;

import android.Manifest;
import android.app.Application;
import android.content.pm.PackageManager;
import android.view.InputDevice;

import com.limelight.BuildConfig;
import com.limelight.binding.input.PadRumbleRoute.Way;

import org.junit.After;
import org.junit.Before;
import org.junit.Test;
import org.junit.runner.RunWith;
import org.robolectric.RobolectricTestRunner;
import org.robolectric.RuntimeEnvironment;
import org.robolectric.annotation.Config;
import org.robolectric.shadows.ShadowBuild;
import org.robolectric.shadows.ShadowInputDevice;
import org.robolectric.util.ReflectionHelpers;

import java.util.Arrays;

@RunWith(RobolectricTestRunner.class)
@Config(sdk = 34, application = Application.class, shadows = {ControllerMotors.class})
public class PadRumbleRouteTest {
    private final Application app = RuntimeEnvironment.getApplication();

    @Before
    public void setup() {
        ControllerMotors.reset();
    }

    @After
    public void tearDown() {
        ControllerMotors.reset();
    }

    @Test
    public void fullRouteTableAlwaysPrefersAndroidVibrators() {
        Object[][] table = {
                // androidVibrates, bluetoothSupported, permission, expected (preferBluetooth=false)
                {true, true, true, Way.ANDROID},
                {true, true, false, Way.ANDROID},
                {true, false, true, Way.ANDROID},
                {true, false, false, Way.ANDROID},
                {false, true, true, Way.BLUETOOTH},
                {false, true, false, Way.BLUETOOTH_NEEDS_PERMISSION},
                {false, false, true, Way.NONE},
                {false, false, false, Way.NONE},
        };
        for (Object[] row : table) {
            assertEquals(Arrays.toString(row), row[3], PadRumbleRoute.choose(
                    (boolean) row[0], (boolean) row[1], (boolean) row[2]));
        }
        Object[][] preferBtTable = {
                // androidVibrates, bluetoothSupported, permission, expected (preferBluetooth=true)
                {true, true, true, Way.BLUETOOTH},
                {true, true, false, Way.BLUETOOTH_NEEDS_PERMISSION},
                {true, false, true, Way.ANDROID},
                {true, false, false, Way.ANDROID},
                {false, true, true, Way.BLUETOOTH},
                {false, true, false, Way.BLUETOOTH_NEEDS_PERMISSION},
                {false, false, true, Way.NONE},
                {false, false, false, Way.NONE},
        };
        for (Object[] row : preferBtTable) {
            assertEquals(Arrays.toString(row), row[3], PadRumbleRoute.choose(
                    (boolean) row[0], (boolean) row[1], (boolean) row[2], true));
        }
    }

    @Test
    public void tclAndroid14TvWithAndroidVibratorKeepsAndroidRouteAndIsPaced() {
        shadowOf(app.getPackageManager()).setSystemFeature(PackageManager.FEATURE_LEANBACK, true);
        ShadowBuild.setManufacturer("TCL");
        ShadowBuild.setBrand("TCL");
        ControllerMotors.offered = 2;
        InputDevice xbox = makeExternalPad(0x045E, 0x0B13, "Xbox Wireless Controller");

        shadowOf(app).grantPermissions(Manifest.permission.BLUETOOTH_CONNECT);
        assertEquals(
                BuildConfig.BLUETOOTH_HID_RUMBLE ? Way.BLUETOOTH : Way.ANDROID,
                PadRumbleRoute.of(app, xbox));
        shadowOf(app).denyPermissions(Manifest.permission.BLUETOOTH_CONNECT);
        assertEquals(
                BuildConfig.BLUETOOTH_HID_RUMBLE ? Way.BLUETOOTH_NEEDS_PERMISSION : Way.ANDROID,
                PadRumbleRoute.of(app, xbox));
        assertTrue(InputRumbleThrottle.isAndroid14Tv(app));

        // Unknown controller on Android 14 TV keeps Android's paced path.
        InputDevice adaptive = makeExternalPad(0x045E, 0x0B21, "Xbox Adaptive Controller");
        assertEquals(Way.ANDROID, PadRumbleRoute.of(app, adaptive));

        // USB controller sharing the same VID:PID keeps Android's path.
        android.hardware.usb.UsbDevice usbPad =
                org.robolectric.shadow.api.Shadow.newInstanceOf(android.hardware.usb.UsbDevice.class);
        ReflectionHelpers.setField(usbPad, "mName", "/dev/bus/usb/001/002");
        ReflectionHelpers.setField(usbPad, "mVendorId", 0x045E);
        ReflectionHelpers.setField(usbPad, "mProductId", 0x0B13);
        shadowOf((android.hardware.usb.UsbManager) app.getSystemService(android.content.Context.USB_SERVICE))
                .addOrUpdateUsbDevice(usbPad, false);
        shadowOf(app).grantPermissions(Manifest.permission.BLUETOOTH_CONNECT);
        assertEquals(Way.ANDROID, PadRumbleRoute.of(app, xbox));
    }

    @Test
    public void phoneOnAndroid14WithAndroidVibratorStaysOnAndroidRoute() {
        shadowOf(app.getPackageManager()).setSystemFeature(PackageManager.FEATURE_LEANBACK, false);
        shadowOf(app.getPackageManager()).setSystemFeature(PackageManager.FEATURE_TELEVISION, false);
        ControllerMotors.offered = 2;
        shadowOf(app).grantPermissions(Manifest.permission.BLUETOOTH_CONNECT);

        InputDevice xbox = makeExternalPad(0x045E, 0x0B13, "Xbox Wireless Controller");
        assertEquals(Way.ANDROID, PadRumbleRoute.of(app, xbox));
    }

    @Test
    @Config(sdk = 33)
    public void android13TvWithAndroidVibratorStaysOnAndroidRoute() {
        shadowOf(app.getPackageManager()).setSystemFeature(PackageManager.FEATURE_LEANBACK, true);
        ControllerMotors.offered = 2;
        shadowOf(app).grantPermissions(Manifest.permission.BLUETOOTH_CONNECT);

        InputDevice xbox = makeExternalPad(0x045E, 0x0B13, "Xbox Wireless Controller");
        assertEquals(Way.ANDROID, PadRumbleRoute.of(app, xbox));
    }

    @Test
    @Config(sdk = 35)
    public void android15TvWithAndroidVibratorStaysOnAndroidRoute() {
        shadowOf(app.getPackageManager()).setSystemFeature(PackageManager.FEATURE_LEANBACK, true);
        ControllerMotors.offered = 2;
        shadowOf(app).grantPermissions(Manifest.permission.BLUETOOTH_CONNECT);

        InputDevice xbox = makeExternalPad(0x045E, 0x0B13, "Xbox Wireless Controller");
        assertEquals(Way.ANDROID, PadRumbleRoute.of(app, xbox));
    }

    @Test
    public void tclAndroid14TvWithoutAndroidVibratorUsesBluetoothFallbackInGithubBuilds() {
        shadowOf(app.getPackageManager()).setSystemFeature(PackageManager.FEATURE_LEANBACK, true);
        ShadowBuild.setManufacturer("TCL");
        ShadowBuild.setBrand("TCL");
        ControllerMotors.offered = 0;

        InputDevice xbox = makeExternalPad(0x045E, 0x0B13, "Xbox Wireless Controller");
        shadowOf(app).denyPermissions(Manifest.permission.BLUETOOTH_CONNECT);
        assertEquals(
                BuildConfig.BLUETOOTH_HID_RUMBLE ? Way.BLUETOOTH_NEEDS_PERMISSION : Way.NONE,
                PadRumbleRoute.of(app, xbox));

        shadowOf(app).grantPermissions(Manifest.permission.BLUETOOTH_CONNECT);
        assertEquals(
                BuildConfig.BLUETOOTH_HID_RUMBLE ? Way.BLUETOOTH : Way.NONE,
                PadRumbleRoute.of(app, xbox));

        // Unknown controller without Android vibrator stays NONE.
        InputDevice adaptive = makeExternalPad(0x045E, 0x0B21, "Xbox Adaptive Controller");
        assertEquals(Way.NONE, PadRumbleRoute.of(app, adaptive));
    }

    @Test
    public void controllerWithoutBluetoothMetadataOrExternalFlagIsStillRecognizedBeforePermission() {
        ControllerMotors.offered = 0;
        shadowOf(app).denyPermissions(Manifest.permission.BLUETOOTH_CONNECT);
        // No MAC in descriptor/toString, permission denied, and even isExternal=false on a quirky TV kernel:
        // a known Xbox/Sony/8BitDo non-USB non-virtual gamepad without Android vibrators is still recognized.
        InputDevice noExternalFlag = makePad(0x045E, 0x0B13, "Xbox Wireless Controller", false);
        assertEquals(
                BuildConfig.BLUETOOTH_HID_RUMBLE ? Way.BLUETOOTH_NEEDS_PERMISSION : Way.NONE,
                PadRumbleRoute.of(app, noExternalFlag));

        // Virtual devices are still rejected.
        InputDevice virtual = makeExternalPad(0x045E, 0x0B13, "Virtual");
        ReflectionHelpers.setField(virtual, "mId", -1);
        assertEquals(Way.NONE, PadRumbleRoute.of(app, virtual));
    }

    private static InputDevice makeExternalPad(int vid, int pid, String name) {
        return makePad(vid, pid, name, true);
    }

    private static InputDevice makePad(int vid, int pid, String name, boolean external) {
        InputDevice device = ShadowInputDevice.makeInputDeviceNamed(name);
        ReflectionHelpers.setField(device, "mId", 9);
        ReflectionHelpers.setField(device, "mVendorId", vid);
        ReflectionHelpers.setField(device, "mProductId", pid);
        ReflectionHelpers.setField(device, "mIsExternal", external);
        ReflectionHelpers.setField(device, "mSources", InputDevice.SOURCE_GAMEPAD);
        ReflectionHelpers.setField(device, "mMotionRanges", new java.util.ArrayList<InputDevice.MotionRange>());
        return device;
    }
}

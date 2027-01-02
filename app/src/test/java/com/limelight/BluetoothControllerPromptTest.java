/**
 * Outside-a-stream Bluetooth controller Nearby devices card on launcher screens: appears when a
 * Bluetooth controller connects, switches in place to Open settings when the system shows no
 * question, remembers Not now while keeping Controller test open, survives rotation, and dismisses
 * if the controller disconnects while the card is open.
 */
package com.limelight;

import static org.junit.Assert.assertEquals;
import static org.junit.Assert.assertFalse;
import static org.junit.Assert.assertNotNull;
import static org.junit.Assert.assertNull;
import static org.junit.Assert.assertTrue;
import static org.robolectric.Shadows.shadowOf;

import android.Manifest;
import android.app.Application;
import android.content.Context;
import android.content.DialogInterface;
import android.content.Intent;
import android.content.pm.PackageManager;
import android.hardware.input.InputManager;
import android.hardware.usb.UsbDevice;
import android.hardware.usb.UsbManager;
import android.os.Build;
import android.os.Bundle;
import android.os.Looper;
import android.preference.PreferenceManager;
import android.provider.Settings;
import android.util.SparseArray;
import android.view.InputDevice;
import android.view.MotionEvent;
import android.widget.Button;
import android.widget.TextView;

import androidx.appcompat.app.AlertDialog;

import com.limelight.binding.input.BluetoothControllerPrompt;
import com.limelight.binding.input.BluetoothRumblePermission;
import com.limelight.binding.input.ControllerLights;
import com.limelight.binding.input.ControllerMotors;
import com.limelight.binding.input.driver.SteamController2026Driver;
import com.limelight.binding.input.driver.UsbControllerPrompts;
import com.limelight.binding.input.driver.UsbPads;
import com.limelight.binding.usb.UsbTable;
import com.limelight.ui.BluetoothPermissionCard;
import com.limelight.ui.PairingCinemaSheet;
import com.limelight.ui.UsbControllerPromptHost;

import org.junit.After;
import org.junit.Before;
import org.junit.Test;
import org.junit.runner.RunWith;
import org.robolectric.RobolectricTestRunner;
import org.robolectric.RuntimeEnvironment;
import org.robolectric.android.controller.ActivityController;
import org.robolectric.annotation.Config;
import org.robolectric.shadows.ShadowInputDevice;
import org.robolectric.shadows.ShadowInputManager;
import org.robolectric.util.ReflectionHelpers;

import java.util.ArrayList;
import java.util.concurrent.CountDownLatch;
import java.util.concurrent.TimeUnit;

@RunWith(RobolectricTestRunner.class)
@Config(sdk = 34, application = Application.class,
        shadows = {PcViewLifecycleTest.NoNativeMoonBridge.class, ControllerMotors.class, ControllerLights.class},
        instrumentedPackages = "com.limelight.nvstream.jni")
public class BluetoothControllerPromptTest {
    private final Application app = RuntimeEnvironment.getApplication();
    private final PcViewTestSupport support = new PcViewTestSupport();
    private ActivityController<PcViewLifecycleTest.Library> controller;

    private InputDevice makeDevice(int id, int vendor, int product, String name, int sources) {
        InputDevice input = ShadowInputDevice.makeInputDeviceNamed(name);
        ReflectionHelpers.setField(input, "mId", id);
        ReflectionHelpers.setField(input, "mVendorId", vendor);
        ReflectionHelpers.setField(input, "mProductId", product);
        ReflectionHelpers.setField(input, "mIsExternal", true);
        ReflectionHelpers.setField(input, "mSources", sources);
        ReflectionHelpers.setField(input, "mMotionRanges", new ArrayList<InputDevice.MotionRange>());
        if ((sources & InputDevice.SOURCE_JOYSTICK) == InputDevice.SOURCE_JOYSTICK) {
            for (int axis : new int[] {MotionEvent.AXIS_X, MotionEvent.AXIS_Y}) {
                ReflectionHelpers.callInstanceMethod(input, "addMotionRange",
                        ReflectionHelpers.ClassParameter.from(int.class, axis),
                        ReflectionHelpers.ClassParameter.from(int.class, InputDevice.SOURCE_JOYSTICK),
                        ReflectionHelpers.ClassParameter.from(float.class, -1f),
                        ReflectionHelpers.ClassParameter.from(float.class, 1f),
                        ReflectionHelpers.ClassParameter.from(float.class, 0f),
                        ReflectionHelpers.ClassParameter.from(float.class, 0f),
                        ReflectionHelpers.ClassParameter.from(float.class, 0f));
            }
        }
        return input;
    }

    private SparseArray<InputDevice> shadowInputDevices() {
        InputManager im = (InputManager) app.getSystemService(Context.INPUT_SERVICE);
        if (im == null) return null;
        if (Build.VERSION.SDK_INT < Build.VERSION_CODES.UPSIDE_DOWN_CAKE) {
            return ReflectionHelpers.callInstanceMethod(shadowOf(im), "getInputDevices");
        }
        try {
            Object global = ReflectionHelpers.callStaticMethod(
                    Class.forName("android.hardware.input.InputManagerGlobal"), "getInstance");
            return ReflectionHelpers.callInstanceMethod(
                    org.robolectric.shadow.api.Shadow.extract(global), "getInputDevices");
        } catch (ClassNotFoundException e) {
            throw new AssertionError(e);
        }
    }

    private void clearInputDevices() {
        SparseArray<InputDevice> devices = shadowInputDevices();
        if (devices != null) {
            devices.clear();
        }
    }

    private void removeInputDevice(int id) {
        SparseArray<InputDevice> devices = shadowInputDevices();
        if (devices != null) {
            devices.remove(id);
        }
        assertNull("device must be removed from InputManager", InputDevice.getDevice(id));
    }

    @Before
    public void setUp() {
        ControllerMotors.reset();
        clearInputDevices();
        shadowOf(app).denyPermissions(Manifest.permission.BLUETOOTH_CONNECT);
    }

    @After
    public void tearDown() {
        if (controller != null) {
            controller.pause().stop().destroy();
            controller = null;
        }
        clearInputDevices();
        PreferenceManager.getDefaultSharedPreferences(app).edit().clear().commit();
        app.getSharedPreferences("BluetoothRumble", Context.MODE_PRIVATE).edit().clear().commit();
        UsbControllerPrompts.resetForTests(app);
    }

    private void addSteamBle() {
        InputDevice dev = makeDevice(21, SteamController2026Driver.VALVE_VENDOR_ID,
                SteamController2026Driver.PRODUCT_ID_BLE, "Steam Controller",
                InputDevice.SOURCE_KEYBOARD | InputDevice.SOURCE_MOUSE);
        shadowOf((InputManager) app.getSystemService(Context.INPUT_SERVICE)).addInputDevice(dev);
    }

    private void addXboxBt() {
        InputDevice dev = makeDevice(22, 0x045e, 0x0b13, "Xbox Wireless Controller",
                InputDevice.SOURCE_GAMEPAD | InputDevice.SOURCE_JOYSTICK);
        shadowOf((InputManager) app.getSystemService(Context.INPUT_SERVICE)).addInputDevice(dev);
    }

    private PcViewLifecycleTest.Library openLauncher() {
        controller = support.emptyScreen(new CountDownLatch(0));
        controller.windowFocusChanged(true);
        return controller.get();
    }

    @Test
    @Config(qualifiers = "w960dp-h540dp-land-television-night-xhdpi")
    public void tvConnectOutsideStreamShowsCardAndSwitchesToOpenSettingsWhenSilent() {
        shadowOf(app.getPackageManager()).setSystemFeature(PackageManager.FEATURE_LEANBACK, true);
        PcViewLifecycleTest.Library screen = openLauncher();
        BluetoothControllerPrompt prompt = screen.bluetoothControllerPromptForTest();
        assertNotNull(prompt);
        assertFalse(prompt.isShowing());

        // Bluetooth controller connects while user is on launcher.
        addSteamBle();
        prompt.onInputDeviceAdded(21);
        shadowOf(Looper.getMainLooper()).idle();

        assertTrue(prompt.isShowing());
        BluetoothPermissionCard card = prompt.card();
        assertEquals(screen.getString(R.string.bluetooth_controller_permission_body_tv),
                ((TextView) card.dialog().findViewById(android.R.id.message)).getText().toString());
        Button positive = card.dialog().getButton(DialogInterface.BUTTON_POSITIVE);
        assertEquals(screen.getString(R.string.bluetooth_controller_allow), positive.getText().toString());

        // Click Allow -> TV answers DENIED without showing a system dialog.
        positive.performClick();
        assertEquals(BluetoothControllerPrompt.REQUEST_BLUETOOTH_CONTROLLER,
                shadowOf(screen).getLastRequestedPermission().requestCode);
        screen.onRequestPermissionsResult(BluetoothControllerPrompt.REQUEST_BLUETOOTH_CONTROLLER,
                new String[] {Manifest.permission.BLUETOOTH_CONNECT},
                new int[] {PackageManager.PERMISSION_DENIED});

        assertTrue(card.isShowing());
        assertTrue(card.isOpenSettingsState());
        assertEquals(screen.getString(R.string.bluetooth_controller_open_settings), positive.getText().toString());

        positive.performClick();
        Intent opened = shadowOf(screen).getNextStartedActivity();
        assertNotNull(opened);
        assertEquals(Settings.ACTION_APPLICATION_DETAILS_SETTINGS, opened.getAction());

        // Returning after granting in Settings closes the card cleanly.
        shadowOf(app).grantPermissions(Manifest.permission.BLUETOOTH_CONNECT);
        controller.pause().resume();
        assertFalse(prompt.isShowing());
        assertFalse(BluetoothRumblePermission.wasDeniedWithoutPrompt(app));
    }

    @Test
    @Config(qualifiers = "w412dp-h915dp-port-night-xhdpi")
    public void notNowIsRememberedAndUnplugDismissesWithoutRemembering() {
        addSteamBle();
        PcViewLifecycleTest.Library screen = openLauncher();
        BluetoothControllerPrompt prompt = screen.bluetoothControllerPromptForTest();
        assertTrue(prompt.isShowing());

        // Controller disconnects while card is open -> dismisses without marking Not now.
        removeInputDevice(21);
        prompt.onInputDeviceRemoved(21);
        assertFalse(prompt.isShowing());
        assertTrue(BluetoothRumblePermission.mayAskForController(app));

        // Reconnect -> card returns; tap Not now -> remembered.
        addSteamBle();
        prompt.onInputDeviceAdded(21);
        assertTrue(prompt.isShowing());
        prompt.card().dialog().getButton(DialogInterface.BUTTON_NEGATIVE).performClick();
        assertFalse(prompt.isShowing());
        assertFalse(BluetoothRumblePermission.mayAskForController(app));

        // Re-evaluating or reconnecting never opens the card again.
        prompt.onInputDeviceAdded(21);
        assertFalse(prompt.isShowing());
        assertNull(shadowOf(screen).getLastRequestedPermission());
    }

    @Test
    @Config(qualifiers = "w412dp-h915dp-port-night-xhdpi")
    public void rotationInBetweenKeepsOpenCardAndOpenSettingsState() {
        addSteamBle();
        PcViewLifecycleTest.Library screen = openLauncher();
        BluetoothControllerPrompt prompt = screen.bluetoothControllerPromptForTest();
        assertTrue(prompt.isShowing());

        // Trigger silent denial so the card is in Open settings state.
        prompt.card().dialog().getButton(DialogInterface.BUTTON_POSITIVE).performClick();
        screen.onRequestPermissionsResult(BluetoothControllerPrompt.REQUEST_BLUETOOTH_CONTROLLER,
                new String[] {Manifest.permission.BLUETOOTH_CONNECT},
                new int[] {PackageManager.PERMISSION_DENIED});
        assertTrue(prompt.card().isOpenSettingsState());

        // Simulate rotation recreation via save/restore.
        Bundle saved = new Bundle();
        controller.saveInstanceState(saved);
        controller.pause().stop().destroy();
        controller = null;

        PcViewLifecycleTest.Library recreated = openLauncher();
        BluetoothControllerPrompt restored = new BluetoothControllerPrompt(recreated);
        restored.restore(saved);
        restored.resume();
        assertTrue("card must reopen after rotation", restored.isShowing());
        assertTrue("Open settings state must survive rotation", restored.card().isOpenSettingsState());
        restored.destroy();
    }

    @Test
    @Config(qualifiers = "w412dp-h915dp-port-night-xhdpi")
    public void pairingPinOpenWaitsUntilClosedThenOpensBluetoothCard() {
        PcViewLifecycleTest.Library screen = openLauncher();
        BluetoothControllerPrompt prompt = screen.bluetoothControllerPromptForTest();
        assertNotNull(prompt);

        // Pairing PIN dialog opens and takes window focus from the launcher page.
        AlertDialog pairing = PairingCinemaSheet.show(screen, "Living Room", "1234",
                R.string.pair_guide_enter, null, () -> {});
        controller.windowFocusChanged(false);
        assertTrue(pairing.isShowing());

        // Bluetooth controller connects while Pairing PIN is up: must wait, never stack.
        addSteamBle();
        prompt.onInputDeviceAdded(21);
        shadowOf(Looper.getMainLooper()).idle();
        assertFalse("Bluetooth card must not stack over Pairing PIN", prompt.isShowing());

        // Closing Pairing PIN returns window focus: Bluetooth card now appears cleanly.
        pairing.dismiss();
        controller.windowFocusChanged(true);
        shadowOf(Looper.getMainLooper()).idle();
        assertTrue("Bluetooth card must open once Pairing PIN closes", prompt.isShowing());
    }

    @Test
    @Config(qualifiers = "w412dp-h915dp-port-night-xhdpi")
    public void usbControllerPromptOpenBlocksBluetoothCardUntilClosed() {
        shadowOf(app.getPackageManager()).setSystemFeature(PackageManager.FEATURE_USB_HOST, true);
        UsbDevice ds = UsbPads.dualSense("/dev/bus/usb/001/002");
        shadowOf((UsbManager) app.getSystemService(Context.USB_SERVICE)).addOrUpdateUsbDevice(ds, false);
        PcViewLifecycleTest.Library screen = openLauncher();
        BluetoothControllerPrompt btPrompt = screen.bluetoothControllerPromptForTest();
        UsbControllerPromptHost usbPrompt = screen.usbControllerPromptForTest();
        shadowOf(Looper.getMainLooper()).idleFor(UsbTable.SETTLED_MS + 50, TimeUnit.MILLISECONDS);
        assertTrue("USB DualSense prompt should be open", usbPrompt.isShowing());

        // Connecting a Bluetooth controller while the USB prompt is open must wait.
        addSteamBle();
        btPrompt.onInputDeviceAdded(21);
        shadowOf(Looper.getMainLooper()).idle();
        assertFalse("Bluetooth card must not stack over USB controller prompt", btPrompt.isShowing());

        // Dismissing the USB prompt allows the waiting Bluetooth card to open.
        usbPrompt.dialog().getButton(DialogInterface.BUTTON_NEGATIVE).performClick();
        shadowOf(Looper.getMainLooper()).idle();
        assertFalse(usbPrompt.isShowing());
        assertTrue("Bluetooth card must open after USB prompt closes", btPrompt.isShowing());
    }

    @Test
    @Config(qualifiers = "w960dp-h540dp-land-television-night-xhdpi")
    public void android14TvDirectRumbleExplainsRestartRiskWhileSteamBleAloneKeepsGenericTvCopy() {
        if (!BuildConfig.BLUETOOTH_HID_RUMBLE) {
            return;
        }
        ControllerMotors.offered = 2;
        shadowOf(app.getPackageManager()).setSystemFeature(PackageManager.FEATURE_LEANBACK, true);
        addXboxBt();
        PcViewLifecycleTest.Library screen = openLauncher();
        BluetoothControllerPrompt prompt = screen.bluetoothControllerPromptForTest();
        assertTrue(prompt.isShowing());
        assertEquals(
                screen.getString(R.string.bluetooth_rumble_question_android14_tv,
                        screen.getString(R.string.controller_test_title)),
                ((TextView) prompt.card().dialog().findViewById(android.R.id.message)).getText().toString());
    }
}

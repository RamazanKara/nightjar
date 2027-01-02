/** When a stream asks for Android's permission for nearby devices, and that an answer ends the asking. */
package com.limelight;

import static org.junit.Assert.assertEquals;
import static org.junit.Assert.assertFalse;
import static org.junit.Assert.assertNotNull;
import static org.junit.Assert.assertNull;
import static org.junit.Assert.assertTrue;
import static org.robolectric.Shadows.shadowOf;

import android.Manifest;
import android.app.Application;
import android.content.ComponentName;
import android.content.Context;
import android.content.DialogInterface;
import android.content.Intent;
import android.hardware.input.InputManager;
import android.os.Looper;
import android.preference.PreferenceManager;
import android.view.InputDevice;
import android.view.MotionEvent;

import androidx.appcompat.app.AlertDialog;
import androidx.test.platform.app.InstrumentationRegistry;

import com.limelight.binding.input.BluetoothRumblePermission;
import com.limelight.binding.input.ControllerLights;
import com.limelight.binding.input.ControllerMotors;
import com.limelight.binding.input.driver.UsbDriverService;
import com.limelight.nvstream.NvConnection;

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

import java.util.ArrayList;
import java.util.concurrent.TimeUnit;

@RunWith(RobolectricTestRunner.class)
@Config(sdk = 34, application = Application.class,
        shadows = {PcViewLifecycleTest.NoNativeMoonBridge.class, ControllerMotors.class, ControllerLights.class},
        instrumentedPackages = "com.limelight.nvstream.jni")
public class GameBluetoothRumbleQuestionTest {
    private final Application app = RuntimeEnvironment.getApplication();
    private ActivityController<Game> screen;
    private Game game;
    private NvConnection real;

    @Before
    public void stream() {
        ControllerMotors.reset();
        UsbDriverService service = Robolectric.buildService(UsbDriverService.class).create().get();
        UsbDriverService.UsbDriverBinder driver = service.new UsbDriverBinder() {
            @Override public void start() {}
        };
        shadowOf(app).setComponentNameAndServiceForBindService(new ComponentName(app, UsbDriverService.class), driver);
        shadowOf(app).declareComponentUnbindable(
                new ComponentName("com.nvidia.blakepairing", "com.nvidia.blakepairing.AccessoryService"));
        shadowOf(app).denyPermissions(Manifest.permission.BLUETOOTH_CONNECT);
        InputDevice input = ShadowInputDevice.makeInputDeviceNamed("Xbox Wireless Controller");
        ReflectionHelpers.setField(input, "mId", 7);
        ReflectionHelpers.setField(input, "mVendorId", 0x045e);
        ReflectionHelpers.setField(input, "mProductId", 0x0b13);
        ReflectionHelpers.setField(input, "mIsExternal", true);
        ReflectionHelpers.setField(input, "mSources", InputDevice.SOURCE_GAMEPAD | InputDevice.SOURCE_JOYSTICK);
        ReflectionHelpers.setField(input, "mMotionRanges", new ArrayList<InputDevice.MotionRange>());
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
        shadowOf((InputManager) app.getSystemService(Context.INPUT_SERVICE)).addInputDevice(input);
        screen = Robolectric.buildActivity(Game.class, new Intent(app, Game.class)
                .putExtra(Game.EXTRA_HOST, "192.0.2.1").putExtra(Game.EXTRA_UNIQUEID, "device")
                .putExtra(Game.EXTRA_PC_UUID, "pc").putExtra(Game.EXTRA_APP_ID, 7)).create();
        game = screen.get();
        // Never requests BLUETOOTH_CONNECT at stream start for BT HID rumble.
        assertNull("must not ask during stream start", shadowOf(game).getLastRequestedPermission());
        // Without an H.264 decoder here the start ended in a dialog. A stream that shows its picture has none open.
        if (game.streamMenu != null) {
            game.streamMenu.dismiss();
            game.streamMenu = null;
        }
        idle(0);
        game.streamConnection.launchCurtain.end();
        real = game.conn;
        game.conn = new GameKeyboardOverlayTest.RecordingConnection() {
            @Override public boolean canSendControllerInput() { return true; }
        };
        game.connected = true;
        game.foreground = true;
        game.connectionStopThread = null;
        game.controllerHandler.prepareControllersForLaunch();
        idle(0);
        game.bluetoothRumbleQuestion.stop();
    }

    @After
    public void close() {
        game.conn = real;
        game.connected = false;
        if (!game.isDestroyed()) screen.destroy();
        PreferenceManager.getDefaultSharedPreferences(app).edit().clear().commit();
        app.getSharedPreferences("BluetoothRumble", Context.MODE_PRIVATE).edit().clear().commit();
    }

    private static void idle(long ms) {
        shadowOf(Looper.getMainLooper()).idleFor(ms, TimeUnit.MILLISECONDS);
    }

    private void press(int which) {
        idle(1500);
        ((AlertDialog) game.streamMenu).getButton(which).performClick();
        idle(1000);
    }

    @Test
    public void itComesOnlyOnceTheStreamHasPlayedForAMoment() {
        if (!BuildConfig.BLUETOOTH_HID_RUMBLE) {
            assertFalse(game.controllerHandler.rumbleNeedsBluetoothPermission());
            return;
        }
        assertTrue("the controller waits for it", game.controllerHandler.rumbleNeedsBluetoothPermission());
        game.askForBluetoothRumble();
        idle(4900);
        assertNull(game.streamMenu);
        idle(200);
        assertNotNull(game.streamMenu);
    }

    @Test
    public void aYesBringsAndroidsQuestionAndItsNoEndsTheAsking() {
        if (!BuildConfig.BLUETOOTH_HID_RUMBLE) {
            return;
        }
        game.askForBluetoothRumble();
        idle(5100);
        press(DialogInterface.BUTTON_POSITIVE);
        game.runWindowFocusActions.run();
        assertEquals(Game.REQUEST_BLUETOOTH_RUMBLE, shadowOf(game).getLastRequestedPermission().requestCode);
        game.onRequestPermissionsResult(Game.REQUEST_BLUETOOTH_RUMBLE,
                new String[] {Manifest.permission.BLUETOOTH_CONNECT}, new int[] {-1});
        assertNeverAgain();
    }

    @Test
    public void aNoIsKept() {
        if (!BuildConfig.BLUETOOTH_HID_RUMBLE) {
            return;
        }
        // A tap. On a controller, the press on a button nobody moved to may be meant for the game.
        InstrumentationRegistry.getInstrumentation().setInTouchMode(true);
        game.askForBluetoothRumble();
        idle(5100);
        press(DialogInterface.BUTTON_NEGATIVE);
        assertNull(shadowOf(game).getLastRequestedPermission());
        assertNeverAgain();
    }

    private void assertNeverAgain() {
        assertFalse(BluetoothRumblePermission.mayAsk(game));
        new GameBluetoothRumbleQuestion(game).streamStarts();
        new GameBluetoothRumbleQuestion(game).ask();
        idle(10_000);
        assertNull(game.streamMenu);
    }

    @Test
    public void itWaitsWhileTheStreamMenuIsOpen() {
        if (!BuildConfig.BLUETOOTH_HID_RUMBLE) {
            return;
        }
        game.streamMenu = new android.app.Dialog(game);
        game.askForBluetoothRumble();
        idle(20_000);
        assertFalse(game.streamMenu instanceof AlertDialog);
        game.streamMenu = null;
        idle(4100);
        assertNotNull(game.streamMenu);
    }

    @Test
    public void theEndOfTheConnectionTakesItBack() {
        game.askForBluetoothRumble();
        game.bluetoothRumbleQuestion.stop();
        idle(10_000);
        assertNull(game.streamMenu);
    }

    @Test
    public void grantedInSettingsWhileStreamIsOpenActivatesOnResume() {
        if (!BuildConfig.BLUETOOTH_HID_RUMBLE) {
            return;
        }
        assertTrue(game.controllerHandler.rumbleNeedsBluetoothPermission());
        // Silent refusal without dialog marks deniedWithoutPrompt.
        game.btRumblePermissionInFlight = true;
        game.btRumbleLeftForeground = false;
        game.onRequestPermissionsResult(Game.REQUEST_BLUETOOTH_RUMBLE,
                new String[] {Manifest.permission.BLUETOOTH_CONNECT},
                new int[] {android.content.pm.PackageManager.PERMISSION_DENIED});
        assertTrue(BluetoothRumblePermission.wasDeniedWithoutPrompt(app));

        // User enables Nearby devices in Android Settings and returns to the live stream.
        shadowOf(app).grantPermissions(Manifest.permission.BLUETOOTH_CONNECT);
        game.lifecycle.onResume();
        assertFalse(game.controllerHandler.rumbleNeedsBluetoothPermission());
        assertFalse(BluetoothRumblePermission.wasDeniedWithoutPrompt(app));
    }

    @Test
    public void android14TvWithAndroidVibratorUsesTvBoxQuestionAndKeepsPacedWayAfterNo() {
        if (!BuildConfig.BLUETOOTH_HID_RUMBLE) {
            return;
        }
        screen.destroy();
        ControllerMotors.reset();
        ControllerMotors.offered = 2;
        shadowOf(app.getPackageManager()).setSystemFeature(android.content.pm.PackageManager.FEATURE_LEANBACK, true);
        shadowOf(app).denyPermissions(Manifest.permission.BLUETOOTH_CONNECT);
        screen = Robolectric.buildActivity(Game.class, new Intent(app, Game.class)
                .putExtra(Game.EXTRA_HOST, "192.0.2.1").putExtra(Game.EXTRA_UNIQUEID, "device")
                .putExtra(Game.EXTRA_PC_UUID, "pc").putExtra(Game.EXTRA_APP_ID, 7)).create();
        game = screen.get();
        assertNull("must not ask during stream start", shadowOf(game).getLastRequestedPermission());
        if (game.streamMenu != null) {
            game.streamMenu.dismiss();
            game.streamMenu = null;
        }
        idle(0);
        game.streamConnection.launchCurtain.end();
        real = game.conn;
        game.conn = new GameKeyboardOverlayTest.RecordingConnection() {
            @Override public boolean canSendControllerInput() { return true; }
        };
        game.connected = true;
        game.foreground = true;
        game.connectionStopThread = null;
        game.controllerHandler.prepareControllersForLaunch();
        idle(0);
        assertTrue(game.controllerHandler.rumbleNeedsBluetoothPermission());
        assertTrue(ReflectionHelpers.getField(game.controllerHandler, "throttleInputRumble"));

        InstrumentationRegistry.getInstrumentation().setInTouchMode(true);
        game.askForBluetoothRumble();
        idle(4900);
        assertNull(game.streamMenu);
        idle(200);
        assertNotNull(game.streamMenu);
        String expected = game.getString(R.string.bluetooth_rumble_question_android14_tv,
                game.getString(R.string.controller_test_title));
        String shownText = ((android.widget.TextView) ((AlertDialog) game.streamMenu)
                .findViewById(android.R.id.message)).getText().toString();
        assertEquals(expected, shownText);

        press(DialogInterface.BUTTON_NEGATIVE);
        assertNeverAgain();
        assertTrue(ReflectionHelpers.getField(game.controllerHandler, "throttleInputRumble"));
    }

    @Test
    public void realStreamStartOnAndroid14TvWithPermissionStartsBtHidCompanion() {
        if (!BuildConfig.BLUETOOTH_HID_RUMBLE) {
            return;
        }
        screen.destroy();
        ControllerMotors.reset();
        ControllerMotors.offered = 2;
        shadowOf(app.getPackageManager()).setSystemFeature(android.content.pm.PackageManager.FEATURE_LEANBACK, true);
        shadowOf(app).grantPermissions(Manifest.permission.BLUETOOTH_CONNECT);
        screen = Robolectric.buildActivity(Game.class, new Intent(app, Game.class)
                .putExtra(Game.EXTRA_HOST, "192.0.2.1").putExtra(Game.EXTRA_UNIQUEID, "device")
                .putExtra(Game.EXTRA_PC_UUID, "pc").putExtra(Game.EXTRA_APP_ID, 7)).create();
        game = screen.get();
        if (game.streamMenu != null) {
            game.streamMenu.dismiss();
            game.streamMenu = null;
        }
        assertNotNull("real stream start must create btHidRumbleCompanion", game.btHidRumbleCompanion);
        assertNotNull("real stream start must start btHidRumbleCompanion worker",
                com.limelight.binding.input.haptics.FakeBtHidTransport.workerLooper(game.btHidRumbleCompanion));
        assertFalse(game.controllerHandler.rumbleNeedsBluetoothPermission());
    }
}

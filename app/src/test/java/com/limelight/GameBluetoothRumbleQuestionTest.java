/**
 * Stream-start Bluetooth controller Nearby devices card: asks at stream start, never mid-game,
 * updates in place to Open settings if Android shows no dialog, remembers Not now, survives
 * rotation, and dismisses if the controller disconnects while open.
 */
package com.limelight;

import static org.junit.Assert.assertEquals;
import static org.junit.Assert.assertFalse;
import static org.junit.Assert.assertNotNull;
import static org.junit.Assert.assertNull;
import static org.junit.Assert.assertSame;
import static org.junit.Assert.assertTrue;
import static org.robolectric.Shadows.shadowOf;

import android.Manifest;
import android.app.Application;
import android.content.ComponentName;
import android.content.Context;
import android.content.DialogInterface;
import android.content.Intent;
import android.content.pm.PackageManager;
import android.content.res.Configuration;
import android.hardware.input.InputManager;
import android.media.MediaCodecInfo.CodecCapabilities;
import android.media.MediaCodecInfo.CodecProfileLevel;
import android.media.MediaFormat;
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

import com.limelight.binding.input.BluetoothRumblePermission;
import com.limelight.binding.input.ControllerLights;
import com.limelight.binding.input.ControllerMotors;
import com.limelight.binding.input.driver.SteamController2026Driver;
import com.limelight.binding.input.driver.UsbDriverService;
import com.limelight.binding.video.MediaCodecHelper;
import com.limelight.nvstream.NvConnection;
import com.limelight.nvstream.http.NvApp;
import com.limelight.preferences.PreferenceConfiguration;
import com.limelight.ui.BluetoothPermissionCard;

import org.junit.After;
import org.junit.Before;
import org.junit.Test;
import org.junit.runner.RunWith;
import org.robolectric.Robolectric;
import org.robolectric.RobolectricTestRunner;
import org.robolectric.RuntimeEnvironment;
import org.robolectric.android.controller.ActivityController;
import org.robolectric.annotation.Config;
import org.robolectric.shadows.MediaCodecInfoBuilder;
import org.robolectric.shadows.MediaCodecInfoBuilder.CodecCapabilitiesBuilder;
import org.robolectric.shadows.ShadowInputDevice;
import org.robolectric.shadows.ShadowMediaCodecList;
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

    private Intent streamIntent() {
        return new Intent(app, Game.class)
                .putExtra(Game.EXTRA_HOST, "192.0.2.1").putExtra(Game.EXTRA_UNIQUEID, "device")
                .putExtra(Game.EXTRA_PC_UUID, "pc").putExtra(Game.EXTRA_APP_ID, 7);
    }

    @Before
    public void setUp() {
        ControllerMotors.reset();
        clearInputDevices();
        MediaCodecHelper.forgetCodecList();
        ShadowMediaCodecList.reset();
        CodecProfileLevel high = new CodecProfileLevel();
        high.profile = CodecProfileLevel.AVCProfileHigh;
        ShadowMediaCodecList.addCodec(MediaCodecInfoBuilder.newBuilder().setName("c2.test.avc.decoder")
                .setIsHardwareAccelerated(true).setCapabilities(CodecCapabilitiesBuilder.newBuilder()
                        .setMediaFormat(MediaFormat.createVideoFormat("video/avc", 1920, 1080))
                        .setProfileLevels(new CodecProfileLevel[] {high})
                        .setColorFormats(new int[] {CodecCapabilities.COLOR_FormatYUV420Flexible}).build()).build());
        UsbDriverService service = Robolectric.buildService(UsbDriverService.class).create().get();
        UsbDriverService.UsbDriverBinder driver = service.new UsbDriverBinder() {
            @Override public void start() {}
        };
        shadowOf(app).setComponentNameAndServiceForBindService(new ComponentName(app, UsbDriverService.class), driver);
        shadowOf(app).declareComponentUnbindable(
                new ComponentName("com.nvidia.blakepairing", "com.nvidia.blakepairing.AccessoryService"));
        shadowOf(app).denyPermissions(Manifest.permission.BLUETOOTH_CONNECT);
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

    private void startStream(Bundle savedState) {
        screen = Robolectric.buildActivity(Game.class, streamIntent()).create(savedState);
        game = screen.get();
        BluetoothPermissionCard btCard = game.bluetoothRumbleQuestion.card();
        if (game.streamMenu != null && (btCard == null || game.streamMenu != btCard.dialog())) {
            game.streamMenu.dismiss();
            game.streamMenu = null;
        }
        idle(0);
        game.streamConnection.launchCurtain.end();
        real = game.conn;
        game.conn = new GameKeyboardOverlayTest.RecordingConnection() {
            @Override public boolean canSendControllerInput() { return true; }
        };
        game.foreground = true;
        game.connectionStopThread = null;
    }

    private void addXboxBt() {
        InputDevice input = makeDevice(7, 0x045e, 0x0b13, "Xbox Wireless Controller",
                InputDevice.SOURCE_GAMEPAD | InputDevice.SOURCE_JOYSTICK);
        shadowOf((InputManager) app.getSystemService(Context.INPUT_SERVICE)).addInputDevice(input);
    }

    private void addSteamControllerBle() {
        InputDevice input = makeDevice(9, SteamController2026Driver.VALVE_VENDOR_ID,
                SteamController2026Driver.PRODUCT_ID_BLE, "Steam Controller",
                InputDevice.SOURCE_KEYBOARD | InputDevice.SOURCE_MOUSE);
        shadowOf((InputManager) app.getSystemService(Context.INPUT_SERVICE)).addInputDevice(input);
    }

    @After
    public void close() {
        if (game != null) {
            game.conn = real;
            game.connected = false;
            if (!game.isDestroyed()) screen.destroy();
        }
        clearInputDevices();
        ShadowMediaCodecList.reset();
        MediaCodecHelper.forgetCodecList();
        PreferenceManager.getDefaultSharedPreferences(app).edit().clear().commit();
        app.getSharedPreferences("BluetoothRumble", Context.MODE_PRIVATE).edit().clear().commit();
    }

    private static void idle(long ms) {
        shadowOf(Looper.getMainLooper()).idleFor(ms, TimeUnit.MILLISECONDS);
    }

    @Test
    public void showsOneCardAtStreamStartAndUpdatesToOpenSettingsOnSilentTvDenial() {
        shadowOf(app.getPackageManager()).setSystemFeature(PackageManager.FEATURE_LEANBACK, true);
        addSteamControllerBle();
        startStream(null);
        BluetoothPermissionCard card = game.bluetoothRumbleQuestion.card();
        assertNotNull("card must show at stream start", card);
        assertTrue(card.isShowing());
        AlertDialog dialog = card.dialog();
        assertSame("card must route through showStreamDialog", dialog, game.streamMenu);
        assertEquals(game.getString(R.string.bluetooth_controller_permission_body_tv),
                ((TextView) dialog.findViewById(android.R.id.message)).getText().toString());
        Button positive = dialog.getButton(DialogInterface.BUTTON_POSITIVE);
        Button negative = dialog.getButton(DialogInterface.BUTTON_NEGATIVE);
        assertEquals(game.getString(R.string.bluetooth_controller_allow), positive.getText().toString());
        assertFalse("initial focus over a stream must not start on Allow", positive.isFocusedByDefault());
        assertTrue("initial focus over a stream must start on Not now", negative.isFocusedByDefault());

        // Tap Allow -> requests BLUETOOTH_CONNECT without closing the card.
        positive.performClick();
        assertNotNull(shadowOf(game).getLastRequestedPermission());
        assertEquals(Game.REQUEST_BLUETOOTH_RUMBLE, shadowOf(game).getLastRequestedPermission().requestCode);
        assertTrue("card stays open while waiting for permission result", card.isShowing());

        // TV silently denies without showing any system dialog (no window focus loss).
        game.onRequestPermissionsResult(Game.REQUEST_BLUETOOTH_RUMBLE,
                new String[] {Manifest.permission.BLUETOOTH_CONNECT},
                new int[] {PackageManager.PERMISSION_DENIED});
        assertTrue(BluetoothRumblePermission.wasDeniedWithoutPrompt(app));
        assertTrue("same card stays open after silent TV denial", card.isShowing());
        assertTrue(card.isOpenSettingsState());
        assertEquals(game.getString(R.string.bluetooth_controller_open_settings), positive.getText().toString());

        // Tapping Open settings opens app details settings page.
        positive.performClick();
        Intent opened = shadowOf(game).getNextStartedActivity();
        assertNotNull(opened);
        assertEquals(Settings.ACTION_APPLICATION_DETAILS_SETTINGS, opened.getAction());
    }

    @Test
    public void neverAsksInTheMiddleOfARunningGame() {
        startStream(null);
        assertNull("no controller at start, no card", game.bluetoothRumbleQuestion.card());
        game.connected = true;
        // Controller connects after the game is already running.
        addSteamControllerBle();
        addXboxBt();
        game.askForBluetoothRumble();
        game.bluetoothRumbleQuestion.onStreamStart();
        idle(10_000);
        assertNull("must never interrupt a running game", game.bluetoothRumbleQuestion.card());
        assertNull("must never request permission mid-game", shadowOf(game).getLastRequestedPermission());
    }

    @Test
    public void notNowIsRememberedAndNeverRepeats() {
        addSteamControllerBle();
        startStream(null);
        BluetoothPermissionCard card = game.bluetoothRumbleQuestion.card();
        assertNotNull(card);
        card.dialog().getButton(DialogInterface.BUTTON_NEGATIVE).performClick();
        assertFalse(card.isShowing());
        assertFalse(BluetoothRumblePermission.mayAskForController(app));
        assertNull(shadowOf(game).getLastRequestedPermission());

        // Next stream does not ask again.
        screen.destroy();
        game = null;
        startStream(null);
        assertNull(game.bluetoothRumbleQuestion.card());
    }

    @Test
    public void unpluggingControllerWhileCardIsOpenDismissesWithoutRememberingNotNow() {
        addSteamControllerBle();
        startStream(null);
        BluetoothPermissionCard card = game.bluetoothRumbleQuestion.card();
        assertNotNull(card);
        assertTrue(card.isShowing());

        removeInputDevice(9);
        game.bluetoothRumbleQuestion.onInputDeviceRemoved(9);
        assertFalse("unplug must dismiss open card", card.isShowing());
        assertTrue("unplug must not count as Not now", BluetoothRumblePermission.mayAskForController(app));
    }

    @Test
    public void rotationPreservesOpenSettingsState() {
        addSteamControllerBle();
        startStream(null);
        BluetoothPermissionCard card = game.bluetoothRumbleQuestion.card();
        assertNotNull(card);
        card.dialog().getButton(DialogInterface.BUTTON_POSITIVE).performClick();
        game.onRequestPermissionsResult(Game.REQUEST_BLUETOOTH_RUMBLE,
                new String[] {Manifest.permission.BLUETOOTH_CONNECT},
                new int[] {PackageManager.PERMISSION_DENIED});
        assertTrue(card.isOpenSettingsState());

        // Game handles rotation in-place via configChanges: the open card stays in Open settings state.
        Configuration rotated = new Configuration(game.getResources().getConfiguration());
        rotated.orientation = rotated.orientation == Configuration.ORIENTATION_LANDSCAPE
                ? Configuration.ORIENTATION_PORTRAIT
                : Configuration.ORIENTATION_LANDSCAPE;
        screen.configurationChange(rotated);

        BluetoothPermissionCard afterRotate = game.bluetoothRumbleQuestion.card();
        assertNotNull("card must stay open across rotation", afterRotate);
        assertTrue(afterRotate.isShowing());
        assertTrue("Open settings state must survive rotation", afterRotate.isOpenSettingsState());
        assertEquals(game.getString(R.string.bluetooth_controller_open_settings),
                afterRotate.dialog().getButton(DialogInterface.BUTTON_POSITIVE).getText().toString());

        // Also verify saved state round-trips cleanly if restored on a fresh question instance.
        Bundle state = new Bundle();
        game.bluetoothRumbleQuestion.save(state);
        game.bluetoothRumbleQuestion.stop();
        idle(0);
        GameBluetoothRumbleQuestion restored = new GameBluetoothRumbleQuestion(game);
        restored.restore(state);
        restored.onStreamStart();
        assertNotNull(restored.card());
        assertTrue(restored.card().isOpenSettingsState());
        restored.stop();
    }

    @Test
    public void grantedInSettingsWhileStreamIsOpenActivatesOnResume() {
        addXboxBt();
        startStream(null);
        if (!BuildConfig.BLUETOOTH_HID_RUMBLE) {
            return;
        }
        game.connected = true;
        game.controllerHandler.prepareControllersForLaunch();
        idle(0);
        assertTrue(game.controllerHandler.rumbleNeedsBluetoothPermission());

        BluetoothPermissionCard card = game.bluetoothRumbleQuestion.card();
        assertNotNull(card);
        card.dialog().getButton(DialogInterface.BUTTON_POSITIVE).performClick();
        game.onRequestPermissionsResult(Game.REQUEST_BLUETOOTH_RUMBLE,
                new String[] {Manifest.permission.BLUETOOTH_CONNECT},
                new int[] {PackageManager.PERMISSION_DENIED});
        assertTrue(BluetoothRumblePermission.wasDeniedWithoutPrompt(app));
        assertTrue(card.isOpenSettingsState());

        shadowOf(app).grantPermissions(Manifest.permission.BLUETOOTH_CONNECT);
        game.lifecycle.onResume();
        assertFalse(card.isShowing());
        assertFalse(game.controllerHandler.rumbleNeedsBluetoothPermission());
        assertFalse(BluetoothRumblePermission.wasDeniedWithoutPrompt(app));
    }

    @Test
    public void android14TvWithAndroidVibratorAsksAtStreamStartAndKeepsPacedWayAfterNotNow() {
        ControllerMotors.reset();
        ControllerMotors.offered = 2;
        shadowOf(app.getPackageManager()).setSystemFeature(PackageManager.FEATURE_LEANBACK, true);
        addXboxBt();
        startStream(null);
        if (!BuildConfig.BLUETOOTH_HID_RUMBLE) {
            return;
        }
        BluetoothPermissionCard card = game.bluetoothRumbleQuestion.card();
        assertNotNull("card must appear at stream start on Android 14 TV", card);
        assertEquals(
                game.getString(R.string.bluetooth_rumble_question_android14_tv,
                        game.getString(R.string.controller_test_title)),
                ((TextView) card.dialog().findViewById(android.R.id.message)).getText().toString());
        assertFalse("initial focus over a stream must not start on Allow",
                card.dialog().getButton(DialogInterface.BUTTON_POSITIVE).isFocusedByDefault());
        assertTrue("initial focus over a stream must start on Not now",
                card.dialog().getButton(DialogInterface.BUTTON_NEGATIVE).isFocusedByDefault());
        card.dialog().getButton(DialogInterface.BUTTON_NEGATIVE).performClick();
        assertFalse(BluetoothRumblePermission.mayAskForController(app));

        game.connected = true;
        game.controllerHandler.prepareControllersForLaunch();
        idle(0);
        assertTrue(ReflectionHelpers.getField(game.controllerHandler, "throttleInputRumble"));
    }

    @Test
    public void realStreamStartOnAndroid14TvWithPermissionStartsBtHidCompanion() {
        if (!BuildConfig.BLUETOOTH_HID_RUMBLE) {
            return;
        }
        ControllerMotors.reset();
        ControllerMotors.offered = 2;
        shadowOf(app.getPackageManager()).setSystemFeature(PackageManager.FEATURE_LEANBACK, true);
        shadowOf(app).grantPermissions(Manifest.permission.BLUETOOTH_CONNECT);
        addXboxBt();
        startStream(null);
        assertNotNull("real stream start must create btHidRumbleCompanion", game.btHidRumbleCompanion);
        assertNotNull("real stream start must start btHidRumbleCompanion worker",
                com.limelight.binding.input.haptics.FakeBtHidTransport.workerLooper(game.btHidRumbleCompanion));
        assertNull("no card when permission is already granted", game.bluetoothRumbleQuestion.card());
    }

    @Test
    public void usbSteamControllerDoesNotTriggerBluetoothPermissionCard() {
        InputDevice usbSteam = makeDevice(11, SteamController2026Driver.VALVE_VENDOR_ID,
                SteamController2026Driver.PRODUCT_ID_USB, "Steam Controller",
                InputDevice.SOURCE_KEYBOARD | InputDevice.SOURCE_MOUSE);
        shadowOf((InputManager) app.getSystemService(Context.INPUT_SERVICE)).addInputDevice(usbSteam);
        startStream(null);
        assertNull("USB Steam Controller must not ask for Bluetooth permission",
                game.bluetoothRumbleQuestion.card());
    }

    @Test
    public void controlCenterDoesNotStackOverOpenBluetoothCard() {
        addSteamControllerBle();
        startStream(null);
        BluetoothPermissionCard card = game.bluetoothRumbleQuestion.card();
        assertNotNull(card);
        assertTrue(card.isShowing());
        assertSame(card.dialog(), game.streamMenu);

        game.connected = true;
        game.showStreamMenu();
        assertFalse("Control Center must not stack over open Bluetooth card",
                game.menuActions.streamMenuOpen());
        assertSame(card.dialog(), game.streamMenu);
        assertTrue(card.isShowing());

        // Closing the card frees streamMenu so Control Center can open normally.
        card.dialog().getButton(DialogInterface.BUTTON_NEGATIVE).performClick();
        idle(0);
        assertNull(game.streamMenu);
        game.showStreamMenu();
        assertTrue("Control Center opens once Bluetooth card is closed",
                game.menuActions.streamMenuOpen());
    }

    @Test
    public void startupFailureReplacesOpenBluetoothCardInsteadOfStacking() {
        addSteamControllerBle();
        startStream(null);
        BluetoothPermissionCard card = game.bluetoothRumbleQuestion.card();
        assertNotNull(card);
        assertTrue(card.isShowing());

        game.streamRecovery.showStartupFailure("Connection refused", false, false);
        idle(0);
        assertFalse("startup failure must replace open Bluetooth card", card.isShowing());
        assertNull("Bluetooth question must clear card when replaced", game.bluetoothRumbleQuestion.card());
        assertNotNull("startup failure dialog must own streamMenu", game.streamMenu);
        assertTrue(game.streamMenu.isShowing());
        assertTrue("replacing card with failure must not mark Not now",
                BluetoothRumblePermission.mayAskForController(app));
    }

    @Test
    public void splitSideNeverOpensBluetoothCard() {
        addSteamControllerBle();
        SplitSideStateTest.Side side = Robolectric.buildActivity(SplitSideStateTest.Side.class).get();
        side.setTheme(R.style.AppTheme);
        side.prefConfig = new PreferenceConfiguration();
        side.app = new NvApp("Game", 73, false);
        side.bluetoothRumbleQuestion.onStreamStart();
        assertNull("GameSplitSide must never open the Bluetooth permission card",
                side.bluetoothRumbleQuestion.card());
        assertNull(side.streamMenu);
    }
}

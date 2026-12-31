/** Which wired Xbox controllers Nightjar runs during a stream so that they vibrate, and how Android gets them back. */
package com.limelight.binding.input.driver;

import android.app.Application;
import android.app.PendingIntent;
import android.content.Context;
import android.content.Intent;
import android.hardware.input.InputManager;
import android.hardware.usb.UsbConstants;
import android.hardware.usb.UsbDevice;
import android.hardware.usb.UsbDeviceConnection;
import android.hardware.usb.UsbManager;
import android.os.VibratorManager;
import android.util.SparseArray;
import android.view.InputDevice;

import com.limelight.LimeLog;
import com.limelight.PcViewLifecycleTest;
import com.limelight.R;
import com.limelight.binding.input.ControllerButtonMap;
import com.limelight.nvstream.input.ControllerPacket;
import com.limelight.preferences.PreferenceConfiguration;

import org.junit.After;
import org.junit.Before;
import org.junit.Test;
import org.junit.runner.RunWith;
import org.robolectric.Robolectric;
import org.robolectric.RobolectricTestRunner;
import org.robolectric.RuntimeEnvironment;
import org.robolectric.android.controller.ServiceController;
import org.robolectric.annotation.Config;
import org.robolectric.annotation.Implementation;
import org.robolectric.annotation.Implements;
import org.robolectric.shadow.api.Shadow;
import org.robolectric.shadows.ShadowInputDevice;
import org.robolectric.shadows.ShadowToast;
import org.robolectric.shadows.ShadowUsbManager;
import org.robolectric.util.ReflectionHelpers;

import java.nio.ByteBuffer;
import java.nio.ByteOrder;
import java.util.ArrayList;
import java.util.Collections;
import java.util.List;
import java.util.Map;
import java.util.Set;
import java.util.concurrent.ConcurrentHashMap;
import java.util.concurrent.CopyOnWriteArrayList;
import java.util.concurrent.TimeUnit;

import static com.limelight.binding.input.driver.UsbPads.endpoint;
import static com.limelight.binding.input.driver.UsbPads.usbInterface;
import static org.junit.Assert.assertArrayEquals;
import static org.junit.Assert.assertEquals;
import static org.junit.Assert.assertFalse;
import static org.junit.Assert.assertNull;
import static org.junit.Assert.assertTrue;
import static org.robolectric.Shadows.shadowOf;

@RunWith(RobolectricTestRunner.class)
@Config(sdk = 33, application = Application.class,
        shadows = {UsbPads.Connection.class, UsbPads.DeviceIdShadow.class, WiredXboxRumbleTest.Motors.class,
                WiredXboxRumbleTest.AskedUsb.class, WiredXboxRumbleTest.Paddles.class},
        instrumentedPackages = "com.limelight.nvstream.jni")
public class WiredXboxRumbleTest {
    private static final int VENDOR = 0x045e, PRODUCT = 0x02ea, ELITE = 0x0b00, SERIES = 0x0b12;
    private static final String NAME = "/dev/bus/usb/001/021";

    private final Application app = RuntimeEnvironment.getApplication();
    private final UsbPads.Recorder listener = new UsbPads.Recorder();
    private final List<UsbDevice> questions = new ArrayList<>();
    private final PreferenceConfiguration config = new PreferenceConfiguration();
    private ServiceController<UsbDriverService> service;
    private UsbDriverService.UsbDriverBinder stream;

    /** What Android says about a controller's motors from Android 12 on. */
    @Implements(className = "android.hardware.input.InputDeviceVibratorManager")
    public static class Motors {
        static final Map<Object, int[]> ids = new ConcurrentHashMap<>();
        @org.robolectric.annotation.RealObject private Object real;

        @Implementation protected int[] getVibratorIds() { return ids.get(real); }
    }

    @Implements(UsbManager.class)
    public static class AskedUsb extends ShadowUsbManager {
        static final List<String> asked = new CopyOnWriteArrayList<>();

        @Implementation protected void requestPermission(UsbDevice device, PendingIntent answer) {
            asked.add(device.getDeviceName());
        }
    }

    @Implements(value = com.limelight.nvstream.jni.MoonBridge.class, isInAndroidSdk = false)
    public static class Paddles extends PcViewLifecycleTest.NoNativeMoonBridge {
        @Implementation protected static boolean guessControllerHasPaddles(int vendorId, int productId) {
            return productId == ELITE;
        }
    }

    @Before
    public void setUp() {
        UsbPads.Connection.reset();
        // A controller at rest: its reads end with a packet that says nothing.
        UsbPads.Connection.sendIdleReports();
        Motors.ids.clear();
        AskedUsb.asked.clear();
        config.usbDriver = true;
        android.preference.PreferenceManager.getDefaultSharedPreferences(app).edit()
                .putBoolean("checkbox_usb_driver", true).commit();
    }

    @After
    public void tearDown() throws Exception {
        if (service != null) service.destroy();
        // Unplugged, nobody waits for it any more.
        for (UsbDevice pad : new ArrayList<>(usb().getDeviceList().values())) shadowOf(usb()).removeUsbDevice(pad);
        UsbDriverService.awaitDeviceRelease(xbox(NAME, PRODUCT), 3000);
        UsbPads.await(() -> watched().isEmpty());
    }

    // Which controllers it is about.

    @Test
    public void onlyAControllerAndroidRunsWithoutVibrationIsMeant() throws Exception {
        UsbDevice pad = plugIn(xbox(NAME, PRODUCT), true);
        assertFalse("Android doesn't list it: the USB driver has it anyway", applies(pad));
        list(5, PRODUCT);
        assertTrue(applies(pad));
        list(6, PRODUCT, 0, 1);
        assertFalse("another entry of it vibrates", applies(pad));
    }

    @Test
    public void theUsbDriversOwnSwitchesDecideFirst() throws Exception {
        UsbDevice pad = plugIn(xbox(NAME, PRODUCT), true);
        list(5, PRODUCT);
        config.usbDriver = false;
        assertFalse(applies(pad));
        config.usbDriver = true;
        config.bindAllUsb = true;
        assertFalse(applies(pad));
    }

    @Test
    public void aControllerForwardedToThePcByItselfIsNotMeant() throws Exception {
        UsbDevice pad = plugIn(xbox(NAME, PRODUCT), true);
        list(5, PRODUCT);
        app.getSharedPreferences("usb_forwarding", Context.MODE_PRIVATE).edit()
                .putStringSet("auto", Collections.singleton("045e:02ea")).commit();
        assertFalse(applies(pad));
        config.usbAutoForwarding = false;
        assertTrue(applies(pad));
    }

    @Test
    public void nothingAControllerCanDoGetsLostWithoutAsking() throws Exception {
        UsbDevice elite = plugIn(xbox(NAME, ELITE), true);
        list(5, ELITE);
        assertFalse("paddles", applies(elite));
        UsbDevice sounds = plugIn(UsbPads.device("/dev/bus/usb/001/022", VENDOR, PRODUCT,
                usbInterface(0, UsbConstants.USB_CLASS_VENDOR_SPEC, 71, 208, endpoint(0x81, 64), endpoint(0x01, 64)),
                usbInterface(1, UsbConstants.USB_CLASS_AUDIO, 1, 0)), true);
        InputDevice shown = list(6, PRODUCT);
        assertFalse("sound", applies(sounds));
        assertTrue("Controller test says how it vibrates all the same", WiredXboxRumble.needsAlwaysUsb(app, usb(), shown, config));
        assertNull(WiredXboxRumble.find(app, usb(), shown, config));
    }

    @Test
    public void aMappedButtonOnlyAndroidReportsKeepsTheControllerWithAndroid() throws Exception {
        UsbDevice pad = plugIn(xbox(NAME, PRODUCT), true);
        list(5, PRODUCT);
        String key = ControllerButtonMap.deviceKey(VENDOR, PRODUCT, null);
        ControllerButtonMap map = new ControllerButtonMap();
        map.put(android.view.KeyEvent.KEYCODE_BUTTON_A, android.view.KeyEvent.KEYCODE_BUTTON_B);
        map.save(app, key);
        assertTrue("both ways play it alike", applies(pad));
        map.put(android.view.KeyEvent.KEYCODE_BUTTON_C, android.view.KeyEvent.KEYCODE_BUTTON_X);
        map.save(app, key);
        assertFalse(applies(pad));

        new ControllerButtonMap().save(app, key);
        assertTrue(applies(pad));
        android.content.SharedPreferences layers = app.getSharedPreferences("ControllerMapLayers", Context.MODE_PRIVATE);
        layers.edit().putString("pc/uuid:game", "{\"" + key + "\":{\"b" + android.view.KeyEvent.KEYCODE_BUTTON_C + "\":"
                + android.view.KeyEvent.KEYCODE_BUTTON_X + "}}").commit();
        assertFalse("one game's remap needs Android's way too", applies(pad));
        layers.edit().clear().commit();
    }

    @Test
    public void aShareButtonOnlyAndroidReadsKeepsTheControllerWithAndroid() throws Exception {
        UsbDevice pad = plugIn(xbox(NAME, PRODUCT), true);
        UsbDevice known = plugIn(xbox("/dev/bus/usb/001/024", SERIES), true);
        list(5, PRODUCT);
        list(6, SERIES);
        assertTrue(applies(pad));
        InputManager input = (InputManager) app.getSystemService(Context.INPUT_SERVICE);
        shadowOf(input).addInputDeviceKeys(5, new int[] {android.view.KeyEvent.KEYCODE_MEDIA_RECORD});
        shadowOf(input).addInputDeviceKeys(6, new int[] {android.view.KeyEvent.KEYCODE_MEDIA_RECORD});
        assertFalse("our driver doesn't know where this model sends it", applies(pad));
        assertTrue("it does for this one", applies(known));
    }

    // The stream asks once, and takes the controller only after a yes.

    @Test
    public void theStreamAsksAndTakesNothingBeforeTheAnswer() throws Exception {
        UsbDevice pad = plugIn(xbox(NAME, PRODUCT), true);
        list(5, PRODUCT);
        UsbDriverService.UsbDriverBinder binder = stream();
        assertEquals(Collections.singletonList(pad), questions);
        settle();
        assertEquals(0, UsbPads.Connection.claims.get());

        WiredXboxRumble.remember(app, pad, true);
        binder.rumbleAnswered();
        UsbPads.await(() -> listener.has("added"));
        assertEquals(1, UsbPads.Connection.claims.get());
        assertEquals("asked once", 1, questions.size());
    }

    @Test
    public void aYesIsForEveryAttachedControllerOfThatModel() throws Exception {
        UsbDevice first = plugIn(xbox(NAME, PRODUCT), true), second = plugIn(xbox("/dev/bus/usb/001/025", PRODUCT), true);
        list(5, PRODUCT);
        list(6, PRODUCT);
        stream();
        WiredXboxRumble.remember(app, first, true);
        stream.rumbleAnswered();
        UsbPads.await(() -> listener.count("added") == 2);
        assertTrue(UsbDriverService.isRunning(first));
        assertTrue(UsbDriverService.isRunning(second));
    }

    @Test
    public void aServiceControllerTestStillHasRunningAsksForTheStreamToo() throws Exception {
        UsbDevice pad = plugIn(xbox(NAME, PRODUCT), true);
        list(5, PRODUCT);
        UsbDriverService.UsbDriverBinder binder = bind();
        binder.start();
        settle();
        assertTrue(questions.isEmpty());
        binder.takeForRumble(questions::add);
        binder.start();
        settle();
        assertEquals(Collections.singletonList(pad), questions);
    }

    @Test
    public void aNoIsKept() throws Exception {
        UsbDevice pad = plugIn(xbox(NAME, PRODUCT), true);
        list(5, PRODUCT);
        WiredXboxRumble.remember(app, pad, false);
        stream();
        settle();
        assertTrue(questions.isEmpty());
        assertEquals(0, UsbPads.Connection.claims.get());
    }

    @Test
    public void outsideAStreamAYesTakesNothing() throws Exception {
        UsbDevice pad = plugIn(xbox(NAME, PRODUCT), true);
        list(5, PRODUCT);
        WiredXboxRumble.remember(app, pad, true);
        bind().start();
        settle();
        assertEquals("Controller test shows it as Android has it", 0, UsbPads.Connection.claims.get());
    }

    @Test
    public void aRefusedAccessLeavesItWithAndroidAndNamesTheWayBack() throws Exception {
        UsbDevice pad = plugIn(xbox(NAME, PRODUCT), false);
        list(5, PRODUCT);
        WiredXboxRumble.remember(app, pad, true);
        stream();
        assertEquals(Collections.singletonList(NAME), AskedUsb.asked);
        app.sendBroadcast(new Intent("com.limelight.USB_PERMISSION").putExtra(UsbManager.EXTRA_DEVICE, pad)
                .putExtra(UsbManager.EXTRA_PERMISSION_GRANTED, false));
        settle();
        assertEquals(app.getString(R.string.wired_xbox_rumble_denied, app.getString(R.string.controller_test_title)),
                ShadowToast.getTextOfLatestToast());
        endStream();
        stream();
        settle();
        assertEquals("not asked again at the next stream", 1, AskedUsb.asked.size());
        assertTrue(questions.isEmpty());
        assertEquals(0, UsbPads.Connection.claims.get());
    }

    // In picture-in-picture the stream plays nothing a controller sends, so Android has it meanwhile.

    @Test
    public void inPictureInPictureAndroidHasItAndTheStreamTakesItAgainAfterwards() throws Exception {
        UsbDevice pad = taken();
        stream.pauseRumble(true);
        UsbPads.await(() -> UsbPads.Connection.closes.get() == 1 && listener.has("removed"));
        assertEquals(1, UsbPads.Connection.releases.get());
        assertFalse(UsbDriverService.isRunning(pad));
        assertTrue("looked after as at the end of a stream", WiredXboxReturn.isHeld(app, pad));
        list(9, PRODUCT);
        UsbPads.await(() -> !WiredXboxReturn.isHeld(app, pad));
        stream.pauseRumble(true);
        settle();
        assertEquals("Android's until the stream is back", 1, UsbPads.Connection.claims.get());
        stream.pauseRumble(false);
        UsbPads.await(() -> listener.count("added") == 2);
        assertTrue(WiredXboxReturn.isHeld(app, pad));
        assertEquals(2, UsbPads.Connection.claims.get());
    }

    @Test
    public void aShortPictureInPictureEndsBeforeAndroidListsIt() throws Exception {
        UsbDevice pad = taken();
        stream.pauseRumble(true);
        UsbPads.await(() -> UsbPads.Connection.closes.get() == 1 && watched().contains(NAME));
        stream.pauseRumble(false);
        UsbPads.await(() -> listener.count("added") == 2 && !watched().contains(NAME));
        assertTrue(WiredXboxReturn.isHeld(app, pad));
        assertEquals("nothing done by hand", 2, UsbPads.Connection.claims.get());
        assertNull(ShadowToast.getLatestToast());
    }

    @Test
    public void aControllerPluggedInDuringPictureInPictureWaitsToo() throws Exception {
        UsbDevice pad = plugIn(xbox(NAME, PRODUCT), true);
        list(5, PRODUCT);
        WiredXboxRumble.remember(app, pad, true);
        UsbDriverService.UsbDriverBinder binder = bind();
        binder.pauseRumble(true);
        binder.takeForRumble(questions::add);
        binder.start();
        settle();
        assertEquals(0, UsbPads.Connection.claims.get());
        binder.pauseRumble(false);
        UsbPads.await(() -> listener.has("added"));
    }

    @Test
    public void alwaysUsingTheUsbDriverGivesNothingBack() throws Exception {
        android.preference.PreferenceManager.getDefaultSharedPreferences(app).edit()
                .putBoolean("checkbox_usb_bind_all", true).commit();
        UsbDevice pad = plugIn(xbox(NAME, PRODUCT), true);
        // Left over from a stream before the switch was turned on.
        WiredXboxReturn.taken(app, pad);
        stream();
        UsbPads.await(() -> listener.has("added"));
        stream.pauseRumble(true);
        settle();
        assertTrue(UsbDriverService.isRunning(pad));
        assertEquals(0, UsbPads.Connection.closes.get());
    }

    // The launch waits for it: Android's entry goes away a second before the driver reports the controller.

    @Test
    public void aStreamsDriverHasItFromTheYesOnWithoutAGap() throws Exception {
        UsbDevice pad = plugIn(xbox(NAME, PRODUCT), true);
        list(5, PRODUCT);
        assertFalse("not answered yet", UsbDriverService.takesXboxPad(app, pad, config));
        WiredXboxRumble.remember(app, pad, true);
        assertTrue(UsbDriverService.takesXboxPad(app, pad, config));
        unlist(5);
        assertTrue("Android stopped listing it", UsbDriverService.takesXboxPad(app, pad, config));
        list(5, PRODUCT);
        WiredXboxRumble.remember(app, pad, false);
        assertFalse(UsbDriverService.takesXboxPad(app, pad, config));
        config.bindAllUsb = true;
        assertTrue("always the USB driver", UsbDriverService.takesXboxPad(app, pad, config));
        config.bindAllUsb = false;
        WiredXboxRumble.remember(app, pad, true);
        config.disableRumble = true;
        assertFalse("a stream without vibration", UsbDriverService.takesXboxPad(app, pad, config));
    }

    // Android gets it back.

    @Test
    public void theEndOfTheStreamGivesItBackAndWaitsUntilAndroidHasIt() throws Exception {
        UsbDevice pad = taken();
        assertTrue(WiredXboxReturn.isHeld(app, pad));
        endStream();
        UsbPads.await(() -> UsbPads.Connection.closes.get() == 1);
        assertEquals(1, UsbPads.Connection.releases.get());
        assertFalse(UsbPads.Connection.closedDuringRead);
        settle();
        assertTrue("not seen back yet", WiredXboxReturn.isHeld(app, pad));
        list(9, PRODUCT);
        UsbPads.await(() -> !WiredXboxReturn.isHeld(app, pad));
        assertEquals("nothing done by hand", 1, UsbPads.Connection.claims.get());
        assertEquals(WiredXboxRumble.Answer.YES, WiredXboxRumble.answer(app, pad));
        assertTrue(LimeLog.getRedactedLog().contains("Android runs wired Xbox controller 045e:02ea again"));
    }

    @Test
    public void theNextStreamTakesItEvenBeforeAndroidListsItAndGivesItBackToo() throws Exception {
        UsbDevice pad = taken();
        endStream();
        UsbPads.await(() -> UsbPads.Connection.closes.get() == 1 && watched().contains(NAME));
        stream();
        UsbPads.await(() -> listener.count("added") == 2 && !watched().contains(NAME));
        assertTrue(questions.isEmpty());
        assertTrue(WiredXboxReturn.isHeld(app, pad));
        endStream();
        UsbPads.await(() -> UsbPads.Connection.closes.get() == 2);
        list(9, PRODUCT);
        UsbPads.await(() -> !WiredXboxReturn.isHeld(app, pad));
    }

    @Test
    public void aControllerThatCannotStartGoesBackAsWell() throws Exception {
        UsbDevice pad = plugIn(xbox(NAME, PRODUCT), true);
        list(5, PRODUCT);
        WiredXboxRumble.remember(app, pad, true);
        UsbPads.Connection.failClaims();
        stream();
        UsbPads.await(() -> listener.has("start failed") && !WiredXboxReturn.isHeld(app, pad));
        assertFalse(UsbDriverService.isRunning(pad));
    }

    @Test
    public void aControllerAndroidDoesNotTakeBackIsLetGoOfOnceMore() throws Exception {
        UsbDevice pad = plugIn(xbox(NAME, PRODUCT), true);
        WiredXboxRumble.remember(app, pad, true);
        WiredXboxReturn.taken(app, pad);
        WiredXboxReturn.watch(app, pad, 200);
        UsbPads.await(() -> UsbPads.Connection.releases.get() == 1);
        list(9, PRODUCT);
        UsbPads.await(() -> !WiredXboxReturn.isHeld(app, pad));
        settle();
        assertEquals(1, UsbPads.Connection.claims.get());
        assertEquals(1, UsbPads.Connection.closes.get());
        assertEquals(WiredXboxRumble.Answer.YES, WiredXboxRumble.answer(app, pad));
        assertNull(ShadowToast.getLatestToast());
        // The motors may still run if Nightjar was closed in the middle of a rumble.
        assertEquals(1, UsbPads.Connection.outputs.size());
        assertArrayEquals(XboxOneController.createRumblePacket((byte) 1, (short) 0, (short) 0, (short) 0, (short) 0),
                UsbPads.Connection.outputs.get(0));
        assertEquals("before letting go", 1, UsbPads.Connection.outputsAtRelease);
        assertEquals("behind whatever a driver still does there", "USB controller", UsbPads.Connection.outputThreads.get(0));
    }

    @Test
    public void aDeadControllerDoesNotPassForItsTwin() throws Exception {
        UsbDevice pad = plugIn(xbox(NAME, PRODUCT), true);
        plugIn(xbox("/dev/bus/usb/001/026", PRODUCT), true);
        list(5, PRODUCT);
        WiredXboxRumble.remember(app, pad, true);
        WiredXboxReturn.taken(app, pad);
        WiredXboxReturn.watch(app, pad, 200);
        UsbPads.await(() -> ShadowToast.shownToastCount() > 0 && !WiredXboxReturn.isHeld(app, pad));
        assertEquals(app.getString(R.string.wired_xbox_rumble_not_returned), ShadowToast.getTextOfLatestToast());
        assertEquals("the other one goes on vibrating", WiredXboxRumble.Answer.YES, WiredXboxRumble.answer(app, pad));
    }

    @Test
    public void withoutAccessTheDeadControllerIsSaidSoAsWell() throws Exception {
        UsbDevice pad = plugIn(xbox(NAME, PRODUCT), false);
        WiredXboxRumble.remember(app, pad, true);
        WiredXboxReturn.taken(app, pad);
        WiredXboxReturn.watch(app, pad, 200);
        UsbPads.await(() -> WiredXboxRumble.answer(app, pad) == WiredXboxRumble.Answer.NO);
        assertSaidNotReturned();
        assertEquals(0, UsbPads.Connection.claims.get());
    }

    @Test
    public void aControllerThatNeverComesBackIsSaidSoAndLeftToAndroid() throws Exception {
        UsbDevice pad = plugIn(xbox(NAME, PRODUCT), true);
        WiredXboxRumble.remember(app, pad, true);
        WiredXboxReturn.taken(app, pad);
        WiredXboxReturn.watch(app, pad, 200);
        UsbPads.await(() -> WiredXboxRumble.answer(app, pad) == WiredXboxRumble.Answer.NO);
        assertSaidNotReturned();
    }

    /** What to do now, and that the model stays without vibration until somebody changes it. */
    private void assertSaidNotReturned() {
        assertTrue(ShadowToast.showedToast(app.getString(R.string.wired_xbox_rumble_not_returned)));
        assertEquals(app.getString(R.string.wired_xbox_rumble_left_to_android, app.getString(R.string.controller_test_title)),
                ShadowToast.getTextOfLatestToast());
    }

    @Test
    public void unpluggedThereIsNothingToWaitForOrToSay() throws Exception {
        UsbDevice pad = taken();
        shadowOf(usb()).removeUsbDevice(pad);
        app.sendBroadcast(new Intent(UsbManager.ACTION_USB_DEVICE_DETACHED).putExtra(UsbManager.EXTRA_DEVICE, pad));
        UsbPads.await(() -> !WiredXboxReturn.isHeld(app, pad));
        assertEquals(WiredXboxRumble.Answer.YES, WiredXboxRumble.answer(app, pad));
        assertNull(ShadowToast.getLatestToast());
    }

    /** The kernel frees a killed app's controller without giving it to Android's driver. */
    @Test
    public void aNightjarThatWasKilledGivesItBackWhenItOpens() throws Exception {
        UsbDevice pad = plugIn(xbox(NAME, PRODUCT), true);
        UsbDevice other = plugIn(xbox("/dev/bus/usb/001/023", PRODUCT), true);
        list(8, PRODUCT);
        WiredXboxReturn.taken(app, pad);
        WiredXboxReturn.lookAfter(app, other);
        assertFalse("not a controller Nightjar ran", watched().contains(other.getDeviceName()));
        WiredXboxReturn.lookAfter(app, pad);
        assertTrue(watched().contains(NAME));
        list(9, PRODUCT);
        UsbPads.await(() -> !WiredXboxReturn.isHeld(app, pad));
    }

    // Share, which Android's own driver reports for these models.

    @Test
    public void shareIsReadWhereTheModelHasIt() {
        assertEquals(ControllerPacket.MISC_FLAG, share(0x0b12, 48, 26));
        assertEquals("a model without Share", 0, share(PRODUCT, 48, 26));
        assertEquals("too short to hold it", 0, share(0x0b12, 20, 20));
    }

    private int share(int product, int length, int fromEnd) {
        XboxOneController pad = new XboxOneController(xbox("/dev/bus/usb/001/030", product),
                Shadow.newInstanceOf(UsbDeviceConnection.class), 3, listener);
        byte[] report = new byte[length];
        report[0] = 0x20;
        assertTrue(pad.handleRead(ByteBuffer.wrap(report).order(ByteOrder.LITTLE_ENDIAN)));
        assertEquals(0, pad.buttonFlags & ControllerPacket.MISC_FLAG);
        report[0] = 0x20;
        // Only its own bit, and not where the report's first bytes are.
        if (length - fromEnd > 0) report[length - fromEnd] = 0x01;
        pad.handleRead(ByteBuffer.wrap(report).order(ByteOrder.LITTLE_ENDIAN));
        return pad.buttonFlags & ControllerPacket.MISC_FLAG;
    }

    private boolean applies(UsbDevice pad) {
        return WiredXboxRumble.applies(app, pad, config);
    }

    private UsbManager usb() {
        return (UsbManager) app.getSystemService(Context.USB_SERVICE);
    }

    private static UsbDevice xbox(String name, int product) {
        return UsbPads.device(name, VENDOR, product, usbInterface(0, UsbConstants.USB_CLASS_VENDOR_SPEC, 71, 208,
                endpoint(0x81, 64), endpoint(0x01, 64)));
    }

    private UsbDevice plugIn(UsbDevice pad, boolean allowed) {
        shadowOf(usb()).addOrUpdateUsbDevice(pad, allowed);
        return pad;
    }

    /** Android's own entry for the controller, with these motors. */
    private InputDevice list(int id, int product, int... motors) throws Exception {
        InputDevice input = ShadowInputDevice.makeInputDeviceNamed("Microsoft X-Box One pad");
        ReflectionHelpers.setField(input, "mId", id);
        ReflectionHelpers.setField(input, "mVendorId", VENDOR);
        ReflectionHelpers.setField(input, "mProductId", product);
        ReflectionHelpers.setField(input, "mSources", InputDevice.SOURCE_GAMEPAD);
        ReflectionHelpers.setField(input, "mMotionRanges", new ArrayList<InputDevice.MotionRange>());
        VibratorManager manager = (VibratorManager) Shadow.newInstanceOf(
                Class.forName("android.hardware.input.InputDeviceVibratorManager"));
        Motors.ids.put(manager, motors);
        ReflectionHelpers.setField(input, "mVibratorManager", manager);
        shadowOf((InputManager) app.getSystemService(Context.INPUT_SERVICE)).addInputDevice(input);
        return input;
    }

    private void unlist(int id) {
        ReflectionHelpers.<SparseArray<InputDevice>>getField(app.getSystemService(Context.INPUT_SERVICE), "mInputDevices").remove(id);
    }

    private UsbDriverService.UsbDriverBinder bind() {
        service = Robolectric.buildService(UsbDriverService.class).create();
        UsbDriverService.UsbDriverBinder binder = (UsbDriverService.UsbDriverBinder) service.get().onBind(new Intent());
        binder.setListener(listener);
        return binder;
    }

    private UsbDriverService.UsbDriverBinder stream() {
        stream = bind();
        stream.takeForRumble(questions::add);
        stream.start();
        return stream;
    }

    private void endStream() {
        service.destroy();
        service = null;
    }

    /** A stream that runs the controller; Android no longer lists it. */
    private UsbDevice taken() throws Exception {
        UsbDevice pad = plugIn(xbox(NAME, PRODUCT), true);
        list(5, PRODUCT);
        WiredXboxRumble.remember(app, pad, true);
        stream();
        unlist(5);
        UsbPads.await(() -> listener.has("added"));
        assertTrue(UsbDriverService.isRunning(pad));
        return pad;
    }

    private static Set<String> watched() {
        return ReflectionHelpers.getStaticField(WiredXboxReturn.class, "watched");
    }

    private static void settle() {
        org.robolectric.shadows.ShadowLooper.idleMainLooper(1500, TimeUnit.MILLISECONDS);
        // Let any claim or release queued by the main looper finish before checking its effects.
        assertTrue(AbstractController.awaitUsbWorker(NAME, 3000));
        org.robolectric.shadows.ShadowLooper.idleMainLooper();
    }
}

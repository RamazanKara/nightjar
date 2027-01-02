/**
 * First-plug-in prompt for wired DualSense and Switch Pro controllers: asks once per controller
 * type, turns on only the existing switches, remembers Not now, never switches silently, dismisses
 * if unplugged while open, and survives rotation.
 */
package com.limelight;

import static org.junit.Assert.assertEquals;
import static org.junit.Assert.assertFalse;
import static org.junit.Assert.assertNotNull;
import static org.junit.Assert.assertNull;
import static org.junit.Assert.assertTrue;
import static org.robolectric.Shadows.shadowOf;

import android.app.Application;
import android.content.Context;
import android.content.DialogInterface;
import android.content.Intent;
import android.content.SharedPreferences;
import android.content.pm.PackageManager;
import android.hardware.usb.UsbDevice;
import android.hardware.usb.UsbManager;
import android.os.Bundle;
import android.os.Looper;
import android.preference.PreferenceManager;
import android.widget.Button;
import android.widget.TextView;

import androidx.appcompat.app.AlertDialog;

import com.limelight.binding.input.driver.UsbControllerPrompts;
import com.limelight.binding.input.driver.UsbPads;
import com.limelight.binding.usb.UsbTable;
import com.limelight.ui.UsbControllerPromptHost;

import org.junit.After;
import org.junit.Before;
import org.junit.Test;
import org.junit.runner.RunWith;
import org.robolectric.RobolectricTestRunner;
import org.robolectric.RuntimeEnvironment;
import org.robolectric.android.controller.ActivityController;
import org.robolectric.annotation.Config;
import org.robolectric.shadows.ShadowUsbManager;

import java.util.concurrent.CountDownLatch;
import java.util.concurrent.TimeUnit;

@RunWith(RobolectricTestRunner.class)
@Config(sdk = 34, application = Application.class,
        shadows = PcViewLifecycleTest.NoNativeMoonBridge.class,
        instrumentedPackages = "com.limelight.nvstream.jni")
public class UsbControllerPromptsTest {
    private final Application app = RuntimeEnvironment.getApplication();
    private final PcViewTestSupport support = new PcViewTestSupport();
    private ActivityController<PcViewLifecycleTest.Library> controller;

    private UsbDevice dualSense(String path) {
        return UsbPads.dualSense(path);
    }

    private UsbDevice switchPro(String path) {
        return UsbPads.switchPro(path);
    }

    private ShadowUsbManager usb() {
        return shadowOf((UsbManager) app.getSystemService(Context.USB_SERVICE));
    }

    private SharedPreferences settings() {
        return PreferenceManager.getDefaultSharedPreferences(app);
    }

    private static void idle(long ms) {
        shadowOf(Looper.getMainLooper()).idleFor(ms, TimeUnit.MILLISECONDS);
    }

    @Before
    public void setUp() {
        shadowOf(app.getPackageManager()).setSystemFeature(PackageManager.FEATURE_USB_HOST, true);
        settings().edit().clear().commit();
        UsbControllerPrompts.resetForTests(app);
    }

    @After
    public void tearDown() {
        if (controller != null) {
            controller.pause().stop().destroy();
            controller = null;
        }
        settings().edit().clear().commit();
        UsbControllerPrompts.resetForTests(app);
    }

    private PcViewLifecycleTest.Library openLauncher() {
        controller = support.emptyScreen(new CountDownLatch(0));
        controller.windowFocusChanged(true);
        return controller.get();
    }

    @Test
    public void dualSenseTurnOnEnablesExactExistingSwitchesAndNeverSwitchesByItself() {
        UsbDevice pad = dualSense("/dev/bus/usb/001/002");
        usb().addOrUpdateUsbDevice(pad, false);
        PcViewLifecycleTest.Library screen = openLauncher();
        UsbControllerPromptHost host = screen.usbControllerPromptForTest();
        assertNotNull(host);
        // Never switches by itself before user answers.
        assertFalse(settings().getBoolean(UsbControllerPrompts.PREF_DUALSENSE, false));
        assertFalse(settings().getBoolean(UsbControllerPrompts.PREF_DUALSENSE_HAPTICS, false));

        idle(UsbTable.SETTLED_MS + 50);
        assertTrue(host.isShowing());
        AlertDialog dialog = host.dialog();
        assertEquals(screen.getString(R.string.usb_prompt_dualsense_body),
                ((TextView) dialog.findViewById(android.R.id.message)).getText().toString());
        Button positive = dialog.getButton(DialogInterface.BUTTON_POSITIVE);
        Button negative = dialog.getButton(DialogInterface.BUTTON_NEGATIVE);
        assertEquals(screen.getString(R.string.usb_prompt_turn_on), positive.getText().toString());
        assertEquals(screen.getString(R.string.usb_prompt_not_now), negative.getText().toString());

        // Still off until Turn on is pressed.
        assertFalse(settings().getBoolean(UsbControllerPrompts.PREF_DUALSENSE, false));
        positive.performClick();
        assertFalse(host.isShowing());
        assertTrue(settings().getBoolean(UsbControllerPrompts.PREF_DUALSENSE, false));
        assertTrue(settings().getBoolean(UsbControllerPrompts.PREF_DUALSENSE_HAPTICS, false));
        assertFalse(settings().getBoolean(UsbControllerPrompts.PREF_SWITCH_PRO, false));
        assertTrue(UsbControllerPrompts.hasAnswered(app, UsbControllerPrompts.Kind.DUALSENSE));
        assertFalse(UsbControllerPrompts.hasAnswered(app, UsbControllerPrompts.Kind.SWITCH_PRO));

        // Asking again does nothing for DualSense.
        host.look();
        idle(UsbTable.SETTLED_MS + 50);
        assertFalse(host.isShowing());
    }

    @Test
    public void notNowIsRememberedPerControllerTypeAndSwitchProStillAsksOnce() {
        UsbDevice ds = dualSense("/dev/bus/usb/001/002");
        usb().addOrUpdateUsbDevice(ds, false);
        PcViewLifecycleTest.Library screen = openLauncher();
        UsbControllerPromptHost host = screen.usbControllerPromptForTest();
        idle(UsbTable.SETTLED_MS + 50);
        assertTrue(host.isShowing());
        host.dialog().getButton(DialogInterface.BUTTON_NEGATIVE).performClick();
        assertFalse(host.isShowing());
        assertFalse(settings().getBoolean(UsbControllerPrompts.PREF_DUALSENSE, false));
        assertFalse(settings().getBoolean(UsbControllerPrompts.PREF_DUALSENSE_HAPTICS, false));
        assertTrue(UsbControllerPrompts.hasAnswered(app, UsbControllerPrompts.Kind.DUALSENSE));

        // Plug in Switch Pro -> still gets its own one-time question with truthful Switch Pro wording.
        UsbDevice sp = switchPro("/dev/bus/usb/001/003");
        usb().addOrUpdateUsbDevice(sp, false);
        app.sendBroadcast(new Intent(UsbManager.ACTION_USB_DEVICE_ATTACHED).putExtra(UsbManager.EXTRA_DEVICE, sp));
        idle(UsbTable.SETTLED_MS + 50);
        assertTrue(host.isShowing());
        assertEquals(UsbControllerPrompts.Kind.SWITCH_PRO, host.openKind());
        assertEquals(screen.getString(R.string.usb_prompt_switch_pro_body),
                ((TextView) host.dialog().findViewById(android.R.id.message)).getText().toString());

        host.dialog().getButton(DialogInterface.BUTTON_POSITIVE).performClick();
        assertFalse(host.isShowing());
        assertTrue(settings().getBoolean(UsbControllerPrompts.PREF_SWITCH_PRO, false));
        assertFalse(settings().getBoolean(UsbControllerPrompts.PREF_DUALSENSE, false));
    }

    @Test
    public void unpluggingWhileCardIsOpenDismissesWithoutMarkingAnswered() {
        UsbDevice ds = dualSense("/dev/bus/usb/001/002");
        usb().addOrUpdateUsbDevice(ds, false);
        PcViewLifecycleTest.Library screen = openLauncher();
        UsbControllerPromptHost host = screen.usbControllerPromptForTest();
        idle(UsbTable.SETTLED_MS + 50);
        assertTrue(host.isShowing());

        usb().removeUsbDevice(ds);
        app.sendBroadcast(new Intent(UsbManager.ACTION_USB_DEVICE_DETACHED).putExtra(UsbManager.EXTRA_DEVICE, ds));
        idle(0);
        assertFalse("unplug must close the card", host.isShowing());
        assertFalse("unplug must not count as Not now",
                UsbControllerPrompts.hasAnswered(app, UsbControllerPrompts.Kind.DUALSENSE));
        assertFalse(settings().getBoolean(UsbControllerPrompts.PREF_DUALSENSE, false));
    }

    @Test
    public void rotationPreservesOpenCardWithoutMarkingAnswered() {
        UsbDevice ds = dualSense("/dev/bus/usb/001/002");
        usb().addOrUpdateUsbDevice(ds, false);
        PcViewLifecycleTest.Library screen = openLauncher();
        UsbControllerPromptHost host = screen.usbControllerPromptForTest();
        idle(UsbTable.SETTLED_MS + 50);
        assertTrue(host.isShowing());

        Bundle saved = new Bundle();
        controller.saveInstanceState(saved);
        controller.pause().stop().destroy();
        controller = null;

        assertFalse(UsbControllerPrompts.hasAnswered(app, UsbControllerPrompts.Kind.DUALSENSE));
        PcViewLifecycleTest.Library recreated = openLauncher();
        UsbControllerPromptHost restored = new UsbControllerPromptHost(recreated, false, () -> true, null);
        restored.restore(saved);
        restored.resume();
        assertTrue("card must reopen cleanly after rotation", restored.isShowing());
        assertEquals(UsbControllerPrompts.Kind.DUALSENSE, restored.openKind());
        restored.destroy();
    }

    @Test
    public void respectsCheckboxUsbAskOff() {
        settings().edit().putBoolean("checkbox_usb_ask", false).commit();
        UsbDevice ds = dualSense("/dev/bus/usb/001/002");
        usb().addOrUpdateUsbDevice(ds, false);
        PcViewLifecycleTest.Library screen = openLauncher();
        UsbControllerPromptHost host = screen.usbControllerPromptForTest();
        idle(UsbTable.SETTLED_MS + 50);
        assertFalse(host.isShowing());
        assertNull(host.dialog());
    }
}

/**
 * Tests {@link BluetoothRumbleTest}'s fallback to Android vibrators on Android 14 TVs when direct
 * Bluetooth HID never connects, times out, exhausts lookups, or fails three sends — and late
 * takeover once the service or controller appears.
 */
package com.limelight.binding.input.haptics;

import static org.junit.Assert.assertFalse;
import static org.junit.Assert.assertTrue;
import static org.robolectric.Shadows.shadowOf;

import android.Manifest;
import android.app.Application;
import android.bluetooth.BluetoothAdapter;
import android.bluetooth.BluetoothDevice;
import android.content.pm.PackageManager;
import android.os.Looper;
import android.view.InputDevice;

import com.limelight.BuildConfig;
import com.limelight.binding.input.ControllerMotors;
import com.limelight.binding.input.RumblePolicy;
import com.limelight.utils.ProblemReport;

import org.junit.After;
import org.junit.Before;
import org.junit.Test;
import org.junit.runner.RunWith;
import org.robolectric.RobolectricTestRunner;
import org.robolectric.RuntimeEnvironment;
import org.robolectric.Shadows;
import org.robolectric.annotation.Config;
import org.robolectric.shadows.ShadowInputDevice;
import org.robolectric.util.ReflectionHelpers;

import java.util.ArrayList;
import java.util.concurrent.TimeUnit;
import java.util.function.BooleanSupplier;

@RunWith(RobolectricTestRunner.class)
@Config(sdk = 34, application = Application.class, shadows = {ControllerMotors.class})
public class BluetoothRumbleTestFallbackTest {
    private final Application app = RuntimeEnvironment.getApplication();
    private BluetoothRumbleTest test;
    private FakeBtHidTransport transport;

    @Before
    public void setUp() {
        ControllerMotors.reset();
        ControllerMotors.offered = 2;
        shadowOf(app.getPackageManager()).setSystemFeature(PackageManager.FEATURE_LEANBACK, true);
        shadowOf(app).grantPermissions(Manifest.permission.BLUETOOTH_CONNECT);
        ReflectionHelpers.callStaticMethod(ProblemReport.class, "clearControllerRumbleForTests");
    }

    @After
    public void tearDown() {
        if (test != null) test.close();
        ControllerMotors.reset();
    }

    private static InputDevice xboxPad() {
        InputDevice input = ShadowInputDevice.makeInputDeviceNamed("Xbox Wireless Controller");
        ReflectionHelpers.setField(input, "mId", 7);
        ReflectionHelpers.setField(input, "mVendorId", 0x045E);
        ReflectionHelpers.setField(input, "mProductId", 0x0B13);
        ReflectionHelpers.setField(input, "mIsExternal", true);
        ReflectionHelpers.setField(input, "mSources", InputDevice.SOURCE_GAMEPAD);
        ReflectionHelpers.setField(input, "mMotionRanges", new ArrayList<InputDevice.MotionRange>());
        return input;
    }

    private static BluetoothDevice btXbox() {
        BluetoothDevice d = BluetoothAdapter.getDefaultAdapter().getRemoteDevice("00:11:22:33:44:55");
        Shadows.shadowOf(d).setName("Xbox Wireless Controller");
        return d;
    }

    private static String report() {
        return ReflectionHelpers.callStaticMethod(ProblemReport.class, "controllerRumbleSection");
    }

    private void awaitWorker(String what, BooleanSupplier done) {
        long end = System.nanoTime() + 5_000_000_000L;
        while (!done.getAsBoolean()) {
            if (System.nanoTime() > end) {
                throw new AssertionError("still waiting: " + what + ", report=" + report());
            }
            Looper looper = test.workerLooperForTest();
            if (looper != null) {
                shadowOf(looper).idleFor(25L, TimeUnit.MILLISECONDS);
            }
            shadowOf(Looper.getMainLooper()).idle();
            try {
                Thread.sleep(2);
            } catch (InterruptedException e) {
                Thread.currentThread().interrupt();
                throw new AssertionError(e);
            }
        }
    }

    @Test
    public void openFailureFallsBackImmediatelyToAndroid() {
        if (!BuildConfig.BLUETOOTH_HID_RUMBLE) {
            return;
        }
        transport = new FakeBtHidTransport(false, btXbox());
        transport.failOnOpen = true;
        test = new BluetoothRumbleTest(app, () -> {}, () -> transport, 20L, 5_000L);
        test.select(xboxPad());
        awaitWorker("immediate fallback", () -> test.androidVibrates()
                && report().contains("route=bt-hid-off,vm-multi"));
        assertFalse(test.ready());
    }

    @Test
    public void timeoutFallsBackToAndroidAndLateConnectTakesOver() {
        if (!BuildConfig.BLUETOOTH_HID_RUMBLE) {
            return;
        }
        transport = new FakeBtHidTransport(false, btXbox());
        test = new BluetoothRumbleTest(app, () -> {}, () -> transport, 20L, 60L);
        test.select(xboxPad());
        assertFalse(test.androidVibrates());

        awaitWorker("timeout fallback", () -> test.androidVibrates()
                && report().contains("route=bt-hid-off,vm-multi"));
        transport.setConnected(true);
        awaitWorker("late takeover", () -> test.ready() && !test.androidVibrates()
                && report().contains("route=bt-hid"));
    }

    @Test
    public void lookupExhaustionFallsBackToAndroid() {
        if (!BuildConfig.BLUETOOTH_HID_RUMBLE) {
            return;
        }
        transport = new FakeBtHidTransport(true);
        test = new BluetoothRumbleTest(app, () -> {}, () -> transport, 20L, 5_000L);
        test.select(xboxPad());
        awaitWorker("lookup exhaustion fallback", () -> test.androidVibrates()
                && report().contains("route=bt-hid-off,vm-multi"));
    }

    @Test
    public void threeSendFailuresFallBackHardWithoutRetakingOver() {
        if (!BuildConfig.BLUETOOTH_HID_RUMBLE) {
            return;
        }
        transport = new FakeBtHidTransport(true, btXbox());
        test = new BluetoothRumbleTest(app, () -> {}, () -> transport, 20L, 5_000L);
        test.select(xboxPad());
        awaitWorker("ready", () -> test.ready());

        transport.refuseSends = true;
        for (int i = 0; i < BluetoothHidRumbleCompanion.MAX_SEND_FAILURES; i++) {
            test.play((short) 0x4000, (short) 0, (short) 0, (short) 0, 0L, RumblePolicy.Feel.STANDARD);
        }
        awaitWorker("hard fallback", () -> test.androidVibrates()
                && report().contains("route=bt-hid-lost,vm-multi"));
        transport.refuseSends = false;
        transport.setConnected(true);
        Looper looper = test.workerLooperForTest();
        if (looper != null) {
            shadowOf(looper).idleFor(100L, TimeUnit.MILLISECONDS);
        }
        assertTrue(test.androidVibrates());
        assertFalse(test.ready());
    }
}

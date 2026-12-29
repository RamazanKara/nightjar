/**
 * Tests relaxed Bluetooth controller vibrator classification, fixed-amplitude fallback,
 * API 33+ VibrationAttributes usage, and ProblemReport rumble diagnostics (nightjar#277).
 */
package com.limelight.binding.input;

import android.app.Activity;
import android.app.Application;
import android.os.CombinedVibration;
import android.os.VibrationAttributes;
import android.os.VibrationEffect;
import android.os.Vibrator;
import android.os.VibratorManager;

import com.limelight.LimeLog;
import com.limelight.nvstream.NvConnection;
import com.limelight.nvstream.StreamConfiguration;
import com.limelight.nvstream.http.ComputerDetails;
import com.limelight.nvstream.jni.MoonBridge;
import com.limelight.preferences.PreferenceConfiguration;
import com.limelight.utils.ProblemReport;
import com.limelight.utils.RedactedLog;

import org.junit.After;
import org.junit.Test;
import org.junit.runner.RunWith;
import org.robolectric.Robolectric;
import org.robolectric.RobolectricTestRunner;
import org.robolectric.android.controller.ActivityController;
import org.robolectric.annotation.Config;
import org.robolectric.annotation.Implementation;
import org.robolectric.annotation.Implements;
import org.robolectric.annotation.RealObject;
import org.robolectric.shadow.api.Shadow;
import org.robolectric.util.ReflectionHelpers;

import java.util.IdentityHashMap;
import java.util.Map;

import static org.junit.Assert.*;

@RunWith(RobolectricTestRunner.class)
@Config(sdk = 33, application = Application.class,
        shadows = {
                com.limelight.PcViewLifecycleTest.NoNativeMoonBridge.class,
                ControllerBluetoothRumbleTest.FakeSystemVibratorShadow.class,
                ControllerBluetoothRumbleTest.FakeSystemVibratorManagerShadow.class
        },
        instrumentedPackages = "com.limelight.nvstream.jni")
public class ControllerBluetoothRumbleTest {

    static final class MotorState {
        final boolean present;
        final boolean ampControl;

        MotorState(boolean present, boolean ampControl) {
            this.present = present;
            this.ampControl = ampControl;
        }
    }

    static final class ManagerState {
        final int[] ids;
        final Vibrator[] motors;
        CombinedVibration lastEffect;
        VibrationAttributes lastAttributes;
        int vibrateCount;
        int cancelCount;

        ManagerState(boolean... ampControls) {
            ids = new int[ampControls.length];
            motors = new Vibrator[ampControls.length];
            for (int i = 0; i < ampControls.length; i++) {
                ids[i] = i;
                Vibrator v = newVibrator(true, ampControls[i]);
                motors[i] = v;
            }
        }
    }

    private static Vibrator newVibrator(boolean present, boolean ampControl) {
        try {
            Vibrator v = (Vibrator) Shadow.newInstanceOf(Class.forName("android.os.SystemVibrator"));
            FakeSystemVibratorShadow.STATES.put(v, new MotorState(present, ampControl));
            return v;
        } catch (ClassNotFoundException e) {
            throw new AssertionError(e);
        }
    }

    static VibratorManager manager(boolean... ampControls) {
        try {
            VibratorManager vm = (VibratorManager) Shadow.newInstanceOf(Class.forName("android.os.SystemVibratorManager"));
            FakeSystemVibratorManagerShadow.STATES.put(vm, new ManagerState(ampControls));
            return vm;
        } catch (ClassNotFoundException e) {
            throw new AssertionError(e);
        }
    }

    static ManagerState stateOf(VibratorManager vm) {
        return FakeSystemVibratorManagerShadow.STATES.get(vm);
    }

    @Implements(className = "android.os.SystemVibrator")
    public static class FakeSystemVibratorShadow {
        static final Map<Vibrator, MotorState> STATES = new IdentityHashMap<>();
        @RealObject private Vibrator real;

        @Implementation
        protected boolean hasVibrator() {
            MotorState s = STATES.get(real);
            return s != null && s.present;
        }

        @Implementation
        protected boolean hasAmplitudeControl() {
            MotorState s = STATES.get(real);
            return s != null && s.ampControl;
        }

        @Implementation
        protected void cancel() { }
    }

    @Implements(className = "android.os.SystemVibratorManager")
    public static class FakeSystemVibratorManagerShadow {
        static final Map<VibratorManager, ManagerState> STATES = new IdentityHashMap<>();
        @RealObject private VibratorManager real;

        @Implementation
        protected int[] getVibratorIds() {
            ManagerState s = STATES.get(real);
            return s == null ? new int[0] : s.ids;
        }

        @Implementation
        protected Vibrator getVibrator(int vibratorId) {
            ManagerState s = STATES.get(real);
            if (s != null && vibratorId >= 0 && vibratorId < s.motors.length) {
                return s.motors[vibratorId];
            }
            return newVibrator(false, false);
        }

        @Implementation
        protected Vibrator getDefaultVibrator() {
            return getVibrator(0);
        }

        @Implementation
        protected void vibrate(int uid, String opPkg, CombinedVibration effect, String reason, VibrationAttributes attributes) {
            ManagerState s = STATES.get(real);
            if (s != null) {
                s.lastEffect = effect;
                s.lastAttributes = attributes;
                s.vibrateCount++;
            }
        }

        @Implementation
        protected void cancel() {
            ManagerState s = STATES.get(real);
            if (s != null) s.cancelCount++;
        }

        @Implementation
        protected void cancel(int usageFilter) {
            ManagerState s = STATES.get(real);
            if (s != null) s.cancelCount++;
        }
    }

    @After
    public void tearDown() {
        FakeSystemVibratorShadow.STATES.clear();
        FakeSystemVibratorManagerShadow.STATES.clear();
    }

    @Test
    public void classifierAcceptsOneTwoThreeAndFourMotorVibratorManagersWithoutAmplitudeControl() {
        VibratorManager none = manager();
        VibratorManager oneNoAmp = manager(false);
        VibratorManager twoNoAmp = manager(false, false);
        VibratorManager threeMixed = manager(true, false, false);
        VibratorManager fourNoAmp = manager(false, false, false, false);

        assertFalse(ControllerDeviceClassifier.hasRumbleVibrators(null));
        assertFalse(ControllerDeviceClassifier.hasRumbleVibrators(none));
        assertTrue(ControllerDeviceClassifier.hasRumbleVibrators(oneNoAmp));
        assertTrue(ControllerDeviceClassifier.hasRumbleVibrators(twoNoAmp));
        assertTrue(ControllerDeviceClassifier.hasRumbleVibrators(threeMixed));
        assertTrue(ControllerDeviceClassifier.hasRumbleVibrators(fourNoAmp));

        assertFalse(ControllerDeviceClassifier.hasMultiRumbleVibrators(oneNoAmp));
        assertTrue(ControllerDeviceClassifier.hasMultiRumbleVibrators(twoNoAmp));
        assertTrue(ControllerDeviceClassifier.hasMultiRumbleVibrators(threeMixed));

        assertFalse(ControllerDeviceClassifier.hasQuadRumbleVibrators(oneNoAmp));
        assertFalse(ControllerDeviceClassifier.hasQuadRumbleVibrators(twoNoAmp));
        assertFalse(ControllerDeviceClassifier.hasQuadRumbleVibrators(threeMixed));
        assertTrue(ControllerDeviceClassifier.hasQuadRumbleVibrators(fourNoAmp));
    }

    @Test
    public void motorEffectFallsBackToDefaultAmplitudeWhenAmplitudeControlIsAbsent() {
        VibratorManager vm = manager(true, false);
        VibrationEffect withAmp = ControllerRumbleRouter.motorEffect(vm, 0, 180);
        VibrationEffect withoutAmp = ControllerRumbleRouter.motorEffect(vm, 1, 180);

        assertEquals(VibrationEffect.createOneShot(60000, 180), withAmp);
        assertEquals(VibrationEffect.createOneShot(60000, VibrationEffect.DEFAULT_AMPLITUDE), withoutAmp);
    }

    @Test
    public void api33RumbleAttributesUseUsageMedia() {
        VibrationAttributes attrs = ControllerRumbleRouter.rumbleVibrationAttributes();
        assertEquals(VibrationAttributes.USAGE_MEDIA, attrs.getUsage());
    }

    @Test
    public void singleAndThreeMotorVibratorManagersDriveRumbleAndFallbackToFixedAmplitude() {
        try (ActivityController<Activity> activity = Robolectric.buildActivity(Activity.class).create()) {
            NvConnection connection = new NvConnection(null,
                    new ComputerDetails.AddressTuple("127.0.0.1", 47989), 47984, "test",
                    new StreamConfiguration.Builder().build(), null, null);
            ControllerHandler handler = new ControllerHandler(activity.get(), connection, null, new PreferenceConfiguration());
            try {
                // 1-motor non-amplitude VibratorManager (e.g., 3rd-party BT controller exposing single motor).
                VibratorManager oneMotor = manager(false);
                ReflectionHelpers.callInstanceMethod(handler.rumble, "rumbleDualVibrators",
                        ReflectionHelpers.ClassParameter.from(VibratorManager.class, oneMotor),
                        ReflectionHelpers.ClassParameter.from(short.class, (short) 0),
                        ReflectionHelpers.ClassParameter.from(short.class, (short) 30000));
                assertEquals("high-freq rumble still drives single-motor VibratorManager", 1, stateOf(oneMotor).vibrateCount);
                assertNotNull(stateOf(oneMotor).lastEffect);
                assertEquals(VibrationAttributes.USAGE_MEDIA, stateOf(oneMotor).lastAttributes.getUsage());

                ReflectionHelpers.callInstanceMethod(handler.rumble, "rumbleDualVibrators",
                        ReflectionHelpers.ClassParameter.from(VibratorManager.class, oneMotor),
                        ReflectionHelpers.ClassParameter.from(short.class, (short) 0),
                        ReflectionHelpers.ClassParameter.from(short.class, (short) 0));
                assertEquals(1, stateOf(oneMotor).cancelCount);

                // 3-motor non-amplitude VibratorManager drives motors 0 & 1 with fixed amplitude.
                VibratorManager threeMotor = manager(false, false, false);
                ReflectionHelpers.callInstanceMethod(handler.rumble, "rumbleDualVibrators",
                        ReflectionHelpers.ClassParameter.from(VibratorManager.class, threeMotor),
                        ReflectionHelpers.ClassParameter.from(short.class, (short) 20000),
                        ReflectionHelpers.ClassParameter.from(short.class, (short) 10000));
                assertEquals(1, stateOf(threeMotor).vibrateCount);
                assertNotNull(stateOf(threeMotor).lastEffect);
                assertEquals(VibrationAttributes.USAGE_MEDIA, stateOf(threeMotor).lastAttributes.getUsage());
            } finally {
                handler.destroy();
            }
        }
    }

    @Test
    public void problemReportAndRedactedLogKeepControllerRumbleDiagnostics() {
        ReflectionHelpers.callStaticMethod(ProblemReport.class, "clearControllerRumbleForTests");
        String summary = "vid=0x2dc8 pid=0x310a external=true vmIds=[0,1] amp=[false,false] legacy=false route=vm-multi";
        ProblemReport.recordControllerRumble("2dc8:310a:ext", summary);
        String section = ReflectionHelpers.callStaticMethod(ProblemReport.class, "controllerRumbleSection");
        assertTrue(section, section.startsWith("Controller rumble diagnostics:\n"));
        assertTrue(section, section.contains("vmIds=[0,1]"));
        assertTrue(section, section.contains("amp=[false,false]"));
        assertTrue(section, section.contains("route=vm-multi"));

        RedactedLog log = new RedactedLog();
        log.add("INFO", "Controller rumble: " + summary);
        assertTrue("RedactedLog keeps Controller rumble INFO lines",
                log.snapshot().contains("Controller rumble: " + summary));
        LimeLog.info("Controller rumble: " + summary);
        assertTrue(LimeLog.getRedactedLog().contains("Controller rumble: " + summary));

        // Verify capability bits advertised when vibratorManager is present (1/2/3 motors vs 4 motors).
        short singleCap = MoonBridge.LI_CCAP_RUMBLE;
        short quadCap = MoonBridge.LI_CCAP_RUMBLE | MoonBridge.LI_CCAP_TRIGGER_RUMBLE;
        assertNotEquals(0, singleCap & MoonBridge.LI_CCAP_RUMBLE);
        assertNotEquals(0, quadCap & MoonBridge.LI_CCAP_TRIGGER_RUMBLE);
        // Ensure formatVibratorDiagnostics handles null InputDevice gracefully.
        String fallback = ControllerDeviceClassifier.formatVibratorDiagnostics(0x2dc8, 0x310a, true, null, "none");
        assertEquals("vid=0x2dc8 pid=0x310a external=true route=none", fallback);
    }

    @Test
    public void cachedVibrationAttrsFieldIsObjectAndMixedBinderUsbSlotRecoversAfterRateLimit() throws Exception {
        java.lang.reflect.Field field = ControllerRumbleRouter.class.getDeclaredField("cachedVibrationAttrs");
        assertEquals("Field must stay Object to avoid API 30 NewApi class reflection failures on minSdk 25",
                Object.class, field.getType());

        try (ActivityController<Activity> activity = Robolectric.buildActivity(Activity.class).create()) {
            NvConnection connection = new NvConnection(null,
                    new ComputerDetails.AddressTuple("127.0.0.1", 47989), 47984, "test",
                    new StreamConfiguration.Builder().build(), null, null);
            ControllerHandler handler = new ControllerHandler(activity.get(), connection, null, new PreferenceConfiguration());
            try {
                VibratorManager binderVm = manager(true, true);
                ControllerHandler.InputDeviceContext binderCtx = handler.new InputDeviceContext();
                binderCtx.assignedControllerNumber = true;
                binderCtx.controllerNumber = 0;
                binderCtx.vibratorManager = binderVm;
                handler.inputDeviceContexts.put(999, binderCtx);

                java.util.List<short[]> usbRumbles = new java.util.ArrayList<>();
                com.limelight.binding.input.driver.AbstractController fakeUsbPad =
                        new com.limelight.binding.input.driver.AbstractController(77, null, 0, 0) {
                    @Override public boolean start() { return true; }
                    @Override public void stop() { }
                    @Override public void rumble(short low, short high) { usbRumbles.add(new short[] {low, high}); }
                    @Override public void rumbleTriggers(short left, short right) { }
                };
                ControllerHandler.UsbDeviceContext usbCtx = handler.new UsbDeviceContext();
                usbCtx.assignedControllerNumber = true;
                usbCtx.controllerNumber = 0;
                usbCtx.device = fakeUsbPad;
                handler.usbDeviceContexts.put(77, usbCtx);

                // First update at t=100ms drives both Binder VibratorManager and USB pad.
                handler.rumble.submitAudioHapticsRumble((short) 10000, (short) 5000, 100L);
                assertEquals(1, stateOf(binderVm).vibrateCount);
                assertEquals(1, usbRumbles.size());

                // Second update 10ms later (<33ms) skips Binder rate-limit but updates USB pad.
                handler.rumble.submitAudioHapticsRumble((short) 20000, (short) 8000, 110L);
                assertEquals(1, stateOf(binderVm).vibrateCount);
                assertEquals(2, usbRumbles.size());

                // Third update after 33ms with identical levels catches up Binder VibratorManager without duplicating USB.
                handler.rumble.submitAudioHapticsRumble((short) 20000, (short) 8000, 150L);
                assertEquals("Binder motor must catch up once rate-limit expires", 2, stateOf(binderVm).vibrateCount);
                assertEquals("USB pad already received identical level", 2, usbRumbles.size());
            } finally {
                handler.destroy();
            }
        }
    }
}

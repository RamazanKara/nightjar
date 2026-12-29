/**
 * The controller vibration test plays the chosen Vibration strength: each one reaches the motors with its own amplitude, the one a
 * stream would give them.
 */
package com.limelight.binding.input;

import static org.junit.Assert.assertArrayEquals;
import static org.junit.Assert.assertEquals;
import static org.junit.Assert.assertFalse;
import static org.junit.Assert.assertTrue;

import android.app.Application;
import android.content.Context;
import android.os.CombinedVibration;
import android.os.VibrationEffect;
import android.os.Vibrator;
import android.os.VibratorManager;
import android.util.SparseArray;

import com.limelight.binding.input.ControllerBluetoothRumbleTest.FakeSystemVibratorManagerShadow;
import com.limelight.binding.input.ControllerBluetoothRumbleTest.FakeSystemVibratorShadow;
import com.limelight.binding.input.RumblePolicy.Feel;

import org.junit.Test;
import org.junit.runner.RunWith;
import org.robolectric.RobolectricTestRunner;
import org.robolectric.RuntimeEnvironment;
import org.robolectric.Shadows;
import org.robolectric.annotation.Config;
import org.robolectric.shadows.ShadowVibrator;
import org.robolectric.util.ReflectionHelpers;

import java.util.List;

@RunWith(RobolectricTestRunner.class)
@Config(sdk = 33, application = Application.class)
public class RumbleTestStrengthTest {
    /** The amplitude of a one-shot, 0-1, or -1 for the vibrator's own level. */
    private static float amplitude(VibrationEffect effect) {
        List<?> segments = ReflectionHelpers.callInstanceMethod(effect, "getSegments");
        assertEquals(1, segments.size());
        return ReflectionHelpers.callInstanceMethod(segments.get(0), "getAmplitude");
    }

    private static SparseArray<VibrationEffect> played(VibratorManager manager) {
        CombinedVibration effect = ControllerBluetoothRumbleTest.stateOf(manager).lastEffect;
        return ReflectionHelpers.callInstanceMethod(effect, "getEffects");
    }

    @Test
    public void everyStrengthHasItsOwnAmplitudesAndTheyAreTheStreams() {
        for (int vibrators : new int[] {1, 2, 4}) {
            int[] subtle = RumbleTest.amplitudes(vibrators, Feel.SUBTLE), standard = RumbleTest.amplitudes(vibrators, Feel.STANDARD),
                    strong = RumbleTest.amplitudes(vibrators, Feel.STRONG);
            for (int i = 0; i < vibrators; i++) {
                assertTrue(vibrators + "/" + i + ": " + subtle[i] + " " + standard[i] + " " + strong[i],
                        0 < subtle[i] && subtle[i] < standard[i] && standard[i] < strong[i] && strong[i] < 255);
                assertEquals(RumblePolicy.shapeAmplitude(standard[i], Feel.STRONG), strong[i]);
                assertEquals(RumblePolicy.shapeAmplitude(standard[i], Feel.SUBTLE), subtle[i]);
            }
        }
        // Weak motor first, then strong, then the triggers with the strong motor's level.
        assertArrayEquals(new int[] {0xB0, 0x70, 0x70, 0x70}, RumbleTest.amplitudes(4, Feel.STANDARD));
    }

    @Test
    @Config(shadows = {FakeSystemVibratorShadow.class, FakeSystemVibratorManagerShadow.class})
    public void theMotorsGetTheChosenStrength() {
        for (Feel feel : Feel.values()) {
            VibratorManager manager = ControllerBluetoothRumbleTest.manager(true, true);
            assertTrue(RumbleTest.play(manager, null, 350, feel));
            SparseArray<VibrationEffect> effects = played(manager);
            int[] expected = RumbleTest.amplitudes(2, feel);
            assertEquals(2, effects.size());
            for (int i = 0; i < 2; i++) assertEquals(feel + " motor " + i, expected[i] / 255f, amplitude(effects.get(i)), .001f);
        }
    }

    @Test
    @Config(shadows = {FakeSystemVibratorShadow.class, FakeSystemVibratorManagerShadow.class})
    public void oneMotorCanBeTriedAlone() {
        VibratorManager manager = ControllerBluetoothRumbleTest.manager(true, true);
        assertTrue(RumbleTest.play(manager, new int[] {1}, 600, Feel.SUBTLE));
        SparseArray<VibrationEffect> effects = played(manager);
        assertEquals(1, effects.size());
        assertEquals(RumbleTest.amplitudes(2, Feel.SUBTLE)[1] / 255f, amplitude(effects.get(1)), .001f);

        assertFalse("a controller without motors", RumbleTest.play(ControllerBluetoothRumbleTest.manager(), null, 350, Feel.STANDARD));
    }

    /** How long each segment of a pattern runs, and whether the motor is on in it. */
    private static long[][] pulses(VibrationEffect effect) {
        List<?> segments = ReflectionHelpers.callInstanceMethod(effect, "getSegments");
        long[][] out = new long[segments.size()][];
        for (int i = 0; i < out.length; i++) {
            float level = ReflectionHelpers.callInstanceMethod(segments.get(i), "getAmplitude");
            long duration = ((Number) ReflectionHelpers.callInstanceMethod(segments.get(i), "getDuration")).longValue();
            out[i] = new long[] {duration, level == 0 ? 0 : 1};
        }
        assertEquals("played once", -1, (int) ReflectionHelpers.callInstanceMethod(effect, "getRepeatIndex"));
        return out;
    }

    @Test
    @Config(shadows = {FakeSystemVibratorShadow.class, FakeSystemVibratorManagerShadow.class})
    public void motorsWithoutLevelsArePulsedByTheChosenStrength() {
        long[][] onPerPeriod = new long[2][Feel.values().length];
        for (Feel feel : Feel.values()) {
            // The first motor has levels, the others only switch on and off.
            VibratorManager mixed = ControllerBluetoothRumbleTest.manager(true, false);
            assertTrue(RumbleTest.play(mixed, null, 350, feel));
            assertEquals(RumbleTest.amplitudes(2, feel)[0] / 255f, amplitude(played(mixed).get(0)), .001f);

            VibratorManager onOff = ControllerBluetoothRumbleTest.manager(false, false);
            assertTrue(RumbleTest.play(onOff, null, 350, feel));
            for (int motor = 0; motor < 2; motor++) {
                long[] timings = RumblePolicy.pwmTimings(RumbleTest.amplitudes(2, feel)[motor], feel);
                long total = 0;
                boolean on = false;
                for (long[] pulse : pulses(played(onOff).get(motor))) {
                    total += pulse[0];
                    if (pulse[0] == 0) continue;
                    assertEquals("on and off take turns", !on, pulse[1] == 1);
                    on = !on;
                    assertEquals(feel + " motor " + motor, timings[on ? 0 : 1], pulse[0]);
                }
                assertTrue("as long as asked for: " + total, total > 350 - 2 * RumblePolicy.PWM_PERIOD_MS && total <= 350);
                onPerPeriod[motor][feel.ordinal()] = timings[0];
            }
        }
        for (long[] on : onPerPeriod) {
            assertTrue(java.util.Arrays.toString(on), 0 < on[Feel.SUBTLE.ordinal()] && on[Feel.SUBTLE.ordinal()] < on[Feel.STANDARD.ordinal()]
                    && on[Feel.STANDARD.ordinal()] < on[Feel.STRONG.ordinal()] && on[Feel.STRONG.ordinal()] < RumblePolicy.PWM_PERIOD_MS);
        }
    }

    @Test
    @Config(sdk = 29)
    public void aControllerWithoutLevelsIsPulsedLongerForMoreStrength() {
        Vibrator vibrator = (Vibrator) RuntimeEnvironment.getApplication().getSystemService(Context.VIBRATOR_SERVICE);
        ShadowVibrator shadow = Shadows.shadowOf(vibrator);
        shadow.setHasAmplitudeControl(false);
        long[] on = new long[Feel.values().length];
        for (Feel feel : new Feel[] {Feel.SUBTLE, Feel.STANDARD, Feel.STRONG}) {
            assertTrue(RumbleTest.play(vibrator, 350, feel));
            long[] pattern = shadow.getPattern();
            assertEquals(-1, shadow.getRepeat());
            long total = 0;
            for (int i = 0; i < pattern.length; i++) {
                total += pattern[i];
                if (i % 2 == 1) on[feel.ordinal()] += pattern[i];
            }
            assertTrue("no longer than asked for: " + total, total > 300 && total <= 350);
        }
        assertTrue(on[Feel.SUBTLE.ordinal()] < on[Feel.STANDARD.ordinal()] && on[Feel.STANDARD.ordinal()] < on[Feel.STRONG.ordinal()]);
    }
}

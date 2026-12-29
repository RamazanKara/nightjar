/**
 * The vibration a controller test plays: one level of a game's rumble, shaped by the chosen Vibration strength with the curve
 * a stream uses. The levels are the desktop's ({@code Gamepads::test_rumble_pad}). They sit in the middle of the range on
 * purpose: at full level Strong and Standard are the same.
 */
package com.limelight.binding.input;

import android.os.Build;
import android.os.CombinedVibration;
import android.os.VibrationEffect;
import android.os.Vibrator;
import android.os.VibratorManager;

import androidx.annotation.RequiresApi;

public final class RumbleTest {
    /** The game's level for the strong (low frequency) and the weak (high frequency) motor. */
    public static final short STRONG_MOTOR = 0x7000, WEAK_MOTOR = (short) 0xB000;

    private RumbleTest() { }

    /** What a controller with one motor gets of both levels, 0-255 before the strength ({@code single_motor_amplitude}). */
    public static int singleLevel() {
        return Math.min(255, (int) (((STRONG_MOTOR & 0xFFFF) >> 8) * 0.80 + ((WEAK_MOTOR & 0xFFFF) >> 8) * 0.33));
    }

    /** The 0-255 amplitude of each vibrator in ID order: weak, strong, then the triggers ({@link ControllerTestModel#motors}). */
    public static int[] amplitudes(int vibrators, RumblePolicy.Feel feel) {
        int[] out = new int[vibrators];
        boolean separate = ControllerTestModel.motors(vibrators).length > 0;
        for (int i = 0; i < vibrators; i++) {
            int level = !separate ? singleLevel() : ((i == 0 ? WEAK_MOTOR : STRONG_MOTOR) & 0xFFFF) >> 8;
            out[i] = RumblePolicy.shapeAmplitude(level, feel);
        }
        return out;
    }

    /** Plays the test on {@code only} of the controller's vibrators, or on all of them for null. */
    @RequiresApi(Build.VERSION_CODES.S)
    public static boolean play(VibratorManager manager, int[] only, long durationMs, RumblePolicy.Feel feel) {
        int[] ids = manager.getVibratorIds();
        int[] amplitudes = amplitudes(ids.length, feel);
        CombinedVibration.ParallelCombination all = CombinedVibration.startParallel();
        boolean any = false;
        for (int i = 0; i < ids.length; i++) {
            if (amplitudes[i] <= 0 || only != null && !contains(only, ids[i])) continue;
            Vibrator motor = manager.getVibrator(ids[i]);
            // A motor that only switches on and off is pulsed, so the strengths can be told apart on it too. In a stream such a
            // motor of a VibratorManager runs at its own level whatever the strength (ControllerRumbleRouter.motorEffect).
            all.addVibrator(ids[i], motor != null && motor.hasAmplitudeControl()
                    ? VibrationEffect.createOneShot(durationMs, amplitudes[i])
                    : VibrationEffect.createWaveform(pulses(amplitudes[i], durationMs, feel), -1));
            any = true;
        }
        if (any) manager.vibrate(all.combine());
        return any;
    }

    /** Plays the test on a controller Android gives one vibrator. Without amplitudes it is pulsed, as in a stream. */
    @SuppressWarnings("deprecation")
    public static boolean play(Vibrator vibrator, long durationMs, RumblePolicy.Feel feel) {
        int amplitude = amplitudes(1, feel)[0];
        if (amplitude <= 0) return false;
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.O && vibrator.hasAmplitudeControl()) {
            vibrator.vibrate(VibrationEffect.createOneShot(durationMs, amplitude));
        } else {
            vibrator.vibrate(pulses(amplitude, durationMs, feel), -1);
        }
        return true;
    }

    /** Off and on times in milliseconds, starting with an off, for a vibrator without amplitudes. */
    static long[] pulses(int amplitude, long durationMs, RumblePolicy.Feel feel) {
        long[] onOff = RumblePolicy.pwmTimings(amplitude, feel);
        int periods = (int) Math.max(1, durationMs / RumblePolicy.PWM_PERIOD_MS);
        long[] out = new long[periods * 2];
        for (int i = 0; i < periods; i++) {
            out[2 * i] = i == 0 ? 0 : onOff[1];
            out[2 * i + 1] = onOff[0];
        }
        return out;
    }

    private static boolean contains(int[] ids, int id) {
        for (int each : ids) if (each == id) return true;
        return false;
    }
}

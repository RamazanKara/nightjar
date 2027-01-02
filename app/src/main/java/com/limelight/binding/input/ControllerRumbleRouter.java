package com.limelight.binding.input;

import android.annotation.TargetApi;
import android.media.AudioAttributes;
import android.os.Build;
import android.os.CombinedVibration;
import android.os.SystemClock;
import android.os.VibrationAttributes;
import android.os.VibrationEffect;
import android.os.Vibrator;
import android.os.VibratorManager;

import com.limelight.binding.input.driver.AbstractController;
import com.limelight.binding.input.haptics.SteamHapticsDecoder;
import com.limelight.binding.input.haptics.UsbRumbleSink;
import com.limelight.nvstream.jni.MoonBridge;
import com.limelight.nvstream.jni.NightjarInputJni;
import com.limelight.preferences.PreferenceConfiguration;

import java.util.ArrayList;
import java.util.Arrays;
import java.util.Collections;
import java.util.HashMap;
import java.util.HashSet;
import java.util.Iterator;
import java.util.List;
import java.util.Map;
import java.util.Set;

/**
 * Routes motor and trigger rumble requests from the host to Android {@link VibratorManager} /
 * {@link Vibrator} motors, NVIDIA SHIELD controllers, USB drivers, and phone-vibrator fallback
 * with focus pause/resume handling for {@link ControllerHandler}.
 */
final class ControllerRumbleRouter {
    /** SC26 both-pads-off command (0x82, side=2, cmd=0, gain=0) sent to active native SC26 pads on focus pause. */
    private static final byte[] STEAM_HAPTIC_BOTH_OFF = new byte[] {(byte) 0x82, 2, 0, 0};

    private static final class SteamMotorHold {
        short leftMag;
        long leftUntilMs = Long.MIN_VALUE;
        short rightMag;
        long rightUntilMs = Long.MIN_VALUE;

        void apply(int sides, short low, short high, int holdMs, long nowMs) {
            if ((sides & SteamHapticsDecoder.SIDE_LEFT) != 0) {
                if (low == 0 || holdMs <= 0) {
                    leftMag = 0;
                    leftUntilMs = Long.MIN_VALUE;
                } else {
                    leftMag = low;
                    leftUntilMs = nowMs + holdMs;
                }
            }
            if ((sides & SteamHapticsDecoder.SIDE_RIGHT) != 0) {
                if (high == 0 || holdMs <= 0) {
                    rightMag = 0;
                    rightUntilMs = Long.MIN_VALUE;
                } else {
                    rightMag = high;
                    rightUntilMs = nowMs + holdMs;
                }
            }
        }

        short lowAt(long nowMs) {
            if (leftMag != 0 && leftUntilMs != Long.MIN_VALUE && nowMs < leftUntilMs) {
                return leftMag;
            }
            leftMag = 0;
            leftUntilMs = Long.MIN_VALUE;
            return 0;
        }

        short highAt(long nowMs) {
            if (rightMag != 0 && rightUntilMs != Long.MIN_VALUE && nowMs < rightUntilMs) {
                return rightMag;
            }
            rightMag = 0;
            rightUntilMs = Long.MIN_VALUE;
            return 0;
        }

        long nextDeadline() {
            long min = Long.MAX_VALUE;
            if (leftMag != 0 && leftUntilMs != Long.MIN_VALUE) {
                min = Math.min(min, leftUntilMs);
            }
            if (rightMag != 0 && rightUntilMs != Long.MIN_VALUE) {
                min = Math.min(min, rightUntilMs);
            }
            return min;
        }
    }

    private static final int FAST_SLOTS = 16;
    private static final long SECONDARY_VIBRATOR_MIN_INTERVAL_MS = 33L;

    // Stored as Object so minSdk 25 class reflection never loads API 30 VibrationAttributes eagerly.
    private static volatile Object cachedVibrationAttrs;
    private static volatile AudioAttributes cachedGameAudioAttrs;

    private static final class SecondarySlotCache {
        private final long[] fast = new long[FAST_SLOTS];
        private final boolean[] hasFast = new boolean[FAST_SLOTS];
        private Map<Short, Long> overflow;

        long get(short slot) {
            if (slot >= 0 && slot < FAST_SLOTS) {
                return hasFast[slot] ? fast[slot] : 0L;
            }
            if (overflow != null) {
                Long prev = overflow.get(slot);
                return prev != null ? prev : 0L;
            }
            return 0L;
        }

        void put(short slot, long packed) {
            if (slot >= 0 && slot < FAST_SLOTS) {
                if (packed == 0L) {
                    hasFast[slot] = false;
                    fast[slot] = 0L;
                } else {
                    hasFast[slot] = true;
                    fast[slot] = packed;
                }
                return;
            }
            if (packed == 0L) {
                if (overflow != null) {
                    overflow.remove(slot);
                }
            } else {
                if (overflow == null) {
                    overflow = new HashMap<>(4);
                }
                overflow.put(slot, packed);
            }
        }

        void remove(short slot) {
            if (slot >= 0 && slot < FAST_SLOTS) {
                hasFast[slot] = false;
                fast[slot] = 0L;
            } else if (overflow != null) {
                overflow.remove(slot);
            }
        }

        void clear() {
            Arrays.fill(hasFast, false);
            Arrays.fill(fast, 0L);
            if (overflow != null) {
                overflow.clear();
            }
        }
    }

    private final ControllerHandler handler;
    private final int[] rumblePauseOut = new int[81];
    private final int[] rumbleAmpOut = new int[4];
    private final long[] rumbleSingleOut = new long[3];
    private final long[] singlePwmPattern = new long[3];
    private final long[] steamPwmOut = new long[2];
    private final int[] steamDecodeOut = new int[SteamHapticsDecoder.OUT_LEN];
    private final RumblePriorityTracker.ResolvedRumble scratchResolved =
            new RumblePriorityTracker.ResolvedRumble((short) 0, (short) 0, RumblePriorityTracker.Source.NONE);
    private final short[] activeSlotsFast = new short[FAST_SLOTS];
    private List<Short> activeSlotsOverflow;
    // Under handler.rumbleLock: while the stream has no focus the motors stay off, and the host's latest
    // levels per controller number ({low, high, left trigger, right trigger}) come back with focus.
    private boolean rumblePaused;
    // Under handler.rumbleLock: arbitrates host rumble, Steam haptics, hardware waveforms, authored fallback, and audio-to-haptics.
    final RumblePriorityTracker priority = new RumblePriorityTracker();
    private final SecondarySlotCache secondaryOtherCache = new SecondarySlotCache();
    private final SecondarySlotCache secondaryBinderCache = new SecondarySlotCache();
    private final long[] lastSecondaryVibratorMsFast = new long[FAST_SLOTS];
    private final Map<Short, SteamMotorHold> steamSlotMotors = new HashMap<>();
    private final Set<Short> steamNativeActiveSlots = new HashSet<>();
    private boolean standardDeviceRumbleActive;
    private boolean steamDeviceActive;
    private boolean steamDeviceContinuous;
    private long steamDeviceUntilMs = Long.MIN_VALUE;
    private Vibrator cachedPrimitiveVibrator;
    private boolean supportsLowTickPrimitive;
    private boolean supportsTickPrimitive;
    private boolean supportsClickPrimitive;
    private final Runnable expireSteamHapticsRunnable = () -> expireSteamHaptics(SystemClock.uptimeMillis());
    private final Runnable expireFallbackRunnable = () -> expireAuthoredFallbackRumble(SystemClock.uptimeMillis());
    private final Runnable reapplyAdaptiveTriggersRunnable = this::reapplyAdaptiveTriggersOnOutputs;

    ControllerRumbleRouter(ControllerHandler handler) {
        this.handler = handler;
    }

    /**
     * Without focus the pads and the phone stop vibrating instead of running on until the game sends
     * a zero; with focus back the host's latest levels play again.
     */
    void pauseRumble(boolean paused) {
        synchronized (handler.rumbleLock) {
            int count = NightjarInputJni.rumbleSetPaused(handler.rumbleStateHandle, paused, handler.stopped, rumblePauseOut);
            int kind = rumblePauseOut[0];
            if (kind == 0) {
                return;
            }
            rumblePaused = paused;
            if (kind == 1) {
                for (ControllerHandler.InputDeviceContext deviceContext : handler.inputDeviceContexts.values()) {
                    deviceContext.cancelMotors();
                    deviceContext.vibratorThrottle.reset();
                }
                for (UsbRumbleSink sink : handler.companionRumbleSinks.values()) {
                    sink.rumble((short) 0, (short) 0, (short) 0, (short) 0);
                }
                handler.backgroundThreadHandler.removeCallbacks(expireSteamHapticsRunnable);
                Set<Short> stoppedUsbSlots = new HashSet<>();
                for (int i = 0; i < count; i++) {
                    short controllerNumber = (short) rumblePauseOut[1 + i];
                    stoppedUsbSlots.add(controllerNumber);
                    List<AbstractController> usbPads = handler.usb.usbPadsOf(controllerNumber);
                    if (usbPads == null || usbPads.isEmpty()) continue;
                    synchronized (handler.usbRumbleLock) {
                        if (handler.stopped) return;
                        for (AbstractController pad : usbPads) {
                            pad.rumble((short) 0, (short) 0);
                            pad.rumbleTriggers((short) 0, (short) 0);
                        }
                    }
                }
                // Trigger effects and rumble made from sound or waveforms are no host rumble level, so no
                // slot above stands for them. Every pad is told: a release still on its way finds rumble
                // paused and sends nothing.
                for (ControllerHandler.UsbDeviceContext ctx : handler.usbDeviceContexts.valuesSnapshot()) {
                    synchronized (handler.usbRumbleLock) {
                        if (handler.stopped) return;
                        if (ctx.destroyed || ctx.device == null) continue;
                        if (!stoppedUsbSlots.contains(ctx.controllerNumber)) ctx.device.rumble((short) 0, (short) 0);
                        if (usbHasTriggerMotors(ctx)) ctx.device.rumbleTriggers((short) 0, (short) 0);
                    }
                }
                for (short slot : steamSlotMotors.keySet()) {
                    if (stoppedUsbSlots.contains(slot)) continue;
                    List<AbstractController> usbPads = handler.usb.usbPadsOf(slot);
                    if (usbPads == null || usbPads.isEmpty()) continue;
                    synchronized (handler.usbRumbleLock) {
                        if (handler.stopped) return;
                        for (AbstractController pad : usbPads) {
                            if (!pad.supportsNativeSteamHaptic()) {
                                pad.rumble((short) 0, (short) 0);
                            }
                        }
                    }
                }
                for (short slot : steamNativeActiveSlots) {
                    List<AbstractController> usbPads = handler.usb.usbPadsOf(slot);
                    if (usbPads == null || usbPads.isEmpty()) continue;
                    synchronized (handler.usbRumbleLock) {
                        if (handler.stopped) return;
                        for (AbstractController pad : usbPads) {
                            if (pad.supportsNativeSteamHaptic()) {
                                pad.steamHaptic(STEAM_HAPTIC_BOTH_OFF);
                            }
                        }
                    }
                }
                steamSlotMotors.clear();
                steamNativeActiveSlots.clear();
                priority.clearSteamHaptics();
                standardDeviceRumbleActive = false;
                steamDeviceActive = false;
                steamDeviceContinuous = false;
                steamDeviceUntilMs = Long.MIN_VALUE;
                priority.setDeviceHostRumble(false, SystemClock.uptimeMillis());
                if (handler.deviceVibrator != null) {
                    handler.deviceVibrator.cancel();
                }
                clearLastSecondarySentLocked();
            }
            else if (kind == 2) {
                for (int i = 0; i < count; i++) {
                    int base = 1 + i * 5;
                    short slot = (short) rumblePauseOut[base];
                    short low = (short) rumblePauseOut[base + 1];
                    short high = (short) rumblePauseOut[base + 2];
                    short lt = (short) rumblePauseOut[base + 3];
                    short rt = (short) rumblePauseOut[base + 4];
                    if (low != 0 || high != 0) rumble(slot, low, high);
                    if (lt != 0 || rt != 0) rumbleTriggers(slot, lt, rt);
                }
                reapplyAdaptiveTriggers();
            }
        }
    }

    private short[] levelsOf(short controllerNumber) {
        short[] levels = handler.rumbleLevels.get(controllerNumber);
        if (levels == null) {
            levels = new short[4];
            handler.rumbleLevels.put(controllerNumber, levels);
        }
        return levels;
    }

    /** A motor level after the chosen rumble feel. */
    private short feel(short level) {
        return RumblePolicy.shapeMotor(level, handler.rumbleFeel);
    }

    @TargetApi(31)
    static VibrationEffect motorEffect(VibratorManager vm, int vibratorId, int amplitude) {
        Vibrator motor = vm.getVibrator(vibratorId);
        int effectiveAmplitude = (motor != null && motor.hasAmplitudeControl())
                ? amplitude
                : VibrationEffect.DEFAULT_AMPLITUDE;
        return VibrationEffect.createOneShot(InputRumbleThrottle.ONE_SHOT_MS, effectiveAmplitude);
    }

    @TargetApi(31)
    static VibrationAttributes rumbleVibrationAttributes() {
        Object cached = cachedVibrationAttrs;
        if (cached != null) {
            return (VibrationAttributes) cached;
        }
        VibrationAttributes.Builder builder = new VibrationAttributes.Builder();
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU) {
            // USAGE_MEDIA is Android 13+'s usage for game/media rumble (bypasses Touch Feedback
            // toggles; USAGE_HARDWARE_FEEDBACK is reserved for physical buttons/sensors and can
            // be suppressed by hardware-feedback policies on Android TV).
            builder.setUsage(VibrationAttributes.USAGE_MEDIA);
        }
        VibrationAttributes built = builder.build();
        cachedVibrationAttrs = built;
        return built;
    }

    private static AudioAttributes gameAudioAttributes() {
        AudioAttributes cached = cachedGameAudioAttrs;
        if (cached != null) {
            return cached;
        }
        cached = new AudioAttributes.Builder()
                .setUsage(AudioAttributes.USAGE_GAME)
                .build();
        cachedGameAudioAttrs = cached;
        return cached;
    }

    @TargetApi(31)
    private void rumbleDualVibrators(VibratorManager vm, short lowFreqMotor, short highFreqMotor) {
        int[] vibratorIds = vm.getVibratorIds();
        if (vibratorIds == null || vibratorIds.length == 0) {
            vm.cancel();
            return;
        }
        if (vibratorIds.length == 1) {
            int simulatedAmplitude = NightjarInputJni.rumblePlanSingle(
                    lowFreqMotor, highFreqMotor, handler.rumbleFeel.ordinal(), 100, rumbleSingleOut);
            if (simulatedAmplitude == 0) {
                vm.cancel();
                return;
            }
            CombinedVibration.ParallelCombination combo = CombinedVibration.startParallel();
            combo.addVibrator(vibratorIds[0], motorEffect(vm, vibratorIds[0], simulatedAmplitude));
            vm.vibrate(combo.combine(), rumbleVibrationAttributes());
            return;
        }
        if (!NightjarInputJni.rumblePlanDual(lowFreqMotor, highFreqMotor, handler.rumbleFeel.ordinal(), rumbleAmpOut)) {
            vm.cancel();
            return;
        }
        CombinedVibration.ParallelCombination combo = CombinedVibration.startParallel();
        int count = Math.min(vibratorIds.length, 2);
        boolean added = false;
        for (int i = 0; i < count; i++) {
            if (rumbleAmpOut[i] != 0) {
                combo.addVibrator(vibratorIds[i], motorEffect(vm, vibratorIds[i], rumbleAmpOut[i]));
                added = true;
            }
        }
        if (!added) {
            vm.cancel();
            return;
        }
        vm.vibrate(combo.combine(), rumbleVibrationAttributes());
    }

    @TargetApi(31)
    private void rumbleQuadVibrators(VibratorManager vm, short lowFreqMotor, short highFreqMotor, short leftTrigger, short rightTrigger) {
        if (!NightjarInputJni.rumblePlanQuad(lowFreqMotor, highFreqMotor, leftTrigger, rightTrigger, handler.rumbleFeel.ordinal(), rumbleAmpOut)) {
            vm.cancel();
            return;
        }

        int[] vibratorIds = vm.getVibratorIds();
        if (vibratorIds == null || vibratorIds.length == 0) {
            vm.cancel();
            return;
        }
        CombinedVibration.ParallelCombination combo = CombinedVibration.startParallel();
        int count = Math.min(vibratorIds.length, rumbleAmpOut.length);
        boolean added = false;
        for (int i = 0; i < count; i++) {
            if (rumbleAmpOut[i] != 0) {
                combo.addVibrator(vibratorIds[i], motorEffect(vm, vibratorIds[i], rumbleAmpOut[i]));
                added = true;
            }
        }
        if (!added) {
            vm.cancel();
            return;
        }
        vm.vibrate(combo.combine(), rumbleVibrationAttributes());
    }

    private void rumbleSingleVibrator(Vibrator vibrator, short lowFreqMotor, short highFreqMotor) {
        int simulatedAmplitude = NightjarInputJni.rumblePlanSingle(
                lowFreqMotor, highFreqMotor, handler.rumbleFeel.ordinal(), 100, rumbleSingleOut);
        vibrateSinglePlan(vibrator, simulatedAmplitude, rumbleSingleOut[0], rumbleSingleOut[1]);
    }

    private void vibrateSinglePlan(Vibrator vibrator, int simulatedAmplitude, long onTime, long offTime) {
        if (simulatedAmplitude == 0) {
            vibrator.cancel();
            return;
        }

        // Attempt to use amplitude-based control if we're on Oreo and the device
        // supports amplitude-based vibration control.
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.O) {
            if (vibrator.hasAmplitudeControl()) {
                VibrationEffect effect = VibrationEffect.createOneShot(60000, simulatedAmplitude);
                if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU) {
                    vibrator.vibrate(effect, rumbleVibrationAttributes());
                } else {
                    vibrator.vibrate(effect, gameAudioAttributes());
                }
                return;
            }
        }

        // If we reach this point, we don't have amplitude controls available, so
        // we must emulate it by PWMing the vibration. Ick.
        singlePwmPattern[0] = 0L;
        singlePwmPattern[1] = onTime;
        singlePwmPattern[2] = offTime;
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU) {
            vibrator.vibrate(VibrationEffect.createWaveform(singlePwmPattern, 0), rumbleVibrationAttributes());
        } else {
            vibrator.vibrate(singlePwmPattern, 0, gameAudioAttributes());
        }
    }

    void handleRumble(short controllerNumber, short lowFreqMotor, short highFreqMotor) {
        synchronized (handler.rumbleLock) {
            rumble(controllerNumber, lowFreqMotor, highFreqMotor);
        }
    }

    /** Stops every motor of this number before another pad gets it; answers what they played, for {@link #play}. */
    short[] still(short controllerNumber) {
        synchronized (handler.rumbleLock) {
            short[] levels = handler.rumbleLevels.get(controllerNumber);
            short[] before = levels == null ? new short[4] : levels.clone();
            rumble(controllerNumber, (short) 0, (short) 0);
            rumbleTriggers(controllerNumber, (short) 0, (short) 0);
            for (ControllerHandler.InputDeviceContext pad : handler.inputDeviceContexts.values()) {
                if (pad.assignedControllerNumber && pad.controllerNumber == controllerNumber) pad.adaptiveTriggers.clear();
            }
            for (ControllerHandler.UsbDeviceContext pad : handler.usbDeviceContexts.values()) {
                if (pad.assignedControllerNumber && pad.controllerNumber == controllerNumber) pad.adaptiveTriggers.clear();
            }
            resetSlot(controllerNumber);
            return before;
        }
    }

    /** What {@link #still} found goes on, in the pad that has the number now. */
    void play(short controllerNumber, short[] levels) {
        synchronized (handler.rumbleLock) {
            if (levels[0] != 0 || levels[1] != 0) rumble(controllerNumber, levels[0], levels[1]);
            if (levels[2] != 0 || levels[3] != 0) rumbleTriggers(controllerNumber, levels[2], levels[3]);
        }
    }

    // The pads that say which one they are just now; under handler.rumbleLock.
    private List<ControllerHandler.GenericControllerContext> greeting = Collections.emptyList();
    private int greetings;

    /**
     * These pads, one player's, vibrate for a moment, also while the menu holds the game's vibration back. Never
     * another pad, and never this device in a pad's place.
     */
    void sayHello(List<ControllerHandler.GenericControllerContext> pads, short strength, long durationMs) {
        if (!handler.rumbleAllowed) return;
        handler.hostOutputs.postDelayed(() -> {
            int mine;
            synchronized (handler.rumbleLock) {
                if (handler.stopped) return;
                endGreeting();
                greeting = pads;
                mine = ++greetings;
                for (ControllerHandler.GenericControllerContext pad : pads) greet(pad, strength);
            }
            handler.hostOutputs.postDelayed(() -> {
                synchronized (handler.rumbleLock) {
                    if (mine == greetings) endGreeting();
                }
            }, durationMs);
        }, 0);
    }

    private void endGreeting() {
        for (ControllerHandler.GenericControllerContext pad : greeting) {
            greet(pad, (short) 0);
            // The game's own vibration, unless the menu holds it back: then it comes with the rest.
            short[] levels = rumblePaused ? null : handler.rumbleLevels.get(pad.controllerNumber);
            if (levels != null) play(pad.controllerNumber, levels.clone());
        }
        greeting = Collections.emptyList();
    }

    private void greet(ControllerHandler.GenericControllerContext pad, short level) {
        if (pad instanceof ControllerHandler.UsbDeviceContext) {
            ControllerHandler.UsbDeviceContext usb = (ControllerHandler.UsbDeviceContext) pad;
            synchronized (handler.usbRumbleLock) {
                if (!usb.destroyed && usb.device != null) usb.device.rumble(feel(level), feel(level));
            }
            return;
        }
        ControllerHandler.InputDeviceContext input = (ControllerHandler.InputDeviceContext) pad;
        if (input.destroyed) return;
        UsbRumbleSink companion = handler.companionRumbleSinks.get(input.controllerNumber);
        if (companion != null) companion.rumble(feel(level), feel(level));
        else if (handler.throttleInputRumble && hasInputVibrator(input)) {
            requestInputDeviceVibrator(input, level, level, (short) 0, (short) 0, false);
        } else driveInputDeviceVibrator(input, level, level, (short) 0, (short) 0);
    }

    private void rumble(short controllerNumber, short lowFreqMotor, short highFreqMotor) {
        boolean foundMatchingDevice = false;
        boolean vibrated = false;

        int state = NightjarInputJni.rumbleRecordMotor(
                handler.rumbleStateHandle, controllerNumber, lowFreqMotor, highFreqMotor, handler.stopped);
        if ((state & 1) == 0) {
            return;
        }
        boolean active = (state & 2) != 0;
        short[] levels = levelsOf(controllerNumber);
        levels[0] = lowFreqMotor;
        levels[1] = highFreqMotor;
        long nowMs = SystemClock.uptimeMillis();
        priority.setHostRumble(controllerNumber, lowFreqMotor, highFreqMotor, nowMs);
        removeLastSecondarySentLocked(controllerNumber);

        for (ControllerHandler.InputDeviceContext deviceContext : handler.inputDeviceContexts.values()) {

            if (deviceContext.assignedControllerNumber && deviceContext.controllerNumber == controllerNumber) {
                foundMatchingDevice = true;

                // Also while rumble is paused: a trigger update right after it resumes re-sends both
                // motor levels, and must not bring back the ones from before the pause.
                deviceContext.lowFreqMotor = lowFreqMotor;
                deviceContext.highFreqMotor = highFreqMotor;
                if (!active) continue;

                if (applyInputDeviceRumble(deviceContext)) {
                    vibrated = true;
                }
            }
        }
        if (!active) return;

        List<AbstractController> usbPads = handler.usb.usbPadsOf(controllerNumber);
        if (usbPads == null) {
            return;
        }
        if (!usbPads.isEmpty()) {
            foundMatchingDevice = vibrated = true;
            synchronized (handler.usbRumbleLock) {
                if (handler.stopped) {
                    return;
                }
                for (AbstractController pad : usbPads) {
                    pad.rumble(feel(lowFreqMotor), feel(highFreqMotor));
                }
            }
        }

        int route = NightjarInputJni.rumbleDeviceVibratorRoute(
                handler.rumbleStateHandle, controllerNumber, lowFreqMotor, highFreqMotor,
                // Mirroring only removes the pad-success veto. Policy still owns Player 1, strength and stops.
                foundMatchingDevice, vibrated && !handler.prefConfig.vibrateAlways, handler.prefConfig.onscreenController,
                handler.prefConfig.onlyL3R3, handler.prefConfig.vibrateOsc,
                handler.prefConfig.vibrateFallbackToDevice, handler.prefConfig.vibrateFallbackToDeviceStrength,
                rumbleSingleOut);
        if (route == 1) {
            standardDeviceRumbleActive = rumbleSingleOut[0] != 0;
            priority.setDeviceHostRumble(standardDeviceRumbleActive || steamDeviceActive, nowMs);
            if (handler.deviceVibrator != null && (rumbleSingleOut[0] != 0 || !steamDeviceActive)) {
                vibrateSinglePlan(handler.deviceVibrator, (int) rumbleSingleOut[0], rumbleSingleOut[1], rumbleSingleOut[2]);
            }
            if (handler.stopped && handler.deviceVibrator != null) handler.deviceVibrator.cancel();
        }
        else if (route == 2) {
            handler.deviceVibratorForPlayerOne = true;
            standardDeviceRumbleActive = rumbleSingleOut[0] != 0;
            priority.setDeviceHostRumble(standardDeviceRumbleActive || steamDeviceActive, nowMs);
            if (handler.deviceVibrator != null && (rumbleSingleOut[0] != 0 || !steamDeviceActive)) {
                vibrateSinglePlan(handler.deviceVibrator, (int) rumbleSingleOut[0], rumbleSingleOut[1], rumbleSingleOut[2]);
            }
            if (handler.stopped && handler.deviceVibrator != null) handler.deviceVibrator.cancel();
        }
        if (lowFreqMotor == 0 && highFreqMotor == 0) {
            priority.resolveInto(controllerNumber, nowMs, scratchResolved);
            if (scratchResolved.source == RumblePriorityTracker.Source.STEAM_HAPTICS
                    || scratchResolved.source == RumblePriorityTracker.Source.AUTHORED_FALLBACK) {
                applySecondaryToSlotLocked(controllerNumber, scratchResolved.low, scratchResolved.high, nowMs, false);
            }
        }
    }

    /** Routes raw Steam Controller {@code 0x5504} haptics according to {@code list_steam_haptics_target}. */
    void handleSteamHaptic(short controllerNumber, byte[] report) {
        handleSteamHaptic(controllerNumber, report, SystemClock.uptimeMillis());
    }

    /** Deterministic-clock overload of {@link #handleSteamHaptic(short, byte[])} for unit tests. */
    void handleSteamHaptic(short controllerNumber, byte[] report, long nowMs) {
        if (handler.stopped || !handler.rumbleAllowed || report == null || report.length == 0) {
            return;
        }
        String target = PreferenceConfiguration.normalizeSteamHapticsTarget(handler.prefConfig.steamHapticsTarget);
        boolean targetsController = !PreferenceConfiguration.STEAM_HAPTICS_TARGET_DEVICE.equals(target);
        boolean targetsDevice = !PreferenceConfiguration.STEAM_HAPTICS_TARGET_CONTROLLER.equals(target);

        synchronized (handler.rumbleLock) {
            if (handler.stopped || rumblePaused || !handler.rumbleAllowed) {
                return;
            }
            List<AbstractController> usbPads = handler.usb.usbPadsOf(controllerNumber);
            if (usbPads == null) {
                return;
            }
            boolean hasNativeSc26 = false;
            for (AbstractController pad : usbPads) {
                if (pad.supportsNativeSteamHaptic()) {
                    hasNativeSc26 = true;
                    if (targetsController) {
                        pad.steamHaptic(report);
                        steamNativeActiveSlots.add(controllerNumber);
                    }
                }
            }

            boolean synthesizeForController = targetsController
                    && !hasNativeSc26
                    && hasNonSc26RumbleControllerLocked(controllerNumber, usbPads);
            if (!targetsDevice && !synthesizeForController) {
                return;
            }

            int kind = SteamHapticsDecoder.decode(report, steamDecodeOut);
            if (kind == SteamHapticsDecoder.KIND_IGNORE) {
                return;
            }
            int sides = steamDecodeOut[SteamHapticsDecoder.IDX_SIDES];
            short low = (short) steamDecodeOut[SteamHapticsDecoder.IDX_LOW];
            short high = (short) steamDecodeOut[SteamHapticsDecoder.IDX_HIGH];
            int motorHoldMs = steamDecodeOut[SteamHapticsDecoder.IDX_MOTOR_HOLD_MS];
            int deviceAmp = steamDecodeOut[SteamHapticsDecoder.IDX_DEVICE_AMPLITUDE];
            int deviceDurationMs = steamDecodeOut[SteamHapticsDecoder.IDX_DEVICE_DURATION_MS];

            if (synthesizeForController) {
                SteamMotorHold hold = steamSlotMotors.get(controllerNumber);
                if (hold == null) {
                    hold = new SteamMotorHold();
                    steamSlotMotors.put(controllerNumber, hold);
                }
                hold.apply(sides, low, high, motorHoldMs, nowMs);
                short effLow = hold.lowAt(nowMs);
                short effHigh = hold.highAt(nowMs);
                if (effLow == 0 && effHigh == 0) {
                    steamSlotMotors.remove(controllerNumber);
                }
                priority.setSteamHaptics(controllerNumber, effLow, effHigh, nowMs);
                priority.resolveInto(controllerNumber, nowMs, scratchResolved);
                if (scratchResolved.source != RumblePriorityTracker.Source.HOST) {
                    applySecondaryToSlotLocked(controllerNumber, scratchResolved.low, scratchResolved.high, nowMs, false);
                }
            }

            if (targetsDevice) {
                applySteamDeviceHapticLocked(kind, deviceAmp, deviceDurationMs, nowMs);
            }

            rescheduleSteamHapticsExpiryLocked(nowMs);
        }
    }

    /** Expires elapsed Steam haptic motor and device holds, stopping motors cleanly. */
    void expireSteamHaptics(long nowMs) {
        synchronized (handler.rumbleLock) {
            if (handler.stopped || rumblePaused) {
                return;
            }
            if (!steamSlotMotors.isEmpty()) {
                Iterator<Map.Entry<Short, SteamMotorHold>> it = steamSlotMotors.entrySet().iterator();
                while (it.hasNext()) {
                    Map.Entry<Short, SteamMotorHold> entry = it.next();
                    short slot = entry.getKey();
                    SteamMotorHold hold = entry.getValue();
                    short effLow = hold.lowAt(nowMs);
                    short effHigh = hold.highAt(nowMs);
                    if (effLow == 0 && effHigh == 0) {
                        it.remove();
                    }
                    priority.setSteamHaptics(slot, effLow, effHigh, nowMs);
                    priority.resolveInto(slot, nowMs, scratchResolved);
                    if (scratchResolved.source != RumblePriorityTracker.Source.HOST) {
                        applySecondaryToSlotLocked(slot, scratchResolved.low, scratchResolved.high, nowMs, false);
                    }
                }
            }
            if (steamDeviceActive && steamDeviceUntilMs != Long.MIN_VALUE && nowMs >= steamDeviceUntilMs) {
                boolean wasContinuous = steamDeviceContinuous;
                steamDeviceActive = false;
                steamDeviceContinuous = false;
                steamDeviceUntilMs = Long.MIN_VALUE;
                priority.setDeviceHostRumble(standardDeviceRumbleActive, nowMs);
                if (wasContinuous && !standardDeviceRumbleActive && handler.deviceVibrator != null) {
                    handler.deviceVibrator.cancel();
                }
            }
            rescheduleSteamHapticsExpiryLocked(nowMs);
        }
    }

    /** Removes any scheduled Steam haptic expiry callback without blocking on {@code rumbleLock}. */
    void cancelPendingSteamHaptics() {
        handler.backgroundThreadHandler.removeCallbacks(expireSteamHapticsRunnable);
    }

    private boolean hasNonSc26RumbleControllerLocked(short controllerNumber, List<AbstractController> usbPads) {
        if (handler.companionRumbleSinks.containsKey(controllerNumber)) {
            return true;
        }
        for (ControllerHandler.InputDeviceContext ctx : handler.inputDeviceContexts.values()) {
            if (ctx.assignedControllerNumber && ctx.controllerNumber == controllerNumber && hasInputDeviceMotor(ctx)) {
                return true;
            }
        }
        for (AbstractController pad : usbPads) {
            if (!pad.supportsNativeSteamHaptic()) {
                return true;
            }
        }
        return false;
    }

    private void applySteamDeviceHapticLocked(int kind, int amplitude, int durationMs, long nowMs) {
        Vibrator vibrator = handler.deviceVibrator;
        if (vibrator == null || !vibrator.hasVibrator()) {
            return;
        }
        if (kind == SteamHapticsDecoder.KIND_STOP) {
            boolean wasActive = steamDeviceActive;
            steamDeviceActive = false;
            steamDeviceContinuous = false;
            steamDeviceUntilMs = Long.MIN_VALUE;
            if (wasActive) {
                priority.setDeviceHostRumble(standardDeviceRumbleActive, nowMs);
                if (!standardDeviceRumbleActive) {
                    vibrator.cancel();
                }
            }
            return;
        }
        int shapedAmp = RumblePolicy.shapeAmplitude(amplitude, handler.rumbleFeel);
        if (shapedAmp <= 0 || standardDeviceRumbleActive) {
            return;
        }
        long clampedDurationMs = Math.max(1L, durationMs);
        boolean continuous = kind == SteamHapticsDecoder.KIND_CONTINUOUS;
        steamDeviceActive = true;
        steamDeviceContinuous = continuous;
        steamDeviceUntilMs = nowMs + clampedDurationMs;
        priority.setDeviceHostRumble(true, nowMs);

        if (kind == SteamHapticsDecoder.KIND_TICK || kind == SteamHapticsDecoder.KIND_CLICK) {
            vibrateDeviceSteamPulse(vibrator, kind, shapedAmp, clampedDurationMs);
        } else if (kind == SteamHapticsDecoder.KIND_PULSE) {
            vibrateDeviceSteamOneShot(vibrator, shapedAmp, clampedDurationMs);
        } else {
            vibrateDeviceSteamContinuous(vibrator, shapedAmp, clampedDurationMs);
        }
        if (handler.stopped) {
            vibrator.cancel();
        }
    }

    private void refreshDevicePrimitives(Vibrator vibrator) {
        if (vibrator == cachedPrimitiveVibrator) {
            return;
        }
        cachedPrimitiveVibrator = vibrator;
        supportsLowTickPrimitive = false;
        supportsTickPrimitive = false;
        supportsClickPrimitive = false;
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.R) {
            supportsTickPrimitive = safeSupportsPrimitive(vibrator, VibrationEffect.Composition.PRIMITIVE_TICK);
            supportsClickPrimitive = safeSupportsPrimitive(vibrator, VibrationEffect.Composition.PRIMITIVE_CLICK);
        }
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.S) {
            supportsLowTickPrimitive = safeSupportsPrimitive(vibrator, VibrationEffect.Composition.PRIMITIVE_LOW_TICK);
        }
    }

    @TargetApi(30)
    private static boolean safeSupportsPrimitive(Vibrator vibrator, int primitiveId) {
        try {
            return vibrator.areAllPrimitivesSupported(primitiveId);
        } catch (RuntimeException ignored) {
            return false;
        }
    }

    private void vibrateDeviceSteamPulse(Vibrator vibrator, int kind, int amplitude, long fallbackDurationMs) {
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.R) {
            refreshDevicePrimitives(vibrator);
            int primitive = -1;
            if (kind == SteamHapticsDecoder.KIND_TICK) {
                if (supportsLowTickPrimitive && Build.VERSION.SDK_INT >= Build.VERSION_CODES.S) {
                    primitive = VibrationEffect.Composition.PRIMITIVE_LOW_TICK;
                } else if (supportsTickPrimitive) {
                    primitive = VibrationEffect.Composition.PRIMITIVE_TICK;
                }
            } else if (kind == SteamHapticsDecoder.KIND_CLICK && supportsClickPrimitive) {
                primitive = VibrationEffect.Composition.PRIMITIVE_CLICK;
            }
            if (primitive != -1) {
                float scale = Math.max(0.05f, Math.min(1.0f, amplitude / 255.0f));
                VibrationEffect effect = VibrationEffect.startComposition()
                        .addPrimitive(primitive, scale)
                        .compose();
                vibrateWithRumbleAttributes(vibrator, effect);
                return;
            }
        }
        vibrateDeviceSteamOneShot(vibrator, amplitude, fallbackDurationMs);
    }

    @SuppressWarnings("deprecation")
    private void vibrateDeviceSteamOneShot(Vibrator vibrator, int amplitude, long durationMs) {
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.O) {
            int amp = vibrator.hasAmplitudeControl() ? amplitude : VibrationEffect.DEFAULT_AMPLITUDE;
            vibrateWithRumbleAttributes(vibrator, VibrationEffect.createOneShot(durationMs, amp));
            return;
        }
        vibrator.vibrate(durationMs, gameAudioAttributes());
    }

    @SuppressWarnings("deprecation")
    private void vibrateDeviceSteamContinuous(Vibrator vibrator, int amplitude, long holdMs) {
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.O) {
            if (vibrator.hasAmplitudeControl()) {
                vibrateWithRumbleAttributes(vibrator, VibrationEffect.createOneShot(holdMs, amplitude));
                return;
            }
            RumblePolicy.pwmTimings(amplitude, handler.rumbleFeel, steamPwmOut);
            if (steamPwmOut[0] > 0) {
                singlePwmPattern[0] = 0L;
                singlePwmPattern[1] = steamPwmOut[0];
                singlePwmPattern[2] = steamPwmOut[1];
                vibrateWithRumbleAttributes(vibrator, VibrationEffect.createWaveform(singlePwmPattern, 0));
            } else {
                vibrateWithRumbleAttributes(vibrator, VibrationEffect.createOneShot(holdMs, VibrationEffect.DEFAULT_AMPLITUDE));
            }
            return;
        }
        vibrator.vibrate(holdMs, gameAudioAttributes());
    }

    @TargetApi(26)
    @SuppressWarnings("deprecation")
    private static void vibrateWithRumbleAttributes(Vibrator vibrator, VibrationEffect effect) {
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU) {
            vibrator.vibrate(effect, rumbleVibrationAttributes());
        } else {
            vibrator.vibrate(effect, gameAudioAttributes());
        }
    }

    private void rescheduleSteamHapticsExpiryLocked(long nowMs) {
        handler.backgroundThreadHandler.removeCallbacks(expireSteamHapticsRunnable);
        long nextDeadline = Long.MAX_VALUE;
        for (SteamMotorHold hold : steamSlotMotors.values()) {
            nextDeadline = Math.min(nextDeadline, hold.nextDeadline());
        }
        if (steamDeviceActive && steamDeviceUntilMs != Long.MIN_VALUE) {
            nextDeadline = Math.min(nextDeadline, steamDeviceUntilMs);
        }
        if (nextDeadline != Long.MAX_VALUE) {
            if (nextDeadline <= nowMs) {
                handler.backgroundThreadHandler.post(expireSteamHapticsRunnable);
            } else {
                handler.backgroundThreadHandler.postDelayed(expireSteamHapticsRunnable, nextDeadline - nowMs);
            }
        }
    }

    /** Routes authored waveform-to-rumble fallback onto a controller slot unless host/hardware waveform owns it. */
    void submitAuthoredFallbackRumble(short controllerNumber, short low, short high, long nowMs) {
        synchronized (handler.rumbleLock) {
            if (handler.stopped || rumblePaused || !handler.rumbleAllowed) {
                return;
            }
            priority.setAuthoredFallback(controllerNumber, low, high, nowMs);
            rescheduleFallbackExpiryLocked(nowMs);
            priority.resolveInto(controllerNumber, nowMs, scratchResolved);
            if (scratchResolved.source == RumblePriorityTracker.Source.HOST) {
                return;
            }
            applySecondaryToSlotLocked(controllerNumber, scratchResolved.low, scratchResolved.high, nowMs, false);
        }
    }

    /** Every slot stops at its own time: another pad's effects must not put that off. */
    private void rescheduleFallbackExpiryLocked(long nowMs) {
        handler.backgroundThreadHandler.removeCallbacks(expireFallbackRunnable);
        long next = priority.nextAuthoredFallbackExpiry();
        if (next != Long.MAX_VALUE) {
            handler.backgroundThreadHandler.postDelayed(expireFallbackRunnable, Math.max(0L, next - nowMs));
        }
    }

    /** Expires stale authored waveform-to-rumble fallback targets and updates affected slots. */
    void expireAuthoredFallbackRumble(long nowMs) {
        synchronized (handler.rumbleLock) {
            if (handler.stopped || rumblePaused) {
                return;
            }
            boolean expired = priority.expireAuthoredFallbacks(nowMs);
            rescheduleFallbackExpiryLocked(nowMs);
            if (!expired) {
                return;
            }
            int fastCount = collectActiveRumbleSlotsLocked();
            for (int i = 0; i < fastCount; i++) {
                resolveAndApplySecondaryLocked(activeSlotsFast[i], nowMs, false);
            }
            if (activeSlotsOverflow != null) {
                for (int i = 0; i < activeSlotsOverflow.size(); i++) {
                    resolveAndApplySecondaryLocked(activeSlotsOverflow.get(i), nowMs, false);
                }
            }
        }
    }

    /** Marks whether a hardware waveform sink (DualSense or Kishi) is actively playing on a slot. */
    void setHardwareWaveformActive(short controllerNumber, boolean active, long nowMs) {
        synchronized (handler.rumbleLock) {
            priority.setHardwareWaveformActive(controllerNumber, active);
            if (handler.stopped || rumblePaused) {
                return;
            }
            priority.resolveInto(controllerNumber, nowMs, scratchResolved);
            if (scratchResolved.source != RumblePriorityTracker.Source.HOST) {
                applySecondaryToSlotLocked(controllerNumber, scratchResolved.low, scratchResolved.high, nowMs, false);
            }
        }
    }

    /** Routes client-side audio-to-haptics rumble across rumble-capable controllers, yielding to authored rumble. */
    void submitAudioHapticsRumble(short low, short high, long nowMs) {
        synchronized (handler.rumbleLock) {
            if (handler.stopped || rumblePaused || !handler.rumbleAllowed) {
                return;
            }
            priority.expireAuthoredFallbacks(nowMs);
            priority.setAudioHaptics(low, high);
            int fastCount = collectActiveRumbleSlotsLocked();
            for (int i = 0; i < fastCount; i++) {
                resolveAndApplySecondaryLocked(activeSlotsFast[i], nowMs, true);
            }
            if (activeSlotsOverflow != null) {
                for (int i = 0; i < activeSlotsOverflow.size(); i++) {
                    resolveAndApplySecondaryLocked(activeSlotsOverflow.get(i), nowMs, true);
                }
            }
        }
    }

    private void resolveAndApplySecondaryLocked(short slot, long nowMs, boolean rateLimitVibrator) {
        priority.resolveInto(slot, nowMs, scratchResolved);
        if (scratchResolved.source == RumblePriorityTracker.Source.HOST) {
            return;
        }
        applySecondaryToSlotLocked(slot, scratchResolved.low, scratchResolved.high, nowMs, rateLimitVibrator);
    }

    /** Clears audio-to-haptics rumble on all slots without disturbing active host rumble. */
    void clearAudioHapticsRumble(long nowMs) {
        submitAudioHapticsRumble((short) 0, (short) 0, nowMs);
    }

    /** Clears standard player-one device fallback flag when the player-one slot disconnects. */
    void clearStandardDeviceRumble() {
        synchronized (handler.rumbleLock) {
            standardDeviceRumbleActive = false;
            priority.setDeviceHostRumble(steamDeviceActive, SystemClock.uptimeMillis());
        }
    }

    /** Clears secondary and priority tracking for one released controller slot. */
    void resetSlot(short controllerNumber) {
        synchronized (handler.rumbleLock) {
            steamSlotMotors.remove(controllerNumber);
            steamNativeActiveSlots.remove(controllerNumber);
            priority.resetSlot(controllerNumber);
            removeLastSecondarySentLocked(controllerNumber);
            rescheduleSteamHapticsExpiryLocked(SystemClock.uptimeMillis());
        }
    }

    /** Clears all secondary rumble bookkeeping (on stream teardown / Quick Suspend). */
    void clearSecondaryState() {
        handler.backgroundThreadHandler.removeCallbacks(expireSteamHapticsRunnable);
        synchronized (handler.rumbleLock) {
            boolean wasSteamDevice = steamDeviceActive;
            steamSlotMotors.clear();
            steamNativeActiveSlots.clear();
            steamDeviceActive = false;
            steamDeviceContinuous = false;
            steamDeviceUntilMs = Long.MIN_VALUE;
            priority.clearSecondary();
            if (wasSteamDevice) {
                priority.setDeviceHostRumble(standardDeviceRumbleActive, SystemClock.uptimeMillis());
                if (!standardDeviceRumbleActive && handler.deviceVibrator != null) {
                    handler.deviceVibrator.cancel();
                }
            }
            clearLastSecondarySentLocked();
        }
    }

    boolean isDeviceHostRumbleActive(long nowMs) {
        synchronized (handler.rumbleLock) {
            return priority.isDeviceVibratorBlockedByHost(nowMs);
        }
    }

    boolean hasRumbleCapableController() {
        synchronized (handler.rumbleLock) {
            return collectActiveRumbleSlotsLocked() > 0
                    || (activeSlotsOverflow != null && !activeSlotsOverflow.isEmpty());
        }
    }

    private int collectActiveRumbleSlotsLocked() {
        int fastMask = 0;
        if (activeSlotsOverflow != null) {
            activeSlotsOverflow.clear();
        }
        for (ControllerHandler.InputDeviceContext ctx : handler.inputDeviceContexts.values()) {
            if (ctx.assignedControllerNumber && hasInputDeviceMotor(ctx)) {
                short slot = ctx.controllerNumber;
                if (slot >= 0 && slot < FAST_SLOTS) {
                    fastMask |= (1 << slot);
                } else {
                    addOverflowSlot(slot);
                }
            }
        }
        for (ControllerHandler.UsbDeviceContext ctx : handler.usbDeviceContexts.values()) {
            if (ctx.assignedControllerNumber) {
                short slot = ctx.controllerNumber;
                if (slot >= 0 && slot < FAST_SLOTS) {
                    fastMask |= (1 << slot);
                } else {
                    addOverflowSlot(slot);
                }
            }
        }
        int count = 0;
        for (int mask = fastMask; mask != 0; mask &= (mask - 1)) {
            activeSlotsFast[count++] = (short) Integer.numberOfTrailingZeros(mask);
        }
        return count;
    }

    private void addOverflowSlot(short slot) {
        if (activeSlotsOverflow == null) {
            activeSlotsOverflow = new ArrayList<>(4);
        }
        if (!activeSlotsOverflow.contains(slot)) {
            activeSlotsOverflow.add(slot);
        }
    }

    private void clearLastSecondarySentLocked() {
        secondaryOtherCache.clear();
        secondaryBinderCache.clear();
        Arrays.fill(lastSecondaryVibratorMsFast, 0L);
    }

    private void removeLastSecondarySentLocked(short controllerNumber) {
        secondaryOtherCache.remove(controllerNumber);
        secondaryBinderCache.remove(controllerNumber);
        if (controllerNumber >= 0 && controllerNumber < FAST_SLOTS) {
            lastSecondaryVibratorMsFast[controllerNumber] = 0L;
        }
    }

    private boolean hasInputDeviceMotor(ControllerHandler.InputDeviceContext ctx) {
        if (ctx.assignedControllerNumber && handler.companionRumbleSinks.containsKey(ctx.controllerNumber)) {
            return true;
        }
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.S && ctx.vibratorManager != null) {
            return true;
        }
        return ctx.vibrator != null
                || (ctx.inputDevice != null && handler.sceManager.isRecognizedDevice(ctx.inputDevice));
    }

    private void applySecondaryToSlotLocked(
            short controllerNumber, short low, short high, long nowMs, boolean rateLimitVibrator) {
        long packed = (((long) low & 0xFFFFL) << 16) | ((long) high & 0xFFFFL);
        long prevOther = secondaryOtherCache.get(controllerNumber);
        long prevBinder = secondaryBinderCache.get(controllerNumber);
        if (prevOther == packed && prevBinder == packed) {
            return;
        }
        boolean allowVibratorBinder = true;
        if (rateLimitVibrator
                && packed != 0L
                && controllerNumber >= 0
                && controllerNumber < FAST_SLOTS) {
            long lastMs = lastSecondaryVibratorMsFast[controllerNumber];
            if (lastMs > 0L && (nowMs - lastMs) < SECONDARY_VIBRATOR_MIN_INTERVAL_MS) {
                allowVibratorBinder = false;
            }
        }

        boolean needOther = prevOther != packed;
        boolean needBinder = prevBinder != packed && allowVibratorBinder;
        if (needOther) {
            secondaryOtherCache.put(controllerNumber, packed);
        }
        if (needBinder) {
            secondaryBinderCache.put(controllerNumber, packed);
        }

        boolean droveCompanion = false;
        boolean droveBinder = false;
        if (needOther || needBinder) {
            for (ControllerHandler.InputDeviceContext deviceContext : handler.inputDeviceContexts.values()) {
                if (deviceContext.assignedControllerNumber && deviceContext.controllerNumber == controllerNumber) {
                    if (handler.companionRumbleSinks.containsKey(controllerNumber)) {
                        droveCompanion = true;
                        if (needOther) {
                            applyDirectMotorsToInputDevice(deviceContext, low, high);
                        }
                    } else if (needBinder) {
                        droveBinder = true;
                        applyDirectMotorsToInputDevice(deviceContext, low, high);
                    }
                }
            }
        }
        if (droveBinder && controllerNumber >= 0 && controllerNumber < FAST_SLOTS) {
            lastSecondaryVibratorMsFast[controllerNumber] = packed == 0L ? 0L : nowMs;
        }
        if (needOther) {
            if (!droveCompanion) {
                UsbRumbleSink companion = handler.companionRumbleSinks.get(controllerNumber);
                if (companion != null) {
                    companion.rumble(feel(low), feel(high));
                    if (handler.stopped) {
                        companion.rumble((short) 0, (short) 0);
                    }
                }
            }
            List<AbstractController> usbPads = handler.usb.usbPadsOf(controllerNumber);
            if (usbPads != null && !usbPads.isEmpty()) {
                synchronized (handler.usbRumbleLock) {
                    if (handler.stopped) {
                        return;
                    }
                    for (AbstractController pad : usbPads) {
                        pad.rumble(feel(low), feel(high));
                    }
                }
            }
        }
    }

    private static short strongerMotor(short first, short second) {
        return (first & 0xFFFF) >= (second & 0xFFFF) ? first : second;
    }

    private boolean hasTriggerMotors(ControllerHandler.InputDeviceContext deviceContext) {
        if (deviceContext.quadVibrators) {
            return true;
        }
        if (!deviceContext.assignedControllerNumber) {
            return false;
        }
        UsbRumbleSink companion = handler.companionRumbleSinks.get(deviceContext.controllerNumber);
        return companion != null && companion.hasTriggerMotors();
    }

    private short effectiveLeftTrigger(ControllerHandler.InputDeviceContext deviceContext) {
        return hasTriggerMotors(deviceContext)
                ? strongerMotor(deviceContext.leftTriggerMotor, deviceContext.adaptiveTriggers.leftMotor())
                : deviceContext.leftTriggerMotor;
    }

    private short effectiveRightTrigger(ControllerHandler.InputDeviceContext deviceContext) {
        return hasTriggerMotors(deviceContext)
                ? strongerMotor(deviceContext.rightTriggerMotor, deviceContext.adaptiveTriggers.rightMotor())
                : deviceContext.rightTriggerMotor;
    }

    private static boolean hasInputVibrator(ControllerHandler.InputDeviceContext deviceContext) {
        return (Build.VERSION.SDK_INT >= Build.VERSION_CODES.S && deviceContext.vibratorManager != null)
                || deviceContext.vibrator != null;
    }

    private static boolean usbHasTriggerMotors(ControllerHandler.UsbDeviceContext context) {
        return context.device != null
                && (context.device.getCapabilities() & MoonBridge.LI_CCAP_TRIGGER_RUMBLE) != 0;
    }

    private static short effectiveUsbLeftTrigger(ControllerHandler.UsbDeviceContext context) {
        return strongerMotor(context.leftTriggerMotor, context.adaptiveTriggers.leftMotor());
    }

    private static short effectiveUsbRightTrigger(ControllerHandler.UsbDeviceContext context) {
        return strongerMotor(context.rightTriggerMotor, context.adaptiveTriggers.rightMotor());
    }

    /** Sends one vibration call to the pad's own InputDevice vibrator(s). */
    private boolean driveInputDeviceVibrator(ControllerHandler.InputDeviceContext deviceContext,
                                             short low, short high, short leftTrigger, short rightTrigger) {
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.S && deviceContext.vibratorManager != null) {
            if (deviceContext.quadVibrators) {
                rumbleQuadVibrators(deviceContext.vibratorManager, low, high, leftTrigger, rightTrigger);
            } else {
                rumbleDualVibrators(deviceContext.vibratorManager, low, high);
            }
            return true;
        }
        if (handler.sceManager.rumble(deviceContext.inputDevice, feel(low), feel(high))) {
            return true;
        }
        if (deviceContext.vibrator != null) {
            rumbleSingleVibrator(deviceContext.vibrator, low, high);
            return true;
        }
        return false;
    }

    /**
     * On TCL Android 14 TVs every InputDevice vibration can hit the InputReader race. Coalesce and pace
     * them on the outputs thread; every other device keeps the immediate path.
     */
    private void requestInputDeviceVibrator(ControllerHandler.InputDeviceContext deviceContext,
                                            short low, short high, short leftTrigger, short rightTrigger,
                                            boolean triggersMatter) {
        long now = SystemClock.uptimeMillis();
        deviceContext.vibratorThrottle.offer(low, high, leftTrigger, rightTrigger, triggersMatter);
        if (deviceContext.vibratorThrottle.readyAt(now) < 0) {
            return;
        }
        armInputDeviceVibrator(deviceContext, now);
    }

    private void armInputDeviceVibrator(ControllerHandler.InputDeviceContext deviceContext, long now) {
        if (deviceContext.vibratorFlushArmed) {
            return;
        }
        long wait = deviceContext.vibratorThrottle.readyAt(now);
        if (wait < 0) {
            return;
        }
        deviceContext.vibratorFlushArmed = true;
        handler.hostOutputs.postDelayed(() -> flushInputDeviceVibrator(deviceContext), wait);
    }

    // Runs on the outputs thread.
    private void flushInputDeviceVibrator(ControllerHandler.InputDeviceContext deviceContext) {
        synchronized (handler.rumbleLock) {
            deviceContext.vibratorFlushArmed = false;
            if (deviceContext.destroyed || handler.stopped) {
                return;
            }
            long now = SystemClock.uptimeMillis();
            long wait = deviceContext.vibratorThrottle.readyAt(now);
            if (wait < 0) {
                return;
            }
            if (wait > 0) {
                armInputDeviceVibrator(deviceContext, now);
                return;
            }
            short low = deviceContext.vibratorThrottle.pendingLow();
            short high = deviceContext.vibratorThrottle.pendingHigh();
            short leftTrigger = deviceContext.vibratorThrottle.pendingLeft();
            short rightTrigger = deviceContext.vibratorThrottle.pendingRight();
            deviceContext.vibratorThrottle.markSent(now);
            driveInputDeviceVibrator(deviceContext, low, high, leftTrigger, rightTrigger);
            if (handler.stopped) {
                deviceContext.cancelMotors();
            }
        }
    }

    private void applyDirectMotorsToInputDevice(
            ControllerHandler.InputDeviceContext deviceContext, short low, short high) {
        UsbRumbleSink companion = deviceContext.assignedControllerNumber
                ? handler.companionRumbleSinks.get(deviceContext.controllerNumber)
                : null;
        if (companion != null) {
            if (companion.hasTriggerMotors()) {
                companion.rumble(feel(low), feel(high),
                        feel(effectiveLeftTrigger(deviceContext)), feel(effectiveRightTrigger(deviceContext)));
                if (handler.stopped) {
                    companion.rumble((short) 0, (short) 0, (short) 0, (short) 0);
                }
            } else {
                companion.rumble(feel(low), feel(high));
                if (handler.stopped) {
                    companion.rumble((short) 0, (short) 0);
                }
            }
            return;
        }
        short leftTrigger = effectiveLeftTrigger(deviceContext);
        short rightTrigger = effectiveRightTrigger(deviceContext);
        if (handler.throttleInputRumble && hasInputVibrator(deviceContext)) {
            requestInputDeviceVibrator(deviceContext, low, high, leftTrigger, rightTrigger,
                    deviceContext.quadVibrators);
        } else {
            driveInputDeviceVibrator(deviceContext, low, high, leftTrigger, rightTrigger);
        }
        if (handler.stopped) {
            deviceContext.cancelMotors();
        }
    }

    private boolean applyInputDeviceRumble(ControllerHandler.InputDeviceContext deviceContext) {
        UsbRumbleSink companion = deviceContext.assignedControllerNumber
                ? handler.companionRumbleSinks.get(deviceContext.controllerNumber)
                : null;
        if (companion != null) {
            if (companion.hasTriggerMotors()) {
                companion.rumble(feel(deviceContext.lowFreqMotor), feel(deviceContext.highFreqMotor),
                        feel(effectiveLeftTrigger(deviceContext)), feel(effectiveRightTrigger(deviceContext)));
                if (handler.stopped) {
                    companion.rumble((short) 0, (short) 0, (short) 0, (short) 0);
                }
            } else {
                companion.rumble(feel(deviceContext.lowFreqMotor), feel(deviceContext.highFreqMotor));
                if (handler.stopped) {
                    companion.rumble((short) 0, (short) 0);
                }
            }
            return true;
        }
        short leftTrigger = effectiveLeftTrigger(deviceContext);
        short rightTrigger = effectiveRightTrigger(deviceContext);
        boolean applied;
        if (handler.throttleInputRumble && hasInputVibrator(deviceContext)) {
            requestInputDeviceVibrator(deviceContext, deviceContext.lowFreqMotor, deviceContext.highFreqMotor,
                    leftTrigger, rightTrigger, deviceContext.quadVibrators);
            applied = true;
        } else {
            applied = driveInputDeviceVibrator(deviceContext, deviceContext.lowFreqMotor,
                    deviceContext.highFreqMotor, leftTrigger, rightTrigger);
        }
        if (handler.stopped) deviceContext.cancelMotors();
        return applied;
    }

    void reapplyMotors(ControllerHandler.InputDeviceContext deviceContext) {
        if (deviceContext == null) return;
        synchronized (handler.rumbleLock) {
            if (rumblePaused || handler.stopped) return;
            if (deviceContext.lowFreqMotor != 0 || deviceContext.highFreqMotor != 0
                    || (hasTriggerMotors(deviceContext) && (deviceContext.leftTriggerMotor != 0 || deviceContext.rightTriggerMotor != 0
                    || deviceContext.adaptiveTriggers.hasMotorLevels()))) {
                applyInputDeviceRumble(deviceContext);
            }
        }
    }

    // DualSense adaptive trigger effects from the host (it emulates a DualSense), for pads that have plain
    // vibration motors in their triggers instead: see AdaptiveTriggerEffect. Effect packets arrive from
    // the host outputs sink on the outputs thread; trigger moves only hand the newest position to it.
    void handleAdaptiveTriggers(short controllerNumber, byte eventFlags, byte typeLeft, byte typeRight,
                                byte[] left, byte[] right) {
        if (handler.stopped || !handler.rumbleAllowed) {
            return;
        }
        AdaptiveTriggerEffect leftEffect = (eventFlags & AdaptiveTriggerEffect.LEFT_TRIGGER) != 0
                ? AdaptiveTriggerEffect.parse(typeLeft, left) : null;
        AdaptiveTriggerEffect rightEffect = (eventFlags & AdaptiveTriggerEffect.RIGHT_TRIGGER) != 0
                ? AdaptiveTriggerEffect.parse(typeRight, right) : null;
        for (ControllerHandler.InputDeviceContext ctx : handler.inputDeviceContexts.valuesSnapshot()) {
            if (!ctx.assignedControllerNumber || ctx.controllerNumber != controllerNumber || !hasTriggerMotors(ctx)) {
                continue;
            }
            boolean updated = false;
            if (leftEffect != null) {
                ctx.adaptiveTriggers.setLeftEffect(leftEffect);
                updated = true;
            }
            if (rightEffect != null) {
                ctx.adaptiveTriggers.setRightEffect(rightEffect);
                updated = true;
            }
            if (updated) {
                updateInputTriggerEffects(ctx, ctx.adaptiveTriggers.trackedLeft(), ctx.adaptiveTriggers.trackedRight());
            }
        }
        for (ControllerHandler.UsbDeviceContext ctx : handler.usbDeviceContexts.valuesSnapshot()) {
            if (!ctx.assignedControllerNumber || ctx.controllerNumber != controllerNumber
                    || !usbHasTriggerMotors(ctx)) {
                continue;
            }
            boolean updated = false;
            if (leftEffect != null) {
                ctx.adaptiveTriggers.setLeftEffect(leftEffect);
                updated = true;
            }
            if (rightEffect != null) {
                ctx.adaptiveTriggers.setRightEffect(rightEffect);
                updated = true;
            }
            if (updated) {
                updateUsbTriggerEffects(ctx, ctx.adaptiveTriggers.trackedLeft(), ctx.adaptiveTriggers.trackedRight());
            }
        }
    }

    /** Main thread: a trigger of {@code ctx} moved. No effect set means no lock and no allocation. */
    void onInputTriggersMoved(ControllerHandler.InputDeviceContext ctx, int leftTrigger, int rightTrigger) {
        if (handler.stopped || ctx == null || !hasTriggerMotors(ctx)) {
            return;
        }
        if (ctx.adaptiveTriggers.offerTrigger(leftTrigger, rightTrigger)) {
            handler.hostOutputs.post(() -> flushInputTriggerMoves(ctx));
        }
    }

    /** USB report thread: a trigger of {@code ctx} changed. No effect set means no lock and no allocation. */
    void onUsbTriggersMoved(ControllerHandler.UsbDeviceContext ctx, int leftTrigger, int rightTrigger) {
        if (handler.stopped || ctx == null || ctx.destroyed || !usbHasTriggerMotors(ctx)) {
            return;
        }
        if (ctx.adaptiveTriggers.offerTrigger(leftTrigger, rightTrigger)) {
            handler.hostOutputs.post(() -> flushUsbTriggerMoves(ctx));
        }
    }

    /** Input was taken from the game with a trigger pulled: for its effects both are at rest. */
    void onTriggersReleased(ControllerHandler.GenericControllerContext ctx) {
        if (ctx instanceof ControllerHandler.InputDeviceContext) {
            onInputTriggersMoved((ControllerHandler.InputDeviceContext) ctx, 0, 0);
        } else if (ctx instanceof ControllerHandler.UsbDeviceContext) {
            onUsbTriggersMoved((ControllerHandler.UsbDeviceContext) ctx, 0, 0);
        }
    }

    // Outputs thread: newest trigger position wins; the queued call is cleared before any new post.
    private void flushInputTriggerMoves(ControllerHandler.InputDeviceContext ctx) {
        AdaptiveTriggerPlayback playback = ctx.adaptiveTriggers;
        while (true) {
            long packed = playback.takeTriggerMove();
            if (packed >= 0) {
                updateInputTriggerEffects(ctx, (int) ((packed >>> 16) & 0xFFFF), (int) (packed & 0xFFFF));
            }
            if (!playback.finishTriggerMoves()) {
                break;
            }
        }
    }

    private void flushUsbTriggerMoves(ControllerHandler.UsbDeviceContext ctx) {
        AdaptiveTriggerPlayback playback = ctx.adaptiveTriggers;
        while (true) {
            long packed = playback.takeTriggerMove();
            if (packed >= 0) {
                updateUsbTriggerEffects(ctx, (int) ((packed >>> 16) & 0xFFFF), (int) (packed & 0xFFFF));
            }
            if (!playback.finishTriggerMoves()) {
                break;
            }
        }
    }

    private void updateInputTriggerEffects(ControllerHandler.InputDeviceContext ctx, int leftTrigger, int rightTrigger) {
        if (handler.stopped || ctx.destroyed) {
            return;
        }
        int flags = ctx.adaptiveTriggers.update(leftTrigger, rightTrigger,
                SystemClock.uptimeMillis(), handler.rumbleAllowed);
        if ((flags & AdaptiveTriggerPlayback.TICK_STARTED) != 0) {
            handler.hostOutputs.postDelayed(() -> tickInputTriggerEffects(ctx), AdaptiveTriggerEffect.TICK_MS + 5);
        }
        if ((flags & AdaptiveTriggerPlayback.CHANGED) != 0) {
            driveAdaptiveInputTriggers(ctx);
        }
    }

    private void tickInputTriggerEffects(ControllerHandler.InputDeviceContext ctx) {
        if (handler.stopped || ctx.destroyed) {
            return;
        }
        updateInputTriggerEffects(ctx, ctx.adaptiveTriggers.trackedLeft(), ctx.adaptiveTriggers.trackedRight());
    }

    private void updateUsbTriggerEffects(ControllerHandler.UsbDeviceContext ctx, int leftTrigger, int rightTrigger) {
        if (handler.stopped || ctx.destroyed) {
            return;
        }
        int flags = ctx.adaptiveTriggers.update(leftTrigger, rightTrigger,
                SystemClock.uptimeMillis(), handler.rumbleAllowed);
        if ((flags & AdaptiveTriggerPlayback.TICK_STARTED) != 0) {
            handler.hostOutputs.postDelayed(() -> tickUsbTriggerEffects(ctx), AdaptiveTriggerEffect.TICK_MS + 5);
        }
        if ((flags & AdaptiveTriggerPlayback.CHANGED) != 0) {
            driveAdaptiveUsbTriggers(ctx);
        }
    }

    private void tickUsbTriggerEffects(ControllerHandler.UsbDeviceContext ctx) {
        if (handler.stopped || ctx.destroyed) {
            return;
        }
        updateUsbTriggerEffects(ctx, ctx.adaptiveTriggers.trackedLeft(), ctx.adaptiveTriggers.trackedRight());
    }

    private void driveAdaptiveInputTriggers(ControllerHandler.InputDeviceContext ctx) {
        synchronized (handler.rumbleLock) {
            if (handler.stopped || ctx.destroyed || rumblePaused || !handler.rumbleAllowed) {
                return;
            }
            driveAdaptiveInputTriggersLocked(ctx);
        }
    }

    private void driveAdaptiveInputTriggersLocked(ControllerHandler.InputDeviceContext ctx) {
        if (!hasTriggerMotors(ctx)) {
            return;
        }
        short left = effectiveLeftTrigger(ctx);
        short right = effectiveRightTrigger(ctx);
        UsbRumbleSink companion = ctx.assignedControllerNumber
                ? handler.companionRumbleSinks.get(ctx.controllerNumber)
                : null;
        if (companion != null && companion.hasTriggerMotors()) {
            companion.rumble(feel(ctx.lowFreqMotor), feel(ctx.highFreqMotor), feel(left), feel(right));
            if (handler.stopped) {
                companion.rumble((short) 0, (short) 0, (short) 0, (short) 0);
            }
            return;
        }
        if (handler.throttleInputRumble && hasInputVibrator(ctx)) {
            requestInputDeviceVibrator(ctx, ctx.lowFreqMotor, ctx.highFreqMotor, left, right, true);
        } else {
            driveInputDeviceVibrator(ctx, ctx.lowFreqMotor, ctx.highFreqMotor, left, right);
            if (handler.stopped) {
                ctx.cancelMotors();
            }
        }
    }

    private void driveAdaptiveUsbTriggers(ControllerHandler.UsbDeviceContext ctx) {
        synchronized (handler.rumbleLock) {
            if (handler.stopped || ctx.destroyed || rumblePaused || !handler.rumbleAllowed) {
                return;
            }
            driveAdaptiveUsbTriggersLocked(ctx);
        }
    }

    private void driveAdaptiveUsbTriggersLocked(ControllerHandler.UsbDeviceContext ctx) {
        if (!usbHasTriggerMotors(ctx)) {
            return;
        }
        synchronized (handler.usbRumbleLock) {
            if (handler.stopped || ctx.destroyed || ctx.device == null) {
                return;
            }
            ctx.device.rumbleTriggers(feel(effectiveUsbLeftTrigger(ctx)), feel(effectiveUsbRightTrigger(ctx)));
        }
    }

    // Focus returned: trigger effects with no host trigger level of their own have nothing to replay them.
    // Called with rumbleLock held from pauseRumble; the work itself runs on the outputs thread.
    private void reapplyAdaptiveTriggers() {
        if (!handler.rumbleAllowed) {
            return;
        }
        handler.hostOutputs.post(reapplyAdaptiveTriggersRunnable);
    }

    private void reapplyAdaptiveTriggersOnOutputs() {
        if (handler.stopped || !handler.rumbleAllowed) {
            return;
        }
        synchronized (handler.rumbleLock) {
            if (rumblePaused) {
                return;
            }
            for (ControllerHandler.InputDeviceContext ctx : handler.inputDeviceContexts.valuesSnapshot()) {
                if (!ctx.assignedControllerNumber || !hasTriggerMotors(ctx)
                        || !ctx.adaptiveTriggers.hasMotorLevels()) {
                    continue;
                }
                driveAdaptiveInputTriggersLocked(ctx);
            }
            for (ControllerHandler.UsbDeviceContext ctx : handler.usbDeviceContexts.valuesSnapshot()) {
                if (!ctx.assignedControllerNumber || !usbHasTriggerMotors(ctx)
                        || !ctx.adaptiveTriggers.hasMotorLevels()) {
                    continue;
                }
                driveAdaptiveUsbTriggersLocked(ctx);
            }
        }
    }

    /** Outputs thread: stopAllRumble and hold(true) end adaptive triggers with every other motor. */
    void clearAdaptiveTriggers() {
        synchronized (handler.rumbleLock) {
            for (ControllerHandler.InputDeviceContext ctx : handler.inputDeviceContexts.valuesSnapshot()) {
                ctx.adaptiveTriggers.clear();
            }
            for (ControllerHandler.UsbDeviceContext ctx : handler.usbDeviceContexts.valuesSnapshot()) {
                ctx.adaptiveTriggers.clear();
            }
        }
    }

    private ControllerHandler.UsbDeviceContext usbContextForPad(short controllerNumber, AbstractController pad) {
        for (ControllerHandler.UsbDeviceContext ctx : handler.usbDeviceContexts.valuesSnapshot()) {
            if (ctx.assignedControllerNumber && ctx.controllerNumber == controllerNumber && ctx.device == pad) {
                return ctx;
            }
        }
        return null;
    }

    void handleRumbleTriggers(short controllerNumber, short leftTrigger, short rightTrigger) {
        synchronized (handler.rumbleLock) {
            rumbleTriggers(controllerNumber, leftTrigger, rightTrigger);
        }
    }

    private void rumbleTriggers(short controllerNumber, short leftTrigger, short rightTrigger) {
        int state = NightjarInputJni.rumbleRecordTriggers(
                handler.rumbleStateHandle, controllerNumber, leftTrigger, rightTrigger, handler.stopped);
        if ((state & 1) == 0) {
            return;
        }
        boolean active = (state & 2) != 0;
        short[] levels = levelsOf(controllerNumber);
        levels[2] = leftTrigger;
        levels[3] = rightTrigger;

        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.S) {
            for (ControllerHandler.InputDeviceContext deviceContext : handler.inputDeviceContexts.values()) {

                if (deviceContext.assignedControllerNumber && deviceContext.controllerNumber == controllerNumber) {
                    deviceContext.leftTriggerMotor = leftTrigger;
                    deviceContext.rightTriggerMotor = rightTrigger;
                    if (!active) continue;

                    if (hasTriggerMotors(deviceContext)) {
                        short effectiveLeft = effectiveLeftTrigger(deviceContext);
                        short effectiveRight = effectiveRightTrigger(deviceContext);
                        UsbRumbleSink companion = handler.companionRumbleSinks.get(controllerNumber);
                        if (companion != null && companion.hasTriggerMotors()) {
                            companion.rumble(
                                    feel(deviceContext.lowFreqMotor), feel(deviceContext.highFreqMotor),
                                    feel(effectiveLeft), feel(effectiveRight));
                            if (handler.stopped) {
                                companion.rumble((short) 0, (short) 0, (short) 0, (short) 0);
                            }
                        } else if (handler.throttleInputRumble && hasInputVibrator(deviceContext)) {
                            requestInputDeviceVibrator(deviceContext,
                                    deviceContext.lowFreqMotor, deviceContext.highFreqMotor,
                                    effectiveLeft, effectiveRight, true);
                        } else {
                            driveInputDeviceVibrator(deviceContext, deviceContext.lowFreqMotor,
                                    deviceContext.highFreqMotor, effectiveLeft, effectiveRight);
                            if (handler.stopped) deviceContext.cancelMotors();
                        }
                    }
                }
            }
        }
        if (!active) {
            return;
        }

        List<AbstractController> usbPads = handler.usb.usbPadsOf(controllerNumber);
        if (usbPads == null || usbPads.isEmpty()) {
            return;
        }
        synchronized (handler.usbRumbleLock) {
            if (handler.stopped) {
                return;
            }
            for (AbstractController pad : usbPads) {
                ControllerHandler.UsbDeviceContext context = usbContextForPad(controllerNumber, pad);
                if (context == null) {
                    pad.rumbleTriggers(feel(leftTrigger), feel(rightTrigger));
                    continue;
                }
                context.leftTriggerMotor = leftTrigger;
                context.rightTriggerMotor = rightTrigger;
                pad.rumbleTriggers(feel(effectiveUsbLeftTrigger(context)),
                        feel(effectiveUsbRightTrigger(context)));
            }
        }
    }
}

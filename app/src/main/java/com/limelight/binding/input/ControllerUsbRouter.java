package com.limelight.binding.input;

import android.os.Build;

import com.limelight.Game;
import com.limelight.LimeLog;
import com.limelight.binding.audio.AndroidAudioRenderer;
import com.limelight.binding.input.driver.AbstractController;
import com.limelight.binding.input.driver.DualSenseController;
import com.limelight.binding.input.haptics.WaveformHapticsSink;
import com.limelight.binding.input.haptics.WaveformPcmToRumbleFallback;
import com.limelight.nvstream.input.ControllerPacket;
import com.limelight.nvstream.jni.MoonBridge;
import com.limelight.nvstream.jni.NightjarInputJni;

import java.util.ArrayList;
import java.util.Collections;
import java.util.HashMap;
import java.util.List;
import java.util.Map;

/**
 * Routes USB-driver controller reports, pad capture, menu steering, controller audio, waveform
 * haptics, adaptive triggers, RGB LEDs, and attach/detach events for {@link ControllerHandler}.
 */
final class ControllerUsbRouter {
    private static final int TRIGGER_RIGHT = 0x04;
    private static final int TRIGGER_LEFT = 0x08;
    private static final int TRIGGER_EFFECT_SIZE = 10;
    private static final byte TRIGGER_OFF = 0x05;

    private static final class TriggerMemory {
        boolean hasLeft;
        boolean hasRight;
        byte typeLeft;
        byte typeRight;
        final byte[] left = new byte[TRIGGER_EFFECT_SIZE];
        final byte[] right = new byte[TRIGGER_EFFECT_SIZE];
    }

    private final ControllerHandler handler;
    private volatile boolean outputHeld;
    private volatile boolean rumblePaused;
    private final WaveformPcmToRumbleFallback waveformFallback = new WaveformPcmToRumbleFallback();
    private final Map<Short, TriggerMemory> triggerMemory = new HashMap<>();
    // The light the game last chose for each player, as {r, g, b}; under this.
    private final Map<Short, byte[]> lights = new HashMap<>();

    ControllerUsbRouter(ControllerHandler handler) {
        this.handler = handler;
    }

    /**
     * The USB pads that play as this controller, or null once the handler has stopped.
     *
     * <p>Reads {@link ControllerHandler#usbDeviceContexts} ({@link java.util.concurrent.ConcurrentHashMap})
     * without acquiring {@code synchronized (handler)} so callers holding {@code handler.rumbleLock}
     * cannot invert lock ordering with {@code synchronized (handler)} disconnect paths.
     */
    List<AbstractController> usbPadsOf(short controllerNumber) {
        if (handler.stopped) {
            return null;
        }
        List<AbstractController> pads = Collections.emptyList();
        for (ControllerHandler.UsbDeviceContext deviceContext : handler.usbDeviceContexts.valuesSnapshot()) {
            if (deviceContext.assignedControllerNumber && deviceContext.controllerNumber == controllerNumber) {
                AbstractController device = deviceContext.device;
                if (device == null) {
                    continue;
                }
                if (pads.isEmpty()) {
                    pads = new ArrayList<>(1);
                }
                pads.add(device);
            }
        }
        return pads;
    }

    // This monitor covers only in-memory pad queues and output state, never a motor write or the
    // input lock. Once a hold or pause has cleared them, a receive callback cannot put a sample or
    // trigger effect back behind it. Trigger suppression and replay share it so a newer host
    // trigger update or a hold cannot be overwritten by a stale replay.
    void holdGameOutput(boolean held) {
        synchronized (this) {
            boolean wasSuppressed = outputHeld || rumblePaused;
            outputHeld = held;
            boolean nowSuppressed = outputHeld || rumblePaused;
            // Only the activity releases this hold.
            if (held) {
                waveformFallback.clear();
                for (ControllerHandler.UsbDeviceContext context : handler.usbDeviceContexts.valuesSnapshot()) {
                    if (context.device != null) context.device.discardGameOutput();
                }
                for (WaveformHapticsSink companion : handler.companionWaveformSinks.values()) companion.discardPlayback();
            } else if (wasSuppressed && !nowSuppressed && !handler.stopped) {
                replayTriggerEffects();
            }
        }
    }

    // Mirrors desktop feedback_suppressed for menus and Release input: pauses USB/companion waveform
    // haptics and DualSense adaptive triggers without disrupting headphone audio, then replays the
    // latest remembered trigger effects when feedback is allowed again.
    void pauseRumble(boolean paused) {
        synchronized (this) {
            if (handler.stopped || rumblePaused == paused) {
                return;
            }
            boolean wasSuppressed = outputHeld || rumblePaused;
            rumblePaused = paused;
            boolean nowSuppressed = outputHeld || rumblePaused;
            if (paused) {
                waveformFallback.clear();
                for (ControllerHandler.UsbDeviceContext context : handler.usbDeviceContexts.valuesSnapshot()) {
                    if (context.device instanceof DualSenseController ds) {
                        ds.stopWaveformHaptics();
                        ds.releaseAdaptiveTriggers();
                    }
                }
                for (AbstractController controller : handler.waveformControllers.valuesSnapshot()) {
                    if (controller instanceof DualSenseController ds) {
                        ds.stopWaveformHaptics();
                    }
                }
                for (WaveformHapticsSink companion : handler.companionWaveformSinks.values()) {
                    companion.discardPlayback();
                }
            } else if (wasSuppressed && !nowSuppressed) {
                replayTriggerEffects();
            }
        }
    }

    private void rememberTriggerEffect(short controllerNumber, byte eventFlags, byte typeLeft,
                                       byte typeRight, byte[] left, byte[] right) {
        int sides = eventFlags & (TRIGGER_LEFT | TRIGGER_RIGHT);
        boolean leftValid = left != null && left.length == TRIGGER_EFFECT_SIZE;
        boolean rightValid = right != null && right.length == TRIGGER_EFFECT_SIZE;
        if (sides == 0 || ((sides & TRIGGER_LEFT) != 0 && !leftValid)
                || ((sides & TRIGGER_RIGHT) != 0 && !rightValid)) {
            return;
        }
        TriggerMemory mem = triggerMemory.get(controllerNumber);
        if (mem == null) {
            mem = new TriggerMemory();
            triggerMemory.put(controllerNumber, mem);
        }
        if ((sides & TRIGGER_LEFT) != 0) {
            mem.hasLeft = true;
            mem.typeLeft = typeLeft;
            System.arraycopy(left, 0, mem.left, 0, TRIGGER_EFFECT_SIZE);
        }
        if ((sides & TRIGGER_RIGHT) != 0) {
            mem.hasRight = true;
            mem.typeRight = typeRight;
            System.arraycopy(right, 0, mem.right, 0, TRIGGER_EFFECT_SIZE);
        }
    }

    /** What is played on this number's pad ends, before another gets the number. */
    synchronized void still(short controllerNumber) {
        waveformFallback.resetSlot(controllerNumber);
        WaveformHapticsSink companion = handler.companionWaveformSinks.get(controllerNumber);
        if (companion != null) companion.discardPlayback();
        for (ControllerHandler.UsbDeviceContext context : handler.usbDeviceContexts.valuesSnapshot()) {
            if (context.assignedControllerNumber && context.controllerNumber == controllerNumber
                    && context.device instanceof DualSenseController ds) {
                ds.stopWaveformHaptics();
                ds.releaseAdaptiveTriggers();
            }
        }
    }

    /** The PC takes its controller of this number away and sets the next one's triggers and light anew. */
    synchronized void forget(short controllerNumber) {
        triggerMemory.remove(controllerNumber);
        lights.remove(controllerNumber);
    }

    /** Move already-open outputs with the device before its arrival. USB discovery runs later. */
    synchronized void exchangeCompanions(short a, short b) {
        exchange(handler.companionRumbleSinks, a, b);
        exchange(handler.companionWaveformSinks, a, b);
    }

    private static <S> void exchange(Map<Short, S> sinks, short a, short b) {
        S left = sinks.remove(a), right = sinks.remove(b);
        if (left != null) sinks.put(b, left);
        if (right != null) sinks.put(a, right);
    }

    /** The triggers and the light the game chose for these numbers, in the pads that have them now. */
    synchronized void giveBack(short a, short b, boolean litA, boolean litB) {
        replayTriggerEffects();
        restoreLight(a, litB);
        restoreLight(b, litA);
    }

    synchronized boolean lit(short number) { return lights.containsKey(number); }

    private void restoreLight(short number, boolean wasLit) {
        byte[] light = lights.get(number);
        if (light != null) {
            handleSetControllerLED(number, light[0], light[1], light[2]);
        } else if (wasLit) {
            // USB has no light session to close. Use the same off value as the driver's reset.
            List<AbstractController> pads = usbPadsOf(number);
            if (pads == null) return;
            for (AbstractController pad : pads) pad.setLed((byte) 0, (byte) 0, (byte) 0);
            if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.S) {
                for (ControllerHandler.InputDeviceContext pad : handler.inputDeviceContexts.valuesSnapshot()) {
                    if (pad.assignedControllerNumber && pad.controllerNumber == number && pad.hasRgbLed) {
                        updateLight(pad, 0);
                    }
                }
            }
        }
    }

    private void updateLight(ControllerHandler.InputDeviceContext pad, int color) {
        pad.ledArgbValue = color;
        handler.backgroundThreadHandler.removeCallbacks(pad.setLedStateRunnable);
        handler.backgroundThreadHandler.post(pad.setLedStateRunnable);
    }

    private synchronized void forgetTriggerMemory(short controllerNumber) {
        triggerMemory.remove(controllerNumber);
    }

    private synchronized void replayTriggerEffects() {
        if (outputHeld || rumblePaused || handler.stopped || triggerMemory.isEmpty()) {
            return;
        }
        for (Map.Entry<Short, TriggerMemory> entry : triggerMemory.entrySet()) {
            TriggerMemory mem = entry.getValue();
            int flags = (mem.hasLeft ? TRIGGER_LEFT : 0) | (mem.hasRight ? TRIGGER_RIGHT : 0);
            if (flags == 0) continue;
            byte typeLeft = mem.hasLeft ? mem.typeLeft : TRIGGER_OFF;
            byte typeRight = mem.hasRight ? mem.typeRight : TRIGGER_OFF;
            byte[] left = mem.hasLeft ? mem.left.clone() : null;
            byte[] right = mem.hasRight ? mem.right.clone() : null;
            for (ControllerHandler.UsbDeviceContext context : handler.usbDeviceContexts.valuesSnapshot()) {
                if (context.assignedControllerNumber
                        && context.controllerNumber == entry.getKey()
                        && context.device instanceof DualSenseController) {
                    context.device.setAdaptiveTriggers(
                            (byte) flags, typeLeft, typeRight, left, right);
                }
            }
        }
    }

    synchronized void handleControllerAudio(int kind, byte[] payload) {
        // Negotiation and the host's mute choice have to survive an app switch.
        if (outputHeld && kind != AbstractController.AUDIO_CONTROL) return;
        if (handler.stopped || !handler.conn.canSendControllerInput() || payload == null || payload.length < 4) return;
        short id = (short) ((payload[2] & 255) | ((payload[3] & 255) << 8));
        AbstractController controller = handler.waveformControllers.getSlot(id);
        if (controller != null) controller.controllerAudio(kind, payload);
    }

    // The audio renderer's headset route; it reports itself inactive until a DualSense with USB
    // audio is announced, so ordinary streams skip the volume lookups entirely.
    AndroidAudioRenderer.HeadphoneSink headphoneAudioSink() {
        return new AndroidAudioRenderer.HeadphoneSink() {
            @Override public boolean write(short[] pcm, int length, float volume) {
                return routeHeadphoneAudio(pcm, length, volume);
            }

            @Override public boolean active() {
                AbstractController[] controllers = handler.waveformControllers.valuesSnapshot();
                if (outputHeld || handler.stopped || controllers.length == 0 || !handler.conn.canSendControllerInput()) {
                    return false;
                }
                for (AbstractController controller : controllers) {
                    if (controller.isHeadphoneAudioActive()) {
                        return true;
                    }
                }
                return false;
            }
        };
    }

    synchronized boolean routeHeadphoneAudio(short[] samples, int length, float volume) {
        if (outputHeld || handler.stopped || handler.waveformControllers.isEmpty() || !handler.conn.canSendControllerInput()) {
            return false;
        }
        // A single headset owns normal game sound; controller-specific effects remain per-pad.
        AbstractController[] bySlot = handler.waveformControllers.bySlotSnapshot();
        for (int id = 0; id < bySlot.length; id++) {
            AbstractController controller = bySlot[id];
            if (controller != null && controller.headphoneAudio(samples, length, volume)) return true;
        }
        return false;
    }

    void handleControllerHaptics(short controllerNumber, int sequence, byte[] pcm) {
        WaveformPcmToRumbleFallback.MotorLevel level;
        synchronized (this) {
            if (outputHeld || rumblePaused || handler.stopped || !handler.rumbleAllowed || !handler.conn.canSendControllerInput()) return;
            AbstractController controller = handler.waveformControllers.getSlot(controllerNumber);
            // HID remains attached after an isochronous writer fails. Let the normal
            // companion and opt-in rumble paths handle subsequent PCM for that slot.
            if (controller != null && !(controller instanceof DualSenseController pad && pad.isWaveformFailed())) {
                controller.controllerHaptics(sequence, pcm);
                return;
            }
            WaveformHapticsSink companion = handler.companionWaveformSinks.get(controllerNumber);
            if (companion != null && companion.isOperational()) {
                companion.offer(sequence, pcm);
                return;
            }
            if (!handler.prefConfig.waveformRumbleFallback) return;
            level = waveformFallback.process(controllerNumber, sequence, pcm);
        }
        if (level != null && !outputHeld && !rumblePaused) handler.submitAuthoredFallbackRumble(controllerNumber, level.low, level.high);
    }

    void resetWaveformFallback() {
        waveformFallback.clear();
        handler.rumble.expireAuthoredFallbackRumble(Long.MAX_VALUE);
    }

    synchronized void handleSetAdaptiveTriggers(short controllerNumber, byte eventFlags, byte typeLeft,
                                                 byte typeRight, byte[] left, byte[] right) {
        if (handler.stopped) {
            return;
        }
        List<AbstractController> targets = null;
        for (ControllerHandler.UsbDeviceContext context : handler.usbDeviceContexts.valuesSnapshot()) {
            if (context.assignedControllerNumber && context.controllerNumber == controllerNumber && context.device != null) {
                if (targets == null) targets = new ArrayList<>(1);
                targets.add(context.device);
            }
        }
        if (targets == null) {
            return;
        }
        rememberTriggerEffect(controllerNumber, eventFlags, typeLeft, typeRight, left, right);
        if (outputHeld || rumblePaused) {
            return;
        }
        for (AbstractController device : targets) {
            device.setAdaptiveTriggers(eventFlags, typeLeft, typeRight, left, right);
        }
    }

    void handleSteamHaptic(short controllerNumber, byte[] report) {
        if (outputHeld || rumblePaused || handler.stopped || !handler.rumbleAllowed || report == null || report.length == 0) {
            return;
        }
        handler.rumble.handleSteamHaptic(controllerNumber, report);
    }

    void handleSteamSettings(short controllerNumber, byte command, byte[] triples) {
        if (handler.stopped) {
            return;
        }
        for (ControllerHandler.UsbDeviceContext context : handler.usbDeviceContexts.valuesSnapshot()) {
            if (context.assignedControllerNumber && context.controllerNumber == controllerNumber) {
                context.device.steamSettings(command, triples);
            }
        }
    }

    void handleSetControllerLED(short controllerNumber, byte r, byte g, byte b) {
        if (handler.stopped) {
            return;
        }
        synchronized (this) {
            lights.put(controllerNumber, new byte[] {r, g, b});
        }

        for (ControllerHandler.UsbDeviceContext context : handler.usbDeviceContexts.valuesSnapshot()) {
            if (context.assignedControllerNumber && context.controllerNumber == controllerNumber) {
                context.device.setLed(r, g, b);
            }
        }

        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.S) {
            for (ControllerHandler.InputDeviceContext deviceContext : handler.inputDeviceContexts.valuesSnapshot()) {

                // Ignore input devices without an RGB LED
                if (deviceContext.assignedControllerNumber && deviceContext.controllerNumber == controllerNumber && deviceContext.hasRgbLed) {
                    // Convert the RGB components into the integer value that LightState uses
                    updateLight(deviceContext, 0xFF000000 | ((r << 16) & 0xFF0000) | ((g << 8) & 0xFF00) | (b & 0xFF));
                }
            }
        }
    }

    private static int chordButtonMask(ControllerHandler.UsbDeviceContext context, int buttonFlags) {
        if (com.limelight.binding.input.driver.SteamController2026Driver.isSc26Controller(context.device)) {
            return buttonFlags & ~com.limelight.binding.input.driver.SteamController2026Driver.CAPACITIVE_TOUCH_FLAGS;
        }
        return buttonFlags;
    }

    private boolean radialWheelOwnsGuide() {
        return handler.prefConfig.gamepadRadialWheel
                && handler.prefConfig.radialWheelUsesGuide()
                && handler.radialWheelHost != null;
    }

    private int radialWheelButtonFlag() {
        return handler.prefConfig.radialWheelUsesGuide()
                ? ControllerPacket.SPECIAL_BUTTON_FLAG : ControllerPacket.PLAY_FLAG;
    }

    /**
     * Hold Guide to open the stream menu on a pad the USB driver owns, whose reports carry Guide as
     * a flag: Guide stays out of them while held back, and a short press goes out as a tap. Not while
     * the stream menu or a capture has the pad, or while the radial wheel owns Guide hold.
     */
    private int guideHoldButtonsLocked(ControllerHandler.UsbDeviceContext context, int buttonFlags, int chordButtons) {
        int touchOnlyButtons = buttonFlags & ~chordButtons;
        int outButtons = chordButtons | touchOnlyButtons;
        if (radialWheelOwnsGuide()) {
            if (context.guideDown || context.guideHold.stateBits() != 0 || context.guideTapping) {
                context.guideDown = false;
                context.guideHold.setStateBits(0);
                context.guideTapping = false;
                handler.mainThreadHandler.removeCallbacks(context.guideHoldRunnable);
            }
            return outButtons;
        }
        int actionBits = 0;
        if ((chordButtons & ControllerPacket.SPECIAL_BUTTON_FLAG) != 0
                || context.guideDown
                || context.guideHold.stateBits() != 0
                || context.guideTapping) {
            NightjarInputJni.usbGuideHoldStep(
                    context.guideDown, context.guideHold.stateBits(), context.guideTapping,
                    chordButtons, handler.prefConfig.guideMenuHoldMs, handler.inputEnabled && handler.padCapture == null,
                    context.guideHoldOut);
            context.guideDown = context.guideHoldOut[0] != 0;
            context.guideHold.setStateBits(context.guideHoldOut[1]);
            context.guideTapping = context.guideHoldOut[2] != 0;
            outButtons = context.guideHoldOut[3] | touchOnlyButtons;
            actionBits = context.guideHoldOut[4];
        }
        if ((actionBits & 2) != 0) {
            handler.mainThreadHandler.removeCallbacks(context.guideHoldRunnable);
        }
        if ((actionBits & 1) != 0) {
            handler.mainThreadHandler.removeCallbacks(context.guideHoldRunnable);
            handler.mainThreadHandler.postDelayed(context.guideHoldRunnable, handler.prefConfig.guideMenuHoldMs);
        }
        return outButtons;
    }

    void reportControllerState(int controllerId, int buttonFlags,
                               float leftStickX, float leftStickY,
                               float rightStickX, float rightStickY,
                               float leftTrigger, float rightTrigger) {
        ControllerHandler.UsbDeviceContext context = handler.usbDeviceContexts.getInt(controllerId);
        if (context == null) {
            return;
        }
        if (handler.gestures != null && ControllerActivity.played(buttonFlags, leftStickX, leftStickY, rightStickX,
                rightStickY, leftTrigger, rightTrigger)) {
            handler.gestures.onControllerInput();
        }
        boolean watchCombos = handler.padCombos.watches(context);
        boolean watchShortcuts = handler.padShortcuts.watches(context);
        if (!watchCombos && !watchShortcuts) {
            sendControllerState(context, controllerId, buttonFlags, leftStickX, leftStickY, rightStickX, rightStickY,
                    leftTrigger, rightTrigger);
            return;
        }
        synchronized (context.usbSendLock) {
            int buttons = chordButtonMask(context, buttonFlags);
            int touches = buttonFlags & ~buttons;
            int ltByte = triggerByte(context, leftTrigger);
            int rtByte = triggerByte(context, rightTrigger);
            // Nightjar's own Control Center and Quit shortcuts inspect raw physical buttons first
            // and always win over user button combinations, releasing any held combo target.
            if (watchCombos) {
                boolean tapping = handler.padShortcuts.tapping(context);
                int menuMask = handler.effectiveMenuComboMask();
                int quitMask = handler.effectiveQuitComboMask();
                boolean menuArmed = !tapping && buttons != 0
                        && ControllerHandler.shouldArmMenuComboWith(buttons, menuMask);
                boolean quitArmed = !tapping && quitMask != 0 && buttons == quitMask;
                if (menuArmed || quitArmed) {
                    synchronized (context) {
                        if (menuArmed) context.menuComboPending = true;
                        if (quitArmed) context.quitComboPending = true;
                    }
                    handler.padCombos.release(context);
                    handler.padShortcuts.release(context);
                    sendControllerState(context, controllerId, touches, leftStickX, leftStickY,
                            rightStickX, rightStickY, leftTrigger, rightTrigger);
                    return;
                }
                if (buttons == 0 && (context.menuComboPending || context.quitComboPending)) {
                    handler.padCombos.release(context);
                    handler.padShortcuts.release(context);
                    if (context.quitComboPending) {
                        handler.buttons.releaseQuitCombo(context, 0);
                    }
                    sendControllerState(context, controllerId, touches, leftStickX, leftStickY,
                            rightStickX, rightStickY, leftTrigger, rightTrigger);
                    return;
                }
            }
            float oldLeft, oldRight;
            synchronized (context) {
                oldLeft = context.lastRawLeftTrigger;
                oldRight = context.lastRawRightTrigger;
            }
            int comboCount = 1;
            if (watchCombos) {
                comboCount = handler.padCombos.report(context, buttons, touches, ltByte, rtByte,
                        context.comboPhysicalReports, context.comboInjectedReports);
            } else {
                context.comboPhysicalReports[0] = buttonFlags;
                context.comboInjectedReports[0] = 0;
            }
            for (int c = 0; c < comboCount; c++) {
                boolean lastCombo = c == comboCount - 1;
                int comboButtons = context.comboPhysicalReports[c];
                context.comboButtons = context.comboInjectedReports[c];
                float sendLeft = lastCombo ? leftTrigger : oldLeft;
                float sendRight = lastCombo ? rightTrigger : oldRight;
                if (!watchShortcuts) {
                    sendControllerState(context, controllerId, comboButtons, leftStickX, leftStickY,
                            rightStickX, rightStickY, sendLeft, sendRight);
                } else {
                    int cButtons = chordButtonMask(context, comboButtons);
                    int count = handler.padShortcuts.report(context, cButtons, comboButtons & ~cButtons,
                            lastCombo ? ltByte : triggerByte(context, oldLeft),
                            lastCombo ? rtByte : triggerByte(context, oldRight), context.shortcutReports);
                    for (int i = 0; i < count; i++) {
                        boolean last = lastCombo && i == count - 1;
                        sendControllerState(context, controllerId, context.shortcutReports[i], leftStickX, leftStickY,
                                rightStickX, rightStickY, last ? leftTrigger : oldLeft, last ? rightTrigger : oldRight);
                    }
                }
            }
        }
    }

    /** A raw trigger as the PC gets it, 0 to 255. */
    private static int triggerByte(ControllerHandler.UsbDeviceContext context, float raw) {
        return (int) (Math.min(ControllerHandler.applyTriggerDeadzone(raw, context.triggerDeadzone), 1f) * 255f);
    }

    /** A pending button combination or tap is due: resend the last USB report with updated state. */
    void resendWithCombos(ControllerHandler.UsbDeviceContext context) {
        int controllerId = context.device.getControllerId();
        synchronized (context.usbSendLock) {
            ControllerPadCombos.Gate gate = context.comboGate;
            if (handler.stopped || gate == null
                    || handler.usbDeviceContexts.getInt(controllerId) != context) {
                return;
            }
            float lsX, lsY, rsX, rsY, lt, rt;
            synchronized (context) {
                lsX = context.lastRawLeftStickX;
                lsY = context.lastRawLeftStickY;
                rsX = context.lastRawRightStickX;
                rsY = context.lastRawRightStickY;
                lt = context.lastRawLeftTrigger;
                rt = context.lastRawRightTrigger;
            }
            int phys = handler.padCombos.tickReport(context, gate);
            if (!handler.padShortcuts.watches(context)) {
                sendControllerState(context, controllerId, phys, lsX, lsY, rsX, rsY, lt, rt);
            } else {
                int pButtons = chordButtonMask(context, phys);
                int count = handler.padShortcuts.report(context, pButtons, phys & ~pButtons,
                        triggerByte(context, lt), triggerByte(context, rt), context.shortcutReports);
                for (int i = 0; i < count; i++) {
                    sendControllerState(context, controllerId, context.shortcutReports[i], lsX, lsY, rsX, rsY, lt, rt);
                }
            }
        }
    }

    /** A Select a combo held back is due, or its tap ends: the last report again, with the buttons the PC may see now. */
    void resendWithShortcuts(ControllerHandler.UsbDeviceContext context) {
        int controllerId = context.device.getControllerId();
        synchronized (context.usbSendLock) {
            ControllerPadShortcuts.Gate gate = context.shortcutGate;
            if (handler.stopped || gate == null
                    || handler.usbDeviceContexts.getInt(controllerId) != context) {
                return;
            }
            float lsX, lsY, rsX, rsY, lt, rt;
            synchronized (context) {
                lsX = context.lastRawLeftStickX;
                lsY = context.lastRawLeftStickY;
                rsX = context.lastRawRightStickX;
                rsY = context.lastRawRightStickY;
                lt = context.lastRawLeftTrigger;
                rt = context.lastRawRightTrigger;
            }
            sendControllerState(context, controllerId, handler.padShortcuts.tickReport(context, gate), lsX, lsY, rsX, rsY, lt, rt);
        }
    }

    private void sendControllerState(ControllerHandler.UsbDeviceContext context, int controllerId, int buttonFlags,
                                     float leftStickX, float leftStickY,
                                     float rightStickX, float rightStickY,
                                     float leftTrigger, float rightTrigger) {
        synchronized (context.usbSendLock) {
            boolean sendCancelPreviousTap = false;
            boolean sendChordGuide = false;
            int chordQuitButtons = 0;
            Runnable canceledTapEnd = null;
            boolean cancelHoldRunnable = false;
            // Only a new Guide press or Guide chord can need an extra report
            // before this one. Ordinary stick reports skip the extra monitor.
            if (!radialWheelOwnsGuide() && (buttonFlags & ControllerPacket.SPECIAL_BUTTON_FLAG) != 0) {
                synchronized (context) {
                    if (context.guideTapping) {
                        canceledTapEnd = context.guideTapEnd;
                        context.guideTapEnd = null;
                        context.guideTapping = false;
                        sendCancelPreviousTap = true;
                    }
                    if (context.guideDown &&
                            (chordButtonMask(context, buttonFlags) & ~ControllerPacket.SPECIAL_BUTTON_FLAG) != 0 &&
                            context.guideHold.chord()) {
                        cancelHoldRunnable = true;
                        sendChordGuide = true;
                        chordQuitButtons = context.quitButtons;
                    }
                }
            }
            if (canceledTapEnd != null) {
                handler.mainThreadHandler.removeCallbacks(canceledTapEnd);
            }
            if (sendCancelPreviousTap) {
                reportUsbControllerState(context, controllerId, buttonFlags & ~ControllerPacket.SPECIAL_BUTTON_FLAG,
                        leftStickX, leftStickY, rightStickX, rightStickY, leftTrigger, rightTrigger);
            }
            if (cancelHoldRunnable) {
                handler.mainThreadHandler.removeCallbacks(context.guideHoldRunnable);
            }
            if (sendChordGuide) {
                reportUsbControllerState(context, controllerId, chordQuitButtons, leftStickX, leftStickY,
                        rightStickX, rightStickY, leftTrigger, rightTrigger);
            }
            reportUsbControllerState(context, controllerId, buttonFlags, leftStickX, leftStickY, rightStickX, rightStickY,
                    leftTrigger, rightTrigger);
            Runnable scheduleEnd = null;
            synchronized (context) {
                if (context.guideTapping && context.guideTapEnd == null && !handler.stopped) {
                    scheduleEnd = new Runnable() {
                        @Override
                        public void run() {
                            synchronized (context.usbSendLock) {
                                int rawButtons;
                                float lsX, lsY, rsX, rsY, lt, rt;
                                synchronized (context) {
                                    if (context.guideTapEnd != this) {
                                        return;
                                    }
                                    context.guideTapEnd = null;
                                    context.guideTapping = false;
                                    if (handler.stopped || handler.usbDeviceContexts.getInt(controllerId) != context) {
                                        return;
                                    }
                                    rawButtons = context.lastRawButtons;
                                    lsX = context.lastRawLeftStickX;
                                    lsY = context.lastRawLeftStickY;
                                    rsX = context.lastRawRightStickX;
                                    rsY = context.lastRawRightStickY;
                                    lt = context.lastRawLeftTrigger;
                                    rt = context.lastRawRightTrigger;
                                }
                                reportUsbControllerState(context, controllerId, rawButtons, lsX, lsY, rsX, rsY, lt, rt);
                            }
                        }
                    };
                    context.guideTapEnd = scheduleEnd;
                }
            }
            if (scheduleEnd != null) {
                handler.mainThreadHandler.postDelayed(scheduleEnd, ControllerHandler.MINIMUM_BUTTON_DOWN_TIME_MS);
            }
        }
    }

    private void reportUsbControllerState(ControllerHandler.UsbDeviceContext context, int controllerId, int buttonFlags,
                                          float leftStickX, float leftStickY,
                                          float rightStickX, float rightStickY,
                                          float leftTrigger, float rightTrigger) {
        if (handler.stopped || context == null) {
            return;
        }
        boolean steerMenuNow = false;
        ControllerHandler.PadCapture captureNow = null;
        int capturedButtons = 0;
        boolean sendGameInput = false;
        boolean quitChanged = false;
        boolean openMenuNow = false;
        int chordQuitFlags = chordButtonMask(context, buttonFlags);
        synchronized (context) {
            if (handler.stopped) {
                return;
            }
            context.lastRawButtons = buttonFlags;
            context.lastRawLeftStickX = leftStickX;
            context.lastRawLeftStickY = leftStickY;
            context.lastRawRightStickX = rightStickX;
            context.lastRawRightStickY = rightStickY;
            context.lastRawLeftTrigger = leftTrigger;
            context.lastRawRightTrigger = rightTrigger;
            quitChanged = chordQuitFlags != context.quitButtons;
            context.quitButtons = chordQuitFlags;
            buttonFlags = guideHoldButtonsLocked(context, buttonFlags, chordQuitFlags);
            if (buttonFlags != context.lastRawButtons) chordQuitFlags = chordButtonMask(context, buttonFlags);
            int buttons = context.buttonMap.mapButtonFlags(buttonFlags, handler.prefConfig.flipFaceButtons);
            ControllerHandler.RadialWheelHost wheel = handler.radialWheelHost;
            int wheelFlag = radialWheelButtonFlag();
            // A change-only USB pad may send no other neutral report before the next press.
            if (!handler.inputEnabled && context.usbStartDown && (buttons & wheelFlag) == 0) {
                context.usbStartDown = false;
                if (wheel != null) wheel.continuingDismissedStart(context, false);
            }
            if (wheel != null && handler.inputEnabled && handler.padCapture == null) {
                boolean startPressed = (buttons & wheelFlag) != 0;
                boolean prevStart = context.usbStartDown;
                context.usbStartDown = startPressed;
                if (startPressed && !prevStart) {
                    // A neutral report may have preceded dismiss(true) while focus was leaving.
                    // This edge proves the old hold ended even if dismissal ran second.
                    wheel.continuingDismissedStart(context, false);
                    // Cancel any in-flight tap holdover from a prior rapid release so the
                    // fresh press does not leak the wheel button while the radial hold timer is armed.
                    if (context.usbStartTapEnd != null) {
                        handler.mainThreadHandler.removeCallbacks(context.usbStartTapEnd);
                        context.usbStartTapEnd = null;
                    }
                    context.usbStartTapping = false;
                    StartRadialWheelState.StartDownAction action = wheel.onStartDown(context, false);
                    if (action != StartRadialWheelState.StartDownAction.PASS) {
                        buttons &= ~wheelFlag;
                    }
                } else if (startPressed) {
                    StartRadialWheelState.StartDownAction action = wheel.onStartDown(context, true);
                    if (action != StartRadialWheelState.StartDownAction.PASS) {
                        buttons &= ~wheelFlag;
                    }
                } else if (prevStart) {
                    StartRadialWheelState.StartUpAction action = wheel.onStartUp(context);
                    if (action == StartRadialWheelState.StartUpAction.TAP) {
                        context.usbStartTapping = true;
                        buttons |= wheelFlag;
                    }
                }
                if (startPressed && (chordButtonMask(context, buttons) & ~wheelFlag) != 0) {
                    if (wheel.onChord(context)) {
                        buttons |= wheelFlag;
                    }
                }
                if (wheel.isOverlayVisible()) {
                    if (wheel.isWheelOpen()) {
                        float hx = ((buttons & ControllerPacket.RIGHT_FLAG) != 0 ? 1f : 0f)
                                - ((buttons & ControllerPacket.LEFT_FLAG) != 0 ? 1f : 0f);
                        float hy = ((buttons & ControllerPacket.DOWN_FLAG) != 0 ? 1f : 0f)
                                - ((buttons & ControllerPacket.UP_FLAG) != 0 ? 1f : 0f);
                        if (hx != 0f || hy != 0f) {
                            wheel.onHatInput(hx, hy);
                        } else {
                            float lsXCal = context.stickCalibration.isCalibrated()
                                    ? context.stickCalibration.normalizeLeftX(leftStickX) : leftStickX;
                            float lsYCal = context.stickCalibration.isCalibrated()
                                    ? context.stickCalibration.normalizeLeftY(leftStickY) : leftStickY;
                            float rsXCal = context.stickCalibration.isCalibrated()
                                    ? context.stickCalibration.normalizeRightX(rightStickX) : rightStickX;
                            float rsYCal = context.stickCalibration.isCalibrated()
                                    ? context.stickCalibration.normalizeRightY(rightStickY) : rightStickY;
                            if (rsXCal * rsXCal + rsYCal * rsYCal > lsXCal * lsXCal + lsYCal * lsYCal) {
                                wheel.onStickInput(rsXCal, rsYCal);
                            } else {
                                wheel.onStickInput(lsXCal, lsYCal);
                            }
                        }
                        if ((buttons & ControllerPacket.B_FLAG) != 0) {
                            context.usbWheelSwallowB = true;
                            wheel.onButtonWhileOverlayVisible(android.view.KeyEvent.KEYCODE_BUTTON_B, true);
                        }
                    } else if ((buttons & ControllerPacket.B_FLAG) != 0) {
                        context.usbWheelSwallowB = true;
                        wheel.onButtonWhileOverlayVisible(android.view.KeyEvent.KEYCODE_BUTTON_B, true);
                    }
                    return;
                }
                if (context.usbWheelSwallowB) {
                    if ((buttons & ControllerPacket.B_FLAG) != 0) {
                        buttons &= ~ControllerPacket.B_FLAG;
                    } else {
                        context.usbWheelSwallowB = false;
                    }
                }
                if (context.usbStartTapping) {
                    buttons |= wheelFlag;
                    if (context.usbStartTapEnd == null && !handler.stopped) {
                        Runnable endTap = new Runnable() {
                            @Override
                            public void run() {
                                synchronized (context.usbSendLock) {
                                    int rawButtons;
                                    float lsX, lsY, rsX, rsY, lt, rt;
                                    synchronized (context) {
                                        if (context.usbStartTapEnd != this) {
                                            return;
                                        }
                                        context.usbStartTapEnd = null;
                                        context.usbStartTapping = false;
                                        if (handler.stopped || handler.usbDeviceContexts.getInt(controllerId) != context) {
                                            return;
                                        }
                                        rawButtons = context.lastRawButtons;
                                        lsX = context.lastRawLeftStickX;
                                        lsY = context.lastRawLeftStickY;
                                        rsX = context.lastRawRightStickX;
                                        rsY = context.lastRawRightStickY;
                                        lt = context.lastRawLeftTrigger;
                                        rt = context.lastRawRightTrigger;
                                    }
                                    reportUsbControllerState(context, controllerId, rawButtons, lsX, lsY, rsX, rsY, lt, rt);
                                }
                            }
                        };
                        context.usbStartTapEnd = endTap;
                        handler.mainThreadHandler.postDelayed(endTap, ControllerHandler.MINIMUM_BUTTON_DOWN_TIME_MS);
                    }
                }
            }
            if (!handler.inputEnabled) {
                steerMenuNow = true;
                capturedButtons = buttons;
            } else {
                captureNow = handler.padCapture;
                if (captureNow != null) {
                    capturedButtons = buttons;
                } else {
                    buttons = NightjarInputJni.usbFilterGameButtons(handler.usbInputStateHandle, controllerId, buttons);
                    if (context.stickCalibration.isCalibrated()) {
                        leftStickX = context.stickCalibration.normalizeLeftX(leftStickX);
                        leftStickY = context.stickCalibration.normalizeLeftY(leftStickY);
                        rightStickX = context.stickCalibration.normalizeRightX(rightStickX);
                        rightStickY = context.stickCalibration.normalizeRightY(rightStickY);
                    }
                    StickMath.normalizeUsbAxes(
                            leftStickX, leftStickY, rightStickX, rightStickY, leftTrigger, rightTrigger,
                            context.leftStickDeadzoneRadius, context.rightStickDeadzoneRadius,
                            context.stickOuterDeadzone, context.triggerDeadzone, context.usbAxesOut);
                    context.leftStickX = (short) context.usbAxesOut[0];
                    context.leftStickY = (short) context.usbAxesOut[1];
                    context.rightStickX = (short) context.usbAxesOut[2];
                    context.rightStickY = (short) context.usbAxesOut[3];
                    byte previousLeft = context.leftTrigger, previousRight = context.rightTrigger;
                    context.leftTrigger = (byte) context.usbAxesOut[4];
                    context.rightTrigger = (byte) context.usbAxesOut[5];
                    if (context.leftTrigger != previousLeft || context.rightTrigger != previousRight) {
                        // Here, and not with the sends below: the menu that takes the input at this moment
                        // tells the effects the triggers are at rest, and this position must not come after it.
                        handler.rumble.onUsbTriggersMoved(context, context.leftTrigger & 0xFF, context.rightTrigger & 0xFF);
                    }
                    if (com.limelight.binding.input.driver.SteamController2026Driver.isSc26Controller(context.device)) {
                        ControllerContextLifecycle.UsbContextCache cache = handler.lifecycle.usbContextCache(context);
                        buttons = com.limelight.binding.input.driver.SteamController2026Driver.filterButtonFlags(
                                cache.arrivalType, cache.scopedSc26Capabilities, buttons, false);
                    }
                    context.inputMap = context.clickpadButtons(buttons);
                    int chordMappedButtons = chordButtonMask(context, buttons);
                    // A Select that was let go and still shows on the PC completes none of the app's combos.
                    boolean tapping = handler.padShortcuts.tapping(context);
                    if (!tapping && chordMappedButtons != 0 && ControllerHandler.shouldArmMenuComboWith(chordMappedButtons, handler.effectiveMenuComboMask())) {
                        context.menuComboPending = true;
                    }
                    if (quitChanged && !tapping) handler.buttons.holdQuitCombo(context, chordQuitFlags);
                    if (context.menuComboPending && chordMappedButtons == 0) {
                        context.menuComboPending = false;
                        openMenuNow = true;
                    }
                    sendGameInput = true;
                }
            }
        }
        // Perform network sends and UI/handler callbacks outside synchronized(context).
        if (steerMenuNow) {
            steerMenu(controllerId, context, capturedButtons, leftTrigger, rightTrigger);
            return;
        }
        if (captureNow != null) {
            capturePad(controllerId, context, captureNow, capturedButtons, leftStickX, leftStickY);
            return;
        }
        if (!sendGameInput) {
            return;
        }
        handler.sendControllerInputPacket(context);
        if (openMenuNow && handler.activityContext instanceof Game) {
            Game game = (Game) handler.activityContext;
            runOnMainThread(game::showStreamMenuFromController);
        }
        if (context.quitComboPending) {
            handler.buttons.releaseQuitCombo(context, chordQuitFlags);
        }
    }

    private void runOnMainThread(Runnable action) {
        if (android.os.Looper.myLooper() == android.os.Looper.getMainLooper()) {
            action.run();
        } else {
            handler.mainThreadHandler.post(action);
        }
    }

    private void capturePad(int controllerId, ControllerHandler.UsbDeviceContext context, ControllerHandler.PadCapture capture, int buttons, float stickX, float stickY) {
        int entered;
        int changed;
        int newButtons;
        int stickChanged;
        synchronized (context) {
            NightjarInputJni.usbCapturePadStep(
                    handler.usbInputStateHandle, controllerId, buttons, stickX, stickY,
                    handler.captureGeneration.get(), context.captureOut);
            entered = context.captureOut[0];
            changed = context.captureOut[1];
            newButtons = context.captureOut[2];
            stickChanged = context.captureOut[3];
        }
        if (entered != 0) {
            synchronized (context) {
                context.menuComboPending = false;
                context.quitComboPending = false;
            }
            // The game's last state is cleared here, on the thread that sends this pad's reports.
            handler.gamepad.releaseUsbInput(context);
        }
        for (int flag : ControllerHandler.capturedButtonFlags()) {
            if ((changed & flag) != 0) capture.button(flag, (newButtons & flag) != 0);
        }
        // The stick is reported on every report; the keyboard only needs to hear when its direction changes.
        if (stickChanged != 0) {
            capture.stick(context.id, stickX, stickY);
        }
    }

    // While the stream menu or one of its dialogs has focus, a newly pressed D-pad direction, A, B,
    // trigger pull or menu-close gesture of a USB-driver pad steers it.
    private void steerMenu(int controllerId, ControllerHandler.UsbDeviceContext context, int buttons,
                           float leftTrigger, float rightTrigger) {
        int count;
        int[] keys;
        synchronized (context) {
            int steerButtons = chordButtonMask(context, buttons);
            count = NightjarInputJni.usbSteerMenuStep(
                    handler.usbInputStateHandle, controllerId, steerButtons, leftTrigger, rightTrigger,
                    handler.effectiveMenuComboMask(), context.steerKeysOut);
            if (context.steerKeysOut[0] != 0) {
                context.menuComboPending = false;
                context.quitComboPending = false;
            }
            if (count <= 0) {
                return;
            }
            keys = new int[count];
            System.arraycopy(context.steerKeysOut, 1, keys, 0, count);
        }
        if (!(handler.activityContext instanceof Game)) {
            return;
        }
        Game game = (Game) handler.activityContext;
        runOnMainThread(() -> {
            for (int key : keys) {
                game.steerStreamMenu(key);
            }
        });
    }

    void reportControllerTouch(int controllerId, byte eventType, int pointerId, float x, float y, float pressure) {
        reportControllerTouch(controllerId, eventType, (byte) 0, pointerId, x, y, pressure);
    }

    void reportControllerTouch(int controllerId, byte eventType, byte touchpad, int pointerId, float x, float y, float pressure) {
        if (handler.gestures != null) handler.gestures.onControllerInput();
        ControllerHandler.UsbDeviceContext context = handler.usbDeviceContexts.getInt(controllerId);
        if (!handler.stopped && handler.inputEnabled && handler.prefConfig.sendControllers && context != null
                && context.assignedControllerNumber
                && handler.lifecycle.ensureUsbControllerArrival(context)
                && !handler.stopped && handler.inputEnabled
                && (handler.lifecycle.usbCapabilities(context) & MoonBridge.LI_CCAP_TOUCHPAD) != 0) {
            if (touchpad == 0) {
                handler.conn.sendControllerTouchEvent((byte) context.controllerNumber, eventType, pointerId, x, y, pressure);
            } else {
                handler.conn.sendControllerTouchEvent((byte) context.controllerNumber, eventType, touchpad, pointerId, x, y, pressure);
            }
        }
    }

    void reportControllerMotion(int controllerId, byte motionType, float x, float y, float z) {
        long generation = handler.slots.topologyGeneration();
        ControllerHandler.UsbDeviceContext context = handler.usbDeviceContexts.getInt(controllerId);
        if (!handler.stopped && handler.inputEnabled && handler.sensorsEnabled && handler.prefConfig.sendControllers
                && handler.prefConfig.gamepadMotionSensors && context != null
                && context.assignedControllerNumber
                && handler.lifecycle.ensureUsbControllerArrival(context)
                && !handler.stopped && handler.inputEnabled && handler.sensorsEnabled
                && !handler.lifecycle.usbDropsMotionAndTouchpad(context)) {
            if (motionType == MoonBridge.LI_MOTION_TYPE_GYRO) {
                GyroAxisTransformer mapping = GyroDiagnosticOverlay.isFlydigiForced()
                        ? GyroMappingPreferences.FLYDIGI_TRANSFORM : context.gyroMapping;
                if (!mapping.isIdentity()) {
                    // One driver thread reports each pad, so its buffer is never shared.
                    mapping.transform(x, y, z, context.mappedMotion);
                    x = context.mappedMotion[0];
                    y = context.mappedMotion[1];
                    z = context.mappedMotion[2];
                }
            }
            if (GyroDiagnosticOverlay.isEnabled()) {
                GyroDiagnosticOverlay.report("usb", context.controllerNumber, motionType, x, y, z);
            }
            synchronized (handler.motionSendLock) {
                // Asked again under the lock: the menu may have opened since, and its zero must stay last.
                if (handler.stopped || !handler.inputEnabled || !handler.sensorsEnabled
                        || generation != handler.slots.topologyGeneration() || context.changingPlayer) return;
                handler.conn.sendControllerMotionEvent((byte) context.controllerNumber, motionType, x, y, z);
            }
        }
    }

    void reportControllerBattery(int controllerId, byte state, byte percentage) {
        handler.lifecycle.reportUsbBattery(controllerId, state, percentage);
    }

    void reportSteamAttributes(int controllerId, byte[] packet) {
        if (handler.stopped || !handler.prefConfig.sendControllers || packet == null
                || packet.length != com.limelight.binding.input.driver.SteamController2026Driver.STEAM_ATTRIBUTES_BYTES
                || !handler.conn.canSendControllerInput()) {
            return;
        }
        ControllerHandler.UsbDeviceContext context = handler.usbDeviceContexts.getInt(controllerId);
        if (context == null || !context.assignedControllerNumber
                || !handler.lifecycle.ensureUsbControllerArrival(context)) {
            return;
        }
        ControllerContextLifecycle.UsbContextCache cache = handler.lifecycle.usbContextCache(context);
        if (cache.arrivalType != MoonBridge.LI_CTYPE_STEAM) {
            return;
        }
        if ((cache.scopedSc26Capabilities & com.limelight.binding.input.driver.SteamController2026Driver.LI_CCAP_STEAM_ATTRIBUTES) == 0) {
            return;
        }
        byte[] copy = packet.clone();
        copy[8] = (byte) context.controllerNumber;
        handler.conn.sendSteamAttributesEvent((byte) context.controllerNumber, copy);
    }

    void deviceRemoved(AbstractController controller) {
        // Stream teardown retains host controller identities; only a physical removal
        // during a live stream should clear the active controller mask.
        if (handler.stopped) return;
        ControllerHandler.UsbDeviceContext context = handler.usbDeviceContexts.get(controller.getControllerId());
        if (context != null) {
            LimeLog.info("Removed controller: " + controller.getControllerId());
            // Unplugged while the PC keyboard was open: nothing will report what it held being let go.
            int[] removeOut = new int[3];
            NightjarInputJni.usbRemovePadCapture(handler.usbInputStateHandle, controller.getControllerId(), removeOut);
            ControllerHandler.PadCapture capture = handler.padCapture;
            if (capture != null && removeOut[0] != 0) {
                int heldMenuButtons = removeOut[1];
                for (int flag : ControllerHandler.capturedButtonFlags()) {
                    if ((heldMenuButtons & flag) != 0) capture.button(flag, false);
                }
                if (removeOut[2] != 0) {
                    capture.stick(context.id, 0f, 0f);
                }
            }
            if (handler.prefConfig.sendControllers && context.assignedControllerNumber && !context.arrivalPending &&
                    (context.capabilities() & MoonBridge.LI_CCAP_TOUCHPAD) != 0) {
                handler.conn.sendControllerTouchEvent((byte) context.controllerNumber, MoonBridge.LI_TOUCH_EVENT_CANCEL_ALL,
                        0, 0, 0, 0);
                if ((context.capabilities() & MoonBridge.LI_CCAP_DUAL_TOUCHPAD) != 0) {
                    handler.conn.sendControllerTouchEvent((byte) context.controllerNumber, MoonBridge.LI_TOUCH_EVENT_CANCEL_ALL,
                            (byte) 1, 1, 0, 0, 0);
                }
            }
            // Remove from usbDeviceContexts first so releaseControllerNumber does not treat this
            // disconnecting device's own pending arrival as still active on the slot.
            handler.lifecycle.detachController(controller.getControllerId(), context, null);
            handler.waveformControllers.remove((short) context.controllerNumber, context.device);
            handler.waveformControllers.removeValue(context.device);
            handler.refreshWaveformControllerSnapshot();
            if (context.device instanceof com.limelight.binding.input.driver.DualSenseController) {
                com.limelight.binding.input.driver.DualSenseController ds =
                        (com.limelight.binding.input.driver.DualSenseController) context.device;
                ds.setWaveformActivityListener(null);
                ds.setWaveformUiListener(null);
            }
            if (context.assignedControllerNumber) {
                handler.setHardwareWaveformActive(context.controllerNumber, false);
                waveformFallback.resetSlot(context.controllerNumber);
                boolean anotherOnSlot = false;
                for (ControllerHandler.UsbDeviceContext remaining : handler.usbDeviceContexts.valuesSnapshot()) {
                    if (remaining.assignedControllerNumber && remaining.controllerNumber == context.controllerNumber) {
                        anotherOnSlot = true;
                        break;
                    }
                }
                if (!anotherOnSlot) {
                    forgetTriggerMemory(context.controllerNumber);
                }
            }
            handler.slots.releaseControllerNumber(context);
            handler.lifecycle.clearUsbContextCache(context);
            context.destroy();
            handler.motion.resumeOnscreenMotion();
            if (context.assignedControllerNumber) handler.slots.announceBuiltInControls(context.controllerNumber);
        } else {
            handler.lifecycle.clearPendingUsbBattery(controller.getControllerId());
        }
        handler.slots.announcePresence();
    }

    void deviceAdded(AbstractController controller) {
        if (handler.stopped) {
            controller.stop();
            return;
        }
        if (handler.usbDeviceContexts.get(controller.getControllerId()) != null) {
            return;
        }
        if (handler.prefConfig != null) {
            controller.setHeadphoneBufferMs(handler.prefConfig.soundBufferMs);
        }

        ControllerHandler.UsbDeviceContext context = handler.classifier.createUsbDeviceContextForDevice(controller);
        handler.lifecycle.refreshUsbContextCache(context);
        handler.usbDeviceContexts.put(controller.getControllerId(), context);
        if (handler.connectionStarted && handler.conn.canSendControllerInput()) handler.sendControllerInputPacket(context);
        handler.slots.announcePresence();
        handler.slots.controllerAdded();
    }
}

package com.limelight.binding.input;

import android.os.SystemClock;
import android.util.SparseArray;
import android.view.KeyEvent;

import com.limelight.nvstream.input.ControllerPacket;
import com.limelight.nvstream.jni.NightjarInputJni;

/**
 * User-defined controller button combinations during a stream (nightjar#471), for {@link ControllerHandler}.
 *
 * <p>Mirrors {@link ControllerPadShortcuts}: {@code nightjar_policy::controller::pad_combo::Gate} runs one state
 * machine per physical controller in canonical Moonlight button flags. With no combinations saved, no controller gets
 * a gate and {@link #watches} is all that runs (zero delay, identical packets).
 */
final class ControllerPadCombos {
    private static final int HAT = ControllerPacket.UP_FLAG | ControllerPacket.DOWN_FLAG
            | ControllerPacket.LEFT_FLAG | ControllerPacket.RIGHT_FLAG;

    /** One physical controller's combination gate and buffered key events for replaying withheld presses. */
    static final class Gate {
        final int[] state = new int[15];
        final int[] out = new int[6];
        int held, visible, injected;
        /** Hat directions within {@link #held}. */
        int hat;
        /** Physical button flags currently delivered down to {@code ControllerButtonRouter}. */
        int deliveredKeys;
        /** Last physical KeyEvent per single-bit Moonlight button flag (for deferred replay). */
        final SparseArray<KeyEvent> downEvents = new SparseArray<>();
        final SparseArray<KeyEvent> upEvents = new SparseArray<>();
        Runnable timer;
        /** USB report non-button flags (grip/stick touches). */
        int touches;

        Gate(int held) {
            this.held = visible = state[0] = held;
            this.deliveredKeys = held & ~HAT;
        }

        boolean idle() {
            return state[1] == 0 && state[2] == 0 && state[3] == 0 && state[4] == 0
                    && state[6] == 0 && state[7] == 0;
        }
    }

    private final ControllerHandler handler;
    private volatile int[] rules = PadCombos.EMPTY_RULES;

    ControllerPadCombos(ControllerHandler handler) {
        this.handler = handler;
    }

    /** Reloads saved combinations from preferences (called at stream start and when input resumes). */
    void reload() {
        rules = PadCombos.loadRules(handler.activityContext);
    }

    boolean watches(ControllerHandler.GenericControllerContext context) {
        return rules.length > 0 || context.comboGate != null;
    }

    private Gate keyGate(ControllerHandler.InputDeviceContext context, int pressed) {
        Gate gate = context.comboGate;
        if (gate == null) {
            int hat = context.hatXAxisUsed || context.hatYAxisUsed ? context.inputMap & HAT : 0;
            gate = new Gate((context.quitButtons & ~pressed) | hat);
            gate.hat = hat;
            context.comboGate = gate;
        }
        return gate;
    }

    private boolean available(ControllerHandler.GenericControllerContext context) {
        ControllerHandler.RadialWheelHost wheel = handler.radialWheelHost;
        return !handler.stopped && handler.inputEnabled && handler.padCapture == null
                && handler.prefConfig.sendControllers && !context.mouseEmulationActive
                && (wheel == null || !wheel.isOverlayVisible());
    }

    private static boolean pulls(ControllerHandler.GenericControllerContext context, Gate gate, int left, int right) {
        return gate.state[2] != 0
                && (NightjarInputJni.padShortcutTrigger(context.leftTrigger & 0xff, left)
                || NightjarInputJni.padShortcutTrigger(context.rightTrigger & 0xff, right));
    }

    private void run(Gate gate, int op, int held) {
        NightjarInputJni.padComboGate(gate.state, op, held, rules, SystemClock.uptimeMillis(), gate.out);
        gate.held = held;
    }

    /** Releases any active combination target and hides held combo buttons until physically lifted. */
    void release(ControllerHandler.GenericControllerContext context) {
        context.comboInjected = 0;
        Gate gate = context.comboGate;
        if (gate == null) return;
        synchronized (gate) {
            cancelTimer(gate);
            run(gate, NightjarInputJni.PAD_SHORTCUT_OFF, gate.held);
            if (context instanceof ControllerHandler.InputDeviceContext) {
                run(gate, NightjarInputJni.PAD_SHORTCUT_OFF, gate.state[1]);
                gate.hat &= gate.held;
                gate.deliveredKeys = 0;
            }
            gate.visible = gate.out[0];
            gate.injected = 0;
        }
    }

    void destroy(ControllerHandler.GenericControllerContext context) {
        context.comboInjected = 0;
        Gate gate = context.comboGate;
        context.comboGate = null;
        if (gate != null) synchronized (gate) { cancelTimer(gate); }
    }

    void move(ControllerHandler.InputDeviceContext from, ControllerHandler.InputDeviceContext to) {
        Gate gate = from.comboGate;
        if (gate == null) return;
        from.comboGate = null;
        to.comboInjected = from.comboInjected;
        from.comboInjected = 0;
        cancelTimer(gate);
        to.comboGate = gate;
        schedule(to, gate);
    }

    private void cancelTimer(Gate gate) {
        if (gate.timer != null) handler.mainThreadHandler.removeCallbacks(gate.timer);
        gate.timer = null;
    }

    private void schedule(ControllerHandler.GenericControllerContext context, Gate gate) {
        cancelTimer(gate);
        int delay = gate.out[5];
        if (delay < 0) return;
        Runnable timer = new Runnable() {
            @Override public void run() {
                synchronized (gate) {
                    if (gate.timer != this) return;
                    gate.timer = null;
                }
                if (context.comboGate != gate || handler.stopped) return;
                if (context instanceof ControllerHandler.UsbDeviceContext) {
                    handler.usb.resendWithCombos((ControllerHandler.UsbDeviceContext) context);
                } else {
                    applyKeys((ControllerHandler.InputDeviceContext) context, gate, NightjarInputJni.PAD_SHORTCUT_TICK);
                }
            }
        };
        gate.timer = timer;
        handler.mainThreadHandler.postDelayed(timer, delay);
    }

    // Android key and motion events (main thread).

    boolean keyDown(ControllerHandler.InputDeviceContext context, KeyEvent event, int button) {
        if (button == 0) {
            if (event.getRepeatCount() == 0) passPendingOn(context);
            return false;
        }
        Gate gate = keyGate(context, button);
        if (event.getRepeatCount() > 0) return (gate.held & button) != 0 && (gate.visible & button) == 0;
        if ((gate.held & button) != 0) changeKeys(context, gate, gate.held & ~button);
        gate.downEvents.put(button, new KeyEvent(event));
        gate.upEvents.remove(button);
        changeKeys(context, gate, gate.held | button);
        return true;
    }

    boolean keyUp(ControllerHandler.InputDeviceContext context, KeyEvent event, int button) {
        Gate gate = context.comboGate;
        if (gate == null || button == 0 || (gate.held & button) == 0) return false;
        gate.upEvents.put(button, new KeyEvent(event));
        changeKeys(context, gate, gate.held & ~button);
        return true;
    }

    private void passPendingOn(ControllerHandler.InputDeviceContext context) {
        Gate gate = context.comboGate;
        if (gate == null || gate.state[2] == 0) return;
        applyKeys(context, gate, available(context) ? NightjarInputJni.PAD_SHORTCUT_PASS : NightjarInputJni.PAD_SHORTCUT_OFF);
    }

    void triggers(ControllerHandler.InputDeviceContext context, int left, int right) {
        Gate gate = context.comboGate;
        if (gate != null && pulls(context, gate, left, right)) passPendingOn(context);
    }

    int hat(ControllerHandler.InputDeviceContext context, float hatX, float hatY) {
        int hat = (hatX < -0.5f ? ControllerPacket.LEFT_FLAG : hatX > 0.5f ? ControllerPacket.RIGHT_FLAG : 0)
                | (hatY < -0.5f ? ControllerPacket.UP_FLAG : hatY > 0.5f ? ControllerPacket.DOWN_FLAG : 0);
        Gate gate = context.comboGate;
        if (gate == null) {
            if (hat == 0) return 0;
            gate = keyGate(context, 0);
        }
        if (hat != gate.hat) {
            int held = (gate.held & ~gate.hat) | hat;
            gate.hat = hat;
            changeKeys(context, gate, held);
        }
        return hat & ~gate.visible;
    }

    private void changeKeys(ControllerHandler.InputDeviceContext context, Gate gate, int held) {
        run(gate, available(context) ? NightjarInputJni.PAD_SHORTCUT_STEP : NightjarInputJni.PAD_SHORTCUT_OFF, held);
        boolean hasBefore = gate.out[2] != 0;
        int beforePhys = gate.out[3];
        int beforeInj = gate.out[4];
        int phys = gate.out[0];
        int inj = gate.out[1];
        gate.visible = phys;
        gate.injected = inj;
        schedule(context, gate);
        if (hasBefore) {
            syncKeysAndInjected(context, gate, beforePhys, beforeInj);
        }
        syncKeysAndInjected(context, gate, phys, inj);
    }

    private void applyKeys(ControllerHandler.InputDeviceContext context, Gate gate, int op) {
        run(gate, op, gate.held);
        gate.visible = gate.out[0];
        gate.injected = gate.out[1];
        schedule(context, gate);
        syncKeysAndInjected(context, gate, gate.visible, gate.injected);
    }

    private void syncKeysAndInjected(ControllerHandler.InputDeviceContext context, Gate gate, int targetPhys, int targetInj) {
        int targetKeys = targetPhys & ~gate.hat;
        int diff = targetKeys ^ gate.deliveredKeys;
        boolean injectedChanged = context.comboInjected != targetInj;
        context.comboInjected = targetInj;
        if (diff != 0) {
            // Replay key ups before key downs so re-presses cleanly lift first.
            int ups = gate.deliveredKeys & ~targetKeys;
            int downs = targetKeys & ~gate.deliveredKeys;
            replayMask(context, gate, ups, false);
            replayMask(context, gate, downs, true);
        } else if (injectedChanged) {
            handler.sendControllerInputPacket(context);
        }
    }

    private void replayMask(ControllerHandler.InputDeviceContext context, Gate gate, int mask, boolean down) {
        while (mask != 0) {
            int bit = Integer.lowestOneBit(mask);
            mask &= ~bit;
            if (down) gate.deliveredKeys |= bit;
            else gate.deliveredKeys &= ~bit;
            KeyEvent event = down ? gate.downEvents.get(bit)
                    : gate.upEvents.get(bit) != null ? gate.upEvents.get(bit)
                    : gate.downEvents.get(bit) != null
                    ? KeyEvent.changeAction(gate.downEvents.get(bit), KeyEvent.ACTION_UP) : null;
            if (event == null) continue;
            context.comboReplaying = true;
            try {
                if (down) handler.buttons.handleButtonDown(event);
                else handler.buttons.handleButtonUp(event);
            } finally {
                context.comboReplaying = false;
            }
        }
    }

    // Direct USB driver reports (under context.usbSendLock).

    /**
     * Evaluates a USB report of {@code buttons}; writes visible physical buttons into {@code physicalOut}
     * and injected target wire flags into {@code injectedOut}. Returns the number of reports (1 to 3).
     */
    int report(ControllerHandler.UsbDeviceContext context, int buttons, int touches, int left, int right,
               int[] physicalOut, int[] injectedOut) {
        Gate gate = context.comboGate;
        if (gate == null) context.comboGate = gate = new Gate(context.quitButtons);
        synchronized (gate) {
            gate.touches = touches;
            if (buttons == gate.held && gate.idle()) {
                physicalOut[0] = buttons | touches;
                injectedOut[0] = 0;
                return 1;
            }
            boolean avail = available(context);
            int count = 0;
            if (avail && pulls(context, gate, left, right)) {
                run(gate, NightjarInputJni.PAD_SHORTCUT_PASS, gate.held);
                physicalOut[count] = gate.out[0] | touches;
                injectedOut[count] = gate.out[1];
                count++;
            }
            run(gate, avail ? NightjarInputJni.PAD_SHORTCUT_STEP : NightjarInputJni.PAD_SHORTCUT_OFF, buttons);
            gate.visible = gate.out[0];
            gate.injected = gate.out[1];
            if (gate.out[2] != 0) {
                physicalOut[count] = gate.out[3] | touches;
                injectedOut[count] = gate.out[4];
                count++;
            }
            physicalOut[count] = gate.visible | touches;
            injectedOut[count] = gate.injected;
            count++;
            schedule(context, gate);
            return count;
        }
    }

    /** Timer fired for a USB controller: updates {@code context.comboInjected} and returns physical buttons. */
    int tickReport(ControllerHandler.UsbDeviceContext context, Gate gate) {
        synchronized (gate) {
            run(gate, NightjarInputJni.PAD_SHORTCUT_TICK, gate.held);
            gate.visible = gate.out[0];
            gate.injected = gate.out[1];
            context.comboInjected = gate.injected;
            schedule(context, gate);
            return gate.visible | gate.touches;
        }
    }
}

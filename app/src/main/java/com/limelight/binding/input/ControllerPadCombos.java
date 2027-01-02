package com.limelight.binding.input;

import android.os.SystemClock;
import android.view.KeyEvent;

import com.limelight.nvstream.input.ControllerPacket;
import com.limelight.nvstream.jni.NightjarInputJni;

/**
 * User-defined controller button combinations during a stream (nightjar#471), for {@link ControllerHandler}.
 *
 * <p>Pure mask-based gate (no {@code KeyEvent} storage or replay): {@code nightjar_policy::controller::pad_combo::Gate}
 * runs one state machine per physical controller in canonical Moonlight button flags over the combined raw mask
 * (keys + hat directions + paddles, or USB report flags). Buttons not participating in any saved combination skip the
 * gate completely (only flushing pending chords when pressed). With no combinations saved, no controller gets a gate
 * and {@link #watches} is all that runs.
 */
final class ControllerPadCombos {
    private static final int HAT = ControllerPacket.UP_FLAG | ControllerPacket.DOWN_FLAG
            | ControllerPacket.LEFT_FLAG | ControllerPacket.RIGHT_FLAG;

    /** One physical controller's combination gate state. */
    static final class Gate {
        final int[] state = new int[15];
        final int[] out = new int[6];
        int held, visible, injected;
        /** Bits currently owned by this gate on {@code InputDeviceContext} (members + any diagonal partner). */
        int ownedMask;
        Runnable timer;
        /** USB report non-button flags (grip/stick touches). */
        int touches;

        Gate(int held) {
            this.held = visible = state[0] = held;
        }

        boolean idle() {
            return state[1] == 0 && state[2] == 0 && state[3] == 0 && state[4] == 0
                    && state[6] == 0 && state[7] == 0;
        }
    }

    private final ControllerHandler handler;
    private volatile int[] rules = PadCombos.EMPTY_RULES;
    private volatile int memberMask = 0;

    ControllerPadCombos(ControllerHandler handler) {
        this.handler = handler;
    }

    /** Reloads saved combinations from preferences; destroys all gates when the list is emptied. */
    void reload() {
        int[] loaded = PadCombos.loadRules(handler.activityContext);
        int mask = 0;
        for (int i = 0; i + 1 < loaded.length; i += 2) {
            mask |= loaded[i];
        }
        rules = loaded;
        memberMask = mask;
        if (loaded.length == 0) {
            clearAllGates();
        }
    }

    private void clearAllGates() {
        destroy(handler.defaultContext);
        if (handler.handheldContext != handler.defaultContext) destroy(handler.handheldContext);
        for (ControllerHandler.InputDeviceContext ctx : handler.inputDeviceContexts.valuesSnapshot()) {
            destroy(ctx);
        }
        for (ControllerHandler.UsbDeviceContext ctx : handler.usbDeviceContexts.values()) {
            destroy(ctx);
        }
    }

    boolean watches(ControllerHandler.GenericControllerContext context) {
        return rules.length > 0 || context.comboGate != null;
    }

    int memberMask() {
        return memberMask;
    }

    private Gate ensureGate(ControllerHandler.InputDeviceContext context, int prevHeld) {
        Gate gate = context.comboGate;
        if (gate == null) {
            gate = new Gate(prevHeld);
            context.comboGate = gate;
        }
        return gate;
    }

    private boolean available(ControllerHandler.GenericControllerContext context) {
        ControllerHandler.RadialWheelHost wheel = handler.radialWheelHost;
        ControllerHandler.PadShortcutHost shortcuts = handler.padShortcuts.host();
        return !handler.stopped && handler.inputEnabled && handler.padCapture == null
                && handler.prefConfig.sendControllers && !context.mouseEmulationActive
                && (wheel == null || !wheel.isOverlayVisible())
                && (shortcuts == null || shortcuts.takesPadShortcuts());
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

    /** Releases any active combination target or tap and hides held combo buttons until physically lifted. */
    void release(ControllerHandler.GenericControllerContext context) {
        context.comboButtons = 0;
        Gate gate = context.comboGate;
        if (gate == null) return;
        synchronized (gate) {
            cancelTimer(gate);
            run(gate, NightjarInputJni.PAD_SHORTCUT_OFF, gate.held);
            gate.visible = gate.out[0];
            gate.injected = 0;
            gate.ownedMask = 0;
        }
    }

    void destroy(ControllerHandler.GenericControllerContext context) {
        if (context == null) return;
        context.comboButtons = 0;
        Gate gate = context.comboGate;
        context.comboGate = null;
        if (gate != null) synchronized (gate) { cancelTimer(gate); }
    }

    void move(ControllerHandler.InputDeviceContext from, ControllerHandler.InputDeviceContext to) {
        Gate gate = from.comboGate;
        if (gate == null) return;
        from.comboGate = null;
        to.comboButtons = from.comboButtons;
        from.comboButtons = 0;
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
                    applyMask((ControllerHandler.InputDeviceContext) context, gate, NightjarInputJni.PAD_SHORTCUT_TICK);
                }
            }
        };
        gate.timer = timer;
        handler.mainThreadHandler.postDelayed(timer, delay);
    }

    // Android key and hat events (main thread, pure mask — no KeyEvent replay).

    /**
     * Handles a physical key press for {@code flag} (already added to {@code context.physicalKeys}).
     * Returns {@code true} when this key belongs to a combination (owned by {@code context.comboButtons});
     * buttons in no combination return {@code false} after flushing any pending chord.
     */
    boolean keyDown(ControllerHandler.InputDeviceContext context, KeyEvent event, int flag) {
        int members = memberMask;
        int prevHeld = (context.physicalKeys & ~flag) | context.physicalHat;
        int held = context.physicalKeys | context.physicalHat;
        if (flag == 0 || (flag & members) == 0) {
            if (event.getRepeatCount() == 0) passPendingOn(context);
            return false;
        }
        if (event.getRepeatCount() > 0) return true;
        Gate gate = ensureGate(context, prevHeld);
        gate.ownedMask |= flag;
        stepMask(context, gate, held);
        return true;
    }

    /**
     * Handles a physical key release for {@code flag} (already cleared from {@code context.physicalKeys}).
     * Returns {@code true} when this key was owned by {@code comboGate}.
     */
    boolean keyUp(ControllerHandler.InputDeviceContext context, int flag) {
        Gate gate = context.comboGate;
        if (gate == null || flag == 0 || (gate.ownedMask & flag) == 0) return false;
        int held = context.physicalKeys | context.physicalHat;
        stepMask(context, gate, held);
        if ((gate.held & flag) == 0 && (gate.visible & flag) == 0) {
            gate.ownedMask &= ~flag;
        }
        return true;
    }

    void passPendingOn(ControllerHandler.InputDeviceContext context) {
        Gate gate = context.comboGate;
        if (gate == null || gate.state[2] == 0) return;
        applyMask(context, gate, available(context) ? NightjarInputJni.PAD_SHORTCUT_PASS : NightjarInputJni.PAD_SHORTCUT_OFF);
    }

    void triggers(ControllerHandler.InputDeviceContext context, int left, int right) {
        Gate gate = context.comboGate;
        if (gate != null && pulls(context, gate, left, right)) passPendingOn(context);
    }

    /**
     * Handles hat D-pad motion (after {@code context.physicalHat} was updated from {@code hatX}/{@code hatY}).
     * Returns the hat flag bits owned by {@code padCombos} (which {@code handleAxisSet} must omit from {@code inputMap}).
     */
    int hat(ControllerHandler.InputDeviceContext context, int prevHat, int newHat) {
        int members = memberMask;
        int ownedHat = HAT & members;
        if (ownedHat == 0) {
            if (newHat != 0 && newHat != prevHat) passPendingOn(context);
            return 0;
        }
        int prevOwned = prevHat & ownedHat;
        int newOwned = newHat & ownedHat;
        if (newOwned == prevOwned) {
            if (newHat != 0 && newHat != prevHat) passPendingOn(context);
            return ownedHat;
        }
        int prevHeld = context.physicalKeys | prevHat;
        int held = context.physicalKeys | newHat;
        Gate gate = ensureGate(context, prevHeld);
        gate.ownedMask |= ownedHat;
        stepMask(context, gate, held);
        return ownedHat;
    }

    private void stepMask(ControllerHandler.InputDeviceContext context, Gate gate, int held) {
        run(gate, available(context) ? NightjarInputJni.PAD_SHORTCUT_STEP : NightjarInputJni.PAD_SHORTCUT_OFF, held);
        boolean hasBefore = gate.out[2] != 0;
        int beforePhys = gate.out[3];
        int beforeInj = gate.out[4];
        gate.visible = gate.out[0];
        gate.injected = gate.out[1];
        schedule(context, gate);
        if (hasBefore) {
            syncOutput(context, gate, beforePhys, beforeInj);
        }
        syncOutput(context, gate, gate.visible, gate.injected);
    }

    private void applyMask(ControllerHandler.InputDeviceContext context, Gate gate, int op) {
        run(gate, op, gate.held);
        gate.visible = gate.out[0];
        gate.injected = gate.out[1];
        schedule(context, gate);
        syncOutput(context, gate, gate.visible, gate.injected);
    }

    private void syncOutput(ControllerHandler.InputDeviceContext context, Gate gate, int targetPhys, int targetInj) {
        int ownedVisible = targetPhys & (memberMask | gate.ownedMask);
        int mapped = context.buttonMap.mapButtonFlags(ownedVisible, handler.prefConfig.flipFaceButtons);
        int nextButtons = mapped | targetInj;
        if (context.comboButtons != nextButtons) {
            context.comboButtons = nextButtons;
            handler.sendControllerInputPacket(context);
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

    /** Timer fired for a USB controller: updates {@code context.comboButtons} and returns physical buttons. */
    int tickReport(ControllerHandler.UsbDeviceContext context, Gate gate) {
        synchronized (gate) {
            run(gate, NightjarInputJni.PAD_SHORTCUT_TICK, gate.held);
            gate.visible = gate.out[0];
            gate.injected = gate.out[1];
            context.comboButtons = gate.injected;
            schedule(context, gate);
            return gate.visible | gate.touches;
        }
    }
}

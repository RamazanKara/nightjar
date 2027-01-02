package com.limelight.binding.input;

import android.os.SystemClock;
import android.view.KeyEvent;

import com.limelight.nvstream.input.ControllerPacket;
import com.limelight.nvstream.jni.NightjarInputJni;

/**
 * The controller combos that send a saved keyboard shortcut during a stream (nightjar#381), for {@link ControllerHandler}.
 *
 * <p>nightjar-policy's {@code pad_shortcut::Gate} decides, one per physical controller, what the PC may see. A press it
 * holds back never enters the controller's {@code inputMap}: Android's key events are kept and replayed, a USB driver's
 * report is replaced. So a report another axis or another controller of the same slot sends in between cannot carry it.
 * With no combo assigned no controller ever gets a gate, and {@link #watches} is all that runs.
 */
final class ControllerPadShortcuts {
    private static final int SELECT = ControllerPacket.BACK_FLAG;
    private static final int HAT = ControllerPacket.UP_FLAG | ControllerPacket.DOWN_FLAG
            | ControllerPacket.LEFT_FLAG | ControllerPacket.RIGHT_FLAG;
    /** What {@code Gate::pack} calls a Select that waits, and one let go that the PC still sees held. */
    private static final int WAITING = 1, TAP = 2;

    /** One controller's gate, and for Android's key events what is needed to replay Select. */
    static final class Gate {
        final int[] state = new int[5];
        final int[] out = new int[5];
        int held, visible;
        /** The hat's directions within {@link #held}. */
        int hat;
        /** Whether Select's press was handled last, or its release. */
        boolean selectDown;
        KeyEvent down, up;
        Runnable timer;
        /** A USB report's grip and touch flags, which are no buttons. */
        int touches;

        Gate(int held) {
            // What the controller held before is the PC's already.
            this.held = visible = state[0] = held;
            selectDown = (held & SELECT) != 0;
        }

        /** Nothing waits, is tapped or is hidden. */
        boolean idle() {
            return state[1] == 0 && state[2] == 0;
        }
    }

    private final ControllerHandler handler;
    private volatile PadShortcuts.Table table = PadShortcuts.Table.EMPTY;
    private volatile ControllerHandler.PadShortcutHost host;

    ControllerPadShortcuts(ControllerHandler handler) {
        this.handler = handler;
    }

    void setHost(ControllerHandler.PadShortcutHost host) {
        this.host = host;
        reload();
    }

    ControllerHandler.PadShortcutHost host() {
        return host;
    }

    /** Reads the combos again: the player may have changed them, or their shortcuts, in the stream menu. */
    void reload() {
        table = host == null ? PadShortcuts.Table.EMPTY : PadShortcuts.load(handler.activityContext);
    }

    boolean watches(ControllerHandler.GenericControllerContext context) {
        return table.assigned != 0 || context.shortcutGate != null;
    }

    private Gate keyGate(ControllerHandler.InputDeviceContext context, int pressed) {
        Gate gate = context.shortcutGate;
        if (gate == null) {
            // The hat is no key: what it holds is in the state the PC has.
            int hat = context.hatXAxisUsed || context.hatYAxisUsed ? context.inputMap & HAT : 0;
            gate = new Gate((context.quitButtons & ~pressed) | hat);
            gate.hat = hat;
            context.shortcutGate = gate;
        }
        return gate;
    }

    /** Whether the buttons are the game's now, and not the menu's, a keyboard's, the wheel's or the mouse's. */
    private boolean available(ControllerHandler.GenericControllerContext context) {
        ControllerHandler.PadShortcutHost host = this.host;
        ControllerHandler.RadialWheelHost wheel = handler.radialWheelHost;
        return host != null && !handler.stopped && handler.inputEnabled && handler.padCapture == null
                && handler.prefConfig.sendControllers && !context.mouseEmulationActive
                && (wheel == null || !wheel.isOverlayVisible()) && host.takesPadShortcuts();
    }

    /** Whether the PC sees a Select held that was let go: no combo of the app's may count it. */
    boolean tapping(ControllerHandler.GenericControllerContext context) {
        Gate gate = context.shortcutGate;
        return gate != null && gate.state[2] == TAP;
    }

    /** Whether a trigger is pulled while Select waits; {@code left} and {@code right} are 0 to 255, as the PC gets them. */
    private static boolean pulls(ControllerHandler.GenericControllerContext context, Gate gate, int left, int right) {
        return gate.state[2] == WAITING
                && (NightjarInputJni.padShortcutTrigger(context.leftTrigger & 0xff, left)
                || NightjarInputJni.padShortcutTrigger(context.rightTrigger & 0xff, right));
    }

    private void run(Gate gate, int op, int held) {
        NightjarInputJni.padShortcutGate(gate.state, op, held, table.assigned, SystemClock.uptimeMillis(), gate.out);
        gate.held = held;
    }

    private void fired(int combo) {
        KeyboardShortcuts.Shortcut keys = combo < 0 ? null : table.shortcuts[combo];
        ControllerHandler.PadShortcutHost host = this.host;
        if (keys == null || host == null) return;
        if (android.os.Looper.myLooper() == android.os.Looper.getMainLooper()) host.sendPadShortcut(keys);
        else handler.mainThreadHandler.post(() -> host.sendPadShortcut(keys));
    }

    /**
     * Forgets a Select still waiting and hides what is held back until it is let go, as the controller's input is
     * released. The caller tells the PC that nothing is held.
     */
    void release(ControllerHandler.GenericControllerContext context) {
        context.shortcutHidden = 0;
        Gate gate = context.shortcutGate;
        if (gate == null) return;
        synchronized (gate) {
            cancelTimer(gate);
            run(gate, NightjarInputJni.PAD_SHORTCUT_OFF, gate.held);
            if (context instanceof ControllerHandler.InputDeviceContext) {
                // Another window may get the releases, so only what must stay hidden is still counted as held.
                run(gate, NightjarInputJni.PAD_SHORTCUT_OFF, gate.state[1]);
                gate.hat &= gate.held;
                gate.selectDown = false;
            }
            gate.visible = gate.out[0];
        }
    }

    void destroy(ControllerHandler.GenericControllerContext context) {
        context.shortcutHidden = 0;
        Gate gate = context.shortcutGate;
        context.shortcutGate = null;
        if (gate != null) synchronized (gate) { cancelTimer(gate); }
    }

    /** Android described the same controller anew: its held buttons go on in the new context. */
    void move(ControllerHandler.InputDeviceContext from, ControllerHandler.InputDeviceContext to) {
        Gate gate = from.shortcutGate;
        if (gate == null) return;
        from.shortcutGate = null;
        cancelTimer(gate);
        to.shortcutGate = gate;
        schedule(to, gate);
    }

    private void cancelTimer(Gate gate) {
        if (gate.timer != null) handler.mainThreadHandler.removeCallbacks(gate.timer);
        gate.timer = null;
    }

    private void schedule(ControllerHandler.GenericControllerContext context, Gate gate) {
        cancelTimer(gate);
        int delay = gate.out[4];
        if (delay < 0) return;
        Runnable timer = new Runnable() {
            @Override public void run() {
                synchronized (gate) {
                    if (gate.timer != this) return;
                    gate.timer = null;
                }
                if (context.shortcutGate != gate || handler.stopped) return;
                if (context instanceof ControllerHandler.UsbDeviceContext) {
                    handler.usb.resendWithShortcuts((ControllerHandler.UsbDeviceContext) context);
                } else if (handler.padCombos.watches(context)) {
                    handler.padCombos.syncAfterShortcutTick((ControllerHandler.InputDeviceContext) context, gate);
                } else {
                    applyKeys((ControllerHandler.InputDeviceContext) context, gate, NightjarInputJni.PAD_SHORTCUT_TICK);
                }
            }
        };
        gate.timer = timer;
        handler.mainThreadHandler.postDelayed(timer, delay);
    }

    // Android's key and motion events, all on the main thread.

    /**
     * Pure-mask entry point used when {@link ControllerPadCombos} is active on an {@code InputDeviceContext}
     * so shortcuts always evaluate on the post-combo mask (identical order to desktop and Android USB).
     * Returns the visible physical mask after shortcut withholding/taps.
     */
    int stepFromCombos(ControllerHandler.InputDeviceContext context, int postComboMask) {
        Gate gate = context.shortcutGate;
        if (gate == null) {
            gate = new Gate(0);
            context.shortcutGate = gate;
        }
        run(gate, available(context) ? NightjarInputJni.PAD_SHORTCUT_STEP : NightjarInputJni.PAD_SHORTCUT_OFF, postComboMask);
        int combo = gate.out[3];
        gate.visible = gate.out[0];
        schedule(context, gate);
        fired(combo);
        return gate.visible;
    }

    /** Timer tick entry point for the mask-driven post-combo shortcut path. */
    int tickFromCombos(ControllerHandler.InputDeviceContext context, Gate gate) {
        run(gate, NightjarInputJni.PAD_SHORTCUT_TICK, gate.held);
        gate.visible = gate.out[0];
        schedule(context, gate);
        return gate.visible;
    }

    /** Pass-on entry point (trigger pull / unmapped press) for the mask-driven post-combo shortcut path. */
    int passFromCombos(ControllerHandler.InputDeviceContext context) {
        Gate gate = context.shortcutGate;
        if (gate == null || gate.state[2] != WAITING) return gate == null ? 0 : gate.visible;
        run(gate, available(context) ? NightjarInputJni.PAD_SHORTCUT_PASS : NightjarInputJni.PAD_SHORTCUT_OFF, gate.held);
        gate.visible = gate.out[0];
        schedule(context, gate);
        return gate.visible;
    }

    /** A press of {@code button} (its flag by its place on the controller, 0 for one without); true when it goes no further. */
    boolean keyDown(ControllerHandler.InputDeviceContext context, KeyEvent event, int button) {
        if (button == 0) {
            if (event.getRepeatCount() == 0) passSelectOn(context);
            return false;
        }
        Gate gate = keyGate(context, button);
        if (event.getRepeatCount() > 0) return (gate.held & button) != 0 && (gate.visible & button) == 0;
        // Its release went to another window: this is a new press.
        if ((gate.held & button) != 0) changeKeys(context, gate, gate.held & ~button);
        if (button == SELECT) {
            if (!gate.selectDown) gate.up = null;
            gate.down = new KeyEvent(event);
        }
        changeKeys(context, gate, gate.held | button);
        // Select itself is replayed as soon as the PC may see it, at once when it does not wait.
        return button == SELECT || (gate.visible & button) == 0;
    }

    /** A button without a place in the combos is pressed: a waiting Select goes to the PC before it. */
    private void passSelectOn(ControllerHandler.InputDeviceContext context) {
        Gate gate = context.shortcutGate;
        if (gate == null || gate.state[2] != WAITING) return;
        applyKeys(context, gate, available(context) ? NightjarInputJni.PAD_SHORTCUT_PASS : NightjarInputJni.PAD_SHORTCUT_OFF);
    }

    /** The triggers a motion event brings, before the controller's state takes them over. */
    void triggers(ControllerHandler.InputDeviceContext context, int left, int right) {
        Gate gate = context.shortcutGate;
        if (gate != null && pulls(context, gate, left, right)) passSelectOn(context);
    }

    /** A release of {@code button}; true when it goes no further. */
    boolean keyUp(ControllerHandler.InputDeviceContext context, KeyEvent event, int button) {
        Gate gate = context.shortcutGate;
        if (gate == null || button == 0 || (gate.held & button) == 0) return false;
        boolean passed = (gate.visible & button) != 0;
        if (button == SELECT) gate.up = new KeyEvent(event);
        changeKeys(context, gate, gate.held & ~button);
        return button == SELECT || !passed;
    }

    /** The hat's directions now; returns those the PC must not see. */
    int hat(ControllerHandler.InputDeviceContext context, float hatX, float hatY) {
        int hat = (hatX < -0.5f ? ControllerPacket.LEFT_FLAG : hatX > 0.5f ? ControllerPacket.RIGHT_FLAG : 0)
                | (hatY < -0.5f ? ControllerPacket.UP_FLAG : hatY > 0.5f ? ControllerPacket.DOWN_FLAG : 0);
        Gate gate = context.shortcutGate;
        if (gate == null) {
            // A stick's report does not need a gate; the first press does.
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
        int before = gate.out[1] != 0 ? gate.out[2] : gate.out[0];
        int combo = gate.out[3];
        gate.visible = gate.out[0];
        schedule(context, gate);
        replaySelect(context, gate, (before & SELECT) != 0);
        replaySelect(context, gate, (gate.visible & SELECT) != 0);
        fired(combo);
    }

    /** Something other than the held buttons changed. */
    private void applyKeys(ControllerHandler.InputDeviceContext context, Gate gate, int op) {
        run(gate, op, gate.held);
        gate.visible = gate.out[0];
        schedule(context, gate);
        replaySelect(context, gate, (gate.visible & SELECT) != 0);
    }

    /** Runs Select's own event, so its mapping and every other rule for the button apply as if it came now. */
    private void replaySelect(ControllerHandler.InputDeviceContext context, Gate gate, boolean down) {
        if (gate.selectDown == down) return;
        gate.selectDown = down;
        KeyEvent event = down ? gate.down
                : gate.up != null ? gate.up
                : gate.down != null ? KeyEvent.changeAction(gate.down, KeyEvent.ACTION_UP) : null;
        if (event == null) return;
        context.shortcutReplaying = true;
        try {
            if (down) handler.buttons.handleButtonDown(event);
            else handler.buttons.handleButtonUp(event);
        } finally {
            context.shortcutReplaying = false;
        }
    }

    // A USB driver's reports, under the controller's usbSendLock.

    /**
     * What a USB report of {@code buttons} becomes: the reports to send in {@code reports}, the last one with the
     * report's own triggers and any before it still with the old ones. Returns how many there are.
     */
    int report(ControllerHandler.UsbDeviceContext context, int buttons, int touches, int left, int right, int[] reports) {
        Gate gate = context.shortcutGate;
        if (gate == null) context.shortcutGate = gate = new Gate(context.quitButtons);
        synchronized (gate) {
            gate.touches = touches;
            // Sticks move far more often than buttons: the gate only hears of a change, or while it holds something.
            if (buttons == gate.held && gate.idle()) {
                reports[0] = buttons | touches;
                return 1;
            }
            boolean available = available(context);
            int count = 0;
            if (available && pulls(context, gate, left, right)) {
                run(gate, NightjarInputJni.PAD_SHORTCUT_PASS, gate.held);
                reports[count++] = gate.out[0] | touches;
            }
            run(gate, available ? NightjarInputJni.PAD_SHORTCUT_STEP : NightjarInputJni.PAD_SHORTCUT_OFF, buttons);
            gate.visible = gate.out[0];
            if (gate.out[1] != 0) reports[count++] = gate.out[2] | touches;
            reports[count++] = gate.visible | touches;
            schedule(context, gate);
            fired(gate.out[3]);
            return count;
        }
    }

    /** The timer of a USB controller ran: the buttons to report now. */
    int tickReport(ControllerHandler.UsbDeviceContext context, Gate gate) {
        synchronized (gate) {
            run(gate, NightjarInputJni.PAD_SHORTCUT_TICK, gate.held);
            gate.visible = gate.out[0];
            schedule(context, gate);
            return gate.visible | gate.touches;
        }
    }
}

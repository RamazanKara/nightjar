package com.limelight.binding.input;

import android.os.Handler;
import android.os.HandlerThread;
import android.os.Process;

import com.limelight.LimeLog;

import java.util.LinkedHashMap;
import java.util.Map;

/**
 * What the PC tells the controllers to do: rumble, trigger rumble, trigger effects and the light. A vibrator
 * call, a Shield pad's rumble or a USB pad's write takes as long as the device likes, and on the thread that
 * receives the PC's messages everything after it waited too. They have a thread of their own instead of
 * {@link ControllerHandler}'s background thread, whose battery reads can block for seconds (nightjar#73) and
 * would hold a motor's stop back.
 *
 * <p>Each controller has one place per kind of output. A value that comes while an older one still waits takes
 * its place, so a stop is never behind the rumble it ends and a slow motor collects no backlog.
 */
final class ControllerHostOutputs {
    static final String NAME = "Controller outputs";
    /** The sides a trigger effect is for, as the PC flags them. */
    private static final int RIGHT_TRIGGER = 0x04, LEFT_TRIGGER = 0x08;

    /** Takes the values, on the outputs thread. */
    interface Sink {
        /** Stops every controller's motors, whatever drives them. */
        void stopAllRumble();
        void rumble(short controllerNumber, short low, short high);
        void rumbleTriggers(short controllerNumber, short left, short right);
        void adaptiveTriggers(short controllerNumber, byte eventFlags, byte typeLeft, byte typeRight,
                              byte[] left, byte[] right);
        void led(short controllerNumber, byte r, byte g, byte b);
    }

    /** The newest values of one controller that the outputs thread has not taken yet. */
    private static final class Waiting {
        boolean motors, triggers, light;
        short low, high, leftTrigger, rightTrigger;
        byte effectFlags, typeLeft, typeRight;
        byte[] effectLeft, effectRight;
        byte r, g, b;
    }

    private final Sink sink;
    private HandlerThread thread;
    private Handler handler;
    // The values the posted drain will take; null while none is posted.
    private Map<Short, Waiting> waiting;
    private boolean quit;
    private boolean held;
    // A slow device can still be writing a batch when Home is pressed, even through a quick return.
    private volatile long holdGeneration;

    ControllerHostOutputs(Sink sink) {
        this.sink = sink;
    }

    synchronized void hold(boolean held) {
        if (this.held == held) return;
        this.held = held;
        if (held) {
            holdGeneration++;
            stopAllRumble();
        }
    }

    synchronized void haptic(Runnable event) {
        if (held) return;
        long before = holdGeneration;
        post(() -> {
            if (before == holdGeneration) event.run();
        });
    }

    synchronized void rumble(short controllerNumber, short low, short high) {
        if (held) return;
        Waiting values = of(controllerNumber);
        values.motors = true;
        values.low = low;
        values.high = high;
    }

    synchronized void rumbleTriggers(short controllerNumber, short left, short right) {
        if (held) return;
        Waiting values = of(controllerNumber);
        values.triggers = true;
        values.leftTrigger = left;
        values.rightTrigger = right;
    }

    /** An effect for one trigger leaves the other's waiting one in place. */
    synchronized void adaptiveTriggers(short controllerNumber, byte eventFlags, byte typeLeft, byte typeRight,
                                       byte[] left, byte[] right) {
        if (held) return;
        Waiting values = of(controllerNumber);
        if ((eventFlags & LEFT_TRIGGER) != 0) {
            values.typeLeft = typeLeft;
            values.effectLeft = left;
        }
        if ((eventFlags & RIGHT_TRIGGER) != 0) {
            values.typeRight = typeRight;
            values.effectRight = right;
        }
        values.effectFlags |= eventFlags;
    }

    synchronized void led(short controllerNumber, byte r, byte g, byte b) {
        Waiting values = of(controllerNumber);
        values.light = true;
        values.r = r;
        values.g = g;
        values.b = b;
    }

    /** Stops every motor. A rumble that came before does not play after it, one that comes after does. */
    synchronized void stopAllRumble() {
        if (waiting != null) {
            for (Waiting values : waiting.values()) values.motors = values.triggers = false;
            // What comes from here on waits for a drain of its own, behind the stop.
            waiting = null;
        }
        post(sink::stopAllRumble);
    }

    /** Runs an output that is an event, not a value, on the same thread, in the order they come. */
    synchronized void post(Runnable event) {
        if (start()) handler.post(() -> run(event));
    }

    /** Runs {@code event} on the outputs thread after the delay, never creating it when the stream ended. */
    synchronized void postDelayed(Runnable event, long delayMs) {
        if (start()) handler.postDelayed(() -> run(event), Math.max(0L, delayMs));
    }

    /** Ends the thread; what still waits is dropped. */
    synchronized void quit() {
        quit = true;
        waiting = null;
        if (thread != null) {
            thread.quit();
            thread = null;
            handler = null;
        }
    }

    private Waiting of(short controllerNumber) {
        if (waiting == null) {
            Map<Short, Waiting> next = new LinkedHashMap<>();
            waiting = next;
            // It takes them once the caller has written them and left the lock.
            long before = holdGeneration;
            if (start()) handler.post(() -> drain(next, before));
        }
        Waiting values = waiting.get(controllerNumber);
        if (values == null) {
            values = new Waiting();
            waiting.put(controllerNumber, values);
        }
        return values;
    }

    /** Starts the thread with the first output: many streams never have one. False once the stream ended. */
    private boolean start() {
        if (quit) return false;
        if (thread == null) {
            // As urgent as the thread that receives the PC's messages, where these calls ran before.
            thread = new HandlerThread(NAME, Process.THREAD_PRIORITY_DISPLAY);
            thread.start();
            handler = new Handler(thread.getLooper());
        }
        return true;
    }

    private void drain(Map<Short, Waiting> taken, long before) {
        synchronized (this) {
            if (waiting == taken) waiting = null;
        }
        for (Map.Entry<Short, Waiting> entry : taken.entrySet()) {
            short controllerNumber = entry.getKey();
            Waiting values = entry.getValue();
            if (values.motors && before == holdGeneration) run(() -> sink.rumble(controllerNumber, values.low, values.high));
            if (values.triggers && before == holdGeneration) {
                run(() -> sink.rumbleTriggers(controllerNumber, values.leftTrigger, values.rightTrigger));
            }
        }
        // After every motor: these wait for the handler's lock, which others hold across slow calls.
        for (Map.Entry<Short, Waiting> entry : taken.entrySet()) {
            short controllerNumber = entry.getKey();
            Waiting values = entry.getValue();
            if (values.effectFlags != 0 && before == holdGeneration) {
                run(() -> sink.adaptiveTriggers(controllerNumber, values.effectFlags, values.typeLeft,
                        values.typeRight, values.effectLeft, values.effectRight));
            }
            if (values.light) run(() -> sink.led(controllerNumber, values.r, values.g, values.b));
        }
    }

    /** A system service that refuses a call must not end the app, as it did not on the receive thread. */
    private static void run(Runnable output) {
        try {
            output.run();
        } catch (RuntimeException e) {
            LimeLog.warning("Controller output failed: " + e);
        }
    }
}

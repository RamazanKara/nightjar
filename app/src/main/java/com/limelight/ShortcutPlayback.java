/** One stream's shortcut timer. The handler is idle between shortcuts. */
package com.limelight;

import android.os.Handler;

import com.limelight.binding.input.TimedMacro;

final class ShortcutPlayback implements Runnable {
    interface Output {
        boolean ready();
        int[] press(int[] keys);
        void release(int[] sent);
    }

    private final Handler handler;
    private final Output output;
    private TimedMacro macro;
    private int[] held;
    private int edge;

    ShortcutPlayback(Handler handler, Output output) {
        this.handler = handler;
        this.output = output;
    }

    boolean start(int[] keys, TimedMacro steps) {
        cancel();
        if (!output.ready()) return false;
        macro = steps;
        edge = 1;
        held = output.press(keys);
        schedule();
        return true;
    }

    private void schedule() {
        // Measure from the edge just sent. A stalled main thread must never collapse a hold.
        long delay = macro == null ? GameKeyboardInput.SHORTCUT_HOLD_MS
                : macro.deadline(edge) - macro.deadline(edge - 1);
        if (!handler.postDelayed(this, delay)) cancel();
    }

    @Override public void run() {
        if (held != null) {
            output.release(held);
            held = null;
        } else if (macro != null && output.ready()) {
            held = output.press(macro.keys(edge / 2));
        } else {
            cancel();
            return;
        }
        if (macro != null && ++edge < 2 * macro.size()) schedule();
        else macro = null;
    }

    boolean pending() { return held != null || macro != null; }

    boolean active() { return macro != null; }

    void cancel() {
        handler.removeCallbacks(this);
        macro = null;
        if (held != null) output.release(held);
        held = null;
    }
}

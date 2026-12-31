package com.limelight.binding.input;

import android.util.SparseArray;
import android.view.MotionEvent;

/** Tells a player's hand on a controller's sticks and triggers from what they report at rest. */
public final class ControllerActivity {
    /** More than the noise and the drift of a worn stick, less than anybody plays with. */
    static final float MOVED = 0.25f;
    private static final int[] AXES = {
            MotionEvent.AXIS_X, MotionEvent.AXIS_Y, MotionEvent.AXIS_Z, MotionEvent.AXIS_RX, MotionEvent.AXIS_RY,
            MotionEvent.AXIS_RZ, MotionEvent.AXIS_LTRIGGER, MotionEvent.AXIS_RTRIGGER, MotionEvent.AXIS_BRAKE,
            MotionEvent.AXIS_GAS, MotionEvent.AXIS_HAT_X, MotionEvent.AXIS_HAT_Y,
    };
    private final SparseArray<float[]> last = new SparseArray<>();

    /**
     * Whether an axis moved clearly since the last time one did. Compared with the last values rather than with 0: some
     * triggers rest at -1. The first report of a controller only tells where it rests.
     */
    public boolean moved(MotionEvent event) {
        float[] before = last.get(event.getDeviceId());
        boolean first = before == null;
        if (first) last.put(event.getDeviceId(), before = new float[AXES.length]);
        boolean moved = false;
        for (int i = 0; i < AXES.length && !moved; i++) {
            moved = Math.abs(event.getAxisValue(AXES[i]) - before[i]) > MOVED;
        }
        if (!first && !moved) return false;
        for (int i = 0; i < AXES.length; i++) before[i] = event.getAxisValue(AXES[i]);
        return moved;
    }

    /** The same for a controller Nightjar reads itself, whose axes rest at 0 and which Android does not see at all. */
    static boolean played(int buttons, float leftX, float leftY, float rightX, float rightY, float leftTrigger,
            float rightTrigger) {
        return buttons != 0 || beyond(leftX) || beyond(leftY) || beyond(rightX) || beyond(rightY)
                || beyond(leftTrigger) || beyond(rightTrigger);
    }

    private static boolean beyond(float axis) {
        return Math.abs(axis) > MOVED;
    }
}

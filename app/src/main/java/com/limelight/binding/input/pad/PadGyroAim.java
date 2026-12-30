/** Converts display-relative angular velocity into an independent Look input on the UI thread. */
package com.limelight.binding.input.pad;

import com.limelight.binding.input.MouseDeltaAccumulator;
import com.limelight.binding.input.TouchGyroSensor;

final class PadGyroAim implements TouchGyroSensor.Output {
    private final PadTouchZoneHandler.PointerOut mouse;
    private final PadTouchZoneHandler.StickSink stick;
    private final MouseDeltaAccumulator x = new MouseDeltaAccumulator();
    private final MouseDeltaAccumulator y = new MouseDeltaAccumulator();
    private final float gain;
    private final PadGyroCurve curve;
    private final boolean invert;
    private long previous;
    private boolean deflected;

    PadGyroAim(PadTouchZone zone, PadTouchZoneHandler.PointerOut mouse, PadTouchZoneHandler.StickSink stick) {
        this.mouse = mouse;
        this.stick = zone.kind == PadTouchZone.Kind.LOOK_STICK ? stick : null;
        gain = zone.gyro.sensitivity / 100f;
        curve = zone.gyro.curve;
        invert = zone.invertY;
    }

    @Override public void reset() {
        previous = 0;
        x.reset();
        y.reset();
        if (deflected) {
            deflected = false;
            stick.onStick(true, 0, 0);
        }
    }

    @Override public void sample(long time, int rotation, float rx, float ry) {
        // Device axes are fixed to natural orientation. Positive screen yaw points left,
        // positive pitch points up. Mouse Y increases down, controller Y increases up.
        float right, up;
        switch (rotation) {
            case 0: right = -ry; up = rx; break;
            case 1: right = -rx; up = -ry; break;
            case 2: right = ry; up = -rx; break;
            case 3: right = rx; up = ry; break;
            default: reset(); return;
        }
        if (invert) up = -up;
        float speed = (float) Math.hypot(right, up);
        if (!Float.isFinite(speed) || speed > 100 || time <= previous) {
            reset();
            return;
        }
        long dt = time - previous;
        if (previous == 0 || dt >= TouchGyroSensor.STALE_NS) {
            reset();
            previous = time;
            return;
        }
        previous = time;
        // Suppress near-rest noise. The curve depends on rad/s, never the sample rate.
        float scale = speed < 0.01f ? 0 : gain * curve.gain(speed);
        if (stick != null) {
            // At 100% a turn of two radians/second reaches the rim.
            float factor = scale * 0.5f / Math.max(1, speed * scale * 0.5f);
            if (factor != 0 || deflected) stick.onStick(true, right * factor, up * factor);
            deflected = factor != 0;
        } else {
            // At 100% a radian turns by 1000 relative counts in a new layout.
            float pixels = scale * 1000 * (dt * 1e-9f);
            int dx = x.scale(right, pixels * mouse.gain(true));
            int dy = y.scale(-up, pixels * mouse.gain(false));
            if ((dx | dy) != 0) mouse.move(dx, dy);
        }
    }
}

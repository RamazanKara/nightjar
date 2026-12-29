package com.limelight.binding.input.pad;

import com.limelight.binding.input.MouseDeltaAccumulator;
import com.limelight.binding.input.touch.PointerAcceleration;

/**
 * A finger on the on-screen controller's touchpad, as mouse movement. The gain and the speed behind it come from
 * {@link PointerAcceleration}: the last three moves smooth the speed by their event times, so one jittery report
 * neither spikes nor stalls the pointer; slow movements stay precise and a fast flick crosses more of the screen, and
 * a gesture starts at the slow end. The leftover fraction of a pixel is kept for the next report
 * ({@link MouseDeltaAccumulator}). The touchpad's camera mode is a {@link PadCameraStick}.
 *
 * <p>Plain Java, no Android types, so the mapping is tested without a device.
 */
public final class PadPointerMotion {
    // A fresh pair starts each touch, so no fraction of the last gesture's pixel is carried into the next.
    private final MouseDeltaAccumulator deltaX = new MouseDeltaAccumulator(), deltaY = new MouseDeltaAccumulator();
    private final PointerAcceleration acceleration;

    public PadPointerMotion() {
        this(PointerAcceleration.forCurve(PointerAcceleration.MEDIUM));
    }

    public PadPointerMotion(PointerAcceleration acceleration) {
        this.acceleration = acceleration;
    }

    /**
     * Adds a finger move of ({@code dx}, {@code dy}) pixels at {@code eventTimeNs} and writes the pointer's pixel
     * movement into {@code out[0]} and {@code out[1]}. The fraction of a pixel that does not fit is carried.
     *
     * @param density the display's density, so speed is measured in dp as the acceleration curve expects
     */
    public void move(float dx, float dy, long eventTimeNs, float density, int[] out) {
        float gain = acceleration.gain(dx, dy, eventTimeNs, density);
        out[0] = deltaX.scale(dx, gain);
        out[1] = deltaY.scale(dy, gain);
    }

    /** The smoothed finger speed in dp per second after the last {@link #move}. */
    public float speed() {
        return acceleration.speed();
    }

    /** Forgets every sample, as a new touch does. */
    public void reset() {
        acceleration.reset();
        deltaX.reset();
        deltaY.reset();
    }
}

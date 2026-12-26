package com.limelight.binding.input;

import com.limelight.nvstream.input.ControllerPacket;

/**
 * The on-screen stick's geometry and mapping. The spec is the shared crate (nightjar-policy's
 * {@code stick} module); this is its Java port, the same float operations in the same order, and
 * PolicyTraceTest replays the crate's traces in protocol/policy/tests/traces/stick against it, so
 * both stay bit-equal. Plain Java on purpose: the input and draw paths make no JNI calls.
 *
 * <p>Sizes are pixels of a square control; deflections run from -1 to 1 with up positive. The pair
 * forms write x into {@code out[0]} and y into {@code out[1]} and allocate nothing.
 */
public final class StickMath {
    private StickMath() {}

    private static final float KNOB = .2f, TRAVEL = .3f;

    /** How far the finger moves from the stick's centre for full deflection. */
    public static float travel(float size) {
        return size * TRAVEL;
    }

    public static float knobRadius(float size) {
        return size * KNOB;
    }

    /** The base's radius: half the side, less the rim's stroke. */
    public static float baseRadius(float size, float stroke) {
        return size / 2 - stroke;
    }

    /**
     * How far past each edge of the control the knob and its shadow ({@code shadow} past the knob's
     * edge) can reach: the knob's centre travels to the base's rim, so half the knob leaves the base.
     */
    public static float overhang(float size, float stroke, float shadow) {
        return Math.max(0, baseRadius(size, stroke) + knobRadius(size) + shadow - size / 2);
    }

    /**
     * The deflection for a finger {@code dx} right and {@code dy} up of the centre, full at
     * {@code radius}; 0 inside {@code deadzone} (a share of the radius), rescaled past it, and held
     * at full past the radius.
     */
    public static void deflection(float dx, float dy, float radius, float deadzone, float[] out) {
        radius = Math.max(1, radius);
        dx = dx / radius;
        dy = dy / radius;
        float length = (float) Math.sqrt(dx * dx + dy * dy);
        if (length <= deadzone || length == 0) {
            out[0] = 0;
            out[1] = 0;
            return;
        }
        float scaled = (Math.min(length, 1) - deadzone) / (1 - deadzone);
        out[0] = dx / length * scaled;
        out[1] = dy / length * scaled;
    }

    /**
     * The knob's drawn centre in screen pixels: from the origin (the base's centre, or where a
     * floating stick's thumb landed) by the deflection times the base's radius {@code base}, never
     * past the rim around the centre. At full deflection of a centred stick it sits on the rim.
     */
    public static void knob(float centerX, float centerY, float originX, float originY, float x, float y,
                            float base, float[] out) {
        float kx = originX + x * base, ky = originY - y * base;
        float ox = kx - centerX, oy = ky - centerY;
        float off = (float) Math.sqrt(ox * ox + oy * oy);
        if (off > base && off > 0) {
            out[0] = centerX + ox / off * base;
            out[1] = centerY + oy / off * base;
        } else {
            out[0] = kx;
            out[1] = ky;
        }
    }

    // Single values, as the crate's traces call them (deflection_x and so on); not for the hot paths.

    public static float deflectionX(float dx, float dy, float radius, float deadzone) {
        float[] out = new float[2];
        deflection(dx, dy, radius, deadzone, out);
        return out[0];
    }

    public static float deflectionY(float dx, float dy, float radius, float deadzone) {
        float[] out = new float[2];
        deflection(dx, dy, radius, deadzone, out);
        return out[1];
    }

    public static float knobX(float centerX, float centerY, float originX, float originY, float x, float y, float base) {
        float[] out = new float[2];
        knob(centerX, centerY, originX, originY, x, y, base, out);
        return out[0];
    }

    public static float knobY(float centerX, float centerY, float originX, float originY, float x, float y, float base) {
        float[] out = new float[2];
        knob(centerX, centerY, originX, originY, x, y, base, out);
        return out[1];
    }

    private static final double MIN_STICK_DEADZONE = 0.01;
    private static final double MAX_STICK_OUTER_DEADZONE = 0.5;
    private static final float STICK_SCALE = (float) 0x7FFE;

    private static long packPair(float x, float y) {
        return (((long) Float.floatToRawIntBits(x)) << 32) | (Float.floatToRawIntBits(y) & 0xFFFFFFFFL);
    }

    private static float unpackX(long packed) {
        return Float.intBitsToFloat((int) (packed >>> 32));
    }

    private static float unpackY(long packed) {
        return Float.intBitsToFloat((int) packed);
    }

    private static long applyStickDeadzone(float x, float y, float radius) {
        double dx = x;
        double dy = y;
        double magnitude = Math.sqrt(dx * dx + dy * dy);
        if (radius > 0.0f) {
            return magnitude <= (double) radius ? packPair(0.0f, 0.0f) : packPair(x, y);
        }
        if (magnitude <= MIN_STICK_DEADZONE) {
            return packPair(0.0f, 0.0f);
        }
        double anti = -(double) radius;
        double remapped = anti + magnitude * (1.0 - anti);
        if (remapped >= 1.0 || magnitude >= 1.0) {
            return packPair(x, y);
        }
        double factor = remapped / magnitude;
        return packPair((float) (dx * factor), (float) (dy * factor));
    }

    private static long applyStickDeadzoneRange(float x, float y, float innerRadius, float outerDeadzone) {
        double outer = outerDeadzone;
        if (outer < 0.0) outer = 0.0;
        else if (outer > MAX_STICK_OUTER_DEADZONE) outer = MAX_STICK_OUTER_DEADZONE;
        if (outer <= 0.0) {
            return applyStickDeadzone(x, y, innerRadius);
        }
        double dx = x;
        double dy = y;
        double magnitude = Math.sqrt(dx * dx + dy * dy);
        double outerLimit = 1.0 - outer;
        if (innerRadius > 0.0f) {
            double inner = innerRadius;
            if (magnitude <= inner || magnitude == 0.0) {
                return packPair(0.0f, 0.0f);
            }
            double remapped = outerLimit <= inner
                    ? 1.0
                    : Math.max(0.0, Math.min(1.0, (magnitude - inner) / (outerLimit - inner)));
            double factor = remapped / magnitude;
            return packPair((float) (dx * factor), (float) (dy * factor));
        }
        if (magnitude <= MIN_STICK_DEADZONE) {
            return packPair(0.0f, 0.0f);
        }
        double anti = Math.max(0.0, Math.min(1.0, -(double) innerRadius));
        double norm = Math.max(0.0, Math.min(1.0, magnitude / outerLimit));
        double remapped = Math.max(0.0, Math.min(1.0, anti + norm * (1.0 - anti)));
        double factor = remapped / magnitude;
        return packPair((float) (dx * factor), (float) (dy * factor));
    }

    private static int scaleStickAxis(float v) {
        float clamped = Float.isNaN(v) ? 0.0f : Math.max(-1.0f, Math.min(1.0f, v));
        int scaled = (int) (clamped * STICK_SCALE);
        return Math.max(Short.MIN_VALUE, Math.min(Short.MAX_VALUE, scaled));
    }

    private static int quantizeTrigger(float value, float deadzone) {
        float v = value <= deadzone ? 0.0f : value;
        float clamped = Float.isNaN(v) ? 0.0f : Math.max(0.0f, Math.min(1.0f, v));
        int q = (int) (clamped * 255.0f);
        return Math.max(0, Math.min(255, q));
    }

    /** Exact JVM port of {@code nightjar_policy::controller::deadzone::normalize_usb_axes_with_outer}. */
    static void normalizeUsbAxes(
            float lsX, float lsY, float rsX, float rsY, float lt, float rt,
            float leftDeadzone, float rightDeadzone, float outerDeadzone, float triggerDeadzone,
            int[] out) {
        long ls = applyStickDeadzoneRange(lsX, lsY, leftDeadzone, outerDeadzone);
        out[0] = scaleStickAxis(unpackX(ls));
        out[1] = scaleStickAxis(-unpackY(ls));
        long rs = applyStickDeadzoneRange(rsX, rsY, rightDeadzone, outerDeadzone);
        out[2] = scaleStickAxis(unpackX(rs));
        out[3] = scaleStickAxis(-unpackY(rs));
        out[4] = quantizeTrigger(lt, triggerDeadzone);
        out[5] = quantizeTrigger(rt, triggerDeadzone);
    }

    /** Exact JVM port of {@code nightjar_policy::controller::deadzone::normalize_axis_set_with_outer}. */
    static void normalizeAxisSet(
            float lsX, float lsY, float rsX, float rsY,
            float lt, float rt, float hatX, float hatY,
            boolean hasLeftStick, boolean hasRightStick, boolean hasTriggers, boolean hasHat,
            float leftDeadzone, float rightDeadzone, float outerDeadzone, float triggerDeadzone,
            boolean triggersIdleNegative,
            boolean leftTriggerUsed, boolean rightTriggerUsed,
            boolean hatXUsed, boolean hatYUsed,
            int currentInputMap, byte currentLeftTrigger, byte currentRightTrigger, int[] out) {
        int inputMap = currentInputMap;
        int ltVal = currentLeftTrigger & 0xff;
        int rtVal = currentRightTrigger & 0xff;
        int lx = 0;
        int ly = 0;
        int rx = 0;
        int ry = 0;

        if (hasLeftStick) {
            long ls = applyStickDeadzoneRange(lsX, lsY, leftDeadzone, outerDeadzone);
            lx = scaleStickAxis(unpackX(ls));
            ly = scaleStickAxis(-unpackY(ls));
        }
        if (hasRightStick) {
            long rs = applyStickDeadzoneRange(rsX, rsY, rightDeadzone, outerDeadzone);
            rx = scaleStickAxis(unpackX(rs));
            ry = scaleStickAxis(-unpackY(rs));
        }
        if (hasTriggers) {
            if (lt != 0.0f) leftTriggerUsed = true;
            if (rt != 0.0f) rightTriggerUsed = true;
            float adjLt = lt;
            float adjRt = rt;
            if (triggersIdleNegative) {
                if (leftTriggerUsed) adjLt = (adjLt + 1.0f) / 2.0f;
                if (rightTriggerUsed) adjRt = (adjRt + 1.0f) / 2.0f;
            }
            // Key presses own each direction or trigger until its axis actually moves.
            if (leftTriggerUsed) ltVal = quantizeTrigger(adjLt, triggerDeadzone);
            if (rightTriggerUsed) rtVal = quantizeTrigger(adjRt, triggerDeadzone);
        }
        if (hasHat) {
            hatXUsed |= Math.abs(hatX) > 0.5f;
            hatYUsed |= Math.abs(hatY) > 0.5f;
            if (hatXUsed) inputMap &= ~(ControllerPacket.LEFT_FLAG | ControllerPacket.RIGHT_FLAG);
            if (hatYUsed) inputMap &= ~(ControllerPacket.UP_FLAG | ControllerPacket.DOWN_FLAG);
            if (hatX < -0.5f) inputMap |= ControllerPacket.LEFT_FLAG;
            if (hatX > 0.5f) inputMap |= ControllerPacket.RIGHT_FLAG;
            if (hatY < -0.5f) inputMap |= ControllerPacket.UP_FLAG;
            if (hatY > 0.5f) inputMap |= ControllerPacket.DOWN_FLAG;
        }
        out[0] = inputMap;
        out[1] = ltVal;
        out[2] = rtVal;
        out[3] = lx;
        out[4] = ly;
        out[5] = rx;
        out[6] = ry;
        out[7] = (leftTriggerUsed ? 1 : 0)
                | (rightTriggerUsed ? 2 : 0)
                | (hatXUsed ? 4 : 0)
                | (hatYUsed ? 8 : 0);
    }
}

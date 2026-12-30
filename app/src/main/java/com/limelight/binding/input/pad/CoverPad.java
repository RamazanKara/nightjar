/** Four rear touch zones in the player's coordinates. Kept independent of Android for replay tests. */
package com.limelight.binding.input.pad;

import com.limelight.binding.input.pad.PadCustomButton.GamepadInput;

final class CoverPad {
    static final GamepadInput[] DEFAULTS = {GamepadInput.LT, GamepadInput.RT, GamepadInput.LB, GamepadInput.RB};
    final PadLayout layout;
    final PadCustomButton[] zones = new PadCustomButton[4];
    // Ownership lasts until up, even across a zone boundary.
    private final int[] owner = new int[4];
    private final float[] start = new float[4];
    private final int[] depth = new int[4];

    CoverPad(String saved) {
        layout = saved == null ? new PadLayout() : PadLayout.parse(saved);
        for (int i = 0; i < zones.length; i++) {
            String id = "rear_" + i;
            PadCustomButton b = layout.customButton(id);
            if (b == null) {
                b = PadCustomButton.gamepad(id, DEFAULTS[i], "", centerX(i), centerY(i));
                layout.addCustomButton(b);
            }
            zones[i] = b;
        }
        clear();
    }

    static float centerX(int i) { return (i & 1) == 0 ? .25f : .75f; }
    static float centerY(int i) { return i < 2 ? .25f : .75f; }

    // Undo the presentation's rotation, reflect left/right across the hinge in natural
    // coordinates, then rotate into the activity. Reflection reverses the first rotation.
    static float x(float x, float y, int rotation) {
        return switch (rotation & 3) {
            case 0 -> 1 - x;
            case 1 -> y;
            case 2 -> x;
            default -> 1 - y;
        };
    }

    static float y(float x, float y, int rotation) {
        return switch (rotation & 3) {
            case 0 -> y;
            case 1 -> x;
            case 2 -> 1 - y;
            default -> 1 - x;
        };
    }

    int down(int id, float x, float y, boolean palm) {
        int i = (x < .5f ? 0 : 1) + (y < .5f ? 0 : 2);
        float radius = Math.min(1, zones[i].widthScale) * .25f;
        if (palm || owner[i] != -1 || Math.abs(x - centerX(i)) > radius
                || Math.abs(y - centerY(i)) > radius) return -1;
        owner[i] = id;
        start[i] = y;
        depth[i] = 255;
        return i;
    }

    void move(int id, float y, boolean palm) {
        for (int i = 0; i < owner.length; i++) {
            if (owner[i] != id) continue;
            if (palm) owner[i] = -1;
            // A tap gives a full trigger. Slide up from contact to ease off, back down to press.
            else depth[i] = Math.round(255 * Math.max(0, Math.min(1, 1 + (y - start[i] + .025f) * 4)));
        }
    }

    void up(int id) {
        for (int i = 0; i < owner.length; i++) if (owner[i] == id) owner[i] = -1;
    }

    boolean clear() {
        boolean held = false;
        for (int i = 0; i < owner.length; i++) {
            held |= owner[i] >= 0;
            owner[i] = -1;
        }
        return held;
    }

    int buttons() {
        int flags = 0;
        for (int i = 0; i < owner.length; i++) if (owner[i] >= 0) flags |= zones[i].gamepadInput.buttonFlag;
        return flags;
    }

    int trigger(GamepadInput trigger) {
        int value = 0;
        for (int i = 0; i < owner.length; i++) {
            if (owner[i] >= 0 && zones[i].gamepadInput == trigger) value = Math.max(value, depth[i]);
        }
        return value;
    }
}

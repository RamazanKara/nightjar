/** Physical defaults for the separate layout below the picture. Cache one JNI read per resize. */
package com.limelight.binding.input.pad;

import com.limelight.nvstream.jni.NightjarInputJni;

final class BelowButtons {
    private final float perMm;
    private final float[] boxes = new float[4 * (PadLayout.Control.HOME.ordinal() + 1)];
    private float lastWidth, lastHeight;

    BelowButtons(float perMm) {
        this.perMm = perMm;
    }

    boolean has(PadLayout.Control control) {
        return control.ordinal() <= PadLayout.Control.HOME.ordinal();
    }

    float size(PadLayout.Control control, float width, float height, int axis) {
        if (width != lastWidth || height != lastHeight) {
            NightjarInputJni.belowButtons(width, height, perMm, boxes);
            lastWidth = width;
            lastHeight = height;
        }
        return boxes[control.ordinal() * 4 + axis];
    }

    boolean bounds(PadLayout.Control control, PadLayout.Spec spec, float width, float height, float[] out) {
        if (!has(control)) return false;
        float w = Math.min(width, size(control, width, height, 2) * spec.widthScale);
        float h = Math.min(height, size(control, width, height, 3) * spec.heightScale);
        float x = spec.placed() ? spec.cx * width : boxes[control.ordinal() * 4];
        float y = spec.placed() ? spec.cy * height : boxes[control.ordinal() * 4 + 1];
        out[0] = Math.max(0, Math.min(width - w, x - w / 2));
        out[1] = Math.max(0, Math.min(height - h, y - h / 2));
        out[2] = w;
        out[3] = h;
        return true;
    }
}

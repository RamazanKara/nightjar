/** Optional, immutable gyro routing for one modern Look zone. */
package com.limelight.binding.input.pad;

import java.util.ArrayList;
import java.util.Collections;
import java.util.List;

final class PadGyroConfig {
    /** Starts the id of a built-in control. No custom button's id can hold it, and an older version reads Off. */
    private static final char CONTROL = '@';
    /** Older versions refuse a layout's gyro outside this range, so it does not follow the zone's own. */
    static final int MIN_SENSITIVITY = 25, MAX_SENSITIVITY = 400;
    final int sensitivity;
    final PadGyroCurve curve;
    // Ids of custom buttons and built-in controls. Empty only for an explicit Always selection.
    // An empty hold selection means Off (null).
    final List<String> buttons;

    private PadGyroConfig(int sensitivity, PadGyroCurve curve, List<String> buttons) {
        this.sensitivity = sensitivity;
        this.curve = curve;
        this.buttons = Collections.unmodifiableList(new ArrayList<>(buttons));
    }

    static PadGyroConfig always() {
        return new PadGyroConfig(100, PadGyroCurve.LINEAR, Collections.emptyList());
    }

    PadGyroConfig tune(int percent, PadGyroCurve curve) {
        return new PadGyroConfig(Math.max(MIN_SENSITIVITY, Math.min(MAX_SENSITIVITY, percent)), curve, buttons);
    }

    PadGyroConfig hold(List<String> ids) {
        return ids.isEmpty() ? null : new PadGyroConfig(sensitivity, curve, ids);
    }

    /** Whether a finger can hold this control as one button: not a stick, a touchpad or a whole cluster. */
    static boolean choosable(PadLayout.Control control) {
        return control.supportsDragAim();
    }

    static String id(PadLayout.Control control) {
        return CONTROL + control.name();
    }

    /** The built-in control an id names; null for a custom button's id or a control that cannot be chosen. */
    static PadLayout.Control control(String id) {
        if (id.isEmpty() || id.charAt(0) != CONTROL) return null;
        PadLayout.Control control = PadLayout.Control.named(id.substring(1));
        return control != null && choosable(control) ? control : null;
    }

    /** What stays when every custom button goes. */
    PadGyroConfig withoutCustomButtons() {
        if (buttons.isEmpty()) return this;
        List<String> remaining = new ArrayList<>(buttons);
        remaining.removeIf(id -> control(id) == null);
        return hold(remaining);
    }

    PadGyroConfig without(String id) {
        if (!buttons.contains(id)) return this;
        List<String> remaining = new ArrayList<>(buttons);
        remaining.remove(id);
        return hold(remaining);
    }

    static void select(PadLayout layout, PadTouchZone target, PadGyroConfig config) {
        for (PadTouchZone zone : layout.touchZones()) {
            zone.gyro = zone == target && zone.kind.isLook() ? config : null;
        }
    }

    /** Validate after the entire layout loads, since buttons follow zones. Never guess an owner. */
    static PadTouchZone owner(PadLayout layout) {
        PadTouchZone owner = null;
        for (PadTouchZone zone : layout.touchZones()) {
            if (zone.gyro == null) continue;
            if (owner != null || !zone.kind.isLook()) return null;
            for (String id : zone.gyro.buttons) {
                if (control(id) == null && layout.customButton(id) == null) return null;
            }
            owner = zone;
        }
        return owner;
    }

    String encode() {
        StringBuilder out = new StringBuilder(buttons.isEmpty() ? "g1:a:" : "g1:h:");
        out.append(sensitivity).append(':').append(curve.code);
        for (String id : buttons) out.append(':').append(id);
        return out.toString();
    }

    static PadGyroConfig parse(String text) {
        int most = PadCustomButton.MAX_CUSTOM_BUTTONS + PadLayout.Control.values().length;
        if (text == null || text.length() > 16 + 33 * most) return null;
        String[] parts = text.split(":", -1);
        if (parts.length < 4 || parts.length > 4 + most
                || !"g1".equals(parts[0]) || !(parts.length == 4 ? "a" : "h").equals(parts[1])) return null;
        PadGyroCurve curve = PadGyroCurve.of(parts[3]);
        if (curve == null) return null;
        int sensitivity;
        try {
            sensitivity = Integer.parseInt(parts[2]);
        } catch (NumberFormatException ignored) {
            return null;
        }
        if (sensitivity < MIN_SENSITIVITY || sensitivity > MAX_SENSITIVITY
                || !Integer.toString(sensitivity).equals(parts[2])) return null;
        List<String> ids = new ArrayList<>();
        for (int i = 4; i < parts.length; i++) {
            String id = parts[i];
            if (control(id) == null && !id.equals(PadTouchZone.sanitizeId(id, null)) || ids.contains(id)) return null;
            ids.add(id);
        }
        return new PadGyroConfig(sensitivity, curve, ids);
    }

    @Override public boolean equals(Object other) {
        if (!(other instanceof PadGyroConfig)) return false;
        PadGyroConfig config = (PadGyroConfig) other;
        return sensitivity == config.sensitivity && curve == config.curve && buttons.equals(config.buttons);
    }

    @Override public int hashCode() {
        return 31 * sensitivity + curve.code + 37 * buttons.hashCode();
    }
}

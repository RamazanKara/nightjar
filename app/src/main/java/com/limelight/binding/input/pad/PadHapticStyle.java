package com.limelight.binding.input.pad;

import java.util.Locale;
import java.util.Objects;

/**
 * Per-control haptic feedback style for on-screen buttons, custom KBM/gamepad buttons, and the
 * WASD stick (Nightjar #294): supports inheriting global haptics, silencing an individual control,
 * choosing a crisp preset impulse (light, medium, heavy, double-click), and optionally tuning
 * vibration amplitude strength (1..100).
 */
public final class PadHapticStyle {
    public static final int STRENGTH_DEFAULT = 0;
    public static final int MIN_STRENGTH = 1;
    public static final int MAX_STRENGTH = 100;

    public enum Mode {
        INHERIT("inherit"),
        OFF("off"),
        LIGHT("light"),
        MEDIUM("medium"),
        HEAVY("heavy"),
        DOUBLE_CLICK("double_click");

        public final String token;

        Mode(String token) {
            this.token = token;
        }

        public static Mode fromToken(String raw) {
            if (raw == null || raw.isEmpty()) return INHERIT;
            String norm = raw.trim().toLowerCase(Locale.ROOT);
            for (Mode m : values()) {
                if (m.token.equals(norm) || m.name().toLowerCase(Locale.ROOT).equals(norm)) {
                    return m;
                }
            }
            return INHERIT;
        }
    }

    public static final PadHapticStyle INHERIT = new PadHapticStyle(Mode.INHERIT, STRENGTH_DEFAULT);
    public static final PadHapticStyle OFF = new PadHapticStyle(Mode.OFF, STRENGTH_DEFAULT);
    public static final PadHapticStyle LIGHT = new PadHapticStyle(Mode.LIGHT, STRENGTH_DEFAULT);
    public static final PadHapticStyle MEDIUM = new PadHapticStyle(Mode.MEDIUM, STRENGTH_DEFAULT);
    public static final PadHapticStyle HEAVY = new PadHapticStyle(Mode.HEAVY, STRENGTH_DEFAULT);
    public static final PadHapticStyle DOUBLE_CLICK = new PadHapticStyle(Mode.DOUBLE_CLICK, STRENGTH_DEFAULT);

    public final Mode mode;
    /** Explicit amplitude strength in {@code 1..100}, or {@link #STRENGTH_DEFAULT} (0) for the mode's default. */
    public final int strength;

    private PadHapticStyle(Mode mode, int strength) {
        this.mode = mode;
        this.strength = strength;
    }

    public static PadHapticStyle of(Mode mode) {
        return of(mode, STRENGTH_DEFAULT);
    }

    public static PadHapticStyle of(Mode mode, int strength) {
        Mode resolvedMode = mode == null ? Mode.INHERIT : mode;
        if (resolvedMode == Mode.INHERIT) return INHERIT;
        if (resolvedMode == Mode.OFF) return OFF;
        int clamped = strength <= 0 ? STRENGTH_DEFAULT : Math.max(MIN_STRENGTH, Math.min(MAX_STRENGTH, strength));
        if (clamped == STRENGTH_DEFAULT) {
            switch (resolvedMode) {
                case LIGHT: return LIGHT;
                case MEDIUM: return MEDIUM;
                case HEAVY: return HEAVY;
                case DOUBLE_CLICK: return DOUBLE_CLICK;
                default: return INHERIT;
            }
        }
        return new PadHapticStyle(resolvedMode, clamped);
    }

    public boolean isDefault() {
        return mode == Mode.INHERIT && strength == STRENGTH_DEFAULT;
    }

    public boolean hasExplicitStrength() {
        return strength >= MIN_STRENGTH && mode != Mode.INHERIT && mode != Mode.OFF;
    }

    /** Pulse duration in milliseconds when played via {@code VibrationEffect.createOneShot}. */
    public long durationMs() {
        switch (mode) {
            case LIGHT: return 12L;
            case MEDIUM: return 22L;
            case HEAVY: return 36L;
            case DOUBLE_CLICK: return 16L;
            default: return 18L;
        }
    }

    /** Vibration amplitude in {@code 1..255} when amplitude control is supported on the device. */
    public int resolvedAmplitude() {
        if (hasExplicitStrength()) {
            return Math.max(1, Math.min(255, Math.round(strength * 2.55f)));
        }
        switch (mode) {
            case LIGHT: return 64;
            case MEDIUM: return 144;
            case HEAVY: return 235;
            case DOUBLE_CLICK: return 168;
            default: return 128;
        }
    }

    /** Compact wire token: {@code ""} for {@link #INHERIT}, {@code "light"}, or {@code "heavy:80"}. */
    public String format() {
        if (isDefault()) return "";
        if (!hasExplicitStrength()) return mode.token;
        return mode.token + ':' + strength;
    }

    /** Parses {@link #format()} output; unknown or malformed tokens fall back to {@link #INHERIT}. */
    public static PadHapticStyle parse(String raw) {
        if (raw == null || raw.isEmpty()) return INHERIT;
        String trimmed = raw.trim();
        if (trimmed.isEmpty()) return INHERIT;
        int sep = trimmed.indexOf(':');
        if (sep < 0) {
            return of(Mode.fromToken(trimmed), STRENGTH_DEFAULT);
        }
        Mode mode = Mode.fromToken(trimmed.substring(0, sep));
        if (mode == Mode.INHERIT || mode == Mode.OFF) return of(mode);
        try {
            int strength = Integer.parseInt(trimmed.substring(sep + 1).trim());
            return of(mode, strength);
        } catch (NumberFormatException ignored) {
            return of(mode);
        }
    }

    @Override
    public boolean equals(Object o) {
        if (this == o) return true;
        if (!(o instanceof PadHapticStyle)) return false;
        PadHapticStyle that = (PadHapticStyle) o;
        return strength == that.strength && mode == that.mode;
    }

    @Override
    public int hashCode() {
        return Objects.hash(mode, strength);
    }

    @Override
    public String toString() {
        return isDefault() ? "inherit" : format();
    }
}

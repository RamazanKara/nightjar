package com.limelight.binding.input.pad;

import com.limelight.nvstream.input.MouseButtonPacket;

import java.util.Arrays;
import java.util.Locale;

/**
 * Pure-JVM action descriptor used as the optional secondary action of a {@link PadCustomButton}
 * (Nightjar #294): supports single keys, up to 4-key chords, mouse buttons, mouse scroll,
 * gamepad buttons/triggers, and deferred {@link PadCustomButton.BindingKind#SWITCH_LAYOUT} preset
 * switching with optional toggle-back.
 */
public final class PadButtonAction {
    public PadCustomButton.BindingKind bindingKind = PadCustomButton.BindingKind.KEY;
    private int[] keys = {0x43};
    public int mouseButton = MouseButtonPacket.BUTTON_LEFT;
    public int scrollDirection = 1;
    public PadCustomButton.GamepadInput gamepadInput = PadCustomButton.GamepadInput.LB;
    public String targetPresetId = "";
    public boolean toggleBack = true;

    public PadButtonAction() {
    }

    public static PadButtonAction key(int vk) {
        PadButtonAction action = new PadButtonAction();
        action.setKey(vk);
        return action;
    }

    public static PadButtonAction chord(int[] vks) {
        PadButtonAction action = new PadButtonAction();
        action.setChord(vks);
        return action;
    }

    public static PadButtonAction mouse(int button) {
        PadButtonAction action = new PadButtonAction();
        action.setMouseButton(button);
        return action;
    }

    public static PadButtonAction scroll(int direction) {
        PadButtonAction action = new PadButtonAction();
        action.setScrollDirection(direction);
        return action;
    }

    public static PadButtonAction gamepad(PadCustomButton.GamepadInput input) {
        PadButtonAction action = new PadButtonAction();
        action.setGamepadInput(input);
        return action;
    }

    public static PadButtonAction switchLayout(String presetId, boolean toggleBack) {
        PadButtonAction action = new PadButtonAction();
        action.setSwitchLayout(presetId, toggleBack);
        return action;
    }

    public void setKey(int vk) {
        bindingKind = PadCustomButton.BindingKind.KEY;
        keys = new int[] {PadCustomButton.clampVk(vk)};
    }

    public void setChord(int[] vks) {
        bindingKind = PadCustomButton.BindingKind.KEY_CHORD;
        keys = PadCustomButton.normalizeChord(vks);
    }

    public void setMouseButton(int button) {
        bindingKind = PadCustomButton.BindingKind.MOUSE_BUTTON;
        mouseButton = PadCustomButton.clampMouseButton(button);
    }

    public void setScrollDirection(int direction) {
        bindingKind = PadCustomButton.BindingKind.MOUSE_SCROLL;
        scrollDirection = direction < 0 ? -1 : 1;
    }

    public void setGamepadInput(PadCustomButton.GamepadInput input) {
        bindingKind = PadCustomButton.BindingKind.GAMEPAD_BUTTON;
        gamepadInput = input == null ? PadCustomButton.GamepadInput.LB : input;
    }

    public void setSwitchLayout(String presetId, boolean toggleBack) {
        bindingKind = PadCustomButton.BindingKind.SWITCH_LAYOUT;
        this.targetPresetId = PadNamedPresets.sanitizeId(presetId);
        this.toggleBack = toggleBack;
    }

    public int[] keys() {
        return keys.clone();
    }

    int keyAt(int index) {
        return keys[index];
    }

    int keyCount() {
        return keys.length;
    }

    public String defaultLabel() {
        switch (bindingKind) {
            case MOUSE_BUTTON:
                return PadCustomButton.mouseButtonLabel(mouseButton);
            case MOUSE_SCROLL:
                return scrollDirection >= 0 ? "SCR+" : "SCR-";
            case GAMEPAD_BUTTON:
                return gamepadInput != null ? gamepadInput.shortLabel : PadCustomButton.GamepadInput.LB.shortLabel;
            case SWITCH_LAYOUT:
                return "SWAP";
            case KEY_CHORD: {
                StringBuilder sb = new StringBuilder();
                for (int i = 0; i < keys.length; i++) {
                    if (i > 0) sb.append('+');
                    sb.append(PadCustomButton.vkShortLabel(keys[i]));
                }
                String joined = sb.toString();
                return joined.length() <= PadCustomButton.MAX_LABEL_LENGTH
                        ? joined : joined.substring(0, PadCustomButton.MAX_LABEL_LENGTH);
            }
            case KEY:
            default:
                return PadCustomButton.vkShortLabel(keys.length > 0 ? keys[0] : 0x43);
        }
    }

    public PadButtonAction copy() {
        PadButtonAction copy = new PadButtonAction();
        copy.copyFrom(this);
        return copy;
    }

    public void copyFrom(PadButtonAction other) {
        if (other == null) return;
        bindingKind = other.bindingKind == null ? PadCustomButton.BindingKind.KEY : other.bindingKind;
        keys = other.keys == null || other.keys.length == 0 ? new int[] {0x43} : other.keys.clone();
        mouseButton = PadCustomButton.clampMouseButton(other.mouseButton);
        scrollDirection = other.scrollDirection < 0 ? -1 : 1;
        gamepadInput = other.gamepadInput == null ? PadCustomButton.GamepadInput.LB : other.gamepadInput;
        targetPresetId = PadNamedPresets.sanitizeId(other.targetPresetId);
        toggleBack = other.toggleBack;
    }

    /** Formats this action's binding spec payload (without the kind prefix). */
    String formatSpec() {
        switch (bindingKind) {
            case MOUSE_BUTTON:
                return Integer.toString(mouseButton);
            case MOUSE_SCROLL:
                return scrollDirection >= 0 ? "up" : "down";
            case GAMEPAD_BUTTON:
                return gamepadInput != null ? gamepadInput.token : PadCustomButton.GamepadInput.LB.token;
            case SWITCH_LAYOUT:
                return PadCustomButtonCodec.escape(targetPresetId) + ':' + (toggleBack ? '1' : '0');
            case KEY_CHORD: {
                StringBuilder sb = new StringBuilder();
                for (int i = 0; i < keys.length; i++) {
                    if (i > 0) sb.append('+');
                    sb.append(String.format(Locale.ROOT, "%02X", keys[i] & 0xFF));
                }
                return sb.toString();
            }
            case KEY:
            default:
                return String.format(Locale.ROOT, "%02X", (keys.length > 0 ? keys[0] : 0x43) & 0xFF);
        }
    }

    /** Encodes kind and spec as a single comma-free wire field ({@code kind;spec}). */
    String formatWire() {
        return bindingKind.name().toLowerCase(Locale.ROOT) + ';' + formatSpec();
    }

    /** Parses a {@link #formatWire()} token; returns null on malformed or unrecognized kinds. */
    static PadButtonAction parseWire(String raw) {
        if (raw == null || raw.isEmpty()) return null;
        int sep = raw.indexOf(';');
        if (sep <= 0 || sep >= raw.length() - 1) return null;
        try {
            PadCustomButton.BindingKind kind = PadCustomButton.BindingKind.valueOf(
                    raw.substring(0, sep).trim().toUpperCase(Locale.ROOT));
            PadButtonAction action = new PadButtonAction();
            return action.applySpec(kind, raw.substring(sep + 1)) ? action : null;
        } catch (IllegalArgumentException e) {
            return null;
        }
    }

    boolean applySpec(PadCustomButton.BindingKind kind, String spec) {
        if (kind == null || spec == null || spec.isEmpty()) return false;
        switch (kind) {
            case MOUSE_BUTTON:
                setMouseButton(Integer.parseInt(spec));
                return true;
            case MOUSE_SCROLL:
                if ("up".equalsIgnoreCase(spec) || "1".equals(spec)) setScrollDirection(1);
                else if ("down".equalsIgnoreCase(spec) || "-1".equals(spec)) setScrollDirection(-1);
                else return false;
                return true;
            case GAMEPAD_BUTTON: {
                PadCustomButton.GamepadInput gi = PadCustomButton.GamepadInput.fromToken(spec);
                if (gi == null) return false;
                setGamepadInput(gi);
                return true;
            }
            case SWITCH_LAYOUT: {
                int colon = spec.lastIndexOf(':');
                String rawId = colon >= 0 ? spec.substring(0, colon) : spec;
                boolean toggle = colon < 0 || !"0".equals(spec.substring(colon + 1));
                String id = PadNamedPresets.sanitizeId(PadCustomButtonCodec.unescape(rawId));
                if (id.isEmpty()) return false;
                setSwitchLayout(id, toggle);
                return true;
            }
            case KEY_CHORD: {
                String[] parts = spec.split("\\+", -1);
                if (parts.length == 0 || parts.length > PadCustomButton.MAX_CHORD_KEYS) return false;
                int[] vks = new int[parts.length];
                for (int i = 0; i < parts.length; i++) vks[i] = Integer.parseInt(parts[i], 16);
                setChord(vks);
                return true;
            }
            case KEY:
            default:
                setKey(Integer.parseInt(spec, 16));
                return true;
        }
    }

    @Override
    public String toString() {
        return "PadButtonAction{" + bindingKind + "," + Arrays.toString(keys) + "," + targetPresetId + "}";
    }
}

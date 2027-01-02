/**
 * The parts of a controller the settings are grouped by: pressing one on the picture shows its live view and its own rows.
 * The rows are the ordinary ones of Settings, borrowed while their part is chosen (StreamSettingsFragment.place).
 */
package com.limelight.ui;

import android.view.KeyEvent;

import com.limelight.R;

import java.util.Arrays;
import java.util.List;

public enum ControllerPart {
    STICKS(R.string.controller_part_sticks, "seekbar_deadzone", "seekbar_stick_outer_deadzone", "controller_stick_calibration"),
    TRIGGERS(R.string.controller_part_triggers, "seekbar_trigger_deadzone"),
    BUTTONS(R.string.controller_test_buttons, "checkbox_flip_face_buttons", "list_emulated_controller", "controller_button_mapping"),
    VIBRATION(R.string.title_list_rumble_feel, "list_rumble_feel", "checkbox_vibrate_fallback", "checkbox_vibrate_always",
            "seekbar_vibrate_fallback_strength"),
    MOTION(R.string.controller_studio_gyro, "checkbox_gamepad_motion_sensors", "list_gyro_button", "gyro_mapping_profiles",
            "checkbox_gamepad_motion_fallback"),
    SHORTCUTS(R.string.stream_menu_shortcuts, "list_gamepad_menu_combo", "list_guide_menu_hold", "checkbox_mouse_emulation",
            "gamepad_radial_wheel", "list_gamepad_radial_wheel_button", "radial_wheel_places", "controller_button_combos");

    public final int title;
    /** Its rows, in the order they are shown in. */
    public final List<String> keys;

    ControllerPart(int title, String... keys) {
        this.title = title;
        this.keys = Arrays.asList(keys);
    }

    /** The part at a stored place, or the first one where a version with other parts stored it. */
    public static ControllerPart at(int ordinal) {
        return ordinal < 0 || ordinal >= values().length ? STICKS : values()[ordinal];
    }

    /** The part a setting belongs to, or null. */
    public static ControllerPart of(String key) {
        for (ControllerPart part : values()) if (part.keys.contains(key)) return part;
        return null;
    }

    /** The part a control on the picture belongs to. */
    static ControllerPart ofControl(int keyCode) {
        switch (keyCode) {
            case KeyEvent.KEYCODE_BUTTON_THUMBL: case KeyEvent.KEYCODE_BUTTON_THUMBR: return STICKS;
            case KeyEvent.KEYCODE_BUTTON_L2: case KeyEvent.KEYCODE_BUTTON_R2: return TRIGGERS;
            case KeyEvent.KEYCODE_BUTTON_SELECT: case KeyEvent.KEYCODE_BUTTON_MODE: case KeyEvent.KEYCODE_BUTTON_START: return SHORTCUTS;
            default: return BUTTONS;
        }
    }
}

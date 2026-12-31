package com.limelight.nativeapi;

import androidx.annotation.StringRes;

import com.limelight.R;

/**
 * Where the PC stands with USB devices from this device ({@code usb.state} in the capabilities, {@code state} of
 * {@code /usb/setup}). A PC that never takes any and one before 8.3.2 tell none.
 */
public enum UsbHostState {
    READY("ready", 0, 0),
    NEEDS_SETUP("needs_setup", R.string.usb_state_needs_setup, 0),
    SETTING_UP("setting_up", R.string.usb_state_setting_up, R.string.usb_setup_note_setting_up),
    NEEDS_RESTART("needs_restart", R.string.usb_state_needs_restart, R.string.usb_setup_note_restart),
    NEEDS_ADMINISTRATOR("needs_administrator", R.string.usb_state_needs_administrator,
            R.string.usb_setup_note_administrator),
    OFF("off", R.string.usb_state_off, 0),
    NOT_ALLOWED("not_allowed", R.string.host_feature_reason_usb_permission, 0),
    /** A state from a newer PC: what it lists decides, as with a PC that tells none. */
    UNKNOWN("", 0, 0);

    private final String id;
    /** What is missing, for a page in the stream; 0 when nothing is. */
    @StringRes public final int missing;
    /** What Set up waits for, for its row in the PC's menu; 0 when it can be pressed or isn't there. */
    @StringRes public final int waitsFor;

    UsbHostState(String id, @StringRes int missing, @StringRes int waitsFor) {
        this.id = id;
        this.missing = missing;
        this.waitsFor = waitsFor;
    }

    /** Whether the PC's menu has Set up USB devices, to press or with what it waits for. */
    public boolean inMenu() {
        return this == NEEDS_SETUP || waitsFor != 0;
    }

    /** Null for a PC that tells none. */
    public static UsbHostState of(String id) {
        if (id == null) return null;
        for (UsbHostState state : values()) {
            if (state.id.equals(id)) return state;
        }
        return UNKNOWN;
    }
}

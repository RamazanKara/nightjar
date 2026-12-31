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
    /** What a PC that is not ready waits for, for its row and its menu; 0 when Set up can be pressed or nothing is missing. */
    @StringRes public final int waitsFor;

    UsbHostState(String id, @StringRes int missing, @StringRes int waitsFor) {
        this.id = id;
        this.missing = missing;
        this.waitsFor = waitsFor;
    }

    /** As the PC names it. */
    public String id() {
        return id;
    }

    /** Whether the PC takes this device's USB devices, or will after a step somebody can do. */
    public boolean takes() {
        return this == READY || this == NEEDS_SETUP || waitsFor != 0;
    }

    /** Where {@code hostUuid} stood when it was last asked in this process; null for a PC that tells none. */
    public static UsbHostState known(String hostUuid) {
        NativeCapabilities known = NativeCapabilities.parseOptional(KnownCapabilities.of(hostUuid));
        return known == null ? null : known.usbState;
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

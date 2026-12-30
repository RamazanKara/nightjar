package com.limelight.nativeapi;

import android.content.Context;

import androidx.annotation.StringRes;

import com.limelight.R;

/**
 * Why the PC refused to change the running session (Continue here, a guest), in the player's language where the
 * error's code tells. The PC's own English words stand in where it doesn't.
 */
public final class SessionErrorText {
    /** Word for word from the host (rust/host/stream/src/session_actions.rs), whose code covers other causes too. */
    static final String GUESTS_WATCHING = "Guests are watching the other device's stream.";

    static final String GUEST_ACTION = "This action is unavailable while you play as a guest.";

    private SessionErrorText() {
    }

    public static String of(Context context, NativeApiException error) {
        int known = known(error);
        if (known == R.string.session_error_permission && error.getMessage() != null && !error.getMessage().isEmpty()) {
            // Only the PC names the switch to turn on.
            return context.getString(known) + "\n\n" + error.getMessage();
        }
        if (known != 0) return context.getString(known);
        String words = HostErrorText.of(context.getResources(), error);
        return words == null || words.isEmpty() ? context.getString(R.string.native_error_generic) : words;
    }

    /** Nightjar's words for the error, 0 when only the PC can say. */
    @StringRes
    static int known(NativeApiException error) {
        if (error.isUnreachable()) return R.string.native_error_unreachable;
        String code = error.getCode();
        if (code == null) return 0;
        if (("permission_required".equals(code) || "host_control_required".equals(code))
                && GUEST_ACTION.equals(error.getMessage())) {
            return R.string.session_error_guest_action;
        }
        switch (code) {
            case "session_busy":
            case "temporarily_unavailable":
                return R.string.native_error_busy;
            case "permission_required":
                return R.string.session_error_permission;
            case "host_control_required":
                return R.string.native_error_host_control;
            case "no_session":
                return R.string.session_error_no_session;
            case "not_session_owner":
                return R.string.session_error_not_owner;
            case "host_in_use":
                return GUESTS_WATCHING.equals(error.getMessage()) ? R.string.session_error_guests_watching : 0;
            default:
                return 0;
        }
    }
}

/**
 * What a host's launch warning shows. The shared Rust parser (client/protocol/gamestream/src/
 * launch_warning.rs) has already checked the reply and cleaned the code and message.
 */
package com.limelight.nvstream.http;

public final class LaunchWarning {
    public static final String VIRTUAL_DISPLAY_UNAVAILABLE = "virtual_display_unavailable";
    public static final String VIRTUAL_DISPLAY_DISABLED_BY_CLIENT = "virtual_display_disabled_by_client";
    /** The game runs in another Steam account than the one chosen for this device. */
    public static final String STEAM_ACCOUNT_KEPT = "steam_account_kept";

    private static final String SPLIT_GAME_CONTROLLERS = "split_game_controllers";

    private LaunchWarning() {}

    /** A pair with one controller can still start. Offer setup help when alerts are on. */
    public static boolean alert(String code, boolean hidden) {
        return always(code) || !hidden && (VIRTUAL_DISPLAY_UNAVAILABLE.equals(code)
                || VIRTUAL_DISPLAY_DISABLED_BY_CLIENT.equals(code)
                || SPLIT_GAME_CONTROLLERS.equals(code));
    }

    /** Whether the warning is about whose saves the game opens, and so shows with warnings hidden too. */
    public static boolean always(String code) {
        return STEAM_ACCOUNT_KEPT.equals(code);
    }

    /**
     * The pair hint names an option in this app's language. Other codes keep the PC's
     * own explanation, with local fallbacks for known display warnings.
     */
    public static String text(String code, String message, String unavailable, String disabledByClient,
                              String splitControllers) {
        if (SPLIT_GAME_CONTROLLERS.equals(code)) return splitControllers;
        if (code == null || code.isEmpty()) {
            return null;
        }
        if (message != null && !message.isEmpty()) {
            return message;
        }
        switch (code) {
            case VIRTUAL_DISPLAY_UNAVAILABLE: return unavailable;
            case VIRTUAL_DISPLAY_DISABLED_BY_CLIENT: return disabledByClient;
            default: return null;
        }
    }
}

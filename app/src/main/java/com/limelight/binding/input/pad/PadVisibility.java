package com.limelight.binding.input.pad;

import com.limelight.nvstream.http.NvApp;

import java.util.Locale;

/**
 * Whether the on-screen controls belong on screen: their switch is on, a connected controller hides them only
 * when the player has not arranged to use touch with that controller, and the optional Desktop auto-hide
 * switch (#294) hides them on Desktop / non-game sessions so standard multi-touch passes straight through.
 */
public final class PadVisibility {
    private PadVisibility() {
    }

    /**
     * @param enabled     the Show on-screen controls setting
     * @param autoHide    Hide while a controller is connected
     * @param controllerHere an external controller is connected
     * @param padReachesHost the controller's input goes to the PC (Controllers is not Off); when it does not, the
     *                       app ignores the pad, so the touch controls must stay
     * @param touchWithPad   a setting deliberately uses the touch controls alongside a pad: Only L3/R3, or the
     *                       on-screen controls as their own player
     */
    public static boolean shouldShow(boolean enabled, boolean autoHide, boolean controllerHere, boolean padReachesHost,
                                     boolean touchWithPad) {
        return shouldShow(enabled, autoHide, controllerHere, padReachesHost, touchWithPad, false, false);
    }

    /**
     * Same as {@link #shouldShow(boolean, boolean, boolean, boolean, boolean)}, additionally hiding on-screen
     * controls when {@code autoHideDesktop} is enabled and the stream is a Desktop session (#294).
     */
    public static boolean shouldShow(boolean enabled, boolean autoHide, boolean controllerHere, boolean padReachesHost,
                                     boolean touchWithPad, boolean autoHideDesktop, boolean desktopSession) {
        if (autoHideDesktop && desktopSession) return false;
        return enabled && !(autoHide && controllerHere && padReachesHost && !touchWithPad);
    }

    /**
     * Returns true when {@code app} represents a Desktop / non-game host session (e.g. Sunshine/Apollo/Rubylight
     * Desktop, Virtual Display, Remote Desktop, or mstsc). Games with store/library metadata or titles like
     * "Desktop Dungeons" return false.
     */
    public static boolean isDesktopSession(NvApp app) {
        if (app == null) return false;
        if (app.getRole() == NvApp.Role.REMOTE_MONITOR) return true;
        if (app.getRole() == NvApp.Role.INPUT_ONLY) return false;
        String store = app.getStoreSource();
        if (store != null && !store.trim().isEmpty()) return false;
        String gameId = app.getGameId();
        if (gameId != null && !gameId.trim().isEmpty()) return false;
        return isDesktopAppName(app.getAppName());
    }

    /** Pure-JVM matcher for Desktop / non-game app names. */
    public static boolean isDesktopAppName(String rawName) {
        if (rawName == null) return false;
        String name = rawName.trim().toLowerCase(Locale.ROOT);
        if (name.isEmpty()) return false;
        if (name.equals("desktop") || name.equals("windows desktop") || name.equals("remote desktop")
                || name.equals("virtual desktop") || name.equals("virtual display")
                || name.equals("pc desktop") || name.equals("mstsc") || name.equals("mstsc.exe")
                || name.equals("explorer") || name.equals("explorer.exe")) {
            return true;
        }
        if (name.startsWith("virtual display ")) {
            return isDesktopQualifier(name.substring("virtual display ".length()).trim());
        }
        if (name.startsWith("desktop")) {
            String rest = name.substring("desktop".length()).trim();
            if (rest.isEmpty()) return true;
            char first = rest.charAt(0);
            if (first == '(' || first == '-' || first == '–' || first == '—' || first == '#' || first == ':') {
                return true;
            }
            if (Character.isDigit(first)) return true;
            return isDesktopQualifier(rest);
        }
        return false;
    }

    private static boolean isDesktopQualifier(String rest) {
        if (rest.isEmpty()) return true;
        char first = rest.charAt(0);
        if (Character.isDigit(first) || first == '(' || first == '-' || first == '#' || first == ':') return true;
        return rest.startsWith("display") || rest.startsWith("monitor") || rest.startsWith("screen")
                || rest.startsWith("primary") || rest.startsWith("secondary") || rest.startsWith("only")
                || rest.startsWith("mode") || rest.startsWith("session") || rest.startsWith("stream");
    }
}

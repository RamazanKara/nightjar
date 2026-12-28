package com.limelight.binding.video;

import java.util.regex.Matcher;
import java.util.regex.Pattern;

/**
 * Decisions about TCL TV firmware that change how the stream keeps its picture on screen.
 *
 * <p>Ported from pabragin/moonlight-tcl (Pavel Bragin, GPL-3.0):
 * {@code isTclFirmwareWithExitFreeze()} and {@code isTclG15WithCorruptGameMode()} in
 * {@code app/src/main/java/com/limelight/preferences/PreferenceConfiguration.java}
 * (commits 55163275, 1a94a069, fb46b35c, 278c6881). Changed for Nightjar: an unreadable or
 * unrecognised version keeps the layer that Nightjar uses today, and an unreadable G15 version
 * keeps today's minimal-post-processing request.
 */
public final class TclTvPolicy {
    private static final Pattern LF1V = Pattern.compile("LF1V(\\d+)(?:\\.(\\d+))?");

    private TclTvPolicy() {}

    /**
     * Whether TCL's MediaTek composer fix is missing, so the transparent layer over the video
     * must stay from the stream's start. Fixed in T653T01/0012T01 V655 and T653T02/0012T02
     * V339; a version that cannot be read or names another platform keeps the layer.
     */
    public static boolean keepsCompositorLayer(String softwareVersion) {
        String sw = softwareVersion == null ? "" : softwareVersion;
        long fixedIn;
        if (sw.contains("T653T02") || sw.contains("0012T02")) {
            fixedIn = 339;
        } else if (sw.contains("T653T01") || sw.contains("0012T01")) {
            fixedIn = 655;
        } else {
            return true;
        }
        Matcher m = LF1V.matcher(sw);
        if (!m.find()) {
            return true;
        }
        try {
            return Long.parseLong(m.group(1)) < fixedIn;
        } catch (NumberFormatException e) {
            return true;
        }
    }

    /**
     * Whether the TV's game mode (minimal post-processing / ALLM) corrupts pictures above
     * 1080p. This is TCL's G15 platform (Realtek, firmware 0016T01 or board 6748) before
     * V048.000462; an unreadable version keeps today's request.
     */
    public static boolean disablesMinimalPostProcessing(String softwareVersion, String hardware, String board) {
        String sw = softwareVersion == null ? "" : softwareVersion;
        String hw = hardware == null ? "" : hardware;
        String brd = board == null ? "" : board;
        boolean g15 = sw.contains("0016T01") || sw.contains("6748")
                || hw.contains("6748") || brd.contains("6748");
        if (!g15) {
            return false;
        }
        Matcher m = LF1V.matcher(sw);
        if (!m.find()) {
            return false;
        }
        try {
            long major = Long.parseLong(m.group(1));
            long build = m.group(2) != null ? Long.parseLong(m.group(2)) : Long.MAX_VALUE;
            return major < 48 || (major == 48 && build < 462);
        } catch (NumberFormatException e) {
            return false;
        }
    }

    /** TCL's firmware version, e.g. "V8-T653T01-LF1V667"; empty when unreadable. */
    public static String readSoftwareVersion() {
        try {
            Class<?> sp = Class.forName("android.os.SystemProperties");
            Object value = sp.getMethod("get", String.class, String.class)
                    .invoke(null, "persist.software.version_id", "");
            return value != null ? value.toString().trim() : "";
        } catch (Throwable t) {
            return "";
        }
    }
}

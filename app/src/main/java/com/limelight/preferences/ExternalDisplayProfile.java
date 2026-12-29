/** The optional profile for a wired display, and a manual pick for just this connection. */
package com.limelight.preferences;

import android.content.Context;
import android.hardware.display.DisplayManager;
import android.view.Display;

import com.limelight.nvstream.jni.NightjarPolicyJni;

final class ExternalDisplayProfile {
    // The SDK exposes presentation displays but hides Display.getType(). Accept only a known
    // wired type in Android's DisplayInfo, never a guess based on a user-editable display name.
    private static boolean wired(Display display) {
        String info = display.toString();
        int at = info.lastIndexOf(", type ");
        return at >= 0 && (info.startsWith(", type HDMI,", at) || info.startsWith(", type EXTERNAL,", at));
    }

    private static int manualDisplay = Display.INVALID_DISPLAY;
    private static String manualProfile;

    private ExternalDisplayProfile() {}

    static int connected(Context context) {
        DisplayManager manager = context.getSystemService(DisplayManager.class);
        if (manager != null) {
            for (Display display : manager.getDisplays(DisplayManager.DISPLAY_CATEGORY_PRESENTATION)) {
                if (display.getDisplayId() != Display.DEFAULT_DISPLAY && display.isValid()
                        && (display.getFlags() & Display.FLAG_PRIVATE) == 0
                        && wired(display)) {
                    return display.getDisplayId();
                }
            }
        }
        return Display.INVALID_DISPLAY;
    }

    static synchronized void choose(int display, String id) {
        manualDisplay = display;
        manualProfile = id;
    }

    static synchronized void clear() {
        choose(Display.INVALID_DISPLAY, null);
    }

    static synchronized String selected(int display, StreamProfiles.Snapshot profiles) {
        if (display != manualDisplay || (manualProfile != null && !profiles.exists(manualProfile))) clear();
        String session = manualDisplay == Display.INVALID_DISPLAY ? "\"connected\"" :
                "{\"manual\":" + (manualProfile == null ? "null" : StreamLayers.quote(manualProfile)) + "}";
        return StreamLayers.profileOf(NightjarPolicyJni.displayProfile("{\"external\":"
                + StreamLayers.quote(profiles.externalId) + ",\"session\":" + session + "}"));
    }
}

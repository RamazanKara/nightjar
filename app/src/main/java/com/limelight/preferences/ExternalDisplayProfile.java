/** The optional profile for a wired display, and a manual pick for just this connection. */
package com.limelight.preferences;

import android.content.Context;
import android.hardware.display.DeviceProductInfo;
import android.hardware.display.DisplayManager;
import android.os.Build;
import android.view.Display;

import com.limelight.nvstream.jni.NightjarPolicyJni;

import java.util.Locale;

final class ExternalDisplayProfile {
    private static boolean wired(Display display) {
        if (display == null || display.getDisplayId() == Display.DEFAULT_DISPLAY || !display.isValid()
                || (display.getFlags() & Display.FLAG_PRIVATE) != 0 || StreamScreen.ownPanel(display)) return false;
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.S) {
            DeviceProductInfo product = display.getDeviceProductInfo();
            return product != null && product.getConnectionToSinkType() != DeviceProductInfo.CONNECTION_TO_SINK_BUILT_IN;
        }
        if (Build.VERSION.SDK_INT == Build.VERSION_CODES.R) {
            // Android 11 hides the display type and has no public sink API. Require a recognizable
            // wired output name. Unidentified presentations are left to the per-screen rule.
            String name = display.getName();
            if (name == null) return false;
            name = name.toLowerCase(Locale.ROOT);
            if (name.contains("virtual") || name.contains("wireless") || name.contains("cast")
                    || name.contains("wi-fi") || name.contains("wifi") || name.contains("smart view")) return false;
            return name.contains("hdmi") || name.contains("displayport") || name.contains("display port")
                    || name.contains("usb-c") || name.contains("samsung dex") || name.equals("dex");
        }
        // Only through Android 10 does DisplayInfo expose its type to ordinary apps.
        String info = display.toString();
        int at = info.lastIndexOf(", type ");
        return at >= 0 && (info.startsWith(", type HDMI,", at) || info.startsWith(", type EXTERNAL,", at));
    }

    private static int manualDisplay = Display.INVALID_DISPLAY;
    private static String manualProfile;

    private ExternalDisplayProfile() {}

    static int connected(Context context) {
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.R) {
            try {
                Display current = context.getDisplay();
                if (wired(current)) return current.getDisplayId(); // Desktop mode need not be a presentation.
            } catch (UnsupportedOperationException ignored) {
                // Application contexts have no window.
            }
        }
        DisplayManager manager = context.getSystemService(DisplayManager.class);
        if (manager != null) {
            for (Display display : manager.getDisplays(DisplayManager.DISPLAY_CATEGORY_PRESENTATION)) {
                if (wired(display)) return display.getDisplayId();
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

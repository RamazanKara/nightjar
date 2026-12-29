/** Device visibility belongs to this installation, including PCs known only through discovery. */
package com.limelight.computers;

import android.content.Context;
import android.content.SharedPreferences;

import java.util.Collections;
import java.util.HashSet;
import java.util.Set;

public final class HiddenDevices {
    private HiddenDevices() {}

    private static SharedPreferences prefs(Context context) {
        return context.getSharedPreferences("HiddenDevices", Context.MODE_PRIVATE);
    }

    public static Set<String> keys(Context context) {
        return prefs(context).getStringSet("hosts", Collections.emptySet());
    }

    public static void set(Context context, String key, boolean hidden) {
        if (key == null || key.isEmpty()) return;
        Set<String> keys = new HashSet<>(keys(context));
        if (hidden) keys.add(key);
        else keys.remove(key);
        prefs(context).edit().putStringSet("hosts", keys).apply();
    }
}

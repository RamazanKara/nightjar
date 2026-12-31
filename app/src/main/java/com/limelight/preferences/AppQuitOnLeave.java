package com.limelight.preferences;

import android.content.Context;
import android.content.SharedPreferences;

import java.util.HashSet;
import java.util.Set;

/**
 * The games, per PC, whose stream quits them on the PC when the player leaves it. A game is kept
 * under its UUID and its numeric ID: hosts that report UUIDs are matched by UUID, others by ID.
 */
public final class AppQuitOnLeave {
    static final String PREFERENCES = "AppQuitOnLeave";

    private AppQuitOnLeave() {}

    static Set<String> keys(String appUuid, int appId) {
        Set<String> keys = new HashSet<>();
        if (appUuid != null && !appUuid.isEmpty()) {
            keys.add("uuid:" + appUuid);
            // Since 8.0.2: which ID was written with the UUID.
            if (appId > 0) keys.add(both(appUuid) + appId);
        }
        if (appId > 0) keys.add("id:" + appId);
        return keys;
    }

    private static String both(String appUuid) {
        return "both:" + appUuid + ":";
    }

    /** The IDs {@code stored} says were written together with {@code uuid}. */
    private static Set<String> writtenWith(Set<String> stored, String uuid) {
        String prefix = both(uuid);
        Set<String> ids = new HashSet<>();
        for (String key : stored) {
            if (key.regionMatches(true, 0, prefix, 0, prefix.length())) ids.add(key.substring(prefix.length()));
        }
        return ids;
    }

    static boolean contains(Set<String> stored, String appUuid, int appId) {
        if (stored == null) return false;
        // An ID can be reused for another game on hosts with UUIDs, so a known UUID decides alone.
        if (appUuid != null && !appUuid.isEmpty()) return stored.contains("uuid:" + appUuid);
        return appId > 0 && stored.contains("id:" + appId);
    }

    /**
     * As above for a game of a native library, which has no {@code appUuid}: {@code stableId} is the UUID then. Such a
     * host derives an ID from the game's UUID and cover, so the ID is never another game's and counts by itself. The
     * UUID counts without it, after a new cover changed the ID, only while the ID written with it is still there: up to
     * 8.0.1 the game's page switched off the ID alone and left the UUID behind.
     */
    static boolean contains(Set<String> stored, String appUuid, String stableId, int appId) {
        if (stored == null || appUuid != null && !appUuid.isEmpty() || stableId == null || stableId.isEmpty()
                || contains(stored, null, appId)) {
            return contains(stored, appUuid, appId);
        }
        boolean uuid = false;
        for (String key : stored) uuid |= key.equalsIgnoreCase("uuid:" + stableId);
        if (uuid) {
            for (String id : writtenWith(stored, stableId)) if (stored.contains("id:" + id)) return true;
        }
        return false;
    }

    static Set<String> with(Set<String> stored, String appUuid, int appId, boolean enabled) {
        Set<String> next = stored == null ? new HashSet<>() : new HashSet<>(stored);
        if (enabled) {
            next.addAll(keys(appUuid, appId));
            return next;
        }
        next.removeAll(keys(appUuid, appId));
        if (stored != null && appUuid != null && !appUuid.isEmpty()) {
            // The game's earlier IDs too: an old cover that returns brings its ID back.
            for (String id : writtenWith(stored, appUuid)) next.remove("id:" + id);
            next.removeIf(key -> key.regionMatches(true, 0, both(appUuid), 0, both(appUuid).length()));
        }
        return next;
    }

    private static SharedPreferences prefs(Context context) {
        return context.getSharedPreferences(PREFERENCES, Context.MODE_PRIVATE);
    }

    public static boolean isEnabled(Context context, String pcUuid, String appUuid, int appId) {
        return pcUuid != null && contains(prefs(context).getStringSet(pcUuid, null), appUuid, appId);
    }

    public static boolean isEnabled(Context context, String pcUuid, String appUuid, String stableId, int appId) {
        return pcUuid != null && contains(prefs(context).getStringSet(pcUuid, null), appUuid, stableId, appId);
    }

    /**
     * Makes what a native library's game page shows hold for a start from the PC's list, which goes by the UUID alone:
     * a choice kept under the ID is written under the UUID too, and a UUID 8.0.1's page left behind is cleared.
     */
    public static void adoptIdOnly(Context context, String pcUuid, String appUuid, int appId) {
        if (appUuid == null || appUuid.isEmpty()) return;
        if (isEnabled(context, pcUuid, null, appId)) {
            setEnabled(context, pcUuid, appUuid, appId, true);
        } else if (isEnabled(context, pcUuid, appUuid, appId) && !isEnabled(context, pcUuid, null, appUuid, appId)) {
            setEnabled(context, pcUuid, appUuid, appId, false);
        }
    }

    public static void setEnabled(Context context, String pcUuid, String appUuid, int appId, boolean enabled) {
        if (pcUuid == null) return;
        Set<String> next = with(prefs(context).getStringSet(pcUuid, null), appUuid, appId, enabled);
        SharedPreferences.Editor editor = prefs(context).edit();
        if (next.isEmpty()) editor.remove(pcUuid);
        else editor.putStringSet(pcUuid, next);
        editor.apply();
    }

    public static void forget(Context context, String pcUuid) {
        if (pcUuid != null) prefs(context).edit().remove(pcUuid).apply();
    }
}

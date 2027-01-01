package com.limelight.preferences;

import android.content.Context;
import android.content.SharedPreferences;

import com.limelight.nvstream.http.NvApp;

import java.util.ArrayList;
import java.util.List;
import java.util.Map;

/**
 * One game's own stream values, per PC: the layer above the PC's values. Stored like
 * {@link AppQuitOnLeave}: under the game's UUID and its numeric ID; a known UUID decides alone.
 */
public final class AppStreamSettings {
    static final String PREFERENCES = "AppStreamSettings";

    private AppStreamSettings() {}

    /** Monitor and Resume share one local profile. Never write it under the generic Resume tile ID. */
    public static String profileUuid(NvApp app) {
        return app.getRole() == NvApp.Role.REMOTE_MONITOR ? "role:remote-monitor" : app.getAppUuid();
    }

    public static int profileId(NvApp app) {
        return app.getRole() == NvApp.Role.REMOTE_MONITOR ? 0 : app.getAppId();
    }

    /**
     * Native library {@code install_id} fallback when {@code app.getAppUuid()} is empty (Home launches on
     * native hosts). Empty for Remote Monitor so it stays on its shared key.
     */
    public static String profileStableId(NvApp app) {
        return app.getRole() == NvApp.Role.REMOTE_MONITOR ? "" : app.getStableId();
    }

    static List<String> keys(String pcUuid, String appUuid, int appId) {
        List<String> keys = new ArrayList<>();
        if (appUuid != null && !appUuid.isEmpty()) keys.add(pcUuid + "/uuid:" + appUuid);
        if (appId > 0) keys.add(pcUuid + "/id:" + appId);
        return keys;
    }

    static String lookupKey(String pcUuid, String appUuid, int appId) {
        if (appUuid != null && !appUuid.isEmpty()) return pcUuid + "/uuid:" + appUuid;
        return appId > 0 ? pcUuid + "/id:" + appId : null;
    }

    private static SharedPreferences prefs(Context context) {
        return context.getSharedPreferences(PREFERENCES, Context.MODE_PRIVATE);
    }

    /** Kept beside a game's overrides, never inside the values sent to another device. */
    private static final String PROFILE = "profile/";

    public static boolean localChoice(String key) {
        return key.startsWith(PROFILE);
    }

    public static String profile(Context context, String pcUuid, String appUuid, String stableId, int appId) {
        return profile(context, pcUuid, appUuid, stableId, appId, null, StreamProfiles.saved(context));
    }

    /** The PC can reassign a number. Only a shortcut with the same game title can use it. */
    private static String numbered(String pc, int id, String title) {
        return id > 0 && !android.text.TextUtils.isEmpty(title) ? pc + "/id:" + id + ":" + title : null;
    }

    public static String profile(Context context, String pcUuid, String appUuid, String stableId, int appId,
                                 String title, StreamProfiles.Snapshot profiles) {
        if (pcUuid == null) return null;
        String uuid = android.text.TextUtils.isEmpty(appUuid) ? stableId : appUuid;
        String pc = PROFILE + pcUuid;
        String key = android.text.TextUtils.isEmpty(uuid) ? numbered(pc, appId, title) : lookupKey(pc, uuid, 0);
        String[] parts = key == null ? null : choice(prefs(context).getString(key, null));
        return parts != null && parts[2].equals(profiles.names.get(parts[0])) ? parts[0] : null;
    }

    // Numeric profile ID and game UUID are single lines. The rest is the saved name,
    // so even a name containing a newline stays intact. A bare ID cannot prove identity.
    private static String[] choice(Object value) {
        if (!(value instanceof String)) return null;
        String[] parts = ((String) value).split("\n", 3);
        return parts.length == 3 ? parts : null;
    }

    public static void chooseProfile(Context context, String pcUuid, String uuid, int id, String title, String profile) {
        String name = profile == null ? null : StreamProfiles.saved(context).names.get(profile);
        SharedPreferences store = prefs(context);
        SharedPreferences.Editor editor = store.edit();
        String pc = PROFILE + pcUuid;
        String number = numbered(pc, id, title);
        String[] previous = number == null ? null : choice(store.getString(number, null));
        String owner = uuid == null ? "" : uuid;
        if (owner.isEmpty() && previous != null) owner = previous[1];
        // Remove all the owner's earlier numbers, plus a matching number-only choice
        // made before the game had a UUID.
        if (!owner.isEmpty()) {
            for (Map.Entry<String, ?> entry : store.getAll().entrySet()) {
                if (!entry.getKey().startsWith(pc + "/id:")) continue;
                String[] old = choice(entry.getValue());
                if (old != null && owner.equals(old[1])) editor.remove(entry.getKey());
            }
            editor.remove(lookupKey(pc, owner, 0));
        }
        if (previous != null && previous[1].isEmpty()) editor.remove(number);
        if (name != null) {
            String saved = profile + "\n" + owner + "\n" + name;
            if (!owner.isEmpty()) editor.putString(lookupKey(pc, owner, 0), saved);
            if (number != null) editor.putString(number, saved);
        }
        editor.apply();
    }

    static void renameProfile(Context context, String id, String before, String after) {
        SharedPreferences store = prefs(context);
        SharedPreferences.Editor editor = store.edit();
        for (Map.Entry<String, ?> entry : store.getAll().entrySet()) {
            if (!localChoice(entry.getKey())) continue;
            String[] old = choice(entry.getValue());
            if (old != null && id.equals(old[0]) && before.equals(old[2])) {
                editor.putString(entry.getKey(), id + "\n" + old[1] + "\n" + after);
            }
        }
        editor.apply();
    }

    /** The stored values, unread, or null when the game has none. */
    public static String raw(Context context, String pcUuid, String appUuid, int appId) {
        return raw(context, pcUuid, appUuid, null, appId);
    }

    /**
     * Like {@link #raw(Context, String, String, int)}, also checking {@code pcUuid/uuid:<stableId>}
     * when {@code appUuid} is empty (Home launches on native hosts) and falling back to
     * {@code pcUuid/id:<appId>} when no UUID entry exists (for host apps without an explicit UUID in
     * {@code apps.json}, where {@code install_id} is a synthesized v5 UUID).
     */
    public static String raw(Context context, String pcUuid, String appUuid, String stableId, int appId) {
        if (pcUuid == null) return null;
        SharedPreferences prefs = prefs(context);
        String key = storedKey(prefs, pcUuid, appUuid, stableId, appId);
        String value = key == null ? null : prefs.getString(key, null);
        return value == null || value.isEmpty() ? null : value;
    }

    /** Where {@code prefs}, stored like this class's, has the game's entry; null when nothing identifies the game. */
    static String storedKey(SharedPreferences prefs, String pcUuid, String appUuid, String stableId, int appId) {
        if ((appUuid == null || appUuid.isEmpty()) && stableId != null && !stableId.isEmpty()) {
            String stableKey = pcUuid + "/uuid:" + stableId;
            if (prefs.contains(stableKey)) return stableKey;
        }
        return lookupKey(pcUuid, appUuid, appId);
    }

    /** The game's values; skips only corrupt fields so one bad entry does not wipe the rest. */
    public static HostStreamProfile load(Context context, String pcUuid, String appUuid, int appId) {
        String raw = raw(context, pcUuid, appUuid, appId);
        return raw == null ? new HostStreamProfile() : HostStreamProfile.deserializeLenient(raw);
    }

    static void clearVideoOverrides(Context context, String pcUuid) {
        SharedPreferences prefs = prefs(context);
        SharedPreferences.Editor editor = prefs.edit();
        String prefix = pcUuid == null ? null : pcUuid + "/";
        boolean touched = false;
        for (Map.Entry<String, ?> entry : prefs.getAll().entrySet()) {
            String key = entry.getKey();
            Object val = entry.getValue();
            if (localChoice(key) || !(val instanceof String)) continue;
            if (prefix != null && !key.startsWith(prefix)) continue;
            HostStreamProfile profile = HostStreamProfile.deserializeLenient((String) val);
            if (!profile.clearVideoCrashFields()) continue;
            if (profile.isEmpty()) editor.remove(key);
            else editor.putString(key, profile.serialize());
            touched = true;
        }
        if (touched) editor.apply();
    }

    /**
     * Up to 8.0.1 a game's page saved a native library's game under its numeric ID alone, where a start from the PC's
     * list does not look. Copies that value to the UUID once. Such a host derives an ID from the game's UUID and cover,
     * so it is never another game's.
     */
    public static void adoptIdOnly(Context context, String pcUuid, String appUuid, int appId) {
        if (pcUuid == null || appUuid == null || appUuid.isEmpty() || appId <= 0) return;
        ControllerMapLayers.adoptIdOnly(context, pcUuid, appUuid, appId);
        SharedPreferences prefs = prefs(context);
        String own = prefs.getString(pcUuid + "/id:" + appId, null);
        if (own == null || prefs.contains(pcUuid + "/uuid:" + appUuid)) return;
        prefs.edit().putString(pcUuid + "/uuid:" + appUuid, own).apply();
    }

    public static void save(Context context, String pcUuid, String appUuid, int appId, HostStreamProfile values) {
        if (pcUuid == null) return;
        SharedPreferences prefs = prefs(context);
        SharedPreferences.Editor editor = prefs.edit();
        for (String key : keys(pcUuid, appUuid, appId)) {
            // The game's ID changes with its cover, so an old ID's entry may stay. The empty UUID entry says it was reset.
            if (!values.isEmpty()) editor.putString(key, values.serialize());
            else if (key.startsWith(pcUuid + "/uuid:") && prefs.contains(key)) editor.putString(key, "");
            else editor.remove(key);
        }
        editor.apply();
    }

    /** Changes the bitrate among the values a start of {@code app} reads, where it reads them; nothing without any. */
    static void saveBitrate(Context context, String pcUuid, NvApp app, int kbps) {
        String uuid = profileUuid(app), stableId = profileStableId(app);
        String raw = raw(context, pcUuid, uuid, stableId, profileId(app));
        if (raw == null) return;
        HostStreamProfile values = HostStreamProfile.deserializeLenient(raw);
        values.bitrate = kbps;
        String stableKey = pcUuid + "/uuid:" + stableId;
        if ((uuid == null || uuid.isEmpty()) && prefs(context).contains(stableKey)) {
            prefs(context).edit().putString(stableKey, values.serialize()).apply();
        } else {
            save(context, pcUuid, uuid, profileId(app), values);
        }
    }

    public static void forget(Context context, String pcUuid) {
        if (pcUuid == null) return;
        SharedPreferences prefs = prefs(context);
        SharedPreferences.Editor editor = prefs.edit();
        for (String key : prefs.getAll().keySet()) {
            if (key.startsWith(pcUuid + "/") || key.startsWith(PROFILE + pcUuid + "/")) editor.remove(key);
        }
        editor.apply();
    }
}

/** Device-local plugin choice and startup guard. Trials only live in the launcher. */
package com.limelight.ui;

import android.content.Context;
import android.content.SharedPreferences;

import org.json.JSONException;
import org.json.JSONObject;

public final class PluginStore {
    public static final String STORE = "NightjarLook";
    public static final String GUARD = "guard";
    private static final String SAVED = "saved";
    private static final String LIBRARY = "library";

    private PluginStore() {}

    private static SharedPreferences prefs(Context context) {
        return context.getSharedPreferences(STORE, Context.MODE_PRIVATE);
    }

    private static JSONObject object(SharedPreferences prefs, String key) {
        try {
            String text = prefs.getString(key, null);
            if (text != null && text.length() <= 1024) return new JSONObject(text);
        } catch (ClassCastException | JSONException ignored) {
            // A damaged record is never required to start the app.
        }
        return new JSONObject();
    }

    public static JSONObject read(Context context) {
        SharedPreferences prefs = prefs(context);
        try {
            return new JSONObject().put(SAVED, object(prefs, SAVED)).put(GUARD, object(prefs, GUARD));
        } catch (JSONException ignored) {
            return new JSONObject();
        }
    }

    /** Commit the guard before the first plugin frame, even when the choice is unchanged. */
    public static boolean write(Context context, JSONObject state) {
        JSONObject saved = state.optJSONObject(SAVED);
        JSONObject guard = state.optJSONObject(GUARD);
        if (saved == null || guard == null) return false;
        return prefs(context).edit().putString(SAVED, saved.toString()).putString(GUARD, guard.toString()).commit();
    }

    public static String library(Context context) {
        try {
            String value = prefs(context).getString(LIBRARY, null);
            return valid(value) ? value : null;
        } catch (ClassCastException ignored) {
            return null;
        }
    }

    private static boolean valid(String value) {
        return "rows".equals(value) || "grid".equals(value) || "list".equals(value);
    }

    public static boolean saveLibrary(Context context, String value) {
        if (value != null && !valid(value)) return false;
        return prefs(context).edit().putString(LIBRARY, value).commit();
    }
}

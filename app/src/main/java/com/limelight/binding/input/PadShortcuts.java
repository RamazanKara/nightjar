package com.limelight.binding.input;

import android.content.Context;
import android.content.SharedPreferences;
import android.preference.PreferenceManager;

import com.limelight.LimeLog;
import com.limelight.R;
import com.limelight.nvstream.jni.NightjarInputJni;

import org.json.JSONArray;
import org.json.JSONException;
import org.json.JSONObject;

import java.util.List;

/**
 * Which controller combo (Select and one more button) sends which of the {@link KeyboardShortcuts} during a stream
 * (nightjar#381). It is this device's own setting, kept apart from the shortcut file both apps share, and tied to a
 * shortcut's ID and keys: nightjar-policy's {@code shortcuts::pad} decides which ones still hold.
 */
public final class PadShortcuts {
    /** Left out of the app's backup: a combo belongs to the controller in this device's hands. */
    public static final String PREF = "controller_shortcut_combos";
    /** Select with X, B, A and the D-pad's up, down, left and right, as {@code pad_shortcut::Combo::ALL} orders them. */
    public static final int COUNT = 7;
    public static final int NONE = -1;
    private static final int FIRST_DIRECTION = 3;
    private static final int[] DIRECTIONS = {
            R.string.pad_dpad_up, R.string.pad_dpad_down, R.string.pad_dpad_left, R.string.pad_dpad_right};

    private PadShortcuts() { }

    /** The combos a stream listens for, and the keys each one sends. */
    static final class Table {
        static final Table EMPTY = new Table();
        final KeyboardShortcuts.Shortcut[] shortcuts = new KeyboardShortcuts.Shortcut[COUNT];
        /** A bit for each combo in use; 0 leaves the controllers' input untouched. */
        int assigned;
    }

    static Table load(Context context) {
        // Nothing was ever assigned: no parsing on the way into a stream.
        if (!preferences(context).contains(PREF)) return Table.EMPTY;
        List<KeyboardShortcuts.Shortcut> shortcuts = KeyboardShortcuts.load(context);
        String[] owners = owners(context, shortcuts);
        Table table = new Table();
        for (int combo = 0; combo < COUNT; combo++) {
            for (KeyboardShortcuts.Shortcut shortcut : shortcuts) {
                if (!shortcut.id.equals(owners[combo])) continue;
                table.shortcuts[combo] = shortcut;
                table.assigned |= 1 << combo;
            }
        }
        return table;
    }

    /** Each combo's shortcut ID, or null for one that is free. */
    public static String[] owners(Context context, List<KeyboardShortcuts.Shortcut> shortcuts) {
        return ownersOf(change(preferences(context).getString(PREF, ""), shortcuts, null, NONE));
    }

    /** The combo of the shortcut {@code id}, or {@link #NONE}. */
    public static int comboOf(String[] owners, String id) {
        for (int combo = 0; combo < COUNT; combo++) if (id != null && id.equals(owners[combo])) return combo;
        return NONE;
    }

    /** Gives the saved shortcut {@code id} a combo, or none; false when another shortcut has it. */
    public static boolean assign(Context context, String id, int combo) {
        SharedPreferences preferences = preferences(context);
        JSONObject answer = change(preferences.getString(PREF, ""), KeyboardShortcuts.load(context), id, combo);
        if (answer == null || !answer.optBoolean("ok")) return false;
        SharedPreferences.Editor editor = preferences.edit();
        put(editor, answer);
        editor.apply();
        return true;
    }

    /** With the saved shortcuts about to become {@code shortcuts}: drops the combos of those gone or with other keys. */
    static void keepFitting(SharedPreferences preferences, SharedPreferences.Editor editor,
                            List<KeyboardShortcuts.Shortcut> shortcuts) {
        String text = preferences.getString(PREF, null);
        if (text == null) return;
        JSONObject answer = change(text, shortcuts, null, NONE);
        if (answer != null) put(editor, answer);
    }

    /** An imported list replaces every shortcut, so no combo stays, even for an ID and keys that happen to match. */
    public static void clear(Context context) {
        preferences(context).edit().remove(PREF).apply();
    }

    /** {@code Select+X} as a controller of this USB vendor labels its buttons. */
    public static String label(Context context, int combo, int vendor) {
        String direction = combo < FIRST_DIRECTION ? "" : context.getString(DIRECTIONS[combo - FIRST_DIRECTION]);
        String label = NightjarInputJni.padShortcutLabel(combo, vendor, direction);
        return label == null ? "" : label;
    }

    private static SharedPreferences preferences(Context context) {
        return PreferenceManager.getDefaultSharedPreferences(context);
    }

    private static void put(SharedPreferences.Editor editor, JSONObject answer) {
        if (answer.isNull("text")) editor.remove(PREF);
        else editor.putString(PREF, answer.optString("text"));
    }

    private static String[] ownersOf(JSONObject answer) {
        String[] owners = new String[COUNT];
        JSONArray list = answer == null ? null : answer.optJSONArray("owners");
        for (int i = 0; list != null && i < COUNT; i++) owners[i] = list.isNull(i) ? null : list.optString(i, null);
        return owners;
    }

    private static JSONObject change(String text, List<KeyboardShortcuts.Shortcut> shortcuts, String id, int combo) {
        try {
            JSONArray saved = new JSONArray();
            for (KeyboardShortcuts.Shortcut shortcut : shortcuts) {
                JSONArray keys = shortcut.bindingKeys();
                saved.put(new JSONObject().put("id", shortcut.id).put("keys", keys));
            }
            return new JSONObject(NightjarInputJni.padShortcutAssignments(text, saved.toString(), id, combo));
        } catch (JSONException e) {
            LimeLog.warning("Controller combos unreadable: " + e.getMessage());
            return null;
        }
    }
}

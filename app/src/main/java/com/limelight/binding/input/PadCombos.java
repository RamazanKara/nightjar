package com.limelight.binding.input;

import android.content.Context;
import android.content.SharedPreferences;
import android.preference.PreferenceManager;

import com.limelight.LimeLog;
import com.limelight.nvstream.jni.NightjarInputJni;

import org.json.JSONArray;
import org.json.JSONException;
import org.json.JSONObject;

import java.util.ArrayList;
import java.util.Collections;
import java.util.List;

/**
 * User-defined controller button combinations that hold Guide, Quick Access or another controller button on the PC
 * during a stream (nightjar#471). Shared Rust policy ({@code nightjar_policy::controller::pad_combo}) owns parsing,
 * validation against reserved combos, formatting, and the runtime gate.
 */
public final class PadCombos {
    /** SharedPreferences key matching {@code settings.d/04-input-controller.toml}. */
    public static final String PREF = "controller_button_combos";
    static final int[] EMPTY_RULES = new int[0];

    private PadCombos() { }

    /** One saved combination for display and live testing in the settings UI. */
    public static final class Entry {
        public final int buttons;
        public final String buttonsLabel;
        public final int targetIndex;
        public final int targetFlag;
        public final String targetLabel;
        public final boolean needsSteam;

        Entry(int buttons, String buttonsLabel, int targetIndex, int targetFlag,
              String targetLabel, boolean needsSteam) {
            this.buttons = buttons;
            this.buttonsLabel = buttonsLabel;
            this.targetIndex = targetIndex;
            this.targetFlag = targetFlag;
            this.targetLabel = targetLabel;
            this.needsSteam = needsSteam;
        }
    }

    /** One selectable target button in the "What the PC gets" picker. */
    public static final class TargetOption {
        public final int index;
        public final String label;
        public final boolean needsSteam;

        TargetOption(int index, String label, boolean needsSteam) {
            this.index = index;
            this.label = label;
            this.needsSteam = needsSteam;
        }
    }

    /** Result of listing, validating, adding or removing a combination. */
    public static final class EditResult {
        public final boolean ok;
        public final String error;
        public final String buttonsLabel;
        public final List<Entry> entries;
        public final List<TargetOption> targets;

        EditResult(boolean ok, String error, String buttonsLabel,
                   List<Entry> entries, List<TargetOption> targets) {
            this.ok = ok;
            this.error = error;
            this.buttonsLabel = buttonsLabel;
            this.entries = entries;
            this.targets = targets;
        }
    }

    /** Flat {@code [buttons, target, ...]} rule pairs for a stream; length 0 when none are saved. */
    static int[] loadRules(Context context) {
        String text = preferences(context).getString(PREF, null);
        if (text == null || text.isEmpty()) return EMPTY_RULES;
        int[] rules = NightjarInputJni.padComboRules(text);
        return rules == null ? EMPTY_RULES : rules;
    }

    /** True when the player has saved at least one combination (for Customized settings filter). */
    public static boolean isCustomized(SharedPreferences prefs) {
        String text = prefs.getString(PREF, null);
        if (text == null || text.trim().isEmpty()) return false;
        int[] rules = NightjarInputJni.padComboRules(text);
        return rules != null && rules.length > 0;
    }

    /** Lists the saved combinations and available target options for a controller vendor. */
    public static EditResult list(Context context, int vendor) {
        return runEdit(context, "list", 0, 0, -1, vendor, false);
    }

    /** Validates a candidate button mask against saved combinations and reserved shortcuts. */
    public static EditResult validate(Context context, int buttons, int vendor) {
        return runEdit(context, "validate", buttons, 0, -1, vendor, false);
    }

    /** Adds a combination and persists it if valid. */
    public static EditResult add(Context context, int buttons, int targetIndex, int vendor) {
        return runEdit(context, "add", buttons, targetIndex, -1, vendor, true);
    }

    /** Removes the combination at {@code index} and persists the updated list. */
    public static EditResult remove(Context context, int index, int vendor) {
        return runEdit(context, "remove", 0, 0, index, vendor, true);
    }

    /** Formats a physical Moonlight button mask in the controller's style. */
    public static String formatButtons(int mask, int vendor) {
        String text = NightjarInputJni.padComboFormat(mask, vendor);
        return text == null ? "" : text;
    }

    private static EditResult runEdit(Context context, String op, int buttons, int targetIndex,
                                      int removeIndex, int vendor, boolean save) {
        SharedPreferences prefs = preferences(context);
        String text = prefs.getString(PREF, "");
        String menuPref = prefs.getString(
                com.limelight.preferences.PreferenceConfiguration.GAMEPAD_MENU_COMBO_PREF_STRING,
                com.limelight.preferences.PreferenceConfiguration.DEFAULT_GAMEPAD_MENU_COMBO);
        String quitPref = prefs.getString(
                com.limelight.preferences.PreferenceConfiguration.GAMEPAD_QUIT_COMBO_PREF_STRING,
                com.limelight.preferences.PreferenceConfiguration.DEFAULT_GAMEPAD_QUIT_COMBO);
        int menuMask = NightjarInputJni.menuComboMask(menuPref, quitPref);
        int quitMask = NightjarInputJni.quitComboMask(quitPref);
        int shortcutMask = PadShortcuts.load(context).assigned;
        String raw = NightjarInputJni.padComboEdit(
                text, op, buttons, targetIndex, removeIndex,
                menuMask, 0, quitMask, shortcutMask, vendor);
        if (raw == null || raw.isEmpty()) {
            return new EditResult(false, null, "", Collections.emptyList(), Collections.emptyList());
        }
        try {
            JSONObject obj = new JSONObject(raw);
            boolean ok = obj.optBoolean("ok", false);
            if (save && ok) {
                SharedPreferences.Editor editor = prefs.edit();
                if (obj.isNull("text")) editor.remove(PREF);
                else editor.putString(PREF, obj.optString("text"));
                editor.apply();
            }
            String error = obj.isNull("error") ? null : obj.optString("error", null);
            String buttonsLabel = obj.optString("buttonsLabel", "");
            List<Entry> entries = new ArrayList<>();
            JSONArray entriesJson = obj.optJSONArray("entries");
            for (int i = 0; entriesJson != null && i < entriesJson.length(); i++) {
                JSONObject e = entriesJson.getJSONObject(i);
                entries.add(new Entry(
                        e.optInt("buttons", 0),
                        e.optString("buttonsLabel", ""),
                        e.optInt("target", 0),
                        e.optInt("targetFlag", 0),
                        e.optString("targetLabel", ""),
                        e.optBoolean("needsSteam", false)));
            }
            List<TargetOption> targets = new ArrayList<>();
            JSONArray targetsJson = obj.optJSONArray("targets");
            for (int i = 0; targetsJson != null && i < targetsJson.length(); i++) {
                JSONObject t = targetsJson.getJSONObject(i);
                targets.add(new TargetOption(
                        t.optInt("index", 0),
                        t.optString("label", ""),
                        t.optBoolean("needsSteam", false)));
            }
            return new EditResult(ok, error, buttonsLabel, entries, targets);
        } catch (JSONException e) {
            LimeLog.warning("Button combinations unreadable: " + e.getMessage());
            return new EditResult(false, null, "", Collections.emptyList(), Collections.emptyList());
        }
    }

    private static SharedPreferences preferences(Context context) {
        return PreferenceManager.getDefaultSharedPreferences(context);
    }
}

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

    /** One pickable button option in the "Pick buttons" list. */
    public static final class ButtonOption {
        public final int flag;
        public final String label;

        ButtonOption(int flag, String label) {
            this.flag = flag;
            this.label = label;
        }
    }

    /** Result of listing, validating, adding or removing a combination. */
    public static final class EditResult {
        public final boolean ok;
        public final String error;
        public final String buttonsLabel;
        public final List<Entry> entries;
        public final List<TargetOption> targets;
        public final List<ButtonOption> pickable;

        EditResult(boolean ok, String error, String buttonsLabel,
                   List<Entry> entries, List<TargetOption> targets, List<ButtonOption> pickable) {
            this.ok = ok;
            this.error = error;
            this.buttonsLabel = buttonsLabel;
            this.entries = entries;
            this.targets = targets;
            this.pickable = pickable;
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

    /** Detects the connected controller's paddle naming style (0 = neutral, 1 = Steam, 2 = Xbox Elite). */
    public static int paddleStyle(int vendor, int product, String name) {
        return NightjarInputJni.padComboPaddleStyle(vendor, product, name == null ? "" : name);
    }

    /** Lists the saved combinations, targets, and pickable buttons for a controller. */
    public static EditResult list(Context context, int vendor, int paddleStyle) {
        return runEdit(context, "list", 0, 0, -1, vendor, paddleStyle, false);
    }

    /** Validates a candidate button mask against saved combinations and reserved shortcuts. */
    public static EditResult validate(Context context, int buttons, int vendor, int paddleStyle) {
        return runEdit(context, "validate", buttons, 0, -1, vendor, paddleStyle, false);
    }

    /** Adds a combination and persists it if valid. */
    public static EditResult add(Context context, int buttons, int targetIndex, int vendor, int paddleStyle) {
        return runEdit(context, "add", buttons, targetIndex, -1, vendor, paddleStyle, true);
    }

    /** Removes the combination at {@code index} and persists the updated list. */
    public static EditResult remove(Context context, int index, int vendor, int paddleStyle) {
        return runEdit(context, "remove", 0, 0, index, vendor, paddleStyle, true);
    }

    /** Formats a physical Moonlight button mask in the controller's style and paddle naming. */
    public static String formatButtons(int mask, int vendor, int paddleStyle) {
        String text = NightjarInputJni.padComboFormat(mask, vendor, paddleStyle);
        return text == null ? "" : text;
    }

    /** Translates a policy refusal code into a localized string, falling back to {@code fallback}. */
    private static String localizedError(Context context, String code, String fallback) {
        if (code == null) return fallback;
        int res;
        switch (code) {
            case "too_few": res = com.limelight.R.string.pad_combos_err_too_few; break;
            case "too_many": res = com.limelight.R.string.pad_combos_err_too_many; break;
            case "list_full": res = com.limelight.R.string.pad_combos_err_list_full; break;
            case "duplicate": res = com.limelight.R.string.pad_combos_err_duplicate; break;
            case "menu_combo": res = com.limelight.R.string.pad_combos_err_menu_combo; break;
            case "quit_combo": res = com.limelight.R.string.pad_combos_err_quit_combo; break;
            case "keyboard_shortcut": res = com.limelight.R.string.pad_combos_err_keyboard_shortcut; break;
            default: return fallback;
        }
        return context.getString(res);
    }

    /** Translates a known English button/target label from Rust policy using Android string resources. */
    public static String localizeLabel(Context context, String raw) {
        if (raw == null || raw.isEmpty()) return "";
        if (raw.contains(" + ")) {
            String[] parts = raw.split(" \\+ ");
            StringBuilder sb = new StringBuilder();
            for (int i = 0; i < parts.length; i++) {
                if (i > 0) sb.append(" + ");
                sb.append(localizePart(context, parts[i]));
            }
            return sb.toString();
        }
        return localizePart(context, raw);
    }

    private static String localizePart(Context context, String part) {
        switch (part) {
            case "Quick Access": return context.getString(com.limelight.R.string.pad_combos_target_quick_access);
            case "Guide": return context.getString(com.limelight.R.string.pad_combos_btn_guide);
            case "D-pad up": return context.getString(com.limelight.R.string.pad_combos_btn_dpad_up);
            case "D-pad down": return context.getString(com.limelight.R.string.pad_combos_btn_dpad_down);
            case "D-pad left": return context.getString(com.limelight.R.string.pad_combos_btn_dpad_left);
            case "D-pad right": return context.getString(com.limelight.R.string.pad_combos_btn_dpad_right);
            case "Share / Misc": return context.getString(com.limelight.R.string.pad_combos_btn_misc);
            case "Touchpad click": return context.getString(com.limelight.R.string.pad_combos_btn_touchpad);
            case "Paddle 1": return context.getString(com.limelight.R.string.pad_combos_btn_paddle_1);
            case "Paddle 2": return context.getString(com.limelight.R.string.pad_combos_btn_paddle_2);
            case "Paddle 3": return context.getString(com.limelight.R.string.pad_combos_btn_paddle_3);
            case "Paddle 4": return context.getString(com.limelight.R.string.pad_combos_btn_paddle_4);
            default: return part;
        }
    }

    private static EditResult runEdit(Context context, String op, int buttons, int targetIndex,
                                      int removeIndex, int vendor, int paddleStyle, boolean save) {
        SharedPreferences prefs = preferences(context);
        String text = prefs.getString(PREF, "");
        com.limelight.preferences.PreferenceConfiguration cfg =
                com.limelight.preferences.PreferenceConfiguration.readPreferences(context);
        int menuMask = NightjarInputJni.menuComboMask(cfg.gamepadMenuCombo, cfg.gamepadQuitCombo);
        int quitMask = NightjarInputJni.quitComboMask(cfg.gamepadQuitCombo);
        int shortcutMask = PadShortcuts.load(context).assigned;
        String raw = NightjarInputJni.padComboEdit(
                text, op, buttons, targetIndex, removeIndex,
                menuMask, 0, quitMask, shortcutMask, vendor, paddleStyle);
        if (raw == null || raw.isEmpty()) {
            return new EditResult(false, null, "",
                    Collections.emptyList(), Collections.emptyList(), Collections.emptyList());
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
            String fallbackErr = obj.isNull("error") ? null : obj.optString("error", null);
            String errCode = obj.isNull("errorCode") ? null : obj.optString("errorCode", null);
            String error = localizedError(context, errCode, fallbackErr);
            String buttonsLabel = localizeLabel(context, obj.optString("buttonsLabel", ""));
            List<Entry> entries = new ArrayList<>();
            JSONArray entriesJson = obj.optJSONArray("entries");
            for (int i = 0; entriesJson != null && i < entriesJson.length(); i++) {
                JSONObject e = entriesJson.getJSONObject(i);
                entries.add(new Entry(
                        e.optInt("buttons", 0),
                        localizeLabel(context, e.optString("buttonsLabel", "")),
                        e.optInt("target", 0),
                        e.optInt("targetFlag", 0),
                        localizeLabel(context, e.optString("targetLabel", "")),
                        e.optBoolean("needsSteam", false)));
            }
            List<TargetOption> targets = new ArrayList<>();
            JSONArray targetsJson = obj.optJSONArray("targets");
            for (int i = 0; targetsJson != null && i < targetsJson.length(); i++) {
                JSONObject t = targetsJson.getJSONObject(i);
                targets.add(new TargetOption(
                        t.optInt("index", 0),
                        localizeLabel(context, t.optString("label", "")),
                        t.optBoolean("needsSteam", false)));
            }
            List<ButtonOption> pickable = new ArrayList<>();
            JSONArray pickableJson = obj.optJSONArray("pickable");
            for (int i = 0; pickableJson != null && i < pickableJson.length(); i++) {
                JSONObject p = pickableJson.getJSONObject(i);
                pickable.add(new ButtonOption(p.optInt("flag", 0), localizeLabel(context, p.optString("label", ""))));
            }
            return new EditResult(ok, error, buttonsLabel, entries, targets, pickable);
        } catch (JSONException e) {
            LimeLog.warning("Button combinations unreadable: " + e.getMessage());
            return new EditResult(false, null, "",
                    Collections.emptyList(), Collections.emptyList(), Collections.emptyList());
        }
    }

    private static SharedPreferences preferences(Context context) {
        return PreferenceManager.getDefaultSharedPreferences(context);
    }
}

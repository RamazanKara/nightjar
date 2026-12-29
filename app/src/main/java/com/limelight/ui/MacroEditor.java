/** A shortcut dialog's ordered chord fields. Drafts retain incomplete input across recreation. */
package com.limelight.ui;

import android.content.Context;
import android.os.Bundle;
import android.text.Editable;
import android.text.InputFilter;
import android.text.InputType;
import android.text.TextWatcher;
import android.view.View;
import android.widget.EditText;
import android.widget.LinearLayout;
import android.widget.TextView;

import com.google.android.material.button.MaterialButton;
import com.limelight.R;
import com.limelight.binding.input.KeyboardShortcuts;
import com.limelight.binding.input.TimedMacro;

import org.json.JSONArray;
import org.json.JSONException;
import org.json.JSONObject;

import java.util.ArrayList;
import java.util.Collections;
import java.util.List;

public final class MacroEditor {
    private final Context context;
    private final LinearLayout column;
    private final TextView summary;
    private final List<Step> rows = new ArrayList<>();
    private final Runnable changed;
    private final MaterialButton add;

    private final class Step {
        final EditText chord, hold, wait;
        final LinearLayout box = new LinearLayout(context);
        final WrapRow actions = new WrapRow(context);
        final TextView heading = new TextView(context);

        Step(String keys, String duration, String delay) {
            box.setOrientation(LinearLayout.VERTICAL);
            box.addView(heading, FieldLook.row(context));
            chord = field(R.string.keyboard_shortcuts_chord, keys, false);
            hold = field(R.string.macro_hold, duration, true);
            wait = field(R.string.macro_wait, delay, true);
            box.addView(actions, FieldLook.row(context));
        }

        EditText field(int hint, String text, boolean number) {
            EditText field = new EditText(context);
            field.setSingleLine(true);
            field.setHint(hint);
            field.setInputType(number ? InputType.TYPE_CLASS_NUMBER :
                    InputType.TYPE_CLASS_TEXT | InputType.TYPE_TEXT_FLAG_NO_SUGGESTIONS);
            field.setFilters(new InputFilter[] { new InputFilter.LengthFilter(number ? 5 : 256) });
            field.setText(text);
            if (number) {
                TextView label = new TextView(context);
                label.setText(hint);
                field.setId(View.generateViewId());
                label.setLabelFor(field.getId());
                box.addView(label, FieldLook.row(context));
            }
            FieldLook.add(box, field);
            field.addTextChangedListener(new TextWatcher() {
                @Override public void beforeTextChanged(CharSequence s, int start, int count, int after) { }
                @Override public void onTextChanged(CharSequence s, int start, int before, int count) { }
                @Override public void afterTextChanged(Editable s) { update(); }
            });
            return field;
        }

        void action(int label, int target) {
            actions.addView(button(label, () -> {
                int index = rows.indexOf(this);
                if (target < 0) rows.remove(index);
                else Collections.swap(rows, index, target);
                rebuild(target < 0 ? Math.min(index, rows.size() - 1) : target);
            }));
        }
    }

    private MaterialButton button(int label, Runnable click) {
        MaterialButton button = new MaterialButton(context, null, R.attr.nightjarButtonTonalStyle);
        button.setAllCaps(false);
        button.setText(label);
        button.setMinHeight(context.getResources().getDimensionPixelSize(R.dimen.touch_target));
        button.setOnClickListener(v -> click.run());
        return button;
    }

    public MacroEditor(LinearLayout parent, KeyboardShortcuts.Shortcut existing, Runnable changed) {
        this.changed = changed;
        context = parent.getContext();
        summary = new TextView(context);
        summary.setAccessibilityLiveRegion(View.ACCESSIBILITY_LIVE_REGION_POLITE);
        parent.addView(summary, FieldLook.row(context));
        column = new LinearLayout(context);
        column.setOrientation(LinearLayout.VERTICAL);
        parent.addView(column, FieldLook.row(context));
        add = button(R.string.macro_add, () -> {
            rows.add(new Step("", Integer.toString(TimedMacro.DEFAULT_HOLD), "0"));
            rebuild(rows.size() - 1);
        });
        parent.addView(add, FieldLook.row(context));
        TimedMacro macro = existing == null ? null : existing.macro;
        if (macro == null) {
            rows.add(new Step(existing == null ? "" : existing.summary(), Integer.toString(TimedMacro.CLASSIC_HOLD), "0"));
        } else {
            for (int i = 0; i < macro.size(); i++) rows.add(new Step(KeyboardShortcuts.format(macro.keys(i)),
                    Integer.toString(macro.hold(i)), Integer.toString(macro.delay(i))));
        }
        rebuild(-1);
    }

    /** Continue the stream picker draft, or reopen a saved sequence without flattening it. */
    static void editStream(LinearLayout group, KeyboardShortcuts.Shortcut existing, StreamMenu.Shortcuts shortcuts,
                           Runnable done, Runnable back, String draftName, List<String> draftKeys) {
        EditText name = new EditText(group.getContext());
        name.setSingleLine(true);
        name.setHint(R.string.keyboard_shortcuts_name);
        name.setText(draftName);
        FieldLook.add(group, name);
        MacroEditor editor = new MacroEditor(group, existing, () -> { });
        if (existing == null || existing.macro == null) {
            editor.firstChord().setText(String.join(" + ", draftKeys));
            editor.add.performClick();
        }
        group.addView(editor.button(R.string.keyboard_shortcuts_save, () -> {
            try {
                List<KeyboardShortcuts.Shortcut> saved = new ArrayList<>(shortcuts.saved());
                String label = name.getText().toString().trim();
                if (label.isEmpty()) label = editor.firstChord().getText().toString();
                if (existing == null) {
                    saved.add(editor.build(java.util.UUID.randomUUID().toString(), label));
                } else {
                    for (int i = 0; i < saved.size(); i++) {
                        if (saved.get(i).id.equals(existing.id)) {
                            saved.set(i, editor.build(existing.id, label));
                            break;
                        }
                    }
                }
                shortcuts.save(saved);
                done.run();
            } catch (IllegalArgumentException error) {
                editor.showError();
            }
        }));
        group.addView(editor.button(R.string.applist_menu_cancel, back));
        if (existing != null) {
            group.addView(editor.button(R.string.keyboard_shortcuts_delete, () -> {
                List<KeyboardShortcuts.Shortcut> saved = new ArrayList<>(shortcuts.saved());
                saved.removeIf(s -> s.id.equals(existing.id));
                shortcuts.save(saved);
                done.run();
            }));
        }
    }

    public EditText firstChord() { return rows.get(0).chord; }

    private void rebuild(int focus) {
        column.removeAllViews();
        for (int i = 0; i < rows.size(); i++) {
            Step row = rows.get(i);
            row.heading.setText(context.getString(R.string.macro_step, i + 1));
            row.heading.setVisibility(rows.size() == 1 ? View.GONE : View.VISIBLE);
            row.actions.removeAllViews();
            if (i > 0) row.action(R.string.keyboard_shortcuts_move_up, i - 1);
            if (i + 1 < rows.size()) row.action(R.string.keyboard_shortcuts_move_down, i + 1);
            if (rows.size() > 1) row.action(R.string.macro_remove, -1);
            column.addView(row.box);
        }
        add.setEnabled(rows.size() < TimedMacro.MAX_STEPS);
        if (focus >= 0) rows.get(focus).chord.requestFocus();
        update();
    }

    private void update() {
        StringBuilder text = new StringBuilder();
        for (Step row : rows) {
            if (text.length() != 0) text.append(" → ");
            text.append(row.chord.length() == 0 ? "…" : row.chord.getText());
            if (!"40".equals(row.hold.getText().toString())) text.append(" (").append(row.hold.getText()).append(" ms)");
            if (!"0".equals(row.wait.getText().toString())) text.append(" → ").append(row.wait.getText()).append(" ms");
        }
        summary.setText(text);
        summary.setVisibility(rows.size() == 1 ? View.GONE : View.VISIBLE);
        changed.run();
    }

    public void save(Bundle draft) {
        ArrayList<String> values = new ArrayList<>();
        for (Step row : rows) {
            values.add(row.chord.getText().toString());
            values.add(row.hold.getText().toString());
            values.add(row.wait.getText().toString());
        }
        draft.putStringArrayList("steps", values);
    }

    public void restore(Bundle draft) {
        List<String> values = draft.getStringArrayList("steps");
        if (values == null) return;
        rows.clear();
        for (int i = 0; i < values.size(); i += 3) rows.add(new Step(values.get(i), values.get(i + 1), values.get(i + 2)));
        rebuild(-1);
    }

    public KeyboardShortcuts.Shortcut build(String id, String name) {
        JSONArray steps = new JSONArray();
        try {
            for (Step row : rows) {
                int[] keys = KeyboardShortcuts.parseChord(row.chord.getText().toString());
                int hold = Integer.parseInt(row.hold.getText().toString());
                int wait = Integer.parseInt(row.wait.getText().toString());
                if (rows.size() == 1 && hold == TimedMacro.CLASSIC_HOLD && wait == 0) {
                    return new KeyboardShortcuts.Shortcut(id, name, keys);
                }
                JSONArray names = new JSONArray();
                for (int key : keys) names.put(KeyboardShortcuts.keyName(key));
                steps.put(new JSONObject().put("keys", names).put("hold_ms", hold).put("delay_ms", wait));
            }
            return KeyboardShortcuts.Shortcut.timed(id, name, TimedMacro.parse(steps));
        } catch (JSONException e) {
            throw new IllegalArgumentException(e);
        }
    }

    public void showError() {
        firstChord().setError(context.getString(R.string.keyboard_shortcuts_invalid) + " " + context.getString(R.string.macro_limits));
        firstChord().requestFocus();
    }
}

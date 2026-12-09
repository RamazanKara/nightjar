package com.limelight.binding.input.pad;

import android.content.Context;
import android.content.SharedPreferences;
import android.content.res.ColorStateList;
import android.graphics.Typeface;
import android.text.InputFilter;
import android.text.TextUtils;
import android.util.TypedValue;
import android.view.Gravity;
import android.view.View;
import android.view.ViewGroup;
import android.widget.EditText;
import android.widget.LinearLayout;
import android.widget.ScrollView;
import android.widget.TextView;

import androidx.appcompat.app.AlertDialog;
import androidx.core.content.ContextCompat;
import androidx.core.view.ViewCompat;

import com.limelight.R;
import com.limelight.ui.AppTheme;
import com.limelight.ui.NavigationDialogBuilder;

import java.util.List;

/**
 * Dialog sheets for managing named reusable touch/controller presets (Nightjar #302):
 * the Touch Layout Editor preset manager (Built-in + Saved presets with Save current as..., Apply,
 * Use for this game, Rename, and Delete) and the mid-stream Control Center quick preset switcher.
 */
public final class PadPresetDialog {
    private PadPresetDialog() {
    }

    /** Creates the upgraded Presets dialog for {@link PadEditor}. */
    static AlertDialog createEditorDialog(Context context, PadEditor editor) {
        float d = Math.max(1f, context.getResources().getDisplayMetrics().density);
        int pad = Math.round(14 * d);
        int gap = Math.round(8 * d);

        ScrollView scroll = new ScrollView(context);
        LinearLayout root = new LinearLayout(context);
        root.setOrientation(LinearLayout.VERTICAL);
        root.setPadding(pad, Math.round(8 * d), pad, pad);
        scroll.addView(root, new ViewGroup.LayoutParams(
                ViewGroup.LayoutParams.MATCH_PARENT, ViewGroup.LayoutParams.WRAP_CONTENT));

        final AlertDialog[] holder = new AlertDialog[1];

        // Save current layout as a named reusable preset.
        TextView saveCurrent = makeChip(context, d, context.getString(R.string.pad_preset_save_as), true);
        saveCurrent.setOnClickListener(v -> {
            if (holder[0] != null) holder[0].dismiss();
            showSaveAsPrompt(context, editor);
        });
        root.addView(saveCurrent, marginLp(0, 0, 0, gap));

        // Built-in presets section.
        root.addView(sectionHeading(context, d, context.getString(R.string.pad_preset_section_builtin)));
        String[] builtIns = context.getResources().getStringArray(R.array.pad_preset_names);
        for (int i = 0; i < builtIns.length; i++) {
            final int index = i;
            TextView row = makeChip(context, d, builtIns[i], false);
            row.setGravity(Gravity.CENTER_VERTICAL | Gravity.START);
            row.setPadding(Math.round(12 * d), Math.round(8 * d), Math.round(12 * d), Math.round(8 * d));
            row.setOnClickListener(v -> {
                editor.applyPresetChoice(index);
                if (holder[0] != null) holder[0].dismiss();
            });
            root.addView(row, marginLp(0, 0, 0, Math.round(6 * d)));
        }

        // Saved named presets section.
        root.addView(sectionHeading(context, d, context.getString(R.string.pad_preset_section_saved)));
        LinearLayout savedList = new LinearLayout(context);
        savedList.setOrientation(LinearLayout.VERTICAL);
        root.addView(savedList, new LinearLayout.LayoutParams(
                ViewGroup.LayoutParams.MATCH_PARENT, ViewGroup.LayoutParams.WRAP_CONTENT));

        populateSavedPresets(context, editor, savedList, d, holder);

        AlertDialog dialog = new NavigationDialogBuilder(context)
                .setTitle(R.string.pad_edit_preset)
                .setView(scroll)
                .setNegativeButton(android.R.string.cancel, null)
                .create();
        holder[0] = dialog;
        return dialog;
    }

    private static void populateSavedPresets(Context context, PadEditor editor, LinearLayout container,
                                             float d, AlertDialog[] holder) {
        container.removeAllViews();
        SharedPreferences store = editor.store();
        List<PadNamedPresets.Entry> entries = PadNamedPresets.list(store);
        if (entries.isEmpty()) {
            TextView empty = new TextView(context);
            empty.setText(R.string.pad_preset_empty);
            empty.setTextSize(TypedValue.COMPLEX_UNIT_SP, 12);
            empty.setTextColor(ContextCompat.getColor(context, R.color.nj_surface_control_center_label_secondary));
            empty.setPadding(Math.round(4 * d), Math.round(6 * d), Math.round(4 * d), Math.round(6 * d));
            container.addView(empty);
            return;
        }
        String boundId = editor.boundGamePresetId();
        int gap = Math.round(6 * d);
        for (PadNamedPresets.Entry entry : entries) {
            boolean isBound = entry.id.equals(boundId);
            LinearLayout card = new LinearLayout(context);
            card.setOrientation(LinearLayout.VERTICAL);
            card.setPadding(Math.round(10 * d), Math.round(8 * d), Math.round(10 * d), Math.round(8 * d));
            card.setBackground(PadCustomInspector.chipBackground(context, d, isBound));

            LinearLayout header = new LinearLayout(context);
            header.setOrientation(LinearLayout.HORIZONTAL);
            header.setGravity(Gravity.CENTER_VERTICAL);
            TextView title = new TextView(context);
            title.setText(isBound
                    ? context.getString(R.string.pad_preset_bound_badge, entry.name)
                    : entry.name);
            title.setTypeface(Typeface.DEFAULT_BOLD);
            title.setTextSize(TypedValue.COMPLEX_UNIT_SP, 13);
            title.setMaxLines(1);
            title.setEllipsize(TextUtils.TruncateAt.END);
            boolean hc = AppTheme.isHighContrast(context);
            title.setTextColor(ContextCompat.getColor(context, isBound
                    ? (hc ? R.color.nj_hc_color_moon : R.color.nj_color_moon_ink)
                    : R.color.nj_surface_control_center_label));
            header.addView(title, new LinearLayout.LayoutParams(0, ViewGroup.LayoutParams.WRAP_CONTENT, 1f));
            card.addView(header, marginLp(0, 0, 0, gap));

            LinearLayout actions = new LinearLayout(context);
            actions.setOrientation(LinearLayout.HORIZONTAL);
            TextView applyBtn = makeChip(context, d, context.getString(R.string.pad_preset_apply), false);
            applyBtn.setOnClickListener(v -> {
                editor.applyNamedPreset(entry.id);
                if (holder[0] != null) holder[0].dismiss();
            });
            actions.addView(applyBtn, weightLp(gap));

            if (editor.gameAvailable()) {
                TextView useBtn = makeChip(context, d,
                        context.getString(isBound ? R.string.pad_preset_unbind_game : R.string.pad_preset_use_for_game),
                        isBound);
                useBtn.setOnClickListener(v -> {
                    editor.toggleGamePresetBinding(entry.id);
                    populateSavedPresets(context, editor, container, d, holder);
                });
                actions.addView(useBtn, weightLp(gap));
            }

            TextView renameBtn = makeChip(context, d, context.getString(R.string.pad_preset_rename), false);
            renameBtn.setOnClickListener(v -> {
                if (holder[0] != null) holder[0].dismiss();
                showRenamePrompt(context, editor, entry);
            });
            actions.addView(renameBtn, weightLp(gap));

            TextView deleteBtn = makeChip(context, d, context.getString(R.string.pad_kbm_delete), false);
            deleteBtn.setOnClickListener(v -> {
                if (holder[0] != null) holder[0].dismiss();
                showDeleteConfirm(context, editor, entry);
            });
            actions.addView(deleteBtn, weightLp(0));

            card.addView(actions);
            container.addView(card, marginLp(0, 0, 0, Math.round(8 * d)));
        }
    }

    private static void showSaveAsPrompt(Context context, PadEditor editor) {
        float d = Math.max(1f, context.getResources().getDisplayMetrics().density);
        EditText input = new EditText(context);
        input.setHint(R.string.pad_preset_name_hint);
        input.setSingleLine(true);
        input.setMinHeight(Math.round(48 * d));
        input.setFilters(new InputFilter[] {new InputFilter.LengthFilter(PadNamedPresets.MAX_NAME_LENGTH)});
        LinearLayout wrap = new LinearLayout(context);
        wrap.setPadding(Math.round(16 * d), Math.round(8 * d), Math.round(16 * d), Math.round(4 * d));
        wrap.addView(input, new LinearLayout.LayoutParams(
                ViewGroup.LayoutParams.MATCH_PARENT, ViewGroup.LayoutParams.WRAP_CONTENT));
        editor.showSubDialog(new NavigationDialogBuilder(context)
                .setTitle(R.string.pad_preset_save_as)
                .setView(wrap)
                .setNegativeButton(android.R.string.cancel, null)
                .setPositiveButton(R.string.pad_preset_save, (dialog, which) -> {
                    String name = PadNamedPresets.sanitizeName(input.getText().toString());
                    if (!name.isEmpty()) {
                        PadNamedPresets.create(editor.store(), name, editor.isLandscape(), editor.draft());
                    }
                })
                .create());
    }

    private static void showRenamePrompt(Context context, PadEditor editor, PadNamedPresets.Entry entry) {
        float d = Math.max(1f, context.getResources().getDisplayMetrics().density);
        EditText input = new EditText(context);
        input.setHint(R.string.pad_preset_name_hint);
        input.setSingleLine(true);
        input.setMinHeight(Math.round(48 * d));
        input.setFilters(new InputFilter[] {new InputFilter.LengthFilter(PadNamedPresets.MAX_NAME_LENGTH)});
        input.setText(entry.name);
        input.setSelection(entry.name.length());
        LinearLayout wrap = new LinearLayout(context);
        wrap.setPadding(Math.round(16 * d), Math.round(8 * d), Math.round(16 * d), Math.round(4 * d));
        wrap.addView(input, new LinearLayout.LayoutParams(
                ViewGroup.LayoutParams.MATCH_PARENT, ViewGroup.LayoutParams.WRAP_CONTENT));
        editor.showSubDialog(new NavigationDialogBuilder(context)
                .setTitle(R.string.pad_preset_rename)
                .setView(wrap)
                .setNegativeButton(android.R.string.cancel, null)
                .setPositiveButton(R.string.pad_preset_save, (dialog, which) -> {
                    String name = PadNamedPresets.sanitizeName(input.getText().toString());
                    if (!name.isEmpty()) {
                        PadNamedPresets.rename(editor.store(), entry.id, name);
                    }
                })
                .create());
    }

    private static void showDeleteConfirm(Context context, PadEditor editor, PadNamedPresets.Entry entry) {
        editor.showSubDialog(new NavigationDialogBuilder(context)
                .startOnCancel()
                .setTitle(R.string.pad_preset_delete_title)
                .setMessage(context.getString(R.string.pad_preset_delete_confirm, entry.name))
                .setNegativeButton(android.R.string.cancel, null)
                .setPositiveButton(R.string.pad_kbm_delete, (dialog, which) ->
                        PadNamedPresets.delete(editor.store(), entry.id))
                .create());
    }

    /** Creates the mid-stream Control Center quick preset switcher dialog. */
    public static AlertDialog createQuickSwitchDialog(Context context, ModernController controller) {
        if (context == null || controller == null) return null;
        SharedPreferences store = controller.store();
        List<PadNamedPresets.Entry> entries = PadNamedPresets.list(store);
        if (entries.isEmpty()) return null;

        boolean hasTransient = controller.hasTransientPreset();
        int offset = hasTransient ? 1 : 0;
        String[] labels = new String[entries.size() + offset];
        int checked = -1;
        String activeId = controller.activePresetId();
        if (hasTransient) {
            labels[0] = context.getString(R.string.pad_preset_switch_default);
        }
        for (int i = 0; i < entries.size(); i++) {
            labels[i + offset] = entries.get(i).name;
            if (entries.get(i).id.equals(activeId)) {
                checked = i + offset;
            }
        }
        return new NavigationDialogBuilder(context)
                .setTitle(R.string.pad_preset_switch_title)
                .setSingleChoiceItems(labels, checked, (dialog, which) -> {
                    if (hasTransient && which == 0) {
                        controller.clearTransientPreset();
                    } else {
                        int idx = which - offset;
                        if (idx >= 0 && idx < entries.size()) {
                            controller.switchToPreset(entries.get(idx).id, false);
                        }
                    }
                    dialog.dismiss();
                })
                .setNegativeButton(android.R.string.cancel, null)
                .create();
    }

    private static TextView sectionHeading(Context context, float d, String text) {
        TextView tv = new TextView(context);
        tv.setText(text);
        tv.setTypeface(Typeface.DEFAULT_BOLD);
        tv.setTextSize(TypedValue.COMPLEX_UNIT_SP, 11.5f);
        tv.setTextColor(ContextCompat.getColor(context, R.color.nj_surface_control_center_label_secondary));
        tv.setPadding(0, Math.round(6 * d), 0, Math.round(4 * d));
        ViewCompat.setAccessibilityHeading(tv, true);
        return tv;
    }

    private static TextView makeChip(Context context, float d, String text, boolean selected) {
        TextView chip = new TextView(context);
        chip.setText(text);
        chip.setGravity(Gravity.CENTER);
        chip.setMaxLines(1);
        chip.setEllipsize(TextUtils.TruncateAt.END);
        chip.setTextSize(TypedValue.COMPLEX_UNIT_SP, 11.5f);
        chip.setMinWidth(Math.round(48 * d));
        chip.setMinHeight(Math.round(48 * d));
        chip.setPadding(Math.round(8 * d), Math.round(6 * d), Math.round(8 * d), Math.round(6 * d));
        chip.setClickable(true);
        chip.setFocusable(true);
        chip.setSelected(selected);
        chip.setBackground(PadCustomInspector.chipBackground(context, d, selected));
        boolean hc = AppTheme.isHighContrast(context);
        int textCol = selected
                ? ContextCompat.getColor(context, hc ? R.color.nj_hc_color_moon : R.color.nj_color_moon_ink)
                : ContextCompat.getColor(context, R.color.nj_surface_control_center_label);
        chip.setTextColor(ColorStateList.valueOf(textCol));
        return chip;
    }

    private static LinearLayout.LayoutParams weightLp(int rightMargin) {
        LinearLayout.LayoutParams lp = new LinearLayout.LayoutParams(
                0, ViewGroup.LayoutParams.WRAP_CONTENT, 1f);
        if (rightMargin > 0) lp.setMargins(0, 0, rightMargin, 0);
        return lp;
    }

    private static LinearLayout.LayoutParams marginLp(int l, int t, int r, int b) {
        LinearLayout.LayoutParams lp = new LinearLayout.LayoutParams(
                ViewGroup.LayoutParams.MATCH_PARENT, ViewGroup.LayoutParams.WRAP_CONTENT);
        lp.setMargins(l, t, r, b);
        return lp;
    }
}

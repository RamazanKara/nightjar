/** Configure the rear layout in the same store and wire format as the virtual controller. */
package com.limelight.binding.input.pad;

import android.app.Activity;
import android.content.Context;
import android.content.SharedPreferences;
import android.view.Gravity;
import android.widget.ArrayAdapter;
import android.widget.CheckBox;
import android.widget.LinearLayout;
import android.widget.ScrollView;
import android.widget.Spinner;
import android.widget.TextView;

import com.limelight.R;
import com.limelight.binding.input.pad.PadCustomButton.GamepadInput;
import com.limelight.ui.NavigationDialogBuilder;
import com.limelight.utils.UiHelper;

public final class CoverEditor {
    private static final int[] POSITIONS = {R.string.overlay_position_top_left, R.string.overlay_position_top_right,
            R.string.overlay_position_bottom_left, R.string.overlay_position_bottom_right};

    private CoverEditor() {}

    public static void show(Activity activity) {
        SharedPreferences store = activity.getSharedPreferences(ModernController.PREFS, Context.MODE_PRIVATE);
        CoverPad pad = new CoverPad(store.getString(CoverControls.LAYOUT, null));
        NavigationDialogBuilder dialog = new NavigationDialogBuilder(activity);
        Context context = dialog.getContext();
        ScrollView scroll = new ScrollView(context);
        LinearLayout form = new LinearLayout(context);
        form.setOrientation(LinearLayout.VERTICAL);
        int inset = Math.round(20 * context.getResources().getDisplayMetrics().density);
        form.setPadding(inset, 0, inset, inset);
        scroll.addView(form);
        CheckBox enabled = new CheckBox(context);
        enabled.setText(R.string.cover_controls);
        enabled.setChecked(store.getBoolean(CoverControls.ENABLED, false));
        enabled.setMinHeight(inset * 3);
        form.addView(enabled);
        TextView hint = new TextView(context);
        hint.setText(R.string.cover_hint);
        form.addView(hint);
        GamepadInput[] inputs = GamepadInput.values();
        String[] names = new String[inputs.length];
        for (int i = 0; i < inputs.length; i++) names[i] = inputs[i].shortLabel;
        Spinner[] bindings = new Spinner[4], sizes = new Spinner[4];
        for (int i = 0; i < 4; i++) {
            String position = context.getString(POSITIONS[i]);
            TextView label = new TextView(context);
            label.setPadding(0, inset / 2, 0, 0);
            label.setText(position);
            form.addView(label);
            LinearLayout row = new LinearLayout(context);
            row.setGravity(Gravity.CENTER_VERTICAL);
            form.addView(row);
            bindings[i] = choice(row, position + " " + context.getString(R.string.touch_layout_kind_gamepad),
                    names, pad.zones[i].gamepadInput.ordinal());
            sizes[i] = choice(row, position + " " + context.getString(R.string.pad_edit_touch_area),
                    new String[]{"50%", "75%", "100%"},
                    Math.round(4 * pad.zones[i].widthScale) - 2);
        }
        UiHelper.showDialog(activity, dialog.setTitle(R.string.cover_controls).setView(scroll)
                .setNegativeButton(android.R.string.cancel, null)
                .setPositiveButton(android.R.string.ok, (d, which) -> {
                    for (int i = 0; i < 4; i++) {
                        pad.zones[i].setGamepadInput(inputs[bindings[i].getSelectedItemPosition()]);
                        pad.zones[i].setScale(.5f + .25f * sizes[i].getSelectedItemPosition());
                    }
                    store.edit().putString(CoverControls.LAYOUT, pad.layout.serialize())
                            .putBoolean(CoverControls.ENABLED, enabled.isChecked()).apply();
                }).create());
    }

    private static Spinner choice(LinearLayout row, String label, String[] choices, int selected) {
        Spinner spinner = new Spinner(row.getContext());
        spinner.setContentDescription(label);
        ArrayAdapter<String> adapter = new ArrayAdapter<>(row.getContext(), android.R.layout.simple_spinner_item, choices);
        adapter.setDropDownViewResource(android.R.layout.simple_spinner_dropdown_item);
        spinner.setAdapter(adapter);
        spinner.setSelection(selected);
        spinner.setMinimumHeight(Math.round(48 * row.getResources().getDisplayMetrics().density));
        row.addView(spinner, new LinearLayout.LayoutParams(0, -2, 1));
        return spinner;
    }
}

package com.limelight.preferences;

import android.app.Activity;
import android.content.Context;
import android.content.SharedPreferences;
import android.graphics.Typeface;
import android.text.InputType;
import android.view.Gravity;
import android.view.ViewGroup;
import android.widget.EditText;
import android.widget.LinearLayout;
import android.widget.ScrollView;
import android.widget.TextView;

import androidx.appcompat.app.AlertDialog;

import com.google.android.material.dialog.MaterialAlertDialogBuilder;
import com.google.android.material.textfield.TextInputEditText;
import com.google.android.material.textfield.TextInputLayout;
import com.limelight.R;
import com.limelight.binding.video.CustomDecoderFlags;
import com.limelight.ui.NavigationDialogBuilder;
import com.limelight.utils.UiHelper;

/**
 * Dialog and live value summary for user-supplied Android {@link android.media.MediaFormat}
 * custom decoder flags ({@code custom_decoder_flags}), usable on touch, keyboard, gamepad,
 * and Android TV remote navigation.
 */
final class CustomDecoderFlagsDialog {
    private CustomDecoderFlagsDialog() { }

    /** Concise single-line summary shown under the Custom decoder flags preference row. */
    static String summary(Context context, SharedPreferences prefs) {
        String raw = PreferenceConfiguration.readCustomDecoderFlags(prefs);
        if (raw.trim().isEmpty()) {
            return context.getString(R.string.custom_decoder_flags_none);
        }
        CustomDecoderFlags parsed = CustomDecoderFlags.parse(raw);
        int valid = parsed.entries().size();
        int invalid = parsed.invalidEntries().size();
        if (valid == 0 && invalid == 0) {
            return context.getString(R.string.custom_decoder_flags_none);
        }
        String base;
        if (valid == 1) {
            base = parsed.entries().get(0).describe();
        } else {
            base = context.getString(R.string.custom_decoder_flags_count, valid);
        }
        if (invalid > 0) {
            return context.getString(R.string.custom_decoder_flags_with_invalid, base, invalid);
        }
        return base;
    }

    /** Opens the Material dialog to inspect, validate, save, or clear custom decoder flags. */
    static AlertDialog show(Activity activity, SharedPreferences prefs, Runnable onSaved) {
        String current = PreferenceConfiguration.readCustomDecoderFlags(prefs);
        float density = activity.getResources().getDisplayMetrics().density;
        int horizontal = Math.round(24 * density);
        int vertical = Math.round(12 * density);

        LinearLayout form = new LinearLayout(activity);
        form.setOrientation(LinearLayout.VERTICAL);
        form.setPadding(horizontal, vertical, horizontal, vertical);

        TextView help = new TextView(activity);
        help.setText(R.string.custom_decoder_flags_dialog_help);
        help.setPadding(0, 0, 0, vertical);
        form.addView(help);

        TextInputLayout container = new TextInputLayout(activity);
        container.setHint(R.string.custom_decoder_flags_hint);
        container.setErrorEnabled(true);
        EditText input = new TextInputEditText(container.getContext());
        input.setId(android.R.id.edit);
        input.setContentDescription(activity.getString(R.string.title_custom_decoder_flags));
        input.setTypeface(Typeface.MONOSPACE);
        input.setInputType(InputType.TYPE_CLASS_TEXT
                | InputType.TYPE_TEXT_FLAG_MULTI_LINE
                | InputType.TYPE_TEXT_FLAG_NO_SUGGESTIONS);
        input.setSingleLine(false);
        input.setMinLines(4);
        input.setMaxLines(8);
        input.setGravity(Gravity.TOP | Gravity.START);
        input.setMinHeight(Math.round(56 * density));
        input.setText(current);
        input.setSelection(input.getText().length());
        container.addView(input, new LinearLayout.LayoutParams(
                ViewGroup.LayoutParams.MATCH_PARENT, ViewGroup.LayoutParams.WRAP_CONTENT));
        form.addView(container, new LinearLayout.LayoutParams(
                ViewGroup.LayoutParams.MATCH_PARENT, ViewGroup.LayoutParams.WRAP_CONTENT));

        ScrollView scroll = new ScrollView(activity);
        scroll.addView(form);

        MaterialAlertDialogBuilder builder = new NavigationDialogBuilder(activity)
                .setTitle(R.string.title_custom_decoder_flags)
                .setView(scroll)
                .setPositiveButton(android.R.string.ok, null)
                .setNegativeButton(android.R.string.cancel, null);
        if (!current.trim().isEmpty()) {
            builder.setNeutralButton(R.string.custom_decoder_flags_clear, (d, which) -> {
                prefs.edit().remove(PreferenceConfiguration.CUSTOM_DECODER_FLAGS_PREF_STRING).apply();
                if (onSaved != null) onSaved.run();
            });
        }
        AlertDialog dialog = builder.create();
        UiHelper.showDialog(activity, dialog);
        dialog.getButton(AlertDialog.BUTTON_POSITIVE).setOnClickListener(view -> {
            container.setError(null);
            String entered = input.getText() == null ? "" : input.getText().toString().trim();
            if (entered.isEmpty()) {
                prefs.edit().remove(PreferenceConfiguration.CUSTOM_DECODER_FLAGS_PREF_STRING).apply();
                if (onSaved != null) onSaved.run();
                dialog.dismiss();
                return;
            }
            CustomDecoderFlags parsed = CustomDecoderFlags.parse(entered);
            if (parsed.hasInvalid()) {
                container.setError(activity.getString(R.string.custom_decoder_flags_invalid,
                        parsed.invalidEntries().get(0).describe()));
                return;
            }
            if (!parsed.hasEntries()) {
                prefs.edit().remove(PreferenceConfiguration.CUSTOM_DECODER_FLAGS_PREF_STRING).apply();
            } else {
                prefs.edit().putString(PreferenceConfiguration.CUSTOM_DECODER_FLAGS_PREF_STRING, entered).apply();
            }
            if (onSaved != null) onSaved.run();
            dialog.dismiss();
        });
        return dialog;
    }
}

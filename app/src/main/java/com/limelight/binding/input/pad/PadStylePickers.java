package com.limelight.binding.input.pad;

import android.content.Context;
import android.content.res.ColorStateList;
import android.graphics.Canvas;
import android.graphics.Color;
import android.graphics.Typeface;
import android.text.TextUtils;
import android.util.TypedValue;
import android.view.Gravity;
import android.view.View;
import android.view.ViewGroup;
import android.widget.LinearLayout;
import android.widget.ScrollView;
import android.widget.SeekBar;
import android.widget.TextView;

import androidx.appcompat.app.AlertDialog;
import androidx.core.content.ContextCompat;
import androidx.core.view.ViewCompat;

import com.limelight.R;
import com.limelight.ui.AppTheme;
import com.limelight.ui.Haptics;
import com.limelight.ui.NavigationDialogBuilder;

/**
 * Dialog pickers for per-control {@link PadHapticStyle} (with strength slider and live preview)
 * and {@link PadCustomButton.Icon} vector glyphs (Nightjar #294), using {@code >= 48dp} D-pad
 * focusable targets.
 */
final class PadStylePickers {
    interface OnHapticPicked {
        void onPicked(PadHapticStyle style);
    }

    interface OnIconPicked {
        void onPicked(PadCustomButton.Icon icon);
    }

    private PadStylePickers() {
    }

    /** Short human-readable summary of a haptic style for inspector chips. */
    static String hapticSummary(Context context, PadHapticStyle style) {
        PadHapticStyle s = style == null ? PadHapticStyle.INHERIT : style;
        String modeLabel = hapticModeLabel(context, s.mode);
        if (s.hasExplicitStrength()) {
            return modeLabel + " (" + s.strength + "%)";
        }
        return modeLabel;
    }

    static String hapticModeLabel(Context context, PadHapticStyle.Mode mode) {
        if (mode == null) return context.getString(R.string.pad_haptic_inherit);
        switch (mode) {
            case OFF: return context.getString(R.string.pad_haptic_off);
            case LIGHT: return context.getString(R.string.pad_haptic_light);
            case MEDIUM: return context.getString(R.string.pad_haptic_medium);
            case HEAVY: return context.getString(R.string.pad_haptic_heavy);
            case DOUBLE_CLICK: return context.getString(R.string.pad_haptic_double_click);
            case INHERIT:
            default:
                return context.getString(R.string.pad_haptic_inherit);
        }
    }

    static String iconLabel(Context context, PadCustomButton.Icon icon) {
        if (icon == null) return context.getString(R.string.pad_icon_none);
        switch (icon) {
            case FIRE: return context.getString(R.string.pad_icon_fire);
            case SCOPE: return context.getString(R.string.pad_icon_scope);
            case CROUCH: return context.getString(R.string.pad_icon_crouch);
            case JUMP: return context.getString(R.string.pad_icon_jump);
            case RELOAD: return context.getString(R.string.pad_icon_reload);
            case SPRINT: return context.getString(R.string.pad_icon_sprint);
            case MELEE: return context.getString(R.string.pad_icon_melee);
            case INTERACT: return context.getString(R.string.pad_icon_interact);
            case VEHICLE: return context.getString(R.string.pad_icon_vehicle);
            case SCORE: return context.getString(R.string.pad_icon_score);
            case MENU: return context.getString(R.string.pad_icon_menu);
            case MAP: return context.getString(R.string.pad_icon_map);
            case GRENADE: return context.getString(R.string.pad_icon_grenade);
            case HEAL: return context.getString(R.string.pad_icon_heal);
            case PEEK_L: return context.getString(R.string.pad_icon_peek_l);
            case PEEK_R: return context.getString(R.string.pad_icon_peek_r);
            case SWAP_LAYOUT: return context.getString(R.string.pad_icon_swap_layout);
            case NONE:
            default:
                return context.getString(R.string.pad_icon_none);
        }
    }

    /** Creates the per-control haptic style & strength picker dialog with live feedback preview. */
    static AlertDialog createHapticDialog(Context context, PadHapticStyle current, OnHapticPicked listener) {
        PadHapticStyle initial = current == null ? PadHapticStyle.INHERIT : current;
        final PadHapticStyle.Mode[] chosenMode = {initial.mode};
        final int[] chosenStrength = {initial.strength};
        float d = Math.max(1f, context.getResources().getDisplayMetrics().density);
        int pad = Math.round(14 * d);
        int gap = Math.round(6 * d);

        ScrollView scroll = new ScrollView(context);
        LinearLayout root = new LinearLayout(context);
        root.setOrientation(LinearLayout.VERTICAL);
        root.setPadding(pad, Math.round(8 * d), pad, pad);
        scroll.addView(root, new ViewGroup.LayoutParams(
                ViewGroup.LayoutParams.MATCH_PARENT, ViewGroup.LayoutParams.WRAP_CONTENT));

        PadHapticStyle.Mode[] modes = PadHapticStyle.Mode.values();
        TextView[] chips = new TextView[modes.length];

        LinearLayout strengthContainer = new LinearLayout(context);
        strengthContainer.setOrientation(LinearLayout.VERTICAL);
        LinearLayout strengthHeader = new LinearLayout(context);
        strengthHeader.setOrientation(LinearLayout.HORIZONTAL);
        TextView strengthTitle = new TextView(context);
        strengthTitle.setText(R.string.pad_haptic_strength);
        strengthTitle.setTextColor(Color.WHITE);
        strengthTitle.setTextSize(TypedValue.COMPLEX_UNIT_SP, 12);
        strengthHeader.addView(strengthTitle, new LinearLayout.LayoutParams(0, ViewGroup.LayoutParams.WRAP_CONTENT, 1f));
        TextView strengthVal = new TextView(context);
        strengthVal.setTextColor(Color.argb(210, 255, 255, 255));
        strengthVal.setTextSize(TypedValue.COMPLEX_UNIT_SP, 12);
        strengthHeader.addView(strengthVal);
        strengthContainer.addView(strengthHeader, marginLp(0, Math.round(10 * d), 0, 0));

        SeekBar strengthBar = new SeekBar(context);
        strengthBar.setMax(PadHapticStyle.MAX_STRENGTH);
        strengthBar.setMinimumHeight(Math.round(48 * d));
        strengthContainer.addView(strengthBar, new LinearLayout.LayoutParams(
                ViewGroup.LayoutParams.MATCH_PARENT, ViewGroup.LayoutParams.WRAP_CONTENT));

        Runnable refresh = () -> {
            for (int i = 0; i < modes.length; i++) {
                boolean selected = modes[i] == chosenMode[0];
                styleChip(context, chips[i], d, selected);
            }
            boolean showStrength = chosenMode[0] != PadHapticStyle.Mode.INHERIT
                    && chosenMode[0] != PadHapticStyle.Mode.OFF;
            strengthContainer.setVisibility(showStrength ? View.VISIBLE : View.GONE);
            strengthBar.setProgress(chosenStrength[0]);
            strengthVal.setText(chosenStrength[0] <= 0
                    ? context.getString(R.string.pad_haptic_strength_auto)
                    : chosenStrength[0] + "%");
        };

        LinearLayout row = null;
        for (int i = 0; i < modes.length; i++) {
            if (i % 3 == 0) {
                row = new LinearLayout(context);
                row.setOrientation(LinearLayout.HORIZONTAL);
                root.addView(row, marginLp(0, 0, 0, gap));
            }
            final PadHapticStyle.Mode m = modes[i];
            TextView chip = makeChip(context, d, hapticModeLabel(context, m));
            chips[i] = chip;
            chip.setOnClickListener(v -> {
                chosenMode[0] = m;
                if (m == PadHapticStyle.Mode.INHERIT || m == PadHapticStyle.Mode.OFF) {
                    chosenStrength[0] = PadHapticStyle.STRENGTH_DEFAULT;
                }
                refresh.run();
                Haptics.performStyle(v, PadHapticStyle.of(chosenMode[0], chosenStrength[0]));
            });
            LinearLayout.LayoutParams lp = new LinearLayout.LayoutParams(0, ViewGroup.LayoutParams.WRAP_CONTENT, 1f);
            if (i % 3 < 2) lp.setMargins(0, 0, gap, 0);
            row.addView(chip, lp);
        }

        strengthBar.setOnSeekBarChangeListener(new SeekBar.OnSeekBarChangeListener() {
            @Override public void onProgressChanged(SeekBar seekBar, int progress, boolean fromUser) {
                if (!fromUser) return;
                chosenStrength[0] = progress;
                strengthVal.setText(progress <= 0
                        ? context.getString(R.string.pad_haptic_strength_auto)
                        : progress + "%");
            }

            @Override public void onStartTrackingTouch(SeekBar seekBar) {}

            @Override public void onStopTrackingTouch(SeekBar seekBar) {
                Haptics.performStyle(seekBar, PadHapticStyle.of(chosenMode[0], chosenStrength[0]));
            }
        });
        root.addView(strengthContainer);
        refresh.run();

        return new NavigationDialogBuilder(context)
                .setTitle(R.string.pad_haptic_title)
                .setView(scroll)
                .setNegativeButton(android.R.string.cancel, null)
                .setPositiveButton(R.string.pad_picker_apply, (dialog, which) ->
                        listener.onPicked(PadHapticStyle.of(chosenMode[0], chosenStrength[0])))
                .create();
    }

    /** Creates the vector icon grid picker dialog for {@link PadCustomButton}. */
    static AlertDialog createIconDialog(Context context, PadCustomButton.Icon current,
                                        PadSkin70 skin, OnIconPicked listener) {
        PadCustomButton.Icon selected = current == null ? PadCustomButton.Icon.NONE : current;
        float d = Math.max(1f, context.getResources().getDisplayMetrics().density);
        int pad = Math.round(12 * d);
        int gap = Math.round(6 * d);

        ScrollView scroll = new ScrollView(context);
        LinearLayout root = new LinearLayout(context);
        root.setOrientation(LinearLayout.VERTICAL);
        root.setPadding(pad, Math.round(8 * d), pad, pad);
        scroll.addView(root, new ViewGroup.LayoutParams(
                ViewGroup.LayoutParams.MATCH_PARENT, ViewGroup.LayoutParams.WRAP_CONTENT));

        final AlertDialog[] holder = new AlertDialog[1];
        PadCustomButton.Icon[] icons = PadCustomButton.Icon.values();
        int perRow = 3;
        LinearLayout row = null;
        for (int i = 0; i < icons.length; i++) {
            if (i % perRow == 0) {
                row = new LinearLayout(context);
                row.setOrientation(LinearLayout.HORIZONTAL);
                root.addView(row, marginLp(0, 0, 0, gap));
            }
            final PadCustomButton.Icon icon = icons[i];
            boolean isSelected = icon == selected;
            LinearLayout tile = new LinearLayout(context);
            tile.setOrientation(LinearLayout.VERTICAL);
            tile.setGravity(Gravity.CENTER);
            tile.setMinimumHeight(Math.round(58 * d));
            tile.setPadding(Math.round(6 * d), Math.round(6 * d), Math.round(6 * d), Math.round(6 * d));
            tile.setClickable(true);
            tile.setFocusable(true);
            tile.setSelected(isSelected);
            tile.setBackground(PadCustomInspector.chipBackground(context, d, isSelected));
            ViewCompat.setStateDescription(tile, context.getString(isSelected
                    ? R.string.stream_choice_selected : R.string.stream_choice_not_selected));

            if (icon != PadCustomButton.Icon.NONE) {
                IconPreview preview = new IconPreview(context, skin, icon);
                int iconSize = Math.round(24 * d);
                tile.addView(preview, new LinearLayout.LayoutParams(iconSize, iconSize));
            }
            TextView caption = new TextView(context);
            caption.setText(iconLabel(context, icon));
            caption.setGravity(Gravity.CENTER);
            caption.setMaxLines(1);
            caption.setEllipsize(TextUtils.TruncateAt.END);
            caption.setTextSize(TypedValue.COMPLEX_UNIT_SP, 11);
            boolean hc = AppTheme.isHighContrast(context);
            int textCol = isSelected
                    ? ContextCompat.getColor(context, hc ? R.color.nj_hc_color_moon : R.color.nj_color_moon_ink)
                    : ContextCompat.getColor(context, R.color.nj_surface_control_center_label);
            caption.setTextColor(textCol);
            tile.addView(caption);

            tile.setOnClickListener(v -> {
                listener.onPicked(icon);
                if (holder[0] != null) holder[0].dismiss();
            });
            LinearLayout.LayoutParams lp = new LinearLayout.LayoutParams(0, ViewGroup.LayoutParams.WRAP_CONTENT, 1f);
            if (i % perRow < perRow - 1) lp.setMargins(0, 0, gap, 0);
            row.addView(tile, lp);
        }
        int rem = icons.length % perRow;
        if (row != null && rem != 0) {
            for (int i = rem; i < perRow; i++) {
                row.addView(new View(context), new LinearLayout.LayoutParams(0, 1, 1f));
            }
        }

        AlertDialog dialog = new NavigationDialogBuilder(context)
                .setTitle(R.string.pad_icon_title)
                .setView(scroll)
                .setNegativeButton(android.R.string.cancel, null)
                .create();
        holder[0] = dialog;
        return dialog;
    }

    private static final class IconPreview extends View {
        private final PadSkin70 skin;
        private final PadCustomButton.Icon icon;

        IconPreview(Context context, PadSkin70 skin, PadCustomButton.Icon icon) {
            super(context);
            this.skin = skin;
            this.icon = icon;
            setImportantForAccessibility(IMPORTANT_FOR_ACCESSIBILITY_NO);
        }

        @Override
        protected void onDraw(Canvas canvas) {
            float w = getWidth();
            float h = getHeight();
            if (w <= 0f || h <= 0f) return;
            PadCustomIcons.draw(canvas, skin, icon, w / 2f, h / 2f, Math.min(w, h) * 0.42f);
        }
    }

    private static TextView makeChip(Context context, float d, String text) {
        TextView chip = new TextView(context);
        chip.setText(text);
        chip.setGravity(Gravity.CENTER);
        chip.setMaxLines(1);
        chip.setEllipsize(TextUtils.TruncateAt.END);
        chip.setTextSize(TypedValue.COMPLEX_UNIT_SP, 12);
        chip.setMinWidth(Math.round(48 * d));
        chip.setMinHeight(Math.round(48 * d));
        chip.setPadding(Math.round(8 * d), Math.round(6 * d), Math.round(8 * d), Math.round(6 * d));
        chip.setClickable(true);
        chip.setFocusable(true);
        return chip;
    }

    private static void styleChip(Context context, TextView chip, float d, boolean selected) {
        chip.setSelected(selected);
        chip.setBackground(PadCustomInspector.chipBackground(context, d, selected));
        boolean hc = AppTheme.isHighContrast(context);
        int textCol = selected
                ? ContextCompat.getColor(context, hc ? R.color.nj_hc_color_moon : R.color.nj_color_moon_ink)
                : ContextCompat.getColor(context, R.color.nj_surface_control_center_label);
        chip.setTextColor(ColorStateList.valueOf(textCol));
        ViewCompat.setStateDescription(chip, context.getString(selected
                ? R.string.stream_choice_selected : R.string.stream_choice_not_selected));
    }

    private static LinearLayout.LayoutParams marginLp(int l, int t, int r, int b) {
        LinearLayout.LayoutParams lp = new LinearLayout.LayoutParams(
                ViewGroup.LayoutParams.MATCH_PARENT, ViewGroup.LayoutParams.WRAP_CONTENT);
        lp.setMargins(l, t, r, b);
        return lp;
    }
}

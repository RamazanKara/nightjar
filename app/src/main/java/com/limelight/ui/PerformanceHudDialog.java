/**
 * The dialog that sets up the stats over the stream: 4 styles (Mini / Standard / Detailed / Classic), 6 per-metric
 * visibility toggles, HDR contrast boost, and custom drag position reset.
 */
package com.limelight.ui;

import android.app.Activity;
import android.content.Context;
import android.content.res.Resources;
import android.view.View;
import android.widget.LinearLayout;
import android.widget.ScrollView;
import android.widget.TextView;

import androidx.appcompat.app.AlertDialog;
import androidx.core.view.ViewCompat;

import com.google.android.material.button.MaterialButton;
import com.google.android.material.chip.Chip;
import com.google.android.material.chip.ChipGroup;
import com.google.android.material.color.MaterialColors;
import com.google.android.material.materialswitch.MaterialSwitch;
import com.limelight.R;
import com.limelight.binding.video.PerformanceHudConfig;

/** Builds an interactive Performance HUD customization dialog shared by Settings and Control Center. */
public final class PerformanceHudDialog {
    /** Called whenever any HUD customization option changes. */
    public interface Listener {
        void onConfigChanged(PerformanceHudConfig updated);
    }

    private PerformanceHudDialog() {
    }

    public static AlertDialog create(Activity activity, PerformanceHudConfig initial, Listener listener) {
        final PerformanceHudConfig[] state = { initial != null ? initial : PerformanceHudConfig.defaults() };
        Context context = StreamGlass.themed(activity);
        Resources res = context.getResources();
        int edge = res.getDimensionPixelSize(R.dimen.space_l);
        int gap = res.getDimensionPixelSize(R.dimen.space_s);
        int touchMin = res.getDimensionPixelSize(R.dimen.nj_size_touch_min);

        ScrollView scroll = new ScrollView(context);
        LinearLayout root = new LinearLayout(context);
        root.setOrientation(LinearLayout.VERTICAL);
        // The rows' focus rings stand outside them.
        root.setClipToPadding(false);
        root.setClipChildren(false);
        // Everything starts under the dialog's title and ends over its button.
        root.setPaddingRelative(edge + gap, gap, edge, gap);
        // Rows go on past the foot: they fade out there, as in every other list.
        scroll.setVerticalFadingEdgeEnabled(true);
        scroll.setFadingEdgeLength(res.getDimensionPixelSize(R.dimen.space_xl));
        scroll.addView(root);
        root.addView(heading(context, R.string.hud_style_heading));

        ChipGroup styleGroup = new ChipGroup(context);
        styleGroup.setSingleSelection(true);
        styleGroup.setSelectionRequired(true);
        styleGroup.setPaddingRelative(0, 0, 0, gap);
        PerformanceHudConfig.Style[] styles = PerformanceHudConfig.Style.values();
        int[] styleLabels = {
                R.string.hud_style_mini,
                R.string.hud_style_standard,
                R.string.hud_style_detailed,
                R.string.hud_style_classic
        };
        for (int i = 0; i < styles.length; i++) {
            PerformanceHudConfig.Style style = styles[i];
            Chip chip = new Chip(context);
            chip.setId(View.generateViewId());
            chip.setText(styleLabels[i]);
            chip.setCheckable(true);
            chip.setEnsureMinTouchTargetSize(true);
            chip.setMinHeight(touchMin);
            chip.setChecked(state[0].style == style);
            chip.setOnClickListener(v -> {
                state[0] = state[0].withStyle(style);
                if (listener != null) listener.onConfigChanged(state[0]);
            });
            styleGroup.addView(chip);
        }
        root.addView(styleGroup);

        root.addView(heading(context, R.string.hud_metrics_heading));

        int[] metricFlags = {
                PerformanceHudConfig.METRIC_FPS,
                PerformanceHudConfig.METRIC_DECODE,
                PerformanceHudConfig.METRIC_BITRATE,
                PerformanceHudConfig.METRIC_RTT_LOSS,
                PerformanceHudConfig.METRIC_HOST_HW
        };
        int[] metricLabels = {
                R.string.hud_metric_fps,
                R.string.hud_metric_decode,
                R.string.hud_metric_bitrate,
                R.string.hud_metric_rtt_loss,
                R.string.hud_metric_host_hw
        };
        MaterialSwitch[] metricSwitches = new MaterialSwitch[metricFlags.length];
        for (int i = 0; i < metricFlags.length; i++) {
            final int flag = metricFlags[i];
            MaterialSwitch toggle = toggle(context, metricLabels[i], state[0].hasMetric(flag));
            toggle.setOnCheckedChangeListener((buttonView, isChecked) -> {
                state[0] = state[0].withMetric(flag, isChecked);
                // Keep UI synchronized if sanitizeMask re-enabled FPS as last active metric.
                for (int j = 0; j < metricFlags.length; j++) {
                    boolean active = state[0].hasMetric(metricFlags[j]);
                    if (metricSwitches[j] != null && metricSwitches[j].isChecked() != active) {
                        metricSwitches[j].setChecked(active);
                    }
                }
                if (listener != null) listener.onConfigChanged(state[0]);
            });
            metricSwitches[i] = toggle;
            root.addView(toggle);
        }

        MaterialSwitch hdrSwitch = toggle(context, R.string.hud_hdr_contrast, state[0].hdrContrast);
        hdrSwitch.setOnCheckedChangeListener((buttonView, isChecked) -> {
            state[0] = state[0].withHdrContrast(isChecked);
            if (listener != null) listener.onConfigChanged(state[0]);
        });
        root.addView(hdrSwitch);

        TextView dragHint = new TextView(context);
        dragHint.setText(R.string.hud_drag_hint);
        dragHint.setTextAppearance(context, R.style.TextAppearance_Nightjar_Supporting);
        dragHint.setTextColor(MaterialColors.getColor(context, com.google.android.material.R.attr.colorOnSurfaceVariant, 0));
        dragHint.setPaddingRelative(0, gap, 0, gap);
        root.addView(dragHint);

        MaterialButton resetPosButton = new MaterialButton(context, null, R.attr.nightjarButtonTonalStyle);
        resetPosButton.setText(R.string.hud_reset_position);
        resetPosButton.setMinHeight(touchMin);
        resetPosButton.setMinimumHeight(touchMin);
        resetPosButton.setEnabled(state[0].customPositionEnabled);
        resetPosButton.setOnClickListener(v -> {
            state[0] = state[0].withoutCustomPosition();
            resetPosButton.setEnabled(false);
            if (listener != null) listener.onConfigChanged(state[0]);
        });
        root.addView(resetPosButton);

        return new NavigationDialogBuilder(activity)
                .setTitle(R.string.hud_customize_title)
                .setView(scroll)
                .setPositiveButton(android.R.string.ok, null)
                .create();
    }

    private static TextView heading(Context context, int label) {
        TextView heading = new TextView(context);
        heading.setText(label);
        heading.setTextAppearance(context, R.style.TextAppearance_Nightjar_Label);
        heading.setTextColor(MaterialColors.getColor(context, com.google.android.material.R.attr.colorOnSurfaceVariant, 0));
        int gap = context.getResources().getDimensionPixelSize(R.dimen.space_s);
        heading.setPaddingRelative(0, gap, 0, gap / 2);
        ViewCompat.setAccessibilityHeading(heading, true);
        return heading;
    }

    private static MaterialSwitch toggle(Context context, int label, boolean on) {
        Resources res = context.getResources();
        int touchMin = res.getDimensionPixelSize(R.dimen.nj_size_touch_min);
        int gap = res.getDimensionPixelSize(R.dimen.space_s);
        MaterialSwitch toggle = new MaterialSwitch(context);
        toggle.setText(label);
        toggle.setTextAppearance(context, R.style.TextAppearance_Nightjar_RowName);
        toggle.setTextColor(MaterialColors.getColor(context, com.google.android.material.R.attr.colorOnSurface, 0));
        // A long German word divides where it may, not after any letter.
        toggle.setHyphenationFrequency(android.text.Layout.HYPHENATION_FREQUENCY_NORMAL);
        toggle.setChecked(on);
        toggle.setMinHeight(touchMin);
        toggle.setMinimumHeight(touchMin);
        int side = res.getDimensionPixelSize(R.dimen.space_l);
        toggle.setPaddingRelative(side, gap / 2, side, gap / 2);
        toggle.setBackground(new GlassControlDrawable(context, GlassControlDrawable.Kind.ROW, res.getDimension(R.dimen.nj_radius_control)));
        // Switches that are on have a fill: a gap keeps them apart.
        LinearLayout.LayoutParams params = new LinearLayout.LayoutParams(LinearLayout.LayoutParams.MATCH_PARENT,
                LinearLayout.LayoutParams.WRAP_CONTENT);
        params.bottomMargin = gap / 2;
        toggle.setLayoutParams(params);
        return toggle;
    }
}

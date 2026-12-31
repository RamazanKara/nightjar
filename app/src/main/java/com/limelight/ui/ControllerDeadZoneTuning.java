/**
 * Inline controller-test adjustments. Sliders only affect the local preview until Save.
 */
package com.limelight.ui;

import android.content.SharedPreferences;
import android.preference.PreferenceManager;
import android.view.View;
import android.widget.TextView;

import com.limelight.R;
import com.limelight.preferences.PreferenceConfiguration;

public final class ControllerDeadZoneTuning {
    private final ControllerStudioCardView studio;
    private final View toggle, panel, save, remap;
    private final StepSlider inner, outer, trigger;
    private int originalInner, originalOuter, originalTrigger;

    public ControllerDeadZoneTuning(View page) {
        studio = page.findViewById(R.id.controller_live_card);
        toggle = page.findViewById(R.id.controller_live_tune);
        panel = page.findViewById(R.id.controller_live_tuning);
        save = page.findViewById(R.id.controller_live_save);
        remap = page.findViewById(R.id.controller_live_remap);
        inner = slider(R.id.controller_live_inner, R.id.controller_live_inner_label,
                R.string.title_seekbar_deadzone, PreferenceConfiguration.MIN_STICK_DEADZONE, 20);
        outer = slider(R.id.controller_live_outer, R.id.controller_live_outer_label,
                R.string.title_seekbar_stick_outer_deadzone, 0, 50);
        trigger = slider(R.id.controller_live_trigger, R.id.controller_live_trigger_label,
                R.string.title_seekbar_trigger_deadzone, 0, 30);
        toggle.setOnClickListener(v -> open());
        save.setOnClickListener(v -> close(true));
        page.findViewById(R.id.controller_live_cancel).setOnClickListener(v -> close(false));
    }

    private StepSlider slider(int id, int labelId, int title, int min, int max) {
        StepSlider slider = panel.findViewById(id);
        TextView label = panel.findViewById(labelId);
        String name = panel.getResources().getString(title);
        slider.setMax(max - min);
        slider.setKeyStep(1);
        slider.setContentDescription(name);
        slider.setPositionText(value -> (value + min) + "%");
        slider.showValueAboveOnly();
        slider.addOnChangeListener((view, value, fromUser) ->
                label.setText(name + "   " + (Math.round(value) + min) + "%"));
        label.setText(name + "   " + min + "%");
        slider.setOnPositionChangeListener((view, value) -> preview());
        return slider;
    }

    private void open() {
        originalInner = studio.stickDeadzonePercent();
        originalOuter = studio.stickOuterDeadzonePercent();
        originalTrigger = studio.triggerDeadzonePercent();
        inner.setPosition(originalInner - PreferenceConfiguration.MIN_STICK_DEADZONE);
        outer.setPosition(originalOuter);
        trigger.setPosition(originalTrigger);
        save.setEnabled(false);
        panel.setVisibility(View.VISIBLE);
        remap.setVisibility(View.GONE);
        toggle.setVisibility(View.GONE);
        if (!panel.isInTouchMode()) inner.requestFocus();
        panel.post(() -> {
            if (panel.isShown()) panel.requestRectangleOnScreen(
                    new android.graphics.Rect(0, 0, panel.getWidth(), panel.getHeight()));
        });
    }

    private void preview() {
        int i = inner.getPosition() + PreferenceConfiguration.MIN_STICK_DEADZONE, o = outer.getPosition(), t = trigger.getPosition();
        studio.previewDeadzones(i, o, t);
        save.setEnabled(i != originalInner || o != originalOuter || t != originalTrigger);
    }

    public boolean cancel() {
        if (panel.getVisibility() != View.VISIBLE) return false;
        close(false);
        return true;
    }

    private void close(boolean persist) {
        if (persist) {
            SharedPreferences.Editor editor =
                    PreferenceManager.getDefaultSharedPreferences(studio.getContext()).edit();
            if (studio.stickDeadzonePercent() != originalInner) {
                editor.putInt(ControllerStudioCardView.PREF_STICK_DZ, studio.stickDeadzonePercent());
            }
            if (studio.stickOuterDeadzonePercent() != originalOuter) {
                editor.putInt(ControllerStudioCardView.PREF_STICK_OUTER_DZ, studio.stickOuterDeadzonePercent());
            }
            if (studio.triggerDeadzonePercent() != originalTrigger) {
                editor.putInt(ControllerStudioCardView.PREF_TRIGGER_DZ, studio.triggerDeadzonePercent());
            }
            editor.apply();
        } else {
            studio.previewDeadzones(originalInner, originalOuter, originalTrigger);
        }
        panel.setVisibility(View.GONE);
        remap.setVisibility(View.VISIBLE);
        toggle.setVisibility(View.VISIBLE);
        if (!toggle.isInTouchMode()) toggle.requestFocus();
    }
}

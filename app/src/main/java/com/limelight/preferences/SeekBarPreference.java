package com.limelight.preferences;

import com.limelight.ui.Haptics;
import com.limelight.ui.NavigationDialogBuilder;
import com.google.android.material.button.MaterialButton;
import com.google.android.material.color.MaterialColors;
import android.content.Context;
import android.os.Bundle;
import android.os.SystemClock;
import android.preference.DialogPreference;
import android.util.AttributeSet;
import android.util.TypedValue;
import android.view.Gravity;
import android.view.View;
import android.widget.Button;
import android.widget.LinearLayout;
import android.widget.ScrollView;
import android.widget.TextView;

import com.limelight.R;
import com.limelight.ui.StepSlider;
import com.limelight.utils.UiHelper;

import java.util.Locale;

// Based on a Stack Overflow example: http://stackoverflow.com/questions/1974193/slider-on-my-preferencescreen
/**
 * A number set with a slider, on a linear or logarithmic scale. The slider stands in the row itself: a finger drags it, a D-pad on
 * the row steps it with Left and Right, and the value is stored when the finger or the key is let go. The row's press opens the same
 * slider in a dialog with single steps, presets and the explanation. Ticks are throttled ({@link #SLIDER_TICK_MS}).
 */
public class SeekBarPreference extends DialogPreference
{
    private static final String ANDROID_SCHEMA_URL = "http://schemas.android.com/apk/res/android";
    private static final String SEEKBAR_SCHEMA_URL = "http://schemas.moonlight-stream.com/apk/res/seekbar";

    // Slider resolution in logarithmic mode
    static final int LOG_POSITIONS = 1000;

    private StepSlider seekBar;
    private TextView valueText;
    private final Context context;

    private final String dialogMessage;
    private final String suffix;
    private final int defaultValue;
    private int maxValue;
    private final int minValue;
    private final int stepSize;
    private final int keyStepSize;
    private final int divisor;
    private final boolean logScale;
    private final int[] presets;
    private int currentValue;
    // Value shown in the open dialog; persisted only when the user confirms
    private int dialogValue;
    // What the row's own slider was moved to and has not stored yet.
    private Integer moved;
    // A fast drag crosses a value every frame, and some vendors play the tick hard enough that
    // 60-144 a second buzzes: the slider ticks at most once per SLIDER_TICK_MS.
    static final long SLIDER_TICK_MS = 30;
    private long lastSliderTick = -SLIDER_TICK_MS;
    private java.util.function.IntConsumer onMoved;
    /** A dead zone's live picture over the dialog's slider; null for every other setting. */
    private com.limelight.ui.ControllerPartView picture;

    public SeekBarPreference(Context context, AttributeSet attrs) {
        super(context, attrs);
        this.context = context;

        // Read the message from XML
        int dialogMessageId = attrs.getAttributeResourceValue(ANDROID_SCHEMA_URL, "dialogMessage", 0);
        if (dialogMessageId == 0) {
            dialogMessage = getSummary() == null ? null : getSummary().toString();
        }
        else {
            dialogMessage = context.getString(dialogMessageId);
        }

        // Get the suffix for the number displayed in the dialog
        int suffixId = attrs.getAttributeResourceValue(ANDROID_SCHEMA_URL, "text", 0);
        if (suffixId == 0) {
            suffix = attrs.getAttributeValue(ANDROID_SCHEMA_URL, "text");
        }
        else {
            suffix = context.getString(suffixId);
        }

        // Get default, min, and max seekbar values
        defaultValue = attrs.getAttributeIntValue(ANDROID_SCHEMA_URL, "defaultValue", PreferenceConfiguration.getDefaultBitrate(context));
        maxValue = attrs.getAttributeIntValue(ANDROID_SCHEMA_URL, "max", 100);
        minValue = attrs.getAttributeIntValue(SEEKBAR_SCHEMA_URL, "min", 1);
        stepSize = attrs.getAttributeIntValue(SEEKBAR_SCHEMA_URL, "step", 1);
        divisor = attrs.getAttributeIntValue(SEEKBAR_SCHEMA_URL, "divisor", 1);
        keyStepSize = attrs.getAttributeIntValue(SEEKBAR_SCHEMA_URL, "keyStep", 0);
        logScale = attrs.getAttributeBooleanValue(SEEKBAR_SCHEMA_URL, "logScale", false);
        int presetsId = attrs.getAttributeResourceValue(SEEKBAR_SCHEMA_URL, "presets", 0);
        presets = presetsId == 0 ? new int[0] : context.getResources().getIntArray(presetsId);
    }

    /** The row's slider keeps one touch listener for its life, which asks the setting the row is bound to now. */
    private static final class RowSlider implements com.google.android.material.slider.Slider.OnSliderTouchListener {
        SeekBarPreference owner;
        View row;

        @Override public void onStartTrackingTouch(com.google.android.material.slider.Slider slider) { }

        @Override public void onStopTrackingTouch(com.google.android.material.slider.Slider slider) {
            owner.storeMoved();
        }
    }

    /** Told each value the row's slider passes, before it is stored. */
    void setOnMoved(java.util.function.IntConsumer onMoved) {
        this.onMoved = onMoved;
    }

    private void bindSlider(View row) {
        StepSlider slider = row.findViewById(R.id.settings_slider);
        if (slider == null) return;
        RowSlider bound = (RowSlider) slider.getTag();
        if (bound == null) {
            slider.setTag(bound = new RowSlider());
            slider.addOnSliderTouchListener(bound);
            slider.showValueAboveOnly();
        }
        bound.owner = this;
        bound.row = row;
        TextView value = row.findViewById(android.R.id.summary);
        TextView note = row.findViewById(R.id.settings_note);
        int stored = shownValue();
        slider.setOnPositionChangeListener(null);
        setUpScale(slider);
        slider.setPosition(valueToPosition(clamp(moved != null ? moved : stored, minValue, maxValue)));
        slider.setPositionText(position -> formatValue(positionToValue(position)));
        slider.setOnPositionChangeListener((moving, position) -> {
            int now = positionToValue(position);
            if (now != (moved != null ? moved : stored)) tick(moving, SystemClock.uptimeMillis());
            moved = now;
            value.setText(formatValue(now));
            if (onMoved != null) onMoved.accept(now);
        });
        // The summary is the value, and after it what is worth knowing about it (SettingNote).
        value.setText(formatValue(moved != null ? moved : stored));
        value.setVisibility(View.VISIBLE);
        CharSequence rest = SettingNote.after(getSummary());
        note.setText(rest);
        note.setVisibility(rest == null ? View.GONE : View.VISIBLE);
    }

    /** Stores what the row's slider was moved to, unless the page refuses it. */
    void storeMoved() {
        if (moved == null) return;
        int value = moved;
        moved = null;
        if (value != shownValue() && callChangeListener(value)) {
            currentValue = value;
            persistInt(value);
        }
        notifyChanged();
    }

    private void setUpScale(StepSlider slider) {
        slider.setMax(logScale ? LOG_POSITIONS : maxValue - minValue);
        if (logScale) slider.setKeyStep(LOG_POSITIONS / 100);
        else if (keyStepSize != 0) slider.setKeyStep(keyStepSize);
    }

    @Override
    protected void onBindView(View view) {
        super.onBindView(view);
        bindSlider(view);
        // The explanation is the dialog's message; TalkBack reaches it from the row itself,
        // as on a switch (MaterialSwitchPreference).
        Runnable showExplanation = dialogMessage == null ? null : () -> UiHelper.showDialog(context,
                new NavigationDialogBuilder(context).setTitle(getTitle()).setMessage(dialogMessage)
                        .setPositiveButton(android.R.string.ok, null).create());
        view.setTag(R.id.preference_help, showExplanation);
        androidx.core.view.ViewCompat.setAccessibilityDelegate(view, new androidx.core.view.AccessibilityDelegateCompat() {
            @Override
            public void onInitializeAccessibilityNodeInfo(View host,
                    androidx.core.view.accessibility.AccessibilityNodeInfoCompat info) {
                super.onInitializeAccessibilityNodeInfo(host, info);
                StepSlider slider = host.findViewById(R.id.settings_slider);
                if (slider != null && isEnabled()) {
                    info.setClassName(slider.getAccessibilityClassName());
                    info.setRangeInfo(androidx.core.view.accessibility.AccessibilityNodeInfoCompat.RangeInfoCompat.obtain(
                            androidx.core.view.accessibility.AccessibilityNodeInfoCompat.RangeInfoCompat.RANGE_TYPE_INT, 0, slider.getMax(), slider.getPosition()));
                    info.addAction(androidx.core.view.accessibility.AccessibilityNodeInfoCompat.AccessibilityActionCompat.ACTION_SCROLL_FORWARD);
                    info.addAction(androidx.core.view.accessibility.AccessibilityNodeInfoCompat.AccessibilityActionCompat.ACTION_SCROLL_BACKWARD);
                }
                if (showExplanation != null) {
                    info.addAction(new androidx.core.view.accessibility.AccessibilityNodeInfoCompat.AccessibilityActionCompat(
                            R.id.preference_help, context.getString(R.string.setting_help, getTitle())));
                }
            }

            @Override public boolean performAccessibilityAction(View host, int action, Bundle args) {
                StepSlider slider = host.findViewById(R.id.settings_slider);
                boolean forward = action == androidx.core.view.accessibility.AccessibilityNodeInfoCompat.ACTION_SCROLL_FORWARD;
                if (slider != null && isEnabled() && (forward || action == androidx.core.view.accessibility.AccessibilityNodeInfoCompat.ACTION_SCROLL_BACKWARD)) {
                    moved = positionToValue(Math.max(0, Math.min(slider.getMax(), valueToPosition(shownValue()) + (forward ? 1 : -1) * slider.getKeyStep())));
                    storeMoved();
                    return true;
                }
                if (action == R.id.preference_help && showExplanation != null) {
                    showExplanation.run();
                    return true;
                }
                return super.performAccessibilityAction(host, action, args);
            }
        });
    }

    private int dp(int value) {
        return Math.round(TypedValue.applyDimension(TypedValue.COMPLEX_UNIT_DIP, value,
                context.getResources().getDisplayMetrics()));
    }

    public void setMaxValue(int maxValue) {
        int most = Math.max(minValue, maxValue);
        if (most == this.maxValue) return;
        this.maxValue = most;
        notifyChanged();
    }

    // Logarithmic values snap to a step that stays fine where most streams sit (1 Mbps below 100 Mbps)
    static int logStep(int value) {
        if (value < 10000) {
            return 500;
        }
        else if (value < 100000) {
            return 1000;
        }
        else if (value < 300000) {
            return 5000;
        }
        else if (value < 1000000) {
            return 10000;
        }
        else if (value < 2000000) {
            return 50000;
        }
        return 100000;
    }

    static int clamp(int value, int min, int max) {
        return Math.max(min, Math.min(max, value));
    }

    static int positionToLogValue(int position, int min, int max) {
        double raw = min * Math.pow((double) max / min, position / (double) LOG_POSITIONS);
        int step = logStep((int) raw);
        return clamp((int) (Math.round(raw / step) * step), min, max);
    }

    static int logValueToPosition(int value, int min, int max) {
        value = clamp(value, min, max);
        return (int) Math.round(LOG_POSITIONS * Math.log((double) value / min) / Math.log((double) max / min));
    }

    static int nudge(int value, boolean up, boolean logScale, int stepSize, int min, int max) {
        int step = logScale ? logStep(up ? value : value - 1) : stepSize;
        // floorDiv keeps negative values stepping the right way
        int next = up ? (Math.floorDiv(value, step) + 1) * step : Math.floorDiv(value - 1, step) * step;
        return clamp(next, min, max);
    }

    // The slider runs from 0, so a linear range that starts below zero is shifted by its minimum
    static int linearPositionToValue(int position, int min, int max, int step) {
        int raw = position + min;
        return clamp(Math.floorDiv(raw + (step - 1), step) * step, min, max);
    }

    static int linearValueToPosition(int value, int min, int max) {
        return clamp(value, min, max) - min;
    }

    private int positionToValue(int position) {
        if (logScale) {
            return positionToLogValue(position, minValue, maxValue);
        }
        return linearPositionToValue(position, minValue, maxValue, stepSize);
    }

    private int valueToPosition(int value) {
        return logScale ? logValueToPosition(value, minValue, maxValue) : linearValueToPosition(value, minValue, maxValue);
    }

    private void showDialogValue(int value) {
        dialogValue = value;
        valueText.setText(formatValue(value));
        if (picture != null) picture.preview(getKey(), value);
        int position = valueToPosition(value);
        if (seekBar.getPosition() != position) {
            seekBar.setPosition(position);
        }
    }

    /** A button's new value, with the slider's step tick when it changes anything. */
    private void stepTo(View button, int value) {
        if (value != dialogValue) Haptics.perform(button, Haptics.Kind.STEP);
        showDialogValue(value);
    }

    private void tick(View slider, long now) {
        if (now - lastSliderTick < SLIDER_TICK_MS) return;
        lastSliderTick = now;
        Haptics.perform(slider, Haptics.Kind.STEP);
    }

    /** The slider dragged to a value at uptime {@code now}: shows it, ticking at most once per SLIDER_TICK_MS. */
    void slideTo(View slider, int value, long now) {
        // A tick per value the user sees change, not per slider position (a log scale has 1000).
        if (value != dialogValue) tick(slider, now);
        dialogValue = value;
        valueText.setText(formatValue(dialogValue));
        if (picture != null) picture.preview(getKey(), value);
    }

    private Button smallButton(String label) {
        Button button = new MaterialButton(context, null, androidx.appcompat.R.attr.borderlessButtonStyle);
        button.setText(label);
        button.setAllCaps(false);
        button.setMinWidth(dp(48));
        button.setMinimumWidth(dp(48));
        button.setMinHeight(dp(48));
        button.setMinimumHeight(dp(48));
        return button;
    }

    @Override
    protected View onCreateDialogView() {
        LinearLayout body = new LinearLayout(context);
        body.setOrientation(LinearLayout.VERTICAL);
        body.setPadding(dp(16), dp(8), dp(16), dp(8));

        if (dialogMessage != null) {
            TextView message = new TextView(context);
            message.setTextAppearance(context, R.style.TextAppearance_Nightjar_Body);
            message.setPadding(dp(8), 0, dp(8), dp(8));
            message.setText(dialogMessage);
            body.addView(message);
        }

        picture = com.limelight.ui.ControllerPartView.forDialog(context, getKey(), getSharedPreferences(),
                new com.limelight.ui.ControllerPartView.Listener() {
                    @Override public void onTune(String key, int value, boolean done) {
                        // The other dead zone of the sticks has a row and a dialog of its own.
                        if (key.equals(getKey())) showDialogValue(value);
                    }

                    @Override public void onPlay(int control, float x, float y) { }
                });
        if (picture != null) {
            // A fifth of a TV's height leaves the slider under it in view.
            body.addView(picture, new LinearLayout.LayoutParams(LinearLayout.LayoutParams.MATCH_PARENT,
                    Math.min(dp(148), context.getResources().getDisplayMetrics().heightPixels / 5)));
        }

        LinearLayout layout = sliderPanel(body);
        valueText = new TextView(context);
        valueText.setGravity(Gravity.CENTER_HORIZONTAL);
        valueText.setTextAppearance(context, R.style.TextAppearance_Nightjar_Display);
        valueText.setTextSize(32);
        // The theme's plain text colour was near the glass dialog's own and hid the value (nightjar#61).
        valueText.setTextColor(MaterialColors.getColor(context, com.google.android.material.R.attr.colorOnSurface, 0));
        // The picture says the value where it applies.
        if (picture != null) valueText.setVisibility(View.GONE);
        layout.addView(valueText, new LinearLayout.LayoutParams(
                LinearLayout.LayoutParams.MATCH_PARENT, LinearLayout.LayoutParams.WRAP_CONTENT));

        LinearLayout sliderRow = new LinearLayout(context);
        sliderRow.setOrientation(LinearLayout.HORIZONTAL);
        sliderRow.setGravity(Gravity.CENTER_VERTICAL);
        Button minus = smallButton("−");
        minus.setTextSize(22);
        minus.setContentDescription(context.getString(R.string.seekbar_decrease));
        minus.setOnClickListener(v -> stepTo(v, nudge(dialogValue, false, logScale, stepSize, minValue, maxValue)));
        Button plus = smallButton("+");
        plus.setTextSize(22);
        plus.setContentDescription(context.getString(R.string.seekbar_increase));
        plus.setOnClickListener(v -> stepTo(v, nudge(dialogValue, true, logScale, stepSize, minValue, maxValue)));

        seekBar = new StepSlider(context);
        seekBar.setMinimumHeight(dp(48));
        seekBar.setContentDescription(getTitle());
        seekBar.setPositionText(position -> formatValue(positionToValue(position)));
        seekBar.showValueAboveOnly();
        seekBar.setOnPositionChangeListener((slider, position) ->
                slideTo(slider, positionToValue(position), SystemClock.uptimeMillis()));
        sliderRow.addView(minus);
        sliderRow.addView(seekBar, new LinearLayout.LayoutParams(0, LinearLayout.LayoutParams.WRAP_CONTENT, 1));
        sliderRow.addView(plus);
        layout.addView(sliderRow, new LinearLayout.LayoutParams(
                LinearLayout.LayoutParams.MATCH_PARENT, LinearLayout.LayoutParams.WRAP_CONTENT));

        if (presets.length > 0) {
            TextView presetLabel = new TextView(context);
            presetLabel.setTextAppearance(context, R.style.TextAppearance_Nightjar_Label);
            presetLabel.setPadding(dp(8), dp(8), dp(8), 0);
            presetLabel.setText(suffix == null ? context.getString(R.string.seekbar_presets) :
                    context.getString(R.string.seekbar_presets_unit, suffix));
            layout.addView(presetLabel);
            int perRow = 3;
            LinearLayout row = null;
            for (int i = 0; i < presets.length; i++) {
                if (i % perRow == 0) {
                    row = new LinearLayout(context);
                    row.setOrientation(LinearLayout.HORIZONTAL);
                    layout.addView(row, new LinearLayout.LayoutParams(
                            LinearLayout.LayoutParams.MATCH_PARENT, LinearLayout.LayoutParams.WRAP_CONTENT));
                }
                final int preset = clamp(presets[i], minValue, maxValue);
                Button button = smallButton(formatNumber(preset));
                button.setOnClickListener(v -> stepTo(v, preset));
                row.addView(button, new LinearLayout.LayoutParams(0, LinearLayout.LayoutParams.WRAP_CONTENT, 1));
            }
        }

        currentValue = startingValue();
        setUpScale(seekBar);
        showDialogValue(clamp(currentValue, minValue, maxValue));

        ScrollView scroll = new ScrollView(context);
        scroll.addView(body);
        return scroll;
    }

    /** A combined setting can group the slider and its presets below a mode picker. */
    protected LinearLayout sliderPanel(LinearLayout body) {
        return body;
    }

    protected int startingValue() {
        return shouldPersist() ? getPersistedInt(defaultValue) : currentValue;
    }

    @Override
    protected void onBindDialogView(View v) {
        super.onBindDialogView(v);
        showDialogValue(clamp(currentValue, minValue, maxValue));
    }

    @Override
    protected void onSetInitialValue(boolean restore, Object defaultValue)
    {
        super.onSetInitialValue(restore, defaultValue);
        if (restore) {
            currentValue = shouldPersist() ? getPersistedInt(this.defaultValue) : 0;
        }
        else {
            currentValue = (Integer) defaultValue;
        }
    }

    // Whole numbers drop the decimal (20 Mbps); fractional ones keep one place (2.5 Mbps)
    private String formatNumber(int value) {
        if (divisor == 1) {
            return String.valueOf(value);
        }
        if (value % divisor == 0) {
            return String.valueOf(value / divisor);
        }
        return String.format((Locale)null, "%.1f", value / (float)divisor);
    }

    private String formatValue(int value) {
        String t = formatNumber(value);
        return suffix == null ? t : t.concat(suffix.length() > 1 ? " "+suffix : suffix);
    }

    // Reads the persisted value so values written directly to SharedPreferences are shown too
    public String getValueText() {
        return formatValue(shownValue());
    }

    /** The stored value, or the highest one offered now: a bitrate chosen for PyroWave stays stored while another codec takes less. */
    protected int shownValue() {
        return Math.min(startingValue(), maxValue);
    }

    protected void acceptValue(int value) {
        if (value != shownValue() && callChangeListener(value)) {
            currentValue = value;
            persistInt(value);
            notifyChanged();
        }
    }

    @Override
    public void showDialog(Bundle state) {
        UiHelper.showDialog(context, new NavigationDialogBuilder(context)
                .setTitle(getTitle()).setView(onCreateDialogView())
                .setNegativeButton(android.R.string.cancel, null)
                .setPositiveButton(android.R.string.ok, (dialog, which) -> acceptValue(dialogValue)).create());
    }
}

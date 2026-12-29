/**
 * The one slider in the middle of the first page's row ({@link ControlCenterLine}): a step down, the name and the value over the track, a
 * step up. A finger drags it, the D-pad's left and right move it, and either button moves it one step.
 */
package com.limelight.ui;

import android.content.Context;
import android.content.res.Resources;
import android.view.LayoutInflater;
import android.view.View;
import android.view.ViewGroup;
import android.widget.TextView;

import androidx.core.content.ContextCompat;

import com.google.android.material.button.MaterialButton;
import com.limelight.R;

final class ControlCenterTrack extends ViewGroup {
    final TextView name, value;
    final StepSlider slider;
    final MaterialButton less, more;
    private static final float[] NAME_STEPS = {1f, .9f, .8f, .7f};
    private final int gap, button;
    private final float nameSize;
    private int valueWide;

    ControlCenterTrack(Context context, CharSequence label, StepSlider slider) {
        super(context);
        this.slider = slider;
        Resources res = context.getResources();
        gap = res.getDimensionPixelSize(R.dimen.control_center_gap);
        button = res.getDimensionPixelSize(ControlCenterCards.television(context) ? R.dimen.control_center_pill_height : R.dimen.nj_size_touch_min);
        setClipChildren(false);
        setClipToPadding(false);
        name = text(R.style.TextAppearance_Nightjar_Supporting, R.color.nj_surface_control_center_label_secondary);
        name.setText(label);
        nameSize = name.getTextSize();
        value = text(R.style.TextAppearance_Nightjar_Label, R.color.nj_surface_control_center_label);
        value.setFontFeatureSettings("tnum");
        value.setGravity(android.view.Gravity.END);
        // A fixed width, valueWide: a TextView as wide as its words asks for a layout with each of them.
        value.getLayoutParams().width = LayoutParams.MATCH_PARENT;
        // The slider says its name and value itself.
        name.setImportantForAccessibility(IMPORTANT_FOR_ACCESSIBILITY_NO);
        slider.setContentDescription(label);
        slider.showValueAboveOnly();
        slider.setId(View.generateViewId());
        less = step(R.drawable.ic_minus, R.string.seekbar_decrease, label, false);
        addView(slider);
        more = step(R.drawable.ic_plus, R.string.seekbar_increase, label, true);
    }

    private TextView text(int appearance, int ink) {
        TextView view = new TextView(getContext());
        view.setTextAppearance(getContext(), appearance);
        view.setTextColor(ContextCompat.getColor(getContext(), ink));
        view.setMaxLines(1);
        view.setEllipsize(android.text.TextUtils.TruncateAt.END);
        addView(view);
        return view;
    }

    /** Room for this value: the words beside it keep their place and size whatever it shows up to that. */
    void reserve(CharSequence text) {
        int wide = (int) Math.ceil(value.getPaint().measureText(text, 0, text.length())) + 1;
        if (wide <= valueWide) return;
        valueWide = wide;
        value.requestLayout();
    }

    /** The value now. Within its room a step draws the value alone, and nothing is laid out again under the finger. */
    void show(CharSequence text) {
        reserve(text);
        if (!android.text.TextUtils.equals(text, value.getText())) value.setText(text);
    }

    private MaterialButton step(int icon, int said, CharSequence label, boolean up) {
        MaterialButton button = (MaterialButton) LayoutInflater.from(getContext()).inflate(R.layout.control_center_action, this, false);
        button.setText(null);
        button.setIconResource(icon);
        button.setIconPadding(0);
        button.setIconGravity(MaterialButton.ICON_GRAVITY_TEXT_START);
        int side = (this.button - button.getIconSize()) / 2;
        button.setPadding(side, 0, side, 0);
        button.setMinWidth(0);
        button.setMinimumWidth(0);
        button.setMinHeight(0);
        button.setMinimumHeight(0);
        button.setContentDescription(label + ", " + getContext().getString(said));
        // For a finger and a screen reader. The arrows move the track itself, and never stop at these on their way past it.
        button.setFocusable(false);
        button.setOnClickListener(pressed -> nudge(up));
        addView(button);
        return button;
    }

    /** One step, as the D-pad's: false at an end or while the track cannot be moved. */
    boolean nudge(boolean up) {
        if (!slider.isEnabled()) return false;
        int next = Math.max(0, Math.min(slider.getMax(), slider.getPosition() + (up ? 1 : -1) * slider.getKeyStep()));
        if (next == slider.getPosition()) return false;
        Haptics.feedback(this, Haptics.Event.FOCUS_TICK);
        slider.setPosition(next);
        StepSlider.OnPositionChangeListener listener = slider.positionChangeListener();
        if (listener != null) listener.onPositionChanged(slider, next);
        return true;
    }

    /** The track and its steps can be moved, or only show what something else sets. */
    void setUsable(boolean usable) {
        slider.setEnabled(usable);
        less.setEnabled(usable);
        more.setEnabled(usable);
    }

    private static void measure(View view, int width, int height) {
        view.measure(MeasureSpec.makeMeasureSpec(Math.max(0, width), MeasureSpec.EXACTLY), height > 0
                ? MeasureSpec.makeMeasureSpec(height, MeasureSpec.EXACTLY) : MeasureSpec.makeMeasureSpec(0, MeasureSpec.UNSPECIFIED));
    }

    @Override
    protected void onMeasure(int widthSpec, int heightSpec) {
        int width = MeasureSpec.getSize(widthSpec), column = width - 2 * (button + gap);
        measure(less, button, button);
        measure(more, button, button);
        measure(value, Math.min(column, valueWide), 0);
        int beside = column - 2 * slider.getTrackSidePadding() - value.getMeasuredWidth() - gap;
        fitName(beside);
        measure(name, beside, 0);
        measure(slider, column, 0);
        int high = Math.max(button, words() + track());
        if (MeasureSpec.getMode(heightSpec) == MeasureSpec.EXACTLY) high = MeasureSpec.getSize(heightSpec);
        setMeasuredDimension(width, high);
    }

    // A long word for it gets smaller beside the value; set only where it changes, it asks for no second layout.
    private void fitName(int room) {
        android.text.TextPaint paint = new android.text.TextPaint(name.getPaint());
        float size = nameSize;
        for (float step : NAME_STEPS) {
            size = nameSize * step;
            paint.setTextSize(size);
            if (paint.measureText(name.getText().toString()) <= room - 1) break;
        }
        if (Math.abs(size - name.getTextSize()) > .1f) name.setTextSize(android.util.TypedValue.COMPLEX_UNIT_PX, size);
    }

    private int words() {
        return Math.max(name.getMeasuredHeight(), value.getMeasuredHeight());
    }

    // A slider keeps a finger's height around its track; the words may stand in the upper part of that.
    private int track() {
        return slider.getMeasuredHeight() * 3 / 4;
    }

    private void place(View view, int x, int y) {
        int left = getLayoutDirection() == LAYOUT_DIRECTION_RTL ? getWidth() - x - view.getMeasuredWidth() : x;
        view.layout(left, y, left + view.getMeasuredWidth(), y + view.getMeasuredHeight());
    }

    @Override
    protected void onLayout(boolean changed, int l, int t, int r, int b) {
        int width = r - l, high = b - t, column = button + gap;
        place(less, 0, (high - button) / 2);
        place(more, width - button, (high - button) / 2);
        int top = Math.max(0, (high - words() - track()) / 2), side = slider.getTrackSidePadding();
        place(name, column + side, top);
        place(value, width - column - side - value.getMeasuredWidth(), top);
        place(slider, column, top + words() + track() - slider.getMeasuredHeight());
    }
}

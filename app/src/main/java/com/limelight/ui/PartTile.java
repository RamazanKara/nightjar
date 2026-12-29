/**
 * One choice of the controller settings' card: a part of the controller with its value under the name, or a vibration strength.
 */
package com.limelight.ui;

import android.content.Context;
import android.content.res.ColorStateList;
import android.graphics.Canvas;
import android.graphics.Rect;
import android.text.SpannableString;
import android.text.Spanned;
import android.text.style.ForegroundColorSpan;
import android.view.Gravity;

import androidx.appcompat.content.res.AppCompatResources;
import androidx.appcompat.widget.AppCompatCheckedTextView;
import androidx.core.widget.TextViewCompat;

import com.google.android.material.color.MaterialColors;
import com.limelight.R;

final class PartTile extends AppCompatCheckedTextView {
    private final FocusRing ring;
    private final float radius;
    private final ColorStateList ink;
    private String name = "", value = "";

    PartTile(Context context) {
        super(context);
        ring = new FocusRing(context);
        radius = getResources().getDimension(R.dimen.nj_radius_control);
        TextViewCompat.setTextAppearance(this, R.style.TextAppearance_Nightjar_Label);
        ink = AppCompatResources.getColorStateList(context, R.color.settings_preset_chip_text);
        setTextColor(ink);
        setBackgroundResource(R.drawable.settings_preset_chip);
        setGravity(Gravity.CENTER);
        int touch = getResources().getDimensionPixelSize(R.dimen.nj_size_touch_min);
        setMinimumHeight(touch);
        setMinHeight(touch);
        int side = getResources().getDimensionPixelSize(R.dimen.space_xs);
        setPadding(side, side, side, side);
        setClickable(true);
        setFocusable(true);
        if (android.os.Build.VERSION.SDK_INT >= android.os.Build.VERSION_CODES.O) setDefaultFocusHighlightEnabled(false);
    }

    /** The name, and its value on a line of its own unless that is empty. */
    void show(String name, String value) {
        if (name.equals(this.name) && value.equals(this.value)) return;
        this.name = name;
        this.value = value;
        write();
    }

    String value() {
        return value;
    }

    private void write() {
        if (value.isEmpty()) {
            setText(name);
            setContentDescription(null);
            return;
        }
        SpannableString text = new SpannableString(name + "\n" + value);
        // The chosen tile is filled: its value keeps that fill's own ink.
        if (!isChecked() && !AppTheme.isHighContrast(getContext())) {
            text.setSpan(new ForegroundColorSpan(MaterialColors.getColor(this,
                    com.google.android.material.R.attr.colorOnSurfaceVariant, 0)), name.length() + 1, text.length(),
                    Spanned.SPAN_EXCLUSIVE_EXCLUSIVE);
        }
        setText(text);
        setContentDescription(name + ", " + value);
    }

    @Override public void setChecked(boolean checked) {
        boolean changed = checked != isChecked();
        super.setChecked(checked);
        if (changed && value != null) write();
    }

    @Override protected void onFocusChanged(boolean gained, int direction, Rect previously) {
        super.onFocusChanged(gained, direction, previously);
        invalidate();
    }

    @Override protected void onDraw(Canvas canvas) {
        super.onDraw(canvas);
        if (isFocused()) ring.drawRing(canvas, getScrollX(), getScrollY(), getScrollX() + getWidth(), getScrollY() + getHeight(), radius);
    }

    @Override public CharSequence getAccessibilityClassName() {
        return android.widget.RadioButton.class.getName();
    }
}

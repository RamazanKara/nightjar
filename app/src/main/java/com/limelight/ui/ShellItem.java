package com.limelight.ui;

import android.content.Context;
import android.content.res.ColorStateList;
import android.text.TextPaint;
import android.util.AttributeSet;
import android.util.TypedValue;
import android.view.Gravity;

import androidx.core.widget.TextViewCompat;

import com.google.android.material.button.MaterialButton;
import com.google.android.material.color.MaterialColors;
import com.limelight.R;

/**
 * One destination of the shell bar: its icon beside its word on a wide window, over it on a phone. The current one has full ink and
 * the neutral pill {@link GlassTabs} draws. On a phone's fixed share of the width a long word or a large font sets it smaller
 * instead of cutting it.
 */
public final class ShellItem extends MaterialButton {
    /** On a phone: the icon stands in the middle of a pill this high, the word this far under the pill. */
    static final int PILL_HEIGHT_DP = 32, PILL_WIDTH_DP = 58, UNDER_PILL_DP = 3;
    private static final int STACKED_ICON_DP = 23;
    /** Over the pill and under the word. */
    private static final int STACKED_ROOM_DP = 6;
    /** What is left of the other destinations' ink on artwork. */
    private static final float CALM = .68f;
    private boolean stacked;
    private boolean iconOnly;
    private CharSequence fullLabel;
    private int savedIconPadding = -1;
    private int savedPadStart = -1, savedPadEnd = -1;
    private float wordSize;

    public ShellItem(Context context, AttributeSet attrs) {
        super(context, attrs);
        if (android.os.Build.VERSION.SDK_INT >= android.os.Build.VERSION_CODES.O) setDefaultFocusHighlightEnabled(false);
        setStateListAnimator(Motion.press(context));
        // The word's own inks: the style's come from a cache that can still hold the other look's after a change of theme.
        setIconTint(getTextColors());
    }

    /** On a wide window a look whose page is artwork has the words alone. */
    @Override
    public void setIcon(android.graphics.drawable.Drawable icon) {
        PluginContext look = PluginContext.of(getContext());
        boolean alone = look != null && look.artPage && GlassForm.of(getContext()) != GlassForm.PHONE;
        super.setIcon(alone ? null : icon);
    }

    /** A phone's bar: the word under the icon. */
    void setStacked() {
        stacked = true;
        float density = getResources().getDisplayMetrics().density;
        TextViewCompat.setTextAppearance(this, R.style.TextAppearance_Nightjar_Tab);
        wordSize = getTextSize();
        setGravity(Gravity.CENTER);
        setIconGravity(ICON_GRAVITY_TEXT_TOP);
        setIconSize(Math.round(STACKED_ICON_DP * density));
        // The icon's middle is the pill's: half the pill goes on under it, then the gap, then the word.
        setIconPadding(Math.round((PILL_HEIGHT_DP - STACKED_ICON_DP) / 2f * density + UNDER_PILL_DP * density));
        setPadding(0, Math.round((PILL_HEIGHT_DP - STACKED_ICON_DP) / 2f * density), 0, 0);
        setMaxLines(1);
        setIncludeFontPadding(false);
        PluginContext look = PluginContext.of(getContext());
        if (look == null || !look.artPage) return;
        // Without the pill a line under the word marks the page, and the others stand back further.
        int quiet = MaterialColors.getColor(this, com.google.android.material.R.attr.colorOnSurfaceVariant);
        setTextColor(new ColorStateList(new int[][] {{android.R.attr.state_selected}, {android.R.attr.state_focused}, {}},
                new int[] {MaterialColors.getColor(this, R.attr.glassOnSelected), MaterialColors.getColor(this, com.google.android.material.R.attr.colorOnSurface),
                        MaterialColors.compositeARGBWithAlpha(quiet, Math.round(255 * CALM))}));
        setIconTint(getTextColors());
    }

    /** The least height of a bar that holds a stacked item in this font size. */
    static int stackedHeight(Context context) {
        android.content.res.Resources res = context.getResources();
        return Math.round((PILL_HEIGHT_DP + UNDER_PILL_DP + 2 * STACKED_ROOM_DP) * res.getDisplayMetrics().density)
                + res.getDimensionPixelSize(R.dimen.nj_type_tab_line);
    }

    boolean stacked() {
        return stacked;
    }

    /** Hides the destination's word on a sideways phone in Showcase while preserving its TalkBack name. */
    void setIconOnly(boolean only) {
        if (stacked || iconOnly == only) return;
        iconOnly = only;
        if (only) {
            if (fullLabel == null) fullLabel = getText();
            if (savedIconPadding < 0) savedIconPadding = getIconPadding();
            if (savedPadStart < 0) {
                savedPadStart = getPaddingStart();
                savedPadEnd = getPaddingEnd();
            }
            setText("");
            setContentDescription(fullLabel);
            setIconPadding(0);
            int pad = Math.round(10 * getResources().getDisplayMetrics().density);
            setPaddingRelative(pad, getPaddingTop(), pad, getPaddingBottom());
        } else {
            if (fullLabel != null) setText(fullLabel);
            setContentDescription(null);
            if (savedIconPadding >= 0) setIconPadding(savedIconPadding);
            if (savedPadStart >= 0) setPaddingRelative(savedPadStart, getPaddingTop(), savedPadEnd, getPaddingBottom());
        }
    }

    /** Where the icon's middle lies from the item's top, once laid out: the same for every word, also one that is set smaller. */
    float iconMiddle() {
        float density = getResources().getDisplayMetrics().density;
        float word = getResources().getDimension(R.dimen.nj_type_tab_line);
        float block = getIconSize() + getIconPadding() + word;
        float top = getPaddingTop() + (getHeight() - getPaddingTop() - getPaddingBottom() - block) / 2f;
        return Math.max(PILL_HEIGHT_DP / 2f * density, top + getIconSize() / 2f);
    }

    /**
     * The button places its icon by the letters of the word: "Settings" with its g had it higher than "Games", and large type set it
     * at the foot of the pill.
     */
    @Override
    protected void onLayout(boolean changed, int left, int top, int right, int bottom) {
        super.onLayout(changed, left, top, right, bottom);
        android.graphics.drawable.Drawable icon = stacked ? getIcon() : null;
        if (icon == null) return;
        android.graphics.Rect at = icon.getBounds();
        int from = Math.round(iconMiddle() - at.height() / 2f) - getPaddingTop();
        if (at.top != from) icon.setBounds(at.left, from, at.right, from + at.height());
    }

    @Override
    protected void onMeasure(int widthSpec, int heightSpec) {
        if (stacked && MeasureSpec.getMode(widthSpec) == MeasureSpec.EXACTLY) {
            TextPaint paint = new TextPaint(getPaint());
            paint.setTextSize(wordSize);
            float wide = paint.measureText(getText().toString());
            float room = MeasureSpec.getSize(widthSpec) - 4 * getResources().getDisplayMetrics().density;
            float size = wide <= room || room <= 0 ? wordSize : wordSize * room / wide;
            if (Math.abs(size - getTextSize()) > .5f) setTextSize(TypedValue.COMPLEX_UNIT_PX, size);
        }
        super.onMeasure(widthSpec, heightSpec);
    }
}

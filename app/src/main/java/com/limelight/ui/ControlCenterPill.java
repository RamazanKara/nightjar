/**
 * What the stream says of itself over the first page's row ({@link ControlCenterLine}): a mark, a word, the frame rate, the delay, the
 * codec and the battery in one line that opens the overlay and its diagnostics, and beside it the one thing that helps while something
 * is wrong. What the PC reports, what the stream had to say when it started and a split screen's side switch stand over that line.
 * It holds no clock: it changes only when the menu is opened or told of a change.
 */
package com.limelight.ui;

import android.content.Context;
import android.content.res.Resources;
import android.graphics.Canvas;
import android.graphics.ColorFilter;
import android.graphics.Paint;
import android.graphics.Path;
import android.graphics.PixelFormat;
import android.graphics.drawable.Drawable;
import android.text.Layout;
import android.text.SpannableStringBuilder;
import android.text.TextUtils;
import android.text.style.AbsoluteSizeSpan;
import android.text.style.ForegroundColorSpan;
import android.text.style.TextAppearanceSpan;
import android.util.TypedValue;
import android.view.Gravity;
import android.view.LayoutInflater;
import android.view.View;
import android.view.ViewGroup;
import android.widget.LinearLayout;

import androidx.core.content.ContextCompat;

import com.google.android.material.button.MaterialButton;
import com.limelight.R;

import java.util.List;

final class ControlCenterPill extends ViewGroup {
    /** How the stream is doing. */
    enum Health { NONE, STARTING, GOOD, FAIR, STRUGGLING }

    /** The widest a line about the stream gets before it takes a second one. */
    private static final int NOTES_DP = 480;
    /** Between the word and the figures. */
    private static final String AFTER = "  ";

    /** The line of facts; a press opens the overlay's page. */
    final MaterialButton facts;
    /** The lines over it: what is wrong, a notice, the sides of a split screen. */
    final LinearLayout notes;
    private final boolean television;
    private final int least, gap, pad;
    private final Mark mark;
    private MaterialButton fix;
    private boolean brief, under;
    // Beside and under the help, where the line's own edge is there and not a panel's.
    private int inset;
    private CharSequence state = "";
    private List<String> details = List.of();
    // How wide the word, what stands after it and the first so many figures are. Taken once as they change: a layout only compares them.
    private float word, after;
    private float[] figures = {0f};
    // What stands in the line now: how many figures, and whether the word before them. -1 for what was said before.
    private int count = -1;
    private boolean worded, writing;

    ControlCenterPill(Context context) {
        super(context);
        Resources res = context.getResources();
        float dp = res.getDisplayMetrics().density;
        television = ControlCenterCards.television(context);
        least = res.getDimensionPixelSize(R.dimen.control_center_pill_height);
        gap = res.getDimensionPixelSize(R.dimen.control_center_gap);
        pad = Math.round(14 * dp);
        setClipChildren(false);
        setClipToPadding(false);
        notes = new LinearLayout(context);
        notes.setOrientation(LinearLayout.VERTICAL);
        notes.setClipChildren(false);
        notes.setClipToPadding(false);
        notes.setPadding(gap, gap, gap, 0);
        addView(notes);
        mark = new Mark(context);
        facts = new MaterialButton(context, null, androidx.appcompat.R.attr.borderlessButtonStyle) {
            @Override
            public void requestLayout() {
                // Written while the line is measured, it is measured itself right after: no second pass over the whole window for that.
                if (writing) forceLayout();
                else super.requestLayout();
            }
        };
        facts.setAllCaps(false);
        facts.setTextAppearance(context, R.style.TextAppearance_Nightjar_Supporting);
        facts.setTextSize(TypedValue.COMPLEX_UNIT_PX, res.getDimension(R.dimen.control_center_pill_facts));
        facts.setTextColor(ContextCompat.getColor(context, R.color.nj_surface_control_center_label_secondary));
        facts.setFontFeatureSettings("tnum");
        facts.setGravity(Gravity.START | Gravity.CENTER_VERTICAL);
        facts.setTextAlignment(View.TEXT_ALIGNMENT_VIEW_START);
        facts.setEllipsize(TextUtils.TruncateAt.END);
        facts.setMaxLines(television ? 2 : 1);
        facts.setInsetTop(0);
        facts.setInsetBottom(0);
        facts.setMinWidth(0);
        facts.setMinimumWidth(0);
        facts.setMinHeight(least);
        facts.setMinimumHeight(least);
        facts.setPadding(pad, 0, pad, 0);
        facts.setCompoundDrawablePadding(Math.round(10 * dp));
        facts.setBackground(new ControlCenterCards.Tint(context, ControlCenterCards.Tint.Kind.TILE,
                res.getDimension(R.dimen.control_center_pill_radius)));
        facts.setStateListAnimator(null);
        facts.setId(View.generateViewId());
        addView(facts);
    }

    /** What the line says, the most telling first; {@code said} is all of it for a screen reader. */
    void show(Health health, CharSequence state, List<String> details, CharSequence said) {
        if (this.state.toString().contentEquals(state) && this.details.equals(details) && mark.health == health
                && TextUtils.equals(said, facts.getContentDescription())) return;
        this.state = state;
        this.details = List.copyOf(details);
        count = -1;
        word = Layout.getDesiredWidth(line(0, true), facts.getPaint());
        after = Layout.getDesiredWidth(AFTER, facts.getPaint());
        figures = new float[details.size() + 1];
        for (int i = 1; i < figures.length; i++) figures[i] = Layout.getDesiredWidth(line(i, false), facts.getPaint());
        mark.show(health);
        facts.setCompoundDrawablesRelative(health == Health.NONE ? null : mark, null, null, null);
        facts.setContentDescription(said);
        requestLayout();
        invalidate();
    }

    /** Where there is little room the figures stand without the word before them; {@code inset} is what the help keeps to the edge. */
    void setForm(boolean brief, int inset) {
        if (this.brief == brief && this.inset == inset) return;
        this.brief = brief;
        this.inset = inset;
        requestLayout();
    }

    /** What helps while something is wrong, or null for nothing. */
    MaterialButton setFix(CharSequence label) {
        if (label == null) {
            if (fix != null) removeView(fix);
            fix = null;
            return null;
        }
        if (fix == null) {
            fix = (MaterialButton) LayoutInflater.from(getContext()).inflate(R.layout.control_center_action, this, false);
            fix.setPaddingRelative(pad, 0, pad, 0);
            int high = television ? least : getResources().getDimensionPixelSize(R.dimen.nj_size_touch_min);
            fix.setMinHeight(high);
            fix.setMinimumHeight(high);
            addView(fix);
        }
        fix.setText(label);
        return fix;
    }

    MaterialButton fix() {
        return fix;
    }

    private CharSequence line(int count, boolean word) {
        SpannableStringBuilder text = new SpannableStringBuilder();
        if (word && state.length() > 0) {
            text.append(state);
            text.setSpan(new TextAppearanceSpan(getContext(), R.style.TextAppearance_Nightjar_Name), 0, text.length(), 0);
            text.setSpan(new AbsoluteSizeSpan(Math.round(getResources().getDimension(R.dimen.control_center_pill_state))), 0, text.length(), 0);
            text.setSpan(new ForegroundColorSpan(ContextCompat.getColor(getContext(), R.color.nj_surface_control_center_label)), 0, text.length(), 0);
            if (count > 0) text.append(television ? "\n" : AFTER);
        }
        for (int i = 0; i < count; i++) {
            if (i > 0) text.append(" · ");
            text.append(details.get(i));
        }
        return text;
    }

    // As wide as line() of the same.
    private int wide(int count, boolean worded) {
        int beside = facts.getPaddingLeft() + facts.getPaddingRight() + (mark.health == Health.NONE ? 0 : mark.size + facts.getCompoundDrawablePadding());
        float text = !worded || state.length() == 0 ? figures[count] : count == 0 ? word : television ? Math.max(word, figures[count]) : word + after + figures[count];
        return (int) Math.ceil(text) + beside + 1;
    }

    /** Writes the most of the line that fits: the word goes before the figures do, and the battery and the codec before the delay. */
    private void write(int room) {
        boolean wordless = brief && !details.isEmpty();
        int most = details.size();
        while (most > 0 && (wordless || wide(most, true) > room) && wide(most, false) > room) most--;
        // The last one stays, cut, rather than nothing.
        if (most == 0 && wordless) most = 1;
        boolean before = most == 0 || (!wordless && wide(most, true) <= room);
        if (count == most && worded == before) return;
        count = most;
        worded = before;
        writing = true;
        facts.setText(line(most, before));
        writing = false;
    }

    private static void measure(View view, int width, int height) {
        view.measure(MeasureSpec.makeMeasureSpec(Math.max(0, width), MeasureSpec.EXACTLY), height > 0
                ? MeasureSpec.makeMeasureSpec(height, MeasureSpec.EXACTLY) : MeasureSpec.makeMeasureSpec(0, MeasureSpec.UNSPECIFIED));
    }

    /** Whether it says only how a stream without trouble does. */
    boolean quiet() {
        return fix == null && !noted();
    }

    private boolean noted() {
        for (int i = 0; i < notes.getChildCount(); i++) if (notes.getChildAt(i).getVisibility() != GONE) return true;
        return false;
    }

    /** As wide as what it says, up to the width there is; told a width it takes that. */
    @Override
    protected void onMeasure(int widthSpec, int heightSpec) {
        int most = MeasureSpec.getMode(widthSpec) == MeasureSpec.UNSPECIFIED ? Integer.MAX_VALUE / 2 : MeasureSpec.getSize(widthSpec);
        boolean exact = MeasureSpec.getMode(widthSpec) == MeasureSpec.EXACTLY;
        int fixed = 0, edge = fix == null ? 0 : inset;
        if (fix != null) {
            fix.measure(MeasureSpec.makeMeasureSpec(most, MeasureSpec.AT_MOST), MeasureSpec.makeMeasureSpec(0, MeasureSpec.UNSPECIFIED));
            fixed = fix.getMeasuredWidth() + edge;
        }
        // The help stands beside the figures while the first two of them fit with it, else under them.
        under = fix != null && wide(Math.min(2, details.size()), details.isEmpty()) + fixed > most;
        write(under ? most : most - fixed);
        int line = Math.min(wide(count, worded) + (under ? 0 : fixed), most);
        boolean noted = noted();
        int width = under ? Math.max(line, Math.min(fixed, most)) : line;
        if (noted) {
            int widest = Math.min(most, Math.round(NOTES_DP * getResources().getDisplayMetrics().density));
            notes.measure(MeasureSpec.makeMeasureSpec(widest, MeasureSpec.AT_MOST), MeasureSpec.makeMeasureSpec(0, MeasureSpec.UNSPECIFIED));
            width = Math.max(width, notes.getMeasuredWidth());
        }
        if (exact) width = most;
        measure(notes, noted ? width : 0, 0);
        measure(facts, width - (under ? 0 : fixed), 0);
        int high = Math.max(least, facts.getMeasuredHeight());
        measure(facts, width - (under ? 0 : fixed), high);
        if (fix != null) {
            measure(fix, under ? width - 2 * edge : fixed - edge, 0);
            if (!under && fix.getMeasuredHeight() != high) {
                high = Math.max(high, fix.getMeasuredHeight());
                measure(fix, fixed - edge, high);
                measure(facts, width - fixed, high);
            }
        }
        setMeasuredDimension(width, (noted ? notes.getMeasuredHeight() : 0) + high + (under ? fix.getMeasuredHeight() : 0) + edge);
    }

    @Override
    protected void onLayout(boolean changed, int l, int t, int r, int b) {
        int width = r - l, y = noted() ? notes.getMeasuredHeight() : 0;
        boolean rtl = getLayoutDirection() == LAYOUT_DIRECTION_RTL;
        notes.layout(0, 0, notes.getMeasuredWidth(), y);
        int wide = facts.getMeasuredWidth(), high = facts.getMeasuredHeight();
        facts.layout(rtl ? width - wide : 0, y, rtl ? width : wide, y + high);
        if (fix == null) return;
        int top = under ? y + high : y;
        int left = under || rtl ? inset : width - inset - fix.getMeasuredWidth();
        fix.layout(left, top, left + fix.getMeasuredWidth(), top + fix.getMeasuredHeight());
    }

    /** A round mark while the stream runs well, a triangle while it does so fairly and a standing square while it struggles, so its colour never says it alone. */
    private static final class Mark extends Drawable {
        final int size;
        private final Paint paint = new Paint(Paint.ANTI_ALIAS_FLAG);
        private final Path shape = new Path();
        private final int good, warn, quiet;
        private Health health = Health.NONE;

        Mark(Context context) {
            boolean contrast = AppTheme.isHighContrast(context);
            size = Math.round((ControlCenterCards.television(context) ? 14 : 10) * context.getResources().getDisplayMetrics().density);
            good = ContextCompat.getColor(context, contrast ? R.color.nj_hc_color_ok : R.color.nj_color_ok);
            warn = ContextCompat.getColor(context, contrast ? R.color.nj_hc_color_warn : R.color.nj_color_warn);
            quiet = ContextCompat.getColor(context, R.color.nj_surface_control_center_label_secondary);
            setBounds(0, 0, size, size);
        }

        void show(Health health) {
            this.health = health;
            invalidateSelf();
        }

        @Override
        public int getIntrinsicWidth() {
            return size;
        }

        @Override
        public int getIntrinsicHeight() {
            return size;
        }

        @Override
        public void draw(Canvas canvas) {
            if (health == Health.NONE) return;
            paint.setColor(health == Health.GOOD ? good : health == Health.FAIR || health == Health.STRUGGLING ? warn : quiet);
            float x = getBounds().exactCenterX(), y = getBounds().exactCenterY(), half = size / 2f;
            if (health != Health.FAIR && health != Health.STRUGGLING) {
                canvas.drawCircle(x, y, half, paint);
                return;
            }
            shape.rewind();
            shape.moveTo(x, y - half);
            if (health == Health.FAIR) {
                shape.lineTo(x + half, y + half);
                shape.lineTo(x - half, y + half);
            } else {
                shape.lineTo(x + half, y);
                shape.lineTo(x, y + half);
                shape.lineTo(x - half, y);
            }
            shape.close();
            canvas.drawPath(shape, paint);
        }

        @Override
        public void setAlpha(int alpha) {
            paint.setAlpha(alpha);
        }

        @Override
        public void setColorFilter(ColorFilter filter) {
            // Nothing: its colours are its own.
        }

        @Override
        public int getOpacity() {
            return PixelFormat.TRANSLUCENT;
        }
    }
}

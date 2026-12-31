package com.limelight.ui;

import android.content.Context;
import android.content.res.Configuration;
import android.os.SystemClock;
import android.text.StaticLayout;
import android.text.TextPaint;
import android.view.LayoutInflater;
import android.view.ViewGroup;
import android.widget.LinearLayout;
import android.widget.TextView;

import com.google.android.material.color.MaterialColors;
import com.google.android.material.progressindicator.CircularProgressIndicatorSpec;
import com.google.android.material.progressindicator.IndeterminateDrawable;
import com.limelight.R;
import com.limelight.binding.usb.UsbTable;

import java.util.function.Consumer;

/**
 * What the question about a USB device says and its two answers, as a sheet ({@link UsbQuestionSheet}) and over a stream
 * ({@link UsbQuestionPanel}). State line, text and buttons keep their places while it changes. It takes no press for
 * {@link UsbTable#CARD_STILL_MS} after it came up or its window changed its shape: the hand was on something else.
 */
public final class UsbQuestionCard {
    /** As wide as desktop Nightjar's card. Over a stream it so leaves the sticks and buttons at both sides alone. */
    static final int WIDTH_DP = 420;

    /** What it says now. {@code FAILED} brings its own words. */
    public enum Stage {
        ASK(R.string.usb_ask_state, R.string.usb_ask_text, R.string.usb_use, false),
        WORKING(R.string.usb_working_state, R.string.usb_working_text, R.string.usb_use, true),
        SET_UP(R.string.usb_set_up_state, R.string.usb_set_up_text, R.string.usb_setup_action, false),
        SETTING_UP(R.string.usb_setup_started, R.string.usb_set_up_text, R.string.usb_setup_action, true),
        RESTART(R.string.usb_setup_restart_title, R.string.usb_setup_restart, R.string.usb_try_again, false),
        ADMINISTRATOR(R.string.usb_set_up_state, R.string.usb_state_needs_administrator, R.string.usb_try_again, false),
        FAILED(R.string.usb_failed_state, 0, R.string.usb_try_again, false);

        final int state, text, yes;
        final boolean working;

        Stage(int state, int text, int yes, boolean working) {
            this.state = state;
            this.text = text;
            this.yes = yes;
            this.working = working;
        }
    }

    private final Context context;
    private final String pc;
    /** What it says instead of "from then on" where a yes is for the next stream alone; null elsewhere. */
    private final String once;
    private final Consumer<Boolean> answer;
    /** The state line and the text. */
    final LinearLayout words;
    final TextView state;
    final Text text;
    final Pair buttons;
    private Stage stage;
    private String why = "";
    private long takesFrom;

    UsbQuestionCard(Context context, String pc, String once, int foot, Consumer<Boolean> answer) {
        this.context = context;
        this.pc = pc;
        this.once = once;
        this.answer = answer;
        words = new LinearLayout(context);
        words.setOrientation(LinearLayout.VERTICAL);
        state = new TextView(context);
        state.setTextAppearance(R.style.TextAppearance_Nightjar_RowName);
        state.setTextColor(MaterialColors.getColor(context, com.google.android.material.R.attr.colorOnSurface, 0));
        words.addView(state);
        text = new Text();
        LinearLayout.LayoutParams under = new LinearLayout.LayoutParams(ViewGroup.LayoutParams.MATCH_PARENT, ViewGroup.LayoutParams.WRAP_CONTENT);
        under.topMargin = context.getResources().getDimensionPixelSize(R.dimen.space_xs);
        words.addView(text, under);
        buttons = new Pair(foot);
        still();
    }

    /** {@code why} is what went wrong, for {@link Stage#FAILED} alone. */
    void show(Stage stage, String why) {
        this.stage = stage;
        this.why = why == null ? "" : why;
        state.setText(context.getString(stage.state, pc));
        text.setText(words(stage));
        buttons.show(stage);
    }

    Stage stage() {
        return stage;
    }

    /** It came up, or stands in a window of another shape now. */
    void still() {
        takesFrom = SystemClock.uptimeMillis() + UsbTable.CARD_STILL_MS;
    }

    boolean takes() {
        return SystemClock.uptimeMillis() >= takesFrom;
    }

    void press(boolean yes) {
        if (!takes() || yes && stage.working) return;
        answer.accept(yes);
    }

    private String words(Stage stage) {
        if (stage == Stage.ASK && once != null) return once;
        return stage.text == 0 ? why : context.getString(stage.text, pc);
    }

    /** As high as the longest of what this card may come to say, so the buttons stay in place. */
    final class Text extends androidx.appcompat.widget.AppCompatTextView {
        Text() {
            super(context);
            setTextAppearance(R.style.TextAppearance_Nightjar_Body);
            setTextColor(MaterialColors.getColor(context, com.google.android.material.R.attr.colorOnSurfaceVariant, 0));
        }

        @Override
        protected void onMeasure(int widthSpec, int heightSpec) {
            super.onMeasure(widthSpec, heightSpec);
            int longest = getMeasuredHeight();
            TextPaint paint = getPaint();
            for (Stage stage : Stage.values()) {
                String words = words(stage);
                longest = Math.max(longest, StaticLayout.Builder.obtain(words, 0, words.length(), paint, Math.max(1, getMeasuredWidth()))
                        .setLineSpacing(getLineSpacingExtra(), getLineSpacingMultiplier()).setIncludePad(getIncludeFontPadding()).build().getHeight());
            }
            setMeasuredDimension(getMeasuredWidth(), longest);
        }
    }

    /** The two answers, equally wide: the main one at the end, or on top where they do not fit side by side in any of the stages. */
    final class Pair extends ViewGroup {
        final GlassButton no, yes;
        private final int gap, foot;
        private boolean stacked;

        /** {@code foot}: what stays free under the buttons, the system's bar included. */
        Pair(int foot) {
            super(context);
            this.foot = foot;
            gap = getResources().getDimensionPixelSize(R.dimen.space_m);
            setClipChildren(false);
            setClipToPadding(false);
            no = (GlassButton) LayoutInflater.from(context).inflate(R.layout.settings_button, this, false);
            yes = (GlassButton) LayoutInflater.from(context).inflate(R.layout.settings_button_main, this, false);
            for (GlassButton button : new GlassButton[] {no, yes}) {
                button.setMaxLines(1);
                // A single line wider than its words is centred by scrolling the button, which takes the focus ring along.
                button.setHorizontallyScrolling(false);
            }
            no.setText(R.string.usb_keep_here);
            no.setOnClickListener(view -> press(false));
            yes.setOnClickListener(view -> press(true));
            addView(no);
            addView(yes);
        }

        boolean stacked() {
            return stacked;
        }

        void show(Stage stage) {
            yes.setText(stage.yes);
            yes.setEnabled(!stage.working);
            if (!stage.working) {
                yes.setIcon(null);
                return;
            }
            CircularProgressIndicatorSpec ring = new CircularProgressIndicatorSpec(getContext(), null, 0,
                    com.google.android.material.R.style.Widget_Material3_CircularProgressIndicator_ExtraSmall);
            ring.indicatorColors = new int[] {yes.getCurrentTextColor()};
            yes.setIcon(IndeterminateDrawable.createCircularDrawable(getContext(), ring));
        }

        @Override
        protected void onMeasure(int widthSpec, int heightSpec) {
            int width = MeasureSpec.getSize(widthSpec), inner = width - getPaddingLeft() - getPaddingRight();
            float words = no.getPaint().measureText(getContext().getString(R.string.usb_keep_here));
            for (Stage stage : Stage.values()) words = Math.max(words, yes.getPaint().measureText(getContext().getString(stage.yes)));
            int half = (inner - gap) / 2, touch = getResources().getDimensionPixelSize(R.dimen.touch_target);
            stacked = Math.ceil(words) + yes.getPaddingStart() + yes.getPaddingEnd() > half;
            int each = MeasureSpec.makeMeasureSpec(stacked ? inner : half, MeasureSpec.EXACTLY), high = MeasureSpec.makeMeasureSpec(touch, MeasureSpec.EXACTLY);
            no.measure(each, high);
            yes.measure(each, high);
            setMeasuredDimension(width, getPaddingTop() + (stacked ? 2 * touch + gap : touch) + Math.max(getPaddingBottom(), foot - bar()));
        }

        /** Material keeps the system's bar free under a sheet; the rest of the distance to a cable is this one's. */
        private int bar() {
            var insets = androidx.core.view.ViewCompat.getRootWindowInsets(this);
            return insets == null ? 0 : insets.getInsets(androidx.core.view.WindowInsetsCompat.Type.systemBars()).bottom;
        }

        @Override
        protected void onLayout(boolean changed, int l, int t, int r, int b) {
            int left = getPaddingLeft(), top = getPaddingTop();
            if (stacked) {
                yes.layout(left, top, left + yes.getMeasuredWidth(), top + yes.getMeasuredHeight());
                int below = top + yes.getMeasuredHeight() + gap;
                no.layout(left, below, left + no.getMeasuredWidth(), below + no.getMeasuredHeight());
                return;
            }
            boolean rtl = getLayoutDirection() == LAYOUT_DIRECTION_RTL;
            int right = r - l - getPaddingRight() - yes.getMeasuredWidth();
            (rtl ? yes : no).layout(left, top, left + yes.getMeasuredWidth(), top + yes.getMeasuredHeight());
            (rtl ? no : yes).layout(right, top, right + yes.getMeasuredWidth(), top + yes.getMeasuredHeight());
        }

        @Override
        protected void onConfigurationChanged(Configuration changed) {
            super.onConfigurationChanged(changed);
            still();
        }
    }
}

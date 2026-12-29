/**
 * The head of what More opens in the Control Center ({@link ControlCenterDock}): the module's name over one quiet line of the stream's
 * facts, the way back before it, the two triggers that step through the modules while a controller is there, and over the modules' grid
 * Return to stream behind it.
 */
package com.limelight.ui;

import android.content.Context;
import android.content.res.Resources;
import android.text.TextUtils;
import android.view.Gravity;
import android.view.View;
import android.widget.LinearLayout;
import android.widget.TextView;

import androidx.core.content.ContextCompat;
import androidx.core.view.ViewCompat;

import com.google.android.material.button.MaterialButton;
import com.limelight.R;

final class ControlCenterHeader {
    final LinearLayout view;
    final TextView heading, subtitle;
    final MaterialButton back;
    private final TextView hintBack, hintForward;
    private final int touch;
    private MaterialButton home;

    ControlCenterHeader(Context context, CharSequence title, Runnable onBack) {
        Resources res = context.getResources();
        float density = res.getDisplayMetrics().density;
        touch = res.getDimensionPixelSize(R.dimen.nj_size_touch_min);
        view = new LinearLayout(context);
        view.setGravity(Gravity.CENTER_VERTICAL);
        view.setClipChildren(false);
        view.setClipToPadding(false);
        int side = Math.round(4 * density);
        view.setPaddingRelative(side, 0, side, 0);

        back = (MaterialButton) android.view.LayoutInflater.from(context).inflate(R.layout.control_center_back, view, false);
        back.setOnClickListener(pressed -> onBack.run());
        back.setVisibility(View.GONE);
        LinearLayout.LayoutParams backParams = new LinearLayout.LayoutParams(touch, touch);
        backParams.setMarginStart(-side);
        backParams.setMarginEnd(Math.round(12 * density));
        view.addView(back, backParams);

        heading = new TextView(context);
        heading.setTextAppearance(context, R.style.TextAppearance_Nightjar_ScreenTitle);
        heading.setText(title);
        heading.setTextColor(ContextCompat.getColor(context, R.color.nj_surface_control_center_label));
        heading.setMaxLines(1);
        heading.setEllipsize(TextUtils.TruncateAt.END);
        ViewCompat.setAccessibilityHeading(heading, true);
        subtitle = new TextView(context);
        subtitle.setTextAppearance(context, R.style.TextAppearance_Nightjar_Supporting);
        subtitle.setTextColor(ContextCompat.getColor(context, R.color.nj_surface_control_center_label_secondary));
        subtitle.setFontFeatureSettings("tnum");
        // One line where it fits, else two, and three on the narrowest phone: a figure without its unit says nothing.
        subtitle.setMaxLines(3);
        subtitle.setTransformationMethod(new WholeFacts());
        subtitle.setEllipsize(TextUtils.TruncateAt.END);
        subtitle.setVisibility(View.GONE);
        // The trigger hints share the title row. Leave the line of facts the full width beside Back.
        LinearLayout titleRow = new LinearLayout(context);
        titleRow.setGravity(Gravity.CENTER_VERTICAL);
        titleRow.addView(heading, new LinearLayout.LayoutParams(0, LinearLayout.LayoutParams.WRAP_CONTENT, 1));
        LinearLayout words = new LinearLayout(context);
        words.setOrientation(LinearLayout.VERTICAL);
        words.addView(titleRow);
        words.addView(subtitle);
        view.addView(words, new LinearLayout.LayoutParams(0, LinearLayout.LayoutParams.WRAP_CONTENT, 1));

        String[] caps = ControlCenterCards.triggerCaps(0);
        hintBack = KeyCap.view(context, caps[0]);
        hintForward = KeyCap.view(context, caps[1]);
        for (TextView hint : new TextView[] {hintBack, hintForward}) {
            LinearLayout.LayoutParams params = new LinearLayout.LayoutParams(
                    LinearLayout.LayoutParams.WRAP_CONTENT, LinearLayout.LayoutParams.WRAP_CONTENT);
            params.setMarginStart(Math.round(8 * density));
            hint.setVisibility(View.GONE);
            titleRow.addView(hint, params);
        }
    }

    /** Draws the line of facts so that a second line starts with one of them, never in the middle of a short one. The text stays as it is. */
    private static final class WholeFacts implements android.text.method.TransformationMethod {
        private static final String BETWEEN = " · ";
        /** A longer one, such as a game's name, may need the break itself. */
        private static final int SHORT = 20;
        private static final char JOINED = '\u00a0';

        @Override
        public CharSequence getTransformation(CharSequence source, View view) {
            String text = source == null ? "" : source.toString();
            StringBuilder drawn = new StringBuilder(text);
            for (int from = 0; from < text.length(); ) {
                int found = text.indexOf(BETWEEN, from), to = found < 0 ? text.length() : found;
                for (int i = from; i < to && to - from <= SHORT; i++) if (text.charAt(i) == ' ') drawn.setCharAt(i, JOINED);
                // The dot ends a line and starts none.
                if (found >= 0) drawn.setCharAt(found, JOINED);
                from = found < 0 ? to : found + BETWEEN.length();
            }
            return drawn;
        }

        @Override
        public void onFocusChanged(View view, CharSequence text, boolean focused, int direction, android.graphics.Rect before) {
        }
    }

    /** A page a level down has the way back in front of its name. */
    void setOnPage(boolean onPage) {
        back.setVisibility(onPage ? View.VISIBLE : View.GONE);
    }

    /** Return to stream at the end of the title, where nothing under the page has it; null for none. */
    void setHome(MaterialButton button) {
        if (home != null) view.removeView(home);
        home = button;
        if (button == null) return;
        LinearLayout.LayoutParams params = new LinearLayout.LayoutParams(touch, touch);
        params.setMarginStart(Math.round(8 * view.getResources().getDisplayMetrics().density));
        view.addView(button, params);
    }

    /** The triggers' names while they step through more than one module; the one at an end of the way is faint. */
    void showTriggers(boolean shown, boolean canGoBack, boolean canGoForward) {
        hintBack.setVisibility(shown ? View.VISIBLE : View.GONE);
        hintForward.setVisibility(shown ? View.VISIBLE : View.GONE);
        hintBack.setAlpha(canGoBack ? 1f : .45f);
        hintForward.setAlpha(canGoForward ? 1f : .45f);
    }

    void setPadVendor(int vendor) {
        String[] caps = ControlCenterCards.triggerCaps(vendor);
        hintBack.setText(caps[0]);
        hintForward.setText(caps[1]);
    }

    /** The key of a trigger: the forward one or the one back. */
    TextView hint(boolean forward) {
        return forward ? hintForward : hintBack;
    }
}

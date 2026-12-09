/**
 * Focused 4-pill horizontal top tab bar ({@code Quick | Picture | Audio | Controls & PC}) for the
 * in-stream Control Center ({@link ControlCenterDock}), replacing the narrow vertical 8-icon rail
 * across Phone, Fold, Handheld, and 10-ft TV form factors. Switchable via tap, D-pad left/right,
 * horizontal swipe, {@code LB}/{@code RB}, and {@code LT}/{@code RT}.
 */
package com.limelight.ui;

import android.content.Context;
import android.content.res.ColorStateList;
import android.content.res.Resources;
import android.graphics.drawable.GradientDrawable;
import android.text.TextUtils;
import android.util.TypedValue;
import android.view.Gravity;
import android.view.KeyEvent;
import android.view.View;
import android.widget.FrameLayout;
import android.widget.HorizontalScrollView;
import android.widget.LinearLayout;
import android.widget.TextView;

import androidx.core.content.ContextCompat;

import com.google.android.material.button.MaterialButton;
import com.limelight.R;

import java.util.ArrayList;
import java.util.LinkedHashMap;
import java.util.List;
import java.util.Map;
import java.util.function.Consumer;

final class ControlCenterTabs {
    private final Context context;
    private final boolean television;
    private final LinearLayout container;
    private final HorizontalScrollView scroller;
    private final LinearLayout list;
    private final TextView hintBack, hintForward;
    private final Map<String, MaterialButton> entries = new LinkedHashMap<>();
    private List<String> tabs = new ArrayList<>();
    private String selected;
    private boolean capsShown;
    private int padVendor;
    private Consumer<String> onSelect;
    private Runnable onEnterPage;

    ControlCenterTabs(Context context, int spacing, int edge, int padVendor) {
        this.context = context;
        this.television = ControlCenterCards.television(context);
        this.padVendor = padVendor;
        Resources res = context.getResources();
        float density = res.getDisplayMetrics().density;
        boolean highContrast = AppTheme.isHighContrast(context);

        container = new LinearLayout(context);
        container.setOrientation(LinearLayout.HORIZONTAL);
        container.setGravity(Gravity.CENTER_VERTICAL);
        LinearLayout.LayoutParams outer = new LinearLayout.LayoutParams(
                LinearLayout.LayoutParams.MATCH_PARENT, LinearLayout.LayoutParams.WRAP_CONTENT);
        outer.setMargins(edge, 0, edge, spacing);
        container.setLayoutParams(outer);
        int pad = Math.round(4 * density);
        container.setPadding(pad, pad, pad, pad);

        GradientDrawable track = new GradientDrawable();
        track.setCornerRadius(res.getDimension(R.dimen.nj_radius_control));
        if (highContrast) {
            track.setColor(0xFF000000);
            track.setStroke(Math.round(2 * density), ContextCompat.getColor(context, R.color.nj_hc_color_rim));
        } else {
            track.setColor(ContextCompat.getColor(context, R.color.nj_surface_control_center_rail_fill));
            track.setStroke(Math.max(1, Math.round(density)), ContextCompat.getColor(context, R.color.nj_glass_chrome_live_rim_top));
        }
        container.setBackground(track);
        if (television) {
            container.setClipChildren(false);
            container.setClipToPadding(false);
        }

        String[] caps = ControlCenterCards.triggerCaps(padVendor);
        hintBack = ControlCenterCards.triggerHint(context, caps[0]);
        hintForward = ControlCenterCards.triggerHint(context, caps[1]);

        scroller = new HorizontalScrollView(context);
        scroller.setFillViewport(true);
        scroller.setHorizontalScrollBarEnabled(false);
        scroller.setVerticalScrollBarEnabled(false);
        scroller.setOverScrollMode(View.OVER_SCROLL_NEVER);
        scroller.setHorizontalFadingEdgeEnabled(true);
        scroller.setFadingEdgeLength(spacing * 2);
        if (television) {
            scroller.setClipChildren(false);
            scroller.setClipToPadding(false);
        }

        list = new LinearLayout(context);
        list.setOrientation(LinearLayout.HORIZONTAL);
        list.setGravity(Gravity.CENTER_VERTICAL);
        if (television) {
            list.setClipChildren(false);
            list.setClipToPadding(false);
        }
        scroller.addView(list, new FrameLayout.LayoutParams(
                FrameLayout.LayoutParams.WRAP_CONTENT, FrameLayout.LayoutParams.WRAP_CONTENT));

        LinearLayout.LayoutParams hintParams = new LinearLayout.LayoutParams(
                LinearLayout.LayoutParams.WRAP_CONTENT, LinearLayout.LayoutParams.WRAP_CONTENT);
        hintParams.setMargins(pad, 0, pad, 0);
        container.addView(hintBack, hintParams);
        container.addView(scroller, new LinearLayout.LayoutParams(0, LinearLayout.LayoutParams.WRAP_CONTENT, 1));
        container.addView(hintForward, new LinearLayout.LayoutParams(hintParams));
    }

    View view() {
        return container;
    }

    /** Tightens outer track padding/margin on low-height handheld windows while preserving 48dp pill touch targets. */
    void setCompactChrome(boolean low, int edge, int spacing) {
        float density = context.getResources().getDisplayMetrics().density;
        int pad = Math.round((low ? 2 : 4) * density);
        container.setPadding(pad, pad, pad, pad);
        LinearLayout.LayoutParams outer = (LinearLayout.LayoutParams) container.getLayoutParams();
        outer.setMargins(edge, 0, edge, low ? Math.round(4 * density) : spacing);
        container.setLayoutParams(outer);
    }

    void setCallbacks(Consumer<String> onSelect, Runnable onEnterPage) {
        this.onSelect = onSelect;
        this.onEnterPage = onEnterPage;
    }

    void setTabs(List<String> shown, String selected) {
        this.selected = selected;
        if (!shown.equals(tabs)) {
            tabs = new ArrayList<>(shown);
            rebuild();
        } else {
            mark();
        }
    }

    void setCapsShown(boolean shown) {
        capsShown = shown;
        mark();
    }

    void setPadVendor(int vendor) {
        if (vendor == padVendor) return;
        padVendor = vendor;
        String[] caps = ControlCenterCards.triggerCaps(vendor);
        hintBack.setText(caps[0]);
        hintForward.setText(caps[1]);
    }

    MaterialButton entry(String tab) {
        return entries.get(tab);
    }

    TextView hint(boolean forward) {
        return forward ? hintForward : hintBack;
    }

    boolean isFocused(View currentFocus) {
        return currentFocus != null && currentFocus.getParent() == list;
    }

    void focusSelected(View panel) {
        MaterialButton entry = entries.get(selected);
        if (entry != null && !panel.isInTouchMode()) entry.requestFocus();
    }

    private void rebuild() {
        boolean had = isFocused(container.findFocus());
        list.removeAllViews();
        entries.clear();
        Resources res = context.getResources();
        float density = res.getDisplayMetrics().density;
        int gap = Math.round(4 * density);
        int touch = res.getDimensionPixelSize(R.dimen.nj_size_touch_min);
        float pillRadius = res.getDimension(R.dimen.nj_radius_tile);
        boolean highContrast = AppTheme.isHighContrast(context);
        int activeInk = ContextCompat.getColor(context, highContrast ? R.color.nj_hc_color_moon : R.color.nj_color_on_selected);
        int restInk = ContextCompat.getColor(context, R.color.nj_surface_control_center_label_secondary);
        ColorStateList colors = new ColorStateList(
                new int[][] {new int[] {android.R.attr.state_selected}, new int[] {}},
                new int[] {activeInk, restInk});

        for (int i = 0; i < tabs.size(); i++) {
            String tab = tabs.get(i);
            int name = ControlCenterCards.label(tab);
            CharSequence text = name == 0 ? tab : context.getString(name);
            MaterialButton pill = new MaterialButton(context, null, androidx.appcompat.R.attr.borderlessButtonStyle);
            pill.setText(text);
            pill.setAllCaps(false);
            pill.setTextAppearance(context, television ? R.style.TextAppearance_Nightjar_Label : R.style.TextAppearance_Nightjar_Tile);
            pill.setTextSize(TypedValue.COMPLEX_UNIT_SP, television ? 14f : 12.5f);
            pill.setTextColor(colors);
            pill.setSingleLine(true);
            pill.setMaxLines(1);
            pill.setEllipsize(TextUtils.TruncateAt.END);
            pill.setGravity(Gravity.CENTER);
            pill.setMinHeight(touch);
            pill.setMinimumHeight(touch);
            pill.setMinWidth(0);
            pill.setMinimumWidth(0);
            pill.setInsetTop(0);
            pill.setInsetBottom(0);
            int sidePad = Math.round(8 * density);
            pill.setPaddingRelative(sidePad, 0, sidePad, 0);
            pill.setBackground(new ControlCenterCards.Tint(context, ControlCenterCards.Tint.Kind.RAIL, pillRadius));
            pill.setContentDescription(text);
            pill.setTag(tab);
            pill.setOnClickListener(v -> {
                if (tab.equals(selected)) {
                    if (!container.isInTouchMode() && onEnterPage != null) onEnterPage.run();
                } else if (onSelect != null) {
                    onSelect.accept(tab);
                }
            });
            // WRAP_CONTENT + weight gives every tab its full natural label width first (zero German/TV clipping)
            // and distributes leftover track width evenly across the 4 pills.
            LinearLayout.LayoutParams lp = new LinearLayout.LayoutParams(
                    LinearLayout.LayoutParams.WRAP_CONTENT, LinearLayout.LayoutParams.WRAP_CONTENT, 1f);
            if (i > 0) lp.setMarginStart(gap);
            list.addView(pill, lp);
            entries.put(tab, pill);
        }
        mark();
        if (had) focusSelected(container);
    }

    private void mark() {
        int at = tabs.indexOf(selected);
        for (Map.Entry<String, MaterialButton> item : entries.entrySet()) {
            boolean on = item.getKey().equals(selected);
            item.getValue().setSelected(on);
            // Single D-pad stop on the tab bar: Up from the page always lands on the active tab pill.
            item.getValue().setFocusable(on);
        }
        boolean hints = capsShown && tabs.size() > 1;
        hintBack.setVisibility(hints ? View.VISIBLE : View.GONE);
        hintForward.setVisibility(hints ? View.VISIBLE : View.GONE);
        hintBack.setAlpha(at <= 0 ? 0.35f : 1f);
        hintForward.setAlpha(at >= tabs.size() - 1 ? 0.35f : 1f);
        MaterialButton active = entries.get(selected);
        if (active != null) scroller.post(() -> reveal(active));
    }

    private void reveal(View entry) {
        if (entry.getParent() != list) return;
        int target = Math.max(0, entry.getLeft() - (scroller.getWidth() - entry.getWidth()) / 2);
        scroller.scrollTo(target, 0);
    }

    /** Handles D-pad left/right along the horizontal tab bar and down/OK into the page. */
    boolean onKey(View panel, int key, boolean down, boolean first, Consumer<Boolean> onStep) {
        boolean rtl = panel.getLayoutDirection() == View.LAYOUT_DIRECTION_RTL;
        int back = rtl ? KeyEvent.KEYCODE_DPAD_RIGHT : KeyEvent.KEYCODE_DPAD_LEFT;
        int forward = rtl ? KeyEvent.KEYCODE_DPAD_LEFT : KeyEvent.KEYCODE_DPAD_RIGHT;
        if (key == back || key == forward) {
            if (down && onStep != null) onStep.accept(key == forward);
            return true;
        }
        if (key == KeyEvent.KEYCODE_DPAD_DOWN || key == KeyEvent.KEYCODE_DPAD_CENTER
                || key == KeyEvent.KEYCODE_ENTER || key == KeyEvent.KEYCODE_NUMPAD_ENTER
                || key == KeyEvent.KEYCODE_BUTTON_A) {
            if (first && onEnterPage != null) {
                Haptics.feedback(panel, Haptics.Event.CONFIRM);
                onEnterPage.run();
            }
            return true;
        }
        return false;
    }
}

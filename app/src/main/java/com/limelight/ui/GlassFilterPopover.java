package com.limelight.ui;

import android.app.Activity;
import android.content.Context;
import android.content.res.ColorStateList;
import android.content.res.Resources;
import android.graphics.Color;
import android.graphics.LinearGradient;
import android.graphics.Rect;
import android.graphics.Shader;
import android.graphics.Typeface;
import android.graphics.drawable.Drawable;
import android.graphics.drawable.GradientDrawable;
import android.graphics.drawable.LayerDrawable;
import android.graphics.drawable.RippleDrawable;
import android.graphics.drawable.StateListDrawable;
import android.os.Build;
import android.util.TypedValue;
import android.view.Gravity;
import android.view.KeyEvent;
import android.view.MotionEvent;
import android.view.View;
import android.view.ViewGroup;
import android.widget.FrameLayout;
import android.widget.ImageView;
import android.widget.LinearLayout;
import android.widget.ScrollView;
import android.widget.TextView;

import androidx.activity.ComponentActivity;
import androidx.activity.OnBackPressedCallback;
import androidx.annotation.DrawableRes;
import androidx.core.content.res.ResourcesCompat;

import com.google.android.material.button.MaterialButton;
import com.limelight.R;

import java.util.ArrayList;
import java.util.List;
import java.util.function.Consumer;

/**
 * Crisp inverted dropdown popover for Library platform, sort, genre, and length selection.
 *
 * <p>Uses inverted pure-white contrast ({@code #FFFFFF} surface, {@code #111319} dark ink, and crisp dark charcoal
 * {@code #2B2F3A} selected pill with white text/count) in Night and OLED themes, inverted dark obsidian in Day mode,
 * and AAA monochrome in High Contrast. Traps D-pad focus and accessibility strictly inside the popover, absorbs outside
 * taps without leaking to covers behind, suspends {@link NightjarActivity} shoulder/trigger tab switching while open,
 * flips its anchor trigger to pure-white with an up-chevron, and restores focus to {@code anchor} on dismiss.
 */
public final class GlassFilterPopover {
    private static final int SELECTED_CHARCOAL_NIGHT = 0xFF2B2F3A;
    private static final int SELECTED_LIGHT_DAY = 0xFFFFFFFF;
    private static final int SECONDARY_INK_NIGHT = 0xFF707582;

    /** One selectable option row inside the popover. */
    public static final class Option {
        public final String key;
        public final CharSequence label;
        public final String badge;
        @DrawableRes public final int iconRes;
        public final boolean selected;

        public Option(String key, CharSequence label, String badge, @DrawableRes int iconRes, boolean selected) {
            this.key = key;
            this.label = label;
            this.badge = badge;
            this.iconRes = iconRes;
            this.selected = selected;
        }
    }

    private static final class BlockedSibling {
        final View view;
        final int prevFocusability;
        final int prevA11y;

        BlockedSibling(View view, int prevFocusability, int prevA11y) {
            this.view = view;
            this.prevFocusability = prevFocusability;
            this.prevA11y = prevA11y;
        }
    }

    private final Activity activity;
    private final FrameLayout root;
    private final FrameLayout overlay;
    private final View anchor;
    private final List<BlockedSibling> blockedSiblings;
    private final Runnable onDismiss;
    private OnBackPressedCallback backCallback;
    private boolean dismissed;

    private GlassFilterPopover(Activity activity, FrameLayout root, FrameLayout overlay, View anchor,
                               List<BlockedSibling> blockedSiblings, Runnable onDismiss) {
        this.activity = activity;
        this.root = root;
        this.overlay = overlay;
        this.anchor = anchor;
        this.blockedSiblings = blockedSiblings;
        this.onDismiss = onDismiss;
    }

    /**
     * Styles a dropdown trigger button: translucent sculpted liquid glass with a down-chevron at rest,
     * flipping to crisp pure-white (#FFFFFF) with dark ink and an up-chevron (^) while its popover is open.
     */
    public static void styleTrigger(MaterialButton button, boolean openActive) {
        Context context = button.getContext();
        Resources res = context.getResources();
        AppTheme.Look look = AppTheme.look(context);
        boolean hc = look == AppTheme.Look.HIGH_CONTRAST;
        boolean day = look == AppTheme.Look.DAY;
        float density = res.getDisplayMetrics().density;
        float radius = res.getDimension(R.dimen.nj_radius_capsule);

        button.setBackgroundTintList(null);
        button.setIconResource(openActive ? R.drawable.ic_glass_up : R.drawable.ic_glass_down);

        if (openActive) {
            int fill = hc ? ResourcesCompat.getColor(res, R.color.nj_hc_popover_fill, null)
                    : day ? 0xFF141720 : 0xFFFFFFFF;
            int ink = hc ? ResourcesCompat.getColor(res, R.color.nj_hc_popover_ink, null)
                    : day ? 0xFFF5F7FA : 0xFF0B0D12;
            GradientDrawable shape = new GradientDrawable();
            shape.setCornerRadius(radius);
            shape.setColor(fill);
            if (hc) {
                shape.setStroke(Math.max(1, Math.round(density * 2f)), ink);
            }
            button.setBackground(shape);
            button.setTextColor(ink);
            button.setIconTint(ColorStateList.valueOf(ink));
            button.setElevation(8f * density);
            return;
        }

        int ink = ResourcesCompat.getColor(res, hc ? R.color.nj_hc_color_label
                : day ? R.color.nj_day_color_label : R.color.nj_color_label, null);
        if (hc) {
            GradientDrawable solid = new GradientDrawable();
            solid.setCornerRadius(radius);
            solid.setColor(ResourcesCompat.getColor(res, R.color.nj_glass_chrome_solid_fill, null));
            solid.setStroke(Math.max(1, Math.round(density * 2f)),
                    ResourcesCompat.getColor(res, R.color.nj_hc_color_rim, null));
            button.setBackground(solid);
        } else {
            // Sculpted translucent liquid-glass resting trigger with curved top catchlight.
            GradientDrawable base = new GradientDrawable(GradientDrawable.Orientation.TOP_BOTTOM,
                    day ? new int[] {0xD8FFFFFF, 0xCCEEF2F8} : new int[] {0xC8282E40, 0xB8171B26});
            base.setCornerRadius(radius);
            base.setStroke(Math.max(1, Math.round(density)), day ? 0x260F172A : 0x45FFFFFF);

            GradientDrawable sheen = new GradientDrawable(GradientDrawable.Orientation.TOP_BOTTOM,
                    new int[] {day ? 0x40FFFFFF : 0x2EFFFFFF, 0x00FFFFFF});
            sheen.setCornerRadius(radius);

            LayerDrawable layered = new LayerDrawable(new Drawable[] {base, sheen});
            int inset = Math.max(1, Math.round(density));
            layered.setLayerInset(1, inset, inset, inset, inset);
            button.setBackground(layered);
        }
        button.setTextColor(ink);
        button.setIconTint(ColorStateList.valueOf(ink));
        button.setElevation(4f * density);
    }

    /** Shows the inverted popover anchored below {@code anchor}. */
    public static GlassFilterPopover show(Activity activity, View anchor, List<Option> options,
                                          Consumer<Option> onChoose, Runnable onDismiss) {
        FrameLayout root = activity.findViewById(android.R.id.content);
        Resources res = activity.getResources();
        float density = res.getDisplayMetrics().density;
        AppTheme.Look look = AppTheme.look(activity);
        boolean hc = look == AppTheme.Look.HIGH_CONTRAST;
        boolean day = look == AppTheme.Look.DAY;

        int bgColor = hc ? ResourcesCompat.getColor(res, R.color.nj_hc_popover_fill, null)
                : day ? 0xFF141720 : 0xFFFFFFFF;
        int ink = hc ? ResourcesCompat.getColor(res, R.color.nj_hc_popover_ink, null)
                : day ? 0xFFF5F7FA : 0xFF111319;
        int inkSecondary = hc ? ResourcesCompat.getColor(res, R.color.nj_hc_popover_ink_secondary, null)
                : day ? 0xFFA3AAB8 : SECONDARY_INK_NIGHT;
        int selectedFill = hc ? 0xFF000000
                : day ? SELECTED_LIGHT_DAY : SELECTED_CHARCOAL_NIGHT;
        int selectedInk = hc ? 0xFFFFFFFF
                : day ? 0xFF0B0D12 : 0xFFFFFFFF;
        int selectedCountInk = hc ? 0xFFFFFFFF
                : day ? 0xFF3A404D : 0xFFE8ECF4;
        int hoverFill = hc ? 0xFFD6DAE4 : day ? 0x26FFFFFF : 0x14111319;
        int separatorColor = ResourcesCompat.getColor(res, day ? R.color.nj_day_popover_separator
                : R.color.nj_popover_separator, null);

        // Block focus & accessibility on background siblings so D-pad / screen reader stays strictly trapped in popover.
        List<BlockedSibling> blocked = new ArrayList<>();
        for (int i = 0; i < root.getChildCount(); i++) {
            View child = root.getChildAt(i);
            int prevFocusability = child instanceof ViewGroup ? ((ViewGroup) child).getDescendantFocusability() : 0;
            int prevA11y = child.getImportantForAccessibility();
            blocked.add(new BlockedSibling(child, prevFocusability, prevA11y));
            if (child instanceof ViewGroup) {
                ((ViewGroup) child).setDescendantFocusability(ViewGroup.FOCUS_BLOCK_DESCENDANTS);
            }
            child.setImportantForAccessibility(View.IMPORTANT_FOR_ACCESSIBILITY_NO_HIDE_DESCENDANTS);
        }
        if (activity instanceof NightjarActivity) {
            ((NightjarActivity) activity).setBlockingOverlay(true);
        }

        final GlassFilterPopover[] holder = new GlassFilterPopover[1];
        final LinearLayout card = new LinearLayout(activity);
        final int scrimColor = day ? 0x240F172A : 0x52000000;
        final float anchorCornerRadius = res.getDimension(R.dimen.nj_radius_capsule);

        // Custom overlay absorbs all outside touches & Back/B/Esc keys so nothing leaks through to covers behind,
        // while clipping out the active anchor trigger pill so the pure-white active trigger shines un-dimmed.
        FrameLayout overlay = new FrameLayout(activity) {
            private final Rect cardHit = new Rect();
            private final android.graphics.Path anchorCutout = new android.graphics.Path();
            private final android.graphics.RectF anchorRect = new android.graphics.RectF();
            private final int[] selfLoc = new int[2];
            private final int[] aLoc = new int[2];

            @Override
            protected void onDraw(android.graphics.Canvas canvas) {
                if (anchor != null && anchor.getWidth() > 0 && anchor.getHeight() > 0) {
                    getLocationInWindow(selfLoc);
                    anchor.getLocationInWindow(aLoc);
                    float left = aLoc[0] - selfLoc[0];
                    float top = aLoc[1] - selfLoc[1];
                    anchorRect.set(left, top, left + anchor.getWidth(), top + anchor.getHeight());
                    anchorCutout.reset();
                    float r = Math.min(anchorCornerRadius, Math.min(anchorRect.width(), anchorRect.height()) * 0.5f);
                    anchorCutout.addRoundRect(anchorRect, r, r, android.graphics.Path.Direction.CW);
                    int saved = canvas.save();
                    if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.O) {
                        canvas.clipOutPath(anchorCutout);
                    } else {
                        canvas.clipPath(anchorCutout, android.graphics.Region.Op.DIFFERENCE);
                    }
                    canvas.drawColor(scrimColor);
                    canvas.restoreToCount(saved);
                } else {
                    canvas.drawColor(scrimColor);
                }
            }

            @Override
            public boolean dispatchTouchEvent(MotionEvent ev) {
                if (ev.getActionMasked() == MotionEvent.ACTION_DOWN) {
                    card.getHitRect(cardHit);
                    if (!cardHit.contains(Math.round(ev.getX()), Math.round(ev.getY()))) {
                        if (holder[0] != null) holder[0].dismiss();
                        return true;
                    }
                }
                return super.dispatchTouchEvent(ev);
            }

            @Override
            public boolean onTouchEvent(MotionEvent event) {
                return true;
            }

            @Override
            public boolean dispatchKeyEvent(KeyEvent event) {
                int code = event.getKeyCode();
                if (code == KeyEvent.KEYCODE_BACK || code == KeyEvent.KEYCODE_BUTTON_B || code == KeyEvent.KEYCODE_ESCAPE) {
                    if (event.getAction() == KeyEvent.ACTION_UP && holder[0] != null) {
                        holder[0].dismiss();
                    }
                    return true;
                }
                if (code == KeyEvent.KEYCODE_BUTTON_L1 || code == KeyEvent.KEYCODE_BUTTON_R1
                        || code == KeyEvent.KEYCODE_BUTTON_L2 || code == KeyEvent.KEYCODE_BUTTON_R2) {
                    return true;
                }
                return super.dispatchKeyEvent(event);
            }
        };
        overlay.setId(R.id.glass_filter_popover_overlay);
        overlay.setClickable(true);
        overlay.setFocusable(false);
        overlay.setWillNotDraw(false);

        GlassFilterPopover popover = new GlassFilterPopover(activity, root, overlay, anchor, blocked, onDismiss);
        holder[0] = popover;

        if (anchor instanceof MaterialButton) {
            styleTrigger((MaterialButton) anchor, true);
        }

        card.setId(R.id.glass_filter_popover_card);
        card.setOrientation(LinearLayout.VERTICAL);
        card.setElevation(24f * density);
        int padV = Math.round(8f * density);
        card.setPadding(0, padV, 0, padV);

        GradientDrawable cardBg = new GradientDrawable();
        cardBg.setCornerRadius(20f * density);
        cardBg.setColor(bgColor);
        cardBg.setStroke(Math.max(1, Math.round(density * (hc ? 2f : 0.75f))), hc ? ink : separatorColor);
        card.setBackground(cardBg);
        card.setClipToOutline(true);

        ScrollView scroll = new ScrollView(activity);
        scroll.setVerticalScrollBarEnabled(false);
        scroll.setOverScrollMode(View.OVER_SCROLL_NEVER);
        LinearLayout list = new LinearLayout(activity);
        list.setOrientation(LinearLayout.VERTICAL);
        scroll.addView(list, new ViewGroup.LayoutParams(ViewGroup.LayoutParams.MATCH_PARENT, ViewGroup.LayoutParams.WRAP_CONTENT));
        card.addView(scroll, new LinearLayout.LayoutParams(ViewGroup.LayoutParams.MATCH_PARENT, ViewGroup.LayoutParams.WRAP_CONTENT));

        View firstFocus = null;
        int rowHeight = Math.round(48f * density);
        int rowPadH = Math.round(14f * density);
        int rowMarginH = Math.round(8f * density);
        List<View> rows = new ArrayList<>(options.size());

        for (int i = 0; i < options.size(); i++) {
            Option option = options.get(i);
            LinearLayout row = new LinearLayout(activity);
            row.setId(View.generateViewId());
            row.setOrientation(LinearLayout.HORIZONTAL);
            row.setGravity(Gravity.CENTER_VERTICAL);
            row.setMinimumHeight(rowHeight);
            row.setPadding(rowPadH, Math.round(10f * density), rowPadH, Math.round(10f * density));
            row.setClickable(true);
            row.setFocusable(true);
            row.setTag(option.key);
            row.setSelected(option.selected);
            row.setBackground(rowBackground(density, option.selected ? selectedFill : Color.TRANSPARENT,
                    option.selected ? selectedFill : hoverFill));

            int rowInk = option.selected ? selectedInk : ink;
            int rowCountInk = option.selected ? selectedCountInk : inkSecondary;

            if (option.iconRes != 0) {
                ImageView icon = new ImageView(activity);
                icon.setImageResource(option.iconRes);
                icon.setImageTintList(ColorStateList.valueOf(rowInk));
                icon.setImportantForAccessibility(View.IMPORTANT_FOR_ACCESSIBILITY_NO);
                LinearLayout.LayoutParams iconLp = new LinearLayout.LayoutParams(
                        Math.round(19f * density), Math.round(19f * density));
                iconLp.setMarginEnd(Math.round(12f * density));
                row.addView(icon, iconLp);
            }

            TextView label = new TextView(activity);
            label.setText(option.label);
            label.setTextSize(TypedValue.COMPLEX_UNIT_SP, 15f);
            label.setTextColor(rowInk);
            label.setSingleLine(true);
            label.setEllipsize(android.text.TextUtils.TruncateAt.END);
            label.setTypeface(label.getTypeface(), option.selected ? Typeface.BOLD : Typeface.NORMAL);
            LinearLayout.LayoutParams labelLp = new LinearLayout.LayoutParams(0, ViewGroup.LayoutParams.WRAP_CONTENT, 1f);
            row.addView(label, labelLp);

            if (option.badge != null && !option.badge.isEmpty()) {
                TextView count = new TextView(activity);
                count.setText(option.badge);
                count.setTextSize(TypedValue.COMPLEX_UNIT_SP, 14f);
                count.setTextColor(rowCountInk);
                if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.LOLLIPOP) {
                    count.setFontFeatureSettings("tnum");
                }
                count.setGravity(Gravity.END | Gravity.CENTER_VERTICAL);
                LinearLayout.LayoutParams countLp = new LinearLayout.LayoutParams(
                        ViewGroup.LayoutParams.WRAP_CONTENT, ViewGroup.LayoutParams.WRAP_CONTENT);
                countLp.setMarginStart(Math.round(12f * density));
                row.addView(count, countLp);
            }

            row.setOnClickListener(v -> {
                Haptics.feedback(v, Haptics.Event.CONFIRM);
                popover.dismiss();
                if (onChoose != null) onChoose.accept(option);
            });

            // Trap horizontal focus strictly inside the popover rows.
            row.setNextFocusLeftId(row.getId());
            row.setNextFocusRightId(row.getId());

            LinearLayout.LayoutParams rowLp = new LinearLayout.LayoutParams(
                    ViewGroup.LayoutParams.MATCH_PARENT, ViewGroup.LayoutParams.WRAP_CONTENT);
            rowLp.setMargins(rowMarginH, Math.round(2f * density), rowMarginH, Math.round(2f * density));
            list.addView(row, rowLp);
            rows.add(row);

            if (option.selected || firstFocus == null) firstFocus = row;
        }
        if (!rows.isEmpty()) {
            rows.get(0).setNextFocusUpId(rows.get(0).getId());
            View last = rows.get(rows.size() - 1);
            last.setNextFocusDownId(last.getId());
        }

        int screenW = res.getDisplayMetrics().widthPixels;
        int screenH = res.getDisplayMetrics().heightPixels;
        int cardW = Math.min(Math.round(284f * density), Math.max(Math.round(220f * density), screenW - Math.round(32f * density)));
        int maxH = Math.round(screenH * 0.58f);

        int[] rootLoc = new int[2];
        int[] anchorLoc = new int[2];
        root.getLocationInWindow(rootLoc);
        if (anchor != null) anchor.getLocationInWindow(anchorLoc);
        int margin = Math.round(16f * density);
        int left = anchor == null ? margin : Math.max(margin, Math.min(anchorLoc[0] - rootLoc[0], screenW - cardW - margin));
        int top = anchor == null ? Math.round(96f * density)
                : Math.min(anchorLoc[1] - rootLoc[1] + anchor.getHeight() + Math.round(10f * density), screenH - Math.round(180f * density));

        FrameLayout.LayoutParams cardLp = new FrameLayout.LayoutParams(cardW, ViewGroup.LayoutParams.WRAP_CONTENT);
        cardLp.leftMargin = left;
        cardLp.topMargin = Math.max(margin, top);
        overlay.addView(card, cardLp);

        // Clamp tall lists cleanly within screen bounds.
        card.addOnLayoutChangeListener((v, l, t, r, b, ol, ot, or, ob) -> {
            if (b - t > maxH) {
                ViewGroup.LayoutParams lp = card.getLayoutParams();
                if (lp.height != maxH) {
                    lp.height = maxH;
                    card.setLayoutParams(lp);
                }
            }
        });

        root.addView(overlay, new FrameLayout.LayoutParams(ViewGroup.LayoutParams.MATCH_PARENT, ViewGroup.LayoutParams.MATCH_PARENT));

        if (!Motion.reduced(activity)) {
            card.setTranslationY(-10f * density);
            card.setAlpha(0f);
            card.animate().alpha(1f).setDuration(120).start();
            Springs.translationY(card, 0f, Springs.Kind.SHEET);
        }

        if (activity instanceof ComponentActivity) {
            popover.backCallback = new OnBackPressedCallback(true) {
                @Override public void handleOnBackPressed() {
                    popover.dismiss();
                }
            };
            ((ComponentActivity) activity).getOnBackPressedDispatcher().addCallback(popover.backCallback);
        }
        if (firstFocus != null) {
            firstFocus.requestFocus();
        }
        return popover;
    }

    private static Drawable rowBackground(float density, int restFill, int activeFill) {
        float r = 12f * density;
        GradientDrawable normal = new GradientDrawable();
        normal.setCornerRadius(r);
        normal.setColor(restFill);

        GradientDrawable focused = new GradientDrawable();
        focused.setCornerRadius(r);
        focused.setColor(activeFill);

        StateListDrawable states = new StateListDrawable();
        states.addState(new int[] {android.R.attr.state_focused}, focused);
        states.addState(new int[] {android.R.attr.state_hovered}, focused);
        states.addState(new int[] {}, normal);

        GradientDrawable mask = new GradientDrawable();
        mask.setCornerRadius(r);
        mask.setColor(Color.WHITE);
        return new RippleDrawable(ColorStateList.valueOf(activeFill), states, mask);
    }

    /** True while this popover overlay is attached and showing. */
    public boolean isShowing() {
        return !dismissed && overlay.getParent() != null;
    }

    /** Dismisses the popover cleanly, restores blocked siblings, resets trigger styling, and returns focus to {@code anchor}. */
    public void dismiss() {
        if (dismissed) return;
        dismissed = true;
        if (backCallback != null) {
            backCallback.remove();
            backCallback = null;
        }
        root.removeView(overlay);
        for (BlockedSibling s : blockedSiblings) {
            if (s.view instanceof ViewGroup) {
                ((ViewGroup) s.view).setDescendantFocusability(s.prevFocusability);
            }
            s.view.setImportantForAccessibility(s.prevA11y);
        }
        blockedSiblings.clear();
        if (activity instanceof NightjarActivity) {
            ((NightjarActivity) activity).setBlockingOverlay(false);
        }
        if (anchor instanceof MaterialButton) {
            styleTrigger((MaterialButton) anchor, false);
        }
        if (anchor != null && anchor.isAttachedToWindow()) {
            anchor.requestFocus();
        }
        if (onDismiss != null) onDismiss.run();
    }
}

package com.limelight.ui;

import android.content.Context;
import android.content.ContextWrapper;
import android.content.res.TypedArray;
import android.graphics.Canvas;
import android.graphics.Color;
import android.graphics.LinearGradient;
import android.graphics.Paint;
import android.graphics.Rect;
import android.graphics.Shader;
import android.util.AttributeSet;
import android.view.Gravity;
import android.view.LayoutInflater;
import android.view.View;
import android.view.ViewGroup;

import androidx.core.view.ViewCompat;
import androidx.core.view.WindowInsetsCompat;

import com.google.android.material.color.MaterialColors;
import com.limelight.R;

/**
 * The frame every page shares: one bar on top of a wide window, one across the bottom of a phone, with the same controls in the same
 * places whatever the page. At its top a phone's page can also have Search beside the PC picker or the way back
 * ({@code shellPhoneTop}). The page's content is the first child, and {@link SafeAreaListener} tells it how much the window's own
 * bars and these take from each side. A page with a stage draws behind the top bar ({@code shellOverStage}). A page that scrolls
 * under the bars says how far ({@link #setScroll}). {@link ShellBar} fills the bar.
 */
public final class ShellFrame extends GlassHost {
    private static final int TOP_NONE = 0, TOP_PICKER = 1;
    private static final int PHONE_TOP_LEAST_DP = 8;
    /** The canvas behind the bars ends in a fade this long. */
    private static final int FADE_DP = 16;
    private final boolean overStage, splits;
    private final int phoneTopKind;
    private final GlassForm form;
    private final PageMetrics metrics;
    private final int canvas;
    private View bar;
    private View phoneTop;
    private Shade shade;
    private int barHeight;
    private int windowTop;
    private int trialFoot;

    /** Keep focus rings and button hints above the trial, with phone navigation still below it. */
    void trialFoot(int pixels) {
        if (trialFoot == pixels) return;
        trialFoot = pixels;
        ViewCompat.requestApplyInsets(this);
    }

    public ShellFrame(Context context) {
        this(context, null);
    }

    public ShellFrame(Context context, AttributeSet attrs) {
        super(context, attrs);
        TypedArray a = context.obtainStyledAttributes(attrs, R.styleable.ShellFrame);
        overStage = a.getBoolean(R.styleable.ShellFrame_shellOverStage, false);
        splits = a.getBoolean(R.styleable.ShellFrame_shellSplits, false);
        phoneTopKind = a.getInt(R.styleable.ShellFrame_shellPhoneTop, TOP_NONE);
        a.recycle();
        form = GlassForm.of(context);
        metrics = PageMetrics.of(context);
        canvas = MaterialColors.getColor(context, R.attr.glassCanvas, Color.BLACK);
        setBackgroundColor(canvas);
    }

    @Override
    protected void onFinishInflate() {
        super.onFinishInflate();
        // The bar keeps the app's size on a page that is compact on a TV: it must not change between its destinations.
        LayoutInflater inflater = LayoutInflater.from(full(getContext()));
        boolean phone = form == GlassForm.PHONE;
        if (phone && phoneTopKind != TOP_NONE) {
            phoneTop = inflater.inflate(R.layout.view_shell_phone_top, this, false);
            View other = phoneTop.findViewById(phoneTopKind == TOP_PICKER ? R.id.shell_back : R.id.home_pc);
            ((ViewGroup) other.getParent()).removeView(other);
            if (bare()) ShellTopBar.bare(phoneTop.findViewById(R.id.home_search), phoneTop.findViewById(R.id.home_split),
                    phoneTop.findViewById(R.id.home_pc), phoneTop.findViewById(R.id.shell_back));
            addView(phoneTop);
        }
        shade = new Shade(getContext(), canvas, metrics.px(FADE_DP));
        shade.setAlpha(0f);
        addView(shade, new LayoutParams(LayoutParams.MATCH_PARENT, 0, Gravity.TOP));
        bar = inflater.inflate(phone ? R.layout.view_shell_bottom : R.layout.view_shell_top, this, false);
        // A phone's bar grows with large type, so the pill and the word under it stay whole.
        barHeight = phone ? Math.max(bar.getLayoutParams().height, ShellItem.stackedHeight(getContext())) : bar.getLayoutParams().height;
        ((LayoutParams) bar.getLayoutParams()).gravity = phone ? Gravity.BOTTOM : Gravity.TOP;
        // On artwork the destinations need no edge: the page is dark where they start.
        if (phone && bare()) bar.setBackgroundColor(canvas);
        addView(bar);
        if (overStage) PluginBackdrop.apply(this, bar, findViewById(R.id.detail_stage) != null, canvas);
        if (!phone && !overStage) bar.setBackgroundColor(canvas);
    }

    private boolean bare() {
        PluginContext look = PluginContext.of(getContext());
        return look != null && look.artPage;
    }

    private static Context full(Context context) {
        for (Context at = context; at instanceof ContextWrapper; at = ((ContextWrapper) at).getBaseContext()) {
            if (at instanceof NightjarActivity) return ((NightjarActivity) at).fullSizeContext();
        }
        return context;
    }

    /** What holds the PC picker or the way back, and Search: a phone's own top row (null on a page without one), else the bar. */
    public View topRow() {
        return form == GlassForm.PHONE ? phoneTop : bar;
    }

    /** How far the canvas behind the bar reaches past its foot, in pixels: a focus ring in there loses its top edge. */
    public static int fade(PageMetrics metrics) {
        return metrics.px(FADE_DP);
    }

    @Override
    boolean splits() {
        return splits;
    }

    /** What the window and the frame take at the foot without the bar of a look being tried: a page is laid out as it will stay. */
    public int foot() {
        return foot;
    }

    private int foot;

    /** The window's own inset at the top, which the bar stands under. */
    public int windowTop() {
        return windowTop;
    }

    /**
     * How far the page has scrolled from its start, in pixels. The canvas comes up behind the bar, on a phone behind the status bar,
     * and a phone's top row leaves with the page.
     */
    public void setScroll(int pixels) {
        float alpha = Math.max(0f, Math.min(1f, pixels / (float) metrics.px(FADE_DP)));
        if (shade.getAlpha() != alpha) shade.setAlpha(alpha);
        if (phoneTop == null) return;
        float away = -Math.min(pixels, phoneTop.getBottom());
        if (phoneTop.getTranslationY() != away) phoneTop.setTranslationY(away);
    }

    @Override
    void setSafeArea(int left, int top, int right, int bottom) {
        windowTop = top;
        if (bar == null) {
            super.setSafeArea(left, top, right, bottom);
            return;
        }
        ViewGroup.LayoutParams params = bar.getLayoutParams();
        boolean phone = form == GlassForm.PHONE;
        ViewGroup.LayoutParams behind = shade.getLayoutParams();
        behind.height = top + (phone ? 0 : barHeight) + metrics.px(FADE_DP);
        shade.setLayoutParams(behind);
        if (!phone) {
            bar.setPadding(left, top, right, 0);
            params.height = barHeight + top;
            bar.setLayoutParams(params);
            if (bar instanceof ShellTopBar) ((ShellTopBar) bar).setHinge(isBook(hinge()) ? hinge() : null);
            foot = bottom;
            super.setSafeArea(left, top + barHeight, right, Math.max(bottom, trialFoot));
            return;
        }
        WindowInsetsCompat insets = ViewCompat.getRootWindowInsets(this);
        // While someone types the keyboard has the bar's place.
        boolean typing = insets != null && insets.isVisible(WindowInsetsCompat.Type.ime());
        bar.setVisibility(typing ? GONE : VISIBLE);
        // Held like a book, the destinations stand under the half with the list: the one in the middle would be on the fold.
        Rect fold = isBook(hinge()) ? hinge() : null;
        boolean rtl = getLayoutDirection() == LAYOUT_DIRECTION_RTL;
        bar.setPadding(fold != null && !rtl ? fold.right : left, 0, fold != null && rtl ? getWidth() - fold.left : right, bottom);
        params.height = barHeight + bottom;
        bar.setLayoutParams(params);
        int head = top;
        if (phoneTop != null) {
            LayoutParams row = (LayoutParams) phoneTop.getLayoutParams();
            row.gravity = Gravity.TOP;
            // A page in one half has its way back there too; over a stage the picker keeps to the stage's half.
            int from = left, to = right;
            if (fold != null && !splits && rtl) to = getWidth() - fold.left;
            else if (fold != null && !splits) from = fold.right;
            // Without their fields the PC's dot and the sign of Search stand on the page's margins.
            boolean picker = phoneTop.findViewById(R.id.home_pc) != null;
            int before = !bare() ? 0 : metrics.px(picker ? ShellTopBar.PICKER_PAD_DP : ShellTopBar.ICON_PAD_DP);
            int after = !bare() ? 0 : metrics.px(ShellTopBar.ICON_PAD_DP);
            row.setMargins(from + metrics.marginPx() - (rtl ? after : before), Math.max(top, metrics.px(PHONE_TOP_LEAST_DP)),
                    to + metrics.marginPx() - (rtl ? before : after), 0);
            phoneTop.setLayoutParams(row);
            View first = ((ViewGroup) phoneTop).getChildAt(0);
            int beyond = fold == null || !splits ? 0 : (rtl ? fold.right - left : getWidth() - right - fold.left)
                    - metrics.marginPx() - metrics.px(2 * 56);
            first.setPaddingRelative(0, 0, Math.max(0, beyond), 0);
            head = row.topMargin + getResources().getDimensionPixelSize(R.dimen.touch_target);
        }
        foot = typing ? bottom : bottom + barHeight;
        super.setSafeArea(left, head, right, Math.max(trialFoot, foot));
    }

    /** The canvas behind the bar while the page is scrolled under it; it fades out below. */
    private static final class Shade extends View {
        private final Paint paint = new Paint(Paint.DITHER_FLAG);
        private final int canvas, fade;

        Shade(Context context, int canvas, int fade) {
            super(context);
            this.canvas = canvas;
            this.fade = fade;
            setImportantForAccessibility(IMPORTANT_FOR_ACCESSIBILITY_NO);
        }

        @Override
        protected void onSizeChanged(int w, int h, int oldw, int oldh) {
            // In a window without a status bar all of it is the fade.
            paint.setShader(h <= 0 ? null : new LinearGradient(0, Math.max(0, h - fade), 0, h, canvas, canvas & 0x00FFFFFF, Shader.TileMode.CLAMP));
        }

        @Override
        protected void onDraw(Canvas target) {
            target.drawRect(0, 0, getWidth(), getHeight(), paint);
        }

        @Override
        public boolean hasOverlappingRendering() {
            return false;
        }
    }
}

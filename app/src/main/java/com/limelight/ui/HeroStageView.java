package com.limelight.ui;

import android.animation.Animator;
import android.animation.AnimatorListenerAdapter;
import android.animation.ValueAnimator;
import android.content.Context;
import android.graphics.Bitmap;
import android.graphics.BitmapShader;
import android.graphics.Canvas;
import android.graphics.LinearGradient;
import android.graphics.Matrix;
import android.graphics.Paint;
import android.graphics.Rect;
import android.graphics.Shader;
import android.os.Build;
import android.os.Handler;
import android.os.Looper;
import android.util.AttributeSet;
import android.view.View;
import android.view.animation.LinearInterpolator;

import androidx.core.graphics.ColorUtils;

import com.google.android.material.color.MaterialColors;
import com.limelight.R;

import java.util.concurrent.Executor;
import java.util.concurrent.LinkedBlockingQueue;
import java.util.concurrent.ThreadPoolExecutor;
import java.util.concurrent.TimeUnit;

/**
 * Full-bleed crisp hero artwork stage behind Home and Game Detail headers.
 *
 * <p>Renders high-resolution game key art (wide hero art or upper-third focal-cropped box art) sharply edge-to-edge,
 * layered beneath a smooth multi-stop cinematic directional scrim into the obsidian canvas (or light frosted canvas in
 * Day mode). The directional scrim guarantees >= 7:1 text contrast over the text zone while leaving the focal key art
 * crisp and vivid. Cross-fades smoothly between games, cuts cleanly under Reduce motion, and stays solid in High Contrast.
 */
public class HeroStageView extends View {
    /** Of the artwork's height that does not fit, this share is cut off above so faces/key art stay framed. */
    static final float CROP_ABOVE = 0.22f;
    /** Maximum longer side for a prepared sharp hero bitmap, keeping detail crisp without unbounded memory use. */
    static final int SHARP_MAX_SIDE = 1080;
    /** The narrowest art that may take the sharp full-bleed stage: below this aspect (portrait
     *  covers are ~0.67) a cover-scale crop fills the stage with a slice of the picture, so the
     *  stage stays empty and the backdrop's wash carries the game instead. Mirrors the desktop. */
    static final float SHARP_MIN_ASPECT = 1.2f;
    /** WCAG contrast thresholds. */
    public static final double TEXT_CONTRAST = 4.5;
    public static final double ENHANCED_CONTRAST = 7.0;
    public static final double CONTROL_CONTRAST = 3.0;

    /** Multi-stop vertical scrim stops: subtle top chrome cushion, crisp open art showcase, smooth melt to canvas.
     *  The melt starts higher and reaches the canvas sooner than a late fade would, so the artwork's
     *  lower edge dissolves into the page instead of cutting off over the shelves below (nightjar#338). */
    private static final float[] VERT_STOPS_WIDE = {0f, 0.14f, 0.48f, 0.68f, 0.84f, 1f};
    private static final float[] VERT_ALPHAS_WIDE_NIGHT = {0.30f, 0.00f, 0.16f, 0.74f, 1.00f, 1.00f};
    private static final float[] VERT_ALPHAS_WIDE_DAY = {0.32f, 0.00f, 0.20f, 0.80f, 1.00f, 1.00f};

    private static final float[] VERT_STOPS_TALL = {0f, 0.14f, 0.40f, 0.58f, 0.72f, 0.88f, 1f};
    private static final float[] VERT_ALPHAS_TALL_NIGHT = {0.30f, 0.00f, 0.10f, 0.68f, 0.96f, 1.00f, 1.00f};
    private static final float[] VERT_ALPHAS_TALL_DAY = {0.34f, 0.00f, 0.14f, 0.74f, 1.00f, 1.00f, 1.00f};

    /** Directional horizontal text-zone scrim on wide layouts (mirrored in RTL): guarantees >= 7:1 on left, clear on right. */
    private static final float[] HORIZ_STOPS_WIDE = {0f, 0.34f, 0.54f, 0.74f, 1f};
    private static final float[] HORIZ_ALPHAS_NIGHT = {0.90f, 0.82f, 0.40f, 0.00f, 0.00f};
    private static final float[] HORIZ_ALPHAS_DAY = {0.94f, 0.88f, 0.46f, 0.00f, 0.00f};

    /** One worker thread for bitmap preparation, recycled after 30s idle. */
    private static final Executor WORKER = worker();

    private final Paint incoming = new Paint(Paint.FILTER_BITMAP_FLAG | Paint.DITHER_FLAG);
    private final Paint outgoing = new Paint(Paint.FILTER_BITMAP_FLAG | Paint.DITHER_FLAG);
    private final Paint verticalScrim = new Paint(Paint.DITHER_FLAG);
    private final Paint horizontalScrim = new Paint(Paint.DITHER_FLAG);
    private final Rect artRect = new Rect();
    private final Matrix matrix = new Matrix();
    private final Handler main = new Handler(Looper.getMainLooper());
    private final boolean highContrast;
    private final long fadeMs;
    private Executor executor = WORKER;
    /** Dark ink on light canvas -> Day scrim; light ink on obsidian canvas -> Night scrim. */
    private boolean day;
    private int canvasColor;
    private Bitmap source;
    private int asked;
    private Bitmap art;
    private Bitmap old;
    private ValueAnimator change;
    private float fade = 1f;
    private float heroShare = 0.5f;

    public HeroStageView(Context context) {
        this(context, null);
    }

    public HeroStageView(Context context, AttributeSet attrs) {
        super(context, attrs);
        highContrast = AppTheme.isHighContrast(context);
        day = dark(MaterialColors.getColor(context, com.google.android.material.R.attr.colorOnSurface, 0xFFF5F7FA));
        fadeMs = context.getResources().getInteger(R.integer.nj_motion_ambient_ms);
        canvasColor = MaterialColors.getColor(context, android.R.attr.colorBackground, 0xFF090A0D) | 0xFF000000;
        setImportantForAccessibility(IMPORTANT_FOR_ACCESSIBILITY_NO);
        setFocusable(false);
    }

    private static Executor worker() {
        return new ThreadPoolExecutor(0, 1, 30, TimeUnit.SECONDS, new LinkedBlockingQueue<>(), task -> {
            Thread thread = new Thread(task, "hero-art");
            thread.setDaemon(true);
            thread.setPriority(Thread.NORM_PRIORITY - 1);
            return thread;
        });
    }

    /** WCAG relative luminance of an opaque colour. */
    public static double luminance(int color) {
        return 0.2126 * linear((color >> 16) & 0xFF) + 0.7152 * linear((color >> 8) & 0xFF) + 0.0722 * linear(color & 0xFF);
    }

    private static double linear(int channel) {
        double value = channel / 255.0;
        return value <= 0.04045 ? value / 12.92 : Math.pow((value + 0.055) / 1.055, 2.4);
    }

    /** WCAG contrast ratio of two opaque colours, 1 to 21. */
    public static double contrast(int a, int b) {
        double first = luminance(a);
        double second = luminance(b);
        return (Math.max(first, second) + 0.05) / (Math.min(first, second) + 0.05);
    }

    /** True when ink is dark (written on a light Day canvas). */
    static boolean dark(int ink) {
        return luminance(ink | 0xFF000000) < 0.5;
    }

    /**
     * Prepares a sharp, opaque copy of {@code cover} bounded to {@link #SHARP_MAX_SIDE} on its longer side,
     * compositing any transparent pixels over {@code canvas} without blurring or crushing highlight detail.
     */
    static Bitmap prepared(Bitmap cover, int canvas) {
        Bitmap readable = null;
        try {
            if (cover == null || cover.isRecycled() || cover.getWidth() <= 0 || cover.getHeight() <= 0) return null;
            readable = hardware(cover) ? cover.copy(Bitmap.Config.ARGB_8888, false) : cover;
            if (readable == null) return null;
            int srcW = readable.getWidth();
            int srcH = readable.getHeight();
            float scale = Math.min(1f, SHARP_MAX_SIDE / (float) Math.max(srcW, srcH));
            int dstW = Math.max(1, Math.round(srcW * scale));
            int dstH = Math.max(1, Math.round(srcH * scale));
            Bitmap result = Bitmap.createBitmap(dstW, dstH, Bitmap.Config.ARGB_8888);
            result.eraseColor(canvas | 0xFF000000);
            Canvas c = new Canvas(result);
            Paint p = new Paint(Paint.FILTER_BITMAP_FLAG | Paint.DITHER_FLAG);
            c.drawBitmap(readable, new Rect(0, 0, srcW, srcH), new Rect(0, 0, dstW, dstH), p);
            result.setHasAlpha(false);
            return result;
        } catch (RuntimeException | OutOfMemoryError e) {
            return null;
        } finally {
            if (readable != null && readable != cover) readable.recycle();
        }
    }

    /** Full-bleed hero artwork bounds across the stage's width and {@code heroShare} of its height. */
    static void artRect(int width, int height, float heroShare, boolean rtl, Rect out) {
        int bottom = Math.round(height * heroShare);
        out.set(0, 0, width, bottom);
    }

    /**
     * Center-crop placement with upper-third focal bias ({@link #CROP_ABOVE}): fills {@code rect} edge-to-edge
     * without distortion, keeping faces and focal artwork centered in the visible showcase band.
     */
    static float[] place(int artWidth, int artHeight, Rect rect) {
        float scale = Math.max(rect.width() / (float) artWidth, rect.height() / (float) artHeight);
        float left = rect.left + (rect.width() - artWidth * scale) / 2f;
        float top = rect.top - (artHeight * scale - rect.height()) * CROP_ABOVE;
        return new float[] {scale, left, top};
    }

    /** The stage's canvas colour that the hero directional scrim dissolves cleanly into. */
    public void setCanvasColor(int color) {
        int opaque = color | 0xFF000000;
        if (opaque == canvasColor) return;
        canvasColor = opaque;
        rebuildScrims();
        if (source != null) prepare(false);
        else invalidate();
    }

    /** Light ink uses the obsidian Night directional scrim; dark ink uses the Day frosted directional scrim. */
    public void setInk(int color) {
        boolean wanted = dark(color);
        if (wanted == day) return;
        day = wanted;
        rebuildScrims();
        invalidate();
    }

    /** Whether the stage uses the Day scrim under dark words. */
    public boolean isDay() {
        return day;
    }

    /** The hero's share of the stage's height. */
    public void setHeroShare(float share) {
        if (heroShare == share) return;
        heroShare = share;
        layOut();
    }

    /** For tests: prepares hero bitmaps synchronously on the caller's thread. */
    public void setWorker(Executor worker) {
        executor = worker;
    }

    /** Whether {@code cover} is wide enough for the sharp full-bleed stage. */
    public static boolean sharpEnough(Bitmap cover) {
        return cover != null && !cover.isRecycled() && cover.getHeight() > 0
                && cover.getWidth() / (float) cover.getHeight() >= SHARP_MIN_ASPECT;
    }

    /**
     * Shows crisp full-bleed hero artwork (or clears it when {@code cover == null} or too narrow
     * for the stage, see {@link #SHARP_MIN_ASPECT}), optionally cross-fading.
     */
    public void show(Bitmap cover, boolean animate) {
        Bitmap wanted = sharpEnough(cover) ? cover : null;
        if (wanted == source) return;
        source = wanted;
        prepare(animate);
    }

    private void prepare(boolean animate) {
        int asking = ++asked;
        Bitmap cover = source;
        if (cover == null || highContrast) {
            change(null, animate && !highContrast);
            return;
        }
        int page = canvasColor;
        executor.execute(() -> {
            Bitmap made = prepared(cover, page);
            if (Looper.myLooper() == Looper.getMainLooper()) arrive(asking, made, animate);
            else main.post(() -> arrive(asking, made, animate));
        });
    }

    private void arrive(int asking, Bitmap made, boolean animate) {
        if (asking == asked) change(made, animate && isAttachedToWindow());
    }

    private void change(Bitmap next, boolean animate) {
        if (next == art) return;
        land();
        old = art;
        outgoing.setShader(incoming.getShader());
        art = next;
        incoming.setShader(shaderOf(next));
        if (!animate || getWidth() == 0) {
            land();
            return;
        }
        fade = 0f;
        ValueAnimator running = ValueAnimator.ofFloat(0f, 1f);
        change = running;
        running.setDuration(fadeMs);
        running.setInterpolator(new LinearInterpolator());
        running.addUpdateListener(animation -> {
            if (change != running) return;
            fade = (float) animation.getAnimatedValue();
            invalidate();
        });
        running.addListener(new AnimatorListenerAdapter() {
            @Override public void onAnimationEnd(Animator animation) {
                if (change == running) land();
            }
        });
        running.start();
    }

    /** Whether hero art has been requested for this stage. */
    public boolean hasArt() {
        return source != null;
    }

    /** Whether a cross-fade transition is currently running. */
    public boolean isChanging() {
        return change != null;
    }

    /** The prepared crisp bitmap currently displayed (or incoming), or null. */
    Bitmap art() {
        return art;
    }

    private void land() {
        ValueAnimator running = change;
        change = null;
        if (running != null) running.cancel();
        old = null;
        outgoing.setShader(null);
        fade = 1f;
        invalidate();
    }

    private Shader shaderOf(Bitmap picture) {
        if (picture == null || artRect.isEmpty()) return null;
        float[] at = place(picture.getWidth(), picture.getHeight(), artRect);
        BitmapShader shader = new BitmapShader(picture, Shader.TileMode.CLAMP, Shader.TileMode.CLAMP);
        matrix.setScale(at[0], at[0]);
        matrix.postTranslate(at[1], at[2]);
        shader.setLocalMatrix(matrix);
        return shader;
    }

    private boolean isRtl() {
        return getLayoutDirection() == LAYOUT_DIRECTION_RTL;
    }

    private void rebuildScrims() {
        if (artRect.isEmpty()) {
            verticalScrim.setShader(null);
            horizontalScrim.setShader(null);
            return;
        }
        boolean wide = getWidth() > getHeight();
        float[] vStops = wide ? VERT_STOPS_WIDE : VERT_STOPS_TALL;
        float[] vAlphas = wide ? (day ? VERT_ALPHAS_WIDE_DAY : VERT_ALPHAS_WIDE_NIGHT)
                : (day ? VERT_ALPHAS_TALL_DAY : VERT_ALPHAS_TALL_NIGHT);
        verticalScrim.setShader(new LinearGradient(0, artRect.top, 0, artRect.bottom,
                scrimColors(canvasColor, vAlphas), vStops, Shader.TileMode.CLAMP));

        if (wide) {
            boolean rtl = isRtl();
            float startX = rtl ? artRect.right : artRect.left;
            float endX = rtl ? artRect.left : artRect.right;
            float[] hAlphas = day ? HORIZ_ALPHAS_DAY : HORIZ_ALPHAS_NIGHT;
            horizontalScrim.setShader(new LinearGradient(startX, 0, endX, 0,
                    scrimColors(canvasColor, hAlphas), HORIZ_STOPS_WIDE, Shader.TileMode.CLAMP));
        } else {
            horizontalScrim.setShader(null);
        }
    }

    private static int[] scrimColors(int base, float[] alphas) {
        int[] out = new int[alphas.length];
        for (int i = 0; i < alphas.length; i++) {
            out[i] = ColorUtils.setAlphaComponent(base, Math.round(alphas[i] * 255f));
        }
        return out;
    }

    private void layOut() {
        int w = getWidth();
        int h = getHeight();
        if (w == 0 || h == 0) return;
        artRect(w, h, heroShare, isRtl(), artRect);
        if (artRect.isEmpty()) return;
        rebuildScrims();
        land();
        incoming.setShader(shaderOf(art));
    }

    @Override
    protected void onSizeChanged(int w, int h, int oldw, int oldh) {
        super.onSizeChanged(w, h, oldw, oldh);
        layOut();
    }

    @Override
    public void onRtlPropertiesChanged(int layoutDirection) {
        super.onRtlPropertiesChanged(layoutDirection);
        if (!artRect.isEmpty()) layOut();
    }

    @Override
    protected void onDetachedFromWindow() {
        land();
        super.onDetachedFromWindow();
    }

    private static boolean hardware(Bitmap bitmap) {
        return Build.VERSION.SDK_INT >= Build.VERSION_CODES.O && bitmap.getConfig() == Bitmap.Config.HARDWARE;
    }

    @Override
    protected void onDraw(Canvas canvas) {
        if (highContrast || artRect.isEmpty()) return;
        boolean drewOld = old != null && outgoing.getShader() != null && fade < 1f;
        boolean drewNew = art != null && incoming.getShader() != null;
        if (!drewOld && !drewNew) return;
        if (drewOld) {
            outgoing.setAlpha(art != null ? 255 : Math.round(255 * (1f - fade)));
            canvas.drawRect(artRect, outgoing);
        }
        if (drewNew) {
            incoming.setAlpha(Math.round(255 * fade));
            canvas.drawRect(artRect, incoming);
        }
        // Smooth multi-stop cinematic directional scrim over the sharp hero art.
        if (horizontalScrim.getShader() != null) {
            canvas.drawRect(artRect, horizontalScrim);
        }
        if (verticalScrim.getShader() != null) {
            canvas.drawRect(artRect, verticalScrim);
        }
    }
}

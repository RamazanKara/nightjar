package com.limelight.ui;

import android.animation.Animator;
import android.animation.AnimatorListenerAdapter;
import android.animation.ValueAnimator;
import android.content.Context;
import android.graphics.Bitmap;
import android.graphics.BitmapShader;
import android.graphics.Canvas;
import android.graphics.Color;
import android.graphics.ComposeShader;
import android.graphics.LinearGradient;
import android.graphics.Matrix;
import android.graphics.Paint;
import android.graphics.PorterDuff;
import android.graphics.Rect;
import android.graphics.RectF;
import android.graphics.RenderNode;
import android.graphics.Shader;
import android.os.Build;
import android.os.Handler;
import android.os.Looper;
import android.util.AttributeSet;
import android.util.LruCache;
import android.view.View;
import android.view.animation.LinearInterpolator;

import androidx.annotation.RequiresApi;
import androidx.core.graphics.ColorUtils;

import com.google.android.material.color.MaterialColors;
import com.limelight.R;

import java.util.Objects;
import java.util.concurrent.Executor;
import java.util.concurrent.LinkedBlockingQueue;
import java.util.concurrent.ThreadPoolExecutor;
import java.util.concurrent.TimeUnit;

/**
 * The stage's art and the scrims that keep the words on it readable over any picture (client/design/README.md, "The stage in
 * numbers"). Wide art fills the end side over a blurred copy of itself and fades into the canvas; a game with only a cover, or with no
 * art at all, gives the blurred layer alone. It has no frame and no edge.
 *
 * <p>The blur is baked once per game on a worker thread at a few thousand pixels and drawn scaled up. A game's blur, picture and
 * scrims are painted once into a layer the GPU keeps ({@link Kept}), so at rest the view is one quad and in a fade it is two: five
 * layers over two thirds of the screen took a TV's GPU 20 ms of every frame. A new game cross-fades over {@code motion.ambient}; a
 * late picture never replaces a newer one.
 */
public final class StageArt extends View {
    /** The blur of the layer under the picture, and how far it reaches past the box so no edge of it shows. */
    private static final float BLUR_DP = 44f, OVERSCAN = .12f;
    private static final int THUMB = 96;
    private static final float TILE_STRENGTH = .8f, DAY_STRENGTH = .62f;
    /** How far the art goes on under the stage of a wide window. */
    public static final int BELOW_DP = 64;
    /** The scrim behind the words of a wide window: flat to here, gone there, in parts of the width. */
    private static final float WORDS_FLAT = .38f, WORDS_GONE = .84f, WORDS_EDGE = 1.16f;
    private static final float[] SMOOTH = {1f, .957f, .844f, .684f, .5f, .316f, .156f, .043f, 0f};

    private static final Executor WORKER = worker();
    private static final LruCache<String, Bitmap> AMBIENTS = new LruCache<>(24);

    private static Executor worker() {
        ThreadPoolExecutor pool = new ThreadPoolExecutor(1, 1, 20, TimeUnit.SECONDS, new LinkedBlockingQueue<>(), task -> {
            Thread thread = new Thread(task, "stage-art");
            thread.setDaemon(true);
            thread.setPriority(Thread.NORM_PRIORITY - 1);
            return thread;
        });
        pool.allowCoreThreadTimeOut(true);
        return pool;
    }

    /** One game's picture: the blurred layer, and the sharp one over it if the PC sent wide art. */
    private static final class Layer {
        final Bitmap ambient;
        final Bitmap picture;
        Shader masked;
        /** This game's finished stage from Android 10 on; null until it is drawn and after the box or its scrims changed. */
        Kept kept;

        Layer(Bitmap ambient, Bitmap picture) {
            this.ambient = ambient;
            this.picture = picture;
        }
    }

    /** A game's art under its scrims, painted once and kept by the GPU. It goes with its {@link Layer}, and its memory with the last draw. */
    @RequiresApi(Build.VERSION_CODES.Q)
    private static final class Kept {
        private final RenderNode node = new RenderNode("stage-art");

        Kept(StageArt art, Layer layer, int w, int h) {
            node.setPosition(0, 0, w, h);
            node.setUseCompositingLayer(true, null);
            Canvas canvas = node.beginRecording(w, h);
            try {
                art.draw(canvas, layer, w, h, 1f);
                art.drawScrims(canvas, w, h);
            } finally {
                node.endRecording();
            }
        }

        static void draw(Canvas canvas, StageArt art, Layer layer, float alpha) {
            // The platform empties a kept drawing when its window stops or its view is hidden.
            if (layer.kept == null || !layer.kept.node.hasDisplayList()) layer.kept = new Kept(art, layer, art.getWidth(), art.getHeight());
            layer.kept.node.setAlpha(alpha);
            canvas.drawRenderNode(layer.kept.node);
        }
    }

    private final Handler main = new Handler(Looper.getMainLooper());
    private final PageMetrics metrics;
    private final boolean phone;
    private final int canvasColor;
    private final boolean day;
    private final float words;
    private final float edge, underBar;
    private final Paint bitmap = new Paint(Paint.FILTER_BITMAP_FLAG | Paint.DITHER_FLAG);
    private final Paint sharp = new Paint(Paint.FILTER_BITMAP_FLAG | Paint.DITHER_FLAG);
    private final Paint startScrim = new Paint(Paint.DITHER_FLAG);
    private final Paint topScrim = new Paint(Paint.DITHER_FLAG);
    private final Paint bottomScrim = new Paint(Paint.DITHER_FLAG);
    private final Rect from = new Rect();
    private final RectF to = new RectF();
    private Layer now, before;
    private float shown = 1f;
    private ValueAnimator fade;
    private String wanted;
    private int topInset;
    private boolean bar = true;
    private float topReach;
    private boolean centered;

    /** Words in the middle need the scrim across the entire picture. */
    public void center() { centered = true; }

    public StageArt(Context context) {
        this(context, null);
    }

    public StageArt(Context context, AttributeSet attrs) {
        super(context, attrs);
        metrics = PageMetrics.of(context);
        phone = metrics.phone();
        AppTheme.Look look = AppTheme.look(context);
        day = look == AppTheme.Look.DAY;
        boolean contrast = look == AppTheme.Look.HIGH_CONTRAST;
        canvasColor = MaterialColors.getColor(context, R.attr.glassCanvas, Color.BLACK) | 0xFF000000;
        words = wordsStrength(look);
        edge = contrast ? .96f : day ? .86f : .80f;
        underBar = contrast ? .90f : day ? .74f : .66f;
        setImportantForAccessibility(IMPORTANT_FOR_ACCESSIBILITY_NO);
        setWillNotDraw(false);
    }

    /** How strongly the canvas covers the art behind the words: enough for 4.5:1 over a white picture at night, a black one by day. */
    static float wordsStrength(AppTheme.Look look) {
        return look == AppTheme.Look.HIGH_CONTRAST ? .94f : look == AppTheme.Look.DAY ? .84f : .74f;
    }

    /** The window's own top inset: the scrim behind the bar goes on above it. */
    public void setTopInset(int pixels) {
        if (topInset == pixels) return;
        topInset = pixels;
        shade(getWidth(), getHeight());
        invalidate();
    }

    /**
     * Whether the page has a bar over the art, as most do. Without one the picture reaches the window's edge, and only the top inset,
     * the status bar's clock, is shaded.
     */
    void setBar(boolean shown) {
        if (bar == shown) return;
        bar = shown;
        shade(getWidth(), getHeight());
        invalidate();
    }

    @Override
    public boolean hasOverlappingRendering() {
        return false;
    }

    /**
     * Shows a game's art. {@code key} names the picture: asked again with the same one it does nothing. With neither {@code wide}
     * nor {@code cover} the title's tile gives its hue.
     */
    public void show(String key, Bitmap wide, Bitmap cover, String title, boolean animate) {
        if (Objects.equals(wanted, key)) return;
        wanted = key;
        // The bake depends on the box's shape, which is the same for every window of a form, and on the look.
        String bakeKey = key + "|" + metrics.form + metrics.large + "|" + canvasColor + day;
        Bitmap ready = AMBIENTS.get(bakeKey);
        if (ready != null) {
            swap(new Layer(ready, wide), animate);
            return;
        }
        boolean tile = wide == null && cover == null;
        Bitmap source = wide != null ? wide : cover != null ? cover : NoArtTile.ambientSource(getContext(), title);
        float strength = (day ? DAY_STRENGTH : 1f) * (tile ? TILE_STRENGTH : 1f);
        int[] size = thumb();
        float sigma = BLUR_DP * size[0] / boxWidthDp();
        WORKER.execute(() -> {
            Bitmap baked;
            try {
                baked = BackdropBlur.ambient(source, canvasColor, size[0], size[1], sigma, strength);
            } catch (RuntimeException | OutOfMemoryError e) {
                com.limelight.LimeLog.warning("No ambient for the stage: " + e);
                // The last game's picture must not stand behind this one's name.
                main.post(() -> {
                    if (key.equals(wanted)) swap(null, animate);
                });
                return;
            }
            main.post(() -> {
                AMBIENTS.put(bakeKey, baked);
                if (key.equals(wanted)) swap(new Layer(baked, wide), animate);
            });
        });
    }

    /** The plain canvas: nothing to show, or the player turned Home's artwork off. */
    public void clear(boolean animate) {
        if (wanted == null && now == null) return;
        wanted = null;
        swap(null, animate);
    }

    /** What the view shows or is about to: for tests and for the page that asks twice. */
    public String shown() {
        return wanted;
    }

    boolean hasPicture() {
        return now != null && now.picture != null;
    }

    private float boxWidthDp() {
        return Math.max(1, getResources().getConfiguration().screenWidthDp);
    }

    private int[] thumb() {
        float height = phone ? metrics.stage : metrics.stage + BELOW_DP;
        float aspect = boxWidthDp() / height;
        return aspect >= 1f ? new int[] {THUMB, Math.max(8, Math.round(THUMB / aspect))}
                : new int[] {Math.max(8, Math.round(THUMB * aspect)), THUMB};
    }

    private void swap(Layer next, boolean animate) {
        if (fade != null) fade.cancel();
        boolean moves = animate && isShown() && Motion.canAnimate(getContext());
        before = moves ? now : null;
        now = next;
        shown = moves ? 0f : 1f;
        invalidate();
        if (!moves) return;
        fade = ValueAnimator.ofFloat(0f, 1f);
        fade.setDuration(getResources().getInteger(R.integer.nj_motion_ambient_ms));
        fade.setInterpolator(new LinearInterpolator());
        fade.addUpdateListener(value -> {
            shown = (float) value.getAnimatedValue();
            invalidate();
        });
        fade.addListener(new AnimatorListenerAdapter() {
            @Override public void onAnimationEnd(Animator animation) {
                if (fade != animation) return;
                fade = null;
                before = null;
                shown = 1f;
                invalidate();
            }
        });
        fade.start();
    }

    @Override
    protected void onDetachedFromWindow() {
        if (fade != null) fade.cancel();
        fade = null;
        before = null;
        shown = 1f;
        super.onDetachedFromWindow();
    }

    @Override
    protected void onSizeChanged(int w, int h, int oldW, int oldH) {
        super.onSizeChanged(w, h, oldW, oldH);
        if (now != null) now.masked = null;
        if (before != null) before.masked = null;
        shade(w, h);
    }

    private int veil(float alpha) {
        return ColorUtils.setAlphaComponent(canvasColor, Math.round(255 * Math.max(0f, Math.min(1f, alpha))));
    }

    /** The scrims, shaded once for each size. */
    private void shade(int w, int h) {
        if (now != null) now.kept = null;
        if (before != null) before.kept = null;
        if (w <= 0 || h <= 0) return;
        float inset = topInset;
        float[] at = !bar ? new float[] {0, 12, 24} : phone ? new float[] {0, 34, 72, 112} : new float[] {0, 48, 84, 118, 150};
        float[] alpha = !bar ? new float[] {underBar, .22f, 0f} : phone ? new float[] {edge, .62f, .22f, 0f}
                : new float[] {edge, underBar, .34f, .10f, 0f};
        topReach = inset + metrics.px(at[at.length - 1]);
        float[] stops = new float[at.length + 1];
        int[] colors = new int[at.length + 1];
        colors[0] = veil(bar ? edge : underBar);
        for (int i = 0; i < at.length; i++) {
            stops[i + 1] = (inset + metrics.px(at[i])) / topReach;
            colors[i + 1] = veil(alpha[i]);
        }
        topScrim.setShader(new LinearGradient(0, 0, 0, topReach, colors, stops, Shader.TileMode.CLAMP));

        float[] up = phone ? new float[] {0f, .14f, .28f, .44f} : new float[] {0f, .07f, .15f, .25f, .36f, .48f};
        float[] solid = phone ? new float[] {1f, .72f, .28f, 0f} : new float[] {1f, .95f, .76f, .42f, .14f, 0f};
        int[] ground = new int[up.length];
        for (int i = 0; i < up.length; i++) ground[i] = veil(solid[i]);
        bottomScrim.setShader(new LinearGradient(0, h, 0, 0, ground, up, Shader.TileMode.CLAMP));

        if (phone) return;
        int steps = SMOOTH.length;
        float[] across = new float[steps + 1];
        int[] side = new int[steps + 1];
        side[0] = veil(words * WORDS_EDGE);
        for (int i = 0; i < steps; i++) {
            across[i + 1] = WORDS_FLAT + (WORDS_GONE - WORDS_FLAT) * i / (steps - 1);
            side[i + 1] = veil(words * SMOOTH[i]);
        }
        boolean rtl = getLayoutDirection() == LAYOUT_DIRECTION_RTL;
        startScrim.setShader(new LinearGradient(rtl ? w : 0, 0, rtl ? 0 : w, 0, side, across, Shader.TileMode.CLAMP));
    }

    @Override
    public void onRtlPropertiesChanged(int layoutDirection) {
        super.onRtlPropertiesChanged(layoutDirection);
        if (now != null) now.masked = null;
        shade(getWidth(), getHeight());
    }

    @Override
    protected void onDraw(Canvas canvas) {
        int w = getWidth(), h = getHeight();
        if (w == 0 || h == 0 || (now == null && before == null)) return;
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.Q && canvas.isHardwareAccelerated()) {
            if (before != null) Kept.draw(canvas, this, before, 1f);
            if (now != null) Kept.draw(canvas, this, now, shown);
            else canvas.drawColor(veil(shown));
            return;
        }
        if (before != null) draw(canvas, before, w, h, 1f);
        if (now != null) draw(canvas, now, w, h, shown);
        // Fading out to the plain canvas: the old layer sinks into it.
        else canvas.drawColor(veil(shown));
        drawScrims(canvas, w, h);
    }

    private void drawScrims(Canvas canvas, int w, int h) {
        if (centered) canvas.drawColor(veil(.62f));
        else if (!phone) canvas.drawRect(0, 0, w, h, startScrim);
        if (bar || topInset > 0) canvas.drawRect(0, 0, w, Math.min(h, topReach), topScrim);
        canvas.drawRect(0, h * (phone ? .56f : .52f), w, h, bottomScrim);
    }

    private void draw(Canvas canvas, Layer layer, int w, int h, float alpha) {
        int a = Math.round(255 * alpha);
        if (a == 0) return;
        from.set(0, 0, layer.ambient.getWidth(), layer.ambient.getHeight());
        to.set(-w * OVERSCAN, -h * OVERSCAN, w * (1 + OVERSCAN), h * (1 + OVERSCAN));
        bitmap.setAlpha(a);
        int saved = canvas.save();
        canvas.clipRect(0, 0, w, h);
        canvas.drawBitmap(layer.ambient, from, to, bitmap);
        canvas.restoreToCount(saved);
        if (layer.picture == null || layer.picture.isRecycled()) return;
        if (centered) {
            float scale = Math.max((float) w / layer.picture.getWidth(), (float) h / layer.picture.getHeight());
            float x = (w - layer.picture.getWidth() * scale) / 2, y = (h - layer.picture.getHeight() * scale) / 2;
            to.set(x, y, w - x, h - y);
            canvas.drawBitmap(layer.picture, null, to, bitmap);
            return;
        }
        if (layer.masked == null) layer.masked = masked(layer.picture, w, h);
        sharp.setShader(layer.masked);
        sharp.setAlpha(a);
        canvas.drawRect(pictureLeft(w, h), 0, pictureLeft(w, h) + pictureWidth(w, h), h, sharp);
    }

    /** On a wide window the picture stands at the end side: 80% of the width, or twice its own height if that is more. */
    private float pictureWidth(int w, int h) {
        return phone || centered ? w : Math.min(w, Math.max(w * .8f, h * 2f));
    }

    private float pictureLeft(int w, int h) {
        return getLayoutDirection() == LAYOUT_DIRECTION_RTL ? 0 : w - pictureWidth(w, h);
    }

    /** The picture filling its place, cropped around its middle; on a wide window its start edge fades in over a third of it. */
    private Shader masked(Bitmap picture, int w, int h) {
        float width = pictureWidth(w, h), left = pictureLeft(w, h);
        float scale = Math.max(width / picture.getWidth(), (float) h / picture.getHeight());
        float x = phone ? .74f : .50f, y = phone ? .50f : .42f;
        Matrix place = new Matrix();
        place.setScale(scale, scale);
        place.postTranslate(left + (width - picture.getWidth() * scale) * x, (h - picture.getHeight() * scale) * y);
        BitmapShader art = new BitmapShader(picture, Shader.TileMode.CLAMP, Shader.TileMode.CLAMP);
        art.setLocalMatrix(place);
        if (phone) return art;
        // Since Android 12 a ComposeShader leaves the paint's filter out, and art drawn larger than it is gets steps.
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU) art.setFilterMode(BitmapShader.FILTER_MODE_LINEAR);
        boolean rtl = getLayoutDirection() == LAYOUT_DIRECTION_RTL;
        float start = rtl ? left + width : left, full = rtl ? left + width * .66f : left + width * .34f;
        LinearGradient mask = new LinearGradient(start, 0, full, 0, 0x00FFFFFF, 0xFFFFFFFF, Shader.TileMode.CLAMP);
        return new ComposeShader(art, mask, PorterDuff.Mode.DST_IN);
    }
}

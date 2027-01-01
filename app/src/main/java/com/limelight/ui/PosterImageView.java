package com.limelight.ui;

import android.content.Context;
import android.graphics.Bitmap;
import android.graphics.Canvas;
import android.graphics.PixelFormat;
import android.graphics.drawable.Drawable;
import android.util.AttributeSet;

import androidx.appcompat.widget.AppCompatImageView;

/**
 * A game's cover in its frame. Whatever shape the art has, it is cropped to fill the frame, centred (see {@link ArtFit}).
 */
public class PosterImageView extends AppCompatImageView {
    private int placeholder;
    private boolean whole;
    /** A single cover may fill both a square and a wide frame, also on differently coloured pages. */
    private record Fill(int across, int down, int canvas) {}
    private static final class Blur {
        Bitmap image;
        java.util.Set<PosterImageView> waiting = java.util.Collections.newSetFromMap(new java.util.WeakHashMap<>());
    }
    private static final java.util.Map<Bitmap, java.util.Map<Fill, Blur>> BEHIND = new java.util.WeakHashMap<>();
    private static final java.util.concurrent.Executor WORKER = worker();
    private static final android.os.Handler MAIN = new android.os.Handler(android.os.Looper.getMainLooper());
    private static final int BEHIND_LONG = 24;
    private Fill fill;
    private final android.graphics.Paint soft = new android.graphics.Paint(android.graphics.Paint.FILTER_BITMAP_FLAG | android.graphics.Paint.DITHER_FLAG);

    private static java.util.concurrent.Executor worker() {
        java.util.concurrent.ThreadPoolExecutor pool = new java.util.concurrent.ThreadPoolExecutor(1, 1, 15, java.util.concurrent.TimeUnit.SECONDS,
                new java.util.concurrent.LinkedBlockingQueue<>(), task -> new Thread(task, "cover-behind"));
        pool.allowCoreThreadTimeOut(true);
        return pool;
    }

    /**
     * A square or a wide frame shows a tall cover whole, over a blurred copy of itself. Games print their names at a cover's top or foot,
     * and a cut would go through them.
     */
    public void showWhole() {
        whole = true;
    }

    /** The cover while it is taller than its frame and has to stand whole in it, else null. */
    private Bitmap tall() {
        Drawable art = getDrawable();
        if (!whole || !(art instanceof android.graphics.drawable.BitmapDrawable) || getScaleType() != ScaleType.CENTER_CROP || getWidth() == 0) return null;
        Bitmap cover = ((android.graphics.drawable.BitmapDrawable) art).getBitmap();
        // A cover a little off its frame's shape is cropped by a few pixels as everywhere.
        return cover == null || (long) cover.getHeight() * getWidth() < 1.15f * cover.getWidth() * getHeight() ? null : cover;
    }

    @Override protected void onSizeChanged(int w, int h, int oldw, int oldh) {
        super.onSizeChanged(w, h, oldw, oldh);
        fill = null;
    }

    private Bitmap behind(Bitmap cover) {
        if (fill == null) {
            int w = getWidth(), h = getHeight();
            int canvas = com.google.android.material.color.MaterialColors.getColor(this, com.limelight.R.attr.glassCanvas, 0xFF000000);
            fill = new Fill(w >= h ? BEHIND_LONG : Math.max(4, BEHIND_LONG * w / h),
                    w >= h ? Math.max(4, BEHIND_LONG * h / w) : BEHIND_LONG, canvas);
        }
        java.util.Map<Fill, Blur> variants = BEHIND.computeIfAbsent(cover, key -> new java.util.HashMap<>());
        Blur ready = variants.get(fill);
        if (ready != null) {
            if (ready.waiting != null) ready.waiting.add(this);
            return ready.image;
        }
        Blur blur = new Blur();
        blur.waiting.add(this);
        variants.put(fill, blur);
        Fill size = fill;
        WORKER.execute(() -> {
            try {
                Bitmap blurred = BackdropBlur.ambient(cover, size.canvas(), size.across(), size.down(), 3f, .72f);
                MAIN.post(() -> {
                    blur.image = blurred;
                    for (PosterImageView view : blur.waiting) view.invalidate();
                    blur.waiting = null;
                });
            } catch (RuntimeException | OutOfMemoryError unavailable) {
                // The covers stand on their plain tiles.
                MAIN.post(() -> blur.waiting = null);
            }
        });
        return null;
    }

    public PosterImageView(Context context) {
        super(context);
    }

    public PosterImageView(Context context, AttributeSet attrs) {
        super(context, attrs);
    }

    public PosterImageView(Context context, AttributeSet attrs, int defStyleAttr) {
        super(context, attrs, defStyleAttr);
    }

    /** A colour for this view to fill with when no opaque art covers it: never painted under art that hides it. */
    public void setPlaceholder(int color) {
        placeholder = color;
        invalidate();
    }

    /** Whether the placeholder has to be painted under what is showing now. */
    boolean needsPlaceholder() {
        if (placeholder == 0) return false;
        Drawable art = getDrawable();
        return art == null || getScaleType() != ScaleType.CENTER_CROP && getScaleType() != ScaleType.MATRIX
                || art.getOpacity() != PixelFormat.OPAQUE;
    }

    @Override
    protected void onDraw(Canvas canvas) {
        if (needsPlaceholder()) canvas.drawColor(placeholder);
        Bitmap cover = tall();
        if (cover == null) {
            sidesOf = null;
            sides = null;
            super.onDraw(canvas);
            return;
        }
        Bitmap back = behind(cover);
        android.graphics.RectF at = new android.graphics.RectF(0, 0, getWidth(), getHeight());
        soft.setColorFilter(getColorFilter());
        float wide = (float) getHeight() * cover.getWidth() / cover.getHeight();
        if (back == null) {
            at.inset((getWidth() - wide) / 2, 0);
            canvas.drawBitmap(cover, null, at, soft);
            return;
        }
        canvas.drawBitmap(back, null, at, soft);
        at.inset((getWidth() - wide) / 2, 0);
        faded.setShader(softSides(cover, at));
        faded.setColorFilter(getColorFilter());
        canvas.drawRect(at, faded);
    }

    /** The part of a whole cover at each side that fades into what is behind it. */
    private static final float SIDE = .07f;
    private final android.graphics.Paint faded = new android.graphics.Paint(android.graphics.Paint.FILTER_BITMAP_FLAG | android.graphics.Paint.DITHER_FLAG);
    private android.graphics.Shader sides;
    private Bitmap sidesOf;
    private final android.graphics.RectF sidesAt = new android.graphics.RectF();

    private android.graphics.Shader softSides(Bitmap cover, android.graphics.RectF at) {
        if (sidesOf == cover && sidesAt.equals(at)) return sides;
        android.graphics.BitmapShader art = new android.graphics.BitmapShader(cover, android.graphics.Shader.TileMode.CLAMP, android.graphics.Shader.TileMode.CLAMP);
        android.graphics.Matrix fit = new android.graphics.Matrix();
        fit.setRectToRect(new android.graphics.RectF(0, 0, cover.getWidth(), cover.getHeight()), at, android.graphics.Matrix.ScaleToFit.FILL);
        art.setLocalMatrix(fit);
        android.graphics.LinearGradient ends = new android.graphics.LinearGradient(at.left, 0, at.right, 0, new int[] {0, 0xff000000, 0xff000000, 0},
                new float[] {0, SIDE, 1 - SIDE, 1}, android.graphics.Shader.TileMode.CLAMP);
        sides = new android.graphics.ComposeShader(art, ends, android.graphics.PorterDuff.Mode.DST_IN);
        sidesOf = cover;
        sidesAt.set(at);
        return sides;
    }

    /** Shows a decoded cover, cropped to fill the frame. */
    public void setArt(Bitmap art) {
        ArtFit.show(this, art);
    }
}

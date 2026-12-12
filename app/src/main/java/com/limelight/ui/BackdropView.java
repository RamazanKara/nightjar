package com.limelight.ui;

import android.animation.Animator;
import android.animation.AnimatorListenerAdapter;
import android.animation.AnimatorSet;
import android.animation.ObjectAnimator;
import android.content.Context;
import android.graphics.Bitmap;
import android.graphics.LightingColorFilter;
import android.os.Handler;
import android.os.Looper;
import android.util.AttributeSet;
import android.util.LruCache;
import android.view.View;
import android.view.animation.LinearInterpolator;
import android.widget.FrameLayout;
import android.widget.ImageView;

import java.util.concurrent.Executor;
import java.util.concurrent.LinkedBlockingQueue;
import java.util.concurrent.ThreadPoolExecutor;
import java.util.concurrent.TimeUnit;

/**
 * The ambient behind a screen: the game in focus, its cover baked by {@link BackdropBlur}, full bleed. Two ImageViews
 * take turns, so a change is a crossfade over {@code motion.ambient.ms}. A vertical gradient to the screen's canvas is
 * baked into the bitmaps they show, so resting costs one opaque full-screen draw; it is painted over them only when the
 * view's size was not known at the bake, or with a dim, which goes over the art and not the canvas.
 *
 * <p>It is asked for a backdrop with {@link #focus} on every selection change and only acts on the last ask: the
 * change starts {@link #SETTLE_MS} after the selection settles, {@link #FAST_SETTLE_MS} while a key is held, so a run
 * across the library costs one change and no work per key repeat. Thumbnails are built on a worker thread and kept in
 * a small LruCache. With Reduce motion the new backdrop is swapped in at once.
 *
 * <p>It lays itself out over the whole window, under the safe-area padding and the TV overscan of its parents.
 *
 * <p>The last backdrop shown on any screen is kept (a 96 px thumbnail), so the next screen that is about the same
 * game, such as its game page opened from Home, can open on the same picture with {@link #adopt} instead of fading
 * in from the canvas.
 */
public class BackdropView extends FrameLayout {
    /** A backdrop starts changing this long after the last request. */
    public static final long SETTLE_MS = 90;
    /** And this long while the selection is moving fast (a held key). */
    public static final long FAST_SETTLE_MS = 250;
    static final long FADE_MS = 180;
    static final long FIRST_FADE_MS = 180;
    private static final int CACHE_ENTRIES = 48;
    private static final LinearInterpolator LINEAR = new LinearInterpolator();

    private static final Executor WORKER = worker();
    /** The cache key and thumbnail of the backdrop the last screen showed, for {@link #adopt}. Main thread only. */
    private static String handoffKey;
    private static Bitmap handoffBitmap;

    private final ImageView back;
    private final ImageView front;
    private final LruCache<String, Baked> cache = new LruCache<>(CACHE_ENTRIES);
    private final Handler handler = new Handler(Looper.getMainLooper());
    private Executor executor = WORKER;

    private int canvas = 0xFF050608;
    private String wantedKey;
    private Bitmap wantedCover;
    private boolean wantedNoArt;
    private String shownKey;
    private boolean day;
    private boolean portrait;
    private android.graphics.Paint fadePaint;
    private int[] fadeColors;
    private float[] fadeStops;
    private AmbientListener ambientListener;
    private CoverListener coverListener;
    private final android.view.ViewTreeObserver.OnGlobalLayoutListener aligner = this::align;
    private int request;
    private int changes;
    private Baked shown;
    private Baked incoming;
    private boolean dimmed;
    private AnimatorSet transition;
    private Runnable onCovered;
    private final Runnable apply = this::applyWanted;

    public BackdropView(Context context) {
        this(context, null);
    }

    public BackdropView(Context context, AttributeSet attrs) {
        super(context, attrs);
        back = newLayer();
        front = newLayer();
        front.setVisibility(GONE);
        setFocusable(false);
        setImportantForAccessibility(IMPORTANT_FOR_ACCESSIBILITY_NO);
    }

    /** An ambient: as the bake made it, which is what glass samples, and as the layers show it. */
    private static final class Baked {
        final Bitmap raw;
        final Bitmap show;
        final int forWidth;
        final int forHeight;

        Baked(Bitmap raw, Bitmap show, int forWidth, int forHeight) {
            this.raw = raw;
            this.show = show;
            this.forWidth = forWidth;
            this.forHeight = forHeight;
        }

        boolean hasFade() {
            return show != raw;
        }
    }

    private ImageView newLayer() {
        ImageView layer = new ImageView(getContext());
        layer.setScaleType(ImageView.ScaleType.CENTER_CROP);
        layer.setImportantForAccessibility(IMPORTANT_FOR_ACCESSIBILITY_NO);
        addView(layer, new LayoutParams(LayoutParams.MATCH_PARENT, LayoutParams.MATCH_PARENT));
        return layer;
    }

    private static Executor worker() {
        ThreadPoolExecutor pool = new ThreadPoolExecutor(1, 1, 5, TimeUnit.SECONDS, new LinkedBlockingQueue<>(), runnable -> {
            Thread thread = new Thread(runnable, "backdrop-blur");
            thread.setDaemon(true);
            thread.setPriority(Thread.MIN_PRIORITY);
            return thread;
        });
        pool.allowCoreThreadTimeOut(true);
        return pool;
    }

    /** The screen's own colour: a game with no art gets it, and the blur fades into it. */
    public void setCanvasColor(int color) {
        int opaque = color | 0xFF000000;
        if (canvas == opaque) return;
        canvas = opaque;
        cache.evictAll();
        if (shownKey != null) {
            shownKey = null;
            applyWanted();
        }
    }

    /** Which bake this screen wants: day or night, and portrait for a tall window. */
    public void setBake(boolean day, boolean portrait) {
        if (this.day == day && this.portrait == portrait) return;
        this.day = day;
        this.portrait = portrait;
        // A window that turned keeps no ambient baked for the other shape: the shown game is baked again for this one.
        cache.evictAll();
        if (shownKey != null) {
            shownKey = null;
            applyWanted();
        }
    }

    /**
     * The fade to the canvas colour over the art: at each fraction of the height, how much of {@code color} shows.
     * It reaches the foot of the window, where lists and glass sit on it.
     */
    public void setFade(int color, float[] stops, float[] alphas) {
        int[] nextColors = new int[stops.length];
        for (int i = 0; i < stops.length; i++) {
            nextColors[i] = (Math.round(alphas[i] * 255f) << 24) | (color & 0xFFFFFF);
        }
        boolean changed = !java.util.Arrays.equals(fadeColors, nextColors)
                || !java.util.Arrays.equals(fadeStops, stops);
        fadeColors = nextColors;
        fadeStops = stops;
        if (fadePaint == null) fadePaint = new android.graphics.Paint();
        fadePaint.setShader(null);
        setWillNotDraw(false);
        invalidate();
        if (changed) {
            cache.evictAll();
            if (shownKey != null) {
                shownKey = null;
                applyWanted();
            }
        }
    }

    @Override
    protected void onSizeChanged(int w, int h, int oldw, int oldh) {
        super.onSizeChanged(w, h, oldw, oldh);
        if (fadePaint != null) fadePaint.setShader(null);
        // Rare, and few pixels: rebaked right here, so the fade never lands in the wrong place.
        if (shown != null && transition == null && (shown.forWidth != w || shown.forHeight != h)) {
            shown = bakeFor(shown.raw, w, h, fadeColors, fadeStops, dimmed);
            back.setImageBitmap(shown.show);
        }
    }

    /** The fade goes into the bitmap when there is one, the size is known and no dim has to stay under it. */
    private static Baked bakeFor(Bitmap raw, int w, int h, int[] colors, float[] stops, boolean dimmed) {
        boolean bake = colors != null && w > 0 && h > 0 && !dimmed;
        return new Baked(raw, bake ? BackdropBlur.faded(raw, colors, stops, w, h) : raw, w, h);
    }

    /** Whether the fade still has to be painted over the layers; for tests too. */
    boolean paintsFade() {
        return fadePaint != null && (shown == null ? incoming != null && !incoming.hasFade() : !shown.hasFade());
    }

    @Override
    protected void dispatchDraw(android.graphics.Canvas canvas) {
        super.dispatchDraw(canvas);
        if (!paintsFade() || getHeight() == 0) return;
        if (fadePaint.getShader() == null) {
            fadePaint.setShader(new android.graphics.LinearGradient(0, 0, 0, getHeight(), fadeColors, fadeStops,
                    android.graphics.Shader.TileMode.CLAMP));
        }
        canvas.drawRect(0, 0, getWidth(), getHeight(), fadePaint);
    }

    /** Told each new ambient as its fade starts, for the glass that samples it. */
    public interface AmbientListener {
        void onAmbient(Bitmap ambient, boolean animate);
    }

    public void setAmbientListener(AmbientListener listener) {
        ambientListener = listener;
        if (listener != null && shown != null) listener.onAmbient(shown.raw, false);
    }

    /** Told the cover each ambient is made of as its fade starts, for art that changes in the same step. */
    public interface CoverListener {
        /**
         * {@code key} is what {@link #focus} was asked for. {@code cover} is null for the plain canvas, and for a game whose
         * cover is still loading: the ambient stays as it is then, but no other game's picture should.
         */
        void onCover(String key, Bitmap cover, boolean animate);
    }

    public void setCoverListener(CoverListener listener) {
        coverListener = listener;
    }

    /** High contrast dims the backdrop further, as a multiply on the layers, not another layer on top. */
    public void setDim(float brightness) {
        LightingColorFilter filter = brightness >= 1f ? null : new LightingColorFilter(
                0xFF000000 | (Math.round(brightness * 255) * 0x010101), 0);
        back.setColorFilter(filter);
        front.setColorFilter(filter);
        boolean nextDim = filter != null;
        if (dimmed != nextDim) {
            dimmed = nextDim;
            cache.evictAll();
            if (shownKey != null) {
                shownKey = null;
                applyWanted();
            }
        }
    }

    /** Called once, when the backdrop first covers the whole window, so the window's own background can go. */
    public void setOnCovered(Runnable onCovered) {
        this.onCovered = onCovered;
    }

    /** For tests: runs the blur in the caller's thread. */
    void setWorker(Executor executor) {
        this.executor = executor;
    }

    /** How many times the backdrop has started to change. */
    int changeCount() {
        return changes;
    }

    /** A game whose art is {@code cover}, or none when the cover is null: the plain canvas. */
    public void focus(String key, Bitmap cover, boolean fast) {
        focus(key, cover, cover == null, fast);
    }

    /**
     * The backdrop of this game, from this cover. A null cover that is not {@code noArt} is one still loading: the
     * backdrop stays as it is, and is asked again when the cover arrives. {@code noArt} with no cover shows the plain
     * canvas. Takes effect {@link #SETTLE_MS} after the last call, or {@link #FAST_SETTLE_MS} when {@code fast}.
     */
    public void focus(String key, Bitmap cover, boolean noArt, boolean fast) {
        focus(key, cover, noArt, null, fast);
    }

    /**
     * Like {@link #focus(String, Bitmap, boolean, boolean)} for a game called {@code title}: with no art its tile's gradient
     * is what the blur reads, where a cover would give the ambient.
     */
    public void focus(String key, Bitmap cover, boolean noArt, String title, boolean fast) {
        if (cover == null && noArt && title != null) cover = NoArtTile.ambientSource(getContext(), title);
        wantedKey = key;
        wantedCover = cover;
        wantedNoArt = noArt;
        handler.removeCallbacks(apply);
        handler.postDelayed(apply, fast ? FAST_SETTLE_MS : SETTLE_MS);
    }

    /**
     * Shows at once, with no fade, the backdrop the last screen showed for {@code key}, when that is what it showed.
     * A later {@link #focus} with the same key and cover then changes nothing.
     *
     * @return false when the last backdrop was of something else, and this one stays as it is
     */
    public boolean adopt(String key) {
        String last = handoffKey;
        Bitmap bitmap = handoffBitmap;
        if (key == null || last == null || bitmap == null || !last.startsWith(key + "@")) return false;
        handler.removeCallbacks(apply);
        endTransition();
        int w = getWidth();
        int h = getHeight();
        Baked baked = bakeFor(bitmap, w, h, fadeColors, fadeStops, dimmed);
        if (w > 0 && h > 0) cache.put(last, baked);
        shownKey = last;
        back.setImageBitmap(baked.show);
        shown = baked;
        if (ambientListener != null) ambientListener.onAmbient(bitmap, false);
        covered();
        return true;
    }

    /** For tests: forgets the backdrop the last screen showed. */
    static void clearHandoff() {
        handoffKey = null;
        handoffBitmap = null;
    }

    private void applyWanted() {
        if (wantedCover == null && !wantedNoArt) {
            // Still loading: keep what is shown rather than flashing the canvas, and drop a blur that is in flight.
            request++;
            if (coverListener != null && wantedKey != null) {
                coverListener.onCover(wantedKey, null, !Motion.reduced(getContext()) && getWindowToken() != null);
            }
            return;
        }
        int w = getWidth();
        int h = getHeight();
        String asked = wantedKey;
        String key = cacheKey(asked, wantedCover);
        // Every call invalidates what is in flight, also when the wanted game is the one already shown.
        int id = ++request;
        if (key.equals(shownKey)) {
            // The cover can be unchanged while separate wide art has arrived on the game page.
            if (coverListener != null) coverListener.onCover(asked, wantedCover, false);
            return;
        }
        Baked cached = cache.get(key);
        if (cached != null && cached.forWidth == w && cached.forHeight == h) {
            display(key, cached, asked, wantedCover);
            return;
        }
        Bitmap cover = wantedCover;
        boolean bakeDay = day;
        boolean bakePortrait = portrait;
        int[] colors = fadeColors;
        float[] stops = fadeStops;
        boolean dim = dimmed;
        executor.execute(() -> {
            Bitmap raw = cached != null ? cached.raw : BackdropBlur.make(cover, canvas, bakeDay, bakePortrait);
            Baked made = bakeFor(raw, w, h, colors, stops, dim);
            handler.post(() -> {
                int nowW = getWidth();
                int nowH = getHeight();
                Baked toShow = made;
                // The view may have resized while this bake ran on the worker: rebake the fade
                // for the current size instead of resting on the stale-size bake.
                if (nowW > 0 && nowH > 0 && (made.forWidth != nowW || made.forHeight != nowH)) {
                    toShow = bakeFor(made.raw, nowW, nowH, colors, stops, dim);
                }
                if (nowW > 0 && nowH > 0 && toShow.forWidth == nowW && toShow.forHeight == nowH) {
                    cache.put(key, toShow);
                }
                // A newer request, even one still waiting out its settle time, has the say.
                if (id == request) display(key, toShow, asked, cover);
            });
        });
    }

    private static String cacheKey(String key, Bitmap cover) {
        return cover == null ? key + "@canvas" : key + "@" + System.identityHashCode(cover);
    }

    private void display(String key, Baked baked, String asked, Bitmap cover) {
        shownKey = key;
        handoffKey = key;
        handoffBitmap = baked.raw;
        changes++;
        endTransition();
        boolean cut = Motion.reduced(getContext()) || getWindowToken() == null;
        if (ambientListener != null) ambientListener.onAmbient(baked.raw, !cut);
        if (coverListener != null) coverListener.onCover(asked, cover, !cut);
        if (cut) {
            back.setImageBitmap(baked.show);
            shown = baked;
            covered();
            return;
        }
        boolean first = shown == null;
        incoming = baked;
        front.setImageBitmap(baked.show);
        front.setAlpha(0f);
        front.setVisibility(VISIBLE);
        ObjectAnimator fade = ObjectAnimator.ofFloat(front, View.ALPHA, 0f, 1f);
        fade.setDuration(first ? FIRST_FADE_MS : FADE_MS);
        fade.setInterpolator(LINEAR);
        AnimatorSet set = new AnimatorSet();
        set.play(fade);
        transition = set;
        set.addListener(new AnimatorListenerAdapter() {
            private boolean cancelled;

            @Override public void onAnimationCancel(Animator animation) {
                cancelled = true;
            }

            @Override public void onAnimationEnd(Animator animation) {
                if (cancelled) return;
                transition = null;
                commit(baked);
            }
        });
        set.start();
    }

    /** The incoming layer becomes the resting one, and the front layer is free for the next change. */
    private void commit(Baked baked) {
        // A resize during the fade leaves the incoming bake sized for the old view
        // (onSizeChanged skips a live transition): rebake the fade for the current size as
        // it comes to rest.
        Baked resting = baked;
        int w = getWidth();
        int h = getHeight();
        if (w > 0 && h > 0 && (baked.forWidth != w || baked.forHeight != h)) {
            resting = bakeFor(baked.raw, w, h, fadeColors, fadeStops, dimmed);
        }
        back.setImageBitmap(resting.show);
        shown = resting;
        incoming = null;
        front.setVisibility(GONE);
        front.setImageDrawable(null);
        covered();
    }

    /** A change that is cut short by the next one lands where it is headed, so the next fade starts from a whole picture. */
    private void endTransition() {
        if (transition == null) return;
        AnimatorSet running = transition;
        transition = null;
        running.cancel();
        if (incoming != null) {
            commit(incoming);
        } else {
            front.setVisibility(GONE);
        }
    }

    private void covered() {
        Runnable callback = onCovered;
        onCovered = null;
        if (callback != null) callback.run();
    }

    @Override
    protected void onAttachedToWindow() {
        super.onAttachedToWindow();
        getViewTreeObserver().addOnGlobalLayoutListener(aligner);
    }

    @Override
    protected void onDetachedFromWindow() {
        super.onDetachedFromWindow();
        getViewTreeObserver().removeOnGlobalLayoutListener(aligner);
        handler.removeCallbacks(apply);
        request++;
        endTransition();
    }

    @Override
    protected void onMeasure(int widthMeasureSpec, int heightMeasureSpec) {
        View root = getRootView();
        if (root != this && root.getWidth() > 0 && root.getHeight() > 0) {
            widthMeasureSpec = MeasureSpec.makeMeasureSpec(root.getWidth(), MeasureSpec.EXACTLY);
            heightMeasureSpec = MeasureSpec.makeMeasureSpec(root.getHeight(), MeasureSpec.EXACTLY);
        }
        super.onMeasure(widthMeasureSpec, heightMeasureSpec);
    }

    @Override
    protected void onLayout(boolean changed, int left, int top, int right, int bottom) {
        super.onLayout(changed, left, top, right, bottom);
        align();
    }

    /**
     * Shifts to the window's corner, whatever padding the parents add for cutouts and the TV's overscan. A parent's
     * padding can change without this view being laid out again (the safe area arrives after the first pass), and the
     * root can still be unmeasured at the first measure, so this also runs after every layout pass of the window.
     */
    private void align() {
        View root = getRootView();
        if (root != this && root.getWidth() > 0 && root.getHeight() > 0
                && (getWidth() != root.getWidth() || getHeight() != root.getHeight())) {
            requestLayout();
        }
        int[] at = new int[2];
        getLocationInWindow(at);
        if (at[0] != 0) setTranslationX(getTranslationX() - at[0]);
        if (at[1] != 0) setTranslationY(getTranslationY() - at[1]);
    }
}

package com.limelight.console;

import android.animation.Animator;
import android.animation.AnimatorListenerAdapter;
import android.animation.ValueAnimator;
import android.app.Activity;
import android.graphics.Bitmap;
import android.graphics.BitmapShader;
import android.graphics.Canvas;
import android.graphics.ColorFilter;
import android.graphics.Matrix;
import android.graphics.Paint;
import android.graphics.PixelFormat;
import android.graphics.Rect;
import android.graphics.RectF;
import android.graphics.Shader;
import android.graphics.drawable.BitmapDrawable;
import android.graphics.drawable.Drawable;
import android.os.Build;
import android.os.Handler;
import android.os.Looper;
import android.os.SystemClock;
import android.view.View;
import android.view.ViewGroup;
import android.view.ViewTreeObserver;
import android.view.animation.PathInterpolator;
import android.widget.ImageView;

import com.google.android.material.color.MaterialColors;
import com.limelight.R;
import com.limelight.nvstream.http.ComputerDetails;
import com.limelight.nvstream.http.NvApp;
import com.limelight.ui.GlassForm;
import com.limelight.ui.Motion;

import java.lang.ref.WeakReference;

/**
 * A pressed cover goes to its game's page and comes back to its card (client/design/README.md, "Motion"). The two screens are windows
 * of their own, so the one that leaves writes down where the cover stands ({@link Carried}) and the one that comes draws it from there,
 * over its page. The page, its focus and its touch targets are in place from the first frame, and nothing waits for the cover.
 *
 * <p>A page with wide art has no cover of its own: there the cover dissolves into the art on its way, and comes out of it again. A TV's
 * stage shows the picture already, so its covers stay. All of this is on the main thread.
 */
final class CoverGlide {
    static final long GLIDE_MS = 240;
    /** The next screen draws within this, or the cover is forgotten. */
    private static final long FRESH_MS = 1500;
    /** The part of the way after which a cover going into wide art is still whole. */
    private static final float WHOLE_UNTIL = .3f;

    /** A cover on its way to the next screen. */
    static final class Carried {
        final String key;
        final Bitmap art;
        /** On the screen, in pixels. */
        final RectF from;
        final float radius;
        final float strength;
        /** The page shows the cover itself; else its wide art takes the cover in. */
        final boolean sharp;
        /** The game's wide art if Home has it, and the name of its cover, for the page's first frame. */
        final Bitmap wide;
        final String artKey;
        private final long at = SystemClock.uptimeMillis();

        private Carried(String key, Bitmap art, RectF from, float radius, float strength, boolean sharp, Bitmap wide, String artKey) {
            this.key = key;
            this.art = art;
            this.from = from;
            this.radius = radius;
            this.strength = strength;
            this.sharp = sharp;
            this.wide = wide;
            this.artKey = artKey;
        }

        private boolean isFor(String wanted) {
            return key.equals(wanted) && SystemClock.uptimeMillis() - at < FRESH_MS && !art.isRecycled();
        }
    }

    /** Where a cover goes, asked again for each frame: false when it has no place any more. */
    interface Place {
        boolean on(RectF screen);
    }

    private static WeakReference<View> pressed = new WeakReference<>(null);
    /** The game whose page a cover went to: only that one comes back. */
    private static String gone;
    private static Carried carried;
    private static Glide running;

    private CoverGlide() {
    }

    /** The card a game's page is about to be opened from. */
    static void pressed(View card) {
        pressed = new WeakReference<>(card);
    }

    /** The game a card shows, so the cover finds its way back after the list was filled again. */
    static void mark(View card, HomeModel.GameCard game) {
        card.setTag(R.id.console_cover, HomeAmbience.gameKey(game.hostUuid, game.appId, game.title));
    }

    /** Takes the pressed card's cover along to the page of {@code game}; false when nothing glides. */
    static boolean open(Activity home, HomeModel.GameCard game, ComputerDetails pc, CoverLoaders covers) {
        carried = null;
        gone = null;
        View card = pressed.get();
        pressed = new WeakReference<>(null);
        String key = HomeAmbience.gameKey(game.hostUuid, game.appId, game.title);
        if (card == null || covers == null || !key.equals(card.getTag(R.id.console_cover)) || !glides(home)) return false;
        ImageView image = card.findViewById(R.id.console_cover);
        View frame = card.findViewById(R.id.console_cover_frame);
        // A game that is not installed is grey on its card, and the title of one without a cover is no picture.
        Bitmap art = image == null || image.getColorFilter() != null ? null : bitmapOf(image);
        RectF from = new RectF();
        if (art == null || !shownAt(frame, from)) return false;
        NvApp app = CoverLoaders.appOf(game.title, game.appId, game.source);
        Bitmap wide = covers.heroArt().peek(pc, app, game.source);
        boolean sharp = wide == null && !covers.heroArt().mayHave(pc, app, game.source);
        float radius = radius(home) * from.width() / Math.max(1, frame.getWidth());
        if (running != null) running.end();
        gone = key;
        carry(new Carried(key, art, from, radius, 1f, sharp, wide, covers.artKey(covers.coverHost(pc, app, game.source), app)));
        return true;
    }

    /** For the next screen; its pictures are let go when none takes them. */
    private static void carry(Carried cover) {
        carried = cover;
        new Handler(Looper.getMainLooper()).postDelayed(() -> {
            if (carried == cover) carried = null;
        }, FRESH_MS);
    }

    /** What was carried to the page of {@code key}, once; null when it opens without a cover. */
    static Carried take(String key) {
        Carried mine = carried;
        carried = null;
        if (mine != null && mine.isFor(key)) return mine;
        // A page no card opened gives none back, also when an earlier one of its game never did.
        gone = null;
        return null;
    }

    /** Whether the page of {@code key} was opened with its cover, which then goes back too. */
    static boolean returns(Activity page, String key) {
        return key.equals(gone) && glides(page);
    }

    /** The page of {@code key} leaves, with the cover it shows at {@code place} or takes out of its wide art there. */
    static boolean leave(Activity page, String key, ImageView image, boolean sharp, Place place) {
        if (!returns(page, key)) return false;
        gone = null;
        Bitmap art = bitmapOf(image);
        RectF from = new RectF();
        float strength = sharp ? 1f : 0f, radius = radius(page);
        if (running != null) {
            // Back before the cover arrived: it turns round where it is.
            from.set(running.now);
            strength = running.strength;
            art = running.art;
            running.end();
        } else if (!place.on(from)) {
            return false;
        }
        if (art == null) return false;
        carry(new Carried(key, art, from, radius, strength, sharp, null, null));
        return true;
    }

    /** Home, or All games, is back: the cover goes to its card, if that is in sight. */
    static void arriveHome(Activity home) {
        Carried cover = carried;
        carried = null;
        if (cover == null || !cover.isFor(cover.key) || !glides(home)) return;
        View root = home.getWindow().getDecorView();
        // With its next frame, when the list stands where it stood. A window that was only behind another draws nothing anew.
        root.postOnAnimation(() -> {
            View card = home.isFinishing() ? null : cardOf(root, cover.key, new RectF());
            if (card == null) return;
            View frame = card.findViewById(R.id.console_cover_frame);
            start(home, cover, frame, on -> cover.key.equals(card.getTag(R.id.console_cover)) && shownAt(frame, on), true);
        });
    }

    /** The cover arrives on the page: {@code stands} is what shows it in the end, hidden until then; null when the art takes it in. */
    static void arrive(Activity page, Carried cover, View stands, Place place) {
        start(page, cover, stands, place, stands != null);
    }

    /** The screen is no longer in front: whatever is under way is there. */
    static void end(Activity screen) {
        if (running != null && running.root == screen.getWindow().getDecorView()) running.end();
    }

    private static void start(Activity screen, Carried cover, View stands, Place place, boolean whole) {
        if (running != null) running.end();
        running = new Glide(screen, cover, stands, place, whole);
        running.begin();
    }

    private static boolean glides(Activity screen) {
        return Motion.canAnimate(screen) && GlassForm.of(screen) != GlassForm.TELEVISION;
    }

    private static float radius(Activity screen) {
        return screen.getResources().getDimension(R.dimen.glass_cover_radius);
    }

    private static Bitmap bitmapOf(ImageView image) {
        Drawable art = image.getDrawable();
        Bitmap bitmap = art instanceof BitmapDrawable ? ((BitmapDrawable) art).getBitmap() : null;
        return bitmap == null || bitmap.isRecycled() ? null : bitmap;
    }

    /** Where {@code view} stands on the screen, as it is drawn; false when less than half of it is in sight. */
    static boolean shownAt(View view, RectF on) {
        Rect seen = new Rect();
        if (view == null || !view.isAttachedToWindow() || !view.isShown() || view.getWidth() == 0 || !view.getGlobalVisibleRect(seen)) return false;
        int[] at = new int[2];
        view.getLocationOnScreen(at);
        float scale = 1f;
        for (View up = view; up != null; up = up.getParent() instanceof View ? (View) up.getParent() : null) scale *= up.getScaleX();
        on.set(at[0], at[1], at[0] + view.getWidth() * scale, at[1] + view.getHeight() * scale);
        return seen.height() * 2 >= on.height() && seen.width() * 2 >= on.width();
    }

    private static View cardOf(View view, String key, RectF at) {
        if (key.equals(view.getTag(R.id.console_cover))) return shownAt(view.findViewById(R.id.console_cover_frame), at) ? view : null;
        if (!(view instanceof ViewGroup) || view.getVisibility() != View.VISIBLE) return null;
        ViewGroup group = (ViewGroup) view;
        for (int i = 0; i < group.getChildCount(); i++) {
            View found = cardOf(group.getChildAt(i), key, at);
            if (found != null) return found;
        }
        return null;
    }

    /** Hides what the cover stands in for, whatever strength it has of its own. */
    private static void hide(View view, boolean hidden) {
        if (view == null) return;
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.Q) view.setTransitionAlpha(hidden ? 0f : 1f);
        else view.setAlpha(hidden ? 0f : 1f);
    }

    /** For tests: whether a cover is under way. */
    static boolean gliding() {
        return running != null;
    }

    /** For tests: where the cover is now, on the screen. */
    static RectF now() {
        return running == null ? null : new RectF(running.now);
    }

    /** For tests: how strong the cover is now. */
    static float strength() {
        return running == null ? 0f : running.strength;
    }

    static void forgetForTest() {
        if (running != null) running.end();
        carried = null;
        gone = null;
        pressed = new WeakReference<>(null);
    }

    /** The cover on its way, drawn over everything the screen has. */
    private static final class Glide extends Drawable implements ViewTreeObserver.OnPreDrawListener, View.OnAttachStateChangeListener {
        final View root;
        final Bitmap art;
        final RectF now;
        float strength;
        private final View stands;
        private final Place place;
        private final RectF from, to = new RectF(), box = new RectF();
        private final float fromRadius, toRadius, fromStrength;
        private final boolean whole;
        private final Paint picture = new Paint(Paint.ANTI_ALIAS_FLAG | Paint.FILTER_BITMAP_FLAG), rim = new Paint(Paint.ANTI_ALIAS_FLAG);
        private final Matrix fit = new Matrix();
        private final BitmapShader shader;
        private final ValueAnimator way = ValueAnimator.ofFloat(0f, 1f);
        private float radius;
        private boolean over;

        Glide(Activity screen, Carried cover, View stands, Place place, boolean whole) {
            root = screen.getWindow().getDecorView();
            art = cover.art;
            from = cover.from;
            now = new RectF(from);
            this.stands = stands;
            this.place = place;
            this.whole = whole;
            fromRadius = radius = cover.radius;
            toRadius = radius(screen);
            fromStrength = strength = cover.strength;
            shader = new BitmapShader(art, Shader.TileMode.CLAMP, Shader.TileMode.CLAMP);
            picture.setShader(shader);
            rim.setStyle(Paint.Style.STROKE);
            rim.setStrokeWidth(Math.max(1f, screen.getResources().getDisplayMetrics().density));
            rim.setColor(MaterialColors.getColor(root.getContext(), R.attr.glassSeparator, 0));
            way.setDuration(GLIDE_MS);
            way.setInterpolator(new PathInterpolator(.3f, 0f, .1f, 1f));
            way.addUpdateListener(value -> move((float) value.getAnimatedValue()));
            way.addListener(new AnimatorListenerAdapter() {
                @Override public void onAnimationEnd(Animator animation) {
                    end();
                }
            });
        }

        void begin() {
            hide(stands, true);
            ((ViewGroup) root).getOverlay().add(this);
            root.addOnAttachStateChangeListener(this);
            // The way starts with the first frame that is drawn, not while the page is still being built.
            if (root.isLaidOut()) onPreDraw();
            else root.getViewTreeObserver().addOnPreDrawListener(this);
        }

        @Override
        public boolean onPreDraw() {
            if (root.getViewTreeObserver().isAlive()) root.getViewTreeObserver().removeOnPreDrawListener(this);
            if (over) return true;
            setBounds(0, 0, root.getWidth(), root.getHeight());
            if (place.on(to)) way.start();
            else end();
            return true;
        }

        private void move(float t) {
            if (over) return;
            // The place can move: a list settles, a page is pulled. Without one the cover is where it belongs, out of sight.
            if (!place.on(to)) {
                end();
                return;
            }
            now.set(mix(from.left, to.left, t), mix(from.top, to.top, t), mix(from.right, to.right, t), mix(from.bottom, to.bottom, t));
            radius = mix(fromRadius, toRadius, t);
            float share = Math.max(0f, (t - WHOLE_UNTIL) / (1f - WHOLE_UNTIL));
            // Out of the art it is whole early, into the art it goes late.
            strength = whole ? mix(fromStrength, 1f, Math.min(1f, t / (1f - WHOLE_UNTIL))) : mix(fromStrength, 0f, share);
            invalidateSelf();
        }

        void end() {
            if (over) return;
            over = true;
            if (running == this) running = null;
            hide(stands, false);
            way.cancel();
            root.removeOnAttachStateChangeListener(this);
            if (root.getViewTreeObserver().isAlive()) root.getViewTreeObserver().removeOnPreDrawListener(this);
            ((ViewGroup) root).getOverlay().remove(this);
        }

        private static float mix(float a, float b, float t) {
            return a + (b - a) * t;
        }

        @Override
        public void draw(Canvas canvas) {
            if (over || strength <= 0f || art.isRecycled()) return;
            int[] at = new int[2];
            root.getLocationOnScreen(at);
            box.set(now);
            box.offset(-at[0], -at[1]);
            // Cropped around its middle, as every cover is (ArtFit).
            float scale = Math.max(box.width() / art.getWidth(), box.height() / art.getHeight());
            fit.setScale(scale, scale);
            fit.postTranslate(box.centerX() - art.getWidth() * scale / 2f, box.centerY() - art.getHeight() * scale / 2f);
            shader.setLocalMatrix(fit);
            int alpha = Math.round(255 * Math.min(1f, strength));
            picture.setAlpha(alpha);
            canvas.drawRoundRect(box, radius, radius, picture);
            float half = rim.getStrokeWidth() / 2f;
            box.inset(half, half);
            int color = rim.getColor();
            rim.setAlpha(Math.round((color >>> 24) * Math.min(1f, strength)));
            canvas.drawRoundRect(box, radius - half, radius - half, rim);
            rim.setColor(color);
        }

        @Override public void onViewAttachedToWindow(View view) { }

        @Override public void onViewDetachedFromWindow(View view) { end(); }

        @Override public void setAlpha(int alpha) { }

        @Override public void setColorFilter(ColorFilter filter) { }

        @Override public int getOpacity() { return PixelFormat.TRANSLUCENT; }
    }
}

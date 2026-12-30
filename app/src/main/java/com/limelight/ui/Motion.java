package com.limelight.ui;

import android.animation.AnimatorInflater;
import android.animation.StateListAnimator;
import android.animation.ValueAnimator;
import android.content.ContentResolver;
import android.content.Context;
import android.database.ContentObserver;
import android.net.Uri;
import android.os.Build;
import android.preference.PreferenceManager;
import android.provider.Settings;
import android.view.View;
import android.view.animation.DecelerateInterpolator;

import androidx.core.content.res.ResourcesCompat;

import com.limelight.R;

import java.lang.ref.WeakReference;
import java.util.concurrent.atomic.AtomicInteger;

/**
 * The one answer to "should this screen animate": the Reduce motion setting, and under Follow system the
 * system's animation scale. Reduced means no zoom or slide, only a state change; a focus ring still shows.
 * Screens use {@link #canAnimate} before starting animations. The theme follows {@link #reduced}.
 */
public final class Motion {
    public static final String REDUCE_MOTION = "list_reduce_motion";
    public static final String FOLLOW_SYSTEM = "system";
    public static final String REDUCE = "reduce";
    public static final String FULL = "full";

    private static final Uri ANIMATOR_SCALE_URI = Settings.Global.getUriFor(Settings.Global.ANIMATOR_DURATION_SCALE);
    private static final Object SCALE_LOCK = new Object();
    private static final AtomicInteger SCALE_EPOCH = new AtomicInteger();
    private static volatile float cachedAnimatorScale = Float.NaN;
    private static WeakReference<ContentResolver> observedResolver = new WeakReference<>(null);
    private static ContentObserver scaleObserver;

    private Motion() { }

    /** The stored setting; anything unknown counts as Follow system. */
    public static String setting(Context context) {
        String value = PreferenceManager.getDefaultSharedPreferences(context).getString(REDUCE_MOTION, FOLLOW_SYSTEM);
        return REDUCE.equals(value) || FULL.equals(value) ? value : FOLLOW_SYSTEM;
    }

    public static boolean reduced(Context context) {
        PluginContext look = PluginContext.of(context);
        if (look != null && look.still) return true;
        String pref = setting(context);
        if (REDUCE.equals(pref)) return true;
        if (FULL.equals(pref)) return false;
        return !animatorsEnabled() || systemAnimatorScale(context) <= 0f;
    }

    /**
     * Follow system reduces motion when the animation scale is 0 or animators are off for the app (battery
     * saver, a test harness); Reduce and Full ignore the system.
     */
    static boolean decide(String setting, float animatorScale, boolean animatorsEnabled) {
        if (REDUCE.equals(setting)) return true;
        if (FULL.equals(setting)) return false;
        return animatorScale <= 0f || !animatorsEnabled;
    }

    /** Even Full motion must not schedule custom transitions when the OS has stopped animators. */
    public static boolean canAnimate(Context context) {
        PluginContext look = PluginContext.of(context);
        if (look != null && look.still) return false;
        return !REDUCE.equals(setting(context)) && animatorsEnabled() && systemAnimatorScale(context) > 0f;
    }

    /** How far a press pushes a control in: 1 under Reduce motion. */
    static float pressScale(Context context) {
        return reduced(context) ? 1f : ResourcesCompat.getFloat(context.getResources(), R.dimen.nj_press_scale);
    }

    /** Only the incoming content moves. No snapshot of a retired PC or Work session is retained. */
    public static void arrive(View view) {
        view.animate().cancel();
        if (!view.isLaidOut() || !view.isShown() || !canAnimate(view.getContext())) {
            view.setTranslationY(0f);
            return;
        }
        view.setTranslationY(6f * view.getResources().getDisplayMetrics().density);
        view.animate().translationY(0f).setDuration(180).setInterpolator(new DecelerateInterpolator()).start();
    }

    /** Press and focus share one animator. The outline always follows actual focus immediately. */
    static final class Feedback {
        private ValueAnimator animator;

        void finish() {
            if (animator != null && animator.isStarted()) animator.end();
        }

        void cancel() {
            if (animator != null) {
                animator.cancel();
                animator = null;
            }
        }

        void move(View view, float target, float rest, boolean focused, boolean instant) {
            cancel();
            boolean enabled = canAnimate(view.getContext());
            PluginContext look = PluginContext.of(view.getContext());
            if (look != null && focused && !view.isPressed()) target = look.grow;
            float scale = enabled ? target : rest;
            float lift = enabled && focused && !view.isPressed()
                    ? 2f * view.getResources().getDisplayMetrics().density : 0f;
            float from = view.getScaleX();
            float z = view.getTranslationZ();
            if (!enabled || instant || !view.isLaidOut() || (from == scale && z == lift)) {
                view.setScaleX(scale);
                view.setScaleY(scale);
                view.setTranslationZ(lift);
                return;
            }
            animator = ValueAnimator.ofFloat(0f, 1f);
            animator.setDuration(look != null && look.quick ? 100 : view.isPressed() ? 150 : 180);
            animator.setInterpolator(new DecelerateInterpolator());
            animator.addUpdateListener(value -> {
                float t = value.getAnimatedFraction();
                float size = from + (scale - from) * t;
                view.setScaleX(size);
                view.setScaleY(size);
                view.setTranslationZ(z + (lift - z) * t);
            });
            animator.start();
        }
    }

    private static float systemAnimatorScale(Context context) {
        Context app = context.getApplicationContext();
        ContentResolver resolver = (app != null ? app : context).getContentResolver();
        if (resolver == null) return 1f;
        ensureObserver(resolver);
        float cached = cachedAnimatorScale;
        if (!Float.isNaN(cached)) {
            return cached;
        }
        int epoch = SCALE_EPOCH.get();
        float fetched = Settings.Global.getFloat(resolver, Settings.Global.ANIMATOR_DURATION_SCALE, 1f);
        synchronized (SCALE_LOCK) {
            if (observedResolver.get() == resolver && SCALE_EPOCH.get() == epoch) {
                cachedAnimatorScale = fetched;
            }
        }
        return fetched;
    }

    private static void ensureObserver(ContentResolver resolver) {
        if (observedResolver.get() == resolver) return;
        synchronized (SCALE_LOCK) {
            if (observedResolver.get() == resolver) return;
            ContentResolver previous = observedResolver.get();
            if (previous != null && scaleObserver != null) {
                try {
                    previous.unregisterContentObserver(scaleObserver);
                } catch (RuntimeException ignored) { }
            }
            cachedAnimatorScale = Float.NaN;
            SCALE_EPOCH.incrementAndGet();
            ContentObserver observer = new ContentObserver(null) {
                @Override
                public void onChange(boolean selfChange) {
                    invalidateAnimatorScaleCache();
                }

                @Override
                public void onChange(boolean selfChange, Uri uri) {
                    invalidateAnimatorScaleCache();
                }
            };
            try {
                resolver.registerContentObserver(ANIMATOR_SCALE_URI, false, observer);
                observedResolver = new WeakReference<>(resolver);
                scaleObserver = observer;
            } catch (RuntimeException ignored) {
                observedResolver = new WeakReference<>(null);
                scaleObserver = null;
            }
        }
    }

    private static void invalidateAnimatorScaleCache() {
        synchronized (SCALE_LOCK) {
            cachedAnimatorScale = Float.NaN;
            SCALE_EPOCH.incrementAndGet();
        }
    }

    static boolean hasCachedAnimatorScaleForTest() {
        return !Float.isNaN(cachedAnimatorScale);
    }

    private static boolean animatorsEnabled() {
        return Build.VERSION.SDK_INT < Build.VERSION_CODES.O || ValueAnimator.areAnimatorsEnabled();
    }

    /** What a press moves on a control made in code. Focus moves nothing: its ring says it. */
    public static StateListAnimator press(Context context) {
        return AnimatorInflater.loadStateListAnimator(context, reduced(context) ? R.animator.press_still : R.animator.press);
    }
}

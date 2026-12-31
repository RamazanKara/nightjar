package com.limelight.ui;

import android.app.Activity;
import android.app.Application;
import android.app.Dialog;
import android.content.Context;
import android.content.ContextWrapper;
import android.graphics.Rect;
import android.graphics.drawable.Drawable;
import android.graphics.drawable.InsetDrawable;
import android.os.Bundle;
import android.os.Handler;
import android.os.Looper;
import android.view.View;
import android.view.Window;

import com.limelight.R;

/**
 * The one glass of everything over a stream: night in every theme, lit rim and sheen, and as see-through as what is behind
 * it lets the text stay readable.
 * <ul>
 *   <li>A modal surface (the stream menu, a dialog) stands on a system blur of the stream where the device's tier affords
 *   one ({@link MenuBlurWindow}), with a see-through fill, and on a near-opaque fill where it does not.</li>
 *   <li>What stays up while the game plays (the statistics, the keyboards) never has a blur under it: a blur would make
 *   the system compose every stream frame on the GPU. It is the HUD recipe, see-through, and its text stands on its own
 *   keys or carries a shadow.</li>
 * </ul>
 */
public final class StreamGlass {
    private StreamGlass() {
    }

    /**
     * Whether this context draws over a stream: it belongs to a stream's activity, whichever theme that runs in (night, OLED
     * black). A screen of the app's own keeps its page dialogs, whatever theme it borrows.
     */
    public static boolean overStream(Context context) {
        return activityOf(context) instanceof StreamWindow;
    }

    /**
     * {@code context} with the high-contrast overlay where the user has it on. The stream's activity never applies the app's
     * overlays, so the glass attributes would answer with night's see-through values there.
     */
    static Context themed(Context context) {
        return AppTheme.isHighContrast(context)
                ? new android.view.ContextThemeWrapper(context, R.style.ThemeOverlay_Nightjar_HighContrast) : context;
    }

    /** The HUD's glass behind the statistics, the menu hint and the stream's notices: all corners round. */
    public static void dressHud(View... views) {
        for (View view : views) {
            if (view == null) continue;
            float r = view.getResources().getDimension(R.dimen.stream_overlay_radius);
            view.setBackground(GlassPanelDrawable.hud(view.getContext(), new float[] {r, r, r, r, r, r, r, r}));
        }
    }

    /**
     * Shows a dialog over the stream with the stream menu's glass: over a blur of the stream, only behind the panel and only
     * while it is open, where this device can afford it, and near-opaque where it cannot. Other dialogs just show.
     */
    public static void show(Dialog dialog) {
        show(dialog, null);
    }

    /**
     * Has the system compose the stream on the GPU for {@code durationMs}, under a blurred pixel in the corner that nobody sees,
     * then hand it back to the display hardware: what opening the stream menu does to the stream's colours. Some screens show
     * a Vulkan HDR stream that returns from the background with SDR colours until that happens (nightjar#93). False when the
     * system cannot blur now.
     */
    public static boolean recompose(Activity owner, long durationMs) {
        return recompose(owner, durationMs, null);
    }

    /** {@link #recompose(Activity, long)}, telling {@code opened} the window it opened: for a test. */
    static boolean recompose(Activity owner, long durationMs, java.util.function.Consumer<MenuBlurWindow> opened) {
        if (owner.isFinishing() || owner.isDestroyed()) return false;
        MenuBlurWindow blur;
        try {
            blur = MenuBlurWindow.flash(owner, durationMs);
        } catch (RuntimeException e) {
            // The stream's window is going: nothing to compose.
            return false;
        }
        if (opened != null) opened.accept(blur);
        return blur != null;
    }

    /** {@link #show(Dialog)}, telling {@code opened} which blur window it opened, if any: for a test. */
    static void show(Dialog dialog, java.util.function.Consumer<MenuBlurWindow> opened) {
        Window window = dialog.getWindow();
        GlassPanelDrawable glass = window != null ? glassOf(window.getDecorView().getBackground()) : null;
        Activity owner = activityOf(dialog.getContext());
        MenuBlurWindow blur = null;
        if (glass != null && owner != null && !owner.isFinishing() && !owner.isDestroyed() && !dialog.isShowing()) {
            int radius = GlassSpec.menuWindowBlurPx(dialog.getContext());
            // Shown first, so it stands under the dialog: it blurs the stream, not the panel.
            blur = MenuBlurWindow.openIfAllowed(owner, radius, glass::setOverBlur);
            glass.setOverBlur(blur != null);
            if (blur != null) follow(dialog, owner, window.getDecorView(), blur);
        }
        if (opened != null) opened.accept(blur);
        if (owner != null && (owner.isFinishing() || owner.isDestroyed())) {
            if (blur != null) blur.close();
            return;
        }
        StreamWindow.stand(window, owner);
        try {
            dialog.show();
        } catch (RuntimeException e) {
            // A stream that is finishing refuses the dialog's window: its blur must not stay behind on its own.
            if (blur != null) blur.close();
            throw e;
        }
    }

    private static void follow(Dialog dialog, Activity owner, View decor, MenuBlurWindow blur) {
        int[] at = new int[2];
        Rect insets = new Rect();
        Runnable sync = () -> {
            decor.getLocationOnScreen(at);
            // The panel is the window less the background's insets; its bounds are set only when it draws.
            // Folding half gives it other ones.
            Drawable background = decor.getBackground();
            if (background != null) background.getPadding(insets);
            blur.cover(at[0] + insets.left, at[1] + insets.top,
                    decor.getWidth() - insets.left - insets.right, decor.getHeight() - insets.top - insets.bottom);
        };
        View.OnLayoutChangeListener place = (view, l, t, r, b, ol, ot, or, ob) -> sync.run();
        // A dialog window can move on screen (centering or system-bar hiding) without its (l,t,r,b) changing (#61).
        android.view.ViewTreeObserver.OnPreDrawListener preDraw = () -> {
            sync.run();
            return true;
        };
        final boolean[] attached = new boolean[1];
        final boolean[] cleaned = new boolean[1];
        final Handler mainHandler = new Handler(Looper.getMainLooper());
        final Application app = owner.getApplication();
        final Runnable[] cleanupRef = new Runnable[1];
        final Application.ActivityLifecycleCallbacks ownerDestroy = new Application.ActivityLifecycleCallbacks() {
            @Override public void onActivityCreated(Activity activity, Bundle savedInstanceState) {}
            @Override public void onActivityStarted(Activity activity) {}
            @Override public void onActivityResumed(Activity activity) {}
            @Override public void onActivityPaused(Activity activity) {}
            @Override public void onActivityStopped(Activity activity) {}
            @Override public void onActivitySaveInstanceState(Activity activity, Bundle outState) {}
            @Override public void onActivityDestroyed(Activity activity) {
                if (activity == owner && cleanupRef[0] != null) cleanupRef[0].run();
            }
        };
        View.OnAttachStateChangeListener attach = new View.OnAttachStateChangeListener() {
            @Override public void onViewAttachedToWindow(View view) {
                attached[0] = true;
                if (!dialog.isShowing() || owner.isFinishing() || owner.isDestroyed()) {
                    if (cleanupRef[0] != null) cleanupRef[0].run();
                }
            }

            @Override public void onViewDetachedFromWindow(View view) {
                if (cleanupRef[0] != null) cleanupRef[0].run();
            }
        };
        Runnable verifyShown = () -> {
            if (!attached[0] && (!dialog.isShowing() || owner.isFinishing() || owner.isDestroyed())) {
                if (cleanupRef[0] != null) cleanupRef[0].run();
            }
        };
        cleanupRef[0] = () -> {
            if (cleaned[0]) return;
            cleaned[0] = true;
            mainHandler.removeCallbacks(verifyShown);
            if (app != null) app.unregisterActivityLifecycleCallbacks(ownerDestroy);
            blur.close();
            decor.removeOnLayoutChangeListener(place);
            android.view.ViewTreeObserver observer = decor.getViewTreeObserver();
            if (observer.isAlive()) observer.removeOnPreDrawListener(preDraw);
            decor.removeOnAttachStateChangeListener(attach);
        };
        decor.addOnLayoutChangeListener(place);
        decor.getViewTreeObserver().addOnPreDrawListener(preDraw);
        decor.addOnAttachStateChangeListener(attach);
        if (app != null) app.registerActivityLifecycleCallbacks(ownerDestroy);
        mainHandler.post(verifyShown);
    }

    static GlassPanelDrawable glassOf(Drawable background) {
        while (background instanceof InsetDrawable) background = ((InsetDrawable) background).getDrawable();
        return background instanceof GlassPanelDrawable && ((GlassPanelDrawable) background).overStream()
                ? (GlassPanelDrawable) background : null;
    }

    static Activity activityOf(Context context) {
        while (context instanceof ContextWrapper) {
            if (context instanceof Activity) return (Activity) context;
            context = ((ContextWrapper) context).getBaseContext();
        }
        return null;
    }
}

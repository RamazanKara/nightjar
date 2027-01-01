/** Lays out Nightjar windows around system bars, cutouts and hinges. */
package com.limelight.ui;

import android.app.Activity;
import android.content.pm.ActivityInfo;
import android.content.res.Configuration;
import android.graphics.Rect;
import android.os.Build;
import android.view.RoundedCorner;
import android.view.View;
import android.view.WindowInsets;

import androidx.core.content.ContextCompat;
import androidx.core.graphics.Insets;
import androidx.annotation.RequiresApi;
import androidx.core.util.Consumer;
import androidx.core.view.ViewCompat;
import androidx.core.view.WindowInsetsCompat;
import androidx.lifecycle.Lifecycle;
import androidx.lifecycle.LifecycleEventObserver;
import androidx.lifecycle.LifecycleOwner;
import androidx.window.java.layout.WindowInfoTrackerCallbackAdapter;
import androidx.window.layout.DisplayFeature;
import androidx.window.layout.FoldingFeature;
import androidx.window.layout.WindowInfoTracker;
import androidx.window.layout.WindowLayoutInfo;

import com.limelight.R;
import com.limelight.console.HomeView;

/**
 * Manages system-bar/cutout/rounded-corner safe insets, foldable hinge pane placement, and
 * responsive grid column calculations across form factors.
 */
public final class AdaptiveLayout {
    /** Listener registered on the stream root to receive safe-area padding updates immediately. */
    public interface SafeInsetsListener {
        void onSafeInsetsChanged(int left, int top, int right, int bottom);
    }

    /** Nothing to press stands nearer to a crease than this. */
    private static final int CREASE_CLEAR_DP = 24;

    private final Activity activity;
    private final View root;
    private final boolean streaming;
    private final boolean handleSystemInsets;
    private final WindowInfoTrackerCallbackAdapter tracker;
    private final Consumer<WindowLayoutInfo> listener;
    private final Runnable deferredUpdate = this::update;
    private WindowInsetsCompat windowInsets = WindowInsetsCompat.CONSUMED;
    private FoldingFeature fold;
    /** Of the folding screen through this window, flat or half open; null on every other one. */
    private FoldingFeature crease;
    private Runnable creaseObserver;
    private final java.util.List<Runnable> foldMoved = new java.util.ArrayList<>();
    private Consumer<WindowInsetsCompat> insetsObserver;

    private AdaptiveLayout(Activity activity, View root, boolean handleSystemInsets) {
        this.activity = activity;
        this.root = root;
        this.handleSystemInsets = handleSystemInsets;
        streaming = activity instanceof StreamWindow && root == activity.findViewById(android.R.id.content);
        tracker = new WindowInfoTrackerCallbackAdapter(
                WindowInfoTracker.getOrCreate(activity));
        listener = info -> {
            fold = null;
            FoldingFeature was = crease;
            crease = null;
            for (DisplayFeature feature : info.getDisplayFeatures()) {
                if (feature instanceof FoldingFeature) {
                    FoldingFeature candidate = (FoldingFeature) feature;
                    crease = candidate;
                    // A flat panel is one screen for video: only a half-opened fold may move the stream
                    // to one side, so a fold reported as occluding while flat never splits or shrinks it.
                    if (streaming && candidate.getState() == FoldingFeature.State.FLAT) continue;
                    if (candidate.isSeparating() || candidate.getOcclusionType() == FoldingFeature.OcclusionType.FULL) {
                        fold = candidate;
                        break;
                    }
                }
            }
            update();
            if (creaseObserver != null && !java.util.Objects.equals(was, crease)) creaseObserver.run();
            for (Runnable moved : new java.util.ArrayList<>(foldMoved)) moved.run();
        };
        if (activity instanceof LifecycleOwner) {
            Lifecycle lifecycle = ((LifecycleOwner) activity).getLifecycle();
            LifecycleEventObserver observer = (owner, event) -> {
                if (event == Lifecycle.Event.ON_START) start();
                else if (event == Lifecycle.Event.ON_STOP) stop();
            };
            lifecycle.addObserver(observer);
            root.addOnAttachStateChangeListener(new View.OnAttachStateChangeListener() {
                @Override public void onViewAttachedToWindow(View view) { lifecycle.addObserver(observer); }
                @Override public void onViewDetachedFromWindow(View view) {
                    stop();
                    lifecycle.removeObserver(observer);
                }
            });
        } else if (!streaming) {
            root.addOnAttachStateChangeListener(new View.OnAttachStateChangeListener() {
                @Override public void onViewAttachedToWindow(View view) { start(); }
                @Override public void onViewDetachedFromWindow(View view) { stop(); }
            });
            if (ViewCompat.isAttachedToWindow(root)) start();
        }
        // Insets are dispatched before the hierarchy is measured, so padding set here is laid out in
        // the same traversal. This is the only place the safe area is applied synchronously.
        ViewCompat.setOnApplyWindowInsetsListener(root, (view, appliedInsets) -> {
            windowInsets = appliedInsets;
            update();
            if (insetsObserver != null) insetsObserver.accept(appliedInsets);
            return handleSystemInsets ? WindowInsetsCompat.CONSUMED : appliedInsets;
        });
        // Padding changed from inside a layout pass is lost: View.layout() clears the forced-layout flag
        // after it runs these listeners, so the children kept their old frames and the toolbar stayed
        // under the status bar on cold start. Hinges and picture-in-picture depend on the laid-out
        // frame, so re-evaluate on the next frame instead.
        root.addOnLayoutChangeListener((view, left, top, right, bottom, oldLeft, oldTop, oldRight, oldBottom) -> {
            if (left == oldLeft && top == oldTop && right == oldRight && bottom == oldBottom) return;
            if (root.isInLayout()) root.post(deferredUpdate);
            else update();
        });
        root.addOnAttachStateChangeListener(new View.OnAttachStateChangeListener() {
            @Override public void onViewAttachedToWindow(View view) { ViewCompat.requestApplyInsets(view); }
            @Override public void onViewDetachedFromWindow(View view) { root.removeCallbacks(deferredUpdate); }
        });
    }

    public static AdaptiveLayout attach(Activity activity, View root) {
        return attach(activity, root, true);
    }

    /** Preserve hinge and TV safe areas while Material handles the sheet's system-bar insets. */
    public static AdaptiveLayout attachBottomSheet(Activity activity, View root) {
        return attach(activity, root, false);
    }

    private static AdaptiveLayout attach(Activity activity, View root, boolean handleSystemInsets) {
        if (root.getTag(R.id.adaptive_layout) == null) {
            root.setTag(R.id.adaptive_layout, new AdaptiveLayout(activity, root, handleSystemInsets));
        }
        // TV margins must be present before a dialog's first measurement and enter animation.
        ((AdaptiveLayout) root.getTag(R.id.adaptive_layout)).update();
        ViewCompat.requestApplyInsets(root);
        return (AdaptiveLayout) root.getTag(R.id.adaptive_layout);
    }

    /**
     * Hears every inset dispatch to the root, after its safe area is applied; the root consumes
     * them, so its children never do. Game follows the soft keyboard with it.
     */
    public void setInsetsObserver(Consumer<WindowInsetsCompat> observer) {
        insetsObserver = observer;
        ViewCompat.requestApplyInsets(root);
    }

    /** Hears that a crease has come, folded further or gone. A page stands on both sides of it, a question wholly on the last one. */
    public void setCreaseObserver(Runnable observer) {
        creaseObserver = observer;
    }

    /**
     * What the crease leaves of {@code within}, which is in the window's pixels: the side read first in front, or all of it where no
     * crease passes. {@code gutter} is what the content keeps free at its own left and right already.
     */
    public Rect[] besideCrease(Rect within, int gutter) {
        return besideCrease(within, crease == null ? null : crease.getBounds(), Math.round(CREASE_CLEAR_DP * root.getResources().getDisplayMetrics().density), gutter,
                ViewCompat.getLayoutDirection(root) == ViewCompat.LAYOUT_DIRECTION_RTL);
    }

    public void start() {
        tracker.addWindowLayoutInfoListener(activity, ContextCompat.getMainExecutor(activity), listener);
    }

    public void stop() {
        tracker.removeWindowLayoutInfoListener(listener);
    }

    private Rect streamHinge;

    /** Keep controls clear of the gesture bar even when transient system bars are hidden. */
    public boolean controlsBelow(int videoWidth, int videoHeight, float perMm, float[] out) {
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.O && activity.isInPictureInPictureMode()) return false;
        // Held like a book the stream already has one side to itself, and the controls go below it there.
        Rect hinge = streamHinge != null && streamHinge.width() > streamHinge.height() ? streamHinge : null;
        Insets gestures = windowInsets.getInsets(WindowInsetsCompat.Type.mandatorySystemGestures());
        Insets cutout = windowInsets.getInsets(WindowInsetsCompat.Type.displayCutout());
        int top = Math.max(root.getPaddingTop(), cutout.top);
        int bottom = Math.max(root.getPaddingBottom(), Math.max(cutout.bottom, gestures.bottom));
        if (hinge != null) {
            top = cutout.top;
            bottom = Math.max(cutout.bottom, gestures.bottom);
        }
        return com.limelight.nvstream.jni.NightjarInputJni.controlsBelow(root.getWidth(), root.getHeight(),
                Math.max(root.getPaddingLeft(), cutout.left), top, Math.max(root.getPaddingRight(), cutout.right), bottom,
                hinge == null ? -1 : hinge.top, hinge == null ? -1 : hinge.bottom, videoWidth, videoHeight, perMm, out);
    }

    /** The size to ask the PC for at the start, before the window's first layout and before it turns for the stream. */
    public boolean controlsBelowSize(float perMm, float pixels, int[] out) {
        int width, height;
        WindowInsetsCompat insets = windowInsets;
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.R) {
            android.view.WindowMetrics metrics = activity.getWindowManager().getCurrentWindowMetrics();
            width = metrics.getBounds().width();
            height = metrics.getBounds().height();
            insets = WindowInsetsCompat.toWindowInsetsCompat(metrics.getWindowInsets());
        } else {
            width = root.getResources().getDisplayMetrics().widthPixels;
            height = root.getResources().getDisplayMetrics().heightPixels;
        }
        int sideways = switch (activity.getRequestedOrientation()) {
            case ActivityInfo.SCREEN_ORIENTATION_USER_LANDSCAPE, ActivityInfo.SCREEN_ORIENTATION_SENSOR_LANDSCAPE,
                 ActivityInfo.SCREEN_ORIENTATION_REVERSE_LANDSCAPE, ActivityInfo.SCREEN_ORIENTATION_LANDSCAPE -> 1;
            case ActivityInfo.SCREEN_ORIENTATION_USER_PORTRAIT -> 0;
            default -> -1;
        };
        Insets cutout = insets.getInsets(WindowInsetsCompat.Type.displayCutout());
        int bottom = Math.max(cutout.bottom, insets.getInsets(WindowInsetsCompat.Type.mandatorySystemGestures()).bottom);
        return com.limelight.nvstream.jni.NightjarInputJni.controlsBelowSize(width, height,
                cutout.left, cutout.top, cutout.right, bottom, sideways, perMm, pixels, out);
    }

    /** A free-form or pop-up window maximised to the whole display reports multi-window mode too. */
    public static boolean windowCoversDisplay(Activity activity) {
        androidx.window.layout.WindowMetricsCalculator calculator =
                androidx.window.layout.WindowMetricsCalculator.getOrCreate();
        return calculator.computeCurrentWindowMetrics(activity).getBounds()
                .equals(calculator.computeMaximumWindowMetrics(activity).getBounds());
    }

    private void update() {
        streamHinge = null;
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.O && activity.isInPictureInPictureMode()) {
            setRootPadding(0, 0, 0, 0);
            return;
        }
        // The TV margin is the screen's: a screen that is compact on a TV keeps it at the app's size.
        float density = activity instanceof NightjarActivity ? ((NightjarActivity) activity).fullSizeDensity()
                : root.getResources().getDisplayMetrics().density;
        boolean television = (root.getResources().getConfiguration().uiMode & Configuration.UI_MODE_TYPE_MASK)
                == Configuration.UI_MODE_TYPE_TELEVISION;
        int types;
        if (!handleSystemInsets) {
            types = 0;
        } else if (!streaming) {
            types = WindowInsetsCompat.Type.systemBars() | WindowInsetsCompat.Type.displayCutout() |
                    WindowInsetsCompat.Type.ime();
        } else if (((StreamWindow) activity).isWindowedStream()) {
            types = WindowInsetsCompat.Type.systemBars() | WindowInsetsCompat.Type.displayCutout();
        } else {
            // Transient bars overlay fullscreen video instead of resizing its aspect-ratio box.
            // Native/fill video extends beneath the cutout after either landscape rotation.
            types = ((StreamWindow) activity).usesFullDisplayForVideo() ? 0 : WindowInsetsCompat.Type.displayCutout();
        }
        Insets insets = windowInsets.getInsets(types);
        if (types == WindowInsetsCompat.Type.displayCutout()) {
            StreamWindow stream = (StreamWindow) activity;
            if (stream.keepsCornersClear()) {
                insets = safeFitArea(insets);
            } else if (fold == null && (insets.left > 0 || insets.right > 0) && fitsFullWidth(stream, insets)) {
                // A widescreen picture on an unfolded phone already has room above and below.
                // Reserving a strip beside the camera would shrink it and shift it off centre.
                insets = Insets.of(0, insets.top, 0, insets.bottom);
            }
        }
        if (!handleSystemInsets) {
            // Material accounts for system bars, but a landscape camera cutout may extend farther.
            @SuppressWarnings("deprecation") int materialTop = windowInsets.getSystemWindowInsetTop();
            insets = sheetSafeArea(windowInsets.getInsets(WindowInsetsCompat.Type.displayCutout()),
                    windowInsets.getInsets(WindowInsetsCompat.Type.systemBars()), materialTop);
        }
        int margin = television && !streaming ? Math.round(24 * density) : 0;
        // A focused card scales up and draws its outline past its frame, and a shifted/zoomed stream picture or
        // local cursor can enter the Safe fit / cutout margin: let them draw there instead of clipping at padding.
        if ((margin > 0 || streaming) && root instanceof android.view.ViewGroup) {
            android.view.ViewGroup group = (android.view.ViewGroup) root;
            group.setClipToPadding(false);
            if (streaming) group.setClipChildren(false);
        }
        int width = root.getWidth();
        int height = root.getHeight();
        // A screen with glass runs edge to edge: its host lays the chrome and lists out in the safe area.
        GlassHost glass = root instanceof android.view.ViewGroup && ((android.view.ViewGroup) root).getChildAt(0) instanceof GlassHost
                ? (GlassHost) ((android.view.ViewGroup) root).getChildAt(0) : null;
        if (glass != null) {
            // The page paints both halves of a half-open screen and keeps what matters off the fold itself.
            root.setPadding(0, 0, 0, 0);
            glass.setHinge(fold == null || width == 0 || height == 0 ? null : hingeIn(width, height));
            glass.setSafeArea(insets.left, insets.top, insets.right, insets.bottom);
            return;
        }
        if (fold == null || width == 0 || height == 0) {
            // The safe area alone needs no frame, so the first inset dispatch already gets it right.
            setRootPadding(insets.left + margin, insets.top + margin, insets.right + margin, insets.bottom + margin);
            return;
        }
        Rect available = new Rect(insets.left + margin, insets.top + margin,
                width - insets.right - margin, height - insets.bottom - margin);
        Rect hinge = hingeInRoot();
        if (streaming) streamHinge = hinge;
        Rect pane = usablePane(available, hinge, fold.getOrientation() == FoldingFeature.Orientation.VERTICAL,
                ViewCompat.getLayoutDirection(root) == ViewCompat.LAYOUT_DIRECTION_RTL);
        setRootPadding(pane.left, pane.top, width - pane.right, height - pane.bottom);
    }

    private Rect hingeInRoot() {
        int[] origin = new int[2];
        int[] windowOrigin = new int[2];
        root.getLocationOnScreen(origin);
        activity.getWindow().getDecorView().getLocationOnScreen(windowOrigin);
        Rect hinge = new Rect(fold.getBounds());
        hinge.offset(windowOrigin[0] - origin[0], windowOrigin[1] - origin[1]);
        return hinge;
    }

    /** The fold where it divides the page, or null where it only touches an edge: a window beside or over the fold is one page. */
    private Rect hingeIn(int width, int height) {
        Rect hinge = hingeInRoot();
        boolean book = fold.getOrientation() == FoldingFeature.Orientation.VERTICAL;
        int from = book ? hinge.left : hinge.top, to = book ? hinge.right : hinge.bottom, all = book ? width : height;
        // A half too narrow for a page is no half.
        int least = Math.round(HALF_LEAST_DP * root.getResources().getDisplayMetrics().density);
        return from < least || all - to < least ? null : hinge;
    }

    private static final int HALF_LEAST_DP = 200;

    /** The half of a half-open screen in which this page's dialogs and menus stand ({@link FoldHalf}); null on a flat one. */
    Rect half() {
        int width = root.getWidth(), height = root.getHeight();
        Rect hinge = fold == null || width == 0 || height == 0 ? null : hingeIn(width, height);
        return hinge == null ? null
                : FoldHalf.of(hinge, width, height, ViewCompat.getLayoutDirection(root) == ViewCompat.LAYOUT_DIRECTION_RTL);
    }

    /** Runs {@code moved} whenever the screen folds or opens flat, until it is taken off again. */
    void onFold(Runnable moved, boolean on) {
        foldMoved.remove(moved);
        if (on) foldMoved.add(moved);
    }

    private boolean fitsFullWidth(StreamWindow stream, Insets cutout) {
        int width = root.getWidth(), height = root.getHeight();
        if (width == 0 || height == 0) {
            // The first inset dispatch precedes measurement. Size that very first frame correctly.
            android.graphics.Point size = new android.graphics.Point();
            activity.getWindowManager().getDefaultDisplay().getRealSize(size);
            width = size.x;
            height = size.y;
        }
        return stream.fitsFullWidth(width, height - cutout.top - cutout.bottom);
    }

    private void setRootPadding(int left, int top, int right, int bottom) {
        root.setPadding(left, top, right, bottom);
        if (!streaming) return;
        expandTouchSurface(root, root.findViewById(R.id.backgroundTouchView));
        if (root instanceof android.view.ViewGroup) {
            android.view.ViewGroup group = (android.view.ViewGroup) root;
            for (int i = 0; i < group.getChildCount(); i++) {
                View child = group.getChildAt(i);
                if (child instanceof GameTouchControls) {
                    expandTouchSurface(root, child);
                    ((GameTouchControls) child).setSafeInsets(left, top, right, bottom);
                }
            }
        }
        if (activity instanceof StreamWindow) {
            ((StreamWindow) activity).onSafeAreaChanged(left, top, right, bottom);
        }
        Object observer = root.getTag(R.id.pad_safe_insets_observer);
        if (observer instanceof SafeInsetsListener) {
            ((SafeInsetsListener) observer).onSafeInsetsChanged(left, top, right, bottom);
        }
    }

    /**
     * Expands a full-frame touch target (backgroundTouchView or GameTouchControls) across root's
     * Safe Fit / cutout / hinge padding with top|left gravity so asymmetric insets always land at
     * [0, 0, root.getWidth(), root.getHeight()] and touches on a shifted or zoomed StreamView arrive
     * on one unsplit view.
     */
    public static void expandTouchSurface(View root, View target) {
        if (root == null || target == null) return;
        if (!(target.getLayoutParams() instanceof android.view.ViewGroup.MarginLayoutParams)) return;
        android.view.ViewGroup.MarginLayoutParams lp = (android.view.ViewGroup.MarginLayoutParams) target.getLayoutParams();
        int left = -root.getPaddingLeft();
        int top = -root.getPaddingTop();
        int right = -root.getPaddingRight();
        int bottom = -root.getPaddingBottom();
        boolean gravityChanged = false;
        if (lp instanceof android.widget.FrameLayout.LayoutParams) {
            android.widget.FrameLayout.LayoutParams flp = (android.widget.FrameLayout.LayoutParams) lp;
            int wanted = android.view.Gravity.TOP | android.view.Gravity.LEFT;
            if (flp.gravity != wanted) {
                flp.gravity = wanted;
                gravityChanged = true;
            }
        }
        if (gravityChanged || lp.leftMargin != left || lp.topMargin != top
                || lp.rightMargin != right || lp.bottomMargin != bottom) {
            lp.setMargins(left, top, right, bottom);
            target.setLayoutParams(lp);
        }
    }

    /**
     * Safe fit: the cutout's insets widened to keep the picture's corners on the lit panel inside
     * rounded screen corners (reported from Android 12) and clear of the swipe-home strip.
     */
    private Insets safeFitArea(Insets cutout) {
        int tl = 0, tr = 0, br = 0, bl = 0;
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.S) {
            WindowInsets platform = windowInsets.toWindowInsets();
            if (platform != null) {
                tl = cornerRadius(platform, RoundedCorner.POSITION_TOP_LEFT);
                tr = cornerRadius(platform, RoundedCorner.POSITION_TOP_RIGHT);
                br = cornerRadius(platform, RoundedCorner.POSITION_BOTTOM_RIGHT);
                bl = cornerRadius(platform, RoundedCorner.POSITION_BOTTOM_LEFT);
            }
        }
        return safeFitArea(cutout, windowInsets.getInsets(WindowInsetsCompat.Type.mandatorySystemGestures()), tl, tr, br, bl);
    }

    static Insets safeFitArea(Insets cutout, Insets gestures, int tl, int tr, int br, int bl) {
        return Insets.of(Math.max(gestures.left, SafeAreaPolicy.edgeInset(cutout.left, tl, bl)),
                Math.max(gestures.top, SafeAreaPolicy.edgeInset(cutout.top, tl, tr)),
                Math.max(gestures.right, SafeAreaPolicy.edgeInset(cutout.right, tr, br)),
                Math.max(gestures.bottom, SafeAreaPolicy.edgeInset(cutout.bottom, bl, br)));
    }

    @RequiresApi(Build.VERSION_CODES.S)
    private static int cornerRadius(WindowInsets insets, int position) {
        RoundedCorner corner = insets.getRoundedCorner(position);
        return corner == null ? 0 : corner.getRadius();
    }

    /**
     * The part of a camera cutout a bottom sheet must still keep clear of. Material passes the system bars through,
     * and pads an expanded sheet's top by the legacy system-window inset, which already holds a top cutout. Over an
     * immersive stream the status bar is hidden, so subtracting only the bars counted the cutout twice: a phone's
     * portrait stream menu began a second cutout's height (128 px on a Pixel-size screen) below the camera.
     */
    static Insets sheetSafeArea(Insets cutout, Insets bars, int materialTop) {
        return Insets.of(Math.max(0, cutout.left - bars.left), Math.max(0, cutout.top - Math.max(bars.top, materialTop)),
                Math.max(0, cutout.right - bars.right), Math.max(0, cutout.bottom - bars.bottom));
    }

    static Rect[] besideCrease(Rect within, Rect crease, int clear, int gutter, boolean rtl) {
        if (crease == null || !Rect.intersects(within, new Rect(crease.left - 1, crease.top - 1, crease.right + 1, crease.bottom + 1))) {
            return new Rect[] {within};
        }
        boolean upright = crease.height() >= crease.width();
        int off = upright ? clear - gutter : clear;
        Rect first = new Rect(within), last = new Rect(within);
        if (upright) {
            (rtl ? last : first).right = crease.left - off;
            (rtl ? first : last).left = crease.right + off;
        } else {
            first.bottom = crease.top - off;
            last.top = crease.bottom + off;
        }
        // A page that stands on one side of a half-open fold already has nothing on the other.
        if (first.isEmpty()) return new Rect[] {last};
        return last.isEmpty() ? new Rect[] {first} : new Rect[] {first, last};
    }

    public static Rect usablePane(Rect available, Rect hinge, boolean vertical, boolean rtl) {
        Rect pane = new Rect(available);
        if (hinge == null) return pane;
        // Keep every control in one contiguous pane, including zero-width separating folds.
        if (vertical && hinge.left <= pane.right && hinge.right >= pane.left &&
                hinge.bottom > pane.top && hinge.top < pane.bottom) {
            int leftEdge = Math.max(pane.left, Math.min(pane.right, hinge.left));
            int rightEdge = Math.max(pane.left, Math.min(pane.right, hinge.right));
            int left = leftEdge - pane.left;
            int right = pane.right - rightEdge;
            if (right > left || (right == left && rtl)) pane.left = rightEdge;
            else pane.right = leftEdge;
        } else if (!vertical && hinge.top <= pane.bottom && hinge.bottom >= pane.top &&
                hinge.right > pane.left && hinge.left < pane.right) {
            int topEdge = Math.max(pane.top, Math.min(pane.bottom, hinge.top));
            int bottomEdge = Math.max(pane.top, Math.min(pane.bottom, hinge.bottom));
            if (pane.bottom - bottomEdge > topEdge - pane.top) pane.top = bottomEdge;
            else pane.bottom = topEdge;
        }
        return pane;
    }

    /**
     * A PC's games: 3 columns on a phone and 7 on a TV, whatever their size, so a slot's place never depends on the screen. A wider
     * phone (a fold, landscape) and a handheld keep the cover's size and take more. Small covers add to each, large ones are
     * about a third wider.
     */
    public static int appColumns(GlassForm form, float widthDp, HomeView.Size size) {
        boolean large = size == HomeView.Size.LARGE;
        int columns;
        switch (form) {
            case TELEVISION:
                columns = large ? 5 : 7;
                break;
            case HANDHELD:
                columns = large ? Math.max(4, (int) (widthDp / 190)) : Math.max(5, (int) (widthDp / 150));
                break;
            default:
                columns = large ? Math.max(2, (int) (widthDp / 175)) : Math.max(3, (int) (widthDp / 130));
                break;
        }
        return size == HomeView.Size.SMALL ? columns + (form == GlassForm.PHONE ? 1 : 2) : columns;
    }
}

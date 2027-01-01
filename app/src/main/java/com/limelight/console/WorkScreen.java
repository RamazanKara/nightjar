/** Work's scrolling page and its one video surface, also while it fills the window. */
package com.limelight.console;

import android.annotation.SuppressLint;
import android.content.Context;
import android.content.pm.PackageManager;
import android.graphics.Color;
import android.graphics.Rect;
import android.view.Gravity;
import android.view.KeyEvent;
import android.view.LayoutInflater;
import android.view.MotionEvent;
import android.view.View;
import android.view.ViewGroup;
import android.widget.FrameLayout;
import android.widget.ScrollView;
import android.widget.TextView;

import androidx.activity.ComponentActivity;
import androidx.activity.OnBackPressedCallback;
import androidx.core.graphics.Insets;
import androidx.core.view.WindowCompat;
import androidx.core.view.WindowInsetsCompat;
import androidx.core.view.WindowInsetsControllerCompat;

import com.limelight.R;
import com.limelight.ui.AdaptiveLayout;
import com.limelight.ui.GlassHost;
import com.limelight.ui.StreamGlass;
import com.limelight.ui.StreamMenuHint;
import com.limelight.workstation.WorkSurfaceHost;

/**
 * The page reserves a place for the picture. Its sibling in the same scroll range draws
 * there, or alone over the whole window. No remove/add, even briefly: detaching a
 * SurfaceView destroys the decoder's output and drops the last picture of an idle PC.
 */
@SuppressLint("ViewConstructor")
final class WorkScreen extends ScrollView {
    private final FrameLayout area;
    private final Stage stage;
    private final View page;
    private final Rect margins = new Rect();
    private final int ring;
    private Insets safe = Insets.NONE;
    private int pageHeight;
    private int scrollBefore;
    private FrameLayout picture;
    private WorkSurfaceHost surface;
    private View expand;
    private View slot;
    private boolean revealPicture;
    private boolean expandFirstPicture;
    private View heading;
    private TextView hint;
    private final Runnable hideHint = () -> {
        if (hint != null) hint.setVisibility(GONE);
    };
    private final OnBackPressedCallback back = new OnBackPressedCallback(false) {
        @Override public void handleOnBackPressed() { leave(); }
    };

    WorkScreen(Context context, FrameLayout area, View page, int ring) {
        super(context);
        this.area = area;
        this.page = page;
        this.ring = ring;
        stage = new Stage(context);
        stage.setClipChildren(false);
        stage.addView(page);
        addView(stage, new LayoutParams(LayoutParams.MATCH_PARENT, LayoutParams.WRAP_CONTENT));
        place(area.getPaddingLeft(), area.getPaddingTop(), area.getPaddingRight(), area.getPaddingBottom());
        if (context instanceof ComponentActivity activity) {
            activity.getOnBackPressedDispatcher().addCallback(activity, back);
            // Home consumes insets at the root. Follow its dispatch just as Game does.
            AdaptiveLayout.attach(activity, activity.findViewById(android.R.id.content))
                    .setInsetsObserver(window -> {
                        int types = WindowInsetsCompat.Type.displayCutout() | WindowInsetsCompat.Type.ime();
                        // A swipe overlays immersive video. Only a smaller window keeps the bars.
                        if (activity.isInMultiWindowMode() && !AdaptiveLayout.windowCoversDisplay(activity)) {
                            types |= WindowInsetsCompat.Type.systemBars();
                        }
                        Insets next = window.getInsets(types);
                        if (full() && !safe.equals(next)) stage.requestLayout();
                        safe = next;
                    });
        }
    }

    void place(int left, int top, int right, int bottom) {
        margins.set(left, top, right, bottom);
        if (!full()) area.setPadding(left, top, right, bottom);
        else stage.requestLayout();
    }

    View bind(WorkSurfaceHost host, View button, View header, View content, View controls, View actions) {
        heading = header;
        scrollBefore = 0;
        revealPicture = true;
        surface = host;
        expand = button;
        picture = new FrameLayout(getContext()) {
            @Override public void addFocusables(java.util.ArrayList<View> views, int direction, int mode) {
                // A remote must reach the button before the PC can take the directional keys.
                if (full()) super.addFocusables(views, direction, mode);
                else expand.addFocusables(views, direction, mode);
            }
        };
        picture.addView(surface, new LayoutParams(LayoutParams.MATCH_PARENT, LayoutParams.MATCH_PARENT));
        int touch = getResources().getDimensionPixelSize(R.dimen.touch_target);
        int gap = getResources().getDimensionPixelSize(R.dimen.nj_space_s);
        LayoutParams corner = new LayoutParams(touch, touch, Gravity.TOP | Gravity.RIGHT);
        corner.setMargins(0, gap, gap, 0);
        expand.setContentDescription(getContext().getString(R.string.ws_full_screen));
        expand.setOnClickListener(v -> enter());
        picture.addView(expand, corner);
        stage.addView(picture);
        slot = new View(getContext()) {
            @Override protected void onMeasure(int widthSpec, int heightSpec) {
                int width = MeasureSpec.getSize(widthSpec);
                float aspect = surface.aspect();
                int height = Math.min(Math.round(width / aspect), Math.round(pageHeight * .7f));
                // Measure the actual labels at this width and text size. Leave the next group
                // just below the fold, or make room for all its lines and the fading edge.
                int head = page.getPaddingTop() + ((MarginLayoutParams) content.getLayoutParams()).topMargin;
                if (header.getVisibility() == VISIBLE) head += header.getMeasuredHeight();
                controls.measure(widthSpec, 0);
                int between = getResources().getDimensionPixelSize(R.dimen.nj_space_m);
                int room = pageHeight - head - controls.getMeasuredHeight() - 2 * between;
                if (height >= room) {
                    height = Math.min(height, Math.max(touch + 2 * gap, room));
                } else {
                    actions.measure(widthSpec, 0);
                    int fit = room - actions.getMeasuredHeight() - WorkScreen.this.getVerticalFadingEdgeLength();
                    height = Math.min(height, Math.max(touch + 2 * gap, fit));
                }
                setMeasuredDimension(Math.min(width, Math.round(height * aspect)), height);
            }
        };
        surface.setOnShapeChanged(() -> {
            if (host != surface) return;
            slot.requestLayout();
            if (expandFirstPicture) host.post(() -> {
                if (host == surface && expandFirstPicture && !host.isBlanked()) enter();
            });
        });
        return slot;
    }

    void unbind() {
        leave();
        if (picture != null) stage.removeView(picture);
        picture = null;
        surface = null;
        expand = null;
        slot = null;
        if (heading != null) heading.setVisibility(VISIBLE);
        heading = null;
        hint = null;
    }

    void showPicture(boolean show, boolean desktop) {
        // Only a new desktop visit on a touch device, once its primary picture arrives.
        // A switch made on the page, or a retained session being rebound, stays on the page.
        if (!show) {
            scrollBefore = 0;
            revealPicture = true;
            leave();
        }
        if (!desktop) expandFirstPicture = false;
        else if (show && picture.getVisibility() == GONE) {
            expandFirstPicture = getContext().getPackageManager().hasSystemFeature(PackageManager.FEATURE_TOUCHSCREEN);
        }
        int visibility = show ? VISIBLE : GONE;
        slot.setVisibility(visibility);
        picture.setVisibility(visibility);
    }

    boolean full() { return back.isEnabled(); }

    View expandButton() { return expand; }

    @Override public boolean onInterceptTouchEvent(MotionEvent event) {
        return !full() && super.onInterceptTouchEvent(event);
    }

    @Override public boolean dispatchKeyEventPreIme(KeyEvent event) {
        if (full() && event.getKeyCode() == KeyEvent.KEYCODE_BACK) return key(event);
        return super.dispatchKeyEventPreIme(event);
    }

    private void enter() {
        if (full() || !isShown() || picture.getVisibility() != VISIBLE) return;
        expandFirstPicture = false;
        scrollBefore = getScrollY();
        back.setEnabled(true);
        page.setVisibility(GONE);
        expand.setVisibility(GONE);
        area.setTranslationZ(getResources().getDimensionPixelSize(R.dimen.nj_space_xxl));
        area.setPadding(0, 0, 0, 0);
        setBackgroundColor(Color.BLACK);
        setVerticalFadingEdgeEnabled(false);
        setMargins(0);
        surface.resetZoom();
        surface.requestFocus();
        scrollTo(0, 0);
        bars(true);
        var firstRun = getContext().getSharedPreferences("FirstRun", Context.MODE_PRIVATE);
        if (!firstRun.getBoolean("work_full_screen_seen", false)) {
            boolean touch = getContext().getPackageManager().hasSystemFeature(PackageManager.FEATURE_TOUCHSCREEN);
            String message = StreamMenuHint.hasGamepad()
                    ? getContext().getString(R.string.ws_leave_full_screen_pad)
                    : getContext().getString(touch ? R.string.ws_leave_full_screen_touch : R.string.ws_leave_full_screen,
                            StreamMenuHint.backMethod(getContext()));
            hint = (TextView) LayoutInflater.from(getContext()).inflate(R.layout.stream_menu_hint, picture, false);
            StreamGlass.dressHud(hint);
            hint.setText(message);
            hint.setContentDescription(message + " " + getContext().getString(R.string.stream_menu_hint_close));
            hint.setOnClickListener(v -> hideHint.run());
            picture.addView(hint);
            hint.setVisibility(VISIBLE);
            postDelayed(hideHint, StreamMenuHint.SHOW_MS);
            firstRun.edit().putBoolean("work_full_screen_seen", true).apply();
        }
    }

    void leave() {
        expandFirstPicture = false;
        if (!full()) return;
        back.setEnabled(false);
        removeCallbacks(hideHint);
        hideHint.run();
        surface.closeKeyboard();
        surface.cancelTouch();
        surface.resetZoom();
        bars(false);
        area.setTranslationZ(0);
        area.setPadding(margins.left, margins.top, margins.right, margins.bottom);
        setMargins(-ring);
        setBackground(null);
        setVerticalFadingEdgeEnabled(true);
        page.setVisibility(VISIBLE);
        expand.setVisibility(VISIBLE);
        if (!isInTouchMode()) expand.requestFocus();
        revealPicture = true;
    }

    @Override protected void onLayout(boolean changed, int l, int t, int r, int b) {
        super.onLayout(changed, l, t, r, b);
        if (!revealPicture || full() || picture == null || picture.getVisibility() != VISIBLE) return;
        revealPicture = false;
        scrollTo(0, Math.min(picture.getTop(), scrollBefore));
    }

    private void setMargins(int margin) {
        LayoutParams params = (LayoutParams) getLayoutParams();
        params.setMargins(margin, 0, margin, 0);
        setLayoutParams(params);
    }

    private void bars(boolean hide) {
        if (!(getContext() instanceof ComponentActivity activity)) return;
        WindowInsetsControllerCompat controller = WindowCompat.getInsetsController(activity.getWindow(), this);
        if (hide) {
            controller.setSystemBarsBehavior(WindowInsetsControllerCompat.BEHAVIOR_SHOW_TRANSIENT_BARS_BY_SWIPE);
            controller.hide(WindowInsetsCompat.Type.systemBars());
        } else {
            controller.show(WindowInsetsCompat.Type.systemBars());
            controller.setSystemBarsBehavior(WindowInsetsControllerCompat.BEHAVIOR_DEFAULT);
        }
    }

    /** Before Home and its shortcuts. Back always returns to the page, Escape stays a PC key. */
    boolean key(KeyEvent event) {
        if (!full()) return false;
        int code = event.getKeyCode();
        if (code == KeyEvent.KEYCODE_BACK || code == KeyEvent.KEYCODE_BUTTON_B) {
            if (event.getAction() == KeyEvent.ACTION_UP && !event.isCanceled()) leave();
            return true;
        }
        return surface.dispatchKeyEvent(event) || KeyEvent.isGamepadButton(code);
    }

    @Override protected void onMeasure(int widthSpec, int heightSpec) {
        int height = MeasureSpec.getSize(heightSpec);
        if (pageHeight != height) {
            pageHeight = height;
            if (slot != null) slot.requestLayout();
        }
        if (!full() && heading != null) {
            boolean shortScreen = height <= 540 * getResources().getDisplayMetrics().density;
            heading.setVisibility(shortScreen && picture.getVisibility() == VISIBLE ? GONE : VISIBLE);
        }
        super.onMeasure(widthSpec, heightSpec);
    }

    private final class Stage extends ViewGroup {
        private final Rect bounds = new Rect();

        Stage(Context context) { super(context); }

        @Override protected void onMeasure(int widthSpec, int heightSpec) {
            int width = MeasureSpec.getSize(widthSpec);
            if (full()) {
                setMeasuredDimension(width, pageHeight);
                bounds.set(safe.left, safe.top, width - safe.right, pageHeight - safe.bottom);
                if (area.getParent() instanceof GlassHost glass && glass.hinge() != null) {
                    bounds.set(AdaptiveLayout.usablePane(bounds, glass.hinge(), GlassHost.isBook(glass.hinge()),
                            getLayoutDirection() == LAYOUT_DIRECTION_RTL));
                }
                measurePicture(bounds.width(), bounds.height());
            } else {
                page.measure(widthSpec, heightSpec);
                setMeasuredDimension(width, page.getMeasuredHeight());
                if (picture != null && picture.getVisibility() != GONE) {
                    measurePicture(slot.getMeasuredWidth(), slot.getMeasuredHeight());
                }
            }
        }

        private void measurePicture(int width, int height) {
            picture.measure(MeasureSpec.makeMeasureSpec(Math.max(1, width), MeasureSpec.EXACTLY),
                    MeasureSpec.makeMeasureSpec(Math.max(1, height), MeasureSpec.EXACTLY));
        }

        @Override protected void onLayout(boolean changed, int l, int t, int r, int b) {
            if (!full()) {
                int x = getLayoutDirection() == LAYOUT_DIRECTION_RTL ? getWidth() - page.getMeasuredWidth() : 0;
                page.layout(x, 0, x + page.getMeasuredWidth(), page.getMeasuredHeight());
                if (picture == null || picture.getVisibility() == GONE) return;
                slot.getDrawingRect(bounds);
                offsetDescendantRectToMyCoords(slot, bounds);
            }
            picture.layout(bounds.left, bounds.top, bounds.right, bounds.bottom);
        }
    }
}

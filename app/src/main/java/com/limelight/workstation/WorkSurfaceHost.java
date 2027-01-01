/** Live SurfaceView host with opaque blanking and WorkStation input routing. */
package com.limelight.workstation;

import android.content.Context;
import android.graphics.Canvas;
import android.graphics.Color;
import android.graphics.Rect;
import android.graphics.Region;
import android.os.Build;
import android.text.TextUtils;
import android.view.GestureDetector;
import android.view.Gravity;
import android.view.InputDevice;
import android.view.KeyCharacterMap;
import android.view.KeyEvent;
import android.view.MotionEvent;
import android.view.Surface;
import android.view.SurfaceHolder;
import android.view.SurfaceView;
import android.view.View;
import android.view.ViewConfiguration;
import android.view.inputmethod.InputMethodManager;
import android.widget.TextView;

import androidx.annotation.NonNull;
import androidx.annotation.Nullable;
import androidx.core.view.ViewConfigurationCompat;

import com.limelight.R;
import com.limelight.binding.input.touch.FingerTapGesture;
import com.limelight.ui.DesktopGestures;
import com.limelight.ui.StreamView;

/**
 * Hosts the {@link SurfaceView} that receives MediaCodec output for one Work display or
 * application window, keeps an opaque black cover over it whenever the decoder is blanked or the
 * session is detached, and routes touch, stylus, mouse, scroll and keyboard events through a
 * {@link WorkInputRouter}. No stream-time blur or translucent effect is used: the cover is a
 * plain opaque studio surface.
 */
public final class WorkSurfaceHost extends StreamView {
    /** Notified when the platform surface becomes available or is destroyed. */
    public interface Listener {
        void onSurfaceAvailable(@NonNull Surface surface);

        void onSurfaceDestroyed();
    }

    private final SurfaceView surfaceView;
    private int requestedRate;
    private int surfaceRate;

    static int desktopRate(boolean desktop, int target) {
        return desktop && target > 60 && target <= 240 ? target : 0;
    }

    void requestDesktopRate(boolean desktop, int target) {
        requestedRate = desktopRate(desktop, target);
        voteForRefreshRate();
    }

    private void voteForRefreshRate() {
        Surface surface = currentSurface;
        int rate = blanked ? 0 : requestedRate;
        if (Build.VERSION.SDK_INT < Build.VERSION_CODES.R || surfaceRate == rate
                || surface == null || !surface.isValid()) return;
        try {
            // The two-argument API only permits a seamless refresh change.
            surface.setFrameRate(rate, Surface.FRAME_RATE_COMPATIBILITY_DEFAULT);
            surfaceRate = rate;
        } catch (IllegalArgumentException | IllegalStateException unavailable) {
            // The display keeps its current mode.
        }
    }
    private final View blankCover;
    private final TextView blankMessage;
    private final TextView typingNote;
    @Nullable private WorkInputRouter inputRouter;
    @Nullable private Listener listener;
    @Nullable private Runnable userInteractionListener;
    @Nullable private GestureDetector resumeTap;
    private boolean releasedOnDown;
    @Nullable private Surface currentSurface;
    private long surfaceId;
    private long surfaceIncarnation;
    private int surfaceWidth;
    private int surfaceHeight;
    private int frameWidth;
    private int frameHeight;
    private boolean blanked = true;
    @Nullable private Runnable shapeChanged;
    @Nullable private DesktopGestures zoom;
    private final FingerTapGesture fingers = new FingerTapGesture();
    private final Rect content = new Rect();
    private boolean localGesture;
    static final long WINDOW_CHANGE_MS = 500;
    private final Runnable coverLate = () -> {
        setBlanked(true);
        setSurfaceTarget(0L, 0L, 0, 0);
    };

    public WorkSurfaceHost(@NonNull Context context) {
        super(context);
        setClipChildren(true);
        setClipToPadding(true);
        setBackgroundColor(Color.BLACK);
        setFocusable(true);
        setFocusableInTouchMode(true);
        setSaveEnabled(false);
        setSaveFromParentEnabled(false);

        surfaceView = new SurfaceView(context) {
            /** Without this, what lies beside this host would turn black where the bars reach. */
            @Override
            public boolean gatherTransparentRegion(@Nullable Region region) {
                if (region == null) return super.gatherTransparentRegion(null);
                Region allowed = new Region(region);
                int[] at = new int[2];
                WorkSurfaceHost.this.getLocationInWindow(at);
                allowed.op(at[0], at[1], at[0] + WorkSurfaceHost.this.getWidth(),
                        at[1] + WorkSurfaceHost.this.getHeight(), Region.Op.UNION);
                boolean opaque = super.gatherTransparentRegion(region);
                region.op(allowed, Region.Op.INTERSECT);
                return opaque;
            }
        };
        surfaceView.setFocusable(false);
        surfaceView.setSaveEnabled(false);
        initializeSurface(surfaceView);
        surfaceView.getHolder().addCallback(new SurfaceHolder.Callback() {
            @Override
            public void surfaceCreated(@NonNull SurfaceHolder holder) {
                Surface surface = holder.getSurface();
                if (surface == null) return;
                currentSurface = surface;
                voteForRefreshRate();
                if (listener != null) listener.onSurfaceAvailable(surface);
            }

            @Override
            public void surfaceChanged(@NonNull SurfaceHolder holder, int format,
                                       int width, int height) {
                updateLetterbox();
            }

            @Override
            public void surfaceDestroyed(@NonNull SurfaceHolder holder) {
                currentSurface = null;
                surfaceRate = 0;
                if (listener != null) listener.onSurfaceDestroyed();
                setBlanked(true);
            }
        });

        blankCover = new View(context);
        blankCover.setBackgroundColor(Color.BLACK);
        blankCover.setImportantForAccessibility(View.IMPORTANT_FOR_ACCESSIBILITY_NO);
        blankCover.setClickable(false);
        blankCover.setFocusable(false);
        blankCover.setVisibility(VISIBLE);
        addView(blankCover, new LayoutParams(
                LayoutParams.MATCH_PARENT, LayoutParams.MATCH_PARENT));

        blankMessage = addNote(Gravity.CENTER);
        typingNote = addNote(Gravity.TOP | Gravity.CENTER_HORIZONTAL);
    }

    private TextView addNote(int gravity) {
        TextView note = WorkStyle.note(getContext());
        note.setAccessibilityLiveRegion(View.ACCESSIBILITY_LIVE_REGION_POLITE);
        note.setVisibility(GONE);
        LayoutParams place = new LayoutParams(
                LayoutParams.WRAP_CONTENT, LayoutParams.WRAP_CONTENT, gravity);
        int clear = getResources().getDimensionPixelSize(R.dimen.nj_space_xl);
        place.setMargins(clear, clear, clear, clear);
        addView(note, place);
        return note;
    }

    private static void say(@NonNull TextView note, @Nullable CharSequence message) {
        if (TextUtils.equals(note.getText(), message == null ? "" : message)) return;
        note.setText(message);
        note.setVisibility(note.length() > 0 ? VISIBLE : GONE);
    }

    /** Says why there is no picture, or over the last one why it stands still. */
    public void setBlankMessage(@Nullable CharSequence message) {
        say(blankMessage, message);
    }

    public TextView blankMessage() {
        return blankMessage;
    }

    /** Says that keys or taps didn't reach the PC. */
    public void setTypingNote(@Nullable CharSequence message) {
        say(typingNote, message);
    }

    public TextView typingNote() {
        return typingNote;
    }

    public SurfaceView surfaceView() {
        return surfaceView;
    }

    public View blankCover() {
        return blankCover;
    }

    /** Registers the decoder surface lifecycle listener. */
    public void setListener(@Nullable Listener listener) {
        this.listener = listener;
        if (listener != null && currentSurface != null) {
            listener.onSurfaceAvailable(currentSurface);
        }
    }

    /** Binds or clears the Work input router used for every event on this surface. */
    public void setInputRouter(@Nullable WorkInputRouter router) {
        this.inputRouter = router;
        if (router != null) {
            router.setTouchSlop(ViewConfiguration.get(getContext()).getScaledTouchSlop());
            router.setNotchPixels(ViewConfigurationCompat.getScaledVerticalScrollFactor(
                    ViewConfiguration.get(getContext()), getContext()));
        }
        applyRouterViewport();
    }

    /** Focus can retry refused input. A deliberate release needs a tap on the picture. */
    public void setUserInteractionListener(@Nullable Runnable listener, @Nullable Runnable resumeInput) {
        userInteractionListener = listener;
        resumeTap = resumeInput == null ? null : new GestureDetector(getContext(),
                new GestureDetector.SimpleOnGestureListener() {
                    @Override public boolean onSingleTapUp(MotionEvent tap) {
                        if (!blanked && inputRouter != null
                                && inputRouter.mapPoint(tap.getX(), tap.getY(), new float[2])) {
                            resumeInput.run();
                        }
                        return true;
                    }
                });
    }

    /** Selects the Work surface id and client dimensions mapped by the input router. */
    public void setSurfaceTarget(long surfaceId, int width, int height) {
        setSurfaceTarget(surfaceId, 0L, width, height);
    }

    /** Selects the full 64-bit Work surface id, incarnation, and client dimensions. */
    public void setSurfaceTarget(long surfaceId, long incarnation, int width, int height) {
        width = Math.max(0, width);
        height = Math.max(0, height);
        boolean changed = surfaceWidth != width || surfaceHeight != height;
        if (!changed && this.surfaceId == surfaceId && surfaceIncarnation == incarnation) return;
        this.surfaceId = surfaceId;
        this.surfaceIncarnation = incarnation;
        this.surfaceWidth = width;
        this.surfaceHeight = height;
        if (changed && shapeChanged != null) {
            resetZoom();
            shapeChanged.run();
        }
        applyRouterViewport();
    }

    /** The picture may occupy only part of its encoded frame. */
    public float aspect() {
        return surfaceWidth > 0 && surfaceHeight > 0 ? (float) surfaceWidth / surfaceHeight : 16f / 9;
    }

    /** Only the primary picture on Home has a surrounding page and local gestures. */
    public void setOnShapeChanged(@NonNull Runnable listener) {
        shapeChanged = listener;
        zoom = new DesktopGestures(getContext(), this, () -> {
            if (inputRouter != null) inputRouter.cancelTouch();
        }, () -> { });
        setInputCallbacks(new InputCallbacks() {
            @Override public boolean handleKeyDown(KeyEvent event) { return false; }
            @Override public boolean handleKeyUp(KeyEvent event) { return false; }
            @Override public boolean handleTextInput(CharSequence text) {
                if (!hasFocus() || inputRouter == null || text == null) return false;
                // Work has a HID keyboard, no text channel. Some IMEs commit even in raw key mode.
                KeyEvent[] keys = KeyCharacterMap.load(KeyCharacterMap.VIRTUAL_KEYBOARD)
                        .getEvents(text.toString().toCharArray());
                if (keys == null) return false;
                for (KeyEvent event : keys) inputRouter.handleKeyEvent(event, true);
                return true;
            }
        });
    }

    /** The same three-finger tap as on the game stream. */
    public void toggleKeyboard() {
        if (isTextInputEnabled()) {
            closeKeyboard();
        } else if (inputRouter != null && !blanked && requestFocus()) {
            resetZoom();
            setTextInputEnabled(true);
            InputMethodManager ime = (InputMethodManager) getContext().getSystemService(Context.INPUT_METHOD_SERVICE);
            if (ime != null) ime.showSoftInput(this, 0);
        }
    }

    public void closeKeyboard() {
        if (!isTextInputEnabled()) return;
        setTextInputEnabled(false);
        InputMethodManager ime = (InputMethodManager) getContext().getSystemService(Context.INPUT_METHOD_SERVICE);
        if (ime != null) ime.hideSoftInputFromWindow(getWindowToken(), 0);
    }

    /** A drag cannot carry on at the new coordinates when the page comes back. */
    public void cancelTouch() {
        if (inputRouter != null) inputRouter.cancelTouch();
        fingers.reset();
        localGesture = true;
    }

    public void resetZoom() {
        if (zoom != null) {
            zoom.cancelTouch();
            zoom.reset();
        }
    }

    /** The size of the frames, in which the PC centres the surface. 0: as the surface itself. */
    public void setFrameSize(int width, int height) {
        if (frameWidth == width && frameHeight == height) return;
        frameWidth = Math.max(0, width);
        frameHeight = Math.max(0, height);
        updateLetterbox();
    }

    public long surfaceId() {
        return surfaceId;
    }

    public long surfaceIncarnation() {
        return surfaceIncarnation;
    }

    /**
     * Shows or removes the opaque black cover over the surface. The screen stays on while a
     * picture shows, as in a stream: screen timeout would pause the session under its viewer.
     */
    public void setBlanked(boolean blanked) {
        removeCallbacks(coverLate);
        this.blanked = blanked;
        voteForRefreshRate();
        if (blanked) closeKeyboard();
        blankCover.setVisibility(blanked ? VISIBLE : GONE);
        setKeepScreenOn(!blanked);
    }

    /**
     * The picture is no longer valid, and another window's is about to take its place. The last
     * one stays on the screen as it is, but not for longer than {@link #WINDOW_CHANGE_MS}. What is
     * tapped on it still says which window was meant, and the native session decides what becomes
     * of it.
     */
    public void setBlankedSoon() {
        surfaceId = 0L;
        surfaceIncarnation = 0L;
        if (blanked) return;
        blanked = true;
        postDelayed(coverLate, WINDOW_CHANGE_MS);
    }

    public boolean isBlanked() {
        return blanked;
    }

    /** Work positions the whole host itself. Only the video inside it is centered. */
    @Override protected void applyGravity() { }

    @Override protected void onMeasure(int widthSpec, int heightSpec) {
        // Size the decoder surface in this layout pass, including the first after rotation.
        if (MeasureSpec.getMode(widthSpec) == MeasureSpec.EXACTLY
                && MeasureSpec.getMode(heightSpec) == MeasureSpec.EXACTLY) {
            updateLetterbox(MeasureSpec.getSize(widthSpec), MeasureSpec.getSize(heightSpec));
        }
        super.onMeasure(widthSpec, heightSpec);
    }

    /** The page around this doesn't clip it, and the bars would cut their hole into what is beside. */
    @Override
    protected void dispatchDraw(@NonNull Canvas canvas) {
        int saved = canvas.save();
        canvas.clipRect(0, 0, getWidth(), getHeight());
        super.dispatchDraw(canvas);
        canvas.restoreToCount(saved);
    }

    private void applySurfaceLayout(int width, int height) {
        LayoutParams existing = surfaceView.getLayoutParams() instanceof LayoutParams
                ? (LayoutParams) surfaceView.getLayoutParams() : null;
        if (existing != null && existing.width == width && existing.height == height
                && existing.gravity == Gravity.CENTER) {
            return;
        }
        surfaceView.setLayoutParams(new LayoutParams(width, height, Gravity.CENTER));
    }

    private void updateLetterbox() {
        updateLetterbox(getWidth(), getHeight());
    }

    private void updateLetterbox(int viewWidth, int viewHeight) {
        WorkInputRouter router = inputRouter;
        if (viewWidth <= 0 || viewHeight <= 0) return;
        if (surfaceWidth <= 0 || surfaceHeight <= 0) {
            applySurfaceLayout(LayoutParams.MATCH_PARENT, LayoutParams.MATCH_PARENT);
            content.set(0, 0, viewWidth, viewHeight);
            if (router != null) router.setContentRect(content);
            return;
        }
        float scale = Math.min((float) viewWidth / surfaceWidth,
                (float) viewHeight / surfaceHeight);
        int contentWidth = Math.max(1, Math.round(surfaceWidth * scale));
        int contentHeight = Math.max(1, Math.round(surfaceHeight * scale));
        // The view keeps the frame's shape, so no device can distort it. The bars reach out of the
        // content, over this host's own black and beyond its edge, where nobody sees them.
        float inFrame = Math.min((float) frameWidth / surfaceWidth,
                (float) frameHeight / surfaceHeight);
        if (inFrame > 0) {
            applySurfaceLayout(Math.round(frameWidth * scale / inFrame),
                    Math.round(frameHeight * scale / inFrame));
        } else {
            applySurfaceLayout(contentWidth, contentHeight);
        }
        int left = (viewWidth - contentWidth) / 2;
        int top = (viewHeight - contentHeight) / 2;
        content.set(left, top, left + contentWidth, top + contentHeight);
        if (zoom != null && zoom.viewport().isTransformed()) zoom.syncBounds();
        else if (router != null) router.setContentRect(content);
    }

    @Override public void setVideoTransform(float scale, float x, float y) {
        // The encoded frame may extend outside this host. Zoom around the host's origin.
        super.setVideoTransform(scale, x + surfaceView.getLeft() * (scale - 1),
                y + surfaceView.getTop() * (scale - 1));
        if (inputRouter != null && !content.isEmpty()) {
            inputRouter.setContentRect(scale == 1 && x == 0 && y == 0 ? content : new Rect(
                    Math.round(content.left * scale + x), Math.round(content.top * scale + y),
                    Math.round(content.right * scale + x), Math.round(content.bottom * scale + y)));
        }
    }

    private void applyRouterViewport() {
        WorkInputRouter router = inputRouter;
        if (router != null) {
            router.setSurface(surfaceId, surfaceIncarnation, surfaceWidth, surfaceHeight);
        }
        updateLetterbox();
    }

    @Override
    protected void onFocusChanged(boolean gainFocus, int direction,
                                  @Nullable Rect previouslyFocusedRect) {
        super.onFocusChanged(gainFocus, direction, previouslyFocusedRect);
        if (gainFocus && userInteractionListener != null) {
            userInteractionListener.run();
        }
        if (!gainFocus) {
            closeKeyboard();
            if (inputRouter != null) inputRouter.releaseKeys();
        }
    }

    private boolean localGesture(MotionEvent event) {
        if (zoom == null || event.getToolType(0) != MotionEvent.TOOL_TYPE_FINGER) return false;
        int action = event.getActionMasked();
        if (action == MotionEvent.ACTION_DOWN) {
            localGesture = false;
            fingers.reset();
        } else if (action == MotionEvent.ACTION_POINTER_DOWN) {
            if (event.getPointerCount() >= 3) {
                if (!localGesture) inputRouter.cancelTouch();
                localGesture = true;
            }
            if (getParent() != null) getParent().requestDisallowInterceptTouchEvent(true);
            if (event.getPointerCount() == 3 && !fingers.isStarted()) {
                fingers.start(event.getEventTime(), event.getPointerId(0), event.getX(), event.getY());
            }
        }
        float slop = 40 * getResources().getDisplayMetrics().density;
        if (fingers.isStarted()) {
            fingers.pointers(event.getPointerCount());
            int i = event.findPointerIndex(fingers.pointerId());
            if (i >= 0) fingers.move(event.getX(i), event.getY(i));
            if (action == MotionEvent.ACTION_CANCEL) fingers.reset();
            if (action == MotionEvent.ACTION_UP && fingers.finish(event.getEventTime(), slop) == 3) {
                toggleKeyboard();
            }
        }
        zoom.holdPicture(fingers.isPossible(event.getEventTime(), slop));
        // At fit, parallel fingers scroll the desktop. Once a pinch owns
        // the gesture or the picture is magnified, pan and zoom stay here.
        boolean scroll = !localGesture && !releasedOnDown && inputRouter.usesDesktopTouch()
                && !zoom.viewport().isTransformed();
        localGesture |= scroll ? zoom.onTouch(event, false, true) : zoom.onPanAndPinch(event);
        return localGesture;
    }

    @Override
    public boolean dispatchTouchEvent(MotionEvent event) {
        if (event != null && event.getActionMasked() == MotionEvent.ACTION_DOWN) {
            // A keyboard shortcut can release input while a finger is already down.
            releasedOnDown = !blanked && inputRouter != null && inputRouter.isInputReleased();
            requestFocus();
            if (userInteractionListener != null) {
                userInteractionListener.run();
            }
        }
        WorkInputRouter router = inputRouter;
        if (router == null || event == null) return super.dispatchTouchEvent(event);
        boolean local = localGesture(event);
        if (releasedOnDown && resumeTap != null) {
            // Keep pinch and pan local, and never send the tap that restored control to the PC.
            resumeTap.onTouchEvent(event);
            return true;
        }
        if (local) return true;
        int toolType = actionToolType(event);
        boolean handled;
        if (toolType == MotionEvent.TOOL_TYPE_STYLUS || toolType == MotionEvent.TOOL_TYPE_ERASER) {
            handled = router.handleStylus(event);
        } else if (isMouseSource(event)) {
            handled = router.handlePointerMotion(event);
        } else {
            handled = router.handleTouch(event);
            if (handled && router.usesDesktopTouch() && event.getActionMasked() == MotionEvent.ACTION_DOWN
                    && getParent() != null) {
                getParent().requestDisallowInterceptTouchEvent(true);
            }
        }
        return handled || super.dispatchTouchEvent(event);
    }

    @Override
    public boolean onGenericMotionEvent(MotionEvent event) {
        WorkInputRouter router = inputRouter;
        if (router != null && event != null) {
            int toolType = actionToolType(event);
            if (toolType == MotionEvent.TOOL_TYPE_STYLUS
                    || toolType == MotionEvent.TOOL_TYPE_ERASER) {
                if (router.handleStylus(event)) return true;
            } else if (event.getActionMasked() == MotionEvent.ACTION_SCROLL) {
                if (router.handleScroll(event)) return true;
            } else if (isMouseSource(event)) {
                if (router.handlePointerMotion(event)) return true;
            }
        }
        return super.onGenericMotionEvent(event);
    }

    @Override
    public boolean dispatchKeyEvent(KeyEvent event) {
        WorkInputRouter router = inputRouter;
        if (router != null && event != null) {
            boolean focused = hasFocus();
            if (router.handleKeyEvent(event, focused)) return true;
        }
        return super.dispatchKeyEvent(event);
    }

    private static int actionToolType(@NonNull MotionEvent event) {
        int count = event.getPointerCount();
        if (count <= 0) return MotionEvent.TOOL_TYPE_UNKNOWN;
        int index = Math.max(0, Math.min(event.getActionIndex(), count - 1));
        return event.getToolType(index);
    }

    private static boolean isMouseSource(MotionEvent event) {
        int source = event.getSource();
        if ((source & InputDevice.SOURCE_MOUSE) == InputDevice.SOURCE_MOUSE) return true;
        if ((source & InputDevice.SOURCE_TRACKBALL) == InputDevice.SOURCE_TRACKBALL) return true;
        return actionToolType(event) == MotionEvent.TOOL_TYPE_MOUSE;
    }
}

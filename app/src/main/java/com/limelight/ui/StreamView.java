package com.limelight.ui;

import android.content.Context;
import android.graphics.Bitmap;
import android.graphics.Canvas;
import android.graphics.Paint;
import android.graphics.Rect;
import android.graphics.Region;
import android.os.SystemClock;
import android.text.InputType;
import android.util.AttributeSet;
import android.view.Gravity;
import android.view.KeyCharacterMap;
import android.view.KeyEvent;
import android.view.SurfaceView;
import android.view.SurfaceHolder;
import android.view.ViewGroup;
import android.view.inputmethod.BaseInputConnection;
import android.view.inputmethod.EditorInfo;
import android.view.inputmethod.InputConnection;
import android.view.inputmethod.InputMethodManager;
import android.widget.FrameLayout;

/**
 * Container hosting the stream {@link SurfaceView}, managing video
 * scaling, picture offset, keyboard pan, and soft-keyboard IME input.
 */
public class StreamView extends FrameLayout {
    private final VideoScaling scaling = new VideoScaling();
    private int scalingMode = VideoScaling.STRETCH, alignment = VideoScaling.CENTER;
    private int videoWidth, videoHeight;
    // Decoded picture over the stream it carries, 1 unless the decoder leaves encoder padding on
    // the right and bottom uncropped (AV1 from AMD encoders at widths not divisible by 64).
    private float paddedScaleX = 1, paddedScaleY = 1;
    private InputCallbacks inputCallbacks;
    private HostTextField hostTextField;
    private boolean textInputEnabled;
    private boolean pressPosted;
    private SurfaceView surfaceView;
    private HeldPicture heldPicture;

    /** A copy of the whole decoded picture, with the padding it had around the stream ({@link #setDecodedPadding}). */
    public static final class HeldPicture {
        private final Bitmap copy;
        private final float paddedScaleX, paddedScaleY;

        private HeldPicture(Bitmap copy, float paddedScaleX, float paddedScaleY) {
            this.copy = copy;
            this.paddedScaleX = paddedScaleX;
            this.paddedScaleY = paddedScaleY;
        }
    }

    public void initializeSurface() {
        initializeSurface(new SurfaceView(getContext()));
    }

    /** Work clips the transparent region of its surface to the picture on the page. */
    protected final void initializeSurface(SurfaceView output) {
        surfaceView = output;
        disableAutoHandwriting(surfaceView);
        addView(surfaceView, new LayoutParams(LayoutParams.MATCH_PARENT, LayoutParams.MATCH_PARENT));
    }

    public SurfaceHolder getHolder() {
        return surfaceView.getHolder();
    }

    public SurfaceView getSurfaceView() {
        return surfaceView;
    }

    /**
     * Requests a frame rate on this container and its child video view on Android 15+ (API 35+).
     * Android does not propagate {@code View.setRequestedFrameRate()} from a parent {@code ViewGroup}
     * to its {@code SurfaceView}, and some OEM ROMs also watch UI container
     * votes alongside the video child, so this sets both.
     */
    public void setVideoRequestedFrameRate(float frameRate) {
        if (android.os.Build.VERSION.SDK_INT < android.os.Build.VERSION_CODES.VANILLA_ICE_CREAM) {
            return;
        }
        setRequestedFrameRate(frameRate);
        if (surfaceView != null) {
            surfaceView.setRequestedFrameRate(frameRate);
        }
    }

    public void setVideoTransform(float scale, float x, float y) {
        if (surfaceView == null) return;
        surfaceView.setPivotX(0); surfaceView.setPivotY(0);
        surfaceView.setScaleX(scale); surfaceView.setScaleY(scale);
        surfaceView.setTranslationX(x); surfaceView.setTranslationY(y);
    }

    /**
     * Width and height of the whole picture on {@code display}, zoom included, or {0, 0} where they aren't known: before
     * layout, and where Android scales the window to the panel (a TV drawing its apps at 1080p in a 4K mode).
     */
    public int[] drawnSize(android.view.Display display) {
        if (surfaceView == null || display == null) return new int[2];
        android.graphics.Point window = new android.graphics.Point();
        display.getRealSize(window);
        android.view.Display.Mode panel = display.getMode();
        if (panel == null ||
                Math.max(window.x, window.y) != Math.max(panel.getPhysicalWidth(), panel.getPhysicalHeight()) ||
                Math.min(window.x, window.y) != Math.min(panel.getPhysicalWidth(), panel.getPhysicalHeight())) {
            return new int[2];
        }
        return new int[] {Math.round(getWidth() * surfaceView.getScaleX()), Math.round(getHeight() * surfaceView.getScaleY())};
    }

    /**
     * Sizes this view to the video's rectangle in the space its parent gives it, which may be larger
     * than that space (Fill, 1:1). Touch and pointer mapping work in this view's coordinates, so they
     * follow every mode without their own transform.
     */
    public void setVideoScaling(int mode, int alignment, int videoWidth, int videoHeight) {
        if (mode == scalingMode && alignment == this.alignment &&
                videoWidth == this.videoWidth && videoHeight == this.videoHeight) {
            return;
        }
        scalingMode = mode;
        this.alignment = alignment;
        this.videoWidth = videoWidth;
        this.videoHeight = videoHeight;
        applyGravity();
        requestLayout();
    }

    /**
     * Enlarges the video inside this view by the decoder's uncropped padding and clips it, so the
     * stream fills this view and lines up with touch and pointer mapping, which stay in this view's
     * coordinates.
     */
    public void setDecodedPadding(int decodedWidth, int decodedHeight, int shownWidth, int shownHeight) {
        float scaleX = 1, scaleY = 1;
        if (shownWidth > 0 && shownHeight > 0 && decodedWidth >= shownWidth && decodedHeight >= shownHeight) {
            scaleX = (float) decodedWidth / shownWidth;
            scaleY = (float) decodedHeight / shownHeight;
        }
        if (scaleX != paddedScaleX || scaleY != paddedScaleY) {
            paddedScaleX = scaleX;
            paddedScaleY = scaleY;
            requestLayout();
        }
    }

    /** {@code copy}, taken of this view's video as it is laid out now, for {@link #holdPicture} here or in the next stream's view. */
    public HeldPicture heldPicture(Bitmap copy) {
        return new HeldPicture(copy, paddedScaleX, paddedScaleY);
    }

    /** Draws a picture over the video, exactly where the video is in every scaling mode; null takes it away. */
    public void holdPicture(HeldPicture picture) {
        if (picture == heldPicture) return;
        heldPicture = picture;
        // The window's see-through region (gatherTransparentRegion) is worked out at layout only.
        requestLayout();
        invalidate();
    }

    public boolean holdsPicture() {
        return heldPicture != null;
    }

    /**
     * A SurfaceView tells Android that the window shows nothing where the video is, and Android then leaves out what
     * this view draws there: the next stream's screen stayed black under its held picture (Retroid, Android 13).
     */
    @Override
    public boolean gatherTransparentRegion(Region region) {
        boolean opaque = super.gatherTransparentRegion(region);
        if (heldPicture != null && region != null) {
            int[] at = new int[2];
            getLocationInWindow(at);
            region.op(at[0], at[1], at[0] + getWidth(), at[1] + getHeight(), Region.Op.DIFFERENCE);
        }
        return opaque;
    }

    @Override
    protected void dispatchDraw(Canvas canvas) {
        super.dispatchDraw(canvas);
        if (heldPicture == null) return;
        canvas.save();
        // The desktop zoom moves only the video in this view.
        if (surfaceView != null) canvas.concat(surfaceView.getMatrix());
        canvas.clipRect(0, 0, getWidth(), getHeight());
        canvas.drawBitmap(heldPicture.copy, null, new Rect(0, 0, Math.round(getWidth() * heldPicture.paddedScaleX),
                Math.round(getHeight() * heldPicture.paddedScaleY)), new Paint(Paint.FILTER_BITMAP_FLAG));
        canvas.restore();
    }

    @Override
    protected void onAttachedToWindow() {
        super.onAttachedToWindow();
        applyGravity();
    }

    protected void applyGravity() {
        ViewGroup.LayoutParams params = getLayoutParams();
        if (!(params instanceof FrameLayout.LayoutParams)) return;
        FrameLayout.LayoutParams frame = (FrameLayout.LayoutParams) params;
        int gravity = VideoScaling.alignsTop(scalingMode, alignment) ?
                Gravity.TOP | Gravity.CENTER_HORIZONTAL : Gravity.CENTER;
        if (frame.gravity != gravity) {
            frame.gravity = gravity;
            setLayoutParams(frame);
        }
    }

    public void setInputCallbacks(InputCallbacks callbacks) {
        this.inputCallbacks = callbacks;
    }

    /**
     * Temporarily enables or revokes soft-keyboard text input on the stream view. Keeping the
     * stream view out of text-editor mode while the soft keyboard is closed prevents Android 13+
     * and OEM handwriting IMEs (e.g. Samsung S Pen, Xiaomi) from hijacking stylus strokes over
     * the stream (adapted from Moonlight V+, PR #863).
     */
    public void setTextInputEnabled(boolean enabled) {
        if (textInputEnabled == enabled) return;
        textInputEnabled = enabled;
        if (!enabled && hostTextField != null) {
            hostTextField.finishComposing();
        }
        InputMethodManager inputManager = (InputMethodManager) getContext().getSystemService(Context.INPUT_METHOD_SERVICE);
        if (inputManager != null) inputManager.restartInput(this);
    }

    /** Returns whether the stream view currently exposes an active IME {@link InputConnection}. */
    public boolean isTextInputEnabled() {
        return textInputEnabled;
    }

    /**
     * The host's focused text field the soft keyboard types into, or null to send raw keys
     * (TYPE_NULL), as without text field notices. Restarts the IME's input with the field's type
     * only while text input is active so stylus strokes remain isolated when the IME is hidden.
     */
    public void setHostTextField(HostTextField field) {
        if (field == hostTextField) return;
        // What the old field composed is already on the host: the IME starts over with the new one.
        if (hostTextField != null) hostTextField.finishComposing();
        hostTextField = field;
        if (textInputEnabled) {
            InputMethodManager inputManager = (InputMethodManager) getContext().getSystemService(Context.INPUT_METHOD_SERVICE);
            if (inputManager != null) inputManager.restartInput(this);
        }
    }

    /**
     * A tap or click on the stream may move the host's caret or focus before the host's notice
     * comes: the IME starts over on a fresh copy of the field instead of finishing a word against
     * the text it typed before. Posted, so the press itself reaches the host first.
     */
    public void onStreamPress(android.view.MotionEvent event) {
        int action = event.getActionMasked();
        if (hostTextField == null || pressPosted || (action != android.view.MotionEvent.ACTION_DOWN &&
                action != android.view.MotionEvent.ACTION_BUTTON_PRESS)) {
            return;
        }
        // A mouse click is both a touch down and a button press: one restart.
        pressPosted = true;
        post(() -> {
            pressPosted = false;
            HostTextField field = hostTextField;
            if (field != null) setHostTextField(field.fresh());
        });
    }

    public HostTextField getHostTextField() {
        return hostTextField;
    }

    public StreamView(Context context) {
        super(context);
        init();
    }

    public StreamView(Context context, AttributeSet attrs) {
        super(context, attrs);
        init();
    }

    public StreamView(Context context, AttributeSet attrs, int defStyleAttr) {
        super(context, attrs, defStyleAttr);
        init();
    }

    public StreamView(Context context, AttributeSet attrs, int defStyleAttr, int defStyleRes) {
        super(context, attrs, defStyleAttr, defStyleRes);
        init();
    }

    private void init() {
        setClipChildren(false);
        setClipToPadding(false);
        // Stylus strokes over the video belong to the remote host; opt out of Android 13+
        // automatic stylus handwriting initiation so OEM IMEs never hijack pen gestures.
        disableAutoHandwriting(this);
    }

    /** Disables Android 13+ automatic stylus handwriting initiation on {@code view}. */
    static void disableAutoHandwriting(android.view.View view) {
        if (view != null && android.os.Build.VERSION.SDK_INT >= android.os.Build.VERSION_CODES.TIRAMISU) {
            view.setAutoHandwritingEnabled(false);
        }
    }

    @Override
    public boolean onCheckIsTextEditor() {
        return textInputEnabled;
    }

    @Override
    public InputConnection onCreateInputConnection(EditorInfo outAttrs) {
        if (!textInputEnabled) {
            return null;
        }
        HostTextField field = hostTextField;
        if (field != null) {
            outAttrs.inputType = field.inputType();
            outAttrs.imeOptions = field.imeOptions();
            outAttrs.initialSelStart = outAttrs.initialSelEnd = field.cursor();
            outAttrs.initialCapsMode = field.capsMode(outAttrs.inputType);
            return new HostFieldConnection(field);
        }
        outAttrs.inputType = InputType.TYPE_NULL;
        outAttrs.imeOptions = EditorInfo.IME_ACTION_NONE | EditorInfo.IME_FLAG_NO_EXTRACT_UI |
                EditorInfo.IME_FLAG_NO_FULLSCREEN;
        return new BaseInputConnection(this, false) {
            @Override
            public boolean commitText(CharSequence text, int newCursorPosition) {
                getEditable().clear();
                if (!textInputEnabled) return true;
                return inputCallbacks != null && inputCallbacks.handleTextInput(text);
            }

            @Override
            public boolean deleteSurroundingText(int beforeLength, int afterLength) {
                if (!textInputEnabled) return true;
                // Some IMEs use deletion calls even with TYPE_NULL. The text lives on the host.
                for (int i = 0; i < beforeLength; i++) {
                    sendKeyPress(KeyEvent.KEYCODE_DEL);
                }
                for (int i = 0; i < afterLength; i++) {
                    sendKeyPress(KeyEvent.KEYCODE_FORWARD_DEL);
                }
                return true;
            }

            @Override
            public boolean deleteSurroundingTextInCodePoints(int beforeLength, int afterLength) {
                return deleteSurroundingText(beforeLength, afterLength);
            }

            @Override
            public boolean sendKeyEvent(KeyEvent event) {
                if (!textInputEnabled) return false;
                return super.sendKeyEvent(event);
            }

            private void sendKeyPress(int keyCode) {
                long now = SystemClock.uptimeMillis();
                sendKeyEvent(new KeyEvent(now, now, KeyEvent.ACTION_DOWN, keyCode, 0, 0,
                        KeyCharacterMap.VIRTUAL_KEYBOARD, 0,
                        KeyEvent.FLAG_SOFT_KEYBOARD | KeyEvent.FLAG_KEEP_TOUCH_MODE));
                sendKeyEvent(new KeyEvent(now, now, KeyEvent.ACTION_UP, keyCode, 0, 0,
                        KeyCharacterMap.VIRTUAL_KEYBOARD, 0,
                        KeyEvent.FLAG_SOFT_KEYBOARD | KeyEvent.FLAG_KEEP_TOUCH_MODE));
            }
        };
    }

    /**
     * Forwards the IME's edits of the host's text field as they happen: composing text, commits and
     * deletions all go through {@link HostTextField} to {@link InputCallbacks#handleTextInput}, in
     * order, and the IME is told where its cursor and composing text now are.
     */
    private final class HostFieldConnection extends BaseInputConnection {
        private final HostTextField field;
        private final HostTextField.Sink sink = edit -> inputCallbacks != null && inputCallbacks.handleTextInput(edit);

        HostFieldConnection(HostTextField field) {
            super(StreamView.this, false);
            this.field = field;
        }

        @Override
        public int getCursorCapsMode(int reqModes) {
            return field.capsMode(reqModes);
        }

        @Override
        public boolean sendKeyEvent(KeyEvent event) {
            if (!textInputEnabled) return false;
            if (event != null && event.getAction() == KeyEvent.ACTION_DOWN
                    && event.getKeyCode() == KeyEvent.KEYCODE_DEL
                    && (event.getMetaState() & KeyEvent.getModifierMetaStateMask()) == 0) {
                field.mirrorBackspace();
                updated(true);
            }
            return super.sendKeyEvent(event);
        }

        @Override
        public boolean setComposingText(CharSequence text, int newCursorPosition) {
            if (!textInputEnabled) return true;
            return updated(field.compose(text, sink));
        }

        @Override
        public boolean commitText(CharSequence text, int newCursorPosition) {
            if (!textInputEnabled) return true;
            return updated(field.commit(text, sink));
        }

        @Override
        public boolean finishComposingText() {
            if (!textInputEnabled) return true;
            field.finishComposing();
            return updated(true);
        }

        @Override
        public boolean setComposingRegion(int start, int end) {
            if (!textInputEnabled) return true;
            return updated(field.recompose(start, end));
        }

        @Override
        public boolean deleteSurroundingText(int beforeLength, int afterLength) {
            if (!textInputEnabled) return true;
            boolean sent = field.deleteBefore(beforeLength, sink);
            forwardDelete(afterLength);
            return updated(sent);
        }

        @Override
        public boolean deleteSurroundingTextInCodePoints(int beforeLength, int afterLength) {
            if (!textInputEnabled) return true;
            boolean sent = field.deleteBeforeInCodePoints(beforeLength, sink);
            forwardDelete(afterLength);
            return updated(sent);
        }

        // Text after the caret has no character here: a forward delete per character goes straight
        // on, in order (per UTF-16 unit for deleteSurroundingText, which over-deletes an emoji).
        private void forwardDelete(int afterLength) {
            for (int i = 0; i < afterLength && inputCallbacks != null; i++) {
                long now = SystemClock.uptimeMillis();
                int flags = KeyEvent.FLAG_SOFT_KEYBOARD | KeyEvent.FLAG_KEEP_TOUCH_MODE;
                inputCallbacks.handleKeyDown(new KeyEvent(now, now, KeyEvent.ACTION_DOWN, KeyEvent.KEYCODE_FORWARD_DEL,
                        0, 0, KeyCharacterMap.VIRTUAL_KEYBOARD, 0, flags));
                inputCallbacks.handleKeyUp(new KeyEvent(now, now, KeyEvent.ACTION_UP, KeyEvent.KEYCODE_FORWARD_DEL,
                        0, 0, KeyCharacterMap.VIRTUAL_KEYBOARD, 0, flags));
            }
        }

        @Override
        public CharSequence getTextBeforeCursor(int length, int flags) {
            return field.textBeforeCursor(length);
        }

        @Override
        public CharSequence getTextAfterCursor(int length, int flags) {
            return "";
        }

        @Override
        public CharSequence getSelectedText(int flags) {
            return null;
        }

        @Override
        public boolean setSelection(int start, int end) {
            // The host's caret stays where the typing left it.
            return false;
        }

        private boolean updated(boolean result) {
            InputMethodManager inputManager = (InputMethodManager) getContext().getSystemService(Context.INPUT_METHOD_SERVICE);
            if (inputManager != null) {
                inputManager.updateSelection(StreamView.this, field.cursor(), field.cursor(),
                        field.composingStart(), field.composingEnd());
            }
            return result;
        }
    }

    // Picture position (StreamSafeAreaController): thousandths of the parent's sides to move the
    // laid-out video by, kept on screen, as a translation under the soft keyboard's pan. Touch
    // maps through getX() and getY(), which include it.
    private int offsetPermilleX, offsetPermilleY, offsetX, offsetY;
    private float keyboardPan;

    private final android.graphics.Rect abovePad = new android.graphics.Rect();

    /** Keep the existing video surface and let the usual input mapping follow its new bounds. */
    public void setAbovePad(float[] boxes) {
        if (boxes == null && abovePad.isEmpty()) return;
        if (boxes == null) {
            abovePad.setEmpty();
        } else {
            int x = Math.round(boxes[0]), y = Math.round(boxes[1]);
            int w = Math.round(boxes[2]), h = Math.round(boxes[3]);
            if (abovePad.left == x && abovePad.top == y && abovePad.width() == w && abovePad.height() == h) return;
            abovePad.set(x, y, x + w, y + h);
        }
        requestLayout();
    }

    public boolean abovePad() { return !abovePad.isEmpty(); }

    public void setPictureOffset(int permilleX, int permilleY) {
        if (permilleX == offsetPermilleX && permilleY == offsetPermilleY) return;
        offsetPermilleX = permilleX;
        offsetPermilleY = permilleY;
        requestLayout();
    }

    /** The picture position's horizontal move in pixels. */
    public int pictureOffsetX() { return offsetX; }

    /** The picture position's vertical move in pixels, which the keyboard pan starts from. */
    public int pictureOffsetY() { return offsetY; }

    public float keyboardPan() { return keyboardPan; }

    public void setKeyboardPan(float pan) {
        keyboardPan = pan;
        setTranslationY(offsetY + pan);
    }

    @Override
    protected void onLayout(boolean changed, int l, int t, int r, int b) {
        super.onLayout(changed, l, t, r, b);
        android.view.View parent = getParent() instanceof android.view.View ? (android.view.View) getParent() : null;
        offsetX = parent == null ? 0 : SafeAreaPolicy.offsetPx(offsetPermilleX, parent.getWidth(), l, r - l);
        offsetY = parent == null ? 0 : SafeAreaPolicy.offsetPx(offsetPermilleY, parent.getHeight(), t, b - t);
        if (abovePad()) {
            offsetX = abovePad.left - l;
            offsetY = abovePad.top - t;
        }
        setTranslationX(offsetX);
        setTranslationY(offsetY + keyboardPan);
    }

    @Override
    protected void onMeasure(int widthMeasureSpec, int heightMeasureSpec) {
        if (abovePad()) {
            super.onMeasure(MeasureSpec.makeMeasureSpec(abovePad.width(), MeasureSpec.EXACTLY),
                    MeasureSpec.makeMeasureSpec(abovePad.height(), MeasureSpec.EXACTLY));
        } else if (scalingMode == VideoScaling.STRETCH || videoWidth <= 0 || videoHeight <= 0) {
            super.onMeasure(widthMeasureSpec, heightMeasureSpec);
        } else {
            scaling.layout(scalingMode, alignment, videoWidth, videoHeight,
                    MeasureSpec.getSize(widthMeasureSpec), MeasureSpec.getSize(heightMeasureSpec));
            super.onMeasure(MeasureSpec.makeMeasureSpec(scaling.width(), MeasureSpec.EXACTLY),
                    MeasureSpec.makeMeasureSpec(scaling.height(), MeasureSpec.EXACTLY));
        }
        measurePaddedVideo();
    }

    // The video child keeps the top-left at this view's origin, so its padding hangs off the right
    // and bottom, where the clip (and on Android 13+ the SurfaceView's own surface crop) hides it.
    private void measurePaddedVideo() {
        if (surfaceView == null) return;
        int width = getMeasuredWidth(), height = getMeasuredHeight();
        if (paddedScaleX == 1 && paddedScaleY == 1) {
            surfaceView.setClipBounds(null);
            return;
        }
        surfaceView.measure(MeasureSpec.makeMeasureSpec(Math.round(width * paddedScaleX), MeasureSpec.EXACTLY),
                MeasureSpec.makeMeasureSpec(Math.round(height * paddedScaleY), MeasureSpec.EXACTLY));
        surfaceView.setClipBounds(new android.graphics.Rect(0, 0, width, height));
    }

    @Override
    public boolean onKeyPreIme(int keyCode, KeyEvent event) {
        // This callbacks allows us to override dumb IME behavior like when
        // Samsung's default keyboard consumes Shift+Space.
        if (inputCallbacks != null) {
            if (event.getAction() == KeyEvent.ACTION_DOWN) {
                if (inputCallbacks.handleKeyDown(event)) {
                    return true;
                }
            }
            else if (event.getAction() == KeyEvent.ACTION_UP) {
                if (inputCallbacks.handleKeyUp(event)) {
                    return true;
                }
            }
        }

        return super.onKeyPreIme(keyCode, event);
    }

    public interface InputCallbacks {
        boolean handleKeyUp(KeyEvent event);
        boolean handleKeyDown(KeyEvent event);
        boolean handleTextInput(CharSequence text);
    }
}

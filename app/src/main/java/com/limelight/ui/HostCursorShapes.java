package com.limelight.ui;

import android.content.res.Resources;
import android.graphics.Bitmap;
import android.graphics.drawable.BitmapDrawable;
import android.graphics.drawable.Drawable;
import android.os.Handler;
import android.os.HandlerThread;
import android.os.Looper;
import android.os.Process;

import com.limelight.LimeLog;
import com.limelight.binding.input.touch.CursorShapeCache;
import com.limelight.binding.input.touch.CursorShapeMessage;
import com.limelight.binding.input.touch.TrackpadPointer;

import java.util.concurrent.atomic.AtomicInteger;

/**
 * Draws the host's cursor shapes (docs/protocol/cursor-shape.md) on the Local cursor. Messages
 * arrive on the control stream's receive thread and are only queued there; checking, decoding and
 * scaling run on a thread of their own, and the UI thread just swaps the drawable. Anything
 * malformed is logged, shows Nightjar's own arrow and is reported once per session. In automatic
 * mouse mode the images are drawn at their size in the video, and the automatic policy, not a
 * hide, decides when the cursor shows ({@code TrackpadPointer}).
 */
public final class HostCursorShapes {
    /** More queued messages than this means the host floods the channel; the excess is dropped. */
    private static final int MAX_PENDING = 64;
    /**
     * How long a hide waits for a show that cancels it: Windows hides the cursor for a moment
     * while it changes it, and hiding at once made it flicker. Moonlight V+'s
     * REMOTE_CURSOR_HIDE_DEBOUNCE_MS (https://github.com/qiin2333/moonlight-qt, GPL-3.0).
     */
    static final long HIDE_DELAY_MS = 150;

    private static final class Shape {
        final Drawable drawable;
        final float hotspotX, hotspotY;
        /**
         * At video size: the image's size in stream pixels (the hotspot is in them too). Otherwise its size in view
         * pixels when the view has to scale it, or 0.
         */
        final float width, height;
        /** The image as the host sent it when its size here depends on the host display's scale, else null. */
        CursorShapeMessage shrunk;

        Shape(Drawable drawable, float hotspotX, float hotspotY) {
            this(drawable, hotspotX, hotspotY, 0, 0);
        }

        Shape(Drawable drawable, float hotspotX, float hotspotY, float width, float height) {
            this.drawable = drawable;
            this.hotspotX = hotspotX;
            this.hotspotY = hotspotY;
            this.width = width;
            this.height = height;
        }
    }

    private final Resources resources;
    /** Images at their size in the video (LocalCursorView.setStreamCursor), not by dp. */
    private final boolean atVideoSize;
    private final LocalCursorView cursorView;
    private final TrackpadPointer pointer;
    private final Runnable rejected;
    private final HandlerThread thread = new HandlerThread("Cursor shapes", Process.THREAD_PRIORITY_BACKGROUND);
    private final Handler decoder;
    private final Handler ui = new Handler(Looper.getMainLooper());
    private final AtomicInteger pending = new AtomicInteger();
    // Decoder thread only.
    private final CursorShapeCache<Shape> cache = new CursorShapeCache<>();
    private boolean rejectionReported;
    /** Decoder thread: the host display's scale, from the last image it sent at its own size; 0 before the first. */
    private int hostScalePercent;
    private volatile boolean closed;
    // What the UI thread shows next. Every message updates the cache in order, but a burst only
    // reaches the UI as its newest state: one post, one swap.
    private final Object displayLock = new Object();
    private boolean displayPosted, displayShape, displayHidden;
    private Shape displayed;
    private final Runnable display = this::display;
    // Latest host cursor position (0x5542), coalesced on the UI thread.
    private final Object positionLock = new Object();
    private boolean positionPosted, positionVisible;
    private int positionXNorm, positionYNorm;
    private final Runnable applyPosition = this::applyPosition;
    // UI thread: whether the host's cursor is hidden, and whether a hide waits out HIDE_DELAY_MS.
    private boolean hostHidden, hidePending;
    private final Runnable hide = this::hide;

    /** rejected runs on the UI thread, at most once, after the first message that could not be drawn. */
    public HostCursorShapes(Resources resources, LocalCursorView cursorView, TrackpadPointer pointer, Runnable rejected) {
        this(resources, cursorView, pointer, rejected, false);
    }

    /**
     * {@code atVideoSize}: the pointer is as large as the PC's cursor in the video, as in automatic mouse mode and for
     * the cursor drawn where the PC reports it.
     */
    public HostCursorShapes(Resources resources, LocalCursorView cursorView, TrackpadPointer pointer, Runnable rejected,
                            boolean atVideoSize) {
        this.atVideoSize = atVideoSize;
        this.resources = resources;
        this.cursorView = cursorView;
        this.pointer = pointer;
        this.rejected = rejected;
        thread.start();
        decoder = new Handler(thread.getLooper());
    }

    public boolean atVideoSize() {
        return atVideoSize;
    }

    /** Any thread; the message is not copied, so the caller must not reuse it. */
    public void accept(byte[] message) {
        if (closed) return;
        // Keep IMAGE definitions (kind 3) up to a wider cap so bursting SHOWs do not miss cache and drop to default arrow.
        boolean isImage = message != null && message.length >= 2 && message[1] == CursorShapeMessage.Kind.IMAGE.ordinal();
        int cap = isImage ? MAX_PENDING * 4 : MAX_PENDING;
        if (pending.incrementAndGet() > cap) {
            pending.decrementAndGet();
            LimeLog.warning("Cursor shape dropped: more than " + cap + " waiting to be decoded");
            return;
        }
        decoder.post(() -> {
            pending.decrementAndGet();
            if (!closed) handle(message);
        });
    }

    /** Any thread: queues an authoritative host cursor position (0x5542) to sync the local cursor when idle. */
    public void acceptPosition(boolean visible, int xNorm, int yNorm) {
        if (closed) return;
        synchronized (positionLock) {
            positionVisible = visible;
            positionXNorm = xNorm;
            positionYNorm = yNorm;
            if (positionPosted) return;
            positionPosted = true;
        }
        ui.post(applyPosition);
    }

    private void applyPosition() {
        boolean visible;
        int xNorm, yNorm;
        synchronized (positionLock) {
            positionPosted = false;
            visible = positionVisible;
            xNorm = positionXNorm;
            yNorm = positionYNorm;
        }
        if (closed) return;
        pointer.setHostSyncRttMs(currentRttMs());
        pointer.syncHostPosition(visible, xNorm, yNorm);
    }

    private static int currentRttMs() {
        try {
            return com.limelight.console.ConnectionInfo.rttMs(
                    com.limelight.nvstream.jni.MoonBridge.getEstimatedRttInfo());
        } catch (LinkageError e) {
            return -1;
        }
    }

    /** UI thread: stops decoding and puts back Nightjar's arrow. */
    public void close() {
        closed = true;
        thread.quitSafely();
        ui.removeCallbacksAndMessages(null);
        cursorView.setDefaultCursor();
        pointer.setHostCursorHidden(false);
    }

    private void handle(byte[] bytes) {
        CursorShapeMessage message;
        try {
            message = CursorShapeMessage.parse(bytes);
        } catch (CursorShapeMessage.MalformedException e) {
            reject("Cursor shape rejected: " + e.getMessage());
            return;
        }
        switch (message.kind) {
            case HIDE:
                show(null, true);
                break;
            case DEFAULT:
                show(null, false);
                break;
            case SHOW: {
                Shape shape = cache.get(message.id);
                if (shape == null) {
                    reject("Cursor shape " + (message.id & 0xFFFFFFFFL) + " was never sent or has been dropped");
                } else {
                    // The display's scale may have become known since the image came.
                    show(shape.shrunk != null ? shrunkShape(shape.drawable, shape.shrunk) : shape, false);
                }
                break;
            }
            case IMAGE: {
                Shape shape;
                try {
                    shape = decode(message);
                } catch (RuntimeException | OutOfMemoryError e) {
                    cache.remove(message.id);
                    reject("Cursor shape " + (message.id & 0xFFFFFFFFL) + " could not be decoded: " + e);
                    return;
                }
                cache.put(message.id, shape);
                show(shape, false);
                break;
            }
        }
    }

    /**
     * One host pixel at the host's 100% scale becomes one dp here, so a 32-pixel Windows cursor
     * sent from a 200% display (64 pixels) is as large as one from a 100% display.
     */
    private Shape decode(CursorShapeMessage message) {
        Bitmap bitmap = Bitmap.createBitmap(message.argbPixels(), message.width, message.height, Bitmap.Config.ARGB_8888);
        boolean shrunk = message.originalWidth > 0 && message.originalHeight > 0;
        if (atVideoSize) {
            // As desktop Nightjar draws it: the host's pixels are stream pixels, at the host's full size when it
            // shrank a large cursor to fit the message, and the view scales them with the picture.
            float width = shrunk ? message.originalWidth : message.width;
            float height = shrunk ? message.originalHeight : message.height;
            bitmap.setDensity(Bitmap.DENSITY_NONE);
            return new Shape(new BitmapDrawable(resources, bitmap), message.hotspotX * width / message.width,
                    message.hotspotY * height / message.height, width, height);
        }
        if (shrunk && message.scalePercent == CursorShapeMessage.MIN_SCALE_PERCENT) {
            bitmap.setDensity(Bitmap.DENSITY_NONE);
            return shrunkShape(new BitmapDrawable(resources, bitmap), message);
        }
        // Above 100% the host lowered the scale exactly as it shrank the image.
        hostScalePercent = Math.round(message.scalePercent * (shrunk ? 1 / shrink(message) : 1));
        float scale = resources.getDisplayMetrics().density * 100f / message.scalePercent;
        int width = Math.max(1, Math.round(message.width * scale));
        int height = Math.max(1, Math.round(message.height * scale));
        if (width != message.width || height != message.height) {
            Bitmap scaled = Bitmap.createScaledBitmap(bitmap, width, height, true);
            if (scaled != bitmap) bitmap.recycle();
            bitmap = scaled;
        }
        bitmap.setDensity(Bitmap.DENSITY_NONE);
        return new Shape(new BitmapDrawable(resources, bitmap),
                message.hotspotX * (float) width / message.width, message.hotspotY * (float) height / message.height);
    }

    private static float shrink(CursorShapeMessage message) {
        return Math.max(message.width, message.height) / (float) Math.max(message.originalWidth, message.originalHeight);
    }

    /**
     * The host lowers the scale along with an image it shrinks, but never below 100%: from a 100% display the shrunk
     * image looked like a small cursor. The full size at the display's own scale is the right one. Until that scale is
     * known the image keeps the size it was sent with: at a guessed 100% it would be twice too large from a 200%
     * display. The view scales it, as a bitmap of the full size could take many megabytes.
     */
    private Shape shrunkShape(Drawable drawable, CursorShapeMessage message) {
        float hostScale = Math.min(hostScalePercent, CursorShapeMessage.MIN_SCALE_PERCENT / shrink(message));
        boolean known = hostScalePercent != 0;
        float dp = resources.getDisplayMetrics().density * (known ? 100f / hostScale : 1);
        int width = Math.max(1, Math.round((known ? message.originalWidth : message.width) * dp));
        int height = Math.max(1, Math.round((known ? message.originalHeight : message.height) * dp));
        Shape shape = new Shape(drawable, message.hotspotX * (float) width / message.width,
                message.hotspotY * (float) height / message.height, width, height);
        shape.shrunk = message;
        return shape;
    }

    private void reject(String reason) {
        LimeLog.warning(reason);
        boolean report = !rejectionReported;
        rejectionReported = true;
        show(null, false);
        if (report) ui.post(() -> {
            if (!closed) rejected.run();
        });
    }

    /** Hidden draws nothing and keeps the current image; otherwise a null shape is Nightjar's arrow. */
    private void show(Shape shape, boolean hidden) {
        synchronized (displayLock) {
            if (!hidden) {
                displayShape = true;
                displayed = shape;
            }
            displayHidden = hidden;
            if (displayPosted) return;
            displayPosted = true;
        }
        ui.post(display);
    }

    private void display() {
        boolean setShape, hidden;
        Shape shape;
        synchronized (displayLock) {
            displayPosted = false;
            setShape = displayShape;
            displayShape = false;
            shape = displayed;
            displayed = null;
            hidden = displayHidden;
        }
        if (closed) return;
        if (setShape && shape == null) {
            cursorView.setDefaultCursor();
        } else if (setShape && atVideoSize) {
            cursorView.setStreamCursor(shape.drawable, shape.width, shape.height, shape.hotspotX, shape.hotspotY);
        } else if (setShape && shape.width > 0) {
            cursorView.setCursor(shape.drawable, (int) shape.width, (int) shape.height, shape.hotspotX, shape.hotspotY);
        } else if (setShape) {
            cursorView.setCursor(shape.drawable, shape.hotspotX, shape.hotspotY);
        }
        if (!hidden) {
            if (hidePending) ui.removeCallbacks(hide);
            hidePending = false;
            hostHidden = false;
            pointer.setHostCursorHidden(false);
        } else if (!hostHidden && !hidePending) {
            hidePending = true;
            ui.postDelayed(hide, HIDE_DELAY_MS);
        }
    }

    private void hide() {
        hidePending = false;
        if (closed) return;
        hostHidden = true;
        pointer.setHostCursorHidden(true);
    }
}

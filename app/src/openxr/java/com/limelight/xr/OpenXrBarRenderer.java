/**
 * Renders Nightjar's slim 6-button headset control bar ({@code Size}, {@code Distance},
 * {@code Curve}, {@code Room}/{@code Dark}, {@code Recenter}, {@code Exit}) onto the dedicated
 * OpenXR bar swapchain ({@code 768x96}, premultiplied ARGB_8888).
 *
 * <p>Slot geometry matches {@code client/openxr/src/bar.rs} (6 equal horizontal cells across the
 * full width) so controller ray hover and click hit-tests align 1:1 with the drawn buttons. Only
 * redraws when hover or layout state actually changes.
 */
package com.limelight.xr;

import android.graphics.Bitmap;
import android.graphics.Canvas;
import android.graphics.Color;
import android.graphics.Paint;
import android.graphics.PorterDuff;
import android.graphics.RectF;
import android.view.Surface;

import java.nio.ByteBuffer;
import java.util.Locale;

/**
 * Software Canvas renderer for the slim in-headset bar (works on both direct Android swapchain
 * {@link Surface} and GLES fallback {@link Bitmap} upload).
 */
public final class OpenXrBarRenderer {
    public static final int BAR_WIDTH = 768;
    public static final int BAR_HEIGHT = 96;
    public static final int SLOT_COUNT = 6;

    private final Paint bgPaint = new Paint(Paint.ANTI_ALIAS_FLAG);
    private final Paint borderPaint = new Paint(Paint.ANTI_ALIAS_FLAG);
    private final Paint cellPaint = new Paint(Paint.ANTI_ALIAS_FLAG);
    private final Paint hoverPaint = new Paint(Paint.ANTI_ALIAS_FLAG);
    private final Paint exitHoverPaint = new Paint(Paint.ANTI_ALIAS_FLAG);
    private final Paint reconnectingPaint = new Paint(Paint.ANTI_ALIAS_FLAG);
    private final Paint reconnectingBorderPaint = new Paint(Paint.ANTI_ALIAS_FLAG);
    private final Paint titlePaint = new Paint(Paint.ANTI_ALIAS_FLAG);
    private final Paint valuePaint = new Paint(Paint.ANTI_ALIAS_FLAG);
    private final RectF outerRect = new RectF();
    private final RectF cellRect = new RectF();

    private Bitmap backingBitmap;
    private Canvas backingCanvas;
    private byte[] rgbaScratch;

    public OpenXrBarRenderer() {
        bgPaint.setColor(0xD8111722);
        bgPaint.setStyle(Paint.Style.FILL);

        borderPaint.setColor(0x55FFFFFF);
        borderPaint.setStyle(Paint.Style.STROKE);
        borderPaint.setStrokeWidth(2.0f);

        cellPaint.setColor(0x28FFFFFF);
        cellPaint.setStyle(Paint.Style.FILL);

        hoverPaint.setColor(0xEE2B7DE9);
        hoverPaint.setStyle(Paint.Style.FILL);

        exitHoverPaint.setColor(0xEEC53030);
        exitHoverPaint.setStyle(Paint.Style.FILL);

        reconnectingPaint.setColor(0xDD1C3557);
        reconnectingPaint.setStyle(Paint.Style.FILL);

        reconnectingBorderPaint.setColor(0xEE5BA4F5);
        reconnectingBorderPaint.setStyle(Paint.Style.STROKE);
        reconnectingBorderPaint.setStrokeWidth(2.5f);

        titlePaint.setColor(Color.WHITE);
        titlePaint.setTextSize(21.0f);
        titlePaint.setFakeBoldText(true);
        titlePaint.setTextAlign(Paint.Align.CENTER);

        valuePaint.setColor(0xFFD0DCEB);
        valuePaint.setTextSize(15.0f);
        valuePaint.setTextAlign(Paint.Align.CENTER);
    }

    /** Formats the primary label for one of the 6 slim bar slots ({@code 0..5}). */
    public static String formatSlotTitle(int slot, boolean roomOn) {
        switch (slot) {
            case OpenXrScreenBridge.BAR_SIZE: return "Size";
            case OpenXrScreenBridge.BAR_DISTANCE: return "Distance";
            case OpenXrScreenBridge.BAR_CURVE: return "Curve";
            case OpenXrScreenBridge.BAR_ROOM_DARK: return roomOn ? "Room" : "Dark";
            case OpenXrScreenBridge.BAR_RECENTER: return "Recenter";
            case OpenXrScreenBridge.BAR_EXIT: return "Exit";
            default: return "";
        }
    }

    /** Formats the live value subtitle for one of the 6 slim bar slots ({@code 0..5}). */
    public static String formatSlotValue(
            int slot, int widthCm, int distCm, int curvePct, boolean roomOn) {
        switch (slot) {
            case OpenXrScreenBridge.BAR_SIZE:
                return String.format(Locale.US, "%.1f m", widthCm / 100.0f);
            case OpenXrScreenBridge.BAR_DISTANCE:
                return String.format(Locale.US, "%.1f m", distCm / 100.0f);
            case OpenXrScreenBridge.BAR_CURVE:
                return curvePct <= 1 ? "Flat" : String.format(Locale.US, "%d%%", curvePct);
            case OpenXrScreenBridge.BAR_ROOM_DARK:
                return roomOn ? "Passthrough" : "Theater";
            case OpenXrScreenBridge.BAR_RECENTER:
                return "Reset view";
            case OpenXrScreenBridge.BAR_EXIT:
                return "2D panel";
            default:
                return "";
        }
    }

    /** Banner title shown across slots 0..4 while the video stream is recovering after wake. */
    public static String formatReconnectingTitle() {
        return "Reconnecting";
    }

    /** Draws the bar directly onto an OpenXR Android swapchain {@link Surface} (top-down upright). */
    public boolean drawToSurface(
            Surface surface, int hoveredSlot, int widthCm, int distCm, int curvePct, boolean roomOn) {
        return drawToSurface(surface, hoveredSlot, widthCm, distCm, curvePct, roomOn, false);
    }

    /** Draws the bar (or "Reconnecting" status + Exit) directly onto an OpenXR {@link Surface}. */
    public boolean drawToSurface(
            Surface surface, int hoveredSlot, int widthCm, int distCm, int curvePct, boolean roomOn,
            boolean reconnecting) {
        if (surface == null || !surface.isValid()) {
            return false;
        }
        Canvas canvas = null;
        try {
            canvas = surface.lockCanvas(null);
            if (canvas == null) {
                return false;
            }
            draw(canvas, hoveredSlot, widthCm, distCm, curvePct, roomOn, reconnecting);
            return true;
        } catch (Throwable ignored) {
            return false;
        } finally {
            if (canvas != null) {
                try {
                    surface.unlockCanvasAndPost(canvas);
                } catch (Throwable ignored) {
                    // Best-effort unlock if surface closed mid-frame.
                }
            }
        }
    }

    /**
     * Draws the bar into a reusable ARGB_8888 {@link Bitmap} and flips rows vertically so
     * {@code GLUtils.texSubImage2D} uploads row 0 (OpenGL {@code v=0}, bottom of OpenXR quad)
     * from the bottom of the bar and row {@code BAR_HEIGHT-1} ({@code v=1}, top) from the top.
     */
    public Bitmap drawToBitmap(
            int hoveredSlot, int widthCm, int distCm, int curvePct, boolean roomOn) {
        return drawToBitmap(hoveredSlot, widthCm, distCm, curvePct, roomOn, false);
    }

    /** Draws the bar (or "Reconnecting" status + Exit) into a bottom-up GLES {@link Bitmap}. */
    public Bitmap drawToBitmap(
            int hoveredSlot, int widthCm, int distCm, int curvePct, boolean roomOn,
            boolean reconnecting) {
        if (backingBitmap == null || backingBitmap.isRecycled()) {
            backingBitmap = Bitmap.createBitmap(BAR_WIDTH, BAR_HEIGHT, Bitmap.Config.ARGB_8888);
            backingCanvas = new Canvas(backingBitmap);
            rgbaScratch = new byte[BAR_WIDTH * BAR_HEIGHT * 4];
        }
        draw(backingCanvas, hoveredSlot, widthCm, distCm, curvePct, roomOn, reconnecting);
        if (backingBitmap.getByteCount() == rgbaScratch.length) {
            backingBitmap.copyPixelsToBuffer(ByteBuffer.wrap(rgbaScratch));
            flipRgbaRowsVertically(rgbaScratch, BAR_WIDTH, BAR_HEIGHT);
            backingBitmap.copyPixelsFromBuffer(ByteBuffer.wrap(rgbaScratch));
        }
        return backingBitmap;
    }

    /**
     * Flips tightly-packed 4-byte-per-pixel rows in place so top-down Android Canvas rows become
     * bottom-up OpenGL ES texture rows ({@code v=0} at bottom) without touching premultiplied alpha.
     */
    static void flipRgbaRowsVertically(byte[] rgba, int width, int height) {
        int stride = width * 4;
        if (rgba == null || stride <= 0 || height <= 1 || rgba.length < stride * height) {
            return;
        }
        byte[] rowTmp = new byte[stride];
        for (int top = 0, bottom = height - 1; top < bottom; top++, bottom--) {
            int topOff = top * stride;
            int botOff = bottom * stride;
            System.arraycopy(rgba, topOff, rowTmp, 0, stride);
            System.arraycopy(rgba, botOff, rgba, topOff, stride);
            System.arraycopy(rowTmp, 0, rgba, botOff, stride);
        }
    }

    public void draw(
            Canvas canvas, int hoveredSlot, int widthCm, int distCm, int curvePct, boolean roomOn) {
        draw(canvas, hoveredSlot, widthCm, distCm, curvePct, roomOn, false);
    }

    public void draw(
            Canvas canvas, int hoveredSlot, int widthCm, int distCm, int curvePct, boolean roomOn,
            boolean reconnecting) {
        int w = canvas.getWidth();
        int h = canvas.getHeight();
        canvas.drawColor(Color.TRANSPARENT, PorterDuff.Mode.CLEAR);

        outerRect.set(2.0f, 2.0f, w - 2.0f, h - 2.0f);
        float outerRadius = h * 0.32f;
        canvas.drawRoundRect(outerRect, outerRadius, outerRadius, bgPaint);
        canvas.drawRoundRect(outerRect, outerRadius, outerRadius, borderPaint);

        float padX = 8.0f;
        float padY = 10.0f;
        float gap = 6.0f;
        float slotWidth = (w - 2.0f * padX - gap * (SLOT_COUNT - 1)) / SLOT_COUNT;
        float cellRadius = (h - 2.0f * padY) * 0.28f;

        if (reconnecting) {
            float bannerRight = padX + 5 * slotWidth + 4 * gap;
            cellRect.set(padX, padY, bannerRight, h - padY);
            canvas.drawRoundRect(cellRect, cellRadius, cellRadius, reconnectingPaint);
            canvas.drawRoundRect(cellRect, cellRadius, cellRadius, reconnectingBorderPaint);
            float cx = cellRect.centerX();
            canvas.drawText(formatReconnectingTitle(), cx, cellRect.top + 32.0f, titlePaint);
            canvas.drawText("Restoring video…", cx, cellRect.top + 56.0f, valuePaint);

            int exitSlot = OpenXrScreenBridge.BAR_EXIT;
            float left = padX + exitSlot * (slotWidth + gap);
            cellRect.set(left, padY, left + slotWidth, h - padY);
            Paint fill = (hoveredSlot == exitSlot) ? exitHoverPaint : cellPaint;
            canvas.drawRoundRect(cellRect, cellRadius, cellRadius, fill);
            float ex = cellRect.centerX();
            canvas.drawText(formatSlotTitle(exitSlot, roomOn), ex, cellRect.top + 32.0f, titlePaint);
            canvas.drawText(formatSlotValue(exitSlot, widthCm, distCm, curvePct, roomOn),
                    ex, cellRect.top + 56.0f, valuePaint);
            return;
        }

        for (int i = 0; i < SLOT_COUNT; i++) {
            float left = padX + i * (slotWidth + gap);
            cellRect.set(left, padY, left + slotWidth, h - padY);
            Paint fill = (i == hoveredSlot)
                    ? (i == OpenXrScreenBridge.BAR_EXIT ? exitHoverPaint : hoverPaint)
                    : cellPaint;
            canvas.drawRoundRect(cellRect, cellRadius, cellRadius, fill);

            float cx = cellRect.centerX();
            String title = formatSlotTitle(i, roomOn);
            String value = formatSlotValue(i, widthCm, distCm, curvePct, roomOn);
            canvas.drawText(title, cx, cellRect.top + 32.0f, titlePaint);
            canvas.drawText(value, cx, cellRect.top + 56.0f, valuePaint);
        }
    }

    public void release() {
        if (backingBitmap != null) {
            backingBitmap.recycle();
            backingBitmap = null;
        }
        backingCanvas = null;
        rgbaScratch = null;
    }
}

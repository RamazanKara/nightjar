/**
 * Full-screen PQ / extended-HDR calibration test pattern surface for {@code HdrCalibrationActivity}.
 * Renders a 3-region clip pattern (surround, 10% window or full-frame field, and inner clip square)
 * using a 3x1 {@code RGBA_F16} {@code BT2020_PQ} bitmap on Android 14+ (exact SMPTE ST 2084 nits),
 * {@code LINEAR_EXTENDED_SRGB} on Android 8–13, and SDR preview fallback on SDR displays.
 */
package com.limelight.ui;

import android.content.Context;
import android.graphics.Bitmap;
import android.graphics.Canvas;
import android.graphics.Color;
import android.graphics.ColorSpace;
import android.graphics.Paint;
import android.graphics.Rect;
import android.os.Build;
import android.util.AttributeSet;
import android.view.View;

import com.limelight.utils.HdrCalibrationStore;

import java.nio.ByteBuffer;
import java.nio.ByteOrder;
import java.nio.ShortBuffer;

public class HdrCalibrationPatternView extends View {
    /** Computed outer patch and inner clip target geometry in view pixels. */
    public static final class PatternRects {
        public final Rect outer;
        public final Rect inner;

        public PatternRects(Rect outer, Rect inner) {
            this.outer = outer;
            this.inner = inner;
        }
    }

    private final Paint sdrPaint = new Paint();
    private final Paint bitmapPaint = new Paint();
    private final Rect srcSurround = new Rect(0, 0, 1, 1);
    private final Rect srcOuter = new Rect(1, 0, 2, 1);
    private final Rect srcInner = new Rect(2, 0, 3, 1);
    private final Rect fullBounds = new Rect();
    private final ShortBuffer swatchPixels = ByteBuffer.allocateDirect(3 * 4 * 2)
            .order(ByteOrder.nativeOrder())
            .asShortBuffer();

    private HdrCalibrationStore.PatternState state;
    private boolean hdrOutputEnabled;
    private int hudBottomInsetPx;
    private Bitmap hdrSwatches;
    private boolean hdrSwatchUsesPq;
    private boolean hdrSwatchesFailed;

    public HdrCalibrationPatternView(Context context) {
        super(context);
        init();
    }

    public HdrCalibrationPatternView(Context context, AttributeSet attrs) {
        super(context, attrs);
        init();
    }

    public HdrCalibrationPatternView(Context context, AttributeSet attrs, int defStyleAttr) {
        super(context, attrs, defStyleAttr);
        init();
    }

    private void init() {
        sdrPaint.setStyle(Paint.Style.FILL);
        sdrPaint.setAntiAlias(false);
        sdrPaint.setDither(false);
        bitmapPaint.setAntiAlias(false);
        bitmapPaint.setFilterBitmap(false);
        bitmapPaint.setDither(false);
    }

    /** Enables or disables HDR F16 swatch rendering (false draws SDR preview values). */
    public void setHdrOutputEnabled(boolean enabled) {
        if (this.hdrOutputEnabled == enabled) return;
        this.hdrOutputEnabled = enabled;
        if (!enabled) releaseSwatches();
        refreshSwatches();
        invalidate();
    }

    /** True only when the fallback view can draw its HDR samples instead of the SDR preview. */
    public boolean hasHdrSwatches() {
        return hdrOutputEnabled && hdrSwatches != null && !hdrSwatches.isRecycled();
    }

    /** Reserves bottom pixels occupied by the HUD so the clip square stays unobstructed. */
    public void setHudBottomInsetPx(int insetPx) {
        int clamped = Math.max(0, insetPx);
        if (this.hudBottomInsetPx == clamped) return;
        this.hudBottomInsetPx = clamped;
        invalidate();
    }

    /** Updates the active calibration pattern levels and redraws. */
    public void setPatternState(HdrCalibrationStore.PatternState state) {
        this.state = state;
        refreshSwatches();
        invalidate();
    }

    /** Computes unobstructed outer patch and inner target rectangles for the viewport. */
    public static PatternRects computeRects(int width, int height, int hudBottomInsetPx, boolean fullFrame) {
        int w = Math.max(1, width);
        int h = Math.max(1, height);
        int usableH = Math.max(1, h - Math.max(0, Math.min(hudBottomInsetPx, h - 1)));
        int cx = w / 2;
        int cy = usableH / 2;
        if (fullFrame) {
            int innerSide = Math.max(8, Math.round(Math.min(w, usableH) * 0.30f));
            innerSide = Math.min(innerSide, Math.min(w, usableH));
            return new PatternRects(new Rect(0, 0, w, h), centeredRect(cx, cy, innerSide));
        }
        int maxSide = Math.max(1, Math.min(w, usableH) - Math.min(32, Math.min(w, usableH) / 8));
        int tenPercentSide = (int) Math.round(Math.sqrt(w * (double) h * 0.10));
        int outerSide = Math.max(1, Math.min(maxSide, Math.max(16, tenPercentSide)));
        int innerSide = Math.max(1, Math.min(outerSide, Math.max(8, Math.round(outerSide * 0.48f))));
        return new PatternRects(centeredRect(cx, cy, outerSide), centeredRect(cx, cy, innerSide));
    }

    private static Rect centeredRect(int cx, int cy, int side) {
        int half = side / 2;
        return new Rect(cx - half, cy - half, cx - half + side, cy - half + side);
    }

    /** Converts IEEE-754 binary32 float to binary16 (half-float) bit pattern. */
    public static short floatToHalf(float value) {
        int bits = Float.floatToRawIntBits(value);
        int sign = (bits >>> 16) & 0x8000;
        int exp = (bits >>> 23) & 0xFF;
        int mant = bits & 0x007FFFFF;
        if (exp == 0xFF) {
            if (mant == 0) return (short) (sign | 0x7C00);
            return (short) (sign | 0x7E00 | (mant >>> 13));
        }
        int unbiased = exp - 127;
        if (unbiased > 15) return (short) (sign | 0x7C00);
        if (unbiased < -14) {
            if (unbiased < -24) return (short) sign;
            int sig = mant | 0x00800000;
            int shift = -14 - unbiased + 13;
            int halfMant = (sig + (1 << (shift - 1))) >>> shift;
            return (short) (sign | halfMant);
        }
        int halfExp = (unbiased + 15) << 10;
        int halfMant = (mant + 0x1000) >>> 13;
        if (halfMant == 0x0400) {
            halfExp += 0x0400;
            halfMant = 0;
        }
        return (short) (sign | halfExp | halfMant);
    }

    private void ensureSwatches() {
        if (!hdrOutputEnabled || hdrSwatches != null || hdrSwatchesFailed) return;
        if (Build.VERSION.SDK_INT < Build.VERSION_CODES.O) {
            hdrSwatchesFailed = true;
            return;
        }
        try {
            ColorSpace space;
            if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.UPSIDE_DOWN_CAKE) {
                space = ColorSpace.get(ColorSpace.Named.BT2020_PQ);
                hdrSwatchUsesPq = true;
            } else {
                space = ColorSpace.get(ColorSpace.Named.LINEAR_EXTENDED_SRGB);
                hdrSwatchUsesPq = false;
            }
            hdrSwatches = Bitmap.createBitmap(3, 1, Bitmap.Config.RGBA_F16, false, space);
        } catch (RuntimeException e) {
            hdrSwatches = null;
            hdrSwatchesFailed = true;
        }
    }

    private void refreshSwatches() {
        if (state == null || !hdrOutputEnabled) return;
        ensureSwatches();
        if (hdrSwatches == null) return;
        swatchPixels.clear();
        putSwatch(state.surround);
        putSwatch(state.outerPatch);
        putSwatch(state.innerTarget);
        swatchPixels.rewind();
        try {
            hdrSwatches.copyPixelsFromBuffer(swatchPixels);
        } catch (RuntimeException e) {
            releaseSwatches();
            hdrSwatchesFailed = true;
        }
    }

    private void putSwatch(HdrCalibrationStore.Sample sample) {
        float channel = hdrSwatchUsesPq ? sample.pq : sample.scrgb;
        short v = floatToHalf(channel);
        short alpha = floatToHalf(1.0f);
        swatchPixels.put(v);
        swatchPixels.put(v);
        swatchPixels.put(v);
        swatchPixels.put(alpha);
    }

    private void releaseSwatches() {
        if (hdrSwatches != null) {
            hdrSwatches.recycle();
            hdrSwatches = null;
        }
    }

    @Override
    protected void onAttachedToWindow() {
        super.onAttachedToWindow();
        refreshSwatches();
    }

    @Override
    protected void onDetachedFromWindow() {
        releaseSwatches();
        super.onDetachedFromWindow();
    }

    @Override
    protected void onDraw(Canvas canvas) {
        super.onDraw(canvas);
        int w = getWidth();
        int h = getHeight();
        if (w <= 0 || h <= 0) return;
        if (state == null) {
            canvas.drawColor(Color.BLACK);
            return;
        }
        fullBounds.set(0, 0, w, h);
        PatternRects rects = computeRects(w, h, hudBottomInsetPx, state.fullFrame);
        if (hasHdrSwatches()) {
            canvas.drawBitmap(hdrSwatches, srcSurround, fullBounds, bitmapPaint);
            canvas.drawBitmap(hdrSwatches, srcOuter, rects.outer, bitmapPaint);
            canvas.drawBitmap(hdrSwatches, srcInner, rects.inner, bitmapPaint);
            return;
        }
        drawSdrRect(canvas, fullBounds, state.surround.sdrPreview);
        drawSdrRect(canvas, rects.outer, state.outerPatch.sdrPreview);
        drawSdrRect(canvas, rects.inner, state.innerTarget.sdrPreview);
    }

    private void drawSdrRect(Canvas canvas, Rect rect, int level) {
        int clamped = Math.max(0, Math.min(255, level));
        sdrPaint.setColor(Color.rgb(clamped, clamped, clamped));
        canvas.drawRect(rect, sdrPaint);
    }
}

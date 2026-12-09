package com.limelight.ui;

import android.content.Context;
import android.content.res.Resources;
import android.graphics.Canvas;
import android.graphics.Paint;
import android.graphics.RectF;
import android.graphics.Typeface;
import android.os.Build;
import android.util.AttributeSet;
import android.view.View;

import androidx.core.content.res.ResourcesCompat;
import androidx.core.os.ConfigurationCompat;

import com.limelight.R;

import java.util.Locale;

/**
 * Compact horizontal editorial rating row for IGDB Members and Critics scores (0-100).
 * Draws a crisp 38dp circular progress arc on the left, bold numeric score stacked over the caption label beside it,
 * and right-aligned tabular review count on the trailing edge. Respects {@link AppTheme#figtreeCovers(Locale)} so
 * non-Latin-1 scripts never mix typefaces, and adapts cleanly to Night, OLED, Day, and High Contrast themes.
 */
public class IgdbRatingRingView extends View {
    private final Paint trackPaint = new Paint(Paint.ANTI_ALIAS_FLAG);
    private final Paint arcPaint = new Paint(Paint.ANTI_ALIAS_FLAG);
    private final Paint scorePaint = new Paint(Paint.ANTI_ALIAS_FLAG);
    private final Paint labelPaint = new Paint(Paint.ANTI_ALIAS_FLAG);
    private final Paint countPaint = new Paint(Paint.ANTI_ALIAS_FLAG);
    private final RectF arcBounds = new RectF();

    private final float density;
    private final float ringDiameter;
    private final float strokeWidth;
    private final float gapAfterRing;
    private final boolean day;
    private final boolean highContrast;

    private int score = -1;
    private CharSequence label = "";
    private String countText = "";

    public IgdbRatingRingView(Context context) {
        this(context, null);
    }

    public IgdbRatingRingView(Context context, AttributeSet attrs) {
        super(context, attrs);
        Resources res = context.getResources();
        density = res.getDisplayMetrics().density;
        float scaled = res.getDisplayMetrics().scaledDensity;
        AppTheme.Look look = AppTheme.look(context);
        day = look == AppTheme.Look.DAY;
        highContrast = look == AppTheme.Look.HIGH_CONTRAST;

        ringDiameter = 38f * density;
        strokeWidth = 3.5f * density;
        gapAfterRing = 12f * density;

        trackPaint.setStyle(Paint.Style.STROKE);
        trackPaint.setStrokeWidth(strokeWidth);
        trackPaint.setColor(highContrast ? 0x4DFFFFFF : ResourcesCompat.getColor(res,
                day ? R.color.nj_day_rating_ring_track : R.color.nj_rating_ring_track, null));

        arcPaint.setStyle(Paint.Style.STROKE);
        arcPaint.setStrokeWidth(strokeWidth);
        arcPaint.setStrokeCap(Paint.Cap.ROUND);

        Typeface bold = loadBoldFace(context);
        scorePaint.setTextAlign(Paint.Align.LEFT);
        scorePaint.setTextSize(17f * scaled);
        scorePaint.setTypeface(bold);
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.LOLLIPOP) {
            scorePaint.setFontFeatureSettings("tnum");
        }
        scorePaint.setColor(ResourcesCompat.getColor(res,
                highContrast ? R.color.nj_hc_color_label
                        : day ? R.color.nj_day_color_label : R.color.nj_color_label, null));

        labelPaint.setTextAlign(Paint.Align.LEFT);
        labelPaint.setTextSize(12.5f * scaled);
        labelPaint.setColor(ResourcesCompat.getColor(res,
                highContrast ? R.color.nj_hc_color_label
                        : day ? R.color.nj_day_color_label_secondary : R.color.nj_color_label_secondary, null));

        countPaint.setTextAlign(Paint.Align.RIGHT);
        countPaint.setTextSize(12.5f * scaled);
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.LOLLIPOP) {
            countPaint.setFontFeatureSettings("tnum");
        }
        countPaint.setColor(ResourcesCompat.getColor(res,
                highContrast ? R.color.nj_hc_color_label
                        : day ? R.color.nj_day_color_label_secondary : R.color.nj_color_label_secondary, null));
    }

    /** Loads Figtree-700 only when the current locale is covered and not running under Robolectric. */
    static Typeface loadBoldFace(Context context) {
        Typeface fallback = Typeface.create(Typeface.SANS_SERIF, Typeface.BOLD);
        if (context == null || "robolectric".equals(Build.FINGERPRINT)) return fallback;
        Locale locale = ConfigurationCompat.getLocales(context.getResources().getConfiguration()).get(0);
        if (!AppTheme.figtreeCovers(locale)) return fallback;
        try {
            Typeface tf = ResourcesCompat.getFont(context, R.font.figtree_700);
            return tf != null ? tf : fallback;
        } catch (RuntimeException ignored) {
            return fallback;
        }
    }

    /** Binds an IGDB score (0..100), optional review count, and caption label (e.g. Members or Critics). */
    public void setRating(double rawScore, Integer count, CharSequence caption) {
        int clamped = Math.max(0, Math.min(100, (int) Math.round(rawScore)));
        this.score = clamped;
        this.label = caption == null ? "" : caption;
        if (count != null && count > 0) {
            this.countText = getContext().getString(R.string.game_info_ratings_count, formatCount(count));
        } else {
            this.countText = "";
        }
        arcPaint.setColor(arcColorFor(clamped));
        StringBuilder desc = new StringBuilder();
        if (this.label.length() > 0) desc.append(this.label).append(": ");
        desc.append(clamped).append(" / 100");
        if (!this.countText.isEmpty()) desc.append(" (").append(this.countText).append(")");
        setContentDescription(desc.toString());
        invalidate();
    }

    /** Compact count formatting (e.g. 394120 -> "394k", 1420 -> "1.4k", 128 -> "128"). */
    public static String formatCount(int count) {
        if (count >= 100_000) {
            return String.format(Locale.US, "%dk", Math.round(count / 1000.0));
        }
        if (count >= 1_000) {
            double k = count / 1000.0;
            return k >= 10.0 ? String.format(Locale.US, "%dk", Math.round(k))
                    : String.format(Locale.US, "%.1fk", k);
        }
        return String.valueOf(count);
    }

    private int arcColorFor(int value) {
        if (highContrast) return 0xFFFFFFFF;
        Resources res = getResources();
        if (value >= 75) {
            return ResourcesCompat.getColor(res, day ? R.color.nj_day_rating_good : R.color.nj_rating_good, null);
        }
        if (value >= 50) {
            return ResourcesCompat.getColor(res, day ? R.color.nj_day_rating_mid : R.color.nj_rating_mid, null);
        }
        return ResourcesCompat.getColor(res, day ? R.color.nj_day_rating_low : R.color.nj_rating_low, null);
    }

    @Override
    protected void onMeasure(int widthMeasureSpec, int heightMeasureSpec) {
        int desiredW = Math.round(240f * density);
        float textStackH = (scorePaint.descent() - scorePaint.ascent())
                + (labelPaint.descent() - labelPaint.ascent()) + 2f * density;
        int desiredH = Math.round(Math.max(ringDiameter, textStackH) + 4f * density);
        setMeasuredDimension(resolveSize(desiredW, widthMeasureSpec), resolveSize(desiredH, heightMeasureSpec));
    }

    @Override
    protected void onDraw(Canvas canvas) {
        super.onDraw(canvas);
        if (score < 0) return;
        float w = getWidth();
        float h = getHeight();
        boolean rtl = getLayoutDirection() == LAYOUT_DIRECTION_RTL;

        float ringTop = (h - ringDiameter) / 2f;
        float ringLeft = rtl ? w - ringDiameter : 0f;
        float inset = strokeWidth / 2f;
        arcBounds.set(ringLeft + inset, ringTop + inset, ringLeft + ringDiameter - inset, ringTop + ringDiameter - inset);

        canvas.drawOval(arcBounds, trackPaint);
        float sweep = 360f * (score / 100f);
        if (sweep > 0f) {
            canvas.drawArc(arcBounds, -90f, sweep, false, arcPaint);
        }

        float scoreH = scorePaint.descent() - scorePaint.ascent();
        float labelH = labelPaint.descent() - labelPaint.ascent();
        float gapV = 1.5f * density;
        float stackTop = (h - (scoreH + labelH + gapV)) / 2f;
        float scoreBaseline = stackTop - scorePaint.ascent();
        float labelBaseline = stackTop + scoreH + gapV - labelPaint.ascent();

        float textX = rtl ? ringLeft - gapAfterRing : ringDiameter + gapAfterRing;
        scorePaint.setTextAlign(rtl ? Paint.Align.RIGHT : Paint.Align.LEFT);
        labelPaint.setTextAlign(rtl ? Paint.Align.RIGHT : Paint.Align.LEFT);
        canvas.drawText(String.valueOf(score), textX, scoreBaseline, scorePaint);
        if (label.length() > 0) {
            canvas.drawText(label, 0, label.length(), textX, labelBaseline, labelPaint);
        }
        if (!countText.isEmpty()) {
            countPaint.setTextAlign(rtl ? Paint.Align.LEFT : Paint.Align.RIGHT);
            float countX = rtl ? 0f : w;
            canvas.drawText(countText, countX, labelBaseline, countPaint);
        }
    }
}

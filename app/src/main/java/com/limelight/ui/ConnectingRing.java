package com.limelight.ui;

import android.animation.ObjectAnimator;
import android.animation.ValueAnimator;
import android.content.Context;
import android.graphics.Canvas;
import android.graphics.Paint;
import android.util.AttributeSet;
import android.view.View;
import android.view.animation.LinearInterpolator;

import androidx.core.content.res.ResourcesCompat;

import com.google.android.material.color.MaterialColors;
import com.limelight.R;

/**
 * The small ring before the PC's name while a connection is under way: a faint track and a short ruby arc, the only thing that moves.
 * The view is drawn once and turned about its middle, so a frame touches a transform and nothing else; it stops when the window is
 * away, and with reduced motion it rests.
 */
public final class ConnectingRing extends View {
    private static final long TURN_MS = 900;
    private static final long SHOWCASE_TURN_MS = 1100;
    /** The arc's length, and where its middle rests when it does not move: at the top. */
    static final float ARC_DEGREES = 100f;
    static final float SHOWCASE_ARC_DEGREES = 126f;
    static final float SHOWCASE_LEAST_PROGRESS = 0.06f;
    static final float STROKE_DP = 2.5f;
    static final float SHOWCASE_STROKE_DP = 4f;
    static final float SHOWCASE_AIR_DP = 3f;

    private final Paint track = new Paint(Paint.ANTI_ALIAS_FLAG);
    private final Paint arc = new Paint(Paint.ANTI_ALIAS_FLAG);
    private final Paint disc = new Paint(Paint.ANTI_ALIAS_FLAG);
    private ObjectAnimator turning;
    private boolean moving;
    private boolean windowVisible = true;
    private boolean showcaseMode;
    private boolean waiting;
    private int showcasePlayPx;
    private float progress;
    private float phase;
    private android.graphics.drawable.Drawable playIcon;
    private int warnColor;

    public ConnectingRing(Context context) {
        this(context, null);
    }

    public ConnectingRing(Context context, AttributeSet attrs) {
        super(context, attrs);
        AppTheme.Look look = AppTheme.look(context);
        boolean highContrast = look == AppTheme.Look.HIGH_CONTRAST;
        float stroke = getResources().getDisplayMetrics().density * STROKE_DP;
        track.setStyle(Paint.Style.STROKE);
        track.setStrokeWidth(stroke);
        track.setColor(MaterialColors.getColor(context, highContrast ? R.attr.glassControlRim : R.attr.glassTrack, 0));
        arc.setStyle(Paint.Style.STROKE);
        arc.setStrokeWidth(stroke);
        arc.setColor(ResourcesCompat.getColor(getResources(), highContrast ? R.color.nj_hc_color_moon
                : look == AppTheme.Look.DAY ? R.color.nj_day_color_moon_ink : R.color.nj_color_moon_ink, null));
        warnColor = MaterialColors.getColor(context, R.attr.glassWarn, 0xFFFFB74D);
        setImportantForAccessibility(IMPORTANT_FOR_ACCESSIBILITY_NO);
    }

    /** Switches the ring to Showcase's large ring drawn around a centered circular Play button. */
    public void setShowcaseMode(int playDiameterPx, int accentColor, int onAccentColor, int iconRes) {
        showcaseMode = true;
        showcasePlayPx = playDiameterPx;
        float density = getResources().getDisplayMetrics().density;
        float stroke = density * SHOWCASE_STROKE_DP;
        track.setStrokeWidth(stroke);
        track.setColor(0x30FFFFFF);
        arc.setStrokeWidth(stroke);
        arc.setStrokeCap(Paint.Cap.ROUND);
        arc.setColor(0xFFFFFFFF);
        disc.setStyle(Paint.Style.FILL);
        disc.setColor(accentColor);
        playIcon = androidx.appcompat.content.res.AppCompatResources.getDrawable(getContext(), iconRes);
        if (playIcon != null) {
            playIcon = playIcon.mutate();
            playIcon.setTint(onAccentColor);
        }
        invalidate();
        updateMotion();
    }

    /** Returns the total diameter needed for the Showcase Play disc plus its air gap and outer ring stroke. */
    public static int showcaseOuterSize(Context context, int playDiameterPx) {
        float density = context.getResources().getDisplayMetrics().density;
        return playDiameterPx + Math.round(2f * (SHOWCASE_AIR_DP + SHOWCASE_STROKE_DP) * density);
    }

    /** In Showcase mode, waiting for user attention (Steam Guard / UAC) shows a steady amber ring. */
    public void setWaiting(boolean waiting) {
        if (this.waiting == waiting) return;
        this.waiting = waiting;
        if (waiting) stopTurning();
        else updateMotion();
        invalidate();
    }

    /** Progress fraction [0..1] drawn as a static arc when reduced motion is enabled in Showcase mode. */
    public void setProgress(float progress) {
        float clamped = Math.max(0f, Math.min(1f, progress));
        if (Math.abs(this.progress - clamped) < 0.001f) return;
        this.progress = clamped;
        invalidate();
    }

    /** Starts the arc, or stops it where it is. With reduced motion it rests. */
    public void setMoving(boolean moving) {
        this.moving = moving;
        updateMotion();
    }

    public boolean isTurning() {
        return moving && shouldRun();
    }

    private boolean shouldRun() {
        return moving && !waiting && windowVisible && isAttachedToWindow() && isShown() && !Motion.reduced(getContext());
    }

    /** A stopped activity's window goes away with its views still "shown": nothing else would stop the turn. */
    @Override
    protected void onWindowVisibilityChanged(int visibility) {
        super.onWindowVisibilityChanged(visibility);
        windowVisible = visibility == VISIBLE;
        updateMotion();
    }

    @Override
    public boolean hasOverlappingRendering() {
        return false;
    }

    /** The ring's radius in a view of this size: its stroke stays inside the view. */
    static float radius(int width, int height, float stroke) {
        return Math.max(0f, (Math.min(width, height) - stroke) / 2f);
    }

    @Override
    protected void onDraw(Canvas canvas) {
        float radius = radius(getWidth(), getHeight(), arc.getStrokeWidth());
        if (radius <= 0f) return;
        float cx = getWidth() / 2f, cy = getHeight() / 2f;
        if (showcaseMode) {
            float discRadius = showcasePlayPx > 0 ? showcasePlayPx / 2f
                    : Math.max(0f, radius - getResources().getDisplayMetrics().density * (SHOWCASE_AIR_DP + SHOWCASE_STROKE_DP / 2f));
            canvas.drawCircle(cx, cy, discRadius, disc);
            if (playIcon != null) {
                int half = Math.round(discRadius * 0.44f);
                playIcon.setBounds(Math.round(cx) - half, Math.round(cy) - half,
                        Math.round(cx) + half, Math.round(cy) + half);
                playIcon.draw(canvas);
            }
            if (waiting) {
                arc.setColor(warnColor);
                canvas.drawCircle(cx, cy, radius, arc);
                return;
            }
            arc.setColor(0xFFFFFFFF);
            canvas.drawCircle(cx, cy, radius, track);
            float startDeg;
            float sweepDeg;
            if (Motion.reduced(getContext())) {
                startDeg = -90f;
                sweepDeg = Math.max(SHOWCASE_LEAST_PROGRESS, progress) * 360f;
            } else {
                startDeg = phase - 90f;
                sweepDeg = SHOWCASE_ARC_DEGREES;
            }
            canvas.drawArc(cx - radius, cy - radius, cx + radius, cy + radius, startDeg, sweepDeg, false, arc);
            return;
        }
        canvas.drawCircle(cx, cy, radius, track);
        canvas.drawArc(cx - radius, cy - radius, cx + radius, cy + radius, -90f - ARC_DEGREES / 2f, ARC_DEGREES, false, arc);
    }

    @Override
    protected void onAttachedToWindow() {
        super.onAttachedToWindow();
        updateMotion();
    }

    @Override
    protected void onDetachedFromWindow() {
        stopTurning();
        super.onDetachedFromWindow();
    }

    @Override
    protected void onVisibilityChanged(View changedView, int visibility) {
        super.onVisibilityChanged(changedView, visibility);
        updateMotion();
    }

    private void setPhase(float deg) {
        phase = deg % 360f;
        invalidate();
    }

    private void updateMotion() {
        if (!shouldRun()) {
            stopTurning();
        } else if (turning == null && !"robolectric".equals(android.os.Build.FINGERPRINT)) {
            // An animator that never ends would keep a test's looper from ever idling.
            if (showcaseMode) {
                // Turn only the outer arc, keeping the centered Play icon upright!
                turning = ObjectAnimator.ofFloat(this, new android.util.Property<ConnectingRing, Float>(Float.class, "phase") {
                    @Override public Float get(ConnectingRing r) { return r.phase; }
                    @Override public void set(ConnectingRing r, Float value) { r.setPhase(value); }
                }, phase, phase + 360f);
                turning.setDuration(SHOWCASE_TURN_MS);
            } else {
                float from = getRotation() % 360f;
                turning = ObjectAnimator.ofFloat(this, View.ROTATION, from, from + 360f);
                turning.setDuration(TURN_MS);
            }
            turning.setInterpolator(new LinearInterpolator());
            turning.setRepeatCount(ValueAnimator.INFINITE);
            turning.start();
        }
    }

    private void stopTurning() {
        if (turning != null) {
            turning.cancel();
            turning = null;
        }
    }
}

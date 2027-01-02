package com.limelight.ui;

import android.content.Context;
import android.graphics.Canvas;
import android.graphics.Outline;
import android.graphics.Paint;
import android.graphics.Path;
import android.graphics.RectF;
import android.util.AttributeSet;
import android.view.View;
import android.view.ViewOutlineProvider;
import android.widget.LinearLayout;

import com.google.android.material.color.MaterialColors;
import com.limelight.R;

/**
 * A cover on the canvas: its art with one hairline rim, whatever stands under it, and the focus ring around the art alone. Nothing
 * zooms or dims; a pointer lifts the art one step, as it does a control's fill, and a press pushes it in. The art's slot keeps its
 * size whatever is loading, so nothing jumps.
 */
public class CoverCard extends LinearLayout {
    private View frame;
    private final Motion.Feedback feedback = new Motion.Feedback();
    private final float radius;
    private final Paint rim = new Paint(Paint.ANTI_ALIAS_FLAG);
    private final Paint lift = new Paint(Paint.ANTI_ALIAS_FLAG);
    private final float pressScale;
    private final FocusRing focusRing;
    private final RectF rect = new RectF();
    private final Path softClip = new Path();
    /** The page names this card's game: a thin ring while the card has no focus. */
    private boolean named;
    /** The game runs, and no words under the cover say so. */
    private boolean running;
    private Paint mark;
    /** Inline Showcase Play overlay shown on the cover after the first press. */
    private boolean playArmed;
    private boolean playTouchOptions;
    private int playIconRes;
    private android.graphics.drawable.Drawable playIcon;
    private android.graphics.drawable.Drawable optionsIcon;
    private Runnable onPlayOptions;
    private final Paint playScrim = new Paint(Paint.ANTI_ALIAS_FLAG);
    private final Paint playDisc = new Paint(Paint.ANTI_ALIAS_FLAG);
    private final Paint playOptionsFill = new Paint(Paint.ANTI_ALIAS_FLAG);
    private final RectF playOptionsRect = new RectF();
    private float playAlpha;
    private android.animation.ValueAnimator playFade;
    private boolean touchDownOnOptions;

    public CoverCard(Context context) {
        this(context, null);
    }

    public CoverCard(Context context, AttributeSet attrs) {
        super(context, attrs);
        android.content.res.Resources res = context.getResources();
        setOrientation(VERTICAL);
        setWillNotDraw(false);
        setClipChildren(false);
        setClipToPadding(false);
        radius = res.getDimension(R.dimen.glass_cover_radius);
        rim.setStyle(Paint.Style.STROKE);
        rim.setColor(MaterialColors.getColor(context, R.attr.glassSeparator, 0));
        rim.setStrokeWidth(AppTheme.isHighContrast(context) ? res.getDimension(R.dimen.nj_glass_chrome_solid_rim_width)
                : Math.max(1f, res.getDisplayMetrics().density));
        lift.setColor(MaterialColors.getColor(context, R.attr.glassHover, 0));
        pressScale = Motion.pressScale(context);
        focusRing = new FocusRing(context);
        if (android.os.Build.VERSION.SDK_INT >= android.os.Build.VERSION_CODES.O) setDefaultFocusHighlightEnabled(false);
    }

    @Override
    protected void onFinishInflate() {
        super.onFinishInflate();
        frame = findViewById(R.id.console_cover_frame);
        if (frame == null) return;
        frame.setOutlineProvider(new ViewOutlineProvider() {
            @Override public void getOutline(View view, Outline outline) {
                outline.setRoundRect(0, 0, view.getWidth(), view.getHeight(), radius);
            }
        });
        frame.setClipToOutline(true);
    }

    public void setMarks(boolean named, boolean running) {
        if (this.named == named && this.running == running) return;
        this.named = named;
        this.running = running;
        if (mark == null) mark = new Paint(Paint.ANTI_ALIAS_FLAG);
        invalidate();
    }

    public void setNamed(boolean named) {
        setMarks(named, running);
    }

    @Override
    protected void onDetachedFromWindow() {
        super.onDetachedFromWindow();
        reset();
    }

    @Override
    public boolean hasOverlappingRendering() {
        return false;
    }

    @Override
    protected void onFocusChanged(boolean gainFocus, int direction, android.graphics.Rect previously) {
        super.onFocusChanged(gainFocus, direction, previously);
        invalidate();
    }

    /** Whether this card shows focus now. A card in a grid shows the grid's selection instead (GridCover). */
    protected boolean showsFocus() {
        return isFocused();
    }

    @Override
    public void setPressed(boolean pressed) {
        boolean changed = pressed != isPressed();
        super.setPressed(pressed);
        if (changed) feedback.move(this, pressed ? pressScale : 1f, 1f, false, false);
    }

    @Override
    public void setHovered(boolean hovered) {
        boolean changed = hovered != isHovered();
        super.setHovered(hovered);
        if (changed) invalidate();
    }

    void finishFeedback() {
        feedback.finish();
    }

    /** Shows or clears Showcase's inline Play overlay on this cover. */
    public void setCoverPlay(boolean armed, int iconRes, boolean touchOptions, Runnable onOptions) {
        setCoverPlay(armed, iconRes, touchOptions, true, onOptions);
    }

    /** Shows or clears Showcase's inline Play overlay, optionally skipping the fade when rebinding an already-armed cover. */
    public void setCoverPlay(boolean armed, int iconRes, boolean touchOptions, boolean animate, Runnable onOptions) {
        if (!armed) {
            clearCoverPlay();
            return;
        }
        boolean wasArmed = playArmed;
        playArmed = true;
        playTouchOptions = touchOptions;
        onPlayOptions = onOptions;
        if (playIconRes != iconRes || playIcon == null) {
            playIconRes = iconRes;
            playIcon = androidx.appcompat.content.res.AppCompatResources.getDrawable(getContext(), iconRes);
            if (playIcon != null) {
                playIcon = playIcon.mutate();
                playIcon.setTint(getResources().getColor(R.color.nj_color_on_moon, getContext().getTheme()));
            }
        }
        if (touchOptions && optionsIcon == null) {
            optionsIcon = androidx.appcompat.content.res.AppCompatResources.getDrawable(getContext(), R.drawable.ic_tune);
            if (optionsIcon != null) {
                optionsIcon = optionsIcon.mutate();
                optionsIcon.setTint(0xFFFFFFFF);
            }
        }
        playScrim.setColor(0x73000000);
        playDisc.setColor(getResources().getColor(R.color.nj_color_moon, getContext().getTheme()));
        playOptionsFill.setColor(0xB3000000);
        if (playFade != null) playFade.cancel();
        if (animate && !wasArmed && isShown() && Motion.canAnimate(getContext()) && !"robolectric".equals(android.os.Build.FINGERPRINT)) {
            playAlpha = 0f;
            playFade = android.animation.ValueAnimator.ofFloat(0f, 1f);
            playFade.setDuration(140);
            playFade.addUpdateListener(a -> {
                playAlpha = (float) a.getAnimatedValue();
                invalidate();
            });
            playFade.start();
        } else {
            playAlpha = 1f;
            invalidate();
        }
    }

    public void clearCoverPlay() {
        if (!playArmed && playFade == null) return;
        if (playFade != null) {
            playFade.cancel();
            playFade = null;
        }
        playArmed = false;
        playTouchOptions = false;
        onPlayOptions = null;
        playAlpha = 0f;
        touchDownOnOptions = false;
        invalidate();
    }

    public boolean isCoverPlayArmed() {
        return playArmed;
    }

    @Override
    public boolean onTouchEvent(android.view.MotionEvent event) {
        if (playArmed && playTouchOptions && onPlayOptions != null && !playOptionsRect.isEmpty()) {
            int action = event.getActionMasked();
            if (action == android.view.MotionEvent.ACTION_DOWN) {
                touchDownOnOptions = playOptionsRect.contains(event.getX(), event.getY());
                if (touchDownOnOptions) return true;
            } else if (action == android.view.MotionEvent.ACTION_UP && touchDownOnOptions) {
                touchDownOnOptions = false;
                if (playOptionsRect.contains(event.getX(), event.getY())) {
                    playSoundEffect(android.view.SoundEffectConstants.CLICK);
                    onPlayOptions.run();
                }
                return true;
            } else if (action == android.view.MotionEvent.ACTION_CANCEL) {
                touchDownOnOptions = false;
            }
        }
        return super.onTouchEvent(event);
    }

    /** A card coming back from the recycled pool starts at rest. */
    public void reset() {
        feedback.cancel();
        clearCoverPlay();
        setScaleX(1f);
        setScaleY(1f);
        setTranslationZ(0f);
    }

    /**
     * A software canvas, which draws a picture of this view (a screenshot, a drag shadow), knows no outline clip: there the
     * art is clipped to the same round rectangle by hand, so no square corner shows behind the rim.
     */
    @Override
    protected boolean drawChild(Canvas canvas, View child, long drawingTime) {
        if (child != frame || canvas.isHardwareAccelerated()) return super.drawChild(canvas, child, drawingTime);
        int saved = canvas.save();
        softClip.rewind();
        rect.set(child.getLeft(), child.getTop(), child.getRight(), child.getBottom());
        softClip.addRoundRect(rect, radius, radius, Path.Direction.CW);
        canvas.clipPath(softClip);
        boolean more = super.drawChild(canvas, child, drawingTime);
        canvas.restoreToCount(saved);
        return more;
    }

    @Override
    protected void dispatchDraw(Canvas canvas) {
        super.dispatchDraw(canvas);
        if (frame == null || frame.getVisibility() == GONE) return;
        float l = frame.getLeft();
        float t = frame.getTop();
        float r = frame.getRight();
        float b = frame.getBottom();
        if (isHovered()) {
            rect.set(l, t, r, b);
            canvas.drawRoundRect(rect, radius, radius, lift);
        }
        float half = rim.getStrokeWidth() / 2f;
        rect.set(l + half, t + half, r - half, b - half);
        canvas.drawRoundRect(rect, radius - half, radius - half, rim);
        if (running) drawRunning(canvas, l, t, b);
        if (playArmed && playAlpha > 0f) drawCoverPlay(canvas, l, t, r, b);
        if (showsFocus()) focusRing.drawRing(canvas, l, t, r, b, radius);
        else if (named) {
            float wide = NAMED_DP * getResources().getDisplayMetrics().density;
            mark.setStyle(Paint.Style.STROKE);
            mark.setStrokeWidth(wide);
            mark.setColor(MaterialColors.getColor(getContext(), R.attr.glassRing, 0));
            rect.set(l + wide / 2f, t + wide / 2f, r - wide / 2f, b - wide / 2f);
            canvas.drawRoundRect(rect, radius - wide / 2f, radius - wide / 2f, mark);
        }
    }

    private static final float NAMED_DP = 2f, DOT_DP = 9f, DISC_DP = 18f, DOT_IN_DP = 7f;

    /** A green dot on a dark disc in the cover's start corner: at its foot, and on a tile over the name that stands there. */
    private void drawRunning(Canvas canvas, float l, float t, float b) {
        float density = getResources().getDisplayMetrics().density, half = DISC_DP / 2f * density, in = DOT_IN_DP * density + half;
        View tile = findViewById(R.id.console_cover_text);
        float x = getLayoutDirection() == LAYOUT_DIRECTION_RTL ? frame.getRight() - in : l + in;
        float y = tile != null && tile.getVisibility() == VISIBLE ? t + in : b - in;
        mark.setStyle(Paint.Style.FILL);
        mark.setColor(0xB8000000);
        canvas.drawCircle(x, y, half, mark);
        // The disc is dark in every look, so by day too the dot has the night's light green.
        mark.setColor(getResources().getColor(R.color.nj_color_ok, getContext().getTheme()));
        canvas.drawCircle(x, y, DOT_DP / 2f * density, mark);
    }

    /** Draws Showcase's dark scrim, centered Play disc, and (on touch) 48dp corner Options target without overlap. */
    private void drawCoverPlay(Canvas canvas, float l, float t, float r, float b) {
        float density = getResources().getDisplayMetrics().density;
        float w = r - l, h = b - t;
        float shortSide = Math.min(w, h);
        int alpha = Math.round(255 * playAlpha);
        playScrim.setAlpha(Math.round(0x73 * playAlpha));
        rect.set(l, t, r, b);
        canvas.drawRoundRect(rect, radius, radius, playScrim);

        float side = Math.min(48f * density, shortSide * 0.5f);
        float inset = 4f * density;
        float apart = 4f * density;
        boolean rtl = getLayoutDirection() == LAYOUT_DIRECTION_RTL;
        if (playTouchOptions && side > 0) {
            float optLeft = rtl ? l + inset : r - inset - side;
            playOptionsRect.set(optLeft, t + inset, optLeft + side, t + inset + side);
        } else {
            playOptionsRect.setEmpty();
        }

        float size = Math.max(44f * density, Math.min(72f * density, shortSide * 0.55f));
        float discRadius = size / 2f;
        float cx = (l + r) / 2f;
        float cy = (t + b) / 2f;
        if (!playOptionsRect.isEmpty()) {
            float clear = discRadius + apart;
            float nearX = Math.max(playOptionsRect.left, Math.min(cx, playOptionsRect.right));
            float nearY = Math.max(playOptionsRect.top, Math.min(cy, playOptionsRect.bottom));
            float dist = (float) Math.hypot(cx - nearX, cy - nearY);
            if (dist < clear) {
                if (h > w) {
                    cy = Math.min(playOptionsRect.bottom + clear, b - discRadius);
                } else if (rtl) {
                    cx = Math.min(playOptionsRect.right + clear, r - discRadius);
                } else {
                    cx = Math.max(playOptionsRect.left - clear, l + discRadius);
                }
            }
        }

        playDisc.setAlpha(alpha);
        canvas.drawCircle(cx, cy, discRadius, playDisc);
        if (playIcon != null) {
            int iconHalf = Math.round(size * 0.22f);
            playIcon.setAlpha(alpha);
            playIcon.setBounds(Math.round(cx) - iconHalf, Math.round(cy) - iconHalf,
                    Math.round(cx) + iconHalf, Math.round(cy) + iconHalf);
            playIcon.draw(canvas);
        }
        if (!playOptionsRect.isEmpty()) {
            playOptionsFill.setAlpha(Math.round(0xB3 * playAlpha));
            float optRadius = Math.min(playOptionsRect.width(), playOptionsRect.height()) / 2f;
            canvas.drawCircle(playOptionsRect.centerX(), playOptionsRect.centerY(), optRadius, playOptionsFill);
            if (optionsIcon != null) {
                int optHalf = Math.round(side * 0.22f);
                optionsIcon.setAlpha(alpha);
                optionsIcon.setBounds(Math.round(playOptionsRect.centerX()) - optHalf,
                        Math.round(playOptionsRect.centerY()) - optHalf,
                        Math.round(playOptionsRect.centerX()) + optHalf,
                        Math.round(playOptionsRect.centerY()) + optHalf);
                optionsIcon.draw(canvas);
            }
        }
    }
}

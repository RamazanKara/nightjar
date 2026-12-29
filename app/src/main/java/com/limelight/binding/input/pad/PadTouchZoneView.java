package com.limelight.binding.input.pad;

import android.annotation.SuppressLint;
import android.content.Context;
import android.graphics.Canvas;
import android.graphics.Paint;
import android.graphics.RectF;
import android.os.SystemClock;
import android.view.MotionEvent;
import android.view.View;

import com.limelight.binding.input.ControllerHandler;
import com.limelight.binding.input.TouchGyroSensor;

/**
 * Play-mode view for a {@link PadTouchZone}: claims touches edge-to-edge under strict
 * {@code activePointerId} isolation, requests unbuffered dispatch, replays historical move
 * samples, stays invisible and allocation/redraw-free when {@code opacity == 0}, renders a
 * minimal {@link PadSkin70} floating ring otherwise, and auto-cancels on hide or detach.
 */
@SuppressLint("ViewConstructor")
final class PadTouchZoneView extends View {
    private static final int DECAY_TICK_MS = 16;

    final PadTouchZone zone;
    TouchGyroSensor gyro;
    final PadTouchZoneHandler handler;
    private final PadSkin70 skin;
    private final float density;
    private final RectF rect = new RectF();
    private ModernController.PointerSink pointerSink;
    private float baseOpacity = 1f;
    private float effectiveBoxOpacity;
    private float effectiveIndicatorOpacity;
    private int activePointerId = MotionEvent.INVALID_POINTER_ID;
    private long decayTickNs;
    private Runnable pendingTapUp;

    private final Runnable decayTick = new Runnable() {
        @Override
        public void run() {
            long now = SystemClock.elapsedRealtimeNanos();
            long elapsed = Math.max(1_000_000L, now - decayTickNs);
            decayTickNs = now;
            if (handler.tickDecay(elapsed)) {
                postDelayed(this, DECAY_TICK_MS);
            }
        }
    };

    PadTouchZoneView(Context context, PadTouchZone zone, PadTouchZoneHandler handler, PadSkin70 skin) {
        super(context);
        this.zone = zone;
        this.handler = handler;
        this.skin = skin;
        this.density = context.getResources().getDisplayMetrics().density;
        setFocusable(false);
        setClickable(false);
        setImportantForAccessibility(IMPORTANT_FOR_ACCESSIBILITY_NO);
    }

    void setPointerSink(ModernController.PointerSink sink) {
        this.pointerSink = sink;
    }

    void setBaseOpacity(float baseOpacity) {
        this.baseOpacity = Math.max(0f, Math.min(1f, baseOpacity));
        float nextBox = this.baseOpacity * (zone.opacity / 100f);
        float nextIndicator = this.baseOpacity * (zone.effectiveIndicatorOpacity() / 100f);
        boolean changed = Float.compare(nextBox, effectiveBoxOpacity) != 0
                || Float.compare(nextIndicator, effectiveIndicatorOpacity) != 0;
        effectiveBoxOpacity = nextBox;
        effectiveIndicatorOpacity = nextIndicator;
        if (changed) invalidate();
    }

    void onTap(int mouseButton) {
        flushPendingTapUp();
        ModernController.PointerSink sink = pointerSink;
        if (sink == null) return;
        sink.button(mouseButton, true);
        Runnable release = new Runnable() {
            @Override
            public void run() {
                if (pendingTapUp != this) return;
                pendingTapUp = null;
                sink.button(mouseButton, false);
            }
        };
        pendingTapUp = release;
        postDelayed(release, ControllerHandler.MINIMUM_BUTTON_DOWN_TIME_MS);
    }

    @Override
    public boolean hasOverlappingRendering() {
        return false;
    }

    @SuppressLint("ClickableViewAccessibility")
    @Override
    public boolean onTouchEvent(MotionEvent event) {
        switch (event.getActionMasked()) {
            case MotionEvent.ACTION_DOWN: {
                requestUnbufferedDispatch(event);
                if (activePointerId == MotionEvent.INVALID_POINTER_ID) {
                    int index = 0;
                    int id = event.getPointerId(index);
                    activePointerId = id;
                    removeCallbacks(decayTick);
                    float lx = event.getX(index);
                    float ly = event.getY(index);
                    float travel = PadTouchZoneHandler.defaultTravelRadius(getWidth(), getHeight(), density);
                    handler.down(id, lx, ly, getLeft() + lx, getTop() + ly,
                            getWidth(), getHeight(), travel, event.getEventTime());
                    redraw();
                }
                return true;
            }
            case MotionEvent.ACTION_POINTER_DOWN: {
                if (activePointerId == MotionEvent.INVALID_POINTER_ID) {
                    requestUnbufferedDispatch(event);
                    int index = event.getActionIndex();
                    int id = event.getPointerId(index);
                    activePointerId = id;
                    removeCallbacks(decayTick);
                    float lx = event.getX(index);
                    float ly = event.getY(index);
                    float travel = PadTouchZoneHandler.defaultTravelRadius(getWidth(), getHeight(), density);
                    handler.down(id, lx, ly, getLeft() + lx, getTop() + ly,
                            getWidth(), getHeight(), travel, event.getEventTime());
                    redraw();
                }
                return true;
            }
            case MotionEvent.ACTION_MOVE: {
                if (activePointerId == MotionEvent.INVALID_POINTER_ID) return false;
                int index = event.findPointerIndex(activePointerId);
                if (index < 0) return true;
                if (zone.kind.isLook()) {
                    int history = event.getHistorySize();
                    for (int h = 0; h < history; h++) {
                        float hx = event.getHistoricalX(index, h);
                        float hy = event.getHistoricalY(index, h);
                        handler.move(activePointerId, hx, hy, getLeft() + hx, getTop() + hy,
                                PadControlView.eventTimeNs(event, h), density, true);
                    }
                }
                float lx = event.getX(index);
                float ly = event.getY(index);
                handler.move(activePointerId, lx, ly, getLeft() + lx, getTop() + ly,
                        PadControlView.eventTimeNs(event, -1), density, false);
                if (zone.kind == PadTouchZone.Kind.LOOK_STICK) {
                    startDecayIfNeeded();
                }
                redraw();
                return true;
            }
            case MotionEvent.ACTION_POINTER_UP: {
                int id = event.getPointerId(event.getActionIndex());
                if (id == activePointerId) {
                    activePointerId = MotionEvent.INVALID_POINTER_ID;
                    handler.up(id, event.getEventTime());
                    startDecayIfNeeded();
                    redraw();
                }
                return true;
            }
            case MotionEvent.ACTION_UP: {
                int id = event.getPointerId(event.getActionIndex());
                if (id == activePointerId) {
                    activePointerId = MotionEvent.INVALID_POINTER_ID;
                    handler.up(id, event.getEventTime());
                    startDecayIfNeeded();
                    redraw();
                } else if (activePointerId != MotionEvent.INVALID_POINTER_ID) {
                    releaseInput();
                }
                return true;
            }
            case MotionEvent.ACTION_CANCEL:
                releaseInput();
                return true;
            default:
                return false;
        }
    }

    @Override
    protected void onDraw(Canvas canvas) {
        if (effectiveBoxOpacity <= 0f && effectiveIndicatorOpacity <= 0f) return;
        float w = getWidth();
        float h = getHeight();
        if (w <= 0f || h <= 0f) return;
        try {
            if (effectiveBoxOpacity > 0f) {
                skin.setOpacity(effectiveBoxOpacity);
                float inset = 2f * density;
                rect.set(inset, inset, w - inset, h - inset);
                float radius = 12f * density;
                Paint border = skin.line(PadSkin70.alpha(skin.rim, 0.35f), density);
                canvas.drawRoundRect(rect, radius, radius, border);
            }
            if (!handler.isActive() || effectiveIndicatorOpacity <= 0f) return;
            skin.setOpacity(effectiveIndicatorOpacity);
            if (zone.kind.isMove()) {
                drawFloatingMoveStick(canvas, w, h);
            } else {
                float dotR = 14f * density;
                canvas.drawCircle(handler.touchX(), handler.touchY(), dotR,
                        skin.line(PadSkin70.alpha(skin.pressedRim, 0.7f), 1.5f * density));
            }
        } finally {
            skin.setOpacity(1f);
        }
    }

    /**
     * Sculpted {@link PadSkin70} floating analog/WASD stick indicator (#294): recessed socket well,
     * directional W/A/S/D markers or compass ticks, auto-sprint outer rim arc, directional glow,
     * and concave thumbstick cap — strictly zero allocations per frame.
     */
    private void drawFloatingMoveStick(Canvas canvas, float w, float h) {
        float travel = PadTouchZoneHandler.defaultTravelRadius(w, h, density);
        float ox = handler.originX();
        float oy = handler.originY();
        boolean sprinting = handler.isSprinting();
        boolean wasd = zone.kind == PadTouchZone.Kind.MOVE_WASD;
        float sx = handler.stickX();
        float sy = handler.stickY();
        float mag = (float) Math.min(1f, Math.hypot(sx, sy));

        // Sculpted recessed socket disc + inner dark well.
        int socketRim = sprinting ? skin.pressedRim : PadSkin70.alpha(skin.rim, 0.72f);
        skin.disc(canvas, ox, oy, travel, travel, skin.fill, socketRim, 0f);
        float wellR = travel * 0.85f;
        canvas.drawCircle(ox, oy, wellR, skin.fill(PadSkin70.SOCKET_WELL));
        canvas.drawCircle(ox, oy, wellR, skin.line(
                sprinting ? PadSkin70.alpha(skin.pressedRim, 0.65f) : PadSkin70.alpha(skin.rim, 0.36f),
                1.2f * density));
        canvas.drawCircle(ox, oy, travel * 0.56f, skin.line(PadSkin70.alpha(skin.rim, 0.18f), density));

        // Auto-sprint forward outer rim guide + active sprint highlight.
        if (wasd && zone.autoSprint) {
            float sprintR = travel + 4.5f * density;
            float arcHalf = PadTouchZoneHandler.SPRINT_ENGAGE_ARC_DEG;
            rect.set(ox - sprintR, oy - sprintR, ox + sprintR, oy + sprintR);
            int sprintColor = sprinting ? skin.pressedRim : PadSkin70.alpha(skin.rim, 0.40f);
            canvas.drawArc(rect, -90f - arcHalf, arcHalf * 2f, false,
                    skin.line(sprintColor, (sprinting ? 2.6f : 1.3f) * density));
        }

        // Directional W/A/S/D markers (MOVE_WASD) or 4 crisp compass ticks (MOVE_STICK).
        if (wasd) {
            float reach = travel * 0.66f;
            float capHalf = Math.max(6.5f * density, travel * 0.18f);
            drawFloatingWasdMarker(canvas, "W", ox, oy - reach, capHalf, sy > 0.25f);
            drawFloatingWasdMarker(canvas, "S", ox, oy + reach, capHalf, sy < -0.25f);
            drawFloatingWasdMarker(canvas, "A", ox - reach, oy, capHalf, sx < -0.25f);
            drawFloatingWasdMarker(canvas, "D", ox + reach, oy, capHalf, sx > 0.25f);
        } else {
            Paint tick = skin.line(PadSkin70.alpha(skin.label, 0.58f), 1.5f * density);
            for (int i = 0; i < 4; i++) {
                int dx = i == 0 ? 1 : i == 2 ? -1 : 0;
                int dy = i == 1 ? 1 : i == 3 ? -1 : 0;
                canvas.drawLine(ox + dx * travel * 0.72f, oy + dy * travel * 0.72f,
                        ox + dx * travel * 0.84f, oy + dy * travel * 0.84f, tick);
            }
        }

        // Directional glow arc along the outer socket rim while deflected.
        if (mag > 0.05f) {
            float angle = (float) Math.toDegrees(Math.atan2(-sy, sx));
            float sweep = 34f + 52f * mag;
            float ringR = travel - skin.rimWidth * 0.5f;
            rect.set(ox - ringR, oy - ringR, ox + ringR, oy + ringR);
            canvas.drawArc(rect, angle - sweep * 0.5f, sweep, false,
                    skin.line(skin.pressedRim, skin.rimWidth + (1f + 1.8f * mag) * density));
        }

        // Clamped thumbstick cap matching PadPainter's concave dish aesthetic.
        float dx = handler.touchX() - ox;
        float dy = handler.touchY() - oy;
        float dist = (float) Math.hypot(dx, dy);
        float kx = ox;
        float ky = oy;
        if (dist > 0f) {
            float clamped = Math.min(dist, travel);
            kx = ox + (dx / dist) * clamped;
            ky = oy + (dy / dist) * clamped;
        }
        float knobR = Math.max(12f * density, travel * 0.34f);
        int capBody = PadSkin70.blend(skin.fill, skin.pressedFill, sprinting ? 0.65f : 0.30f);
        int capRim = sprinting || mag > 0.05f ? skin.pressedRim : skin.rim;
        skin.disc(canvas, kx, ky, knobR, knobR, capBody, capRim, 0f);
        canvas.drawCircle(kx, ky, knobR * 0.64f, skin.fill(PadSkin70.SOCKET_WELL));
        canvas.drawCircle(kx, ky, knobR * 0.64f,
                skin.line(PadSkin70.alpha(capRim, 0.62f), 1.25f * density));
        canvas.drawCircle(kx, ky, Math.max(2f * density, knobR * 0.11f), skin.fill(capRim));
    }

    private void drawFloatingWasdMarker(Canvas canvas, String letter, float cx, float cy, float half, boolean active) {
        rect.set(cx - half, cy - half, cx + half, cy + half);
        float corner = half * 0.42f;
        if (active) {
            canvas.drawRoundRect(rect, corner, corner, skin.fill(PadSkin70.alpha(skin.pressedFill, 0.85f)));
        }
        canvas.drawRoundRect(rect, corner, corner,
                skin.line(active ? skin.pressedRim : PadSkin70.alpha(skin.rim, 0.42f), density));
        skin.text(canvas, letter, cx, cy, half * 1.18f);
    }

    @Override
    public void setVisibility(int visibility) {
        super.setVisibility(visibility);
        if (visibility != VISIBLE) releaseInput();
    }

    @Override
    public void onVisibilityAggregated(boolean isVisible) {
        super.onVisibilityAggregated(isVisible);
        if (gyro != null) gyro.setVisible(isVisible);
    }

    @Override
    protected void onVisibilityChanged(View changedView, int visibility) {
        super.onVisibilityChanged(changedView, visibility);
        if (visibility != VISIBLE) releaseInput();
    }

    @Override
    protected void onDetachedFromWindow() {
        super.onDetachedFromWindow();
        releaseInput();
    }

    void releaseInput() {
        activePointerId = MotionEvent.INVALID_POINTER_ID;
        removeCallbacks(decayTick);
        flushPendingTapUp();
        handler.release();
        redraw();
    }

    private void startDecayIfNeeded() {
        removeCallbacks(decayTick);
        if (handler.isDecayActive()) {
            decayTickNs = SystemClock.elapsedRealtimeNanos();
            postDelayed(decayTick, DECAY_TICK_MS);
        }
    }

    private void flushPendingTapUp() {
        Runnable pending = pendingTapUp;
        if (pending != null) {
            removeCallbacks(pending);
            pending.run();
        }
    }

    private void redraw() {
        if (effectiveBoxOpacity > 0f || effectiveIndicatorOpacity > 0f) invalidate();
    }
}

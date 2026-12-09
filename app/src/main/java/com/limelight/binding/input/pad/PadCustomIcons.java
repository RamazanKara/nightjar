package com.limelight.binding.input.pad;

import android.graphics.Canvas;
import android.graphics.Paint;
import android.graphics.Path;
import android.graphics.RectF;

/**
 * Zero-allocation geometric vector glyph renderer for {@link PadCustomButton.Icon} (Nightjar #294).
 * Draws crisp 2-pass (dark hairline + white ink) symbols matching {@link PadSkin70} and
 * {@link PadGlyphs} by reusing {@link PadSkin70#iconPath} and {@link PadSkin70#iconRect}.
 */
final class PadCustomIcons {
    private PadCustomIcons() {
    }

    /** Draws {@code icon} centered at ({@code cx}, {@code cy}) within radius {@code r}; no-op for {@code NONE}. */
    static void draw(Canvas canvas, PadSkin70 skin, PadCustomButton.Icon icon, float cx, float cy, float r) {
        if (canvas == null || skin == null || icon == null || icon == PadCustomButton.Icon.NONE || r <= 0f) {
            return;
        }
        float stroke = Math.max(1.5f * skin.density, r * 0.16f);
        Path p = skin.iconPath;
        RectF rect = skin.iconRect;
        for (int pass = 0; pass < 2; pass++) {
            Paint paint = skin.ink(pass, stroke);
            switch (icon) {
                case FIRE:
                    drawFire(canvas, cx, cy, r, paint);
                    break;
                case SCOPE:
                    drawScope(canvas, cx, cy, r, paint);
                    break;
                case CROUCH:
                    drawCrouch(canvas, p, cx, cy, r, paint);
                    break;
                case JUMP:
                    drawJump(canvas, p, cx, cy, r, paint);
                    break;
                case RELOAD:
                    drawReload(canvas, p, rect, cx, cy, r, paint);
                    break;
                case SPRINT:
                    drawSprint(canvas, p, cx, cy, r, paint);
                    break;
                case MELEE:
                    drawMelee(canvas, p, cx, cy, r, paint);
                    break;
                case INTERACT:
                    drawInteract(canvas, p, cx, cy, r, paint);
                    break;
                case VEHICLE:
                    drawVehicle(canvas, cx, cy, r, paint);
                    break;
                case SCORE:
                    drawScore(canvas, p, cx, cy, r, paint);
                    break;
                case MENU:
                    drawMenu(canvas, cx, cy, r, paint);
                    break;
                case MAP:
                    drawMap(canvas, p, cx, cy, r, paint);
                    break;
                case GRENADE:
                    drawGrenade(canvas, p, rect, cx, cy, r, paint);
                    break;
                case HEAL:
                    drawHeal(canvas, cx, cy, r, paint);
                    break;
                case PEEK_L:
                    drawPeek(canvas, p, rect, cx, cy, r, true, paint);
                    break;
                case PEEK_R:
                    drawPeek(canvas, p, rect, cx, cy, r, false, paint);
                    break;
                case SWAP_LAYOUT:
                    drawSwapLayout(canvas, p, cx, cy, r, paint);
                    break;
                case NONE:
                default:
                    break;
            }
        }
    }

    private static void drawFire(Canvas canvas, float cx, float cy, float r, Paint paint) {
        canvas.drawCircle(cx, cy, r * 0.56f, paint);
        canvas.drawLine(cx, cy - r * 0.92f, cx, cy - r * 0.34f, paint);
        canvas.drawLine(cx, cy + r * 0.34f, cx, cy + r * 0.92f, paint);
        canvas.drawLine(cx - r * 0.92f, cy, cx - r * 0.34f, cy, paint);
        canvas.drawLine(cx + r * 0.34f, cy, cx + r * 0.92f, cy, paint);
        canvas.drawPoint(cx, cy, paint);
    }

    private static void drawScope(Canvas canvas, float cx, float cy, float r, Paint paint) {
        canvas.drawCircle(cx, cy, r * 0.80f, paint);
        canvas.drawCircle(cx, cy, r * 0.24f, paint);
        canvas.drawLine(cx, cy - r * 0.96f, cx, cy - r * 0.56f, paint);
        canvas.drawLine(cx, cy + r * 0.56f, cx, cy + r * 0.96f, paint);
        canvas.drawLine(cx - r * 0.96f, cy, cx - r * 0.56f, cy, paint);
        canvas.drawLine(cx + r * 0.56f, cy, cx + r * 0.96f, cy, paint);
    }

    private static void drawCrouch(Canvas canvas, Path p, float cx, float cy, float r, Paint paint) {
        p.reset();
        p.moveTo(cx - r * 0.58f, cy - r * 0.36f);
        p.lineTo(cx, cy + r * 0.22f);
        p.lineTo(cx + r * 0.58f, cy - r * 0.36f);
        canvas.drawPath(p, paint);
        canvas.drawLine(cx - r * 0.62f, cy + r * 0.56f, cx + r * 0.62f, cy + r * 0.56f, paint);
    }

    private static void drawJump(Canvas canvas, Path p, float cx, float cy, float r, Paint paint) {
        p.reset();
        p.moveTo(cx - r * 0.54f, cy + r * 0.04f);
        p.lineTo(cx, cy - r * 0.56f);
        p.lineTo(cx + r * 0.54f, cy + r * 0.04f);
        p.moveTo(cx - r * 0.38f, cy + r * 0.44f);
        p.lineTo(cx, cy + r * 0.04f);
        p.lineTo(cx + r * 0.38f, cy + r * 0.44f);
        canvas.drawPath(p, paint);
        canvas.drawLine(cx - r * 0.56f, cy + r * 0.72f, cx + r * 0.56f, cy + r * 0.72f, paint);
    }

    private static void drawReload(Canvas canvas, Path p, RectF rect, float cx, float cy, float r, Paint paint) {
        float ar = r * 0.68f;
        rect.set(cx - ar, cy - ar, cx + ar, cy + ar);
        canvas.drawArc(rect, -60f, 275f, false, paint);
        // Arrowhead at top-right of the arc (-60 deg).
        float ax = cx + (float) Math.cos(Math.toRadians(-60.0)) * ar;
        float ay = cy + (float) Math.sin(Math.toRadians(-60.0)) * ar;
        p.reset();
        p.moveTo(ax - r * 0.34f, ay - r * 0.08f);
        p.lineTo(ax + r * 0.08f, ay + r * 0.06f);
        p.lineTo(ax + r * 0.02f, ay - r * 0.36f);
        canvas.drawPath(p, paint);
    }

    private static void drawSprint(Canvas canvas, Path p, float cx, float cy, float r, Paint paint) {
        p.reset();
        p.moveTo(cx - r * 0.56f, cy - r * 0.50f);
        p.lineTo(cx - r * 0.04f, cy);
        p.lineTo(cx - r * 0.56f, cy + r * 0.50f);
        p.moveTo(cx + r * 0.08f, cy - r * 0.50f);
        p.lineTo(cx + r * 0.60f, cy);
        p.lineTo(cx + r * 0.08f, cy + r * 0.50f);
        canvas.drawPath(p, paint);
    }

    private static void drawMelee(Canvas canvas, Path p, float cx, float cy, float r, Paint paint) {
        p.reset();
        // Diagonal blade from bottom-left to top-right.
        p.moveTo(cx - r * 0.66f, cy + r * 0.66f);
        p.lineTo(cx + r * 0.68f, cy - r * 0.68f);
        // Crossguard near lower-left hilt.
        p.moveTo(cx - r * 0.58f, cy + r * 0.10f);
        p.lineTo(cx - r * 0.10f, cy + r * 0.58f);
        canvas.drawPath(p, paint);
    }

    private static void drawInteract(Canvas canvas, Path p, float cx, float cy, float r, Paint paint) {
        p.reset();
        p.moveTo(cx, cy - r * 0.78f);
        p.lineTo(cx + r * 0.78f, cy);
        p.lineTo(cx, cy + r * 0.78f);
        p.lineTo(cx - r * 0.78f, cy);
        p.close();
        canvas.drawPath(p, paint);
        canvas.drawCircle(cx, cy, r * 0.22f, paint);
    }

    private static void drawVehicle(Canvas canvas, float cx, float cy, float r, Paint paint) {
        float wheelR = r * 0.76f;
        canvas.drawCircle(cx, cy, wheelR, paint);
        canvas.drawCircle(cx, cy, r * 0.20f, paint);
        // Horizontal steering spokes + lower vertical spoke.
        canvas.drawLine(cx - wheelR, cy, cx - r * 0.20f, cy, paint);
        canvas.drawLine(cx + r * 0.20f, cy, cx + wheelR, cy, paint);
        canvas.drawLine(cx, cy + r * 0.20f, cx, cy + wheelR, paint);
    }

    private static void drawScore(Canvas canvas, Path p, float cx, float cy, float r, Paint paint) {
        p.reset();
        float bottom = cy + r * 0.62f;
        // Left (medium), center (tall), right (short) leaderboard bars.
        p.moveTo(cx - r * 0.56f, bottom);
        p.lineTo(cx - r * 0.56f, cy - r * 0.10f);
        p.moveTo(cx, bottom);
        p.lineTo(cx, cy - r * 0.66f);
        p.moveTo(cx + r * 0.56f, bottom);
        p.lineTo(cx + r * 0.56f, cy + r * 0.16f);
        p.moveTo(cx - r * 0.78f, bottom);
        p.lineTo(cx + r * 0.78f, bottom);
        canvas.drawPath(p, paint);
    }

    private static void drawMenu(Canvas canvas, float cx, float cy, float r, Paint paint) {
        float hw = r * 0.66f;
        float dy = r * 0.44f;
        canvas.drawLine(cx - hw, cy - dy, cx + hw, cy - dy, paint);
        canvas.drawLine(cx - hw, cy, cx + hw, cy, paint);
        canvas.drawLine(cx - hw, cy + dy, cx + hw, cy + dy, paint);
    }

    private static void drawMap(Canvas canvas, Path p, float cx, float cy, float r, Paint paint) {
        float hw = r * 0.76f;
        float hh = r * 0.56f;
        float fold = r * 0.16f;
        float third = hw / 3f;
        p.reset();
        p.moveTo(cx - hw, cy - hh + fold);
        p.lineTo(cx - third, cy - hh - fold);
        p.lineTo(cx + third, cy - hh + fold);
        p.lineTo(cx + hw, cy - hh - fold);
        p.lineTo(cx + hw, cy + hh - fold);
        p.lineTo(cx + third, cy + hh + fold);
        p.lineTo(cx - third, cy + hh - fold);
        p.lineTo(cx - hw, cy + hh + fold);
        p.close();
        p.moveTo(cx - third, cy - hh - fold);
        p.lineTo(cx - third, cy + hh - fold);
        p.moveTo(cx + third, cy - hh + fold);
        p.lineTo(cx + third, cy + hh + fold);
        canvas.drawPath(p, paint);
    }

    private static void drawGrenade(Canvas canvas, Path p, RectF rect, float cx, float cy, float r, Paint paint) {
        rect.set(cx - r * 0.48f, cy - r * 0.24f, cx + r * 0.48f, cy + r * 0.76f);
        canvas.drawRoundRect(rect, r * 0.36f, r * 0.36f, paint);
        p.reset();
        // Top fuse cap and lever.
        p.moveTo(cx - r * 0.20f, cy - r * 0.24f);
        p.lineTo(cx - r * 0.20f, cy - r * 0.56f);
        p.lineTo(cx + r * 0.22f, cy - r * 0.56f);
        p.lineTo(cx + r * 0.22f, cy - r * 0.24f);
        p.moveTo(cx + r * 0.22f, cy - r * 0.50f);
        p.lineTo(cx + r * 0.56f, cy - r * 0.26f);
        p.lineTo(cx + r * 0.56f, cy + r * 0.18f);
        canvas.drawPath(p, paint);
        // Pin ring on upper left.
        canvas.drawCircle(cx - r * 0.44f, cy - r * 0.50f, r * 0.16f, paint);
    }

    private static void drawHeal(Canvas canvas, float cx, float cy, float r, Paint paint) {
        float arm = r * 0.68f;
        canvas.drawLine(cx, cy - arm, cx, cy + arm, paint);
        canvas.drawLine(cx - arm, cy, cx + arm, cy, paint);
    }

    private static void drawPeek(Canvas canvas, Path p, RectF rect, float cx, float cy, float r,
                                 boolean left, Paint paint) {
        float dir = left ? -1f : 1f;
        // Curved lean stem rising from bottom center and curving toward left or right.
        p.reset();
        p.moveTo(cx - dir * r * 0.28f, cy + r * 0.64f);
        p.quadTo(cx - dir * r * 0.28f, cy - r * 0.24f, cx + dir * r * 0.46f, cy - r * 0.28f);
        // Arrowhead pointing in lean direction.
        p.moveTo(cx + dir * r * 0.12f, cy - r * 0.64f);
        p.lineTo(cx + dir * r * 0.56f, cy - r * 0.28f);
        p.lineTo(cx + dir * r * 0.16f, cy + r * 0.08f);
        canvas.drawPath(p, paint);
    }

    private static void drawSwapLayout(Canvas canvas, Path p, float cx, float cy, float r, Paint paint) {
        p.reset();
        // Upper arrow pointing right.
        float topY = cy - r * 0.30f;
        p.moveTo(cx - r * 0.64f, topY);
        p.lineTo(cx + r * 0.60f, topY);
        p.moveTo(cx + r * 0.28f, topY - r * 0.28f);
        p.lineTo(cx + r * 0.64f, topY);
        p.lineTo(cx + r * 0.28f, topY + r * 0.28f);
        // Lower arrow pointing left.
        float botY = cy + r * 0.30f;
        p.moveTo(cx + r * 0.64f, botY);
        p.lineTo(cx - r * 0.60f, botY);
        p.moveTo(cx - r * 0.28f, botY - r * 0.28f);
        p.lineTo(cx - r * 0.64f, botY);
        p.lineTo(cx - r * 0.28f, botY + r * 0.28f);
        canvas.drawPath(p, paint);
    }
}

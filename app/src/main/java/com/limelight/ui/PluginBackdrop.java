/** A single still backdrop per window. It never follows the scroll offset or the focused game. */
package com.limelight.ui;

import android.graphics.Bitmap;
import android.graphics.Canvas;
import android.graphics.ColorFilter;
import android.graphics.LinearGradient;
import android.graphics.Paint;
import android.graphics.PixelFormat;
import android.graphics.RadialGradient;
import android.graphics.Rect;
import android.graphics.Shader;
import android.graphics.drawable.Drawable;
import android.view.View;

import com.limelight.R;

import org.json.JSONObject;

final class PluginBackdrop extends Drawable {
    private final Paint brush = new Paint(Paint.ANTI_ALIAS_FLAG | Paint.FILTER_BITMAP_FLAG);
    private final int canvas, to, ink;
    private final boolean floor;
    private Bitmap still;

    private PluginBackdrop(PluginContext plugin, int canvas, boolean game) {
        this.canvas = canvas;
        JSONObject effect = plugin.background;
        floor = "floor".equals(effect.optString("kind"));
        to = 0xff000000 | effect.optInt(!plugin.day && !effect.isNull("toNight") ? "toNight" : "to", canvas);
        // The policy bounds the ink as an opaque surface. Dim the lines behind the game description.
        ink = (game ? 0x22000000 : 0x2b000000) | effect.optInt("ink", canvas & 0xffffff);
    }

    static void apply(ShellFrame frame, View bar, boolean game, int canvas) {
        PluginContext plugin = PluginContext.of(frame.getContext());
        if (plugin == null) return;
        if (!AppTheme.isHighContrast(plugin) && !AppTheme.isOledBlack(plugin)
                && !"plain".equals(plugin.background.optString("kind"))) {
            frame.setBackground(new PluginBackdrop(plugin, canvas, game));
        }
        JSONObject page = game ? plugin.game : plugin.home;
        if (GlassForm.of(plugin) != GlassForm.TELEVISION || !"hidden".equals(page.optString("bar"))) return;
        android.view.accessibility.AccessibilityManager access =
                plugin.getSystemService(android.view.accessibility.AccessibilityManager.class);
        if (access != null && access.isTouchExplorationEnabled()) return;
        // Alpha keeps every destination in Android's directional focus graph.
        bar.setAlpha(bar.hasFocus() ? 1f : 0f);
        frame.getViewTreeObserver().addOnGlobalFocusChangeListener((from, next) -> bar.setAlpha(bar.hasFocus() ? 1f : 0f));
        bar.setOnHoverListener((v, e) -> { v.setAlpha(1f); return false; });
    }

    @Override protected void onBoundsChange(Rect bounds) {
        int w = Math.min(960, bounds.width());
        if (w == 0 || bounds.height() == 0) return;
        int h = Math.max(1, Math.min(1600, Math.round((float) w * bounds.height() / bounds.width())));
        still = Bitmap.createBitmap(w, h, Bitmap.Config.ARGB_8888);
        Canvas out = new Canvas(still);
        brush.setShader(floor ? new LinearGradient(0, .56f * h, 0, h, canvas, to, Shader.TileMode.CLAMP)
                : new RadialGradient(.82f * w, .1f * h, Math.max(w, h) * .78f, to, canvas, Shader.TileMode.CLAMP));
        out.drawPaint(brush);
        brush.setShader(null);
        if (!floor) return;
        brush.setColor(ink);
        brush.setStrokeWidth(Math.max(1f, w / 540f));
        for (int i = -16; i <= 16; i++) out.drawLine(w * (.5f + i / 32f), h * .7f, w * (.5f + i / 10f), h, brush);
        for (int i = 0; i < 10; i++) {
            float y = h * (.7f + .003f * i * i);
            out.drawLine(0, y, w, y, brush);
        }
        brush.setAlpha(255);
    }

    @Override public void draw(Canvas out) {
        if (still != null) out.drawBitmap(still, null, getBounds(), brush);
    }
    @Override public void setAlpha(int alpha) { brush.setAlpha(alpha); }
    @Override public void setColorFilter(ColorFilter filter) { brush.setColorFilter(filter); }
    @Override public int getOpacity() { return PixelFormat.OPAQUE; }
}

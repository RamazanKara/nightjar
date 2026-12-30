/** The gallery decodes bundled pictures only after their first visible draw. */
package com.limelight.ui;

import android.content.Context;
import android.graphics.Bitmap;
import android.graphics.BitmapFactory;
import android.graphics.Canvas;
import android.graphics.drawable.GradientDrawable;
import android.view.ViewOutlineProvider;

import java.io.IOException;
import java.io.InputStream;
import java.util.concurrent.ExecutorService;

final class PluginPreview extends androidx.appcompat.widget.AppCompatImageView {
    private final ExecutorService worker;
    private final String base, page;
    private final boolean day;
    private final float ratio;
    private boolean asked;

    PluginPreview(Context c, ExecutorService worker, String id, String page, boolean card, int accent) {
        super(c);
        this.worker = worker;
        this.page = page;
        String form = PluginSession.form(c);
        base = "plugins/" + (id.isEmpty() ? "own" : id) + "/shots/" + form + "-";
        day = AppTheme.look(c) == AppTheme.Look.DAY;
        ratio = "phone".equals(form) ? (card ? 1.5f : 1.78f) : 9f / 16;
        setScaleType(ScaleType.MATRIX);
        GradientDrawable placeholder = new GradientDrawable(GradientDrawable.Orientation.TL_BR,
                new int[]{0xff000000 | accent, 0xff111116});
        placeholder.setCornerRadius(12 * getResources().getDisplayMetrics().density);
        setBackground(placeholder);
        setOutlineProvider(ViewOutlineProvider.BACKGROUND);
        setClipToOutline(true);
    }

    @Override protected void onMeasure(int width, int height) {
        int w = MeasureSpec.getSize(width);
        setMeasuredDimension(w, Math.round(w * ratio));
    }

    private void fromTop() {
        if (getDrawable() == null || getWidth() == 0) return;
        float w = getDrawable().getIntrinsicWidth(), h = getDrawable().getIntrinsicHeight();
        float scale = Math.max(getWidth() / w, getHeight() / h);
        android.graphics.Matrix matrix = new android.graphics.Matrix();
        matrix.setScale(scale, scale);
        matrix.postTranslate((getWidth() - w * scale) / 2f, 0);
        setImageMatrix(matrix);
    }

    @Override protected void onSizeChanged(int w, int h, int oldw, int oldh) {
        super.onSizeChanged(w, h, oldw, oldh);
        fromTop();
    }

    @Override protected void onDraw(Canvas canvas) {
        super.onDraw(canvas);
        if (asked || worker.isShutdown()) return;
        asked = true;
        worker.execute(() -> {
            Bitmap light = day ? read("day") : null;
            Bitmap image = light != null ? light : read("night");
            if (image != null) post(() -> { setImageBitmap(image); fromTop(); });
        });
    }

    private Bitmap read(String mode) {
        try (InputStream input = getResources().getAssets().open(base + mode + "-" + page + ".webp")) {
            return BitmapFactory.decodeStream(input);
        } catch (IOException absent) {
            return null;
        }
    }
}

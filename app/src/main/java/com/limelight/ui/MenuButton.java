package com.limelight.ui;

import android.annotation.SuppressLint;
import android.content.Context;
import android.graphics.Canvas;
import android.graphics.Paint;
import android.graphics.drawable.Drawable;
import android.view.HapticFeedbackConstants;
import android.view.View;

import com.limelight.R;

/**
 * The stream's floating menu button: Nightjar's bird on a round glass button that opens the stream menu with one
 * tap and moves when dragged, as the microphone button does. Off unless its setting is on. Where it sits is kept as a
 * fraction of the stream, in its own preferences file, so it survives rotations and new sessions.
 */
@SuppressLint("ViewConstructor") // Created by Game for the stream.
public final class MenuButton extends FloatingStreamButton {
    /** What the button asks of the stream. */
    public interface Host {
        void open();

        /** The bottom of a row of controls along the top middle, in the frame's pixels, to sit below; NaN for none. */
        float topRowBottom();
    }

    static final String PREFS = "menu_button";
    /** How wide the bird stands in the button, as a part of it; the desktop's button has the same. */
    private static final float MARK = .62f;

    private final Host host;
    private final Paint fill = new Paint(Paint.ANTI_ALIAS_FLAG), rim = new Paint(Paint.ANTI_ALIAS_FLAG);
    private final Drawable bird;

    public MenuButton(Context context, Host host) {
        super(context, PREFS);
        this.host = host;
        bird = context.getDrawable(R.drawable.ic_home_nightjar);
        rim.setStyle(Paint.Style.STROKE);
        rim.setColor(0x59FFFFFF);
        setContentDescription(context.getString(R.string.stream_menu_settings));
        setVisibility(GONE);
    }

    /**
     * A touch device's button: a television opens the menu from its remote or controller, and Settings hides the
     * button's switch where there is no touch screen.
     */
    public static boolean offered(Context context) {
        return (context.getResources().getConfiguration().uiMode & android.content.res.Configuration.UI_MODE_TYPE_MASK)
                != android.content.res.Configuration.UI_MODE_TYPE_TELEVISION &&
                context.getPackageManager().hasSystemFeature(android.content.pm.PackageManager.FEATURE_TOUCHSCREEN);
    }

    /** Shows or hides the button: its setting, and the overlays not hidden (picture in picture). */
    public void setShown(boolean shown) {
        setButtonVisible(shown);
    }

    @Override
    float[] center(float fx, float fy, int width, int height, float size, float margin) {
        return Placement.center(fx, fy, width, height, size, margin, host.topRowBottom());
    }

    @Override
    void onDragEnd(View parent) {
        // Over a SurfaceView on Retroid Pocket the moved button stayed undrawn until the next layout.
        parent.invalidate();
        requestLayout();
    }

    @Override
    protected void onDraw(Canvas canvas) {
        float size = Math.min(getWidth(), getHeight()), r = size / 2;
        float stroke = 1.5f * density;
        fill.setColor(isPressed() ? 0xB3000000 : 0x7A000000);
        canvas.drawCircle(r, r, r - stroke / 2, fill);
        rim.setStrokeWidth(stroke);
        canvas.drawCircle(r, r, r - stroke / 2, rim);
        int from = Math.round(r - r * MARK), to = Math.round(r + r * MARK);
        bird.setBounds(from, from, to, to);
        bird.draw(canvas);
    }

    @Override
    protected void drawableStateChanged() {
        super.drawableStateChanged();
        invalidate();
    }

    @Override
    public boolean performClick() {
        super.performClick();
        performHapticFeedback(HapticFeedbackConstants.VIRTUAL_KEY);
        host.open();
        return true;
    }

    /** Where the button sits, as plain math so it is tested without a device. */
    public static final class Placement {
        private Placement() { }

        /**
         * The button's center in pixels. A stored fraction pair wins, kept so the whole button stays on the
         * surface; otherwise beside the microphone button's default place, at the top middle.
         */
        public static float[] center(float fx, float fy, float width, float height, float size, float margin, float rowBottom) {
            if (Float.isNaN(fx) || Float.isNaN(fy)) {
                fx = (width / 2 + size + margin) / Math.max(1, width);
                fy = ((Float.isNaN(rowBottom) ? 0 : rowBottom) + margin + size / 2) / Math.max(1, height);
            }
            return MicButton.Placement.center(fx, fy, width, height, size, margin, rowBottom);
        }
    }
}

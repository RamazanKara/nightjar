/** A black, static rear surface. No render loop or video surface on the second screen. */
package com.limelight.binding.input.pad;

import android.content.Context;
import android.graphics.Canvas;
import android.graphics.Color;
import android.graphics.Paint;
import android.view.Display;
import android.view.MotionEvent;
import android.view.View;

import com.limelight.binding.input.pad.PadCustomButton.GamepadInput;
import com.limelight.preferences.PreferenceConfiguration;
import com.limelight.ui.Haptics;

import java.util.function.BooleanSupplier;

final class CoverView extends View {
    private final CoverPad pad;
    private final Display front;
    private final CoverControls.Sink input;
    private final PreferenceConfiguration prefs;
    private final BooleanSupplier active;
    private final Paint ink = new Paint(Paint.ANTI_ALIAS_FLAG);
    private int rotation = -1;

    CoverView(Context context, Display front, CoverPad pad, CoverControls.Sink input,
              PreferenceConfiguration prefs, BooleanSupplier active) {
        super(context);
        this.front = front;
        this.pad = pad;
        this.input = input;
        this.prefs = prefs;
        this.active = active;
        setBackgroundColor(Color.BLACK);
        ink.setTextAlign(Paint.Align.CENTER);
        ink.setColor(Color.WHITE);
        ink.setTextSize(20 * getResources().getDisplayMetrics().scaledDensity);
    }

    private int rotation() {
        return (front.getRotation() + getDisplay().getRotation()) & 3;
    }

    @Override protected void onDraw(Canvas canvas) {
        int r = rotation();
        for (int i = 0; i < pad.zones.length; i++) {
            PadCustomButton b = pad.zones[i];
            ink.setAlpha(prefs.oscOpacity * b.opacity / 160);
            float x = CoverPad.centerX(i), y = CoverPad.centerY(i);
            canvas.drawText(b.gamepadInput.shortLabel, CoverPad.x(x, y, r) * getWidth(),
                    CoverPad.y(x, y, r) * getHeight(), ink);
        }
    }

    @Override public boolean onTouchEvent(MotionEvent event) {
        int action = event.getActionMasked();
        if (action == MotionEvent.ACTION_CANCEL || !active.getAsBoolean() || !front.isValid() || !isShown()) {
            release();
            return true;
        }
        int r = rotation();
        if (rotation != r || action == MotionEvent.ACTION_DOWN) pad.clear();
        rotation = r;
        for (int i = 0; i < event.getPointerCount(); i++) {
            int id = event.getPointerId(i);
            float x = event.getX(i) / getWidth(), y = event.getY(i) / getHeight();
            float py = CoverPad.y(x, y, r);
            boolean palm = event.getTouchMajor(i) > 110 * getResources().getDisplayMetrics().density;
            if (action == MotionEvent.ACTION_MOVE) pad.move(id, py, palm);
            else if (i == event.getActionIndex()) {
                if (action == MotionEvent.ACTION_UP || action == MotionEvent.ACTION_POINTER_UP) pad.up(id);
                else if (action == MotionEvent.ACTION_DOWN || action == MotionEvent.ACTION_POINTER_DOWN) {
                    int zone = pad.down(id, CoverPad.x(x, y, r), py, palm);
                    if (zone >= 0 && prefs.vibrateOsc) Haptics.performStyle(this, pad.zones[zone].haptic);
                }
            }
        }
        input.reportCoverState(pad.buttons(), pad.trigger(GamepadInput.LT), pad.trigger(GamepadInput.RT));
        return true;
    }

    void release() {
        // Detach can arrive after a new presentation has already acquired a finger.
        if (pad.clear()) input.reportCoverState(0, 0, 0);
    }

    @Override protected void onDetachedFromWindow() {
        release();
        super.onDetachedFromWindow();
    }
}

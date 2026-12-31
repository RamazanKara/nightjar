/**
 * The live view of one part of the controller: what the player does next to what the game gets with the settings as they are.
 * The dead zones are set on it too, by dragging the value at their ring or line. The card of the Controller page shows it for the
 * chosen part, and the dead zones' own dialog shows it above the slider.
 */
package com.limelight.ui;

import android.annotation.SuppressLint;
import android.content.Context;
import android.content.SharedPreferences;
import android.graphics.Canvas;
import android.graphics.Color;
import android.graphics.DashPathEffect;
import android.graphics.Paint;
import android.graphics.RectF;
import android.hardware.Sensor;
import android.hardware.SensorEvent;
import android.hardware.SensorEventListener;
import android.hardware.SensorManager;
import android.os.Build;
import android.os.SystemClock;
import android.text.Layout;
import android.text.StaticLayout;
import android.text.TextPaint;
import android.text.TextUtils;
import android.view.InputDevice;
import android.view.KeyEvent;
import android.view.MotionEvent;
import android.view.View;
import android.view.ViewConfiguration;

import androidx.annotation.Nullable;

import com.limelight.R;
import com.limelight.binding.input.ControllerMotionBridge;
import com.limelight.binding.input.ControllerTestModel;
import com.limelight.binding.input.RumblePolicy;
import com.limelight.binding.input.RumbleTest;
import com.limelight.binding.input.StartRadialWheelState;
import com.limelight.nvstream.input.ControllerPacket;
import com.limelight.preferences.PreferenceConfiguration;

import java.util.Locale;

@SuppressLint("ViewConstructor") // Made in code only: by the card with its own input, and by a dead zone's dialog.
public final class ControllerPartView extends View {
    /** What a drag on the view does. */
    public interface Listener {
        /** A dead zone moved to a value; {@code done} once the finger left it. */
        void onTune(String key, int value, boolean done);

        /** The finger plays a stick or trigger ({@code KEYCODE_BUTTON_THUMBL}, {@code L2}, {@code R2}), or let go (0). */
        void onPlay(int control, float x, float y);
    }

    static final String VIBRATION = "list_rumble_feel";
    /** Controller mouse mode starts once Start was held this long (ControllerHandler.startLongPressTogglesMouse). */
    private static final int MOUSE_HOLD_MS = 750;
    /** How far a full deflection reaches in the dial, leaving room for the dot at the rim. */
    private static final float DIAL = 0.92f;
    /** The turn rate that brings the gyro's dot to the rim, in radians a second. */
    private static final float FULL_TURN_RATE = 4f;
    private static final float DIAGONAL = (float) Math.sqrt(.5);

    private final float dp, sp;
    private final Paint fill = new Paint(Paint.ANTI_ALIAS_FLAG), stroke = new Paint(Paint.ANTI_ALIAS_FLAG),
            dashed = new Paint(Paint.ANTI_ALIAS_FLAG);
    private final TextPaint text = new TextPaint(Paint.ANTI_ALIAS_FLAG);
    /** The gyro's note keeps its layout, and the layout its paint. */
    private final TextPaint noteText = new TextPaint(Paint.ANTI_ALIAS_FLAG);
    private final RectF box = new RectF();
    /** Where the two values a finger can drag stand: the inner and outer dead zone, or the triggers'. */
    private final RectF innerHandle = new RectF(), outerHandle = new RectF();
    private StudioInk ink;

    private final ControllerStudioInput input;
    private final boolean ownInput;
    private Listener listener;
    private ControllerPart part = ControllerPart.STICKS;
    private int inner = 7, outer, trigger = 2;
    private boolean swap, motion, tunable = true, vibrates = true;
    private RumblePolicy.Feel feel = RumblePolicy.Feel.STANDARD;
    private boolean vibrationOff, wheel, wheelOnGuide, mouse;
    private int guideHoldMs = 1000;
    private long testUntil;

    // One finger, the first one down: it drags a value, or plays a stick or trigger.
    private final int slop;
    private int pointer = MotionEvent.INVALID_POINTER_ID;
    private String tuning;
    /** Whether the finger went far enough to mean it: a tap on a value leaves it as it is. */
    private boolean dragging;
    private int tuneFrom, tuned, playing;
    private float downX, downY, playX, playY;

    // How long Start and Guide are held, for the shortcuts.
    private long startSince, guideSince;

    @Nullable private InputDevice device;
    /** Whether the page is in front: behind another one the controller's gyroscope is let go. */
    private boolean active = true;
    @Nullable private SensorManager sensors;
    @Nullable private InputDevice sensorsOf;
    private boolean gyroFound;
    private float pitchRate, yawRate, roll;
    private long gyroAt;
    private final SensorEventListener gyro = new SensorEventListener() {
        @Override public void onSensorChanged(SensorEvent event) {
            pitchRate = event.values[0];
            yawRate = event.values[1];
            if (gyroAt != 0) roll += event.values[2] * (event.timestamp - gyroAt) / 1e9f;
            // The line comes back to level by itself: a rate alone drifts.
            roll *= .985f;
            gyroAt = event.timestamp;
            postInvalidateOnAnimation();
        }

        @Override public void onAccuracyChanged(Sensor sensor, int accuracy) { }
    };

    ControllerPartView(Context context, @Nullable ControllerStudioInput shared) {
        super(context);
        ownInput = shared == null;
        input = ownInput ? new ControllerStudioInput(context) : shared;
        dp = getResources().getDisplayMetrics().density;
        sp = getResources().getDisplayMetrics().scaledDensity;
        slop = ViewConfiguration.get(context).getScaledTouchSlop();
        stroke.setStyle(Paint.Style.STROKE);
        stroke.setStrokeCap(Paint.Cap.ROUND);
        dashed.setStyle(Paint.Style.STROKE);
        dashed.setPathEffect(new DashPathEffect(new float[] {4 * dp, 3 * dp}, 0));
        text.setTypeface(AppTheme.strongFace(context));
        noteText.setTypeface(text.getTypeface());
        noteText.setTextSize(13 * sp);
        ink = new StudioInk(this);
        // Its rows say and set the same values; the picture would only repeat them.
        setImportantForAccessibility(IMPORTANT_FOR_ACCESSIBILITY_NO);
    }

    /** The one value a dialog is about; null where all of the part's can be dragged. */
    private String only;

    /** The view for a dead zone's own dialog, or null for a setting that has none. */
    @Nullable public static ControllerPartView forDialog(Context context, String key, SharedPreferences prefs, Listener listener) {
        ControllerPart part = ControllerPart.of(key);
        if (prefs == null || part != ControllerPart.STICKS && part != ControllerPart.TRIGGERS) return null;
        ControllerPartView view = new ControllerPartView(context, null);
        view.only = key;
        view.read(prefs);
        view.show(part);
        view.setListener(listener);
        return view;
    }

    void setListener(Listener listener) {
        this.listener = listener;
    }

    void show(ControllerPart part) {
        if (this.part != part) cancelTouch();
        this.part = part;
        followGyro();
        invalidate();
    }

    ControllerPart part() {
        return part;
    }

    /** Whether the dead zones can be dragged: not while their rows do nothing. */
    void setTunable(boolean tunable) {
        if (!tunable && tuning != null) cancelTouch();
        this.tunable = tunable;
        invalidate();
    }

    /** The page came to the front, or left it. */
    void setActive(boolean active) {
        this.active = active;
        if (!active) cancelTouch();
        followGyro();
    }

    void setDevice(@Nullable InputDevice device) {
        if (this.device == device) return;
        this.device = device;
        followGyro();
    }

    /** Whether the game's vibration reaches the controller at all, whatever its strength. */
    void setVibrates(boolean vibrates) {
        this.vibrates = vibrates;
        invalidate();
    }

    /** Vibration runs until then: the bars light up. */
    void setTestUntil(long uptimeMs) {
        testUntil = uptimeMs;
        invalidate();
    }

    void read(SharedPreferences prefs) {
        ink = new StudioInk(this);
        inner = ControllerStudioCardView.percentage(prefs, ControllerStudioCardView.PREF_STICK_DZ, 7, LOWEST, 20);
        outer = ControllerStudioCardView.percentage(prefs, ControllerStudioCardView.PREF_STICK_OUTER_DZ, 0, 0, 50);
        trigger = ControllerStudioCardView.percentage(prefs, ControllerStudioCardView.PREF_TRIGGER_DZ, 2, 0, 30);
        swap = prefs.getBoolean(ControllerStudioCardView.PREF_SWAP_FACE, false);
        motion = Build.VERSION.SDK_INT >= Build.VERSION_CODES.S
                && prefs.getBoolean(ControllerStudioCardView.PREF_MOTION, Build.VERSION.SDK_INT != Build.VERSION_CODES.S);
        String strength = prefs.getString(VIBRATION, "standard");
        vibrationOff = "off".equals(strength);
        feel = RumblePolicy.Feel.fromKey(strength);
        wheel = prefs.getBoolean("gamepad_radial_wheel", false);
        wheelOnGuide = "guide".equals(prefs.getString("list_gamepad_radial_wheel_button", "start"));
        mouse = prefs.getBoolean("checkbox_mouse_emulation", true);
        try {
            guideHoldMs = Integer.parseInt(prefs.getString("list_guide_menu_hold", "1000"));
        } catch (NumberFormatException unknown) {
            guideHoldMs = 1000;
        }
        followGyro();
        invalidate();
    }

    /** Shows a dead zone's value before it is stored. */
    public void preview(String key, int value) {
        if (ControllerStudioCardView.PREF_STICK_DZ.equals(key)) inner = value;
        else if (ControllerStudioCardView.PREF_STICK_OUTER_DZ.equals(key)) outer = value;
        else if (ControllerStudioCardView.PREF_TRIGGER_DZ.equals(key)) trigger = value;
        else return;
        play();
        invalidate();
    }

    boolean vibrationOff() {
        return vibrationOff;
    }

    RumblePolicy.Feel feel() {
        return feel;
    }

    /** What a part is set to, in a word or two. */
    String value(ControllerPart part) {
        switch (part) {
            case STICKS: return outer > 0 ? percent(inner) + " · " + percent(outer) : percent(inner);
            case TRIGGERS: return percent(trigger);
            case BUTTONS: return swap ? "B A Y X" : "A B X Y";
            case VIBRATION: return getResources().getStringArray(R.array.rumble_feel_names)[
                    vibrationOff ? 0 : feel == RumblePolicy.Feel.SUBTLE ? 1 : feel == RumblePolicy.Feel.STANDARD ? 2 : 3];
            case MOTION: return getResources().getString(motion ? R.string.stream_enabled : R.string.stream_disabled);
            default: return getResources().getString(R.string.controller_button_guide) + " · "
                    + (guideHoldMs == 0 ? getResources().getString(R.string.stream_disabled) : seconds(guideHoldMs));
        }
    }

    private static final int LOWEST = PreferenceConfiguration.MIN_STICK_DEADZONE;
    private static final String[] PERCENT = new String[101 - LOWEST];
    static {
        for (int i = 0; i < PERCENT.length; i++) {
            int value = i + LOWEST;
            PERCENT[i] = value < 0 ? "−" + -value + "%" : value + "%";
        }
    }

    private static String percent(int value) {
        return PERCENT[clamp(value, LOWEST, 100) - LOWEST];
    }

    private static String seconds(int ms) {
        return ms % 1000 == 0 ? ms / 1000 + " s" : String.format(Locale.US, "%s s", ms / 1000f);
    }

    // ---- Touch

    private float dialRadius() {
        return Math.min(getWidth(), getHeight()) / 2f - 2 * dp;
    }

    /** Bars span the view, with room for a value standing at their end. */
    private float barLeft() {
        return 6 * dp;
    }

    private float barWidth() {
        return Math.max(1, getWidth() - 12 * dp);
    }

    @Override public boolean onTouchEvent(MotionEvent event) {
        if (part != ControllerPart.STICKS && part != ControllerPart.TRIGGERS) return false;
        int action = event.getActionMasked();
        if (action == MotionEvent.ACTION_DOWN) {
            cancelTouch();
            pointer = event.getPointerId(0);
            downX = event.getX();
            downY = event.getY();
            tuning = tunable ? handleAt(downX, downY) : null;
            if (tuning != null) tuneFrom = tuned = stored(tuning);
            else playAt(downX, downY);
            if (getParent() != null) getParent().requestDisallowInterceptTouchEvent(true);
        } else if (action == MotionEvent.ACTION_CANCEL) {
            cancelTouch();
        } else {
            // Another finger neither moves the value nor ends the drag, and does not take over once the first one is up.
            int index = event.findPointerIndex(pointer);
            if (index < 0) return true;
            float x = event.getX(index), y = event.getY(index);
            boolean up = action == MotionEvent.ACTION_UP || action == MotionEvent.ACTION_POINTER_UP && event.getActionIndex() == index;
            if (tuning != null) {
                drag(x, y, up);
            } else if (playing != 0 && action == MotionEvent.ACTION_MOVE) {
                playAt(x, y);
            }
            if (up) {
                boolean tapped = tuning != null && !dragging;
                endTouch();
                if (tapped) performClick();
            }
        }
        invalidate();
        return true;
    }

    /** A tap does nothing here; a screen reader hears of it as of any other. */
    @Override public boolean performClick() {
        return super.performClick();
    }

    /** Follows the finger from where it left the reach of a tap, so the value starts to move without a jump. */
    private void drag(float x, float y, boolean done) {
        if (!dragging) {
            float dx = x - downX, dy = y - downY, far = (float) Math.hypot(dx, dy);
            if (far <= slop) return;
            dragging = true;
            downX += dx * slop / far;
            downY += dy * slop / far;
        }
        tune(x, y, done);
    }

    private void cancelTouch() {
        if (tuning != null && dragging) {
            // As if it was never touched.
            preview(tuning, tuneFrom);
            if (listener != null) listener.onTune(tuning, tuneFrom, false);
        }
        endTouch();
    }

    private void endTouch() {
        pointer = MotionEvent.INVALID_POINTER_ID;
        tuning = null;
        dragging = false;
        endPlay();
    }

    private void endPlay() {
        if (playing == 0) return;
        playing = 0;
        playX = playY = 0;
        play();
        if (listener != null) listener.onPlay(0, 0, 0);
    }

    private int stored(String key) {
        return ControllerStudioCardView.PREF_STICK_DZ.equals(key) ? inner
                : ControllerStudioCardView.PREF_STICK_OUTER_DZ.equals(key) ? outer : trigger;
    }

    /** The value a finger landed on: a full touch target around each, the nearer one where they overlap. */
    @Nullable private String handleAt(float x, float y) {
        if (part == ControllerPart.TRIGGERS) {
            return Math.abs(x - innerHandle.centerX()) <= Math.max(24 * dp, innerHandle.width() / 2)
                    && Math.abs(y - innerHandle.centerY()) <= 24 * dp ? ControllerStudioCardView.PREF_TRIGGER_DZ : null;
        }
        double toInner = Math.hypot(x - innerHandle.centerX(), y - innerHandle.centerY());
        double toOuter = Math.hypot(x - outerHandle.centerX(), y - outerHandle.centerY());
        if (Math.min(toInner, toOuter) > 24 * dp) return null;
        String nearer = toInner <= toOuter ? ControllerStudioCardView.PREF_STICK_DZ : ControllerStudioCardView.PREF_STICK_OUTER_DZ;
        return only == null || only.equals(nearer) ? nearer : null;
    }

    /** Moves the value by as much as the finger moved, in the setting's own whole steps and range. */
    private void tune(float x, float y, boolean done) {
        int value;
        if (part == ControllerPart.TRIGGERS) {
            value = clamp(Math.round(tuneFrom + (x - downX) / barWidth() * 100), 0, 30);
        } else {
            // Outward along the diagonal the value stands on: up and right for the inner zone, down and left for the outer.
            float reach = dialRadius() * DIAL;
            float out = ((x - downX) - (y - downY)) * DIAGONAL / reach * 100;
            if (ControllerStudioCardView.PREF_STICK_DZ.equals(tuning)) {
                // Below zero the ring lifts the game's stick instead. A drag sizes the ring and keeps which of both it is.
                int size = clamp(Math.round(Math.abs(tuneFrom) + out), 0, tuneFrom < 0 ? -LOWEST : 20);
                value = tuneFrom < 0 ? -Math.max(1, size) : size;
            } else {
                value = clamp(Math.round(tuneFrom + out), 0, 50);
            }
        }
        if (value == tuned && !done) return;
        if (value != tuned) Haptics.perform(this, Haptics.Kind.STEP);
        tuned = value;
        preview(tuning, value);
        // Back where it started there is nothing to store.
        if (listener != null) listener.onTune(tuning, value, done && value != tuneFrom);
    }

    private void playAt(float x, float y) {
        if (part == ControllerPart.TRIGGERS) {
            if (playing == 0) playing = y < getHeight() / 2f ? KeyEvent.KEYCODE_BUTTON_L2 : KeyEvent.KEYCODE_BUTTON_R2;
            float travel = Math.max(0, Math.min(1, (x - barLeft()) / barWidth()));
            playX = travel >= .999f ? 1 : travel;
            playY = 0;
        } else {
            playing = KeyEvent.KEYCODE_BUTTON_THUMBL;
            float reach = dialRadius() * DIAL;
            playX = (x - getWidth() / 2f) / reach;
            playY = (y - getHeight() / 2f) / reach;
            float length = Math.max(1, (float) Math.hypot(playX, playY));
            playX /= length;
            playY /= length;
        }
        play();
        if (listener != null) listener.onPlay(playing, playX, playY);
    }

    /** In the dialog the finger is the only controller; on the card the card's own input takes it. */
    private void play() {
        if (ownInput) input.update(inner, outer, trigger, swap, playing, playX, playY);
    }

    private static int clamp(int value, int low, int high) {
        return Math.max(low, Math.min(high, value));
    }

    // ---- The controller's gyroscope

    private void followGyro() {
        boolean wanted = active && part == ControllerPart.MOTION && motion && device != null && isAttachedToWindow() && isShown()
                && getWindowVisibility() == VISIBLE && ControllerTestModel.canProbeSensors(Build.VERSION.SDK_INT, device.getVendorId());
        if (wanted && sensors != null && sensorsOf == device) return;
        leaveGyro();
        if (wanted && Build.VERSION.SDK_INT >= Build.VERSION_CODES.S) {
            SensorManager manager = device.getSensorManager();
            Sensor sensor = ControllerMotionBridge.findGyroscopeSensor(manager);
            gyroFound = sensor != null && manager.registerListener(gyro, sensor, SensorManager.SENSOR_DELAY_GAME);
            if (gyroFound) {
                sensors = manager;
                sensorsOf = device;
            }
        }
        invalidate();
    }

    private void leaveGyro() {
        if (sensors != null) sensors.unregisterListener(gyro);
        sensors = null;
        sensorsOf = null;
        gyroFound = false;
        pitchRate = yawRate = roll = 0;
        gyroAt = 0;
    }

    @Override protected void onAttachedToWindow() {
        super.onAttachedToWindow();
        followGyro();
    }

    @Override protected void onVisibilityChanged(View changed, int visibility) {
        super.onVisibilityChanged(changed, visibility);
        if (ink != null) followGyro();
    }

    @Override protected void onWindowVisibilityChanged(int visibility) {
        super.onWindowVisibilityChanged(visibility);
        followGyro();
    }

    @Override protected void onDetachedFromWindow() {
        super.onDetachedFromWindow();
        leaveGyro();
    }

    // ---- Drawing

    @Override protected void onDraw(Canvas canvas) {
        innerHandle.setEmpty();
        outerHandle.setEmpty();
        switch (part) {
            case STICKS: drawDial(canvas); break;
            case TRIGGERS: drawTriggers(canvas); break;
            case BUTTONS: drawButtons(canvas); break;
            case VIBRATION: drawVibration(canvas); break;
            case MOTION: drawMotion(canvas); break;
            default: drawShortcuts(canvas); break;
        }
    }

    private void line(int color, float width) {
        stroke.setColor(color);
        stroke.setStrokeWidth(width * dp);
    }

    private void drawWell(Canvas canvas, float cx, float cy, float r) {
        fill.setColor(ink.well());
        canvas.drawCircle(cx, cy, r, fill);
        line(ink.soft(0x52), 1.2f);
        canvas.drawCircle(cx, cy, r, stroke);
        line(ink.soft(0x20), 1);
        canvas.drawLine(cx - r, cy, cx + r, cy, stroke);
        canvas.drawLine(cx, cy - r, cx, cy + r, stroke);
    }

    private void drawDial(Canvas canvas) {
        float r = dialRadius(), cx = getWidth() / 2f, cy = getHeight() / 2f, reach = r * DIAL;
        drawWell(canvas, cx, cy, r);

        // From here to the rim the game already gets a full push.
        float outerR = reach * (1 - outer / 100f);
        if (outer > 0) {
            line(ink.glow(0x28), 0);
            stroke.setStrokeWidth(r - outerR);
            if (!ink.highContrast) canvas.drawCircle(cx, cy, (r + outerR) / 2, stroke);
        }
        dashed.setStrokeWidth(1.5f * dp);
        dashed.setColor(outer > 0 ? ink.accent : ink.soft(0x52));
        canvas.drawCircle(cx, cy, outerR, dashed);

        // Inside, the game gets nothing. Below zero it gets this much from the first touch on.
        float innerR = Math.max(3 * dp, reach * Math.abs(inner) / 100f);
        if (inner < 0) {
            dashed.setColor(ink.accent);
            canvas.drawCircle(cx, cy, innerR, dashed);
        } else {
            fill.setColor(ink.glow(0x44));
            canvas.drawCircle(cx, cy, innerR, fill);
            line(ink.accent, 1.75f);
            canvas.drawCircle(cx, cy, innerR, stroke);
        }

        boolean right = input.activeStick == 1;
        float rawX = right ? input.rawRx : input.rawLx, rawY = right ? input.rawRy : input.rawLy;
        float gameX = (right ? input.output.rx : input.output.lx) / 32767f;
        float gameY = -(right ? input.output.ry : input.output.ly) / 32767f;
        boolean moved = Math.hypot(rawX, rawY) > .02, plays = gameX != 0 || gameY != 0;
        if (moved) {
            line(ink.muted, 1.5f);
            canvas.drawCircle(cx + rawX * reach, cy + rawY * reach, 7 * dp, stroke);
        }
        if (plays) {
            line(ink.accent, 2);
            canvas.drawLine(cx, cy, cx + gameX * reach, cy + gameY * reach, stroke);
        }
        fill.setColor(plays ? ink.accent : ink.ink);
        canvas.drawCircle(cx + gameX * reach, cy + gameY * reach, (plays ? 5 : 3) * dp, fill);

        float innerAt = (innerR + 21 * dp) * DIAGONAL, outerAt = (outerR - 17 * dp) * DIAGONAL;
        drawHandle(canvas, innerHandle, cx + innerAt, cy - innerAt, inner, ControllerStudioCardView.PREF_STICK_DZ);
        drawHandle(canvas, outerHandle, cx - outerAt, cy + outerAt, outer, ControllerStudioCardView.PREF_STICK_OUTER_DZ);
    }

    /** A value that can be dragged: a pill, filled while a finger has it. */
    private void drawHandle(Canvas canvas, RectF at, float cx, float cy, int value, String key) {
        String label = percent(value);
        text.setTextSize(12 * sp);
        float half = text.measureText(label) / 2 + 7 * dp, high = (text.descent() - text.ascent()) / 2 + 2.5f * dp;
        at.set(cx - half, cy - high, cx + half, cy + high);
        boolean held = key.equals(tuning);
        fill.setColor(held ? ink.moon : ink.highContrast ? 0xFF000000 : StudioInk.faint(ink.card, 0xFF));
        canvas.drawRoundRect(at, high, high, fill);
        boolean movable = tunable && (only == null || only.equals(key));
        if (movable) {
            line(ink.accent, 1.5f);
            canvas.drawRoundRect(at, high, high, stroke);
        }
        text.setTextAlign(Paint.Align.CENTER);
        text.setColor(held ? ink.onMoon : movable ? ink.ink : ink.muted);
        canvas.drawText(label, cx, cy - (text.ascent() + text.descent()) / 2, text);
    }

    /** A line of text cut to a width, kept until its words, width or size change. */
    private static final class Label {
        private String words, fitted;
        private float width, size, measured;

        private void fit(String words, float width, TextPaint paint) {
            if (words.equals(this.words) && width == this.width && paint.getTextSize() == size) return;
            this.words = words;
            this.width = width;
            size = paint.getTextSize();
            fitted = TextUtils.ellipsize(words, paint, width, TextUtils.TruncateAt.END).toString();
            measured = paint.measureText(fitted);
        }
    }

    /** What a player does and what the game gets of it, "55% → 48%", kept until either changes. */
    private static final class Share {
        private int from = -1, to = -1;
        private String words;

        private String of(float from, float to) {
            int a = Math.round(from * 100), b = Math.round(to * 100);
            if (a != this.from || b != this.to) {
                this.from = a;
                this.to = b;
                words = a + "% → " + b + "%";
            }
            return words;
        }
    }

    /** One for each line of text a part shows at once; the face buttons need the most. */
    private final Label[] labels = new Label[10];
    private final Share[] shares = {new Share(), new Share()};
    {
        for (int i = 0; i < labels.length; i++) labels[i] = new Label();
    }

    /** One line of text in a width, cut with an ellipsis; returns how wide it got. */
    private float label(Canvas canvas, int slot, String words, float x, float baseline, float width, Paint.Align align, int color, float size) {
        text.setTextSize(size * sp);
        text.setTextAlign(align);
        text.setColor(color);
        Label label = labels[slot];
        label.fit(words, Math.max(0, width), text);
        canvas.drawText(label.fitted, x, baseline, text);
        return label.measured;
    }

    private float ascent(float size) {
        text.setTextSize(size * sp);
        return -text.ascent();
    }

    private void bar(Canvas canvas, float left, float top, float width, float height, float share, int color) {
        if (share <= 0 || Color.alpha(color) == 0) return;
        box.set(left, top, left + Math.max(height, width * Math.min(1, share)), top + height);
        fill.setColor(color);
        canvas.drawRoundRect(box, height / 2, height / 2, fill);
    }

    private void track(Canvas canvas, float left, float top, float width, float height) {
        box.set(left, top, left + width, top + height);
        fill.setColor(ink.well());
        canvas.drawRoundRect(box, height / 2, height / 2, fill);
        line(ink.soft(0x40), 1);
        canvas.drawRoundRect(box, height / 2, height / 2, stroke);
    }

    private void drawTriggers(Canvas canvas) {
        float left = barLeft(), width = barWidth(), high = 14 * dp, words = ascent(13) + 6 * dp;
        float mid = getHeight() / 2f, gap = 21 * dp;
        float first = mid - gap - high, second = mid + gap;
        float line = left + width * trigger / 100f;
        for (int i = 0; i < 2; i++) {
            float top = i == 0 ? first : second, raw = i == 0 ? input.rawLt : input.rawRt;
            float game = ((i == 0 ? input.output.lt : input.output.rt) & 255) / 255f;
            // The words stand above the first bar and below the second, so the value has the middle to itself.
            float base = i == 0 ? first - 7 * dp : second + high + words;
            label(canvas, 2 * i, i == 0 ? "LT" : "RT", left, base, width / 3, Paint.Align.LEFT, game > 0 ? ink.accent : ink.ink, 13);
            label(canvas, 2 * i + 1, shares[i].of(raw, game), left + width, base, width * .6f,
                    Paint.Align.RIGHT, game > 0 ? ink.accent : ink.muted, 13);
            track(canvas, left, top, width, high);
            // What the finger does shows through where the game gets nothing of it.
            if (raw > .01f && game == 0) bar(canvas, left, top, width, high, raw, ink.soft(0x60));
            bar(canvas, left, top, width, high, game, ink.accent);
        }
        line(ink.accent, 2);
        canvas.drawLine(line, first - 3 * dp, line, second + high + 3 * dp, stroke);
        text.setTextSize(12 * sp);
        float half = text.measureText(percent(trigger)) / 2 + 7 * dp;
        drawHandle(canvas, innerHandle, Math.max(half + 2 * dp, Math.min(getWidth() - half - 2 * dp, line)), mid, trigger,
                ControllerStudioCardView.PREF_TRIGGER_DZ);
    }

    private static final int[] FACES = {ControllerPacket.A_FLAG, ControllerPacket.B_FLAG, ControllerPacket.X_FLAG, ControllerPacket.Y_FLAG};

    /** What each face button is in the game, with the player's own mapping of this controller. */
    private void drawButtons(Canvas canvas) {
        float r = Math.min(19 * dp, getHeight() / 5.6f), column = getWidth() / 4f;
        float words = ascent(12);
        float block = 4 * r + 34 * dp + 2 * words;
        boolean titles = block <= getHeight();
        float top = (getHeight() - (titles ? block : 4 * r + 22 * dp)) / 2;
        float from = top + (titles ? words + 6 * dp : 0) + r;
        float to = from + 2 * r + 22 * dp;
        if (titles) {
            label(canvas, 8, getResources().getString(R.string.settings_section_controller), getWidth() / 2f, top + words * .9f,
                    getWidth(), Paint.Align.CENTER, ink.muted, 12);
            label(canvas, 9, getResources().getString(R.string.audio_haptics_scene_game), getWidth() / 2f, to + r + 6 * dp + words,
                    getWidth(), Paint.Align.CENTER, ink.muted, 12);
        }
        for (int i = 0; i < 4; i++) {
            float x = column * (i + .5f);
            int game = input.mapped(FACES[i], swap);
            boolean down = game != 0 && (input.output.buttons & game) == game;
            line(down ? ink.accent : ink.soft(0x40), down ? 2.5f : 1.5f);
            canvas.drawLine(x, from + r + 4 * dp, x, to - r - 4 * dp, stroke);
            canvas.drawLine(x - 4 * dp, to - r - 8 * dp, x, to - r - 4 * dp, stroke);
            canvas.drawLine(x + 4 * dp, to - r - 8 * dp, x, to - r - 4 * dp, stroke);
            key(canvas, 2 * i, x, from, r, buttonName(FACES[i]), false, false);
            key(canvas, 2 * i + 1, x, to, r, game == 0 ? "–" : buttonName(game), down, game != FACES[i]);
        }
    }

    /** One button's name; a mapping can also lead to several, of which the first stands for them. */
    private String buttonName(int flags) {
        return ControllerStudioCardView.buttonName(getContext(), Integer.lowestOneBit(flags));
    }

    private void key(Canvas canvas, int slot, float x, float y, float r, String name, boolean down, boolean changed) {
        fill.setColor(down ? ink.moon : ink.well());
        canvas.drawCircle(x, y, r, fill);
        line(down || changed ? ink.accent : ink.soft(0x52), changed ? 2 : 1.2f);
        canvas.drawCircle(x, y, r, stroke);
        label(canvas, slot, name, x, y + ascent(15) * .37f, 2 * r - 4 * dp, Paint.Align.CENTER, down ? ink.onMoon : ink.ink, 15);
    }

    private static final int[] MOTOR_LEVELS = {(RumbleTest.STRONG_MOTOR & 0xFFFF) >> 8, (RumbleTest.WEAK_MOTOR & 0xFFFF) >> 8};
    private static final int[] MOTOR_NAMES = {R.string.controller_test_rumble_strong, R.string.controller_test_rumble_weak};

    /** The two levels of the test: outlined what the game sends, filled what the chosen strength makes of it. */
    private void drawVibration(Canvas canvas) {
        long now = SystemClock.uptimeMillis();
        boolean runs = now < testUntil;
        float left = barLeft(), width = barWidth(), high = 12 * dp, words = ascent(12) + 5 * dp;
        if (getHeight() < 2 * (words + high) + 4 * dp) {
            // A TV's card is low: each name stands beside its bar.
            words = 0;
            left += width * .5f;
            width *= .5f;
        }
        float gap = Math.min(16 * dp, Math.max(4 * dp, (getHeight() - 2 * (words + high)) / 3));
        float top = Math.max(0, (getHeight() - 2 * (words + high) - gap) / 2);
        for (int i = 0; i < 2; i++) {
            float felt = vibrationOff || !vibrates ? 0 : RumblePolicy.shapeAmplitude(MOTOR_LEVELS[i], feel) / 255f, game = MOTOR_LEVELS[i] / 255f;
            float barTop = top + words;
            boolean beside = words == 0;
            label(canvas, 2 * i, getResources().getString(MOTOR_NAMES[i]), beside ? barLeft() : left, beside ? barTop + high * .85f : barTop - 6 * dp,
                    beside ? width - 8 * dp : width * .62f, Paint.Align.LEFT, runs && beside ? ink.accent : ink.ink, 12);
            if (!beside) label(canvas, 2 * i + 1, shares[i].of(game, felt), left + width, barTop - 6 * dp, width * .5f,
                    Paint.Align.RIGHT, runs ? ink.accent : ink.muted, 12);
            track(canvas, left, barTop, width, high);
            bar(canvas, left, barTop, width, high, felt, runs || ink.highContrast ? ink.accent : StudioInk.faint(ink.accent, 0xA0));
            box.set(left, barTop, left + width * game, barTop + high);
            line(ink.ink, 1.5f);
            canvas.drawRoundRect(box, high / 2, high / 2, stroke);
            top += words + high + gap;
        }
        if (runs) postInvalidateDelayed(Math.max(16, testUntil - now));
    }

    private void drawMotion(Canvas canvas) {
        String note = !motion ? getResources().getString(R.string.stream_disabled)
                : !gyroFound ? getResources().getString(R.string.controller_test_not_available) : null;
        float r = dialRadius();
        // The disc moves aside for what is to say about it.
        float cx = note == null ? getWidth() / 2f : isRtl() ? getWidth() - r - 2 * dp : r + 2 * dp, cy = getHeight() / 2f;
        drawWell(canvas, cx, cy, r);
        if (note != null) {
            noteText.setColor(ink.muted);
            StaticLayout words = note(note, Math.max(1, (int) (getWidth() - 2 * r - 18 * dp)));
            canvas.save();
            canvas.translate(isRtl() ? 0 : 2 * r + 18 * dp, cy - words.getHeight() / 2f);
            words.draw(canvas);
            canvas.restore();
        }
        canvas.save();
        canvas.rotate((float) -Math.toDegrees(roll), cx, cy);
        line(note == null ? ink.accent : ink.soft(0x52), 2);
        canvas.drawLine(cx - r * .55f, cy, cx - r * .2f, cy, stroke);
        canvas.drawLine(cx + r * .2f, cy, cx + r * .55f, cy, stroke);
        canvas.restore();
        // Turning left is a positive rate about the axis that points up, tilting up one about the axis to the right.
        float x = -yawRate / FULL_TURN_RATE, y = -pitchRate / FULL_TURN_RATE, length = Math.max(1, (float) Math.hypot(x, y));
        fill.setColor(note == null ? ink.accent : ink.soft(0x52));
        canvas.drawCircle(cx + x / length * r * DIAL, cy + y / length * r * DIAL, 6 * dp, fill);
    }

    private String noteWords;
    private StaticLayout noteLayout;

    private StaticLayout note(String words, int width) {
        if (noteLayout == null || noteLayout.getWidth() != width || !words.equals(noteWords)) {
            noteWords = words;
            noteLayout = StaticLayout.Builder.obtain(words, 0, words.length(), noteText, width)
                    .setAlignment(Layout.Alignment.ALIGN_NORMAL).setMaxLines(5).setEllipsize(TextUtils.TruncateAt.END).build();
        }
        return noteLayout;
    }

    private boolean isRtl() {
        return getLayoutDirection() == LAYOUT_DIRECTION_RTL;
    }

    /** Start and Guide: what a press sends, what holding does and after how long, filling while the button is held. */
    private void drawShortcuts(Canvas canvas) {
        boolean startWheel = wheel && !wheelOnGuide, guideWheel = wheel && wheelOnGuide;
        int startMs = startWheel ? (int) StartRadialWheelState.HOLD_DELAY_MS : mouse ? MOUSE_HOLD_MS : 0;
        int guideMs = guideWheel ? (int) StartRadialWheelState.HOLD_DELAY_MS : guideHoldMs;
        long now = SystemClock.uptimeMillis();
        startSince = since(startSince, ControllerPacket.PLAY_FLAG, now);
        guideSince = since(guideSince, ControllerPacket.SPECIAL_BUTTON_FLAG, now);
        float high = getHeight() / 2f;
        boolean runs = lane(canvas, 0, 0, high, R.string.controller_button_start, startMs,
                startWheel ? R.string.controller_radial_wheel : R.string.title_checkbox_absolute_mouse_mode, startSince, now);
        runs |= lane(canvas, 1, high, high, R.string.controller_button_guide, guideMs,
                guideWheel ? R.string.controller_radial_wheel : R.string.stream_menu_settings, guideSince, now);
        if (runs) postInvalidateOnAnimation();
    }

    private long since(long since, int flag, long now) {
        return (input.output.buttons & flag) == 0 ? 0 : since == 0 ? now : since;
    }

    /** What holding Start and Guide does, kept until the setting changes. */
    private final String[] does = new String[2];
    private final int[] doesFor = new int[2], doesWhat = new int[2];

    /** Returns whether the button is held and its hold still fills. */
    private boolean lane(Canvas canvas, int which, float top, float height, int button, int holdMs, int action, long since, long now) {
        float left = barLeft(), width = barWidth(), high = 12 * dp, words = ascent(13) + 6 * dp;
        float barTop = top + (height + words - high) / 2;
        boolean held = since != 0, there = held && holdMs > 0 && now - since >= holdMs;
        float name = label(canvas, 2 * which, getResources().getString(button), left, barTop - 7 * dp, width * .4f, Paint.Align.LEFT,
                held ? ink.accent : ink.ink, 13);
        if (does[which] == null || doesFor[which] != holdMs || doesWhat[which] != action) {
            doesFor[which] = holdMs;
            doesWhat[which] = action;
            does[which] = holdMs == 0 ? getResources().getString(R.string.stream_disabled)
                    : getResources().getString(action) + " · " + seconds(holdMs);
        }
        label(canvas, 2 * which + 1, does[which], left + width, barTop - 7 * dp, width - name - 12 * dp, Paint.Align.RIGHT, there ? ink.accent : ink.muted, 13);
        track(canvas, left, barTop, width, high);
        // The track is two seconds long, so a longer hold is a longer way.
        float end = Math.min(1, holdMs / 2000f);
        if (held) bar(canvas, left, barTop, width, high, holdMs == 0 ? 1 : Math.min(end, (now - since) / 2000f), ink.accent);
        if (holdMs > 0) {
            float x = left + width * end;
            line(ink.accent, 2.5f);
            canvas.drawLine(x, barTop - 3 * dp, x, barTop + high + 3 * dp, stroke);
        }
        return held && !there && holdMs > 0;
    }
}

package com.limelight.binding.input.pad;

import android.app.Application;
import android.os.Looper;
import android.os.SystemClock;
import android.view.MotionEvent;

import com.limelight.binding.input.touch.PointerAcceleration;

import org.junit.Test;
import org.junit.runner.RunWith;
import org.robolectric.RobolectricTestRunner;
import org.robolectric.Shadows;
import org.robolectric.annotation.Config;

import java.util.ArrayList;
import java.util.List;
import java.util.concurrent.TimeUnit;

import static org.junit.Assert.*;

/**
 * What a finger on a Look zone does in the game (Nightjar #497), from touch events to the reports sent to the PC.
 * The clock runs a millisecond at a time, so the stick is read the way a game reads it: by where it stands while a
 * frame is made. A turn is counted in milliseconds of a fully pushed stick.
 */
@RunWith(RobolectricTestRunner.class)
@Config(sdk = 33, application = Application.class, qualifiers = "w800dp-h360dp-land-xhdpi")
public class PadLookResponseTest extends ModernControllerHarness {
    private static final float DENSITY = 2;
    private static final float FULL = 0x7FFE;

    /** Where a finger is, in dp from where it landed, so many milliseconds later. */
    private interface Path {
        float at(float ms);
    }

    private ModernController controller;
    private PadTouchZoneView view;
    /** The right stick at every millisecond since the last {@link #touch}. */
    private final List<float[]> stick = new ArrayList<>();
    private long downAt;
    private float x, y;

    private void look(PadTouchZone.Kind kind, int sensitivity, String curve) {
        if (controller != null) controller.destroy();
        ModernController first = controller(GAME);
        PadLayout draft = first.layout().copy();
        draft.clearTouchZones();
        PadTouchZone zone = new PadTouchZone("look", kind, 0f, 0f, 1f, 1f);
        zone.setSensitivityPercent(sensitivity);
        zone.setAccelerationCurve(curve);
        draft.addTouchZone(zone);
        first.save(draft, false);
        first.destroy();
        controller = controller(GAME);
        controller.setPointerSink(pointerSink);
        view = controller.customOverlay().zoneViews().get(0);
        reports.clear();
        pointerMoves.clear();
    }

    private void send(int action, float[]... samples) {
        long now = SystemClock.uptimeMillis();
        MotionEvent event = MotionEvent.obtain(downAt, samples.length > 1 ? (long) samples[0][2] : now, action,
                samples[0][0], samples[0][1], 0);
        for (int i = 1; i < samples.length; i++) {
            event.addBatch((long) samples[i][2], samples[i][0], samples[i][1], 1f, 1f, 0);
        }
        view.dispatchTouchEvent(event);
        event.recycle();
    }

    private void touch(float x, float y) {
        this.x = x;
        this.y = y;
        downAt = SystemClock.uptimeMillis();
        stick.clear();
        send(MotionEvent.ACTION_DOWN, new float[] {x, y, downAt});
    }

    private void lift() {
        send(MotionEvent.ACTION_UP, new float[] {x, y, SystemClock.uptimeMillis()});
    }

    private void pass(int ms) {
        for (int i = 0; i < ms; i++) {
            float[] now = reports.isEmpty() ? new float[2] : new float[] {last()[3] / FULL, last()[4] / FULL};
            stick.add(now);
            Shadows.shadowOf(Looper.getMainLooper()).idleFor(1, TimeUnit.MILLISECONDS);
        }
    }

    /** Moves the finger for {@code ms}, reported {@code hz} times a second and delivered {@code batch} at a time. */
    private void move(Path right, Path down, int ms, float hz, int batch) {
        float fromX = x, fromY = y;
        List<float[]> samples = new ArrayList<>();
        long start = SystemClock.uptimeMillis();
        int report = 1;
        for (int t = 1; t <= ms; t++) {
            pass(1);
            if (t < Math.round(report * 1000 / hz)) continue;
            x = fromX + right.at(t) * DENSITY;
            y = fromY + down.at(t) * DENSITY;
            samples.add(new float[] {x, y, start + t});
            if (report++ % batch == 0 || t + 1000 / hz > ms) {
                send(MotionEvent.ACTION_MOVE, samples.toArray(new float[0][]));
                samples.clear();
            }
        }
    }

    private void move(Path right, int ms, float hz, int batch) {
        move(right, t -> 0, ms, hz, batch);
    }

    /** A swipe of {@code dp} that speeds up and slows down again, as a thumb's does. */
    private static Path swipe(float dp, float ms) {
        return t -> dp * (.5f - .5f * (float) Math.cos(Math.PI * Math.min(t, ms) / ms));
    }

    private static Path steady(float dpPerSecond) {
        return t -> dpPerSecond * t / 1000;
    }

    private float turned() {
        float sum = 0;
        for (float[] at : stick) sum += at[0];
        return sum;
    }

    /** One swipe to the right with the finger lifted at its end, and the turn it made. */
    private float swipeTurn(float dp, int ms) {
        touch(400, 360);
        move(swipe(dp, ms), ms, 120, 1);
        lift();
        pass(500);
        return turned();
    }

    @Test public void aFastSwipeTurnsTheCameraInsteadOfBeingCutShort() {
        look(PadTouchZone.Kind.LOOK_STICK, 100, PointerAcceleration.LINEAR);
        float slow = swipeTurn(150, 400), fast = swipeTurn(150, 50);
        assertTrue("A 50 ms flick held the stick long enough to turn: " + fast, fast > 130);
        assertTrue("and turned a fair share of the slow swipe's " + slow + ": " + fast, fast > slow * .4f);
        // The longest flick is close to the most a turn may owe already; a shorter one leaves sensitivity its room.
        float shorter = swipeTurn(60, 50);
        look(PadTouchZone.Kind.LOOK_STICK, 400, PointerAcceleration.LINEAR);
        float most = swipeTurn(150, 50), more = swipeTurn(60, 50);
        assertTrue("At 400 % it turned further still: " + most + " after " + fast, most > fast);
        assertTrue("and a shorter flick clearly so: " + more + " after " + shorter, more > shorter * 1.1f);
    }

    @Test public void aLongerFlickAndAHigherSensitivityTurnFurther() {
        look(PadTouchZone.Kind.LOOK_STICK, 100, PointerAcceleration.LINEAR);
        float before = 0;
        for (float dp : new float[] {15, 30, 60, 120}) {
            float turn = swipeTurn(dp, 40);
            assertTrue(dp + " dp turns further than half of it: " + turn + " after " + before, turn > before * 1.25f);
            before = turn;
        }
        before = 0;
        for (int sensitivity : new int[] {25, 50, 100, 200, 400}) {
            look(PadTouchZone.Kind.LOOK_STICK, sensitivity, PointerAcceleration.LINEAR);
            float turn = swipeTurn(40, 40);
            assertTrue(sensitivity + " % turns further: " + turn + " after " + before, turn > before * 1.1f);
            before = turn;
        }
    }

    @Test public void aSlowDragStaysFineAndEven() {
        look(PadTouchZone.Kind.LOOK_STICK, 100, PointerAcceleration.LINEAR);
        float before = 0;
        for (float speed : new float[] {15, 30, 60}) {
            touch(400, 360);
            move(steady(speed), 600, 120, 1);
            float low = 1, high = 0;
            for (float[] at : stick.subList(200, 590)) {
                low = Math.min(low, at[0]);
                high = Math.max(high, at[0]);
            }
            lift();
            pass(300);
            assertTrue("A slow drag leaves a game's deadzone: " + low, low > .1f);
            assertTrue("and stays a small push: " + high, high < .4f);
            assertTrue("without shaking: " + low + " to " + high, low > high * .93f);
            assertTrue("Faster pushes further", low > before);
            before = high;
        }
    }

    /** A steady swipe turns every frame alike, however often the screen reports and Android batches it. */
    @Test public void aSteadySwipeTurnsEveryFrameAlike() {
        look(PadTouchZone.Kind.LOOK_STICK, 100, PointerAcceleration.LINEAR);
        float reference = 0;
        for (float[] cadence : new float[][] {{120, 1}, {60, 1}, {90, 1}, {240, 1}, {240, 4}, {120, 2}, {240, 2}}) {
            touch(400, 360);
            move(steady(150), 700, cadence[0], (int) cadence[1]);
            float low = Float.MAX_VALUE, high = 0, sum = 0;
            int frames = 0;
            // 60 frames a second, every phase a game could read the stick in.
            for (int phase = 0; phase < 16; phase++) {
                for (int at = 200 + phase; at < 680; at += 16) {
                    float now = stick.get(at)[0];
                    low = Math.min(low, now);
                    high = Math.max(high, now);
                    sum += now;
                    frames++;
                }
            }
            lift();
            pass(300);
            String what = cadence[0] + " Hz in batches of " + cadence[1] + ": " + low + " to " + high;
            assertTrue("No frame turns less than the others at " + what, low > high * .9f);
            if (reference == 0) reference = sum / frames;
            assertEquals("The screen's rate does not change the turn at " + what, reference, sum / frames,
                    reference * .05f);
        }
    }

    /** Android hands over the reports of a fast screen several at a time; the flick turns as far as one by one. */
    @Test public void aFlickInBatchesTurnsAsFar() {
        look(PadTouchZone.Kind.LOOK_STICK, 100, PointerAcceleration.LINEAR);
        float reference = 0;
        for (int batch : new int[] {1, 2, 4}) {
            touch(400, 360);
            move(swipe(100, 100), 100, 240, batch);
            lift();
            pass(400);
            if (reference == 0) reference = turned();
            assertEquals("In batches of " + batch, reference, turned(), reference * .06f);
        }
    }

    /** Two fingers on two Look zones, in one touch event that Android splits between the views. */
    @Test public void twoFingersDragOppositeWaysWithoutTurning() {
        for (boolean firstZoneFirst : new boolean[] {true, false}) {
            ModernController first = controller(GAME);
            PadLayout draft = first.layout().copy();
            draft.clearTouchZones();
            draft.addTouchZone(new PadTouchZone("a", PadTouchZone.Kind.LOOK_STICK, 0f, 0f, .5f, 1f));
            draft.addTouchZone(new PadTouchZone("b", PadTouchZone.Kind.LOOK_STICK, .5f, 0f, 1f, 1f));
            first.save(draft, false);
            first.destroy();
            controller = controller(GAME);
            // The view of the finger that landed first hears of a move first.
            float left = firstZoneFirst ? 400 : 1200, right = 1600 - left;
            reports.clear();
            downAt = SystemClock.uptimeMillis();
            both(MotionEvent.ACTION_DOWN, new float[] {left});
            both(MotionEvent.ACTION_POINTER_DOWN | 1 << MotionEvent.ACTION_POINTER_INDEX_SHIFT, new float[] {left, right});
            for (int i = 1; i <= 6; i++) {
                // The first move comes in the millisecond the second finger landed in.
                if (i > 1) pass(16);
                both(MotionEvent.ACTION_MOVE, new float[] {left + 16 * i - 8, right - 16 * i + 8},
                        new float[] {left + 16 * i, right - 16 * i});
                // Each view hears of the event on its own, and nothing may reach the PC in between.
                for (int[] sent : reports) {
                    assertEquals("Move " + i + " of two opposite fingers turns nothing", 0, sent[3]);
                    assertEquals(0, sent[4]);
                }
            }
            // The same fingers side by side do turn, and each event changes the stick once.
            for (int i = 1; i <= 6; i++) {
                pass(16);
                int from = reports.size(), before = from == 0 ? 0 : last()[3], changes = 0;
                both(MotionEvent.ACTION_MOVE, new float[] {left + 96 + 4 * i, right - 96 + 4 * i});
                for (int[] sent : reports.subList(from, reports.size())) {
                    if (sent[3] != before) changes++;
                    before = sent[3];
                }
                assertTrue("Move " + i + " changes the stick " + changes + " times", changes <= 1);
                assertTrue("Move " + i + " turns the camera", before > 0);
            }
            controller.destroy();
            controller = null;
        }
    }

    /** Sends the fingers' places, one array for each report the event brings, 8 ms apart. */
    private void both(int action, float[]... reports) {
        long now = SystemClock.uptimeMillis();
        MotionEvent event = null;
        for (int r = 0; r < reports.length; r++) {
            int fingers = reports[r].length;
            MotionEvent.PointerProperties[] who = new MotionEvent.PointerProperties[fingers];
            MotionEvent.PointerCoords[] where = new MotionEvent.PointerCoords[fingers];
            for (int i = 0; i < fingers; i++) {
                who[i] = new MotionEvent.PointerProperties();
                who[i].id = i;
                where[i] = new MotionEvent.PointerCoords();
                where[i].x = reports[r][i];
                where[i].y = 360;
            }
            long at = now - 8L * (reports.length - 1 - r);
            if (event == null) {
                event = MotionEvent.obtain(downAt, at, action, fingers, who, where, 0, 0, 1, 1, 0, 0,
                        android.view.InputDevice.SOURCE_TOUCHSCREEN, 0);
            } else {
                event.addBatch(at, where, 0);
            }
        }
        assertTrue(frame.dispatchTouchEvent(event));
        event.recycle();
    }

    @Test public void theStickReturnsToTheCenterAndStaysThere() {
        look(PadTouchZone.Kind.LOOK_STICK, 400, PointerAcceleration.LINEAR);
        touch(400, 360);
        move(swipe(200, 60), 60, 120, 1);
        lift();
        stick.clear();
        pass(600);
        int centered = 0;
        while (stick.get(centered)[0] != 0) centered++;
        assertTrue("The turn ends soon after the finger lifts: " + centered + " ms", centered < 220);
        for (float[] at : stick.subList(centered, 600)) assertEquals("and nothing drifts", 0, at[0], 0);

        // A slow drag stops with the finger.
        look(PadTouchZone.Kind.LOOK_STICK, 100, PointerAcceleration.LINEAR);
        touch(400, 360);
        move(steady(60), 300, 120, 1);
        stick.clear();
        pass(100);
        assertEquals("Resting on the glass stops the camera", 0, stick.get(80)[0], 0);
    }

    /** Android sends every finger's moves to a view while any finger moves, so the other thumb's come here too. */
    @Test public void aRestingFingerStopsTheCameraWhileTheOtherThumbMoves() {
        look(PadTouchZone.Kind.LOOK_STICK, 100, PointerAcceleration.LINEAR);
        touch(400, 360);
        move(steady(200), 200, 120, 1);
        assertTrue(last()[3] > 0);
        for (int i = 0; i < 40; i++) {
            pass(8);
            send(MotionEvent.ACTION_MOVE, new float[] {x, y, SystemClock.uptimeMillis()});
        }
        assertEquals("The look finger rests, so the camera does", 0, last()[3]);
    }

    /** Landing again before the last swipe's turn ran out must not leave the stick where it was. */
    @Test public void aFingerThatLandsAgainAndRestsStopsTheCamera() {
        look(PadTouchZone.Kind.LOOK_STICK, 100, PointerAcceleration.LINEAR);
        touch(400, 360);
        move(swipe(150, 50), 50, 120, 1);
        lift();
        pass(10);
        assertTrue("Still turning", last()[3] > 0);
        touch(420, 360);
        pass(100);
        assertEquals("The new touch catches the camera", 0, last()[3]);
    }

    @Test public void turningBackTurnsTheCameraBackAtOnce() {
        look(PadTouchZone.Kind.LOOK_STICK, 400, PointerAcceleration.LINEAR);
        touch(400, 360);
        move(swipe(150, 60), 60, 120, 1);
        assertTrue(last()[3] > 0);
        move(t -> -400 * t / 1000, 40, 120, 1);
        assertTrue("What was left of the swipe does not hold the camera: " + last()[3], last()[3] < 0);
    }

    /** Some screens report whole pixels: a slow diagonal is then a step right, a step down, a step right. */
    @Test public void aSlowDiagonalInWholePixelsStaysDiagonal() {
        look(PadTouchZone.Kind.LOOK_STICK, 100, PointerAcceleration.LINEAR);
        touch(400, 360);
        float[] step = new float[2];
        for (int i = 0; i < 40; i++) {
            pass(8);
            step[i % 2] += 1;
            x = 400 + step[0];
            y = 360 + step[1];
            send(MotionEvent.ACTION_MOVE, new float[] {x, y, SystemClock.uptimeMillis()});
        }
        for (float[] at : stick.subList(100, 320)) {
            assertTrue("Always right and down: " + at[0] + ", " + at[1], at[0] > 0 && at[1] < 0);
            assertTrue("in about equal parts: " + at[0] + ", " + at[1], at[0] < -2.1f * at[1] && -at[1] < 2.1f * at[0]);
        }
    }

    @Test public void theAccelerationCurvesShapeTheStick() {
        float[] slow = new float[4], fast = new float[4];
        String[] curves = {PointerAcceleration.LINEAR, PointerAcceleration.GENTLE, PointerAcceleration.MEDIUM,
                PointerAcceleration.STRONG};
        for (int i = 0; i < curves.length; i++) {
            look(PadTouchZone.Kind.LOOK_STICK, 25, curves[i]);
            touch(400, 360);
            move(steady(100), 300, 120, 1);
            slow[i] = last()[3] / FULL;
            lift();
            pass(300);
            touch(400, 360);
            move(steady(900), 200, 120, 1);
            fast[i] = last()[3] / FULL;
            lift();
            pass(300);
        }
        for (int i = 1; i < curves.length; i++) {
            assertTrue(curves[i] + " is finer when slow: " + slow[i] + " under " + slow[i - 1], slow[i] < slow[i - 1]);
            if (i > 1 || fast[0] < 1) {
                assertTrue(curves[i] + " is stronger when fast: " + fast[i] + " over " + fast[i - 1],
                        fast[i] > fast[i - 1] || fast[i] == 1);
            }
        }
    }

    /** Every pixel of a swipe reaches the mouse, whatever its speed, the screen's rate or Android's batches. */
    @Test public void theMouseLosesNothingOfASwipe() {
        for (int sensitivity : new int[] {30, 100, 400}) {
            look(PadTouchZone.Kind.LOOK_MOUSE, sensitivity, PointerAcceleration.LINEAR);
            for (float[] cadence : new float[][] {{60, 1}, {120, 1}, {240, 1}, {240, 4}}) {
                for (int ms : new int[] {50, 400}) {
                    pointerMoves.clear();
                    touch(400, 360);
                    move(swipe(150, ms), ms, cadence[0], (int) cadence[1]);
                    lift();
                    int sum = 0;
                    for (int[] move : pointerMoves) sum += move[0];
                    assertEquals(sensitivity + " %, " + cadence[0] + " Hz, " + ms + " ms",
                            (x - 400) * sensitivity / 100, sum, 1.01f);
                }
            }
        }
    }

    @Test public void aSteadyMouseSwipeMovesEveryFrameAlike() {
        look(PadTouchZone.Kind.LOOK_MOUSE, 100, PointerAcceleration.LINEAR);
        for (float[] cadence : new float[][] {{120, 1}, {240, 1}, {240, 2}}) {
            touch(400, 360);
            float before = 0, low = Float.MAX_VALUE, high = 0;
            for (int frame = 0; frame < 12; frame++) {
                pointerMoves.clear();
                move(steady(300), 50, cadence[0], (int) cadence[1]);
                float sum = 0;
                for (int[] move : pointerMoves) sum += move[0];
                low = Math.min(low, sum);
                high = Math.max(high, sum);
            }
            lift();
            assertTrue(cadence[0] + " Hz moves alike: " + low + " to " + high, high - low <= 2);
        }
    }

    /** Both Look zones reach further than 400 %, and the mouse counts it exactly. */
    @Test public void theSensitivityReachesEightTimes() {
        look(PadTouchZone.Kind.LOOK_MOUSE, 800, PointerAcceleration.LINEAR);
        touch(400, 360);
        move(swipe(50, 100), 100, 120, 1);
        lift();
        int sum = 0;
        for (int[] move : pointerMoves) sum += move[0];
        assertEquals("100 px at 800 %", 800, sum, 1.01f);
    }
}

package com.limelight.binding.input.pad;

import org.junit.Test;

import static org.junit.Assert.*;

/** The right stick that turns a camera as far as a finger moved, without a device: movement in dp, time in ms. */
public class PadCameraStickTest {
    private final PadCameraStick stick = new PadCameraStick();
    private float timeMs;

    private void move(float dx, float dy, float ms) {
        timeMs += ms;
        stick.move(dx, dy, (long) (timeMs * 1e6));
        stick.aim();
    }

    /** Lets time pass a millisecond at a time and returns the turn made meanwhile, in ms of a full push. */
    private float coast(int ms) {
        float turned = 0;
        for (int i = 0; i < ms; i++) {
            turned += stick.x();
            stick.tick(1_000_000L);
        }
        return turned;
    }

    /** What the stick shows for a push the game is meant to feel past its deadzone. */
    private static float shown(float push) {
        return PadCameraStick.GAME_DEADZONE + (1 - PadCameraStick.GAME_DEADZONE) * push;
    }

    @Test public void theFingersSpeedIsThePush() {
        // 1 dp every 10 ms is 100 dp/s, a third of the speed that reaches the rim.
        for (int i = 0; i < 10; i++) move(1, 0, 10);
        assertEquals(shown(1 / 3f), stick.x(), .01f);
        assertEquals(0, stick.y(), 0);
        for (int i = 0; i < 10; i++) move(2, 0, 10);
        assertEquals(shown(2 / 3f), stick.x(), .03f);
        for (int i = 0; i < 10; i++) move(9, 0, 10);
        assertEquals("The rim is the most there is", 1, stick.x(), 1e-6f);
    }

    @Test public void aFingerMovingDownLooksDown() {
        for (int i = 0; i < 5; i++) move(0, 9, 10);
        assertEquals(-1, stick.y(), 1e-6f);
        assertEquals(0, stick.x(), 0);
        stick.stop();
        for (int i = 0; i < 5; i++) move(9, 9, 10);
        assertEquals("A diagonal reaches the rim, not the corner", 1, Math.hypot(stick.x(), stick.y()), 1e-5);
        assertEquals(stick.x(), -stick.y(), 1e-6f);
    }

    @Test public void theFirstMoveAlreadyTurns() {
        move(2, 0, 0);
        assertTrue("There is no speed yet, but there is movement: " + stick.x(), stick.x() > .3f);
    }

    /** Any movement pushes the stick, from nothing up without a step, and past a small deadzone soon. */
    @Test public void aTinyMovementPushesALittle() {
        float before = 0;
        for (float dp : new float[] {.005f, .02f, .05f, .1f, .2f, .5f}) {
            stick.stop();
            stick.lift();
            for (int i = 0; i < 10; i++) move(dp, 0, 10);
            assertTrue(dp + " dp every 10 ms: " + stick.x(), stick.x() > before);
            before = stick.x();
            if (dp <= .02f) assertTrue("starts below a deadzone: " + stick.x(), stick.x() < PadCameraStick.GAME_DEADZONE);
            if (dp >= .2f) assertTrue("and leaves it soon: " + stick.x(), stick.x() > PadCameraStick.GAME_DEADZONE);
        }
    }

    @Test public void whatTheRimCutOffIsTurnedAfterwards() {
        // 60 dp in 30 ms is 200 ms of a full push.
        for (int i = 0; i < 4; i++) move(15, 0, 10);
        stick.lift();
        float after = coast(400);
        assertTrue("Most of it follows: " + after, after > 60 && after < 170);
        assertFalse(stick.isTurning());
    }

    @Test public void noTurnOutlastsItsMomentHoweverFarTheSwipe() {
        for (int i = 0; i < 20; i++) move(200, 0, 10);
        stick.lift();
        coast(220);
        assertFalse("A turn is over soon after the finger left", stick.isTurning());
        assertEquals(0, stick.x(), 0);
        assertEquals(0, stick.y(), 0);
    }

    @Test public void aPauseStopsASlowTurnAtOnceButNotBetweenTwoReports() {
        for (int i = 0; i < 20; i++) move(.5f, 0, 16);
        float push = stick.x();
        stick.tick(16_000_000L);
        assertEquals("The next report is not late yet", push, stick.x(), 0);
        coast(40);
        assertFalse(stick.isTurning());
    }

    @Test public void reportsOfOneMomentAddUp() {
        PadCameraStick together = new PadCameraStick();
        for (int i = 1; i <= 10; i++) {
            stick.move(.5f, 0, i * 10_000_000L);
            stick.move(.5f, 0, i * 10_000_000L);
            together.move(1, 0, i * 10_000_000L);
        }
        stick.aim();
        together.aim();
        assertEquals(together.x(), stick.x(), 1e-3f);
        // Times that repeat or run backwards are no speed of their own.
        stick.move(.5f, 0, 5_000_000L);
        stick.aim();
        assertTrue(stick.x() > 0 && stick.x() <= 1);
    }

    @Test public void catchingTheCameraLeavesOnlyTheEasingOff() {
        for (int i = 0; i < 6; i++) move(30, 0, 10);
        stick.lift();
        assertEquals(1, stick.x(), 1e-6f);
        stick.settle();
        float rest = coast(100);
        assertTrue("It eases off: " + rest, rest > 5 && rest < 30);
        assertFalse(stick.isTurning());
    }

    @Test public void aTremorAtTheEndDoesNotCallTheTurnOff() {
        for (int i = 0; i < 5; i++) move(20, 0, 10);
        move(-.05f, 0, 10);
        assertTrue("The flick still turns: " + stick.x(), stick.x() > .9f);
    }

    @Test public void stopOwesNothing() {
        for (int i = 0; i < 6; i++) move(30, 30, 10);
        stick.stop();
        assertFalse(stick.isTurning());
        assertEquals(0, coast(50), 0);
        // Numbers that are none do not poison the next movement.
        stick.move(Float.NaN, 0, 1);
        stick.move(Float.POSITIVE_INFINITY, 0, 2);
        stick.aim();
        assertFalse(stick.isTurning());
    }
}

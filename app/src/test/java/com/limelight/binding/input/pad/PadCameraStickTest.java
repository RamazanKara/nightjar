package com.limelight.binding.input.pad;

import org.junit.Test;

import static org.junit.Assert.*;

/** The right stick that turns a camera with a finger, without a device: movement in dp, time in ms. */
public class PadCameraStickTest {
    private final PadCameraStick stick = new PadCameraStick();
    private float timeMs;

    private void move(float dx, float dy, float ms) {
        timeMs += ms;
        stick.move(dx, dy);
        stick.aim(0, (long) (timeMs * 1e6));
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

    /** Same 60 dp, sampled at 100 Hz. Integrate a game's 10% deadzone and squared response,
     * in equivalent milliseconds at full stick. The reference is Nightjar 8.2.0. */
    @Test public void fastSwipesSpendMoreOfTheSameTimeTurningAtFullSpeed() {
        int[] duration = {400, 200, 100, 60, 40, 20, 10};
        float[] before = {98.2f, 192.8f, 133.3f, 113.5f, 104.1f, 94.9f, 90.2f};
        int[] tailBefore = {39, 49, 91, 111, 122, 133, 138};
        for (int i = 0; i < duration.length; i++) {
            int swipe = duration[i], end = 0;
            stick.stop();
            double turn = 0;
            for (int t = 0; t < swipe + 250; t++) {
                if (t <= swipe && t % 10 == 0) move(t == 0 ? 0 : 600f / swipe, 0, 10);
                if (t == swipe) stick.lift(0, true);
                double speed = Math.max(0, (stick.x() - .1) / .9);
                turn += speed * speed;
                if (stick.isTurning()) end = t + 1;
                stick.tick(1_000_000L);
            }
            String label = swipe + " ms swipe turned " + turn + " with " + (end - swipe) + " ms tail";
            if (swipe >= 200) assertEquals(label, before[i], turn, 4);
            else assertTrue(label, turn >= before[i] * 1.12);
            assertTrue(label, end - swipe <= tailBefore[i] + 2);
        }
    }

    @Test public void aGamesOwnDeadzoneIsSkippedAndTheRimStaysTheRim() {
        // nightjar#497: a slow swipe, 5 % of a full push, in a game that ignores 24 % of its stick.
        for (int i = 0; i < 10; i++) move(.15f, 0, 10);
        assertTrue("the game ignored it: " + stick.x(), stick.x() < .24f);
        stick.stop();
        stick.setGameDeadzone(.24f);
        for (int i = 0; i < 10; i++) move(.15f, 0, 10);
        assertEquals(.24f + .76f * .05f, stick.x(), .005f);
        for (int i = 0; i < 10; i++) move(30, 0, 10);
        assertEquals(1, stick.x(), .001f);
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
        stick.lift(0, true);
        float after = coast(400);
        assertTrue("Most of it follows: " + after, after > 60 && after < 170);
        assertFalse(stick.isTurning());
    }

    @Test public void noTurnOutlastsItsMomentHoweverFarTheSwipe() {
        for (int i = 0; i < 20; i++) move(200, 0, 10);
        stick.lift(0, true);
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
            stick.move(.5f, 0);
            stick.move(.5f, 0);
            stick.aim(0, i * 10_000_000L);
            // Two fingers, whose controls report the same event one after the other.
            for (int finger = 0; finger < 2; finger++) {
                together.move(.5f, 0);
                together.aim(finger, i * 10_000_000L);
            }
            assertEquals(stick.x(), together.x(), 1e-6f);
        }
        // Times that repeat or run backwards are no speed of their own.
        stick.move(.5f, 0);
        stick.aim(0, 5_000_000L);
        assertTrue(stick.x() > 0 && stick.x() <= 1);
    }

    /** Ticks that ran ahead of a late event count for the events after it as well, each millisecond once. */
    @Test public void timePaidAheadOfALateEventIsNotPaidAgain() {
        float[] turned = new float[2];
        int[][] waits = {{12, 12}, {21, 3}};
        for (int i = 0; i < waits.length; i++) {
            stick.stop();
            move(40, 0, 100);
            for (int wait : waits[i]) {
                coast(wait);
                move(20, 0, 12);
            }
            stick.lift(0, true);
            turned[i] = coast(400);
        }
        assertTrue(turned[0] > 100);
        assertEquals("On time and late, the same is left to turn", turned[0], turned[1], turned[0] * .04f);
    }

    @Test public void catchingTheCameraLeavesOnlyTheEasingOff() {
        for (int i = 0; i < 6; i++) move(30, 0, 10);
        stick.lift(0, true);
        assertEquals(1, stick.x(), 1e-6f);
        stick.land();
        float rest = coast(100);
        assertTrue("It eases off: " + rest, rest > 5 && rest < 30);
        assertFalse(stick.isTurning());
    }

    @Test public void aLandingFingerCatchesOnlyWhatLiftedOnesLeft() {
        for (int i = 0; i < 6; i++) move(30, 0, 10);
        // The other finger trembles, lifts and lands while the swipe goes on.
        stick.move(.2f, 0);
        stick.aim(1, (long) (timeMs * 1e6));
        stick.lift(1, false);
        stick.land();
        stick.lift(0, true);
        float rest = coast(400);
        assertTrue("The swipe keeps what it is owed: " + rest, rest > 100);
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
        stick.move(Float.NaN, 0);
        stick.move(Float.POSITIVE_INFINITY, 0);
        stick.aim(0, 1);
        assertFalse(stick.isTurning());
    }
}

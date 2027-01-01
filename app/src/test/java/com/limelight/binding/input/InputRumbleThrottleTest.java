package com.limelight.binding.input;

import static org.junit.Assert.assertEquals;
import static org.junit.Assert.assertFalse;
import static org.junit.Assert.assertTrue;

import org.junit.Test;

public class InputRumbleThrottleTest {
    @Test
    public void onlyTvsOnAndroid14AreThrottled() {
        assertTrue(InputRumbleThrottle.throttlesTvRumble(34, true));
        assertFalse(InputRumbleThrottle.throttlesTvRumble(34, false));
        assertFalse(InputRumbleThrottle.throttlesTvRumble(33, true));
        assertFalse(InputRumbleThrottle.throttlesTvRumble(35, true));
    }

    @Test
    public void continuingRequestsRenewAOneShotButStoppingCancelsTheRenewal() {
        InputRumbleThrottle throttle = new InputRumbleThrottle();
        short level = 0x4040;
        throttle.offer(level, (short) 0, (short) 0, (short) 0, false);
        throttle.markSent(0);
        for (int second = 1; second <= 59; second++) {
            throttle.offer((short) (second % 2 == 0 ? level : 0x4141), (short) 0, (short) 0, (short) 0, false);
            assertEquals(second == 59 ? 0 : -1, throttle.readyAt(second * 1000L));
        }
        throttle.markSent(59_000);
        throttle.offer((short) 0, (short) 0, (short) 0, (short) 0, false);
        assertEquals(50, throttle.readyAt(59_050));
        throttle.markSent(59_100);
        throttle.offer((short) 0, (short) 0, (short) 0, (short) 0, false);
        assertEquals(-1, throttle.readyAt(120_000));
    }

    @Test
    public void repeatedAndTinyChangesAreNotWorthASeparateCall() {
        assertFalse(InputRumbleThrottle.changeWorthSending((short) 0, (short) 0));
        assertFalse(InputRumbleThrottle.changeWorthSending((short) 0x4000, (short) 0x4000));
        assertFalse(InputRumbleThrottle.changeWorthSending((short) 0x4000, (short) 0x4FFF));
        assertTrue(InputRumbleThrottle.changeWorthSending((short) 0x4000, (short) 0x5000));
        // Starting or stopping a motor is always sent, however small.
        assertTrue(InputRumbleThrottle.changeWorthSending((short) 1, (short) 0));
        assertTrue(InputRumbleThrottle.changeWorthSending((short) 0, (short) 1));
        // Levels are unsigned 16-bit values held in shorts.
        assertTrue(InputRumbleThrottle.changeWorthSending((short) 0xFFFF, (short) 0));
    }

    @Test
    public void changesAreAtMostTenPerSecondAndTheNewestLevelIsDelivered() {
        InputRumbleThrottle throttle = new InputRumbleThrottle();
        throttle.offer((short) 0, (short) 0, (short) 0, (short) 0, false);
        assertEquals(-1, throttle.readyAt(0));

        throttle.offer((short) 0x4000, (short) 0, (short) 0, (short) 0, false);
        assertEquals(0, throttle.readyAt(0));
        throttle.markSent(0);
        assertEquals((short) 0x4000, throttle.pendingLow());
        assertEquals(-1, throttle.readyAt(0));
        assertEquals(-1, throttle.readyAt(99));

        throttle.offer((short) 0x8000, (short) 0, (short) 0, (short) 0, false);
        assertEquals(100, throttle.readyAt(0));
        // A newer level replaces the waiting one before it goes out.
        throttle.offer((short) 0x6000, (short) 0, (short) 0, (short) 0, false);
        assertEquals((short) 0x6000, throttle.pendingLow());
        assertEquals(100, throttle.readyAt(0));
        assertEquals(50, throttle.readyAt(50));
        assertEquals(0, throttle.readyAt(100));
        throttle.markSent(100);
        assertEquals(-1, throttle.readyAt(100));
    }

    @Test
    public void aStopIsDeliveredButNotSkippedOrReplacedByTheOldLevel() {
        InputRumbleThrottle throttle = new InputRumbleThrottle();
        throttle.offer((short) 0x4000, (short) 0x4000, (short) 0, (short) 0, false);
        throttle.markSent(0);
        throttle.offer((short) 0, (short) 0, (short) 0, (short) 0, false);
        assertEquals(100, throttle.readyAt(0));
        assertEquals(0, throttle.readyAt(500));
        throttle.markSent(500);
        assertEquals((short) 0, throttle.pendingLow());
        assertEquals(-1, throttle.readyAt(500));

        // Returning to the level the motor already has cancels the pending change without a call.
        throttle.offer((short) 0x4000, (short) 0, (short) 0, (short) 0, false);
        throttle.markSent(600);
        throttle.offer((short) 0, (short) 0, (short) 0, (short) 0, false);
        throttle.offer((short) 0x4000, (short) 0, (short) 0, (short) 0, false);
        assertEquals(-1, throttle.readyAt(650));

        // After a direct cancel the next request starts the motors again.
        throttle.reset();
        throttle.offer((short) 0x4000, (short) 0, (short) 0, (short) 0, false);
        assertEquals(0, throttle.readyAt(650));
    }

    @Test
    public void stopIsSentWhenItIsTheNewestLevel() {
        InputRumbleThrottle throttle = new InputRumbleThrottle();
        throttle.offer((short) 0x4000, (short) 0x2000, (short) 0, (short) 0, false);
        throttle.markSent(1000);
        throttle.offer((short) 0, (short) 0, (short) 0, (short) 0, false);
        assertEquals(99, throttle.readyAt(1001));
        assertEquals(0, throttle.readyAt(1100));
        throttle.markSent(1100);
        assertEquals((short) 0, throttle.pendingLow());
        assertEquals((short) 0, throttle.pendingHigh());
    }

    @Test
    public void triggerLevelsCountOnlyOnPadsThatHaveTriggerMotors() {
        InputRumbleThrottle throttle = new InputRumbleThrottle();
        throttle.offer((short) 0, (short) 0, (short) 0, (short) 0, true);
        throttle.markSent(0);
        throttle.offer((short) 0, (short) 0, (short) 0x4000, (short) 0, false);
        assertEquals(-1, throttle.readyAt(200));
        throttle.offer((short) 0, (short) 0, (short) 0x4000, (short) 0, true);
        assertEquals(0, throttle.readyAt(200));
    }
}

package com.limelight.binding.input;

import static org.junit.Assert.assertEquals;
import static org.junit.Assert.assertFalse;
import static org.junit.Assert.assertTrue;

import org.junit.Test;

public class AdaptiveTriggerPlaybackTest {
    @Test
    public void rumbleSwitchedOffMeansNoLevel() {
        AdaptiveTriggerPlayback playback = new AdaptiveTriggerPlayback();
        playback.setLeftEffect(AdaptiveTriggerEffect.parse(0x06,
                new byte[] {30, (byte) 255, 20, 0, 0, 0, 0, 0, 0, 0}));
        playback.setRightEffect(AdaptiveTriggerEffect.parse(0x06,
                new byte[] {30, (byte) 255, 20, 0, 0, 0, 0, 0, 0, 0}));

        assertEquals(0, playback.update(255, 255, 1000, false));
        assertEquals(0, playback.leftMotor());
        assertEquals(0, playback.rightMotor());
        assertFalse(playback.offerTrigger(255, 0));

        // The same effect plays once rumble is allowed.
        playback.setLeftEffect(AdaptiveTriggerEffect.parse(0x06,
                new byte[] {30, (byte) 255, 20, 0, 0, 0, 0, 0, 0, 0}));
        assertTrue((playback.update(255, 0, 1000, true) & AdaptiveTriggerPlayback.CHANGED) != 0);
        assertTrue(playback.leftMotor() != 0);
    }

    @Test
    public void aNewerLevelReplacesTheWaitingOne() {
        AdaptiveTriggerQueue queue = new AdaptiveTriggerQueue();
        assertTrue(queue.offer((short) 0x1000, (short) 0x2000));
        assertFalse(queue.offer((short) 0x3000, (short) 0x4000));
        assertFalse(queue.offer((short) 0x5000, (short) 0x6000));
        long packed = queue.take();
        assertEquals(0x50006000L, packed);
        assertEquals((short) 0x5000, (short) (packed >>> 16));
        assertEquals((short) 0x6000, (short) packed);
        assertFalse("only the newest level was delivered", queue.finish());
        assertTrue("a later level schedules a new flush", queue.offer((short) 0x7000, (short) 0x8000));
    }

    @Test
    public void aNewerTriggerMoveReplacesTheWaitingOneAndDrivesItsLevel() {
        AdaptiveTriggerPlayback playback = new AdaptiveTriggerPlayback();
        playback.setLeftEffect(AdaptiveTriggerEffect.parse(0x26, zoned(4, 8)));
        assertTrue(playback.offerTrigger(102, 0));
        assertFalse(playback.offerTrigger(150, 0));
        long packed = playback.takeTriggerMove();
        assertEquals(150, (int) ((packed >>> 16) & 0xFFFF));
        assertEquals(1, playback.update((int) ((packed >>> 16) & 0xFFFF), 0, 1000, true)
                & AdaptiveTriggerPlayback.CHANGED);
        assertEquals(65535, playback.leftMotor() & 0xFFFF);
        assertFalse(playback.finishTriggerMoves());

        // Clearing on stop drops both the effect and its waiting move.
        playback.clear();
        assertFalse(playback.offerTrigger(255, 0));
        assertEquals(-1L, playback.takeTriggerMove());
        assertEquals(0, playback.leftMotor());
    }

    private static byte[] zoned(int position, int strength) {
        int zones = 0;
        long strengths = 0;
        for (int zone = position; zone < 10; zone++) {
            zones |= 1 << zone;
            strengths |= (long) ((strength - 1) & 7) << (3 * zone);
        }
        byte[] p = new byte[10];
        p[0] = (byte) zones;
        p[1] = (byte) (zones >> 8);
        p[2] = (byte) strengths;
        p[3] = (byte) (strengths >> 8);
        p[4] = (byte) (strengths >> 16);
        p[5] = (byte) (strengths >> 24);
        return p;
    }
}

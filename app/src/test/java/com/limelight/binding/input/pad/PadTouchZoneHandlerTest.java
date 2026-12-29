package com.limelight.binding.input.pad;

import com.limelight.binding.input.HeldInputState;
import com.limelight.nvstream.input.MouseButtonPacket;

import org.junit.Test;

import java.util.ArrayList;
import java.util.HashMap;
import java.util.List;
import java.util.Map;

import static org.junit.Assert.assertEquals;
import static org.junit.Assert.assertFalse;
import static org.junit.Assert.assertTrue;

/**
 * Pure-JVM tests for {@link PadTouchZoneHandler}, {@link PadHeldInputs}, and 2-slot
 * {@link PadTouchZoneHandler.AimForwarder} zero-jump pointer handoff.
 */
public class PadTouchZoneHandlerTest {

    private static final class RecordingSink implements HeldInputState.Sink,
            PadTouchZoneHandler.PointerOut, PadTouchZoneHandler.StickSink {
        final Map<Integer, Boolean> keys = new HashMap<>();
        final Map<Integer, Boolean> mice = new HashMap<>();
        final List<int[]> moves = new ArrayList<>();
        final List<Integer> taps = new ArrayList<>();
        final List<float[]> stickEvents = new ArrayList<>();
        float lastStickX, lastStickY;
        boolean lastStickRight;
        int keyTransitions;

        @Override
        public void key(int vk, boolean down) {
            keys.put(vk, down);
            keyTransitions++;
        }

        @Override
        public void mouse(int mouseButton, boolean down) {
            mice.put(mouseButton, down);
        }

        @Override
        public void move(int dx, int dy) {
            moves.add(new int[] {dx, dy});
        }

        @Override
        public void tap(int mouseButton) {
            taps.add(mouseButton);
        }

        @Override
        public void onStick(boolean right, float x, float y) {
            lastStickRight = right;
            lastStickX = x;
            lastStickY = y;
            stickEvents.add(new float[] {x, y});
        }
    }

    @Test public void moveWasdFloatingOriginAndForwardAutoSprintHysteresis() {
        RecordingSink sink = new RecordingSink();
        PadHeldInputs held = new PadHeldInputs(sink);
        PadTouchZoneHandler.AimForwarder aim = new PadTouchZoneHandler.AimForwarder();
        PadTouchZone zone = new PadTouchZone("m1", PadTouchZone.Kind.MOVE_WASD, 0f, 0f, 0.5f, 1f);
        zone.autoSprint = true;
        zone.setSprintThreshold(0.85f);
        PadTouchZoneHandler h = new PadTouchZoneHandler(zone, held, aim, 1);

        float travel = PadTouchZoneHandler.defaultTravelRadius(800f, 720f, 2f);
        // Origin spawns right at initial touch (300, 400); no key emitted until deadzone exceeded.
        h.down(0, 300f, 400f, 300f, 400f, 800f, 720f, travel, 1_000L);
        assertFalse(Boolean.TRUE.equals(sink.keys.get(0x57))); // W

        // Full push forward (upwards on screen: dy negative) engages W + VK_LSHIFT.
        h.move(0, 300f, 250f, 300f, 250f, 1_020_000_000L, 2f);
        assertTrue(Boolean.TRUE.equals(sink.keys.get(0x57)));
        assertTrue(Boolean.TRUE.equals(sink.keys.get(PadTouchZoneHandler.VK_LSHIFT)));
        assertTrue(h.isSprinting());

        // Slight pullback inside hysteresis band keeps sprint engaged (threshold 0.85 - 0.08 = 0.77).
        h.move(0, 300f, 400f - travel * 0.80f, 300f, 400f - travel * 0.80f, 1_040_000_000L, 2f);
        assertTrue(h.isSprinting());

        // Drag straight sideways beyond release arc stops auto-sprint while still strafing.
        h.move(0, 300f + travel * 0.90f, 400f, 300f + travel * 0.90f, 400f, 1_060_000_000L, 2f);
        assertFalse(h.isSprinting());
        assertFalse(Boolean.TRUE.equals(sink.keys.get(PadTouchZoneHandler.VK_LSHIFT)));
        assertTrue(Boolean.TRUE.equals(sink.keys.get(0x44))); // D

        h.up(0, 1_080L);
        assertFalse(held.isKeyHeld(0x57));
        assertFalse(held.isKeyHeld(0x44));
        assertFalse(held.isKeyHeld(PadTouchZoneHandler.VK_LSHIFT));
    }

    @Test public void heldInputsRefcountAcrossZoneAndButtonAvoidsStuckOrPrematureRelease() {
        RecordingSink sink = new RecordingSink();
        PadHeldInputs held = new PadHeldInputs(sink);
        held.key(0x57, true);
        held.key(0x57, true);
        int transitionsBeforeFirstUp = sink.keyTransitions;
        held.key(0x57, false);
        assertTrue("Still held while refcount == 1", held.isKeyHeld(0x57));
        assertEquals("No premature host release when second source still holds", transitionsBeforeFirstUp, sink.keyTransitions);

        held.key(0x57, false);
        assertFalse(held.isKeyHeld(0x57));
        assertEquals(transitionsBeforeFirstUp + 1, sink.keyTransitions);
    }

    @Test public void lookMouseRespectsInvertYTapClickAndTwoSlotAimHandoffZeroJump() {
        RecordingSink sink = new RecordingSink();
        PadTouchZoneHandler.AimForwarder aim = new PadTouchZoneHandler.AimForwarder();
        aim.setSinks(sink, sink);
        PadTouchZone zone = new PadTouchZone("l1", PadTouchZone.Kind.LOOK_MOUSE, 0.5f, 0f, 1f, 1f);
        zone.invertY = true;
        zone.setSensitivityPercent(200);
        zone.tapAction = PadTouchZone.TapAction.LEFT_CLICK;
        PadTouchZoneHandler h = new PadTouchZoneHandler(zone, new PadHeldInputs(sink), aim, 1);
        h.setSinks(sink, sink);

        float travel = PadTouchZoneHandler.defaultTravelRadius(800f, 720f, 2f);
        // Quick tap emits tap callback cleanly.
        h.down(0, 900f, 360f, 900f, 360f, 800f, 720f, travel, 100L);
        h.up(0, 140L);
        assertEquals(1, sink.taps.size());
        assertEquals(Integer.valueOf(MouseButtonPacket.BUTTON_LEFT), sink.taps.get(0));

        // Slot 1 (Look zone) starts at (900, 360) and drags (+20, +10) -> with invertY=true, dy < 0.
        h.down(0, 900f, 360f, 900f, 360f, 800f, 720f, travel, 200L);
        h.move(0, 920f, 370f, 920f, 370f, 210_000_000L, 2f);
        assertFalse(sink.moves.isEmpty());
        int[] firstDelta = sink.moves.get(sink.moves.size() - 1);
        assertTrue("dx positive", firstDelta[0] > 0);
        assertTrue("dy inverted negative on downwards drag", firstDelta[1] < 0);

        // Slot 2 (Fire button drag-aim) engages simultaneously far away at (1400, 500) -> NO jump!
        int beforeFireMoves = sink.moves.size();
        aim.begin(2, 1400f, 500f);
        assertEquals("Begin on second slot must emit zero jump delta", beforeFireMoves, sink.moves.size());
        assertEquals(2, aim.activeCount());

        // Move slot 2 by (+10, 0), then lift slot 1 -> remaining slot 2 continues cleanly without jumping.
        aim.move(2, 1410f, 500f, 220_000_000L, 2f);
        h.up(0, 225L);
        assertEquals(1, aim.activeCount());
        int countAfterLift = sink.moves.size();
        aim.move(2, 1420f, 500f, 235_000_000L, 2f);
        assertTrue("Remaining finger keeps emitting clean incremental deltas", sink.moves.size() > countAfterLift);
        assertTrue(sink.moves.get(sink.moves.size() - 1)[0] > 0);
        assertTrue(Math.abs(sink.moves.get(sink.moves.size() - 1)[0]) < 150);
        aim.end(2);
        assertEquals(0, aim.activeCount());
    }

    @Test public void lookStickDrivesAnalogStickAndDecaysAfterRelease() {
        RecordingSink sink = new RecordingSink();
        PadTouchZoneHandler.AimForwarder aim = new PadTouchZoneHandler.AimForwarder();
        aim.setSinks(sink, sink);
        PadTouchZone zone = new PadTouchZone("ls", PadTouchZone.Kind.LOOK_STICK, 0.5f, 0f, 1f, 1f);
        PadTouchZoneHandler h = new PadTouchZoneHandler(zone, new PadHeldInputs(sink), aim, 1);
        h.setSinks(sink, sink);

        float travel = PadTouchZoneHandler.defaultTravelRadius(800f, 720f, 2f);
        h.down(0, 900f, 360f, 900f, 360f, 800f, 720f, travel, 100L);
        h.move(0, 940f, 360f, 940f, 360f, 120_000_000L, 2f);
        h.move(0, 980f, 360f, 980f, 360f, 136_000_000L, 2f);
        assertTrue(sink.lastStickX > 0f);
        h.up(0, 140L);
        assertEquals(0f, h.stickX(), 1e-4f);
        assertEquals(0f, h.stickY(), 1e-4f);
        assertTrue(aim.isDecaying());
        aim.tickDecay(500_000_000L);
        assertFalse(aim.isDecaying());
        assertEquals(0f, sink.lastStickX, 0f);
        assertEquals(0f, sink.lastStickY, 0f);
    }

    @Test public void moveZoneDoesNotOverwriteLookStickSinkAndAimCancelZeroesImmediately() {
        RecordingSink lookSink = new RecordingSink();
        RecordingSink moveSink = new RecordingSink();
        PadTouchZoneHandler.AimForwarder aim = new PadTouchZoneHandler.AimForwarder();
        PadTouchZone lookZone = new PadTouchZone("ls", PadTouchZone.Kind.LOOK_STICK, 0.5f, 0f, 1f, 1f);
        PadTouchZoneHandler look = new PadTouchZoneHandler(lookZone, new PadHeldInputs(lookSink), aim, 1);
        look.setSinks(lookSink, lookSink);

        PadTouchZone moveZone = new PadTouchZone("ms", PadTouchZone.Kind.MOVE_STICK, 0f, 0f, 0.5f, 1f);
        PadTouchZoneHandler move = new PadTouchZoneHandler(moveZone, new PadHeldInputs(moveSink), aim, 2);
        move.setSinks(null, moveSink);

        float travel = PadTouchZoneHandler.defaultTravelRadius(800f, 720f, 2f);
        aim.begin(99, 100f, 100f);
        aim.move(99, 130f, 100f, 120_000_000L, 2f);
        aim.move(99, 190f, 100f, 136_000_000L, 2f);
        assertTrue(lookSink.lastStickRight);
        assertTrue("LOOK_STICK sink must remain untouched after MOVE_STICK setSinks", lookSink.lastStickX > 0f);
        assertEquals("MOVE_STICK sink must not receive right-stick look output", 0f, moveSink.lastStickX, 0f);

        aim.cancel(99);
        assertFalse(aim.isDecaying());
        assertEquals(0, aim.activeCount());
        assertEquals(0f, lookSink.lastStickX, 0f);
        assertEquals(0f, lookSink.lastStickY, 0f);
        move.down(0, 100f, 300f, 100f, 300f, 800f, 720f, travel, 200L);
        move.release();
    }

    @Test
    public void historicalSamplesSkipMoveAndAccumulateAimBeforeFinalEmit() {
        RecordingSink sink = new RecordingSink();
        PadTouchZoneHandler.AimForwarder aim = new PadTouchZoneHandler.AimForwarder();
        aim.setSinks(sink, sink);
        PadTouchZone lookZone = new PadTouchZone("look", PadTouchZone.Kind.LOOK_MOUSE, 0.5f, 0f, 1f, 1f);
        PadTouchZoneHandler look = new PadTouchZoneHandler(lookZone, new PadHeldInputs(sink), aim, 1);
        look.setSinks(sink, sink);
        float travel = PadTouchZoneHandler.defaultTravelRadius(800f, 720f, 2f);

        look.down(0, 1000f, 360f, 1000f, 360f, 800f, 720f, travel, 100L);
        sink.moves.clear();
        // Two historical samples followed by the final sample must coalesce into one mouse move emit.
        look.move(0, 1020f, 360f, 1020f, 360f, 108_000_000L, 2f, true);
        look.move(0, 1040f, 360f, 1040f, 360f, 116_000_000L, 2f, true);
        assertEquals("Historical look samples must not emit intermediate moves", 0, sink.moves.size());
        look.move(0, 1060f, 360f, 1060f, 360f, 124_000_000L, 2f, false);
        assertEquals("Final sample emits coalesced mouse move", 1, sink.moves.size());
        assertTrue(sink.moves.get(0)[0] > 0);
        look.up(0, 130L);

        PadTouchZone moveZone = new PadTouchZone("mv", PadTouchZone.Kind.MOVE_STICK, 0f, 0f, 0.5f, 1f);
        PadTouchZoneHandler move = new PadTouchZoneHandler(moveZone, new PadHeldInputs(sink), aim, 2);
        move.setSinks(null, sink);
        move.down(1, 200f, 360f, 200f, 360f, 800f, 720f, travel, 200L);
        float beforeX = move.stickX();
        move.move(1, 300f, 360f, 300f, 360f, 210_000_000L, 2f, true);
        assertEquals("Historical sample on MOVE_STICK must be ignored", beforeX, move.stickX(), 0f);
        move.release();
    }

    @Test
    public void stationaryDragAimButtonDoesNotSnapLookStickAndHistoricalStickCoalesces() {
        RecordingSink sink = new RecordingSink();
        PadTouchZoneHandler.AimForwarder aim = new PadTouchZoneHandler.AimForwarder();
        aim.setSinks(sink, sink);
        PadTouchZone lookZone = new PadTouchZone("ls", PadTouchZone.Kind.LOOK_STICK, 0.5f, 0f, 1f, 1f);
        PadTouchZoneHandler look = new PadTouchZoneHandler(lookZone, new PadHeldInputs(sink), aim, 1);
        look.setSinks(sink, sink);

        float travel = PadTouchZoneHandler.defaultTravelRadius(800f, 720f, 2f);
        look.down(0, 900f, 360f, 900f, 360f, 800f, 720f, travel, 100L);
        look.move(0, 940f, 360f, 940f, 360f, 116_000_000L, 2f, false);
        look.move(0, 980f, 360f, 980f, 360f, 132_000_000L, 2f, false);
        float aimedX = sink.lastStickX;
        assertTrue("LOOK_STICK must be deflected right", aimedX > 0f);

        // Engage stationary dragAim button in slot 2 while finger 1 aims.
        assertTrue(aim.begin(2, 1400f, 500f));
        int eventsBefore = sink.stickEvents.size();
        assertFalse("Zero-delta non-historical move must not emit",
                aim.move(2, 1400f, 500f, 148_000_000L, 2f, false));
        assertFalse("Non-finite coordinate must not emit or snap stick",
                aim.move(2, Float.NaN, 500f, 156_000_000L, 2f, false));
        assertEquals("Stationary dragAim button must never snap LOOK_STICK to center",
                eventsBefore, sink.stickEvents.size());
        assertEquals(aimedX, sink.lastStickX, 0f);

        // Historical non-zero stick samples coalesce and flush on final zero-delta non-historical sample.
        assertTrue(aim.move(2, 1430f, 500f, 164_000_000L, 2f, true));
        assertTrue(aim.move(2, 1460f, 500f, 172_000_000L, 2f, true));
        assertEquals("Historical stick samples wait for non-historical flush", eventsBefore, sink.stickEvents.size());
        assertTrue("Final same-coord sample flushes coalesced stick motion",
                aim.move(2, 1460f, 500f, 180_000_000L, 2f, false));
        assertEquals("but the other finger's part of the event may still come", eventsBefore, sink.stickEvents.size());
        look.move(0, 980f, 360f, 980f, 360f, 180_000_000L, 2f, false);
        assertEquals(eventsBefore + 1, sink.stickEvents.size());
        assertTrue(sink.lastStickX > 0f);

        // Subsequent zero-delta sample without pending historical motion does not re-emit.
        assertFalse(aim.move(2, 1460f, 500f, 188_000_000L, 2f, false));
        assertEquals(eventsBefore + 1, sink.stickEvents.size());
        aim.cancelAll();
    }

    @Test
    public void lookStickDecaysWhenFingerPausesStationaryWithoutLifting() {
        RecordingSink sink = new RecordingSink();
        PadTouchZoneHandler.AimForwarder aim = new PadTouchZoneHandler.AimForwarder();
        aim.setSinks(sink, sink);
        PadTouchZone zone = new PadTouchZone("ls", PadTouchZone.Kind.LOOK_STICK, 0.5f, 0f, 1f, 1f);
        PadTouchZoneHandler h = new PadTouchZoneHandler(zone, new PadHeldInputs(sink), aim, 1);
        h.setSinks(sink, sink);

        float travel = PadTouchZoneHandler.defaultTravelRadius(800f, 720f, 2f);
        h.down(0, 900f, 360f, 900f, 360f, 800f, 720f, travel, 100L);
        h.move(0, 940f, 360f, 940f, 360f, 116_000_000L, 2f, false);
        h.move(0, 980f, 360f, 980f, 360f, 132_000_000L, 2f, false);
        float peakX = sink.lastStickX;
        assertTrue("LOOK_STICK must deflect right during drag", peakX > 0f);

        // Finger pauses without lifting: the camera finishes the swipe's turn, then the stick eases to the center.
        assertTrue("The turn is not over with the last report", aim.tickDecay(20_000_000L));
        assertTrue(sink.lastStickX > 0f);
        assertFalse(aim.tickDecay(200_000_000L));
        assertTrue("Finger remains active after pausing", h.isActive());
        assertEquals(0f, sink.lastStickX, 0f);
        assertEquals(0f, sink.lastStickY, 0f);

        // Resuming drag with the same finger deflects the camera again cleanly.
        h.move(0, 940f, 360f, 940f, 360f, 400_000_000L, 2f, false);
        h.move(0, 900f, 360f, 900f, 360f, 416_000_000L, 2f, false);
        assertTrue("Resuming drag left deflects stick negative", sink.lastStickX < 0f);
        h.up(0, 420L);
    }

    /** Every Look (Stick) zone pushes a stick of its own in the report, so one that hands over must let go first. */
    @Test
    public void aSecondLookStickZoneLetsTheFirstOnesStickGo() {
        RecordingSink firstSink = new RecordingSink(), secondSink = new RecordingSink();
        PadTouchZoneHandler.AimForwarder aim = new PadTouchZoneHandler.AimForwarder();
        PadTouchZoneHandler first = new PadTouchZoneHandler(
                new PadTouchZone("a", PadTouchZone.Kind.LOOK_STICK, 0f, 0f, 0.5f, 1f), new PadHeldInputs(firstSink), aim, 1);
        PadTouchZoneHandler second = new PadTouchZoneHandler(
                new PadTouchZone("b", PadTouchZone.Kind.LOOK_STICK, 0.5f, 0f, 1f, 1f), new PadHeldInputs(secondSink), aim, 2);
        first.setSinks(null, firstSink);
        second.setSinks(null, secondSink);

        first.down(0, 100f, 360f, 100f, 360f, 800f, 720f, 100f, 100L);
        first.move(0, 200f, 360f, 200f, 360f, 108_000_000L, 2f);
        first.move(0, 300f, 360f, 300f, 360f, 116_000_000L, 2f);
        first.up(0, 117L);
        assertTrue("The swipe still turns", firstSink.lastStickX > 0f && aim.isDecaying());

        second.down(1, 100f, 360f, 900f, 360f, 800f, 720f, 100f, 130L);
        assertEquals(0f, firstSink.lastStickX, 0f);
        assertFalse(aim.tickDecay(300_000_000L));
        assertEquals(0f, secondSink.lastStickX, 0f);
        second.up(1, 500L);
    }

    /** Hiding another button cancels its touch; that must not cut short a swipe it had no part in. */
    @Test
    public void cancellingAnotherControlLeavesTheTurnAlone() {
        RecordingSink sink = new RecordingSink();
        PadTouchZoneHandler.AimForwarder aim = new PadTouchZoneHandler.AimForwarder();
        aim.setSinks(sink, sink);
        aim.reconfigure(null, 100, false, true);
        aim.begin(1, 100f, 100f);
        aim.move(1, 200f, 100f, 108_000_000L, 2f);
        aim.move(1, 300f, 100f, 116_000_000L, 2f);
        assertTrue(aim.end(1));
        aim.cancel(2);
        assertTrue(aim.isDecaying());
        aim.cancel(1);
        assertFalse(aim.isDecaying());
        assertEquals(0f, sink.lastStickX, 0f);
    }

    /** An aim whose camera stick {@code sink} records, at 100 % and without a curve. */
    private static PadTouchZoneHandler.AimForwarder stickAim(RecordingSink sink) {
        PadTouchZoneHandler.AimForwarder aim = new PadTouchZoneHandler.AimForwarder();
        aim.setSinks(sink, sink);
        aim.reconfigure(null, 100, false, true);
        return aim;
    }

    private static PadTouchZoneHandler lookStick(RecordingSink sink, PadTouchZoneHandler.AimForwarder aim) {
        PadTouchZoneHandler look = new PadTouchZoneHandler(
                new PadTouchZone("ls", PadTouchZone.Kind.LOOK_STICK, 0.5f, 0f, 1f, 1f), new PadHeldInputs(sink), aim, 1);
        look.setSinks(sink, sink);
        return look;
    }

    /** Ticks a millisecond at a time and returns how long the stick stayed pushed. */
    private static int coast(PadTouchZoneHandler.AimForwarder aim) {
        int ms = 0;
        while (ms < 1000 && aim.tickDecay(1_000_000L)) ms++;
        return ms;
    }

    /** A flick of 160 dp in 32 ms on the Look zone that starts at {@code ms}, lifted at its end. */
    private static void flick(PadTouchZoneHandler look, long ms) {
        look.down(0, 900f, 360f, 900f, 360f, 800f, 720f, 100f, ms);
        for (int i = 1; i <= 4; i++) {
            look.move(0, 900f + 80 * i, 360f, 900f + 80 * i, 360f, (ms + 8 * i) * 1_000_000L, 2f);
        }
        look.up(0, ms + 32);
    }

    /** Nightjar #497: landing again on the Look zone stops the last flick, also with a finger held on Fire. */
    @Test
    public void landingOnLookAgainStopsTheFlickWhileFireIsHeld() {
        for (boolean trembling : new boolean[] {false, true}) {
            RecordingSink sink = new RecordingSink();
            PadTouchZoneHandler.AimForwarder aim = stickAim(sink);
            PadTouchZoneHandler look = lookStick(sink, aim);
            assertTrue(aim.begin(2, 1400f, 500f));
            flick(look, 100);
            aim.tickDecay(8_000_000L);
            // A thumb that holds a button is never quite still.
            if (trembling) aim.move(2, 1400.5f, 500f, 140_000_000L, 2f);
            assertTrue("The flick still turns", sink.lastStickX > .9f);

            look.down(0, 900f, 360f, 900f, 360f, 800f, 720f, 100f, 141L);
            int after = coast(aim);
            assertTrue("The new touch catches the camera, " + after + " ms, trembling " + trembling, after < 60);
            assertEquals(0f, sink.lastStickX, 0f);
            assertEquals("Both fingers still aim", 2, aim.activeCount());
            aim.cancelAll();
        }
    }

    /** A touch taken away takes what it left of its flick along, also while another finger stays down. */
    @Test
    public void cancellingLookStopsItsFlickWhileFireIsHeld() {
        RecordingSink sink = new RecordingSink();
        PadTouchZoneHandler.AimForwarder aim = stickAim(sink);
        PadTouchZoneHandler look = lookStick(sink, aim);
        assertTrue(aim.begin(2, 1400f, 500f));
        flick(look, 100);
        look.release();
        int after = coast(aim);
        assertTrue("Only the easing off is left: " + after + " ms", after < 60);
        assertEquals(1, aim.activeCount());
    }

    /**
     * Three touch events move both fingers, and their controls report each one after the other. Returns where the
     * stick was sent, which is once for each event.
     */
    private static List<float[]> moveBoth(boolean lookFirst, float look, float fire, int batch) {
        RecordingSink sink = new RecordingSink();
        PadTouchZoneHandler.AimForwarder aim = stickAim(sink);
        aim.begin(1, 0f, 0f);
        aim.begin(2, 0f, 0f);
        for (int event = 0; event < 3; event++) {
            for (int finger = 0; finger < 2; finger++) {
                boolean isLook = lookFirst == (finger == 0);
                for (int i = 1; i <= batch; i++) {
                    float at = event + i / (float) batch;
                    aim.move(isLook ? 1 : 2, at * (isLook ? look : fire) * 2f, 0f,
                            100_000_000L + (long) (at * 16_000_000L), 2f, i < batch);
                }
                assertEquals("The stick waits for both fingers' part of an event",
                        event + finger, sink.stickEvents.size());
            }
        }
        return sink.stickEvents;
    }

    private static void assertNeutral(String what, List<float[]> sent) {
        for (float[] at : sent) {
            assertEquals(what, 0f, at[0], 1e-4f);
            assertEquals(what, 0f, at[1], 0f);
        }
    }

    @Test
    public void movementsOfOneTouchEventAddUpBeforeTheyTurnTheCamera() {
        for (int batch : new int[] {1, 4}) {
            String what = " in batches of " + batch;
            assertNeutral("Opposite movements cancel out" + what, moveBoth(true, 8f, -8f, batch));
            assertNeutral("whoever reports first" + what, moveBoth(false, 8f, -8f, batch));
            for (float[] dp : new float[][] {{8, -5}, {-3, 2}, {2, 1}, {40, -1}}) {
                List<float[]> sent = moveBoth(true, dp[0], dp[1], batch);
                List<float[]> other = moveBoth(false, dp[0], dp[1], batch);
                for (int event = 0; event < 3; event++) {
                    float turn = sent.get(event)[0];
                    assertEquals("The order makes no difference at " + dp[0] + " and " + dp[1] + what,
                            turn, other.get(event)[0], 1e-4f);
                    assertEquals("and the greater movement wins" + what,
                            Math.signum(dp[0] + dp[1]), Math.signum(turn), 0f);
                }
            }
        }
    }

    /** Before Android 14 two events can carry the same millisecond, and each still waits for both fingers. */
    @Test
    public void twoTouchEventsOfTheSameMillisecondAreStillTwo() {
        RecordingSink sink = new RecordingSink();
        PadTouchZoneHandler.AimForwarder aim = stickAim(sink);
        aim.begin(1, 0f, 0f);
        aim.begin(2, 0f, 0f);
        for (int event = 1; event <= 4; event++) {
            long time = 100_000_000L + event / 3 * 8_000_000L;
            aim.move(1, 16f * event, 0f, time, 2f);
            aim.move(2, -16f * event, 0f, time, 2f);
        }
        assertEquals(4, sink.stickEvents.size());
        assertNeutral("Opposite movements cancel out", sink.stickEvents);
    }

    /** What a finger reported while it aimed alone is no part of the events for both, even in the same millisecond. */
    @Test
    public void aFingerThatJoinsWithinAMillisecondIsWaitedFor() {
        for (int variant = 0; variant < 8; variant++) {
            boolean moved = (variant & 1) != 0, toldOfLanding = (variant & 2) != 0, newFirst = (variant & 4) == 0;
            String what = "moved before " + moved + ", told of landing " + toldOfLanding + ", new first " + newFirst;
            RecordingSink sink = new RecordingSink();
            PadTouchZoneHandler.AimForwarder aim = stickAim(sink);
            long time = 100_000_000L;
            float from = moved ? 4f : 0f;
            aim.begin(1, 0f, 0f);
            aim.move(1, from, 0f, time, 2f);
            aim.begin(2, 0f, 0f);
            // Android tells the first finger's control of the landing as of a move, though its finger rests.
            if (toldOfLanding) aim.move(1, from, 0f, time, 2f);
            int sent = sink.stickEvents.size();
            for (int event = 1; event <= 2; event++) {
                for (boolean isNew : new boolean[] {newFirst, !newFirst}) {
                    assertEquals("No push of one finger alone, " + what, sent, sink.stickEvents.size());
                    aim.move(isNew ? 2 : 1, isNew ? -16f * event : from + 16f * event, 0f, time, 2f);
                }
                assertEquals("One for both, " + what, ++sent, sink.stickEvents.size());
            }
            if (!moved) assertNeutral("Opposite movements cancel out, " + what, sink.stickEvents);
        }
    }

    /** What one finger moved goes out without the other one's report once that cannot or did not come. */
    @Test
    public void aMovementDoesNotWaitForAFingerThatReportsNothing() {
        for (String end : new String[] {"tick", "lift", "cancel"}) {
            RecordingSink sink = new RecordingSink();
            PadTouchZoneHandler.AimForwarder aim = stickAim(sink);
            int[] ticker = {0};
            aim.setTicker(() -> ticker[0]++);
            aim.begin(1, 0f, 0f);
            aim.begin(2, 0f, 0f);
            aim.move(1, 60f, 0f, 100_000_000L, 2f);
            assertEquals(0, sink.stickEvents.size());
            assertEquals("The next tick is on its way", 1, ticker[0]);
            if (end.equals("tick")) assertTrue(aim.tickDecay(8_000_000L));
            else if (end.equals("lift")) aim.end(2);
            else aim.cancel(2);
            assertEquals(end, 1, sink.stickEvents.size());
            assertTrue(end, sink.lastStickX > .9f);
            aim.cancelAll();
            assertEquals(end, 0f, sink.lastStickX, 0f);
        }
    }

    /**
     * Input taken away in the middle of an event that came late, after a pause without a tick: the turn is over by
     * then, but the push was the last the game heard of it.
     */
    @Test
    public void cancellingHalfwayThroughAnEventCentersTheStick() {
        RecordingSink sink = new RecordingSink();
        PadTouchZoneHandler.AimForwarder aim = stickAim(sink);
        aim.begin(1, 0f, 0f);
        aim.move(1, 16f, 0f, 100_000_000L, 2f);
        aim.move(1, 32f, 0f, 108_000_000L, 2f);
        assertTrue(sink.lastStickX > .9f);
        aim.begin(2, 0f, 0f);
        aim.move(1, 32.1f, 0f, 400_000_000L, 2f);
        assertTrue("Still what was sent last", sink.lastStickX > .9f);
        aim.cancelAll();
        assertEquals(0f, sink.lastStickX, 0f);
    }

    /** What a swipe at 240 Hz leaves to turn once its finger lifts, with the reports handed over {@code batch} at a time. */
    private static int leftOver(int batch) {
        RecordingSink sink = new RecordingSink();
        PadTouchZoneHandler.AimForwarder aim = stickAim(sink);
        aim.begin(1, 0f, 0f);
        for (int i = batch; i <= 16; i += batch) {
            // The camera turned while the reports were still on their way.
            for (int waited = 0; waited < batch; waited++) aim.tickDecay(4_000_000L);
            for (int sample = i - batch + 1; sample <= i; sample++) {
                aim.move(1, sample * 5f, 0f, 100_000_000L + sample * 4_000_000L, 2f, sample < i);
            }
        }
        aim.end(1);
        return coast(aim);
    }

    /** Time the camera has turned already must not be charged again for the reports a batch brings afterwards. */
    @Test
    public void aBatchOfReportsOwesTheSameTurnAsTheReportsOneByOne() {
        int single = leftOver(1);
        assertTrue("The swipe outruns the stick: " + single + " ms", single > 40);
        for (int batch : new int[] {2, 4}) {
            int batched = leftOver(batch);
            assertEquals("In batches of " + batch + " the turn goes on as long: " + batched + " and " + single,
                    single, batched, single * .15f);
        }
    }
}

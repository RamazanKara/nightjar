/** Jetpack can deliver capability changes before or after a session end. */
package com.limelight.binding.input.pad;

import org.junit.Test;

import static com.limelight.binding.input.pad.CoverRearm.Status.*;
import static org.junit.Assert.*;

public class CoverRearmTest {
    @Test public void revocationStaysLatchedInEitherCallbackOrderUntilManualRetry() {
        for (boolean endFirst : new boolean[]{true, false}) {
            CoverRearm gate = new CoverRearm();
            gate.status(ACTIVE);
            if (endFirst) gate.ended();
            gate.status(AVAILABLE);
            if (!endFirst) gate.ended();
            assertTrue(gate.blocked());
            for (int i = 0; i < 3; i++) {
                gate.status(ACTIVE);
                gate.status(UNKNOWN);
                gate.ended();
                gate.status(AVAILABLE);
                assertTrue(gate.blocked());
            }
            gate.reset();
            assertFalse(gate.blocked());
        }
    }

    @Test public void foldThenUnfoldRearmsExactlyOnceRegardlessOfEndTiming() {
        for (int timing = 0; timing < 3; timing++) {
            CoverRearm gate = new CoverRearm();
            gate.status(ACTIVE);
            if (timing == 0) gate.ended();
            gate.status(UNAVAILABLE);
            if (timing == 1) gate.ended();
            if (timing != 2) assertTrue(gate.blocked());
            gate.status(AVAILABLE);
            if (timing == 2) gate.ended();
            assertFalse(gate.blocked());
            gate.reset();
            gate.status(ACTIVE);
            gate.ended();
            gate.status(AVAILABLE);
            assertTrue(gate.blocked());
        }
    }
}

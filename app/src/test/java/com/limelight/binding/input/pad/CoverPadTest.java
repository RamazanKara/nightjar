/** Rear touch geometry, layout compatibility and ownership across disconnection. */
package com.limelight.binding.input.pad;

import com.limelight.binding.input.pad.PadCustomButton.GamepadInput;

import org.junit.Test;

import static org.junit.Assert.*;

public class CoverPadTest {
    @Test public void rightIndexStaysRightInEveryPairOfRotations() {
        // Natural rear positions seen from behind for a finger at top right in front coordinates.
        float[][] rear = {{.25f, .25f}, {.25f, .75f}, {.75f, .75f}, {.75f, .25f}};
        for (int front = 0; front < 4; front++) {
            float x = rear[front][0], y = rear[front][1];
            for (int back = 0; back < 4; back++) {
                int r = front + back;
                assertEquals(.75f, CoverPad.x(x, y, r), 0);
                assertEquals(.25f, CoverPad.y(x, y, r), 0);
                float next = y;
                y = 1 - x;
                x = next;
            }
        }
    }

    @Test public void defaultsAndIndependentRelease() {
        CoverPad pad = new CoverPad(null);
        for (int i = 0; i < 4; i++) assertEquals(i, pad.down(20 + i, CoverPad.centerX(i), CoverPad.centerY(i), false));
        assertEquals(255, pad.trigger(GamepadInput.LT));
        assertEquals(255, pad.trigger(GamepadInput.RT));
        assertEquals(GamepadInput.LB.buttonFlag | GamepadInput.RB.buttonFlag, pad.buttons());
        pad.up(21);
        pad.up(22);
        assertEquals(0, pad.trigger(GamepadInput.RT));
        assertEquals(255, pad.trigger(GamepadInput.LT));
        assertEquals(GamepadInput.RB.buttonFlag, pad.buttons());
        assertTrue(pad.clear());
        assertFalse("a late detach cannot release a newer session", pad.clear());
        pad.move(20, .1f, false);
        assertEquals(0, pad.trigger(GamepadInput.LT));
        assertEquals(0, pad.buttons());
    }

    @Test public void slideOwnsItsOriginalTriggerAndPalmCannotReenter() {
        CoverPad pad = new CoverPad(null);
        assertEquals(-1, pad.down(1, .2f, .2f, true));
        assertEquals(0, pad.down(2, .2f, .4f, false));
        assertEquals(-1, pad.down(3, .2f, .2f, false));
        pad.move(2, .25f, false);
        assertEquals(128, pad.trigger(GamepadInput.LT));
        pad.move(2, .8f, false);
        assertEquals(255, pad.trigger(GamepadInput.LT));
        assertEquals(0, pad.buttons());
        pad.move(2, .8f, true);
        pad.move(2, .25f, false);
        assertEquals(0, pad.trigger(GamepadInput.LT));
    }

    @Test public void studioRoundTripPreservesDeadMarginAndDuplicateBindings() {
        CoverPad original = new CoverPad(null);
        original.zones[0].setScale(.5f);
        original.zones[0].setGamepadInput(GamepadInput.RB);
        CoverPad pad = new CoverPad(original.layout.serialize());
        assertEquals(-1, pad.down(5, .01f, .25f, false));
        assertEquals(0, pad.down(5, .25f, .25f, false));
        assertEquals(GamepadInput.RB.buttonFlag, pad.buttons());
        pad.down(6, .75f, .75f, false);
        pad.up(5);
        assertEquals(GamepadInput.RB.buttonFlag, pad.buttons());
        pad.up(6);
        assertEquals(0, pad.buttons());
    }
}

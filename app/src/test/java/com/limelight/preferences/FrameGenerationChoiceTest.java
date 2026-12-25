/** Which values of "Frame generation on this device" a device is offered, and how stored ones read back. */
package com.limelight.preferences;

import static org.junit.Assert.assertEquals;
import static org.junit.Assert.assertFalse;
import static org.junit.Assert.assertThrows;
import static org.junit.Assert.assertTrue;

import org.junit.Test;

import java.util.Arrays;

public class FrameGenerationChoiceTest {
    @Test
    public void theChipsOwnSearchIsOfferedWhereTheChipMayHaveOne() {
        assertEquals(Arrays.asList(FrameGenerationChoice.OFF, FrameGenerationChoice.AUTOMATIC, FrameGenerationChoice.OWN),
                FrameGenerationChoice.offered("Mali-G715", FrameGenerationChoice.OFF));
        // Chosen elsewhere, on this device or in a profile from another one: stays listed.
        for (String chip : new String[] {"Adreno (TM) 740", "", null}) {
            assertEquals(Arrays.asList(FrameGenerationChoice.values()),
                    FrameGenerationChoice.offered(chip, FrameGenerationChoice.OWN));
        }
        assertEquals(Arrays.asList(FrameGenerationChoice.values()),
                FrameGenerationChoice.offered("Mali-G715", FrameGenerationChoice.CHIP));
        // A game or PC that follows the settings.
        assertEquals(3, FrameGenerationChoice.offered("PowerVR", null).size());
    }

    @Test
    public void storedValuesReadBackAndUnknownOnesAreOff() {
        for (FrameGenerationChoice choice : FrameGenerationChoice.values()) {
            assertEquals(choice, FrameGenerationChoice.fromPreference(choice.value));
            assertEquals(choice != FrameGenerationChoice.OFF, choice.on());
        }
        assertEquals(FrameGenerationChoice.OFF, FrameGenerationChoice.fromPreference("true"));
        assertFalse(FrameGenerationChoice.fromPreference(null).on());
        assertTrue(FrameGenerationChoice.require("own").on());
    }

    @Test
    public void theNativeSideGetsItsOwnNumbers() {
        assertEquals(0, FrameGenerationChoice.AUTOMATIC.method());
        assertEquals(1, FrameGenerationChoice.OWN.method());
        assertEquals(2, FrameGenerationChoice.CHIP.method());
        assertThrows(IllegalStateException.class, FrameGenerationChoice.OFF::method);
    }
}

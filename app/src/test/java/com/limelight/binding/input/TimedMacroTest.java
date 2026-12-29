/** Round trips, bounds and device-local triggers for timed shortcuts. */
package com.limelight.binding.input;

import android.app.Application;

import org.junit.Test;
import org.junit.runner.RunWith;
import org.robolectric.RobolectricTestRunner;
import org.robolectric.RuntimeEnvironment;
import org.robolectric.annotation.Config;

import java.util.List;

import static org.junit.Assert.*;

@RunWith(RobolectricTestRunner.class)
@Config(sdk = 29, application = Application.class,
        shadows = com.limelight.PcViewLifecycleTest.NoNativeMoonBridge.class,
        instrumentedPackages = "com.limelight.nvstream.jni")
public class TimedMacroTest {
    private static final String FILE = """
            {"version":1,"data":[{"id":"old","name":"Old","keys":["A"]},
            {"id":"copy","name":"Copy","steps":[{"keys":["C","CTRL"],"delay_ms":100},
            {"keys":["CTRL","V"],"hold_ms":50}]}]}
            """;

    @Test public void keysAndStepsRoundTripWithoutChangingOldChords() {
        String encoded = KeyboardShortcuts.encode(KeyboardShortcuts.parse(FILE));
        List<KeyboardShortcuts.Shortcut> saved = KeyboardShortcuts.parse(encoded);
        assertNull(saved.get(0).macro);
        assertEquals("A", saved.get(0).summary());
        assertEquals("CTRL + C → 100 ms → CTRL + V (50 ms)", saved.get(1).summary());
        assertEquals(190, saved.get(1).macro.deadline(3));
        assertEquals(encoded, KeyboardShortcuts.encode(saved));
    }

    @Test public void invalidSequencesAreNotPartiallyImported() {
        for (String invalid : new String[] {FILE.replace("100", "10001"), FILE.replace("50", "9"),
                FILE.replace("50", "5001"), FILE.replace("\"V\"", "\"CTRL_LEFT\""),
                FILE.replace("\"steps\"", "\"keys\":[\"X\"],\"steps\""), FILE.replace("\"C\"", "\"UNKNOWN\"")}) {
            assertThrows(IllegalArgumentException.class, () -> KeyboardShortcuts.parse(invalid));
        }
    }

    @Test public void comboAndWheelKeepTheWholeMacroAndRejectAnImportedReplacement() {
        Application app = RuntimeEnvironment.getApplication();
        List<KeyboardShortcuts.Shortcut> saved = KeyboardShortcuts.parse(FILE);
        KeyboardShortcuts.save(app, saved);
        assertTrue(PadShortcuts.assign(app, "copy", 0));
        assertEquals(2, PadShortcuts.load(app).shortcuts[0].macro.size());
        for (WheelSlots.Choice choice : WheelSlots.choices(app)) {
            if (choice.seat.shortcut != null && choice.seat.shortcut.id.equals("copy")) {
                assertTrue(WheelSlots.set(app, 1, choice));
            }
        }
        assertEquals(2, WheelSlots.load(app, null)[1].shortcut.macro.size());
        List<KeyboardShortcuts.Shortcut> changed = KeyboardShortcuts.parse(FILE.replace("50", "60"));
        assertNull(PadShortcuts.owners(app, changed)[0]);
        assertEquals(WheelSlots.Kind.NONE, WheelSlots.read(WheelSlots.saved(app), changed, null)[1].kind);
    }
}

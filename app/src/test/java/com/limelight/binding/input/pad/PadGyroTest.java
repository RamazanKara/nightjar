/** Gyro layout compatibility, reference integrity and rate conversion. */
package com.limelight.binding.input.pad;

import org.junit.Test;

import java.util.Arrays;
import java.util.Collections;

import static org.junit.Assert.*;

public class PadGyroTest {
    private static final String LEGACY = "v1|zone=zone1,look_mouse,0.5000,0.0000,1.0000,1.0000,0,0,0.85,0.08,100,0,linear,none";

    @Test public void indicatorRemainsField14AndOffWritesNoSuffix() {
        for (String legacy : new String[]{LEGACY, LEGACY + ",0", LEGACY + ",61"}) {
            PadLayout layout = PadLayout.parse(legacy);
            assertEquals(legacy, layout.serialize());
            assertFalse(PadCustomButtonCodec.toJson(layout).contains("gyro"));
            PadTouchZone zone = layout.touchZone("zone1");
            zone.gyro = PadGyroConfig.always();
            String wire = legacy + (legacy.equals(LEGACY) ? "," : "") + ",g1:a:100:0";
            assertEquals(wire, layout.serialize());
            assertEquals(wire, PadLayout.parse(wire).serialize());
            assertEquals(zone.indicatorOpacity, PadLayout.parse(wire).touchZone(zone.id).indicatorOpacity);
            zone.gyro = null;
            assertEquals(legacy, layout.serialize());
        }
    }

    @Test public void holdReferencesSurviveCopyAndBothCodecsButNeverRebindToReusedIds() {
        PadLayout layout = PadLayout.parse(LEGACY);
        layout.addCustomButton(new PadCustomButton("fire"));
        layout.addCustomButton(new PadCustomButton("zoom"));
        PadTouchZone zone = layout.touchZone("zone1");
        zone.gyro = PadGyroConfig.always().tune(175, PadGyroCurve.MEDIUM).hold(Arrays.asList("fire", "zoom"));
        String saved = layout.serialize();
        assertEquals(saved, PadLayout.parse(saved).serialize());
        PadLayout copy = layout.copy();
        assertEquals(PadLayoutCodec.WireMatch.SAME, PadLayoutCodec.compareWire(copy, layout));
        copy.removeCustomButton("fire");
        copy.addCustomButton(new PadCustomButton("fire"));
        assertEquals(Collections.singletonList("zoom"), copy.touchZone(zone.id).gyro.buttons);
        copy.removeCustomButton("zoom");
        assertNull(copy.touchZone(zone.id).gyro);
        assertEquals(saved, layout.serialize());
        copy.copyFrom(layout);
        copy.touchZone(zone.id).gyro = zone.gyro.tune(150, PadGyroCurve.MEDIUM);
        assertEquals(PadLayoutCodec.WireMatch.DIFFERENT, PadLayoutCodec.compareWire(copy, layout));
        assertTrue(PadCustomButtonCodec.applyJson(copy, PadCustomButtonCodec.toJson(layout)));
        assertEquals(saved, copy.serialize());
        copy.clearCustomButtons();
        assertNull(copy.touchZone(zone.id).gyro);
        assertNull(PadLayout.parse(saved + saved.substring(saved.indexOf("|kbm="))).touchZone(zone.id).gyro);
    }

    @Test public void builtInButtonsAreSavedApartFromCustomOnes() {
        PadLayout layout = PadLayout.parse(LEGACY);
        layout.addCustomButton(new PadCustomButton("LT"));
        PadTouchZone zone = layout.touchZone("zone1");
        zone.gyro = PadGyroConfig.always().hold(Arrays.asList("LT", PadGyroConfig.id(PadLayout.Control.LT)));
        String saved = layout.serialize();
        assertTrue(saved, saved.contains("g1:h:100:0:LT:@LT"));
        assertEquals(saved, PadLayout.parse(saved).serialize());
        PadLayout json = new PadLayout();
        assertTrue(PadCustomButtonCodec.applyJson(json, PadCustomButtonCodec.toJson(layout)));
        assertEquals(zone.gyro, json.touchZone("zone1").gyro);
        PadLayout copy = layout.copy();
        copy.removeCustomButton("LT");
        assertEquals(Collections.singletonList("@LT"), copy.touchZone("zone1").gyro.buttons);
        layout.clearCustomButtons();
        assertEquals(Collections.singletonList("@LT"), layout.touchZone("zone1").gyro.buttons);
        // A stick, a whole cluster and a name this version does not know turn it off, as every bad list does.
        for (String id : new String[]{"@LEFT_STICK", "@FACE", "@NEW", "@", "@LT:@LT"}) {
            assertEquals(LEGACY, PadLayout.parse(LEGACY + ",,g1:h:100:0:" + id).serialize());
        }
    }

    @Test public void malformedAndAmbiguousOwnershipFailsClosed() {
        for (String tail : new String[]{"g1:a:100:1:fire", "g1:h:100:0", "g1:h:100:0:missing",
                "g1:h:100:0:bad id", "g1:a:999:0", "g1:a:100:4", "g1:a:100:", "g1:a:100:01", "g1:a:100:x", "g1:a:100:1,more", "g2:a:100:0"}) {
            assertEquals(LEGACY, PadLayout.parse(LEGACY + ",," + tail).serialize());
        }
        String enabled = LEGACY + ",,g1:a:100:0";
        assertNull(PadGyroConfig.owner(PadLayout.parse(enabled.replace("look_mouse", "move_stick"))));
        PadLayout two = PadLayout.parse(enabled + enabled.substring(2).replace("zone1", "zone2"));
        assertFalse(two.serialize().contains("g1:"));
        PadGyroConfig.select(two, two.touchZone("zone1"), PadGyroConfig.always());
        PadGyroConfig.select(two, two.touchZone("zone2"), PadGyroConfig.always());
        assertNull(two.touchZone("zone1").gyro);
        assertEquals("zone2", PadGyroConfig.owner(PadLayout.parse(two.serialize())).id);
    }

    @Test public void theOldSwitchIsLinearOrMediumBothWays() {
        // What 8.0.2 wrote comes back as it was, with what it did, and those two are written as 8.0.2 reads them.
        String off = LEGACY + ",,g1:a:100:0", on = LEGACY + ",,g1:a:175:1";
        assertEquals(PadGyroCurve.LINEAR, PadLayout.parse(off).touchZone("zone1").gyro.curve);
        assertEquals(PadGyroCurve.MEDIUM, PadLayout.parse(on).touchZone("zone1").gyro.curve);
        for (String saved : new String[]{off, on}) assertEquals(saved, PadLayout.parse(saved).serialize());
        assertEquals(PadGyroCurve.LINEAR, PadGyroConfig.always().curve);
        for (PadGyroCurve curve : PadGyroCurve.values()) {
            PadLayout layout = PadLayout.parse(off);
            PadTouchZone zone = layout.touchZone("zone1");
            zone.gyro = zone.gyro.tune(150, curve);
            assertEquals(zone.gyro, PadLayout.parse(layout.serialize()).touchZone("zone1").gyro);
            PadLayout json = new PadLayout();
            assertTrue(PadCustomButtonCodec.applyJson(json, PadCustomButtonCodec.toJson(layout)));
            assertEquals(zone.gyro, json.touchZone("zone1").gyro);
            // 8.0.2 takes 0 and 1 and turns gyro aiming off for the rest; it never reads another curve instead.
            boolean known = layout.serialize().matches(".*,g1:a:150:[01]");
            assertEquals(curve == PadGyroCurve.LINEAR || curve == PadGyroCurve.MEDIUM, known);
        }
    }

    @Test public void curvesRiseEvenlyFromTheUnchangedSlowTurn() {
        PadGyroCurve slower = null;
        for (PadGyroCurve curve : PadGyroCurve.values()) {
            assertEquals(curve + " starts without a jump", 1, curve.gain(0), 0);
            assertTrue(curve + " leaves a small correction precise", curve.gain(.1f) <= 1.1f);
            float before = 1, turned = 0;
            for (int step = 1; step <= 500; step++) {
                float speed = step / 100f, gain = curve.gain(speed);
                assertTrue(curve + " at " + speed, gain >= before && gain - before <= .0101f);
                assertTrue(curve + ": a faster turn aims further, " + speed, speed * gain > turned);
                if (curve == PadGyroCurve.LINEAR) assertEquals(1, gain, 0);
                if (curve == PadGyroCurve.MEDIUM) assertEquals(1 + Math.min(speed, 2) * .5f, gain, .00001f);
                if (slower != null) assertTrue(curve + " over " + slower, gain > slower.gain(speed));
                before = gain;
                turned = speed * gain;
            }
            assertEquals("No more past full speed", curve.gain(PadGyroCurve.FULL_SPEED), curve.gain(100), 0);
            slower = curve;
        }
    }

    private static class Mouse implements PadTouchZoneHandler.PointerOut {
        int x, y;
        @Override public void move(int dx, int dy) { x += dx; y += dy; }
        @Override public void tap(int button) { fail("Gyro generated a tap"); }
    }

    @Test public void savedMouseGyroUsesItsOwnTwoGainsBeforeRounding() {
        PadTouchZone zone = new PadTouchZone();
        zone.gyro = PadGyroConfig.always();
        Mouse mouse = new Mouse() {
            @Override public float gain(boolean horizontal) {
                return horizontal ? 1280f / 2400 : 720f / 1080;
            }
        };
        PadGyroAim aim = new PadGyroAim(zone, mouse, null);
        // 0.6 counts per sample. Rounding before applying the old gain would send 1 immediately.
        aim.sample(1, 0, -.06f, -.06f);
        aim.sample(10_000_001, 0, -.06f, -.06f);
        assertEquals(0, mouse.x);
        assertEquals(0, mouse.y);
        for (int i = 2; i <= 100; i++) aim.sample(1 + i * 10_000_000L, 0, -.06f, -.06f);
        assertEquals(32, mouse.x);
        assertEquals(40, mouse.y);
    }

    @Test public void rotationFractionalMouseIntegrationAndAccelerationAreRateIndependent() {
        int[][] expected = {{-40, -20}, {-20, 40}, {40, 20}, {20, -40}};
        for (int hz : new int[]{50, 100, 200}) {
            for (int rotation = 0; rotation < 4; rotation++) {
                for (boolean invert : new boolean[]{false, true}) {
                    PadTouchZone zone = new PadTouchZone();
                    zone.gyro = PadGyroConfig.always();
                    zone.invertY = invert;
                    Mouse mouse = new Mouse();
                    PadGyroAim aim = new PadGyroAim(zone, mouse, null);
                    for (int i = 0; i <= hz; i++) aim.sample(1 + i * (1_000_000_000L / hz), rotation, .02f, .04f);
                    assertEquals(expected[rotation][0], mouse.x);
                    assertEquals(expected[rotation][1] * (invert ? -1 : 1), mouse.y);
                }
            }
            PadTouchZone zone = new PadTouchZone();
            zone.gyro = PadGyroConfig.always().tune(200, PadGyroCurve.MEDIUM);
            Mouse mouse = new Mouse();
            PadGyroAim aim = new PadGyroAim(zone, mouse, null);
            for (int i = 0; i <= hz; i++) aim.sample(1 + i * (1_000_000_000L / hz), 0, 0, -1);
            assertEquals(3000, mouse.x);
        }
    }

    @Test public void stickUsesRateAndResetsOnInvalidOrDiscontinuousTime() {
        PadTouchZone zone = new PadTouchZone();
        zone.kind = PadTouchZone.Kind.LOOK_STICK;
        zone.gyro = PadGyroConfig.always();
        float[] stick = new float[2];
        PadGyroAim aim = new PadGyroAim(zone, null, (right, x, y) -> {
            assertTrue(right);
            stick[0] = x;
            stick[1] = y;
        });
        aim.sample(1, 0, 1, -1);
        aim.sample(10_000_001, 0, 1, -1);
        assertArrayEquals(new float[]{.5f, .5f}, stick, 0);
        aim.sample(15_000_001, 0, 1, -1);
        assertArrayEquals(new float[]{.5f, .5f}, stick, 0);
        aim.sample(200_000_001, 0, 1, -1);
        assertArrayEquals(new float[2], stick, 0);
        aim.sample(210_000_001, 0, 4, -3);
        assertArrayEquals(new float[]{.6f, .8f}, stick, .0001f);
        aim.sample(220_000_001, 0, Float.NaN, 0);
        assertArrayEquals(new float[2], stick, 0);
        aim.sample(230_000_001, 0, 1, 0);
        aim.sample(240_000_001, 0, 1, 0);
        aim.sample(235_000_001, 0, 1, 0);
        assertArrayEquals(new float[2], stick, 0);
    }

    /** A Look zone's touch sensitivity reaches 800 %, but older versions drop a gyro outside 25 to 400 %. */
    @Test public void theGyroKeepsTheRangeOlderVersionsRead() {
        PadTouchZone zone = new PadTouchZone();
        zone.setSensitivityPercent(1000);
        assertEquals(800, zone.sensitivityPercent);
        assertEquals(400, PadGyroConfig.always().tune(800, PadGyroCurve.LINEAR).sensitivity);
        assertNull(PadGyroConfig.parse("g1:a:500:0"));
        assertEquals(400, PadGyroConfig.parse("g1:a:400:0").sensitivity);
    }
}

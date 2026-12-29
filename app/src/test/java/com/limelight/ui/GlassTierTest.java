package com.limelight.ui;

import static org.junit.Assert.assertEquals;

import org.junit.Test;

/** Where a device lands is decided by what it can do, in the order the design gives. */
public class GlassTierTest {
    private static GlassTier at(int api) {
        return GlassTier.decide(api, false, false, false, false, false, null);
    }

    @Test
    public void theApiLevelSetsTheTopTier() {
        assertEquals(GlassTier.BAKED, at(21));
        assertEquals(GlassTier.BAKED, at(30));
        assertEquals(GlassTier.LIVE, at(31));
        assertEquals(GlassTier.LIVE, at(32));
        assertEquals(GlassTier.LIVE, at(33));
    }

    @Test
    public void lowMemoryBatterySaverAndHeatLandOnBaked() {
        assertEquals(GlassTier.BAKED, GlassTier.decide(34, true, false, false, false, false, null));
        assertEquals(GlassTier.BAKED, GlassTier.decide(34, false, true, false, false, false, null));
        assertEquals(GlassTier.BAKED, GlassTier.decide(34, false, false, true, false, false, null));
    }

    @Test
    public void highContrastIsSolidOnEveryDevice() {
        assertEquals(GlassTier.SOLID, GlassTier.decide(21, true, true, true, true, false, null));
        assertEquals(GlassTier.SOLID, GlassTier.decide(34, false, false, false, true, false, GlassTier.LIVE));
    }

    @Test
    public void aStoredVerdictOnlyEverLowersTheTier() {
        assertEquals(GlassTier.LIVE, GlassTier.decide(34, false, false, false, false, false, GlassTier.LIVE));
        assertEquals(GlassTier.BAKED, GlassTier.decide(34, false, false, false, false, false, GlassTier.BAKED));
        assertEquals(GlassTier.LIVE, GlassTier.parse("LENS"));
    }
}

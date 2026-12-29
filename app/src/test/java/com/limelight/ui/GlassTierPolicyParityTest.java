package com.limelight.ui;

import static org.junit.Assert.assertEquals;

import com.limelight.nvstream.jni.NightjarJni;
import com.limelight.nvstream.jni.NightjarUiPolicyJni;

import org.junit.Test;

/** The Java fallback must agree with the shared policy for every device and stored tier. */
public class GlassTierPolicyParityTest {
    private static final GlassTier[] STORED = {null, GlassTier.LIVE, GlassTier.BAKED, GlassTier.SOLID};

    @Test
    public void landingMatchesThePolicyForEveryDevice() {
        for (int bits = 0; bits < 64; bits++) {
            boolean live = (bits & 1) != 0, lowRam = (bits & 2) != 0, saver = (bits & 4) != 0;
            boolean hot = (bits & 8) != 0, contrast = (bits & 16) != 0, guard = (bits & 32) != 0;
            for (GlassTier stored : STORED) {
                String policy = NightjarUiPolicyJni.tierLand(live, lowRam, saver, hot, contrast, guard,
                        stored == null ? null : stored.name());
                GlassTier mirror = GlassTier.decideMirror(live, lowRam, saver, hot, contrast, guard, stored);
                assertEquals(bits + "/" + stored, GlassTier.parse(policy), mirror);
            }
        }
    }

    @Test
    public void landingWorksWithoutTheLibrary() {
        NightjarJni.forceUnavailableForTest(new UnsatisfiedLinkError("test"));
        try {
            assertEquals(GlassTier.BAKED, GlassTier.decide(34, false, false, false, false, true, null));
            assertEquals(GlassTier.LIVE, GlassTier.decide(34, false, false, false, false, false, GlassTier.SOLID));
            assertEquals(GlassTier.BAKED, GlassTier.decide(34, false, false, false, false, false, GlassTier.BAKED));
            assertEquals(GlassTier.SOLID, GlassTier.decide(34, false, false, false, true, true, GlassTier.BAKED));
        } finally {
            NightjarJni.forceUnavailableForTest(null);
        }
    }
}

package com.limelight.ui;

import static org.junit.Assert.assertEquals;
import static org.junit.Assert.assertFalse;
import static org.junit.Assert.assertTrue;

import android.app.Application;
import android.content.Context;
import android.content.SharedPreferences;

import org.junit.Test;
import org.junit.runner.RunWith;
import org.robolectric.RobolectricTestRunner;
import org.robolectric.RuntimeEnvironment;
import org.robolectric.annotation.Config;
import org.robolectric.shadows.ShadowBuild;

/** Android still reads the tier and crash guard saved by GlassProbe. */
@RunWith(RobolectricTestRunner.class)
@Config(sdk = 33, application = Application.class)
public class GlassTierStoreTest {
    private final Context context = RuntimeEnvironment.getApplication();
    private final SharedPreferences prefs = context.getSharedPreferences("glass_tier", Context.MODE_PRIVATE);

    @Test
    public void landingWithoutSavedStateNeverArmsAProbe() {
        assertEquals(GlassTier.LIVE, GlassTier.land(context));
        assertEquals(GlassTier.LIVE, GlassTier.land(context));
        assertTrue(prefs.getAll().isEmpty());
    }

    @Test
    public void anOsUpdateLeavesThePreviousVerdictBehind() {
        ShadowBuild.setFingerprint("vendor/device:13/one");
        prefs.edit().putString(GlassTier.versionKey(), "BAKED").apply();
        assertEquals(GlassTier.BAKED, GlassTier.land(context));

        ShadowBuild.setFingerprint("vendor/device:14/two");
        assertEquals(GlassTier.LIVE, GlassTier.land(context));
        assertFalse(prefs.contains(GlassTier.versionKey()));
    }

    @Test
    public void anUnfinishedProbeOnThisBuildReplacesOldVerdictsAndClearsTheGuard() {
        ShadowBuild.setFingerprint("vendor/device:13/one");
        String version = GlassTier.versionKey();
        // Pin the persisted keys independently of the current reader.
        prefs.edit().putString("v1-older", "LIVE").putString(version, "LIVE")
                .putBoolean("probe_in_flight", true)
                .putString("probe_fingerprint", version).apply();
        assertEquals(GlassTier.BAKED, GlassTier.land(context));
        assertFalse(prefs.contains(GlassTier.GUARD_IN_FLIGHT));
        assertFalse(prefs.contains(GlassTier.GUARD_FINGERPRINT));
        assertEquals("BAKED", prefs.getString(version, null));
        assertEquals(1, prefs.getAll().size());
        assertEquals(GlassTier.BAKED, GlassTier.land(context));
    }

    @Test
    public void aGuardFromAnotherBuildDoesNotApply() {
        ShadowBuild.setFingerprint("vendor/device:14/two");
        prefs.edit().putBoolean(GlassTier.GUARD_IN_FLIGHT, true)
                .putString(GlassTier.GUARD_FINGERPRINT, "v1-vendor/device:13/one").apply();
        assertEquals(GlassTier.LIVE, GlassTier.land(context));
        assertFalse(prefs.contains(GlassTier.versionKey()));
    }

    @Test
    public void aMatchingFingerprintNeedsAnUnfinishedProbe() {
        prefs.edit().putBoolean(GlassTier.GUARD_IN_FLIGHT, false)
                .putString(GlassTier.GUARD_FINGERPRINT, GlassTier.versionKey()).apply();
        assertEquals(GlassTier.LIVE, GlassTier.land(context));
        assertFalse(prefs.contains(GlassTier.versionKey()));
    }
}

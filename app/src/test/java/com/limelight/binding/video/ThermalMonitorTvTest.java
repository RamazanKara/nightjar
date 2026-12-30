package com.limelight.binding.video;

import static org.junit.Assert.assertEquals;
import static org.robolectric.Shadows.shadowOf;

import android.app.Application;
import android.content.Context;
import android.content.pm.PackageManager;
import android.os.Build;
import android.os.PowerManager;

import org.junit.Test;
import org.junit.runner.RunWith;
import org.robolectric.RobolectricTestRunner;
import org.robolectric.RuntimeEnvironment;
import org.robolectric.annotation.Config;
import org.robolectric.annotation.Implementation;
import org.robolectric.annotation.Implements;
import org.robolectric.shadows.ShadowPowerManager;

/** A headroom over 1.0 beside "no heat": a TV's faulty reading, and on a phone that never reports a status its hottest moment. */
@RunWith(RobolectricTestRunner.class)
@Config(sdk = 34, application = Application.class, shadows = ThermalMonitorTvTest.OverTheLimit.class)
public class ThermalMonitorTvTest {
    /** What a TCL TV reports all day. */
    @Implements(PowerManager.class)
    public static class OverTheLimit extends ShadowPowerManager {
        static int reads;
        @Implementation(minSdk = Build.VERSION_CODES.R)
        protected float getThermalHeadroom(int forecastSeconds) {
            reads++;
            return 1.4f;
        }
    }

    @Test public void statusDoesNotHaveToWaitTenSecondsForTheNextForecast() {
        Application app = RuntimeEnvironment.getApplication();
        shadowOf(app.getPackageManager()).setSystemFeature(PackageManager.FEATURE_LEANBACK, true);
        OverTheLimit.reads = 0;
        ThermalMonitor heat = new ThermalMonitor(app);
        PowerManager manager = (PowerManager) app.getSystemService(Context.POWER_SERVICE);
        shadowOf(manager).setCurrentThermalStatus(PowerManager.THERMAL_STATUS_NONE);
        assertEquals(ThermalMonitor.NORMAL, heat.level());
        shadowOf(manager).setCurrentThermalStatus(PowerManager.THERMAL_STATUS_SEVERE);
        for (int i = 1; i <= 5; i++) {
            org.robolectric.shadows.ShadowSystemClock.advanceBy(java.time.Duration.ofSeconds(2));
            assertEquals(ThermalMonitor.HOT, heat.level());
            assertEquals(i < 5 ? 1 : 2, OverTheLimit.reads);
        }
    }

    @Test
    public void aTvThatReportsNoHeatIsNotHot() {
        assertHeat(true, PowerManager.THERMAL_STATUS_NONE, ThermalMonitor.NORMAL, false);
    }

    @Test
    public void aTvThatReportsHeatIsHot() {
        assertHeat(true, PowerManager.THERMAL_STATUS_LIGHT, ThermalMonitor.HOT, true);
    }

    @Test
    public void aPhoneIsHotWithAndWithoutAStatus() {
        assertHeat(false, PowerManager.THERMAL_STATUS_NONE, ThermalMonitor.HOT, true);
        assertHeat(false, PowerManager.THERMAL_STATUS_LIGHT, ThermalMonitor.HOT, true);
    }

    private static void assertHeat(boolean television, int status, int level, boolean throttled) {
        Application app = RuntimeEnvironment.getApplication();
        shadowOf(app.getPackageManager()).setSystemFeature(PackageManager.FEATURE_LEANBACK, television);
        shadowOf((PowerManager) app.getSystemService(Context.POWER_SERVICE)).setCurrentThermalStatus(status);
        ThermalMonitor heat = new ThermalMonitor(app);
        assertEquals(level, heat.level());
        assertEquals(throttled, heat.throttled());
        assertEquals("the overlay's number stays the device's own", 1.4f, heat.headroom(), 0f);
    }
}

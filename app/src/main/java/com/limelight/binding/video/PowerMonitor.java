package com.limelight.binding.video;

import android.content.Context;
import android.content.Intent;
import android.content.IntentFilter;
import android.icu.text.MeasureFormat;
import android.icu.util.Measure;
import android.icu.util.MeasureUnit;
import android.os.BatteryManager;
import android.os.SystemClock;

import com.limelight.LimeLog;
import com.limelight.R;
import com.limelight.nvstream.jni.HandleReaper;
import com.limelight.nvstream.jni.NightjarPolicyJni;

import java.util.Locale;

/**
 * What the stream takes from this device's battery and whether heat slows the device down, on
 * {@code nightjar_policy::power}. Read every few seconds on the latency thread; the overlay and
 * the main thread only take the results.
 */
final class PowerMonitor implements AutoCloseable {
    private static final long READ_MS = 5000;
    /** Below this a current is in milliamperes, as some vendors give it: a stream takes hundreds. */
    private static final long LEAST_MICROAMPERES = 10_000;

    private final Context context;
    private BatteryManager battery;
    private boolean batteryAbsent;
    private final long handle = NightjarPolicyJni.powerCreate();
    private final HandleReaper.Token reaper =
            HandleReaper.register(this, handle, NightjarPolicyJni::powerDestroy);
    private long readAtMs = -READ_MS;
    private volatile boolean heatNotice;
    private volatile boolean resting;

    PowerMonitor(Context context) {
        this.context = context.getApplicationContext() == null ? context : context.getApplicationContext();
    }

    /** Once a second. {@code throttled}: Android says that heat slows the device down. */
    void tick(boolean throttled, int level, boolean protection, boolean overlay) {
        long nowMs = SystemClock.uptimeMillis();
        // Some devices forecast a hot phone for hours without ever throttling.
        int actual = throttled ? ThermalMonitor.HOT : ThermalMonitor.NORMAL;
        resting = NightjarPolicyJni.powerHeatRest(handle, nowMs, protection ? level : actual);
        if (NightjarPolicyJni.powerHeatNotice(handle, nowMs, actual)) {
            LimeLog.warning("This device slows itself down because of heat");
            heatNotice = true;
        }
        if (batteryAbsent) return;
        if (!overlay) {
            if (readAtMs >= 0) NightjarPolicyJni.powerAdd(handle, nowMs, false, -1, -1);
            readAtMs = -READ_MS;
            return;
        }
        if (nowMs - readAtMs < READ_MS) return;
        readAtMs = nowMs;
        try {
            Intent state = context.registerReceiver(null, new IntentFilter(Intent.ACTION_BATTERY_CHANGED));
            batteryAbsent = state != null && !state.getBooleanExtra(BatteryManager.EXTRA_PRESENT, true);
            if (batteryAbsent || state == null || state.getIntExtra(BatteryManager.EXTRA_PLUGGED, -1) != 0) {
                NightjarPolicyJni.powerAdd(handle, nowMs, false, -1, -1);
                return;
            }
            if (battery == null) battery = (BatteryManager) context.getSystemService(Context.BATTERY_SERVICE);
            if (battery == null) {
                batteryAbsent = true;
                return;
            }
            int millivolts = state.getIntExtra(BatteryManager.EXTRA_VOLTAGE, 0);
            NightjarPolicyJni.powerAdd(handle, nowMs, true,
                    drawMw(battery.getIntProperty(BatteryManager.BATTERY_PROPERTY_CURRENT_NOW), millivolts),
                    leftMwh(battery.getIntProperty(BatteryManager.BATTERY_PROPERTY_CHARGE_COUNTER), millivolts));
        } catch (RuntimeException e) {
            LimeLog.warning("Battery reading failed: " + e);
        }
    }

    boolean resting() {
        return resting;
    }

    /** True once after heat began to slow the device down. */
    boolean takeHeatNotice() {
        boolean notice = heatNotice;
        if (notice) heatNotice = false;
        return notice;
    }

    /** "Battery: 5.2 W, 2 hr 40 min left", or null while charging or where Android does not tell. */
    String line() {
        int draw = NightjarPolicyJni.powerDrawMw(handle);
        if (draw <= 0) return null;
        Locale locale = context.getResources().getConfiguration().getLocales().get(0);
        String watts = String.format(locale, "%.1f", draw / 1000f);
        int minutes = NightjarPolicyJni.powerMinutesLeft(handle);
        return minutes < 0 ? context.getString(R.string.perf_overlay_battery, watts) :
                context.getString(R.string.perf_overlay_battery_left, watts, duration(locale, minutes));
    }

    static String duration(Locale locale, int minutes) {
        MeasureFormat format = MeasureFormat.getInstance(locale, MeasureFormat.FormatWidth.SHORT);
        Measure rest = new Measure(minutes % 60, MeasureUnit.MINUTE);
        return minutes < 60 ? format.formatMeasures(rest) :
                format.formatMeasures(new Measure(minutes / 60, MeasureUnit.HOUR), rest);
    }

    /** -1 when unknown. The sign of the current differs between vendors; the plug tells the direction. */
    static int drawMw(int current, int millivolts) {
        // Integer.MIN_VALUE (and 0 before Android 9) stands for a property the device does not have.
        if (current == Integer.MIN_VALUE || current == 0 || millivolts <= 0) return -1;
        long microamperes = Math.abs((long) current);
        if (microamperes < LEAST_MICROAMPERES) microamperes *= 1000;
        return clamp(microamperes * millivolts / 1_000_000L);
    }

    /** -1 when unknown. */
    static int leftMwh(int microampereHours, int millivolts) {
        if (microampereHours <= 0 || millivolts <= 0) return -1;
        return clamp((long) microampereHours * millivolts / 1_000_000L);
    }

    private static int clamp(long value) {
        return (int) Math.min(value, Integer.MAX_VALUE);
    }

    @Override
    public void close() {
        reaper.close();
    }
}

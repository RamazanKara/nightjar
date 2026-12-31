package com.limelight.utils;

import android.app.Activity;
import android.app.Application;
import android.content.Intent;
import android.hardware.usb.UsbManager;
import android.os.Looper;
import com.limelight.binding.input.driver.UsbPads;

import java.nio.file.Files;
import java.nio.file.Path;

import com.limelight.LimeLog;

import org.junit.Test;
import org.junit.runner.RunWith;
import org.robolectric.Robolectric;
import org.robolectric.RobolectricTestRunner;
import org.robolectric.annotation.Config;
import org.robolectric.shadows.ShadowBuild;

import static org.junit.Assert.assertEquals;
import static org.junit.Assert.assertFalse;
import static org.junit.Assert.assertTrue;

@RunWith(RobolectricTestRunner.class)
@Config(sdk = 34, application = Application.class)
public class ProblemReportHeaderTest {
    private static final long TIME = 1_793_962_338_750L; // 2026-11-06T...: only the format matters

    @Test public void usbModeChangesAreReportedInOrderEvenWithoutADriver() {
        Application app = org.robolectric.RuntimeEnvironment.getApplication();
        ProblemReport.watchUsb(app);
        var pad = UsbPads.switchPro("private-device-path");
        org.robolectric.util.ReflectionHelpers.setField(pad, "mVersion", "2.00");
        for (String action : new String[]{UsbManager.ACTION_USB_DEVICE_ATTACHED,
                UsbManager.ACTION_USB_DEVICE_DETACHED, UsbManager.ACTION_USB_DEVICE_ATTACHED}) {
            app.sendBroadcast(new Intent(action).putExtra(UsbManager.EXTRA_DEVICE, pad));
            org.robolectric.Shadows.shadowOf(Looper.getMainLooper()).idle();
        }
        String report = ProblemReport.usbDriverSection();
        assertTrue(report, report.matches("(?s).*; this report at \\d+ ms\\):.*"
                + "\\d+ ms attach 057e:2009 version 2.00 3/0/0\\n\\d+ ms detach 057e:2009\\n\\d+ ms attach 057e:2009 version 2.00 3/0/0.*"));
        assertFalse(report.contains("private-device-path"));
    }

    @Test public void reportIncludesOnlyTheEightMostRecentUsbDriverSelections() throws Exception {
        try (var controller = Robolectric.buildActivity(Activity.class).create()) {
            Activity activity = controller.get();
            for (int i = 0; i < 9; i++) ProblemReport.recordUsbDriver("Xbox 360 255/93/" + i + "[IN,OUT]");
            ProblemReport.write(activity);
            String report = Files.readString(activity.getCacheDir().toPath()
                    .resolve(ProblemReport.REPORT_ROOT).resolve(ProblemReport.REPORT_NAME));
            assertTrue(report.contains("Recent USB controller drivers"));
            assertFalse(report.contains("Xbox 360 255/93/0[IN,OUT]"));
            for (int i = 1; i < 9; i++) assertTrue(report.contains("Xbox 360 255/93/" + i + "[IN,OUT]"));
        }
    }

    @Test public void reportOmitsWakeRelayAssignments() throws Exception {
        try (var controller = Robolectric.buildActivity(Activity.class).create()) {
            Activity activity = controller.get();
            Path assignment = activity.getFilesDir().toPath().resolve("wake-relay/wake-relay.json");
            Files.createDirectories(assignment.getParent());
            String secret = "ab".repeat(32);
            Files.writeString(assignment, "{\"secret\":\"" + secret + "\"}");
            ProblemReport.write(activity);
            String report = Files.readString(activity.getCacheDir().toPath()
                    .resolve(ProblemReport.REPORT_ROOT).resolve(ProblemReport.REPORT_NAME));
            assertTrue(report.contains("Last decoder configuration"));
            assertFalse(report.contains(secret));
        }
    }

    @Test public void theHeaderNamesTheDeviceAFixIsGatedOn() {
        ShadowBuild.setManufacturer("Amazon");
        ShadowBuild.setModel("AFTNE4E43F");
        ShadowBuild.setHardware("mt8696");
        String[] lines = ProblemReport.header().split("\n");
        assertEquals("Device: Amazon AFTNE4E43F, hardware mt8696", lines[1]);
    }

    @Test public void theHeaderSaysHowManyEntriesTheLogKeeps() {
        String header = ProblemReport.header();
        assertTrue(header, header.contains("up to " + RedactedLog.MAX_ENTRIES + " entries"));
        assertEquals(400, RedactedLog.MAX_ENTRIES);
        assertFalse(header, header.contains("200"));
        assertTrue(header, header.contains("times in UTC"));
    }

    @Test public void aClockStampsEntriesInUtcAndRedactionLeavesTheStampAlone() {
        RedactedLog log = new RedactedLog(() -> TIME);
        log.add("WARNING", "lost 192.168.1.9 at 10:20:30");
        String line = log.snapshot();
        assertTrue(line, line.matches("\\d{4}-\\d{2}-\\d{2}T\\d{2}:\\d{2}:\\d{2}Z WARNING lost \\[address\\] at .*"));
    }

    @Test public void levelsKeepTheirWordsBehindTheStamp() {
        RedactedLog log = new RedactedLog(() -> 0L);
        log.add("SEVERE", "broke");
        log.add("INFO", "Stream starting");
        assertEquals("1970-01-01T00:00:00Z ERROR broke\n1970-01-01T00:00:00Z INFO Stream starting", log.snapshot());
    }

    @Test public void withoutAClockEntriesHaveNoStamp() {
        RedactedLog log = new RedactedLog();
        log.add("INFO", "Stream starting");
        assertEquals("INFO Stream starting", log.snapshot());
    }

    @Test public void theAppLogStampsItsEntries() {
        LimeLog.warning("header test stamp line");
        String log = LimeLog.getRedactedLog();
        assertTrue(log, log.matches("(?s).*\\d{4}-\\d{2}-\\d{2}T\\d{2}:\\d{2}:\\d{2}Z WARNING header test stamp line.*"));
    }
}

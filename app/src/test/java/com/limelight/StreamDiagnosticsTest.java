package com.limelight;

import com.limelight.nativeapi.NativeCapabilities;
import com.limelight.nvstream.http.ComputerDetails;
import com.limelight.nvstream.http.NvApp;
import com.limelight.ui.StreamMenu;
import com.limelight.utils.ProblemReport;

import org.junit.Test;

import java.util.List;

import static org.junit.Assert.assertEquals;
import static org.junit.Assert.assertFalse;
import static org.junit.Assert.assertNotNull;
import static org.junit.Assert.assertNull;
import static org.junit.Assert.assertTrue;

/** Unit tests for Stream & device diagnostics, additive host capability fields, and Overlay & diagnostics entries. */
public class StreamDiagnosticsTest {

    @Test
    public void nativeCapabilitiesOptionalFieldsParseAndDegradeCleanly() {
        String fullJson = "{"
                + "\"api_version\":1,"
                + "\"host\":{"
                + "\"name\":\"Desk PC\","
                + "\"version\":\"7.2.0\","
                + "\"unique_id\":\"host-1\","
                + "\"os\":\"Windows 11 Pro 24H2 (build 26100)\","
                + "\"gpu\":\"AMD Radeon RX 9070 XT\","
                + "\"gpu_driver\":\"32.0.13031.3015\","
                + "\"git_commit\":\"abc1234\""
                + "},"
                + "\"features\":[\"library\"],"
                + "\"permissions\":{\"list\":true,\"view\":true,\"launch\":true}"
                + "}";
        NativeCapabilities full = NativeCapabilities.parseOptional(fullJson);
        assertNotNull(full);
        assertEquals("Desk PC", full.hostName);
        assertEquals("7.2.0", full.hostVersion);
        assertEquals("Windows 11 Pro 24H2 (build 26100)", full.hostOs);
        assertEquals("AMD Radeon RX 9070 XT", full.hostGpu);
        assertEquals("32.0.13031.3015", full.hostGpuDriver);
        assertEquals("abc1234", full.hostGitCommit);

        // Older host without the additive host OS/GPU/driver/commit fields.
        String legacyJson = "{"
                + "\"api_version\":1,"
                + "\"host\":{\"name\":\"Old PC\",\"version\":\"7.0.0\",\"unique_id\":\"host-2\"},"
                + "\"features\":[\"library\"],"
                + "\"permissions\":{\"list\":true}"
                + "}";
        NativeCapabilities legacy = NativeCapabilities.parseOptional(legacyJson);
        assertNotNull(legacy);
        assertEquals("7.0.0", legacy.hostVersion);
        assertNull(legacy.hostOs);
        assertNull(legacy.hostGpu);
        assertNull(legacy.hostGpuDriver);
        assertNull(legacy.hostGitCommit);

        assertNull(NativeCapabilities.parseOptional(null));
        assertNull(NativeCapabilities.parseOptional("not-json"));
    }

    @Test
    public void formatStreamDiagnosticsIncludesClientHostAndAudioDetailsAndOmitsAbsentHostFields() {
        String full = GameOverlays.formatStreamDiagnostics(
                "7.2.0", 35, "Google Pixel 9", "tokay",
                "Rust engine", "Desk PC", "7.2.0", "abc1234",
                "Windows 11 Pro 24H2 (build 26100)", "AMD Radeon RX 9070 XT", "32.0.13031.3015",
                "\nPicture check\n  Scaling: none, 1:1\n",
                "Hades II", "Audio: Opus · 0.128 Mbps · stereo · 48 kHz · 16-bit");
        assertTrue(full, full.contains("Driver: 32.0.13031.3015\n\nPicture check\n  Scaling: none, 1:1\n\nStream\n"));
        assertTrue(full.contains("Nightjar: 7.2.0 (Android API 35)"));
        assertTrue(full.contains("Device: Google Pixel 9 (tokay)"));
        assertTrue(full.contains("Version: 7.2.0 (abc1234)"));
        assertTrue(full.contains("OS: Windows 11 Pro 24H2 (build 26100)"));
        assertTrue(full.contains("GPU: AMD Radeon RX 9070 XT"));
        assertTrue(full.contains("Driver: 32.0.13031.3015"));
        assertTrue(full.contains("Audio: Opus · 0.128 Mbps · stereo · 48 kHz · 16-bit"));

        String legacy = GameOverlays.formatStreamDiagnostics(
                "7.2.0", 35, "Google Pixel 9", "tokay",
                "Rust engine", "Legacy PC", "7.1.431.-1", null, null, null, null,
                "", "Desktop", "");
        assertTrue(legacy, legacy.contains("Version: 7.1.431.-1\n\nStream\n"));
        assertFalse(legacy.contains("OS:"));
        assertFalse(legacy.contains("GPU:"));
        assertFalse(legacy.contains("Driver:"));

        ProblemReport.setStreamDiagnostics(full);
        ProblemReport.setStreamDiagnostics(null);
    }

    @Test
    public void overlayAndDiagnosticsPageExposesDiagnosticsAndProblemReportWithoutExtraTab() {
        ComputerDetails host = new ComputerDetails();
        host.name = "Desk PC";
        StreamMenu.Options options = new StreamMenu.Options(NvApp.Role.STREAM, host);
        List<StreamMenu.Item> items = StreamMenu.overlayPageItemsForTesting(options);
        assertTrue(items.contains(StreamMenu.Item.OVERLAY_COPY));
        assertTrue(items.contains(StreamMenu.Item.STREAM_DIAGNOSTICS));
        assertTrue(items.contains(StreamMenu.Item.STREAM_HEALTH));
        assertTrue(items.contains(StreamMenu.Item.PROBLEM_REPORT));
        // Control Center top-level pages stay unchanged (MAIN, SHORTCUTS, EDITOR, OVERLAY, NATIVE).
        assertEquals(5, StreamMenu.Page.values().length);
    }
}

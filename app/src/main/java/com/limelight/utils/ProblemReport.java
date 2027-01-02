package com.limelight.utils;

import android.app.Activity;
import android.content.ActivityNotFoundException;
import android.content.BroadcastReceiver;
import android.content.ClipData;
import android.content.ComponentName;
import android.content.Context;
import android.content.Intent;
import android.content.IntentFilter;
import android.hardware.usb.UsbDevice;
import android.hardware.usb.UsbManager;
import android.net.Uri;
import android.os.Build;
import android.widget.Toast;

import com.limelight.BuildConfig;
import com.limelight.LimeLog;
import com.limelight.R;
import com.limelight.files.FileTransferActivity;
import com.limelight.nvstream.jni.StreamEngine;
import com.limelight.ui.NavigationDialogBuilder;

import java.io.File;
import java.io.FileInputStream;
import java.io.FileOutputStream;
import java.io.IOException;
import java.nio.charset.StandardCharsets;
import java.util.function.Supplier;

/**
 * Collects redacted decoder, audio, microphone, controller, USB, and crash diagnostics and
 * exports or sends problem reports and latency CSVs to a paired PC.
 */
public final class ProblemReport {
    private static volatile Supplier<String> decoderDiagnostics = () -> "No decoder configured in this app process.";
    private static volatile String audioDiagnostics = "No audio output configured in this app process.";
    private static volatile String microphoneDiagnostics = "";
    private static volatile String streamDiagnostics = "";
    private static volatile String headsetDiagnostics = "";
    private static final int MAX_CONTROLLER_RUMBLE_ENTRIES = 8;
    private static final java.util.LinkedHashMap<String, String> CONTROLLER_RUMBLE =
            new java.util.LinkedHashMap<>();
    private static final java.util.LinkedHashMap<String, String> CONTROLLER_MOTION =
            new java.util.LinkedHashMap<>();

    private static final java.util.LinkedHashSet<String> USB_DRIVERS = new java.util.LinkedHashSet<>();

    private static final java.util.ArrayDeque<String> USB_EVENTS = new java.util.ArrayDeque<>();

    /** Observe mode changes even on the home screen. Never open devices or request access here. */
    @android.annotation.SuppressLint("UnspecifiedRegisterReceiverFlag")
    public static void watchUsb(Context app) {
        IntentFilter filter = new IntentFilter(UsbManager.ACTION_USB_DEVICE_ATTACHED);
        filter.addAction(UsbManager.ACTION_USB_DEVICE_DETACHED);
        BroadcastReceiver receiver = new BroadcastReceiver() {
            @Override public void onReceive(Context context, Intent intent) {
                UsbDevice device = intent.getParcelableExtra(UsbManager.EXTRA_DEVICE);
                if (device == null) return;
                boolean attached = UsbManager.ACTION_USB_DEVICE_ATTACHED.equals(intent.getAction());
                recordUsbStep(String.format(java.util.Locale.ROOT, "%s %04x:%04x%s", attached ? "attach" : "detach",
                        device.getVendorId(), device.getProductId(), attached ? usbLayout(device) : ""));
            }
        };
        // Both are protected system broadcasts. Older Android sends them without app-specific permissions.
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU) {
            app.registerReceiver(receiver, filter, Context.RECEIVER_NOT_EXPORTED);
        } else {
            app.registerReceiver(receiver, filter);
        }
    }

    /** The device's own version and its interfaces (class/subclass/protocol): numbers only, never its names or serial. */
    private static String usbLayout(UsbDevice device) {
        StringBuilder out = new StringBuilder();
        String version = device.getVersion();
        if (version != null && version.matches("[0-9.]{1,8}")) out.append(" version ").append(version);
        for (int i = 0; i < Math.min(device.getInterfaceCount(), 16); i++) {
            android.hardware.usb.UsbInterface iface = device.getInterface(i);
            out.append(' ').append(iface.getInterfaceClass()).append('/').append(iface.getInterfaceSubclass())
                    .append('/').append(iface.getInterfaceProtocol());
        }
        return out.toString();
    }

    /** One step of a USB controller on the clock of the attach and detach lines. No names, serials or paths. */
    public static synchronized void recordUsbStep(String step) {
        if (USB_EVENTS.size() == 64) USB_EVENTS.removeFirst();
        USB_EVENTS.addLast(android.os.SystemClock.elapsedRealtime() + " ms " + step);
    }

    /** Keep recent selections so a report exported after leaving Controller test still includes them. */
    public static synchronized void recordUsbDriver(String summary) {
        USB_DRIVERS.remove(summary);
        USB_DRIVERS.add(summary);
        if (USB_DRIVERS.size() > 8) USB_DRIVERS.remove(USB_DRIVERS.iterator().next());
    }

    static synchronized String usbDriverSection() {
        StringBuilder out = new StringBuilder();
        if (!USB_EVENTS.isEmpty()) {
            out.append("Recent USB events (time since boot, vendor:product; this report at ")
                    .append(android.os.SystemClock.elapsedRealtime()).append(" ms):\n");
            for (String event : USB_EVENTS) out.append(event).append('\n');
            out.append('\n');
        }
        if (USB_DRIVERS.isEmpty()) return out.toString();
        out.append("Recent USB controller drivers (class/subclass/protocol [directions]):\n");
        for (String line : USB_DRIVERS) out.append(RedactedLog.redact(line)).append('\n');
        return out.append('\n').toString();
    }

    public static void setDecoderDiagnostics(String diagnostics, Supplier<String> inputPressure) {
        // Only local codec capabilities/settings belong here, never host replies or stream metadata.
        decoderDiagnostics = () -> diagnostics + "\n" + inputPressure.get();
    }

    public static void setAudioDiagnostics(String diagnostics) {
        audioDiagnostics = diagnostics;
    }

    /** Records privacy-safe microphone input route and attached input kinds for ProblemReport. */
    public static void setMicrophoneDiagnostics(String diagnostics) {
        microphoneDiagnostics = diagnostics == null ? "" : diagnostics;
    }

    static String microphoneDiagnosticsSection() {
        String raw = microphoneDiagnostics;
        if (raw == null || raw.trim().isEmpty()) return "";
        String safe = RedactedLog.redact(raw.trim());
        if (safe == null || safe.isEmpty()) return "";
        return "Last microphone configuration:\n" + safe + "\n\n";
    }

    /** Records a redacted stream & device diagnostics snapshot from an active stream for ProblemReport. */
    public static void setStreamDiagnostics(String diagnostics) {
        streamDiagnostics = diagnostics == null ? "" : diagnostics;
    }

    static String streamDiagnosticsSection() {
        String raw = streamDiagnostics;
        if (raw == null || raw.trim().isEmpty()) return "";
        StringBuilder out = new StringBuilder("Last stream & device diagnostics:\n");
        for (String line : raw.split("\n")) {
            String trimmed = line.trim();
            if (trimmed.isEmpty()) continue;
            String safe = RedactedLog.redact(trimmed);
            if (safe != null && !safe.isEmpty()) {
                out.append(safe).append('\n');
            }
        }
        return out.length() > "Last stream & device diagnostics:\n".length() ? out.append('\n').toString() : "";
    }

    /** Records redacted headset OpenXR diagnostics (runtime, extensions, refresh rate, path, late frames) for ProblemReport. */
    public static void setHeadsetDiagnostics(String diagnostics) {
        headsetDiagnostics = diagnostics == null ? "" : diagnostics;
    }

    /** Redacts a multi-line headset report string line-by-line using {@link RedactedLog}. */
    public static String redactHeadsetText(String raw) {
        if (raw == null || raw.trim().isEmpty()) return "";
        StringBuilder out = new StringBuilder();
        for (String line : raw.split("\n")) {
            String trimmed = line.trim();
            if (trimmed.isEmpty()) continue;
            String safe = RedactedLog.redact(trimmed);
            if (safe != null && !safe.isEmpty()) {
                out.append(safe).append('\n');
            }
        }
        return out.toString();
    }

    static String headsetDiagnosticsSection() {
        String safe = redactHeadsetText(headsetDiagnostics);
        return safe.isEmpty() ? "" : "Headset (OpenXR) diagnostics:\n" + safe + "\n";
    }

    /** Records privacy-safe controller vibrator IDs, amplitude flags, and rumble route for ProblemReport. */
    public static void recordControllerRumble(String key, String summary) {
        if (key == null || key.isEmpty() || summary == null || summary.isEmpty()) return;
        synchronized (CONTROLLER_RUMBLE) {
            CONTROLLER_RUMBLE.remove(key);
            if (CONTROLLER_RUMBLE.size() >= MAX_CONTROLLER_RUMBLE_ENTRIES) {
                java.util.Iterator<String> it = CONTROLLER_RUMBLE.keySet().iterator();
                if (it.hasNext()) {
                    it.next();
                    it.remove();
                }
            }
            CONTROLLER_RUMBLE.put(key, summary);
        }
    }

    static void clearControllerRumbleForTests() {
        synchronized (CONTROLLER_RUMBLE) {
            CONTROLLER_RUMBLE.clear();
        }
    }

    /** Controller vibrator IDs and amplitude-control capabilities seen in this app process, or empty when none. */
    static String controllerRumbleSection() {
        java.util.List<String> lines;
        synchronized (CONTROLLER_RUMBLE) {
            if (CONTROLLER_RUMBLE.isEmpty()) return "";
            lines = new java.util.ArrayList<>(CONTROLLER_RUMBLE.values());
        }
        StringBuilder out = new StringBuilder("Controller rumble diagnostics:\n");
        for (String line : lines) {
            String safe = RedactedLog.redact(line);
            if (safe != null && !safe.isEmpty()) {
                out.append(safe).append('\n');
            }
        }
        return out.length() > "Controller rumble diagnostics:\n".length() ? out.append('\n').toString() : "";
    }

    /** Records privacy-safe controller and device gyroscope availability and fallback state for ProblemReport. */
    public static void recordControllerMotion(String key, String summary) {
        if (key == null || key.isEmpty() || summary == null || summary.isEmpty()) return;
        synchronized (CONTROLLER_MOTION) {
            CONTROLLER_MOTION.remove(key);
            if (CONTROLLER_MOTION.size() >= MAX_CONTROLLER_RUMBLE_ENTRIES) {
                java.util.Iterator<String> it = CONTROLLER_MOTION.keySet().iterator();
                if (it.hasNext()) {
                    it.next();
                    it.remove();
                }
            }
            CONTROLLER_MOTION.put(key, summary);
        }
    }

    /** Controller/device gyroscope sensor availability and fallback routes seen in this app process, or empty when none. */
    static String controllerMotionSection() {
        java.util.List<String> lines;
        synchronized (CONTROLLER_MOTION) {
            if (CONTROLLER_MOTION.isEmpty()) return "";
            lines = new java.util.ArrayList<>(CONTROLLER_MOTION.values());
        }
        StringBuilder out = new StringBuilder("Controller motion diagnostics:\n");
        for (String line : lines) {
            String safe = RedactedLog.redact(line);
            if (safe != null && !safe.isEmpty()) {
                out.append(safe).append('\n');
            }
        }
        return out.length() > "Controller motion diagnostics:\n".length() ? out.append('\n').toString() : "";
    }

    /** The engine of the last stream, and why it could not start the stream if it did not. */
    static String engineSection() {
        return "Streaming engine for the last stream:\n" + StreamEngine.summary() + "\n\n";
    }

    /** Recent USB forwarding usbfs/URB diagnostics (redacted line-by-line), or empty when unused. */
    static String usbDiagnosticsSection() {
        String raw = "";
        if (com.limelight.nvstream.jni.NightjarJni.isAvailable()) {
            try {
                String text = com.limelight.nvstream.jni.NightjarJni.usbDiagnostics();
                raw = text == null ? "" : text;
            } catch (UnsatisfiedLinkError ignored) {
            }
        }
        return formatUsbDiagnosticsSection(raw);
    }

    static String formatUsbDiagnosticsSection(String raw) {
        if (raw == null || raw.trim().isEmpty()) {
            return "";
        }
        StringBuilder out = new StringBuilder("Last USB forwarding diagnostics:\n");
        for (String line : raw.split("\n")) {
            String trimmed = line.trim();
            if (trimmed.isEmpty()) continue;
            String safe = RedactedLog.redact(trimmed);
            if (safe != null && !safe.isEmpty()) {
                out.append(safe).append('\n');
            }
        }
        return out.length() > "Last USB forwarding diagnostics:\n".length() ? out.append('\n').toString() : "";
    }

    public static void show(Activity activity) {
        UiHelper.showDialog(activity, new NavigationDialogBuilder(activity)
                .setTitle(R.string.report_problem)
                .setMessage(R.string.report_problem_details)
                .setNegativeButton(android.R.string.cancel, null)
                .setPositiveButton(R.string.report_problem_share, (dialog, which) -> share(activity))
                // A TV's share sheet may offer no app that takes a file: the report goes to a PC directly.
                .setNeutralButton(R.string.files_share_label, (dialog, which) -> sendToPc(activity))
                .create());
    }

    static void share(Activity activity) {
        try {
            Uri uri = write(activity);
            Intent intent = new Intent(Intent.ACTION_SEND).setType("text/plain")
                    .putExtra(Intent.EXTRA_STREAM, uri)
                    .putExtra(Intent.EXTRA_SUBJECT, activity.getString(R.string.report_problem))
                    .addFlags(Intent.FLAG_GRANT_READ_URI_PERMISSION);
            intent.setClipData(ClipData.newRawUri("Problem report", uri));
            Intent chooser = Intent.createChooser(intent, activity.getString(R.string.report_problem_share));
            // Nightjar's own Send to PC takes no file from the share sheet that is Nightjar's: Send to PC above does.
            chooser.putExtra(Intent.EXTRA_EXCLUDE_COMPONENTS,
                    new ComponentName[] {new ComponentName(activity, FileTransferActivity.class)});
            activity.startActivity(chooser);
        } catch (IOException | ActivityNotFoundException e) {
            Toast.makeText(activity, R.string.report_problem_failed, Toast.LENGTH_LONG).show();
        }
    }

    /** Opens the file screen with the report, through the alias that may send it; it asks which PC. */
    static void sendToPc(Activity activity) {
        try {
            activity.startActivity(sendToPcIntent(activity, write(activity)));
        } catch (IOException | ActivityNotFoundException e) {
            Toast.makeText(activity, R.string.report_problem_failed, Toast.LENGTH_LONG).show();
        }
    }

    public static Intent sendToPcIntent(Context context, Uri report) {
        return new Intent(Intent.ACTION_SEND).setClassName(context, FileTransferActivity.REPORT_ALIAS)
                .setType("text/plain").putExtra(Intent.EXTRA_STREAM, report);
    }

    public static Intent sendLatencyCsvToPcIntent(Context context, Uri csv) {
        return new Intent(Intent.ACTION_SEND).setClassName(context, FileTransferActivity.REPORT_ALIAS)
                .setType("text/csv").putExtra(Intent.EXTRA_STREAM, csv);
    }

    /**
     * Copies a completed latency CSV into the reports provider folder off the UI thread and opens
     * Send to PC through {@link FileTransferActivity#REPORT_ALIAS} so Android TV devices without a
     * document picker can transfer diagnostics directly to a PC (nightjar#7).
     */
    public static void sendLatencyCsvToPc(Activity activity, File source) {
        new Thread(() -> {
            try {
                Uri uri = copyLatencyCsv(activity, source);
                activity.runOnUiThread(() -> {
                    if (activity.isFinishing() || activity.isDestroyed()) return;
                    try {
                        activity.startActivity(sendLatencyCsvToPcIntent(activity, uri));
                    } catch (ActivityNotFoundException e) {
                        Toast.makeText(activity, R.string.latency_csv_failed, Toast.LENGTH_LONG).show();
                    }
                });
            } catch (IOException e) {
                LimeLog.warning("Unable to prepare latency CSV for Send to PC: " + e);
                activity.runOnUiThread(() -> {
                    if (activity.isFinishing() || activity.isDestroyed()) return;
                    Toast.makeText(activity, R.string.latency_csv_failed, Toast.LENGTH_LONG).show();
                });
            }
        }, "Latency CSV send to PC").start();
    }

    /** The reports provider's root for the report (res/xml/report_paths.xml): cache-path "reports/" named so. */
    static final String REPORT_ROOT = "reports";
    static final String REPORT_NAME = "nightjar-problem.txt";
    static final String LATENCY_CSV_REPORT_NAME = "nightjar-latency.csv";

    private static File reportFile(Context context) {
        return new File(new File(context.getCacheDir(), REPORT_ROOT), REPORT_NAME);
    }

    private static File latencyCsvReportFile(Context context) {
        return new File(new File(context.getCacheDir(), REPORT_ROOT), LATENCY_CSV_REPORT_NAME);
    }

    /**
     * The report's content URI, one of the two fixed files of the reports provider that Send to PC may
     * send: what FileProvider.getUriForFile gives for {@link #reportFile} (root name, then the file's
     * path under the root), built here because FileProvider cannot place a Windows path under its root
     * in unit tests.
     */
    public static Uri reportUri() {
        return new Uri.Builder().scheme("content").authority(BuildConfig.APPLICATION_ID + ".reports")
                .appendPath(REPORT_ROOT).appendPath(REPORT_NAME).build();
    }

    /** The latency CSV's content URI served by the reports provider for Send to PC (nightjar#7). */
    public static Uri latencyCsvUri() {
        return new Uri.Builder().scheme("content").authority(BuildConfig.APPLICATION_ID + ".reports")
                .appendPath(REPORT_ROOT).appendPath(LATENCY_CSV_REPORT_NAME).build();
    }

    /** The exact Nightjar-owned report URIs allowed through {@link FileTransferActivity#REPORT_ALIAS}. */
    public static Uri[] reportUris() {
        return new Uri[] {reportUri(), latencyCsvUri()};
    }

    private static final Object LATENCY_CSV_COPY_LOCK = new Object();

    static Uri copyLatencyCsv(Context context, File source) throws IOException {
        synchronized (LATENCY_CSV_COPY_LOCK) {
            File target = latencyCsvReportFile(context);
            File directory = target.getParentFile();
            if (!directory.isDirectory() && !directory.mkdirs()) {
                throw new IOException("Cannot create report directory");
            }
            File temp = new File(directory, LATENCY_CSV_REPORT_NAME + ".tmp");
            try (FileInputStream input = new FileInputStream(source);
                 FileOutputStream output = new FileOutputStream(temp)) {
                byte[] buffer = new byte[16384];
                int count;
                while ((count = input.read(buffer)) != -1) {
                    output.write(buffer, 0, count);
                }
            } catch (IOException e) {
                temp.delete();
                throw e;
            }
            if (!temp.renameTo(target)) {
                if (target.exists() && !target.delete()) {
                    temp.delete();
                    throw new IOException("Cannot replace previous latency CSV");
                }
                if (!temp.renameTo(target)) {
                    temp.delete();
                    throw new IOException("Cannot move latency CSV into place");
                }
            }
            return latencyCsvUri();
        }
    }

    /** The report's opening lines; the device line names exactly what device-specific fixes are gated on. */
    static String header() {
        return BuildConfig.BRAND_NAME + " " + BuildConfig.VERSION_NAME + " / Android API " + Build.VERSION.SDK_INT
                + "\nDevice: " + Build.MANUFACTURER + " " + Build.MODEL + ", hardware " + Build.HARDWARE
                + "\nRedacted event log for this app process, oldest first (up to " + RedactedLog.MAX_ENTRIES + " entries), times in UTC."
                + "\nAddresses, user-assigned device/host names, PINs, credentials and free-text diagnostic details are omitted.\n\n";
    }

    /** Writes the report to the reports provider's folder and returns its content URI. */
    static Uri write(Activity activity) throws IOException {
        File report = reportFile(activity);
        File directory = report.getParentFile();
        if (!directory.isDirectory() && !directory.mkdirs()) {
            throw new IOException("Cannot create report directory");
        }
        String text = header()
                + RecentStreams.section()
                + engineSection()
                + streamDiagnosticsSection()
                + headsetDiagnosticsSection()
                + "Last decoder configuration:\n" + decoderDiagnostics.get() + "\n\n"
                + "Last audio configuration:\n" + audioDiagnostics + "\n\n"
                + microphoneDiagnosticsSection()
                + usbDriverSection()
                + controllerRumbleSection()
                + controllerMotionSection()
                + usbDiagnosticsSection()
                + LimeLog.getRedactedLog() + "\n\nLast crash record:\n" + CrashCapture.lastReport(activity);
        try (FileOutputStream output = new FileOutputStream(report)) {
            output.write(text.getBytes(StandardCharsets.UTF_8));
        }
        return reportUri();
    }
}

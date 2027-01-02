/**
 * Two-minute opt-in headset probe activity for Meta Quest 3/3S, Valve Steam Frame, and Android XR.
 *
 * <p>Runs the OpenXR capability and quad/cylinder probe plus a real {@link android.app.Presentation#show()}
 * check, redacts every line through {@link ProblemReport#redactHeadsetText(String)}, publishes the
 * result to {@link ProblemReport}, writes {@code nightjar-xr-probe-report.txt}, and offers a
 * built-in "Send report" button right inside the probe.
 */
package com.limelight.xr;

import android.app.Activity;
import android.graphics.Color;
import android.graphics.Typeface;
import android.os.Build;
import android.os.Bundle;
import android.util.TypedValue;
import android.view.Gravity;
import android.widget.Button;
import android.widget.LinearLayout;
import android.widget.ScrollView;
import android.widget.TextView;

import com.limelight.utils.ProblemReport;

import java.io.File;
import java.io.FileOutputStream;
import java.io.IOException;
import java.nio.charset.StandardCharsets;
import java.util.concurrent.ExecutorService;
import java.util.concurrent.Executors;
import java.util.concurrent.Future;
import java.util.concurrent.TimeUnit;
import java.util.concurrent.atomic.AtomicBoolean;

/** Standalone probe activity compiled only with {@code -Popenxr=true}. */
public final class OpenXrProbeActivity extends Activity {
    public static final String REPORT_FILE_NAME = "nightjar-xr-probe-report.txt";

    private static final ExecutorService XR_PROBE_EXECUTOR = Executors.newSingleThreadExecutor(r -> {
        Thread t = new Thread(r, "Nightjar-XR-Probe");
        t.setDaemon(true);
        return t;
    });

    private TextView statusView;
    private TextView reportView;
    private Button sendButton;
    private final AtomicBoolean cancelled = new AtomicBoolean(false);
    private Future<?> probeFuture;

    @Override
    protected void onCreate(Bundle savedInstanceState) {
        super.onCreate(savedInstanceState);
        LinearLayout root = new LinearLayout(this);
        root.setOrientation(LinearLayout.VERTICAL);
        root.setBackgroundColor(Color.rgb(16, 18, 24));
        int pad = dp(24);
        root.setPadding(pad, pad, pad, pad);

        statusView = new TextView(this);
        statusView.setTextColor(Color.WHITE);
        statusView.setTextSize(TypedValue.COMPLEX_UNIT_SP, 20);
        statusView.setTypeface(Typeface.DEFAULT_BOLD);
        statusView.setText("Nightjar Headset Probe: running...");
        root.addView(statusView);

        reportView = new TextView(this);
        reportView.setTextColor(Color.rgb(210, 218, 232));
        reportView.setTextSize(TypedValue.COMPLEX_UNIT_SP, 13);
        reportView.setTypeface(Typeface.MONOSPACE);
        reportView.setPadding(0, dp(14), 0, dp(14));

        ScrollView scroll = new ScrollView(this);
        scroll.addView(reportView);
        root.addView(scroll, new LinearLayout.LayoutParams(
                LinearLayout.LayoutParams.MATCH_PARENT, 0, 1.0f));

        LinearLayout actions = new LinearLayout(this);
        actions.setOrientation(LinearLayout.HORIZONTAL);
        actions.setGravity(Gravity.END);

        sendButton = new Button(this);
        sendButton.setText("Send report");
        sendButton.setEnabled(false);
        sendButton.setOnClickListener(v -> ProblemReport.show(this));
        actions.addView(sendButton);

        Button closeButton = new Button(this);
        closeButton.setText("Exit to System");
        closeButton.setOnClickListener(v -> finish());
        LinearLayout.LayoutParams closeLp = new LinearLayout.LayoutParams(
                LinearLayout.LayoutParams.WRAP_CONTENT, LinearLayout.LayoutParams.WRAP_CONTENT);
        closeLp.setMarginStart(dp(12));
        actions.addView(closeButton, closeLp);

        root.addView(actions);
        setContentView(root);
        probeFuture = XR_PROBE_EXECUTOR.submit(this::runProbeWorker);
    }

    @Override
    protected void onDestroy() {
        cancelled.set(true);
        Future<?> future = probeFuture;
        probeFuture = null;
        if (future != null) {
            try { future.get(1500L, TimeUnit.MILLISECONDS); } catch (Exception ignored) {}
        }
        super.onDestroy();
    }

    private void runProbeWorker() {
        GlSurfaceTextureFallback egl = new GlSurfaceTextureFallback();
        String rawReport;
        String headline;
        try {
            boolean eglOk = egl.initEgl();
            long d = eglOk ? egl.getEglDisplayHandle() : 0L;
            long cfg = eglOk ? egl.getEglConfigHandle() : 0L;
            long ctx = eglOk ? egl.getEglContextHandle() : 0L;
            if (cancelled.get()) return;

            OpenXrVirtualDisplayHost.ProbeResult vdRes =
                    OpenXrVirtualDisplayHost.probeVirtualDisplayAndPresentation(this, 1920, 1080);
            if (cancelled.get()) return;

            String nativeReport = OpenXrScreenBridge.runProbe(this, d, cfg, ctx, Build.VERSION.SDK_INT);
            String vdLines = "virtual_display: " + vdRes.virtualDisplayCreated
                    + "\npresentation_shown: " + vdRes.presentationShown + "\n";
            if (nativeReport == null || nativeReport.isEmpty()) {
                headline = "Nightjar Headset Probe: FALLBACK (native probe unavailable)";
                rawReport = fallbackReport("native_probe_null", eglOk) + vdLines;
            } else {
                boolean passed = nativeReport.contains("failure: none")
                        && nativeReport.contains("ready_reached: true");
                headline = passed ? "Nightjar Headset Probe: PASS"
                        : "Nightjar Headset Probe: FALLBACK (see details below)";
                rawReport = nativeReport + vdLines;
            }
        } catch (Throwable t) {
            String msg = t.getMessage() == null ? "no_detail" : t.getMessage().replace('\n', ' ').replace('\r', ' ');
            headline = "Nightjar Headset Probe: FALLBACK (" + t.getClass().getSimpleName() + ")";
            rawReport = fallbackReport(t.getClass().getSimpleName() + ": " + msg, false);
        } finally {
            try { egl.releaseEgl(); egl.cleanupSurface(); } catch (Throwable ignored) {}
        }

        if (cancelled.get()) return;
        String safeReport = redactMultiline(rawReport);
        ProblemReport.setHeadsetDiagnostics(safeReport);
        String savedPath = writeReportFile(safeReport);
        final String uiHeadline = headline;
        final String uiBody = safeReport + "\nreport_saved: "
                + (savedPath != null ? REPORT_FILE_NAME : "write_failed");
        runOnUiThread(() -> {
            if (!cancelled.get() && !isFinishing() && !isDestroyed()) {
                statusView.setText(uiHeadline);
                reportView.setText(uiBody);
                sendButton.setEnabled(true);
            }
        });
    }

    static String redactMultiline(String raw) {
        return ProblemReport.redactHeadsetText(raw);
    }

    private String writeReportFile(String content) {
        File dir = getExternalFilesDir(null);
        if (dir == null) dir = getFilesDir();
        if (dir == null) return null;
        File out = new File(dir, REPORT_FILE_NAME);
        try (FileOutputStream fos = new FileOutputStream(out)) {
            fos.write(content.getBytes(StandardCharsets.UTF_8));
            fos.flush();
            return out.getAbsolutePath();
        } catch (IOException e) {
            return null;
        }
    }

    private static String fallbackReport(String reason, boolean eglOk) {
        return "# Nightjar Headset Probe (no personal data)\napi_level: " + Build.VERSION.SDK_INT
                + "\negl3_ready: " + eglOk + "\npath: flat_window\nfailure: " + reason + "\n";
    }

    private int dp(int value) {
        return Math.round(TypedValue.applyDimension(
                TypedValue.COMPLEX_UNIT_DIP, value, getResources().getDisplayMetrics()));
    }
}

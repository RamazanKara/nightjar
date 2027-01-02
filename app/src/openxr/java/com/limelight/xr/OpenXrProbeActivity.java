/**
 * Two-minute opt-in headset probe activity for Meta Quest 3/3S and Valve Steam Frame.
 *
 * <p>Starts once, runs the OpenXR capability and quad/cylinder layer probe on a worker thread,
 * shows a readable PASS/FALLBACK summary on screen, writes a zero-personal-data report file
 * ({@code nightjar-xr-probe-report.txt}) to app external files, and returns cleanly to the system
 * on exit or any error. Never freezes the headset.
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

/**
 * Minimal standalone probe launcher included only when building with {@code -Popenxr=true}.
 */
public final class OpenXrProbeActivity extends Activity {
    public static final String REPORT_FILE_NAME = "nightjar-xr-probe-report.txt";

    private TextView statusView;
    private TextView reportView;
    private volatile boolean finished;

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
        LinearLayout.LayoutParams scrollLp = new LinearLayout.LayoutParams(
                LinearLayout.LayoutParams.MATCH_PARENT, 0, 1.0f);
        root.addView(scroll, scrollLp);

        Button closeButton = new Button(this);
        closeButton.setText("Exit to System");
        closeButton.setOnClickListener(v -> finish());
        LinearLayout.LayoutParams btnLp = new LinearLayout.LayoutParams(
                LinearLayout.LayoutParams.WRAP_CONTENT, LinearLayout.LayoutParams.WRAP_CONTENT);
        btnLp.gravity = Gravity.END;
        root.addView(closeButton, btnLp);

        setContentView(root);
        startProbeThread();
    }

    @Override
    protected void onDestroy() {
        finished = true;
        super.onDestroy();
    }

    private void startProbeThread() {
        Thread worker = new Thread(this::runProbeWorker, "Nightjar-XR-Probe");
        worker.setDaemon(true);
        worker.start();
    }

    private void runProbeWorker() {
        GlSurfaceTextureFallback egl = new GlSurfaceTextureFallback();
        String reportText;
        String headline;
        try {
            boolean eglOk = egl.initEgl();
            long display = eglOk ? egl.getEglDisplayHandle() : 0L;
            long config = eglOk ? egl.getEglConfigHandle() : 0L;
            long context = eglOk ? egl.getEglContextHandle() : 0L;

            boolean virtualDisplayOk = OpenXrVirtualDisplayHost.probeVirtualDisplaySupport(
                    this, 1920, 1080);

            String nativeReport = OpenXrScreenBridge.runProbe(
                    this,
                    display,
                    config,
                    context,
                    Build.VERSION.SDK_INT);
            if (nativeReport == null || nativeReport.isEmpty()) {
                headline = "Nightjar Headset Probe: FALLBACK (native probe unavailable)";
                reportText = fallbackReport("native_probe_returned_null", eglOk)
                        + "virtual_display_presentation=" + virtualDisplayOk + "\n";
            } else {
                boolean passed = nativeReport.contains("failure_reason=none");
                headline = passed
                        ? "Nightjar Headset Probe: PASS"
                        : "Nightjar Headset Probe: FALLBACK (see details below)";
                reportText = nativeReport
                        + "virtual_display_presentation=" + virtualDisplayOk + "\n";
            }
        } catch (Throwable t) {
            headline = "Nightjar Headset Probe: FALLBACK (" + t.getClass().getSimpleName() + ")";
            reportText = fallbackReport(t.getClass().getSimpleName() + ": " + safeMessage(t), false);
        } finally {
            try {
                egl.releaseEgl();
                egl.cleanupSurface();
            } catch (Throwable ignored) {
                // Always return cleanly to the system.
            }
        }

        ProblemReport.setHeadsetDiagnostics(reportText);
        String savedPath = writeReportFile(reportText);
        final String uiHeadline = headline;
        final String uiBody = reportText + "\nreport_saved=" + (savedPath != null ? REPORT_FILE_NAME : "write_failed");
        if (!finished) {
            runOnUiThread(() -> {
                if (!isFinishing() && !isDestroyed()) {
                    statusView.setText(uiHeadline);
                    reportView.setText(uiBody);
                }
            });
        }
    }

    private String writeReportFile(String content) {
        File dir = getExternalFilesDir(null);
        if (dir == null) {
            dir = getFilesDir();
        }
        if (dir == null) {
            return null;
        }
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
        return "# Nightjar OpenXR Headset Probe Report (no personal data)\n"
                + "android_api_level=" + Build.VERSION.SDK_INT + "\n"
                + "egl3_pbuffer_ready=" + eglOk + "\n"
                + "video_path=FlatWindowFallback\n"
                + "failure_reason=" + reason + "\n";
    }

    private static String safeMessage(Throwable t) {
        String msg = t.getMessage();
        return msg == null ? "no_detail" : msg.replace('\n', ' ').replace('\r', ' ');
    }

    private int dp(int value) {
        return Math.round(TypedValue.applyDimension(
                TypedValue.COMPLEX_UNIT_DIP, value, getResources().getDisplayMetrics()));
    }
}

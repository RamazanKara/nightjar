/**
 * Standalone {@link VirtualDisplay} + {@link Presentation} capability probe used by
 * {@link OpenXrProbeActivity} to report whether a headset OS permits app-owned virtual displays
 * and real {@link Presentation#show()} calls without privileged permissions.
 *
 * <p>Intentionally does NOT set {@code VIRTUAL_DISPLAY_FLAG_SECURE}: {@code FLAG_SECURE} screens
 * such as {@code PinGate} and {@code PrivateNetworks} stay on the headset's native 2D panel (H7).
 */
package com.limelight.xr;

import android.app.Activity;
import android.app.Presentation;
import android.content.Context;
import android.graphics.SurfaceTexture;
import android.hardware.display.DisplayManager;
import android.hardware.display.VirtualDisplay;
import android.os.Build;
import android.view.Display;
import android.view.Surface;
import android.view.View;

import java.util.concurrent.CountDownLatch;
import java.util.concurrent.TimeUnit;

/**
 * Capability probe for {@link VirtualDisplay} + {@link Presentation} support on headset OSes.
 */
public final class OpenXrVirtualDisplayHost {
    private static final String DISPLAY_NAME = "NightjarXR-Probe";

    private OpenXrVirtualDisplayHost() {}

    /** Result of probing both {@link VirtualDisplay} creation and real {@link Presentation#show()}. */
    public static final class ProbeResult {
        public final boolean virtualDisplayCreated;
        public final boolean presentationShown;

        public ProbeResult(boolean virtualDisplayCreated, boolean presentationShown) {
            this.virtualDisplayCreated = virtualDisplayCreated;
            this.presentationShown = presentationShown;
        }
    }

    /**
     * Creates a detached {@link SurfaceTexture} (never colliding with active EGL texture 0),
     * creates an app-owned {@link VirtualDisplay}, and genuinely calls {@link Presentation#show()}
     * and {@link Presentation#dismiss()} on the UI thread (H6).
     */
    public static ProbeResult probeVirtualDisplayAndPresentation(
            Activity activity, int width, int height) {
        if (activity == null || activity.isFinishing() || activity.isDestroyed()) {
            return new ProbeResult(false, false);
        }
        DisplayManager dm = (DisplayManager) activity.getSystemService(Context.DISPLAY_SERVICE);
        if (dm == null) {
            return new ProbeResult(false, false);
        }
        SurfaceTexture st = null;
        Surface surface = null;
        VirtualDisplay vd = null;
        boolean vdOk = false;
        final boolean[] presOk = new boolean[1];
        try {
            st = Build.VERSION.SDK_INT >= Build.VERSION_CODES.O
                    ? new SurfaceTexture(false)
                    : new SurfaceTexture(0);
            st.setDefaultBufferSize(Math.max(1, width), Math.max(1, height));
            surface = new Surface(st);
            vd = dm.createVirtualDisplay(
                    DISPLAY_NAME,
                    Math.max(1, width),
                    Math.max(1, height),
                    240,
                    surface,
                    DisplayManager.VIRTUAL_DISPLAY_FLAG_OWN_CONTENT_ONLY);
            Display display = vd == null ? null : vd.getDisplay();
            vdOk = display != null;
            if (vdOk) {
                final Display targetDisplay = display;
                final CountDownLatch latch = new CountDownLatch(1);
                activity.runOnUiThread(() -> {
                    Presentation testPres = null;
                    try {
                        if (!activity.isFinishing() && !activity.isDestroyed()) {
                            testPres = new Presentation(activity, targetDisplay);
                            testPres.setContentView(new View(activity));
                            testPres.show();
                            presOk[0] = testPres.isShowing();
                        }
                    } catch (Throwable ignored) {
                        presOk[0] = false;
                    } finally {
                        if (testPres != null) {
                            try {
                                testPres.dismiss();
                            } catch (Throwable ignored) {
                                // Best-effort probe cleanup.
                            }
                        }
                        latch.countDown();
                    }
                });
                latch.await(2L, TimeUnit.SECONDS);
            }
            return new ProbeResult(vdOk, presOk[0]);
        } catch (Throwable ignored) {
            return new ProbeResult(vdOk, presOk[0]);
        } finally {
            if (vd != null) {
                try {
                    vd.release();
                } catch (Throwable ignored) {
                    // Best-effort probe cleanup.
                }
            }
            if (surface != null) {
                surface.release();
            }
            if (st != null) {
                st.release();
            }
        }
    }
}

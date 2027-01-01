/**
 * Draws a real Nightjar Android {@link View} hierarchy (such as Control Center or in-stream
 * dialogs) directly onto an OpenXR quad/cylinder {@link Surface} via {@link VirtualDisplay} and
 * {@link Presentation}, translating OpenXR pointer rays into standard Android {@link MotionEvent}s
 * with zero privileged permissions.
 *
 * <p>When a live game stream starts, {@link #releaseSurfaceForStream()} detaches the virtual
 * display so {@code MediaCodecDecoderRenderer.setRenderTarget} takes the exact same OpenXR
 * {@link Surface} directly with zero copy.
 */
package com.limelight.xr;

import android.app.Presentation;
import android.content.Context;
import android.graphics.SurfaceTexture;
import android.hardware.display.DisplayManager;
import android.hardware.display.VirtualDisplay;
import android.os.SystemClock;
import android.view.Display;
import android.view.InputDevice;
import android.view.MotionEvent;
import android.view.Surface;
import android.view.View;

/**
 * Opt-in bridge hosting real Nightjar views on an OpenXR surface without a duplicate menu UI.
 */
public final class OpenXrVirtualDisplayHost implements AutoCloseable {
    private static final String DISPLAY_NAME = "NightjarXR";

    private final Context context;
    private final int width;
    private final int height;
    private final int densityDpi;

    private VirtualDisplay virtualDisplay;
    private Presentation presentation;
    private View rootView;
    private boolean pointerDown;
    private long pointerDownTimeMs;

    public OpenXrVirtualDisplayHost(Context context, int width, int height, int densityDpi) {
        this.context = context;
        this.width = Math.max(1, width);
        this.height = Math.max(1, height);
        this.densityDpi = Math.max(120, densityDpi);
    }

    /**
     * Attaches a {@link VirtualDisplay} and {@link Presentation} onto {@code surface} and renders
     * {@code contentView} into it. Returns {@code false} if the platform refuses virtual displays
     * (caller stays on the headset's native 2D system panel).
     */
    public boolean attach(Surface surface, View contentView) {
        if (surface == null || contentView == null) {
            return false;
        }
        detach();
        DisplayManager dm = (DisplayManager) context.getSystemService(Context.DISPLAY_SERVICE);
        if (dm == null) {
            return false;
        }
        try {
            virtualDisplay = dm.createVirtualDisplay(
                    DISPLAY_NAME,
                    width,
                    height,
                    densityDpi,
                    surface,
                    DisplayManager.VIRTUAL_DISPLAY_FLAG_OWN_CONTENT_ONLY);
            if (virtualDisplay == null) {
                return false;
            }
            Display display = virtualDisplay.getDisplay();
            if (display == null) {
                detach();
                return false;
            }
            presentation = new Presentation(context, display);
            presentation.setContentView(contentView);
            presentation.show();
            rootView = presentation.getWindow() != null
                    ? presentation.getWindow().getDecorView()
                    : contentView;
            return true;
        } catch (Throwable ignored) {
            detach();
            return false;
        }
    }

    /**
     * Forwards an OpenXR controller or hand-pinch ray hit in virtual display pixel coordinates
     * straight into the hosted Nightjar view via {@link View#dispatchTouchEvent(MotionEvent)}
     * (no {@code INJECT_EVENTS} signature permission needed).
     */
    public boolean dispatchPointerRay(float x, float y, boolean primaryDown, float scrollV) {
        View target = rootView;
        if (target == null) {
            return false;
        }
        long now = SystemClock.uptimeMillis();
        boolean handled = false;
        if (primaryDown && !pointerDown) {
            pointerDown = true;
            pointerDownTimeMs = now;
            MotionEvent ev = MotionEvent.obtain(pointerDownTimeMs, now, MotionEvent.ACTION_DOWN, x, y, 0);
            ev.setSource(InputDevice.SOURCE_TOUCHSCREEN);
            handled = target.dispatchTouchEvent(ev);
            ev.recycle();
        } else if (primaryDown) {
            MotionEvent ev = MotionEvent.obtain(pointerDownTimeMs, now, MotionEvent.ACTION_MOVE, x, y, 0);
            ev.setSource(InputDevice.SOURCE_TOUCHSCREEN);
            handled = target.dispatchTouchEvent(ev);
            ev.recycle();
        } else if (pointerDown) {
            pointerDown = false;
            MotionEvent ev = MotionEvent.obtain(pointerDownTimeMs, now, MotionEvent.ACTION_UP, x, y, 0);
            ev.setSource(InputDevice.SOURCE_TOUCHSCREEN);
            handled = target.dispatchTouchEvent(ev);
            ev.recycle();
        } else {
            MotionEvent hover = MotionEvent.obtain(now, now, MotionEvent.ACTION_HOVER_MOVE, x, y, 0);
            hover.setSource(InputDevice.SOURCE_MOUSE);
            handled = target.dispatchGenericMotionEvent(hover);
            hover.recycle();
        }

        if (Math.abs(scrollV) > 0.01f) {
            MotionEvent.PointerProperties[] props = {new MotionEvent.PointerProperties()};
            props[0].id = 0;
            props[0].toolType = MotionEvent.TOOL_TYPE_MOUSE;
            MotionEvent.PointerCoords[] coords = {new MotionEvent.PointerCoords()};
            coords[0].x = x;
            coords[0].y = y;
            coords[0].setAxisValue(MotionEvent.AXIS_VSCROLL, scrollV);
            MotionEvent scroll = MotionEvent.obtain(
                    now, now, MotionEvent.ACTION_SCROLL, 1, props, coords,
                    0, 0, 1.0f, 1.0f, 0, 0, InputDevice.SOURCE_MOUSE, 0);
            target.dispatchGenericMotionEvent(scroll);
            scroll.recycle();
        }
        return handled;
    }

    /**
     * Detaches the virtual display without releasing the OpenXR {@link Surface}, handing that
     * same surface cleanly to {@code MediaCodecDecoderRenderer.setRenderTarget}.
     */
    public void releaseSurfaceForStream() {
        detach();
    }

    /**
     * Lightweight capability check used by {@link OpenXrProbeActivity}: tests whether Horizon OS
     * or Steam Frame / Lepton allows creating an app-owned {@link VirtualDisplay} onto a Surface.
     */
    public static boolean probeVirtualDisplaySupport(Context context, int width, int height) {
        DisplayManager dm = (DisplayManager) context.getSystemService(Context.DISPLAY_SERVICE);
        if (dm == null) {
            return false;
        }
        SurfaceTexture st = null;
        Surface surface = null;
        VirtualDisplay vd = null;
        try {
            st = new SurfaceTexture(0);
            st.setDefaultBufferSize(Math.max(1, width), Math.max(1, height));
            surface = new Surface(st);
            vd = dm.createVirtualDisplay(
                    DISPLAY_NAME + "-Probe",
                    Math.max(1, width),
                    Math.max(1, height),
                    240,
                    surface,
                    DisplayManager.VIRTUAL_DISPLAY_FLAG_OWN_CONTENT_ONLY);
            return vd != null && vd.getDisplay() != null;
        } catch (Throwable ignored) {
            return false;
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

    private void detach() {
        pointerDown = false;
        rootView = null;
        if (presentation != null) {
            try {
                presentation.dismiss();
            } catch (Throwable ignored) {
                // Ignore dismiss races during teardown.
            }
            presentation = null;
        }
        if (virtualDisplay != null) {
            try {
                virtualDisplay.release();
            } catch (Throwable ignored) {
                // Ignore release races during teardown.
            }
            virtualDisplay = null;
        }
    }

    @Override
    public void close() {
        detach();
    }
}

/**
 * Opt-in immersive "Big screen" VR stream activity extending Nightjar's real {@link Game} activity.
 *
 * <p>Inherits Nightjar's real {@code NvConnection}, {@code MediaCodecDecoderRenderer},
 * {@code AndroidAudioRenderer} (normal stream sound), {@code ControllerHandler}, and
 * {@code UsbDriverService} (paired Bluetooth and USB controllers — H4). Supplies the OpenXR video
 * swapchain surface directly via {@link OpenXrScreenHost}, renders the slim 6-button bar, routes
 * headset sleep/wake through {@code MediaCodecDecoderRenderer.hideOutput()} /
 * {@code showOutput(Surface)} + IDR keyframe request (C7), preserves layout across recreation and
 * releases idle UI swapchains on low memory (H7), and exits cleanly back to the 2D panel.
 */
package com.limelight.xr;

import android.content.ComponentCallbacks2;
import android.content.Context;
import android.hardware.input.InputManager;
import android.os.Bundle;
import android.view.InputDevice;
import android.view.Surface;
import android.view.View;
import android.widget.Toast;

import com.limelight.Game;
import com.limelight.nvstream.NvConnection;

import java.util.Locale;

/**
 * Entry point for the "2D panel + Big screen" headset route, compiled only with {@code -Popenxr=true}.
 */
public final class OpenXrBigScreenActivity extends Game
        implements OpenXrScreenHost.LifecycleListener, OpenXrScreenHost.InputCallbacks {
    private static final String STATE_WIDTH_METERS = "nightjar.xr.widthMeters";
    private static final String STATE_DISTANCE_METERS = "nightjar.xr.distanceMeters";
    private static final String STATE_CURVE = "nightjar.xr.curve";
    private static final String STATE_PASSTHROUGH = "nightjar.xr.passthrough";

    /** Meta / Oculus USB & Bluetooth vendor ID (built-in Quest controllers). */
    private static final int VENDOR_META_OCULUS = 0x2833;
    /** Valve USB & Bluetooth vendor ID (filtered by XR product/name below). */
    private static final int VENDOR_VALVE = 0x28DE;

    private OpenXrScreenHost screenHost;
    private OpenXrVirtualDisplayHost virtualDisplayHost;
    private InputManager inputManager;

    private float layoutWidthMeters = 2.6f;
    private float layoutDistanceMeters = 2.5f;
    private float layoutCurve = 0.35f;
    private boolean layoutPassthrough;
    private boolean uiOverlayShown;

    @Override
    protected boolean usesExternalXrSurface() {
        return true;
    }

    @Override
    protected void onCreate(Bundle savedInstanceState) {
        if (savedInstanceState != null) {
            layoutWidthMeters = savedInstanceState.getFloat(STATE_WIDTH_METERS, layoutWidthMeters);
            layoutDistanceMeters = savedInstanceState.getFloat(STATE_DISTANCE_METERS, layoutDistanceMeters);
            layoutCurve = savedInstanceState.getFloat(STATE_CURVE, layoutCurve);
            layoutPassthrough = savedInstanceState.getBoolean(STATE_PASSTHROUGH, layoutPassthrough);
        }

        super.onCreate(savedInstanceState);
        if (isFinishing() || isDestroyed()) {
            return;
        }

        inputManager = (InputManager) getSystemService(Context.INPUT_SERVICE);
        int width = getRequestedStreamWidth();
        int height = getRequestedStreamHeight();
        float fps = getRequestedStreamFps();

        screenHost = new OpenXrScreenHost(this, width, height, fps, this, this);
        boolean started = screenHost.start(
                layoutWidthMeters, layoutDistanceMeters, layoutCurve, layoutPassthrough);
        if (!started || screenHost.getVideoSurface() == null) {
            Toast.makeText(this, "OpenXR Big screen unavailable on this device", Toast.LENGTH_LONG).show();
            finish();
            return;
        }

        virtualDisplayHost = new OpenXrVirtualDisplayHost(this, width, height, 240);
        // Bind MediaCodec directly to the OpenXR video surface and start the real stream + audio.
        attachXrVideoSurface(screenHost.getVideoSurface(), width, height);
    }

    @Override
    protected void onSaveInstanceState(Bundle outState) {
        super.onSaveInstanceState(outState);
        outState.putFloat(STATE_WIDTH_METERS, layoutWidthMeters);
        outState.putFloat(STATE_DISTANCE_METERS, layoutDistanceMeters);
        outState.putFloat(STATE_CURVE, layoutCurve);
        outState.putBoolean(STATE_PASSTHROUGH, layoutPassthrough);
    }

    @Override
    public void onTrimMemory(int level) {
        super.onTrimMemory(level);
        if (level >= ComponentCallbacks2.TRIM_MEMORY_RUNNING_LOW && !uiOverlayShown) {
            if (virtualDisplayHost != null) {
                virtualDisplayHost.releaseSurfaceForStream();
            }
            if (screenHost != null) {
                screenHost.releaseIdleUiSurface();
            }
        }
    }

    /** Attaches a real Nightjar {@link View} (such as Control Center) lazily to the UI swapchain. */
    public void showNightjarOverlayView(View contentView) {
        if (screenHost == null || virtualDisplayHost == null || contentView == null) {
            return;
        }
        screenHost.requestUiSurface(uiSurface -> {
            if (isFinishing() || isDestroyed() || virtualDisplayHost == null) {
                return;
            }
            if (virtualDisplayHost.attach(uiSurface, contentView)) {
                uiOverlayShown = true;
                screenHost.notifyUiFrameReady();
                screenHost.setUiOverlayVisible(true);
            }
        });
    }

    /** Hides any attached Nightjar UI overlay and returns focus straight to the live stream. */
    public void hideNightjarOverlayView() {
        uiOverlayShown = false;
        if (virtualDisplayHost != null) {
            virtualDisplayHost.cancelPointer();
            virtualDisplayHost.releaseSurfaceForStream();
        }
        if (screenHost != null) {
            screenHost.setUiOverlayVisible(false);
        }
    }

    // ---- OpenXrScreenHost.LifecycleListener ----

    @Override
    public void onXrSessionStopping() {
        runOnUiThread(() -> {
            if (virtualDisplayHost != null) {
                virtualDisplayHost.cancelPointer();
            }
            // Detach MediaCodec onto a draining ImageReader sink so Quest 3 does not stall (C7).
            hideXrStreamOutput();
        });
    }

    @Override
    public void onXrStreamRebindNeeded(Surface streamSurface) {
        runOnUiThread(() -> {
            if (isFinishing() || isDestroyed()) {
                return;
            }
            if (!showXrStreamOutput(streamSurface)) {
                reconnectXrStream();
            }
        });
    }

    @Override
    public void onXrSessionExited() {
        runOnUiThread(() -> {
            if (!isFinishing()) {
                finish();
            }
        });
    }

    // ---- OpenXrScreenHost.InputCallbacks ----

    @Override
    public NvConnection getActiveConnection() {
        return super.getActiveConnection();
    }

    @Override
    public boolean hasExternalHardwareGamepad() {
        // USB controllers claimed by Nightjar's UsbDriverService always win slot 0 (H4).
        if (super.hasUsbHardwareGamepad()) {
            return true;
        }
        if (!super.hasExternalHardwareGamepad()) {
            return false;
        }
        // Filter out built-in headset XR controllers (Meta/Oculus/Valve Frame) so they never
        // falsely silence themselves when horizon/lepton exposes a companion InputDevice (H4).
        InputManager im = inputManager;
        if (im == null) {
            return true;
        }
        for (int id : im.getInputDeviceIds()) {
            InputDevice dev = im.getInputDevice(id);
            if (dev == null || dev.isVirtual()) {
                continue;
            }
            if (isBuiltInHeadsetController(dev.getVendorId(), dev.getName())) {
                continue;
            }
            int sources = dev.getSources();
            boolean hasGamepad = (sources & InputDevice.SOURCE_GAMEPAD) == InputDevice.SOURCE_GAMEPAD;
            boolean hasJoystick = (sources & InputDevice.SOURCE_JOYSTICK) == InputDevice.SOURCE_JOYSTICK;
            if (hasGamepad || hasJoystick) {
                return true;
            }
        }
        return false;
    }

    /**
     * Identifies built-in headset XR controllers by vendor ID and known XR model strings without
     * misclassifying standard Xbox, DualSense, or Steam Deck/Steam Controller gamepads (H4).
     */
    static boolean isBuiltInHeadsetController(int vendorId, String name) {
        if (vendorId == VENDOR_META_OCULUS) {
            return true;
        }
        if (name == null) {
            return false;
        }
        String lower = name.toLowerCase(Locale.ROOT);
        if (vendorId == VENDOR_VALVE && (lower.contains("frame") || lower.contains("knuckles") || lower.contains("index"))) {
            return true;
        }
        return lower.contains("oculus")
                || lower.contains("meta touch")
                || lower.contains("quest 3")
                || lower.contains("quest 2")
                || lower.contains("quest pro")
                || lower.contains("quest controller")
                || lower.contains("valve frame");
    }

    @Override
    public void onUiPointerRay(float x, float y, boolean primaryDown, float scrollV) {
        runOnUiThread(() -> {
            if (virtualDisplayHost != null) {
                virtualDisplayHost.dispatchPointerRay(x, y, primaryDown, scrollV);
            }
        });
    }

    @Override
    public void onUiPointerCancel() {
        runOnUiThread(() -> {
            if (virtualDisplayHost != null) {
                virtualDisplayHost.cancelPointer();
            }
        });
    }

    @Override
    public void onBarExitRequested() {
        runOnUiThread(() -> {
            if (!isFinishing()) {
                finish();
            }
        });
    }

    @Override
    public void onLayoutChangedByBar(
            float widthMeters, float distanceMeters, float curve, boolean passthrough) {
        layoutWidthMeters = widthMeters;
        layoutDistanceMeters = distanceMeters;
        layoutCurve = curve;
        layoutPassthrough = passthrough;
    }

    @Override
    protected void onDestroy() {
        if (screenHost != null) {
            screenHost.requestReleaseHeldInputs();
        }
        if (virtualDisplayHost != null) {
            virtualDisplayHost.close();
            virtualDisplayHost = null;
        }
        // Detach MediaCodec from the XR surface before tearing down OpenXR/SurfaceTexture (C2).
        hideXrStreamOutput();
        super.onDestroy();
        if (screenHost != null) {
            screenHost.close();
            screenHost = null;
        }
    }
}

/**
 * Opt-in immersive "Big screen" VR stream activity extending Nightjar's real {@link Game} activity.
 *
 * <p>Inherits Nightjar's real {@code NvConnection}, {@code MediaCodecDecoderRenderer},
 * {@code AndroidAudioRenderer}, {@code ControllerHandler}, and {@code UsbDriverService} (H4).
 * Supplies the OpenXR video swapchain surface via {@link OpenXrScreenHost}, renders the slim
 * 6-button bar, parks and resumes the stream across headset sleep ({@link #holdsStreamAcrossXrSleep()}),
 * leaves Big Screen immediately on {@code Back}, and detaches {@code MediaCodec} strictly before
 * OpenXR swapchain/EGL teardown.
 */
package com.limelight.xr;

import android.content.Context;
import android.hardware.input.InputManager;
import android.os.Build;
import android.os.Bundle;
import android.view.InputDevice;
import android.view.KeyEvent;
import android.view.Surface;
import android.widget.Toast;
import android.window.OnBackInvokedCallback;
import android.window.OnBackInvokedDispatcher;

import com.limelight.Game;
import com.limelight.binding.input.ControllerHandler;
import com.limelight.nvstream.NvConnection;

import java.util.Locale;

/** Entry point for the "2D panel + Big screen" headset route, compiled only with {@code -Popenxr=true}. */
public final class OpenXrBigScreenActivity extends Game
        implements OpenXrScreenHost.LifecycleListener, OpenXrScreenHost.InputCallbacks {
    private static final float DEFAULT_WIDTH_METERS = 2.6f;
    private static final float DEFAULT_DISTANCE_METERS = 2.5f;
    private static final float DEFAULT_CURVE = 0.35f;
    private static final int VENDOR_META_OCULUS = 0x2833;
    private static final int VENDOR_VALVE = 0x28DE;

    private OpenXrScreenHost screenHost;
    private InputManager inputManager;
    private Object backInvokedCallback;
    private volatile boolean cachedExternalGamepad;
    private boolean xrOutputParked;

    private final InputManager.InputDeviceListener inputDeviceListener =
            new InputManager.InputDeviceListener() {
                @Override public void onInputDeviceAdded(int id) { refreshExternalGamepadCache(); }
                @Override public void onInputDeviceRemoved(int id) { refreshExternalGamepadCache(); }
                @Override public void onInputDeviceChanged(int id) { refreshExternalGamepadCache(); }
            };

    @Override protected boolean usesExternalXrSurface() { return true; }
    @Override protected boolean holdsStreamAcrossXrSleep() { return true; }

    @Override
    protected void onCreate(Bundle savedInstanceState) {
        super.onCreate(savedInstanceState);
        if (isFinishing() || isDestroyed()) return;

        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU) {
            OnBackInvokedCallback cb = this::leaveBigScreen;
            backInvokedCallback = cb;
            getOnBackInvokedDispatcher().registerOnBackInvokedCallback(
                    OnBackInvokedDispatcher.PRIORITY_OVERLAY, cb);
        }
        inputManager = (InputManager) getSystemService(Context.INPUT_SERVICE);
        if (inputManager != null) {
            inputManager.registerInputDeviceListener(inputDeviceListener, null);
            refreshExternalGamepadCache();
        }

        int width = getRequestedStreamWidth();
        int height = getRequestedStreamHeight();
        float fps = getRequestedStreamFps();
        screenHost = new OpenXrScreenHost(this, width, height, fps, this, this);
        if (!screenHost.start(DEFAULT_WIDTH_METERS, DEFAULT_DISTANCE_METERS, DEFAULT_CURVE, false)
                || screenHost.getVideoSurface() == null) {
            Toast.makeText(this, "OpenXR Big screen unavailable on this device", Toast.LENGTH_LONG).show();
            finish();
            return;
        }
        attachXrVideoSurface(screenHost.getVideoSurface(), width, height);
    }

    @Override
    protected void onStop() {
        if (!isFinishing() && !isChangingConfigurations()) {
            xrOutputParked = true;
        }
        super.onStop();
    }

    @Override
    protected void onStart() {
        super.onStart();
        if (xrOutputParked && screenHost != null && screenHost.isSessionRunning()
                && screenHost.getVideoSurface() != null) {
            unparkXrStream(screenHost.getVideoSurface());
        }
    }

    /** Back must always leave Big Screen cleanly instead of opening an unseen 2D overlay menu. */
    @Override
    public void onBackPressed() {
        leaveBigScreen();
    }

    @Override
    public boolean dispatchKeyEvent(KeyEvent event) {
        if (event != null && event.getKeyCode() == KeyEvent.KEYCODE_BACK) {
            if (event.getAction() == KeyEvent.ACTION_UP && !event.isCanceled()) {
                leaveBigScreen();
            }
            return true;
        }
        return super.dispatchKeyEvent(event);
    }

    private void leaveBigScreen() {
        if (!isFinishing()) finish();
    }

    private void parkXrStream() {
        xrOutputParked = true;
        silenceXrStreamForSleep();
        hideXrStreamOutput();
    }

    private void unparkXrStream(Surface streamSurface) {
        if (isFinishing() || isDestroyed() || streamSurface == null) return;
        xrOutputParked = false;
        restoreXrStreamAfterWake();
        if (!showXrStreamOutput(streamSurface)) {
            reconnectXrStream();
        }
    }

    @Override public void onXrSessionStopping() { runOnUiThread(this::parkXrStream); }
    @Override public void onXrStreamRebindNeeded(Surface s) { runOnUiThread(() -> unparkXrStream(s)); }
    @Override public void onXrSessionExited() { runOnUiThread(this::leaveBigScreen); }
    @Override public void onBarExitRequested() { runOnUiThread(this::leaveBigScreen); }
    @Override public NvConnection getActiveConnection() { return super.getActiveConnection(); }

    @Override
    public boolean hasExternalHardwareGamepad() {
        return super.hasUsbHardwareGamepad() || cachedExternalGamepad;
    }

    private void refreshExternalGamepadCache() {
        InputManager im = inputManager;
        if (im == null) { cachedExternalGamepad = false; return; }
        boolean found = false;
        for (int id : im.getInputDeviceIds()) {
            InputDevice dev = im.getInputDevice(id);
            if (dev == null || dev.isVirtual()
                    || isBuiltInHeadsetController(dev.getVendorId(), dev.getName())) continue;
            if (ControllerHandler.isPlayerPad(dev)) { found = true; break; }
        }
        cachedExternalGamepad = found;
    }

    static boolean isBuiltInHeadsetController(int vendorId, String name) {
        if (vendorId == VENDOR_META_OCULUS) return true;
        if (name == null) return false;
        String lower = name.toLowerCase(Locale.ROOT);
        if (vendorId == VENDOR_VALVE
                && (lower.contains("frame") || lower.contains("knuckles") || lower.contains("index"))) {
            return true;
        }
        return lower.contains("oculus") || lower.contains("meta touch")
                || lower.contains("quest 3") || lower.contains("quest 2")
                || lower.contains("quest pro") || lower.contains("quest controller")
                || lower.contains("valve frame");
    }

    @Override
    protected void onDestroy() {
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU && backInvokedCallback != null) {
            getOnBackInvokedDispatcher().unregisterOnBackInvokedCallback(
                    (OnBackInvokedCallback) backInvokedCallback);
            backInvokedCallback = null;
        }
        if (inputManager != null) {
            inputManager.unregisterInputDeviceListener(inputDeviceListener);
            inputManager = null;
        }
        if (screenHost != null) screenHost.requestReleaseHeldInputs();
        // Strictly detach MediaCodec and shut down Game BEFORE unblocking OpenXR surface/EGL teardown.
        hideXrStreamOutput();
        super.onDestroy();
        // A headset asleep kept links waiting past onStop; the stream is over now.
        com.limelight.preferences.LinkGate.release(this, this);
        if (screenHost != null) {
            screenHost.notifyDecoderDetached();
            screenHost.close();
            screenHost = null;
        }
    }
}

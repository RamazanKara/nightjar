/**
 * Opt-in immersive "Big screen" VR stream activity extending Nightjar's real {@link Game} activity.
 *
 * <p>All sleep, wake, swapchain recreate, in-place reconnect, and leave transitions run through a
 * single UI-thread state machine ({@link OpenXrWakeCoordinator}). Reconnects stay inside this
 * Activity and OpenXR session (never spawning a second Activity), and teardown always waits
 * boundedly for {@code MediaCodec} to release the surface before destroying OpenXR swapchains/EGL.
 */
package com.limelight.xr;

import android.content.Context;
import android.hardware.input.InputManager;
import android.os.Build;
import android.os.Bundle;
import android.os.Handler;
import android.os.Looper;
import android.os.SystemClock;
import android.view.InputDevice;
import android.view.KeyEvent;
import android.view.Surface;
import android.widget.Toast;
import android.window.OnBackInvokedCallback;
import android.window.OnBackInvokedDispatcher;

import com.limelight.Game;
import com.limelight.LimeLog;
import com.limelight.binding.input.ControllerHandler;
import com.limelight.binding.video.MediaCodecDecoderRenderer;
import com.limelight.nvstream.NvConnection;

import java.util.Locale;

/** Entry point for the "2D panel + Big screen" headset route, compiled only with {@code -Popenxr=true}. */
public final class OpenXrBigScreenActivity extends Game
        implements OpenXrScreenHost.LifecycleListener, OpenXrScreenHost.InputCallbacks {
    private static final float DEFAULT_WIDTH_METERS = 2.6f, DEFAULT_DISTANCE_METERS = 2.5f, DEFAULT_CURVE = 0.35f;
    private static final int VENDOR_META_OCULUS = 0x2833, VENDOR_VALVE = 0x28DE;
    private static final long POLL_INTERVAL_MS = 100L, RECONNECT_RETRY_DELAY_MS = 750L, DECODER_STOP_WAIT_MS = 1500L;
    private static java.lang.ref.WeakReference<OpenXrBigScreenActivity> activeBigScreen;

    private OpenXrScreenHost screenHost;
    private Surface currentSurface;
    private InputManager inputManager;
    private Object backInvokedCallback;
    private volatile boolean cachedExternalGamepad;
    private int currentVideoWidth, currentVideoHeight, pollGen;
    private final OpenXrWakeCoordinator coordinator = new OpenXrWakeCoordinator();
    private final Handler uiHandler = new Handler(Looper.getMainLooper());

    private final Runnable pollTick = new Runnable() {
        @Override public void run() {
            if (isFinishing() || isDestroyed() || screenHost == null) return;
            applyAction(coordinator.onTick(
                    pollGen, currentRenderedFrameCount(), currentReconnectBaselineFrames(),
                    SystemClock.uptimeMillis(), isXrStreamConnected()));
            if (coordinator.isRecovering() && pollGen == coordinator.generation()) {
                uiHandler.postDelayed(this, POLL_INTERVAL_MS);
            }
        }
    };

    private final InputManager.InputDeviceListener inputDeviceListener = new InputManager.InputDeviceListener() {
        @Override public void onInputDeviceAdded(int id) { refreshExternalGamepadCache(); }
        @Override public void onInputDeviceRemoved(int id) { refreshExternalGamepadCache(); }
        @Override public void onInputDeviceChanged(int id) { refreshExternalGamepadCache(); }
    };

    @Override protected boolean usesExternalXrSurface() { return true; }
    @Override protected boolean holdsStreamAcrossXrSleep() { return true; }

    @Override
    protected void onXrVideoSizeChanged(int width, int height) {
        if (width <= 0 || height <= 0 || (width == currentVideoWidth && height == currentVideoHeight)) return;
        currentVideoWidth = width;
        currentVideoHeight = height;
        if (screenHost != null) screenHost.updateVideoSize(width, height);
        MediaCodecDecoderRenderer dr = getDecoderRenderer();
        if (dr != null) dr.updateRenderSize(width, height);
        LimeLog.info("OpenXR Big Screen aspect updated to " + width + "x" + height);
    }

    @Override
    protected boolean handleXrStreamEnded(int errorCode) {
        if (isFinishing() || isDestroyed() || screenHost == null) return false;
        OpenXrWakeCoordinator.Action action = coordinator.onStreamEnded(SystemClock.uptimeMillis());
        logXrWakeEvent("stream_ended_" + errorCode + "_" + action.name());
        applyAction(action);
        return true;
    }

    @Override
    protected void onCreate(Bundle savedInstanceState) {
        super.onCreate(savedInstanceState);
        if (isFinishing() || isDestroyed()) return;
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU) {
            OnBackInvokedCallback cb = this::leaveBigScreen;
            backInvokedCallback = cb;
            getOnBackInvokedDispatcher().registerOnBackInvokedCallback(OnBackInvokedDispatcher.PRIORITY_OVERLAY, cb);
        }
        inputManager = (InputManager) getSystemService(Context.INPUT_SERVICE);
        if (inputManager != null) {
            inputManager.registerInputDeviceListener(inputDeviceListener, null);
            refreshExternalGamepadCache();
        }
        currentVideoWidth = getRequestedStreamWidth();
        currentVideoHeight = getRequestedStreamHeight();
        screenHost = new OpenXrScreenHost(this, currentVideoWidth, currentVideoHeight, getRequestedStreamFps(), this, this);
        if (!screenHost.start(DEFAULT_WIDTH_METERS, DEFAULT_DISTANCE_METERS, DEFAULT_CURVE, false)
                || screenHost.getVideoSurface() == null) {
            Toast.makeText(this, "OpenXR Big screen unavailable on this device", Toast.LENGTH_LONG).show();
            finish();
            return;
        }
        currentSurface = screenHost.getVideoSurface();
        activeBigScreen = new java.lang.ref.WeakReference<>(this);
        attachXrVideoSurface(currentSurface, currentVideoWidth, currentVideoHeight);
    }

    @Override protected void onStop() {
        if (!isFinishing() && !isChangingConfigurations()) applyAction(coordinator.onSleep());
        super.onStop();
    }

    @Override protected void onStart() {
        super.onStart();
        if (screenHost != null && screenHost.isSessionRunning()) applyAction(coordinator.onWake(SystemClock.uptimeMillis()));
    }

    @Override public void onBackPressed() { leaveBigScreen(); }

    @Override
    public boolean dispatchKeyEvent(KeyEvent event) {
        if (event != null && event.getKeyCode() == KeyEvent.KEYCODE_BACK) {
            if (event.getAction() == KeyEvent.ACTION_UP && !event.isCanceled()) leaveBigScreen();
            return true;
        }
        return super.dispatchKeyEvent(event);
    }

    private void leaveBigScreen() {
        if (!isFinishing()) finishAndRemoveTask();
    }

    /** Called by {@link com.limelight.Game#finishActiveXrBigScreenIfAny()} when 2D panel resumes. */
    public static void finishActiveIfRunning() {
        java.lang.ref.WeakReference<OpenXrBigScreenActivity> ref = activeBigScreen;
        OpenXrBigScreenActivity act = ref == null ? null : ref.get();
        if (act != null && !act.isFinishing() && !act.isDestroyed()) {
            act.runOnUiThread(act::leaveBigScreen);
        }
    }

    private void applyAction(OpenXrWakeCoordinator.Action action) {
        if (action == OpenXrWakeCoordinator.Action.NONE || isFinishing() || isDestroyed() || screenHost == null) return;
        final int gen = coordinator.generation();
        switch (action) {
            case PARK_FOR_SLEEP:
                uiHandler.removeCallbacksAndMessages(null);
                silenceXrStreamForSleep();
                hideXrStreamOutput();
                logXrWakeEvent("park");
                break;
            case STOP_DEAD_STREAM:
                uiHandler.removeCallbacksAndMessages(null);
                stopXrStreamAsync(DECODER_STOP_WAIT_MS, null);
                break;
            case REQUEST_SURFACE_RECREATE:
                uiHandler.removeCallbacksAndMessages(null);
                screenHost.setReconnecting(true);
                // Detach or stop MediaCodec BEFORE the render thread destroys the pre-sleep swapchain.
                if (coordinator.isStreamAlive() && (isXrDecoderHidden() || hideXrStreamOutput())) {
                    if (!screenHost.requestRecreateVideoSwapchain(gen, currentVideoWidth, currentVideoHeight)) leaveBigScreen();
                } else {
                    coordinator.markStreamStopped();
                    stopXrStreamAsync(DECODER_STOP_WAIT_MS, () -> {
                        if (coordinator.generation() == gen && screenHost != null && !isFinishing() && !isDestroyed()
                                && !screenHost.requestRecreateVideoSwapchain(gen, currentVideoWidth, currentVideoHeight)) {
                            leaveBigScreen();
                        }
                    });
                }
                break;
            case REATTACH_DECODER:
                restoreXrStreamAfterWake();
                boolean ok = reattachXrStreamOutput(currentSurface);
                logXrWakeEvent("wake_reattach_" + ok);
                if (!ok) applyAction(coordinator.onReattachFailed(
                        SystemClock.uptimeMillis(), currentReconnectBaselineFrames()));
                else startRecoveryPoll(gen);
                break;
            case START_IN_PLACE_RECONNECT:
            case SCHEDULE_IN_PLACE_RETRY:
                uiHandler.removeCallbacksAndMessages(null);
                screenHost.setReconnecting(true);
                boolean retry = action == OpenXrWakeCoordinator.Action.SCHEDULE_IN_PLACE_RETRY;
                if (!retry) restoreXrStreamAfterWake();
                logXrWakeEvent(retry ? "in_place_retry" : "in_place_reconnect");
                launchInPlaceReconnect(gen, retry ? RECONNECT_RETRY_DELAY_MS : 0L);
                break;
            case RECOVERED_TO_LIVE:
                uiHandler.removeCallbacks(pollTick);
                screenHost.setReconnecting(false);
                logXrWakeEvent("wake_first_frame");
                break;
            case LEAVE:
                leaveBigScreen();
                break;
            default:
                break;
        }
    }

    private void launchInPlaceReconnect(int gen, long delayMs) {
        stopXrStreamAsync(DECODER_STOP_WAIT_MS, () -> {
            Runnable startAttempt = () -> {
                if (coordinator.generation() != gen || isFinishing() || isDestroyed() || screenHost == null) return;
                Surface target = currentSurface != null && currentSurface.isValid()
                        ? currentSurface : screenHost.getVideoSurface();
                if (!restartXrStreamInPlace(target, currentVideoWidth, currentVideoHeight)) {
                    applyAction(coordinator.onStreamEnded(SystemClock.uptimeMillis()));
                    return;
                }
                startRecoveryPoll(gen);
            };
            if (delayMs > 0) uiHandler.postDelayed(startAttempt, delayMs);
            else startAttempt.run();
        });
    }

    private void startRecoveryPoll(int gen) {
        pollGen = gen;
        uiHandler.removeCallbacks(pollTick);
        uiHandler.postDelayed(pollTick, POLL_INTERVAL_MS);
    }

    private int currentRenderedFrameCount() {
        if (screenHost != null && screenHost.isGlesFallbackActive()) return screenHost.getGlesFramesDrawn();
        MediaCodecDecoderRenderer dr = getDecoderRenderer();
        return dr == null ? 0 : dr.getFramesRendered();
    }

    /** Baseline for in-place reconnect: session-lifetime GLES counter on fallback, 0 for a fresh decoder. */
    private int currentReconnectBaselineFrames() {
        return (screenHost != null && screenHost.isGlesFallbackActive()) ? screenHost.getGlesFramesDrawn() : 0;
    }

    private void logXrWakeEvent(String event) {
        MediaCodecDecoderRenderer dr = getDecoderRenderer();
        LimeLog.info(String.format(Locale.US, "XR-WAKE event=%s state=%s rx=%d in=%d idr=%d out=%d ren=%d xrSub=%d",
                event, coordinator.state().name(),
                dr == null ? -1 : dr.getPicturesReceived(), dr == null ? -1 : dr.getFramesIn(),
                dr == null ? -1 : dr.getIdrFramesIn(), dr == null ? -1 : dr.getFramesOut(),
                dr == null ? -1 : dr.getFramesRendered(), screenHost == null ? -1L : screenHost.getFramesSubmitted()));
    }

    @Override public void onXrSessionStopping() { runOnUiThread(() -> applyAction(coordinator.onSleep())); }
    @Override public void onXrStreamRebindNeeded(Surface s) { runOnUiThread(() -> applyAction(coordinator.onWake(SystemClock.uptimeMillis()))); }
    @Override public void onXrVideoSurfaceRecreated(int gen, Surface fresh) {
        runOnUiThread(() -> {
            if (fresh != null && fresh.isValid()) currentSurface = fresh;
            applyAction(coordinator.onSurfaceRecreated(
                    gen, fresh != null && fresh.isValid(), currentRenderedFrameCount(),
                    currentReconnectBaselineFrames(), SystemClock.uptimeMillis()));
        });
    }
    @Override public void onXrSessionExited() { runOnUiThread(this::leaveBigScreen); }
    @Override public void onBarExitRequested() { runOnUiThread(this::leaveBigScreen); }
    @Override public NvConnection getActiveConnection() { return super.getActiveConnection(); }
    @Override public boolean hasExternalHardwareGamepad() { return super.hasUsbHardwareGamepad() || cachedExternalGamepad; }

    private void refreshExternalGamepadCache() {
        InputManager im = inputManager;
        if (im == null) { cachedExternalGamepad = false; return; }
        boolean found = false;
        for (int id : im.getInputDeviceIds()) {
            InputDevice dev = im.getInputDevice(id);
            if (dev == null || dev.isVirtual() || isBuiltInHeadsetController(dev.getVendorId(), dev.getName())) continue;
            if (ControllerHandler.isPlayerPad(dev)) { found = true; break; }
        }
        cachedExternalGamepad = found;
    }

    static boolean isBuiltInHeadsetController(int vendorId, String name) {
        if (vendorId == VENDOR_META_OCULUS) return true;
        if (name == null) return false;
        String lower = name.toLowerCase(Locale.ROOT);
        if (vendorId == VENDOR_VALVE && (lower.contains("frame") || lower.contains("knuckles") || lower.contains("index"))) return true;
        return lower.contains("oculus") || lower.contains("meta touch") || lower.contains("quest 3")
                || lower.contains("quest 2") || lower.contains("quest pro") || lower.contains("quest controller")
                || lower.contains("valve frame");
    }

    @Override
    protected void onDestroy() {
        // Authoritative teardown order (single surface owner = OpenXrScreenHost render thread):
        // 1) Mark EXITED and cancel all queued UI wake/reconnect callbacks.
        // 2) Release held XR inputs and unconditionally stop MediaCodec + wait boundedly for the
        //    decoder to let go of the XR Surface (even if interrupted mid-Reconnecting / mid-recovery).
        // 3) Run Game.onDestroy(), release LinkGate, and ONLY THEN close OpenXrScreenHost so the
        //    render thread destroys swapchains and EGL strictly after MediaCodec has detached.
        coordinator.onLeave();
        java.lang.ref.WeakReference<OpenXrBigScreenActivity> ref = activeBigScreen;
        if (ref != null && ref.get() == this) activeBigScreen = null;
        uiHandler.removeCallbacksAndMessages(null);
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU && backInvokedCallback != null) {
            getOnBackInvokedDispatcher().unregisterOnBackInvokedCallback((OnBackInvokedCallback) backInvokedCallback);
            backInvokedCallback = null;
        }
        if (inputManager != null) {
            inputManager.unregisterInputDeviceListener(inputDeviceListener);
            inputManager = null;
        }
        if (screenHost != null) screenHost.requestReleaseHeldInputs();
        stopXrStreamAndWaitForDecoder(DECODER_STOP_WAIT_MS);
        super.onDestroy();
        com.limelight.preferences.LinkGate.release(this, this);
        if (screenHost != null) { screenHost.close(); screenHost = null; }
        currentSurface = null;
    }
}

package com.limelight.binding.video;

import android.annotation.SuppressLint;
import android.content.Context;
import android.graphics.SurfaceTexture;
import android.hardware.DataSpace;
import android.opengl.EGL14;
import android.opengl.EGLConfig;
import android.opengl.EGLContext;
import android.opengl.EGLDisplay;
import android.opengl.EGLExt;
import android.opengl.EGLSurface;
import android.opengl.GLES11Ext;
import android.opengl.GLES30;
import android.os.Build;
import android.os.Handler;
import android.os.HandlerThread;
import android.os.Process;
import android.view.Choreographer;
import android.view.Surface;

import androidx.annotation.RequiresApi;

import com.limelight.BuildConfig;
import com.limelight.LimeLog;
import com.limelight.nvstream.jni.MoonBridge;

import java.io.IOException;
import java.io.ByteArrayOutputStream;
import java.io.InputStream;
import java.nio.charset.StandardCharsets;
import java.nio.ByteBuffer;
import java.nio.ByteOrder;
import java.util.concurrent.CountDownLatch;
import java.util.concurrent.TimeUnit;

/**
 * Dedicated-thread OpenGL ES video upscaler rendering decoded {@link SurfaceTexture} frames with
 * FSR/SGSR, packed 4:4:4 unpacking, or HDR output.
 */
final class GlesUpscaler implements AutoCloseable, SurfaceTexture.OnFrameAvailableListener {
    private final HandlerThread thread = new HandlerThread("Video - Upscaling", Process.THREAD_PRIORITY_DISPLAY);
    private final Handler handler;
    private final UpscalingPolicy policy;
    private final UpscalingPolicy.Mode mode;
    private final Packed444 packing;
    private final boolean tenBit;
    private final boolean stretch;
    private boolean hdr;
    private byte[] hdrMetadata;
    // Set before the first frame, for a packed stream asked for with HDR10+; null otherwise.
    private volatile PackedHdr10Plus hdr10Plus;
    private final UpscalingFrameQueue frames = new UpscalingFrameQueue();
    private final long[] frame = new long[4];
    private final float[] transform = new float[16];
    private final int[] size = new int[2];
    // The stream's part of the decoded picture (UpscalingPolicy.pictureCrop), from the decoder's
    // output format: AV1 from AMD encoders keeps its alignment padding.
    private volatile float[] pictureCrop = {1f, 1f, 0f, 0f};
    private final Runnable pollCompletion = this::awaitFence;
    private EGLDisplay display = EGL14.EGL_NO_DISPLAY;
    private EGLContext eglContext = EGL14.EGL_NO_CONTEXT;
    private EGLSurface window = EGL14.EGL_NO_SURFACE;
    private SurfaceTexture texture;
    private Surface inputSurface;
    private int sourceTexture, intermediateTexture, framebuffer;
    private int upscaleProgram, rcasProgram, transformUniform, nativeResolutionUniform = -1;
    private int surfaceWidth, surfaceHeight;
    private long lastSurfaceQueryNs;
    private int[] viewport;
    private long fence;
    // workStartNs is when the decoder released the frame (for the stall check); gpuStartNs is when
    // it was latched, so the sample is the reconstruction and not the wait in front of it.
    private volatile long workStartNs;
    private long gpuStartNs, submitDurationNs;
    private int pendingDrops;
    private boolean frameAvailable;
    // glGetError synchronises with the driver, so release builds check it on every 120th draw only.
    private static final int ERROR_CHECK_INTERVAL = 120;
    private static final long FENCE_WAIT_NS = 4_000_000L;
    private static final long IDLE_FENCE_POLL_MS = 250L;
    // GL init runs on this thread and the caller waits for it: bounded, so a hung driver is a
    // failed upscaler (policy GPU_ERROR, read by the caller), never a hung stream setup.
    private static final long INIT_TIMEOUT_MS = 5000L;
    // close() waits this long for the GL thread's teardown, then abandons it (daemon thread) and
    // logs severe: a hung EGL cleanup must not hang stream teardown behind codecRecoveryMonitor.
    private static final long CLOSE_JOIN_MS = 2000L;
    private static final long SURFACE_QUERY_INTERVAL_NS = 250_000_000L;
    private static final int[] COLOR_ATTACHMENT0 = {GLES30.GL_COLOR_ATTACHMENT0};
    private int drawnFrames;
    private volatile boolean closed;
    private volatile boolean paused;
    private volatile String failureDetail;
    // Frame Warp (docs/frame-warp.md): the picture drawn without upscaling, shifted by warp.frag. The fields below
    // are the GL thread's.
    /** Revision-tagged completion callback for asynchronous GL-thread 3D LUT uploads/clears. */
    interface ColorLutCallback {
        void onColorLutResult(long revision, boolean accepted);
    }

    private final Context appContext;
    private final int sharpnessSetting;
    private final boolean frameWarp;
    private final boolean colorLutOnly;
    private final int pictureWidth, pictureHeight;
    private String vertexShaderSource;
    private String finalFragmentAsset;
    // Client-side 3D color LUT (nightjar#356) on texture unit 2 (unit 0 = source, unit 1 = Warp mask).
    // The LUT shader variant (`#define LUT3D 1`) is compiled lazily on the first upload so the
    // disabled path runs the untouched base GLES shaders with zero extra uniforms or instructions.
    private int lutFinalProgram;
    private int lutTransformUniform = -1, lutNativeResolutionUniform = -1, lutColorimetryUniform = -1;
    private int lutWarpUniform = -1, lutLensUniform = -1;
    private final GlesFrameWarpV2 lutWarpV2 = new GlesFrameWarpV2();
    private int lutTexture;
    private int lutEnabledUniform = -1, lutForHdrUniform = -1;
    private int lutDomainMinUniform = -1, lutDomainInvSpanUniform = -1, lutSizeUniform = -1;
    private boolean lutUploaded;
    private boolean lutForHdr;
    private boolean lutEnabled;
    private volatile boolean colorLutActive;
    private final float[] warpOut = new float[MoonBridge.FRAME_WARP_FLOATS];
    private final int[] maskSize = new int[2];
    private byte[] maskCells = new byte[0];
    private ByteBuffer maskUpload;
    private int warpUniform, lensUniform, maskTexture;
    private int maskWidth, maskHeight;
    private final GlesFrameWarpV2 warpV2 = new GlesFrameWarpV2();
    private int maskGeneration = -1;
    // The decoder time of the picture on screen (-1 before one), and the shift & homography cross terms it was last drawn with.
    private long shownPtsUs = -1;
    private float drawnShiftX, drawnShiftY;
    private float drawnCrossH01, drawnCrossH10, drawnH00 = 1f, drawnH11 = 1f;
    // Whether that draw's shift was active (the host's model locked, or fading out after it unlocked), and the input
    // count it reflected (MoonBridge.frameWarpInputState(), read before the shift): frame_warp_mask.h's FrameWarpDrawn.
    private boolean drawnActive;
    private boolean drawnLeads;
    private int drawnInputSeq;
    // When the last draw asked to reach the screen: its presentation time, or when it was drawn for as soon as possible.
    private long lastTargetNs;
    private Choreographer choreographer;
    private final Choreographer.FrameCallback warpRefresh = this::onRefresh;
    // The refresh callback is asked for only while redraws can show something (onRefresh()); the gaps between the
    // last few that followed each other give the refresh period.
    private boolean refreshPosted;
    private long refreshFollowsNs;
    private final long[] refreshGapsNs = new long[4];
    private int refreshGapIndex;
    // The magnifier (StreamMagnifier): the lens drawn over the picture, whether it changed since the last draw, and
    // when the picture on screen came. The GL thread's.
    private static final long LENS_STILL_NS = 50_000_000L;
    private static final long LENS_RETRY_MS = 8L;
    private MagnifierLens lens = MagnifierLens.CLOSED;
    private boolean lensChanged;
    private long pictureNs;
    private int maxViewport;
    private final Runnable lensRedraw = this::redrawForLens;
    // A redraw between pictures moves the shift by at least this much, picture px, or moves the
    // off-diagonal homography cross terms (h01, h10) by at least REDRAW_CROSS.
    static final float REDRAW_SHIFT_PX = 0.25f;
    static final float REDRAW_CROSS = 1e-4f;

    GlesUpscaler(Context context, Surface output, UpscalingPolicy.Mode mode, int width, int height,
                 boolean stretch, int sharpness, UpscalingPolicy policy) {
        this(context, output, mode, width, height, stretch, sharpness, policy, null, false, null);
    }

    GlesUpscaler(Context context, Surface output, UpscalingPolicy.Mode mode, int width, int height,
                 boolean stretch, int sharpness, UpscalingPolicy policy, Packed444 packing,
                 boolean tenBit, byte[] hdrMetadata) {
        this(context, output, mode, width, height, stretch, sharpness, policy, packing, tenBit, hdrMetadata, false);
    }

    /** With {@code frameWarp}, a presenter that draws Frame Warp with bilinear sampling and no upscaling. */
    GlesUpscaler(Context context, Surface output, UpscalingPolicy.Mode mode, int width, int height,
                 boolean stretch, int sharpness, UpscalingPolicy policy, Packed444 packing,
                 boolean tenBit, byte[] hdrMetadata, boolean frameWarp) {
        this(context, output, mode, width, height, stretch, sharpness, policy, packing, tenBit, hdrMetadata,
                frameWarp, false);
    }

    /**
     * With {@code colorLutOnly}, a native-resolution SDR bilinear presenter used when Vulkan is
     * unavailable and a client-side 3D color LUT is active.
     */
    GlesUpscaler(Context context, Surface output, UpscalingPolicy.Mode mode, int width, int height,
                 boolean stretch, int sharpness, UpscalingPolicy policy, Packed444 packing,
                 boolean tenBit, byte[] hdrMetadata, boolean frameWarp, boolean colorLutOnly) {
        this.appContext = context.getApplicationContext();
        this.sharpnessSetting = sharpness;
        this.frameWarp = frameWarp && packing == null;
        this.colorLutOnly = colorLutOnly && !this.frameWarp && packing == null && !tenBit;
        this.pictureWidth = width;
        this.pictureHeight = height;
        this.mode = (this.frameWarp || this.colorLutOnly) ? UpscalingPolicy.Mode.BILINEAR : mode;
        this.policy = policy;
        this.packing = packing;
        this.tenBit = tenBit;
        this.hdr = tenBit;
        this.stretch = stretch;
        this.hdrMetadata = hdrMetadata == null ? null : hdrMetadata.clone();
        // Daemon: if GL init or teardown hangs in the driver, the abandoned thread must not
        // keep the process (or its exit) hostage.
        thread.setDaemon(true);
        thread.start();
        handler = new Handler(thread.getLooper());
        CountDownLatch ready = new CountDownLatch(1);
        handler.post(() -> {
            try {
                if (!closed) initialize(context, output, width, height, stretch, sharpness);
            } catch (IOException | RuntimeException e) {
                LimeLog.warning("Upscaling initialization failed: " + e);
                failGpu(e);
            } finally {
                ready.countDown();
            }
        });
        boolean interrupted = false;
        long deadlineMs = System.currentTimeMillis() + INIT_TIMEOUT_MS;
        while (true) {
            long leftMs = deadlineMs - System.currentTimeMillis();
            if (leftMs <= 0) {
                // Abandon the hung init: closed stops the queued work when the driver returns,
                // and the failure reaches the caller through the policy like any GPU error.
                closed = true;
                failureDetail = "GPU initialization did not finish within " + INIT_TIMEOUT_MS + " ms";
                policy.fail(UpscalingPolicy.Reason.GPU_ERROR);
                LimeLog.severe("Upscaling initialization timed out after " + INIT_TIMEOUT_MS +
                        " ms; abandoning the GL thread and failing the upscaler");
                break;
            }
            try {
                if (ready.await(leftMs, TimeUnit.MILLISECONDS)) break;
            } catch (InterruptedException e) {
                interrupted = true;
            }
        }
        if (interrupted) Thread.currentThread().interrupt();
    }

    Surface getInputSurface() {
        return inputSurface;
    }

    // Clamp taps, not the crop. This also covers a resized viewport and the magnifier.
    private void setBilinearBounds(int program) {
        if (packing == null && mode == UpscalingPolicy.Mode.BILINEAR) {
            GLES30.glUniform2f(GLES30.glGetUniformLocation(program, "halfTexel"),
                    0.5f / pictureWidth, 0.5f / pictureHeight);
        }
    }

    void setPictureCrop(float[] crop) {
        pictureCrop = crop.clone();
    }

    long releaseFrame(long targetNs) {
        return frames.release(System.nanoTime(), targetNs);
    }

    /** As releaseFrame(long), with the decoder's presentation time of the frame, where {@link #needsPts}. */
    long releaseFrame(long targetNs, long ptsUs) {
        return frames.release(System.nanoTime(), targetNs, ptsUs);
    }

    /** Whether drawing looks something up by the frame's presentation time: Frame Warp's shift, HDR10+. */
    boolean needsPts() {
        return frameWarp || hdr10Plus != null;
    }

    /** Hands each frame's HDR10+ to the output window; called before the first frame, closed with this. */
    void setHdr10Plus(PackedHdr10Plus metadata) {
        hdr10Plus = metadata;
    }

    PackedHdr10Plus hdr10Plus() {
        return hdr10Plus;
    }

    boolean drawsPqWarp() {
        return frameWarp && tenBit;
    }

    /** Whether this presenter draws Frame Warp. */
    boolean drawsFrameWarp() {
        return frameWarp;
    }

    /** Whether a matching 3D color LUT is actively applied on the final GLES pass. */
    boolean isColorLutActive() {
        return colorLutActive;
    }

    /** Uploads a validated RGBA16F 3D LUT onto GL texture unit 2 on the GL thread. */
    void setColorLut(int lutSize, float[] domainMin, float[] domainMax, byte[] rgba16f,
                     boolean forHdr, boolean enabled, long revision, ColorLutCallback callback) {
        if (lutSize < 2 || lutSize > 65 || domainMin == null || domainMax == null || rgba16f == null
                || domainMin.length < 3 || domainMax.length < 3
                || rgba16f.length != lutSize * lutSize * lutSize * 8) {
            if (callback != null) callback.onColorLutResult(revision, false);
            return;
        }
        float[] minCopy = domainMin.clone();
        float[] maxCopy = domainMax.clone();
        byte[] dataCopy = rgba16f.clone();
        boolean posted = handler.post(() -> {
            if (closed || policy.getReason() != UpscalingPolicy.Reason.NONE) {
                if (callback != null) callback.onColorLutResult(revision, false);
                return;
            }
            boolean wasActive = colorLutActive;
            boolean ok = false;
            try {
                ok = uploadColorLutOnGlThread(lutSize, minCopy, maxCopy, dataCopy, forHdr, enabled);
            } catch (IOException | RuntimeException e) {
                LimeLog.warning("GLES 3D LUT upload failed: " + e);
                discardColorLutOnGlThread();
            }
            if (wasActive || colorLutActive) requestStillRedraw();
            if (callback != null) callback.onColorLutResult(revision, ok);
        });
        if (!posted && callback != null) {
            callback.onColorLutResult(revision, false);
        }
    }

    /** Instant session-only A/B toggle without freeing the uploaded 3D LUT texture. */
    void setColorLutEnabled(boolean enabled) {
        handler.post(() -> {
            if (closed || policy.getReason() != UpscalingPolicy.Reason.NONE) return;
            if (!lutUploaded && !lutEnabled) return;
            boolean wasActive = colorLutActive;
            lutEnabled = enabled;
            applyLutUniformState();
            if (wasActive != colorLutActive) requestStillRedraw();
        });
    }

    /** Removes the active 3D LUT on the GL thread (no-op when already empty). */
    void clearColorLut(long revision, ColorLutCallback callback) {
        boolean posted = handler.post(() -> {
            if (closed) {
                if (callback != null) callback.onColorLutResult(revision, true);
                return;
            }
            if (!lutUploaded && lutTexture == 0 && !lutEnabled) {
                if (callback != null) callback.onColorLutResult(revision, true);
                return;
            }
            if (colorLutActive) requestStillRedraw();
            discardColorLutOnGlThread();
            if (callback != null) callback.onColorLutResult(revision, true);
        });
        if (!posted && callback != null) {
            callback.onColorLutResult(revision, true);
        }
    }

    /** The magnifier to draw over each picture, {@link MagnifierLens#CLOSED} for none. */
    void setLens(MagnifierLens value) {
        handler.post(() -> {
            if (closed) return;
            lens = value;
            requestStillRedraw();
        });
    }

    private void requestStillRedraw() {
        lensChanged = true;
        handler.removeCallbacks(lensRedraw);
        handler.post(lensRedraw);
    }

    /**
     * Draws the picture on screen again for a lens that changed while the PC sends nothing, as a desktop
     * standing still does. Pictures that keep coming bring the lens along, so none is drawn twice then.
     */
    private void redrawForLens() {
        if (closed || paused || !lensChanged || pictureNs == 0 || policy.getReason() != UpscalingPolicy.Reason.NONE) return;
        long waitNs = pictureNs + LENS_STILL_NS - System.nanoTime();
        if (waitNs > 0) {
            handler.postDelayed(lensRedraw, waitNs / 1_000_000L + 1);
            return;
        }
        try {
            if (fence != 0 && pollFenceNonBlocking() && frameAvailable) {
                drawFrame();
                return;
            }
            if (fence != 0 || frameAvailable || frames.oldestReleaseNs() != 0) {
                handler.postDelayed(lensRedraw, LENS_RETRY_MS);
                return;
            }
            long nowNs = System.nanoTime();
            workStartNs = nowNs;
            gpuStartNs = nowNs;
            pendingDrops = 0;
            render(shownPtsUs, nowNs);
        } catch (RuntimeException e) {
            LimeLog.warning("Magnifier redraw failed: " + e);
            failGpu(e);
        }
    }

    void setFrameRate(int fps) {
        // Keep hysteresis updates on the thread that records completed GPU work.
        handler.post(() -> policy.setFrameRate(fps));
    }

    void checkHealth() {
        long nowNs = System.nanoTime();
        long startNs = workStartNs;
        if (startNs != 0) policy.checkStall(startNs, nowNs);
        long oldestNs = frames.oldestReleaseNs();
        if (oldestNs != 0) policy.checkStall(oldestNs, nowNs);
    }

    private void initialize(Context context, Surface output, int width, int height,
                            boolean stretch, int sharpness) throws IOException {
        display = EGL14.eglGetDisplay(EGL14.EGL_DEFAULT_DISPLAY);
        require(display != EGL14.EGL_NO_DISPLAY, "EGL display");
        require(EGL14.eglInitialize(display, size, 0, size, 1), "EGL initialize");
        String eglExtensions = EGL14.eglQueryString(display, EGL14.EGL_EXTENSIONS);
        if (eglExtensions == null || !eglExtensions.contains("EGL_ANDROID_presentation_time")) {
            policy.fail(UpscalingPolicy.Reason.UNSUPPORTED);
            return;
        }
        if (drawsPqWarp() && (!eglExtensions.contains("EGL_EXT_gl_colorspace_bt2020_pq") ||
                !eglExtensions.contains("EGL_EXT_surface_SMPTE2086_metadata") ||
                !eglExtensions.contains("EGL_EXT_surface_CTA861_3_metadata"))) {
            policy.fail(UpscalingPolicy.Reason.HDR);
            return;
        }
        int[] attributes = {
                EGL14.EGL_RENDERABLE_TYPE, 0x40, EGL14.EGL_SURFACE_TYPE, EGL14.EGL_WINDOW_BIT,
                EGL14.EGL_RED_SIZE, tenBit ? 10 : 8, EGL14.EGL_GREEN_SIZE, tenBit ? 10 : 8, EGL14.EGL_BLUE_SIZE, tenBit ? 10 : 8,
                EGL14.EGL_ALPHA_SIZE, 0, EGL14.EGL_NONE
        };
        EGLConfig[] configs = new EGLConfig[1];
        require(EGL14.eglChooseConfig(display, attributes, 0, configs, 0, 1, size, 0) && size[0] != 0,
                "GLES 3 config");
        if (tenBit) for (int channel : new int[] {EGL14.EGL_RED_SIZE, EGL14.EGL_GREEN_SIZE, EGL14.EGL_BLUE_SIZE}) {
            require(EGL14.eglGetConfigAttrib(display, configs[0], channel, size, 0) && size[0] >= 10,
                    "10-bit HDR color buffer");
        }
        eglContext = EGL14.eglCreateContext(display, configs[0], EGL14.EGL_NO_CONTEXT,
                new int[] {EGL14.EGL_CONTEXT_CLIENT_VERSION, 3, EGL14.EGL_NONE}, 0);
        require(eglContext != EGL14.EGL_NO_CONTEXT, "GLES 3 context");
        if (tenBit) require(eglExtensions.contains("EGL_EXT_gl_colorspace_bt2020_pq"), "BT.2020/PQ surface");
        window = EGL14.eglCreateWindowSurface(display, configs[0], output,
                tenBit ? new int[] {0x309D, 0x3340, EGL14.EGL_NONE} : new int[] {EGL14.EGL_NONE}, 0);
        require(window != EGL14.EGL_NO_SURFACE, "EGL window");
        require(EGL14.eglMakeCurrent(display, window, window, eglContext), "EGL make current");
        String extensions = GLES30.glGetString(GLES30.GL_EXTENSIONS);
        if (extensions == null || !extensions.contains("GL_OES_EGL_image_external_essl3")) {
            policy.fail(UpscalingPolicy.Reason.UNSUPPORTED);
            return;
        }
        if (packing != null) require(extensions.contains("GL_EXT_YUV_target"), "raw YUV sampling");
        require(EGL14.eglSwapInterval(display, 0), "EGL swap interval");
        GLES30.glGetIntegerv(GLES30.GL_MAX_VIEWPORT_DIMS, size, 0);
        maxViewport = Math.min(size[0], size[1]);
        querySurfaceSize();
        lastSurfaceQueryNs = System.nanoTime();
        surfaceWidth = size[0];
        surfaceHeight = size[1];
        viewport = UpscalingPolicy.viewport(packing == null ? width : packing.width,
                packing == null ? height : packing.height, surfaceWidth, surfaceHeight, stretch);
        // Frame Warp and LUT-only bilinear presenters draw at any size rather than upscaling.
        if (packing == null && !frameWarp && !colorLutOnly) policy.fail(UpscalingPolicy.unavailableReason(mode, width, height,
                viewport[2], viewport[3], false, false, true));
        if (policy.getReason() != UpscalingPolicy.Reason.NONE) return;

        String vertex = shaderSource(context, "upscale.vert");
        vertexShaderSource = vertex;
        finalFragmentAsset = mode == UpscalingPolicy.Mode.FSR1 ? "rcas.frag" :
                frameWarp ? "warp.frag" :
                packing != null ? "packed444.frag" :
                mode == UpscalingPolicy.Mode.SGSR1 ? "sgsr.frag" : "bilinear.frag";
        String firstAsset = frameWarp ? "warp.frag" :
                packing != null ? "packed444.frag" : mode == UpscalingPolicy.Mode.FSR1 ? "easu.frag" :
                        mode == UpscalingPolicy.Mode.SGSR1 ? "sgsr.frag" : "bilinear.frag";
        String fragment = fragmentSource(shaderSource(context, firstAsset), firstAsset, packing, false);
        upscaleProgram = program(vertex, drawsPqWarp() ? withShaderDefine(fragment, "WARP_PQ") : fragment);
        GLES30.glUseProgram(upscaleProgram);
        GLES30.glUniform1i(GLES30.glGetUniformLocation(upscaleProgram, "source"), 0);
        transformUniform = GLES30.glGetUniformLocation(upscaleProgram, "textureTransform");
        setBilinearBounds(upscaleProgram);
        if (frameWarp) {
            initializeFrameWarp();
            if (tenBit) updateHdr();
        }
        if (packing != null) {
            GLES30.glUniform4i(GLES30.glGetUniformLocation(upscaleProgram, "picture"),
                    packing.width, packing.height, packing.paddedWidth, packing.paddedHeight);
            nativeResolutionUniform = GLES30.glGetUniformLocation(upscaleProgram, "nativeResolution");
            updateNativeResolution();
            updateHdr();
        }
        if (mode == UpscalingPolicy.Mode.FSR1) {
            float[] constants = FsrConstants.easu(width, height, width, height, viewport[2], viewport[3]);
            for (int i = 0; i < 4; i++) {
                GLES30.glUniform4fv(GLES30.glGetUniformLocation(upscaleProgram, "con" + i), 1, constants, i * 4);
            }
            rcasProgram = program(vertex, shaderSource(context, "rcas.frag"));
            GLES30.glUseProgram(rcasProgram);
            GLES30.glUniform1i(GLES30.glGetUniformLocation(rcasProgram, "source"), 0);
            GLES30.glUniform1f(GLES30.glGetUniformLocation(rcasProgram, "sharpness"), FsrConstants.rcas(sharpness));
            GLES30.glGenTextures(1, size, 0);
            intermediateTexture = size[0];
            GLES30.glBindTexture(GLES30.GL_TEXTURE_2D, intermediateTexture);
            textureParameters(GLES30.GL_TEXTURE_2D, GLES30.GL_NEAREST);
            GLES30.glTexStorage2D(GLES30.GL_TEXTURE_2D, 1, GLES30.GL_RGBA8, viewport[2], viewport[3]);
            GLES30.glGenFramebuffers(1, size, 0);
            framebuffer = size[0];
            GLES30.glBindFramebuffer(GLES30.GL_FRAMEBUFFER, framebuffer);
            GLES30.glFramebufferTexture2D(GLES30.GL_FRAMEBUFFER, GLES30.GL_COLOR_ATTACHMENT0,
                    GLES30.GL_TEXTURE_2D, intermediateTexture, 0);
            require(GLES30.glCheckFramebufferStatus(GLES30.GL_FRAMEBUFFER) == GLES30.GL_FRAMEBUFFER_COMPLETE,
                    "EASU framebuffer");
            GLES30.glBindFramebuffer(GLES30.GL_FRAMEBUFFER, 0);
        } else if (mode == UpscalingPolicy.Mode.SGSR1) {
            GLES30.glUniform4fv(GLES30.glGetUniformLocation(upscaleProgram, "viewportInfo"), 1,
                    SgsrConstants.viewport(width, height), 0);
            GLES30.glUniform1f(GLES30.glGetUniformLocation(upscaleProgram, "edgeSharpness"),
                    SgsrConstants.edgeSharpness(sharpness));
        }
        GLES30.glGenTextures(1, size, 0);
        sourceTexture = size[0];
        GLES30.glBindTexture(GLES11Ext.GL_TEXTURE_EXTERNAL_OES, sourceTexture);
        textureParameters(GLES11Ext.GL_TEXTURE_EXTERNAL_OES,
                packing != null || mode == UpscalingPolicy.Mode.FSR1 ? GLES30.GL_NEAREST : GLES30.GL_LINEAR);
        texture = new SurfaceTexture(sourceTexture);
        texture.setDefaultBufferSize(width, height);
        texture.setOnFrameAvailableListener(this, handler);
        inputSurface = new Surface(texture);
        GLES30.glDisable(GLES30.GL_DITHER);
        GLES30.glClearColor(0f, 0f, 0f, 1f);
        require(GLES30.glGetError() == GLES30.GL_NO_ERROR, "GLES setup");
        if (frameWarp) {
            // This thread's looper: the redraws between pictures run here, with the draws. The first picture drawn with
            // a locked model asks for the first refresh (applyWarp()).
            choreographer = Choreographer.getInstance();
        }
    }

    /**
     * Inserts a preprocessor {@code #define} immediately after {@code #version} and any leading
     * {@code #extension} directives so base GLES shaders stay untouched when LUT calibration is unused.
     */
    static String withShaderDefine(String source, String defineName) {
        String normalized = source.replace("\r\n", "\n");
        int insertAt = 0;
        while (insertAt < normalized.length()) {
            int lineEnd = normalized.indexOf('\n', insertAt);
            int end = lineEnd < 0 ? normalized.length() : lineEnd + 1;
            String trimmed = normalized.substring(insertAt, end).trim();
            if (trimmed.startsWith("#version") || trimmed.startsWith("#extension")) {
                insertAt = end;
            } else {
                break;
            }
        }
        return normalized.substring(0, insertAt) + "#define " + defineName + " 1\n" + normalized.substring(insertAt);
    }

    // The packing layout stays fixed for the renderer's lifetime. Compile just
    // that layout for both programs, keeping HDR and native-size changes dynamic.
    static String fragmentSource(String source, String asset, Packed444 packing, boolean lut) {
        if (packing != null && packing.version == 2 && asset.equals("packed444.frag")) {
            source = withShaderDefine(source, "PACKED_V2");
        }
        return lut ? withShaderDefine(source, "LUT3D") : source;
    }

    /** Lazily compiles the `#define LUT3D 1` variant of the final pass on the first LUT upload. */
    private boolean ensureLutFinalProgram() throws IOException {
        if (lutFinalProgram != 0) return true;
        if (vertexShaderSource == null || finalFragmentAsset == null) return false;
        String fragSrc = fragmentSource(shaderSource(appContext, finalFragmentAsset),
                finalFragmentAsset, packing, true);
        int prog = program(vertexShaderSource, drawsPqWarp() ? withShaderDefine(fragSrc, "WARP_PQ") : fragSrc);
        lutFinalProgram = prog;
        GLES30.glUseProgram(prog);
        GLES30.glUniform1i(GLES30.glGetUniformLocation(prog, "source"), 0);
        lutTransformUniform = GLES30.glGetUniformLocation(prog, "textureTransform");
        setBilinearBounds(prog);
        if (frameWarp) {
            lutWarpUniform = GLES30.glGetUniformLocation(prog, "warp");
            lutLensUniform = GLES30.glGetUniformLocation(prog, "lens");
            GLES30.glUniform1i(GLES30.glGetUniformLocation(prog, "hudMask"), 1);
            GLES30.glUniform3f(lutWarpUniform, 0f, 0f, 0f);
            GLES30.glUniform4f(lutLensUniform, 0f, 0f, 1f, 1f);
            lutWarpV2.locate(prog);
        }
        if (packing != null) {
            GLES30.glUniform4i(GLES30.glGetUniformLocation(prog, "picture"),
                    packing.width, packing.height, packing.paddedWidth, packing.paddedHeight);
            lutNativeResolutionUniform = GLES30.glGetUniformLocation(prog, "nativeResolution");
            lutColorimetryUniform = GLES30.glGetUniformLocation(prog, "colorimetry");
            if (lutNativeResolutionUniform >= 0 && viewport != null) {
                GLES30.glUniform1i(lutNativeResolutionUniform,
                        viewport[2] == packing.width && viewport[3] == packing.height ? 1 : 0);
            }
            if (lutColorimetryUniform >= 0) {
                GLES30.glUniform4i(lutColorimetryUniform,
                        tenBit ? 1 : 0, packing.colorRange, hdr ? 2 : packing.colorSpace, hdr ? 1 : 0);
            }
        }
        if (mode == UpscalingPolicy.Mode.FSR1) {
            GLES30.glUniform1f(GLES30.glGetUniformLocation(prog, "sharpness"), FsrConstants.rcas(sharpnessSetting));
        } else if (mode == UpscalingPolicy.Mode.SGSR1) {
            GLES30.glUniform4fv(GLES30.glGetUniformLocation(prog, "viewportInfo"), 1,
                    SgsrConstants.viewport(pictureWidth, pictureHeight), 0);
            GLES30.glUniform1f(GLES30.glGetUniformLocation(prog, "edgeSharpness"),
                    SgsrConstants.edgeSharpness(sharpnessSetting));
        }
        int samplerLoc = GLES30.glGetUniformLocation(prog, "colorLut");
        if (samplerLoc >= 0) GLES30.glUniform1i(samplerLoc, 2);
        lutEnabledUniform = GLES30.glGetUniformLocation(prog, "lutEnabled");
        lutForHdrUniform = GLES30.glGetUniformLocation(prog, "lutForHdr");
        lutDomainMinUniform = GLES30.glGetUniformLocation(prog, "lutDomainMin");
        lutDomainInvSpanUniform = GLES30.glGetUniformLocation(prog, "lutDomainInvSpan");
        lutSizeUniform = GLES30.glGetUniformLocation(prog, "lutSize");
        if (lutEnabledUniform >= 0) GLES30.glUniform1i(lutEnabledUniform, 0);
        if (lutForHdrUniform >= 0) GLES30.glUniform1i(lutForHdrUniform, 0);
        if (lutDomainMinUniform >= 0) GLES30.glUniform3f(lutDomainMinUniform, 0f, 0f, 0f);
        if (lutDomainInvSpanUniform >= 0) GLES30.glUniform3f(lutDomainInvSpanUniform, 1f, 1f, 1f);
        if (lutSizeUniform >= 0) GLES30.glUniform1f(lutSizeUniform, 2f);
        return lutEnabledUniform >= 0;
    }

    private void discardColorLutOnGlThread() {
        lutUploaded = false;
        lutEnabled = false;
        lutForHdr = false;
        if (lutTexture != 0) {
            int[] tex = {lutTexture};
            GLES30.glDeleteTextures(1, tex, 0);
            lutTexture = 0;
        }
        applyLutUniformState();
    }

    private boolean uploadColorLutOnGlThread(int lutSize, float[] domainMin, float[] domainMax, byte[] rgba16f,
                                             boolean forHdr, boolean enabled) throws IOException {
        // Immediately bypass any prior display's calibration so a failed replacement never leaves
        // an old display's LUT active.
        lutUploaded = false;
        lutEnabled = false;
        lutForHdr = false;
        colorLutActive = false;
        float[] invSpan = new float[3];
        for (int c = 0; c < 3; c++) {
            float span = domainMax[c] - domainMin[c];
            if (!Float.isFinite(span) || span < 1e-5f || !Float.isFinite(1f / span)) {
                discardColorLutOnGlThread();
                return false;
            }
            invSpan[c] = 1f / span;
        }
        if (!ensureLutFinalProgram()) {
            discardColorLutOnGlThread();
            return false;
        }
        ByteBuffer direct = ByteBuffer.allocateDirect(rgba16f.length).order(ByteOrder.nativeOrder());
        direct.put(rgba16f);
        direct.flip();
        while (GLES30.glGetError() != GLES30.GL_NO_ERROR) {
            // Drain any unrelated prior GL error before checking the 3D LUT upload.
        }
        int[] ids = new int[1];
        GLES30.glGenTextures(1, ids, 0);
        int newTexture = ids[0];
        if (newTexture == 0) {
            LimeLog.warning("GLES 3D LUT texture allocation failed");
            discardColorLutOnGlThread();
            return false;
        }
        GLES30.glActiveTexture(GLES30.GL_TEXTURE2);
        GLES30.glBindTexture(GLES30.GL_TEXTURE_3D, newTexture);
        GLES30.glTexParameteri(GLES30.GL_TEXTURE_3D, GLES30.GL_TEXTURE_MIN_FILTER, GLES30.GL_LINEAR);
        GLES30.glTexParameteri(GLES30.GL_TEXTURE_3D, GLES30.GL_TEXTURE_MAG_FILTER, GLES30.GL_LINEAR);
        GLES30.glTexParameteri(GLES30.GL_TEXTURE_3D, GLES30.GL_TEXTURE_WRAP_S, GLES30.GL_CLAMP_TO_EDGE);
        GLES30.glTexParameteri(GLES30.GL_TEXTURE_3D, GLES30.GL_TEXTURE_WRAP_T, GLES30.GL_CLAMP_TO_EDGE);
        GLES30.glTexParameteri(GLES30.GL_TEXTURE_3D, GLES30.GL_TEXTURE_WRAP_R, GLES30.GL_CLAMP_TO_EDGE);
        GLES30.glTexParameteri(GLES30.GL_TEXTURE_3D, GLES30.GL_TEXTURE_MAX_LEVEL, 0);
        GLES30.glPixelStorei(GLES30.GL_UNPACK_ALIGNMENT, 4);
        GLES30.glTexImage3D(GLES30.GL_TEXTURE_3D, 0, GLES30.GL_RGBA16F, lutSize, lutSize, lutSize, 0,
                GLES30.GL_RGBA, GLES30.GL_HALF_FLOAT, direct);
        int uploadErr = GLES30.glGetError();
        if (uploadErr != GLES30.GL_NO_ERROR) {
            GLES30.glBindTexture(GLES30.GL_TEXTURE_3D, 0);
            GLES30.glDeleteTextures(1, ids, 0);
            GLES30.glActiveTexture(GLES30.GL_TEXTURE0);
            LimeLog.warning("GLES 3D LUT texture upload returned GL error 0x" + Integer.toHexString(uploadErr));
            discardColorLutOnGlThread();
            return false;
        }
        if (lutTexture != 0) {
            int[] oldIds = {lutTexture};
            GLES30.glDeleteTextures(1, oldIds, 0);
        }
        lutTexture = newTexture;
        GLES30.glActiveTexture(GLES30.GL_TEXTURE0);
        GLES30.glUseProgram(lutFinalProgram);
        if (lutDomainMinUniform >= 0) GLES30.glUniform3f(lutDomainMinUniform, domainMin[0], domainMin[1], domainMin[2]);
        if (lutDomainInvSpanUniform >= 0) GLES30.glUniform3f(lutDomainInvSpanUniform, invSpan[0], invSpan[1], invSpan[2]);
        if (lutSizeUniform >= 0) GLES30.glUniform1f(lutSizeUniform, (float) lutSize);
        lutUploaded = true;
        lutForHdr = forHdr;
        lutEnabled = enabled;
        applyLutUniformState();
        LimeLog.info("GLES 3D LUT uploaded (" + lutSize + "x" + lutSize + "x" + lutSize + " RGBA16F)");
        return true;
    }

    private void applyLutUniformState() {
        boolean domainMatches = hdr == lutForHdr;
        boolean active = lutUploaded && lutEnabled && lutTexture != 0 && domainMatches && lutFinalProgram != 0;
        if (lutFinalProgram != 0 && lutEnabledUniform >= 0) {
            GLES30.glUseProgram(lutFinalProgram);
            GLES30.glUniform1i(lutEnabledUniform, active ? 1 : 0);
            if (lutForHdrUniform >= 0) GLES30.glUniform1i(lutForHdrUniform, lutForHdr ? 1 : 0);
        }
        colorLutActive = active;
    }

    /** The HUD mask texture on unit 1, empty until the host sends one. */
    private void initializeFrameWarp() {
        warpUniform = GLES30.glGetUniformLocation(upscaleProgram, "warp");
        lensUniform = GLES30.glGetUniformLocation(upscaleProgram, "lens");
        GLES30.glUniform1i(GLES30.glGetUniformLocation(upscaleProgram, "hudMask"), 1);
        GLES30.glUniform3f(warpUniform, 0f, 0f, 0f);
        // A flat picture's lens terms
        GLES30.glUniform4f(lensUniform, 0f, 0f, 1f, 1f);
        warpV2.locate(upscaleProgram);
        GLES30.glGenTextures(1, size, 0);
        maskTexture = size[0];
        maskGeneration = -1;
        maskWidth = maskHeight = 0;
        GLES30.glActiveTexture(GLES30.GL_TEXTURE1);
        GLES30.glBindTexture(GLES30.GL_TEXTURE_2D, maskTexture);
        textureParameters(GLES30.GL_TEXTURE_2D, GLES30.GL_NEAREST);
        uploadMask(1, 1, ByteBuffer.allocateDirect(1));
        GLES30.glActiveTexture(GLES30.GL_TEXTURE0);
    }

    // To the texture bound on unit 1, which keeps the mask bound.
    private void uploadMask(int width, int height, ByteBuffer cells) {
        GLES30.glPixelStorei(GLES30.GL_UNPACK_ALIGNMENT, 1);
        if (width == maskWidth && height == maskHeight) {
            GLES30.glTexSubImage2D(GLES30.GL_TEXTURE_2D, 0, 0, 0, width, height, GLES30.GL_RED,
                    GLES30.GL_UNSIGNED_BYTE, cells);
        } else {
            GLES30.glTexImage2D(GLES30.GL_TEXTURE_2D, 0, GLES30.GL_R8, width, height, 0, GLES30.GL_RED,
                    GLES30.GL_UNSIGNED_BYTE, cells);
            require(GLES30.glGetError() == GLES30.GL_NO_ERROR, "HUD mask allocation");
            maskWidth = width;
            maskHeight = height;
        }
    }

    /** Takes a newer HUD mask, if the host sent one, onto the mask texture. */
    private void refreshMask() {
        int generation = MoonBridge.frameWarpMask(maskGeneration, maskSize, maskCells);
        if (generation == MoonBridge.FRAME_WARP_MASK_TOO_SMALL && maskSize[0] > 0 && maskSize[1] > 0) {
            maskCells = new byte[maskSize[0] * maskSize[1]];
            generation = MoonBridge.frameWarpMask(maskGeneration, maskSize, maskCells);
        }
        if (generation == MoonBridge.FRAME_WARP_MASK_CLEARED) {
            maskGeneration = -1;
        } else if (generation >= 0) {
            int count = maskSize[0] * maskSize[1];
            if (maskUpload == null || maskUpload.capacity() < count) maskUpload = ByteBuffer.allocateDirect(count);
            maskUpload.clear();
            maskUpload.put(maskCells, 0, count);
            maskUpload.flip();
            GLES30.glActiveTexture(GLES30.GL_TEXTURE1);
            GLES30.glBindTexture(GLES30.GL_TEXTURE_2D, maskTexture);
            uploadMask(maskSize[0], maskSize[1], maskUpload);
            GLES30.glActiveTexture(GLES30.GL_TEXTURE0);
            maskGeneration = generation;
        }
    }

    /**
     * Sets the shift for the picture with decoder time ptsUs, drawn now, and the lens terms the rest of it is turned
     * through; the program is in use.
     */
    private void applyWarp(long ptsUs, int warpUniform, int lensUniform, GlesFrameWarpV2 warpV2) {
        // Read before the shift, so input sent while it is worked out shows as new at the next refresh
        int inputSeq = (int) MoonBridge.frameWarpInputState();
        long draw = MoonBridge.frameWarpForPts(ptsUs, warpOut);
        int code = (int) draw;
        boolean active = code != MoonBridge.FRAME_WARP_INACTIVE;
        // The mask only when this shift keeps one in place that the texture does not hold yet
        if (code >= 0 && code != maskGeneration) refreshMask();
        drawnShiftX = active ? warpOut[2] : 0f;
        drawnShiftY = active ? warpOut[3] : 0f;
        drawnH00 = active ? warpOut[6] : 1f;
        drawnH11 = active ? warpOut[7] : 1f;
        drawnCrossH01 = GlesFrameWarpV2.value(active, warpOut, 2);
        drawnCrossH10 = GlesFrameWarpV2.value(active, warpOut, 3);
        drawnActive = active;
        drawnLeads = active && (draw & (1L << 32)) != 0;
        drawnInputSeq = inputSeq;
        GLES30.glUniform3f(warpUniform, active ? warpOut[0] : 0f, active ? warpOut[1] : 0f,
                active && code >= 0 && code == maskGeneration ? 1f : 0f);
        // As the PC gave them, y down: warp.frag turns the picture in those coordinates
        GLES30.glUniform4f(lensUniform, active ? warpOut[4] : 0f, active ? warpOut[5] : 0f,
                active ? warpOut[6] : 1f, active ? warpOut[7] : 1f);
        warpV2.apply(active, warpOut);
        // Redraws between pictures follow a locked model only: one refresh is looked at after each such draw
        if (active) postRefresh();
    }

    private void postRefresh() {
        if (refreshPosted || choreographer == null) return;
        choreographer.postFrameCallback(warpRefresh);
        refreshPosted = true;
    }

    /** Whether a shift that moved from the one on screen to (x, y), picture px, needs drawing again. */
    static boolean needsRedraw(float drawnX, float drawnY, float x, float y) {
        return Math.hypot(x - drawnX, y - drawnY) >= REDRAW_SHIFT_PX;
    }

    /** Whether a shift or its off-diagonal homography cross terms (h01, h10) moved enough to draw again. */
    static boolean needsRedraw(float drawnX, float drawnY, float drawnH01, float drawnH10,
                               float x, float y, float h01, float h10) {
        return needsRedraw(drawnX, drawnY, x, y)
                || Math.hypot(h01 - drawnH01, h10 - drawnH10) >= REDRAW_CROSS;
    }

    /**
     * Whether the shift of the picture on screen may have moved since it was drawn with {@code drawnX, drawnY}
     * (picture px, {@code active} its code was) and input count {@code drawnSeq}, given {@code inputState} now
     * (MoonBridge.frameWarpInputState()): only with a locked model, and then while the shift or cross terms on screen
     * are not zero, input was sent since, or the stick is deflected. As frame_warp_mask.h's FrameWarpDrawn::mayMove().
     */
    static boolean mayMove(boolean active, float drawnX, float drawnY, int drawnSeq, long inputState) {
        return mayMove(active, drawnX, drawnY, 0f, 0f, drawnSeq, inputState);
    }

    static boolean mayMove(boolean active, float drawnX, float drawnY, float drawnH01, float drawnH10,
                           int drawnSeq, long inputState) {
        if (!active) return false;
        if (drawnX != 0f || drawnY != 0f || drawnH01 != 0f || drawnH10 != 0f) return true;
        return (int) inputState != drawnSeq || (inputState & MoonBridge.FRAME_WARP_STICK_DEFLECTED) != 0;
    }

    /** The refresh period from the gaps between refresh callbacks that followed each other, 0 before one. */
    private long refreshPeriodNs() {
        long period = 0;
        for (long gap : refreshGapsNs) {
            if (gap > 0 && (period == 0 || gap < period)) period = gap;
        }
        return period;
    }

    /**
     * Refreshes between pictures: draws the picture on screen again when its shift moved, so a turn shows on every
     * refresh and not only on the host's frames. Asked for after each picture drawn with a locked model, and again
     * only while the view turns (mayMove()), so a still view, an unlocked model or a stream without input costs no
     * refresh callbacks. Never while a draw is pending, a new picture is on its way, or before the refresh the last
     * draw asked for.
     */
    private void onRefresh(long frameTimeNanos) {
        refreshPosted = false;
        if (closed || paused || policy.getReason() != UpscalingPolicy.Reason.NONE) return;
        if (refreshFollowsNs != 0) {
            refreshGapsNs[refreshGapIndex] = frameTimeNanos - refreshFollowsNs;
            refreshGapIndex = (refreshGapIndex + 1) % refreshGapsNs.length;
        }
        refreshFollowsNs = 0;
        if (shownPtsUs < 0 || !mayMove(drawnActive, drawnShiftX, drawnShiftY, drawnCrossH01, drawnCrossH10,
                drawnInputSeq, MoonBridge.frameWarpInputState())) return;
        postRefresh();
        refreshFollowsNs = frameTimeNanos;
        // A redraw stamped now would queue behind a picture asked for a later refresh.
        // Retire a completed pipelined fence without blocking before deciding whether to skip.
        // If a decoded frame was waiting on that fence, draw it immediately because retiring the
        // fence removes pollCompletion.
        if (fence != 0 && pollFenceNonBlocking() && frameAvailable) {
            drawFrame();
            return;
        }
        if (fence != 0 || frameAvailable || frameTimeNanos < lastTargetNs + refreshPeriodNs() / 2 ||
                frames.oldestReleaseNs() != 0) return;
        try {
            // Peeked, so a refresh that draws nothing is not counted; the redraw takes its own shift (applyWarp)
            int code = MoonBridge.frameWarpPeekForPts(shownPtsUs, warpOut);
            boolean active = code != MoonBridge.FRAME_WARP_INACTIVE;
            if (!needsRedraw(drawnShiftX, drawnShiftY, drawnCrossH01, drawnCrossH10,
                    active ? warpOut[2] : 0f, active ? warpOut[3] : 0f,
                    GlesFrameWarpV2.value(active, warpOut, 2), GlesFrameWarpV2.value(active, warpOut, 3))
                    && Math.abs((active ? warpOut[6] : 1f) - drawnH00) < REDRAW_CROSS
                    && Math.abs((active ? warpOut[7] : 1f) - drawnH11) < REDRAW_CROSS) {
                if (!active && shouldDisarmZeroShift(drawnShiftX, drawnShiftY, drawnCrossH01, drawnCrossH10)) {
                    drawnActive = false;
                    drawnLeads = false;
                    refreshFollowsNs = 0;
                    if (choreographer != null && refreshPosted) {
                        choreographer.removeFrameCallback(warpRefresh);
                        refreshPosted = false;
                    }
                }
                return;
            }
            long nowNs = System.nanoTime();
            workStartNs = nowNs;
            gpuStartNs = nowNs;
            pendingDrops = 0;
            render(shownPtsUs, nowNs);
        } catch (RuntimeException e) {
            LimeLog.warning("Frame Warp redraw failed: " + e);
            failGpu(e);
        }
    }

    static String shaderSource(Context context, String name) throws IOException {
        try (InputStream stream = context.getAssets().open("shaders/" + name)) {
            ByteArrayOutputStream bytes = new ByteArrayOutputStream();
            byte[] buffer = new byte[4096];
            int count;
            while ((count = stream.read(buffer)) != -1) bytes.write(buffer, 0, count);
            return new String(bytes.toByteArray(), StandardCharsets.UTF_8);
        }
    }

    static void textureParameters(int target, int filter) {
        GLES30.glTexParameteri(target, GLES30.GL_TEXTURE_MIN_FILTER, filter);
        GLES30.glTexParameteri(target, GLES30.GL_TEXTURE_MAG_FILTER, filter);
        GLES30.glTexParameteri(target, GLES30.GL_TEXTURE_WRAP_S, GLES30.GL_CLAMP_TO_EDGE);
        GLES30.glTexParameteri(target, GLES30.GL_TEXTURE_WRAP_T, GLES30.GL_CLAMP_TO_EDGE);
    }

    private static int shader(int type, String source) {
        int shader = GLES30.glCreateShader(type);
        GLES30.glShaderSource(shader, source);
        GLES30.glCompileShader(shader);
        int[] status = new int[1];
        GLES30.glGetShaderiv(shader, GLES30.GL_COMPILE_STATUS, status, 0);
        if (status[0] == 0) {
            String log = GLES30.glGetShaderInfoLog(shader);
            GLES30.glDeleteShader(shader);
            throw new IllegalStateException("Upscaling shader: " + log);
        }
        return shader;
    }

    static int program(String vertexSource, String fragmentSource) {
        int vertex = shader(GLES30.GL_VERTEX_SHADER, vertexSource);
        int fragment = 0;
        int program = 0;
        try {
            fragment = shader(GLES30.GL_FRAGMENT_SHADER, fragmentSource);
            program = GLES30.glCreateProgram();
            GLES30.glAttachShader(program, vertex);
            GLES30.glAttachShader(program, fragment);
            GLES30.glLinkProgram(program);
            int[] status = new int[1];
            GLES30.glGetProgramiv(program, GLES30.GL_LINK_STATUS, status, 0);
            if (status[0] == 0) throw new IllegalStateException("Upscaling link: " + GLES30.glGetProgramInfoLog(program));
            return program;
        } catch (RuntimeException e) {
            if (program != 0) GLES30.glDeleteProgram(program);
            throw e;
        } finally {
            GLES30.glDeleteShader(vertex);
            if (fragment != 0) GLES30.glDeleteShader(fragment);
        }
    }

    /**
     * Whether a 10-bit BT.2020 PQ window surface can be created, the output packed HDR needs: the
     * same extension and 10-bit colour buffer initialize() requires, checked before HDR is asked for.
     */
    static boolean tenBitOutputSupported() {
        EGLDisplay display = EGL14.eglGetDisplay(EGL14.EGL_DEFAULT_DISPLAY);
        int[] version = new int[2];
        if (display == EGL14.EGL_NO_DISPLAY || !EGL14.eglInitialize(display, version, 0, version, 1)) return false;
        String extensions = EGL14.eglQueryString(display, EGL14.EGL_EXTENSIONS);
        return tenBitOutputSupported(extensions, tenBitConfigAvailable(display));
    }

    static boolean tenBitOutputSupported(String eglExtensions, boolean tenBitConfig) {
        return tenBitConfig && eglExtensions != null && eglExtensions.contains("EGL_EXT_gl_colorspace_bt2020_pq");
    }

    private static boolean tenBitConfigAvailable(EGLDisplay display) {
        int[] attributes = {
                EGL14.EGL_RENDERABLE_TYPE, 0x40, EGL14.EGL_SURFACE_TYPE, EGL14.EGL_WINDOW_BIT,
                EGL14.EGL_RED_SIZE, 10, EGL14.EGL_GREEN_SIZE, 10, EGL14.EGL_BLUE_SIZE, 10,
                EGL14.EGL_ALPHA_SIZE, 0, EGL14.EGL_NONE
        };
        EGLConfig[] configs = new EGLConfig[1];
        int[] count = new int[1];
        int[] value = new int[1];
        if (!EGL14.eglChooseConfig(display, attributes, 0, configs, 0, 1, count, 0) || count[0] == 0) return false;
        for (int channel : new int[] {EGL14.EGL_RED_SIZE, EGL14.EGL_GREEN_SIZE, EGL14.EGL_BLUE_SIZE}) {
            if (!EGL14.eglGetConfigAttrib(display, configs[0], channel, value, 0) || value[0] < 10) return false;
        }
        return true;
    }

    /** What failed, for the message after a GPU_ERROR: the step that threw, null for no GPU error. */
    String failureDetail() {
        return failureDetail;
    }

    private void failGpu(Exception e) {
        if (failureDetail == null) failureDetail = e.getMessage();
        policy.fail(UpscalingPolicy.Reason.GPU_ERROR);
    }

    private static void require(boolean success, String operation) {
        if (!success) throw new IllegalStateException(operation + " failed");
    }

    private void querySurfaceSize() {
        require(EGL14.eglQuerySurface(display, window, EGL14.EGL_WIDTH, size, 0), "EGL width");
        require(EGL14.eglQuerySurface(display, window, EGL14.EGL_HEIGHT, size, 1), "EGL height");
    }

    private void updateNativeResolution() {
        if (packing != null) {
            int nativeFlag = viewport[2] == packing.width && viewport[3] == packing.height ? 1 : 0;
            if (nativeResolutionUniform >= 0) {
                GLES30.glUseProgram(upscaleProgram);
                GLES30.glUniform1i(nativeResolutionUniform, nativeFlag);
            }
            if (lutFinalProgram != 0 && lutNativeResolutionUniform >= 0) {
                GLES30.glUseProgram(lutFinalProgram);
                GLES30.glUniform1i(lutNativeResolutionUniform, nativeFlag);
            }
        }
    }

    @Override
    public void onFrameAvailable(SurfaceTexture surfaceTexture) {
        if (closed || paused || policy.getReason() != UpscalingPolicy.Reason.NONE) return;
        frameAvailable = true;
        try {
            handler.removeCallbacks(pollCompletion);
            // Retire the previous frame's pipelined fence before latching the new frame.
            awaitFence();
            if (paused || fence != 0 || !frameAvailable || policy.getReason() != UpscalingPolicy.Reason.NONE) return;
            drawFrame();
        } catch (RuntimeException e) {
            LimeLog.warning("Upscaling frame failed: " + e);
            failGpu(e);
        }
    }

    /** A buffer's data space is any mix of standard, transfer and range; lint knows only the named ones. */
    @SuppressLint("WrongConstant")
    @RequiresApi(33)
    private static boolean isBt2020Pq(int space) {
        return DataSpace.getStandard(space) == DataSpace.STANDARD_BT2020 &&
                DataSpace.getTransfer(space) == DataSpace.TRANSFER_ST2084;
    }

    private void drawFrame() {
        if (closed || paused) return;
        try {
            frameAvailable = false;
            texture.updateTexImage();
            if (drawsPqWarp()) {
                // Refuse a decoder that tone maps for SurfaceTexture before showing its first pixel.
                if (Build.VERSION.SDK_INT < 33 || !isBt2020Pq(texture.getDataSpace())) {
                    policy.fail(UpscalingPolicy.Reason.HDR);
                    return;
                }
            }
            if (!frames.consume(texture.getTimestamp(), frame)) return;
            workStartNs = frame[0];
            gpuStartNs = System.nanoTime();
            pictureNs = gpuStartNs;
            pendingDrops = (int) frame[2];
            if (gpuStartNs - lastSurfaceQueryNs >= SURFACE_QUERY_INTERVAL_NS) {
                lastSurfaceQueryNs = gpuStartNs;
                querySurfaceSize();
                if (size[0] != surfaceWidth || size[1] != surfaceHeight) {
                    if (packing == null && !frameWarp && !colorLutOnly) {
                        policy.fail(UpscalingPolicy.Reason.SIZE_CHANGED);
                        return;
                    }
                    surfaceWidth = size[0];
                    surfaceHeight = size[1];
                    viewport = UpscalingPolicy.viewport(packing != null ? packing.width : pictureWidth,
                            packing != null ? packing.height : pictureHeight, surfaceWidth, surfaceHeight, stretch);
                    updateNativeResolution();
                }
            }
            texture.getTransformMatrix(transform);
            // A picture without padding samples SurfaceTexture's transform untouched.
            float[] crop = pictureCrop;
            if (crop[0] != 1f || crop[1] != 1f) UpscalingPolicy.applyCrop(transform, crop);
            if (frameWarp) shownPtsUs = frame[3];
            render(frame[3], frame[1]);
        } catch (RuntimeException e) {
            LimeLog.warning("Upscaling frame failed: " + e);
            failGpu(e);
        }
    }

    // A newly locked model keeps the scheduled target for its first draw. Stop clamping
    // immediately when the fade ends, even if motion cover still requests redraws.
    static long warpPresentNs(long target, long start, boolean ledBefore, boolean leadsNow) {
        return ledBefore && leadsNow ? Math.min(target, start) : target;
    }

    /** Draws the latched picture and presents it at presentNs; ptsUs is its decoder time ({@link #needsPts}). */
    private void render(long ptsUs, long presentNs) {
        boolean checkErrors = BuildConfig.DEBUG || ++drawnFrames % ERROR_CHECK_INTERVAL == 0;
        boolean ledBefore = drawnLeads;
        drawUpscaled(ptsUs, checkErrors);
        if (frameWarp) presentNs = warpPresentNs(presentNs, gpuStartNs, ledBefore, drawnLeads);
        fence = GLES30.glFenceSync(GLES30.GL_SYNC_GPU_COMMANDS_COMPLETE, 0);
        require(fence != 0, "GPU completion fence");
        require(EGLExt.eglPresentationTimeANDROID(display, window, presentNs), "EGL presentation time");
        if (frameWarp) lastTargetNs = presentNs > 0 ? presentNs : System.nanoTime();
        PackedHdr10Plus metadata = hdr10Plus;
        // The LUT changes the PQ values HDR10+ describes, as in VulkanRenderer::passHdr10Plus.
        if (metadata != null) metadata.present(ptsUs, hdr && !colorLutActive);
        require(EGL14.eglSwapBuffers(display, window), "EGL swap");
        submitDurationNs = System.nanoTime() - gpuStartNs;
        // Pipeline fence retirement 1 frame deep; fallback timer retires static frames before STALL_LIMIT_NS.
        handler.postDelayed(pollCompletion, IDLE_FENCE_POLL_MS);
    }

    /** The single-pass (or FSR's two-pass) draw of the latched picture into the window. */
    private void drawUpscaled(long ptsUs, boolean checkErrors) {
        boolean useLut = colorLutActive && lutFinalProgram != 0;
        GLES30.glActiveTexture(GLES30.GL_TEXTURE0);
        GLES30.glBindTexture(GLES11Ext.GL_TEXTURE_EXTERNAL_OES, sourceTexture);
        if (mode == UpscalingPolicy.Mode.FSR1) {
            GLES30.glUseProgram(upscaleProgram);
            GLES30.glUniformMatrix4fv(transformUniform, 1, false, transform, 0);
            GLES30.glBindFramebuffer(GLES30.GL_FRAMEBUFFER, framebuffer);
            GLES30.glInvalidateFramebuffer(GLES30.GL_FRAMEBUFFER, 1, COLOR_ATTACHMENT0, 0);
            GLES30.glViewport(0, 0, viewport[2], viewport[3]);
            GLES30.glDrawArrays(GLES30.GL_TRIANGLES, 0, 3);
            GLES30.glBindFramebuffer(GLES30.GL_FRAMEBUFFER, 0);
            GLES30.glUseProgram(useLut ? lutFinalProgram : rcasProgram);
            GLES30.glBindTexture(GLES30.GL_TEXTURE_2D, intermediateTexture);
        } else if (useLut) {
            GLES30.glUseProgram(lutFinalProgram);
            GLES30.glUniformMatrix4fv(lutTransformUniform, 1, false, transform, 0);
            GLES30.glBindFramebuffer(GLES30.GL_FRAMEBUFFER, framebuffer);
        } else {
            GLES30.glUseProgram(upscaleProgram);
            GLES30.glUniformMatrix4fv(transformUniform, 1, false, transform, 0);
            GLES30.glBindFramebuffer(GLES30.GL_FRAMEBUFFER, framebuffer);
        }
        GLES30.glClear(GLES30.GL_COLOR_BUFFER_BIT);
        GLES30.glViewport(viewport[0], viewport[1], viewport[2], viewport[3]);
        // Sample input after preparing the output surface, immediately before the picture draw.
        if (frameWarp && mode != UpscalingPolicy.Mode.FSR1) {
            if (useLut) applyWarp(ptsUs, lutWarpUniform, lutLensUniform, lutWarpV2);
            else applyWarp(ptsUs, warpUniform, lensUniform, warpV2);
        }
        GLES30.glDrawArrays(GLES30.GL_TRIANGLES, 0, 3);
        lensChanged = false;
        if (lens.open()) drawLens(useLut);
        if (checkErrors) require(GLES30.glGetError() == GLES30.GL_NO_ERROR, "Upscaling draw");
    }

    /** The magnifier: the last draw once more with the program still in use, enlarged and cut to the lens. */
    private void drawLens(boolean useLut) {
        int[] pass = lens.glPass(viewport, surfaceWidth, surfaceHeight, maxViewport);
        if (pass == null) return;
        // Packed 4:4:4 at its own size reads one pixel for one: enlarged, it has to interpolate.
        int nativeUniform = useLut ? lutNativeResolutionUniform : nativeResolutionUniform;
        boolean interpolate = packing != null && nativeUniform >= 0 &&
                viewport[2] == packing.width && viewport[3] == packing.height;
        if (interpolate) GLES30.glUniform1i(nativeUniform, 0);
        GLES30.glEnable(GLES30.GL_SCISSOR_TEST);
        GLES30.glScissor(pass[4], pass[5], pass[6], pass[7]);
        GLES30.glViewport(pass[0], pass[1], pass[2], pass[3]);
        GLES30.glDrawArrays(GLES30.GL_TRIANGLES, 0, 3);
        GLES30.glDisable(GLES30.GL_SCISSOR_TEST);
        if (interpolate) GLES30.glUniform1i(nativeUniform, 1);
    }

    static boolean shouldDisarmZeroShift(float drawnX, float drawnY, float drawnH01, float drawnH10) {
        return drawnX == 0f && drawnY == 0f && drawnH01 == 0f && drawnH10 == 0f;
    }

    private boolean pollFenceNonBlocking() {
        if (closed || paused || fence == 0 || policy.getReason() != UpscalingPolicy.Reason.NONE) return false;
        int status = GLES30.glClientWaitSync(fence, 0, 0);
        if (status == GLES30.GL_ALREADY_SIGNALED || status == GLES30.GL_CONDITION_SATISFIED) {
            handler.removeCallbacks(pollCompletion);
            GLES30.glDeleteSync(fence);
            fence = 0;
            workStartNs = 0;
            policy.recordFrame(gpuStartNs, submitDurationNs, pendingDrops);
            return true;
        }
        return false;
    }

    /** Retires the pending draw's fence in FENCE_WAIT_NS slices so a lost fence cannot hang this thread. */
    private void awaitFence() {
        if (closed || paused || fence == 0 || policy.getReason() != UpscalingPolicy.Reason.NONE) return;
        long waitStartNs = System.nanoTime();
        checkFence(GLES30.glClientWaitSync(fence, GLES30.GL_SYNC_FLUSH_COMMANDS_BIT, FENCE_WAIT_NS),
                System.nanoTime() - waitStartNs);
    }

    /** How long to leave a draw's fence alone after a wait of {@code waitedNs} ended without it: none after a full wait. */
    static long repostDelayMs(long waitedNs) {
        // A driver that returns early from the wait would otherwise spin this thread.
        return waitedNs >= FENCE_WAIT_NS / 2 ? 0 : 1;
    }

    private void checkFence(int status, long waitedNs) {
        long startNs = workStartNs, nowNs = System.nanoTime(), elapsed = nowNs - startNs;
        if (status == GLES30.GL_ALREADY_SIGNALED || status == GLES30.GL_CONDITION_SATISFIED) {
            GLES30.glDeleteSync(fence);
            fence = 0;
            workStartNs = 0;
            // Record submit time when GPU already finished during the inter-frame gap, or full
            // wall time when we actually waited on an overloaded GPU.
            long gpuNs = status == GLES30.GL_ALREADY_SIGNALED ? submitDurationNs : (System.nanoTime() - gpuStartNs);
            policy.recordFrame(gpuStartNs, gpuNs, pendingDrops);
            if (!closed && !paused && frameAvailable && policy.getReason() == UpscalingPolicy.Reason.NONE) drawFrame();
        } else if (status == GLES30.GL_WAIT_FAILED) {
            if (failureDetail == null) failureDetail = "GPU fence wait failed";
            policy.fail(UpscalingPolicy.Reason.GPU_ERROR);
        } else {
            policy.checkStall(startNs, nowNs);
            if (!closed && !paused && policy.getReason() == UpscalingPolicy.Reason.NONE) {
                handler.postDelayed(pollCompletion, repostDelayMs(waitedNs));
            }
        }
    }

    void setHdrMode(boolean enabled, byte[] metadata) {
        byte[] copy = metadata == null ? null : metadata.clone();
        handler.post(() -> {
            if (closed || paused) return;
            try {
                hdr = enabled;
                hdrMetadata = copy;
                updateHdr();
            } catch (RuntimeException e) {
                LimeLog.warning("GLES HDR output failed: " + e);
                failGpu(e);
            }
        });
    }

    private void updateHdr() {
        require(!hdr || tenBit, "10-bit HDR output");
        if (packing != null) updatePackedColor();
        applyLutUniformState();
        if (tenBit) updateWindowMetadata();
    }

    private void updatePackedColor() {
        GLES30.glUseProgram(upscaleProgram);
        GLES30.glUniform4i(GLES30.glGetUniformLocation(upscaleProgram, "colorimetry"),
                tenBit ? 1 : 0, packing.colorRange, hdr ? 2 : packing.colorSpace, hdr ? 1 : 0);
        if (lutFinalProgram != 0 && lutColorimetryUniform >= 0) {
            GLES30.glUseProgram(lutFinalProgram);
            GLES30.glUniform4i(lutColorimetryUniform,
                    tenBit ? 1 : 0, packing.colorRange, hdr ? 2 : packing.colorSpace, hdr ? 1 : 0);
        }
    }

    private void updateWindowMetadata() {
        String extensions = EGL14.eglQueryString(display, EGL14.EGL_EXTENSIONS);
        ByteBuffer metadata = hdr && hdrMetadata != null && hdrMetadata.length >= 24 ?
                ByteBuffer.wrap(hdrMetadata).order(ByteOrder.LITTLE_ENDIAN) : null;
        if (extensions.contains("EGL_EXT_surface_SMPTE2086_metadata")) {
            for (int i = 0; i < 10; i++) {
                int value = -1; // EGL_DONT_CARE is absent from Android's EGL14 bindings.
                if (metadata != null) {
                    value = metadata.getShort(i * 2) & 0xffff;
                    // Control metadata stores maximum luminance in nits and minimum in 0.0001 nits.
                    if (i == 8) value *= 50000;
                    if (i == 9) value *= 5;
                }
                require(EGL14.eglSurfaceAttrib(display, window, 0x3341 + i, value), "HDR mastering metadata");
            }
        }
        if (extensions.contains("EGL_EXT_surface_CTA861_3_metadata")) {
            for (int i = 0; i < 2; i++) require(EGL14.eglSurfaceAttrib(display, window, 0x3360 + i,
                    metadata == null ? -1 : (metadata.getShort(20 + i * 2) & 0xffff) * 50000),
                    "HDR content metadata");
        }
    }

    /** Stops further GL presentation without blocking on the EGL thread (safe from the UI thread). */
    void pausePresentation() {
        paused = true;
        if (handler == null) return;
        handler.removeCallbacks(pollCompletion);
        handler.post(() -> {
            if (choreographer != null) choreographer.removeFrameCallback(warpRefresh);
            refreshPosted = false;
        });
    }

    @Override
    public void close() {
        paused = true;
        closed = true;
        handler.post(() -> {
            handler.removeCallbacksAndMessages(null);
            if (choreographer != null) choreographer.removeFrameCallback(warpRefresh);
            if (inputSurface != null) inputSurface.release();
            if (texture != null) texture.release();
            if (hdr10Plus != null) hdr10Plus.close();
            if (display != EGL14.EGL_NO_DISPLAY) {
                if (fence != 0) GLES30.glDeleteSync(fence);
                // The context owns the programs, textures and framebuffer.
                // Never call eglTerminate(EGL_DEFAULT_DISPLAY): Android HWUI shares the
                // process-wide default EGLDisplay and terminating it invalidates UI contexts.
                EGL14.eglMakeCurrent(display, EGL14.EGL_NO_SURFACE, EGL14.EGL_NO_SURFACE, EGL14.EGL_NO_CONTEXT);
                if (window != EGL14.EGL_NO_SURFACE) EGL14.eglDestroySurface(display, window);
                if (eglContext != EGL14.EGL_NO_CONTEXT) EGL14.eglDestroyContext(display, eglContext);
                EGL14.eglReleaseThread();
            }
            thread.quit();
        });
        boolean interrupted = false;
        long deadlineMs = System.currentTimeMillis() + CLOSE_JOIN_MS;
        while (thread.isAlive()) {
            long leftMs = deadlineMs - System.currentTimeMillis();
            if (leftMs <= 0) {
                // The GL thread is stuck in the driver (init or teardown). Abandon it: it is a
                // daemon, its queued cleanup still runs if it ever returns, and teardown must
                // not hang behind it (often under codecRecoveryMonitor).
                LimeLog.severe("Upscaling GL thread did not end within " + CLOSE_JOIN_MS +
                        " ms on close; abandoning it and failing any later use");
                policy.fail(UpscalingPolicy.Reason.GPU_ERROR);
                break;
            }
            try {
                thread.join(leftMs);
            } catch (InterruptedException e) {
                interrupted = true;
            }
        }
        if (interrupted) Thread.currentThread().interrupt();
    }
}

/**
 * Headless EGL 1.4 / OpenGL ES 3.0 context and {@link SurfaceTexture} OES-to-2D blit fallback.
 *
 * <p>Ported from Moonlight XR ({@code Gilleece/moonlight-android-xr}, commit {@code c5f4d08},
 * {@code app/src/main/java/com/limelight/binding/video/GlPassthroughRenderer.java} and
 * {@code app/src/main/jni/xr-renderer/xr_session.c} lines 139–174), GPL-3.0-only,
 * Copyright (c) Sean Gilleece and Moonlight Android contributors.
 * Changed by Rubylight, 2027-01-02: adapted into an offscreen EGL3 pbuffer provider for
 * {@code XrGraphicsBindingOpenGLESAndroidKHR} and a {@code SurfaceTexture} OES-to-FBO blitter
 * with exact sRGB-to-linear linearization for {@code GL_SRGB8_ALPHA8} FBO targets (C4),
 * latch-before-acquire timestamp deduplication so an unwritten swapchain image is never released,
 * and bitmap upload for the slim in-headset bar.
 */
package com.limelight.xr;

import android.graphics.Bitmap;
import android.graphics.SurfaceTexture;
import android.opengl.EGL14;
import android.opengl.EGLConfig;
import android.opengl.EGLContext;
import android.opengl.EGLDisplay;
import android.opengl.EGLSurface;
import android.opengl.GLES11Ext;
import android.opengl.GLES30;
import android.opengl.GLUtils;
import android.view.Surface;

import java.nio.ByteBuffer;
import java.nio.ByteOrder;
import java.nio.FloatBuffer;

/** Offscreen EGL 1.4 / OpenGL ES 3.0 context and {@link SurfaceTexture} blitter on the XR render thread. */
public final class GlSurfaceTextureFallback {
    private static final int EGL_OPENGL_ES3_BIT = 0x00000040;
    private static final String VERTEX_SHADER =
            "attribute vec4 a_position;\nattribute vec4 a_texcoord;\nuniform mat4 u_texmatrix;\n" +
            "varying vec2 v_texcoord;\nvoid main() {\n" +
            "    gl_Position = a_position;\n    v_texcoord = (u_texmatrix * a_texcoord).xy;\n}\n";
    static final String FRAGMENT_SHADER =
            "#extension GL_OES_EGL_image_external : require\nprecision mediump float;\n" +
            "varying vec2 v_texcoord;\nuniform samplerExternalOES u_texture;\nuniform int u_srgb_to_linear;\n" +
            "vec3 srgbToLinear(vec3 c) {\n" +
            "    vec3 low = c / 12.92;\n" +
            "    vec3 high = pow((c + vec3(0.055)) / 1.055, vec3(2.4));\n" +
            "    return mix(low, high, step(vec3(0.04045), c));\n}\n" +
            "void main() {\n    vec4 color = texture2D(u_texture, v_texcoord);\n" +
            "    if (u_srgb_to_linear != 0) color.rgb = srgbToLinear(clamp(color.rgb, 0.0, 1.0));\n" +
            "    gl_FragColor = color;\n}\n";
    private static final float[] VERTEX_DATA = {
            -1.0f, -1.0f, 0.0f, 0.0f,  1.0f, -1.0f, 1.0f, 0.0f,
            -1.0f,  1.0f, 0.0f, 1.0f,  1.0f,  1.0f, 1.0f, 1.0f,
    };

    /** Tracks last drawn SurfaceTexture timestamp so duplicate timestamps never acquire a swapchain image. */
    static final class TimestampGate {
        private long lastDrawnTimestamp;
        private boolean drawnAnyFrame;

        boolean accept(long timestampNs) {
            if (drawnAnyFrame && timestampNs == lastDrawnTimestamp) return false;
            lastDrawnTimestamp = timestampNs;
            drawnAnyFrame = true;
            return true;
        }
    }

    private EGLDisplay eglDisplay = EGL14.EGL_NO_DISPLAY;
    private EGLConfig eglConfig;
    private EGLContext eglContext = EGL14.EGL_NO_CONTEXT;
    private EGLSurface eglPbuffer = EGL14.EGL_NO_SURFACE;
    private int program, positionAttrib, texCoordAttrib, texMatrixUniform, fboId, oesTextureId;
    private int srgbToLinearUniform = -1;
    private FloatBuffer vertexBuffer;
    private SurfaceTexture surfaceTexture;
    private Surface inputSurface;
    private final float[] texMatrix = new float[16];
    private final TimestampGate timestampGate = new TimestampGate();
    private volatile boolean framePending;

    public boolean initEgl() {
        eglDisplay = EGL14.eglGetDisplay(EGL14.EGL_DEFAULT_DISPLAY);
        if (eglDisplay == EGL14.EGL_NO_DISPLAY) return false;
        int[] ver = new int[2];
        if (!EGL14.eglInitialize(eglDisplay, ver, 0, ver, 1)) {
            eglDisplay = EGL14.EGL_NO_DISPLAY;
            return false;
        }
        int[] cfgAttrs = {
                EGL14.EGL_RED_SIZE, 8, EGL14.EGL_GREEN_SIZE, 8, EGL14.EGL_BLUE_SIZE, 8, EGL14.EGL_ALPHA_SIZE, 8,
                EGL14.EGL_RENDERABLE_TYPE, EGL_OPENGL_ES3_BIT, EGL14.EGL_SURFACE_TYPE, EGL14.EGL_PBUFFER_BIT, EGL14.EGL_NONE
        };
        EGLConfig[] configs = new EGLConfig[1];
        int[] num = new int[1];
        if (!EGL14.eglChooseConfig(eglDisplay, cfgAttrs, 0, configs, 0, 1, num, 0) || num[0] < 1) {
            releaseEgl();
            return false;
        }
        eglConfig = configs[0];
        eglContext = EGL14.eglCreateContext(eglDisplay, eglConfig, EGL14.EGL_NO_CONTEXT,
                new int[]{EGL14.EGL_CONTEXT_CLIENT_VERSION, 3, EGL14.EGL_NONE}, 0);
        if (eglContext == EGL14.EGL_NO_CONTEXT) {
            releaseEgl();
            return false;
        }
        eglPbuffer = EGL14.eglCreatePbufferSurface(eglDisplay, eglConfig,
                new int[]{EGL14.EGL_WIDTH, 1, EGL14.EGL_HEIGHT, 1, EGL14.EGL_NONE}, 0);
        if (eglPbuffer == EGL14.EGL_NO_SURFACE
                || !EGL14.eglMakeCurrent(eglDisplay, eglPbuffer, eglPbuffer, eglContext)) {
            releaseEgl();
            return false;
        }
        return true;
    }

    public boolean initSurfaceTexture(int videoWidth, int videoHeight) {
        program = buildProgram();
        if (program == 0) return false;
        positionAttrib = GLES30.glGetAttribLocation(program, "a_position");
        texCoordAttrib = GLES30.glGetAttribLocation(program, "a_texcoord");
        texMatrixUniform = GLES30.glGetUniformLocation(program, "u_texmatrix");
        srgbToLinearUniform = GLES30.glGetUniformLocation(program, "u_srgb_to_linear");
        vertexBuffer = ByteBuffer.allocateDirect(VERTEX_DATA.length * 4)
                .order(ByteOrder.nativeOrder()).asFloatBuffer();
        vertexBuffer.put(VERTEX_DATA).position(0);

        int[] textures = new int[1];
        GLES30.glGenTextures(1, textures, 0);
        oesTextureId = textures[0];
        GLES30.glBindTexture(GLES11Ext.GL_TEXTURE_EXTERNAL_OES, oesTextureId);
        GLES30.glTexParameteri(GLES11Ext.GL_TEXTURE_EXTERNAL_OES, GLES30.GL_TEXTURE_MIN_FILTER, GLES30.GL_LINEAR);
        GLES30.glTexParameteri(GLES11Ext.GL_TEXTURE_EXTERNAL_OES, GLES30.GL_TEXTURE_MAG_FILTER, GLES30.GL_LINEAR);
        GLES30.glTexParameteri(GLES11Ext.GL_TEXTURE_EXTERNAL_OES, GLES30.GL_TEXTURE_WRAP_S, GLES30.GL_CLAMP_TO_EDGE);
        GLES30.glTexParameteri(GLES11Ext.GL_TEXTURE_EXTERNAL_OES, GLES30.GL_TEXTURE_WRAP_T, GLES30.GL_CLAMP_TO_EDGE);

        surfaceTexture = new SurfaceTexture(oesTextureId);
        surfaceTexture.setDefaultBufferSize(Math.max(1, videoWidth), Math.max(1, videoHeight));
        surfaceTexture.setOnFrameAvailableListener(st -> framePending = true);
        inputSurface = new Surface(surfaceTexture);
        return true;
    }

    private boolean bindFboForTexture(int targetTextureId) {
        if (targetTextureId == 0) return false;
        if (fboId == 0) {
            int[] fbos = new int[1];
            GLES30.glGenFramebuffers(1, fbos, 0);
            fboId = fbos[0];
        }
        GLES30.glBindFramebuffer(GLES30.GL_FRAMEBUFFER, fboId);
        GLES30.glFramebufferTexture2D(
                GLES30.GL_FRAMEBUFFER, GLES30.GL_COLOR_ATTACHMENT0, GLES30.GL_TEXTURE_2D, targetTextureId, 0);
        if (GLES30.glCheckFramebufferStatus(GLES30.GL_FRAMEBUFFER) != GLES30.GL_FRAMEBUFFER_COMPLETE) {
            GLES30.glBindFramebuffer(GLES30.GL_FRAMEBUFFER, 0);
            return false;
        }
        return true;
    }

    public long getEglDisplayHandle() { return eglDisplay == EGL14.EGL_NO_DISPLAY ? 0L : eglDisplay.getNativeHandle(); }
    public long getEglConfigHandle() { return eglConfig == null ? 0L : eglConfig.getNativeHandle(); }
    public long getEglContextHandle() { return eglContext == EGL14.EGL_NO_CONTEXT ? 0L : eglContext.getNativeHandle(); }
    public Surface getInputSurface() { return inputSurface; }

    /** Latches newest SurfaceTexture frame and checks timestamp BEFORE acquiring any OpenXR image. */
    public boolean latchPendingFrame() {
        if (surfaceTexture == null || program == 0 || !framePending) return false;
        framePending = false;
        surfaceTexture.updateTexImage();
        if (!timestampGate.accept(surfaceTexture.getTimestamp())) return false;
        surfaceTexture.getTransformMatrix(texMatrix);
        return true;
    }

    /** Blits the already-latched OES frame into an acquired OpenXR GLES 2D swapchain texture. */
    public boolean blitLatchedToTexture(int targetTextureId, int width, int height, boolean srgbToLinear) {
        if (program == 0 || !bindFboForTexture(targetTextureId)) return false;
        GLES30.glViewport(0, 0, Math.max(1, width), Math.max(1, height));
        GLES30.glUseProgram(program);
        GLES30.glActiveTexture(GLES30.GL_TEXTURE0);
        GLES30.glBindTexture(GLES11Ext.GL_TEXTURE_EXTERNAL_OES, oesTextureId);
        GLES30.glUniformMatrix4fv(texMatrixUniform, 1, false, texMatrix, 0);
        if (srgbToLinearUniform >= 0) GLES30.glUniform1i(srgbToLinearUniform, srgbToLinear ? 1 : 0);
        vertexBuffer.position(0);
        GLES30.glVertexAttribPointer(positionAttrib, 2, GLES30.GL_FLOAT, false, 16, vertexBuffer);
        GLES30.glEnableVertexAttribArray(positionAttrib);
        vertexBuffer.position(2);
        GLES30.glVertexAttribPointer(texCoordAttrib, 2, GLES30.GL_FLOAT, false, 16, vertexBuffer);
        GLES30.glEnableVertexAttribArray(texCoordAttrib);
        GLES30.glDrawArrays(GLES30.GL_TRIANGLE_STRIP, 0, 4);
        GLES30.glBindFramebuffer(GLES30.GL_FRAMEBUFFER, 0);
        GLES30.glFlush();
        return true;
    }

    public boolean clearTexture(int targetTextureId, int width, int height, float r, float g, float b, float a) {
        if (!bindFboForTexture(targetTextureId)) return false;
        GLES30.glViewport(0, 0, Math.max(1, width), Math.max(1, height));
        GLES30.glClearColor(r, g, b, a);
        GLES30.glClear(GLES30.GL_COLOR_BUFFER_BIT);
        GLES30.glBindFramebuffer(GLES30.GL_FRAMEBUFFER, 0);
        GLES30.glFlush();
        return true;
    }

    public boolean uploadBitmapToTexture(Bitmap bitmap, int targetTextureId) {
        if (bitmap == null || bitmap.isRecycled() || targetTextureId == 0) return false;
        GLES30.glBindTexture(GLES30.GL_TEXTURE_2D, targetTextureId);
        GLUtils.texSubImage2D(GLES30.GL_TEXTURE_2D, 0, 0, 0, bitmap);
        GLES30.glBindTexture(GLES30.GL_TEXTURE_2D, 0);
        GLES30.glFlush();
        return true;
    }

    public void releaseEgl() {
        if (program != 0) { GLES30.glDeleteProgram(program); program = 0; }
        if (fboId != 0) { GLES30.glDeleteFramebuffers(1, new int[]{fboId}, 0); fboId = 0; }
        if (oesTextureId != 0) { GLES30.glDeleteTextures(1, new int[]{oesTextureId}, 0); oesTextureId = 0; }
        if (eglDisplay != EGL14.EGL_NO_DISPLAY) {
            EGL14.eglMakeCurrent(eglDisplay, EGL14.EGL_NO_SURFACE, EGL14.EGL_NO_SURFACE, EGL14.EGL_NO_CONTEXT);
            if (eglPbuffer != EGL14.EGL_NO_SURFACE) { EGL14.eglDestroySurface(eglDisplay, eglPbuffer); eglPbuffer = EGL14.EGL_NO_SURFACE; }
            if (eglContext != EGL14.EGL_NO_CONTEXT) { EGL14.eglDestroyContext(eglDisplay, eglContext); eglContext = EGL14.EGL_NO_CONTEXT; }
            EGL14.eglReleaseThread();
            eglDisplay = EGL14.EGL_NO_DISPLAY;
            eglConfig = null;
        }
    }

    public void cleanupSurface() {
        if (inputSurface != null) { inputSurface.release(); inputSurface = null; }
        if (surfaceTexture != null) { surfaceTexture.release(); surfaceTexture = null; }
    }

    private static int buildProgram() {
        int vs = compileShader(GLES30.GL_VERTEX_SHADER, VERTEX_SHADER);
        int fs = compileShader(GLES30.GL_FRAGMENT_SHADER, FRAGMENT_SHADER);
        if (vs == 0 || fs == 0) {
            if (vs != 0) GLES30.glDeleteShader(vs);
            if (fs != 0) GLES30.glDeleteShader(fs);
            return 0;
        }
        int prog = GLES30.glCreateProgram();
        GLES30.glAttachShader(prog, vs);
        GLES30.glAttachShader(prog, fs);
        GLES30.glLinkProgram(prog);
        GLES30.glDeleteShader(vs);
        GLES30.glDeleteShader(fs);
        int[] linked = new int[1];
        GLES30.glGetProgramiv(prog, GLES30.GL_LINK_STATUS, linked, 0);
        if (linked[0] == 0) { GLES30.glDeleteProgram(prog); return 0; }
        return prog;
    }

    private static int compileShader(int type, String source) {
        int shader = GLES30.glCreateShader(type);
        GLES30.glShaderSource(shader, source);
        GLES30.glCompileShader(shader);
        int[] compiled = new int[1];
        GLES30.glGetShaderiv(shader, GLES30.GL_COMPILE_STATUS, compiled, 0);
        if (compiled[0] == 0) { GLES30.glDeleteShader(shader); return 0; }
        return shader;
    }
}

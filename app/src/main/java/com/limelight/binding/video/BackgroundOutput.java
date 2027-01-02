/** A temporary, draining decoder surface when Android takes a hidden SurfaceView away. */
package com.limelight.binding.video;

import android.graphics.ImageFormat;
import android.media.Image;
import android.media.ImageReader;
import android.media.MediaCodec;
import android.os.Handler;
import android.os.Looper;
import android.view.Surface;

import com.limelight.LimeLog;

final class BackgroundOutput {
    private final MediaCodecDecoderRenderer renderer;
    private ImageReader sink;

    BackgroundOutput(MediaCodecDecoderRenderer renderer) {
        this.renderer = renderer;
    }

    synchronized boolean hide() {
        if (sink != null || !direct()) return false;
        try {
            sink = ImageReader.newInstance(renderer.initialWidth, renderer.initialHeight, ImageFormat.PRIVATE, 2);
            sink.setOnImageAvailableListener(this::drain, new Handler(Looper.getMainLooper()));
            if (moveTo(sink.getSurface())) return true;
        } catch (RuntimeException unavailable) {
            LimeLog.info("A temporary stream surface is unavailable");
        }
        close();
        return false;
    }

    private synchronized void drain(ImageReader reader) {
        if (reader != sink) return;
        Image image = reader.acquireLatestImage();
        if (image != null) image.close();
    }

    synchronized boolean show(Surface surface) {
        if (sink == null || !moveTo(surface)) return false;
        close();
        return true;
    }

    /**
     * Reattaches the decoder onto a freshly created {@link Surface} (for example a recreated
     * OpenXR swapchain surface after headset sleep/wake) by requesting a planned decoder restart
     * instead of relying on {@link MediaCodec#setOutputSurface(Surface)}, which silently fails
     * with {@code queueBuffer -32} on some codecs/consumers across session stop/start.
     *
     * <p>The draining {@link ImageReader} sink stays alive until {@link MediaCodecRecovery}
     * stops the codec and detaches it, then {@link #closeIfDetached()} frees the sink cleanly.
     */
    synchronized boolean isHidden() {
        return sink != null && renderer.renderTarget == sink.getSurface();
    }

    synchronized boolean reattachWithRestart(Surface surface) {
        if (surface == null || !surface.isValid() || renderer.videoDecoder == null || renderer.stopping
                || renderer.vulkanRenderer != null || renderer.upscaler != null || renderer.packing != null) {
            return false;
        }
        Surface previous = renderer.renderTarget;
        renderer.renderTarget = surface;
        renderer.codecRecoveryAttempts = 0;
        if (renderer.session.requestRestart("headset wake surface reattach")) {
            return true;
        }
        renderer.renderTarget = previous;
        return false;
    }

    synchronized void closeIfDetached() {
        if (sink != null && renderer.renderTarget != sink.getSurface()) {
            close();
        }
    }

    // Never change a GL/Vulkan consumer or wait on codecRecoveryMonitor from SurfaceHolder callbacks.
    boolean direct() {
        return renderer.videoDecoder != null && !renderer.stopping && renderer.vulkanRenderer == null
                && renderer.upscaler == null && renderer.packing == null
                && renderer.codecRecoveryType.get() == MediaCodecDecoderRenderer.CR_RECOVERY_TYPE_NONE;
    }

    private boolean moveTo(Surface surface) {
        MediaCodec decoder = renderer.videoDecoder;
        if (decoder == null || !direct() || !surface.isValid()) return false;
        Surface previous = renderer.renderTarget;
        renderer.renderTarget = surface;
        try {
            decoder.setOutputSurface(surface);
            if (decoder == renderer.videoDecoder && direct()) return true;
        } catch (RuntimeException unsupported) {
            // Some codecs cannot change surface usage. Let the usual resume-only reconnect take over.
            LimeLog.info("The decoder needs a new stream surface");
        }
        renderer.renderTarget = previous;
        return false;
    }

    synchronized void close() {
        if (sink == null) return;
        sink.setOnImageAvailableListener(null, null);
        sink.close();
        sink = null;
    }
}

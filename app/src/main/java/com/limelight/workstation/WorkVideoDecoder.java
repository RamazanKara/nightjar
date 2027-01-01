/** Live Android MediaCodec Surface decoder for Nightjar Workstation video access units. */
package com.limelight.workstation;

import android.media.MediaCodec;
import android.media.MediaFormat;
import android.os.Build;
import android.os.Handler;
import android.os.Looper;
import android.os.SystemClock;
import android.view.Surface;

import androidx.annotation.NonNull;
import androidx.annotation.Nullable;

import com.limelight.LimeLog;

import java.io.ByteArrayOutputStream;
import java.io.IOException;
import java.nio.ByteBuffer;
import java.util.ArrayList;
import java.util.Arrays;
import java.util.HashMap;
import java.util.Iterator;
import java.util.LinkedHashMap;
import java.util.List;
import java.util.Map;
import java.util.function.LongConsumer;

/**
 * Decodes authenticated H.264, HEVC and AV1 Work access units directly onto one or more live
 * {@link Surface}s. One {@link MediaCodec} is active at a time; switching codec, resolution or
 * surface releases the old codec, blanks the output and requests a fresh IDR from the Work
 * session. Decode failures drop the codec immediately, request an IDR and refuse deltas until
 * the next independent picture arrives. {@link #clear()} releases the codec and blanks output
 * synchronously on detach, handoff, revocation, isolation loss or Activity pause.
 *
 * <p>{@link CodecFactory} and {@link CodecSink} are injectable so Robolectric JVM tests cover
 * dispatch, reconfiguration, IDR retry and immediate clear without hardware {@code MediaCodec}.
 */
public final class WorkVideoDecoder {
    public static final String MIME_H264 = "video/avc";
    public static final String MIME_HEVC = "video/hevc";
    public static final String MIME_AV1 = "video/av01";

    /** Maximum single access unit the native bridge can hand to Java. */
    public static final int MAX_FRAME_BYTES = 8 * 1024 * 1024;

    /** Requests a fresh independent picture from the Work session. */
    public interface KeyframeRequester {
        void requestKeyframe();
    }

    /** Notified whenever the decoder starts or stops producing visible frames. */
    public interface BlankListener {
        void onBlankChanged(boolean blanked);
    }

    /** Notified when a decoded frame actually renders to a surface or that surface blanks. */
    public interface FramePresentationListener {
        /**
         * Returns {@code true} only when presentation confirmation succeeded and the surface may
         * unblank; returning {@code false} keeps the decoder blanked. {@code width} and
         * {@code height} are the window's own size on the PC, which clicks count in. The PC
         * centres it in the frame, with black bars if that has another shape.
         */
        boolean onFrameRendered(long window, long incarnation, long revision, int width, int height,
                                int frameWidth, int frameHeight);

        void onPresentationBlanked(long window);

        /**
         * A full picture of another window, or of this one after a new layout, is about to take
         * the place of {@code window}. Its last picture may stay on the screen until then.
         */
        default void onWindowChanging(long window) {
            onPresentationBlanked(window);
        }
    }

    /** Testable hardware seam around one platform decoder instance. */
    public interface CodecSink {
        /**
         * Configures and starts the decoder for {@code mime} at {@code width x height}. The
         * first IDR access unit is supplied so Annex-B parameter sets can populate codec CSD.
         */
        void configure(@NonNull String mime, int width, int height, @NonNull Surface surface,
                       @NonNull byte[] accessUnit, int offset, int length) throws IOException;

        /**
         * Whether the decoder has room for another access unit now. One that is still busy with those before it has
         * not failed: the next one waits.
         */
        default boolean hasInputRoom() {
            return true;
        }

        /** Queues one complete access unit. Returns false on any decode/queue failure. */
        boolean queueAccessUnit(@NonNull byte[] data, int offset, int length,
                                long presentationTimeUs, boolean keyFrame);

        /**
         * Non-blockingly drains decoded output buffers onto the target {@link Surface}, invoking
         * {@code onRenderedPtsUs} with each rendered buffer's exact {@code presentationTimeUs}. A picture
         * that a newer one has already replaced is not rendered.
         * Returns {@code false} if the codec reports a fatal dequeue/release error.
         */
        boolean drainOutput(@NonNull LongConsumer onRenderedPtsUs);

        /** Why the last queue or drain failed, or null if the platform gave no reason. */
        @Nullable
        default RuntimeException failure() {
            return null;
        }

        /** Stops and releases the decoder immediately. Must be idempotent. */
        void release();
    }

    /** Creates one {@link CodecSink} for a configuration. */
    public interface CodecFactory {
        @NonNull CodecSink create();
    }

    /** One encoded access unit drained from the Rust Work session queue. */
    public static final class Frame {
        public final long window;
        public final long incarnation;
        @NonNull public final String codec;
        public final int width;
        public final int height;
        /** The window's own size on the PC. In another shape than the frame it has bars there. */
        public final int windowWidth;
        public final int windowHeight;
        public final long timestampUs;
        public final boolean idr;
        public final long revision;
        public final int frameNumber;
        private final byte[] data;
        private final int offset;
        private final int length;

        /** A window as large as its frame. */
        public Frame(long window, long incarnation, @NonNull String codec, int width, int height,
                     long timestampUs, boolean idr, long revision, int frameNumber,
                     @NonNull byte[] data, int offset, int length) {
            this(window, incarnation, codec, width, height, width, height, timestampUs, idr,
                    revision, frameNumber, data, offset, length);
        }

        public Frame(long window, long incarnation, @NonNull String codec, int width, int height,
                     int windowWidth, int windowHeight, long timestampUs, boolean idr,
                     long revision, int frameNumber,
                     @NonNull byte[] data, int offset, int length) {
            if (codec == null) throw new IllegalArgumentException("codec");
            if (data == null) throw new IllegalArgumentException("data");
            if (offset < 0 || length < 0 || offset > data.length - length) {
                throw new IllegalArgumentException("range");
            }
            this.window = window;
            this.incarnation = incarnation;
            this.codec = codec;
            this.width = width;
            this.height = height;
            this.windowWidth = windowWidth;
            this.windowHeight = windowHeight;
            this.timestampUs = timestampUs;
            this.idr = idr;
            this.revision = revision;
            this.frameNumber = frameNumber;
            this.data = data;
            this.offset = offset;
            this.length = length;
        }

        public int length() {
            return length;
        }

        /** Returns a detached copy of the encoded bytes for offline inspection. */
        @NonNull
        public byte[] copyBytes() {
            return Arrays.copyOfRange(data, offset, offset + length);
        }

        /** Zeroes the encoded payload; called as soon as the frame is consumed or dropped. */
        public void wipe() {
            Arrays.fill(data, offset, offset + length, (byte) 0);
        }

        @Override
        public String toString() {
            return "WorkVideoDecoder.Frame{window=" + window + ",codec=" + codec
                    + ",width=" + width + ",height=" + height + ",idr=" + idr
                    + ",revision=" + revision + ",length=" + length + "}";
        }
    }

    private static final int MAX_PENDING_SUBMISSIONS = 64;
    // A decoder that takes nothing for this long is stuck, not busy.
    private static final long INPUT_STALL_NANOS = 500_000_000L;

    private static final class SubmittedFrame {
        final long window;
        final long incarnation;
        final long revision;
        final int width;
        final int height;
        final int frameWidth;
        final int frameHeight;

        SubmittedFrame(@NonNull Frame frame) {
            window = frame.window;
            incarnation = frame.incarnation;
            revision = frame.revision;
            width = frame.windowWidth;
            height = frame.windowHeight;
            frameWidth = frame.width;
            frameHeight = frame.height;
        }
    }

    private final CodecFactory factory;
    @Nullable private final KeyframeRequester keyframeRequester;
    @Nullable private final BlankListener blankListener;
    @Nullable private FramePresentationListener presentationListener;
    private final Map<Long, Surface> surfaces = new HashMap<>();
    private final LinkedHashMap<Long, SubmittedFrame> pendingSubmissions = new LinkedHashMap<>();

    @Nullable private CodecSink sink;
    @Nullable private String activeMime;
    private int activeWidth;
    private int activeHeight;
    private boolean hasActiveSurface;
    private long activeSurfaceId;
    private boolean hasActiveWindow;
    private long activeWindowId;
    private long activeIncarnation;
    private long nextSubmissionPtsUs = 1L;
    private boolean awaitingKeyframe = true;
    private boolean keyframeRequested;
    private boolean blanked = true;
    private boolean inputFull;
    private long inputFullSinceNanos;
    // The last failure in the log. It is tried again and again, and each reason goes there once.
    @Nullable private String toldFailure;

    /** Uses the platform {@code MediaCodec} factory. */
    public WorkVideoDecoder(@NonNull KeyframeRequester keyframeRequester) {
        this(new MediaCodecFactory(), keyframeRequester, null);
    }

    /** Test/preview constructor with an injectable codec seam. */
    public WorkVideoDecoder(@NonNull CodecFactory factory,
                            @Nullable KeyframeRequester keyframeRequester) {
        this(factory, keyframeRequester, null);
    }

    /** Test/preview constructor with injectable codec and blanking seams. */
    public WorkVideoDecoder(@NonNull CodecFactory factory,
                            @Nullable KeyframeRequester keyframeRequester,
                            @Nullable BlankListener blankListener) {
        if (factory == null) throw new IllegalArgumentException("factory");
        this.factory = factory;
        this.keyframeRequester = keyframeRequester;
        this.blankListener = blankListener;
    }

    /** Registers a verified frame-presentation observer (unblank + native receipt ack). */
    public synchronized void setPresentationListener(
            @Nullable FramePresentationListener listener) {
        this.presentationListener = listener;
    }

    /** Registers or replaces the live surface for a Work surface/window id. */
    public synchronized void setSurface(long surfaceId, @NonNull Surface surface) {
        if (surface == null) throw new IllegalArgumentException("surface");
        Surface previous = surfaces.put(surfaceId, surface);
        if (previous == surface) return;
        if ((hasActiveSurface && activeSurfaceId == surfaceId) || previous != null) {
            resetForSurfaceChangeLocked(true);
        } else if (sink == null) {
            // A fresh surface after dropped frames needs an independent picture.
            awaitingKeyframe = true;
            requestKeyframeLocked();
        }
    }

    /** Removes a surface and immediately drops the codec if it was rendering there. */
    public synchronized void removeSurface(long surfaceId) {
        Surface removed = surfaces.remove(surfaceId);
        if (removed == null) return;
        if (hasActiveSurface && activeSurfaceId == surfaceId) {
            resetForSurfaceChangeLocked(false);
        } else if (sink == null) {
            // The keyframe it asked for may find no surface, so the next surface asks for one of its own.
            keyframeRequested = false;
        }
    }

    /** Drops the active codec, blanks output and requests an IDR after a surface change. */
    public synchronized void onSurfaceChanged(long surfaceId, @NonNull Surface surface) {
        if (surface == null) throw new IllegalArgumentException("surface");
        surfaces.put(surfaceId, surface);
        if ((hasActiveSurface && activeSurfaceId == surfaceId) || sink != null) {
            resetForSurfaceChangeLocked(true);
        } else {
            awaitingKeyframe = true;
            requestKeyframeLocked();
        }
    }

    /**
     * Non-blockingly drains any decoded output buffers already ready in the active codec so a
     * delayed lone IDR confirms presentation even without a following input frame.
     */
    public synchronized void drainOutput() {
        drainPendingOutputLocked();
    }

    /**
     * Whether {@link #decode} can take the next access unit now. After a burst the decoder may be full for a moment;
     * the pictures then stay in the session's queue. A stuck decoder gets the next one, fails and is opened again.
     */
    public synchronized boolean acceptsFrame(long nowNanos) {
        if (sink == null || sink.hasInputRoom()) {
            inputFull = false;
            return true;
        }
        if (!inputFull) {
            inputFull = true;
            inputFullSinceNanos = nowNanos;
        }
        return nowNanos - inputFullSinceNanos >= INPUT_STALL_NANOS;
    }

    /** Decodes one access unit; drops deltas until a fresh IDR after any error or reconfig. */
    public synchronized void decode(@NonNull Frame frame) {
        if (frame == null) return;
        try {
            if (frame.length() <= 0 || frame.length() > MAX_FRAME_BYTES) return;
            String mime = mimeForCodec(frame.codec);
            if (mime == null) {
                tellFailureLocked("doesn't know this format", frame, null);
                requestKeyframeLocked();
                return;
            }
            Long surfaceKey = resolveSurfaceKeyLocked(frame.window);
            if (surfaceKey == null) return;
            long resolvedSurfaceId = surfaceKey.longValue();
            Surface surface = surfaces.get(surfaceKey);
            if (surface == null || !surface.isValid()) {
                if (hasActiveSurface && activeSurfaceId == resolvedSurfaceId) {
                    resetForSurfaceChangeLocked(false);
                }
                return;
            }
            boolean needsConfig = sink == null || !mime.equals(activeMime)
                    || frame.width != activeWidth || frame.height != activeHeight
                    || !hasActiveSurface || resolvedSurfaceId != activeSurfaceId
                    || !hasActiveWindow || frame.window != activeWindowId
                    || frame.incarnation != activeIncarnation;
            if (needsConfig) {
                boolean hadCodec = sink != null;
                long previousWindow = hasActiveWindow
                        ? activeWindowId
                        : (hasActiveSurface ? activeSurfaceId : 0L);
                if (!frame.idr) {
                    if (hadCodec) {
                        releaseCodecLocked();
                        setBlankedLocked(true);
                        notifyBlankedLocked(previousWindow);
                    }
                    awaitingKeyframe = true;
                    requestKeyframeLocked();
                    return;
                }
                releaseCodecLocked();
                setBlankedLocked(true);
                if (hadCodec && presentationListener != null) {
                    presentationListener.onWindowChanging(previousWindow);
                }
                CodecSink created = null;
                try {
                    created = factory.create();
                    created.configure(mime, frame.width, frame.height, surface,
                            frame.data, frame.offset, frame.length);
                    sink = created;
                    activeMime = mime;
                    activeWidth = frame.width;
                    activeHeight = frame.height;
                    hasActiveSurface = true;
                    activeSurfaceId = resolvedSurfaceId;
                    hasActiveWindow = true;
                    activeWindowId = frame.window;
                    activeIncarnation = frame.incarnation;
                    awaitingKeyframe = true;
                    keyframeRequested = false;
                } catch (IOException | RuntimeException failure) {
                    if (created != null) {
                        try {
                            created.release();
                        } catch (RuntimeException ignored) {
                        }
                    }
                    tellFailureLocked("doesn't start", frame, failure);
                    releaseCodecLocked();
                    awaitingKeyframe = true;
                    setBlankedLocked(true);
                    requestKeyframeLocked();
                    return;
                }
            }
            if (!frame.idr && awaitingKeyframe) {
                requestKeyframeLocked();
                return;
            }
            long submissionToken = nextSubmissionPtsUs++;
            boolean queued;
            RuntimeException refused;
            try {
                queued = sink.queueAccessUnit(frame.data, frame.offset, frame.length,
                        submissionToken, frame.idr);
                refused = sink.failure();
            } catch (RuntimeException failure) {
                queued = false;
                refused = failure;
            }
            if (!queued) {
                tellFailureLocked("takes no picture", frame, refused);
                long failedWindow = hasActiveWindow ? activeWindowId : frame.window;
                releaseCodecLocked();
                awaitingKeyframe = true;
                keyframeRequested = false;
                setBlankedLocked(true);
                notifyBlankedLocked(failedWindow);
                requestKeyframeLocked();
                return;
            }
            if (pendingSubmissions.size() >= MAX_PENDING_SUBMISSIONS) {
                Iterator<Long> oldest = pendingSubmissions.keySet().iterator();
                if (oldest.hasNext()) {
                    oldest.next();
                    oldest.remove();
                }
            }
            pendingSubmissions.put(submissionToken, new SubmittedFrame(frame));
            awaitingKeyframe = false;
            keyframeRequested = false;
            drainPendingOutputLocked();
        } finally {
            frame.wipe();
        }
    }

    /** Immediately stops/releases the codec, blanks every surface and discards pending state. */
    public synchronized void clear() {
        long previous = hasActiveWindow
                ? activeWindowId
                : (hasActiveSurface ? activeSurfaceId : 0L);
        releaseCodecLocked();
        awaitingKeyframe = true;
        keyframeRequested = false;
        setBlankedLocked(true);
        notifyBlankedLocked(previous);
    }

    /** Releases the codec and forgets every registered surface. */
    public synchronized void release() {
        clear();
        surfaces.clear();
    }

    /** Forces a fresh IDR request (for example after transport loss or a decoder error). */
    public synchronized void requestKeyframe() {
        awaitingKeyframe = true;
        keyframeRequested = false;
        requestKeyframeLocked();
    }

    public synchronized boolean isBlanked() {
        return blanked;
    }

    public synchronized boolean hasCodec() {
        return sink != null;
    }

    @Nullable
    public synchronized String activeCodec() {
        return activeMime;
    }

    public synchronized int activeWidth() {
        return activeWidth;
    }

    public synchronized int activeHeight() {
        return activeHeight;
    }

    public synchronized int surfaceCount() {
        return surfaces.size();
    }

    @Nullable
    public static String mimeForCodec(@Nullable String codec) {
        if (codec == null) return null;
        String normalized = codec.trim().toLowerCase(java.util.Locale.ROOT);
        switch (normalized) {
            case "h264":
            case "avc":
            case "avc1":
            case "video/avc":
                return MIME_H264;
            case "hevc":
            case "h265":
            case "hvc1":
            case "hev1":
            case "video/hevc":
                return MIME_HEVC;
            case "av1":
            case "av01":
            case "video/av01":
                return MIME_AV1;
            default:
                return null;
        }
    }

    @Nullable
    private Long resolveSurfaceKeyLocked(long window) {
        if (surfaces.containsKey(window)) return Long.valueOf(window);
        if (surfaces.containsKey(0L)) return Long.valueOf(0L);
        return null;
    }

    private void drainPendingOutputLocked() {
        CodecSink active = sink;
        if (active == null || !hasActiveWindow || !hasActiveSurface) return;
        final SubmittedFrame[] latestRendered = {null};
        boolean healthy;
        RuntimeException broken;
        try {
            healthy = active.drainOutput(renderedToken -> {
                SubmittedFrame matched = pendingSubmissions.get(renderedToken);
                if (matched != null
                        && matched.window == activeWindowId
                        && matched.incarnation == activeIncarnation) {
                    latestRendered[0] = matched;
                    Iterator<Long> it = pendingSubmissions.keySet().iterator();
                    while (it.hasNext()) {
                        Long key = it.next();
                        it.remove();
                        if (key.longValue() == renderedToken) break;
                    }
                }
            });
            broken = active.failure();
        } catch (RuntimeException failure) {
            healthy = false;
            broken = failure;
        }
        if (!healthy) {
            tellFailureLocked("failed", null, broken);
            long failedWindow = activeWindowId;
            releaseCodecLocked();
            awaitingKeyframe = true;
            keyframeRequested = false;
            setBlankedLocked(true);
            notifyBlankedLocked(failedWindow);
            requestKeyframeLocked();
            return;
        }
        SubmittedFrame rendered = latestRendered[0];
        if (rendered != null) {
            boolean confirmed = presentationListener == null
                    || presentationListener.onFrameRendered(rendered.window,
                            rendered.incarnation, rendered.revision,
                            rendered.width, rendered.height,
                            rendered.frameWidth, rendered.frameHeight);
            if (confirmed) {
                toldFailure = null;
                setBlankedLocked(false);
            } else {
                setBlankedLocked(true);
                notifyBlankedLocked(rendered.window);
            }
        }
    }

    private void resetForSurfaceChangeLocked(boolean requestKeyframe) {
        long previous = hasActiveWindow
                ? activeWindowId
                : (hasActiveSurface ? activeSurfaceId : 0L);
        releaseCodecLocked();
        awaitingKeyframe = true;
        keyframeRequested = false;
        setBlankedLocked(true);
        notifyBlankedLocked(previous);
        if (requestKeyframe) requestKeyframeLocked();
    }

    private void notifyBlankedLocked(long window) {
        if (presentationListener != null) {
            presentationListener.onPresentationBlanked(window);
        }
    }

    private void releaseCodecLocked() {
        CodecSink old = sink;
        sink = null;
        inputFull = false;
        activeMime = null;
        activeWidth = 0;
        activeHeight = 0;
        hasActiveSurface = false;
        activeSurfaceId = 0L;
        hasActiveWindow = false;
        activeWindowId = 0L;
        activeIncarnation = 0L;
        pendingSubmissions.clear();
        if (old != null) {
            try {
                old.release();
            } catch (RuntimeException ignored) {
                // Hardware decoders may already be dead; local state is dropped regardless.
            }
        }
    }

    /** {@code frame} is null if the decoder was open. */
    private void tellFailureLocked(@NonNull String what, @Nullable Frame frame, @Nullable Exception failure) {
        String format = frame == null ? activeMime + " " + activeWidth + "x" + activeHeight
                : frame.codec + " " + frame.width + "x" + frame.height;
        String line = "Work: this device's decoder " + what + " (" + format + ")";
        if (failure != null) line += ": " + failure;
        if (failure != null && failure.getCause() != null) line += ": " + failure.getCause();
        if (line.equals(toldFailure)) return;
        toldFailure = line;
        LimeLog.warning(line);
    }

    private void requestKeyframeLocked() {
        if (keyframeRequested) return;
        keyframeRequested = true;
        if (keyframeRequester != null) keyframeRequester.requestKeyframe();
    }

    private void setBlankedLocked(boolean next) {
        if (blanked == next) return;
        blanked = next;
        if (blankListener != null) blankListener.onBlankChanged(blanked);
    }

    /** Platform {@code MediaCodec} decoder sink; uses a Surface output and Annex-B CSD. */
    static final class MediaCodecFactory implements CodecFactory {
        @NonNull
        @Override
        public CodecSink create() {
            return new MediaCodecSink();
        }
    }

    private static final class MediaCodecSink implements CodecSink {
        @Nullable private MediaCodec codec;
        private WorkVideoRates rates;
        private final MediaCodec.BufferInfo bufferInfo = new MediaCodec.BufferInfo();
        // An input buffer configure or hasInputRoom got from the codec for the next access unit, or negative.
        private int roomIndex = -1;
        @Nullable private RuntimeException failure;

        @Override
        public void configure(@NonNull String mime, int width, int height,
                              @NonNull Surface surface, @NonNull byte[] accessUnit,
                              int offset, int length) throws IOException {
            release();
            if (!surface.isValid()) throw new IOException("surface is not valid");
            MediaFormat format = MediaFormat.createVideoFormat(mime, width, height);
            addCodecSpecificData(format, mime, accessUnit, offset, length);
            MediaCodec created = MediaCodec.createDecoderByType(mime);
            try {
                created.configure(format, surface, null, 0);
                created.start();
            } catch (RuntimeException failure) {
                try {
                    created.release();
                } catch (RuntimeException ignored) {
                }
                throw new IOException("MediaCodec configure failed for " + mime, failure);
            }
            try {
                // It has no input buffer at once, and the keyframe that opens it can't wait in the queue.
                roomIndex = created.dequeueInputBuffer(INPUT_STALL_NANOS / 1000);
            } catch (RuntimeException failure) {
                roomIndex = -1; // queueAccessUnit meets the same error and reports it.
            }
            WorkVideoRates counters = new WorkVideoRates(SystemClock.elapsedRealtime());
            if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.M) {
                try {
                    // Count the renderer's feedback separately from releaseOutputBuffer.
                    // Late callbacks can reach only the counters of their original codec.
                    created.setOnFrameRenderedListener((source, ptsUs, atNs) ->
                            counters.rendered.incrementAndGet(), new Handler(Looper.getMainLooper()));
                    counters.observeRendering = true;
                } catch (RuntimeException unavailable) {
                    // A device can decode without reporting presentation.
                }
            }
            rates = counters;
            codec = created;
        }

        @Override
        public boolean hasInputRoom() {
            MediaCodec active = codec;
            if (active == null || roomIndex >= 0) return true;
            try {
                roomIndex = active.dequeueInputBuffer(0);
            } catch (RuntimeException failure) {
                return true; // queueAccessUnit meets the same error and reports it.
            }
            return roomIndex >= 0;
        }

        @Override
        public boolean queueAccessUnit(@NonNull byte[] data, int offset, int length,
                                       long presentationTimeUs, boolean keyFrame) {
            MediaCodec active = codec;
            if (active == null) return false;
            int inputIndex = roomIndex;
            roomIndex = -1;
            for (int attempt = 0; attempt < 3 && inputIndex < 0; attempt++) {
                try {
                    inputIndex = active.dequeueInputBuffer(attempt == 0 ? 0 : 2_000);
                } catch (RuntimeException failed) {
                    failure = failed;
                    return false;
                }
            }
            if (inputIndex < 0) return false;
            try {
                ByteBuffer input = active.getInputBuffer(inputIndex);
                if (input == null) return false;
                input.clear();
                if (length > input.capacity()) return false;
                input.put(data, offset, length);
                int flags = keyFrame ? MediaCodec.BUFFER_FLAG_KEY_FRAME : 0;
                active.queueInputBuffer(inputIndex, 0, length, presentationTimeUs, flags);
                rates.queued++;
            } catch (RuntimeException failed) {
                failure = failed;
                return false;
            }
            return true;
        }

        @Override
        public boolean drainOutput(@NonNull LongConsumer onRenderedPtsUs) {
            MediaCodec active = codec;
            if (active == null) return true;
            String report = rates.sample(SystemClock.elapsedRealtime());
            if (report != null) LimeLog.info(report);
            int newestIndex = -1;
            long newestPtsUs = 0L;
            try {
                for (int i = 0; i < 16; i++) {
                    int outputIndex = active.dequeueOutputBuffer(bufferInfo, 0);
                    if (outputIndex >= 0) {
                        rates.decoded++;
                        if (newestIndex >= 0) active.releaseOutputBuffer(newestIndex, false);
                        newestIndex = outputIndex;
                        newestPtsUs = bufferInfo.presentationTimeUs;
                        continue;
                    }
                    if (outputIndex == MediaCodec.INFO_OUTPUT_FORMAT_CHANGED
                            || outputIndex == MediaCodec.INFO_OUTPUT_BUFFERS_CHANGED) {
                        continue;
                    }
                    break;
                }
                if (newestIndex < 0) return true;
                // With the time of now Android shows the last of the pictures given to it for one refresh. The
                // picture's own time is only a counter: each would get a refresh of its own, and what a hiccup
                // left waiting would stay behind for as long as the picture moves.
                active.releaseOutputBuffer(newestIndex, System.nanoTime());
                rates.submitted++;
            } catch (RuntimeException failed) {
                failure = failed;
                return false;
            }
            onRenderedPtsUs.accept(newestPtsUs);
            return true;
        }

        @Nullable
        @Override
        public RuntimeException failure() {
            return failure;
        }

        @Override
        public void release() {
            MediaCodec active = codec;
            codec = null;
            roomIndex = -1;
            if (active == null) return;
            try {
                active.stop();
            } catch (RuntimeException ignored) {
            }
            try {
                active.release();
            } catch (RuntimeException ignored) {
            }
        }

        private static void addCodecSpecificData(@NonNull MediaFormat format, @NonNull String mime,
                                                 @NonNull byte[] data, int offset, int length) {
            if (MIME_H264.equals(mime)) {
                byte[] sps = null;
                byte[] pps = null;
                for (byte[] unit : annexBUnits(data, offset, length)) {
                    int header = nalHeaderOffset(unit);
                    if (header < 0 || header >= unit.length) continue;
                    int type = unit[header] & 0x1F;
                    if (type == 7) sps = unit;
                    else if (type == 8) pps = unit;
                }
                if (sps != null) format.setByteBuffer("csd-0", ByteBuffer.wrap(sps));
                if (pps != null) format.setByteBuffer("csd-1", ByteBuffer.wrap(pps));
            } else if (MIME_HEVC.equals(mime)) {
                ByteArrayOutputStream combined = new ByteArrayOutputStream();
                for (byte[] unit : annexBUnits(data, offset, length)) {
                    int header = nalHeaderOffset(unit);
                    if (header < 0 || header >= unit.length) continue;
                    int type = (unit[header] & 0xFF) >> 1;
                    if (type == 32 || type == 33 || type == 34) {
                        combined.write(unit, 0, unit.length);
                    }
                }
                if (combined.size() > 0) {
                    format.setByteBuffer("csd-0", ByteBuffer.wrap(combined.toByteArray()));
                }
            }
        }

        private static List<byte[]> annexBUnits(byte[] data, int offset, int length) {
            List<byte[]> units = new ArrayList<>();
            int end = offset + length;
            int start = -1;
            int i = offset;
            while (i + 2 < end) {
                boolean three = data[i] == 0 && data[i + 1] == 0 && data[i + 2] == 1;
                boolean four = i + 3 < end && data[i] == 0 && data[i + 1] == 0
                        && data[i + 2] == 0 && data[i + 3] == 1;
                if (three || four) {
                    int startCode = four ? 4 : 3;
                    if (start >= 0 && i > start) {
                        units.add(Arrays.copyOfRange(data, start, i));
                    }
                    start = i;
                    i += startCode;
                } else {
                    i++;
                }
            }
            if (start >= 0 && start < end) {
                units.add(Arrays.copyOfRange(data, start, end));
            }
            return units;
        }

        private static int nalHeaderOffset(byte[] unit) {
            if (unit.length >= 4 && unit[0] == 0 && unit[1] == 0 && unit[2] == 0
                    && unit[3] == 1) {
                return 4;
            }
            if (unit.length >= 3 && unit[0] == 0 && unit[1] == 0 && unit[2] == 1) {
                return 3;
            }
            return -1;
        }
    }
}

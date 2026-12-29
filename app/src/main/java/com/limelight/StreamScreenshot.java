/**
 * Pure video-surface screenshot capture for active Android streams: uses {@link PixelCopy} on the
 * decoder {@link Surface} (API 26+) so HUD overlays, virtual controls, and closed drawers never
 * appear in the PNG, and publishes to {@code Pictures/Nightjar} via {@link MediaStore.Images}
 * without requiring legacy external-storage permissions on Android 10+.
 */
package com.limelight;

import android.content.ContentResolver;
import android.content.ContentValues;
import android.content.Context;
import android.graphics.Bitmap;
import android.media.MediaScannerConnection;
import android.net.Uri;
import android.os.Build;
import android.os.Environment;
import android.os.Handler;
import android.os.HandlerThread;
import android.os.Looper;
import android.provider.MediaStore;
import android.view.PixelCopy;
import android.view.Surface;
import com.limelight.binding.video.MediaCodecDecoderRenderer;

import java.io.File;
import java.io.FileOutputStream;
import java.io.IOException;
import java.io.OutputStream;
import java.text.SimpleDateFormat;
import java.util.Date;
import java.util.Locale;
import java.util.concurrent.atomic.AtomicBoolean;
import java.util.function.BooleanSupplier;

/** Captures a clean stream video frame into {@code Pictures/Nightjar} as a PNG. */
public final class StreamScreenshot {
    /** MediaStore relative directory on Android 10+ (zero runtime storage permissions required). */
    public static final String RELATIVE_DIR = Environment.DIRECTORY_PICTURES + "/Nightjar";
    private static final int MAX_EDGE_PX = 3840;
    private static final int MAX_TITLE_CHARS = 32;

    /** Result callback delivered on the caller's UI handler. */
    public interface Callback {
        /** The picture is copied and the screen may change again. The file is written after this. */
        default void onCaptured() { }
        void onSaved(String filename);
        void onFailed(String reason);
    }

    /** Testable seam around {@link PixelCopy#request(Surface, Bitmap, PixelCopy.OnPixelCopyFinishedListener, Handler)}. */
    interface PixelCopier {
        void copy(Surface surface, Bitmap dest, PixelCopy.OnPixelCopyFinishedListener listener, Handler handler);
    }

    private StreamScreenshot() { }

    /** PixelCopy from a video {@link Surface} requires Android 8.0 (API 26) or newer. */
    public static boolean isSupported() {
        return Build.VERSION.SDK_INT >= Build.VERSION_CODES.O;
    }

    /** Computes capture dimensions preferring the active stream size, bounded to {@link #MAX_EDGE_PX}. */
    public static int[] targetSize(int streamWidth, int streamHeight, int viewWidth, int viewHeight) {
        int width = streamWidth > 0 && streamHeight > 0 ? streamWidth : viewWidth;
        int height = streamWidth > 0 && streamHeight > 0 ? streamHeight : viewHeight;
        if (width <= 0 || height <= 0) {
            return null;
        }
        int longest = Math.max(width, height);
        if (longest > MAX_EDGE_PX) {
            float scale = MAX_EDGE_PX / (float) longest;
            width = Math.max(1, Math.round(width * scale));
            height = Math.max(1, Math.round(height * scale));
        }
        return new int[] {width, height};
    }

    /** Builds a deterministic millisecond-precision PNG filename such as {@code Nightjar_Hollow_Peaks_20261220_094500_123.png}. */
    public static String buildFilename(String appName, long epochMs) {
        String clean = sanitizeAppName(appName);
        SimpleDateFormat fmt = new SimpleDateFormat("yyyyMMdd_HHmmss_SSS", Locale.US);
        String stamp = fmt.format(new Date(epochMs));
        return clean.isEmpty() ? "Nightjar_" + stamp + ".png" : "Nightjar_" + clean + "_" + stamp + ".png";
    }

    private static String sanitizeAppName(String raw) {
        if (raw == null) return "";
        StringBuilder sb = new StringBuilder();
        boolean lastUnderscore = false;
        for (int i = 0; i < raw.length() && sb.length() < MAX_TITLE_CHARS; i++) {
            char c = raw.charAt(i);
            if ((c >= 'A' && c <= 'Z') || (c >= 'a' && c <= 'z') || (c >= '0' && c <= '9') || c == '-') {
                sb.append(c);
                lastUnderscore = false;
            } else if (!lastUnderscore && sb.length() > 0) {
                sb.append('_');
                lastUnderscore = true;
            }
        }
        int end = sb.length();
        while (end > 0 && sb.charAt(end - 1) == '_') end--;
        return sb.substring(0, end);
    }

    /**
     * Captures the pure video surface via {@link PixelCopy} and writes the PNG into {@code Pictures/Nightjar}.
     */
    public static void capture(Context context, Surface surface, MediaCodecDecoderRenderer renderer,
                               int width, int height, String appName, Callback callback) {
        capture(context, surface, renderer, width, height, appName, () -> true, callback);
    }

    static void capture(Context context, Surface surface, MediaCodecDecoderRenderer renderer,
                        int width, int height, String appName, BooleanSupplier current, Callback callback) {
        Handler mainHandler = new Handler(Looper.getMainLooper());
        if (!isSupported()) {
            deliverFailure(mainHandler, callback, "Requires Android 8.0 or newer");
            return;
        }
        if (context == null || width <= 0 || height <= 0) {
            deliverFailure(mainHandler, callback, "No active video frame");
            return;
        }
        Context appContext = context.getApplicationContext();
        String filename = buildFilename(appName, System.currentTimeMillis());
        if (surface != null) {
            HandlerThread thread = new HandlerThread("StreamScreenshot");
            thread.start();
            Handler copyHandler = new Handler(thread.getLooper());
            captureWithSurface(appContext, surface, width, height, filename,
                    copierFor(renderer, current), copyHandler, mainHandler, thread::quitSafely, callback);
            return;
        }
        deliverFailure(mainHandler, callback, "Video surface unavailable");
    }

    /** Package-private testable entry point with injectable {@link PixelCopier} and handlers. */
    static void captureWithSurface(Context context, Surface surface, int width, int height, String filename,
                                   PixelCopier copier, Handler copyHandler, Handler resultHandler,
                                   Runnable cleanup, Callback callback) {
        // PixelCopy's handler only schedules its reply. Allocation and the renderer's wait for a
        // picture underneath the direct layer must also happen on the copy thread.
        if (!copyHandler.post(() -> copySurface(context, surface, width, height, filename,
                copier, copyHandler, resultHandler, cleanup, callback))) {
            if (cleanup != null) cleanup.run();
            deliverFailure(resultHandler, callback, "Screenshot thread stopped");
        }
    }

    private static void copySurface(Context context, Surface surface, int width, int height, String filename,
                                    PixelCopier copier, Handler copyHandler, Handler resultHandler,
                                    Runnable cleanup, Callback callback) {
        if (!isSupported() || context == null || surface == null || !surface.isValid()
                || width <= 0 || height <= 0 || copier == null) {
            if (cleanup != null) cleanup.run();
            deliverFailure(resultHandler, callback, "Video surface unavailable");
            return;
        }
        final Bitmap bitmap;
        try {
            bitmap = Bitmap.createBitmap(width, height, Bitmap.Config.ARGB_8888);
        } catch (OutOfMemoryError | RuntimeException e) {
            if (cleanup != null) cleanup.run();
            LimeLog.warning("Stream screenshot allocation failed: " + e.getMessage());
            deliverFailure(resultHandler, callback, String.valueOf(e.getMessage()));
            return;
        }
        // A request may report an error even after handing the bitmap to its listener.
        AtomicBoolean finished = new AtomicBoolean();
        try {
            copier.copy(surface, bitmap, copyResult -> {
                if (finished.getAndSet(true)) return;
                if (copyResult != PixelCopy.SUCCESS) {
                    bitmap.recycle();
                    if (cleanup != null) cleanup.run();
                    LimeLog.warning("Stream screenshot PixelCopy failed: code=" + copyResult);
                    deliverFailure(resultHandler, callback, "PixelCopy error " + copyResult);
                    return;
                }
                // The destination owns the pixels now, even if the source has since gone away.
                deliverCaptured(resultHandler, callback);
                saveAndDeliver(context, bitmap, filename, resultHandler, cleanup, callback);
            }, copyHandler);
        } catch (OutOfMemoryError | RuntimeException e) {
            if (finished.getAndSet(true)) return;
            bitmap.recycle();
            if (cleanup != null) cleanup.run();
            LimeLog.warning("Stream screenshot PixelCopy request failed: " + e.getMessage());
            deliverFailure(resultHandler, callback, String.valueOf(e.getMessage()));
        }
    }

    /**
     * Copies out of the video surface. {@code renderer} is the one drawing into it, or null: its picture may be on a
     * layer above the surface, and PixelCopy would report a black picture as copied.
     */
    static PixelCopier copierFor(MediaCodecDecoderRenderer renderer) {
        return copierFor(renderer, () -> true);
    }

    private static PixelCopier copierFor(MediaCodecDecoderRenderer renderer, BooleanSupplier current) {
        return (surface, dest, listener, handler) -> {
            boolean active = current.getAsBoolean();
            if (active && renderer != null && !renderer.pictureInSurface()) {
                handler.post(() -> listener.onPixelCopyFinished(PixelCopy.ERROR_SOURCE_NO_DATA));
            } else if (!active || !surface.isValid() || !current.getAsBoolean()) {
                // The renderer can wait through a pause and resume with the same valid surface.
                handler.post(() -> listener.onPixelCopyFinished(PixelCopy.ERROR_SOURCE_INVALID));
            } else {
                requestPixelCopy(surface, dest, listener, handler);
            }
        };
    }

    private static void requestPixelCopy(Surface surface, Bitmap dest,
                                         PixelCopy.OnPixelCopyFinishedListener listener, Handler handler) {
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.O) {
            PixelCopy.request(surface, dest, listener, handler);
        } else {
            handler.post(() -> listener.onPixelCopyFinished(PixelCopy.ERROR_UNKNOWN));
        }
    }

    private static void saveAndDeliver(Context context, Bitmap bitmap, String filename,
                                       Handler resultHandler, Runnable cleanup, Callback callback) {
        try {
            Uri uri = savePng(context, bitmap, filename);
            String savedName = filename;
            if (uri != null && "file".equals(uri.getScheme()) && uri.getPath() != null) {
                savedName = new File(uri.getPath()).getName();
            }
            deliverSuccess(resultHandler, callback, savedName);
        } catch (IOException | RuntimeException | OutOfMemoryError e) {
            LimeLog.warning("Stream screenshot save failed: " + e.getMessage());
            deliverFailure(resultHandler, callback, String.valueOf(e.getMessage()));
        } finally {
            bitmap.recycle();
            if (cleanup != null) cleanup.run();
        }
    }

    /** Atomically reserves a unique file path inside {@code dir}, appending {@code _1}, {@code _2}, … on collision. */
    static File uniqueFile(File dir, String filename) throws IOException {
        int dot = filename.lastIndexOf('.');
        String stem = dot > 0 ? filename.substring(0, dot) : filename;
        String ext = dot > 0 ? filename.substring(dot) : "";
        for (int attempt = 0; attempt < 10_000; attempt++) {
            String candidateName = attempt == 0 ? filename : stem + "_" + attempt + ext;
            File candidate = new File(dir, candidateName);
            if (candidate.createNewFile()) {
                return candidate;
            }
        }
        throw new IOException("Could not reserve unique screenshot filename for " + filename);
    }

    /** Encodes {@code bitmap} as a PNG into {@code Pictures/Nightjar} via MediaStore (API 29+) or app pictures dir. */
    static Uri savePng(Context context, Bitmap bitmap, String filename) throws IOException {
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.Q) {
            ContentResolver resolver = context.getContentResolver();
            ContentValues values = new ContentValues();
            values.put(MediaStore.Images.Media.DISPLAY_NAME, filename);
            values.put(MediaStore.Images.Media.MIME_TYPE, "image/png");
            values.put(MediaStore.Images.Media.RELATIVE_PATH, RELATIVE_DIR);
            values.put(MediaStore.Images.Media.IS_PENDING, 1);
            Uri uri = resolver.insert(MediaStore.Images.Media.EXTERNAL_CONTENT_URI, values);
            if (uri == null) {
                throw new IOException("MediaStore rejected screenshot entry");
            }
            boolean published = false;
            try {
                try (OutputStream out = resolver.openOutputStream(uri, "w")) {
                    if (out == null) {
                        throw new IOException("Could not open MediaStore stream");
                    }
                    if (!bitmap.compress(Bitmap.CompressFormat.PNG, 100, out)) {
                        throw new IOException("PNG encoding failed");
                    }
                    out.flush();
                }
                ContentValues ready = new ContentValues();
                ready.put(MediaStore.Images.Media.IS_PENDING, 0);
                if (resolver.update(uri, ready, null, null) != 1) {
                    throw new IOException("MediaStore did not publish the screenshot");
                }
                published = true;
                return uri;
            } finally {
                if (!published) {
                    try {
                        resolver.delete(uri, null, null);
                    } catch (RuntimeException ignored) {
                    }
                }
            }
        }
        File base = context.getExternalFilesDir(Environment.DIRECTORY_PICTURES);
        if (base == null) {
            throw new IOException("External pictures storage unavailable");
        }
        File dir = new File(base, "Nightjar");
        if (!dir.isDirectory() && !dir.mkdirs()) {
            throw new IOException("Could not create screenshot directory");
        }
        File outFile = uniqueFile(dir, filename);
        writeReservedPng(bitmap, dir, outFile);
        MediaScannerConnection.scanFile(context, new String[] {outFile.getAbsolutePath()},
                new String[] {"image/png"}, null);
        return Uri.fromFile(outFile);
    }

    /** Owns the reserved path from before temp creation until the PNG has been committed. */
    static void writeReservedPng(Bitmap bitmap, File dir, File outFile) throws IOException {
        File tempFile = null;
        boolean published = false;
        try {
            tempFile = File.createTempFile(".nightjar_shot_", ".tmp", dir);
            try (FileOutputStream out = new FileOutputStream(tempFile)) {
                if (!bitmap.compress(Bitmap.CompressFormat.PNG, 100, out)) {
                    throw new IOException("PNG encoding failed");
                }
                out.flush();
                try {
                    out.getFD().sync();
                } catch (IOException ignored) {
                    // Best-effort sync on virtual/emulated filesystems.
                }
            }
            if (!tempFile.renameTo(outFile)) {
                if (!outFile.delete() || !tempFile.renameTo(outFile)) {
                    throw new IOException("Could not commit screenshot file");
                }
            }
            published = true;
        } finally {
            if (!published) {
                if (tempFile != null) tempFile.delete();
                outFile.delete();
            }
        }
    }

    private static void deliverCaptured(Handler handler, Callback callback) {
        if (callback == null) return;
        if (handler != null) handler.post(callback::onCaptured);
        else callback.onCaptured();
    }

    private static void deliverSuccess(Handler handler, Callback callback, String filename) {
        if (callback == null) return;
        if (handler != null) handler.post(() -> callback.onSaved(filename));
        else callback.onSaved(filename);
    }

    private static void deliverFailure(Handler handler, Callback callback, String reason) {
        if (callback == null) return;
        if (handler != null) handler.post(() -> callback.onFailed(reason));
        else callback.onFailed(reason);
    }
}

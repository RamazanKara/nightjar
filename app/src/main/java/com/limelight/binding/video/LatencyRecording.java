/** A single stream's timing file. Only completed recordings have a shared name. */
package com.limelight.binding.video;

import android.content.Context;
import android.os.Build;

import com.limelight.LimeLog;

import java.io.BufferedWriter;
import java.io.File;
import java.io.FileOutputStream;
import java.io.IOException;
import java.io.OutputStreamWriter;
import java.nio.charset.StandardCharsets;
import java.util.concurrent.LinkedBlockingQueue;
import java.util.concurrent.ThreadPoolExecutor;
import java.util.concurrent.TimeUnit;
import java.util.concurrent.atomic.AtomicInteger;

public final class LatencyRecording {
    static final long MAX_BYTES = 32 * 1024 * 1024;
    private static final ThreadPoolExecutor WRITER = new ThreadPoolExecutor(0, 1, 15, TimeUnit.SECONDS,
            new LinkedBlockingQueue<>(), task -> new Thread(task, "Latency CSV"));
    private static final AtomicInteger pending = new AtomicInteger();

    private final Context context;
    BufferedWriter writer;
    long bytes;

    LatencyRecording(Context context) {
        this.context = context.getApplicationContext();
    }

    /** Run immediately if no stream is finishing. Otherwise queue behind earlier publications.
     * The caller dispatches any UI work to the main thread. */
    public static void afterPublication(Runnable ready) {
        if (pending.get() == 0) ready.run();
        else WRITER.execute(ready);
    }

    void finish(FrameLatencyStats.CsvBatch batch) {
        pending.incrementAndGet();
        WRITER.execute(() -> {
            try {
                if (batch != null) {
                    if (writer == null) open(true);
                    flush(true, batch);
                }
                publish();
            } catch (IOException e) {
                LimeLog.warning("Unable to open latency CSV: " + e);
                close();
            } finally {
                pending.decrementAndGet();
            }
        });
    }

    // Split streams share filesDir across processes. Only the last completed recording has a shared name.
    private final String recording = MediaCodecDecoderRenderer.LATENCY_CSV_NAME + "." + java.util.UUID.randomUUID();

    File recordingFile(String suffix) {
        // Process death can skip publication. Keep abandoned rotations reclaimable.
        return new File(context.getCacheDir(), recording + suffix);
    }

    void publish() {
        File tmp = recordingFile(".tmp");
        File prev = recordingFile(".prev");
        if (close()) {
            File source = bytes <= FrameLatencyStats.CSV_HEADER.length() && prev.isFile() ? prev : tmp;
            File target = new File(context.getFilesDir(), MediaCodecDecoderRenderer.LATENCY_CSV_NAME);
            // File.renameTo need not replace an existing file on every platform.
            try {
                if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.O) {
                    java.nio.file.Files.move(source.toPath(), target.toPath(),
                            java.nio.file.StandardCopyOption.ATOMIC_MOVE,
                            java.nio.file.StandardCopyOption.REPLACE_EXISTING);
                } else if (!source.renameTo(target)) {
                    throw new IOException("Unable to replace the previous recording");
                }
            } catch (IOException e) {
                LimeLog.warning("Unable to save completed latency CSV: " + e);
            }
        }
        tmp.delete();
        prev.delete();
    }

    void open(boolean resetPrev) throws IOException {
        if (resetPrev) {
            recordingFile(".prev").delete();
        }
        writer = new BufferedWriter(new OutputStreamWriter(new FileOutputStream(
                recordingFile(".tmp")), StandardCharsets.UTF_8));
        writer.write(FrameLatencyStats.CSV_HEADER);
        bytes = FrameLatencyStats.CSV_HEADER.length();
    }

    void flush(boolean hasRows, FrameLatencyStats.CsvBatch batch) {
        if (writer != null) {
            try {
                if (hasRows && bytes >= MAX_BYTES) {
                    close();
                    File tmp = recordingFile(".tmp");
                    File prev = recordingFile(".prev");
                    if (prev.exists()) prev.delete();
                    if (!tmp.renameTo(prev)) {
                        LimeLog.warning("Unable to rotate previous latency CSV");
                    }
                    open(false);
                }
                bytes += batch.write(writer);
                writer.flush();
            } catch (IOException e) {
                LimeLog.warning("Unable to write latency CSV: " + e);
                close();
            }
        }
    }

    boolean close() {
        if (writer != null) {
            try {
                writer.close();
            } catch (IOException e) {
                LimeLog.warning("Unable to close latency CSV: " + e);
                return false;
            } finally {
                writer = null;
            }
            return true;
        }
        return false;
    }
}

/** One local support-log line a minute per active Work decoder, without content or identifiers. */
package com.limelight.workstation;

import androidx.annotation.Nullable;

import java.util.Locale;
import java.util.concurrent.atomic.AtomicLong;

final class WorkVideoRates {
    private long started;
    long queued;
    long decoded;
    long submitted;
    boolean observeRendering;
    // The asynchronous MediaCodec callback is independent of the decoder drain.
    final AtomicLong rendered = new AtomicLong();

    WorkVideoRates(long nowMs) {
        started = nowMs;
    }

    @Nullable String sample(long nowMs) {
        long elapsed = nowMs - started;
        if (elapsed < 60000) return null;
        double scale = 1000.0 / elapsed;
        String shown = observeRendering
                ? String.format(Locale.ROOT, "%.1f", rendered.getAndSet(0) * scale) : "unknown";
        String message = String.format(Locale.ROOT,
                "Work video fps over %d ms · queued=%.1f decoded=%.1f surface=%.1f rendered=%s",
                elapsed, queued * scale, decoded * scale, submitted * scale, shown);
        started = nowMs;
        queued = decoded = submitted = 0;
        return message;
    }
}

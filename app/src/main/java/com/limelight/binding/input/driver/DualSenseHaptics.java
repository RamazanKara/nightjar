package com.limelight.binding.input.driver;

import com.limelight.LimeLog;

import java.util.function.Consumer;

/**
 * Asynchronous USB audio playback and microphone capture worker driving DualSense waveform
 * haptics, speaker, headphone audio, and mic streams.
 */
final class DualSenseHaptics implements AutoCloseable {
    private final DualSenseHapticsQueue queue = new DualSenseHapticsQueue();
    private final DualSenseUsbAudio audio;
    private final DualSenseHapticsQueue speaker = new DualSenseHapticsQueue();
    private final DualSenseHapticsQueue headphones = new DualSenseHapticsQueue();
    private final byte[] headphoneScratch = new byte[960];
    private int headphoneSequence;
    interface Microphone {
        boolean enabled();
        boolean start();
        void finish();
        void samples(byte[] pcm, int length);
        void ready(boolean ready);
        void closed();
    }
    private volatile Microphone microphone;
    private final Thread microphoneWorker;
    private final Consumer<Boolean> mode;
    private final Thread worker;
    private volatile boolean stopped;
    private volatile boolean playbackActive;
    private volatile int playbackGeneration;
    private volatile boolean testing;
    private volatile boolean testCancelRequested;
    private volatile Runnable testStateListener;
    private Thread testThread;

    DualSenseHaptics(DualSenseUsbAudio audio, Consumer<Boolean> mode) {
        this.audio = audio;
        this.mode = mode;
        microphoneWorker = new Thread(this::capture, "DualSense microphone");
        microphoneWorker.start();
        worker = new Thread(this::play, "DualSense waveform output");
        worker.start();
    }

    boolean isReady() {
        return !stopped;
    }

    boolean hasMicrophone() {
        return !stopped && audio.hasMicrophone();
    }

    boolean isPlaybackActive() {
        return playbackActive;
    }

    boolean isTesting() {
        return testing;
    }

    void setOnTestStateChanged(Runnable listener) {
        this.testStateListener = listener;
    }

    private void updateTesting(boolean active) {
        if (testing == active) {
            return;
        }
        testing = active;
        Runnable listener = testStateListener;
        if (listener != null) {
            listener.run();
        }
    }

    synchronized void testChannels() {
        if (stopped) {
            return;
        }
        cancelTest();
        testCancelRequested = false;
        updateTesting(true);
        Thread t = new Thread(this::runChannelTest, "DualSense waveform test");
        t.setDaemon(true);
        testThread = t;
        t.start();
    }

    synchronized void cancelTest() {
        testCancelRequested = true;
        Thread t = testThread;
        testThread = null;
        if (t != null && t != Thread.currentThread()) {
            t.interrupt();
            try {
                t.join(150);
            } catch (InterruptedException e) {
                Thread.currentThread().interrupt();
            }
        }
        updateTesting(false);
    }

    private void runChannelTest() {
        final int framesPerChunk = 240; // 5 ms at 48 kHz
        final byte[] buf = new byte[framesPerChunk * 4];
        int sampleIndex = 0;
        try {
            sampleIndex = streamTestSegment(buf, framesPerChunk, 70, true, false, sampleIndex);
            sampleIndex = streamTestSegment(buf, framesPerChunk, 20, false, false, sampleIndex);
            streamTestSegment(buf, framesPerChunk, 70, false, true, sampleIndex);
        } catch (InterruptedException ignored) {
            Thread.currentThread().interrupt();
        } finally {
            updateTesting(false);
        }
    }

    private int streamTestSegment(
            byte[] buf, int framesPerChunk, int chunks, boolean leftOn, boolean rightOn, int sampleIndex)
            throws InterruptedException {
        for (int c = 0; c < chunks && !testCancelRequested && !stopped; c++) {
            for (int f = 0; f < framesPerChunk; f++) {
                double theta = (2.0 * Math.PI * 150.0 * sampleIndex++) / 48_000.0;
                short sample = (short) Math.round(Math.sin(theta) * 16_000.0);
                short l = leftOn ? sample : 0;
                short r = rightOn ? sample : 0;
                int off = f * 4;
                buf[off] = (byte) (l & 0xFF);
                buf[off + 1] = (byte) ((l >>> 8) & 0xFF);
                buf[off + 2] = (byte) (r & 0xFF);
                buf[off + 3] = (byte) ((r >>> 8) & 0xFF);
            }
            synchronized (queue) {
                if (testCancelRequested) break;
                queue.offerTest(buf, System.nanoTime());
            }
            Thread.sleep(5);
        }
        return sampleIndex;
    }

    void discardPlayback() {
        testCancelRequested = true;
        queue.clear();
        speaker.clear();
        headphones.clear();
        playbackGeneration++;
    }

    /** Clears queued waveform actuator samples without disturbing speaker or headphone audio. */
    void stopHaptics() {
        queue.clear();
    }

    void offer(int sequence, byte[] pcm) {
        if (!stopped) queue.offer(sequence, pcm, System.nanoTime());
    }

    void restartSpeaker() { speaker.clear(); }
    void microphone(Microphone microphone) { this.microphone = microphone; }
    void speaker(int sequence, byte[] samples) { if (!stopped) speaker.offer(sequence, samples, System.nanoTime()); }
    void speaker(int sequence, byte[] samples, int offset, int length) {
        if (!stopped) speaker.offer(sequence, samples, offset, length, System.nanoTime());
    }
    void setHeadphoneBufferMs(int bufferMs) {
        headphones.setFloorMs(bufferMs);
    }

    synchronized void headphones(short[] pcm, int length, float volume) {
        for (int offset = 0; offset < length;) {
            int count = Math.min(480, length - offset) & ~1;
            if (count == 0) break;
            for (int i = 0; i < count; i++) {
                int sample = Math.round(pcm[offset + i] * volume);
                headphoneScratch[i * 2] = (byte)sample; headphoneScratch[i * 2 + 1] = (byte)(sample >> 8);
            }
            headphones.offer(headphoneSequence++, headphoneScratch, 0, count * 2, System.nanoTime()); offset += count;
        }
    }
    private void capture() {
        byte[] samples = new byte[784];
        try {
            while (!stopped) {
                Microphone sink = microphone;
                boolean failed = false;
                if (sink != null) sink.ready(false);
                if (sink != null && audio.hasMicrophone() && sink.enabled() && sink.start()) {
                    try (DualSenseUsbMicrophone mic = audio.openMicrophone()) {
                        if (mic != null) {
                            sink.ready(true);
                            while (!stopped && sink == microphone && sink.enabled()) {
                                int length = mic.read(samples);
                                if (length < 0) { failed = true; break; }
                                if (length > 0 && !stopped && sink.enabled()) sink.samples(samples, length);
                            }
                        } else failed = true;
                    } catch (RuntimeException error) { failed = true; }
                    finally { sink.ready(false); sink.finish(); }
                }
                try { Thread.sleep(failed ? 1000 : 100); }
                catch (InterruptedException e) { Thread.currentThread().interrupt(); break; }
            }
        } finally {
            Microphone sink = microphone;
            if (sink != null) sink.closed();
        }
    }
    private void play() {
        byte[] samples = new byte[DualSenseHapticsQueue.USB_BYTES];
        boolean active = false;
        byte[] sound = new byte[DualSenseHapticsQueue.USB_BYTES];
        byte[] game = new byte[DualSenseHapticsQueue.USB_BYTES];
        try {
            while (!stopped) {
                int generation = playbackGeneration;
                long now = System.nanoTime();
                boolean nextActive = queue.render(samples, now);
                if (active != nextActive) {
                    active = nextActive;
                    playbackActive = active;
                    mode.accept(active);
                }
                speaker.render(sound, now, 0, true);
                headphones.render(game, now, 0, true);
                for (int f = 0; f < DualSenseHapticsQueue.USB_FRAMES; f++) {
                    for (int c = 0; c < 4; c += 2) {
                        int at = f * 8 + c;
                        int a = (short)((sound[at] & 255) | (sound[at + 1] << 8));
                        int b = (short)((game[at] & 255) | (game[at + 1] << 8));
                        int sum = Math.max(-32768, Math.min(32767, a + b));
                        samples[at] = (byte)sum; samples[at + 1] = (byte)(sum >> 8);
                    }
                }
                // The kernel schedules 1 ms packets. Keep at most 8 ms submitted, with a
                // bounded wait for completion; never pace or send USB data on the network thread.
                if (generation != playbackGeneration) java.util.Arrays.fill(samples, (byte) 0);
                if (!audio.write(samples)) {
                    LimeLog.warning("DualSense waveform output failed; reconnect the controller to retry");
                    break;
                }
            }
        }
        finally {
            stopped = true;
            playbackActive = false;
            updateTesting(false);
            queue.clear(); speaker.clear(); headphones.clear();
            microphoneWorker.interrupt();
            // Return the motors to ordinary rumble before a slow USB release can
            // outlast the effect that follows the last waveform packet.
            try {
                mode.accept(false);
            } finally {
                boolean interrupted = false;
                while (microphoneWorker.isAlive()) {
                    try { microphoneWorker.join(); }
                    catch (InterruptedException e) { interrupted = true; }
                }
                if (interrupted) Thread.currentThread().interrupt();
                audio.close();
            }
        }
    }

    // Controller teardown runs on the main thread. A worker stuck in USB audio cleanup (its microphone
    // join, interface restore or mode switch) must not hold it; the worker finishes that on its own.
    static final long CLOSE_WAIT_MS = 500;

    @Override
    public void close() {
        cancelTest();
        stopped = true;
        long deadline = System.nanoTime() + java.util.concurrent.TimeUnit.MILLISECONDS.toNanos(CLOSE_WAIT_MS);
        boolean interrupted = false;
        while (worker.isAlive()) {
            long remainingMs = java.util.concurrent.TimeUnit.NANOSECONDS.toMillis(deadline - System.nanoTime());
            if (remainingMs <= 0) {
                LimeLog.warning("DualSense waveform output is still closing; continuing without waiting");
                break;
            }
            try { worker.join(remainingMs); }
            catch (InterruptedException e) { interrupted = true; }
        }
        if (interrupted) Thread.currentThread().interrupt();
    }
}

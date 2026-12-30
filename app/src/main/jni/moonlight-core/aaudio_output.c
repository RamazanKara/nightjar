#include <aaudio/AAudio.h>
#include <jni.h>
#include <dlfcn.h>
#include <pthread.h>
#include <stdatomic.h>
#include <stdbool.h>
#include <stdint.h>
#include <stdlib.h>
#include <string.h>
#include <time.h>

#include "aaudio_queue.h"

// The longest stall Opus conceals; after it, silence. Also the most late frames ever skipped.
#define MAX_CONCEAL_MS 200
// One concealment call at most: 120 ms at 48 kHz, the longest an Opus decode may be.
#define CONCEAL_MAX_FRAMES 5760
#define FADE_MAX_FRAMES 480
// Short linear ramp to/from silence when conceal() returns 0 frames during an underrun.
#define CONCEAL_SILENCE_FADE_FRAMES 32
// Client-side local gain (0.0f..=1.0f) stored as Q15 attenuation (0 = unity, 32768 = muted)
// so zero-initialized structs default to unity gain and RT callbacks stay integer-only.
#define LOCAL_GAIN_UNITY_Q15 32768u
// The most channels a stream has: 7.1.4.
#define AUDIO_MAX_CHANNELS 12
// Stereo frames nativeWriteAudio copies out of the Java array at a time (4 KiB of stack): a
// 10 ms packet at 48 kHz in one piece.
#define AUDIO_WRITE_CHUNK_FRAMES 1024
#define AUDIO_WRITE_CHUNK_SAMPLES (AUDIO_WRITE_CHUNK_FRAMES * 2)
// How long nativeWriteAudio waits for the callback to make room before calling the output stalled.
#define AUDIO_WRITE_STALL_MS 100
#define AUDIO_WRITE_STALL_WAITS AUDIO_WRITE_STALL_MS
// nativeWriteAudio's answers (AndroidAudioRenderer.NATIVE_WRITE_*): the packet is in the ring;
// the callback took nothing for AUDIO_WRITE_STALL_WAITS while the stream still runs, and the
// rest of the packet is dropped; the stream stopped or disconnected, and must be reopened.
#define AUDIO_WRITE_DONE 0
#define AUDIO_WRITE_STALLED 1
#define AUDIO_WRITE_STOPPED 2

// nativeAudioDirectSubmit's and nativeAudioArraySubmit's packed status values (bits 0-7 of their
// jlong results). DONE, STALLED and STOPPED match AUDIO_WRITE_* above; the rest are the Java
// renderer's per-packet policy decisions now made in the same JNI crossing as the write.
#define AUDIO_DIRECT_DONE 0
#define AUDIO_DIRECT_STALLED 1
#define AUDIO_DIRECT_STOPPED 2
#define AUDIO_DIRECT_LATE_SKIPPED 3
#define AUDIO_DIRECT_LATE_DROPPED 4
#define AUDIO_DIRECT_DRIFT_TRIMMED 5
#define AUDIO_DIRECT_FALLBACK 6
// Packed jlong: bits 0-7 status, bits 8-39 queued frames (pre-write ring snapshot), bits 40-63
// echo output ms (framesToMs(queuedFrames) when requested, else 0).
#define AUDIO_DIRECT_STATUS_MASK 0xFFu
#define AUDIO_DIRECT_QUEUED_SHIFT 8
#define AUDIO_DIRECT_ECHO_MS_SHIFT 40
#define AUDIO_DIRECT_ECHO_MS_MAX 0xFFFFFFu

#define AUDIO_FUNCTIONS(X) \
    X(AAudio_createStreamBuilder) \
    X(AAudioStreamBuilder_delete) \
    X(AAudioStreamBuilder_setDirection) \
    X(AAudioStreamBuilder_setSharingMode) \
    X(AAudioStreamBuilder_setPerformanceMode) \
    X(AAudioStreamBuilder_setFormat) \
    X(AAudioStreamBuilder_setChannelCount) \
    X(AAudioStreamBuilder_setSampleRate) \
    X(AAudioStreamBuilder_setDataCallback) \
    X(AAudioStreamBuilder_setErrorCallback) \
    X(AAudioStreamBuilder_openStream) \
    X(AAudioStream_getSampleRate) \
    X(AAudioStream_getChannelCount) \
    X(AAudioStream_getFormat) \
    X(AAudioStream_getPerformanceMode) \
    X(AAudioStream_getFramesPerBurst) \
    X(AAudioStream_getBufferCapacityInFrames) \
    X(AAudioStream_getBufferSizeInFrames) \
    X(AAudioStream_setBufferSizeInFrames) \
    X(AAudioStream_getXRunCount) \
    X(AAudioStream_getDeviceId) \
    X(AAudioStream_getState) \
    X(AAudioStream_requestStart) \
    X(AAudioStream_requestStop) \
    X(AAudioStream_close)

typedef struct {
    void* library;
    AAudioStream* stream;
    aaudio_result_t (*AAudio_createStreamBuilder)(AAudioStreamBuilder**);
    aaudio_result_t (*AAudioStreamBuilder_delete)(AAudioStreamBuilder*);
    void (*AAudioStreamBuilder_setDirection)(AAudioStreamBuilder*, aaudio_direction_t);
    void (*AAudioStreamBuilder_setSharingMode)(AAudioStreamBuilder*, aaudio_sharing_mode_t);
    void (*AAudioStreamBuilder_setPerformanceMode)(AAudioStreamBuilder*, aaudio_performance_mode_t);
    void (*AAudioStreamBuilder_setFormat)(AAudioStreamBuilder*, aaudio_format_t);
    void (*AAudioStreamBuilder_setChannelCount)(AAudioStreamBuilder*, int32_t);
    void (*AAudioStreamBuilder_setSampleRate)(AAudioStreamBuilder*, int32_t);
    void (*AAudioStreamBuilder_setDataCallback)(AAudioStreamBuilder*, AAudioStream_dataCallback, void*);
    void (*AAudioStreamBuilder_setErrorCallback)(AAudioStreamBuilder*, AAudioStream_errorCallback, void*);
    aaudio_result_t (*AAudioStreamBuilder_openStream)(AAudioStreamBuilder*, AAudioStream**);
    int32_t (*AAudioStream_getSampleRate)(AAudioStream*);
    int32_t (*AAudioStream_getChannelCount)(AAudioStream*);
    aaudio_format_t (*AAudioStream_getFormat)(AAudioStream*);
    aaudio_performance_mode_t (*AAudioStream_getPerformanceMode)(AAudioStream*);
    int32_t (*AAudioStream_getFramesPerBurst)(AAudioStream*);
    int32_t (*AAudioStream_getBufferCapacityInFrames)(AAudioStream*);
    int32_t (*AAudioStream_getBufferSizeInFrames)(AAudioStream*);
    aaudio_result_t (*AAudioStream_setBufferSizeInFrames)(AAudioStream*, int32_t);
    int32_t (*AAudioStream_getXRunCount)(AAudioStream*);
    int32_t (*AAudioStream_getDeviceId)(AAudioStream*);
    aaudio_stream_state_t (*AAudioStream_getState)(AAudioStream*);
    aaudio_result_t (*AAudioStream_requestStart)(AAudioStream*);
    aaudio_result_t (*AAudioStream_requestStop)(AAudioStream*);
    aaudio_result_t (*AAudioStream_close)(AAudioStream*);
    aaudio_result_t (*AAudioStream_waitForStateChange)(AAudioStream*, aaudio_stream_state_t, aaudio_stream_state_t*, int64_t);
    AudioQueue queue;
    atomic_bool stopped;
    uint32_t rate;
    // The stream's Opus concealer (callbacks.c or nightjar-core), or NULL: silence fills a stall then.
    int (*conceal)(int16_t* pcm, int frames);
    // Callback thread only: concealment not played yet, and how long the current stall has run.
    int16_t concealPcm[CONCEAL_MAX_FRAMES * 2];
    uint32_t concealStart, concealCount, concealRun;
    // Callback thread only: how long the ring has been empty in the current gap, until audio came back.
    uint32_t dryRun;
    // Callback thread only: last emitted frame per channel, for fading out cleanly when conceal() yields 0.
    int16_t lastFrame[AUDIO_MAX_CHANNELS];
    bool played, concealing, refilling;
    // Decode thread only: when the last packet came.
    uint64_t lastPacketNs;
    // Stalled frames the concealment covered, whose packets the decode thread skips when they come.
    atomic_uint lateFrames, concealedFrames, skippedFrames;
    // Decode thread only: the single DriftTrim state shared by both AAudio submission paths
    // (direct native PCM and Java short[] array), reset on open (a new AudioOutput), reopen, and
    // whenever the waiting audio drops to the trim line.
    int64_t driftAboveFrames;
    // Decode thread only: frames dropped by the shared late bound, for diagnostics.
    atomic_uint lateDroppedFrames;
    // The most the reserve may grow to (the renderer's policy limit), and the ended gaps: jitter, which
    // the reserve can still grow to cover within the usual limit, and stalls (longer), which are
    // concealed unless they repeat and AudioBufferPolicy lets the reserve grow for them.
    atomic_uint limitFrames, jitterGaps, stallGaps;
    // Reserve that would have covered the last recoverable gap. Refilling time is excluded.
    atomic_uint jitterTargetFrames;
    // AudioBufferPolicy's fixed bounds for a useful long pause, independent of the current limit.
    atomic_uint normalLimitFrames, longLimitFrames;
    atomic_ullong longPauses;
    // Lowest queued fill (frames) after a read while primed and not concealing, taken and reset
    // by the periodic policy sample only. UINT32_MAX when no read happened in the window.
    atomic_uint minFillFrames;
    // Likewise the most queued before such a read: raising the reserve does not refill a ring that is
    // playing, so the target does not say what a pause could take. 0 when no read happened.
    atomic_uint maxFillFrames;
    // Client-side local gain stored as Q15 attenuation (0 = 1.0f unity, LOCAL_GAIN_UNITY_Q15 = 0.0f mute).
    atomic_uint localGainAttenuationQ15;
} AudioOutput;

typedef struct {
    bool loaded;
    void* library;
    aaudio_result_t (*AAudio_createStreamBuilder)(AAudioStreamBuilder**);
    aaudio_result_t (*AAudioStreamBuilder_delete)(AAudioStreamBuilder*);
    void (*AAudioStreamBuilder_setDirection)(AAudioStreamBuilder*, aaudio_direction_t);
    void (*AAudioStreamBuilder_setSharingMode)(AAudioStreamBuilder*, aaudio_sharing_mode_t);
    void (*AAudioStreamBuilder_setPerformanceMode)(AAudioStreamBuilder*, aaudio_performance_mode_t);
    void (*AAudioStreamBuilder_setFormat)(AAudioStreamBuilder*, aaudio_format_t);
    void (*AAudioStreamBuilder_setChannelCount)(AAudioStreamBuilder*, int32_t);
    void (*AAudioStreamBuilder_setSampleRate)(AAudioStreamBuilder*, int32_t);
    void (*AAudioStreamBuilder_setDataCallback)(AAudioStreamBuilder*, AAudioStream_dataCallback, void*);
    void (*AAudioStreamBuilder_setErrorCallback)(AAudioStreamBuilder*, AAudioStream_errorCallback, void*);
    aaudio_result_t (*AAudioStreamBuilder_openStream)(AAudioStreamBuilder*, AAudioStream**);
    int32_t (*AAudioStream_getSampleRate)(AAudioStream*);
    int32_t (*AAudioStream_getChannelCount)(AAudioStream*);
    aaudio_format_t (*AAudioStream_getFormat)(AAudioStream*);
    aaudio_performance_mode_t (*AAudioStream_getPerformanceMode)(AAudioStream*);
    int32_t (*AAudioStream_getFramesPerBurst)(AAudioStream*);
    int32_t (*AAudioStream_getBufferCapacityInFrames)(AAudioStream*);
    int32_t (*AAudioStream_getBufferSizeInFrames)(AAudioStream*);
    aaudio_result_t (*AAudioStream_setBufferSizeInFrames)(AAudioStream*, int32_t);
    int32_t (*AAudioStream_getXRunCount)(AAudioStream*);
    int32_t (*AAudioStream_getDeviceId)(AAudioStream*);
    aaudio_stream_state_t (*AAudioStream_getState)(AAudioStream*);
    aaudio_result_t (*AAudioStream_requestStart)(AAudioStream*);
    aaudio_result_t (*AAudioStream_requestStop)(AAudioStream*);
    aaudio_result_t (*AAudioStream_close)(AAudioStream*);
    aaudio_result_t (*AAudioStream_waitForStateChange)(AAudioStream*, aaudio_stream_state_t, aaudio_stream_state_t*, int64_t);
    void (*setChannelMask)(AAudioStreamBuilder*, int32_t);
    void (*setDeviceId)(AAudioStreamBuilder*, int32_t);
    int32_t (*getDeviceId)(AAudioStream*);
    void (*setUsage)(AAudioStreamBuilder*, aaudio_usage_t);
    void (*setIsContentSpatialized)(AAudioStreamBuilder*, bool);
    void (*setSpatializationBehavior)(AAudioStreamBuilder*, int32_t);
} AAudioLibrary;

static AAudioLibrary aaudioLibrary;
static pthread_once_t aaudioLibraryOnce = PTHREAD_ONCE_INIT;

static void loadAAudioLibrary(void) {
    // Loading at runtime keeps API 25 installations (AAudio is API 26) independent of libaaudio,
    // and keeping libaaudio.so loaded for the process lifetime prevents vendor teardown races.
    void* library = dlopen("libaaudio.so", RTLD_NOW | RTLD_LOCAL);
    if (!library) return;
    aaudioLibrary.library = library;
#define AUDIO_LOAD(name) aaudioLibrary.name = dlsym(library, #name); if (!aaudioLibrary.name) return;
    AUDIO_FUNCTIONS(AUDIO_LOAD)
#undef AUDIO_LOAD
    aaudioLibrary.AAudioStream_waitForStateChange = dlsym(library, "AAudioStream_waitForStateChange");
    aaudioLibrary.setChannelMask = dlsym(library, "AAudioStreamBuilder_setChannelMask");
    aaudioLibrary.setDeviceId = dlsym(library, "AAudioStreamBuilder_setDeviceId");
    aaudioLibrary.getDeviceId = dlsym(library, "AAudioStream_getDeviceId");
    aaudioLibrary.setUsage = dlsym(library, "AAudioStreamBuilder_setUsage");
    aaudioLibrary.setIsContentSpatialized = dlsym(library, "AAudioStreamBuilder_setIsContentSpatialized");
    aaudioLibrary.setSpatializationBehavior = dlsym(library, "AAudioStreamBuilder_setSpatializationBehavior");
    aaudioLibrary.loaded = true;
}

// Bit-exact signed division by fade (2 <= fade <= FADE_MAX_FRAMES) for |num| <= 32768 * fade
// using a precomputed 40-bit reciprocal, eliminating per-sample sdiv inside RT callback fade loops.
static inline int16_t audioDivFade(int32_t num, uint64_t recip) {
    int32_t absNum = num < 0 ? -num : num;
    int32_t q = (int32_t)(((uint64_t)(uint32_t)absNum * recip) >> 40);
    return (int16_t)(num < 0 ? -q : q);
}

static inline uint32_t audioLocalGainQ15(const AudioOutput* output) {
    uint32_t atten = atomic_load_explicit(&output->localGainAttenuationQ15, memory_order_acquire);
    return atten >= LOCAL_GAIN_UNITY_Q15 ? 0u : (LOCAL_GAIN_UNITY_Q15 - atten);
}

static inline int16_t audioScaleSampleQ15(int16_t sample, uint32_t gainQ15) {
    int32_t prod = (int32_t)sample * (int32_t)gainQ15;
    uint32_t absProd = (uint32_t)(prod < 0 ? -prod : prod);
    int32_t mag = (int32_t)((absProd + (LOCAL_GAIN_UNITY_Q15 >> 1)) >> 15);
    int32_t scaled = prod < 0 ? -mag : mag;
    if (scaled > INT16_MAX) return INT16_MAX;
    if (scaled < INT16_MIN) return INT16_MIN;
    return (int16_t)scaled;
}

// Up to frames frames of Opus concealment into pcm, a multiple of 2.5 ms at a time; returns the frames
// filled. The decoder is called only while the ring is empty: once stalled audio is coming back in, a
// concealment between its packets would bend their decoding. Output is scaled by gainQ15 so local
// mute/attenuation never leaks pre-mute Opus PLC audio during stalls.
static uint32_t audioConceal(AudioOutput* output, int16_t* pcm, uint32_t frames, uint32_t gainQ15) {
    if (gainQ15 == 0u) {
        output->concealStart = 0;
        output->concealCount = 0;
        if (frames > 0 && output->queue.channels > 0) {
            memset(pcm, 0, (size_t)frames * (size_t)output->queue.channels * sizeof(int16_t));
        }
        return 0;
    }
    if (output->queue.channels != 2) return 0;
    uint32_t done = 0, unit = output->rate / 400;
    while (done < frames) {
        if (!output->concealCount) {
            uint32_t queued = atomic_load_explicit(&output->queue.writtenFrames, memory_order_relaxed)
                    - atomic_load_explicit(&output->queue.readFrames, memory_order_relaxed);
            if (!output->conceal || !unit || queued) break;
            uint32_t want = (frames - done + unit - 1) / unit * unit;
            if (want > CONCEAL_MAX_FRAMES) want = CONCEAL_MAX_FRAMES / unit * unit;
            int got = output->conceal(output->concealPcm, (int)want);
            if (got <= 0) break;
            output->concealStart = 0;
            output->concealCount = (uint32_t)got < want ? (uint32_t)got : want;
        }
        uint32_t count = output->concealCount < frames - done ? output->concealCount : frames - done;
        const int16_t* src = output->concealPcm + (size_t)output->concealStart * 2;
        int16_t* dst = pcm + (size_t)done * 2;
        if (gainQ15 >= LOCAL_GAIN_UNITY_Q15) {
            memcpy(dst, src, (size_t)count * 2 * sizeof(int16_t));
        } else {
            size_t samples = (size_t)count * 2;
            for (size_t i = 0; i < samples; i++) {
                dst[i] = audioScaleSampleQ15(src[i], gainQ15);
            }
        }
        output->concealStart += count;
        output->concealCount -= count;
        done += count;
    }
    return done;
}

// Three qualifying pauses activate the longer reserve (AudioBufferPolicy.LONG_GAPS). Preserve
// the first two in order, as either could activate it when earlier windows already saw pauses.
// From the third onward only the largest target matters: they all have the same sample time
// and can only raise the reserve. Publish all three together, with zero meaning no event.
#define PAUSE_BITS 21
#define PAUSE_MASK ((1ull << PAUSE_BITS) - 1)
_Static_assert(ATOMIC_LLONG_LOCK_FREE == 2, "AAudio feedback must be lock-free");

static void audioRecordPause(AudioOutput* output, uint64_t frames) {
    if (frames <= atomic_load_explicit(&output->normalLimitFrames, memory_order_relaxed) ||
            frames > atomic_load_explicit(&output->longLimitFrames, memory_order_relaxed) ||
            frames > PAUSE_MASK) return;
    unsigned long long old = atomic_load_explicit(&output->longPauses, memory_order_relaxed);
    unsigned long long next;
    if (!old) next = frames;
    else if (!(old >> PAUSE_BITS)) next = old | (frames << PAUSE_BITS);
    else if (frames > (old >> (2 * PAUSE_BITS))) {
        next = (old & ((1ull << (2 * PAUSE_BITS)) - 1)) | (frames << (2 * PAUSE_BITS));
    } else return;
    // The callback is the sole producer. The only possible competing write took the previous
    // sample and cleared it, so this pause starts the next window without retrying.
    if (!atomic_compare_exchange_strong_explicit(&output->longPauses, &old, next,
            memory_order_relaxed, memory_order_relaxed)) {
        atomic_store_explicit(&output->longPauses, frames, memory_order_relaxed);
    }
}

// Plays the ring. Where it runs dry after audio has played, Opus conceals the gap for up to
// MAX_CONCEAL_MS (silence after that), and the gap becomes late frames: the stalled packets that
// cover them are skipped when they come, so latency returns to the reserve instead of growing.
// When the ring plays again, its audio fades in from the concealment over 5 ms.
static void audioFill(AudioOutput* output, int16_t* pcm, uint32_t frames) {
    uint32_t channels = output->queue.channels;
    uint32_t gainQ15 = audioLocalGainQ15(output);
    uint32_t previousFill = output->queue.shortFillFrames;
    uint32_t played = audioQueueRead(&output->queue, pcm, frames);
    if (output->queue.primed && !output->concealing) {
        uint32_t fill = atomic_load_explicit(&output->queue.writtenFrames, memory_order_acquire)
                - atomic_load_explicit(&output->queue.readFrames, memory_order_relaxed);
        uint32_t lowest = atomic_load_explicit(&output->minFillFrames, memory_order_relaxed);
        while (fill < lowest && !atomic_compare_exchange_weak_explicit(&output->minFillFrames, &lowest, fill,
                memory_order_relaxed, memory_order_relaxed)) {
        }
        uint32_t highest = atomic_load_explicit(&output->maxFillFrames, memory_order_relaxed);
        while (fill + played > highest && !atomic_compare_exchange_weak_explicit(&output->maxFillFrames, &highest,
                fill + played, memory_order_relaxed, memory_order_relaxed)) {
        }
    }
    if (gainQ15 == 0u) {
        // Silence consumed pre-mute ring samples immediately while preserving queue, gap,
        // and late-frame accounting; also clear any retained concealment tail and lastFrame.
        if (played > 0 && channels > 0) {
            memset(pcm, 0, (size_t)played * (size_t)channels * sizeof(int16_t));
        }
        memset(output->lastFrame, 0, sizeof(output->lastFrame));
        output->concealStart = 0;
        output->concealCount = 0;
    }
    uint32_t limit = output->rate / 1000 * MAX_CONCEAL_MS;
    if (played) {
        if (output->concealing) {
            if (gainQ15 > 0u) {
                uint32_t fade = output->rate / 200;
                if (fade > FADE_MAX_FRAMES) fade = FADE_MAX_FRAMES;
                if (fade > played) fade = played;
                // Only what is left of the last concealment (stereo only, non-zero local gain):
                // the decoder is busy with the stalled packets.
                uint32_t left = channels == 2
                        ? (output->concealCount < fade ? output->concealCount : fade) : 0;
                if (fade == 1) {
                    if (left > 0) {
                        const int16_t* tail = output->concealPcm + (size_t)output->concealStart * 2;
                        if (gainQ15 >= LOCAL_GAIN_UNITY_Q15) {
                            pcm[0] = tail[0];
                            pcm[1] = tail[1];
                        } else {
                            pcm[0] = audioScaleSampleQ15(tail[0], gainQ15);
                            pcm[1] = audioScaleSampleQ15(tail[1], gainQ15);
                        }
                    } else {
                        memset(pcm, 0, (size_t)channels * sizeof(int16_t));
                    }
                } else if (fade > 1) {
                    uint64_t recip = ((1ull << 40) + fade - 1) / fade;
                    if (left > 0) {
                        const int16_t* tail = output->concealPcm + (size_t)output->concealStart * 2;
                        if (gainQ15 >= LOCAL_GAIN_UNITY_Q15) {
                            for (uint32_t f = 0; f < left; f++) {
                                int32_t step = (int32_t)f;
                                int32_t inv = (int32_t)(fade - f);
                                size_t idx = (size_t)f * 2;
                                pcm[idx] = audioDivFade(pcm[idx] * step + tail[idx] * inv, recip);
                                pcm[idx + 1] = audioDivFade(pcm[idx + 1] * step + tail[idx + 1] * inv, recip);
                            }
                        } else {
                            for (uint32_t f = 0; f < left; f++) {
                                int32_t step = (int32_t)f;
                                int32_t inv = (int32_t)(fade - f);
                                size_t idx = (size_t)f * 2;
                                int16_t t0 = audioScaleSampleQ15(tail[idx], gainQ15);
                                int16_t t1 = audioScaleSampleQ15(tail[idx + 1], gainQ15);
                                pcm[idx] = audioDivFade(pcm[idx] * step + t0 * inv, recip);
                                pcm[idx + 1] = audioDivFade(pcm[idx + 1] * step + t1 * inv, recip);
                            }
                        }
                        for (uint32_t f = left; f < fade; f++) {
                            int32_t step = (int32_t)f;
                            size_t idx = (size_t)f * 2;
                            pcm[idx] = audioDivFade(pcm[idx] * step, recip);
                            pcm[idx + 1] = audioDivFade(pcm[idx + 1] * step, recip);
                        }
                    } else {
                        for (uint32_t f = 0; f < fade; f++) {
                            int32_t step = (int32_t)f;
                            int16_t* framePcm = pcm + (size_t)f * channels;
                            for (uint32_t ch = 0; ch < channels; ch++) {
                                framePcm[ch] = audioDivFade(framePcm[ch] * step, recip);
                            }
                        }
                    }
                }
            }
            output->concealing = false;
            output->concealRun = output->concealStart = output->concealCount = 0;
            uint32_t most = atomic_load_explicit(&output->limitFrames, memory_order_relaxed);
            // Mirrors AudioBufferPolicy.MAX_RESERVE_MS (and Rust COVER_US): a gap beyond the
            // usual reserve is a long pause even while the reserve is allowed to grow for them.
            uint32_t usual = output->rate / 1000u * 40u;
            if (most > usual) most = usual;
            uint32_t target = atomic_load_explicit(&output->queue.targetFrames, memory_order_relaxed);
            // A second gap may have drained a partial reserve. Do not count unfilled frames
            // a second time as part of the deficit or misclassify the gap as a long stall.
            if (previousFill && previousFill < target) target = previousFill;
            if (most > target && output->dryRun <= most - target) {
                atomic_store_explicit(&output->jitterTargetFrames, target + output->dryRun, memory_order_relaxed);
                atomic_fetch_add_explicit(&output->jitterGaps, 1, memory_order_release);
            } else {
                audioRecordPause(output, (uint64_t)target + output->dryRun);
                atomic_fetch_add_explicit(&output->stallGaps, 1, memory_order_relaxed);
            }
        }
        uint32_t late = atomic_load_explicit(&output->lateFrames, memory_order_relaxed);
        if (late > 0) {
            uint32_t nextLate;
            do {
                nextLate = late > played ? late - played : 0;
            } while (!atomic_compare_exchange_weak_explicit(
                    &output->lateFrames, &late, nextLate, memory_order_relaxed, memory_order_relaxed));
        }
        if (!output->played) {
            // Once packets return, the decoder cannot also conceal the wait for more. Resume with
            // the startup reserve if it is ready, keeping any extra audio up to the adaptive target.
            output->queue.restartLimitFrames = atomic_load_explicit(&output->queue.targetFrames, memory_order_relaxed);
            output->played = true;
        }
    }
    if (played == frames || !output->played) {
        if (played > 0 && channels <= AUDIO_MAX_CHANNELS) {
            memcpy(output->lastFrame, pcm + (size_t)(played - 1) * channels, channels * sizeof(int16_t));
        }
        return;
    }
    uint32_t missing = frames - played;
    if (!output->concealing) {
        output->dryRun = 0;
        output->refilling = false;
    }
    output->concealing = true;
    // Dry until audio is back in the ring; the wait for the reserve to fill again after that is not the gap.
    // The frames the callbacks lacked meanwhile are what a larger reserve would have had to hold: each
    // callback takes its whole burst at once, so audio coming within a callback period still misses it.
    if (!output->refilling) {
        if (atomic_load_explicit(&output->queue.writtenFrames, memory_order_relaxed) !=
                atomic_load_explicit(&output->queue.readFrames, memory_order_relaxed)) output->refilling = true;
        else output->dryRun += missing;
    }
    uint32_t concealed = 0;
    if (output->concealRun < limit) {
        uint32_t room = limit - output->concealRun;
        concealed = audioConceal(output, pcm + (size_t)played * channels, missing < room ? missing : room, gainQ15);
        atomic_fetch_add_explicit(&output->concealedFrames, concealed, memory_order_relaxed);
    }
    if (gainQ15 > 0u && concealed == 0 && channels <= AUDIO_MAX_CHANNELS) {
        if (played > 0) {
            uint32_t ramp = played < CONCEAL_SILENCE_FADE_FRAMES ? played : CONCEAL_SILENCE_FADE_FRAMES;
            uint32_t start = played - ramp;
            if (ramp == 1) {
                memset(pcm + (size_t)start * channels, 0, channels * sizeof(int16_t));
            } else {
                int32_t denom = (int32_t)(ramp - 1);
                for (uint32_t f = 0; f < ramp; f++) {
                    int32_t gain = (int32_t)(ramp - 1 - f);
                    for (uint32_t ch = 0; ch < channels; ch++) {
                        size_t idx = (size_t)(start + f) * channels + ch;
                        pcm[idx] = (int16_t)((pcm[idx] * gain) / denom);
                    }
                }
            }
            memset(output->lastFrame, 0, sizeof(output->lastFrame));
            output->concealCount = 0;
        } else {
            bool hasSignal = false;
            for (uint32_t ch = 0; ch < channels; ch++) {
                if (output->lastFrame[ch] != 0) {
                    hasSignal = true;
                    break;
                }
            }
            if (hasSignal) {
                uint32_t ramp = missing < CONCEAL_SILENCE_FADE_FRAMES ? missing : CONCEAL_SILENCE_FADE_FRAMES;
                if (ramp == 1) {
                    memset(pcm, 0, channels * sizeof(int16_t));
                } else {
                    int32_t denom = (int32_t)(ramp - 1);
                    for (uint32_t f = 0; f < ramp; f++) {
                        int32_t gain = (int32_t)(ramp - 1 - f);
                        for (uint32_t ch = 0; ch < channels; ch++) {
                            pcm[(size_t)f * channels + ch] = (int16_t)((output->lastFrame[ch] * gain) / denom);
                        }
                    }
                }
                memset(output->lastFrame, 0, sizeof(output->lastFrame));
                output->concealCount = 0;
            }
        }
    } else if (concealed > 0 && channels <= AUDIO_MAX_CHANNELS) {
        uint32_t lastIdx = played + concealed - 1;
        memcpy(output->lastFrame, pcm + (size_t)lastIdx * channels, channels * sizeof(int16_t));
    }
    output->concealRun += missing;
    uint32_t late = atomic_load_explicit(&output->lateFrames, memory_order_relaxed), next;
    do {
        next = late + missing < limit ? late + missing : limit;
    } while (!atomic_compare_exchange_weak_explicit(
            &output->lateFrames, &late, next, memory_order_relaxed, memory_order_relaxed));
}

// Whether the decode thread skips this packet: the concealment already played its time, and it is
// part of a stall's burst: it came right behind the one before (under half its duration), or newer
// packets already wait behind it (pendingFrames, the network queue). Audio that comes at its own
// pace, as after the host paused, is never skipped. Of a stall's packets only the oldest go: a packet
// is skipped only while the ring and the packets behind it still fill the reserve without it, so the
// newest refill the ring and latency returns to the reserve. Counting only the ring, the whole network
// queue was kept on top of the reserve, and the late bound dropped it a packet at a time.
static bool audioSkipLateWithQueued(AudioOutput* output, uint64_t nowNs, uint32_t frames,
        uint32_t pendingFrames, uint32_t queued) {
    uint64_t gap = nowNs - output->lastPacketNs;
    output->lastPacketNs = nowNs;
    if (!frames || !output->rate) return false;
    if (gap >= (uint64_t)frames * 500000000u / output->rate && pendingFrames < frames) return false;
    uint64_t behind = (uint64_t)queued + pendingFrames;
    if (behind < atomic_load_explicit(&output->queue.targetFrames, memory_order_relaxed)) return false;
    uint32_t late = atomic_load_explicit(&output->lateFrames, memory_order_relaxed);
    while (late >= frames) {
        if (atomic_compare_exchange_weak_explicit(
                &output->lateFrames, &late, late - frames, memory_order_relaxed, memory_order_relaxed)) {
            atomic_fetch_add_explicit(&output->skippedFrames, frames, memory_order_relaxed);
            return true;
        }
    }
    return false;
}

static bool audioSkipLate(AudioOutput* output, uint64_t nowNs, uint32_t frames, uint32_t pendingFrames) {
    uint32_t queued = atomic_load_explicit(&output->queue.writtenFrames, memory_order_relaxed)
            - atomic_load_explicit(&output->queue.readFrames, memory_order_acquire);
    return audioSkipLateWithQueued(output, nowNs, frames, pendingFrames, queued);
}

// The renderer's pendingFrames conversion: (int)((long)max(0, pendingMs) * sampleRate / 1000).
static int32_t audioPendingFrames(int32_t pendingMs, uint32_t rate) {
    if (pendingMs <= 0 || !rate) return 0;
    return (int32_t)((int64_t)pendingMs * (int64_t)rate / 1000);
}

// AudioBufferPolicy.dropLate, with lateBoundMs passed from the Java policy constant: the network
// queue plus the output's queued audio may wait that many ms beyond the output's reserve.
static bool audioDropLate(AudioOutput* output, int32_t pendingMs, uint32_t queuedFrames,
        int32_t reserveFrames, int32_t lateBoundMs) {
    int32_t rate = (int32_t)output->rate;
    if (rate <= 0) return pendingMs >= lateBoundMs;
    int32_t queued = (int32_t)queuedFrames;
    int64_t queuedMs = (queued > 0 ? (int64_t)queued : 0) * 1000 / rate;
    int64_t reserveMs = (reserveFrames > 0 ? (int64_t)reserveFrames : 0) * 1000 / rate;
    return (int64_t)pendingMs + queuedMs >= reserveMs + (int64_t)lateBoundMs;
}

// AudioBufferPolicy.DriftTrim: after trimAfterMs of packets in a row whose total waiting audio is
// more than one packet above the reserve, drop a packet and start the count over; any packet within
// one packet of the reserve starts it over too. A packet of no frames or a stream with no rate never
// reads or resets the counter, matching the Java policy.
static bool audioDriftTrim(AudioOutput* output, int32_t pendingMs, uint32_t queuedFrames,
        int32_t reserveFrames, int32_t packetFrames, int32_t trimAfterMs) {
    if (packetFrames <= 0 || (int32_t)output->rate <= 0) return false;
    int32_t pendingFrames = audioPendingFrames(pendingMs, output->rate);
    int32_t queued = (int32_t)queuedFrames;
    int64_t excess = (int64_t)(pendingFrames > 0 ? pendingFrames : 0)
            + (queued > 0 ? (int64_t)queued : 0)
            - (reserveFrames > 0 ? (int64_t)reserveFrames : 0);
    if (excess <= (int64_t)packetFrames) {
        output->driftAboveFrames = 0;
        return false;
    }
    output->driftAboveFrames += packetFrames;
    int64_t threshold = (int64_t)(int32_t)output->rate * (int64_t)trimAfterMs / 1000;
    if (output->driftAboveFrames < threshold) return false;
    output->driftAboveFrames = 0;
    return true;
}

// AudioOutputSupport.framesToMs clamped as directPlayedReturnCode does (max(0, framesToMs(queued))),
// capped to the 24-bit echo field. The field occupies bits 40-63 of the packed jlong, so bit 63 can
// set and the signed result can be negative; Java unpacks it unsigned with >>> 40 and a 24-bit mask.
static uint32_t audioEchoOutputMs(uint32_t queuedFrames, uint32_t rate) {
    int32_t frames = (int32_t)queuedFrames;
    int32_t rateSigned = (int32_t)rate;
    if (frames <= 0 || rateSigned <= 0) return 0;
    uint64_t ms = (uint64_t)((int64_t)frames * 1000 / rateSigned);
    return ms > AUDIO_DIRECT_ECHO_MS_MAX ? AUDIO_DIRECT_ECHO_MS_MAX : (uint32_t)ms;
}

static jlong packAudioDirectResult(uint32_t status, uint32_t queuedFrames, uint32_t echoOutputMs) {
    uint64_t packed = ((uint64_t)status & AUDIO_DIRECT_STATUS_MASK)
            | ((uint64_t)queuedFrames << AUDIO_DIRECT_QUEUED_SHIFT)
            | ((uint64_t)(echoOutputMs > AUDIO_DIRECT_ECHO_MS_MAX ? AUDIO_DIRECT_ECHO_MS_MAX : echoOutputMs)
                    << AUDIO_DIRECT_ECHO_MS_SHIFT);
    return (jlong)packed;
}

static aaudio_data_callback_result_t audioData(AAudioStream* stream, void* data, void* buffer, int32_t frames) {
    (void)stream;
    AudioOutput* output = data;
    if (atomic_load_explicit(&output->stopped, memory_order_acquire)) return AAUDIO_CALLBACK_RESULT_STOP;
    audioFill(output, buffer, (uint32_t)frames);
    return AAUDIO_CALLBACK_RESULT_CONTINUE;
}

static void audioError(AAudioStream* stream, void* data, aaudio_result_t error) {
    (void)stream;
    (void)error;
    // Closing from the AAudio callback can deadlock. The decode thread performs fallback.
    AudioOutput* output = (AudioOutput*)data;
    atomic_store_explicit(&output->stopped, true, memory_order_seq_cst);
    audioQueueWake(&output->queue);
}

static void closeAudio(AudioOutput* output) {
    if (!output) return;
    atomic_store_explicit(&output->stopped, true, memory_order_seq_cst);
    audioQueueWake(&output->queue);
    if (output->stream) {
        output->AAudioStream_requestStop(output->stream);
        if (output->AAudioStream_waitForStateChange) {
            aaudio_stream_state_t state = output->AAudioStream_getState(output->stream);
            if (state != AAUDIO_STREAM_STATE_STOPPED &&
                    state != AAUDIO_STREAM_STATE_DISCONNECTED &&
                    state != AAUDIO_STREAM_STATE_CLOSED) {
                aaudio_stream_state_t next = state;
                output->AAudioStream_waitForStateChange(output->stream, state, &next, 10000000LL);
            }
        }
        output->AAudioStream_close(output->stream);
    }
    free(output->queue.samples);
    free(output);
}

JNIEXPORT jlong JNICALL
Java_com_limelight_binding_audio_AndroidAudioRenderer_nativeOpenAudio(JNIEnv* env, jclass clazz, jint rate,
        jint channels, jint channelMask, jlong concealer, jint preferredDeviceId, jboolean placed, jboolean media) {
    (void)env;
    (void)clazz;
    AudioOutput* output = calloc(1, sizeof(*output));
    if (!output) return 0;
    atomic_init(&output->stopped, false);
    atomic_init(&output->lateFrames, 0);
    atomic_init(&output->concealedFrames, 0);
    atomic_init(&output->skippedFrames, 0);
    output->driftAboveFrames = 0;
    atomic_init(&output->lateDroppedFrames, 0);
    atomic_init(&output->limitFrames, 0);
    atomic_init(&output->jitterGaps, 0);
    atomic_init(&output->jitterTargetFrames, 0);
    atomic_init(&output->stallGaps, 0);
    atomic_init(&output->normalLimitFrames, 0);
    atomic_init(&output->longLimitFrames, 0);
    atomic_init(&output->longPauses, 0);
    atomic_init(&output->minFillFrames, UINT32_MAX);
    atomic_init(&output->maxFillFrames, 0);
    atomic_init(&output->localGainAttenuationQ15, 0u);
    output->rate = (uint32_t)rate;
    // The concealer decodes stereo only; a surround stall plays silence.
    output->conceal = channels == 2 ? (int (*)(int16_t*, int))(intptr_t)concealer : NULL;
    if (channels < 2 || channels > AUDIO_MAX_CHANNELS || rate <= 0) goto failed;
    pthread_once(&aaudioLibraryOnce, loadAAudioLibrary);
    if (!aaudioLibrary.loaded) goto failed;
    output->library = aaudioLibrary.library;
#define AUDIO_COPY(name) output->name = aaudioLibrary.name;
    AUDIO_FUNCTIONS(AUDIO_COPY)
#undef AUDIO_COPY
    output->AAudioStream_waitForStateChange = aaudioLibrary.AAudioStream_waitForStateChange;
    // API 32: without it AAudio cannot place surround channels, and AudioTrack plays the stream.
    void (*setChannelMask)(AAudioStreamBuilder*, int32_t) = aaudioLibrary.setChannelMask;
    if (channels != 2 && (!setChannelMask || channelMask <= 0)) goto failed;
    void (*setDeviceId)(AAudioStreamBuilder*, int32_t) = aaudioLibrary.setDeviceId;
    int32_t (*getDeviceId)(AAudioStream*) = aaudioLibrary.getDeviceId;
    if (preferredDeviceId > 0 && !setDeviceId) goto failed;
    AAudioStreamBuilder* builder = NULL;
    if (output->AAudio_createStreamBuilder(&builder) != AAUDIO_OK) goto failed;
    output->AAudioStreamBuilder_setDirection(builder, AAUDIO_DIRECTION_OUTPUT);
    output->AAudioStreamBuilder_setPerformanceMode(builder, AAUDIO_PERFORMANCE_MODE_LOW_LATENCY);
    output->AAudioStreamBuilder_setFormat(builder, AAUDIO_FORMAT_PCM_I16);
    if (channels == 2) output->AAudioStreamBuilder_setChannelCount(builder, channels);
    else setChannelMask(builder, channelMask);
    output->AAudioStreamBuilder_setSampleRate(builder, rate);
    // Media on request: AudioOutputSupport.pcmAttributes says what for.
    if (aaudioLibrary.setUsage) aaudioLibrary.setUsage(builder, media ? AAUDIO_USAGE_MEDIA : AAUDIO_USAGE_GAME);
    // API 32: the PC placed this stereo for headphones, and Android must not do it again.
    if (placed && aaudioLibrary.setIsContentSpatialized) aaudioLibrary.setIsContentSpatialized(builder, true);
    if (placed && aaudioLibrary.setSpatializationBehavior) {
        aaudioLibrary.setSpatializationBehavior(builder, 2 /* AAUDIO_SPATIALIZATION_BEHAVIOR_NEVER */);
    }
    output->AAudioStreamBuilder_setDataCallback(builder, audioData, output);
    output->AAudioStreamBuilder_setErrorCallback(builder, audioError, output);
    // When a preferred device ID is requested (nightjar#285), do not fall back to AAUDIO_UNSPECIFIED:
    // if AAudio cannot open on that exact device, return 0 so AndroidAudioRenderer falls back cleanly
    // to AudioTrackBackend with AudioTrack.setPreferredDevice(preferred).
    if (preferredDeviceId > 0) {
        setDeviceId(builder, (int32_t)preferredDeviceId);
    }
    // Some TV HALs never answer an exclusive request for surround, so only stereo tries it.
    for (int attempt = channels == 2 ? 0 : 1; attempt < 2; attempt++) {
        output->AAudioStreamBuilder_setSharingMode(builder, attempt == 0 ? AAUDIO_SHARING_MODE_EXCLUSIVE : AAUDIO_SHARING_MODE_SHARED);
        if (output->AAudioStreamBuilder_openStream(builder, &output->stream) != AAUDIO_OK) {
            output->stream = NULL;
            continue;
        }
        bool deviceMatches = preferredDeviceId <= 0 ||
                (getDeviceId == NULL || getDeviceId(output->stream) == (int32_t)preferredDeviceId);
        if (deviceMatches &&
                output->AAudioStream_getSampleRate(output->stream) == rate &&
                output->AAudioStream_getChannelCount(output->stream) == channels &&
                output->AAudioStream_getFormat(output->stream) == AAUDIO_FORMAT_PCM_I16 &&
                output->AAudioStream_getPerformanceMode(output->stream) == AAUDIO_PERFORMANCE_MODE_LOW_LATENCY) break;
        output->AAudioStream_close(output->stream);
        output->stream = NULL;
    }
    output->AAudioStreamBuilder_delete(builder);
    if (!output->stream) goto failed;
    int burst = output->AAudioStream_getFramesPerBurst(output->stream);
    int capacity = output->AAudioStream_getBufferCapacityInFrames(output->stream);
    if (burst <= 0 || burst > rate / 10 || capacity < burst) goto failed;
    // Size the ring for at least 16 bursts, 100 ms, and the largest fixed Sound buffer (120 ms)
    // plus one device period (AudioBufferPolicy.MAX_SOUND_BUFFER_MS), so a floor is never clamped
    // by the ring, as a power of two so 32-bit counters wrap cleanly.
    uint32_t minCapacity = (uint32_t)burst * 16;
    uint32_t rateCapacity = (uint32_t)rate / 10;
    if (minCapacity < rateCapacity) minCapacity = rateCapacity;
    uint32_t bufferCapacity = (uint32_t)rate / 1000u * 120u + (uint32_t)burst;
    if (minCapacity < bufferCapacity) minCapacity = bufferCapacity;
    uint32_t ringCapacity = 1;
    while (ringCapacity < minCapacity) ringCapacity *= 2;
    output->queue.samples = calloc((size_t)ringCapacity * (size_t)channels, sizeof(int16_t));
    if (!output->queue.samples) goto failed;
    int target = output->AAudioStream_setBufferSizeInFrames(output->stream, burst * 2);
    if (target <= 0) goto failed;
    audioQueueInitChannels(&output->queue, output->queue.samples, ringCapacity, (uint32_t)burst * 2, (uint32_t)channels);
    if (output->AAudioStream_requestStart(output->stream) != AAUDIO_OK) goto failed;
    return (jlong)(intptr_t)output;
failed:
    closeAudio(output);
    return 0;
}

// A stream whose callback took nothing for a while: stopped when its error callback said so, or
// when AAudio no longer reports it running; otherwise it only stalled (a route change or a
// Bluetooth handover can hold the callback back without an error).
static bool audioStreamStopped(AudioOutput* output) {
    if (atomic_load(&output->stopped)) return true;
    if (!output->stream || !output->AAudioStream_getState) return false;
    aaudio_stream_state_t state = output->AAudioStream_getState(output->stream);
    return state != AAUDIO_STREAM_STATE_STARTED && state != AAUDIO_STREAM_STATE_STARTING;
}

static uint64_t monotonicNs(void) {
    struct timespec now;
    clock_gettime(CLOCK_MONOTONIC, &now);
    return (uint64_t)now.tv_sec * 1000000000ull + (uint64_t)now.tv_nsec;
}

// Shared per-packet policy decision for both AAudio submission paths (direct native PCM and Java
// short[]), on the output's single driftAboveFrames history: runs the late-skip once, then the
// late-drop bound, DriftTrim and fallback check. Returns AUDIO_DIRECT_DONE when the caller should
// write the packet, else the rejection status.
static uint32_t audioSubmitPrecheck(AudioOutput* output, uint32_t frames, int32_t pendingMs,
        uint32_t queued, int32_t reserveFrames, int32_t lateBoundMs, int32_t trimAfterMs,
        bool needsFallback) {
    int32_t pendingFrames = audioPendingFrames(pendingMs, output->rate);
    if (audioSkipLateWithQueued(output, monotonicNs(), frames,
            pendingFrames > 0 ? (uint32_t)pendingFrames : 0, queued)) {
        return AUDIO_DIRECT_LATE_SKIPPED;
    }
    if (audioDropLate(output, pendingMs, queued, reserveFrames, lateBoundMs)) {
        atomic_fetch_add_explicit(&output->lateDroppedFrames, frames, memory_order_relaxed);
        return AUDIO_DIRECT_LATE_DROPPED;
    }
    if (audioDriftTrim(output, pendingMs, queued, reserveFrames, (int32_t)frames, trimAfterMs)) {
        return AUDIO_DIRECT_DRIFT_TRIMMED;
    }
    if (needsFallback) {
        return AUDIO_DIRECT_FALLBACK;
    }
    return AUDIO_DIRECT_DONE;
}

static uint32_t writeAudioFrames(AudioOutput* output, const int16_t* pcm, uint32_t frames, uint64_t* stallStartNs) {
    uint32_t channels = output->queue.channels;
    if (!channels) return 0;
    uint32_t done = 0;
    uint64_t limitNs = (uint64_t)AUDIO_WRITE_STALL_MS * 1000000ull;
    while (done < frames && !atomic_load_explicit(&output->stopped, memory_order_acquire)) {
        uint32_t count = audioQueueWrite(&output->queue, pcm + (size_t)done * channels, frames - done);
        if (count > 0) {
            *stallStartNs = 0;
            done += count;
            continue;
        }
        uint64_t nowNs = monotonicNs();
        if (*stallStartNs == 0) *stallStartNs = nowNs;
        uint64_t elapsedNs = nowNs - *stallStartNs;
        if (elapsedNs >= limitNs) break;

        atomic_fetch_add_explicit(&output->queue.waiters, 1, memory_order_seq_cst);
        uint32_t seq = atomic_load_explicit(&output->queue.wakeSeq, memory_order_seq_cst);
        if (!atomic_load_explicit(&output->stopped, memory_order_seq_cst)) {
            // Dekker pair with audioQueueRead(): seq_cst load of readFrames after incrementing
            // waiters guarantees by read-read coherence that audioQueueWrite sees any space freed
            // before the callback observed waiters == 0.
            (void)atomic_load_explicit(&output->queue.readFrames, memory_order_seq_cst);
            count = audioQueueWrite(&output->queue, pcm + (size_t)done * channels, frames - done);
            if (count > 0) {
                atomic_fetch_sub_explicit(&output->queue.waiters, 1, memory_order_relaxed);
                *stallStartNs = 0;
                done += count;
                continue;
            }
            audioQueueWait(&output->queue, seq, limitNs - elapsedNs);
        }
        atomic_fetch_sub_explicit(&output->queue.waiters, 1, memory_order_relaxed);
    }
    return done;
}

// Match Math.round(sample * gain), including ties toward positive infinity.
// [0,1] gain keeps the result in int16_t. Adding 0.5f to a product just
// below a half can itself round up, so compare to the exact half instead.
static int16_t scaleSteadySample(int16_t sample, float gain) {
    float product = sample * gain;
    int32_t whole = (int32_t)product;
    return (int16_t)(whole + (product >= whole + 0.5f) - (product < whole - 0.5f));
}

// Copy a Java array or attenuate native PCM in stack-sized pieces. Neither
// path modifies the decoder's samples, which also supply any raw trim head.
static uint32_t writeAudioChunks(JNIEnv* env, AudioOutput* output, jshortArray samples,
        const int16_t* direct, float gain, uint32_t frames, uint32_t channels) {
    jshort chunk[AUDIO_WRITE_CHUNK_SAMPLES];
    uint32_t position = 0;
    uint64_t stallStartNs = 0;
    while (position < frames && !atomic_load_explicit(&output->stopped, memory_order_acquire)) {
        uint32_t pieceFrames = frames - position;
        uint32_t chunkFrames = AUDIO_WRITE_CHUNK_SAMPLES / channels;
        if (pieceFrames > chunkFrames) pieceFrames = chunkFrames;
        const int16_t* pcm = chunk;
        if (samples) {
            (*env)->GetShortArrayRegion(env, samples, (jsize)(position * channels),
                    (jsize)(pieceFrames * channels), chunk);
        } else if (gain == 0.0f) {
            // Keep normal queue timing while muted, without reading or scaling decoder PCM.
            static const int16_t silence[AUDIO_WRITE_CHUNK_SAMPLES] = {0};
            pcm = silence;
        } else {
            const int16_t* src = direct + (size_t)position * channels;
            for (uint32_t i = 0; i < pieceFrames * channels; ++i) {
                chunk[i] = scaleSteadySample(src[i], gain);
            }
        }
        uint32_t done = writeAudioFrames(output, pcm, pieceFrames, &stallStartNs);
        position += done;
        if (done < pieceFrames) break;
    }
    return position;
}

JNIEXPORT jint JNICALL
Java_com_limelight_binding_audio_AndroidAudioRenderer_nativeWriteAudio(JNIEnv* env, jclass clazz,
        jlong handle, jshortArray samples, jint length) {
    (void)clazz;
    AudioOutput* output = (AudioOutput*)(intptr_t)handle;
    uint32_t channels = output ? output->queue.channels : 0;
    if (!output || !samples || channels == 0 || channels > AUDIO_MAX_CHANNELS || length < 0 ||
            length > (*env)->GetArrayLength(env, samples) || length % (jint)channels) return AUDIO_WRITE_STOPPED;
    // The samples come over in stack-sized pieces (GetShortArrayRegion): GetShortArrayElements on
    // a movable array has ART allocate a copy and free it again for every packet.
    uint32_t frames = (uint32_t)length / channels;
    uint32_t position = writeAudioChunks(env, output, samples, NULL, 1.0f, frames, channels);
    if (atomic_load(&output->stopped)) return AUDIO_WRITE_STOPPED;
    if (position == frames) return AUDIO_WRITE_DONE;
    return audioStreamStopped(output) ? AUDIO_WRITE_STOPPED : AUDIO_WRITE_STALLED;
}

// Writes interleaved PCM directly from native memory into the lock-free AAudio ring without a Java short[] copy.
JNIEXPORT jint JNICALL
Java_com_limelight_binding_audio_AndroidAudioRenderer_nativeWriteAudioDirect(JNIEnv* env, jclass clazz,
        jlong handle, jlong pcmPtr, jint frames) {
    (void)env;
    (void)clazz;
    AudioOutput* output = (AudioOutput*)(intptr_t)handle;
    const int16_t* pcm = (const int16_t*)(intptr_t)pcmPtr;
    if (!output || !pcm || !output->queue.channels || frames < 0) return AUDIO_WRITE_STOPPED;
    uint64_t stallStartNs = 0;
    uint32_t done = writeAudioFrames(output, pcm, (uint32_t)frames, &stallStartNs);
    if (atomic_load(&output->stopped)) return AUDIO_WRITE_STOPPED;
    if (done == (uint32_t)frames) return AUDIO_WRITE_DONE;
    return audioStreamStopped(output) ? AUDIO_WRITE_STOPPED : AUDIO_WRITE_STALLED;
}

// One JNI crossing for a direct stereo AAudio packet: snapshots the ring, runs the shared policy
// decision (audioSubmitPrecheck: late-skip, drop-late bound, DriftTrim and fallback), then writes
// the PCM straight from pcmPtr into the lock-free ring.
// Parameters mirror AndroidAudioRenderer.playDecodedAudioDirectLocked:
//   pendingMs     resolved pending network audio (pendingMs >= 0 ? pendingMs : pendingAudioMs())
//   reserveFrames the current adaptive reserve in frames (setReserve)
//   lateBoundMs   AudioBufferPolicy.LATE_BOUND_MS
//   trimAfterMs   AudioBufferPolicy.DriftTrim.TRIM_AFTER_MS
//   wantEchoMs    whether to compute echoOutputMs (sampleRate == EchoCanceller.RATE && AEC active)
//   needsFallback bufferPolicy != null && bufferPolicy.needsFallback()
// Returns packed jlong: bits 0-7 status (AUDIO_DIRECT_* above), bits 8-39 the pre-write queued
// frames snapshot, bits 40-63 echoOutputMs when wantEchoMs else 0.
JNIEXPORT jlong JNICALL
Java_com_limelight_binding_audio_AndroidAudioRenderer_nativeAudioDirectSubmit(JNIEnv* env, jclass clazz,
        jlong handle, jlong pcmPtr, jint frames, jint pendingMs, jint reserveFrames, jint lateBoundMs,
        jint trimAfterMs, jboolean wantEchoMs, jboolean needsFallback, jfloat gain) {
    (void)env;
    (void)clazz;
    AudioOutput* output = (AudioOutput*)(intptr_t)handle;
    const int16_t* pcm = (const int16_t*)(intptr_t)pcmPtr;
    if (!output || !pcm || !output->queue.channels || output->queue.channels > AUDIO_MAX_CHANNELS ||
            frames < 0 || !(gain >= 0.0f && gain <= 1.0f)) {
        return packAudioDirectResult(AUDIO_DIRECT_STOPPED, 0, 0);
    }
    uint32_t queued = atomic_load_explicit(&output->queue.writtenFrames, memory_order_relaxed)
            - atomic_load_explicit(&output->queue.readFrames, memory_order_acquire);
    uint32_t echoMs = wantEchoMs ? audioEchoOutputMs(queued, output->rate) : 0;
    uint32_t status = audioSubmitPrecheck(output, (uint32_t)frames, pendingMs, queued,
            reserveFrames, lateBoundMs, trimAfterMs, needsFallback != 0);
    if (status == AUDIO_DIRECT_DONE) {
        uint64_t stallStartNs = 0;
        uint32_t done = gain == 1.0f
                ? writeAudioFrames(output, pcm, (uint32_t)frames, &stallStartNs)
                : writeAudioChunks(env, output, NULL, pcm, gain, (uint32_t)frames, output->queue.channels);
        if (atomic_load_explicit(&output->stopped, memory_order_acquire)) status = AUDIO_DIRECT_STOPPED;
        else if (done != (uint32_t)frames) status = audioStreamStopped(output) ? AUDIO_DIRECT_STOPPED : AUDIO_DIRECT_STALLED;
    }
    return packAudioDirectResult(status, queued, echoMs);
}

// One JNI crossing for a Java short[] AAudio packet (stereo fast-path crossfade fallback, surround,
// or any non-direct path): runs the same shared policy decision and per-output DriftTrim state as
// nativeAudioDirectSubmit, then copies and writes the array into the lock-free ring.
// Returns packed jlong: bits 0-7 status, bits 8-39 the pre-write queued frames snapshot.
JNIEXPORT jlong JNICALL
Java_com_limelight_binding_audio_AndroidAudioRenderer_nativeAudioArraySubmit(JNIEnv* env, jclass clazz,
        jlong handle, jshortArray samples, jint length, jint pendingMs, jint reserveFrames,
        jint lateBoundMs, jint trimAfterMs, jboolean needsFallback) {
    (void)clazz;
    AudioOutput* output = (AudioOutput*)(intptr_t)handle;
    uint32_t channels = output ? output->queue.channels : 0;
    if (!output || !samples || channels == 0 || channels > AUDIO_MAX_CHANNELS || length < 0 ||
            length > (*env)->GetArrayLength(env, samples) || length % (jint)channels) {
        return packAudioDirectResult(AUDIO_DIRECT_STOPPED, 0, 0);
    }
    uint32_t queued = atomic_load_explicit(&output->queue.writtenFrames, memory_order_relaxed)
            - atomic_load_explicit(&output->queue.readFrames, memory_order_acquire);
    uint32_t frames = (uint32_t)length / channels;
    uint32_t status = audioSubmitPrecheck(output, frames, pendingMs, queued, reserveFrames,
            lateBoundMs, trimAfterMs, needsFallback != 0);
    if (status == AUDIO_DIRECT_DONE) {
        uint32_t position = writeAudioChunks(env, output, samples, NULL, 1.0f, frames, channels);
        if (atomic_load_explicit(&output->stopped, memory_order_acquire)) status = AUDIO_DIRECT_STOPPED;
        else if (position == frames) status = AUDIO_DIRECT_DONE;
        else status = audioStreamStopped(output) ? AUDIO_DIRECT_STOPPED : AUDIO_DIRECT_STALLED;
    }
    return packAudioDirectResult(status, queued, 0);
}

// Copies the leading crossfade head from native PCM on the rare drift-trim packet.
JNIEXPORT void JNICALL
Java_com_limelight_binding_audio_AndroidAudioRenderer_nativeCopyShorts(JNIEnv* env, jclass clazz,
        jlong pcmPtr, jshortArray dst, jint count) {
    (void)clazz;
    const jshort* src = (const jshort*)(intptr_t)pcmPtr;
    if (!src || !dst || count <= 0 || count > (*env)->GetArrayLength(env, dst)) return;
    (*env)->SetShortArrayRegion(env, dst, 0, (jsize)count, src);
}

// stop() and cleanup(), from another thread than the writer's: wakes any blocked write immediately,
// answering AUDIO_WRITE_STOPPED instead of holding the renderer for its stall wait.
JNIEXPORT void JNICALL
Java_com_limelight_binding_audio_AndroidAudioRenderer_nativeAbortAudio(JNIEnv* env, jclass clazz, jlong handle) {
    (void)env;
    (void)clazz;
    AudioOutput* output = (AudioOutput*)(intptr_t)handle;
    if (output) {
        atomic_store_explicit(&output->stopped, true, memory_order_seq_cst);
        audioQueueWake(&output->queue);
    }
}

JNIEXPORT jintArray JNICALL
Java_com_limelight_binding_audio_AndroidAudioRenderer_nativeAudioStats(JNIEnv* env, jclass clazz, jlong handle,
        jboolean sample) {
    (void)clazz;
    AudioOutput* output = (AudioOutput*)(intptr_t)handle;
    if (!output || !output->stream) return NULL;
    int xruns = output->AAudioStream_getXRunCount(output->stream);
    int underruns = (int)atomic_load(&output->queue.underruns);
    // The software starvation count is still valid if hardware xruns are unsupported.
    unsigned jitterGaps = atomic_load_explicit(&output->jitterGaps, memory_order_acquire);
    uint32_t minFill = sample ? atomic_exchange_explicit(&output->minFillFrames, UINT32_MAX, memory_order_relaxed)
            : atomic_load_explicit(&output->minFillFrames, memory_order_relaxed);
    uint32_t maxFill = sample ? atomic_exchange_explicit(&output->maxFillFrames, 0, memory_order_relaxed)
            : atomic_load_explicit(&output->maxFillFrames, memory_order_relaxed);
    uint64_t pauses = sample ? atomic_exchange_explicit(&output->longPauses, 0, memory_order_relaxed)
            : atomic_load_explicit(&output->longPauses, memory_order_relaxed);
    jint stats[] = {output->AAudioStream_getFramesPerBurst(output->stream),
            (jint)output->queue.capacity,
            (jint)atomic_load(&output->queue.targetFrames),
            (xruns < 0 ? 0 : xruns) + underruns,
            output->AAudioStream_getBufferSizeInFrames(output->stream), xruns, underruns,
            output->AAudioStream_getDeviceId(output->stream),
            output->AAudioStream_getBufferCapacityInFrames(output->stream),
            (jint)atomic_load(&output->concealedFrames), (jint)atomic_load(&output->skippedFrames),
            (jint)jitterGaps, (jint)atomic_load(&output->stallGaps),
            (jint)atomic_load_explicit(&output->jitterTargetFrames, memory_order_relaxed),
            (jint)(pauses & PAUSE_MASK), minFill == UINT32_MAX ? -1 : (jint)minFill,
            (jint)((pauses >> PAUSE_BITS) & PAUSE_MASK), (jint)(pauses >> (2 * PAUSE_BITS)), (jint)maxFill};
    const jsize count = sizeof(stats) / sizeof(stats[0]);
    jintArray result = (*env)->NewIntArray(env, count);
    if (result) (*env)->SetIntArrayRegion(env, result, 0, count, stats);
    return result;
}

// The stream's measured output latency in milliseconds, for the Java side's Bluetooth A/V-sync
// offset. Always 0 (unknown) today: there is no AAudio latency query with a published prototype
// in the NDK 27/29 <aaudio/AAudio.h>, and the caller treats 0 as unknown and delays video by
// nothing. Do not resolve a same-named symbol under a guessed signature (a future libaaudio
// could export that name with a different ABI, e.g. a result plus an out-parameter); reintroduce
// a real query only behind the prototype the target NDK actually declares. The JNI entry stays
// so the Java side's contract (0 = unmeasured) is unchanged.
JNIEXPORT jint JNICALL
Java_com_limelight_binding_audio_AndroidAudioRenderer_nativeAudioLatencyMillis(JNIEnv* env, jclass clazz, jlong handle) {
    (void)env;
    (void)clazz;
    (void)handle;
    return 0;
}

// The device buffer, sized for hardware xruns only: the callback keeps it full, with silence if it must,
// so a larger one adds latency without covering a network stall.
JNIEXPORT jint JNICALL
Java_com_limelight_binding_audio_AndroidAudioRenderer_nativeAudioBuffer(JNIEnv* env, jclass clazz, jlong handle, jint frames) {
    (void)env;
    (void)clazz;
    AudioOutput* output = (AudioOutput*)(intptr_t)handle;
    if (!output || !output->stream) return 0;
    int32_t granted = output->AAudioStream_setBufferSizeInFrames(output->stream, frames);
    return granted > 0 ? granted : output->AAudioStream_getBufferSizeInFrames(output->stream);
}

// The jitter reserve in the ring, sized for its own starvation. Hardware capacity does not bound it.
JNIEXPORT jint JNICALL
Java_com_limelight_binding_audio_AndroidAudioRenderer_nativeAudioReserve(JNIEnv* env, jclass clazz, jlong handle, jint frames) {
    (void)env;
    (void)clazz;
    AudioOutput* output = (AudioOutput*)(intptr_t)handle;
    if (!output) return 0;
    if (frames <= 0) return (jint)atomic_load(&output->queue.targetFrames);
    uint32_t target = (uint32_t)frames < output->queue.capacity ? (uint32_t)frames : output->queue.capacity;
    atomic_store(&output->queue.targetFrames, target);
    return (jint)target;
}

// The most the renderer's policy grows the reserve to: a gap counts as jitter only while the reserve can
// still grow to cover it. Until it is set (0) every gap is a stall.
JNIEXPORT void JNICALL
Java_com_limelight_binding_audio_AndroidAudioRenderer_nativeAudioReserveLimit(JNIEnv* env, jclass clazz, jlong handle,
        jint frames, jint normal, jint ceiling) {
    (void)env;
    (void)clazz;
    AudioOutput* output = (AudioOutput*)(intptr_t)handle;
    if (!output) return;
    atomic_store_explicit(&output->normalLimitFrames, (uint32_t)normal, memory_order_relaxed);
    atomic_store_explicit(&output->longLimitFrames, (uint32_t)ceiling, memory_order_relaxed);
    atomic_store(&output->limitFrames, frames > 0 ? (uint32_t)frames : 0);
}

// Frames in the ring that the callback has not taken yet; the decode thread's per-packet drop check.
JNIEXPORT jint JNICALL
Java_com_limelight_binding_audio_AndroidAudioRenderer_nativeAudioQueued(JNIEnv* env, jclass clazz, jlong handle) {
    (void)env;
    (void)clazz;
    AudioOutput* output = (AudioOutput*)(intptr_t)handle;
    if (!output) return 0;
    return (jint)(atomic_load(&output->queue.writtenFrames) - atomic_load(&output->queue.readFrames));
}

// The decode thread, before writing a packet of frames frames with pendingFrames waiting behind it in the
// network queue: true to skip it as late (audioSkipLate).
JNIEXPORT jboolean JNICALL
Java_com_limelight_binding_audio_AndroidAudioRenderer_nativeAudioSkipLate(JNIEnv* env, jclass clazz, jlong handle,
        jint frames, jint pendingFrames) {
    (void)env;
    (void)clazz;
    AudioOutput* output = (AudioOutput*)(intptr_t)handle;
    if (!output) return JNI_FALSE;
    struct timespec now;
    clock_gettime(CLOCK_MONOTONIC, &now);
    return audioSkipLate(output, (uint64_t)now.tv_sec * 1000000000u + (uint64_t)now.tv_nsec,
                         frames > 0 ? (uint32_t)frames : 0, pendingFrames > 0 ? (uint32_t)pendingFrames : 0)
            ? JNI_TRUE : JNI_FALSE;
}

// Combined per-packet late-skip check and queued-frame count in one JNI crossing:
// returns -1 if skipped as late, otherwise the frames queued in the ring (>= 0).
JNIEXPORT jint JNICALL
Java_com_limelight_binding_audio_AndroidAudioRenderer_nativeAudioCheckAndQueued(JNIEnv* env, jclass clazz,
        jlong handle, jint frames, jint pendingFrames) {
    (void)env;
    (void)clazz;
    AudioOutput* output = (AudioOutput*)(intptr_t)handle;
    if (!output) return 0;
    uint32_t queued = atomic_load(&output->queue.writtenFrames) - atomic_load(&output->queue.readFrames);
    struct timespec now;
    clock_gettime(CLOCK_MONOTONIC, &now);
    uint64_t nowNs = (uint64_t)now.tv_sec * 1000000000u + (uint64_t)now.tv_nsec;
    if (audioSkipLateWithQueued(output, nowNs, frames > 0 ? (uint32_t)frames : 0,
            pendingFrames > 0 ? (uint32_t)pendingFrames : 0, queued)) {
        return -1;
    }
    return (jint)queued;
}

// Sets the client-side linear local gain (0.0f..=1.0f) applied to AAudio concealment output and
// recovery crossfade tails, and immediately silences consumed ring PCM when muted (0.0f).
JNIEXPORT void JNICALL
Java_com_limelight_binding_audio_AndroidAudioRenderer_nativeAudioSetLocalGain(JNIEnv* env, jclass clazz,
        jlong handle, jfloat gain) {
    (void)env;
    (void)clazz;
    AudioOutput* output = (AudioOutput*)(intptr_t)handle;
    if (!output || gain != gain) return;
    uint32_t gainQ15;
    if (gain <= 0.0f) {
        gainQ15 = 0u;
    } else if (gain >= 1.0f) {
        gainQ15 = LOCAL_GAIN_UNITY_Q15;
    } else {
        gainQ15 = (uint32_t)(gain * (float)LOCAL_GAIN_UNITY_Q15 + 0.5f);
        if (gainQ15 > LOCAL_GAIN_UNITY_Q15) gainQ15 = LOCAL_GAIN_UNITY_Q15;
    }
    atomic_store_explicit(&output->localGainAttenuationQ15, LOCAL_GAIN_UNITY_Q15 - gainQ15, memory_order_release);
}

JNIEXPORT void JNICALL
Java_com_limelight_binding_audio_AndroidAudioRenderer_nativeCloseAudio(JNIEnv* env, jclass clazz, jlong handle) {
    (void)env;
    (void)clazz;
    closeAudio((AudioOutput*)(intptr_t)handle);
}

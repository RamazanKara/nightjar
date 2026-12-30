#include "../../main/jni/moonlight-core/aaudio_output.c"
#include <assert.h>
#include <pthread.h>
#include <stdio.h>

static int hardwareFrames = 384;
static jint stats[19];
static int concealCalls, concealResult = -1;

static int32_t burst(AAudioStream* stream) { (void)stream; return 192; }
static int32_t capacity(AAudioStream* stream) { (void)stream; return 384; }
static int32_t size(AAudioStream* stream) { (void)stream; return hardwareFrames; }
static int32_t xruns(AAudioStream* stream) { (void)stream; return 0; }
static int32_t deviceId(AAudioStream* stream) { (void)stream; return 42; }
static int32_t setSize(AAudioStream* stream, int32_t frames) {
    (void)stream;
    hardwareFrames = frames < 384 ? frames : 384;
    return hardwareFrames;
}
static jintArray newStats(JNIEnv* env, jsize length) {
    (void)env;
    assert(length == (jsize)(sizeof(stats) / sizeof(stats[0])));
    return stats;
}
// Opus concealment stand-in: 2.5 ms units, each sample 1000, or concealResult frames when that is set.
static int fakeConceal(int16_t* pcm, int frames, int channels) {
    assert(channels == 2);
    concealCalls++;
    assert(frames > 0 && frames % 120 == 0 && frames <= CONCEAL_MAX_FRAMES);
    int count = concealResult >= 0 ? concealResult : frames;
    for (int i = 0; i < count * 2; i++) pcm[i] = 1000;
    return count;
}

static bool allEqual(const int16_t* pcm, uint32_t samples, int16_t value) {
    for (uint32_t i = 0; i < samples; i++) if (pcm[i] != value) return false;
    return true;
}

// TCL C6K TV: 864-frame callbacks, a 1728-frame reserve, 5 ms packets, Wi-Fi going quiet for 130 ms.
static void stallsAreConcealedAndTheirPacketsSkipped(void) {
    static AudioOutput output;
    static int16_t ring[16384 * 2], input[48000 * 2], pcm[864 * 2];
    memset(&output, 0, sizeof(output));
    for (int i = 0; i < 48000 * 2; i++) input[i] = 2000;
    audioQueueInit(&output.queue, ring, 16384, 1728);
    output.rate = 48000;
    output.conceal = fakeConceal;
    concealCalls = 0;
    concealResult = -1;

    // Nothing has played yet: the start waits for the reserve in silence, no concealment, nothing late.
    audioFill(&output, pcm, 864);
    assert(allEqual(pcm, 864 * 2, 0) && concealCalls == 0 && atomic_load(&output.lateFrames) == 0);

    assert(audioQueueWrite(&output.queue, input, 1728) == 1728);
    audioFill(&output, pcm, 864);
    audioFill(&output, pcm, 864);
    assert(allEqual(pcm, 864 * 2, 2000) && concealCalls == 0);

    // The stall: Opus fades out at 40 ms, but the whole gap counts as late frames.
    for (int i = 0; i < 7; i++) {
        audioFill(&output, pcm, 864);
        if (i >= 3) assert(allEqual(pcm, 864 * 2, 0));
    }
    assert(atomic_load(&output.concealedFrames) == 1920);
    assert(atomic_load(&output.lateFrames) == 7 * 864);
    assert(atomic_load(&output.queue.underruns) == 1);

    // The stalled packets come at once: the drained reserve's and the concealed time's, 33 packets in the
    // network queue. Of those whose time was concealed the oldest are skipped, the first one too, though it
    // came after the gap: the packets behind it are a burst. The newest refill the reserve, and only a
    // packet's rest waits beyond it. Counting the ring alone kept the whole network queue on top of the
    // reserve (about 75 ms here, the late bound's 36 + 40), which the late bound then dropped a packet at a time.
    uint64_t now = 5000000000ull;
    int packets = (1728 + 7 * 864 + 239) / 240, skipped = 0, kept = 0;
    uint32_t refilled = 0;
    int calls = concealCalls;
    output.concealCount = 0;
    for (int i = 0; i < packets; i++) {
        if (audioSkipLate(&output, now, 240, (uint32_t)(packets - 1 - i) * 240)) {
            assert(kept == 0);
            skipped++;
        } else {
            refilled += audioQueueWrite(&output.queue, input, 240);
            if (++kept == 1) {
                // Refilling: the ring is not empty, so the decoder is left to the stalled packets; already silent until primed.
                audioFill(&output, pcm, 864);
                assert(concealCalls == calls && allEqual(pcm, 864 * 2, 0));
            }
        }
        now += 200000;
    }
    assert(skipped == 25 && kept == 8 && refilled == 1920);
    assert(atomic_load(&output.skippedFrames) == (uint32_t)skipped * 240);
    assert(atomic_load(&output.skippedFrames) > atomic_load(&output.concealedFrames));
    // A packet at its own pace is never skipped, even with time still late and the ring full.
    assert(atomic_load(&output.lateFrames) >= 240);
    now += 5000000;
    assert(!audioSkipLate(&output, now, 240, 0));

    // Primed again: the ring plays, faded in from silence over 5 ms, and late frames drain by played per callback.
    audioFill(&output, pcm, 864);
    assert(pcm[0] == 0 && pcm[2 * 120] == 1000 && pcm[2 * 240] == 2000 && pcm[2 * 863] == 2000);
    assert(!output.concealing && atomic_load(&output.lateFrames) == 48);
    audioFill(&output, pcm, 864);
    assert(allEqual(pcm, 864 * 2, 0) == false && atomic_load(&output.lateFrames) == 0);

    // A long outage: concealment stops at 40 ms, late frames at 200 ms.
    audioFill(&output, pcm, 864);
    calls = concealCalls;
    for (int i = 0; i < 20; i++) audioFill(&output, pcm, 864);
    assert(allEqual(pcm, 864 * 2, 0));
    assert(atomic_load(&output.lateFrames) == 9600);
    assert(atomic_load(&output.concealedFrames) == 2 * 1920);
    assert(concealCalls > calls);

    // A concealer that refuses (its decoder busy or gone) leaves silence, still counted as late.
    static AudioOutput refused;
    memset(&refused, 0, sizeof(refused));
    audioQueueInit(&refused.queue, ring, 16384, 1728);
    refused.rate = 48000;
    refused.conceal = fakeConceal;
    concealResult = 0;
    assert(audioQueueWrite(&refused.queue, input, 1728) == 1728);
    audioFill(&refused, pcm, 864);
    audioFill(&refused, pcm, 864);
    audioFill(&refused, pcm, 864);
    assert(pcm[0] <= 2000 && pcm[0] > 0 && pcm[2 * 15] < pcm[0] && pcm[2 * 31] == 0 && allEqual(pcm + 32 * 2, (864 - 32) * 2, 0) && atomic_load(&refused.concealedFrames) == 0);
    assert(atomic_load(&refused.lateFrames) == 864);
    concealResult = -1;
}

// One gap after the ring last refilled to its reserve: the callbacks drain it, the last one short, then
// `empty` callbacks find nothing, then the whole reserve comes at once. Returns the gap's dry frames.
static uint32_t gap(AudioOutput* output, int16_t* pcm, const int16_t* input, int empty) {
    while (atomic_load(&output->queue.writtenFrames) - atomic_load(&output->queue.readFrames) >= 192)
        audioFill(output, pcm, 192);
    audioFill(output, pcm, 192);
    for (int i = 0; i < empty; i++) audioFill(output, pcm, 192);
    uint32_t dry = output->dryRun, target = atomic_load(&output->queue.targetFrames);
    assert(audioQueueWrite(&output->queue, input, target) == target);
    audioFill(output, pcm, 192);
    assert(!output->concealing);
    return dry;
}

// With 2 ms callbacks, 12 ms of queued audio leave 18 ms of a 30 ms delivery gap uncovered.
// The measured target must cover the same gap once the ring has refilled.
static void smallBurstsCoverRepeatedGaps(void) {
    AudioOutput output = {0};
    int16_t ring[4096 * 2], input[1440 * 2] = {0}, pcm[768 * 2];
    output.rate = 48000;
    audioQueueInit(&output.queue, ring, 4096, 576);
    atomic_store(&output.limitFrames, 1920);
    assert(audioQueueWrite(&output.queue, input, 576) == 576);
    for (int i = 0; i < 15; i++) audioFill(&output, pcm, 96);
    assert(output.dryRun == 864 && atomic_load(&output.queue.underruns) == 1);
    // The first packet is back. Waiting for the other two must not count towards the gap.
    assert(audioQueueWrite(&output.queue, input, 240) == 240);
    audioFill(&output, pcm, 96);
    assert(audioQueueWrite(&output.queue, input, 480) == 480);
    audioFill(&output, pcm, 96);
    assert(atomic_load(&output.jitterGaps) == 1 && atomic_load(&output.stallGaps) == 0);
    uint32_t target = atomic_load(&output.jitterTargetFrames);
    assert(target == 1440);
    atomic_store(&output.queue.targetFrames, target);
    uint32_t refill = target - (720 - 96);
    assert(audioQueueWrite(&output.queue, input, refill) == refill);
    for (int i = 0; i < 15; i++) audioFill(&output, pcm, 96);
    assert(!output.concealing && atomic_load(&output.queue.underruns) == 1);
    // A longer outage may end with only part of the target ready. Do not extend the silence
    // to 30 ms when the same 12 ms that started clean playback is ready again.
    audioFill(&output, pcm, 96);
    assert(output.concealing);
    assert(audioQueueWrite(&output.queue, input, 480) == 480);
    audioFill(&output, pcm, 96);
    assert(output.concealing);
    assert(audioQueueWrite(&output.queue, input, 96) == 96);
    // A variable-size callback larger than the 576 available must not restart with a partial read.
    audioFill(&output, pcm, 768);
    assert(output.concealing && atomic_load(&output.queue.underruns) == 2);
    audioFill(&output, pcm, 96);
    assert(!output.concealing && atomic_load(&output.queue.targetFrames) == target);
    assert(atomic_load(&output.queue.writtenFrames) - atomic_load(&output.queue.readFrames) == 480);
    // Steady delivery keeps just 12 ms queued. A further 30 ms gap should be classified from
    // that actual depth, and force a full refill so the next equal gap is covered.
    for (int i = 0; i < 10; i++) {
        assert(audioQueueWrite(&output.queue, input, 96) == 96);
        audioFill(&output, pcm, 96);
    }
    for (int i = 0; i < 14; i++) audioFill(&output, pcm, 96);
    assert(output.concealing && output.dryRun == 864);
    assert(audioQueueWrite(&output.queue, input, 576) == 576);
    audioFill(&output, pcm, 96);
    assert(output.concealing);
    assert(audioQueueWrite(&output.queue, input, 864) == 864);
    for (int i = 0; i < 15; i++) audioFill(&output, pcm, 96);
    assert(!output.concealing && atomic_load(&output.queue.underruns) == 3);
    assert(atomic_load(&output.stallGaps) == 0 && atomic_load(&output.jitterTargetFrames) == 1440);
    // A clean spell can still shrink the target below the startup reserve.
    atomic_store(&output.queue.targetFrames, 192);
    audioFill(&output, pcm, 96);
    assert(output.concealing);
    assert(audioQueueWrite(&output.queue, input, 192) == 192);
    audioFill(&output, pcm, 96);
    assert(!output.concealing);
}

// 192-frame callbacks, a 672-frame reserve with a test limit of 1536. A gap counts as jitter, which
// grows the reserve, while the reserve can still grow to cover it: the ring dry for at most the limit less
// the reserve. A longer one is a stall, concealed. The wait for the reserve to fill again once audio is
// back is not part of the gap.
static void gapsAreJitterOrStalls(void) {
    static AudioOutput output;
    static int16_t ring[4096 * 2], input[4096 * 2], pcm[192 * 2];
    memset(&output, 0, sizeof(output));
    audioQueueInit(&output.queue, ring, 4096, 672);
    output.rate = 48000;
    atomic_store(&output.limitFrames, 1536);
    assert(audioQueueWrite(&output.queue, input, 672) == 672);
    for (int i = 0; i < 3; i++) audioFill(&output, pcm, 192);
    // A packet 2 ms late: the ring runs dry for 96 frames, then refills for three more callbacks.
    audioFill(&output, pcm, 192);
    assert(atomic_load(&output.queue.underruns) == 1 && output.dryRun == 96);
    assert(audioQueueWrite(&output.queue, input, 240) == 240);
    for (int i = 0; i < 3; i++) audioFill(&output, pcm, 192);
    assert(output.dryRun == 96);
    assert(atomic_load(&output.jitterGaps) == 0 && atomic_load(&output.stallGaps) == 0);
    assert(audioQueueWrite(&output.queue, input, 432) == 432);
    audioFill(&output, pcm, 192);
    assert(!output.concealing);
    assert(atomic_load(&output.jitterGaps) == 1 && atomic_load(&output.stallGaps) == 0);
    assert(atomic_load(&output.jitterTargetFrames) == 672 + 96);

    // Wi-Fi quiet for 44 ms: the reserve lasts 10 ms of it, then the ring is dry for 34 ms.
    for (int i = 0; i < 11; i++) audioFill(&output, pcm, 192);
    assert(output.dryRun == 96 + 8 * 192);
    assert(audioQueueWrite(&output.queue, input, 672) == 672);
    audioFill(&output, pcm, 192);
    assert(atomic_load(&output.jitterGaps) == 1 && atomic_load(&output.stallGaps) == 1);
    assert(atomic_load(&output.jitterTargetFrames) == 768);
    assert(atomic_load(&output.queue.underruns) == 2);

    // The boundary at a 672-frame reserve: 864 frames of room. Dry for 18 ms is jitter, a burst more a stall.
    assert(gap(&output, pcm, input, 4) == 96 + 4 * 192);
    assert(atomic_load(&output.jitterGaps) == 2 && atomic_load(&output.stallGaps) == 1);
    assert(atomic_load(&output.jitterTargetFrames) == 1536);
    assert(gap(&output, pcm, input, 5) == 96 + 5 * 192);
    assert(atomic_load(&output.jitterGaps) == 2 && atomic_load(&output.stallGaps) == 2);
    // Grown to 1344, one burst of room is left: an empty callback is jitter, two are a stall.
    atomic_store(&output.queue.targetFrames, 1344);
    assert(audioQueueWrite(&output.queue, input, 672) == 672);
    assert(gap(&output, pcm, input, 0) == 192);
    assert(atomic_load(&output.jitterGaps) == 3 && atomic_load(&output.stallGaps) == 2);
    assert(gap(&output, pcm, input, 1) == 2 * 192);
    assert(atomic_load(&output.jitterGaps) == 3 && atomic_load(&output.stallGaps) == 3);
    // At the limit, and with no limit set, nothing is left to grow: every gap is a stall.
    atomic_store(&output.queue.targetFrames, 1536);
    assert(audioQueueWrite(&output.queue, input, 192) == 192);
    gap(&output, pcm, input, 0);
    atomic_store(&output.limitFrames, 0);
    atomic_store(&output.queue.targetFrames, 672);
    gap(&output, pcm, input, 0);
    assert(atomic_load(&output.jitterGaps) == 3 && atomic_load(&output.stallGaps) == 5);
    // The JNI setter: a negative limit is no limit.
    jlong handle = (jlong)(intptr_t)&output;
    Java_com_limelight_binding_audio_AndroidAudioRenderer_nativeAudioReserveLimit(NULL, NULL, handle, 1536, 1536, 4032);
    assert(atomic_load(&output.limitFrames) == 1536);
    Java_com_limelight_binding_audio_AndroidAudioRenderer_nativeAudioReserveLimit(NULL, NULL, handle, -1, 0, 0);
    assert(atomic_load(&output.limitFrames) == 0);
}

static void copyStats(JNIEnv* env, jintArray array, jsize start, jsize length, const jint* values) {
    (void)env;
    memcpy((jint*)array + start, values, length * sizeof(jint));
}

// Each gap starts after playing the first burst of a 672-frame refill and ends in the same state.
static void playGap(AudioOutput* output, uint32_t needed) {
    int16_t input[672 * 2] = {0}, pcm[192 * 2];
    for (uint32_t left = needed - 192; left > 0;) {
        uint32_t take = left < 192 ? left : 192;
        audioFill(output, pcm, take);
        left -= take;
    }
    assert(output->concealing && output->dryRun == needed - 672);
    assert(audioQueueWrite(&output->queue, input, 672) == 672);
    audioFill(output, pcm, 192);
    assert(!output->concealing);
}

static void playbackFeedback(JNIEnv* env) {
    AudioOutput output = {.rate = 48000, .AAudioStream_getFramesPerBurst = burst,
            .AAudioStream_getBufferCapacityInFrames = capacity, .AAudioStream_getBufferSizeInFrames = size,
            .AAudioStream_getXRunCount = xruns, .AAudioStream_getDeviceId = deviceId};
    output.stream = (AAudioStream*)&output;
    jlong handle = (jlong)(intptr_t)&output;
    int16_t ring[8192 * 2], input[2192 * 2] = {0}, pcm[192 * 2];
    audioQueueInit(&output.queue, ring, 8192, 672);
    atomic_init(&output.minFillFrames, UINT32_MAX);
    atomic_init(&output.maxFillFrames, 0);
    Java_com_limelight_binding_audio_AndroidAudioRenderer_nativeAudioReserveLimit(NULL, NULL, handle, 1920, 1920, 4032);
    assert(audioQueueWrite(&output.queue, input, 672) == 672);
    audioFill(&output, pcm, 192);

    // Drop reports see the trough but cannot consume it. A later healthy read leaves 2,000.
    Java_com_limelight_binding_audio_AndroidAudioRenderer_nativeAudioStats(env, NULL, handle, JNI_FALSE);
    assert(stats[15] == 480 && stats[18] == 672);
    // A higher target does not refill the ring: the highest fill still says what it held.
    assert(Java_com_limelight_binding_audio_AndroidAudioRenderer_nativeAudioReserve(NULL, NULL, handle, 2880) == 2880);
    Java_com_limelight_binding_audio_AndroidAudioRenderer_nativeAudioStats(env, NULL, handle, JNI_FALSE);
    assert(stats[2] == 2880 && stats[18] == 672);
    assert(audioQueueWrite(&output.queue, input, 1712) == 1712);
    audioFill(&output, pcm, 192);
    Java_com_limelight_binding_audio_AndroidAudioRenderer_nativeAudioStats(env, NULL, handle, JNI_TRUE);
    assert(stats[15] == 480 && stats[18] == 2192);
    Java_com_limelight_binding_audio_AndroidAudioRenderer_nativeAudioStats(env, NULL, handle, JNI_TRUE);
    assert(stats[15] == -1 && stats[18] == 0);

    audioQueueInit(&output.queue, ring, 8192, 672);
    assert(audioQueueWrite(&output.queue, input, 672) == 672);
    audioFill(&output, pcm, 192);
    playGap(&output, 6240);
    playGap(&output, 6240);
    playGap(&output, 2880);
    Java_com_limelight_binding_audio_AndroidAudioRenderer_nativeAudioStats(env, NULL, handle, JNI_FALSE);
    assert(stats[12] == 3 && stats[14] == 2880 && !stats[16] && !stats[17]);
    Java_com_limelight_binding_audio_AndroidAudioRenderer_nativeAudioStats(env, NULL, handle, JNI_TRUE);
    assert(stats[12] == 3 && stats[14] == 2880 && !stats[16] && !stats[17]);

    playGap(&output, 3840);
    playGap(&output, 2304);
    playGap(&output, 2688);
    playGap(&output, 6240);
    Java_com_limelight_binding_audio_AndroidAudioRenderer_nativeAudioStats(env, NULL, handle, JNI_FALSE);
    assert(stats[12] == 7 && stats[14] == 3840 && stats[16] == 2304 && stats[17] == 2688);
    playGap(&output, 3264);
    playGap(&output, 2304);
    Java_com_limelight_binding_audio_AndroidAudioRenderer_nativeAudioStats(env, NULL, handle, JNI_TRUE);
    assert(stats[12] == 9 && stats[14] == 3840 && stats[16] == 2304 && stats[17] == 3264);
    Java_com_limelight_binding_audio_AndroidAudioRenderer_nativeAudioStats(env, NULL, handle, JNI_TRUE);
    assert(stats[12] == 9 && !stats[14] && !stats[16] && !stats[17]);

    // A fixed 60 ms floor already covers 3,072. Long mode must still hear gaps above it.
    Java_com_limelight_binding_audio_AndroidAudioRenderer_nativeAudioReserveLimit(NULL, NULL, handle, 4032, 3072, 4032);
    playGap(&output, 3072);
    playGap(&output, 3073);
    playGap(&output, 4032);
    playGap(&output, 4033);
    Java_com_limelight_binding_audio_AndroidAudioRenderer_nativeAudioStats(env, NULL, handle, JNI_TRUE);
    assert(stats[12] == 13 && stats[14] == 3073 && stats[16] == 4032 && !stats[17]);
}

// A Java short[] stand-in: its length, then its samples.
typedef struct {
    jsize length;
    jshort* data;
} FakeShorts;

static int regionCalls;

static jsize arrayLength(JNIEnv* env, jarray array) {
    (void)env;
    return ((FakeShorts*)array)->length;
}

static void shortRegion(JNIEnv* env, jshortArray array, jsize start, jsize length, jshort* out) {
    (void)env;
    FakeShorts* shorts = (FakeShorts*)array;
    assert(start >= 0 && length >= 0 && start + length <= shorts->length);
    memcpy(out, shorts->data + start, length * sizeof(jshort));
    regionCalls++;
}

// nativeWriteAudio takes the samples in stack-sized pieces, in order, without the whole-array copy
// GetShortArrayElements made; a full ring still waits, then calls the output stalled.
static void writesComeOverInPieces(void) {
    static AudioOutput output;
    static int16_t ring[8192 * 2], input[3000 * 2];
    memset(&output, 0, sizeof(output));
    audioQueueInit(&output.queue, ring, 8192, 8192);
    for (int i = 0; i < 3000 * 2; i++) input[i] = (int16_t)(i % 30000 - 15000);
    FakeShorts packet = {3000 * 2, input};
    const struct JNINativeInterface functions = {
        .GetArrayLength = arrayLength,
        .GetShortArrayRegion = shortRegion,
    };
    JNIEnv env = &functions;
    jlong handle = (jlong)(intptr_t)&output;

    regionCalls = 0;
    assert(Java_com_limelight_binding_audio_AndroidAudioRenderer_nativeWriteAudio(&env, NULL, handle, (jshortArray)&packet, 3000 * 2) == AUDIO_WRITE_DONE);
    assert(regionCalls == (3000 + AUDIO_WRITE_CHUNK_FRAMES - 1) / AUDIO_WRITE_CHUNK_FRAMES);
    assert(atomic_load(&output.queue.writtenFrames) == 3000);
    // The ring holds what was sent, in order, across the pieces' seams.
    assert(memcmp(ring, input, sizeof(input)) == 0);

    // A short packet is one piece; a length past the array or an odd one is refused.
    regionCalls = 0;
    FakeShorts small = {480 * 2, input};
    assert(Java_com_limelight_binding_audio_AndroidAudioRenderer_nativeWriteAudio(&env, NULL, handle, (jshortArray)&small, 240 * 2) == AUDIO_WRITE_DONE);
    assert(regionCalls == 1);
    assert(Java_com_limelight_binding_audio_AndroidAudioRenderer_nativeWriteAudio(&env, NULL, handle, (jshortArray)&small, 481 * 2) == AUDIO_WRITE_STOPPED);
    assert(Java_com_limelight_binding_audio_AndroidAudioRenderer_nativeWriteAudio(&env, NULL, handle, (jshortArray)&small, 3) == AUDIO_WRITE_STOPPED);
    assert(regionCalls == 1);

    // A ring with room for 100 frames takes them, waits out its 100 ms for the rest, and calls the
    // output stalled: nothing says it stopped, so it is not reopened.
    static AudioOutput full;
    static int16_t smallRing[100 * 2];
    memset(&full, 0, sizeof(full));
    audioQueueInit(&full.queue, smallRing, 100, 100);
    jlong fullHandle = (jlong)(intptr_t)&full;
    assert(Java_com_limelight_binding_audio_AndroidAudioRenderer_nativeWriteAudio(&env, NULL, fullHandle, (jshortArray)&small, 240 * 2) == AUDIO_WRITE_STALLED);
    assert(atomic_load(&full.queue.writtenFrames) == 100);
    assert(memcmp(smallRing, input, 100 * 2 * sizeof(int16_t)) == 0);

    // A stopped output takes nothing.
    atomic_store(&full.stopped, true);
    audioQueueInit(&full.queue, smallRing, 100, 100);
    assert(Java_com_limelight_binding_audio_AndroidAudioRenderer_nativeWriteAudio(&env, NULL, fullHandle, (jshortArray)&small, 240 * 2) == AUDIO_WRITE_STOPPED);
    assert(atomic_load(&full.queue.writtenFrames) == 0);
}

static aaudio_stream_state_t streamState = AAUDIO_STREAM_STATE_STARTED;
static aaudio_stream_state_t fakeState(AAudioStream* stream) { (void)stream; return streamState; }

// Surround streams (5.1 and 7.1.4): Java arrays and direct native pointers keep every channel in
// order, invalid or uninitialized channel counts are refused safely, and a stall fades back in on
// every channel from silence without a stereo concealer.
static void surroundWritesAndFadesKeepEveryChannel(void) {
    static AudioOutput output, stalled, zeroChannels;
    static int16_t ring[8192 * 12], stalledRing[8192 * 12], input[1000 * 12], pcm[864 * 12];
    const struct JNINativeInterface functions = {
        .GetArrayLength = arrayLength,
        .GetShortArrayRegion = shortRegion,
    };
    JNIEnv env = &functions;

    // Uninitialized output (channels == 0) must be refused without dividing by zero.
    memset(&zeroChannels, 0, sizeof(zeroChannels));
    FakeShorts probe = {12, input};
    assert(Java_com_limelight_binding_audio_AndroidAudioRenderer_nativeWriteAudio(&env, NULL,
            (jlong)(intptr_t)&zeroChannels, (jshortArray)&probe, 12) == AUDIO_WRITE_STOPPED);
    assert(Java_com_limelight_binding_audio_AndroidAudioRenderer_nativeWriteAudioDirect(&env, NULL,
            (jlong)(intptr_t)&zeroChannels, (jlong)(intptr_t)input, 2) == AUDIO_WRITE_STOPPED);

    const uint32_t layouts[] = {6, 12};
    for (size_t idx = 0; idx < sizeof(layouts) / sizeof(layouts[0]); idx++) {
        uint32_t channels = layouts[idx];
        for (uint32_t i = 0; i < 1000 * channels; i++) input[i] = (int16_t)(1000 * (i % channels + 1));
        FakeShorts packet = {(jsize)(1000 * channels), input};

        memset(&output, 0, sizeof(output));
        audioQueueInitChannels(&output.queue, ring, 8192, 8192, channels);
        jlong handle = (jlong)(intptr_t)&output;
        regionCalls = 0;
        assert(Java_com_limelight_binding_audio_AndroidAudioRenderer_nativeWriteAudio(&env, NULL, handle,
                (jshortArray)&packet, (jint)(1000 * channels)) == AUDIO_WRITE_DONE);
        assert(regionCalls == (int)((1000 + AUDIO_WRITE_CHUNK_SAMPLES / channels - 1) / (AUDIO_WRITE_CHUNK_SAMPLES / channels)));
        assert(atomic_load(&output.queue.writtenFrames) == 1000);
        assert(memcmp(ring, input, (size_t)1000 * channels * sizeof(int16_t)) == 0);
        // A length that is not whole frames is refused.
        assert(Java_com_limelight_binding_audio_AndroidAudioRenderer_nativeWriteAudio(&env, NULL, handle,
                (jshortArray)&packet, (jint)(1000 * channels - 1)) == AUDIO_WRITE_STOPPED);
        assert(atomic_load(&output.queue.writtenFrames) == 1000);

        // Shared writeAudioFrames via nativeWriteAudioDirect uses output->queue.channels too.
        memset(&output, 0, sizeof(output));
        audioQueueInitChannels(&output.queue, ring, 8192, 8192, channels);
        assert(Java_com_limelight_binding_audio_AndroidAudioRenderer_nativeWriteAudioDirect(&env, NULL,
                (jlong)(intptr_t)&output, (jlong)(intptr_t)input, 1000) == AUDIO_WRITE_DONE);
        assert(atomic_load(&output.queue.writtenFrames) == 1000);
        assert(memcmp(ring, input, (size_t)1000 * channels * sizeof(int16_t)) == 0);

        // Played, then dry: silence, then the audio that comes back fades in over 5 ms (240 frames).
        memset(&stalled, 0, sizeof(stalled));
        audioQueueInitChannels(&stalled.queue, stalledRing, 8192, 864, channels);
        stalled.rate = 48000;
        assert(audioQueueWrite(&stalled.queue, input, 864) == 864);
        audioFill(&stalled, pcm, 864);
        assert(!stalled.concealing && pcm[0] == 1000 && pcm[channels - 1] == (int16_t)(1000 * channels));
        audioFill(&stalled, pcm, 864);
        assert(stalled.concealing && pcm[0] == 1000 && pcm[channels - 1] == (int16_t)(1000 * channels) &&
                pcm[31 * channels] == 0 && pcm[31 * channels + channels - 1] == 0 &&
                allEqual(pcm + 32 * channels, (864 - 32) * channels, 0));
        assert(audioQueueWrite(&stalled.queue, input, 864) == 864);
        audioFill(&stalled, pcm, 864);
        assert(!stalled.concealing);
        for (uint32_t channel = 0; channel < channels; channel++) {
            assert(pcm[channel] == 0);
            assert(pcm[channels * 120 + channel] == (int16_t)(500 * (channel + 1)));
            assert(pcm[channels * 240 + channel] == (int16_t)(1000 * (channel + 1)));
            assert(pcm[channels * 863 + channel] == (int16_t)(1000 * (channel + 1)));
        }
    }
}

// An AAudio callback that drains 50 frames every 40 ms, four times: slower than one write's
// 100 ms of waiting in total, but never 100 ms without room.
static void* slowCallback(void* context) {
    AudioOutput* output = context;
    int16_t pcm[50 * 2];
    for (int i = 0; i < 4; i++) {
        struct timespec pause = {0, 40000000};
        nanosleep(&pause, NULL);
        audioQueueRead(&output->queue, pcm, 50);
    }
    return NULL;
}

// The waits count from the callback's last progress: a reserve smaller than the packet waits on
// every write and is no stall. A callback that takes nothing for 100 ms is a stall while AAudio
// still reports the stream running, and a stopped stream only once it no longer does.
static void stallsAreToldApartFromStoppedStreams(void) {
    static AudioOutput output;
    static int16_t ring[100 * 2], input[240 * 2];
    FakeShorts packet = {240 * 2, input};
    const struct JNINativeInterface functions = {
        .GetArrayLength = arrayLength,
        .GetShortArrayRegion = shortRegion,
    };
    JNIEnv env = &functions;
    jlong handle = (jlong)(intptr_t)&output;
    memset(&output, 0, sizeof(output));
    output.stream = (AAudioStream*)&output;
    output.AAudioStream_getState = fakeState;

    audioQueueInit(&output.queue, ring, 100, 100);
    pthread_t callback;
    assert(pthread_create(&callback, NULL, slowCallback, &output) == 0);
    assert(Java_com_limelight_binding_audio_AndroidAudioRenderer_nativeWriteAudio(&env, NULL, handle, (jshortArray)&packet, 240 * 2) == AUDIO_WRITE_DONE);
    assert(pthread_join(callback, NULL) == 0);
    assert(atomic_load(&output.queue.writtenFrames) == 240);

    // The callback paused past the write's 100 ms: stalled, the rest dropped, the stream kept.
    audioQueueInit(&output.queue, ring, 100, 100);
    streamState = AAUDIO_STREAM_STATE_STARTED;
    assert(Java_com_limelight_binding_audio_AndroidAudioRenderer_nativeWriteAudio(&env, NULL, handle, (jshortArray)&packet, 240 * 2) == AUDIO_WRITE_STALLED);
    assert(atomic_load(&output.queue.writtenFrames) == 100);
    // Disconnected without its error callback: stopped, to be reopened.
    streamState = AAUDIO_STREAM_STATE_DISCONNECTED;
    assert(Java_com_limelight_binding_audio_AndroidAudioRenderer_nativeWriteAudio(&env, NULL, handle, (jshortArray)&packet, 240 * 2) == AUDIO_WRITE_STOPPED);
    streamState = AAUDIO_STREAM_STATE_STARTED;
}

static void* abortAfterAWhile(void* context) {
    struct timespec pause = {0, 10000000};
    nanosleep(&pause, NULL);
    Java_com_limelight_binding_audio_AndroidAudioRenderer_nativeAbortAudio(NULL, NULL, (jlong)(intptr_t)context);
    return NULL;
}

// stop() and cleanup() abort a write waiting on a full ring from their own thread: it wakes
// immediately via futex as stopped, long before its 100 ms, with the rest of the packet unwritten.
static void anAbortEndsAWriteWaitingOnAFullRing(void) {
    static AudioOutput output;
    static int16_t ring[100 * 2], input[240 * 2];
    FakeShorts packet = {240 * 2, input};
    const struct JNINativeInterface functions = {
        .GetArrayLength = arrayLength,
        .GetShortArrayRegion = shortRegion,
    };
    JNIEnv env = &functions;
    jlong handle = (jlong)(intptr_t)&output;
    memset(&output, 0, sizeof(output));
    output.stream = (AAudioStream*)&output;
    output.AAudioStream_getState = fakeState;
    audioQueueInit(&output.queue, ring, 100, 100);
    pthread_t aborter;
    struct timespec start, end;
    clock_gettime(CLOCK_MONOTONIC, &start);
    assert(pthread_create(&aborter, NULL, abortAfterAWhile, (void*)(intptr_t)handle) == 0);
    assert(Java_com_limelight_binding_audio_AndroidAudioRenderer_nativeWriteAudio(&env, NULL, handle, (jshortArray)&packet, 240 * 2) == AUDIO_WRITE_STOPPED);
    clock_gettime(CLOCK_MONOTONIC, &end);
    assert(pthread_join(aborter, NULL) == 0);
    long elapsedMs = (end.tv_sec - start.tv_sec) * 1000 + (end.tv_nsec - start.tv_nsec) / 1000000;
    assert(elapsedMs < AUDIO_WRITE_STALL_WAITS);
    assert(atomic_load(&output.queue.writtenFrames) == 100);
}

static int setShortRegionCalls;

static void setShortRegion(JNIEnv* env, jshortArray array, jsize start, jsize length, const jshort* buf) {
    (void)env;
    FakeShorts* shorts = (FakeShorts*)array;
    assert(start >= 0 && length >= 0 && start + length <= shorts->length);
    memcpy(shorts->data + start, buf, (size_t)length * sizeof(jshort));
    setShortRegionCalls++;
}

static jshort* failGetShortElements(JNIEnv* env, jshortArray array, jboolean* copy) {
    (void)env;
    (void)array;
    (void)copy;
    assert(0 && "nativeCopyShorts must not call GetShortArrayElements");
    return NULL;
}

static void writesPastTargetFramesAndCopyShortsWithoutPinning(void) {
    // 96-frame HAL where targetFrames = 192 < 240-frame Opus packet: writes complete immediately.
    static AudioOutput output;
    static int16_t ring[2048 * 2], input[480 * 2];
    for (int i = 0; i < 480 * 2; i++) input[i] = (int16_t)(i - 300);
    memset(&output, 0, sizeof(output));
    output.stream = (AAudioStream*)&output;
    output.AAudioStream_getState = fakeState;
    audioQueueInit(&output.queue, ring, 2048, 192);
    jlong handle = (jlong)(intptr_t)&output;

    struct timespec start, end;
    clock_gettime(CLOCK_MONOTONIC, &start);
    assert(Java_com_limelight_binding_audio_AndroidAudioRenderer_nativeWriteAudioDirect(NULL, NULL,
            handle, (jlong)(intptr_t)input, 240) == AUDIO_WRITE_DONE);
    assert(Java_com_limelight_binding_audio_AndroidAudioRenderer_nativeWriteAudioDirect(NULL, NULL,
            handle, (jlong)(intptr_t)(input + 240 * 2), 240) == AUDIO_WRITE_DONE);
    clock_gettime(CLOCK_MONOTONIC, &end);
    long elapsedMs = (end.tv_sec - start.tv_sec) * 1000 + (end.tv_nsec - start.tv_nsec) / 1000000;
    assert(elapsedMs < 20);
    assert(atomic_load(&output.queue.writtenFrames) == 480);
    assert(memcmp(ring, input, sizeof(input)) == 0);

    // nativeCopyShorts uses SetShortArrayRegion rather than GetShortArrayElements.
    int16_t dstBuf[16] = {0};
    FakeShorts dst = {16, dstBuf};
    const struct JNINativeInterface functions = {
        .GetArrayLength = arrayLength,
        .GetShortArrayElements = failGetShortElements,
        .SetShortArrayRegion = setShortRegion,
    };
    JNIEnv env = &functions;
    setShortRegionCalls = 0;
    Java_com_limelight_binding_audio_AndroidAudioRenderer_nativeCopyShorts(&env, NULL,
            (jlong)(intptr_t)input, (jshortArray)&dst, 8);
    assert(setShortRegionCalls == 1);
    assert(memcmp(dstBuf, input, 8 * sizeof(int16_t)) == 0);
    // Out-of-bounds count is safely ignored.
    Java_com_limelight_binding_audio_AndroidAudioRenderer_nativeCopyShorts(&env, NULL,
            (jlong)(intptr_t)input, (jshortArray)&dst, 17);
    assert(setShortRegionCalls == 1);
}

// nativeAudioDirectSubmit's packed jlong: status (bits 0-7), queued frames (bits 8-39), echo ms
// (bits 40-63), matching the constants in aaudio_output.c.
static uint32_t directStatus(jlong result) {
    return (uint32_t)((uint64_t)result & AUDIO_DIRECT_STATUS_MASK);
}

static uint32_t directQueued(jlong result) {
    return (uint32_t)(((uint64_t)result >> AUDIO_DIRECT_QUEUED_SHIFT) & 0xFFFFFFFFull);
}

static uint32_t directEchoMs(jlong result) {
    return (uint32_t)(((uint64_t)result >> AUDIO_DIRECT_ECHO_MS_SHIFT) & AUDIO_DIRECT_ECHO_MS_MAX);
}

static void initDirectStereo(AudioOutput* output, int16_t* ring, uint32_t capacity, uint32_t target,
        uint32_t rate) {
    memset(output, 0, sizeof(*output));
    memset(ring, 0, (size_t)capacity * 2 * sizeof(int16_t));
    output->stream = (AAudioStream*)output;
    output->AAudioStream_getState = fakeState;
    output->rate = rate;
    streamState = AAUDIO_STREAM_STATE_STARTED;
    audioQueueInit(&output->queue, ring, capacity, target);
}

static jlong submitDirect(AudioOutput* output, const int16_t* pcm, int frames, int pendingMs,
        int reserveFrames, jboolean wantEchoMs, jboolean needsFallback) {
    return Java_com_limelight_binding_audio_AndroidAudioRenderer_nativeAudioDirectSubmit(NULL, NULL,
            (jlong)(intptr_t)output, (jlong)(intptr_t)pcm, frames, pendingMs, reserveFrames,
            40, 2000, wantEchoMs, needsFallback, 1.0f);
}

static void directAttenuationRoundsLikeJavaAndPreservesInput(void) {
    static AudioOutput output;
    static int16_t ring[4096 * 2], input[4096], original[4096];
    for (int i = 0; i < 4096; ++i) input[i] = (int16_t)(i - 2048);
    input[0] = INT16_MIN;
    input[1] = INT16_MAX;
    memcpy(original, input, sizeof(input));
    const float gains[] = {0.0f, 0.5f, 0.49999997f, 0.7139f, 1.0f};
    for (size_t g = 0; g < sizeof(gains) / sizeof(*gains); ++g) {
        initDirectStereo(&output, ring, 4096, 672, 48000);
        jlong result = Java_com_limelight_binding_audio_AndroidAudioRenderer_nativeAudioDirectSubmit(
                NULL, NULL, (jlong)(intptr_t)&output, (jlong)(intptr_t)input, 2048, 0, 672,
                40, 2000, JNI_FALSE, JNI_FALSE, gains[g]);
        assert(directStatus(result) == AUDIO_DIRECT_DONE && directQueued(result) == 0);
        assert(atomic_load(&output.queue.writtenFrames) == 2048);
        for (int i = 0; i < 4096; ++i) {
            double biased = (double)(input[i] * gains[g]) + 0.5;
            int floorValue = (int)biased - (biased < (int)biased);
            assert(ring[i] == floorValue);
        }
        assert(memcmp(input, original, sizeof(input)) == 0);
    }
}

// A muted 5 ms 7.1.4 packet spans two chunks and wraps in the queue.
static void mutedDirectSurroundKeepsQueueTiming(void) {
    static AudioOutput output;
    static int16_t ring[512 * 12], input[240 * 12];
    initDirectStereo(&output, ring, 512, 240, 48000);
    audioQueueInitChannels(&output.queue, ring, 512, 240, 12);
    memset(ring, 1, sizeof(ring));
    memset(input, 2, sizeof(input));
    atomic_store(&output.queue.readFrames, 400);
    atomic_store(&output.queue.writtenFrames, 400);
    jlong result = Java_com_limelight_binding_audio_AndroidAudioRenderer_nativeAudioDirectSubmit(
            NULL, NULL, (jlong)(intptr_t)&output, (jlong)(intptr_t)input, 240, 0, 240,
            40, 2000, JNI_FALSE, JNI_FALSE, 0.0f);
    assert(directStatus(result) == AUDIO_DIRECT_DONE && directQueued(result) == 0);
    assert(atomic_load(&output.queue.writtenFrames) == 640);
    for (int i = 0; i < 512 * 12; ++i) {
        assert(ring[i] == (i < 128 * 12 || i >= 400 * 12 ? 0 : 0x101));
    }
}

static void setDirectQueued(AudioOutput* output, uint32_t queued) {
    atomic_store(&output->queue.readFrames, 0);
    atomic_store(&output->queue.writtenFrames, queued);
}

// One consolidated direct-submit write from native memory: the pre-write queued snapshot is
// returned for the Java echo code and logs, and echo output ms is computed only when requested.
static void directSubmitWritesAndPacksQueuedAndEcho(void) {
    static AudioOutput output;
    static int16_t ring[4096 * 2], pending[500 * 2], packet[240 * 2];
    for (int i = 0; i < 500 * 2; i++) pending[i] = (int16_t)(1000 + i);
    for (int i = 0; i < 240 * 2; i++) packet[i] = (int16_t)(-2000 - i);
    initDirectStereo(&output, ring, 4096, 672, 48000);
    assert(audioQueueWrite(&output.queue, pending, 500) == 500);

    // 500 queued at 48 kHz is 10 ms (floor of 10.41 ms), the Java framesToMs math.
    jlong result = submitDirect(&output, packet, 240, 0, 672, JNI_TRUE, JNI_FALSE);
    assert(directStatus(result) == AUDIO_DIRECT_DONE);
    assert(directQueued(result) == 500);
    assert(directEchoMs(result) == 10);
    assert(atomic_load(&output.queue.writtenFrames) == 740);
    assert(memcmp(ring, pending, sizeof(pending)) == 0);
    assert(memcmp(ring + 500 * 2, packet, sizeof(packet)) == 0);
    assert(output.lastPacketNs > 0);

    // Next packet: queued snapshot is 740 (15 ms, floor of 15.41 ms), then the packet is appended.
    result = submitDirect(&output, packet, 240, 0, 672, JNI_TRUE, JNI_FALSE);
    assert(directStatus(result) == AUDIO_DIRECT_DONE);
    assert(directQueued(result) == 740);
    assert(directEchoMs(result) == 15);
    assert(atomic_load(&output.queue.writtenFrames) == 980);
    assert(memcmp(ring + 740 * 2, packet, sizeof(packet)) == 0);

    // Without wantEchoMs the echo field is zero while queued frames and the write still work.
    result = submitDirect(&output, packet, 240, 0, 672, JNI_FALSE, JNI_FALSE);
    assert(directStatus(result) == AUDIO_DIRECT_DONE);
    assert(directQueued(result) == 980);
    assert(directEchoMs(result) == 0);
    assert(atomic_load(&output.queue.writtenFrames) == 1220);
}

// Late skip (audioSkipLateWithQueued), late drop, their accounting, and the exact dropLate
// predicate boundaries from AudioBufferPolicyTest; none of them writes the packet's PCM.
static void directSubmitLateSkipDropAndBoundaries(void) {
    static AudioOutput output;
    static int16_t ring[4096 * 2], input[960 * 2], packet[240 * 2];
    for (int i = 0; i < 960 * 2; i++) input[i] = (int16_t)(i + 7);
    for (int i = 0; i < 240 * 2; i++) packet[i] = (int16_t)0x5A5A;

    // Skip-late: pendingFrames (240 at 5 ms) already covers the packet's time and the ring + pending
    // fill the reserve; lateFrames covers the packet, so only the accounting changes.
    initDirectStereo(&output, ring, 4096, 672, 48000);
    assert(audioQueueWrite(&output.queue, input, 672) == 672);
    atomic_store(&output.lateFrames, 240);
    output.lastPacketNs = 12345;
    jlong result = submitDirect(&output, packet, 240, 5, 672, JNI_FALSE, JNI_FALSE);
    assert(directStatus(result) == AUDIO_DIRECT_LATE_SKIPPED);
    assert(directQueued(result) == 672);
    assert(directEchoMs(result) == 0);
    assert(atomic_load(&output.queue.writtenFrames) == 672);
    assert(atomic_load(&output.lateFrames) == 0);
    assert(atomic_load(&output.skippedFrames) == 240);
    assert(atomic_load(&output.lateDroppedFrames) == 0);
    assert(output.lastPacketNs != 12345 && output.lastPacketNs > 0);
    assert(allEqual(ring + 672 * 2, 240 * 2, 0));

    // Late drop: 100 ms pending exceeds reserve + 40 ms; nothing is written and the drop is counted.
    initDirectStereo(&output, ring, 4096, 672, 48000);
    result = submitDirect(&output, packet, 240, 100, 672, JNI_FALSE, JNI_FALSE);
    assert(directStatus(result) == AUDIO_DIRECT_LATE_DROPPED);
    assert(directQueued(result) == 0);
    assert(atomic_load(&output.queue.writtenFrames) == 0);
    assert(atomic_load(&output.lateDroppedFrames) == 240);
    assert(allEqual(ring, 240 * 2, 0));

    // AudioBufferPolicyTest.aFullOutputKeepsTheOldFortyMillisecondBound: 960 queued is 20 ms and
    // 480 reserve is 10 ms, so 29 ms pending (49 < 50) plays and 30 ms pending (50 >= 50) drops.
    initDirectStereo(&output, ring, 4096, 672, 48000);
    assert(audioQueueWrite(&output.queue, input, 960) == 960);
    result = submitDirect(&output, packet, 240, 29, 480, JNI_FALSE, JNI_FALSE);
    assert(directStatus(result) == AUDIO_DIRECT_DONE);
    assert(directQueued(result) == 960);
    assert(atomic_load(&output.queue.writtenFrames) == 1200);

    initDirectStereo(&output, ring, 4096, 672, 48000);
    assert(audioQueueWrite(&output.queue, input, 960) == 960);
    result = submitDirect(&output, packet, 240, 30, 480, JNI_FALSE, JNI_FALSE);
    assert(directStatus(result) == AUDIO_DIRECT_LATE_DROPPED);
    assert(atomic_load(&output.queue.writtenFrames) == 960);
    assert(atomic_load(&output.lateDroppedFrames) == 240);

    // No rate: dropLate falls back to pendingMs >= lateBoundMs, matching AudioBufferPolicy.
    initDirectStereo(&output, ring, 4096, 672, 0);
    result = submitDirect(&output, packet, 240, 40, 0, JNI_FALSE, JNI_FALSE);
    assert(directStatus(result) == AUDIO_DIRECT_LATE_DROPPED);
    assert(atomic_load(&output.queue.writtenFrames) == 0);
    initDirectStereo(&output, ring, 4096, 672, 0);
    result = submitDirect(&output, packet, 240, 39, 0, JNI_FALSE, JNI_FALSE);
    assert(directStatus(result) == AUDIO_DIRECT_DONE);
    assert(atomic_load(&output.queue.writtenFrames) == 240);
}

// Mirrors AudioBufferPolicyTest.theTrimNeedsTwoSecondsAboveTheLineInARow on the native per-output
// DriftTrim state: 400 packets of 5 ms above the line trim the 400th, a packet within one packet of
// the reserve resets the count, a trim starts it over, and a fresh output starts at zero.
static void directSubmitDriftTrimMatchesPolicy(void) {
    static AudioOutput output;
    static int16_t ring[4096 * 2], packet[240 * 2];
    for (int i = 0; i < 240 * 2; i++) packet[i] = (int16_t)i;
    initDirectStereo(&output, ring, 4096, 672, 48000);
    assert(output.driftAboveFrames == 0);

    // pendingMs 11 -> 528 pending frames; queued 672, reserve 672 => excess 528 > 240 above line.
    for (int i = 1; i < 400; i++) {
        setDirectQueued(&output, 672);
        jlong result = submitDirect(&output, packet, 240, 11, 672, JNI_FALSE, JNI_FALSE);
        assert(directStatus(result) == AUDIO_DIRECT_DONE);
        assert(atomic_load(&output.queue.writtenFrames) == 912);
    }
    assert(output.driftAboveFrames == (int64_t)399 * 240);

    // "one packet above the reserve is not surplus": pendingMs 5 -> 240 pending frames; excess 240.
    setDirectQueued(&output, 672);
    jlong result = submitDirect(&output, packet, 240, 5, 672, JNI_FALSE, JNI_FALSE);
    assert(directStatus(result) == AUDIO_DIRECT_DONE);
    assert(output.driftAboveFrames == 0);

    for (int i = 1; i < 400; i++) {
        setDirectQueued(&output, 672);
        result = submitDirect(&output, packet, 240, 11, 672, JNI_FALSE, JNI_FALSE);
        assert(directStatus(result) == AUDIO_DIRECT_DONE);
    }
    setDirectQueued(&output, 672);
    result = submitDirect(&output, packet, 240, 11, 672, JNI_FALSE, JNI_FALSE);
    assert(directStatus(result) == AUDIO_DIRECT_DRIFT_TRIMMED);
    assert(directQueued(result) == 672);
    assert(atomic_load(&output.queue.writtenFrames) == 672);
    assert(output.driftAboveFrames == 0);

    // "starts over after a trim"
    setDirectQueued(&output, 672);
    result = submitDirect(&output, packet, 240, 11, 672, JNI_FALSE, JNI_FALSE);
    assert(directStatus(result) == AUDIO_DIRECT_DONE);
    assert(output.driftAboveFrames == 240);

    // packetFrames <= 0 and sampleRate <= 0 leave the counter alone, as in AudioBufferPolicy.DriftTrim.
    setDirectQueued(&output, 672);
    result = submitDirect(&output, packet, 0, 11, 672, JNI_FALSE, JNI_FALSE);
    assert(directStatus(result) == AUDIO_DIRECT_DONE);
    assert(output.driftAboveFrames == 240);
    output.rate = 0;
    setDirectQueued(&output, 672);
    result = submitDirect(&output, packet, 240, 11, 672, JNI_FALSE, JNI_FALSE);
    assert(directStatus(result) == AUDIO_DIRECT_DONE);
    assert(output.driftAboveFrames == 240);

    // A fresh AudioOutput (open/reopen) starts the trim counter at zero again.
    initDirectStereo(&output, ring, 4096, 672, 48000);
    assert(output.driftAboveFrames == 0);
    for (int i = 1; i < 400; i++) {
        setDirectQueued(&output, 672);
        result = submitDirect(&output, packet, 240, 11, 672, JNI_FALSE, JNI_FALSE);
        assert(directStatus(result) == AUDIO_DIRECT_DONE);
    }
    setDirectQueued(&output, 672);
    result = submitDirect(&output, packet, 240, 11, 672, JNI_FALSE, JNI_FALSE);
    assert(directStatus(result) == AUDIO_DIRECT_DRIFT_TRIMMED);
}

// Invalid handles/pointers and the stopped, stalled/full-ring, disconnected and fallback answers.
static void directSubmitStatusAndSafety(void) {
    static AudioOutput output, zeroChannels;
    static int16_t ring[100 * 2], packet[240 * 2];
    for (int i = 0; i < 240 * 2; i++) packet[i] = (int16_t)(i + 1);
    initDirectStereo(&output, ring, 100, 100, 48000);

    jlong result = submitDirect(NULL, packet, 240, 0, 100, JNI_FALSE, JNI_FALSE);
    assert(directStatus(result) == AUDIO_DIRECT_STOPPED && directQueued(result) == 0 && directEchoMs(result) == 0);
    result = submitDirect(&output, NULL, 240, 0, 100, JNI_FALSE, JNI_FALSE);
    assert(directStatus(result) == AUDIO_DIRECT_STOPPED && directQueued(result) == 0 && directEchoMs(result) == 0);
    result = submitDirect(&output, packet, -1, 0, 100, JNI_FALSE, JNI_FALSE);
    assert(directStatus(result) == AUDIO_DIRECT_STOPPED);
    memset(&zeroChannels, 0, sizeof(zeroChannels));
    result = submitDirect(&zeroChannels, packet, 240, 0, 100, JNI_FALSE, JNI_FALSE);
    assert(directStatus(result) == AUDIO_DIRECT_STOPPED && directQueued(result) == 0);

    // Stopped output: nothing is written and STOPPED is returned.
    initDirectStereo(&output, ring, 100, 100, 48000);
    atomic_store(&output.stopped, true);
    result = submitDirect(&output, packet, 240, 0, 100, JNI_FALSE, JNI_FALSE);
    assert(directStatus(result) == AUDIO_DIRECT_STOPPED);
    assert(atomic_load(&output.queue.writtenFrames) == 0);

    // Full ring: 100 frames fit, then the write waits its 100 ms and answers STALLED while running.
    initDirectStereo(&output, ring, 100, 100, 48000);
    result = submitDirect(&output, packet, 240, 0, 100, JNI_FALSE, JNI_FALSE);
    assert(directStatus(result) == AUDIO_DIRECT_STALLED);
    assert(directQueued(result) == 0);
    assert(atomic_load(&output.queue.writtenFrames) == 100);
    assert(memcmp(ring, packet, 100 * 2 * sizeof(int16_t)) == 0);

    // A stream AAudio no longer reports running: STOPPED, so Java reopens or falls back.
    initDirectStereo(&output, ring, 100, 100, 48000);
    streamState = AAUDIO_STREAM_STATE_DISCONNECTED;
    result = submitDirect(&output, packet, 240, 0, 100, JNI_FALSE, JNI_FALSE);
    assert(directStatus(result) == AUDIO_DIRECT_STOPPED);
    assert(atomic_load(&output.queue.writtenFrames) == 100);
    streamState = AAUDIO_STREAM_STATE_STARTED;

    // needsFallback returns FALLBACK after skip/drop/trim and before writing; late drop still wins.
    initDirectStereo(&output, ring, 100, 100, 48000);
    result = submitDirect(&output, packet, 240, 0, 100, JNI_FALSE, JNI_TRUE);
    assert(directStatus(result) == AUDIO_DIRECT_FALLBACK);
    assert(atomic_load(&output.queue.writtenFrames) == 0);
    result = submitDirect(&output, packet, 240, 100, 100, JNI_FALSE, JNI_TRUE);
    assert(directStatus(result) == AUDIO_DIRECT_LATE_DROPPED);
    assert(atomic_load(&output.queue.writtenFrames) == 0);
}

static jlong submitArray(JNIEnv* env, AudioOutput* output, jshortArray samples, int length,
        int pendingMs, int reserveFrames, jboolean needsFallback) {
    return Java_com_limelight_binding_audio_AndroidAudioRenderer_nativeAudioArraySubmit(env, NULL,
            (jlong)(intptr_t)output, samples, length, pendingMs, reserveFrames, 40, 2000,
            needsFallback);
}

// The shared precheck on the array path: late-skip, late drop, queued snapshot, fallback and
// validation match nativeAudioDirectSubmit, and the array is copied into the ring only when written.
static void arraySubmitUsesSharedPrecheckAndWrites(void) {
    static AudioOutput output;
    static int16_t ring[4096 * 2], input[960 * 2], packet[240 * 2];
    for (int i = 0; i < 960 * 2; i++) input[i] = (int16_t)(i + 3);
    for (int i = 0; i < 240 * 2; i++) packet[i] = (int16_t)(0x5A5A - i);
    FakeShorts shorts = {240 * 2, packet};
    const struct JNINativeInterface functions = {
        .GetArrayLength = arrayLength,
        .GetShortArrayRegion = shortRegion,
    };
    JNIEnv env = &functions;

    // A valid write snapshots the pre-write queue and appends the array PCM.
    initDirectStereo(&output, ring, 4096, 672, 48000);
    assert(audioQueueWrite(&output.queue, input, 960) == 960);
    regionCalls = 0;
    jlong result = submitArray(&env, &output, (jshortArray)&shorts, 480, 29, 480, JNI_FALSE);
    assert(directStatus(result) == AUDIO_DIRECT_DONE);
    assert(directQueued(result) == 960);
    assert(atomic_load(&output.queue.writtenFrames) == 1200);
    assert(regionCalls == 1);
    assert(memcmp(ring + 960 * 2, packet, sizeof(packet)) == 0);

    // Late skip: exactly one skip evaluation, no array region read and no write.
    initDirectStereo(&output, ring, 4096, 672, 48000);
    assert(audioQueueWrite(&output.queue, input, 672) == 672);
    atomic_store(&output.lateFrames, 240);
    output.lastPacketNs = 12345;
    regionCalls = 0;
    result = submitArray(&env, &output, (jshortArray)&shorts, 480, 5, 672, JNI_FALSE);
    assert(directStatus(result) == AUDIO_DIRECT_LATE_SKIPPED);
    assert(directQueued(result) == 672);
    assert(atomic_load(&output.queue.writtenFrames) == 672);
    assert(atomic_load(&output.lateFrames) == 0);
    assert(atomic_load(&output.skippedFrames) == 240);
    assert(output.lastPacketNs != 12345 && output.lastPacketNs > 0);
    assert(regionCalls == 0);

    // Late drop: counted by frames and nothing written or read.
    initDirectStereo(&output, ring, 4096, 672, 48000);
    regionCalls = 0;
    result = submitArray(&env, &output, (jshortArray)&shorts, 480, 100, 672, JNI_FALSE);
    assert(directStatus(result) == AUDIO_DIRECT_LATE_DROPPED);
    assert(directQueued(result) == 0);
    assert(atomic_load(&output.queue.writtenFrames) == 0);
    assert(atomic_load(&output.lateDroppedFrames) == 240);
    assert(regionCalls == 0);

    // Fallback decision runs after skip/drop/trim and before reading the array.
    initDirectStereo(&output, ring, 4096, 672, 48000);
    regionCalls = 0;
    result = submitArray(&env, &output, (jshortArray)&shorts, 480, 0, 672, JNI_TRUE);
    assert(directStatus(result) == AUDIO_DIRECT_FALLBACK);
    assert(directQueued(result) == 0);
    assert(atomic_load(&output.queue.writtenFrames) == 0);
    assert(regionCalls == 0);

    // Invalid type, array length, frame alignment and channels are refused as stopped.
    initDirectStereo(&output, ring, 4096, 672, 48000);
    result = submitArray(&env, &output, NULL, 480, 0, 672, JNI_FALSE);
    assert(directStatus(result) == AUDIO_DIRECT_STOPPED && directQueued(result) == 0);
    result = submitArray(&env, &output, (jshortArray)&shorts, 481, 0, 672, JNI_FALSE);
    assert(directStatus(result) == AUDIO_DIRECT_STOPPED);
    result = submitArray(&env, &output, (jshortArray)&shorts, 3, 0, 672, JNI_FALSE);
    assert(directStatus(result) == AUDIO_DIRECT_STOPPED);
    result = submitArray(&env, NULL, (jshortArray)&shorts, 480, 0, 672, JNI_FALSE);
    assert(directStatus(result) == AUDIO_DIRECT_STOPPED);
    FakeShorts tooLong = {479, packet};
    result = submitArray(&env, &output, (jshortArray)&tooLong, 480, 0, 672, JNI_FALSE);
    assert(directStatus(result) == AUDIO_DIRECT_STOPPED);
    static AudioOutput zeroChannels;
    memset(&zeroChannels, 0, sizeof(zeroChannels));
    result = submitArray(&env, &zeroChannels, (jshortArray)&shorts, 480, 0, 672, JNI_FALSE);
    assert(directStatus(result) == AUDIO_DIRECT_STOPPED);
}

// Direct -> crossfade array -> direct: both submission paths accumulate on the same native
// driftAboveFrames counter, trimming exactly at packets 400 and 800 (not 801).
static void directAndArraySubmitShareDriftHistory(void) {
    static AudioOutput output;
    static int16_t ring[4096 * 2], packet[240 * 2];
    for (int i = 0; i < 240 * 2; i++) packet[i] = (int16_t)i;
    FakeShorts shorts = {240 * 2, packet};
    const struct JNINativeInterface functions = {
        .GetArrayLength = arrayLength,
        .GetShortArrayRegion = shortRegion,
    };
    JNIEnv env = &functions;
    initDirectStereo(&output, ring, 4096, 672, 48000);
    assert(output.driftAboveFrames == 0);

    for (int packetIndex = 1; packetIndex < 400; packetIndex++) {
        setDirectQueued(&output, 672);
        jlong result = submitDirect(&output, packet, 240, 11, 672, JNI_FALSE, JNI_FALSE);
        assert(directStatus(result) == AUDIO_DIRECT_DONE);
        assert(atomic_load(&output.queue.writtenFrames) == 912);
    }
    assert(output.driftAboveFrames == (int64_t)399 * 240);

    // Packet 400 trims on the direct path and resets the shared history.
    setDirectQueued(&output, 672);
    jlong result = submitDirect(&output, packet, 240, 11, 672, JNI_FALSE, JNI_FALSE);
    assert(directStatus(result) == AUDIO_DIRECT_DRIFT_TRIMMED);
    assert(directQueued(result) == 672);
    assert(atomic_load(&output.queue.writtenFrames) == 672);
    assert(output.driftAboveFrames == 0);

    // Packet 401 is the crossfade array packet: it advances the same counter to one packet.
    setDirectQueued(&output, 672);
    regionCalls = 0;
    result = submitArray(&env, &output, (jshortArray)&shorts, 480, 11, 672, JNI_FALSE);
    assert(directStatus(result) == AUDIO_DIRECT_DONE);
    assert(directQueued(result) == 672);
    assert(atomic_load(&output.queue.writtenFrames) == 912);
    assert(regionCalls == 1);
    assert(memcmp(ring + 672 * 2, packet, sizeof(packet)) == 0);
    assert(output.driftAboveFrames == 240);

    // Packets 402..799 accumulate to 399 packets since 401.
    for (int packetIndex = 402; packetIndex < 800; packetIndex++) {
        setDirectQueued(&output, 672);
        result = submitDirect(&output, packet, 240, 11, 672, JNI_FALSE, JNI_FALSE);
        assert(directStatus(result) == AUDIO_DIRECT_DONE);
    }
    assert(output.driftAboveFrames == (int64_t)399 * 240);

    // Packet 800, the 400th above-line packet since 401, trims; it is not deferred to 801.
    setDirectQueued(&output, 672);
    result = submitDirect(&output, packet, 240, 11, 672, JNI_FALSE, JNI_FALSE);
    assert(directStatus(result) == AUDIO_DIRECT_DRIFT_TRIMMED);
    assert(output.driftAboveFrames == 0);
}

// An array packet whose queued audio drops below the trim line resets the shared counter, so the
// following direct packets start over instead of trimming on stale accumulation.
static void arraySubmitResetsSharedDriftHistory(void) {
    static AudioOutput output;
    static int16_t ring[4096 * 2], packet[240 * 2];
    for (int i = 0; i < 240 * 2; i++) packet[i] = (int16_t)i;
    FakeShorts shorts = {240 * 2, packet};
    const struct JNINativeInterface functions = {
        .GetArrayLength = arrayLength,
        .GetShortArrayRegion = shortRegion,
    };
    JNIEnv env = &functions;
    initDirectStereo(&output, ring, 4096, 672, 48000);

    for (int packetIndex = 1; packetIndex < 400; packetIndex++) {
        setDirectQueued(&output, 672);
        jlong result = submitDirect(&output, packet, 240, 11, 672, JNI_FALSE, JNI_FALSE);
        assert(directStatus(result) == AUDIO_DIRECT_DONE);
    }
    assert(output.driftAboveFrames == (int64_t)399 * 240);

    // Pending 11 ms = 528 frames, queued 384, reserve 672: excess 240 <= one packet, so reset.
    setDirectQueued(&output, 384);
    jlong result = submitArray(&env, &output, (jshortArray)&shorts, 480, 11, 672, JNI_FALSE);
    assert(directStatus(result) == AUDIO_DIRECT_DONE);
    assert(directQueued(result) == 384);
    assert(output.driftAboveFrames == 0);

    // Next direct packet starts the count over instead of trimming on stale 399 packets.
    setDirectQueued(&output, 672);
    result = submitDirect(&output, packet, 240, 11, 672, JNI_FALSE, JNI_FALSE);
    assert(directStatus(result) == AUDIO_DIRECT_DONE);
    assert(output.driftAboveFrames == 240);
    for (int packetIndex = 2; packetIndex < 400; packetIndex++) {
        setDirectQueued(&output, 672);
        result = submitDirect(&output, packet, 240, 11, 672, JNI_FALSE, JNI_FALSE);
        assert(directStatus(result) == AUDIO_DIRECT_DONE);
    }
    assert(output.driftAboveFrames == (int64_t)399 * 240);
    setDirectQueued(&output, 672);
    result = submitDirect(&output, packet, 240, 11, 672, JNI_FALSE, JNI_FALSE);
    assert(directStatus(result) == AUDIO_DIRECT_DRIFT_TRIMMED);
    assert(output.driftAboveFrames == 0);
}

// The 24-bit echo field lives in bits 40-63 of the packed jlong; bit 63 can be set and Java
// extracts the field unsigned with >>> 40 and a 24-bit mask.
static void echoOutputMsHighBitPacksUnsigned(void) {
    const uint32_t ms = 0x800001u;
    assert(audioEchoOutputMs(0x800001u, 1000) == ms);
    jlong packed = packAudioDirectResult(AUDIO_DIRECT_DONE, 480, ms);
    assert(((uint64_t)packed & (1ull << 63)) != 0);
    assert(packed < 0);
    assert(directStatus(packed) == AUDIO_DIRECT_DONE);
    assert(directQueued(packed) == 480);
    assert(directEchoMs(packed) == ms);
    assert((jlong)((uint64_t)packed >> 40) == (jlong)ms);
}

// H1: locally muted stereo AAudio must emit all zeros during stalls (without leaking Opus PLC or
// pre-mute lastFrame/retained concealment tails on recovery crossfade), and fractional gain must
// cleanly attenuate both concealment output and recovery crossfade tails.
static void mutedAndAttenuatedConcealmentRespectsLocalGain(void) {
    static AudioOutput output;
    static int16_t ring[16384 * 2], loudInput[1728 * 2], silentInput[1728 * 2], halfInput[1728 * 2], pcm[864 * 2];
    for (int i = 0; i < 1728 * 2; i++) {
        loudInput[i] = 2000;
        silentInput[i] = 0;
        halfInput[i] = 500;
    }

    // 1) Audible playback followed by local mute -> stall must emit all zeros (no Opus PLC, no lastFrame ramp).
    memset(&output, 0, sizeof(output));
    audioQueueInit(&output.queue, ring, 16384, 1728);
    output.rate = 48000;
    output.conceal = fakeConceal;
    jlong handle = (jlong)(intptr_t)&output;
    concealCalls = 0;
    concealResult = -1;

    assert(audioQueueWrite(&output.queue, loudInput, 1728) == 1728);
    audioFill(&output, pcm, 864);
    audioFill(&output, pcm, 864);
    assert(allEqual(pcm, 864 * 2, 2000));
    assert(output.lastFrame[0] == 2000 && output.lastFrame[1] == 2000);

    Java_com_limelight_binding_audio_AndroidAudioRenderer_nativeAudioSetLocalGain(NULL, NULL, handle, 0.0f);
    assert(audioLocalGainQ15(&output) == 0u);
    for (int i = 0; i < 4; i++) {
        audioFill(&output, pcm, 864);
        assert(allEqual(pcm, 864 * 2, 0));
    }
    assert(concealCalls == 0);
    assert(atomic_load(&output.concealedFrames) == 0);
    assert(atomic_load(&output.lateFrames) == 4 * 864);
    assert(output.lastFrame[0] == 0 && output.lastFrame[1] == 0);

    // Recovery while muted with muted ring packets stays all zeros.
    assert(audioQueueWrite(&output.queue, silentInput, 1728) == 1728);
    audioFill(&output, pcm, 864);
    assert(!output.concealing);
    assert(allEqual(pcm, 864 * 2, 0));
    audioFill(&output, pcm, 864);
    assert(allEqual(pcm, 864 * 2, 0));

    // 2) Stall begins while unmuted (retaining 96 samples in concealPcm), then user mutes RIGHT BEFORE recovery.
    // Recovery crossfade must NOT leak retained pre-mute concealPcm samples!
    Java_com_limelight_binding_audio_AndroidAudioRenderer_nativeAudioSetLocalGain(NULL, NULL, handle, 1.0f);
    assert(audioLocalGainQ15(&output) == LOCAL_GAIN_UNITY_Q15);
    audioFill(&output, pcm, 864);
    assert(concealCalls == 1);
    assert(allEqual(pcm, 480 * 2, 1000) && pcm[863 * 2] == 734);
    assert(output.concealCount == 96); // 960 (8 * 120) - 864 = 96 retained pre-mute samples

    Java_com_limelight_binding_audio_AndroidAudioRenderer_nativeAudioSetLocalGain(NULL, NULL, handle, 0.0f);
    assert(audioQueueWrite(&output.queue, silentInput, 1728) == 1728);
    audioFill(&output, pcm, 864);
    assert(!output.concealing);
    assert(output.concealCount == 0);
    assert(allEqual(pcm, 864 * 2, 0));
    audioFill(&output, pcm, 864);
    assert(allEqual(pcm, 864 * 2, 0));

    // 3) Stall begins while unmuted (96 retained samples), then muted mid-stall -> next stall callback is all zeros.
    Java_com_limelight_binding_audio_AndroidAudioRenderer_nativeAudioSetLocalGain(NULL, NULL, handle, 1.0f);
    audioFill(&output, pcm, 864);
    assert(allEqual(pcm, 480 * 2, 1000) && pcm[863 * 2] == 734);
    assert(output.concealCount == 96);
    int callsBeforeMute = concealCalls;
    Java_com_limelight_binding_audio_AndroidAudioRenderer_nativeAudioSetLocalGain(NULL, NULL, handle, 0.0f);
    audioFill(&output, pcm, 864);
    assert(allEqual(pcm, 864 * 2, 0));
    assert(output.concealCount == 0);
    assert(concealCalls == callsBeforeMute);

    // 4) Fractional local gain (0.5f): both the concealment and its fading tail are halved.
    assert(audioQueueWrite(&output.queue, halfInput, 1728) == 1728);
    audioFill(&output, pcm, 864);
    audioFill(&output, pcm, 864);
    Java_com_limelight_binding_audio_AndroidAudioRenderer_nativeAudioSetLocalGain(NULL, NULL, handle, 0.5f);
    assert(audioLocalGainQ15(&output) == LOCAL_GAIN_UNITY_Q15 / 2u);
    audioFill(&output, pcm, 864);
    assert(allEqual(pcm, 480 * 2, 500) && pcm[863 * 2] == 367);
    assert(output.concealCount == 96);
    // Refill with zeros so recovery crossfade isolates the retained tail contribution.
    assert(audioQueueWrite(&output.queue, silentInput, 1728) == 1728);
    audioFill(&output, pcm, 864);
    assert(!output.concealing);
    assert(pcm[0] == 367 && pcm[1] == 367);
    assert(pcm[48 * 2] == 175 && pcm[48 * 2 + 1] == 175);
    assert(pcm[96 * 2] == 0 && pcm[96 * 2 + 1] == 0);
    audioFill(&output, pcm, 864); // drain remaining 864 frames from ring

    // 5) fade == 1 edge case with muted and attenuated gain.
    assert(audioQueueWrite(&output.queue, halfInput, 1728) == 1728);
    audioFill(&output, pcm, 864);
    audioFill(&output, pcm, 864);
    Java_com_limelight_binding_audio_AndroidAudioRenderer_nativeAudioSetLocalGain(NULL, NULL, handle, 1.0f);
    audioFill(&output, pcm, 864);
    assert(output.concealCount == 96);
    Java_com_limelight_binding_audio_AndroidAudioRenderer_nativeAudioSetLocalGain(NULL, NULL, handle, 0.5f);
    assert(audioQueueWrite(&output.queue, silentInput, 1728) == 1728);
    audioFill(&output, pcm, 1);
    assert(pcm[0] == 367 && pcm[1] == 367);

    // Also verify fade == 1 with muted gain (0.0f) emits silence without tail leak.
    audioFill(&output, pcm, 864);
    audioFill(&output, pcm, 863);
    Java_com_limelight_binding_audio_AndroidAudioRenderer_nativeAudioSetLocalGain(NULL, NULL, handle, 1.0f);
    audioFill(&output, pcm, 864);
    assert(output.concealCount == 96);
    Java_com_limelight_binding_audio_AndroidAudioRenderer_nativeAudioSetLocalGain(NULL, NULL, handle, 0.0f);
    assert(audioQueueWrite(&output.queue, silentInput, 1728) == 1728);
    audioFill(&output, pcm, 1);
    assert(pcm[0] == 0 && pcm[1] == 0);

    // 6) Invalid inputs (null handle, NaN, out-of-range) clamp/ignore safely.
    Java_com_limelight_binding_audio_AndroidAudioRenderer_nativeAudioSetLocalGain(NULL, NULL, 0, 0.0f);
    Java_com_limelight_binding_audio_AndroidAudioRenderer_nativeAudioSetLocalGain(NULL, NULL, handle, 0.5f);
    Java_com_limelight_binding_audio_AndroidAudioRenderer_nativeAudioSetLocalGain(NULL, NULL, handle, 0.0f / 0.0f);
    assert(audioLocalGainQ15(&output) == LOCAL_GAIN_UNITY_Q15 / 2u);
    Java_com_limelight_binding_audio_AndroidAudioRenderer_nativeAudioSetLocalGain(NULL, NULL, handle, -0.5f);
    assert(audioLocalGainQ15(&output) == 0u);
    Java_com_limelight_binding_audio_AndroidAudioRenderer_nativeAudioSetLocalGain(NULL, NULL, handle, 2.5f);
    assert(audioLocalGainQ15(&output) == LOCAL_GAIN_UNITY_Q15);
    assert(audioScaleSampleQ15(INT16_MIN, LOCAL_GAIN_UNITY_Q15 / 2u) == -16384);
    assert(audioScaleSampleQ15(INT16_MAX, LOCAL_GAIN_UNITY_Q15 - 1u) == 32766);
}

// H1 regression: muting while nonzero pre-mute PCM is already queued in the ring (during recovery
// from concealment, partial read + underrun, fade == 1, surround, or steady-state playback) must
// immediately emit all zeros and zero lastFrame while preserving queue/gap/starvation accounting.
static void mutedRecoveryAndSteadyStateSilenceQueuedAudio(void) {
    static AudioOutput output;
    static int16_t ring[16384 * 2], loudInput[1728 * 2], pcm[864 * 2];
    for (int i = 0; i < 1728 * 2; i++) loudInput[i] = 2000;

    memset(&output, 0, sizeof(output));
    audioQueueInit(&output.queue, ring, 16384, 1728);
    output.rate = 48000;
    output.conceal = fakeConceal;
    jlong handle = (jlong)(intptr_t)&output;
    concealCalls = 0;
    concealResult = -1;

    // 1) Concealment -> refill ring with nonzero pre-mute PCM (2000) -> mute -> recovery callback.
    assert(audioQueueWrite(&output.queue, loudInput, 1728) == 1728);
    audioFill(&output, pcm, 864);
    audioFill(&output, pcm, 864);
    assert(allEqual(pcm, 864 * 2, 2000));
    assert(output.lastFrame[0] == 2000 && output.lastFrame[1] == 2000);

    // Enter concealment while unmuted so both concealPcm tail and lastFrame are non-zero.
    audioFill(&output, pcm, 864);
    assert(output.concealing);
    assert(output.concealCount == 96);
    assert(allEqual(pcm, 480 * 2, 1000) && pcm[863 * 2] == 734);
    assert(output.lastFrame[0] == 734 && output.lastFrame[1] == 734);
    assert(atomic_load(&output.lateFrames) == 864);

    // Refill ring with amplitude 2000, then mute before the recovery callback runs.
    assert(audioQueueWrite(&output.queue, loudInput, 1728) == 1728);
    Java_com_limelight_binding_audio_AndroidAudioRenderer_nativeAudioSetLocalGain(NULL, NULL, handle, 0.0f);
    assert(audioLocalGainQ15(&output) == 0u);

    uint32_t readBefore = atomic_load(&output.queue.readFrames);
    uint32_t gapsBefore = atomic_load(&output.jitterGaps) + atomic_load(&output.stallGaps);
    audioFill(&output, pcm, 864);
    assert(!output.concealing);
    assert(output.concealCount == 0 && output.concealStart == 0);
    assert(atomic_load(&output.queue.readFrames) == readBefore + 864);
    assert(atomic_load(&output.jitterGaps) + atomic_load(&output.stallGaps) == gapsBefore + 1);
    assert(atomic_load(&output.lateFrames) == 0);
    for (uint32_t f = 0; f < 864; f++) {
        assert(pcm[f * 2] == 0 && pcm[f * 2 + 1] == 0);
    }
    assert(output.lastFrame[0] == 0 && output.lastFrame[1] == 0);

    // Second callback consumes the remaining 864 pre-mute frames silently too.
    audioFill(&output, pcm, 864);
    assert(atomic_load(&output.queue.readFrames) == readBefore + 1728);
    assert(allEqual(pcm, 864 * 2, 0));
    assert(output.lastFrame[0] == 0 && output.lastFrame[1] == 0);

    // 2) Steady-state playback: mute while pre-mute PCM is already queued -> instant silence on next callback.
    Java_com_limelight_binding_audio_AndroidAudioRenderer_nativeAudioSetLocalGain(NULL, NULL, handle, 1.0f);
    assert(audioQueueWrite(&output.queue, loudInput, 1728) == 1728);
    audioFill(&output, pcm, 864);
    assert(allEqual(pcm, 864 * 2, 2000));
    assert(output.lastFrame[0] == 2000 && output.lastFrame[1] == 2000);

    Java_com_limelight_binding_audio_AndroidAudioRenderer_nativeAudioSetLocalGain(NULL, NULL, handle, 0.0f);
    readBefore = atomic_load(&output.queue.readFrames);
    audioFill(&output, pcm, 864);
    assert(atomic_load(&output.queue.readFrames) == readBefore + 864);
    assert(allEqual(pcm, 864 * 2, 0));
    assert(output.lastFrame[0] == 0 && output.lastFrame[1] == 0);

    // 3) fade == 1 muted recovery with nonzero pre-mute PCM (2000) emits silence and zero lastFrame.
    Java_com_limelight_binding_audio_AndroidAudioRenderer_nativeAudioSetLocalGain(NULL, NULL, handle, 1.0f);
    audioFill(&output, pcm, 864);
    assert(output.concealing && output.concealCount == 96);
    assert(audioQueueWrite(&output.queue, loudInput, 1728) == 1728);
    Java_com_limelight_binding_audio_AndroidAudioRenderer_nativeAudioSetLocalGain(NULL, NULL, handle, 0.0f);
    audioFill(&output, pcm, 1);
    assert(!output.concealing && output.concealCount == 0);
    assert(pcm[0] == 0 && pcm[1] == 0);
    assert(output.lastFrame[0] == 0 && output.lastFrame[1] == 0);

    // 4) Partial-read (0 < played < frames) muted recovery with nonzero pre-mute PCM preserves starvation accounting.
    memset(&output, 0, sizeof(output));
    audioQueueInit(&output.queue, ring, 16384, 432);
    output.rate = 48000;
    output.conceal = fakeConceal;
    assert(audioQueueWrite(&output.queue, loudInput, 864) == 864);
    audioFill(&output, pcm, 864);
    assert(allEqual(pcm, 864 * 2, 2000));
    audioFill(&output, pcm, 864);
    assert(output.concealing);
    assert(audioQueueWrite(&output.queue, loudInput, 432) == 432);
    Java_com_limelight_binding_audio_AndroidAudioRenderer_nativeAudioSetLocalGain(NULL, NULL, handle, 0.0f);
    readBefore = atomic_load(&output.queue.readFrames);
    uint32_t underrunsBefore = atomic_load(&output.queue.underruns);
    audioFill(&output, pcm, 864);
    assert(output.concealing);
    assert(atomic_load(&output.queue.readFrames) == readBefore + 432);
    assert(atomic_load(&output.queue.underruns) == underrunsBefore + 1);
    assert(allEqual(pcm, 864 * 2, 0));
    assert(output.lastFrame[0] == 0 && output.lastFrame[1] == 0);

    // 5) Surround (6ch) muted recovery and steady-state playback silence all 6 channels.
    static int16_t surroundRing[4096 * 6], surroundLoud[1728 * 6], surroundPcm[864 * 6];
    for (int i = 0; i < 1728 * 6; i++) surroundLoud[i] = 2000;
    memset(&output, 0, sizeof(output));
    audioQueueInitChannels(&output.queue, surroundRing, 4096, 1728, 6);
    output.rate = 48000;
    assert(audioQueueWrite(&output.queue, surroundLoud, 1728) == 1728);
    audioFill(&output, surroundPcm, 864);
    audioFill(&output, surroundPcm, 864);
    audioFill(&output, surroundPcm, 864); // enter concealment
    assert(output.concealing);
    assert(audioQueueWrite(&output.queue, surroundLoud, 1728) == 1728);
    Java_com_limelight_binding_audio_AndroidAudioRenderer_nativeAudioSetLocalGain(NULL, NULL, handle, 0.0f);
    audioFill(&output, surroundPcm, 864);
    assert(!output.concealing);
    assert(allEqual(surroundPcm, 864 * 6, 0));
    for (int ch = 0; ch < 6; ch++) assert(output.lastFrame[ch] == 0);
}

static int32_t askedUsage, askedMode;
static int askedOpens;
static aaudio_result_t fakeBuilder(AAudioStreamBuilder** builder) { *builder = (AAudioStreamBuilder*)&askedOpens; return AAUDIO_OK; }
static aaudio_result_t fakeDelete(AAudioStreamBuilder* builder) { (void)builder; return AAUDIO_OK; }
static void ignoreInt(AAudioStreamBuilder* builder, int32_t value) { (void)builder; (void)value; }
static void ignoreData(AAudioStreamBuilder* builder, AAudioStream_dataCallback call, void* data) { (void)builder; (void)call; (void)data; }
static void ignoreError(AAudioStreamBuilder* builder, AAudioStream_errorCallback call, void* data) { (void)builder; (void)call; (void)data; }
static void fakeMode(AAudioStreamBuilder* builder, aaudio_performance_mode_t mode) { (void)builder; askedMode = mode; }
static void fakeUsage(AAudioStreamBuilder* builder, aaudio_usage_t usage) { (void)builder; askedUsage = usage; }
// No output here: what it was asked for is all this looks at.
static aaudio_result_t fakeOpen(AAudioStreamBuilder* builder, AAudioStream** stream) {
    (void)builder;
    (void)stream;
    askedOpens++;
    return -1;
}

static void loadFakeAAudioLibrary(void) {
    aaudioLibrary.AAudio_createStreamBuilder = fakeBuilder;
    aaudioLibrary.AAudioStreamBuilder_delete = fakeDelete;
    aaudioLibrary.AAudioStreamBuilder_setDirection = ignoreInt;
    aaudioLibrary.AAudioStreamBuilder_setSharingMode = ignoreInt;
    aaudioLibrary.AAudioStreamBuilder_setPerformanceMode = fakeMode;
    aaudioLibrary.AAudioStreamBuilder_setFormat = ignoreInt;
    aaudioLibrary.AAudioStreamBuilder_setChannelCount = ignoreInt;
    aaudioLibrary.AAudioStreamBuilder_setSampleRate = ignoreInt;
    aaudioLibrary.AAudioStreamBuilder_setDataCallback = ignoreData;
    aaudioLibrary.AAudioStreamBuilder_setErrorCallback = ignoreError;
    aaudioLibrary.AAudioStreamBuilder_openStream = fakeOpen;
    aaudioLibrary.setUsage = fakeUsage;
    aaudioLibrary.loaded = true;
}

static void opensAsAGameOrAsMediaBothWithLowLatency(void) {
    // Use the same once guard as nativeOpenAudio so a real Android library cannot replace the fake.
    pthread_once(&aaudioLibraryOnce, loadFakeAAudioLibrary);
    for (int media = 0; media < 2; media++) {
        askedUsage = askedMode = askedOpens = 0;
        assert(Java_com_limelight_binding_audio_AndroidAudioRenderer_nativeOpenAudio(NULL, NULL, 48000, 2, 3, 0, 0,
                JNI_FALSE, (jboolean)media) == 0);
        assert(askedOpens == 2);
        assert(askedUsage == (media ? AAUDIO_USAGE_MEDIA : AAUDIO_USAGE_GAME));
        assert(askedMode == AAUDIO_PERFORMANCE_MODE_LOW_LATENCY);
    }
    memset(&aaudioLibrary, 0, sizeof(aaudioLibrary));
}

static int channelConceal(int16_t* pcm, int frames, int layout) {
    for (int i = 0; i < frames * layout; i++) pcm[i] = (int16_t)(1440 * (1 + i % layout));
    return frames;
}

static void everyChannelFadesOutAndBack(void) {
    static AudioOutput output;
    static int16_t ring[1024 * 12], input[480 * 12], pcm[2880 * 12];
    const int layouts[] = {6, 8, 12, 2};
    for (size_t i = 0; i < sizeof(layouts) / sizeof(layouts[0]); i++) {
        int layout = layouts[i];
        memset(&output, 0, sizeof(output));
        audioQueueInitChannels(&output.queue, ring, 1024, 480, layout);
        output.rate = 48000;
        output.conceal = channelConceal;
        for (int j = 0; j < 480 * layout; j++) input[j] = 2000;
        assert(audioQueueWrite(&output.queue, input, 480) == 480);
        audioFill(&output, pcm, 480);
        // Non-integral 2.5 ms bursts cross both fade boundaries.
        for (int j = 0; j < 2880; j += 192) audioFill(&output, pcm + j * layout, 192);
        assert(atomic_load(&output.concealedFrames) == 1920);
        assert(atomic_load(&output.lateFrames) == 2880);
        for (int f = 0; f < 2880; f++) {
            int level = f < 480 ? 1440 : f < 1920 ? 1920 - f : 0;
            for (int ch = 0; ch < layout; ch++) assert(pcm[f * layout + ch] == level * (ch + 1));
        }
        assert(audioQueueWrite(&output.queue, input, 480) == 480);
        audioFill(&output, pcm, 480);
        // Return during the fade. The unused 96 frames must keep fading
        // through the handover, even for the height channels.
        audioFill(&output, pcm, 864);
        assert(audioQueueWrite(&output.queue, input, 480) == 480);
        audioFill(&output, pcm, 480);
        for (int ch = 0; ch < layout; ch++) {
            assert(pcm[ch] == 1056 * (ch + 1));
            assert(pcm[48 * layout + ch] == (2000 + 1008 * (ch + 1)) / 2);
            assert(pcm[95 * layout + ch] == (2000 * 95 + 961 * (ch + 1)) / 96);
            assert(pcm[96 * layout + ch] == 2000);
            assert(pcm[240 * layout + ch] == 2000);
        }

        // Whole 5 ms callbacks leave no unplayed tail. The first real
        // frame should continue from the last sample on every channel.
        for (int j = 0; j < 4; j++) audioFill(&output, pcm, 240);
        assert(output.concealCount == 0);
        for (int ch = 0; ch < layout; ch++) assert(pcm[239 * layout + ch] == 961 * (ch + 1));
        assert(audioQueueWrite(&output.queue, input, 480) == 480);
        audioFill(&output, pcm, 240);
        for (int ch = 0; ch < layout; ch++) {
            assert(pcm[ch] == 961 * (ch + 1));
            assert(pcm[120 * layout + ch] == (2000 + 961 * (ch + 1)) / 2);
            assert(pcm[239 * layout + ch] == (2000 * 239 + 961 * (ch + 1)) / 240);
        }
    }
}

static void lateLossIsSkippedBeforeDecodingOnlyWhenTheReserveWillRefill(void) {
    static AudioOutput output;
    static int16_t ring[1024 * 6], pcm[480 * 6];
    audioQueueInitChannels(&output.queue, ring, 1024, 480, 6);
    output.rate = 48000;
    output.conceal = channelConceal;
    output.played = true;
    audioFill(&output, pcm, 480);
    assert(atomic_load(&output.lateFrames) == 480);
    // A negative preflight must not make the ensuing real submit look like a burst.
    jlong handle = (jlong)(intptr_t)&output;
    assert(!Java_com_limelight_binding_audio_AndroidAudioRenderer_nativeAudioSkipLate(
            NULL, NULL, handle, 240, 240));
    assert(output.lastPacketNs == 0);
    assert(Java_com_limelight_binding_audio_AndroidAudioRenderer_nativeAudioSkipLate(
            NULL, NULL, handle, 240, 480));
    assert(atomic_load(&output.lateFrames) == 240);
    assert(atomic_load(&output.skippedFrames) == 240);
}

int main(void) {
    lateLossIsSkippedBeforeDecodingOnlyWhenTheReserveWillRefill();
    everyChannelFadesOutAndBack();
    directAttenuationRoundsLikeJavaAndPreservesInput();
    mutedDirectSurroundKeepsQueueTiming();
    AudioOutput output = {0};
    int16_t ring[4096 * 2], input[48000 * 2], pcm[192 * 2];
    for (int i = 0; i < 48000 * 2; i++) input[i] = (int16_t)(1 + i % 30000);
    audioQueueInit(&output.queue, ring, 4096, 384);
    output.AAudioStream_getFramesPerBurst = burst;
    output.AAudioStream_getBufferCapacityInFrames = capacity;
    output.AAudioStream_getBufferSizeInFrames = size;
    output.AAudioStream_getXRunCount = xruns;
    output.AAudioStream_getDeviceId = deviceId;
    output.AAudioStream_setBufferSizeInFrames = setSize;
    jlong handle = (jlong)(intptr_t)&output;
    const struct JNINativeInterface functions = {
        .NewIntArray = newStats,
        .SetIntArrayRegion = copyStats,
    };
    JNIEnv env = &functions;

    // Null stream handles must fail safely before stats/buffer calls touch AAudio callbacks.
    assert(Java_com_limelight_binding_audio_AndroidAudioRenderer_nativeAudioStats(&env, NULL, handle, JNI_FALSE) == NULL);
    playbackFeedback(&env);
    assert(Java_com_limelight_binding_audio_AndroidAudioRenderer_nativeAudioBuffer(NULL, NULL, handle, 768) == 0);
    output.stream = (AAudioStream*)&output;

    Java_com_limelight_binding_audio_AndroidAudioRenderer_nativeAudioStats(&env, NULL, handle, JNI_FALSE);
    assert(stats[1] == 4096);
    assert(stats[7] == 42);
    assert(stats[8] == 384);
    assert(stats[9] == 0 && stats[10] == 0);
    assert(stats[11] == 0 && stats[12] == 0);
    assert(stats[13] == 0);
    atomic_store(&output.jitterTargetFrames, 1440);
    // The device buffer and the jitter reserve are sized apart: a larger device buffer only adds latency.
    hardwareFrames = 192;
    assert(Java_com_limelight_binding_audio_AndroidAudioRenderer_nativeAudioBuffer(NULL, NULL, handle, 768) == 384);
    assert(hardwareFrames == 384);
    assert(atomic_load(&output.queue.targetFrames) == 384);
    assert(Java_com_limelight_binding_audio_AndroidAudioRenderer_nativeAudioReserve(NULL, NULL, handle, 768) == 768);
    assert(hardwareFrames == 384);
    assert(atomic_load(&output.queue.targetFrames) == 768);
    // The ring bounds the reserve, and a refused size keeps the current one.
    assert(Java_com_limelight_binding_audio_AndroidAudioRenderer_nativeAudioReserve(NULL, NULL, handle, 9000) == 4096);
    assert(Java_com_limelight_binding_audio_AndroidAudioRenderer_nativeAudioReserve(NULL, NULL, handle, 0) == 4096);
    assert(Java_com_limelight_binding_audio_AndroidAudioRenderer_nativeAudioReserve(NULL, NULL, handle, 768) == 768);
    Java_com_limelight_binding_audio_AndroidAudioRenderer_nativeAudioStats(&env, NULL, handle, JNI_FALSE);
    assert(stats[2] == 768);
    assert(stats[4] == 384);
    assert(stats[13] == 1440);
    assert(Java_com_limelight_binding_audio_AndroidAudioRenderer_nativeAudioQueued(NULL, NULL, handle) == 0);
    assert(audioQueueWrite(&output.queue, input, 500) == 500);
    assert(Java_com_limelight_binding_audio_AndroidAudioRenderer_nativeAudioQueued(NULL, NULL, handle) == 500);
    audioQueueRead(&output.queue, pcm, 192);
    assert(Java_com_limelight_binding_audio_AndroidAudioRenderer_nativeAudioQueued(NULL, NULL, handle) == 500);
    audioQueueRead(&output.queue, pcm, 192);
    audioQueueInit(&output.queue, ring, 4096, 768);

    uint32_t offered = 0, written = 0, played = 0;
    bool started = false;
    // Two 5 ms packets arrive together every 10 ms, with alternating 6 ms jitter.
    // The device's 8 ms capacity must not cap the independent network reserve.
    for (int ms = 0; ms < 1000; ms++) {
        if (ms % 20 == 2 || ms % 20 == 18) offered += 480;
        written += audioQueueWrite(&output.queue, input + written * 2, offered - written);
        if (ms % 4 == 0) {
            audioQueueRead(&output.queue, pcm, 192);
            if (started || output.queue.primed) {
                started = true;
                assert(memcmp(pcm, input + played * 2, sizeof(pcm)) == 0);
                played += 192;
            }
        }
    }
    assert(played > 47000);
    assert(atomic_load(&output.queue.underruns) == 0);
    stallsAreConcealedAndTheirPacketsSkipped();
    gapsAreJitterOrStalls();
    smallBurstsCoverRepeatedGaps();
    writesComeOverInPieces();
    surroundWritesAndFadesKeepEveryChannel();
    stallsAreToldApartFromStoppedStreams();
    anAbortEndsAWriteWaitingOnAFullRing();
    writesPastTargetFramesAndCopyShortsWithoutPinning();
    directSubmitWritesAndPacksQueuedAndEcho();
    directSubmitLateSkipDropAndBoundaries();
    directSubmitDriftTrimMatchesPolicy();
    directSubmitStatusAndSafety();
    arraySubmitUsesSharedPrecheckAndWrites();
    directAndArraySubmitShareDriftHistory();
    arraySubmitResetsSharedDriftHistory();
    echoOutputMsHighBitPacksUnsigned();
    mutedAndAttenuatedConcealmentRespectsLocalGain();
    mutedRecoveryAndSteadyStateSilenceQueuedAudio();
    opensAsAGameOrAsMediaBothWithLowLatency();
    puts("AAudio output tests passed");
    return 0;
}

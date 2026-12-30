package com.limelight.binding.audio;

import android.app.Application;
import android.content.Context;
import android.content.ContextWrapper;
import android.media.AudioAttributes;
import android.media.AudioDeviceInfo;
import android.media.AudioFormat;
import android.media.AudioManager;
import android.media.AudioRouting;
import android.media.AudioTrack;
import android.os.Handler;

import com.limelight.computers.HostSoundMemory;

import org.junit.Test;
import org.junit.runner.RunWith;
import org.robolectric.RobolectricTestRunner;
import org.robolectric.RuntimeEnvironment;
import org.robolectric.Shadows;
import org.robolectric.annotation.Config;
import org.robolectric.shadows.AudioDeviceInfoBuilder;
import org.robolectric.util.ReflectionHelpers;

import java.util.ArrayList;
import java.util.List;

import static org.junit.Assert.*;

/**
 * Unit tests for {@link AndroidAudioRenderer} AudioTrack setup, equalizer session reattachment,
 * surround buffer floors, route diagnostics, and AC3/E-AC3 passthrough playback.
 */
@RunWith(RobolectricTestRunner.class)
@Config(sdk = 29, application = Application.class,
        shadows = com.limelight.PcViewLifecycleTest.NoNativeMoonBridge.class,
        instrumentedPackages = "com.limelight.nvstream.jni")
public class AndroidAudioOutputTest {
    // A real renderer whose output can be made to refuse new tracks, as during a route change.
    private static final class UnavailableOutput extends AndroidAudioRenderer {
        int refusedTracks;
        int rateReads, rate = 44100, routedType = -1, pendingMs;
        int perfMode = AudioBufferPolicy.PERF_NONE, burst = 192;
        long now = 1000;
        int[][] attached = new int[0][];

        @Override int nativeOutputRate() {
            rateReads++;
            return rate;
        }

        @Override int refreshTrackRoute(int[][] outputs) {
            return routedType;
        }

        @Override int[][] attachedOutputs() {
            return attached;
        }

        int measuredLatencyMs;

        @Override int measuredLatencyMillis() {
            return measuredLatencyMs;
        }

        // Thrown once a track exists, as when the framework fails it before it plays.
        RuntimeException trackFailure;

        @Override int trackPerformanceMode() {
            if (trackFailure != null) throw trackFailure;
            return perfMode;
        }

        @Override int outputFramesPerBuffer() {
            return burst;
        }

        @Override int pendingAudioMs() {
            return pendingMs;
        }

        // The framework minimum in bytes; negative asks the platform.
        int minBytes = -1;
        boolean passthroughPcm;

        @Override int minBufferBytes() {
            return minBytes >= 0 ? minBytes : super.minBufferBytes();
        }

        @Override boolean isPassthroughPcm() {
            return passthroughPcm;
        }

        @Override long uptimeMillis() {
            return now;
        }

        UnavailableOutput(Context context) {
            super(context, true, null);
        }

        @Override AudioTrack createAudioTrack(int channelConfig, int sampleRate, int bufferSize, boolean lowLatency) {
            if (refusedTracks > 0) {
                refusedTracks--;
                throw new UnsupportedOperationException("No audio output available");
            }
            return super.createAudioTrack(channelConfig, sampleRate, bufferSize, lowLatency);
        }
    }

    private static String audioReport() {
        return ReflectionHelpers.getStaticField(com.limelight.utils.ProblemReport.class, "audioDiagnostics");
    }

    private static final com.limelight.nvstream.jni.MoonBridge.AudioConfiguration STEREO =
            new com.limelight.nvstream.jni.MoonBridge.AudioConfiguration(2, 0x3);

    @Test public void equalizersReattachAfterARecreationThatFirstFailed() {
        List<String> effectSessions = new ArrayList<>();
        Context context = new ContextWrapper(RuntimeEnvironment.getApplication()) {
            @Override public void sendBroadcast(android.content.Intent intent) {
                effectSessions.add(intent.getAction().endsWith("OPEN_AUDIO_EFFECT_CONTROL_SESSION") ? "open" : "close");
            }
        };
        UnavailableOutput renderer = new UnavailableOutput(context);
        assertEquals(0, renderer.setup(new com.limelight.nvstream.jni.MoonBridge.AudioConfiguration(2, 0x3), 48000, 240));
        renderer.start();
        assertEquals(List.of("open"), effectSessions);

        // The output is gone: every attempt to build a new track fails, so audio stays down for now.
        renderer.refusedTracks = Integer.MAX_VALUE;
        assertFalse(renderer.recreateAudioTrack());
        assertEquals(List.of("open", "close"), effectSessions);
        // A second later the output is back.
        renderer.refusedTracks = 0;
        assertTrue(renderer.recreateAudioTrack());
        assertEquals("The equalizer session must follow the replacement track",
                List.of("open", "close", "open"), effectSessions);

        // A stopped stream must decline recovery altogether, including the effects session.
        renderer.stop();
        int readsAtStop = renderer.rateReads;
        assertFalse(renderer.recreateAudioTrack());
        assertEquals(readsAtStop, renderer.rateReads);
        assertEquals(List.of("open", "close", "open", "close"), effectSessions);
        renderer.cleanup();
    }

    @Test public void noTrackLeavesNoReserveForTheLateBound() {
        UnavailableOutput renderer = new UnavailableOutput(RuntimeEnvironment.getApplication());
        assertEquals(0, renderer.setup(STEREO, 48000, 240));
        assertTrue((int) ReflectionHelpers.getField(renderer, "reserveFrames") > 0);
        // Every track is built and sized, then fails before it plays: the reserve it was given goes too.
        renderer.trackFailure = new IllegalStateException("track died");
        assertFalse(renderer.recreateAudioTrack());
        assertEquals(0, (int) ReflectionHelpers.getField(renderer, "reserveFrames"));
        renderer.cleanup();
    }

    @Test public void reportReadsTheNativeRateOnceAndFollowsTheRecreatedOutput() {
        UnavailableOutput renderer = new UnavailableOutput(RuntimeEnvironment.getApplication());
        renderer.routedType = AudioDeviceInfo.TYPE_BLUETOOTH_A2DP;
        renderer.attached = new int[][] {{1, AudioDeviceInfo.TYPE_BUILTIN_SPEAKER}, {7, AudioDeviceInfo.TYPE_BLUETOOTH_A2DP}};
        assertEquals(0, renderer.setup(STEREO, 48000, 240));
        // One read for the AAudio decision, reused by the track; reports must not ask again.
        assertEquals(1, renderer.rateReads);
        for (int i = 0; i < 3; i++) renderer.outputDetails();
        assertEquals(1, renderer.rateReads);
        assertTrue(audioReport(), audioReport().contains("nativeRate=44100"));
        assertTrue(audioReport(), audioReport().contains("route=bluetooth-a2dp"));
        assertFalse("only the routed device is named", audioReport().contains("speaker"));

        // The output moved and the track was rebuilt: both values are read again.
        renderer.rate = 48000;
        renderer.routedType = AudioDeviceInfo.TYPE_BUILTIN_SPEAKER;
        assertTrue(renderer.recreateAudioTrack());
        assertEquals(2, renderer.rateReads);
        assertTrue(audioReport(), audioReport().contains("nativeRate=48000"));
        assertTrue(audioReport(), audioReport().contains("route=speaker"));
        renderer.cleanup();
    }

    @Test public void reportNamesTheGrantedPathAndTheBufferFloor() {
        // #15: the fast path was denied, so the track runs on the normal mixer at the framework minimum.
        UnavailableOutput renderer = new UnavailableOutput(RuntimeEnvironment.getApplication());
        renderer.rate = 48000;
        int minFrames = AudioTrack.getMinBufferSize(48000, android.media.AudioFormat.CHANNEL_OUT_STEREO,
                android.media.AudioFormat.ENCODING_PCM_16BIT) / 4;
        assertEquals(0, renderer.setup(STEREO, 48000, 240));
        assertTrue(audioReport(), audioReport().contains("perfMode=none"));
        assertTrue(audioReport(), audioReport().contains("outputBurst=192"));
        assertTrue(audioReport(), audioReport().contains("minBufferFrames=" + minFrames));
        assertTrue(audioReport(), audioReport().contains("floorFrames=" + Math.max(480, minFrames)));
        renderer.cleanup();

        // A granted fast path keeps the two-packet floor.
        renderer = new UnavailableOutput(RuntimeEnvironment.getApplication());
        renderer.rate = 48000;
        renderer.perfMode = AudioBufferPolicy.PERF_LOW_LATENCY;
        assertEquals(0, renderer.setup(STEREO, 48000, 240));
        assertTrue(audioReport(), audioReport().contains("perfMode=lowLatency"));
        assertTrue(audioReport(), audioReport().contains("floorFrames=480"));
        renderer.cleanup();
    }

    // With effects on (or before Android 12L), surround takes AudioTrack. Multichannel tracks never
    // request PERFORMANCE_MODE_LOW_LATENCY, allocate at max(bufferSize, minBufferBytes) aligned to
    // frame size without inflating capacity, and never shrink below capacity via setBufferSizeInFrames().
    @Test public void surroundTracksRefusedTheFastPathKeepTheirMinimumAndSizeBytesPerChannel() {
        int[][] layouts = {{6, 0x3F}, {8, 0x63F}};
        for (int[] layout : layouts) {
            int channels = layout[0];
            UnavailableOutput renderer = new UnavailableOutput(RuntimeEnvironment.getApplication());
            renderer.rate = 48000;
            renderer.minBytes = 3844 * channels * 2;
            assertEquals(0, renderer.setup(new com.limelight.nvstream.jni.MoonBridge.AudioConfiguration(channels, layout[1]),
                    48000, 240));
            String report = audioReport();
            assertTrue(report, report.contains("channels=" + channels + ","));
            assertTrue(report, report.contains("bufferBytes=" + 3844 * channels * 2 + ","));
            assertTrue(report, report.contains("lowLatency=false"));
            assertTrue(report, report.contains("perfMode=none"));
            assertTrue(report, report.contains("minBufferFrames=3844"));
            assertTrue(report, report.contains("floorFrames=3844"));
            assertTrue(report, report.contains("nativeRate=48000"));
            assertNull("multichannel tracks disable dynamic buffer shrinking",
                    ReflectionHelpers.getField(renderer, "bufferPolicy"));

            renderer.cleanup();
        }
    }

    private static final class RecordingTrack extends AudioTrack {
        final int capacityFrames;
        int setBufferSizeCalls;
        int bufferFrames, startThreshold, underruns;
        boolean refusesSize;
        int playbackHead;
        int writes, plays;
        Runnable duringWrite, duringHeadRead;
        Integer writeResult;
        AudioDeviceInfo routed;
        boolean acceptBeforePlay;
        boolean routeReadFails;
        AudioRouting.OnRoutingChangedListener listener;
        final List<AudioDeviceInfo> requests = new ArrayList<>();

        @Override public AudioDeviceInfo getRoutedDevice() {
            if (routeReadFails) throw new IllegalStateException("no route information");
            return routed;
        }

        @Override public void play() {
            plays++;
            super.play();
        }

        @Override public void addOnRoutingChangedListener(AudioRouting.OnRoutingChangedListener change, Handler handler) {
            assertNull(listener);
            listener = change;
        }

        @Override public void removeOnRoutingChangedListener(AudioRouting.OnRoutingChangedListener change) {
            assertSame(listener, change);
            listener = null;
        }

        @Override public boolean setPreferredDevice(AudioDeviceInfo device) {
            requests.add(device);
            // A request before play() can fail. The test controls when the route actually changes.
            return acceptBeforePlay || getPlayState() == PLAYSTATE_PLAYING;
        }

        RecordingTrack(int channelConfig, int sampleRate, int bufferBytes, int channels) {
            super(AudioOutputSupport.pcmAttributes(false, false, false),
                    new AudioFormat.Builder()
                            .setEncoding(AudioFormat.ENCODING_PCM_16BIT)
                            .setSampleRate(sampleRate)
                            .setChannelMask(channelConfig)
                            .build(),
                    bufferBytes,
                    AudioTrack.MODE_STREAM,
                    AudioManager.AUDIO_SESSION_ID_GENERATE);
            this.capacityFrames = bufferFrames = bufferBytes / (channels * 2);
        }

        @Override public int setBufferSizeInFrames(int bufferSizeInFrames) {
            setBufferSizeCalls++;
            if (refusesSize) return AudioTrack.ERROR_INVALID_OPERATION;
            return bufferFrames = bufferSizeInFrames;
        }

        @Override public int setStartThresholdInFrames(int startThresholdInFrames) {
            return startThreshold = startThresholdInFrames;
        }

        @Override public int getBufferSizeInFrames() {
            return bufferFrames;
        }

        @Override public int getBufferCapacityInFrames() {
            return capacityFrames;
        }

        @Override public int getPlaybackHeadPosition() {
            if (duringHeadRead != null) duringHeadRead.run();
            return playbackHead;
        }

        @Override public int getUnderrunCount() {
            return underruns;
        }

        @Override public int write(short[] audioData, int offsetInShorts, int sizeInShorts) {
            writes++;
            if (duringWrite != null) duringWrite.run();
            return writeResult == null ? sizeInShorts : writeResult;
        }
    }

    private static final class MultichannelProbeRenderer extends AndroidAudioRenderer {
        final List<Boolean> requestedLowLatency = new ArrayList<>();
        final List<Integer> requestedBufferBytes = new ArrayList<>();
        final List<RecordingTrack> createdTracks = new ArrayList<>();
        int rate = 48000;
        int minBytes = 3844 * 6 * 2;
        int burst = 864;
        int pendingMs;
        long now = 1000;
        int recreations;
        boolean refusesSize;
        boolean abortDuringCreate;
        boolean acceptBeforePlay;
        int perfMode = AudioBufferPolicy.PERF_LOW_LATENCY;
        int eligibility = -1, probes;
        AudioDeviceInfo routeAtPlay;
        Runnable duringProbe;

        AudioDeviceInfo output;
        int[][] attached;

        MultichannelProbeRenderer(Context context) {
            this(context, "auto");
        }

        MultichannelProbeRenderer(Context context, String preference) {
            super(context, false, null, preference);
        }

        @Override AudioDeviceInfo preferredOutputDevice() {
            return output != null ? output : super.preferredOutputDevice();
        }

        @Override int[][] attachedOutputs() {
            if (attached != null) return attached;
            return output == null ? super.attachedOutputs() : new int[][] {{output.getId(), output.getType()}};
        }

        void playSecond() {
            now += 1000;
            createdTracks.get(createdTracks.size() - 1).playbackHead += 240;
            playDecodedAudio(new short[240 * channels], 240 * channels);
        }

        // The channels AAudio was asked for, each time; it has no output here, so a track plays.
        final List<Integer> nativeOpens = new ArrayList<>();

        @Override long openNativeStream(int preferredId) {
            nativeOpens.add(channels);
            return 0;
        }

        @Override int nativeOutputRate() { return rate; }
        @Override int minBufferBytes() { return minBytes; }
        @Override int outputFramesPerBuffer() { return burst; }
        @Override int pendingAudioMs() { return pendingMs; }
        @Override long uptimeMillis() { return now; }
        @Override int trackPerformanceMode() { return perfMode; }

        @Override int directEligibility(AudioTrack track) {
            assertSame(createdTracks.get(createdTracks.size() - 1), track);
            probes++;
            if (duringProbe != null) duringProbe.run();
            return eligibility;
        }

        @Override AudioTrack createAudioTrack(int channelConfig, int sampleRate, int bufferSize, boolean lowLatency) {
            if (!createdTracks.isEmpty()) {
                assertEquals("release the old track before opening another",
                        AudioTrack.STATE_UNINITIALIZED, createdTracks.get(createdTracks.size() - 1).getState());
            }
            requestedLowLatency.add(lowLatency);
            requestedBufferBytes.add(bufferSize);
            RecordingTrack created = new RecordingTrack(channelConfig, sampleRate, bufferSize, channels);
            created.routed = routeAtPlay;
            created.acceptBeforePlay = acceptBeforePlay;
            created.refusesSize = refusesSize;
            createdTracks.add(created);
            if (abortDuringCreate) abortPlayback();
            return created;
        }

        @Override boolean recreateAudioTrack() {
            recreations++;
            return super.recreateAudioTrack();
        }
    }

    private static AudioDeviceInfo output(int type, int id) {
        AudioDeviceInfo device = AudioDeviceInfoBuilder.newBuilder().setType(type).build();
        Object port = ReflectionHelpers.getField(device, "mPort");
        ReflectionHelpers.setField(port, "mName", "Test output");
        ReflectionHelpers.setField(ReflectionHelpers.getField(port, "mHandle"), "mId", id);
        ReflectionHelpers.setField(port, "mChannelMasks", new int[]{AudioFormat.CHANNEL_OUT_5POINT1});
        ReflectionHelpers.setField(port, "mChannelIndexMasks", new int[0]);
        return device;
    }

    @Test public void hdmiSurroundFollowsAReplacedOutputOnThePlayingTrack() {
        MultichannelProbeRenderer renderer = new MultichannelProbeRenderer(RuntimeEnvironment.getApplication(), "hdmi");
        AudioDeviceInfo first = output(AudioDeviceInfo.TYPE_HDMI, 12);
        AudioDeviceInfo second = output(AudioDeviceInfo.TYPE_HDMI, 15);
        renderer.output = first;
        assertEquals(0, renderer.setup(SURROUND_51, 48000, 240));
        RecordingTrack track = renderer.createdTracks.get(0);
        track.routed = first;
        renderer.playSecond();
        assertEquals(List.of(first), track.requests);
        renderer.output = second;
        renderer.playSecond();
        assertEquals(List.of(first, second), track.requests);
        renderer.playSecond();
        track.routed = second;
        for (int i = 0; i < 10; i++) renderer.playSecond();
        assertEquals(List.of(first, second), track.requests);
        assertEquals(1, renderer.createdTracks.size());
        assertEquals(0, renderer.recreations);
        assertTrue(audioReport(), audioReport().contains("route=hdmi"));
        assertTrue(audioReport(), audioReport().contains("outputListedMaxChannels=6"));
        renderer.cleanup();
    }

    /**
     * Rubylight#394: the display mode switch at stream start drops HDMI for a moment. Android moves the
     * track to its stereo mixer and leaves it there when HDMI is back with a new ID, so the track has to
     * ask for the new device, whether HDMI came back before the next check or the speaker showed first.
     */
    @Test @Config(sdk = 30)
    public void explicitHdmiAsksForTheDeviceAndroidAlreadyMovedTheTrackTo() {
        // #394 log 3, in ms: first game route, mode switch, HDMI replacement, whether a speaker intervened.
        for (int[] timeline : new int[][] {
                {3, 1239, 2262, 0}, {2, 643, 1423, 1},
                {5, 538, 538, 0}, {5, 1956, 2376, 1}}) {
            MultichannelProbeRenderer renderer = new MultichannelProbeRenderer(RuntimeEnvironment.getApplication(), "hdmi");
            AudioDeviceInfo first = output(AudioDeviceInfo.TYPE_HDMI, 12);
            AudioDeviceInfo second = output(AudioDeviceInfo.TYPE_HDMI, 15);
            renderer.output = renderer.routeAtPlay = first;
            renderer.acceptBeforePlay = true;
            renderer.eligibility = 1;
            renderer.now = timeline[0];
            renderer.noteVideoMode(20);
            assertEquals(0, renderer.setup(SURROUND_51, 48000, 240));
            RecordingTrack track = renderer.createdTracks.get(0);
            renderer.now = timeline[1];
            renderer.noteVideoMode(17);
            if (timeline[3] != 0) {
                track.routed = output(AudioDeviceInfo.TYPE_BUILTIN_SPEAKER, 2);
                renderer.attached = new int[][] {{2, AudioDeviceInfo.TYPE_BUILTIN_SPEAKER}};
            }
            if (timeline[1] < timeline[2]) {
                renderer.refreshRoute(-1);
                assertEquals(List.of(first), track.requests);
            }
            renderer.now = timeline[2];
            renderer.attached = null;
            renderer.output = track.routed = second;
            renderer.refreshRoute(-1);
            assertEquals("at ms=" + timeline[2], List.of(first, second), track.requests);
            for (int i = 0; i < 12; i++) renderer.playSecond();
            assertEquals("asked once for each device", List.of(first, second), track.requests);
            assertEquals(0, renderer.recreations);
            renderer.cleanup();
        }
        String report = com.limelight.LimeLog.getRedactedLog();
        assertTrue(report, report.contains("replaced=true"));
        assertTrue(report, report.contains("request=follow-accepted"));
    }

    @Test @Config(sdk = 30)
    public void automaticReopensOnceOnTheHdmiDeviceAndroidAlreadyMovedTheTrackTo() {
        for (int eligibility = -1; eligibility <= 1; eligibility++) {
            MultichannelProbeRenderer renderer = automaticHdmi(eligibility);
            assertEquals(0, renderer.setup(SURROUND_51, 48000, 240));
            RecordingTrack first = renderer.createdTracks.get(0);
            renderer.playSecond();
            renderer.routeAtPlay = first.routed = output(AudioDeviceInfo.TYPE_HDMI, 17);
            renderer.attached = new int[][] {{17, AudioDeviceInfo.TYPE_HDMI}};
            renderer.playSecond();
            assertEquals("one look can still be the handoff", 0, renderer.recreations);
            for (int i = 0; i < 12; i++) renderer.playSecond();
            // Only where Android says this format can play directly is there anything to win.
            assertEquals("eligibility=" + eligibility, eligibility == 1 ? 1 : 0, renderer.recreations);
            assertTrue("the default route stays Android's", first.requests.isEmpty());
            renderer.cleanup();
        }
        String report = com.limelight.LimeLog.getRedactedLog();
        assertTrue(report, report.contains("Surround route: reopen=hdmi-replaced success=true"));
    }

    @Test public void rejectedHdmiRequestGetsOneRetryAfterPlaybackAndChecksEnd() {
        MultichannelProbeRenderer renderer = new MultichannelProbeRenderer(RuntimeEnvironment.getApplication(), "hdmi");
        renderer.output = output(AudioDeviceInfo.TYPE_HDMI, 12);
        assertEquals(0, renderer.setup(SURROUND_51, 48000, 240));
        RecordingTrack track = renderer.createdTracks.get(0);
        for (int i = 0; i < 10; i++) renderer.playSecond();
        assertEquals(List.of(renderer.output, renderer.output), track.requests);
        renderer.output = output(AudioDeviceInfo.TYPE_HDMI, 20);
        renderer.playSecond();
        assertEquals(2, track.requests.size());
        renderer.cleanup();
    }

    @Test public void acceptedHdmiPreferenceIsNotReappliedWhenTheRouteIsUnresolved() {
        MultichannelProbeRenderer renderer = new MultichannelProbeRenderer(RuntimeEnvironment.getApplication(), "hdmi");
        renderer.output = output(AudioDeviceInfo.TYPE_HDMI, 12);
        renderer.acceptBeforePlay = true;
        assertEquals(0, renderer.setup(SURROUND_51, 48000, 240));
        RecordingTrack track = renderer.createdTracks.get(0);
        for (int i = 0; i < 10; i++) renderer.playSecond();
        assertEquals(List.of(renderer.output), track.requests);
        assertEquals(0, renderer.recreations);
        renderer.cleanup();
    }

    @Test public void automaticReopensOnceAfterAConfirmedStaleHdmiWithoutPinning() {
        MultichannelProbeRenderer renderer = new MultichannelProbeRenderer(RuntimeEnvironment.getApplication());
        renderer.attached = new int[][] {{12, AudioDeviceInfo.TYPE_HDMI}};
        assertEquals(0, renderer.setup(SURROUND_51, 48000, 240));
        RecordingTrack track = renderer.createdTracks.get(0);
        track.routed = output(AudioDeviceInfo.TYPE_HDMI, 12);
        renderer.playSecond();
        renderer.attached = new int[][] {{17, AudioDeviceInfo.TYPE_HDMI}};
        track.routed = null;
        track.routeReadFails = true;
        renderer.playSecond();
        renderer.playSecond();
        assertEquals(0, renderer.recreations);
        track.routeReadFails = false;
        renderer.playSecond();
        assertEquals(0, renderer.recreations);
        assertTrue("setting the default again cannot invalidate an unpinned track", track.requests.isEmpty());
        renderer.playSecond();
        assertEquals(1, renderer.recreations);
        RecordingTrack replacement = renderer.createdTracks.get(1);
        assertEquals(AudioTrack.STATE_UNINITIALIZED, track.getState());
        assertEquals(track.getChannelConfiguration(), replacement.getChannelConfiguration());
        assertEquals(6, replacement.getChannelCount());
        replacement.routed = output(AudioDeviceInfo.TYPE_HDMI, 17);
        renderer.playSecond();
        renderer.attached = new int[][] {{19, AudioDeviceInfo.TYPE_HDMI}};
        for (int i = 0; i < 10; i++) renderer.playSecond();
        assertEquals(1, renderer.recreations);
        assertTrue(replacement.requests.isEmpty());
        renderer.cleanup();
    }

    @Test public void lateRouteEventFollowsExplicitHdmiAndCannotOutliveTheTrack() {
        MultichannelProbeRenderer renderer = new MultichannelProbeRenderer(RuntimeEnvironment.getApplication(), "hdmi");
        renderer.output = output(AudioDeviceInfo.TYPE_HDMI, 12);
        assertEquals(0, renderer.setup(SURROUND_51, 48000, 240));
        RecordingTrack track = renderer.createdTracks.get(0);
        track.routed = renderer.output;
        for (int i = 0; i < 10; i++) renderer.playSecond();
        AudioRouting.OnRoutingChangedListener listener = track.listener;
        assertNotNull(listener);
        renderer.output = output(AudioDeviceInfo.TYPE_HDMI_ARC, 16);
        listener.onRoutingChanged(track);
        assertEquals("the callback must not touch the live track", 1, track.requests.size());
        for (int i = 0; i < 8; i++) renderer.playSecond();
        assertEquals(2, track.requests.size());
        assertSame(renderer.output, track.requests.get(1));
        assertEquals(0, renderer.recreations);
        renderer.stop();
        assertNull(track.listener);
        listener.onRoutingChanged(track);
        renderer.playSecond();
        assertEquals(2, track.requests.size());
        renderer.cleanup();
    }

    private static MultichannelProbeRenderer automaticHdmi(int eligibility) {
        MultichannelProbeRenderer renderer = new MultichannelProbeRenderer(RuntimeEnvironment.getApplication());
        renderer.routeAtPlay = output(AudioDeviceInfo.TYPE_HDMI, 12789);
        ReflectionHelpers.setField(ReflectionHelpers.getField(renderer.routeAtPlay, "mPort"),
                "mChannelMasks", new int[]{AudioFormat.CHANNEL_OUT_7POINT1_SURROUND});
        renderer.attached = new int[][] {{12789, AudioDeviceInfo.TYPE_HDMI}};
        renderer.perfMode = AudioBufferPolicy.PERF_NONE;
        renderer.burst = 256;
        renderer.eligibility = eligibility;
        renderer.noteVideoMode(10);
        return renderer;
    }

    private static void replaceHdmi(MultichannelProbeRenderer renderer, int id) {
        RecordingTrack track = renderer.createdTracks.get(renderer.createdTracks.size() - 1);
        renderer.routeAtPlay = track.routed = output(AudioDeviceInfo.TYPE_HDMI, id);
        renderer.attached = new int[][] {{id, AudioDeviceInfo.TYPE_HDMI}};
        track.listener.onRoutingChanged(track);
    }

    @Test @Config(sdk = 30)
    public void automaticRecoversOncePerModeThreeSecondsApartWithAStreamLimit() {
        MultichannelProbeRenderer renderer = automaticHdmi(1);
        assertEquals(0, renderer.setup(SURROUND_51, 48000, 240));
        for (int i = 0; i < 6; i++) {
            renderer.noteVideoMode(11 + i);
            replaceHdmi(renderer, 100 + i);
            renderer.playSecond();
            assertEquals(Math.min(i, 4), renderer.recreations);
            renderer.playSecond();
            if (i == 1) assertEquals("only two seconds since the first reopen", 1, renderer.recreations);
            if (i > 0) renderer.playSecond();
            assertEquals(Math.min(i + 1, 4), renderer.recreations);
        }
        renderer.cleanup();
    }

    @Test @Config(sdk = 30)
    public void aMissingFirstRouteDoesNotHideTheSwitchOrCauseRepeatedReopens() {
        MultichannelProbeRenderer renderer = automaticHdmi(1);
        // #394, third start: by 538 ms HDMI has already returned under a new ID, playback head zero.
        // If the 5 ms route query was inconclusive, only the attached device identifies the old ID.
        renderer.routeAtPlay = null;
        assertEquals(0, renderer.setup(SURROUND_51, 48000, 240));
        renderer.noteVideoMode(11);
        replaceHdmi(renderer, 17);
        renderer.playSecond();
        assertEquals(0, renderer.recreations);
        renderer.playSecond();
        assertEquals(1, renderer.recreations);
        replaceHdmi(renderer, 19);
        for (int i = 0; i < 8; i++) renderer.playSecond();
        assertEquals(1, renderer.recreations);
        renderer.cleanup();
    }

    @Test @Config(sdk = 30)
    public void automaticDoesNotGuessWhenSeveralSinksWereAttachedAtStartup() {
        MultichannelProbeRenderer renderer = automaticHdmi(1);
        renderer.routeAtPlay = null;
        renderer.attached = new int[][] {{12, AudioDeviceInfo.TYPE_HDMI}, {18, AudioDeviceInfo.TYPE_HDMI_ARC}};
        assertEquals(0, renderer.setup(SURROUND_51, 48000, 240));
        renderer.noteVideoMode(11);
        replaceHdmi(renderer, 17);
        for (int i = 0; i < 10; i++) renderer.playSecond();
        assertEquals(0, renderer.recreations);
        renderer.cleanup();
    }

    @Test @Config(sdk = 30)
    public void automaticWaitsForTwoPositiveAnswersWhenAnAvrWakesLate() {
        MultichannelProbeRenderer renderer = automaticHdmi(1);
        assertEquals(0, renderer.setup(SURROUND_51, 48000, 240));
        for (int i = 0; i < 10; i++) renderer.playSecond();
        renderer.noteVideoMode(11);
        replaceHdmi(renderer, 17);
        renderer.eligibility = 0;
        for (int i = 0; i < 5; i++) renderer.playSecond();
        renderer.eligibility = 1;
        renderer.playSecond();
        assertEquals(0, renderer.recreations);
        renderer.playSecond();
        assertEquals(1, renderer.recreations);
        renderer.cleanup();
    }

    @Test @Config(sdk = 30)
    public void explicitHdmiWaitsForAWakingReceiverBeforeRenewingTheRequest() {
        explicitHdmiAfterSwitch(true);
    }

    @Test @Config(sdk = 30)
    public void explicitHdmiStillAsksOnceWhenDirectPcmNeverAppears() {
        explicitHdmiAfterSwitch(false);
    }

    private void explicitHdmiAfterSwitch(boolean wakes) {
        MultichannelProbeRenderer renderer = new MultichannelProbeRenderer(RuntimeEnvironment.getApplication(), "hdmi");
        AudioDeviceInfo first = output(AudioDeviceInfo.TYPE_HDMI, 12);
        renderer.output = renderer.routeAtPlay = first;
        renderer.acceptBeforePlay = true;
        renderer.eligibility = 1;
        renderer.noteVideoMode(20);
        assertEquals(0, renderer.setup(SURROUND_51, 48000, 240));
        RecordingTrack track = renderer.createdTracks.get(0);
        renderer.noteVideoMode(17);
        replaceHdmi(renderer, 15);
        renderer.output = renderer.routeAtPlay;
        renderer.eligibility = 0;
        renderer.playSecond();
        assertEquals(List.of(first), track.requests);
        if (wakes) {
            renderer.eligibility = 1;
            renderer.playSecond();
        } else {
            for (int i = 1; i < 6; i++) renderer.playSecond();
            assertEquals(List.of(first), track.requests);
            renderer.playSecond();
        }
        assertEquals(List.of(first, renderer.output), track.requests);
        for (int i = 7; i < 12; i++) renderer.playSecond();
        assertEquals(List.of(first, renderer.output), track.requests);
        assertEquals(0, renderer.recreations);
        renderer.cleanup();
    }

    @Test @Config(sdk = 30)
    public void directPcmBecomingAvailableAfterAModeSwitchReopensOnceWithTheSameMask() {
        for (int channels : new int[]{6, 8}) {
            MultichannelProbeRenderer renderer = automaticHdmi(0);
            renderer.minBytes = 1540 * channels * 2;
            var layout = new com.limelight.nvstream.jni.MoonBridge.AudioConfiguration(channels,
                    channels == 6 ? 0x3f : 0x63f);
            for (int stream = 0; stream < 2; stream++) {
                renderer.eligibility = 0;
                renderer.noteVideoMode(10);
                assertEquals(0, renderer.setup(layout, 48000, 240));
                RecordingTrack first = renderer.createdTracks.get(stream * 2);
                AudioRouting.OnRoutingChangedListener old = first.listener;
                // First at startup, then long after the startup checks, without changing device ID.
                for (int i = 0; i < stream * 12; i++) renderer.playSecond();
                renderer.noteVideoMode(11);
                renderer.eligibility = 1;
                renderer.playSecond();
                assertEquals(stream, renderer.recreations);
                renderer.playSecond();
                assertEquals(stream + 1, renderer.recreations);
                RecordingTrack next = renderer.createdTracks.get(stream * 2 + 1);
                assertNull(first.listener);
                assertEquals(channels, next.getChannelCount());
                assertEquals(first.getChannelConfiguration(), next.getChannelConfiguration());
                assertTrue(first.requests.isEmpty());
                assertTrue(next.requests.isEmpty());
                for (int i = 0; i < 10; i++) renderer.playSecond();
                int probes = renderer.probes;
                old.onRoutingChanged(first);
                renderer.playSecond();
                assertEquals("a callback from a released track cannot restart sampling", probes, renderer.probes);
                assertEquals(stream + 1, renderer.recreations);
                renderer.cleanup();
                assertNull(next.listener);
            }
        }
        String report = com.limelight.LimeLog.getRedactedLog();
        assertTrue(report, report.contains("modeChanged=true head=240"));
        assertTrue(report, report.contains("Surround route: reopen=direct-available success=true"));
        for (String line : report.split("\n")) {
            if (line.contains("Surround route:")) {
                assertFalse(line, line.contains("12789"));
                assertFalse(line, line.contains("Test output"));
            }
        }
    }

    @Test @Config(sdk = 30)
    public void directPcmAlreadyAvailableBeforeALaterModeSwitchKeepsThePlayingTrack() {
        MultichannelProbeRenderer renderer = automaticHdmi(0);
        assertEquals(0, renderer.setup(SURROUND_51, 48000, 240));
        RecordingTrack first = renderer.createdTracks.get(0);
        renderer.eligibility = 1;
        for (int i = 0; i < 10; i++) renderer.playSecond();
        assertEquals(0, renderer.recreations);
        renderer.noteVideoMode(11);
        renderer.playSecond();
        renderer.playSecond();
        assertEquals(0, renderer.recreations);
        assertEquals(AudioTrack.PLAYSTATE_PLAYING, first.getPlayState());
        assertTrue(first.requests.isEmpty());
        renderer.cleanup();
    }

    @Test @Config(sdk = 30)
    public void unknownStartupUsesTheLastReliableDirectProbeBeforeTheSwitch() {
        MultichannelProbeRenderer renderer = automaticHdmi(-1);
        assertEquals(0, renderer.setup(SURROUND_51, 48000, 240));
        renderer.eligibility = 0;
        renderer.playSecond();
        renderer.playSecond();
        renderer.eligibility = -1;
        renderer.playSecond();
        renderer.noteVideoMode(11);
        renderer.eligibility = 1;
        renderer.playSecond();
        assertEquals(0, renderer.recreations);
        renderer.playSecond();
        assertEquals(1, renderer.recreations);
        renderer.cleanup();
    }

    @Test @Config(sdk = 30)
    public void aSecondSwitchUsesItsOwnPreSwitchProbeAndCancelsTheFirstCandidate() {
        MultichannelProbeRenderer renderer = automaticHdmi(0);
        assertEquals(0, renderer.setup(SURROUND_51, 48000, 240));
        renderer.noteVideoMode(11);
        renderer.eligibility = 1;
        renderer.playSecond();
        renderer.noteVideoMode(12);
        for (int i = 0; i < 4; i++) renderer.playSecond();
        assertEquals(0, renderer.recreations);
        renderer.cleanup();
    }

    @Test @Config(sdk = 30)
    public void aProbeSpanningTheSwitchDoesNotOverwriteThePreSwitchAnswer() {
        MultichannelProbeRenderer renderer = automaticHdmi(0);
        assertEquals(0, renderer.setup(SURROUND_51, 48000, 240));
        renderer.duringProbe = () -> renderer.noteVideoMode(11);
        renderer.eligibility = 1;
        renderer.playSecond();
        renderer.duringProbe = null;
        renderer.playSecond();
        assertEquals(0, renderer.recreations);
        renderer.playSecond();
        assertEquals(1, renderer.recreations);
        renderer.cleanup();
    }

    @Test @Config(sdk = 30)
    public void switchingBackDuringTheFirstProbeCannotReuseTheOriginalNegative() {
        MultichannelProbeRenderer renderer = automaticHdmi(0);
        assertEquals(0, renderer.setup(SURROUND_51, 48000, 240));
        renderer.noteVideoMode(11);
        renderer.duringProbe = () -> renderer.noteVideoMode(10);
        renderer.playSecond();
        renderer.duringProbe = null;
        renderer.eligibility = 1;
        renderer.playSecond();
        renderer.playSecond();
        assertEquals(0, renderer.recreations);
        renderer.cleanup();
    }

    @Test @Config(sdk = 30)
    public void onlyTheImmediatelyPrecedingModeCanSupplyANegativeProbe() {
        // Mode 10 was negative. Mode 11's first answer may be unknown, negative or positive.
        // Keep 11, go back to 10 or continue to 12, during that probe or after it completes.
        for (int answer = -1; answer <= 1; answer++) {
            for (int lastMode = 10; lastMode <= 12; lastMode++) {
                for (boolean during : new boolean[]{false, true}) {
                    MultichannelProbeRenderer renderer = automaticHdmi(0);
                    assertEquals(0, renderer.setup(SURROUND_51, 48000, 240));
                    renderer.noteVideoMode(11);
                    renderer.eligibility = answer;
                    int target = lastMode;
                    if (during) renderer.duringProbe = () -> renderer.noteVideoMode(target);
                    renderer.playSecond();
                    renderer.duringProbe = null;
                    if (!during) renderer.noteVideoMode(target);
                    renderer.eligibility = 1;
                    for (int i = 0; i < 5; i++) renderer.playSecond();
                    boolean recover = lastMode == 11 || (!during && answer == 0);
                    assertEquals("answer=" + answer + " lastMode=" + lastMode + " during=" + during,
                            recover ? 1 : 0, renderer.recreations);
                    renderer.cleanup();
                }
            }
        }
    }

    @Test @Config(sdk = 30)
    public void completedHdmiHandoffAtModeSwitchDoesNotUseThePreviousDevicesProbe() {
        checkCompletedHdmiHandoff(false);
    }

    @Test @Config(sdk = 30)
    public void completedHdmiHandoffDuringConfirmationCancelsThePreviousDevicesCandidate() {
        checkCompletedHdmiHandoff(true);
    }

    // The new device needs two positive answers of its own, and gets one reopening for them.
    private static void checkCompletedHdmiHandoff(boolean afterFirstPositive) {
        for (int eligible = 0; eligible <= 1; eligible++) {
            MultichannelProbeRenderer renderer = automaticHdmi(0);
            assertEquals(0, renderer.setup(SURROUND_51, 48000, 240));
            RecordingTrack track = renderer.createdTracks.get(0);
            renderer.noteVideoMode(11);
            renderer.eligibility = 1;
            if (afterFirstPositive) renderer.playSecond();
            renderer.eligibility = eligible;
            renderer.routeAtPlay = track.routed = output(AudioDeviceInfo.TYPE_HDMI, 17);
            renderer.attached = new int[][] {{17, AudioDeviceInfo.TYPE_HDMI}};
            if (afterFirstPositive) track.listener.onRoutingChanged(track);
            renderer.playSecond();
            assertEquals(0, renderer.recreations);
            assertEquals(AudioTrack.PLAYSTATE_PLAYING, track.getPlayState());
            for (int i = 0; i < 5; i++) renderer.playSecond();
            assertEquals(eligible, renderer.recreations);
            assertTrue(track.requests.isEmpty());
            renderer.cleanup();
        }
    }

    @Test @Config(sdk = 30)
    public void modeSwitchAwayAndBackBetweenSamplesCancelsConfirmation() {
        checkInterruptedMode(false);
    }

    @Test @Config(sdk = 30)
    public void modeSwitchAwayAndBackDuringAProbeCancelsConfirmation() {
        checkInterruptedMode(true);
    }

    private static void checkInterruptedMode(boolean duringProbe) {
        MultichannelProbeRenderer renderer = automaticHdmi(0);
        assertEquals(0, renderer.setup(SURROUND_51, 48000, 240));
        renderer.noteVideoMode(11);
        renderer.eligibility = 1;
        renderer.playSecond();
        Runnable switchBack = () -> {
            renderer.noteVideoMode(12);
            renderer.noteVideoMode(11);
        };
        if (duringProbe) renderer.duringProbe = switchBack;
        else switchBack.run();
        renderer.playSecond();
        renderer.duringProbe = null;
        for (int i = 0; i < 4; i++) renderer.playSecond();
        assertEquals(0, renderer.recreations);
        renderer.cleanup();
    }

    @Test @Config(sdk = 30)
    public void directRecoveryNeedsTwoPositivesOnTheDeviceObservedBeforeTheSwitch() {
        // Switch at second 2. Vary when direct playback becomes available and when Android
        // finishes a handoff to B (0 keeps A). Duplicate display callbacks do not change mode.
        // A needs a negative answer from before the switch; B, which A's track was moved to, does not.
        for (int handoff = 0; handoff <= 3; handoff++) {
            for (int eligible = 1; eligible <= 3; eligible++) {
                MultichannelProbeRenderer renderer = automaticHdmi(0);
                assertEquals(0, renderer.setup(SURROUND_51, 48000, 240));
                RecordingTrack first = renderer.createdTracks.get(0);
                boolean recover = handoff > 0 || eligible >= 2;
                int firstPositive = Math.max(2, Math.max(handoff, eligible));
                for (int second = 1; second <= 5; second++) {
                    if (second == handoff) {
                        renderer.routeAtPlay = first.routed = output(AudioDeviceInfo.TYPE_HDMI, 17);
                        renderer.attached = new int[][] {{17, AudioDeviceInfo.TYPE_HDMI}};
                    }
                    if (second == eligible) renderer.eligibility = 1;
                    if (second >= 2) renderer.noteVideoMode(11);
                    renderer.playSecond();
                    assertEquals("handoff=" + handoff + " eligible=" + eligible + " second=" + second,
                            recover && second > firstPositive ? 1 : 0, renderer.recreations);
                }
                assertTrue(first.requests.isEmpty());
                renderer.cleanup();
            }
        }
    }

    @Test public void stableEligibilityOrAnUnconfirmedChangeLeavesAPlayingHdmiTrackAlone() {
        for (int initial : new int[] {-1, 0, 1}) {
            MultichannelProbeRenderer renderer = automaticHdmi(initial);
            assertEquals(0, renderer.setup(SURROUND_51, 48000, 240));
            RecordingTrack track = renderer.createdTracks.get(0);
            renderer.playSecond();
            renderer.noteVideoMode(11);
            renderer.playSecond();
            // Listed capacity can include Dolby.
            renderer.eligibility = 1;
            renderer.playSecond();
            renderer.eligibility = initial;
            for (int i = 0; i < 10; i++) renderer.playSecond();
            int probes = renderer.probes;
            renderer.eligibility = 1;
            for (int i = 0; i < 30; i++) renderer.playSecond();
            assertEquals(probes, renderer.probes);
            track.listener.onRoutingChanged(track);
            for (int i = 0; i < 6; i++) renderer.playSecond();
            assertEquals(probes + 3, renderer.probes);
            assertEquals(0, renderer.recreations);
            assertTrue(track.requests.isEmpty());
            assertTrue(audioReport(), audioReport().contains("outputListedMaxChannels=8"));
            renderer.cleanup();
        }
    }

    @Test public void aNewOutputPreferenceOrStopCancelsAnInFlightHdmiRecheck() {
        for (boolean stopping : new boolean[] {false, true}) {
            MultichannelProbeRenderer renderer = automaticHdmi(0);
            assertEquals(0, renderer.setup(SURROUND_51, 48000, 240));
            RecordingTrack track = renderer.createdTracks.get(0);
            renderer.noteVideoMode(11);
            renderer.eligibility = 1;
            renderer.playSecond();
            renderer.duringProbe = stopping ? renderer::abortPlayback : () -> renderer.setOutputPreference("bluetooth");
            renderer.playSecond();
            renderer.duringProbe = null;
            if (!stopping) {
                renderer.output = track.routed = output(AudioDeviceInfo.TYPE_BLUETOOTH_A2DP, 18);
                for (int i = 0; i < 8; i++) renderer.playSecond();
                assertEquals(List.of(renderer.output), track.requests);
                assertTrue(audioReport(), audioReport().contains("route=bluetooth-a2dp"));
            }
            assertEquals(0, renderer.recreations);
            renderer.cleanup();
        }
    }

    @Test public void stereoDoesNotMonitorOrReopenSurroundRoutes() {
        MultichannelProbeRenderer renderer = automaticHdmi(0);
        assertEquals(0, renderer.setup(STEREO, 48000, 240));
        renderer.noteVideoMode(11);
        renderer.eligibility = 1;
        for (int i = 0; i < 10; i++) renderer.playSecond();
        assertEquals(0, renderer.probes);
        assertEquals(0, renderer.recreations);
        assertNull(renderer.createdTracks.get(0).listener);
        renderer.cleanup();
    }

    @Test public void automaticLeavesTheControllerAndRetriesOnlyTheChosenHdmi() {
        checkControllerRoute(true);
    }

    @Test public void automaticKeepsTheControllerExceptionOnStaleHdmi() {
        checkControllerRoute(false);
    }

    private void checkControllerRoute(boolean controllerTookOver) {
        Context app = RuntimeEnvironment.getApplication();
        MultichannelProbeRenderer renderer = new MultichannelProbeRenderer(app);
        AudioDeviceInfo first = output(AudioDeviceInfo.TYPE_HDMI, 12);
        AudioDeviceInfo controller = output(AudioDeviceInfo.TYPE_USB_DEVICE, 18);
        ReflectionHelpers.setField(ReflectionHelpers.getField(controller, "mPort"), "mName", "DualSense Wireless Controller");
        var manager = Shadows.shadowOf(app.getSystemService(AudioManager.class));
        manager.setOutputDevices(List.of(first, controller));
        assertEquals(0, renderer.setup(SURROUND_51, 48000, 240));
        RecordingTrack track = renderer.createdTracks.get(0);
        track.routed = first;
        renderer.playSecond();
        assertEquals(List.of(first), track.requests);
        // Automatic prefers ARC to HDMI whether Android already switched to USB or still reports the old sink.
        AudioDeviceInfo arc = output(AudioDeviceInfo.TYPE_HDMI_ARC, 16);
        manager.setOutputDevices(List.of(arc, output(AudioDeviceInfo.TYPE_HDMI, 17), controller));
        if (controllerTookOver) track.routed = controller;
        renderer.playSecond();
        manager.setOutputDevices(List.of(arc, controller));
        renderer.playSecond();
        assertEquals(List.of(first, arc), track.requests);
        renderer.cleanup();
    }

    @Test public void automaticDoesNotPinTheTrackToHdmiOrDisplaceHeadphones() {
        for (int type : new int[]{AudioDeviceInfo.TYPE_BLUETOOTH_A2DP, AudioDeviceInfo.TYPE_WIRED_HEADPHONES,
                AudioDeviceInfo.TYPE_USB_HEADSET, AudioDeviceInfo.TYPE_USB_DEVICE}) {
            Context app = RuntimeEnvironment.getApplication();
            MultichannelProbeRenderer renderer = new MultichannelProbeRenderer(app);
            assertEquals(0, renderer.setup(SURROUND_51, 48000, 240));
            RecordingTrack track = renderer.createdTracks.get(0);
            track.routed = output(AudioDeviceInfo.TYPE_HDMI, 12);
            renderer.playSecond();
            track.routed = output(type, 18);
            ReflectionHelpers.setField(ReflectionHelpers.getField(track.routed, "mPort"), "mName", "USB headphones");
            Shadows.shadowOf(app.getSystemService(AudioManager.class)).setOutputDevices(
                    List.of(output(AudioDeviceInfo.TYPE_HDMI, 17), track.routed));
            renderer.playSecond();
            assertTrue(track.requests.isEmpty());
            assertTrue(audioReport(), audioReport().contains("route=" + AudioDiagnostics.typeName(type)));
            renderer.cleanup();
        }
    }

    @Test public void multichannelTrackNeverRequestsLowLatencyNeverInflatesAndNeverShrinks() {
        MultichannelProbeRenderer renderer = new MultichannelProbeRenderer(RuntimeEnvironment.getApplication());
        assertEquals(0, renderer.setup(SURROUND_51, 48000, 240));
        assertEquals("never tries lowLatency on 5.1 even with native rate match and effects off",
                List.of(false), renderer.requestedLowLatency);
        assertEquals("allocates minBufferBytes aligned to frame size without inflating to 150-250 ms",
                List.of(3844 * 6 * 2), renderer.requestedBufferBytes);
        assertEquals(1, renderer.createdTracks.size());
        RecordingTrack track = renderer.createdTracks.get(0);
        assertEquals("must never call setBufferSizeInFrames() on multichannel setup", 0, track.setBufferSizeCalls);
        assertEquals(3844, (int) ReflectionHelpers.getField(renderer, "reserveFrames"));
        assertNull(ReflectionHelpers.getField(renderer, "bufferPolicy"));

        // Advancing well past the 30 s tuneBuffer shrink interval must never shrink a multichannel track.
        track.playbackHead = 240;
        short[] packet = new short[240 * 6];
        for (int i = 0; i < 65; i++) {
            renderer.now += 1000;
            renderer.playDecodedAudio(packet, packet.length);
        }
        assertEquals("tuneBuffer() must never shrink multichannel tracks", 0, track.setBufferSizeCalls);
        renderer.cleanup();
    }

    private static MultichannelProbeRenderer placedSurround() {
        MultichannelProbeRenderer renderer = new MultichannelProbeRenderer(RuntimeEnvironment.getApplication());
        renderer.setSpatialSound(SpatialSoundFakes.on(() -> SpatialSound.HEADPHONES | SpatialSound.RENDERS));
        return renderer;
    }

    @Test @Config(sdk = 33) public void soundAndroidPlacesGoesPastLowLatencyAudio() {
        MultichannelProbeRenderer plain = new MultichannelProbeRenderer(RuntimeEnvironment.getApplication());
        plain.setup(SURROUND_51, 48000, 240);
        assertEquals("without spatial sound", List.of(6), plain.nativeOpens);
        plain.cleanup();

        MultichannelProbeRenderer placed = placedSurround();
        assertTrue(placed.isSoundPlaced());
        assertEquals(0, placed.setup(SURROUND_51, 48000, 240));
        assertEquals(List.of(), placed.nativeOpens);
        assertEquals("Android places what a track plays", 1, placed.createdTracks.size());
        assertNull(placed.createdTracks.get(0).listener);
        placed.cleanup();
        // Stereo keeps the low-latency way.
        placed.setup(STEREO, 48000, 240);
        assertEquals(List.of(2), placed.nativeOpens);
        placed.cleanup();
    }

    @Test @Config(sdk = 33) public void soundAndroidPlacesWaitsBehindAShortBufferThatGrowsOnUnderruns() {
        MultichannelProbeRenderer renderer = placedSurround();
        assertEquals(0, renderer.setup(SURROUND_51, 48000, 240));
        RecordingTrack track = renderer.createdTracks.get(0);
        assertEquals(1920, track.bufferFrames);
        assertEquals("the track must start once the short buffer is full", 1920, track.startThreshold);
        assertEquals(1920, (int) ReflectionHelpers.getField(renderer, "reserveFrames"));

        track.playbackHead = 240;
        short[] packet = new short[240 * 6];
        for (int i = 0; i < 10; i++) {
            track.underruns++;
            renderer.now += 1000;
            renderer.playDecodedAudio(packet, packet.length);
        }
        assertEquals("grows up to what the track holds", 3844, track.bufferFrames);
        assertEquals(3844, (int) ReflectionHelpers.getField(renderer, "reserveFrames"));
        renderer.cleanup();
    }

    @Test @Config(sdk = 33) public void aTrackThatKeepsItsBufferStillPlaysPlacedSound() {
        MultichannelProbeRenderer renderer = placedSurround();
        renderer.refusesSize = true;
        assertEquals(0, renderer.setup(SURROUND_51, 48000, 240));
        RecordingTrack track = renderer.createdTracks.get(0);
        assertEquals(3844, (int) ReflectionHelpers.getField(renderer, "reserveFrames"));
        assertEquals(0, track.startThreshold);
        assertNull(ReflectionHelpers.getField(renderer, "bufferPolicy"));
        renderer.cleanup();
    }

    @Test public void passthroughPcmUsesMediaMovieAttributesMatchingProbing() {
        AudioAttributes passthrough = AudioOutputSupport.pcmAttributes(true, false, false);
        assertEquals(AudioAttributes.USAGE_MEDIA, passthrough.getUsage());
        assertEquals(AudioAttributes.CONTENT_TYPE_MOVIE, passthrough.getContentType());
        AudioAttributes normal = AudioOutputSupport.pcmAttributes(false, false, false);
        assertEquals(AudioAttributes.USAGE_GAME, normal.getUsage());

        UnavailableOutput renderer = new UnavailableOutput(RuntimeEnvironment.getApplication());
        renderer.rate = 48000;
        renderer.minBytes = 3844 * 6 * 2;
        renderer.passthroughPcm = true;
        assertEquals(0, renderer.setup(SURROUND_51, 48000, 96));
        assertTrue(Boolean.TRUE.equals(ReflectionHelpers.getField(renderer, "passthroughPcm")));
        assertTrue(audioReport(), audioReport().contains("passthroughPcm=true"));
        assertTrue(audioReport(), audioReport().contains("lowLatency=false"));
        renderer.cleanup();
    }

    @Test public void abortDuringPcmWriteNeverRetriesOrReportsTheWakeupAsAFailure() {
        short[] packet = new short[240 * 6];
        for (int result : new int[] {AudioTrack.ERROR_DEAD_OBJECT, 0, 120 * 6}) {
            MultichannelProbeRenderer renderer = new MultichannelProbeRenderer(RuntimeEnvironment.getApplication());
            assertEquals(0, renderer.setup(SURROUND_51, 48000, 240));
            RecordingTrack track = renderer.createdTracks.get(0);
            track.writeResult = result;
            // The fifth unproductive write normally rebuilds a track just like DEAD_OBJECT.
            int prior = result == 0 ? 4 : 0;
            for (int i = 0; i < prior; i++) renderer.playDecodedAudio(packet, packet.length);
            track.duringWrite = renderer::abortPlayback;
            renderer.playDecodedAudio(packet, packet.length);
            assertEquals(prior + 1, track.writes);
            assertEquals(0, renderer.recreations);
            assertEquals(prior, renderer.droppedWrites);
            renderer.cleanup();
        }
    }

    @Test public void abortWhileCheckingAStalledHeadCannotReopenTheTrack() {
        MultichannelProbeRenderer renderer = new MultichannelProbeRenderer(RuntimeEnvironment.getApplication());
        assertEquals(0, renderer.setup(SURROUND_51, 48000, 240));
        RecordingTrack track = renderer.createdTracks.get(0);
        short[] packet = new short[240 * 6];
        renderer.playDecodedAudio(packet, packet.length);
        renderer.now += AudioTrackBackend.STALLED_HEAD_RECREATE_MS;
        track.duringHeadRead = renderer::abortPlayback;
        renderer.playDecodedAudio(packet, packet.length);
        assertEquals(0, renderer.recreations);
        assertEquals(1, track.writes);
        renderer.cleanup();
    }

    @Test public void abortDuringRecreationReleasesTheReplacementBeforeItPlays() {
        MultichannelProbeRenderer renderer = new MultichannelProbeRenderer(RuntimeEnvironment.getApplication());
        assertEquals(0, renderer.setup(SURROUND_51, 48000, 240));
        renderer.abortDuringCreate = true;
        assertFalse(renderer.recreateAudioTrack());
        assertEquals(2, renderer.createdTracks.size());
        assertEquals(1, renderer.createdTracks.get(0).plays);
        assertEquals(0, renderer.createdTracks.get(1).plays);
        assertEquals(AudioTrack.STATE_UNINITIALIZED, renderer.createdTracks.get(1).getState());
        renderer.cleanup();
    }

    @Test public void stalledPlaybackHeadAtZeroDoesNotLatchSilenceAndRecreatesOnce() {
        MultichannelProbeRenderer renderer = new MultichannelProbeRenderer(RuntimeEnvironment.getApplication());
        assertEquals(0, renderer.setup(SURROUND_51, 48000, 240));
        RecordingTrack firstTrack = renderer.createdTracks.get(0);
        short[] packet = new short[240 * 6];

        // 148 packets (740 ms) written while getPlaybackHeadPosition() stays frozen at 0 (AVR re-locking).
        // Total written (35,520 frames = 740 ms) far exceeds reserveFrames (3844) + 40 ms, yet dropLate
        // must never latch silence while pendingMs is small.
        for (int i = 0; i < 148; i++) {
            renderer.playDecodedAudio(packet, packet.length);
            renderer.now += 5;
        }
        assertEquals(148, firstTrack.writes);
        assertEquals(Long.valueOf(0), ReflectionHelpers.<Long>getField(renderer, "lateDropped"));
        assertEquals(0, renderer.recreations);

        // At >= 750 ms with head still 0, recreate the stalled Direct HDMI track once.
        renderer.now = 1000 + AudioTrackBackend.STALLED_HEAD_RECREATE_MS;
        renderer.playDecodedAudio(packet, packet.length);
        assertEquals(1, renderer.recreations);
        assertEquals(2, renderer.createdTracks.size());
        RecordingTrack secondTrack = renderer.createdTracks.get(1);
        assertEquals(1, secondTrack.writes);
        assertEquals(Long.valueOf(0), ReflectionHelpers.<Long>getField(renderer, "lateDropped"));

        // If the recreated track also stays at head 0, do not recreate in a loop and still keep writing.
        renderer.now += 2000;
        renderer.playDecodedAudio(packet, packet.length);
        assertEquals("stalled-head recreation triggers at most once without head progress", 1, renderer.recreations);
        assertEquals(2, secondTrack.writes);
        assertEquals(Long.valueOf(0), ReflectionHelpers.<Long>getField(renderer, "lateDropped"));

        // Once the AVR locks and head advances, queuedFrames > reserveFrames still does not drop when
        // pendingMs == 0, while genuine late network packets (>= 40 ms pending on a full track) drop.
        for (int i = 0; i < 16; i++) {
            renderer.playDecodedAudio(packet, packet.length);
        }
        secondTrack.playbackHead = 240;
        renderer.pendingMs = 0;
        renderer.playDecodedAudio(packet, packet.length);
        assertEquals(19, secondTrack.writes);
        assertEquals(Long.valueOf(0), ReflectionHelpers.<Long>getField(renderer, "lateDropped"));

        renderer.pendingMs = 45;
        renderer.playDecodedAudio(packet, packet.length);
        assertEquals(19, secondTrack.writes);
        assertEquals(Long.valueOf(1), ReflectionHelpers.<Long>getField(renderer, "lateDropped"));
        renderer.cleanup();
    }

    @Test public void unroutedOutputListsEveryAttachedOutputUntilTheTrackIsRouted() {
        UnavailableOutput renderer = new UnavailableOutput(RuntimeEnvironment.getApplication());
        renderer.attached = new int[][] {{1, AudioDeviceInfo.TYPE_BUILTIN_SPEAKER}, {7, AudioDeviceInfo.TYPE_BLUETOOTH_A2DP}};
        assertEquals(0, renderer.setup(STEREO, 48000, 240));
        assertTrue(audioReport(), audioReport().contains("route=unknown (attached: speaker+bluetooth-a2dp)"));

        // The next periodic report finds the track routed.
        renderer.routedType = AudioDeviceInfo.TYPE_BLUETOOTH_A2DP;
        // Late beyond the track's buffer too.
        renderer.pendingMs = 1000;
        renderer.playDecodedAudio(new short[6], 6);
        assertTrue(audioReport(), audioReport().contains("route=bluetooth-a2dp"));
        assertTrue(audioReport(), audioReport().contains("lateDropped=1"));
        renderer.cleanup();
    }

    @Test public void aaudioRouteComesFromTheStreamDeviceId() {
        UnavailableOutput renderer = new UnavailableOutput(RuntimeEnvironment.getApplication());
        renderer.attached = new int[][] {{1, AudioDeviceInfo.TYPE_BUILTIN_SPEAKER}, {7, AudioDeviceInfo.TYPE_USB_HEADSET}};
        // With a stream open the track is irrelevant, whatever it reports.
        renderer.routedType = AudioDeviceInfo.TYPE_BLUETOOTH_A2DP;
        ReflectionHelpers.setField(renderer, "nativeAudio", 1L);
        renderer.refreshRoute(7);
        assertEquals("usb-headset", ReflectionHelpers.getField(renderer, "routes"));
        renderer.refreshRoute(0);
        assertEquals("unknown (attached: speaker+usb-headset)", ReflectionHelpers.getField(renderer, "routes"));
        ReflectionHelpers.setField(renderer, "nativeAudio", 0L);
    }

    @Test public void aNetworkKnownForItsPausesStartsTheReserveWhereItSettled() throws Exception {
        Context context = RuntimeEnvironment.getApplication();
        HostSoundMemory last = new HostSoundMemory(context, "pc", AudioBufferPolicy.MAX_RESERVE_MS);
        last.levelMs("usb-headset");
        for (int s = 0; s < 60; s++) last.second(74, true);
        last.close();
        HostSoundMemory.awaitWritten();

        for (int soundBufferMs : new int[] {0, 20}) {
            UnavailableOutput renderer = new UnavailableOutput(context);
            ReflectionHelpers.setField(renderer, "soundBufferMs", soundBufferMs);
            renderer.attached = new int[][] {{1, AudioDeviceInfo.TYPE_BUILTIN_SPEAKER}, {7, AudioDeviceInfo.TYPE_USB_HEADSET}};
            ReflectionHelpers.setField(renderer, "sampleRate", 48000);
            ReflectionHelpers.setField(renderer, "nativeAudio", 1L);
            renderer.rememberSound("pc");
            for (int device : new int[] {1, 0, 7}) {
                renderer.reservePolicy = AudioBufferPolicy.forReserve(192, 8192, 672, 0, 0, 48000);
                renderer.refreshRoute(device);
                assertEquals("device " + device + ", buffer " + soundBufferMs,
                        device == 7 && soundBufferMs == 0 ? 3648 : 672, renderer.reservePolicy.frames());
            }
            ReflectionHelpers.setField(renderer, "nativeAudio", 0L);
            renderer.cleanup();
        }
        HostSoundMemory.awaitWritten();
    }

    @Test public void bluetoothRoutePushesItsMeasuredAvOffsetAndWiredAndCleanupClearIt() {
        UnavailableOutput renderer = new UnavailableOutput(RuntimeEnvironment.getApplication());
        renderer.attached = new int[][] {{1, AudioDeviceInfo.TYPE_BUILTIN_SPEAKER},
                {7, AudioDeviceInfo.TYPE_BLUETOOTH_A2DP}, {9, AudioDeviceInfo.TYPE_WIRED_HEADPHONES}};
        ReflectionHelpers.setField(renderer, "nativeAudio", 1L);
        renderer.measuredLatencyMs = 150;
        renderer.refreshRoute(7);
        assertEquals(130, AvSyncOffset.currentOffsetMs());

        // A wired route pushes no delay, whatever was measured there.
        renderer.refreshRoute(9);
        assertEquals(0, AvSyncOffset.currentOffsetMs());

        // Unmeasured Bluetooth (the fallback answer today) also pushes none.
        renderer.measuredLatencyMs = 0;
        renderer.refreshRoute(7);
        assertEquals(0, AvSyncOffset.currentOffsetMs());

        renderer.refreshRoute(9);
        renderer.measuredLatencyMs = 150;
        renderer.refreshRoute(7);
        assertEquals(130, AvSyncOffset.currentOffsetMs());
        // The fake native handle must go before cleanup closes a stream that never opened.
        ReflectionHelpers.setField(renderer, "nativeAudio", 0L);
        renderer.cleanup();
        assertEquals(0, AvSyncOffset.currentOffsetMs());
    }

    private static final class EncodedRenderer extends AndroidAudioRenderer {
        final List<int[]> tracks = new ArrayList<>();
        final List<Integer> writes = new ArrayList<>();
        int writeResult = Integer.MIN_VALUE;
        boolean refuse;
        long now = 1000;
        int pendingMs;

        EncodedRenderer() {
            super(null, false, null);
        }

        @Override AudioTrack createEncodedTrack(int encoding, int channelMask, int bufferBytes) {
            tracks.add(new int[] {encoding, channelMask, bufferBytes});
            if (refuse) throw new UnsupportedOperationException("Cannot create AudioTrack");
            return null;
        }

        @Override int writeEncoded(byte[] frame, int length) {
            writes.add(length);
            return writeResult == Integer.MIN_VALUE ? length : writeResult;
        }

        @Override long uptimeMillis() {
            return now;
        }

        @Override int pendingAudioMs() {
            return pendingMs;
        }
    }

    private static final com.limelight.nvstream.jni.MoonBridge.AudioConfiguration SURROUND_51 =
            new com.limelight.nvstream.jni.MoonBridge.AudioConfiguration(6, 0x3F);

    @Test public void passthroughOpensACompressedTrackOfTheStreamsCodecAndLayout() {
        EncodedRenderer renderer = new EncodedRenderer();
        assertEquals(0, renderer.setupEncoded(SURROUND_51, AudioPassthrough.CODEC_EAC3));
        assertEquals(1, renderer.tracks.size());
        assertEquals(android.media.AudioFormat.ENCODING_E_AC3, renderer.tracks.get(0)[0]);
        assertEquals(android.media.AudioFormat.CHANNEL_OUT_5POINT1, renderer.tracks.get(0)[1]);
        // Room for two of the largest frames at least, so a blocking write never splits one.
        assertTrue(renderer.tracks.get(0)[2] >= 2 * AudioPassthrough.MAX_FRAME_BYTES);
        renderer.playEncodedAudio(new byte[2560], 2560);
        assertEquals(List.of(2560), renderer.writes);
    }

    @Test public void passthroughRefusesWhatItCannotPlayInsteadOfPlayingSilence() {
        EncodedRenderer renderer = new EncodedRenderer();
        // PCM is not a compressed format, and AC3 has no 4.0 layout here.
        assertEquals(-1, renderer.setupEncoded(SURROUND_51, AudioPassthrough.CODEC_PCM));
        assertEquals(-1, renderer.setupEncoded(
                new com.limelight.nvstream.jni.MoonBridge.AudioConfiguration(4, 0x33), AudioPassthrough.CODEC_AC3));
        assertTrue(renderer.tracks.isEmpty());
        // The output refuses the format.
        renderer.refuse = true;
        assertEquals(-1, renderer.setupEncoded(SURROUND_51, AudioPassthrough.CODEC_AC3));
        assertEquals(1, renderer.tracks.size());
    }

    @Test public void deadPassthroughTrackIsRebuiltAtMostOnceASecondAndFailedFramesAreCounted() {
        EncodedRenderer renderer = new EncodedRenderer();
        assertEquals(0, renderer.setupEncoded(SURROUND_51, AudioPassthrough.CODEC_AC3));
        renderer.writeResult = AudioTrack.ERROR_DEAD_OBJECT;
        renderer.playEncodedAudio(new byte[2560], 2560);
        assertEquals(2, renderer.tracks.size());
        renderer.playEncodedAudio(new byte[2560], 2560);
        assertEquals(2, renderer.tracks.size());
        renderer.now += 1000;
        renderer.playEncodedAudio(new byte[2560], 2560);
        assertEquals(3, renderer.tracks.size());
        // A partial write is a broken frame too.
        renderer.writeResult = 100;
        renderer.playEncodedAudio(new byte[2560], 2560);
        assertEquals(3, renderer.tracks.size());
        assertEquals(Long.valueOf(4), ReflectionHelpers.<Long>getField(renderer, "droppedWrites"));
    }

    @Test public void passthroughFramesKeepTheBoundOnPendingAudioAndStopWithTheStream() {
        assertTrue("AC3/E-AC3 threshold must cover at least 3 x 32 ms frames",
                AudioEncodedOutput.LATE_BOUND_MS >= 96 && AudioEncodedOutput.LATE_BOUND_MS >= 100);
        for (int codec : new int[] {AudioPassthrough.CODEC_AC3, AudioPassthrough.CODEC_EAC3}) {
            EncodedRenderer renderer = new EncodedRenderer();
            assertEquals(0, renderer.setupEncoded(SURROUND_51, codec));
            // 2 queued AC3/E-AC3 frames (64 ms) and 3 queued frames (96 ms) must not drop.
            renderer.pendingMs = 64;
            renderer.playEncodedAudio(new byte[2560], 2560);
            renderer.pendingMs = 96;
            renderer.playEncodedAudio(new byte[2560], 2560);
            assertEquals(List.of(2560, 2560), renderer.writes);
            assertEquals(Long.valueOf(0), ReflectionHelpers.<Long>getField(renderer, "lateDropped"));

            renderer.pendingMs = AudioEncodedOutput.LATE_BOUND_MS;
            renderer.playEncodedAudio(new byte[2560], 2560);
            assertEquals(2, renderer.writes.size());
            assertEquals(Long.valueOf(1), ReflectionHelpers.<Long>getField(renderer, "lateDropped"));

            renderer.pendingMs = 0;
            renderer.stop();
            renderer.playEncodedAudio(new byte[2560], 2560);
            assertEquals(2, renderer.writes.size());
        }
    }

    @Test public void aaudioPositionalMasksShiftDownFromAndroidChannelConfigs() {
        assertEquals(0x3, AudioOutputSupport.channelConfig(2) >>> 2);
        assertEquals(0x33, AudioOutputSupport.channelConfig(4) >>> 2);
        assertEquals(0x3F, AudioOutputSupport.channelConfig(6) >>> 2);
        assertEquals(0x63F, AudioOutputSupport.channelConfig(8) >>> 2);
    }

    @Test
    @Config(sdk = 32)
    public void aaudioPositionalMaskIncludesSevenOneFourFromApi32() {
        assertEquals(0x2D63F, AudioOutputSupport.channelConfig(Surround714.CHANNELS) >>> 2);
    }

    @Test public void passthroughTrackIsReleasedWhenPlayThrows() {
        boolean[] released = {false};
        AudioTrack failing = new AudioTrack(
                AudioPassthrough.attributes(),
                AudioPassthrough.format(android.media.AudioFormat.ENCODING_AC3,
                        android.media.AudioFormat.CHANNEL_OUT_5POINT1),
                2 * AudioPassthrough.MAX_FRAME_BYTES,
                AudioTrack.MODE_STREAM,
                android.media.AudioManager.AUDIO_SESSION_ID_GENERATE) {
            @Override public void play() {
                throw new IllegalStateException("HDMI route changed");
            }

            @Override public void release() {
                released[0] = true;
                super.release();
            }
        };
        try {
            AudioEncodedOutput.startTrack(failing);
            fail("Expected play() failure to propagate");
        } catch (IllegalStateException expected) {
            assertEquals("HDMI route changed", expected.getMessage());
        }
        assertTrue("Exclusive passthrough AudioTrack must be released when play() throws", released[0]);
    }
}

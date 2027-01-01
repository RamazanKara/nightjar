/** Offline integration tests for Work session controller media drain and teardown wiring. */
package com.limelight.workstation;

import static org.junit.Assert.assertArrayEquals;
import static org.junit.Assert.assertEquals;
import static org.junit.Assert.assertFalse;
import static org.junit.Assert.assertNotNull;
import static org.junit.Assert.assertNull;
import static org.junit.Assert.assertTrue;
import static org.robolectric.Shadows.shadowOf;

import android.app.Activity;
import android.app.Application;
import android.graphics.SurfaceTexture;
import android.os.Looper;
import android.view.InputDevice;
import android.view.KeyEvent;
import android.view.MotionEvent;
import android.view.Surface;
import android.view.View;
import android.view.ViewGroup;
import android.widget.Button;
import android.widget.TextView;

import androidx.annotation.NonNull;
import androidx.annotation.Nullable;

import com.limelight.nativeapi.HostEndpoint;
import com.limelight.nativeapi.NativeApiClient;
import com.limelight.nativeapi.NativeApiException;
import com.limelight.nativeapi.NativeApiFixtures;
import com.limelight.nvstream.http.ComputerDetails;
import com.limelight.nvstream.jni.Json;
import com.limelight.ui.ScreenShots;

import org.junit.Test;
import org.junit.runner.RunWith;
import org.robolectric.Robolectric;
import org.robolectric.RobolectricTestRunner;
import org.robolectric.android.controller.ActivityController;
import org.robolectric.annotation.Config;
import org.robolectric.util.ReflectionHelpers;

import java.io.IOException;
import java.nio.charset.StandardCharsets;
import java.util.ArrayDeque;
import java.util.ArrayList;
import java.util.Arrays;
import java.util.Collections;
import java.util.Deque;
import java.util.List;
import java.util.concurrent.atomic.AtomicReference;

/** Verifies polling drains video/audio/clipboard and every loss path clears live media. */
@RunWith(RobolectricTestRunner.class)
@Config(sdk = 29, application = Application.class)
public class WorkSessionControllerMediaTest {
    private static final String STATUS_ACTIVE = "{"
            + "\"revision\":7,\"generation\":2,\"phase\":\"active\",\"ready\":true,"
            + "\"controller\":{\"role\":\"control\",\"device\":\"Laptop\",\"since_unix_ms\":1792303200000},"
            + "\"caller\":{\"role\":\"control\",\"wan\":false,\"control\":true,\"terminal\":true,"
            + "\"clipboard_read\":true,\"clipboard_write\":true,\"files_read\":true,\"files_write\":false,"
            + "\"notifications\":true,\"approval_required\":false,"
            + "\"peripherals\":[\"playback\"]},\"displays\":2,\"apps\":3}";

    private static final String STATUS_REVOKED = "{"
            + "\"revision\":8,\"generation\":2,\"phase\":\"active\",\"ready\":true,"
            + "\"controller\":{\"role\":\"control\",\"device\":\"Laptop\",\"since_unix_ms\":1792303200000},"
            + "\"caller\":{\"role\":\"control\",\"wan\":false,\"control\":true,\"terminal\":true,"
            + "\"clipboard_read\":false,\"clipboard_write\":false,\"files_read\":false,\"files_write\":false,"
            + "\"notifications\":false,\"approval_required\":false,\"peripherals\":[]},"
            + "\"displays\":2,\"apps\":3}";

    private static final String TICKET_JSON = "{"
            + "\"result\":\"ticket\",\"request_id\":1,\"ticket\":{"
            + "\"attachment_token\":\"opaque-attachment\",\"generation\":2,\"role\":\"control\","
            + "\"scope\":\"e3f9c2a1b6d548e0\",\"work_alpn\":\"rubylight-work/1\",\"work_port\":47991}}";

    private static final String HANDOFF_RELEASED_JSON = "{"
            + "\"result\":\"ticket\",\"request_id\":2,\"ticket\":{"
            + "\"attachment_token\":\"retired-ticket\",\"generation\":2,\"role\":\"released\","
            + "\"scope\":\"e3f9c2a1b6d548e0\",\"work_alpn\":\"rubylight-work/1\",\"work_port\":47991}}";

    private static final class FakeSink implements WorkVideoDecoder.CodecSink {
        String mime;
        int width;
        int height;
        int releaseCalls;
        final List<String> queued = new ArrayList<>();
        final Deque<Long> readyPts = new ArrayDeque<>();
        boolean queueResult = true;
        boolean holdOutput;
        int room = Integer.MAX_VALUE;

        @Override
        public boolean hasInputRoom() {
            return room > 0;
        }

        @Override
        public void configure(@NonNull String mime, int width, int height,
                              @NonNull Surface surface, @NonNull byte[] accessUnit,
                              int offset, int length) throws IOException {
            this.mime = mime;
            this.width = width;
            this.height = height;
            readyPts.clear();
        }

        @Override
        public boolean queueAccessUnit(@NonNull byte[] data, int offset, int length,
                                       long presentationTimeUs, boolean keyFrame) {
            if (!queueResult || room <= 0) return false;
            room--;
            queued.add(new String(Arrays.copyOfRange(data, offset, offset + length),
                    StandardCharsets.UTF_8));
            readyPts.addLast(presentationTimeUs);
            return true;
        }

        @Override
        public boolean drainOutput(@NonNull java.util.function.LongConsumer onRenderedPtsUs) {
            if (holdOutput) return true;
            while (!readyPts.isEmpty()) {
                onRenderedPtsUs.accept(readyPts.removeFirst());
            }
            return true;
        }

        @Override
        public void release() {
            releaseCalls++;
            readyPts.clear();
        }
    }

    private static final class FakeVideoFactory implements WorkVideoDecoder.CodecFactory {
        final List<FakeSink> sinks = new ArrayList<>();

        @NonNull
        @Override
        public WorkVideoDecoder.CodecSink create() {
            FakeSink sink = new FakeSink();
            sinks.add(sink);
            return sink;
        }
    }

    private static final class FakeAudioSink implements WorkAudioPlayer.AudioSink {
        final List<String> events = new ArrayList<>();
        final List<short[]> writes = new ArrayList<>();
        int capacity = Integer.MAX_VALUE;

        @Override
        public void start() {
            events.add("start");
        }

        @Override
        public void write(@NonNull short[] samples, int offset, int count) {
            events.add("write:" + count);
            writes.add(Arrays.copyOfRange(samples, offset, offset + count));
        }

        @Override
        public int writeNonBlocking(@NonNull short[] samples, int offset, int count) {
            if (capacity == Integer.MAX_VALUE) {
                write(samples, offset, count);
                return count;
            }
            if (capacity <= 0) return 0;
            int accepted = Math.min(count, capacity);
            capacity -= accepted;
            write(samples, offset, accepted);
            return accepted;
        }

        @Override
        public void pauseAndFlush() {
            events.add("pause+flush");
        }

        @Override
        public void release() {
            events.add("release");
        }
    }

    private static final class FakeAudioFactory implements WorkAudioPlayer.SinkFactory {
        final List<FakeAudioSink> sinks = new ArrayList<>();

        @NonNull
        @Override
        public WorkAudioPlayer.AudioSink create() {
            FakeAudioSink sink = new FakeAudioSink();
            sinks.add(sink);
            return sink;
        }
    }

    private static final class FakeClipboard implements WorkClipboardBridge.LocalClipboard {
        String text;
        @Nullable Runnable listener;
        int setListenerCalls;
        int clearListenerCalls;
        int writeCalls;
        int imageWriteCalls;
        int clears;
        WorkClipboardBridge.Image image;

        @Override
        public void clearOwnedClipboard() {
            clears++;
        }

        @Override
        @Nullable
        public String readText() {
            return text;
        }

        @Override
        public boolean writeText(@NonNull String next) {
            writeCalls++;
            text = next;
            return true;
        }

        @Override
        @Nullable
        public WorkClipboardBridge.Image readImage() {
            return image;
        }

        @Override
        public boolean writeImage(@NonNull WorkClipboardBridge.Image next) {
            imageWriteCalls++;
            image = next;
            return true;
        }

        @Override
        public void setListener(@Nullable Runnable next) {
            setListenerCalls++;
            listener = next;
        }

        @Override
        public void clearListener() {
            clearListenerCalls++;
            listener = null;
        }

        void changeLocal(String next) {
            text = next;
            if (listener != null) listener.run();
        }
    }

    private static final class MediaBridge extends WorkTestBridge {
        final Deque<WorkVideoDecoder.Frame> frames = new ArrayDeque<>();
        final Deque<short[]> audio = new ArrayDeque<>();
        final Deque<Long> audioDeadlines = new ArrayDeque<>();
        final List<String> controlOps = new ArrayList<>();
        WorkSessionBridge.ClipboardText clipboard;
        WorkSessionBridge.ClipboardImage clipboardImage;
        String copiedText;
        String pollEvent;
        String pollService;
        WorkVideoDecoder.Frame nextTransportFrame;
        /** Whether each polled event, the round's first included, asks for a keyframe. */
        final Deque<Boolean> keyframeRequests = new ArrayDeque<>();

        @Override
        public boolean lastRequestKeyframe() {
            return !keyframeRequests.isEmpty() && keyframeRequests.removeFirst();
        }

        @Override
        public String pollTransportEvent() {
            if (nextTransportFrame == null) return super.pollTransportEvent();
            frames.add(nextTransportFrame);
            nextTransportFrame = null;
            return "video";
        }

        @Override
        @Nullable
        public WorkVideoDecoder.Frame pollVideoFrame() {
            return frames.pollFirst();
        }

        @Override
        @Nullable
        public short[] pollAudioBlock() {
            return audio.pollFirst();
        }

        @Override
        @Nullable
        public WorkSessionBridge.AudioBlock pollAudioBlockWithDeadline() {
            short[] next = audio.pollFirst();
            if (next == null) return null;
            Long explicit = audioDeadlines.pollFirst();
            long deadline = explicit != null ? explicit
                    : System.nanoTime() + WorkAudioPlayer.PENDING_DEADLINE_NANOS;
            return new WorkSessionBridge.AudioBlock(next, deadline);
        }

        @Override
        @Nullable
        public WorkSessionBridge.ClipboardText pollClipboard() {
            WorkSessionBridge.ClipboardText item = clipboard;
            clipboard = null;
            return item;
        }

        @Override
        @Nullable
        public WorkSessionBridge.ClipboardImage pollClipboardImage() {
            WorkSessionBridge.ClipboardImage item = clipboardImage;
            clipboardImage = null;
            return item;
        }

        @Override
        public boolean copyClipboardText(@NonNull String text) {
            copiedText = text;
            return true;
        }

        @Override
        public long noteLocalClipboardChange() {
            clipboard = null;
            clipboardImage = null;
            return super.noteLocalClipboardChange();
        }

        @Override
        public boolean controlChannel(@NonNull String opJson) {
            controlOps.add(opJson);
            return true;
        }

        @Override
        public String lastPollEvent() {
            return pollEvent;
        }

        @Override
        public String lastPollService() {
            return pollService != null ? pollService : super.lastPollService();
        }
    }

    private static final class RecordingHost implements WorkSessionController.Host {
        @Nullable Activity activity;
        @Override public Activity context() { return activity; }
        @Nullable WorkWindowSwitcher switcher;
        final List<String> errors = new ArrayList<>();

        @Nullable
        @Override
        public WorkWindowSwitcher windowSwitcher() {
            return switcher;
        }

        @Override
        public void bindWorkState(@Nullable WorkHostState state) {
        }

        @Override
        public void onWorkError(@NonNull String action, @NonNull NativeApiException error) {
            errors.add(action);
        }
    }

    private final NativeApiFixtures.FakeTransport transport = new NativeApiFixtures.FakeTransport();
    private final MediaBridge bridge = new MediaBridge();
    private final FakeVideoFactory videoFactory = new FakeVideoFactory();
    private final FakeAudioFactory audioFactory = new FakeAudioFactory();
    private final FakeClipboard clipboard = new FakeClipboard();
    private final byte[] certDer = new byte[]{1, 2, 3, 4};

    private static final class Fixture {
        WorkSessionController controller;
        WorkVideoDecoder decoder;
        WorkAudioPlayer audioPlayer;
        WorkClipboardBridge clipboardBridge;
        final RecordingHost host = new RecordingHost();
    }

    private Fixture createController() {
        return createController(Runnable::run);
    }

    private Fixture createController(@NonNull java.util.concurrent.Executor mainExecutor) {
        return createController(mainExecutor, null);
    }

    private Fixture createController(@NonNull java.util.concurrent.Executor mainExecutor, @Nullable Activity activity) {
        ComputerDetails host = NativeApiFixtures.nativeHost("pc", "PC", true);
        HostEndpoint endpoint = HostEndpoint.of(host, "unique", NativeApiFixtures.crypto());
        NativeApiClient client = new NativeApiClient(transport, endpoint);
        Fixture fixture = new Fixture();
        fixture.host.activity = activity;
        AtomicReference<WorkSessionController> ref = new AtomicReference<>();
        fixture.decoder = new WorkVideoDecoder(videoFactory, () -> {
            WorkSessionController current = ref.get();
            if (current != null) current.requestKeyframe();
        });
        fixture.audioPlayer = new WorkAudioPlayer(audioFactory);
        fixture.clipboardBridge = new WorkClipboardBridge(clipboard, null);
        fixture.controller = new WorkSessionController(client, bridge, certDer,
                fixture.host, Runnable::run, mainExecutor,
                fixture.decoder, fixture.audioPlayer, fixture.clipboardBridge);
        ref.set(fixture.controller);
        return fixture;
    }

    private void attach(Fixture fixture) {
        transport.reply("pc", "workstation.status", NativeApiFixtures.ok(STATUS_ACTIVE));
        fixture.controller.refresh(true);
        transport.reply("pc", "workstation.session", NativeApiFixtures.ok(TICKET_JSON));
        fixture.controller.start();
        assertTrue(fixture.controller.isConnected());
        assertNotNull(fixture.controller.attachedTicketToken());
    }

    private static Surface surface() {
        return new Surface(new SurfaceTexture(0));
    }

    private static WorkVideoDecoder.Frame frame(boolean idr, int number, String payload) {
        byte[] bytes = payload.getBytes(StandardCharsets.UTF_8);
        return new WorkVideoDecoder.Frame(7, 1, "h264", 1280, 720, 16_000L * number, idr,
                50L + number, number, bytes, 0, bytes.length);
    }

    private static int countContaining(List<String> ops, String needle) {
        int count = 0;
        for (String op : ops) if (op.contains(needle)) count++;
        return count;
    }

    @Test
    public void pollDrainsVideoAudioAndClipboardAndStartsChannelsOnce() {
        Fixture fixture = createController();
        attach(fixture);
        assertTrue(countContaining(bridge.controlOps, "begin_audio") >= 1);
        assertTrue(countContaining(bridge.controlOps, "begin_clipboard") >= 1);

        fixture.decoder.setSurface(7, surface());
        WorkVideoDecoder.Frame idr = frame(true, 1, "idr-frame");
        bridge.frames.add(idr);
        bridge.audio.add(new short[]{10, 20, 30, 40});
        bridge.clipboard = new WorkSessionBridge.ClipboardText(3, "host clip");
        int beginAudioBefore = countContaining(bridge.controlOps, "begin_audio");
        int beginClipboardBefore = countContaining(bridge.controlOps, "begin_clipboard");

        fixture.controller.pollLive();
        assertEquals(1, videoFactory.sinks.size());
        FakeSink sink = videoFactory.sinks.get(0);
        assertEquals(WorkVideoDecoder.MIME_H264, sink.mime);
        assertEquals(Collections.singletonList("idr-frame"), sink.queued);
        assertFalse(fixture.decoder.isBlanked());
        assertTrue("Frame bytes wiped after decode",
                Arrays.equals(new byte["idr-frame".length()], idr.copyBytes()));

        assertEquals(1, audioFactory.sinks.size());
        FakeAudioSink audio = audioFactory.sinks.get(0);
        assertEquals(Arrays.asList("start", "write:4"), audio.events);
        assertEquals(10, audio.writes.get(0)[0]);
        assertEquals(40, audio.writes.get(0)[3]);

        assertEquals("host clip", clipboard.text);
        assertEquals(1, clipboard.writeCalls);
        assertTrue(fixture.clipboardBridge.isReadGranted());
        assertTrue(fixture.clipboardBridge.isWriteGranted());
        assertTrue(fixture.clipboardBridge.isListening());

        // Local clipboard changes flow back to the host only through the write grant.
        clipboard.changeLocal("device clip");
        assertEquals("device clip", bridge.copiedText);

        fixture.controller.pollLive();
        assertEquals("Channel begin commands are idempotent",
                beginAudioBefore, countContaining(bridge.controlOps, "begin_audio"));
        assertEquals(beginClipboardBefore,
                countContaining(bridge.controlOps, "begin_clipboard"));
    }

    @Test
    public void textFromWorkOutlivesTheFocusAndGoesWhenWorkIsLeft() {
        Fixture fixture = createController();
        attach(fixture);
        bridge.clipboard = new WorkSessionBridge.ClipboardText(3, "host clip");
        fixture.controller.pollLive();
        assertEquals("host clip", clipboard.text);
        clipboard.clears = 0;

        // The notification shade, a file picker or the other half of a split screen, and the way back.
        fixture.controller.onFocusLost();
        bridge.pollEvent = "stopped";
        bridge.pollService = "clipboard";
        fixture.controller.pollLive();
        bridge.pollEvent = null;
        bridge.pollService = null;
        assertFalse("Nothing is exchanged behind another window", fixture.clipboardBridge.isReadGranted());
        assertFalse(fixture.clipboardBridge.isListening());
        fixture.controller.onPause();
        fixture.controller.onResume();
        fixture.controller.onFocusGained();
        fixture.controller.pollLive();
        assertTrue(fixture.clipboardBridge.isReadGranted());
        assertEquals("It has to be there for pasting", 0, clipboard.clears);

        fixture.controller.onFocusLost();
        fixture.controller.onPause();
        assertEquals(0, clipboard.clears);
        fixture.controller.release();
        assertTrue("Left while another window is in front", clipboard.clears > 0);
    }

    @Test
    public void backgroundPollDecodesFrameCompletedByLaterTransportRecordInSameTick() {
        Fixture fixture = createController();
        attach(fixture);
        fixture.decoder.setSurface(7, surface());
        bridge.nextTransportFrame = frame(true, 1, "late-idr");
        fixture.controller.pollTickOffMainForTest();
        assertEquals(1, videoFactory.sinks.size());
        assertEquals(Collections.singletonList("late-idr"), videoFactory.sinks.get(0).queued);
    }

    private Fixture attachWithQueuedMain(Deque<Runnable> main) {
        Fixture fixture = createController(main::add);
        transport.reply("pc", "workstation.status", NativeApiFixtures.ok(STATUS_ACTIVE));
        fixture.controller.refresh(true);
        while (!main.isEmpty()) main.removeFirst().run();
        transport.reply("pc", "workstation.session", NativeApiFixtures.ok(TICKET_JSON));
        fixture.controller.start();
        while (!main.isEmpty()) main.removeFirst().run();
        assertTrue(fixture.controller.isConnected());
        return fixture;
    }

    @Test public void anUnchangedFrameUnblanksAReplacementPrimaryHost() {
        try (var screen = Robolectric.buildActivity(WorkSurfaceHostTest.TestScreen.class).setup()) {
            Fixture fixture = createController();
            attach(fixture);
            fixture.controller.bindPrimarySurfaceHost(new WorkSurfaceHost(screen.get()));
            fixture.decoder.setSurface(7, surface());
            fixture.decoder.decode(frame(true, 1, "idr"));
            WorkSurfaceHost replacement = new WorkSurfaceHost(screen.get());
            fixture.controller.bindPrimarySurfaceHost(replacement);
            assertTrue(replacement.isBlanked());
            fixture.decoder.decode(frame(false, 2, "next"));
            assertFalse(replacement.isBlanked());
            assertEquals(7, replacement.surfaceId());
            fixture.controller.release();
        }
    }

    @Test public void anUnchangedFrameUnblanksANewExternalPresentation() {
        try (var screen = Robolectric.buildActivity(WorkSurfaceHostTest.TestScreen.class).setup()) {
            Activity activity = screen.get();
            Fixture fixture = createController(Runnable::run, activity);
            attach(fixture);
            Surface output = surface();
            fixture.decoder.setSurface(7, output);
            fixture.decoder.decode(frame(true, 1, "idr"));
            // Map the live decoder output to a freshly blanked presentation without changing the codec.
            WorkPresentation manager = fixture.controller.presentation();
            WorkHostState.Display display = new WorkHostState.Display(7, 0, 0, 1280, 720, 100, "landscape", false);
            var external = new WorkPresentation.WorkDisplayPresentation(activity,
                    activity.getWindowManager().getDefaultDisplay(), display, 2);
            java.util.Map<Integer, WorkPresentation.WorkDisplayPresentation> displays =
                    ReflectionHelpers.getField(manager, "presentations");
            displays.put(2, external);
            WorkPresentation.SurfaceListener listener = ReflectionHelpers.getField(manager, "surfaceListener");
            listener.onSurfaceAvailable(display, output);
            assertTrue(external.isBlanked());
            fixture.decoder.decode(frame(false, 2, "next"));
            assertFalse(external.isBlanked());
            fixture.controller.release();
        }
    }

    @Test public void stableFramesKeepConfirmingWithoutPostingUiWork() {
        Deque<Runnable> main = new ArrayDeque<>();
        Fixture fixture = attachWithQueuedMain(main);
        fixture.decoder.setSurface(7, surface());
        fixture.decoder.decode(frame(true, 1, "idr"));
        while (!main.isEmpty()) main.removeFirst().run();
        fixture.decoder.decode(frame(false, 2, "next"));
        assertEquals(2, bridge.videoPresentedCalls.size());
        assertTrue("An unchanged picture target needs no UI update", main.isEmpty());
        bridge.confirmVideoPresentedResult = false;
        fixture.decoder.decode(frame(false, 3, "refused"));
        assertTrue(fixture.decoder.isBlanked());
        assertFalse(main.isEmpty());
    }

    @Test
    public void idleWorkChecksDeadlinesFourTimesASecondAndAKeyWakesTheVeryNextPicture() throws Exception {
        Deque<Runnable> main = new ArrayDeque<>();
        Fixture fixture = attachWithQueuedMain(main);
        fixture.decoder.setSurface(7, surface());
        class Clock implements WorkPollLoop.Timer {
            long now, due;
            java.util.concurrent.FutureTask<Void> pending;

            public java.util.concurrent.Future<?> schedule(Runnable action, long delay) {
                due = now + delay;
                return pending = new java.util.concurrent.FutureTask<>(action, null);
            }

            void next() throws Exception {
                now = due;
                java.util.concurrent.FutureTask<Void> task = pending;
                task.run();
                task.get();
            }
        }
        Clock clock = new Clock();
        fixture.controller.clockNs = () -> clock.now * 1_000_000L;
        WorkPollLoop poll = new WorkPollLoop(clock, fixture.controller::pollTickOffMainForTest);
        fixture.controller.inputRouter().onInputSent(poll::input);
        poll.start();
        try {
            for (int i = 0; i < 80; i++) {
                clock.next();
                while (!main.isEmpty()) main.removeFirst().run();
            }
            int polls = 0;
            int checks = 0;
            long previous = -1;
            long end = clock.now + 30_000;
            while (clock.due <= end) {
                // A fresh object with identical contents is still the same projection.
                bridge.surfaces = new ArrayList<>(bridge.surfaces);
                clock.next();
                polls++;
                if (!main.isEmpty()) {
                    assertEquals(1, main.size());
                    if (previous >= 0) assertEquals("first idle poll past 250 ms", 260, clock.now - previous);
                    previous = clock.now;
                    checks++;
                    main.removeFirst().run();
                }
            }
            assertTrue("deadline checks in 30 s: " + checks, checks >= 115 && checks <= 116);
            assertEquals("one fifth of active polling", 1500, polls);
            // An unsolicited picture at any point in the idle interval reaches the decoder in 20 ms.
            long arrived = clock.now;
            bridge.nextTransportFrame = frame(true, 1, "remote");
            clock.next();
            assertTrue(clock.now - arrived <= 20);
            assertEquals(Collections.singletonList("remote"), videoFactory.sinks.get(0).queued);
            while (!main.isEmpty()) main.removeFirst().run();
            while (clock.due - clock.now == 4) clock.next();
            long pressed = ++clock.now;
            java.util.concurrent.Future<?> idle = clock.pending;
            assertTrue(fixture.controller.inputRouter().handleKeyEvent(
                    new KeyEvent(KeyEvent.ACTION_DOWN, KeyEvent.KEYCODE_A), true));
            assertTrue(idle.isCancelled());
            assertEquals(pressed, clock.due);
            clock.next(); // No picture yet.
            bridge.nextTransportFrame = frame(false, 2, "key");
            clock.next();
            assertTrue("reply drained in one active interval", clock.now - pressed <= 4);
            assertEquals(Arrays.asList("remote", "key"), videoFactory.sinks.get(0).queued);
            assertEquals(2, bridge.videoPresentedCalls.size());
            while (clock.now - pressed < 2000) {
                assertEquals(4, clock.due - clock.now);
                clock.next();
            }
        } finally {
            poll.stop();
        }
        assertTrue(clock.pending.isCancelled());
    }

    @Test
    public void backgroundVideoRefusalDiscardsPendingOutputBeforeDelayedUiAndFreshBind() {
        Deque<Runnable> main = new ArrayDeque<>();
        Fixture fixture = attachWithQueuedMain(main);
        fixture.decoder.setSurface(7, surface());
        bridge.frames.add(frame(true, 1, "idr"));
        fixture.controller.pollTickOffMainForTest();
        while (!main.isEmpty()) main.removeFirst().run();
        FakeSink old = videoFactory.sinks.get(0);
        old.holdOutput = true;
        bridge.frames.add(frame(false, 2, "pending"));
        fixture.controller.pollTickOffMainForTest();
        assertEquals(1, old.readyPts.size());
        old.holdOutput = false;
        bridge.transportEvents.add(new String[]{"refused", "video"});
        fixture.controller.pollTickOffMainForTest();
        assertFalse(main.isEmpty());
        assertTrue(fixture.controller.isConnected());
        assertEquals(1, old.releaseCalls);
        assertTrue(fixture.decoder.isBlanked());
        assertEquals(1, bridge.videoPresentedCalls.size());
        WorkVideoDecoder.Frame stale = frame(true, 3, "stale");
        bridge.frames.add(stale);
        fixture.controller.pollTickOffMainForTest();
        assertArrayEquals(new byte[5], stale.copyBytes());
        assertEquals(1, videoFactory.sinks.size());

        bridge.transportEvents.add(new String[]{"video_bound", "video"});
        bridge.frames.add(frame(true, 4, "fresh"));
        fixture.controller.pollTickOffMainForTest();
        while (!main.isEmpty()) main.removeFirst().run();
        assertEquals(2, bridge.videoPresentedCalls.size());
        assertFalse(fixture.decoder.isBlanked());
        assertEquals(Collections.singletonList("fresh"), videoFactory.sinks.get(1).queued);
        assertEquals(0, videoFactory.sinks.get(1).releaseCalls);
    }

    /** The last window closed: its picture goes, everything else stays, and the next one shows. */
    @Test
    public void workWithoutAWindowKeepsSoundAndShowsTheNextOne() {
        Fixture fixture = createController();
        attach(fixture);
        fixture.decoder.setSurface(7, surface());
        bridge.frames.add(frame(true, 1, "idr"));
        fixture.controller.pollTickOffMainForTest();
        assertFalse(fixture.decoder.isBlanked());
        int videoBegins = bridge.videoBegins.size();
        bridge.controlOps.clear();

        bridge.noWindowOpen = true;
        for (int refusal = 0; refusal < 3; refusal++) {
            bridge.transportEvents.add(new String[]{"video_waiting", "video"});
            fixture.controller.pollTickOffMainForTest();
        }
        assertTrue(fixture.decoder.isBlanked());
        assertTrue(fixture.controller.isConnected());
        assertEquals("the native session asks on its own", videoBegins, bridge.videoBegins.size());
        assertEquals(0, countContaining(bridge.controlOps, "stop_"));

        bridge.noWindowOpen = false;
        bridge.transportEvents.add(new String[]{"video_bound", "video"});
        bridge.frames.add(frame(true, 2, "next"));
        fixture.controller.pollTickOffMainForTest();
        assertFalse(fixture.decoder.isBlanked());
        assertEquals(Collections.singletonList("next"), videoFactory.sinks.get(1).queued);
    }

    /** The native session knows the windows. The switcher only asks for the next one. */
    @Test
    public void theLastPictureStaysWhileTheNextWindowComes() {
        Fixture fixture = createController();
        attach(fixture);
        // As in the app: one surface for whichever window comes.
        fixture.decoder.setSurface(0, surface());
        bridge.frames.add(frame(true, 1, "idr"));
        fixture.controller.pollTickOffMainForTest();
        bridge.controlOps.clear();
        assertTrue(bridge.showNextWindow());
        assertEquals(Collections.singletonList("{\"op\":\"next_window\"}"), bridge.controlOps);

        byte[] bytes = "other".getBytes(StandardCharsets.UTF_8);
        bridge.frames.add(new WorkVideoDecoder.Frame(8, 1, "h264", 800, 600, 16_000L, true,
                60L, 1, bytes, 0, bytes.length));
        fixture.controller.pollTickOffMainForTest();
        assertEquals("a decoder of its own", 2, videoFactory.sinks.size());
        assertEquals(0, countContaining(bridge.controlOps, "request_keyframe"));
    }

    private static void lay(WorkSurfaceHost host, int width, int height) {
        host.measure(View.MeasureSpec.makeMeasureSpec(width, View.MeasureSpec.EXACTLY),
                View.MeasureSpec.makeMeasureSpec(height, View.MeasureSpec.EXACTLY));
        host.layout(0, 0, width, height);
    }

    private static void finger(WorkSurfaceHost host, int action, float x, float y) {
        MotionEvent event = MotionEvent.obtain(100, 200, action, x, y, 0);
        event.setSource(InputDevice.SOURCE_TOUCHSCREEN);
        host.dispatchTouchEvent(event);
        event.recycle();
    }

    private void confirmInput(Fixture fixture) {
        bridge.inputLive = true;
        bridge.transportEvents.add(new String[]{"bound", "input"});
        fixture.controller.pollLive();
    }

    private Fixture stillDesktop() {
        Fixture fixture = createController();
        attach(fixture);
        bridge.surfaces = List.of(new WorkSessionBridge.Surface(7, 1,
                WorkSessionBridge.SurfaceKind.DISPLAY, 0, 7, 1280, 720, true, true));
        bridge.videoLive = true;
        confirmInput(fixture);
        return fixture;
    }

    private static void pressRemoteButton(Activity screen, int source) {
        // Android delivers an unhandled gamepad A as D-pad Center outside the Activity.
        int flags = source == InputDevice.SOURCE_GAMEPAD ? KeyEvent.FLAG_FALLBACK : 0;
        KeyEvent down = new KeyEvent(1, 1, KeyEvent.ACTION_DOWN, KeyEvent.KEYCODE_DPAD_CENTER,
                0, 0, 0, 0, flags, source);
        assertTrue(screen.dispatchKeyEvent(down));
        screen.dispatchKeyEvent(KeyEvent.changeAction(down, KeyEvent.ACTION_UP));
        shadowOf(Looper.getMainLooper()).idle();
    }

    @Test public void toolbarTakesInputBackOnAStillDesktopOnlyWhenThePcAgrees() {
        try (var screen = Robolectric.buildActivity(WorkSurfaceHostTest.TestScreen.class).setup()) {
            Fixture fixture = stillDesktop();
            WorkHostState state = fixture.controller.state();
            WorkToolbar toolbar = new WorkToolbar(screen.get(), state, () -> { });
            state.addListener(changed -> toolbar.render());
            screen.get().setContentView(toolbar);
            ScreenShots.fit(screen.get(), 1920, 1080);
            Button button = toolbar.releaseInputButton();
            assertTrue(button.requestFocus());
            pressRemoteButton(screen.get(), InputDevice.SOURCE_DPAD);
            assertEquals("Input released", button.getText().toString());
            assertEquals("Take over", button.getContentDescription().toString());
            bridge.negotiationInFlight = true;
            pressRemoteButton(screen.get(), InputDevice.SOURCE_DPAD);
            assertTrue(bridge.inputBegins.isEmpty());
            // The input request made before release finishes after this press.
            bridge.negotiationInFlight = false;
            bridge.transportEvents.add(new String[]{"stopped", "input"});
            fixture.controller.pollLive();
            assertEquals(List.of("7:1"), bridge.inputBegins);
            assertEquals("Input released", button.getText().toString());
            assertEquals("Local input released.", state.lastMessage());
            assertTrue(fixture.controller.inputRouter().isInputReleased());

            bridge.transportEvents.add(new String[]{"refused", "input"});
            fixture.controller.pollLive();
            assertEquals("Input released", button.getText().toString());
            assertEquals(List.of("7:1"), bridge.inputBegins);
            pressRemoteButton(screen.get(), InputDevice.SOURCE_GAMEPAD);
            assertEquals(List.of("7:1", "7:1"), bridge.inputBegins);
            bridge.transportEvents.add(new String[]{"bound", "input"});
            fixture.controller.pollLive();
            assertEquals("Input released", button.getText().toString());
            bridge.inputLive = true;
            fixture.controller.pollLive();
            assertEquals("Release input", button.getText().toString());
            assertFalse(fixture.controller.inputRouter().isInputReleased());
            assertNull(state.lastMessage());
            fixture.controller.release();
        }
    }

    @Test public void failedBeginOrFocusLossLeavesControlReleasedUntilAnotherRequest() {
        Fixture fixture = stillDesktop();
        WorkSessionController controller = fixture.controller;
        controller.releaseLocalInput();
        bridge.beginInputResult = false;
        controller.requestLocalInput();
        bridge.beginInputResult = true;
        controller.pollLive();
        assertTrue(controller.state().isInputReleased());
        assertEquals(List.of("7:1"), bridge.inputBegins);

        controller.requestLocalInput();
        assertEquals(List.of("7:1", "7:1"), bridge.inputBegins);
        controller.onFocusLost();
        confirmInput(fixture);
        controller.onFocusGained();
        assertTrue(controller.state().isInputReleased());
        assertTrue(controller.inputRouter().isInputReleased());
        controller.release();
    }

    private static void pressInputShortcut(WorkInputRouter router) {
        int modifiers = KeyEvent.META_CTRL_ON | KeyEvent.META_ALT_ON | KeyEvent.META_SHIFT_ON;
        for (int repeat = 0; repeat <= 1; repeat++) {
            assertTrue(router.handleKeyEvent(new KeyEvent(1, 2, KeyEvent.ACTION_DOWN,
                    KeyEvent.KEYCODE_R, repeat, modifiers), true));
        }
        assertTrue(router.handleKeyEvent(new KeyEvent(KeyEvent.ACTION_UP, KeyEvent.KEYCODE_R), true));
    }

    @Test public void keyboardShortcutTogglesOncePerPressWithoutSendingR() {
        Fixture fixture = stillDesktop();
        WorkInputRouter router = fixture.controller.inputRouter();
        pressInputShortcut(router);
        assertTrue(router.isInputReleased());
        assertTrue(bridge.inputBegins.isEmpty());
        pressInputShortcut(router);
        assertEquals(List.of("7:1"), bridge.inputBegins);
        assertTrue(router.isInputReleased());
        confirmInput(fixture);
        assertFalse(router.isInputReleased());
        assertTrue(bridge.keys.isEmpty());
        fixture.controller.release();
    }

    @Test public void onlyATapOnThePictureTakesBackManuallyReleasedInput() {
        try (var screen = Robolectric.buildActivity(WorkSurfaceHostTest.TestScreen.class).setup()) {
            Fixture fixture = createController();
            attach(fixture);
            WorkSurfaceHost host = new WorkSurfaceHost(screen.get());
            screen.get().setContentView(host);
            fixture.controller.bindPrimarySurfaceHost(host);
            lay(host, 1000, 1000);
            fixture.decoder.setSurface(7, surface());
            fixture.decoder.decode(frame(true, 1, "idr"));
            assertFalse(host.isBlanked());
            fixture.controller.state().releaseLocalInput();
            bridge.inputBegins.clear();
            fixture.controller.onFocusGained();
            host.requestFocus();
            finger(host, MotionEvent.ACTION_DOWN, 500, 10); // Letterbox.
            finger(host, MotionEvent.ACTION_UP, 500, 10);
            finger(host, MotionEvent.ACTION_DOWN, 500, 500);
            finger(host, MotionEvent.ACTION_MOVE, 700, 500);
            finger(host, MotionEvent.ACTION_UP, 700, 500);
            assertTrue(fixture.controller.state().isInputReleased());
            assertTrue(bridge.inputBegins.isEmpty());

            finger(host, MotionEvent.ACTION_DOWN, 500, 500);
            finger(host, MotionEvent.ACTION_UP, 500, 500);
            assertEquals(List.of("7:1"), bridge.inputBegins);
            assertTrue(fixture.controller.state().isInputReleased());
            assertTrue(fixture.controller.inputRouter().isInputReleased());
            confirmInput(fixture);
            assertFalse(fixture.controller.state().isInputReleased());
            assertFalse(fixture.controller.inputRouter().isInputReleased());
            assertNull(fixture.controller.state().lastMessage());
            assertEquals(List.of("7:1"), bridge.inputBegins);
            assertTrue("The tap to resume must not click the PC", bridge.pointers.isEmpty());
            finger(host, MotionEvent.ACTION_DOWN, 500, 500);
            finger(host, MotionEvent.ACTION_UP, 500, 500);
            assertEquals(2, bridge.pointers.size());

            finger(host, MotionEvent.ACTION_DOWN, 500, 500);
            fixture.controller.releaseLocalInput();
            finger(host, MotionEvent.ACTION_UP, 500, 500);
            assertTrue("A finger already down before release cannot take control back",
                    fixture.controller.state().isInputReleased());
            fixture.controller.release();
        }
    }

    /** Touches the corners, the edges and the middle of the picture, then beside it. */
    private void touchEverywhere(WorkSurfaceHost host, int width, int height) {
        String what = width + "x" + height + " in " + host.getWidth() + "x" + host.getHeight();
        // The frame fills the view, and has to keep its shape there.
        float frameWidth = host.surfaceView().getLayoutParams().width;
        float frameHeight = host.surfaceView().getLayoutParams().height;
        assertEquals(what, frameWidth * 720 / 1280, frameHeight, 1f);
        // Where the PC puts the window in it, that is what shows.
        float inFrame = Math.min(1280f / width, 720f / height);
        float shownWidth = width * inFrame * frameWidth / 1280;
        float shownHeight = height * inFrame * frameHeight / 720;
        float fits = Math.min((float) host.getWidth() / width, (float) host.getHeight() / height);
        assertEquals(what + ": as large as it can be", fits * width, shownWidth, 1f);
        assertEquals(what + ": as large as it can be", fits * height, shownHeight, 1f);
        float left = (host.getWidth() - shownWidth) / 2;
        float top = (host.getHeight() - shownHeight) / 2;
        // As far off as one pixel of the screen or of the window.
        float nearX = Math.max(1f, width / shownWidth) * 1.5f;
        float nearY = Math.max(1f, height / shownHeight) * 1.5f;
        for (float x : new float[]{0.02f, 0.5f, 0.98f}) {
            for (float y : new float[]{0.02f, 0.5f, 0.98f}) {
                bridge.pointers.clear();
                finger(host, MotionEvent.ACTION_DOWN, left + x * shownWidth, top + y * shownHeight);
                finger(host, MotionEvent.ACTION_UP, left + x * shownWidth, top + y * shownHeight);
                assertEquals(what, 2, bridge.pointers.size());
                assertEquals(what, x * width, bridge.pointers.get(0)[2], nearX);
                assertEquals(what, y * height, bridge.pointers.get(0)[3], nearY);
            }
        }
        boolean beside = left > top;
        if (Math.max(left, top) < 3) return;
        float outX = beside ? left / 2 : host.getWidth() / 2f;
        float outY = beside ? host.getHeight() / 2f : top / 2;
        bridge.pointers.clear();
        finger(host, MotionEvent.ACTION_DOWN, outX, outY);
        finger(host, MotionEvent.ACTION_UP, outX, outY);
        assertEquals(what + ": there is no window", 0, bridge.pointers.size());

        // A finger that slides out of the picture lifts where it left it.
        finger(host, MotionEvent.ACTION_DOWN, host.getWidth() / 2f, host.getHeight() / 2f);
        finger(host, MotionEvent.ACTION_MOVE, beside ? left + 1 : outX, beside ? outY : top + 1);
        finger(host, MotionEvent.ACTION_MOVE, outX, outY);
        finger(host, MotionEvent.ACTION_UP, outX, outY);
        assertEquals(what, 3, bridge.pointers.size());
        assertEquals(WorkSessionBridge.INPUT_UP, (int) bridge.pointers.get(2)[0]);
        assertEquals(what, beside ? 0 : width / 2f, bridge.pointers.get(2)[2], nearX * 2);
        assertEquals(what, beside ? height / 2f : 0, bridge.pointers.get(2)[3], nearY * 2);
    }

    /** The PC sends each of them in a frame of 1280x720 with black bars. */
    @Test
    public void aTouchReachesWhatTheWindowShowsThereWhateverItsShape() {
        try (ActivityController<WorkSurfaceHostTest.TestScreen> screen =
                     Robolectric.buildActivity(WorkSurfaceHostTest.TestScreen.class).setup()) {
            Fixture fixture = createController();
            attach(fixture);
            WorkSurfaceHost host = new WorkSurfaceHost(screen.get());
            fixture.controller.bindPrimarySurfaceHost(host);
            fixture.decoder.setSurface(0, surface());
            int window = 20;
            for (int[] size : new int[][]{{800, 600}, {624, 441}, {1200, 150}, {150, 900},
                    {320, 200}, {1280, 720}, {1920, 1080}}) {
                window++;
                lay(host, 1000, 500);
                byte[] bytes = "idr".getBytes(StandardCharsets.UTF_8);
                bridge.frames.add(new WorkVideoDecoder.Frame(window, 1, "h264", 1280, 720,
                        size[0], size[1], 16_000L, true, 60L, 1, bytes, 0, bytes.length));
                fixture.controller.pollTickOffMainForTest();
                assertEquals(window, host.surfaceId());
                touchEverywhere(host, size[0], size[1]);
                // The device is turned, and no new picture comes.
                lay(host, 500, 1000);
                touchEverywhere(host, size[0], size[1]);
            }
        }
    }

    private static String apps(String state, String presentation) {
        return NativeApiFixtures.ok("{\"revision\":4,\"generation\":2,\"request_id\":3,\"apps\":["
                + "{\"app_id\":101,\"state\":\"" + state + "\"" + presentation + "}]}");
    }

    private String lastOperation() {
        return Json.parseObject(transport.arguments.get(transport.arguments.size() - 1))
                .getObject("operation").getString("op");
    }

    /** The switcher's list is as old as the last read, and programs are also closed at their own X. */
    @Test
    public void aTapOnARunningProgramReadsTheListAgainAndThenStartsOrShowsIt() {
        try (ActivityController<WorkSurfaceHostTest.TestScreen> screen =
                     Robolectric.buildActivity(WorkSurfaceHostTest.TestScreen.class).setup()) {
            Fixture fixture = createController();
            attach(fixture);
            WorkWindowSwitcher switcher =
                    new WorkWindowSwitcher(screen.get(), fixture.controller.state());
            fixture.host.switcher = switcher;
            transport.reply("pc", "workstation.apps", apps("running", ",\"presentation\":1"));
            fixture.controller.refreshApps();
            bridge.controlOps.clear();

            assertTrue(buttonWith(switcher, "101").performClick());
            assertEquals("list", lastOperation());
            assertEquals(Collections.singletonList("{\"op\":\"find_window\"}"), bridge.controlOps);
            bridge.controlOps.clear();

            String isOpen = "App 101 is already open. “Show the next one” leads to it.";
            assertTrue(buttonWith(switcher, "101").performClick());
            assertEquals("list", lastOperation());
            assertEquals("nothing is interrupted", Collections.emptyList(), bridge.controlOps);
            assertFalse("the only window is on the screen", textsOf(switcher).contains(isOpen));
            switcher.setWindows(1, 2);
            assertTrue(textsOf(switcher).contains(isOpen));
            assertTrue(buttonWith(switcher, "of 2").performClick());
            assertFalse(textsOf(switcher).contains(isOpen));

            transport.reply("pc", "workstation.apps", apps("running", ""));
            assertTrue(buttonWith(switcher, "101").performClick());
            assertEquals("list", lastOperation());
            assertEquals(Collections.emptyList(), bridge.controlOps);
            assertTrue(textsOf(switcher).contains("App 101 has no window yet."));
            transport.reply("pc", "workstation.apps", apps("running", ",\"presentation\":1"));
            fixture.controller.refreshApps();
            switcher.render();
            assertFalse(textsOf(switcher).contains("App 101 has no window yet."));
            transport.reply("pc", "workstation.apps", apps("running", ""));
            assertTrue(buttonWith(switcher, "101").performClick());
            assertTrue(textsOf(switcher).contains("App 101 has no window yet."));

            transport.reply("pc", "workstation.apps", apps("closed", ""));
            assertTrue(fixture.controller.state().apps().get(0).state.equals("running"));
            assertTrue(buttonWith(switcher, "101").performClick());
            assertEquals("launch", lastOperation());
            assertFalse(textsOf(switcher).contains("App 101 has no window yet."));
        }
    }

    /** The PC refuses to start a program a second time, which read like a failure of Work. */
    @Test
    public void launchInTheListAnswersForAProgramThatRunsAlready() {
        try (ActivityController<WorkSurfaceHostTest.TestScreen> screen =
                     Robolectric.buildActivity(WorkSurfaceHostTest.TestScreen.class).setup()) {
            Fixture fixture = createController();
            attach(fixture);
            WorkWindowSwitcher switcher = new WorkWindowSwitcher(screen.get(), fixture.controller.state());
            fixture.host.switcher = switcher;
            WorkSubViews views = new WorkSubViews(screen.get(), fixture.controller.state());
            views.setAppOpener(fixture.controller::openApp);
            views.selectTab(WorkSubViews.TAB_APPLICATIONS);
            String open = apps("running", ",\"presentation\":1");
            transport.reply("pc", "workstation.apps", open);
            fixture.controller.refreshApps();

            // One window, and it is on the screen. The bar was hidden.
            bridge.openWindows = 1;
            bridge.windowShown = 1;
            switcher.setWindows(1, 1);
            fixture.controller.onWorkStateChanged(fixture.controller.state());
            bridge.controlOps.clear();
            assertFalse(switcher.isOpen());
            assertTrue(buttonWith(views.appsList(), "Launch").performClick());
            assertEquals("list", lastOperation());
            assertEquals(View.VISIBLE, switcher.getVisibility());
            assertTrue(textsOf(switcher).contains("App 101 is already open."));
            // Then another window comes up, and the sentence goes. The bar stays.
            switcher.setWindows(1, 2);
            assertTrue(switcher.isOpen());
            assertFalse(textsOf(switcher).stream().anyMatch(text -> text.contains("already open")));

            // Behind another one, the bar leads to it.
            switcher.hide();
            bridge.openWindows = 2;
            switcher.setWindows(1, 2);
            assertTrue(buttonWith(views.appsList(), "Launch").performClick());
            assertEquals("list", lastOperation());
            assertEquals(View.VISIBLE, switcher.getVisibility());
            assertTrue(textsOf(switcher).contains("App 101 is already open. “Show the next one” leads to it."));

            switcher.hide();
            transport.reply("pc", "workstation.apps", apps("running", ""));
            assertTrue(buttonWith(views.appsList(), "Launch").performClick());
            assertEquals(View.VISIBLE, switcher.getVisibility());
            assertTrue(textsOf(switcher).contains("App 101 has no window yet."));
            views.dispose();
        }
    }

    /** Work opens its first program itself, so the list of the visit before may say "closed". */
    @Test
    public void launchInTheListAsksThePcFirst() {
        try (ActivityController<WorkSurfaceHostTest.TestScreen> screen =
                     Robolectric.buildActivity(WorkSurfaceHostTest.TestScreen.class).setup()) {
            Fixture fixture = createController();
            attach(fixture);
            WorkSubViews views = new WorkSubViews(screen.get(), fixture.controller.state());
            views.setAppOpener(fixture.controller::openApp);
            views.selectTab(WorkSubViews.TAB_APPLICATIONS);
            transport.reply("pc", "workstation.apps", apps("closed", ""));
            fixture.controller.refreshApps();
            transport.reply("pc", "workstation.apps", apps("running", ",\"presentation\":1"));
            assertTrue(buttonWith(views.appsList(), "Launch").performClick());
            assertEquals("list", lastOperation());

            transport.reply("pc", "workstation.apps", apps("closed", ""));
            assertTrue(buttonWith(views.appsList(), "Launch").performClick());
            assertEquals("launch", lastOperation());
            views.dispose();
        }
    }

    /** The PC answers a start without control with 403, and that ends the visit. */
    @Test
    public void aVisitWithoutControlStartsNoProgram() {
        Fixture fixture = createController();
        attach(fixture);
        transport.reply("pc", "workstation.status", NativeApiFixtures.ok(
                STATUS_ACTIVE.replace("\"control\":true", "\"control\":false")));
        fixture.controller.refresh(true);
        assertFalse(fixture.controller.state().grants().control);
        transport.reply("pc", "workstation.apps", apps("closed", ""));
        fixture.controller.openApp(101);
        assertEquals("list", lastOperation());
        assertNotNull(fixture.controller.attachedTicketToken());
    }

    @Test
    public void aNewWindowIsFoundEvenWhenTheCurrentWindowStandsStill() {
        Fixture fixture = createController();
        attach(fixture);
        long[] now = {0L};
        fixture.controller.clockNs = () -> now[0];
        fixture.controller.setHostVersionSupplier(() -> "8.1.1");
        bridge.openWindows = 1;
        fixture.controller.pollTickOffMainForTest();
        transport.reply("pc", "workstation.apps", apps("running", ""));
        fixture.controller.launchApp(101);
        bridge.controlOps.clear();
        transport.reply("pc", "workstation.apps", apps("running", ",\"presentation\":1"));
        for (int step = 1; step <= 80; step++) {
            now[0] += 20_000_000L;
            fixture.controller.pollTickOffMainForTest();
        }
        assertEquals(Collections.singletonList("{\"op\":\"find_window\"}"), bridge.controlOps);
    }

    @Test
    public void lookingForAWindowDisturbsNeitherInputNorPicture() {
        Fixture fixture = createController();
        attach(fixture);
        long[] now = {0L};
        fixture.controller.clockNs = () -> now[0];
        fixture.controller.setHostVersionSupplier(() -> "8.1.1");
        fixture.decoder.setSurface(7, surface());
        bridge.openWindows = 1;
        bridge.frames.add(frame(true, 1, "1"));
        fixture.controller.pollTickOffMainForTest();
        transport.reply("pc", "workstation.apps", apps("running", ""));
        fixture.controller.launchApp(101);
        assertEquals("launch", lastOperation());
        bridge.controlOps.clear();
        int released = bridge.releaseInputCount;
        int asked = transport.calls.size();

        for (int number = 2; number <= 101; number++) {
            now[0] += 200_000_000L;
            // The PC doesn't answer for a while.
            if (number == 50) transport.replies.remove("pc|workstation.apps");
            if (number == 80) transport.reply("pc", "workstation.apps", apps("running", ""));
            bridge.frames.add(frame(false, number, String.valueOf(number)));
            videoFactory.sinks.get(0).room = 2;
            fixture.controller.pollTickOffMainForTest();
        }
        int reads = transport.calls.size() - asked;
        assertTrue(reads + " reads in 20 s", reads >= 10 && reads <= 14);
        assertEquals("list", lastOperation());
        assertEquals(released, bridge.releaseInputCount);
        assertEquals(Collections.emptyList(), bridge.controlOps);
        assertEquals("the same decoder all the time", 1, videoFactory.sinks.size());
        assertEquals(101, videoFactory.sinks.get(0).queued.size());
        assertFalse(fixture.decoder.isBlanked());
        assertEquals(Collections.emptyList(), fixture.host.errors);

        transport.reply("pc", "workstation.apps", apps("running", ",\"presentation\":1"));
        now[0] += 2_000_000_000L;
        fixture.controller.pollTickOffMainForTest();
        assertEquals(Collections.singletonList("{\"op\":\"find_window\"}"), bridge.controlOps);
    }

    /** There a list that can't be read ends Work, and it can't be read while a dialog is open. */
    @Test
    public void onAnOlderPcOnlyATapReadsTheList() {
        onlyATapReadsTheList("8.1.0");
    }

    @Test
    public void onAPcOfUnknownVersionOnlyATapReadsTheList() {
        onlyATapReadsTheList(null);
    }

    private void onlyATapReadsTheList(@Nullable String version) {
        try (ActivityController<WorkSurfaceHostTest.TestScreen> screen =
                     Robolectric.buildActivity(WorkSurfaceHostTest.TestScreen.class).setup()) {
            Fixture fixture = createController();
            attach(fixture);
            long[] now = {0L};
            fixture.controller.clockNs = () -> now[0];
            fixture.controller.setHostVersionSupplier(() -> version);
            fixture.decoder.setSurface(7, surface());
            WorkWindowSwitcher switcher =
                    new WorkWindowSwitcher(screen.get(), fixture.controller.state());
            fixture.host.switcher = switcher;
            bridge.openWindows = 1;
            transport.reply("pc", "workstation.apps", apps("running", ""));
            fixture.controller.launchApp(101);
            for (int round = 0; round < 2; round++) {
                int asked = transport.calls.size();
                for (int turn = 0; turn < 70; turn++) {
                    now[0] += 1_000_000_000L;
                    fixture.controller.pollTickOffMainForTest();
                }
                assertEquals(0, countContaining(new ArrayList<>(transport.calls)
                        .subList(asked, transport.calls.size()), "workstation.apps"));
                assertTrue(buttonWith(switcher, "101").performClick());
                assertEquals("list", lastOperation());
                assertTrue(textsOf(switcher).contains("App 101 has no window yet."));
            }
            bridge.controlOps.clear();

            transport.reply("pc", "workstation.apps", NativeApiFixtures.ok(
                    "{\"revision\":4,\"generation\":2,\"request_id\":3,\"apps\":["
                    + "{\"app_id\":101,\"state\":\"running\",\"presentation\":1},"
                    + "{\"app_id\":102,\"state\":\"running\",\"presentation\":1}]}"));
            assertTrue(buttonWith(switcher, "101").performClick());
            assertEquals(1, countContaining(bridge.controlOps, "find_window"));
        }
    }

    private static List<String> textsOf(ViewGroup views) {
        List<String> texts = new ArrayList<>();
        for (int i = 0; i < views.getChildCount(); i++) {
            View view = views.getChildAt(i);
            if (view.getVisibility() != View.VISIBLE) continue;
            if (view instanceof TextView) texts.add(((TextView) view).getText().toString());
            if (view instanceof ViewGroup) texts.addAll(textsOf((ViewGroup) view));
        }
        return texts;
    }

    private static Button buttonWith(ViewGroup views, String text) {
        for (int i = 0; i < views.getChildCount(); i++) {
            View view = views.getChildAt(i);
            if (view instanceof Button && ((Button) view).getText().toString().contains(text)) {
                return (Button) view;
            }
            Button inside = view instanceof ViewGroup ? buttonWith((ViewGroup) view, text) : null;
            if (inside != null) return inside;
        }
        return null;
    }

    /** The old video asked for a keyframe in the round that brings the new one, which starts with one. */
    @Test
    public void aRequestForTheVideoBeforeDoesNotRestartTheNewOne() {
        Fixture fixture = createController();
        attach(fixture);
        fixture.decoder.setSurface(7, surface());
        bridge.controlOps.clear();
        bridge.transportEvents.add(new String[]{"video", null});
        bridge.transportEvents.add(new String[]{"video_bound", "video"});
        bridge.keyframeRequests.addAll(Arrays.asList(false, true, false));
        fixture.controller.pollTickOffMainForTest();
        assertEquals(0, countContaining(bridge.controlOps, "request_keyframe"));

        bridge.transportEvents.add(new String[]{"video", null});
        bridge.keyframeRequests.addAll(Arrays.asList(false, true));
        fixture.controller.pollTickOffMainForTest();
        assertEquals(1, countContaining(bridge.controlOps, "request_keyframe"));
    }

    /** A burst fills the decoder faster than it decodes: the rest waits in the session's queue, in order. */
    @Test
    public void picturesWaitForABusyDecoderInsteadOfRestartingTheVideo() {
        Fixture fixture = createController();
        attach(fixture);
        fixture.decoder.setSurface(7, surface());
        bridge.frames.add(frame(true, 1, "1"));
        fixture.controller.pollTickOffMainForTest();
        FakeSink sink = videoFactory.sinks.get(0);
        sink.room = 2;
        bridge.controlOps.clear();
        for (int number = 2; number <= 5; number++) {
            bridge.frames.add(frame(false, number, String.valueOf(number)));
        }
        fixture.controller.pollTickOffMainForTest();
        assertEquals(Arrays.asList("1", "2", "3"), sink.queued);
        assertEquals(2, bridge.frames.size());
        sink.room = 2;
        fixture.controller.pollTickOffMainForTest();
        assertEquals(Arrays.asList("1", "2", "3", "4", "5"), sink.queued);
        assertEquals(0, sink.releaseCalls);
        assertFalse(fixture.decoder.isBlanked());
        assertEquals(0, countContaining(bridge.controlOps, "request_keyframe"));
    }

    @Test
    public void backgroundPlaybackStopDiscardsPartialPcmBeforeDelayedUiAndReenable() {
        Deque<Runnable> main = new ArrayDeque<>();
        Fixture fixture = attachWithQueuedMain(main);
        bridge.audio.add(new short[]{1, 2});
        fixture.controller.pollTickOffMainForTest();
        FakeAudioSink old = audioFactory.sinks.get(0);
        old.capacity = 2;
        bridge.audio.add(new short[]{3, 4, 5, 6});
        bridge.audioDeadlines.add(System.nanoTime() + 30_000_000_000L);
        fixture.controller.pollTickOffMainForTest();
        assertArrayEquals(new short[]{3, 4}, old.writes.get(1));
        old.capacity = Integer.MAX_VALUE;
        bridge.transportEvents.add(new String[]{"stopped", "playback"});
        fixture.controller.pollTickOffMainForTest();
        assertFalse(main.isEmpty());
        assertTrue(fixture.controller.isConnected());
        assertTrue(old.events.contains("pause+flush"));
        assertTrue(old.events.contains("release"));
        assertFalse(fixture.audioPlayer.isEnabled());
        short[] stale = {7, 8};
        bridge.audio.add(stale);
        fixture.controller.pollTickOffMainForTest();
        assertArrayEquals(new short[]{0, 0}, stale);
        assertEquals(2, old.writes.size());
        assertEquals(1, audioFactory.sinks.size());

        fixture.controller.takeInput();
        int begins = countContaining(bridge.controlOps, "begin_audio");
        bridge.audio.add(new short[]{9, 10});
        fixture.controller.pollTickOffMainForTest();
        while (!main.isEmpty()) main.removeFirst().run();
        assertEquals(begins, countContaining(bridge.controlOps, "begin_audio"));
        assertTrue(fixture.audioPlayer.isEnabled());
        assertEquals(2, audioFactory.sinks.size());
        FakeAudioSink fresh = audioFactory.sinks.get(1);
        assertArrayEquals(new short[]{9, 10}, fresh.writes.get(0));
        assertFalse(fresh.events.contains("release"));
    }

    @Test
    public void playbackRefusalBeforeUiDispatchRetiresTheOutstandingRequest() {
        Deque<Runnable> main = new ArrayDeque<>();
        Fixture fixture = attachWithQueuedMain(main);
        assertEquals(1, countContaining(bridge.controlOps, "begin_audio"));
        bridge.transportEvents.add(new String[]{"refused", "playback"});
        fixture.controller.pollTickOffMainForTest();
        assertFalse(main.isEmpty());
        // A grant refresh can run before the queued poll callback.
        fixture.controller.applyStatusJson(Json.parseObject(STATUS_REVOKED));
        while (!main.isEmpty()) main.removeFirst().run();
        assertFalse(fixture.audioPlayer.isEnabled());
        assertEquals(0, countContaining(bridge.controlOps, "stop_audio"));
    }

    @Test
    public void freshAttachmentAfterHostStopsCanDecodeAndPlayAgain() {
        Fixture fixture = createController();
        bridge.reconnectSupported = true;
        bridge.reconnectResult = true;
        attach(fixture);
        bridge.transportEvents.add(new String[]{"stopped", "video"});
        bridge.transportEvents.add(new String[]{"refused", "playback"});
        fixture.controller.pollTickOffMainForTest();
        assertFalse(fixture.audioPlayer.isEnabled());
        bridge.connected = false;
        fixture.controller.pollLive();
        assertFalse(fixture.controller.isConnected());

        transport.reply("pc", "workstation.session", NativeApiFixtures.ok(TICKET_JSON
                .replace("opaque-attachment", "reconnected-token")
                .replace("\"request_id\":1", "\"request_id\":2")));
        fixture.controller.resume();
        assertTrue(fixture.controller.isConnected());
        assertEquals("reconnected-token", fixture.controller.attachedTicketToken());
        fixture.decoder.setSurface(7, surface());
        bridge.frames.add(frame(true, 5, "new"));
        bridge.audio.add(new short[]{11, 12});
        fixture.controller.pollTickOffMainForTest();
        assertEquals(Collections.singletonList("new"), videoFactory.sinks.get(0).queued);
        assertArrayEquals(new short[]{11, 12}, audioFactory.sinks.get(0).writes.get(0));
    }

    @Test
    public void retryPendingDrainsFinalPartialBlockWhenPollReturnsEmpty() {
        Fixture fixture = createController();
        attach(fixture);
        fixture.controller.pollLive();
        bridge.audio.add(new short[]{1, 2, 3, 4});
        fixture.controller.pollLive();
        assertEquals(1, audioFactory.sinks.size());
        FakeAudioSink sink = audioFactory.sinks.get(0);
        assertEquals(1, sink.writes.size());

        sink.capacity = 0;
        bridge.audio.add(new short[]{5, 6, 7, 8});
        fixture.controller.pollLive();
        assertEquals("A full sink keeps the final block pending", 1, sink.writes.size());

        // Native poll now returns no new audio; the controller still retries the pending tail.
        sink.capacity = Integer.MAX_VALUE;
        fixture.controller.pollLive();
        assertEquals(2, sink.writes.size());
        assertArrayEquals(new short[]{5, 6, 7, 8}, sink.writes.get(1));
    }

    @Test
    public void expiredDrainedAudioDeadlineIsDroppedBeforeStartingSink() {
        Fixture fixture = createController();
        attach(fixture);
        short[] stale = {1, 2, 3, 4};
        bridge.audio.add(stale);
        bridge.audioDeadlines.add(System.nanoTime() - 1_000_000L);
        fixture.controller.pollLive();
        assertTrue("Expired audio must not open the AudioTrack sink",
                audioFactory.sinks.isEmpty());
        assertFalse(fixture.audioPlayer.isPlaying());
        assertArrayEquals("Expired samples are wiped", new short[4], stale);
    }

    @Test
    public void revokingGrantsStopsAudioAndClipboardImmediately() {
        Fixture fixture = createController();
        attach(fixture);
        fixture.controller.pollLive();
        bridge.audio.add(new short[]{1, 2, 3, 4});
        fixture.controller.pollLive();
        assertEquals(1, audioFactory.sinks.size());
        FakeAudioSink sink = audioFactory.sinks.get(0);
        assertTrue(fixture.audioPlayer.isPlaying());
        assertTrue(fixture.clipboardBridge.isListening());

        fixture.controller.applyStatusJson(Json.parseObject(STATUS_REVOKED));
        assertFalse(fixture.audioPlayer.isPlaying());
        assertFalse(fixture.audioPlayer.isEnabled());
        assertTrue(sink.events.contains("pause+flush"));
        assertTrue(sink.events.contains("release"));
        assertFalse(fixture.clipboardBridge.isListening());
        assertTrue(clipboard.listener == null);
        assertTrue(countContaining(bridge.controlOps, "stop_audio") >= 1);
        assertTrue(countContaining(bridge.controlOps, "stop_clipboard") >= 1);

        bridge.audio.add(new short[]{5, 6, 7, 8});
        bridge.clipboard = new WorkSessionBridge.ClipboardText(9, "must not paste");
        clipboard.text = null;
        int writesBefore = clipboard.writeCalls;
        fixture.controller.pollLive();
        assertEquals("Revoked audio blocks never restart playback",
                Arrays.asList("start", "write:4", "pause+flush", "release"), sink.events);
        assertNull(clipboard.text);
        assertEquals(writesBefore, clipboard.writeCalls);
        clipboard.changeLocal("revoked local");
        assertNull("Local copies are refused after write grant revocation", bridge.copiedText);
    }

    @Test
    public void channelStopEventAlsoImmediatelyStopsPlaybackAndClipboard() {
        Fixture fixture = createController();
        attach(fixture);
        fixture.controller.pollLive();
        assertTrue(fixture.audioPlayer.isEnabled());
        assertTrue(fixture.clipboardBridge.isListening());
        bridge.pollEvent = "stopped";
        bridge.pollService = "playback";
        fixture.controller.pollLive();
        assertFalse(fixture.audioPlayer.isEnabled());
        fixture.controller.pollLive();
        assertFalse("A host-stopped channel stays stopped while the grant is unchanged",
                fixture.audioPlayer.isEnabled());
        fixture.controller.takeInput();
        assertTrue(fixture.audioPlayer.isEnabled());
        bridge.pollEvent = "refused";
        bridge.pollService = "clipboard";
        fixture.controller.pollLive();
        assertFalse(fixture.clipboardBridge.isListening());
        fixture.controller.takeInput();
        assertTrue(fixture.clipboardBridge.isListening());
    }

    @Test
    public void decodeErrorAndSurfaceChangeRequestKeyframeThroughController() {
        Fixture fixture = createController();
        attach(fixture);
        fixture.decoder.setSurface(7, surface());
        assertTrue(bridge.controlOps.contains("{\"op\":\"request_keyframe\"}"));
        bridge.frames.add(frame(false, 1, "orphan-delta"));
        fixture.controller.pollLive();
        assertTrue(videoFactory.sinks.isEmpty());
        assertTrue("Outstanding surface IDR request is not spammed per dropped delta",
                countContaining(bridge.controlOps, "request_keyframe") >= 1);

        bridge.frames.add(frame(true, 2, "recovered"));
        fixture.controller.pollLive();
        assertEquals(1, videoFactory.sinks.size());
        assertEquals(Collections.singletonList("recovered"), videoFactory.sinks.get(0).queued);
        bridge.controlOps.clear();
        videoFactory.sinks.get(0).queueResult = false;
        bridge.frames.add(frame(false, 3, "decode-fails"));
        fixture.controller.pollLive();
        assertTrue(videoFactory.sinks.get(0).releaseCalls >= 1);
        assertTrue(fixture.decoder.isBlanked());
        assertTrue(bridge.controlOps.contains("{\"op\":\"request_keyframe\"}"));
    }

    @Test
    public void pauseAndHandoffClearAndBlankAllMedia() {
        Fixture fixture = createController();
        attach(fixture);
        fixture.decoder.setSurface(7, surface());
        bridge.frames.add(frame(true, 1, "idr"));
        bridge.audio.add(new short[]{1, 2, 3, 4});
        fixture.controller.pollLive();
        assertTrue(fixture.decoder.hasCodec());
        assertFalse(fixture.decoder.isBlanked());
        FakeSink videoSink = videoFactory.sinks.get(0);
        FakeAudioSink audioSink = audioFactory.sinks.get(0);

        // Activity pause blanks video and releases codec/audio/clipboard immediately.
        fixture.controller.onPause();
        assertTrue(fixture.decoder.isBlanked());
        assertFalse(fixture.decoder.hasCodec());
        assertTrue(videoSink.releaseCalls >= 1);
        assertFalse(fixture.audioPlayer.isPlaying());
        assertTrue(audioSink.events.contains("release"));
        assertFalse(fixture.clipboardBridge.isListening());

        // Resume and re-attach media state, then hand off control.
        fixture.controller.onResume();
        bridge.controlOps.clear();
        fixture.decoder.setSurface(7, surface());
        bridge.frames.add(frame(true, 2, "idr-2"));
        bridge.audio.add(new short[]{5, 6, 7, 8});
        fixture.controller.pollLive();
        assertTrue(fixture.decoder.hasCodec());
        FakeSink secondVideo = videoFactory.sinks.get(videoFactory.sinks.size() - 1);
        FakeAudioSink secondAudio = audioFactory.sinks.get(audioFactory.sinks.size() - 1);

        transport.reply("pc", "workstation.session",
                NativeApiFixtures.ok(HANDOFF_RELEASED_JSON));
        fixture.controller.handoff();
        assertTrue(fixture.decoder.isBlanked());
        assertTrue(secondVideo.releaseCalls >= 1);
        assertTrue(secondAudio.events.contains("pause+flush"));
        assertTrue(secondAudio.events.contains("release"));
        assertFalse(fixture.clipboardBridge.isListening());
        assertEquals(1, bridge.detachCount);
    }

    @Test
    public void connectionLossObservedByPollClearsAndBlanksAllMedia() {
        Fixture fixture = createController();
        attach(fixture);
        fixture.decoder.setSurface(7, surface());
        bridge.frames.add(frame(true, 1, "idr"));
        bridge.audio.add(new short[]{1, 2, 3, 4});
        fixture.controller.pollLive();
        assertTrue(fixture.decoder.hasCodec());
        FakeSink videoSink = videoFactory.sinks.get(0);
        FakeAudioSink audioSink = audioFactory.sinks.get(0);
        assertTrue(fixture.clipboardBridge.isListening());

        bridge.connected = false;
        fixture.controller.pollLive();
        assertTrue(fixture.decoder.isBlanked());
        assertTrue(videoSink.releaseCalls >= 1);
        assertTrue(audioSink.events.contains("pause+flush"));
        assertTrue(audioSink.events.contains("release"));
        assertFalse(fixture.audioPlayer.isPlaying());
        assertFalse(fixture.clipboardBridge.isListening());
        assertEquals(1, bridge.detachCount);
        assertNull(fixture.controller.attachedTicketToken());
    }

    @Test
    public void aCopyFromWorkStaysWhileResumingIsOfferedAndGoesWhenWorkIsOver() {
        String detached = STATUS_ACTIVE.replace("\"phase\":\"active\"", "\"phase\":\"detached\"")
                .replaceFirst("\"controller\":\\{[^}]*\\},", "").replace("\"revision\":7", "\"revision\":8");
        String[] ends = {
                detached.replace("\"phase\":\"detached\"", "\"phase\":\"ended\""),
                STATUS_ACTIVE.replace("\"revision\":7", "\"revision\":8").replace("\"device\":\"Laptop\"", "\"device\":\"Somebody else's\""),
                detached.replace("\"clipboard_read\":true", "\"clipboard_read\":false"),
        };
        bridge.reconnectSupported = true;
        for (String end : ends) {
            Fixture fixture = createController();
            attach(fixture);
            int before = clipboard.clears;
            bridge.connected = false;
            fixture.controller.pollLive();
            assertTrue(fixture.controller.state().isDetached());
            for (int i = 0; i < 2; i++) {
                transport.reply("pc", "workstation.status", NativeApiFixtures.ok(detached));
                fixture.controller.refresh(true);
                assertEquals(before, clipboard.clears);
            }
            transport.reply("pc", "workstation.status", NativeApiFixtures.ok(end));
            fixture.controller.refresh(true);
            assertEquals(end, before + 1, clipboard.clears);
            fixture.controller.release();
        }
        // Closing Nightjar's Work without an answer to the offer is leaving it too.
        Fixture fixture = createController();
        attach(fixture);
        bridge.connected = false;
        fixture.controller.pollLive();
        int before = clipboard.clears;
        fixture.controller.release();
        assertTrue("Closing Work takes its copy back", clipboard.clears > before);
    }

    @Test
    public void aCopyFromWorkStaysWhileThePcHasNotNoticedTheLostConnection() {
        String detached = STATUS_ACTIVE.replace("\"phase\":\"active\"", "\"phase\":\"detached\"")
                .replaceFirst("\"controller\":\\{[^}]*\\},", "").replace("\"revision\":7", "\"revision\":8");
        // The same name on another visit is somebody else, or this device's Work on another screen.
        String takenOver = STATUS_ACTIVE.replace("\"revision\":7", "\"revision\":8")
                .replace("1792303200000", "1792303260000");
        bridge.reconnectSupported = true;
        for (String then : new String[]{detached, takenOver}) {
            Fixture fixture = createController();
            List<Runnable> later = new ArrayList<>();
            fixture.controller.setLaterForTest((step, delayMs) -> later.add(step));
            attach(fixture);
            transport.reply("pc", "workstation.status", NativeApiFixtures.ok(STATUS_ACTIVE));
            fixture.controller.refresh(true);
            assertTrue(later.isEmpty());
            int before = clipboard.clears;
            bridge.connected = false;
            fixture.controller.pollLive();
            transport.reply("pc", "workstation.status", NativeApiFixtures.ok(STATUS_ACTIVE));
            fixture.controller.refresh(true);
            for (int i = 0; i < 2; i++) {
                assertTrue("Work still offers to resume", fixture.controller.state().isDetached());
                assertTrue(fixture.controller.state().hasRetainedResumeState());
                assertEquals(before, clipboard.clears);
                assertEquals("One question at a time", 1, later.size());
                if (i == 0) later.remove(0).run();
            }
            transport.reply("pc", "workstation.status", NativeApiFixtures.ok(then));
            later.remove(0).run();
            boolean over = then.equals(takenOver);
            assertEquals(then, over ? before + 1 : before, clipboard.clears);
            assertEquals(!over, fixture.controller.state().hasRetainedResumeState());
            assertTrue("The PC has answered", later.isEmpty());
            fixture.controller.release();
        }
    }

    /** The PC hangs up first and needs some more seconds until Work has ended. */
    @Test
    public void endingWorkOffersNothingToResumeUntilThePcSaysWhatBecameOfIt() {
        String detachedJson = STATUS_ACTIVE.replace("\"phase\":\"active\"", "\"phase\":\"detached\"")
                .replaceFirst("\"controller\":\\{[^}]*\\},", "").replace("\"revision\":7", "\"revision\":8");
        String none = "{\"error\":{\"kind\":\"network\",\"message\":\"timed out\"}}";
        String named = NativeApiFixtures.ok(STATUS_ACTIVE);
        String detached = NativeApiFixtures.ok(detachedJson);
        String ended = NativeApiFixtures.ok(detachedJson.replace("\"phase\":\"detached\"", "\"phase\":\"ended\""));
        String over = "Signed out of the second desktop.";
        String lost = "Resume to reconnect to the second desktop.";
        // Whether somebody ended Work, what is said at last, and the PC's answer to each question after the loss.
        Object[][] cases = {
                {true, over, named, named, named, ended},
                {true, over, none, none, ended},
                {true, lost, named, none, none, none},
                {true, lost, named, detached},
                {false, over, named, ended},
        };
        bridge.reconnectSupported = true;
        for (Object[] c : cases) {
            String name = java.util.Arrays.toString(c);
            boolean asked = (boolean) c[0];
            List<Runnable> answers = new ArrayList<>();
            Runnable hear = () -> {
                while (!answers.isEmpty()) answers.remove(0).run();
            };
            List<Runnable> later = new ArrayList<>();
            Fixture fixture = createController(answers::add);
            fixture.controller.setLaterForTest((step, delayMs) -> later.add(step));
            fixture.controller.setRefreshStatusAfterTransitionsForTest(true);
            WorkHostState state = fixture.controller.state();
            transport.reply("pc", "workstation.status", named);
            fixture.controller.refresh(true);
            hear.run();
            transport.reply("pc", "workstation.session", NativeApiFixtures.ok(TICKET_JSON));
            fixture.controller.start();
            hear.run();
            fixture.controller.refresh(true);
            hear.run();
            assertFalse(name, state.isEnding());
            transport.reply("pc", "workstation.session", NativeApiFixtures.ok(HANDOFF_RELEASED_JSON));
            if (asked) {
                state.end(true);
                assertTrue("from the press on: " + name, state.isEnding());
                assertEquals(name, "Signing out of the second desktop…", state.lastMessage());
            }
            bridge.connected = false;
            fixture.controller.pollLive();
            for (int i = 2; i < c.length; i++) {
                assertEquals(name + i, asked ? "Signing out of the second desktop…" : lost, state.lastMessage());
                assertEquals(name + i, asked, state.isEnding());
                assertTrue(name + i, state.hasRetainedResumeState());
                transport.reply("pc", "workstation.status", (String) c[i]);
                if (i > 2) later.remove(0).run();
                hear.run();
            }
            assertEquals(name, c[1], state.lastMessage());
            assertFalse(name, state.isEnding());
            assertEquals(name, c[1] == lost, state.hasRetainedResumeState());
            fixture.controller.release();
        }
    }

    /** A PC that answers an End at once is asked until its status says that Work is over. */
    @Test
    public void aPcThatIsStillEndingWorkIsAskedAgain() {
        String ended = STATUS_ACTIVE.replace("\"phase\":\"active\"", "\"phase\":\"ended\"")
                .replaceFirst("\"controller\":\\{[^}]*\\},", "");
        List<Runnable> later = new ArrayList<>();
        Fixture fixture = createController();
        fixture.controller.setLaterForTest((step, delayMs) -> later.add(step));
        WorkHostState state = fixture.controller.state();
        transport.reply("pc", "workstation.status",
                NativeApiFixtures.ok(ended.replaceFirst("\\{", "{\"ending\":true,")));
        fixture.controller.refresh(true);
        assertEquals("Signing out of the second desktop…", state.lastMessage());
        transport.reply("pc", "workstation.status", NativeApiFixtures.ok(ended));
        later.remove(0).run();
        assertEquals("Signed out of the second desktop.", state.lastMessage());
        assertTrue(later.isEmpty());
        fixture.controller.release();
    }

    /** Wi-Fi is gone for a while: the PC gives no answer, comes back and Work is resumed. */
    @Test
    public void workCanBeResumedAfterTheNetworkWasAwayAndItsCopyStays() {
        String none = "{\"error\":{\"kind\":\"network\",\"message\":\"timed out\"}}";
        String detached = STATUS_ACTIVE.replace("\"phase\":\"active\"", "\"phase\":\"detached\"")
                .replaceFirst("\"controller\":\\{[^}]*\\},", "").replace("\"revision\":7", "\"revision\":8");
        bridge.reconnectSupported = true;
        Fixture fixture = createController();
        WorkSessionController controller = fixture.controller;
        List<Runnable> later = new ArrayList<>();
        List<Long> waits = new ArrayList<>();
        controller.setLaterForTest((step, delayMs) -> {
            later.add(step);
            waits.add(delayMs);
        });
        controller.setRefreshStatusAfterTransitionsForTest(true);
        attach(fixture);
        int before = clipboard.clears;
        bridge.connected = false;
        transport.reply("pc", "workstation.status", none);
        controller.pollLive();
        for (int i = 0; i < 5; i++) {
            assertTrue("Work still offers to resume", controller.state().isDetached());
            assertTrue(controller.isKept());
            assertEquals("Resume to reconnect to the second desktop.", controller.state().lastMessage());
            assertEquals(before, clipboard.clears);
            assertEquals(1, later.size());
            // Somebody taps Resume too early.
            transport.reply("pc", "workstation.session", none);
            if (i == 4) controller.state().resume();
            assertTrue(controller.isKept());
            if (i < 4) later.remove(0).run();
        }
        assertEquals(java.util.Arrays.asList(2000L, 4000L, 8000L, 10000L, 10000L), waits);
        transport.reply("pc", "workstation.status", NativeApiFixtures.ok(detached));
        later.remove(0).run();
        assertTrue("The PC has answered", later.isEmpty());
        transport.reply("pc", "workstation.session", NativeApiFixtures.ok(
                TICKET_JSON.replace("opaque-attachment", "second-attachment")));
        transport.reply("pc", "workstation.status", NativeApiFixtures.ok(
                STATUS_ACTIVE.replace("\"revision\":7", "\"revision\":9")));
        controller.state().resume();
        assertTrue(controller.isConnected());
        assertTrue(controller.state().attachmentContinuedRetainedState(
                controller.state().currentAttachmentIdentity()));
        assertEquals("The same Work goes on", before, clipboard.clears);
        controller.release();
    }

    @Test
    public void aQuestionAfterALossWaitsForTheAnswerToTheOneBefore() {
        List<Runnable> answers = new ArrayList<>();
        bridge.reconnectSupported = true;
        Fixture fixture = createController(answers::add);
        List<Runnable> later = new ArrayList<>();
        fixture.controller.setLaterForTest((step, delayMs) -> later.add(step));
        transport.reply("pc", "workstation.status", NativeApiFixtures.ok(STATUS_ACTIVE));
        fixture.controller.refresh(true);
        transport.reply("pc", "workstation.session", NativeApiFixtures.ok(TICKET_JSON));
        fixture.controller.start();
        while (!answers.isEmpty()) answers.remove(0).run();
        assertTrue(fixture.controller.isConnected());
        bridge.connected = false;
        fixture.controller.pollLive();
        while (!answers.isEmpty()) answers.remove(0).run();
        assertEquals(1, later.size());
        transport.reply("pc", "workstation.status", "{\"error\":{\"kind\":\"network\",\"message\":\"timed out\"}}");
        later.remove(0).run();
        assertEquals("the answer is on its way", 1, answers.size());
        assertTrue(later.isEmpty());
        while (!answers.isEmpty()) answers.remove(0).run();
        assertEquals(1, later.size());

        // Somebody else asked, such as the loss itself or a press on Refresh.
        fixture.controller.state().refreshStatus();
        assertEquals(1, answers.size());
        later.remove(0).run();
        assertEquals("no second question beside it", 1, answers.size());
        assertTrue(later.isEmpty());
        while (!answers.isEmpty()) answers.remove(0).run();
        assertEquals("its answer leads to the next one", 1, later.size());
        fixture.controller.release();
    }

    /** The PC ends the visit before it answers, so the lost connection can be noticed first. */
    @Test
    public void whoAskedToLeaveHasLeftWhenTheConnectionGoesBeforeTheAnswer() {
        String none = "{\"error\":{\"kind\":\"network\",\"message\":\"timed out\"}}";
        String refused = NativeApiFixtures.ok("{\"result\":\"refused\",\"request_id\":2,"
                + "\"reason\":\"revision_conflict\",\"message\":\"Look again.\"}");
        String released = NativeApiFixtures.ok(HANDOFF_RELEASED_JSON);
        String lost = "Resume to reconnect to the second desktop.";
        String disconnected = "The second desktop is still running on the PC.";
        String broken = "{\"error\":{\"kind\":\"malformed\",\"message\":\"not readable\"}}";
        String named = NativeApiFixtures.ok(STATUS_ACTIVE);
        // What was asked, what is said after the loss, whether Work was left, then the PC's answer and status for
        // each time it was asked. Without a status the answer comes after the loss.
        Object[][] cases = {
                {"disconnect", disconnected, true, released, null},
                {"disconnect", disconnected, true, none, null},
                {"handoff", "Control handed off.", true, released, null},
                {"end", "Signing out of the second desktop…", true, released, null},
                {"end", lost, true, none, none},
                {"end", lost, false, refused, named},
                {"disconnect", disconnected, true, none, none},
                {"disconnect", disconnected, true, broken, none},
                {"disconnect", disconnected, true, refused, none},
                {"disconnect", disconnected, true, none, none, refused, none},
                {"disconnect", lost, false, none, named},
                {"disconnect", lost, false, broken, named},
                {"disconnect", lost, false, refused, named},
                {"disconnect", lost, false, none, none, refused, named},
        };
        bridge.reconnectSupported = true;
        for (Object[] c : cases) {
            String name = java.util.Arrays.toString(c);
            List<Runnable> answers = new ArrayList<>();
            Runnable hear = () -> {
                while (!answers.isEmpty()) answers.remove(0).run();
            };
            Fixture fixture = createController(answers::add);
            fixture.controller.setLaterForTest((step, delayMs) -> { });
            WorkHostState state = fixture.controller.state();
            transport.reply("pc", "workstation.status", NativeApiFixtures.ok(STATUS_ACTIVE));
            fixture.controller.refresh(true);
            hear.run();
            transport.reply("pc", "workstation.session", NativeApiFixtures.ok(TICKET_JSON));
            fixture.controller.start();
            hear.run();
            assertTrue(name, fixture.controller.isConnected());
            // The PC names this visit.
            fixture.controller.refresh(true);
            hear.run();
            int before = clipboard.clears;
            for (int i = 3; i < c.length; i += 2) {
                transport.reply("pc", "workstation.session", (String) c[i]);
                if (c[i + 1] != null) transport.reply("pc", "workstation.status", (String) c[i + 1]);
                if ("handoff".equals(c[0])) state.handoff();
                else if ("end".equals(c[0])) state.end(true);
                else state.disconnect();
                assertEquals(name, 1, answers.size());
                if (c[i + 1] == null) continue;
                hear.run();
                assertNotNull("the reason stays readable: " + name, state.lastError());
            }
            assertTrue(name, fixture.controller.isConnected());
            assertEquals(name, before, clipboard.clears);
            bridge.connected = false;
            fixture.controller.pollLive();
            for (int i = 0; i < 2; i++) {
                boolean left = (boolean) c[2];
                assertEquals(name, left, clipboard.clears > before);
                assertEquals(name, c[1], state.lastMessage());
                assertTrue(name, state.isDetached());
                assertEquals(name, !"handoff".equals(c[0]), state.hasRetainedResumeState());
                // The answer comes late and changes nothing.
                hear.run();
            }
            fixture.controller.release();
        }
    }

    @Test
    public void onlyAMissingNetworkKeepsTheOfferToReconnect() {
        for (String kind : new String[]{"network", "tls"}) {
            bridge.reconnectSupported = true;
            Fixture fixture = createController();
            attach(fixture);
            bridge.connected = false;
            fixture.controller.pollLive();
            transport.reply("pc", "workstation.status",
                    "{\"error\":{\"kind\":\"" + kind + "\",\"message\":\"no answer\"}}");
            fixture.controller.state().refreshStatus();
            boolean kept = kind.equals("network");
            assertEquals(kind, kept, fixture.controller.isKept());
            assertEquals(kind, kept ? null : "Cannot reach the PC.", fixture.controller.state().lastError());
            assertEquals(kind, kept ? "Resume to reconnect to the second desktop." : null,
                    fixture.controller.state().lastMessage());
            fixture.controller.release();
        }
    }

    @Test
    public void explicitBrowserCopyFencesQueuedRemoteClipboardAndKeepsNewerContentAndFileOffers() {
        List<Runnable> deferredMain = new ArrayList<>();
        Fixture fixture = createController(deferredMain::add);
        transport.reply("pc", "workstation.status", NativeApiFixtures.ok(STATUS_ACTIVE
                .replace("\"displays\":2", "\"capabilities\":{\"clipboard_image\":true},"
                        + "\"displays\":2")));
        fixture.controller.refresh(true);
        transport.reply("pc", "workstation.session", NativeApiFixtures.ok(TICKET_JSON));
        fixture.controller.start();
        while (!deferredMain.isEmpty()) deferredMain.remove(0).run();
        fixture.controller.pollLive();
        while (!deferredMain.isEmpty()) deferredMain.remove(0).run();
        assertTrue(fixture.clipboardBridge.isReadGranted());

        clipboard.text = "invite-token";
        int textWritesBefore = clipboard.writeCalls;
        int imageWritesBefore = clipboard.imageWriteCalls;
        bridge.clipboard = new WorkSessionBridge.ClipboardText(3, "older remote text");
        bridge.clipboardImage = new WorkSessionBridge.ClipboardImage(3, 1, 1,
                new byte[]{1, 2, 3, 4});
        fixture.controller.pollLive();
        assertEquals("Remote text and image callbacks are queued on the UI executor",
                2, deferredMain.size());

        bridge.localClipboardFenceRevision = 5;
        WorkHostState.AttachmentIdentity identity =
                fixture.controller.state().currentAttachmentIdentity();
        fixture.controller.noteLocalBrowserCodeCopied(identity);
        assertEquals(1, bridge.noteLocalClipboardChangeCalls);
        assertNull("Browser invite copy must never be exported as host clipboard text",
                bridge.copiedText);

        while (!deferredMain.isEmpty()) deferredMain.remove(0).run();
        assertEquals("invite-token", clipboard.text);
        assertEquals("Older remote text must not overwrite the copied invite",
                textWritesBefore, clipboard.writeCalls);
        assertNull("Older remote image must not overwrite the copied invite", clipboard.image);
        assertEquals(imageWritesBefore, clipboard.imageWriteCalls);

        // Even an older revision discovered after the fence is rejected by bridge ordering.
        bridge.clipboard = new WorkSessionBridge.ClipboardText(4, "late older text");
        fixture.controller.pollLive();
        while (!deferredMain.isEmpty()) deferredMain.remove(0).run();
        assertEquals("invite-token", clipboard.text);
        assertEquals(textWritesBefore, clipboard.writeCalls);

        // A newer remote revision is still legitimate inbound sync and applies normally.
        bridge.clipboard = new WorkSessionBridge.ClipboardText(6, "newer remote text");
        bridge.clipboardImage = new WorkSessionBridge.ClipboardImage(7, 1, 1,
                new byte[]{9, 8, 7, 6});
        fixture.controller.pollLive();
        while (!deferredMain.isEmpty()) deferredMain.remove(0).run();
        assertEquals("newer remote text", clipboard.text);
        assertEquals(textWritesBefore + 1, clipboard.writeCalls);
        assertNotNull(clipboard.image);
        assertArrayEquals(new byte[]{9, 8, 7, 6}, clipboard.image.rgba());
        assertEquals(imageWritesBefore + 1, clipboard.imageWriteCalls);

        // Explicit clipboard file offers remain available across the local copy fence.
        String sha = "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad";
        bridge.incomingClipboardFileOffers.add(new WorkSessionBridge.ClipboardFileOffer(
                8L, Collections.singletonList(new WorkSessionBridge.ClipboardFileEntry(
                        3L, 44L, 2L, 128L, sha, "offer.txt"))));
        fixture.controller.pollLive();
        while (!deferredMain.isEmpty()) deferredMain.remove(0).run();
        assertEquals(1, fixture.controller.state().fileOffers().size());
    }

    @Test
    public void clipboardImagesRequireTheHostCapabilityAndAvailableGrant() {
        Fixture fixture = createController();
        transport.reply("pc", "workstation.status", NativeApiFixtures.ok(STATUS_ACTIVE
                .replace("\"displays\":2", "\"capabilities\":{\"clipboard_image\":true},"
                        + "\"displays\":2")));
        fixture.controller.refresh(true);
        transport.reply("pc", "workstation.session", NativeApiFixtures.ok(TICKET_JSON));
        fixture.controller.start();
        fixture.controller.pollLive();
        bridge.clipboardImage = new WorkSessionBridge.ClipboardImage(5, 2, 1,
                new byte[]{1, 2, 3, 4, 5, 6, 7, 8});
        fixture.controller.pollLive();
        assertNotNull(clipboard.image);
        assertEquals(2, clipboard.image.width);
        assertEquals(1, clipboard.image.height);
        assertEquals(8, clipboard.image.byteCount());

        // Legacy host without clipboard_image never applies an image.
        clipboard.image = null;
        fixture.controller.applyStatusJson(Json.parseObject(STATUS_ACTIVE));
        bridge.clipboardImage = new WorkSessionBridge.ClipboardImage(6, 1, 1,
                new byte[]{9, 9, 9, 9});
        fixture.controller.pollLive();
        assertNull(clipboard.image);
    }

    @Test
    public void isolatedMicrophoneStartsOnlyWhenCapabilityGrantAndPermissionHoldAndStopsOnRevoke() throws Exception {
        Fixture fixture = createController();
        final boolean[] sourceStarted = {false};
        final boolean[] sourceStopped = {false};
        final int[] blocks = {0};
        WorkMicrophoneCapture.Source source = new WorkMicrophoneCapture.Source() {
            @Override public boolean start() {
                sourceStarted[0] = true;
                return true;
            }
            @Override public int read(@NonNull short[] buffer, int offset, int length) {
                synchronized (this) {
                    try {
                        wait(20);
                    } catch (InterruptedException interrupted) {
                        Thread.currentThread().interrupt();
                        return -1;
                    }
                }
                return 0;
            }
            @Override public void stop() {
                sourceStopped[0] = true;
                synchronized (this) {
                    notifyAll();
                }
            }
        };
        fixture.controller.setMicrophoneCaptureForTest(new WorkMicrophoneCapture(source, true,
                pcm -> blocks[0]++));
        String withMic = STATUS_ACTIVE
                .replace("\"peripherals\":[\"playback\"]",
                        "\"peripherals\":[\"playback\",\"microphone\"]")
                .replace("\"displays\":2", "\"capabilities\":{\"microphone\":true},"
                        + "\"displays\":2");
        transport.reply("pc", "workstation.status", NativeApiFixtures.ok(withMic));
        fixture.controller.refresh(true);
        transport.reply("pc", "workstation.session", NativeApiFixtures.ok(TICKET_JSON));
        fixture.controller.start();
        fixture.controller.pollLive();
        assertTrue(countContaining(bridge.controlOps, "\"direction\":\"microphone\"") >= 1);

        bridge.pollEvent = "bound";
        bridge.pollService = "microphone";
        fixture.controller.pollLive();
        assertTrue("Capture starts only after the host binds the microphone route",
                sourceStarted[0]);
        assertTrue(fixture.controller.state().isMicrophoneActive());

        // Revoking the grant stops capture and sends stop_audio microphone immediately.
        fixture.controller.applyStatusJson(Json.parseObject(STATUS_ACTIVE));
        assertTrue(sourceStopped[0]);
        assertFalse(fixture.controller.state().isMicrophoneActive());
        assertTrue(countContaining(bridge.controlOps, "stop_audio") >= 1);
    }

    @Test
    public void distinguishesStoppedFromRefusedForBoundedClipboardRebind() {
        Fixture fixture = createController();
        attach(fixture);
        fixture.controller.pollLive();
        assertTrue(fixture.clipboardBridge.isListening());

        // 1. Clipboard "stopped" allows bounded rebind (up to 3 attempts), then latches on 4th.
        for (int attempt = 1; attempt <= 3; attempt++) {
            int opsBefore = countContaining(bridge.controlOps, "begin_clipboard");
            bridge.pollEvent = "stopped";
            bridge.pollService = "clipboard";
            fixture.controller.pollLive();
            bridge.pollEvent = null;
            bridge.pollService = null;
            assertTrue("Bounded clipboard stop rebind attempt " + attempt + " must re-enable clipboard",
                    fixture.clipboardBridge.isListening());
            assertEquals("Attempt " + attempt + " must issue begin_clipboard",
                    opsBefore + 1, countContaining(bridge.controlOps, "begin_clipboard"));
        }
        // 4th consecutive "stopped" without a successful "bound" latches clipboard stopped.
        int opsBeforeLatch = countContaining(bridge.controlOps, "begin_clipboard");
        bridge.pollEvent = "stopped";
        bridge.pollService = "clipboard";
        fixture.controller.pollLive();
        bridge.pollEvent = null;
        bridge.pollService = null;
        assertFalse("Exceeding bounded clipboard rebind attempts must latch stopped",
                fixture.clipboardBridge.isListening());
        assertEquals(opsBeforeLatch, countContaining(bridge.controlOps, "begin_clipboard"));

        // Explicit takeInput resets the latch, and "refused" latches immediately on 1st attempt.
        fixture.controller.takeInput();
        assertTrue(fixture.clipboardBridge.isListening());
        int opsBeforeRefused = countContaining(bridge.controlOps, "begin_clipboard");
        bridge.pollEvent = "refused";
        bridge.pollService = "clipboard";
        fixture.controller.pollLive();
        bridge.pollEvent = null;
        bridge.pollService = null;
        assertFalse("Clipboard refused must latch immediately without auto-rebind",
                fixture.clipboardBridge.isListening());
        assertEquals(opsBeforeRefused, countContaining(bridge.controlOps, "begin_clipboard"));
    }

    /**
     * A key was down when the PC ended the input. Java neither forgets it nor ends anything else, and
     * asks again as soon as the native session says so or the person comes back to the window.
     */
    @Test
    public void inputThatThePcEndedOrRefusedComesBackByItselfOrWithATap() {
        Fixture fixture = createController();
        attach(fixture);
        bridge.surfaces = Collections.singletonList(new WorkSessionBridge.Surface(
                10L, 1L, WorkSessionBridge.SurfaceKind.APPLICATION, 1L, 0L, 1280, 720, true, true));
        fixture.controller.pollSurfaces();
        WorkInputRouter router = fixture.controller.inputRouter();
        assertTrue(router.handleKeyEvent(new KeyEvent(KeyEvent.ACTION_DOWN,
                KeyEvent.KEYCODE_SHIFT_LEFT), true));
        int releases = bridge.releaseInputCount;
        Runnable tap = fixture.controller::onUserSurfaceInteraction;
        Runnable focus = fixture.controller::onFocusGained;
        Runnable take = fixture.controller::takeInput;
        Runnable nothing = () -> bridge.inputHeldBack = false;
        for (String event : new String[]{"stopped", "refused"}) {
            for (Runnable back : new Runnable[]{nothing, tap, focus, take}) {
                int begins = bridge.inputBegins.size();
                bridge.inputHeldBack = true;
                bridge.pollEvent = event;
                bridge.pollService = "input";
                fixture.controller.pollLive();
                bridge.pollEvent = null;
                bridge.pollService = null;
                fixture.controller.pollLive();
                assertEquals("not yet", begins, bridge.inputBegins.size());
                back.run();
                fixture.controller.pollLive();
                assertEquals(event, begins + 1, bridge.inputBegins.size());
            }
        }
        assertEquals("only a tap or coming back counts as one", 6, bridge.chosenWindows);
        assertEquals("sound and picture go on", releases, bridge.releaseInputCount);
        assertEquals("Shift is still down here", 1, router.heldKeyCount());
        fixture.controller.onUserSurfaceInteraction();
        assertEquals("nothing to bring back", 6, bridge.chosenWindows);
    }

    @Test
    public void unexpectedMicrophoneWorkerExitLatchesStoppedInsteadOfRestartLoop() throws Exception {
        Fixture fixture = createController();
        String micStatus = STATUS_ACTIVE
                .replace("\"peripherals\":[\"playback\"]", "\"peripherals\":[\"playback\",\"microphone\"]")
                .replace("\"displays\":2", "\"capabilities\":{\"microphone\":true},\"displays\":2");
        transport.reply("pc", "workstation.status", NativeApiFixtures.ok(micStatus));
        fixture.controller.refresh(true);
        transport.reply("pc", "workstation.session", NativeApiFixtures.ok(TICKET_JSON));
        fixture.controller.start();
        fixture.controller.state().setPeripheralClassEnabled("microphone", true);

        java.util.concurrent.atomic.AtomicInteger startCount = new java.util.concurrent.atomic.AtomicInteger();
        java.util.concurrent.CountDownLatch workerExited = new java.util.concurrent.CountDownLatch(1);
        WorkMicrophoneCapture failingCapture = new WorkMicrophoneCapture(
                new WorkMicrophoneCapture.Source() {
                    @Override public boolean start() {
                        startCount.incrementAndGet();
                        return true;
                    }
                    @Override public int read(@NonNull short[] buffer, int offset, int length) {
                        return -1; // Simulate AudioRecord.read() error on worker exit.
                    }
                    @Override public void stop() { }
                    @Override public void release() {
                        workerExited.countDown();
                    }
                }, true, pcm -> { });
        fixture.controller.setMicrophoneCaptureForTest(failingCapture);

        // Bind microphone and start capture once.
        bridge.pollEvent = "bound";
        bridge.pollService = "microphone";
        fixture.controller.pollLive();
        bridge.pollEvent = null;
        bridge.pollService = null;

        assertTrue("Capture worker must exit promptly on read() error",
                workerExited.await(2, java.util.concurrent.TimeUnit.SECONDS));
        // Wait briefly for the worker's finally block to finish setting active=false.
        long deadline = System.currentTimeMillis() + 1000;
        while (failingCapture.isActive() && System.currentTimeMillis() < deadline) {
            Thread.sleep(5);
        }
        assertFalse(failingCapture.isActive());
        assertEquals(1, startCount.get());

        // Subsequent poll ticks must detect unexpected exit and latch stopped (never restart in a loop).
        for (int i = 0; i < 5; i++) {
            fixture.controller.pollLive();
        }
        assertEquals("Unexpected capture worker exit must not restart in a tight loop",
                1, startCount.get());
        assertFalse(fixture.controller.state().isMicrophoneActive());
        assertTrue(countContaining(bridge.controlOps, "\"op\":\"stop_audio\",\"direction\":\"microphone\"") >= 1);
    }

}

package com.limelight.utils;

import android.app.Application;
import android.content.ClipData;
import android.content.ClipboardManager;
import android.content.Context;

import com.limelight.R;
import com.limelight.nvstream.jni.MoonBridge;

import org.junit.Before;
import org.junit.Test;
import org.junit.runner.RunWith;
import org.robolectric.RobolectricTestRunner;
import org.robolectric.RuntimeEnvironment;
import org.robolectric.annotation.Config;

import java.util.ArrayList;
import java.util.Arrays;
import java.util.Collections;
import java.util.List;

import static org.junit.Assert.*;

@RunWith(RobolectricTestRunner.class)
@Config(sdk = 33, application = Application.class)
public class ClipboardSyncTest {
    private Context context;
    private final FakeBridge bridge = new FakeBridge();
    private final FakeClipboard clipboard = new FakeClipboard();
    private final List<String> messages = new ArrayList<>();
    private ClipboardSync sync;

    // The Rust engine as far as Java sees it: what it was handed and what it answers.
    private static final class FakeBridge implements ClipboardSync.Bridge {
        int startResult = MoonBridge.CLIPBOARD_SYNC_ON;
        int localResult = MoonBridge.CLIPBOARD_COPY_SENT;
        final List<String> started = new ArrayList<>();
        final List<String> sent = new ArrayList<>();
        final List<Long> recordedHashes = new ArrayList<>();
        boolean imagesRequested;

        @Override public int start(String current) {
            started.add(current);
            return startResult;
        }
        @Override public int start(String current, boolean images) {
            imagesRequested = images;
            started.add(current);
            return startResult;
        }
        @Override public int local(String text) {
            sent.add(text);
            return localResult;
        }
        @Override public void recordHash(long hash) {
            recordedHashes.add(hash);
        }
        @Override public boolean isRecentHash(long hash) {
            return recordedHashes.contains(hash);
        }
    }

    // Android's clipboard: a refused read throws, like ClipboardManager on some devices.
    private static final class FakeClipboard implements ClipboardSync.Clipboard {
        String text = "before";
        boolean refuse;
        boolean failWrite;
        Runnable listener;
        final List<String> written = new ArrayList<>();
        final List<java.io.File> writtenImages = new ArrayList<>();
        android.content.ClipData clip;

        @Override public String read() {
            if (refuse) throw new SecurityException("not focused");
            return text;
        }
        @Override public android.content.ClipData readClip() {
            return clip;
        }
        @Override public boolean write(String value) {
            if (failWrite) return false;
            written.add(value);
            text = value;
            return true;
        }
        @Override public android.net.Uri writeImage(java.io.File pngFile, String caption, java.util.function.Consumer<android.net.Uri> beforeSet) {
            if (failWrite) return null;
            writtenImages.add(pngFile);
            android.net.Uri uri = android.net.Uri.parse("content://test/clipboard/" + pngFile.getName());
            beforeSet.accept(uri);
            clip = ClipboardSync.imageClip(uri, caption);
            return uri;
        }
        @Override public void listen(Runnable changed) { listener = changed; }
        @Override public void stopListening() { listener = null; }
    }

    @Before
    public void setUp() {
        context = RuntimeEnvironment.getApplication();
        sync = new ClipboardSync(context, bridge, clipboard, messages::add);
    }

    private String text(int id, Object... args) {
        return context.getString(id, args);
    }

    @Test
    public void itStartsWithFocusAndKeepsTheClipboardHere() {
        sync.connectionStarted(true);
        assertEquals(Collections.singletonList("before"), bridge.started);
        assertNotNull(clipboard.listener);
        clipboard.text = "copied";
        clipboard.listener.run();
        assertEquals(Collections.singletonList("copied"), bridge.sent);
        assertTrue(messages.isEmpty());
    }

    @Test
    public void aBrowserInvitationStaysLocalWhenGameClipboardSyncRegainsFocus() {
        ClipboardManager manager = context.getSystemService(ClipboardManager.class);
        ClipboardSync.AndroidClipboard local = new ClipboardSync.AndroidClipboard(context);
        assertTrue(BrowserInviteClipboard.copy(context, "sample-invitation"));
        assertEquals("", local.read());
        assertNull(local.readSnapshot(true).clip);
        manager.setPrimaryClip(ClipData.newPlainText("Example", "ordinary text"));
        assertEquals("ordinary text", local.read());
    }

    /** Split screen: each side syncs from a process of its own, and both read this device's one clipboard. */
    @Test
    public void whatOnePcCopiedNeverGoesToTheOther() {
        ClipboardManager manager = context.getSystemService(ClipboardManager.class);
        ClipboardSync.AndroidClipboard first = new ClipboardSync.AndroidClipboard(context, true);
        FakeBridge otherPc = new FakeBridge();
        ClipboardSync other = new ClipboardSync(context, otherPc, new ClipboardSync.AndroidClipboard(context, true), messages::add);
        other.connectionStarted(true);
        assertTrue(first.write("copied on the first PC"));
        org.robolectric.Shadows.shadowOf(android.os.Looper.getMainLooper()).idle();
        other.focusChanged(true);
        assertTrue("sent on: " + otherPc.sent, otherPc.sent.isEmpty());
        assertEquals("it is on this device", "copied on the first PC", manager.getPrimaryClip().getItemAt(0).getText().toString());
        assertEquals("a stream alone reads it as ever", "copied on the first PC", new ClipboardSync.AndroidClipboard(context).read());
        ClipData image = ClipData.newRawUri("image", android.net.Uri.parse("content://sample/image"));
        PcClips.mark(image);
        manager.setPrimaryClip(image);
        assertNull(first.readSnapshot(true).clip);
        manager.setPrimaryClip(ClipData.newPlainText("Example", "copied here"));
        org.robolectric.Shadows.shadowOf(android.os.Looper.getMainLooper()).idle();
        assertEquals("the change notice alone sends it", Collections.singletonList("copied here"), otherPc.sent);
        other.stop();
    }

    // Only a focused app may read the clipboard: the start waits for focus.
    @Test
    public void withoutFocusItStartsOnceFocusComes() {
        sync.connectionStarted(false);
        assertTrue(bridge.started.isEmpty());
        sync.focusChanged(true);
        assertEquals(Collections.singletonList("before"), bridge.started);
        assertTrue("the clipboard at the start is not sent", bridge.sent.isEmpty());
    }

    // Android tells of changes only while focused; a copy made in another app goes when focus is back.
    @Test
    public void aCopyMadeElsewhereGoesWhenFocusComesBack() {
        sync.connectionStarted(true);
        sync.focusChanged(false);
        clipboard.text = "from another app";
        clipboard.listener.run();
        assertTrue(bridge.sent.isEmpty());
        sync.focusChanged(true);
        assertEquals(Collections.singletonList("from another app"), bridge.sent);
    }

    @Test
    public void anAppSwitchDoesNotSyncEitherClipboardOrCatchUpOnReturn() {
        sync.connectionStarted(true);
        sync.pauseForAppSwitch();
        clipboard.text = "private in another app";
        sync.focusChanged(true);
        clipboard.listener.run();
        sync.fromHost(active -> active.received("hidden"));
        sync.received("also hidden");
        assertFalse(sync.sendText("queued diagnostics"));
        assertTrue(clipboard.written.isEmpty());
        assertTrue(bridge.sent.isEmpty());

        sync.resumeAfterAppSwitch(false);
        clipboard.refuse = true;
        sync.focusChanged(true);
        clipboard.refuse = false;
        sync.focusChanged(true);
        clipboard.listener.run();
        sync.focusChanged(false);
        sync.focusChanged(true);
        assertTrue("a delayed clipboard notice must stay local", bridge.sent.isEmpty());
        clipboard.text = "new copy";
        clipboard.listener.run();
        assertEquals(Collections.singletonList("new copy"), bridge.sent);
        sync.fromHost(active -> active.received("after return"));
        assertEquals(Collections.singletonList("after return"), clipboard.written);
    }

    @Test
    public void aRejectedWriteFromThePcDoesNotMakeAHiddenCopyPublicLater() {
        sync.connectionStarted(true);
        sync.pauseForAppSwitch();
        clipboard.text = "private in another app";
        sync.resumeAfterAppSwitch(true);
        clipboard.failWrite = true;
        sync.fromHost(active -> active.received("cannot overwrite the clipboard"));
        assertTrue(clipboard.written.isEmpty());
        sync.focusChanged(false);
        sync.focusChanged(true);
        clipboard.listener.run();
        assertTrue("the old private clip is still on the device", bridge.sent.isEmpty());
        clipboard.text = "a genuinely new copy";
        clipboard.listener.run();
        assertEquals(Collections.singletonList("a genuinely new copy"), bridge.sent);
    }

    @Test
    public void waitingForFocusWhileHiddenCannotPassPrivateTextIntoAStreamStart() {
        sync.pauseForAppSwitch();
        sync.connectionStarted(true);
        sync.focusChanged(true);
        assertTrue(bridge.started.isEmpty());
        assertNull(clipboard.listener);
        clipboard.text = "copied before a delayed stream start";
        sync.resumeAfterAppSwitch(true);
        assertEquals(Collections.singletonList(null), bridge.started);
        clipboard.listener.run();
        assertTrue(bridge.sent.isEmpty());
        sync.stop();
        sync.resumeAfterAppSwitch(true);
        assertEquals("a stopped stream stays stopped", 1, bridge.started.size());
        assertNull(clipboard.listener);
    }

    @Test
    public void queuedCopiesAndImagesCannotCrossAppSwitchesOrReconnects() {
        List<Runnable> worker = new ArrayList<>();
        List<Runnable> ui = new ArrayList<>();
        ClipboardSync images = new ClipboardSync(context, bridge, clipboard, messages::add,
                true, null, worker::add, ui::add);
        images.connectionStarted(true);
        images.fromHost(active -> active.received("queued before Home"));
        images.receivedImage(new byte[]{1, 2, 3}, "before Home");
        worker.remove(0).run();
        images.pauseForAppSwitch();
        images.receivedImage(new byte[]{4, 5, 6}, "while hidden");
        clipboard.clip = ClipboardSync.imageClip(android.net.Uri.parse("content://test/private"), "private");
        clipboard.text = "private";
        images.resumeAfterAppSwitch(true);
        clipboard.listener.run();
        assertTrue(worker.isEmpty());
        assertTrue(bridge.sent.isEmpty());
        ui.forEach(Runnable::run);
        ui.clear();
        assertTrue(clipboard.written.isEmpty());
        assertTrue(clipboard.writtenImages.isEmpty());
        images.fromHost(active -> active.received("old session"));
        images.stop();
        ui.forEach(Runnable::run);
        assertTrue(clipboard.written.isEmpty());
        assertTrue(clipboard.writtenImages.isEmpty());
    }

    @Test
    public void switchingAppsNeverEnablesAnUnnegotiatedClipboard() {
        bridge.startResult = MoonBridge.CLIPBOARD_SYNC_NOT_OFFERED;
        sync.connectionStarted(true);
        sync.pauseForAppSwitch();
        sync.resumeAfterAppSwitch(true);
        sync.fromHost(active -> active.received("unrequested"));
        assertEquals(1, bridge.started.size());
        assertNull(clipboard.listener);
        assertTrue(clipboard.written.isEmpty());
        assertTrue(bridge.sent.isEmpty());
    }

    @Test
    public void aRefusedReadIsSaidOnce() {
        sync.connectionStarted(true);
        clipboard.refuse = true;
        clipboard.listener.run();
        sync.focusChanged(true);
        assertEquals(Collections.singletonList(text(R.string.clipboard_sync_read_refused)), messages);
        assertTrue(bridge.sent.isEmpty());
    }

    // Android answers an app it does not let read with no clip, even right after a change notice.
    @Test
    public void noClipAfterAChangeNoticeIsARefusedRead() {
        sync.connectionStarted(true);
        clipboard.text = null;
        sync.focusChanged(true);
        assertTrue("no clip on a focus check is an empty clipboard", messages.isEmpty());
        clipboard.listener.run();
        assertEquals(Collections.singletonList(text(R.string.clipboard_sync_read_refused)), messages);
    }

    @Test
    public void aRefusedReadAtTheStartStillStartsWithoutAClipboard() {
        clipboard.refuse = true;
        sync.connectionStarted(true);
        assertEquals(Collections.singletonList((String) null), bridge.started);
        assertNotNull(clipboard.listener);
    }

    @Test
    public void thePcsCopyLandsHereAndAFailedWriteIsSaidOnce() {
        sync.connectionStarted(true);
        sync.received("from the pc");
        assertEquals(Collections.singletonList("from the pc"), clipboard.written);
        // Android reports the write as a change; the engine's rules skip it.
        bridge.localResult = MoonBridge.CLIPBOARD_COPY_SKIPPED;
        clipboard.listener.run();
        assertTrue(messages.isEmpty());
        clipboard.failWrite = true;
        sync.received("a");
        sync.received("b");
        assertEquals(Collections.singletonList(text(R.string.clipboard_sync_write_failed)), messages);
    }

    @Test
    public void troubleNamesTheMenuEntryThatCarriesIt() {
        sync.connectionStarted(true);
        bridge.localResult = MoonBridge.CLIPBOARD_COPY_TOO_LARGE;
        clipboard.text = "large";
        clipboard.listener.run();
        clipboard.listener.run();
        sync.refused(MoonBridge.CLIPBOARD_REFUSED_IMAGE);
        sync.refused(MoonBridge.CLIPBOARD_REFUSED_IMAGE);
        sync.refused(MoonBridge.CLIPBOARD_REFUSED_OTHER);
        bridge.localResult = MoonBridge.CLIPBOARD_COPY_FAILED;
        clipboard.listener.run();
        assertEquals(Arrays.asList(
                text(R.string.clipboard_sync_too_large, text(R.string.stream_clipboard_send)),
                text(R.string.clipboard_sync_image, text(R.string.stream_clipboard_image_receive)),
                text(R.string.clipboard_sync_refused),
                text(R.string.clipboard_sync_send_failed)), messages);
    }

    @Test
    public void aPcThatDidNotOfferItIsSaid() {
        bridge.startResult = MoonBridge.CLIPBOARD_SYNC_NOT_OFFERED;
        sync.connectionStarted(true);
        assertEquals(Collections.singletonList(text(R.string.clipboard_sync_not_offered)), messages);
        assertNull(clipboard.listener);
        sync.received("ignored");
        sync.focusChanged(true);
        assertTrue(clipboard.written.isEmpty());
        assertTrue(bridge.sent.isEmpty());

        bridge.startResult = MoonBridge.CLIPBOARD_SYNC_FAILED;
        new ClipboardSync(context, bridge, clipboard, messages::add).connectionStarted(true);
        assertEquals(text(R.string.clipboard_sync_failed), messages.get(messages.size() - 1));
    }

    @Test
    public void stopEndsItAndStopsListening() {
        sync.connectionStarted(true);
        sync.stop();
        assertNull(clipboard.listener);
        sync.received("late");
        sync.focusChanged(true);
        assertTrue(clipboard.written.isEmpty());
        assertTrue(bridge.sent.isEmpty());
    }

    @Test
    public void sendTextPushesImmediatelyEvenWhileDialogHoldsWindowFocus() {
        sync.connectionStarted(true);
        sync.focusChanged(false);
        assertTrue("Diagnostics copy pushes immediately without waiting for focus", sync.sendText("Client\n  Nightjar"));
        assertEquals(Collections.singletonList("Client\n  Nightjar"), bridge.sent);
        assertFalse(sync.sendText(""));
        assertFalse(sync.sendText(null));
        sync.stop();
        assertFalse(sync.sendText("after stop"));
    }

    @Test
    public void liveImageSyncStagesInboundPngAndBlobRefWithEchoSuppression() {
        final byte[] pngBytes = new byte[]{(byte) 0x89, 'P', 'N', 'G', 0x0d, 0x0a, 0x1a, 0x0a, 1, 2, 3, 4};
        ClipboardSync.ImageTransport transport = new ClipboardSync.ImageTransport() {
            @Override
            public com.limelight.nvstream.http.NvHTTP.ClipboardBlobRef uploadBlob(
                    String mime, java.io.File file, com.limelight.nvstream.http.TransferCancel cancel) {
                return new com.limelight.nvstream.http.NvHTTP.ClipboardBlobRef(
                        "0123456789abcdef0123456789abcdef", mime, file.length());
            }

            @Override
            public String downloadBlob(
                    String id, java.io.File dest, com.limelight.nvstream.http.TransferCancel cancel) throws Exception {
                try (java.io.FileOutputStream out = new java.io.FileOutputStream(dest)) {
                    out.write(pngBytes);
                }
                return ClipboardSync.MIME_PNG;
            }
        };
        ClipboardSync imgSync = new ClipboardSync(
                context, bridge, clipboard, messages::add, true, transport, Runnable::run, Runnable::run);
        imgSync.connectionStarted(true);
        assertTrue(bridge.imagesRequested);

        // 1. Inline KIND_PNG writes file to clipboard and records hash for echo suppression.
        imgSync.receivedImage(pngBytes, "inline");
        assertEquals("inline", clipboard.clip.getItemAt(0).getText());
        assertNotNull(clipboard.clip.getItemAt(0).getUri());
        assertTrue(clipboard.clip.getDescription().hasMimeType("text/plain"));
        assertEquals(1, clipboard.writtenImages.size());
        assertEquals(1, bridge.recordedHashes.size());
        assertTrue(bridge.isRecentHash(ClipboardSync.fnv1aBytes(pngBytes)));

        // Firing the clipboard change listener for the self-written URI must not echo back.
        clipboard.text = "";
        clipboard.listener.run();
        assertTrue(bridge.sent.isEmpty());

        // 2. Out-of-band KIND_REF downloads via paired HTTPS and stages onto clipboard.
        imgSync.receivedBlobRef("abcdef0123456789abcdef0123456789", ClipboardSync.MIME_PNG, pngBytes.length, "downloaded");
        assertEquals("downloaded", clipboard.clip.getItemAt(0).getText());
        assertTrue(clipboard.clip.getDescription().hasMimeType("image/png"));
        assertEquals(2, clipboard.writtenImages.size());
        assertTrue(messages.isEmpty());

        imgSync.stop();
    }

    @Test
    public void aNewerCopyEndsTheTransferOfAnOlderOne() throws Exception {
        java.util.concurrent.CountDownLatch started = new java.util.concurrent.CountDownLatch(1);
        java.util.concurrent.BlockingQueue<String> ended = new java.util.concurrent.LinkedBlockingQueue<>();
        ClipboardSync.ImageTransport transport = new ClipboardSync.ImageTransport() {
            @Override
            public com.limelight.nvstream.http.NvHTTP.ClipboardBlobRef uploadBlob(
                    String mime, java.io.File file, com.limelight.nvstream.http.TransferCancel cancel) {
                throw new AssertionError("nothing was copied here");
            }

            @Override
            public String downloadBlob(
                    String id, java.io.File dest, com.limelight.nvstream.http.TransferCancel cancel) throws Exception {
                started.countDown();
                while (!cancel.isCancelled()) Thread.sleep(1);
                ended.add(id);
                throw new java.io.IOException("cancelled");
            }
        };
        java.util.concurrent.ExecutorService worker = java.util.concurrent.Executors.newSingleThreadExecutor();
        ClipboardSync imgSync = new ClipboardSync(
                context, bridge, clipboard, messages::add, true, transport, worker, Runnable::run);
        imgSync.connectionStarted(true);
        imgSync.receivedBlobRef("older", ClipboardSync.MIME_PNG, 100_000, null);
        assertTrue(started.await(5, java.util.concurrent.TimeUnit.SECONDS));
        clipboard.text = "copied meanwhile";
        clipboard.listener.run();
        assertEquals("older", ended.poll(5, java.util.concurrent.TimeUnit.SECONDS));
        assertEquals(Collections.singletonList("copied meanwhile"), bridge.sent);
        assertTrue(clipboard.writtenImages.isEmpty());
        imgSync.stop();
    }

    @Test
    public void backToBackIncomingImagesKeepLatestLiveFileWhenCleanupRunsOutOfOrder() {
        byte[] png1 = new byte[] {(byte) 0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a, 1};
        byte[] png2 = new byte[] {(byte) 0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a, 2};
        FakeBridge bridge = new FakeBridge();
        FakeClipboard clipboard = new FakeClipboard();
        List<Runnable> workerQueue = new ArrayList<>();
        List<Runnable> uiQueue = new ArrayList<>();
        ClipboardSync sync = new ClipboardSync(
                context, bridge, clipboard, s -> {}, true, null, workerQueue::add, uiQueue::add);
        sync.connectionStarted(true);

        // Place both images before either cleanup runs.
        sync.receivedImage(png1, null);
        workerQueue.remove(0).run();
        uiQueue.remove(0).run();
        sync.receivedImage(png2, null);
        workerQueue.remove(1).run();
        uiQueue.remove(0).run();
        assertEquals(2, clipboard.writtenImages.size());
        java.io.File file1 = clipboard.writtenImages.get(0);
        java.io.File file2 = clipboard.writtenImages.get(1);
        assertTrue(file1.exists());
        assertTrue(file2.exists());

        // Now cleanup #1 and #2 execute: file2 MUST survive and file1 must be cleaned up.
        assertEquals(2, workerQueue.size());
        workerQueue.remove(0).run();
        assertTrue("Stale cleanup #1 must never delete newer live clipboard image file2", file2.exists());
        assertFalse("Old superseded file1 is cleaned up", file1.exists());
        workerQueue.remove(0).run();
        assertTrue(file2.exists());

        // Reverse race: cleanup #1 runs while file2 is staged but NOT yet placed on UI thread.
        workerQueue.clear();
        uiQueue.clear();
        sync.receivedImage(png1, null);
        workerQueue.remove(0).run(); // stage file3
        uiQueue.remove(0).run(); // place file3 (enqueues cleanup #3)
        sync.receivedImage(png2, null);
        workerQueue.remove(0).run(); // stage file4 (uiQueue has placeIncomingImage(file4))
        java.io.File file3 = clipboard.writtenImages.get(2);
        workerQueue.remove(0).run(); // cleanup #3 runs BEFORE placeIncomingImage(file4)!
        assertTrue("file3 stays alive until file4 replaces it", file3.exists());
        uiQueue.remove(0).run(); // place file4
        java.io.File file4 = clipboard.writtenImages.get(3);
        assertTrue("Staged file4 must survive earlier cleanup task", file4.exists());
        workerQueue.remove(0).run(); // cleanup #4 runs
        assertFalse(file3.exists());
        assertTrue(file4.exists());

        sync.stop();
    }

    @Test
    public void newerTextSupersedesAnIncomingImage() {
        List<Runnable> ui = new ArrayList<>();
        ClipboardSync images = new ClipboardSync(context, bridge, clipboard, messages::add,
                true, null, Runnable::run, ui::add);
        images.connectionStarted(true);
        images.receivedImage(new byte[]{1, 2, 3}, null);
        images.received("newer");
        ui.remove(0).run();
        assertTrue(clipboard.writtenImages.isEmpty());
        assertEquals("newer", clipboard.text);
        images.stop();
    }

    @Test
    public void changedCaptionOnSameImageReachesThePcOnce() {
        List<Runnable> work = new ArrayList<>();
        android.net.Uri uri = android.net.Uri.parse("content://gallery/a");
        clipboard.clip = ClipboardSync.imageClip(uri, "before");
        ClipboardSync images = new ClipboardSync(context, bridge, clipboard, messages::add,
                true, null, work::add, Runnable::run);
        images.connectionStarted(true);
        clipboard.text = "after";
        clipboard.clip = ClipboardSync.imageClip(uri, "after");
        clipboard.listener.run();
        clipboard.listener.run();
        assertEquals(java.util.Collections.singletonList("after"), bridge.sent);
        images.stop();
    }

    @Test
    public void refocusingOnUnchangedTextKeepsPendingImage() {
        List<Runnable> ui = new ArrayList<>();
        ClipboardSync images = new ClipboardSync(context, bridge, clipboard, messages::add,
                true, null, Runnable::run, ui::add);
        images.connectionStarted(true);
        images.receivedImage(new byte[]{1, 2, 3}, null);
        images.focusChanged(false);
        images.focusChanged(true);
        ui.remove(0).run();
        assertEquals(1, clipboard.writtenImages.size());
        images.stop();
    }

    @Test
    public void stableImageUriIsRetriedAfterTextAndAfterFailedRead() {
        List<Runnable> work = new ArrayList<>();
        ClipData image = ClipboardSync.imageClip(android.net.Uri.parse("content://missing/a"), null);
        clipboard.clip = image;
        ClipboardSync images = new ClipboardSync(context, bridge, clipboard, messages::add,
                true, null, work::add, Runnable::run);
        images.connectionStarted(true);
        clipboard.clip = ClipData.newPlainText("text", "B");
        clipboard.text = "B";
        clipboard.listener.run();
        clipboard.clip = image;
        clipboard.text = "";
        clipboard.listener.run();
        assertEquals(1, work.size());
        work.remove(0).run();
        clipboard.listener.run();
        assertEquals(1, work.size());
        images.stop();
    }
}

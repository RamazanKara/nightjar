package com.limelight.utils;

import android.content.ClipData;
import android.content.ClipboardManager;
import android.content.Context;
import android.net.Uri;
import android.os.Handler;
import android.os.Looper;

import com.limelight.BuildConfig;
import com.limelight.LimeLog;
import com.limelight.R;
import com.limelight.nvstream.http.NvHTTP;
import com.limelight.nvstream.http.TransferCancel;
import com.limelight.nvstream.jni.MoonBridge;

import java.io.File;
import java.io.FileInputStream;
import java.io.FileOutputStream;
import java.io.IOException;
import java.util.Set;
import java.util.concurrent.ConcurrentHashMap;
import java.util.concurrent.Executor;
import java.util.concurrent.ExecutorService;
import java.util.concurrent.Executors;
import java.util.concurrent.RejectedExecutionException;
import java.util.function.Consumer;

/**
 * Clipboard sync (0x5508) for one stream with a Rubylight PC that offered it: text and PNG images
 * copied on this device go on the PC's clipboard, and the PC's copies land here automatically.
 * Small PNGs (&lt;= 60 KiB) travel inline via {@code KIND_PNG}; larger PNGs use paired HTTPS
 * {@code /api/v1/clipboard/blob} with {@code KIND_REF = 3}. Echo suppression uses both Rust-side
 * token/content-hash tracking and the last self-written {@code FileProvider} URI. Main thread only
 * (image I/O and HTTPS blob calls run on a worker executor).
 */
public final class ClipboardSync {
    /** The launch query parameter that asks a Rubylight PC for it. */
    public static final String LAUNCH_PARAMETER = "rlClipboardSync";
    /** Inline PNG threshold matching {@code rubylight_protocol::clipboard_sync::INLINE_THRESHOLD_BYTES}. */
    static final int INLINE_PNG_LIMIT = 60_000;
    static final String MIME_PNG = "image/png";

    /** The Rust engine; MoonBridge outside tests. */
    public interface Bridge {
        int start(String current);
        default int start(String current, boolean images) { return start(current); }
        int local(String text);
        default int localPng(byte[] png) { return MoonBridge.CLIPBOARD_COPY_SKIPPED; }
        default int localBlobRef(String id, String mime, long size) { return MoonBridge.CLIPBOARD_COPY_SKIPPED; }
        default void recordHash(long hash) {}
        default boolean isRecentHash(long hash) { return false; }
    }

    /** Out-of-band paired HTTPS blob transport for PNGs larger than {@link #INLINE_PNG_LIMIT}; a cancel ends it at once. */
    public interface ImageTransport {
        NvHTTP.ClipboardBlobRef uploadBlob(String mime, File file, TransferCancel cancel) throws Exception;
        String downloadBlob(String id, File dest, TransferCancel cancel) throws Exception;
    }

    /** Single-read snapshot combining text and clip handle to avoid double Binder IPCs. */
    public static final class ClipSnapshot {
        public final String text;
        public final ClipData clip;

        public ClipSnapshot(String text, ClipData clip) {
            this.text = text;
            this.clip = clip;
        }
    }

    /** This device's clipboard; ClipboardManager outside tests. */
    public interface Clipboard {
        /**
         * The text on it, "" when the clip holds none, null without a clip (as Android also answers an app it does
         * not let read); throws SecurityException when Android refused outright.
         */
        String read();
        /** Current primary clip for image URI inspection; null when unavailable. */
        default ClipData readClip() { return null; }
        /** Reads text and optionally primary clip together (one IPC on AndroidClipboard). */
        default ClipSnapshot readSnapshot(boolean needClip) {
            String text = read();
            ClipData clip = needClip ? readClip() : null;
            return new ClipSnapshot(text, clip);
        }
        /** false when the write failed. */
        boolean write(String text);
        /** Places an incoming PNG file on the clipboard via FileProvider; invokes {@code beforeSet} with the shared URI right before {@code setPrimaryClip} so synchronous listeners see it, returning the URI or null on failure. */
        default Uri writeImage(File pngFile, String text, Consumer<Uri> beforeSet) { return null; }
        void listen(Runnable changed);
        void stopListening();
    }

    private static final int TOLD_READ = 1;
    private static final int TOLD_LARGE = 2;
    private static final int TOLD_SEND = 4;
    private static final int TOLD_WRITE = 8;
    private static final int TOLD_IMAGE = 16;
    private static final int TOLD_REFUSED = 32;

    private final Context context;
    private final Bridge bridge;
    private final Clipboard clipboard;
    private final Consumer<String> say;
    private final boolean imagesEnabled;
    private final ImageTransport imageTransport;
    private final Executor worker;
    private final ExecutorService ownedWorker;
    private final Executor uiExecutor;
    private boolean focused;
    // The control thread can enqueue a copy just before Home, or just before a reconnect.
    // A copy belongs only to the uninterrupted visible interval in which the PC sent it.
    private volatile Object visible = new Object();
    private boolean baseline;
    private String keptText;
    private Uri keptImage;
    private boolean waiting;
    private boolean running;
    private int told;
    private volatile long generation;
    /** The transfer the worker runs now, for the copy it belongs to. */
    private volatile TransferCancel transfer;
    private String observedPlainText;
    private String writtenText;
    private Uri lastSeenImageUri;
    private String lastSeenImageText;
    private Uri lastWrittenImageUri;
    private volatile File activeIncomingImage;
    private final Set<File> stagedIncomingImages = ConcurrentHashMap.newKeySet();

    public ClipboardSync(Context context, Bridge bridge, Clipboard clipboard, Consumer<String> say) {
        this(context, bridge, clipboard, say, false, null, Runnable::run, Runnable::run);
    }

    public ClipboardSync(
            Context context,
            Bridge bridge,
            Clipboard clipboard,
            Consumer<String> say,
            boolean imagesEnabled,
            ImageTransport imageTransport,
            Executor worker,
            Executor uiExecutor) {
        this.context = context;
        this.bridge = bridge;
        this.clipboard = clipboard;
        this.say = say;
        this.imagesEnabled = imagesEnabled;
        this.imageTransport = imageTransport;
        this.worker = worker;
        this.ownedWorker = (worker instanceof ExecutorService) ? (ExecutorService) worker : null;
        this.uiExecutor = uiExecutor;
    }

    /** For the stream: text-only convenience wrapper. */
    public static ClipboardSync forStream(Context context, Consumer<String> say) {
        return forStream(context, say, false, null);
    }

    /** For a stream alone: the Rust engine, Android clipboard, and optional live PNG image sync. */
    public static ClipboardSync forStream(
            Context context,
            Consumer<String> say,
            boolean imagesEnabled,
            ImageTransport imageTransport) {
        return forStream(context, say, imagesEnabled, imageTransport, false);
    }

    /**
     * For the stream. {@code splitSide}: it is a side of a split screen, and what any PC copied stays on this device.
     */
    public static ClipboardSync forStream(
            Context context,
            Consumer<String> say,
            boolean imagesEnabled,
            ImageTransport imageTransport,
            boolean splitSide) {
        Bridge bridge = new Bridge() {
            @Override public int start(String current) { return MoonBridge.clipboardSyncStart(current); }
            @Override public int start(String current, boolean images) {
                return MoonBridge.clipboardSyncStartWithImages(current, images);
            }
            @Override public int local(String text) { return MoonBridge.clipboardSyncLocal(text); }
            @Override public int localPng(byte[] png) { return MoonBridge.clipboardSyncLocalPng(png); }
            @Override public int localBlobRef(String id, String mime, long size) {
                return MoonBridge.clipboardSyncLocalBlobRef(id, mime, size);
            }
            @Override public void recordHash(long hash) { MoonBridge.clipboardSyncRecordHash(hash); }
            @Override public boolean isRecentHash(long hash) { return MoonBridge.clipboardSyncIsRecentHash(hash); }
        };
        Handler mainHandler = new Handler(Looper.getMainLooper());
        ExecutorService bg = Executors.newSingleThreadExecutor(r -> {
            Thread t = new Thread(r, "ClipboardSync-IO");
            t.setDaemon(true);
            return t;
        });
        return new ClipboardSync(
                context,
                bridge,
                new AndroidClipboard(context, splitSide),
                say,
                imagesEnabled,
                imageTransport,
                bg,
                mainHandler::post);
    }

    /**
     * The connection started. Starts now with focus, else once focus comes: the clipboard here as it was must be
     * read to keep it here, and only a focused app may read it.
     */
    public void connectionStarted(boolean hasFocus) {
        focused = visible != null && hasFocus;
        if (focused) start();
        else waiting = true;
    }

    private void start() {
        waiting = false;
        String current = null;
        try {
            ClipSnapshot snap = clipboard.readSnapshot(imagesEnabled);
            current = snap.text;
            observedPlainText = current;
            if (imagesEnabled && snap.clip != null) {
                lastSeenImageUri = firstImage(snap.clip);
                lastSeenImageText = current;
                if (lastSeenImageUri != null) observedPlainText = null;
            }
        } catch (SecurityException e) {
            LimeLog.warning("Clipboard sync: Android refused the read at the start: " + e.getMessage());
        }
        if (baseline) {
            // The first focus of a newly established stream can itself follow an app switch.
            keepHere(current, lastSeenImageUri);
            current = null;
        }
        int result = imagesEnabled ? bridge.start(current, true) : bridge.start(current);
        if (result == MoonBridge.CLIPBOARD_SYNC_ON) {
            running = true;
            clipboard.listen(this::changed);
            LimeLog.info("Clipboard sync: on (images=" + imagesEnabled + ")");
        } else if (result == MoonBridge.CLIPBOARD_SYNC_NOT_OFFERED) {
            LimeLog.warning("Clipboard sync: the PC did not offer it");
            say.accept(context.getString(R.string.clipboard_sync_not_offered));
        } else {
            LimeLog.warning("Clipboard sync: could not start (" + result + ")");
            say.accept(context.getString(R.string.clipboard_sync_failed));
        }
    }

    /** A visible split or PiP window still follows the normal focus policy. Hiding the stream pauses both directions. */
    public void pauseForAppSwitch() {
        visible = null;
        focused = false;
        newCopy();
        observedPlainText = null;
        keepHere(null, null);
    }

    /** Keep copies made while hidden on this device. A replacement Surface can arrive before window focus. */
    public void resumeAfterAppSwitch(boolean hasFocus) {
        if (!running && !waiting) return;
        visible = new Object();
        focusChanged(hasFocus);
    }

    /** Called on the control thread. Bind to this connection and visibility before posting to the UI thread. */
    public void fromHost(Consumer<ClipboardSync> copy) {
        Object window = visible;
        if (window == null) return;
        uiExecutor.execute(() -> {
            if (window == visible && running) copy.accept(this);
        });
    }

    /** The window gained or lost focus: a copy made in another app while still visible goes now. */
    public void focusChanged(boolean hasFocus) {
        if (visible == null) return;
        focused = hasFocus;
        if (!hasFocus) return;
        if (waiting) start();
        else if (running) send(false);
    }

    private void changed() {
        if (running && focused) send(true);
    }

    /**
     * Sends {@code text} to the PC immediately when clipboard sync is running, without waiting
     * for window focus to return (e.g. when copying from an in-stream diagnostics dialog, nightjar#269).
     * Returns true when the sync engine accepted and sent the copy.
     */
    public boolean sendText(String text) {
        if (!running || visible == null || text == null || text.isEmpty()) return false;
        newCopy();
        return pushLocal(text) == MoonBridge.CLIPBOARD_COPY_SENT;
    }

    private Uri firstImage(ClipData clip) {
        if (!imagesEnabled || clip == null) return null;
        for (int i = 0; i < clip.getItemCount(); i++) {
            Uri uri = clip.getItemAt(i).getUri();
            if (uri != null) return uri;
        }
        return null;
    }

    /** Keep this separate from echo suppression. A rejected write from the PC leaves this same clip in place. */
    private void keepHere(String text, Uri image) {
        keptText = text;
        keptImage = image;
        baseline = text == null && image == null;
    }

    /** Reads the clipboard and sends text and/or image unless the rules know it. */
    private boolean send(boolean noticed) {
        String text;
        ClipData clip;
        try {
            ClipSnapshot snap = clipboard.readSnapshot(imagesEnabled);
            text = snap.text;
            clip = snap.clip;
        } catch (SecurityException e) {
            LimeLog.warning("Clipboard sync: Android refused the read: " + e.getMessage());
            tell(TOLD_READ, context.getString(R.string.clipboard_sync_read_refused));
            return false;
        }
        if (text == null && clip == null) {
            if (noticed) {
                LimeLog.warning("Clipboard sync: Android gave no clip after a change notice");
                tell(TOLD_READ, context.getString(R.string.clipboard_sync_read_refused));
            }
            return false;
        }
        Uri candidate = firstImage(clip);
        // Keep the first readable clip on return local until the device clipboard actually changes.
        if (baseline) keepHere(text, candidate);
        if (keptText != null || keptImage != null) {
            if (java.util.Objects.equals(text, keptText) && java.util.Objects.equals(candidate, keptImage)) return false;
            keptText = null;
            keptImage = null;
        }
        // A notification for our own text may arrive while its companion picture is downloading.
        if (candidate == null && writtenText != null && writtenText.equals(text)) return false;
        if (candidate != null && (candidate.equals(lastWrittenImageUri)
                || (candidate.equals(lastSeenImageUri) && java.util.Objects.equals(text, lastSeenImageText)))) {
            return false;
        }
        // Regaining focus reads the existing clip even when nobody made a new copy.
        if (noticed || candidate != null || !java.util.Objects.equals(text, observedPlainText)) {
            newCopy();
        }
        observedPlainText = candidate == null ? text : null;
        boolean sent = text != null && !text.isEmpty() && pushLocal(text) == MoonBridge.CLIPBOARD_COPY_SENT;
        if (candidate != null) {
            lastSeenImageUri = candidate;
            lastSeenImageText = text;
            maybePushLocalImage(clip, generation);
        }
        return sent;
    }

    /** All transfers share one thread: the newest copy must not wait for an older one. Returns the new generation. */
    private long supersede() {
        long copy = ++generation;
        TransferCancel older = transfer;
        if (older != null) older.cancel();
        return copy;
    }

    private interface Transfer<T> {
        T run(TransferCancel cancel) throws Exception;
    }

    /** On the worker: runs a transfer for {@code copy}, which any newer copy ends. */
    private <T> T whileNewest(long copy, Transfer<T> work) throws Exception {
        try (TransferCancel cancel = new TransferCancel()) {
            transfer = cancel;
            // A copy that came before the line above could not cancel this one.
            if (generation != copy) throw new IOException("a newer copy came");
            return work.run(cancel);
        } finally {
            transfer = null;
        }
    }

    private void newCopy() {
        supersede();
        lastSeenImageText = null;
        lastSeenImageUri = null;
        writtenText = null;
    }

    private void maybePushLocalImage(ClipData snapshot, long copy) {
        worker.execute(() -> {
            if (generation != copy) return;
            boolean queued = false;
            File staged = null;
            try {
                Uri imageUri = ClipboardImages.imageUri(snapshot, context.getContentResolver());
                if (imageUri == null) return;
                staged = ClipboardImages.readPng(context, imageUri);
                long hash = fnv1aFile(staged);
                if (bridge.isRecentHash(hash)) return;
                long len = staged.length();
                if (len <= 0) return;
                if (len <= INLINE_PNG_LIMIT) {
                    byte[] bytes = readAllBytes(staged);
                    uiExecutor.execute(() -> {
                        if (running && generation == copy && bridge.localPng(bytes) == MoonBridge.CLIPBOARD_COPY_FAILED) {
                            lastSeenImageUri = null;
                        }
                    });
                    queued = true;
                } else if (imageTransport != null && generation == copy) {
                    File file = staged;
                    NvHTTP.ClipboardBlobRef ref = whileNewest(
                            copy, cancel -> imageTransport.uploadBlob(MIME_PNG, file, cancel));
                    uiExecutor.execute(() -> {
                        if (running && generation == copy && bridge.localBlobRef(ref.id, ref.mime, ref.size)
                                == MoonBridge.CLIPBOARD_COPY_FAILED) lastSeenImageUri = null;
                    });
                    queued = true;
                }
            } catch (Exception e) {
                LimeLog.warning("Clipboard sync: local image skipped: " + e.getMessage());
            } finally {
                if (staged != null) ClipboardImages.discard(staged);
                if (!queued) uiExecutor.execute(() -> {
                    if (generation == copy) lastSeenImageUri = null;
                });
            }
        });
    }

    private int pushLocal(String text) {
        int result = bridge.local(text);
        if (result == MoonBridge.CLIPBOARD_COPY_TOO_LARGE) {
            tell(TOLD_LARGE, context.getString(R.string.clipboard_sync_too_large,
                    context.getString(R.string.stream_clipboard_send)));
        } else if (result == MoonBridge.CLIPBOARD_COPY_FAILED) {
            tell(TOLD_SEND, context.getString(R.string.clipboard_sync_send_failed));
        }
        return result;
    }

    /** A text copy from the PC. Android tells of the write as a change, which the rules then skip. */
    public void received(String text) {
        if (!running || visible == null) return;
        newCopy();
        observedPlainText = text;
        writtenText = text;
        if (!clipboard.write(text)) {
            writtenText = null;
            tell(TOLD_WRITE, context.getString(R.string.clipboard_sync_write_failed));
        }
    }

    /** An inline PNG image from the PC (KIND_PNG). */
    public void receivedImage(byte[] png, String companionText) {
        if (!running || visible == null || !imagesEnabled || png == null || png.length == 0) return;
        long copy = supersede();
        worker.execute(() -> {
            if (generation != copy) return;
            File incoming = null;
            try {
                incoming = ClipboardImages.newIncoming(context);
                stagedIncomingImages.add(incoming);
                try (FileOutputStream out = new FileOutputStream(incoming)) {
                    out.write(png);
                }
                long hash = fnv1aBytes(png);
                final File placed = incoming;
                incoming = null;
                uiExecutor.execute(() -> placeIncomingImage(placed, companionText, copy, hash));
            } catch (Exception e) {
                LimeLog.warning("Clipboard sync: could not stage incoming image: " + e.getMessage());
            } finally {
                if (incoming != null) {
                    stagedIncomingImages.remove(incoming);
                    ClipboardImages.discard(incoming);
                }
            }
        });
    }

    /** An out-of-band blob reference from the PC (KIND_REF = 3). */
    public void receivedBlobRef(String id, String mime, long size, String companionText) {
        if (!running || visible == null || !imagesEnabled || imageTransport == null) return;
        if (!MIME_PNG.equals(mime) || id == null || id.isEmpty()) return;
        long copy = supersede();
        worker.execute(() -> {
            if (generation != copy) return;
            File incoming = null;
            try {
                incoming = ClipboardImages.newIncoming(context);
                stagedIncomingImages.add(incoming);
                File dest = incoming;
                String gotMime = whileNewest(copy, cancel -> imageTransport.downloadBlob(id, dest, cancel));
                if (!MIME_PNG.equals(gotMime)) {
                    stagedIncomingImages.remove(incoming);
                    ClipboardImages.discard(incoming);
                    incoming = null;
                    return;
                }
                long hash = fnv1aFile(incoming);
                final File placed = incoming;
                incoming = null;
                uiExecutor.execute(() -> placeIncomingImage(placed, companionText, copy, hash));
            } catch (Exception e) {
                LimeLog.warning("Clipboard sync: could not download image blob: " + e.getMessage());
            } finally {
                if (incoming != null) {
                    stagedIncomingImages.remove(incoming);
                    ClipboardImages.discard(incoming);
                }
            }
        });
    }

    private void placeIncomingImage(File file, String text, long copy, long hash) {
        if (!running || generation != copy) {
            stagedIncomingImages.remove(file);
            ClipboardImages.discard(file);
            return;
        }
        File previousActive = activeIncomingImage;
        Uri previousWritten = lastWrittenImageUri;
        Uri previousSeen = lastSeenImageUri;
        Uri uri = clipboard.writeImage(file, text, sharedUri -> {
            // Set before setPrimaryClip so synchronous OnPrimaryClipChangedListener never echoes.
            activeIncomingImage = file;
            lastWrittenImageUri = sharedUri;
            lastSeenImageUri = sharedUri;
        });
        if (uri != null) {
            observedPlainText = null;
            bridge.recordHash(hash);
            writtenText = null;
            activeIncomingImage = file;
            lastWrittenImageUri = uri;
            lastSeenImageUri = uri;
            stagedIncomingImages.remove(file);
            try {
                worker.execute(this::cleanupStaleIncomingImages);
            } catch (RejectedExecutionException ignored) {
                // Sync stopped concurrently; next receive cleans stale cache files.
            }
        } else {
            activeIncomingImage = previousActive;
            lastWrittenImageUri = previousWritten;
            lastSeenImageUri = previousSeen;
            stagedIncomingImages.remove(file);
            ClipboardImages.discard(file);
            tell(TOLD_WRITE, context.getString(R.string.clipboard_sync_write_failed));
        }
    }

    private void cleanupStaleIncomingImages() {
        File dir = new File(context.getCacheDir(), ClipboardImages.DIRECTORY);
        File[] files = dir.listFiles();
        if (files == null) {
            return;
        }
        for (File candidate : files) {
            // Inverse of placeIncomingImage's write order (activeIncomingImage = file, then staged.remove(file))
            // so a racing UI placement can never fall through both checks and get deleted.
            if (!stagedIncomingImages.contains(candidate) && !candidate.equals(activeIncomingImage)) {
                ClipboardImages.discard(candidate);
            }
        }
    }

    /** A copy from the PC the rules refused: MoonBridge.CLIPBOARD_REFUSED_*. */
    public void refused(int reason) {
        if (!running || visible == null) return;
        if (reason == MoonBridge.CLIPBOARD_REFUSED_IMAGE) {
            tell(TOLD_IMAGE, context.getString(R.string.clipboard_sync_image,
                    context.getString(R.string.stream_clipboard_image_receive)));
        } else {
            tell(TOLD_REFUSED, context.getString(R.string.clipboard_sync_refused));
        }
    }

    public void stop() {
        visible = null;
        if (running) clipboard.stopListening();
        newCopy();
        running = false;
        waiting = false;
        keptText = null;
        keptImage = null;
        if (ownedWorker != null) {
            ownedWorker.shutdownNow();
        }
    }

    private void tell(int kind, String text) {
        if ((told & kind) != 0) return;
        told |= kind;
        say.accept(text);
    }

    static ClipData imageClip(Uri uri, String text) {
        String[] types = text == null ? new String[] {MIME_PNG} : new String[] {MIME_PNG, "text/plain"};
        return new ClipData(BuildConfig.BRAND_NAME, types, new ClipData.Item(text, null, uri));
    }

    static long fnv1aBytes(byte[] data) {
        long h = 0xcbf29ce484222325L;
        for (byte b : data) {
            h ^= (b & 0xffL);
            h *= 0x100000001b3L;
        }
        return h;
    }

    static long fnv1aFile(File file) throws IOException {
        long h = 0xcbf29ce484222325L;
        byte[] buf = new byte[16 * 1024];
        try (FileInputStream in = new FileInputStream(file)) {
            int n;
            while ((n = in.read(buf)) != -1) {
                for (int i = 0; i < n; i++) {
                    h ^= (buf[i] & 0xffL);
                    h *= 0x100000001b3L;
                }
            }
        }
        return h;
    }

    private static byte[] readAllBytes(File file) throws IOException {
        byte[] out = new byte[(int) file.length()];
        try (FileInputStream in = new FileInputStream(file)) {
            int off = 0;
            while (off < out.length) {
                int n = in.read(out, off, out.length - off);
                if (n == -1) break;
                off += n;
            }
        }
        return out;
    }

    /** ClipboardManager; a write is marked sensitive like the stream menu's, so Android shows no preview. */
    static final class AndroidClipboard implements Clipboard {
        private final Context context;
        private final ClipboardManager manager;
        private final boolean splitSide;
        private ClipboardManager.OnPrimaryClipChangedListener listener;

        AndroidClipboard(Context context) {
            this(context, false);
        }

        AndroidClipboard(Context context, boolean splitSide) {
            this.context = context;
            this.splitSide = splitSide;
            manager = (ClipboardManager) context.getSystemService(Context.CLIPBOARD_SERVICE);
        }

        @Override
        public String read() {
            return readSnapshot(false).text;
        }

        @Override
        public ClipData readClip() {
            return manager == null ? null : manager.getPrimaryClip();
        }

        @Override
        public ClipSnapshot readSnapshot(boolean needClip) {
            if (manager == null) return new ClipSnapshot(null, null);
            ClipData clip = manager.getPrimaryClip();
            if (clip == null) return new ClipSnapshot(null, null);
            // An invitation is never the PC's to have. In split screen neither is a PC's copy: the other side wrote it.
            if (BrowserInviteClipboard.containsCode(clip.getDescription())
                    || (splitSide && PcClips.isFromPc(clip.getDescription()))) {
                return new ClipSnapshot("", null);
            }
            String text = (clip.getItemCount() == 0 || clip.getItemAt(0).getText() == null)
                    ? "" : clip.getItemAt(0).getText().toString();
            return new ClipSnapshot(text, needClip ? clip : null);
        }

        @Override
        public boolean write(String text) {
            if (manager == null) return false;
            ClipData clip = ClipData.newPlainText(BuildConfig.BRAND_NAME, text);
            PcClips.mark(clip);
            try {
                manager.setPrimaryClip(clip);
                return true;
            } catch (RuntimeException e) {
                LimeLog.warning("Clipboard sync: could not write the clipboard: " + e);
                return false;
            }
        }

        @Override
        public Uri writeImage(File pngFile, String text, Consumer<Uri> beforeSet) {
            if (manager == null) return null;
            try {
                Uri uri = ClipboardImages.share(context, pngFile);
                ClipData clip = imageClip(uri, text);
                PcClips.mark(clip);
                if (beforeSet != null) beforeSet.accept(uri);
                manager.setPrimaryClip(clip);
                return uri;
            } catch (RuntimeException e) {
                LimeLog.warning("Clipboard sync: could not write image to clipboard: " + e);
                return null;
            }
        }

        @Override
        public void listen(Runnable changed) {
            stopListening();
            if (manager == null) return;
            listener = changed::run;
            manager.addPrimaryClipChangedListener(listener);
        }

        @Override
        public void stopListening() {
            if (listener != null) {
                if (manager != null) {
                    manager.removePrimaryClipChangedListener(listener);
                }
                listener = null;
            }
        }
    }
}

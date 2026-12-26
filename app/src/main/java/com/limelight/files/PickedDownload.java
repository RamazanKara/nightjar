/** Writes directly only to a confirmed empty document. Other saves wait for a complete download. */
package com.limelight.files;

import android.content.ContentResolver;
import android.content.Context;
import android.net.Uri;
import android.os.ParcelFileDescriptor;

import java.io.File;
import java.io.FileInputStream;
import java.io.IOException;
import java.io.OutputStream;
import java.util.HashSet;
import java.util.Set;

public final class PickedDownload implements FileTransferController.Opener, AutoCloseable {
    public static final class CacheFullException extends IOException {
        CacheFullException() { super("Not enough free space on this device"); }
    }

    private static final Set<File> LIVE = new HashSet<>();
    private final ContentResolver resolver;
    private final File cache;
    private final Uri uri;
    private final long expected;
    private File staged;
    private boolean direct;

    public PickedDownload(Context context, Uri uri, long expected) {
        resolver = context.getContentResolver();
        cache = directory(context);
        this.uri = uri;
        this.expected = expected;
    }

    private static File directory(Context context) {
        return new File(context.getCacheDir(), "picked-downloads");
    }

    /** A previous process may have died without closing its downloads. */
    public static void sweep(Context context) {
        synchronized (LIVE) {
            File[] files = directory(context).listFiles();
            if (files == null) return;
            for (File file : files) {
                if (!LIVE.contains(file)) file.delete();
            }
        }
    }

    private ParcelFileDescriptor emptyDestination() throws IOException {
        if (FileShareIntents.documentSize(resolver, uri) != 0) return null;
        ParcelFileDescriptor fd;
        try {
            fd = resolver.openFileDescriptor(uri, "rw");
        } catch (IOException | IllegalArgumentException | SecurityException | UnsupportedOperationException rejected) {
            fd = null;
        }
        if (fd == null) {
            if (FileShareIntents.documentSize(resolver, uri) != 0) return null;
            fd = resolver.openFileDescriptor(uri, "w");
        }
        if (fd == null) throw new IOException("Cannot open save destination");
        if (fd.getStatSize() == 0) return fd;
        fd.close();
        return null;
    }

    private ParcelFileDescriptor destination() throws IOException {
        ParcelFileDescriptor fd = emptyDestination();
        if (fd != null) {
            direct = true;
            return fd;
        }
        synchronized (LIVE) {
            if (!cache.isDirectory() && !cache.mkdirs()) throw new IOException("Cannot create download cache");
            if (expected > cache.getUsableSpace()) throw new CacheFullException();
            staged = File.createTempFile("save-", ".part", cache);
            LIVE.add(staged);
        }
        return ParcelFileDescriptor.open(staged, ParcelFileDescriptor.MODE_WRITE_ONLY);
    }

    @Override public int open() throws IOException {
        try (ParcelFileDescriptor fd = destination()) {
            return fd.detachFd();
        }
    }

    public OutputStream stream() throws IOException {
        return new ParcelFileDescriptor.AutoCloseOutputStream(destination());
    }

    /** Called only after the network transfer and local write both succeeded. */
    @Override public void publish(long size) throws IOException {
        if (direct) return;
        try (FileInputStream in = new FileInputStream(staged)) {
            if (in.getChannel().size() != size) throw new IOException("Incomplete cached download");
            byte[] buffer = new byte[64 * 1024];
            try (OutputStream out = resolver.openOutputStream(uri, "wt")) {
                if (out == null) throw new IOException("Cannot open save destination");
                int count;
                while ((count = in.read(buffer)) != -1) out.write(buffer, 0, count);
                out.flush();
            }
        }
    }

    /** Check ownership when the job ends, including cancellation before the worker ran. */
    Runnable onFailure(Runnable discard) {
        return () -> {
            if (direct) discard.run();
        };
    }

    public boolean wroteDirectly() {
        return direct;
    }

    @Override public void close() {
        if (staged == null) return;
        synchronized (LIVE) {
            staged.delete();
            LIVE.remove(staged);
            staged = null;
        }
    }
}

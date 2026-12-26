/** Provider modes, interruption and cache lifetime for both download screens. */
package com.limelight.files;

import static org.junit.Assert.*;

import android.app.Application;
import android.content.ContentProvider;
import android.content.ContentValues;
import android.database.Cursor;
import android.database.MatrixCursor;
import android.net.Uri;
import android.os.ParcelFileDescriptor;

import org.junit.Before;
import org.junit.Test;
import org.junit.runner.RunWith;
import org.robolectric.RobolectricTestRunner;
import org.robolectric.RuntimeEnvironment;
import org.robolectric.annotation.Config;
import org.robolectric.Robolectric;

import java.io.File;
import java.io.FileNotFoundException;
import java.io.IOException;
import java.io.OutputStream;
import java.nio.file.Files;
import java.util.ArrayList;
import java.util.Arrays;
import java.util.Collections;
import java.util.List;

@RunWith(RobolectricTestRunner.class)
@Config(sdk = 29, application = Application.class)
public class PickedDownloadTest {
    private static final Uri URI = Uri.parse("content://picked.test/save");
    private static final byte[] OLD = {1, 2, 3};
    private static final byte[] NEW = {4, 5};
    private Application app;
    private File cache;
    private Provider provider;

    public static final class Provider extends ContentProvider {
        File file;
        long size;
        boolean rejectReadWrite;
        final List<String> modes = new ArrayList<>();
        @Override public boolean onCreate() { return true; }
        @Override public Cursor query(Uri uri, String[] columns, String s, String[] args, String order) {
            MatrixCursor cursor = new MatrixCursor(columns);
            cursor.addRow(new Object[]{size});
            return cursor;
        }
        @Override public ParcelFileDescriptor openFile(Uri uri, String mode) throws FileNotFoundException {
            modes.add(mode);
            if (rejectReadWrite && mode.equals("rw")) throw new FileNotFoundException("Write only");
            return ParcelFileDescriptor.open(file, ParcelFileDescriptor.parseMode(mode));
        }
        @Override public String getType(Uri uri) { return "application/octet-stream"; }
        @Override public Uri insert(Uri uri, ContentValues values) { throw new AssertionError(); }
        @Override public int delete(Uri uri, String s, String[] args) { throw new AssertionError(); }
        @Override public int update(Uri uri, ContentValues values, String s, String[] args) { throw new AssertionError(); }
    }

    @Before public void setup() throws Exception {
        app = RuntimeEnvironment.getApplication();
        cache = new File(app.getCacheDir(), "picked-downloads");
        provider = Robolectric.buildContentProvider(Provider.class).create(URI.getAuthority()).get();
        provider.file = File.createTempFile("target", ".bin", app.getFilesDir());
    }

    @Test public void overwritesOnlyAfterCompletionAndCleansUpEveryExit() throws Exception {
        for (long size : new long[]{0, OLD.length, -1}) {
            for (boolean reject : new boolean[]{false, true}) {
                for (String outcome : new String[]{"cancel", "failure", "success"}) {
                    provider.size = size;
                    provider.rejectReadWrite = reject;
                    provider.modes.clear();
                    byte[] before = size == 0 ? new byte[0] : OLD;
                    Files.write(provider.file.toPath(), before);
                    try (PickedDownload save = new PickedDownload(app, URI, NEW.length)) {
                        try (OutputStream out = save.stream()) {
                            out.write(NEW);
                        }
                        assertEquals(size == 0, save.wroteDirectly());
                        if (size != 0) {
                            assertTrue(provider.modes.isEmpty());
                            assertArrayEquals(before, Files.readAllBytes(provider.file.toPath()));
                        }
                        if (outcome.equals("success")) save.publish(NEW.length);
                        else {
                            java.util.concurrent.atomic.AtomicBoolean discard = new java.util.concurrent.atomic.AtomicBoolean();
                            save.onFailure(() -> discard.set(true)).run();
                            assertEquals(size == 0, discard.get());
                        }
                        if (outcome.equals("failure")) throw new IOException("Network failed");
                    } catch (IOException e) {
                        assertEquals("Network failed", e.getMessage());
                    }
                    assertArrayEquals(size == 0 || outcome.equals("success") ? NEW : before,
                            Files.readAllBytes(provider.file.toPath()));
                    if (size == 0) assertEquals(reject ? Arrays.asList("rw", "w") :
                            Collections.singletonList("rw"), provider.modes);
                    else assertEquals(outcome.equals("success") ? Collections.singletonList("wt") :
                            Collections.emptyList(), provider.modes);
                    assertTrue(!cache.exists() || cache.list().length == 0);
                }
            }
        }
    }

    @Test public void staleEmptyMetadataCannotAuthorizeOverwritingOrDeletingContent() throws Exception {
        provider.size = 0;
        Files.write(provider.file.toPath(), OLD);
        try (PickedDownload save = new PickedDownload(app, URI, 2)) {
            try (OutputStream out = save.stream()) { out.write(NEW); }
            assertFalse(save.wroteDirectly());
        }
        assertArrayEquals(OLD, Files.readAllBytes(provider.file.toPath()));
        assertEquals(0, cache.list().length);
    }

    @Test public void insufficientSpaceAndShortCacheNeverOpenTheOriginal() throws Exception {
        provider.size = -1;
        Files.write(provider.file.toPath(), OLD);
        try (PickedDownload save = new PickedDownload(app, URI, Long.MAX_VALUE)) {
            assertTrue(assertThrows(IOException.class, save::stream).getMessage().contains("free space"));
        }
        try (PickedDownload save = new PickedDownload(app, URI, 10)) {
            try (OutputStream out = save.stream()) { out.write(1); }
            assertThrows(IOException.class, () -> save.publish(10));
        }
        assertTrue(provider.modes.isEmpty());
        assertArrayEquals(OLD, Files.readAllBytes(provider.file.toPath()));
        assertEquals(0, cache.list().length);
    }

    @Test public void restartCleansDeadProcessCopyAndKeepsLiveDownload() throws Exception {
        provider.size = -1;
        Files.write(provider.file.toPath(), OLD);
        try (PickedDownload save = new PickedDownload(app, URI, 2)) {
            try (OutputStream out = save.stream()) { out.write(NEW); }
            File orphan = File.createTempFile("save-", ".part", cache);
            Files.write(orphan.toPath(), OLD);
            PickedDownload.sweep(app);
            assertFalse(orphan.exists());
            assertArrayEquals(OLD, Files.readAllBytes(provider.file.toPath()));
            save.publish(2);
        }
        assertArrayEquals(NEW, Files.readAllBytes(provider.file.toPath()));
        assertEquals(0, cache.list().length);
    }

    @Test public void readyExportUsesOnlyTruncatingWriteEvenWithoutSize() throws Exception {
        provider.size = -1;
        provider.rejectReadWrite = true;
        Files.write(provider.file.toPath(), OLD);
        FileShareIntents.writeReady(app.getContentResolver(), URI, NEW);
        assertEquals(Collections.singletonList("wt"), provider.modes);
        assertArrayEquals(NEW, Files.readAllBytes(provider.file.toPath()));
    }
}

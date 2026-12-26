/** Offline tests for WorkFileStore filename rules, SAF URI gating, leftover staging files and clipboard isolation. */
package com.limelight.workstation;

import static org.junit.Assert.assertEquals;
import static org.junit.Assert.assertFalse;
import static org.junit.Assert.assertNotNull;
import static org.junit.Assert.assertTrue;
import static org.robolectric.Shadows.shadowOf;

import android.app.Activity;
import android.app.Application;
import android.content.ClipData;
import android.content.ClipboardManager;
import android.content.Context;
import android.net.Uri;

import org.junit.Test;
import org.junit.runner.RunWith;
import org.robolectric.Robolectric;
import org.robolectric.RobolectricTestRunner;
import org.robolectric.RuntimeEnvironment;
import org.robolectric.android.controller.ActivityController;
import org.robolectric.annotation.Config;

import java.io.File;
import java.io.FileOutputStream;
import java.nio.charset.StandardCharsets;

/** Verifies M3 Windows filename parity, H10 SAF publication/cleanup, and H6 clipboard isolation. */
@RunWith(RobolectricTestRunner.class)
@Config(sdk = 29, application = Application.class)
public class WorkFileStoreTest {
    @Test
    public void safeDisplayNameMatchesNativeApiWindowsRulesAndUtf8ByteLimit() {
        assertTrue(WorkFileStore.safeDisplayName("report.txt"));
        assertTrue(WorkFileStore.safeDisplayName("日本語.txt"));

        // >255 UTF-8 bytes even with <255 UTF-16 chars (CJK 3 bytes each: 86 * 3 = 258 bytes)
        StringBuilder longCjk = new StringBuilder();
        for (int i = 0; i < 86; i++) longCjk.append('漢');
        assertFalse("UTF-8 length > 255 must be rejected",
                WorkFileStore.safeDisplayName(longCjk.toString()));

        StringBuilder okCjk = new StringBuilder();
        for (int i = 0; i < 85; i++) okCjk.append('漢'); // 255 bytes exact
        assertTrue(WorkFileStore.safeDisplayName(okCjk.toString()));

        // Reserved Windows device names including CLOCK$, COM0, LPT0, superscripts, CONIN$
        assertFalse(WorkFileStore.safeDisplayName("CLOCK$"));
        assertFalse(WorkFileStore.safeDisplayName("clock$.txt"));
        assertFalse(WorkFileStore.safeDisplayName("COM0"));
        assertFalse(WorkFileStore.safeDisplayName("LPT0.log"));
        assertFalse(WorkFileStore.safeDisplayName("COM\u00B9"));
        assertFalse(WorkFileStore.safeDisplayName("LPT\u00B2.txt"));
        assertFalse(WorkFileStore.safeDisplayName("COM\u00B3"));
        assertFalse(WorkFileStore.safeDisplayName("CONIN$"));
        assertFalse(WorkFileStore.safeDisplayName("CONOUT$"));
        // M3: ASCII-only uppercasing parity with Rust (U+0131 dotless 'ı' must NOT fold to 'I').
        assertTrue("Dotless i (U+0131) must match Rust ASCII-only uppercasing",
                WorkFileStore.safeDisplayName("CON\u0131N$.txt"));
        assertFalse(WorkFileStore.safeDisplayName("AUX.txt"));
        assertFalse(WorkFileStore.safeDisplayName("NUL"));
        assertFalse(WorkFileStore.safeDisplayName("bad\u007fname.txt"));
        assertFalse(WorkFileStore.safeDisplayName("trailing."));
        assertFalse(WorkFileStore.safeDisplayName("trailing "));
        assertFalse(WorkFileStore.safeDisplayName("a/b.txt"));
        assertFalse(WorkFileStore.safeDisplayName("a\\b.txt"));
    }

    @Test
    public void safUriValidationIsStrict() throws Exception {
        Application app = RuntimeEnvironment.getApplication();
        assertTrue(WorkFileStore.isAuthorizedSafUri(Uri.parse(
                "content://com.android.externalstorage.documents/document/primary:test.txt")));
        assertFalse(WorkFileStore.isAuthorizedSafUri(null));
        assertFalse(WorkFileStore.isAuthorizedSafUri(Uri.parse("file:///etc/passwd")));
        assertFalse(WorkFileStore.isAuthorizedSafUri(Uri.parse("http://example.com/a.bin")));

        File staged = WorkFileStore.newDownloadStaging(app);
        assertNotNull(staged);
        try (FileOutputStream out = new FileOutputStream(staged)) {
            out.write("hello".getBytes(StandardCharsets.UTF_8));
        }
        assertTrue(staged.isFile());
        // Unauthorized file:// destination is refused without publishing.
        assertFalse(WorkFileStore.publishDownload(app, staged, Uri.parse("file:///tmp/out.txt"), 5));

        WorkFileStore.deleteQuietly(staged);
        assertFalse(staged.exists());
    }

    private static File write(File file) throws Exception {
        try (FileOutputStream out = new FileOutputStream(file)) {
            out.write("data".getBytes(StandardCharsets.UTF_8));
        }
        return file;
    }

    @Test
    public void onlyStagingFilesOfAnEarlierProcessAreLeftovers() throws Exception {
        Application app = RuntimeEnvironment.getApplication();
        File active = write(WorkFileStore.newDownloadStaging(app));
        File directory = active.getParentFile();
        // What an app process that was killed leaves: nothing in this process knows these.
        File oldDownload = write(new File(directory, "download-1234.part"));
        File oldUpload = write(new File(directory, "upload-5678.part"));
        // Not staging files: a finished file, a folder, and a half file of another part of the app.
        File finished = write(new File(directory, "report.pdf"));
        File folder = new File(directory, "folder.part");
        assertTrue(folder.mkdir());
        File clips = new File(app.getCacheDir(), "clips");
        assertTrue(clips.isDirectory() || clips.mkdirs());
        File otherHalf = write(new File(clips, "clip-1.mp4.part"));

        WorkFileStore.deleteLeftovers(app);

        assertFalse(oldDownload.exists());
        assertFalse(oldUpload.exists());
        assertTrue("a running, paused or publishing transfer keeps its file", active.isFile());
        assertTrue(finished.isFile());
        assertTrue(folder.isDirectory());
        assertTrue(otherHalf.isFile());

        // Its owner still deletes it when the transfer is over.
        WorkFileStore.deleteQuietly(active);
        assertFalse(active.exists());
    }

    @Test
    public void aStagedUploadIsNoLeftoverUntilItsOwnerDeletesIt() throws Exception {
        Application app = RuntimeEnvironment.getApplication();
        Uri source = Uri.parse("content://com.example.documents/upload.txt");
        shadowOf(app.getContentResolver()).registerInputStream(source,
                new java.io.ByteArrayInputStream("hello".getBytes(StandardCharsets.UTF_8)));
        WorkFileStore.StagedUpload[] staged = new WorkFileStore.StagedUpload[1];
        WorkFileStore.stageUpload(app, source, Runnable::run, Runnable::run, new WorkFileStore.UploadCallback() {
            @Override public void onStaged(WorkFileStore.StagedUpload upload) { staged[0] = upload; }
            @Override public void onFailed(String message) { throw new AssertionError(message); }
        });
        File file = new File(staged[0].path);
        assertEquals(5, staged[0].size);

        WorkFileStore.deleteLeftovers(app);
        assertTrue(file.isFile());

        WorkFileStore.deleteQuietly(file);
        assertFalse(file.exists());
    }

    @Test
    public void noStagingFolderMeansNothingToDelete() {
        WorkFileStore.deleteLeftovers(RuntimeEnvironment.getApplication());
    }

    @Test
    public void workClipboardCacheIsIsolatedAndClearOwnedPreservesUnrelatedUserClips()
            throws Exception {
        Application app = RuntimeEnvironment.getApplication();
        File sharedDir = new File(app.getCacheDir(), "clipboard");
        assertTrue(sharedDir.isDirectory() || sharedDir.mkdirs());
        File unrelatedSharedImage = new File(sharedDir, "game-stream-image.png");
        try (FileOutputStream out = new FileOutputStream(unrelatedSharedImage)) {
            out.write(new byte[]{1, 2, 3, 4});
        }
        assertTrue(unrelatedSharedImage.isFile());

        ClipboardManager manager =
                (ClipboardManager) app.getSystemService(Context.CLIPBOARD_SERVICE);
        assertNotNull(manager);

        WorkClipboardBridge bridge = new WorkClipboardBridge(app, null);
        bridge.updateGrants(true, true);
        assertTrue(bridge.applyRemote(1, "session clip"));
        assertEquals("session clip", manager.getPrimaryClip().getItemAt(0).getText().toString());

        // Overwrite clipboard with an unrelated user clip (no session owner marker).
        manager.setPrimaryClip(ClipData.newPlainText("user", "personal note"));
        bridge.detach();

        assertTrue("Work detach must never delete unrelated shared clipboard images",
                unrelatedSharedImage.isFile());
        assertNotNull(manager.getPrimaryClip());
        assertEquals("Work detach must not clobber a non-owned user clip",
                "personal note", manager.getPrimaryClip().getItemAt(0).getText().toString());

        // When the clip IS still owned by the Work session, detach clears it cleanly.
        bridge.updateGrants(true, true);
        assertTrue(bridge.applyRemote(2, "sensitive host secret"));
        bridge.detach();
        ClipData after = manager.getPrimaryClip();
        assertTrue(after == null || after.getItemCount() == 0
                || after.getItemAt(0).getText() == null
                || after.getItemAt(0).getText().length() == 0);
        unrelatedSharedImage.delete();
    }

    @Test
    public void whatAnEndedSessionLeftGoesWhenANightjarWindowGetsTheFocus() {
        Application app = RuntimeEnvironment.getApplication();
        WorkClipboardLeftovers.install(app);
        ClipboardManager manager = app.getSystemService(ClipboardManager.class);
        WorkClipboardBridge bridge = new WorkClipboardBridge(app, null);
        bridge.updateGrants(true, true);
        assertTrue(bridge.applyRemote(1, "from Work"));
        ClipData copy = manager.getPrimaryClip();
        try (ActivityController<Activity> window = Robolectric.buildActivity(Activity.class).setup()) {
            window.windowFocusChanged(false).windowFocusChanged(true);
            assertEquals("Work goes on", "from Work", manager.getPrimaryClip().getItemAt(0).getText().toString());

            window.windowFocusChanged(false);
            bridge.detach();
            manager.setPrimaryClip(copy); // As if Android had not let the app without the focus see it.
            window.windowFocusChanged(true);
            assertFalse(manager.hasPrimaryClip());

            window.windowFocusChanged(false);
            manager.setPrimaryClip(ClipData.newPlainText("user", "personal note"));
            window.windowFocusChanged(true);
            assertEquals("personal note", manager.getPrimaryClip().getItemAt(0).getText().toString());

            window.pause();
            manager.setPrimaryClip(copy);
            window.resume();
            assertFalse("Also when the window comes back with the focus", manager.hasPrimaryClip());
        }
    }

    @Test
    public void aPictureOfAKilledNightjarGoesWithItsNextStartAndOneInUseStays() throws Exception {
        Application app = RuntimeEnvironment.getApplication();
        File folder = WorkClipboardLeftovers.pictures(app);
        assertTrue(folder.isDirectory() || folder.mkdirs());
        File picture = new File(folder, "work-clipboard-1.png");
        for (boolean inUse : new boolean[]{true, false}) {
            write(picture);
            WorkClipboardLeftovers.LIVE.clear();
            if (inUse) WorkClipboardLeftovers.LIVE.add("a session");
            WorkClipboardLeftovers.install(app); // As a new process does.
            try (ActivityController<Activity> window = Robolectric.buildActivity(Activity.class).setup()) {
                java.util.concurrent.FutureTask<Void> before = new java.util.concurrent.FutureTask<>(() -> null);
                WorkFileStore.ioExecutor().execute(before);
                before.get();
                assertEquals(inUse, picture.exists());
            }
            WorkClipboardLeftovers.LIVE.clear();
        }
    }

    public static final class DiscardingStreamProvider extends android.content.ContentProvider {
        @Override public boolean onCreate() { return true; }
        @Override public android.database.Cursor query(Uri u, String[] p, String s, String[] sa, String o) { return null; }
        @Override public String getType(Uri u) { return "application/octet-stream"; }
        @Override public Uri insert(Uri u, android.content.ContentValues v) { return null; }
        @Override public int delete(Uri u, String s, String[] sa) { return 0; }
        @Override public int update(Uri u, android.content.ContentValues v, String s, String[] sa) { return 0; }
        @Override public android.os.ParcelFileDescriptor openFile(Uri uri, String mode) {
            // Simulates a provider that cannot offer a verifiable ParcelFileDescriptor.
            return null;
        }
    }

    public static final class VerifiedFileProvider extends android.content.ContentProvider {
        static File destination;
        @Override public boolean onCreate() { return true; }
        @Override public android.database.Cursor query(Uri u, String[] p, String s, String[] sa, String o) { return null; }
        @Override public String getType(Uri u) { return "application/octet-stream"; }
        @Override public Uri insert(Uri u, android.content.ContentValues v) { return null; }
        @Override public int delete(Uri u, String s, String[] sa) { return 0; }
        @Override public int update(Uri u, android.content.ContentValues v, String s, String[] sa) { return 0; }
        @Override public android.os.ParcelFileDescriptor openFile(Uri uri, String mode)
                throws java.io.FileNotFoundException {
            return android.os.ParcelFileDescriptor.open(destination,
                    android.os.ParcelFileDescriptor.parseMode(mode));
        }
    }

    @Test
    public void publishDownloadRejectsUnverifiableProviderAndPublishesAdoptedFdStrictly()
            throws Exception {
        Application app = RuntimeEnvironment.getApplication();
        org.robolectric.Robolectric.buildContentProvider(DiscardingStreamProvider.class)
                .create("com.limelight.test.discard");
        org.robolectric.Robolectric.buildContentProvider(VerifiedFileProvider.class)
                .create("com.limelight.test.verified");

        byte[] payload = "verified-saf-download-bytes".getBytes(StandardCharsets.UTF_8);
        File staged = WorkFileStore.newDownloadStaging(app);
        assertNotNull(staged);
        try (FileOutputStream out = new FileOutputStream(staged)) {
            out.write(payload);
        }

        // Unverifiable provider (no ParcelFileDescriptor) MUST fail closed!
        Uri discardingUri = Uri.parse("content://com.limelight.test.discard/doc/1");
        assertFalse("Unverifiable provider must be rejected instead of faking success",
                WorkFileStore.publishDownload(app, staged, discardingUri, payload.length));

        // Verified provider publishes exact bytes from an adopted ParcelFileDescriptor without path reopen.
        File dest = File.createTempFile("saf-dest", ".bin", app.getCacheDir());
        VerifiedFileProvider.destination = dest;
        Uri verifiedUri = Uri.parse("content://com.limelight.test.verified/doc/1");
        android.os.ParcelFileDescriptor sourcePfd = android.os.ParcelFileDescriptor.open(
                staged, android.os.ParcelFileDescriptor.MODE_READ_ONLY);
        assertTrue(WorkFileStore.publishDownloadFromFd(app, sourcePfd, verifiedUri, payload.length));
        assertEquals(payload.length, dest.length());
        byte[] actual = java.nio.file.Files.readAllBytes(dest.toPath());
        assertEquals(new String(payload, StandardCharsets.UTF_8),
                new String(actual, StandardCharsets.UTF_8));

        // A later save must not overwrite an existing document, even with a valid source.
        byte[] previous = {1, 2, 3};
        java.nio.file.Files.write(dest.toPath(), previous);
        assertFalse(WorkFileStore.publishDownload(app, staged, verifiedUri, payload.length));
        org.junit.Assert.assertArrayEquals(previous, java.nio.file.Files.readAllBytes(dest.toPath()));

        // Mismatched expected size fails closed even on a verified provider.
        android.os.ParcelFileDescriptor badSizePfd = android.os.ParcelFileDescriptor.open(
                staged, android.os.ParcelFileDescriptor.MODE_READ_ONLY);
        assertFalse(WorkFileStore.publishDownloadFromFd(
                app, badSizePfd, verifiedUri, payload.length + 10));

        staged.delete();
        dest.delete();
    }
}

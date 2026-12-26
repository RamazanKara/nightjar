/** Local staging and SAF publication for Nightjar Work shared-folder files. */
package com.limelight.workstation;

import android.content.ContentResolver;
import android.content.Context;
import android.database.Cursor;
import android.net.Uri;
import android.os.ParcelFileDescriptor;
import android.provider.OpenableColumns;

import androidx.annotation.NonNull;
import androidx.annotation.Nullable;

import com.limelight.files.FileShareIntents;
import java.io.File;
import java.io.FileInputStream;
import java.io.FileOutputStream;
import java.io.IOException;
import java.io.InputStream;
import java.io.OutputStream;
import java.nio.charset.StandardCharsets;
import java.security.MessageDigest;
import java.security.NoSuchAlgorithmException;
import java.util.ArrayList;
import java.util.Arrays;
import java.util.HashSet;
import java.util.List;
import java.util.Locale;
import java.util.Set;
import java.util.concurrent.Executor;
import java.util.concurrent.Executors;

/**
 * Copies a SAF-picked upload into a private app-cache staging file while computing its SHA-256,
 * creates empty private staging files for downloads (the protocol rejects existing data), and
 * publishes a completed download to the SAF document chosen by the user. No host path is derived
 * from a display name and staging files live under the app cache only.
 */
public final class WorkFileStore {
    public static final long MAX_FILE_BYTES = 16L * 1024L * 1024L * 1024L;
    private static final String DIRECTORY = "work-files";
    /** Staging files this process created and has not deleted yet; also the lock for creating them. */
    private static final Set<String> IN_USE = new HashSet<>();
    private static final Executor IO = Executors.newSingleThreadExecutor(runnable -> {
        Thread thread = new Thread(runnable, "nightjar-work-files");
        thread.setDaemon(true);
        return thread;
    });

    /** Shared daemon executor for upload staging and download publication. */
    public static Executor ioExecutor() {
        return IO;
    }

    /** One staged upload ready for RWBN kind 11. */
    public static final class StagedUpload {
        public final String name;
        public final long size;
        public final String sha256;
        public final String path;

        StagedUpload(String name, long size, String sha256, String path) {
            this.name = name;
            this.size = size;
            this.sha256 = sha256;
            this.path = path;
        }
    }

    /** Receives the staging result on the caller's main executor. */
    public interface UploadCallback {
        void onStaged(@NonNull StagedUpload upload);

        void onFailed(@NonNull String message);
    }

    private WorkFileStore() {
    }

    /** True only for an authorized Android Storage Access Framework {@code content://} URI. */
    public static boolean isAuthorizedSafUri(@Nullable Uri uri) {
        return uri != null && "content".equals(uri.getScheme());
    }

    /** Creates an empty private staging file for one download, or null when storage is unavailable. */
    @Nullable
    public static File newDownloadStaging(@NonNull Context context) {
        try {
            File directory = new File(context.getCacheDir(), DIRECTORY);
            if (!directory.isDirectory() && !directory.mkdirs()) return null;
            File file = createStaging(directory, "download-");
            if (file.length() != 0) {
                deleteQuietly(file);
                return null;
            }
            return file;
        } catch (IOException | SecurityException failed) {
            return null;
        }
    }

    private static File createStaging(File directory, String prefix) throws IOException {
        synchronized (IN_USE) {
            File file = File.createTempFile(prefix, ".part", directory);
            IN_USE.add(file.getAbsolutePath());
            return file;
        }
    }

    /**
     * Deletes the staging files of transfers that ended together with an earlier app process: each can be as large
     * as the file it was for, and nothing else removes it. Files of this process's transfers stay, also while one is
     * paused or being published. Only the app's main process stages files. Reads the disk, so off the main thread.
     */
    public static void deleteLeftovers(@NonNull Context context) {
        File[] files = new File(context.getCacheDir(), DIRECTORY).listFiles();
        if (files == null) return;
        List<File> leftovers = new ArrayList<>();
        for (File file : files) {
            if (file.isFile() && file.getName().endsWith(".part")) leftovers.add(file);
        }
        // Filtered after listing: a file that was listed while being created is registered once the lock is free.
        synchronized (IN_USE) {
            leftovers.removeIf(file -> IN_USE.contains(file.getAbsolutePath()));
        }
        for (File file : leftovers) deleteQuietly(file);
    }

    /** Copies a document-picker URI into a private staging file and computes its SHA-256. */
    public static void stageUpload(@NonNull Context context, @NonNull Uri uri,
                                   @NonNull Executor worker, @NonNull Executor main,
                                   @NonNull UploadCallback callback) {
        Context app = context.getApplicationContext() == null
                ? context : context.getApplicationContext();
        worker.execute(() -> {
            if (!isAuthorizedSafUri(uri)) {
                uploadFailed(main, callback, msg(app, "ws_err_file_uri_not_allowed",
                        "Only Storage Access Framework documents can be uploaded."));
                return;
            }
            File staging = null;
            byte[] buffer = new byte[64 * 1024];
            try {
                ContentResolver resolver = app.getContentResolver();
                String name = null;
                long reportedSize = -1;
                try (Cursor cursor = resolver.query(uri,
                        new String[]{OpenableColumns.DISPLAY_NAME, OpenableColumns.SIZE},
                        null, null, null)) {
                    if (cursor != null && cursor.moveToFirst()) {
                        int nameIndex = cursor.getColumnIndex(OpenableColumns.DISPLAY_NAME);
                        int sizeIndex = cursor.getColumnIndex(OpenableColumns.SIZE);
                        if (nameIndex >= 0) name = cursor.getString(nameIndex);
                        if (sizeIndex >= 0 && !cursor.isNull(sizeIndex)) {
                            reportedSize = cursor.getLong(sizeIndex);
                        }
                    }
                } catch (RuntimeException ignored) {
                }
                if (name == null || name.trim().isEmpty()) {
                    String last = uri.getLastPathSegment();
                    name = last == null || last.isEmpty() ? "file" : last;
                }
                if (!safeDisplayName(name)) {
                    uploadFailed(main, callback, msg(app, "ws_err_file_name_not_allowed",
                            "The selected filename is not allowed on Windows."));
                    return;
                }
                if (reportedSize > MAX_FILE_BYTES) {
                    uploadFailed(main, callback, msg(app, "ws_err_file_too_large",
                            "The selected file exceeds the 16 GiB limit."));
                    return;
                }
                File directory = new File(app.getCacheDir(), DIRECTORY);
                if (!directory.isDirectory() && !directory.mkdirs()) {
                    uploadFailed(main, callback, msg(app, "ws_err_file_storage_unavailable",
                            "Local staging storage is unavailable."));
                    return;
                }
                staging = createStaging(directory, "upload-");
                MessageDigest digest = MessageDigest.getInstance("SHA-256");
                long total = 0;
                try (InputStream in = resolver.openInputStream(uri)) {
                    if (in == null) {
                        throw new IOException("The selected document could not be opened");
                    }
                    try (FileOutputStream out = new FileOutputStream(staging)) {
                        int read;
                        while ((read = in.read(buffer)) != -1) {
                            total += read;
                            if (total > MAX_FILE_BYTES) {
                                throw new IOException("The selected file exceeds the 16 GiB limit");
                            }
                            out.write(buffer, 0, read);
                            digest.update(buffer, 0, read);
                        }
                        out.flush();
                        out.getFD().sync();
                    }
                }
                String sha256 = hex(digest.digest());
                String stagedName = name;
                long stagedSize = total;
                File stagedFile = staging;
                UploadCallback complete = callback;
                main.execute(() -> complete.onStaged(new StagedUpload(stagedName, stagedSize,
                        sha256, stagedFile.getAbsolutePath())));
            } catch (IOException | RuntimeException | NoSuchAlgorithmException failed) {
                deleteQuietly(staging);
                uploadFailed(main, callback, msg(app, "ws_err_file_stage_failed",
                        "Could not stage the selected file for upload."));
            } finally {
                Arrays.fill(buffer, (byte) 0);
            }
        });
    }

    private static void uploadFailed(Executor main, UploadCallback callback, String message) {
        main.execute(() -> callback.onFailed(message));
    }

    /** Streams a completed private download staging file into the SAF document target. */
    public static boolean publishDownload(@NonNull Context context, @NonNull File staging,
                                          @NonNull Uri targetUri) {
        if (staging == null || !staging.isFile()) return false;
        return publishDownload(context, staging, targetUri, staging.length());
    }

    /**
     * Streams a completed private download staging file into an authorized {@code content://}
     * SAF document using a verified open file descriptor and strict destination size verification.
     */
    public static boolean publishDownload(@NonNull Context context, @NonNull File staging,
                                          @NonNull Uri targetUri, long expectedSize) {
        if (context == null || staging == null || !staging.isFile()) return false;
        if (!isAuthorizedSafUri(targetUri)) return false;
        if (expectedSize < 0 || expectedSize > MAX_FILE_BYTES) return false;
        try (FileInputStream in = new FileInputStream(staging)) {
            long stagedBytes = in.getChannel().size();
            if (stagedBytes != expectedSize || stagedBytes > MAX_FILE_BYTES) return false;
            return writeVerifiedSaf(context.getContentResolver(), in, targetUri, expectedSize);
        } catch (IOException | RuntimeException failed) {
            return false;
        }
    }

    /**
     * Streams an already-verified native download descriptor (adopted via
     * {@link ParcelFileDescriptor#adoptFd(int)}) into an authorized {@code content://} SAF
     * document without reopening any filesystem path. Always closes {@code sourcePfd}.
     */
    public static boolean publishDownloadFromFd(@NonNull Context context,
                                                @NonNull ParcelFileDescriptor sourcePfd,
                                                @NonNull Uri targetUri,
                                                long expectedSize) {
        if (sourcePfd == null) return false;
        try (ParcelFileDescriptor ownedSource = sourcePfd) {
            if (context == null || !isAuthorizedSafUri(targetUri)) return false;
            if (expectedSize < 0 || expectedSize > MAX_FILE_BYTES) return false;
            try (FileInputStream in = new FileInputStream(ownedSource.getFileDescriptor())) {
                in.getChannel().position(0L);
                long stagedBytes = in.getChannel().size();
                if (stagedBytes != expectedSize || stagedBytes > MAX_FILE_BYTES) return false;
                return writeVerifiedSaf(context.getContentResolver(), in, targetUri, expectedSize);
            }
        } catch (IOException | RuntimeException failed) {
            return false;
        }
    }

    private static boolean writeVerifiedSaf(@NonNull ContentResolver resolver,
                                            @NonNull InputStream in,
                                            @NonNull Uri targetUri,
                                            long expectedSize) throws IOException {
        byte[] buffer = new byte[64 * 1024];
        try {
            try (ParcelFileDescriptor owned = FileShareIntents.openEmptyDocument(resolver, targetUri);
                 FileOutputStream out = new FileOutputStream(owned.getFileDescriptor())) {
                long written = copyStream(in, out, buffer);
                out.flush();
                owned.getFileDescriptor().sync();
                if (written != expectedSize) return false;
                long channelSize = -1L;
                try {
                    channelSize = out.getChannel().size();
                } catch (IOException ignored) {
                }
                long stat = owned.getStatSize();
                if (channelSize >= 0L) {
                    if (channelSize != expectedSize) return false;
                    return stat < 0L || stat == expectedSize;
                }
                return stat == expectedSize;
            }
        } finally {
            Arrays.fill(buffer, (byte) 0);
        }
    }

    /** Closes a {@link ParcelFileDescriptor} quietly, ignoring errors. */
    public static void closeQuietly(@Nullable ParcelFileDescriptor pfd) {
        if (pfd == null) return;
        try {
            pfd.close();
        } catch (IOException | RuntimeException ignored) {
        }
    }

    private static long copyStream(InputStream in, OutputStream out, byte[] buffer)
            throws IOException {
        long written = 0;
        int read;
        while ((read = in.read(buffer)) != -1) {
            out.write(buffer, 0, read);
            written += read;
        }
        return written;
    }

    /** Deletes a staging file, ignoring absence. */
    public static void deleteQuietly(@Nullable File file) {
        if (file == null) return;
        try {
            if (file.exists()) file.delete();
        } catch (RuntimeException ignored) {
        }
        synchronized (IN_USE) {
            IN_USE.remove(file.getAbsolutePath());
        }
    }

    /**
     * Mirrors {@code rubylight_native_api::workstation::is_safe_entry_name}: UTF-8 byte length
     * {@code <= 255}, no control or Windows-forbidden characters, and no reserved DOS/Windows
     * device names including {@code CLOCK$}, {@code COM0}/{@code LPT0}, or superscript suffixes.
     */
    public static boolean safeDisplayName(@Nullable String name) {
        if (name == null || name.isEmpty() || name.equals(".") || name.equals("..")) return false;
        if (name.getBytes(StandardCharsets.UTF_8).length > 255) return false;
        if (name.endsWith(" ") || name.endsWith(".")) return false;
        for (int i = 0; i < name.length(); i++) {
            char c = name.charAt(i);
            if (c < 0x20 || c == 0x7F || Character.isISOControl(c)
                    || c == '/' || c == '\\' || c == ':' || c == '<' || c == '>'
                    || c == '"' || c == '|' || c == '?' || c == '*') {
                return false;
            }
        }
        String stem = name;
        int dot = stem.indexOf('.');
        if (dot >= 0) stem = stem.substring(0, dot);
        int end = stem.length();
        while (end > 0 && stem.charAt(end - 1) == ' ') end--;
        stem = asciiUpperCase(stem, end);
        if (stem.equals("CON") || stem.equals("PRN") || stem.equals("AUX") || stem.equals("NUL")
                || stem.equals("CONIN$") || stem.equals("CONOUT$") || stem.equals("CLOCK$")) {
            return false;
        }
        if ((stem.startsWith("COM") || stem.startsWith("LPT")) && stem.length() == 4) {
            char suffix = stem.charAt(3);
            if ((suffix >= '0' && suffix <= '9')
                    || suffix == '\u00B9' || suffix == '\u00B2' || suffix == '\u00B3') {
                return false;
            }
        }
        return true;
    }

    private static String asciiUpperCase(@NonNull String value, int end) {
        StringBuilder out = new StringBuilder(end);
        for (int i = 0; i < end; i++) {
            char c = value.charAt(i);
            if (c >= 'a' && c <= 'z') out.append((char) (c - ('a' - 'A')));
            else out.append(c);
        }
        return out.toString();
    }

    private static String msg(@NonNull Context context, @NonNull String key,
                              @NonNull String fallback) {
        try {
            int resId = context.getResources().getIdentifier(key, "string",
                    context.getPackageName());
            if (resId != 0) return context.getString(resId);
        } catch (RuntimeException ignored) {
        }
        return fallback;
    }

    private static String hex(byte[] bytes) {
        StringBuilder out = new StringBuilder(bytes.length * 2);
        for (byte value : bytes) {
            out.append(String.format(Locale.ROOT, "%02x", value & 0xFF));
        }
        return out.toString();
    }
}

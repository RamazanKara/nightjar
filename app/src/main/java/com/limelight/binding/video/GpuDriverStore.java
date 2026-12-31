package com.limelight.binding.video;

import android.annotation.SuppressLint;
import android.app.ActivityManager;
import android.app.ApplicationExitInfo;
import android.content.Context;
import android.content.SharedPreferences;
import android.os.Build;
import android.os.Process;

import com.limelight.utils.ImportedJson;

import org.json.JSONException;
import org.json.JSONObject;

import java.io.ByteArrayOutputStream;
import java.io.File;
import java.io.FileInputStream;
import java.io.FileOutputStream;
import java.io.IOException;
import java.io.InputStream;
import java.nio.charset.StandardCharsets;
import java.util.ArrayList;
import java.util.Arrays;
import java.util.Comparator;
import java.util.HashMap;
import java.util.HashSet;
import java.util.List;
import java.util.Map;
import java.util.Set;
import java.util.UUID;
import java.util.concurrent.atomic.AtomicInteger;
import java.util.zip.ZipEntry;
import java.util.zip.ZipInputStream;

/**
 * Manages imported Adreno/Mali Vulkan GPU driver packages, ELF/manifest validation, active
 * selection, and crash-fallback tracking.
 */
public final class GpuDriverStore {
    static final long MAX_ARCHIVE_BYTES = 128L * 1024 * 1024;
    static final long MAX_UNPACKED_BYTES = 256L * 1024 * 1024;
    private static final int MAX_FILES = 64;
    private static final int SIGTERM = 15;
    private static final int MAX_DRIVERS = 8;
    private static final String[] EMPTY_NAMES = new String[0];
    private static final Map<String, Integer> active = new HashMap<>();
    private static String cachedRootPath;
    private static long cachedRootMtime = Long.MIN_VALUE;
    private static String[] cachedDirNames;
    private static List<Driver> cachedDrivers;
    private static Map<String, Driver> cachedDriversById;
    static final AtomicInteger diskReadsForTest = new AtomicInteger();

    public static final class Driver {
        public final String id, name, vendor, description, libraryName;
        public final File directory;

        private Driver(File directory, JSONObject metadata) throws JSONException, IOException {
            this.directory = directory;
            id = directory.getName();
            if (integerField(metadata, "schemaVersion") != 1) throw new IOException("Unsupported driver package schema");
            int minApi = integerField(metadata, "minApi");
            if (minApi < 21 || minApi > Build.VERSION.SDK_INT) throw new IOException("Driver requires a different Android version");
            name = field(metadata, "name", 120);
            optionalField(metadata, "author", 120);
            optionalField(metadata, "packageVersion", 120);
            optionalField(metadata, "driverVersion", 120);
            vendor = field(metadata, "vendor", 120);
            validateVendor(vendor, PyroWaveDecoderRenderer.hasAdrenoGpu(), PyroWaveDecoderRenderer.hasMaliGpu());
            libraryName = field(metadata, "libraryName", 128);
            if (!safeName(libraryName) || !libraryName.endsWith(".so")) throw new IOException("Invalid driver library name");
            description = metadata.optString("description", "");
            if (description.length() > 4096) throw new IOException("Driver description is too long");
        }
    }

    private GpuDriverStore() { }

    static void validateVendor(String vendor, boolean hasAdreno, boolean hasMali) throws IOException {
        boolean mesa = vendor.equals("Mesa");
        boolean adrenoVendor = vendor.equals("Qualcomm");
        boolean maliVendor = vendor.equals("ARM") || vendor.equals("Arm")
                || vendor.equals("Mali") || vendor.equals("MediaTek") || vendor.equals("PanVK");
        if (!mesa && !adrenoVendor && !maliVendor) {
            throw new IOException("Driver is not for Adreno or Mali");
        }
        if (adrenoVendor && hasMali && !hasAdreno) {
            throw new IOException("Driver is for Adreno, not Mali");
        }
        if (maliVendor && hasAdreno && !hasMali) {
            throw new IOException("Driver is for Mali, not Adreno");
        }
    }

    public static boolean isSupported() {
        return Build.VERSION.SDK_INT >= Build.VERSION_CODES.Q && Process.is64Bit() &&
                Build.SUPPORTED_ABIS.length != 0 && "arm64-v8a".equals(Build.SUPPORTED_ABIS[0]) &&
                (PyroWaveDecoderRenderer.hasAdrenoGpu() || PyroWaveDecoderRenderer.hasMaliGpu());
    }

    private static SharedPreferences preferences(Context context) {
        return context.getSharedPreferences("gpu-drivers", Context.MODE_PRIVATE);
    }

    private static File root(Context context) {
        return new File(context.getNoBackupFilesDir(), "gpu-drivers");
    }

    private static String field(JSONObject metadata, String key, int limit) throws JSONException, IOException {
        Object value = metadata.get(key);
        if (!(value instanceof String) || ((String) value).trim().isEmpty() || ((String) value).length() > limit) {
            throw new IOException("Invalid driver metadata: " + key);
        }
        return (String) value;
    }

    private static String optionalField(JSONObject metadata, String key, int limit) throws IOException {
        Object value = metadata.opt(key);
        if (value == null || value == JSONObject.NULL) {
            return "";
        }
        if (!(value instanceof String) || ((String) value).length() > limit) {
            throw new IOException("Invalid driver metadata: " + key);
        }
        return (String) value;
    }

    private static boolean safeName(String name) {
        return name.matches("[A-Za-z0-9][A-Za-z0-9._@+-]{0,127}") && !name.contains("..");
    }

    /** The parts of a ZIP entry name, or null for an absolute, traversing or backslashed path. */
    private static String[] entrySegments(String name) {
        if (name == null || name.isEmpty() || name.startsWith("/") || name.contains("\\") || name.contains(":")) {
            return null;
        }
        String[] segments = name.split("/", -1);
        for (String segment : segments) {
            if (segment.isEmpty() || segment.equals(".") || segment.equals("..")) return null;
        }
        return segments;
    }

    private static int integerField(JSONObject metadata, String key) throws JSONException, IOException {
        Object value = metadata.get(key);
        if (!(value instanceof Number) || ((Number) value).doubleValue() != ((Number) value).intValue()) {
            throw new IOException("Invalid driver metadata: " + key);
        }
        return ((Number) value).intValue();
    }

    private static Driver read(File directory) throws IOException {
        diskReadsForTest.incrementAndGet();
        File metadata = new File(directory, "meta.json");
        if (metadata.length() > 16384) throw new IOException("Driver metadata is too large");
        try (InputStream input = new FileInputStream(metadata)) {
            ByteArrayOutputStream bytes = new ByteArrayOutputStream();
            byte[] buffer = new byte[4096];
            int size;
            while ((size = input.read(buffer)) != -1) {
                if (bytes.size() + size > 16384) throw new IOException("Driver metadata is too large");
                bytes.write(buffer, 0, size);
            }
            Driver driver = new Driver(directory, ImportedJson.object(bytes.toString(StandardCharsets.UTF_8.name())));
            validateElf(new File(directory, driver.libraryName));
            return driver;
        } catch (JSONException e) {
            throw new IOException("Invalid driver metadata", e);
        }
    }

    static void validateElf(File library) throws IOException {
        byte[] header = new byte[64];
        try (InputStream input = new FileInputStream(library)) {
            int offset = 0;
            while (offset < header.length) {
                int size = input.read(header, offset, header.length - offset);
                if (size < 0) throw new IOException("Driver library is truncated");
                offset += size;
            }
        }
        if (header[0] != 0x7f || header[1] != 'E' || header[2] != 'L' || header[3] != 'F' ||
                header[4] != 2 || header[5] != 1 || header[6] != 1 ||
                header[16] != 3 || header[17] != 0 || (header[18] & 0xff) != 183 || header[19] != 0) {
            throw new IOException("Driver libraries must be arm64 Android ELF shared libraries");
        }
    }

    private static synchronized void invalidateCache() {
        cachedRootPath = null;
        cachedRootMtime = Long.MIN_VALUE;
        cachedDirNames = null;
        cachedDrivers = null;
        cachedDriversById = null;
    }

    private static boolean isUuidDirName(String name) {
        if (name == null || name.length() != 36) return false;
        for (int i = 0; i < 36; i++) {
            char c = name.charAt(i);
            if (!((c >= '0' && c <= '9') || (c >= 'a' && c <= 'f') || c == '-')) {
                return false;
            }
        }
        return true;
    }

    private static String[] driverDirNames(File base) {
        String[] names = base.list();
        if (names == null || names.length == 0) {
            return EMPTY_NAMES;
        }
        int count = 0;
        for (String name : names) {
            if (isUuidDirName(name)) {
                count++;
            }
        }
        if (count == 0) {
            return EMPTY_NAMES;
        }
        String[] result = new String[count];
        int index = 0;
        for (String name : names) {
            if (isUuidDirName(name)) {
                result[index++] = name;
            }
        }
        Arrays.sort(result);
        return result;
    }

    private static synchronized void ensureCache(Context context) {
        File base = root(context);
        String rootPath = base.getAbsolutePath();
        long mtime = base.isDirectory() ? base.lastModified() : -1L;
        String[] dirNames = mtime >= 0 ? driverDirNames(base) : EMPTY_NAMES;
        if (cachedDrivers != null
                && rootPath.equals(cachedRootPath)
                && mtime == cachedRootMtime
                && Arrays.equals(dirNames, cachedDirNames)) {
            return;
        }
        List<Driver> drivers = new ArrayList<>();
        Map<String, Driver> byId = new HashMap<>();
        File[] directories = base.listFiles();
        if (directories != null) {
            for (File directory : directories) {
                if (!directory.isDirectory() || !isUuidDirName(directory.getName())) continue;
                try {
                    Driver driver = read(directory);
                    drivers.add(driver);
                    byId.put(driver.id, driver);
                } catch (IOException ignored) {
                    // Incomplete imports are never offered to the loader.
                }
            }
        }
        drivers.sort(Comparator.comparing(driver -> driver.name));
        cachedRootPath = rootPath;
        cachedRootMtime = mtime;
        cachedDirNames = dirNames;
        cachedDrivers = drivers;
        cachedDriversById = byId;
    }

    public static synchronized List<Driver> list(Context context) {
        ensureCache(context);
        return new ArrayList<>(cachedDrivers);
    }

    @SuppressLint("ApplySharedPref")
    public static Driver selected(Context context) {
        VulkanRendererBridge.setAppContext(context);
        synchronized (GpuDriverStore.class) {
            SharedPreferences prefs = preferences(context);
            String selected = prefs.getString("selected", "");
            String interrupted = prefs.getString("active", "");
            if (!interrupted.isEmpty() && !active.containsKey(interrupted)) {
                if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.R && !wasCrashExit(context)) {
                    prefs.edit().remove("active").commit();
                } else {
                    // A crash names no reason: the notice says only that the custom driver failed.
                    SharedPreferences.Editor edit = prefs.edit().remove("active").putBoolean("fallback", true)
                            .remove("fallbackReason");
                    if (selected.equals(interrupted)) {
                        edit.remove("selected");
                        selected = "";
                    }
                    edit.commit();
                }
            }
            if (selected.isEmpty()) return null;
            ensureCache(context);
            Driver driver = cachedDriversById.get(selected);
            if (driver != null) return driver;
            prefs.edit().remove("selected").apply();
            return null;
        }
    }

    @SuppressLint("ApplySharedPref")
    public static void select(Context context, Driver driver) {
        VulkanRendererBridge.setAppContext(context);
        synchronized (GpuDriverStore.class) {
            SharedPreferences.Editor edit = preferences(context).edit()
                    .putString("selected", driver == null ? "" : driver.id)
                    .putBoolean("fallback", false)
                    .remove("fallbackReason");
            if (driver != null) {
                edit.remove(videoImportFailedKey(driver.id));
            }
            edit.commit();
            invalidateCache();
            PyroWaveDecoderRenderer.clearCustomDriverReadinessCache();
            VulkanRendererBridge.onCustomDriverChanged();
        }
    }

    private static String videoImportFailedKey(String driverId) {
        return "videoImportFailed:" + driverId;
    }

    /** Whether {@code driver} previously failed to import MediaCodec AHardwareBuffers (#234). */
    public static synchronized boolean videoImportFailed(Context context, Driver driver) {
        return driver != null && preferences(context).getBoolean(videoImportFailedKey(driver.id), false);
    }

    /**
     * Remembers that {@code driver} could not import decoded MediaCodec frames so future
     * MediaCodec streams use the system Vulkan driver while PyroWave keeps using {@code driver}.
     */
    @SuppressLint("ApplySharedPref")
    public static synchronized void markVideoImportFailed(Context context, Driver driver) {
        if (context == null || driver == null) return;
        preferences(context).edit().putBoolean(videoImportFailedKey(driver.id), true).commit();
    }

    public static boolean usedFallback(Context context) {
        return preferences(context).getBoolean("fallback", false);
    }

    private static boolean wasCrashExit(Context context) {
        if (Build.VERSION.SDK_INT < Build.VERSION_CODES.R) {
            return true;
        }
        try {
            ActivityManager am = context.getSystemService(ActivityManager.class);
            if (am == null) {
                return true;
            }
            List<ApplicationExitInfo> reasons = am.getHistoricalProcessExitReasons(context.getPackageName(), 0, 1);
            if (reasons == null || reasons.isEmpty()) {
                return true;
            }
            int reason = reasons.get(0).getReason();
            if (reason == ApplicationExitInfo.REASON_SIGNALED) {
                // Android and task managers end an app with these two; a driver dies of another signal.
                int signal = reasons.get(0).getStatus();
                return signal != Process.SIGNAL_KILL && signal != SIGTERM;
            }
            return reason == ApplicationExitInfo.REASON_CRASH
                    || reason == ApplicationExitInfo.REASON_CRASH_NATIVE
                    || reason == ApplicationExitInfo.REASON_ANR
                    || reason == ApplicationExitInfo.REASON_INITIALIZATION_FAILURE
                    || reason == ApplicationExitInfo.REASON_UNKNOWN;
        } catch (RuntimeException ignored) {
            return true;
        }
    }

    /** The notice for the last custom-driver failure, which names its reason when one is known. */
    public static int fallbackSummary(Context context) {
        return PyroWaveDecoderRenderer.customDriverFailureSummary(preferences(context).getInt("fallbackReason", 0));
    }

    static synchronized boolean beginUse(Context context, Driver driver) {
        return beginUse(context, driver, true);
    }

    @SuppressLint("ApplySharedPref")
    static synchronized boolean beginUse(Context context, Driver driver, boolean clearFallback) {
        SharedPreferences.Editor edit = preferences(context).edit().putString("active", driver.id);
        if (clearFallback) {
            edit.putBoolean("fallback", false).remove("fallbackReason");
        }
        if (!edit.commit()) {
            return false;
        }
        active.put(driver.id, active.getOrDefault(driver.id, 0) + 1);
        return true;
    }

    @SuppressLint("ApplySharedPref")
    /** failure is 0 when the driver worked, else why it failed (PyroWaveDecoderRenderer.customDriverFailureSummary). */
    static synchronized void endUse(Context context, Driver driver, int failure) {
        int remaining = active.getOrDefault(driver.id, 1) - 1;
        SharedPreferences.Editor edit = preferences(context).edit();
        if (remaining == 0) {
            active.remove(driver.id);
            if (driver.id.equals(preferences(context).getString("active", ""))) edit.remove("active");
        } else {
            active.put(driver.id, remaining);
        }
        if (failure != 0) edit.putBoolean("fallback", true).putInt("fallbackReason", failure);
        edit.commit();
    }

    /**
     * Synchronizes cached readiness fallback flags asynchronously when the native probe already ran
     * earlier in this process and cannot crash on re-query (avoids blocking UI-thread commit fsyncs).
     */
    static synchronized void syncCachedProbeFallback(Context context, int failure) {
        SharedPreferences.Editor edit = preferences(context).edit();
        if (failure == 0) {
            edit.putBoolean("fallback", false).remove("fallbackReason");
        } else {
            edit.putBoolean("fallback", true).putInt("fallbackReason", failure);
        }
        edit.apply();
    }

    public static Driver importDriver(Context context, InputStream source) throws IOException {
        if (list(context).size() >= MAX_DRIVERS) throw new IOException("Remove an unused driver before importing another");
        File base = root(context);
        if (!base.isDirectory() && !base.mkdirs()) throw new IOException("Cannot create driver storage");
        File archive = File.createTempFile("import-", ".zip", base);
        File staging = new File(base, "import-" + UUID.randomUUID());
        try {
            if (!staging.mkdir()) throw new IOException("Cannot create driver import directory");
            try (FileOutputStream output = new FileOutputStream(archive)) {
                copy(source, output, MAX_ARCHIVE_BYTES);
            }
            Set<String> names = new HashSet<>();
            long unpacked = 0;
            // A ZIP may keep its files in one top folder (a GitHub release unpacked into a folder, say): that
            // folder is stripped, while paths, traversal and a second nesting level are still refused.
            String rootFolder = null;
            boolean layoutChosen = false;
            try (ZipInputStream zip = new ZipInputStream(new FileInputStream(archive))) {
                ZipEntry entry;
                while ((entry = zip.getNextEntry()) != null) {
                    boolean directory = entry.isDirectory();
                    String path = directory ? entry.getName().substring(0, entry.getName().length() - 1) : entry.getName();
                    String[] segments = entrySegments(path);
                    if (segments == null) {
                        throw new IOException("Driver ZIP must contain unique files without paths");
                    }
                    if (directory) continue;
                    if (!layoutChosen) {
                        layoutChosen = true;
                        if (segments.length == 2) rootFolder = segments[0];
                        else if (segments.length != 1) {
                            throw new IOException("Driver ZIP must contain one folder of files, not nested folders");
                        }
                    }
                    String name;
                    if (rootFolder == null) {
                        if (segments.length != 1) {
                            throw new IOException("Driver ZIP must contain unique files without folders or paths");
                        }
                        name = segments[0];
                    } else {
                        if (segments.length != 2 || !rootFolder.equals(segments[0])) {
                            throw new IOException("Driver ZIP must contain one folder of files, not nested folders");
                        }
                        name = segments[1];
                    }
                    if (!safeName(name) || !names.add(name) || names.size() > MAX_FILES) {
                        throw new IOException("Driver ZIP must contain unique files without folders or paths");
                    }
                    File file = new File(staging, name);
                    try (FileOutputStream output = new FileOutputStream(file)) {
                        long limit = name.equals("meta.json") ? Math.min(16384, MAX_UNPACKED_BYTES - unpacked) : MAX_UNPACKED_BYTES - unpacked;
                        unpacked += copy(zip, output, limit);
                    }
                    if (name.endsWith(".so")) validateElf(file);
                }
            }
            read(staging);
            File[] files = staging.listFiles();
            if (files != null) {
                for (File file : files) {
                    if (!file.setWritable(false, false)) throw new IOException("Cannot protect the imported driver files");
                }
            }
            File installed = new File(base, UUID.randomUUID().toString());
            if (!staging.renameTo(installed)) throw new IOException("Cannot install the driver package");
            return read(installed);
        } finally {
            deleteInside(base, staging);
            if (!archive.delete() && archive.exists()) archive.deleteOnExit();
            invalidateCache();
        }
    }

    private static long copy(InputStream source, FileOutputStream output, long limit) throws IOException {
        byte[] buffer = new byte[32768];
        long total = 0;
        int size;
        while ((size = source.read(buffer)) != -1) {
            total += size;
            if (total > limit) throw new IOException("Driver package exceeds the size limit");
            output.write(buffer, 0, size);
        }
        return total;
    }

    public static synchronized void remove(Context context, Driver driver) throws IOException {
        if (active.containsKey(driver.id)) throw new IOException("Stop the stream before removing its driver");
        if (driver.id.equals(preferences(context).getString("selected", ""))) select(context, null);
        PyroWaveDecoderRenderer.clearCustomDriverReadinessCache();
        try {
            deleteInside(root(context), driver.directory);
        } finally {
            invalidateCache();
        }
    }

    private static void deleteInside(File base, File file) throws IOException {
        if (!file.exists()) return;
        if (!file.getCanonicalPath().startsWith(base.getCanonicalPath() + File.separator)) {
            throw new IOException("Invalid driver storage path");
        }
        File[] children = file.listFiles();
        if (children != null) for (File child : children) deleteInside(base, child);
        if (!file.delete()) throw new IOException("Cannot remove driver files");
    }
}

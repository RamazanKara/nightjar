package com.limelight.binding.video;

import android.app.Application;
import android.content.Context;
import android.content.ContextWrapper;

import com.limelight.R;

import org.junit.Before;
import org.junit.Rule;
import org.junit.Test;
import org.junit.runner.RunWith;
import org.junit.rules.TemporaryFolder;
import org.robolectric.RobolectricTestRunner;
import org.robolectric.RuntimeEnvironment;
import org.robolectric.annotation.Config;
import org.robolectric.annotation.Implementation;
import org.robolectric.annotation.Implements;
import org.robolectric.shadows.ShadowBuild;

import java.io.ByteArrayInputStream;
import java.io.ByteArrayOutputStream;
import java.io.File;
import java.io.IOException;
import java.nio.charset.StandardCharsets;
import java.util.LinkedHashMap;
import java.util.Map;
import java.util.zip.ZipEntry;
import java.util.zip.ZipOutputStream;

import static org.junit.Assert.*;

@RunWith(RobolectricTestRunner.class)
@Config(sdk = 29, application = Application.class)
public class GpuDriverStoreTest {
    @Rule public TemporaryFolder storage = new TemporaryFolder();
    private Context context;
    private static final String METADATA = "{\"schemaVersion\":1,\"name\":\"Turnip test\",\"author\":\"Mesa\","
            + "\"packageVersion\":\"1\",\"vendor\":\"Mesa\",\"driverVersion\":\"25.0.0\",\"minApi\":29,"
            + "\"libraryName\":\"libvulkan_freedreno.so\"}";

    @Before
    public void setup() {
        context = new ContextWrapper(RuntimeEnvironment.getApplication()) {
            @Override public File getNoBackupFilesDir() { return storage.getRoot(); }
        };
        context.getSharedPreferences("gpu-drivers", Context.MODE_PRIVATE).edit().clear().commit();
    }

    @Test
    public void importSelectSystemAndRemoveKeepFilesAppPrivate() throws Exception {
        GpuDriverStore.Driver first = install(packageFiles());
        assertEquals("Turnip test", first.name);
        assertTrue(first.directory.getCanonicalPath().startsWith(storage.getRoot().getCanonicalPath() + File.separator));
        assertEquals(1, GpuDriverStore.list(context).size());
        assertNull(GpuDriverStore.selected(context));
        GpuDriverStore.select(context, first);
        assertEquals(first.id, GpuDriverStore.selected(context).id);
        GpuDriverStore.select(context, null);
        assertNull(GpuDriverStore.selected(context));
        assertTrue(new File(first.directory, first.libraryName).isFile());
        GpuDriverStore.select(context, first);
        GpuDriverStore.remove(context, first);
        assertNull(GpuDriverStore.selected(context));
        assertTrue(GpuDriverStore.list(context).isEmpty());
        assertFalse(first.directory.exists());
    }

    @Test
    public void acceptsEmptyDriverVersionInQualcommMetadata() throws Exception {
        String qualcommMeta = "{\"schemaVersion\":1,\"name\":\"886.6\",\"description\":\"\",\"author\":\"Qualcomm\","
                + "\"packageVersion\":\"1\",\"vendor\":\"Qualcomm\",\"driverVersion\":\"\",\"minApi\":29,"
                + "\"libraryName\":\"vulkan.adr886.so\"}";
        Map<String, byte[]> files = new LinkedHashMap<>();
        files.put("meta.json", qualcommMeta.getBytes(StandardCharsets.UTF_8));
        files.put("vulkan.adr886.so", elf());
        GpuDriverStore.Driver driver = install(files);
        assertEquals("886.6", driver.name);
        assertEquals("Qualcomm", driver.vendor);
        assertEquals("vulkan.adr886.so", driver.libraryName);
    }

    @Test
    public void rejectsTraversalAbsoluteAndNestedPathsAndLeavesExistingSelection() throws Exception {
        GpuDriverStore.Driver existing = install(packageFiles());
        GpuDriverStore.select(context, existing);
        for (String unsafe : new String[] {"../outside.so", "/outside.so", "folder/driver.so", "folder\\driver.so", "C:driver.so"}) {
            Map<String, byte[]> files = packageFiles();
            files.put(unsafe, elf());
            assertThrows(unsafe, IOException.class, () -> install(files));
        }
        assertEquals(existing.id, GpuDriverStore.selected(context).id);
        assertEquals(1, new File(storage.getRoot(), "gpu-drivers").list().length);
        assertFalse(new File(storage.getRoot(), "outside.so").exists());
    }

    @Test
    public void acceptsASingleRootFolderAndStillRejectsDeeperOrMixedFolders() throws Exception {
        Map<String, byte[]> folder = new LinkedHashMap<>();
        folder.put("turnip-25/", new byte[0]);
        folder.put("turnip-25/meta.json", METADATA.getBytes(StandardCharsets.UTF_8));
        folder.put("turnip-25/libvulkan_freedreno.so", elf());
        GpuDriverStore.Driver driver = install(folder);
        assertEquals("Turnip test", driver.name);
        assertEquals(1, GpuDriverStore.list(context).size());
        assertTrue(new File(driver.directory, driver.libraryName).isFile());
        GpuDriverStore.remove(context, driver);

        Map<String, byte[]> deeper = new LinkedHashMap<>();
        deeper.put("turnip-25/meta.json", METADATA.getBytes(StandardCharsets.UTF_8));
        deeper.put("turnip-25/lib/driver.so", elf());
        assertThrows(IOException.class, () -> install(deeper));

        Map<String, byte[]> twoFolders = new LinkedHashMap<>();
        twoFolders.put("a/meta.json", METADATA.getBytes(StandardCharsets.UTF_8));
        twoFolders.put("b/libvulkan_freedreno.so", elf());
        assertThrows(IOException.class, () -> install(twoFolders));

        Map<String, byte[]> mixed = new LinkedHashMap<>();
        mixed.put("turnip-25/meta.json", METADATA.getBytes(StandardCharsets.UTF_8));
        mixed.put("libvulkan_freedreno.so", elf());
        assertThrows(IOException.class, () -> install(mixed));

        Map<String, byte[]> traversing = new LinkedHashMap<>();
        traversing.put("../meta.json", METADATA.getBytes(StandardCharsets.UTF_8));
        traversing.put("../libvulkan_freedreno.so", elf());
        assertThrows(IOException.class, () -> install(traversing));

        Map<String, byte[]> traversalInsideTheFolder = new LinkedHashMap<>();
        traversalInsideTheFolder.put("turnip-25/meta.json", METADATA.getBytes(StandardCharsets.UTF_8));
        traversalInsideTheFolder.put("turnip-25/../outside.so", elf());
        assertThrows(IOException.class, () -> install(traversalInsideTheFolder));

        assertEquals(0, new File(storage.getRoot(), "gpu-drivers").list().length);
        assertFalse(new File(storage.getRoot(), "outside.so").exists());
    }

    @Test
    public void validatesMetadataAndEverySharedLibraryAbi() throws Exception {
        for (String metadata : new String[] {METADATA.replace("\"schemaVersion\":1", "\"schemaVersion\":2"),
                METADATA.replace("\"schemaVersion\":1", "\"schemaVersion\":1.5"),
                METADATA.replace("\"minApi\":29", "\"minApi\":35"),
                METADATA.replace("libvulkan_freedreno.so", "../outside.so"),
                METADATA.replace("\"vendor\":\"Mesa\"", "\"vendor\":\"Other\""), "{}"}) {
            Map<String, byte[]> files = packageFiles();
            files.put("meta.json", metadata.getBytes(StandardCharsets.UTF_8));
            assertThrows(IOException.class, () -> install(files));
        }
        Map<String, byte[]> files = packageFiles();
        byte[] wrongAbi = elf();
        wrongAbi[18] = 62;
        files.put("dependency.so", wrongAbi);
        assertThrows(IOException.class, () -> install(files));
        files.remove("dependency.so");
        files.put("libvulkan_freedreno.so", new byte[8]);
        assertThrows(IOException.class, () -> install(files));
        assertTrue(GpuDriverStore.list(context).isEmpty());
        assertEquals(0, new File(storage.getRoot(), "gpu-drivers").list().length);
    }

    @Test
    public void boundsMetadataAndFileCount() throws Exception {
        Map<String, byte[]> oversizedMetadata = packageFiles();
        oversizedMetadata.put("meta.json", new byte[16385]);
        assertThrows(IOException.class, () -> install(oversizedMetadata));
        Map<String, byte[]> deepMetadata = packageFiles();
        deepMetadata.put("meta.json", METADATA.replace("{", "{\"x\":" + "[".repeat(300) + "]".repeat(300) + ",")
                .getBytes(StandardCharsets.UTF_8));
        assertThrows(IOException.class, () -> install(deepMetadata));
        Map<String, byte[]> files = packageFiles();
        for (int i = 0; i < 64; i++) files.put("notice" + i + ".txt", new byte[0]);
        Map<String, byte[]> tooMany = files;
        assertThrows(IOException.class, () -> install(tooMany));
        assertEquals(0, new File(storage.getRoot(), "gpu-drivers").list().length);
    }

    @Test
    public void rejectsCompressedPackagesOverTheExpandedSizeLimit() throws Exception {
        ByteArrayOutputStream bytes = new ByteArrayOutputStream();
        try (ZipOutputStream zip = new ZipOutputStream(bytes)) {
            zip.putNextEntry(new ZipEntry("oversized.so"));
            zip.write(elf());
            byte[] block = new byte[65536];
            for (long size = 0; size < GpuDriverStore.MAX_UNPACKED_BYTES; size += block.length) zip.write(block);
        }
        assertTrue(bytes.size() < 1024 * 1024);
        assertThrows(IOException.class, () -> GpuDriverStore.importDriver(context, new ByteArrayInputStream(bytes.toByteArray())));
        assertEquals(0, new File(storage.getRoot(), "gpu-drivers").list().length);
    }

    @Test
    public void loaderFailurePreservesSelectionAndInterruptedProcessResetsToSystem() throws Exception {
        GpuDriverStore.Driver driver = install(packageFiles());
        GpuDriverStore.select(context, driver);
        assertTrue(GpuDriverStore.beginUse(context, driver));
        assertEquals(driver.id, GpuDriverStore.selected(context).id);
        assertThrows(IOException.class, () -> GpuDriverStore.remove(context, driver));
        GpuDriverStore.endUse(context, driver, PyroWaveDecoderRenderer.DRIVER_NOT_LOADED);
        assertTrue(GpuDriverStore.usedFallback(context));
        assertEquals(driver.id, GpuDriverStore.selected(context).id);
        assertTrue(GpuDriverStore.beginUse(context, driver));
        GpuDriverStore.endUse(context, driver, 0);
        assertFalse(GpuDriverStore.usedFallback(context));
        context.getSharedPreferences("gpu-drivers", Context.MODE_PRIVATE).edit().putString("active", driver.id).commit();
        assertNull(GpuDriverStore.selected(context));
        assertTrue(GpuDriverStore.usedFallback(context));
        assertEquals(1, GpuDriverStore.list(context).size());
        GpuDriverStore.select(context, driver);
        assertFalse(GpuDriverStore.usedFallback(context));
    }

    // nightjar#116: the fallback notice names why the custom driver failed, until the next use or choice.
    @Test
    public void fallbackNoticeNamesTheFailureUntilTheDriverIsUsedAgain() throws Exception {
        GpuDriverStore.Driver driver = install(packageFiles());
        GpuDriverStore.select(context, driver);
        assertTrue(GpuDriverStore.beginUse(context, driver));
        GpuDriverStore.endUse(context, driver, PyroWaveDecoderRenderer.DRIVER_NO_GPU);
        assertTrue(GpuDriverStore.usedFallback(context));
        assertEquals(R.string.gpu_driver_failed_no_gpu, GpuDriverStore.fallbackSummary(context));
        assertTrue(GpuDriverStore.beginUse(context, driver));
        GpuDriverStore.endUse(context, driver, PyroWaveDecoderRenderer.DRIVER_STREAM_FAILED);
        assertEquals(R.string.gpu_driver_failed_stream, GpuDriverStore.fallbackSummary(context));
        // A new use that works clears the notice, and a later crash names no reason.
        assertTrue(GpuDriverStore.beginUse(context, driver));
        assertFalse(GpuDriverStore.usedFallback(context));
        GpuDriverStore.endUse(context, driver, 0);
        assertFalse(GpuDriverStore.usedFallback(context));
        assertTrue(GpuDriverStore.beginUse(context, driver));
        GpuDriverStore.endUse(context, driver, PyroWaveDecoderRenderer.DRIVER_NOT_LOADED);
        context.getSharedPreferences("gpu-drivers", Context.MODE_PRIVATE).edit().putString("active", driver.id).commit();
        assertNull(GpuDriverStore.selected(context));
        assertEquals(R.string.gpu_driver_system_fallback, GpuDriverStore.fallbackSummary(context));
        GpuDriverStore.select(context, driver);
        assertFalse(GpuDriverStore.usedFallback(context));
        assertEquals(R.string.gpu_driver_system_fallback, GpuDriverStore.fallbackSummary(context));
    }

    @Test
    public void probeCompletionDoesNotClearAnActiveStreamsCrashMarker() throws Exception {
        GpuDriverStore.Driver driver = install(packageFiles());
        GpuDriverStore.select(context, driver);
        assertTrue(GpuDriverStore.beginUse(context, driver));
        assertTrue(GpuDriverStore.beginUse(context, driver));
        GpuDriverStore.endUse(context, driver, 0);
        assertEquals(driver.id, context.getSharedPreferences("gpu-drivers", Context.MODE_PRIVATE).getString("active", ""));
        assertThrows(IOException.class, () -> GpuDriverStore.remove(context, driver));
        GpuDriverStore.endUse(context, driver, 0);
        assertEquals("", context.getSharedPreferences("gpu-drivers", Context.MODE_PRIVATE).getString("active", ""));
        GpuDriverStore.remove(context, driver);
    }

    private GpuDriverStore.Driver install(Map<String, byte[]> files) throws IOException {
        ByteArrayOutputStream bytes = new ByteArrayOutputStream();
        try (ZipOutputStream zip = new ZipOutputStream(bytes)) {
            for (Map.Entry<String, byte[]> entry : files.entrySet()) {
                zip.putNextEntry(new ZipEntry(entry.getKey()));
                zip.write(entry.getValue());
                zip.closeEntry();
            }
        }
        return GpuDriverStore.importDriver(context, new ByteArrayInputStream(bytes.toByteArray()));
    }

    private static Map<String, byte[]> packageFiles() {
        Map<String, byte[]> files = new LinkedHashMap<>();
        files.put("meta.json", METADATA.getBytes(StandardCharsets.UTF_8));
        files.put("libvulkan_freedreno.so", elf());
        return files;
    }

    @Test
    @Config(sdk = 34)
    public void nonCrashProcessKillClearsActiveFlagWithoutDisablingSelectedDriver() throws Exception {
        GpuDriverStore.Driver driver = install(packageFiles());
        GpuDriverStore.select(context, driver);
        context.getSharedPreferences("gpu-drivers", Context.MODE_PRIVATE).edit()
                .putString("active", driver.id)
                .putBoolean("fallback", false)
                .commit();

        org.robolectric.shadows.ShadowActivityManager am = org.robolectric.Shadows.shadowOf(
                context.getSystemService(android.app.ActivityManager.class));
        am.addApplicationExitInfo(context.getPackageName(), 123,
                android.app.ApplicationExitInfo.REASON_LOW_MEMORY, 0);

        GpuDriverStore.Driver kept = GpuDriverStore.selected(context);
        assertNotNull("LMK kill must keep custom driver selected", kept);
        assertEquals(driver.id, kept.id);
        assertFalse(GpuDriverStore.usedFallback(context));
        assertEquals("", context.getSharedPreferences("gpu-drivers", Context.MODE_PRIVATE).getString("active", ""));
    }

    @Test
    @Config(sdk = 34)
    public void nativeCrashOnApi34TriggersFallbackAndDeselectsActiveDriver() throws Exception {
        GpuDriverStore.Driver driver = install(packageFiles());
        GpuDriverStore.select(context, driver);
        context.getSharedPreferences("gpu-drivers", Context.MODE_PRIVATE).edit()
                .putString("active", driver.id)
                .putBoolean("fallback", false)
                .commit();

        org.robolectric.shadows.ShadowActivityManager am = org.robolectric.Shadows.shadowOf(
                context.getSystemService(android.app.ActivityManager.class));
        am.addApplicationExitInfo(context.getPackageName(), 124,
                android.app.ApplicationExitInfo.REASON_CRASH_NATIVE, 11);

        assertNull("Native crash must deselect active driver", GpuDriverStore.selected(context));
        assertTrue(GpuDriverStore.usedFallback(context));
    }

    /** Android, or a task manager, ending the app is no crash of the driver; every other signal is one. */
    @Test
    @Config(sdk = 34)
    public void onlyTheSignalsThatEndAnAppKeepTheDriver() throws Exception {
        GpuDriverStore.Driver driver = install(packageFiles());
        int signaled = android.app.ApplicationExitInfo.REASON_SIGNALED;
        int[][] exits = {{signaled, 9, 1}, {signaled, 15, 1}, {signaled, 4, 0}, {signaled, 6, 0}, {signaled, 7, 0},
                {signaled, 11, 0}, {android.app.ApplicationExitInfo.REASON_CRASH, 0, 0},
                {android.app.ApplicationExitInfo.REASON_CRASH_NATIVE, 9, 0},
                {android.app.ApplicationExitInfo.REASON_ANR, 9, 0}, {android.app.ApplicationExitInfo.REASON_UNKNOWN, 9, 0},
                {android.app.ApplicationExitInfo.REASON_INITIALIZATION_FAILURE, 0, 0}};
        org.robolectric.shadows.ShadowActivityManager am = org.robolectric.Shadows.shadowOf(
                context.getSystemService(android.app.ActivityManager.class));
        for (int[] exit : exits) {
            GpuDriverStore.select(context, driver);
            context.getSharedPreferences("gpu-drivers", Context.MODE_PRIVATE).edit()
                    .putString("active", driver.id).putBoolean("fallback", false).commit();
            am.addApplicationExitInfo(context.getPackageName(), 123, exit[0], exit[1]);
            String name = "reason " + exit[0] + ", status " + exit[1];
            assertEquals(name, exit[2] == 1, GpuDriverStore.selected(context) != null);
            assertEquals(name, exit[2] == 0, GpuDriverStore.usedFallback(context));
        }
    }

    @Implements(value = PyroWaveDecoderRenderer.class, isInAndroidSdk = false)
    public static class MaliOnlyGpu {
        @Implementation protected static boolean hasAdrenoGpu() { return false; }
        @Implementation protected static boolean hasMaliGpu() { return true; }
    }

    @Implements(value = PyroWaveDecoderRenderer.class, isInAndroidSdk = false)
    public static class AdrenoOnlyGpu {
        @Implementation protected static boolean hasAdrenoGpu() { return true; }
        @Implementation protected static boolean hasMaliGpu() { return false; }
    }

    @Implements(value = PyroWaveDecoderRenderer.class, isInAndroidSdk = false)
    public static class NoSupportedGpu {
        @Implementation protected static boolean hasAdrenoGpu() { return false; }
        @Implementation protected static boolean hasMaliGpu() { return false; }
    }

    @Test
    @Config(sdk = 29, shadows = MaliOnlyGpu.class, instrumentedPackages = "com.limelight.binding.video")
    public void isSupportedAllowsArm64MaliDevicesAndAcceptsMaliVendorsWhileRejectingQualcomm() throws Exception {
        ShadowBuild.setSupportedAbis(new String[] {"arm64-v8a"});
        assertTrue("arm64 Android 10+ Mali device must be supported", GpuDriverStore.isSupported());

        for (String vendor : new String[] {"Mesa", "ARM", "Arm", "Mali", "MediaTek", "PanVK"}) {
            Map<String, byte[]> files = new LinkedHashMap<>();
            String meta = METADATA.replace("\"vendor\":\"Mesa\"", "\"vendor\":\"" + vendor + "\"")
                    .replace("libvulkan_freedreno.so", "libvulkan_panfrost.so");
            files.put("meta.json", meta.getBytes(StandardCharsets.UTF_8));
            files.put("libvulkan_panfrost.so", elf());
            GpuDriverStore.Driver installed = install(files);
            assertEquals(vendor, installed.vendor);
            GpuDriverStore.remove(context, installed);
        }

        Map<String, byte[]> qcomFiles = packageFiles();
        qcomFiles.put("meta.json", METADATA.replace("\"vendor\":\"Mesa\"", "\"vendor\":\"Qualcomm\"")
                .getBytes(StandardCharsets.UTF_8));
        assertThrows("Qualcomm driver must be rejected on Mali-only device", IOException.class,
                () -> install(qcomFiles));
    }

    @Test
    @Config(sdk = 29, shadows = AdrenoOnlyGpu.class, instrumentedPackages = "com.limelight.binding.video")
    public void isSupportedAllowsArm64AdrenoDevicesAndRejectsMaliOnlyVendors() throws Exception {
        ShadowBuild.setSupportedAbis(new String[] {"arm64-v8a"});
        assertTrue("arm64 Android 10+ Adreno device must be supported", GpuDriverStore.isSupported());

        for (String vendor : new String[] {"Mesa", "Qualcomm"}) {
            Map<String, byte[]> files = packageFiles();
            files.put("meta.json", METADATA.replace("\"vendor\":\"Mesa\"", "\"vendor\":\"" + vendor + "\"")
                    .getBytes(StandardCharsets.UTF_8));
            GpuDriverStore.Driver installed = install(files);
            assertEquals(vendor, installed.vendor);
            GpuDriverStore.remove(context, installed);
        }

        for (String vendor : new String[] {"ARM", "Arm", "Mali", "MediaTek", "PanVK"}) {
            Map<String, byte[]> files = packageFiles();
            files.put("meta.json", METADATA.replace("\"vendor\":\"Mesa\"", "\"vendor\":\"" + vendor + "\"")
                    .getBytes(StandardCharsets.UTF_8));
            assertThrows(vendor + " driver must be rejected on Adreno-only device", IOException.class,
                    () -> install(files));
        }
    }

    @Test
    @Config(sdk = 29, shadows = NoSupportedGpu.class, instrumentedPackages = "com.limelight.binding.video")
    public void isSupportedRejectsDevicesWithoutAdrenoOrMali() {
        ShadowBuild.setSupportedAbis(new String[] {"arm64-v8a"});
        assertFalse(GpuDriverStore.isSupported());
    }

    @Test
    @Config(sdk = 29, shadows = MaliOnlyGpu.class, instrumentedPackages = "com.limelight.binding.video")
    public void maliDeviceNeverAppliesAdrenoKgslMaxClocksAndClearsStaleMarker() {
        android.content.SharedPreferences defaults = android.preference.PreferenceManager.getDefaultSharedPreferences(context);
        defaults.edit().putBoolean("pyrowave_max_clocks_active", true).commit();
        PyroWaveDecoderRenderer renderer = new PyroWaveDecoderRenderer();
        renderer.setMaxClocks(context, true);
        assertFalse("Mali device must never activate Adreno KGSL max clocks", renderer.hasMaxClocks());
        assertFalse("Stale max-clocks marker must be cleared without opening KGSL",
                defaults.getBoolean("pyrowave_max_clocks_active", true));
    }

    @Test
    public void vendorValidationMatrixEnforcesGpuFamilyWhenDistinguishable() throws Exception {
        // Mesa is cross-family (Turnip on Adreno and PanVK on Mali).
        for (boolean adreno : new boolean[] {false, true}) {
            for (boolean mali : new boolean[] {false, true}) {
                GpuDriverStore.validateVendor("Mesa", adreno, mali);
                assertThrows(IOException.class, () -> GpuDriverStore.validateVendor("Other", adreno, mali));
                assertThrows(IOException.class, () -> GpuDriverStore.validateVendor("NVIDIA", adreno, mali));
            }
        }
        // Adreno-only rejects Mali-specific vendors.
        GpuDriverStore.validateVendor("Qualcomm", true, false);
        for (String maliVendor : new String[] {"ARM", "Arm", "Mali", "MediaTek", "PanVK"}) {
            assertThrows(maliVendor, IOException.class, () -> GpuDriverStore.validateVendor(maliVendor, true, false));
        }
        // Mali-only rejects Qualcomm.
        assertThrows(IOException.class, () -> GpuDriverStore.validateVendor("Qualcomm", false, true));
        for (String maliVendor : new String[] {"ARM", "Arm", "Mali", "MediaTek", "PanVK"}) {
            GpuDriverStore.validateVendor(maliVendor, false, true);
        }
        // When device GPU nodes are absent (host JVM tests), all known vendors pass.
        for (String valid : new String[] {"Mesa", "Qualcomm", "ARM", "Arm", "Mali", "MediaTek", "PanVK"}) {
            GpuDriverStore.validateVendor(valid, false, false);
        }
    }

    @Test
    public void beginUseWithoutClearingFallbackPreservesPyroWaveNoticeWhileGuardingCrash() throws Exception {
        GpuDriverStore.Driver driver = install(packageFiles());
        GpuDriverStore.select(context, driver);
        assertTrue(GpuDriverStore.beginUse(context, driver));
        GpuDriverStore.endUse(context, driver, PyroWaveDecoderRenderer.DRIVER_NO_GPU);
        assertTrue(GpuDriverStore.usedFallback(context));
        assertEquals(R.string.gpu_driver_failed_no_gpu, GpuDriverStore.fallbackSummary(context));

        assertTrue(GpuDriverStore.beginUse(context, driver, false));
        assertEquals(driver.id, context.getSharedPreferences("gpu-drivers", Context.MODE_PRIVATE).getString("active", ""));
        assertTrue(GpuDriverStore.usedFallback(context));
        assertEquals(R.string.gpu_driver_failed_no_gpu, GpuDriverStore.fallbackSummary(context));
        GpuDriverStore.endUse(context, driver, 0);
        assertEquals("", context.getSharedPreferences("gpu-drivers", Context.MODE_PRIVATE).getString("active", ""));
        assertEquals(driver.id, GpuDriverStore.selected(context).id);
        assertEquals(R.string.gpu_driver_failed_no_gpu, GpuDriverStore.fallbackSummary(context));
    }

    @Test
    public void importsDriverZipContainingHidlAtVersionedSharedLibraries() throws Exception {
        Map<String, byte[]> files = packageFiles();
        files.put("vk_dor.qti.hardware.display.mapper@2.0.so", elf());
        files.put("vk_roid.hardware.graphics.common@1.2.so", elf());
        files.put("libc++_shared.so", elf());
        GpuDriverStore.Driver driver = install(files);
        assertTrue(new File(driver.directory, "vk_dor.qti.hardware.display.mapper@2.0.so").isFile());
        assertTrue(new File(driver.directory, "vk_roid.hardware.graphics.common@1.2.so").isFile());
        assertTrue(new File(driver.directory, "libc++_shared.so").isFile());
    }

    @Test
    public void cachedCustomDriverReadinessSkipsBlockingCommitFsyncsAndClearsOnRemove() throws Exception {
        GpuDriverStore.Driver driver = install(packageFiles());
        GpuDriverStore.select(context, driver);
        java.util.concurrent.atomic.AtomicInteger commitCount = new java.util.concurrent.atomic.AtomicInteger();
        android.content.SharedPreferences rawPrefs = context.getSharedPreferences("gpu-drivers", Context.MODE_PRIVATE);
        android.content.SharedPreferences countingPrefs = (android.content.SharedPreferences) java.lang.reflect.Proxy.newProxyInstance(
                android.content.SharedPreferences.class.getClassLoader(),
                new Class<?>[] { android.content.SharedPreferences.class },
                (proxy, method, args) -> {
                    if ("edit".equals(method.getName())) {
                        android.content.SharedPreferences.Editor editor = rawPrefs.edit();
                        return java.lang.reflect.Proxy.newProxyInstance(
                                android.content.SharedPreferences.Editor.class.getClassLoader(),
                                new Class<?>[] { android.content.SharedPreferences.Editor.class },
                                (ep, em, ea) -> {
                                    if ("commit".equals(em.getName())) {
                                        commitCount.incrementAndGet();
                                    }
                                    Object res = em.invoke(editor, ea);
                                    return res == editor ? ep : res;
                                });
                    }
                    return method.invoke(rawPrefs, args);
                });
        Context countingContext = new ContextWrapper(context) {
            @Override public android.content.SharedPreferences getSharedPreferences(String name, int mode) {
                return "gpu-drivers".equals(name) ? countingPrefs : super.getSharedPreferences(name, mode);
            }
        };

        // Prime the process-wide readiness cache and confirm repeated calls skip beginUse/endUse commit() fsyncs.
        String cacheKey = driver.id + ":0";
        java.util.Map<String, Integer> cache = org.robolectric.util.ReflectionHelpers.getStaticField(
                PyroWaveDecoderRenderer.class, "CUSTOM_DRIVER_READINESS_CACHE");
        try {
            cache.put(cacheKey, 0);
            assertEquals(0,
                    (int) org.robolectric.util.ReflectionHelpers.callStaticMethod(
                            PyroWaveDecoderRenderer.class,
                            "customDriverReadiness",
                            org.robolectric.util.ReflectionHelpers.ClassParameter.from(Context.class, countingContext),
                            org.robolectric.util.ReflectionHelpers.ClassParameter.from(GpuDriverStore.Driver.class, driver),
                            org.robolectric.util.ReflectionHelpers.ClassParameter.from(boolean.class, false)));
            assertEquals(0,
                    (int) org.robolectric.util.ReflectionHelpers.callStaticMethod(
                            PyroWaveDecoderRenderer.class,
                            "customDriverReadiness",
                            org.robolectric.util.ReflectionHelpers.ClassParameter.from(Context.class, countingContext),
                            org.robolectric.util.ReflectionHelpers.ClassParameter.from(GpuDriverStore.Driver.class, driver),
                            org.robolectric.util.ReflectionHelpers.ClassParameter.from(boolean.class, false)));
            assertEquals("cached readiness must not call blocking SharedPreferences.Editor.commit()", 0, commitCount.get());

            // Removing the driver must evict its cached readiness entry.
            GpuDriverStore.remove(context, driver);
            assertFalse("removing driver clears readiness cache entry", cache.containsKey(cacheKey));
        } finally {
            cache.remove(cacheKey);
        }
    }

    @Test
    public void selectClearsCustomDriverReadinessCache() throws Exception {
        GpuDriverStore.Driver first = install(packageFiles());
        Map<String, byte[]> secondFiles = packageFiles();
        secondFiles.put("meta.json", METADATA.replace("\"Turnip test\"", "\"Turnip second\"")
                .getBytes(StandardCharsets.UTF_8));
        GpuDriverStore.Driver second = install(secondFiles);
        GpuDriverStore.select(context, first);

        String cacheKey = first.id + ":0";
        java.util.Map<String, Integer> cache = org.robolectric.util.ReflectionHelpers.getStaticField(
                PyroWaveDecoderRenderer.class, "CUSTOM_DRIVER_READINESS_CACHE");
        try {
            cache.put(cacheKey, PyroWaveDecoderRenderer.DRIVER_NOT_LOADED);
            org.robolectric.util.ReflectionHelpers.setStaticField(
                    PyroWaveDecoderRenderer.class, "loggedDriverFailure", "stale");

            GpuDriverStore.select(context, second);
            assertTrue("switching custom drivers must clear PyroWave readiness cache", cache.isEmpty());
            assertNull("switching custom drivers must clear loggedDriverFailure",
                    org.robolectric.util.ReflectionHelpers.getStaticField(
                            PyroWaveDecoderRenderer.class, "loggedDriverFailure"));

            cache.put(second.id + ":1", 0);
            GpuDriverStore.select(context, null);
            assertTrue("switching back to system driver must clear PyroWave readiness cache", cache.isEmpty());
        } finally {
            cache.clear();
            org.robolectric.util.ReflectionHelpers.setStaticField(
                    PyroWaveDecoderRenderer.class, "loggedDriverFailure", null);
        }
    }

    @Test
    public void selectedAndListCacheDriverMetadataAndInvalidateOnChanges() throws Exception {
        GpuDriverStore.Driver first = install(packageFiles());
        GpuDriverStore.select(context, first);

        GpuDriverStore.diskReadsForTest.set(0);
        assertEquals(first.id, GpuDriverStore.selected(context).id);
        assertEquals("first selected() populates cache with one disk read per driver",
                1, GpuDriverStore.diskReadsForTest.get());

        for (int i = 0; i < 10; i++) {
            assertEquals(first.id, GpuDriverStore.selected(context).id);
            assertEquals(1, GpuDriverStore.list(context).size());
        }
        assertEquals("repeated selected() and list() calls must hit in-memory metadata cache",
                1, GpuDriverStore.diskReadsForTest.get());

        // Installing another driver invalidates the cache so list() sees both.
        Map<String, byte[]> secondFiles = packageFiles();
        secondFiles.put("meta.json", METADATA.replace("\"Turnip test\"", "\"Turnip second\"")
                .getBytes(StandardCharsets.UTF_8));
        GpuDriverStore.Driver second = install(secondFiles);
        GpuDriverStore.diskReadsForTest.set(0);
        assertEquals(2, GpuDriverStore.list(context).size());
        assertEquals(2, GpuDriverStore.diskReadsForTest.get());
        assertEquals(first.id, GpuDriverStore.selected(context).id);
        assertEquals("selected() reuses list() cache without additional disk reads",
                2, GpuDriverStore.diskReadsForTest.get());

        // Selecting a different driver invalidates cache and picks up the new selection.
        GpuDriverStore.select(context, second);
        GpuDriverStore.diskReadsForTest.set(0);
        assertEquals(second.id, GpuDriverStore.selected(context).id);
        assertEquals(2, GpuDriverStore.diskReadsForTest.get());
        assertEquals(second.id, GpuDriverStore.selected(context).id);
        assertEquals(2, GpuDriverStore.diskReadsForTest.get());

        // Removing a driver invalidates cache.
        GpuDriverStore.remove(context, second);
        assertNull(GpuDriverStore.selected(context));
        assertEquals(1, GpuDriverStore.list(context).size());

        // External directory deletion invalidates cache even within the same mtime tick.
        GpuDriverStore.select(context, first);
        assertEquals(first.id, GpuDriverStore.selected(context).id);
        deleteRecursively(first.directory);
        assertNull("external directory removal must invalidate cached selected driver",
                GpuDriverStore.selected(context));
        assertTrue(GpuDriverStore.list(context).isEmpty());
    }

    private static void deleteRecursively(File file) {
        File[] children = file.listFiles();
        if (children != null) {
            for (File child : children) {
                deleteRecursively(child);
            }
        }
        assertTrue("failed to delete " + file, file.delete());
    }

    private static byte[] elf() {
        byte[] bytes = new byte[64];
        bytes[0] = 0x7f;
        bytes[1] = 'E'; bytes[2] = 'L'; bytes[3] = 'F';
        bytes[4] = 2; bytes[5] = 1; bytes[6] = 1;
        bytes[16] = 3; bytes[18] = (byte) 183;
        return bytes;
    }
}

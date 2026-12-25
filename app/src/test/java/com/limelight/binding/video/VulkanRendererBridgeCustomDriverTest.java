package com.limelight.binding.video;

import android.app.ActivityManager;
import android.app.Application;
import android.app.ApplicationExitInfo;
import android.content.Context;
import android.content.ContextWrapper;
import android.graphics.SurfaceTexture;
import android.view.Surface;

import com.limelight.R;

import org.junit.After;
import org.junit.Before;
import org.junit.Rule;
import org.junit.Test;
import org.junit.rules.TemporaryFolder;
import org.junit.runner.RunWith;
import org.robolectric.RobolectricTestRunner;
import org.robolectric.RuntimeEnvironment;
import org.robolectric.Shadows;
import org.robolectric.annotation.Config;
import org.robolectric.annotation.Implementation;
import org.robolectric.annotation.Implements;
import org.robolectric.shadows.ShadowActivityManager;
import org.robolectric.shadows.ShadowBuild;

import java.io.ByteArrayInputStream;
import java.io.ByteArrayOutputStream;
import java.io.File;
import java.io.IOException;
import java.nio.charset.StandardCharsets;
import java.util.ArrayList;
import java.util.Collections;
import java.util.LinkedHashMap;
import java.util.List;
import java.util.Map;
import java.util.concurrent.CountDownLatch;
import java.util.concurrent.TimeUnit;
import java.util.concurrent.atomic.AtomicReference;
import java.util.zip.ZipEntry;
import java.util.zip.ZipOutputStream;

import static org.junit.Assert.*;

/**
 * Unit tests for custom Adreno/Mali Vulkan driver loading, crash guarding, and clean fallback to
 * the system Vulkan driver in {@link VulkanRendererBridge}.
 */
@RunWith(RobolectricTestRunner.class)
@Config(sdk = 34, application = Application.class,
        shadows = {GpuDriverStoreTest.MaliOnlyGpu.class},
        instrumentedPackages = {"com.limelight.binding.video"})
public class VulkanRendererBridgeCustomDriverTest {
    @Rule public TemporaryFolder storage = new TemporaryFolder();

    private Context context;
    private SurfaceTexture outputTexture;
    private Surface outputSurface;
    private SurfaceTexture decoderTexture;
    private Surface decoderSurface;
    private FakeNativeOps fake;

    private static final class FakeNativeOps implements VulkanRendererBridge.NativeOps {
        final List<String> probeDriverNames = new ArrayList<>();
        final List<String> createDriverNames = new ArrayList<>();
        final List<Long> destroyedHandles = new ArrayList<>();
        boolean customProbeResult = true;
        boolean systemProbeResult = true;
        boolean hdrColorSpaces = true;
        long customCreateHandle = 101L;
        long systemCreateHandle = 202L;
        boolean customReturnsNullSurface = false;
        String customError = "PanVK lacks VK_ANDROID_external_memory_android_hardware_buffer";
        String systemError = "";
        String lastError = "";
        Surface surfaceToReturn;
        Runnable onCustomCreate;
        Runnable onLoadLibrary;
        Runnable onProbe;

        @Override public void loadLibrary() {
            if (onLoadLibrary != null) onLoadLibrary.run();
        }

        @Override
        public boolean probe(String customHooksDir, String customDriverDir, String customDriverName) {
            if (onProbe != null) onProbe.run();
            probeDriverNames.add(customDriverName);
            if (customDriverName != null) {
                lastError = customProbeResult ? "" : customError;
                return customProbeResult;
            }
            lastError = systemProbeResult ? "" : systemError;
            return systemProbeResult;
        }

        @Override public boolean probedHdrColorSpaces() { return hdrColorSpaces; }
        @Override public String lastError() { return lastError; }

        @Override
        public long create(Surface output, int streamWidth, int streamHeight, int streamFps,
                           int framePacing, int jitterBuffer, int ditherMode, int colorspace,
                           boolean fullRange, boolean tenBit, boolean hlg, float displayRefreshHz,
                           String codec, String decoderName, String traceDirectory,
                           boolean frontBuffer, long frameWarpApi, long frameGenApi,
                           String customHooksDir, String customDriverDir, String customDriverName) {
            createDriverNames.add(customDriverName);
            if (customDriverName != null) {
                if (onCustomCreate != null) onCustomCreate.run();
                lastError = customCreateHandle == 0 ? customError : "";
                return customCreateHandle;
            }
            lastError = systemCreateHandle == 0 ? systemError : "";
            return systemCreateHandle;
        }

        @Override
        public Surface getDecoderSurface(long handle) {
            if (handle == customCreateHandle && customReturnsNullSurface) {
                lastError = "AImageReader_getWindow failed";
                return null;
            }
            return surfaceToReturn;
        }

        @Override
        public void destroy(long handle) {
            destroyedHandles.add(handle);
        }
    }

    @Before
    public void setUp() {
        ShadowBuild.setSupportedAbis(new String[] {"arm64-v8a"});
        context = new ContextWrapper(RuntimeEnvironment.getApplication()) {
            @Override public File getNoBackupFilesDir() { return storage.getRoot(); }
            @Override public Context getApplicationContext() { return this; }
        };
        context.getSharedPreferences("gpu-drivers", Context.MODE_PRIVATE).edit().clear().commit();
        outputTexture = new SurfaceTexture(0);
        outputSurface = new Surface(outputTexture);
        decoderTexture = new SurfaceTexture(1);
        decoderSurface = new Surface(decoderTexture);
        fake = new FakeNativeOps();
        fake.surfaceToReturn = decoderSurface;
        VulkanRendererBridge.nativeOps = fake;
        VulkanRendererBridge.setAppContextForTest(context);
        VulkanRendererBridge.onCustomDriverChanged();
    }

    @After
    public void tearDown() {
        VulkanRendererBridge.nativeOps = VulkanRendererBridge.DEFAULT_NATIVE_OPS;
        VulkanRendererBridge.setAppContextForTest(null);
        VulkanRendererBridge.onCustomDriverChanged();
        if (decoderSurface != null) decoderSurface.release();
        if (decoderTexture != null) decoderTexture.release();
        if (outputSurface != null) outputSurface.release();
        if (outputTexture != null) outputTexture.release();
    }

    @Test
    public void systemDriverSelectionNeverRequestsCustomDriver() {
        VulkanRendererBridge bridge = createBridge();
        assertNotNull(bridge);
        assertNull(bridge.getCustomDriverName());
        assertEquals(Collections.singletonList((String) null), fake.probeDriverNames);
        assertEquals(Collections.singletonList((String) null), fake.createDriverNames);
        bridge.destroy();
        assertEquals(List.of(202L), fake.destroyedHandles);
    }

    @Test
    public void customMaliDriverStartsUnderCrashGuardAndReleasesOnDestroy() throws Exception {
        GpuDriverStore.Driver panvk = installPanvk();
        GpuDriverStore.select(context, panvk);
        VulkanRendererBridge.setAppContextForTest(context);

        final String[] activeDuringCreate = new String[1];
        fake.onCustomCreate = () -> activeDuringCreate[0] =
                context.getSharedPreferences("gpu-drivers", Context.MODE_PRIVATE).getString("active", "");

        VulkanRendererBridge bridge = createBridge();
        assertNotNull(bridge);
        assertEquals("PanVK Mali test", bridge.getCustomDriverName());
        assertEquals("active marker must be written before nativeCreate", panvk.id, activeDuringCreate[0]);
        assertEquals("active marker must stay set while renderer is running",
                panvk.id, context.getSharedPreferences("gpu-drivers", Context.MODE_PRIVATE).getString("active", ""));
        assertThrows("active custom driver cannot be removed mid-stream",
                IOException.class, () -> GpuDriverStore.remove(context, panvk));
        assertEquals(1, fake.createDriverNames.size());
        assertEquals("libvulkan_panfrost.so", fake.createDriverNames.get(0));

        bridge.destroy();
        assertEquals(List.of(101L), fake.destroyedHandles);
        assertEquals("active marker must clear after destroy",
                "", context.getSharedPreferences("gpu-drivers", Context.MODE_PRIVATE).getString("active", ""));
        assertEquals(panvk.id, GpuDriverStore.selected(context).id);
        GpuDriverStore.remove(context, panvk);
    }

    @Test
    public void customDriverMissingExtensionsFallsBackToSystemWithoutClearingSelection() throws Exception {
        GpuDriverStore.Driver panvk = installPanvk();
        GpuDriverStore.select(context, panvk);
        VulkanRendererBridge.setAppContextForTest(context);

        fake.customProbeResult = false;
        fake.customCreateHandle = 0L;
        fake.customError = "Mali-G715 lacks VK_ANDROID_external_memory_android_hardware_buffer";

        VulkanRendererBridge bridge = createBridge();
        assertNotNull("Must fall back cleanly to system Vulkan driver", bridge);
        assertNull("Fallback bridge must report system driver", bridge.getCustomDriverName());
        assertEquals(2, fake.probeDriverNames.size());
        assertEquals("libvulkan_panfrost.so", fake.probeDriverNames.get(0));
        assertNull(fake.probeDriverNames.get(1));
        assertEquals(2, fake.createDriverNames.size());
        assertEquals("libvulkan_panfrost.so", fake.createDriverNames.get(0));
        assertNull(fake.createDriverNames.get(1));
        assertEquals("active marker must be cleared after clean fallback",
                "", context.getSharedPreferences("gpu-drivers", Context.MODE_PRIVATE).getString("active", ""));
        assertFalse("Clean MediaCodec Vulkan fallback must not set PyroWave fallback notice",
                GpuDriverStore.usedFallback(context));
        assertNotNull("User selection for PyroWave must remain intact", GpuDriverStore.selected(context));
        assertEquals(panvk.id, GpuDriverStore.selected(context).id);

        bridge.destroy();
        assertEquals(List.of(202L), fake.destroyedHandles);
    }

    @Test
    public void customDriverNullDecoderSurfaceDestroysHandleAndFallsBackToSystem() throws Exception {
        GpuDriverStore.Driver panvk = installPanvk();
        GpuDriverStore.select(context, panvk);
        VulkanRendererBridge.setAppContextForTest(context);

        fake.customReturnsNullSurface = true;

        VulkanRendererBridge bridge = createBridge();
        assertNotNull(bridge);
        assertNull(bridge.getCustomDriverName());
        assertEquals("Failed custom handle must be destroyed before fallback",
                List.of(101L), fake.destroyedHandles);
        assertEquals("", context.getSharedPreferences("gpu-drivers", Context.MODE_PRIVATE).getString("active", ""));
        assertEquals(panvk.id, GpuDriverStore.selected(context).id);

        bridge.destroy();
        assertEquals(List.of(101L, 202L), fake.destroyedHandles);
    }

    @Test
    public void nativeCrashWhileActiveResetsSelectionOnNextLaunch() throws Exception {
        GpuDriverStore.Driver panvk = installPanvk();
        GpuDriverStore.select(context, panvk);
        VulkanRendererBridge.setAppContextForTest(context);

        // Simulate a process crash during native Vulkan init: active marker left on disk without in-memory count.
        context.getSharedPreferences("gpu-drivers", Context.MODE_PRIVATE).edit()
                .putString("active", panvk.id)
                .commit();
        ShadowActivityManager am = Shadows.shadowOf(context.getSystemService(ActivityManager.class));
        am.addApplicationExitInfo(context.getPackageName(), 4242, ApplicationExitInfo.REASON_CRASH_NATIVE, 11);

        assertNull("Native crash must reset selected driver to system", GpuDriverStore.selected(context));
        assertTrue(GpuDriverStore.usedFallback(context));
        assertEquals(R.string.gpu_driver_system_fallback, GpuDriverStore.fallbackSummary(context));
    }

    @Test
    public void coldProbeBeforeSetAppContextIsInvalidatedWhenAppContextArrives() throws Exception {
        GpuDriverStore.Driver panvk = installPanvk();
        GpuDriverStore.select(context, panvk);

        // Simulate cold stream launch before setAppContext() has been called:
        // system driver lacks Vulkan renderer support, while the selected custom driver supports it + HLG.
        VulkanRendererBridge.setAppContextForTest(null);
        VulkanRendererBridge.onCustomDriverChanged();
        fake.systemProbeResult = false;
        fake.customProbeResult = true;
        fake.hdrColorSpaces = true;

        assertFalse("Probe while appContext is null only sees system driver", VulkanRendererBridge.isSupported());
        assertFalse("HLG cache is false after system-only probe", VulkanRendererBridge.drawsHlg());
        assertEquals(Collections.singletonList((String) null), fake.probeDriverNames);

        // Supplying appContext must invalidate the appContext==null probe cache so custom driver is probed.
        VulkanRendererBridge.setAppContext(context);
        assertTrue("Re-probe after setAppContext must pick up selected custom driver",
                VulkanRendererBridge.isSupported());
        assertTrue("HLG support from custom driver must now be reported",
                VulkanRendererBridge.drawsHlg());
        assertEquals(2, fake.probeDriverNames.size());
        assertNull(fake.probeDriverNames.get(0));
        assertEquals("libvulkan_panfrost.so", fake.probeDriverNames.get(1));

        // Subsequent setAppContext calls after a context-aware probe must keep the cache warm.
        VulkanRendererBridge.setAppContext(context);
        assertTrue(VulkanRendererBridge.isSupported());
        assertEquals("Context-aware cache must not re-probe redundantly", 2, fake.probeDriverNames.size());
    }

    @Test
    public void customDriverMarkedVideoImportFailedUsesSystemDriverForMediaCodecWhileStayingSelected() throws Exception {
        GpuDriverStore.Driver driver = installPanvk();
        GpuDriverStore.select(context, driver);
        GpuDriverStore.markVideoImportFailed(context, driver);
        assertTrue(GpuDriverStore.videoImportFailed(context, driver));
        assertEquals("Driver stays selected for PyroWave", driver.id, GpuDriverStore.selected(context).id);

        VulkanRendererBridge bridge = createBridge();
        assertNotNull(bridge);
        assertEquals(Collections.singletonList((String) null), fake.createDriverNames);
        bridge.destroy();

        // Re-selecting the driver clears the failure marker so the user can retry after an update.
        GpuDriverStore.select(context, driver);
        assertFalse(GpuDriverStore.videoImportFailed(context, driver));
    }

    @Implements(value = VulkanRendererBridge.class, isInAndroidSdk = false)
    public static class FailedRenderer {
        static String fatalReason;

        @Implementation protected static String nativeFatalReason(long handle) { return fatalReason; }
    }

    /** nightjar#234: Turnip cannot import Qualcomm's decoded frames. Only that failure sets the driver aside for video. */
    @Test
    @Config(shadows = {GpuDriverStoreTest.MaliOnlyGpu.class, FailedRenderer.class})
    public void onlyARendererThatCannotImportFramesSetsItsCustomDriverAsideForVideo() throws Exception {
        GpuDriverStore.Driver driver = installPanvk();
        GpuDriverStore.select(context, driver);
        VulkanRendererBridge bridge = createBridge();
        try {
            FailedRenderer.fatalReason = "submitting a frame to the GPU failed 10 times in a row (-4)";
            assertEquals(FailedRenderer.fatalReason, bridge.getFatalReason());
            assertFalse(GpuDriverStore.videoImportFailed(context, driver));

            FailedRenderer.fatalReason = "importing a decoded frame failed 10 times in a row (-3)";
            assertEquals(FailedRenderer.fatalReason, bridge.getFatalReason());
            assertTrue(GpuDriverStore.videoImportFailed(context, driver));
        } finally {
            FailedRenderer.fatalReason = null;
            bridge.destroy();
        }
    }

    @Test
    public void concurrentVulkanProbeAndGpuDriverStoreSelectionNeverDeadlocks() throws Exception {
        GpuDriverStore.Driver panvk = installPanvk();
        GpuDriverStore.select(context, panvk);
        VulkanRendererBridge.onCustomDriverChanged();

        CountDownLatch vulkanInProbeLock = new CountDownLatch(1);
        CountDownLatch storeInMonitor = new CountDownLatch(1);
        AtomicReference<Throwable> error = new AtomicReference<>();

        fake.onLoadLibrary = () -> {
            vulkanInProbeLock.countDown();
            try {
                storeInMonitor.await(2, TimeUnit.SECONDS);
            } catch (InterruptedException e) {
                Thread.currentThread().interrupt();
            }
        };

        Context storeHookContext = new ContextWrapper(context) {
            @Override
            public android.content.SharedPreferences getSharedPreferences(String name, int mode) {
                if ("gpu-drivers".equals(name)) {
                    storeInMonitor.countDown();
                    try {
                        // Give the probe thread time to reach GpuDriverStore.selected(ctx) while we hold GpuDriverStore.class.
                        Thread.sleep(30);
                    } catch (InterruptedException e) {
                        Thread.currentThread().interrupt();
                    }
                }
                return super.getSharedPreferences(name, mode);
            }
        };

        Thread probeThread = new Thread(() -> {
            try {
                assertTrue(VulkanRendererBridge.isSupported());
            } catch (Throwable t) {
                error.compareAndSet(null, t);
            }
        }, "test-vulkan-probe");

        Thread selectThread = new Thread(() -> {
            try {
                assertTrue(vulkanInProbeLock.await(2, TimeUnit.SECONDS));
                GpuDriverStore.select(storeHookContext, panvk);
            } catch (Throwable t) {
                error.compareAndSet(null, t);
            }
        }, "test-driver-select");

        probeThread.start();
        selectThread.start();
        probeThread.join(5000);
        selectThread.join(5000);
        assertFalse("probe thread deadlocked", probeThread.isAlive());
        assertFalse("select thread deadlocked", selectThread.isAlive());
        if (error.get() != null) {
            throw new AssertionError("Concurrent probe/select failed", error.get());
        }

        // Verify setAppContext() and GpuDriverStore.selected() do not block while a native probe holds PROBE_LOCK.
        VulkanRendererBridge.onCustomDriverChanged();
        CountDownLatch probeBlocking = new CountDownLatch(1);
        CountDownLatch releaseProbe = new CountDownLatch(1);
        fake.onLoadLibrary = null;
        fake.onProbe = () -> {
            probeBlocking.countDown();
            try {
                releaseProbe.await(5, TimeUnit.SECONDS);
            } catch (InterruptedException e) {
                Thread.currentThread().interrupt();
            }
        };

        Thread blockedProbe = new Thread(() -> {
            try {
                assertTrue(VulkanRendererBridge.isSupported());
            } catch (Throwable t) {
                error.compareAndSet(null, t);
            }
        }, "test-blocked-probe");
        blockedProbe.start();
        assertTrue("probe must enter nativeOps.probe()", probeBlocking.await(2, TimeUnit.SECONDS));

        try {
            CountDownLatch callerDone = new CountDownLatch(1);
            Thread uiCaller = new Thread(() -> {
                try {
                    VulkanRendererBridge.setAppContext(context);
                    assertEquals(panvk.id, GpuDriverStore.selected(context).id);
                    callerDone.countDown();
                } catch (Throwable t) {
                    error.compareAndSet(null, t);
                }
            }, "test-ui-caller");
            uiCaller.start();
            assertTrue("setAppContext() and GpuDriverStore.selected() must not block on in-flight probe",
                    callerDone.await(2, TimeUnit.SECONDS));
            uiCaller.join(2000);
        } finally {
            releaseProbe.countDown();
            blockedProbe.join(5000);
        }
        assertFalse("blocked probe thread must finish", blockedProbe.isAlive());
        if (error.get() != null) {
            throw new AssertionError("Concurrent setAppContext/selected failed", error.get());
        }
    }

    private VulkanRendererBridge createBridge() {
        return VulkanRendererBridge.create(
                outputSurface, 1920, 1080, 60,
                0, 1, 0, 1,
                false, false, false, 60.0f,
                "av1", "c2.mtk.av1.decoder", null,
                false, 0L, 0L);
    }

    private GpuDriverStore.Driver installPanvk() throws IOException {
        String metadata = "{\"schemaVersion\":1,\"name\":\"PanVK Mali test\",\"author\":\"Mesa\","
                + "\"packageVersion\":\"1\",\"vendor\":\"PanVK\",\"driverVersion\":\"25.1.0\",\"minApi\":29,"
                + "\"libraryName\":\"libvulkan_panfrost.so\"}";
        Map<String, byte[]> files = new LinkedHashMap<>();
        files.put("meta.json", metadata.getBytes(StandardCharsets.UTF_8));
        files.put("libvulkan_panfrost.so", arm64Elf());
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

    private static byte[] arm64Elf() {
        byte[] bytes = new byte[64];
        bytes[0] = 0x7f;
        bytes[1] = 'E'; bytes[2] = 'L'; bytes[3] = 'F';
        bytes[4] = 2; bytes[5] = 1; bytes[6] = 1;
        bytes[16] = 3; bytes[18] = (byte) 183;
        return bytes;
    }
}

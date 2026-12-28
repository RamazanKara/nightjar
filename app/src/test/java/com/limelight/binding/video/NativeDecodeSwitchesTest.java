package com.limelight.binding.video;

import org.junit.Test;

import java.nio.charset.StandardCharsets;
import java.nio.file.Files;
import java.nio.file.Path;
import java.nio.file.Paths;
import java.util.ArrayList;
import java.util.List;
import java.util.stream.Stream;

import static org.junit.Assert.assertTrue;

/** The native decode switches need a GPU and a stream, so this pins their defaults and wiring. */
public class NativeDecodeSwitchesTest {
    private static String read(String path) throws Exception {
        return new String(Files.readAllBytes(Paths.get(path)), StandardCharsets.UTF_8).replace("\r\n", "\n");
    }

    private static String readSources(String directory, String prefix) throws Exception {
        StringBuilder joined = new StringBuilder();
        try (Stream<Path> files = Files.list(Paths.get(directory))) {
            List<Path> sorted = new ArrayList<>();
            files.filter(path -> {
                String name = path.getFileName().toString();
                return name.startsWith(prefix) && (name.endsWith(".cpp") || name.endsWith(".h"));
            }).sorted().forEach(sorted::add);
            for (Path path : sorted) {
                joined.append(read(path.toString())).append('\n');
            }
        }
        return joined.toString();
    }

    // The GPU waits for the decoder's frame through a sync fd: measured better on the Retroid, so
    // it is on unless the property is 0, never only when it is 1.
    @Test
    public void theVulkanGpuWaitForTheDecoderIsOnUnlessThePropertyIs0() throws Exception {
        String source = readSources("src/main/jni/vulkan", "vulkan_renderer");
        int get = source.indexOf("__system_property_get(\"debug.nightjar.vk_sync_fd\", syncFdWait);");
        assertTrue(get > 0);
        String after = source.substring(get, source.indexOf('{', get) + 1);
        assertTrue(after, after.contains("if (strcmp(syncFdWait, \"0\") != 0) {"));
    }

    // The host C++ test exercises the driver calls. Pin the Android device negotiation here too.
    @Test
    public void vulkanTriesSharedPresentationWithoutCompressionControlBeforeGivingItUp() throws Exception {
        String source = read("src/main/jni/vulkan/vulkan_renderer.cpp").replaceAll("\\s+", " ");
        assertTrue(source.contains("if (hasSharedPresentExt_ && " +
                "hasExtension(extensions, VK_EXT_IMAGE_COMPRESSION_CONTROL_EXTENSION_NAME) && " +
                "hasExtension(extensions, VK_EXT_IMAGE_COMPRESSION_CONTROL_SWAPCHAIN_EXTENSION_NAME)) { " +
                "deviceSetup_.compression.query("));
        int disable = source.indexOf("deviceSetup_.compression.enabled = false;");
        int retry = source.indexOf("result = createWithPriority();", disable);
        int dropShared = source.indexOf("hasSharedPresentExt_ = false;", disable);
        assertTrue(disable > 0 && retry > disable && dropShared > retry);
    }

    // PyroWave early screen image was retired as a UI setting; the renderer receives false by
    // default while the debug.nightjar.pyro_preacquire system property can still override it.
    @Test
    public void thePyroWavePreacquireSettingIsRetiredAndThePropertyStillOverridesIt() throws Exception {
        String renderer = read("src/main/java/com/limelight/binding/video/MediaCodecDecoderRenderer.java");
        assertTrue(renderer.replaceAll("\\s+", " ").contains(
                "prefs.upscalingMode, prefs.upscalingSharpness, context, false, false, " +
                "MediaCodecVulkanHelper.pyroWaveScreen(prefs), prefs.ultraLowLatency,"));
        String pyroWave = read("src/main/java/com/limelight/binding/video/PyroWaveDecoderRenderer.java")
                .replaceAll("\\s+", " ");
        assertTrue(pyroWave.contains("Context context, boolean maxClocks, boolean preacquire, int screen, boolean atOnce,"));
        assertTrue(pyroWave.contains("SgsrConstants.edgeSharpness(sharpness), preacquire, screen, atOnce,"));
        assertTrue(pyroWave.contains("float edgeSharpness, boolean preacquire, int screen,"));
        String nativeSource = readSources("src/main/jni/pyrowave-renderer", "pyrowave_").replaceAll("\\s+", " ");
        assertTrue(nativeSource.contains("jfloat edgeSharpness, jboolean preacquire, jint screen, jboolean atOnce,"));
        assertTrue(nativeSource.contains("upscale, edgeSharpness, preacquire, screen,"));
        assertTrue(nativeSource.contains("frontBuffer = screen == SCREEN_FRONT_BUFFER && pacingMode == 0;"));
        assertTrue(nativeSource.contains("preacquireImages = requested && framePacingMode == 0 && !frontBuffer;"));
        assertTrue(nativeSource.contains("configurePreacquire(preacquireSetting);"));
        assertTrue(nativeSource.contains("__system_property_get(\"debug.nightjar.pyro_preacquire\", value);"));
        assertTrue(nativeSource.contains(
                "const bool requested = std::strcmp(value, \"1\") == 0 || (std::strcmp(value, \"0\") != 0 && setting);"));
    }
}

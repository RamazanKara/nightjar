package com.limelight.binding.video;

import org.junit.Test;

import java.nio.charset.StandardCharsets;
import java.nio.file.Files;
import java.nio.file.Paths;

import static org.junit.Assert.assertEquals;
import static org.junit.Assert.assertTrue;

/** PyroWave's renderer needs a GPU and a stream, so this pins how frame generation reaches it and what it may cost a real picture. */
public class PyroWaveFrameGenerationWiringTest {
    private static final String NATIVE = "src/main/jni/pyrowave-renderer/";
    private static final String VIDEO = "src/main/java/com/limelight/binding/video/";

    private static String read(String path) throws Exception {
        return new String(Files.readAllBytes(Paths.get(path)), StandardCharsets.UTF_8).replace("\r\n", "\n");
    }

    // Off hands no table over, and without one the renderer makes nothing of it
    @Test
    public void offMakesNothing() throws Exception {
        assertTrue(read(VIDEO + "MediaCodecDecoderRenderer.java")
                .contains("vulkanHelper.frameGenApi(true)) && !stopping;"));
        String helper = read(VIDEO + "MediaCodecVulkanHelper.java");
        assertTrue(helper.contains("long frameGenApi(boolean pyroWave) { return generatesFrames(pyroWave) ? MoonBridge.frameGenApi() : 0; }"));
        // Nor does either side of a split screen, which says so; both renderers ask the same method
        assertTrue(helper.contains("return r.prefs.generatesFrames(pyroWave) && !r.splitScreen;"));
        assertTrue(helper.contains("if (r.splitScreen) declineFrameGeneration(R.string.frame_generation_reason_split);"));
        assertTrue(helper.contains("frameWarp ? MoonBridge.frameWarpApi() : 0, frameGenApi(false));"));
        assertTrue(read("src/main/java/com/limelight/GameStreamUiSetup.java")
                .contains("game.decoderRenderer.splitScreen = game instanceof GameSplitSide;"));
        assertTrue(read(NATIVE + "pyrowave_frame_gen.cpp").contains(
                "void Renderer::createFrameGeneration() {\n    if (frameGenApi == nullptr) return;"));
        // The device is made as before too: buffers to share with a driver's search are for this alone
        assertTrue(read(NATIVE + "pyrowave_device.cpp").contains("sharesBuffers = frameGenApi != nullptr &&"));
        // The only things the present thread does for it, each behind the object that is not there then
        String present = read(NATIVE + "pyrowave_present.cpp");
        for (String call : new String[] {
                "if (redraws && generation) fill = genNext(nowNs());",
                "if (generation && !sentAgain && timing.paced && !genFillBefore(timing.targetNs, timing.submitNs)) return false;",
                "if (sentAgain && !genFillBefore(timing.targetNs, timing.submitNs)) return false;",
                "if (!recordDraw(index, imageIndex, warp, &warpMask, generation ? &genPhase : nullptr)) return false;",
                "if (generation && shown) {\n        genPicture(index, timing.paced ? timing.targetNs : 0, sentAgain);",
        }) {
            assertTrue(call, present.contains(call));
        }
    }

    // It is told of a real picture after that one's present, and draws beside a waiting one only until its time
    @Test
    public void aRealPictureGoesFirst() throws Exception {
        String present = read(NATIVE + "pyrowave_present.cpp");
        int submit = present.indexOf("if (!submitDraw(slot, imageIndex, presentTime, presented,");
        assertTrue(submit > 0 && present.indexOf("genPicture(index,") > submit);
        assertTrue(read(NATIVE + "pyrowave_frame_gen.cpp").contains("fill.wakeNs + framegen::kDrawNs > submitNs) return true;"));
    }

    // Between its acquire and its present the swapchain image and the colour table of a real picture stay: an HDR
    // switch, a new table or a resize in that wait is left to the real picture's own present
    @Test
    public void nothingReplacesTheSwapchainUnderAWaitingPicture() throws Exception {
        String gen = read(NATIVE + "pyrowave_frame_gen.cpp");
        assertTrue(gen.contains("const bool ok = genFill(index, fill, &stale);"));
        assertTrue(gen.contains("if (stale) return true;"));
        assertTrue(gen.contains("shownNs, fill.desiredNs, stale);"));
        String warp = read(NATIVE + "pyrowave_warp.cpp");
        String again = warp.substring(warp.indexOf("bool Renderer::presentAgain("), warp.indexOf("bool Renderer::outdatedAgain("));
        assertTrue(again.contains("if (stale == nullptr) {\n        if (!applyPendingHdr()) return false;\n        applyPendingLut();\n    }"));
        assertEquals("only there", again.indexOf("applyPending"), again.indexOf("applyPendingHdr()"));
        assertEquals(again.indexOf("applyPendingLut()"), again.lastIndexOf("applyPending"));
        int empty = again.indexOf("if (stale != nullptr) {\n            *stale = true;\n            return true;\n        }");
        assertTrue(empty > 0 && empty < again.indexOf("recreateSwapchain()"));
        assertEquals("every other way asks outdatedAgain()", again.indexOf("recreateSwapchain()"), again.lastIndexOf("recreateSwapchain()"));
        assertTrue(warp.contains("if (stale == nullptr) return recreateSwapchain();\n    *stale = true;"));
    }

    // The passes are the ordinary ones plus what FRAME_GEN_SET adds: every added line stands inside the guard
    @Test
    public void theOrdinaryPassesStayAsTheyWere() throws Exception {
        for (String pass : new String[] {"planar_csc.frag", "sgsr.frag", "frame_warp.glsl"}) {
            int depth = 0;
            int guarded = 0;
            int uses = 0;
            for (String line : read(NATIVE + "shaders/" + pass).split("\n")) {
                String text = line.trim();
                if (text.startsWith("#if")) {
                    depth++;
                    if (guarded == 0 && text.equals("#ifdef FRAME_GEN_SET")) guarded = depth;
                } else if (text.startsWith("#endif")) {
                    if (guarded == depth) guarded = 0;
                    depth--;
                } else if (text.contains("frameGen")) {
                    uses++;
                    assertTrue(pass + ": " + text, guarded > 0);
                }
            }
            assertEquals(pass, 0, depth);
            if (!pass.equals("frame_warp.glsl")) assertTrue(pass, uses > 0);
        }
    }

    // What it costs and whether it can run is polled with the rest, and a hot device rests it
    @Test
    public void theOverlayAndTheHeatReachIt() throws Exception {
        assertTrue(read(VIDEO + "MediaCodecTelemetry.java").contains("r.vulkanHelper.pollFrameGeneration("
                + "r.pyroWaveRenderer::takeFrameGen, r.pyroWaveRenderer::setFrameGenPaused);"));
    }
}

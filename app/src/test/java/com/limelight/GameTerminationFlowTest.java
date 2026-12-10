/**
 * Termination-message code alignment in {@link GameTerminationFlow}: Android's own and
 * nightjar-core's codes are read before the shared policy classifier, whose numbering
 * (-105 disconnected, -106 VulkanRenderer) does not match this app's Java emitters
 * (-105 Vulkan renderer, -106 packed 4:4:4 refused).
 */
package com.limelight;

import android.app.Application;

import com.limelight.GameRecoveryTestSupport.RecoveryBridge;
import com.limelight.nvstream.jni.MoonBridge;

import org.junit.Test;
import org.junit.runner.RunWith;
import org.robolectric.RobolectricTestRunner;
import org.robolectric.annotation.Config;

import static com.limelight.GameRecoveryTestSupport.*;
import static org.junit.Assert.assertEquals;

@RunWith(RobolectricTestRunner.class)
@Config(sdk = 29, application = Application.class)
public class GameTerminationFlowTest {

    /** nightjar-core DISCONNECTED/FAILED (-1) is a real lost connection, not the generic text. */
    @Test
    @Config(shadows = RecoveryBridge.class, instrumentedPackages = "com.limelight.nvstream.jni")
    public void coreDisconnectedMinusOneSaysLostConnection() {
        Game game = establishedGame();
        try {
            assertEquals("disconnected", GameTerminationFlow.terminationKeyFor(-1));
            assertEquals(game.getString(R.string.lost_connection),
                    GameTerminationFlow.terminationMessage(game, -1));
        } finally {
            cleanupRecovery(game);
        }
    }

    /** This app's Vulkan renderer failure (-105) says so, not the classifier's disconnected. */
    @Test
    @Config(shadows = RecoveryBridge.class, instrumentedPackages = "com.limelight.nvstream.jni")
    public void androidVulkanCode105SaysVulkanRendererFailed() {
        Game game = establishedGame();
        try {
            assertEquals("vulkan_renderer",
                    GameTerminationFlow.terminationKeyFor(MoonBridge.CLIENT_ERROR_VULKAN_RENDERER));
            assertEquals(game.getString(R.string.vulkan_renderer_failed,
                            game.getString(R.string.vulkan_failure_unknown)),
                    GameTerminationFlow.terminationMessage(game, MoonBridge.CLIENT_ERROR_VULKAN_RENDERER));
        } finally {
            cleanupRecovery(game);
        }
    }

    /** Packed 4:4:4 refused (-106 here) says full chroma, not the classifier's VulkanRenderer. */
    @Test
    @Config(shadows = RecoveryBridge.class, instrumentedPackages = "com.limelight.nvstream.jni")
    public void packed444Code106SaysFullChromaNotVulkan() {
        Game game = establishedGame();
        try {
            assertEquals("packed_444_refused",
                    GameTerminationFlow.terminationKeyFor(MoonBridge.CLIENT_ERROR_PACKED_444_REFUSED));
            assertEquals(game.getString(R.string.sharp_color_unavailable_pc),
                    GameTerminationFlow.terminationMessage(game, MoonBridge.CLIENT_ERROR_PACKED_444_REFUSED));
        } finally {
            cleanupRecovery(game);
        }
    }

    /** The classifier's host-gone case keeps its lost-connection wording. */
    @Test
    @Config(shadows = RecoveryBridge.class, instrumentedPackages = "com.limelight.nvstream.jni")
    public void hostGoneKeepsLostConnectionWording() {
        Game game = establishedGame();
        try {
            assertEquals(game.getString(R.string.lost_connection),
                    GameTerminationFlow.terminationMessage(game, MoonBridge.CLIENT_ERROR_HOST_GONE));
        } finally {
            cleanupRecovery(game);
        }
    }
}

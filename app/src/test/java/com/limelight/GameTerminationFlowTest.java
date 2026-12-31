/**
 * Termination-message code alignment in {@link GameTerminationFlow}: Android's own and
 * nightjar-core's codes are read before the shared policy classifier, whose numbering
 * (-105 disconnected, -106 VulkanRenderer) does not match this app's Java emitters
 * (-105 Vulkan renderer, -106 packed 4:4:4 refused).
 */
package com.limelight;

import android.app.Application;

import com.limelight.GameRecoveryTestSupport.GaveUpBridge;
import com.limelight.GameRecoveryTestSupport.RecoveryBridge;
import com.limelight.nvstream.jni.MoonBridge;
import com.limelight.nvstream.jni.NightjarPolicyJni;

import org.junit.Test;
import org.junit.runner.RunWith;
import org.robolectric.RobolectricTestRunner;
import org.robolectric.RuntimeEnvironment;
import org.robolectric.annotation.Config;

import static com.limelight.GameRecoveryTestSupport.*;
import static org.junit.Assert.assertEquals;
import static org.junit.Assert.assertNotNull;
import static org.junit.Assert.assertNull;
import static org.junit.Assert.assertTrue;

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

    /** A start that skipped the jumbo packet test names that beside the firewall, as the next start tests again. */
    @Test
    public void noVideoAfterASkippedJumboTestNamesIt() {
        Application app = RuntimeEnvironment.getApplication();
        String firewall = app.getString(R.string.no_video_received_error);
        assertEquals(firewall, GameTerminationFlow.noVideoText(app, false));
        assertEquals(firewall + "\n\n" + app.getString(R.string.jumbo_untested_no_video),
                GameTerminationFlow.noVideoText(app, true));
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

    /** The PC moved to another Windows session and the reconnect gave up: a lost connection, no error of the PC's. */
    @Test
    @Config(shadows = RecoveryBridge.class, instrumentedPackages = "com.limelight.nvstream.jni")
    public void aSessionSwitchThatNeverCameBackSaysLostConnection() {
        Game game = establishedGame();
        try {
            assertTrue("the shared rules mean the same code",
                    NightjarPolicyJni.recoveryRelaunchesAfter(MoonBridge.CLIENT_ERROR_SESSION_SWITCH));
            assertEquals(game.getString(R.string.lost_connection),
                    GameTerminationFlow.terminationMessage(game, MoonBridge.CLIENT_ERROR_SESSION_SWITCH));
        } finally {
            cleanupRecovery(game);
        }
    }

    /** A socket's errno is a lost connection, and only the PC's own codes are shown as codes. */
    @Test
    @Config(shadows = RecoveryBridge.class, instrumentedPackages = "com.limelight.nvstream.jni")
    public void onlyAnErrorOfThePcShowsACode() {
        Game game = establishedGame();
        try {
            for (int code : new int[] {104, 110, 10054}) {
                assertEquals("code " + code, game.getString(R.string.lost_connection),
                        GameTerminationFlow.terminationMessage(game, code));
            }
            assertEquals(game.getString(R.string.stream_ended_by_pc_error, "0x80004005"),
                    GameTerminationFlow.terminationMessage(game, 0x80004005));
        } finally {
            cleanupRecovery(game);
        }
    }

    private boolean jumboUntested, monitor;

    /**
     * A start that never showed a picture, on a PC that keeps why a stream failed or one that can't say; asked why, it
     * answers {@code reason}.
     */
    private Game withoutAPicture(int code, boolean keepsWhy, String reason, java.util.concurrent.atomic.AtomicInteger asked) {
        Game game = establishedGame();
        game.pcName = "Desk";
        if (monitor) game.app = new com.limelight.nvstream.http.NvApp("Monitor", 2147483505, false);
        org.robolectric.util.ReflectionHelpers.setField(game.decoderRenderer, "lastVideoFrameTimeMs", 0L);
        game.conn = new MuteConnection() {
            @Override public boolean hasEndedSession(boolean recoveryFollows) { return false; }
            @Override public boolean keepsFailureReason() { return keepsWhy; }
            @Override public boolean sentJumboUntested() { return jumboUntested; }
            @Override public String hostFailureReason() {
                asked.incrementAndGet();
                return reason;
            }
        };
        game.connectionTerminated(code);
        return game;
    }

    private static String shown(Game game, int view) {
        return game.streamMenu.<android.widget.TextView>findViewById(view).getText().toString();
    }

    @Test
    @Config(shadows = GameRecoveryTestSupport.BlockedPortsBridge.class, instrumentedPackages = "com.limelight.nvstream.jni")
    public void aStartWithoutAPictureSaysWhyAndWhatToDoAsFarAsThePcKnows() {
        String deaf = "client video ping timed out";
        String capture = "the capture failed: the display went away";
        java.util.concurrent.atomic.AtomicInteger asked = new java.util.concurrent.atomic.AtomicInteger();
        Game game = withoutAPicture(MoonBridge.ML_ERROR_NO_VIDEO_TRAFFIC, true, capture, asked);
        try {
            String[] lines = game.getString(R.string.no_picture_pc_failed).split("\n");
            assertEquals(lines[0] + "\n" + game.getString(R.string.host_failure_reason, capture) + "\n" + lines[1],
                    shown(game, R.id.conn_error_message));
            assertEquals("never started, for the player", game.getString(R.string.conn_error_title), shown(game, R.id.conn_error_title));
            assertEquals(1, asked.get());
            String details = shown(game, R.id.conn_error_detail_text);
            assertEquals("no port of a PC that says what went wrong there", "", details);
        } finally {
            cleanupRecovery(game);
        }
        // The PC never heard this device, whoever of the two gave up first: its ports, and its words only for a helper.
        for (int code : new int[] {MoonBridge.ML_ERROR_NO_VIDEO_TRAFFIC, 0x80004005}) {
            game = withoutAPicture(code, true, deaf, asked);
            try {
                assertEquals(game.getString(R.string.no_picture_blocked), shown(game, R.id.conn_error_message));
                String details = shown(game, R.id.conn_error_detail_text);
                assertTrue(details, details.contains(game.getString(R.string.check_ports_msg)));
                assertTrue(details, details.endsWith(game.getString(R.string.host_failure_reason, deaf)));
            } finally {
                cleanupRecovery(game);
            }
        }
        // Nothing went wrong there, or it went to sleep meanwhile and answers no more; its monitor alone is asked about too.
        // The next start tests jumbo frames again.
        jumboUntested = true;
        for (String answer : new String[] {"", null}) {
            monitor = answer == null;
            game = withoutAPicture(MoonBridge.ML_ERROR_NO_VIDEO_TRAFFIC, true, answer, asked);
            try {
                assertEquals(answer != null ? game.getString(R.string.no_picture_lost)
                                : game.getString(R.string.open_play_no_answer, "Desk") + "\n" + game.getString(R.string.console_pc_off_body),
                        shown(game, R.id.conn_error_message));
                assertEquals(game.getString(R.string.jumbo_untested_no_video), shown(game, R.id.conn_error_detail_text));
            } finally {
                cleanupRecovery(game);
            }
        }
        jumboUntested = monitor = false;
        // Any other PC is not asked, and it stays with the firewall.
        asked.set(0);
        game = withoutAPicture(MoonBridge.ML_ERROR_NO_VIDEO_TRAFFIC, false, capture, asked);
        try {
            assertEquals(game.getString(R.string.no_video_received_error), shown(game, R.id.conn_error_message));
            assertEquals(0, asked.get());
        } finally {
            cleanupRecovery(game);
        }
    }

    /** The stream as the PC, silent for a while, ended it; asked why, it answers {@code reason}. */
    private static Game endedInASilence(String reason, java.util.concurrent.atomic.AtomicInteger asked) {
        Game game = establishedGame();
        game.conn = new MuteConnection() {
            @Override public boolean hasEndedSession(boolean recoveryFollows) { return false; }
            @Override public String hostFailureReason() {
                asked.incrementAndGet();
                return reason;
            }
        };
        game.connectionTerminated(-1);
        return game;
    }

    /** A guest the player removed while the network was away stays out, and reads why. */
    @Test
    @Config(shadows = GaveUpBridge.class, instrumentedPackages = "com.limelight.nvstream.jni")
    public void aGuestRemovedInADropoutDoesNotComeBack() {
        java.util.concurrent.atomic.AtomicInteger asked = new java.util.concurrent.atomic.AtomicInteger();
        Game game = endedInASilence("The player removed you from the game", asked);
        try {
            assertNull("nothing reconnects", game.pendingRecovery);
            assertNotNull(game.streamMenu);
            assertEquals(game.getString(R.string.guest_removed), game.streamRecovery.lastFailureCause);
            assertEquals(1, asked.get());
        } finally {
            cleanupRecovery(game);
        }
    }

    /** So does any other failure of the PC's own: its reason is shown. */
    @Test
    @Config(shadows = GaveUpBridge.class, instrumentedPackages = "com.limelight.nvstream.jni")
    public void aFailureOfThePcInADropoutKeepsItsReason() {
        String reason = "the capture failed: the display went away";
        Game game = endedInASilence(reason, new java.util.concurrent.atomic.AtomicInteger());
        try {
            assertNull("nothing reconnects", game.pendingRecovery);
            String cause = game.streamRecovery.lastFailureCause;
            assertTrue(cause, cause.contains(game.getString(R.string.host_failure_reason, reason)));
        } finally {
            cleanupRecovery(game);
        }
    }

    /** A PC that only lost this device, or does not answer, is reconnected to. */
    @Test
    @Config(shadows = GaveUpBridge.class, instrumentedPackages = "com.limelight.nvstream.jni")
    public void aDeviceThePcOnlyLostReconnects() {
        for (String reason : new String[] {"the client's control stream timed out", "", null}) {
            java.util.concurrent.atomic.AtomicInteger asked = new java.util.concurrent.atomic.AtomicInteger();
            Game game = endedInASilence(reason, asked);
            try {
                assertNotNull("reconnects: " + reason, game.pendingRecovery);
                assertNull(game.streamMenu);
                assertEquals(1, asked.get());
            } finally {
                cleanupRecovery(game);
            }
        }
    }

    /** Any other lost connection reconnects without that question. */
    @Test
    @Config(shadows = RecoveryBridge.class, instrumentedPackages = "com.limelight.nvstream.jni")
    public void anOrdinaryLostConnectionDoesNotAskForAReason() {
        java.util.concurrent.atomic.AtomicInteger asked = new java.util.concurrent.atomic.AtomicInteger();
        Game game = endedInASilence("The player removed you from the game", asked);
        try {
            assertNotNull(game.pendingRecovery);
            assertEquals(0, asked.get());
        } finally {
            cleanupRecovery(game);
        }
    }
}

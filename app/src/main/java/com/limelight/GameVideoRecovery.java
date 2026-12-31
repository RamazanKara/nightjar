/** A single, session-only playback recovery after a local decoder or renderer failure. */
package com.limelight;

import android.content.Context;
import android.content.Intent;
import android.content.SharedPreferences;

import com.limelight.binding.video.UpscalingPolicy;
import com.limelight.nvstream.http.NvApp;
import com.limelight.nvstream.jni.NightjarPolicyJni;
import com.limelight.preferences.DirectToScreen;
import com.limelight.preferences.FrameGenerationChoice;
import com.limelight.preferences.PreferenceConfiguration;
import com.limelight.preferences.StreamLayers;
import com.limelight.preferences.TipSettings;
import com.limelight.tips.StreamTips;

final class GameVideoRecovery {
    private static final String PICTURE = "rubylight.recoveryPicture";
    private static final String TELL = "rubylight.tellPictureRecovery";
    private static final String AFTER_CRASH = "rubylight.pictureRecoveryAfterCrash";
    private static final String UNDONE = "rubylight.undidAutomaticChange";

    private GameVideoRecovery() { }

    static int[] plan(Game game, boolean joined) {
        PreferenceConfiguration config = game.prefConfig;
        if (config == null || game.app == null) return null;
        Intent intent = game.getIntent();
        boolean solo = game.app.getRole() == NvApp.Role.STREAM && !game.app.isControlAction()
                && !game.app.isMicOnly() && !joined && !config.dualScreen
                && !DualScreen.isSecond(intent) && !SplitScreen.isSide(intent);
        return NightjarPolicyJni.recoveryVideoRetry(config.autoReconnect, intent.hasExtra(PICTURE), solo,
                config.videoFormat == PreferenceConfiguration.FormatOption.FORCE_PYROWAVE,
                config.resolutionFollowsScreen ? config.width : 0, config.resolutionFollowsScreen ? config.height : 0,
                TipSettings.followsFrameRate(game, config) ? config.fps : 0);
    }

    static void prepare(Intent retry, int[] picture) {
        retry.putExtra(PICTURE, picture).putExtra(TELL, true)
                .putExtra(Game.EXTRA_RECOVERY_MEDIA_FAILURE, true);
        // A step from the old picture must not immediately take this one back above its ceiling.
        retry.removeExtra(GameRecovery.EXTRA_RECOVERY_QUALITY_STEP);
        retry.removeExtra(GameRecovery.EXTRA_RECOVERY_RELAUNCH);
    }

    /** On the reconnect worker, before the next screen reads its PC preferences. */
    static void restoreTrial(Context context, Intent retry, StreamLayers.Result layers, int trialBitrate) {
        if (!retry.getBooleanExtra(TELL, false) || retry.getBooleanExtra(UNDONE, false)) return;
        try {
            if (StreamTips.undoFailedTrial(context, retry.getStringExtra(Game.EXTRA_PC_UUID), layers, trialBitrate)) {
                retry.putExtra(UNDONE, true);
            }
        } catch (RuntimeException error) {
            // A damaged tip file cannot strand the reconnect worker.
            LimeLog.warning("Could not undo a stream tip after a video failure: " + error);
        }
    }

    /** Prior process death cannot start a game. Apply the same safer playback on the next
     * user-initiated stream on that PC, leaving all saved picture choices intact. */
    static void apply(Game game, SharedPreferences crashes) {
        Intent intent = game.getIntent();
        String pc = intent.getStringExtra(Game.EXTRA_PC_UUID);
        if (!intent.hasExtra(PICTURE) && pc != null && !pc.isEmpty()
                && crashes.getInt("CrashCount", 0) > 0 && pc.equals(crashes.getString("CrashHostUuid", null))) {
            int[] picture = plan(game, intent.getBooleanExtra(Game.EXTRA_JOIN_RUNNING, false));
            if (picture != null) intent.putExtra(PICTURE, picture).putExtra(TELL, true).putExtra(AFTER_CRASH, true);
        }
        int[] picture = intent.getIntArrayExtra(PICTURE);
        if (picture != null && picture.length == 3) apply(game.prefConfig, picture);
    }

    static void apply(PreferenceConfiguration config, int[] picture) {
        if (picture[0] != 0 && picture[1] != 0 && config.resolutionFollowsScreen) {
            config.useResolution(picture[0] + "x" + picture[1]);
        }
        if (picture[2] > 0 && picture[2] < config.fps) {
            config.fps = picture[2];
            config.launchRefreshRateX100 = 0;
        }
        config.vrrRequested = config.vrr = false;
        config.vulkanRender = false;
        config.directToScreen = DirectToScreen.OFF;
        config.frameGeneration = FrameGenerationChoice.OFF;
        config.frameWarp = config.motionCover = false;
        config.upscalingMode = UpscalingPolicy.Mode.OFF;
        config.enableHdr = config.enableSdr10Bit = config.enableYuv444 = config.packed444 = false;
    }

    /** Said on the picture, once, also with "Hide connection warnings" on: the player chose another picture. */
    static void connected(Game game) {
        Intent intent = game.getIntent();
        if (!intent.getBooleanExtra(TELL, false)) return;
        intent.removeExtra(TELL);
        game.messages.follow(game.getString(intent.getBooleanExtra(AFTER_CRASH, false)
                ? R.string.stream_video_safe_after_crash : R.string.stream_video_safe));
        if (intent.getBooleanExtra(UNDONE, false)) game.messages.follow(game.getString(R.string.stream_video_restored));
    }
}

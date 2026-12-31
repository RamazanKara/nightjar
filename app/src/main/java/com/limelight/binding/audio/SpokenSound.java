/**
 * Whether the assistant or a navigation app on this device speaks now. It looks at which kinds of sound Android plays
 * and takes no audio focus: that would pause the player's music for the whole stream.
 */
package com.limelight.binding.audio;

import android.media.AudioAttributes;
import android.media.AudioManager;
import android.media.AudioPlaybackConfiguration;
import android.os.Build;
import android.os.Handler;

import androidx.annotation.RequiresApi;

import java.util.List;
import java.util.function.Consumer;

@RequiresApi(Build.VERSION_CODES.O)
public final class SpokenSound extends AudioManager.AudioPlaybackCallback {
    /** How much of the game's sound is left meanwhile: -14 dB, as Android itself lowers music under a spoken message. */
    public static final float GAME_VOLUME = 0.2f;

    private final AudioManager manager;
    private final Consumer<Boolean> changed;
    private boolean speaking;

    /** {@code changed} hears every change on {@code handler}, and at once when something speaks already. */
    public SpokenSound(AudioManager manager, Handler handler, Consumer<Boolean> changed) {
        this.manager = manager;
        this.changed = changed;
        manager.registerAudioPlaybackCallback(this, handler);
        onPlaybackConfigChanged(manager.getActivePlaybackConfigurations());
    }

    public void stop() {
        manager.unregisterAudioPlaybackCallback(this);
    }

    @Override
    public void onPlaybackConfigChanged(List<AudioPlaybackConfiguration> playing) {
        boolean now = false;
        for (AudioPlaybackConfiguration player : playing) now |= isSpoken(player.getAudioAttributes().getUsage());
        if (now == speaking) return;
        speaking = now;
        changed.accept(now);
    }

    // Notification tones, alarms and other apps' music leave the game as loud as it is.
    private static boolean isSpoken(int usage) {
        return usage == AudioAttributes.USAGE_ASSISTANT
                || usage == AudioAttributes.USAGE_ASSISTANCE_NAVIGATION_GUIDANCE;
    }
}

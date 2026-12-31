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

import java.util.Collections;
import java.util.List;
import java.util.function.Consumer;

// Android 8 tells nobody when a player goes away, so the game could stay quiet.
@RequiresApi(Build.VERSION_CODES.P)
public final class SpokenSound extends AudioManager.AudioPlaybackCallback {
    /** How much of the game's sound is left meanwhile: -14 dB, as Android itself lowers music under a spoken message. */
    public static final float GAME_VOLUME = 0.2f;

    // Android doesn't tell when the last player of all goes away. Only while something speaks.
    private static final long LOOK_AGAIN_MS = 2000;

    private final AudioManager manager;
    private final Handler handler;
    private final Consumer<Boolean> changed;
    private final Runnable lookAgain = this::look;
    private boolean speaking, stopped;

    /** {@code changed} hears every change on {@code handler}, and at once when something speaks already. */
    public SpokenSound(AudioManager manager, Handler handler, Consumer<Boolean> changed) {
        this.manager = manager;
        this.handler = handler;
        this.changed = changed;
        manager.registerAudioPlaybackCallback(this, handler);
        look();
    }

    /** On the handler's thread. Whoever listens hears that nothing speaks any more, and then nothing again. */
    public void stop() {
        manager.unregisterAudioPlaybackCallback(this);
        onPlaybackConfigChanged(Collections.emptyList());
        stopped = true;
    }

    private void look() {
        onPlaybackConfigChanged(manager.getActivePlaybackConfigurations());
    }

    @Override
    public void onPlaybackConfigChanged(List<AudioPlaybackConfiguration> playing) {
        if (stopped) return;
        boolean now = false;
        for (AudioPlaybackConfiguration player : playing) now |= isSpoken(player.getAudioAttributes().getUsage());
        handler.removeCallbacks(lookAgain);
        if (now) handler.postDelayed(lookAgain, LOOK_AGAIN_MS);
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

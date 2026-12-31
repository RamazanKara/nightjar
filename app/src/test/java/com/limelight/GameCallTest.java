/** What a call on this device does to the stream's sound and microphone, and what the stream says about it. */
package com.limelight;

import static org.junit.Assert.assertEquals;
import static org.junit.Assert.assertFalse;
import static org.junit.Assert.assertNotNull;
import static org.junit.Assert.assertNull;
import static org.junit.Assert.assertTrue;
import static org.robolectric.Shadows.shadowOf;

import android.app.Application;
import android.content.ComponentName;
import android.content.Intent;
import android.media.AudioAttributes;
import android.media.AudioManager;
import android.os.Looper;
import android.preference.PreferenceManager;
import android.text.Editable;
import android.text.TextWatcher;
import android.view.View;
import android.widget.TextView;

import com.limelight.binding.audio.AndroidAudioRenderer;
import com.limelight.binding.input.driver.UsbDriverService;
import com.limelight.nvstream.http.TestHosts;
import com.limelight.ui.StreamMenu;
import com.limelight.ui.StreamMenuHint;

import org.junit.After;
import org.junit.Before;
import org.junit.Test;
import org.junit.runner.RunWith;
import org.robolectric.Robolectric;
import org.robolectric.RobolectricTestRunner;
import org.robolectric.RuntimeEnvironment;
import org.robolectric.android.controller.ActivityController;
import org.robolectric.annotation.Config;
import org.robolectric.util.ReflectionHelpers;

import java.time.Duration;
import java.util.ArrayList;
import java.util.Arrays;
import java.util.List;

@RunWith(RobolectricTestRunner.class)
@Config(sdk = 29, application = Application.class,
        shadows = PcViewLifecycleTest.NoNativeMoonBridge.class,
        instrumentedPackages = "com.limelight.nvstream.jni")
public class GameCallTest {
    private final AudioManager audio = RuntimeEnvironment.getApplication().getSystemService(AudioManager.class);
    private final List<ActivityController<Game>> open = new ArrayList<>();

    /** Robolectric answers a binding without a binder, which Android never does: no controller service runs here. */
    @Before
    public void withoutControllerServices() {
        Application app = RuntimeEnvironment.getApplication();
        shadowOf(app).declareComponentUnbindable(new ComponentName(app, UsbDriverService.class));
        shadowOf(app).declareComponentUnbindable(
                new ComponentName("com.nvidia.blakepairing", "com.nvidia.blakepairing.AccessoryService"));
    }

    @After
    public void close() {
        audio.setMode(AudioManager.MODE_NORMAL);
        for (ActivityController<Game> controller : open) end(controller);
        PreferenceManager.getDefaultSharedPreferences(RuntimeEnvironment.getApplication()).edit().clear().commit();
    }

    /** The real stream screen through its onCreate, then as it is once the picture shows. */
    private Game stream() {
        Intent intent = new Intent(RuntimeEnvironment.getApplication(), Game.class)
                .putExtra(Game.EXTRA_HOST, "192.0.2.1")
                .putExtra(Game.EXTRA_UNIQUEID, "device")
                .putExtra(Game.EXTRA_PC_UUID, "pc")
                .putExtra(Game.EXTRA_APP_ID, 7);
        ActivityController<Game> controller = Robolectric.buildActivity(Game.class, intent).create();
        open.add(controller);
        Game game = controller.get();
        assertNotNull("the screen got as far as its connection", game.conn);
        // Without an H.264 decoder here the start ended in a dialog. A stream that shows its picture has none open.
        if (game.streamMenu != null) {
            game.streamMenu.dismiss();
            game.streamMenu = null;
        }
        game.connected = true;
        game.foreground = true;
        game.callNotice.refresh();
        return game;
    }

    private static void end(ActivityController<Game> controller) {
        controller.get().connected = false;
        if (!controller.get().isDestroyed()) controller.destroy();
    }

    private void mode(int mode, Game... streams) {
        audio.setMode(mode);
        for (Game game : streams) {
            ReflectionHelpers.callInstanceMethod(game.lifecycle, "onCallMode",
                    ReflectionHelpers.ClassParameter.from(int.class, mode));
        }
    }

    private static void assertPaused(boolean paused, Game game) {
        assertEquals("sound", paused, ReflectionHelpers.<Boolean>getField(game.lifecycle, "backgroundMuted"));
        assertEquals("microphone", paused, game.conn.isMicrophoneMuted());
    }

    private static View notice(Game game) {
        return game.findViewById(R.id.callNotice);
    }

    private static View keep(Game game) {
        return game.findViewById(R.id.callNoticeKeep);
    }

    @Test
    public void aCallPausesTheStreamAndSaysSoUntilItEnds() {
        Game game = stream();
        assertPaused(false, game);
        assertEquals(View.GONE, notice(game).getVisibility());

        mode(AudioManager.MODE_IN_COMMUNICATION, game);
        assertPaused(true, game);
        assertEquals(View.VISIBLE, notice(game).getVisibility());
        assertEquals(View.VISIBLE, keep(game).getVisibility());
        assertFalse("a controller's A goes to the game", keep(game).isFocusable());
        String said = game.getString(R.string.call_paused_stream);
        assertTrue(((TextView) game.findViewById(R.id.callNoticeText)).getText().toString().startsWith(said));
        assertTrue("the overlay's status line keeps it", game.messages.notes().contains(said));

        mode(AudioManager.MODE_NORMAL, game);
        assertPaused(false, game);
        assertEquals(View.GONE, notice(game).getVisibility());
        assertFalse(game.messages.notes().contains(said));
    }

    /** Without audio focus, which would pause the player's music: only the kinds of sound that play are looked at. */
    @Test
    public void theGameIsQuieterWhileTheAssistantOrNavigationSpeaks() {
        plays();
        Game game = stream();
        game.audioRenderer = new AndroidAudioRenderer(game, false);
        for (int speech : new int[] {AudioAttributes.USAGE_ASSISTANT, AudioAttributes.USAGE_ASSISTANCE_NAVIGATION_GUIDANCE}) {
            plays(AudioAttributes.USAGE_GAME, speech);
            assertEquals(0.2f, game.audioRenderer.getLocalVolume(), 0.001f);
            assertPaused(false, game);
            game.menuActions.setLocalStreamVolume(50);
            assertEquals("the slider counts meanwhile", 0.1f, game.audioRenderer.getLocalVolume(), 0.001f);
            game.menuActions.setLocalStreamVolume(100);
            plays(AudioAttributes.USAGE_GAME, AudioAttributes.USAGE_NOTIFICATION, AudioAttributes.USAGE_MEDIA);
            assertEquals("a tone and music change nothing", 1f, game.audioRenderer.getLocalVolume(), 0f);
        }
        assertTrue(game.messages.notes().contains(game.getString(R.string.spoken_over_stream)));
        assertNull("other apps' music plays on", shadowOf(audio).getLastAudioFocusRequest());
    }

    /** Android says nothing when the last player of all goes away, and a stream that ends takes the watch with it. */
    @Test
    public void theGameNeverStaysQuiet() {
        plays();
        Game game = stream();
        game.audioRenderer = new AndroidAudioRenderer(game, false);
        plays(AudioAttributes.USAGE_ASSISTANT);
        assertEquals(0.2f, game.audioRenderer.getLocalVolume(), 0.001f);
        shadowOf(audio).setActivePlaybackConfigurationsFor(new ArrayList<>(), false);
        shadowOf(Looper.getMainLooper()).idleFor(3, java.util.concurrent.TimeUnit.SECONDS);
        assertEquals(1f, game.audioRenderer.getLocalVolume(), 0f);

        plays(AudioAttributes.USAGE_ASSISTANT);
        assertEquals(0.2f, game.lifecycle.streamVolume(), 0.001f);
        game.streamConnection.stopConnection();
        assertEquals("whole again with the stream's end", 1f, game.lifecycle.streamVolume(), 0f);
        plays();
        plays(AudioAttributes.USAGE_ASSISTANT);
        assertEquals("nobody watches any more", 1f, game.lifecycle.streamVolume(), 0f);
    }

    @Test
    public void keepPlayingAlsoLeavesTheSoundUpUnderTheAssistant() {
        PreferenceManager.getDefaultSharedPreferences(RuntimeEnvironment.getApplication()).edit()
                .putString("list_during_calls", "keep").commit();
        Game game = stream();
        game.audioRenderer = new AndroidAudioRenderer(game, false);
        plays(AudioAttributes.USAGE_ASSISTANT);
        assertEquals(1f, game.audioRenderer.getLocalVolume(), 0f);
    }

    private void plays(int... usages) {
        List<AudioAttributes> players = new ArrayList<>();
        for (int usage : usages) players.add(new AudioAttributes.Builder().setUsage(usage).build());
        shadowOf(audio).setActivePlaybackConfigurationsFor(players, true);
        shadowOf(Looper.getMainLooper()).idle();
    }

    @Test
    public void keepPlayingStandsForThisCallOnly() {
        Game game = stream();
        mode(AudioManager.MODE_IN_COMMUNICATION, game);
        keep(game).performClick();
        assertPaused(false, game);
        assertEquals(View.GONE, notice(game).getVisibility());
        mode(AudioManager.MODE_IN_COMMUNICATION, game);
        assertPaused(false, game);

        mode(AudioManager.MODE_NORMAL, game);
        mode(AudioManager.MODE_IN_COMMUNICATION, game);
        assertPaused(true, game);
        assertEquals("the next call asks again", View.VISIBLE, notice(game).getVisibility());
    }

    @Test
    public void aPhoneCallAlwaysPauses() {
        PreferenceManager.getDefaultSharedPreferences(RuntimeEnvironment.getApplication()).edit()
                .putString("list_during_calls", "keep").commit();
        Game game = stream();
        mode(AudioManager.MODE_IN_COMMUNICATION, game);
        assertPaused(false, game);
        assertEquals("nothing is paused, so nothing is said", View.GONE, notice(game).getVisibility());

        mode(AudioManager.MODE_IN_CALL, game);
        assertPaused(true, game);
        assertEquals(View.VISIBLE, notice(game).getVisibility());
        assertEquals("no way around it", View.GONE, keep(game).getVisibility());
        game.lifecycle.keepPlayingDuringCall();
        assertPaused(true, game);
    }

    /** A phone call comes in during voice chat: what goes on after it is not taken for the call that was allowed. */
    @Test
    public void aPhoneCallEndsWhatKeepPlayingAllowed() {
        Game game = stream();
        mode(AudioManager.MODE_IN_COMMUNICATION, game);
        keep(game).performClick();
        mode(AudioManager.MODE_IN_CALL, game);
        assertPaused(true, game);
        mode(AudioManager.MODE_IN_COMMUNICATION, game);
        assertPaused(true, game);
        assertEquals("offered again", View.VISIBLE, keep(game).getVisibility());
        assertEquals(View.VISIBLE, notice(game).getVisibility());
    }

    /** The microphone button works during voice chat, but nothing of a phone call may reach the PC. */
    @Test
    public void aPhoneCallMutesTheMicrophoneTurnedOnDuringVoiceChat() {
        Game game = stream();
        mode(AudioManager.MODE_IN_COMMUNICATION, game);
        game.conn.setMicrophoneMuted(false);
        mode(AudioManager.MODE_IN_COMMUNICATION, game);
        assertFalse("the player's choice stands", game.conn.isMicrophoneMuted());

        mode(AudioManager.MODE_IN_CALL, game);
        assertPaused(true, game);
        mode(AudioManager.MODE_NORMAL, game);
        assertPaused(false, game);

        // Muted by the player before the call: turned on during it, it is on after it too.
        game.conn.setMicrophoneMuted(true);
        mode(AudioManager.MODE_IN_COMMUNICATION, game);
        game.conn.setMicrophoneMuted(false);
        mode(AudioManager.MODE_RINGTONE, game);
        mode(AudioManager.MODE_IN_CALL, game);
        assertPaused(true, game);
        mode(AudioManager.MODE_NORMAL, game);
        assertPaused(false, game);
    }

    /** Turned on during the call and off again: off is the player's choice, also for the stream after a reconnect. */
    @Test
    public void aMicrophoneThePlayerMutedDuringTheCallStaysMutedAfterIt() {
        Game game = stream();
        mode(AudioManager.MODE_IN_COMMUNICATION, game);
        assertFalse("the call's own mute ends with it", game.lifecycle.microphoneMutedForReconnect());
        game.conn.setMicrophoneMuted(false);
        game.conn.setMicrophoneMuted(true);
        assertTrue(game.lifecycle.microphoneMutedForReconnect());
        mode(AudioManager.MODE_IN_CALL, game);
        mode(AudioManager.MODE_NORMAL, game);
        assertTrue(game.conn.isMicrophoneMuted());

        // The next call mutes nothing, so it gives nothing back either.
        mode(AudioManager.MODE_IN_COMMUNICATION, game);
        mode(AudioManager.MODE_NORMAL, game);
        assertTrue(game.conn.isMicrophoneMuted());
    }

    @Test
    public void aReconnectWhileThePhoneRingsKeepsTheCallPaused() {
        Game replaced = stream();
        mode(AudioManager.MODE_IN_COMMUNICATION, replaced);
        mode(AudioManager.MODE_RINGTONE, replaced);
        Game successor = stream();
        end(open.get(0));
        assertPaused(true, successor);
        assertEquals(View.VISIBLE, keep(successor).getVisibility());
        mode(AudioManager.MODE_NORMAL, successor);
        assertPaused(false, successor);
    }

    @Test
    public void aRingingPhoneChangesNothingAboutTheCallThatIsOn() {
        Game game = stream();
        mode(AudioManager.MODE_RINGTONE, game);
        assertPaused(false, game);

        mode(AudioManager.MODE_IN_COMMUNICATION, game);
        mode(AudioManager.MODE_RINGTONE, game);
        assertPaused(true, game);
        assertEquals(View.VISIBLE, notice(game).getVisibility());

        keep(game).performClick();
        assertPaused(false, game);
        mode(AudioManager.MODE_RINGTONE, game);
        mode(AudioManager.MODE_IN_COMMUNICATION, game);
        assertPaused(false, game);
        assertEquals("declined: Keep playing stands", View.GONE, notice(game).getVisibility());

        mode(AudioManager.MODE_RINGTONE, game);
        mode(AudioManager.MODE_IN_CALL, game);
        assertPaused(true, game);
        mode(AudioManager.MODE_RINGTONE, game);
        mode(AudioManager.MODE_NORMAL, game);
        assertPaused(false, game);
    }

    /** The new screen starts before Android destroys the old one. */
    @Test
    public void keepPlayingOutlastsAReconnectInTheSameCall() {
        Game replaced = stream();
        mode(AudioManager.MODE_IN_COMMUNICATION, replaced);
        keep(replaced).performClick();
        Game successor = stream();
        end(open.get(0));
        assertPaused(false, successor);
        assertEquals(View.GONE, notice(successor).getVisibility());

        mode(AudioManager.MODE_NORMAL, successor);
        mode(AudioManager.MODE_IN_COMMUNICATION, successor);
        assertPaused(true, successor);
    }

    @Test
    public void aReconnectInAPausedCallStaysPausedAndSaysItAgain() {
        Game replaced = stream();
        mode(AudioManager.MODE_IN_COMMUNICATION, replaced);
        Game successor = stream();
        end(open.get(0));
        assertPaused(true, successor);
        assertEquals(View.VISIBLE, notice(successor).getVisibility());
        mode(AudioManager.MODE_NORMAL, successor);
        assertPaused(false, successor);
    }

    /** The call in which the player chose Keep playing ended while the stream was away. */
    @Test
    public void keepPlayingIsNotCarriedIntoAnotherCall() {
        Game replaced = stream();
        mode(AudioManager.MODE_IN_COMMUNICATION, replaced);
        keep(replaced).performClick();
        mode(AudioManager.MODE_NORMAL, replaced);
        mode(AudioManager.MODE_IN_COMMUNICATION, replaced);
        assertPaused(true, stream());

        // Nor from a stream that is gone.
        end(open.get(0));
        end(open.get(1));
        Game last = stream();
        assertPaused(true, last);
        keep(last).performClick();
        end(open.get(2));
        assertPaused(true, stream());
    }

    /** Answering the call often puts another app in front: the message waits for the player to come back. */
    @Test
    public void theMessageIsShownInFullOnceTheStreamIsInFront() {
        Game game = stream();
        game.foreground = false;
        mode(AudioManager.MODE_IN_COMMUNICATION, game);
        assertPaused(true, game);
        assertEquals(View.GONE, notice(game).getVisibility());
        game.foreground = true;
        game.callNotice.refresh();
        assertEquals(View.VISIBLE, notice(game).getVisibility());

        shadowOf(Looper.getMainLooper()).idleFor(Duration.ofMillis(StreamMenuHint.SHOW_MS + 1));
        assertEquals("read", View.GONE, notice(game).getVisibility());
        game.callNotice.refresh();
        assertEquals("not said twice", View.GONE, notice(game).getVisibility());
        assertTrue("still offered in the Control Center", game.callNotice.canKeep());
    }

    /** TalkBack hears of a text that changes on the screen only. */
    @Test
    public void theMessageGetsItsTextOnceItIsShown() {
        Game game = stream();
        List<Integer> shown = new ArrayList<>();
        ((TextView) game.findViewById(R.id.callNoticeText)).addTextChangedListener(new TextWatcher() {
            @Override public void beforeTextChanged(CharSequence text, int start, int count, int after) { }
            @Override public void onTextChanged(CharSequence text, int start, int before, int count) {
                shown.add(notice(game).getVisibility());
            }
            @Override public void afterTextChanged(Editable text) { }
        });
        mode(AudioManager.MODE_IN_COMMUNICATION, game);
        mode(AudioManager.MODE_IN_CALL, game);
        assertEquals(Arrays.asList(View.VISIBLE, View.VISIBLE), shown);
    }

    @Test
    public void nothingIsSaidWithoutSoundAndMicrophone() {
        PreferenceManager.getDefaultSharedPreferences(RuntimeEnvironment.getApplication()).edit()
                .putBoolean("checkbox_mute_audio", true).putBoolean("checkbox_enable_mic", false).commit();
        Game game = stream();
        mode(AudioManager.MODE_IN_COMMUNICATION, game);
        assertEquals(View.GONE, notice(game).getVisibility());
        assertFalse(game.callNotice.canKeep());
    }

    /** The way for a controller: Keep playing in the Control Center. */
    @Test
    public void theControlCenterTurnsBothOnAgain() {
        Game game = stream();
        ReflectionHelpers.setField(game.conn, "hostDetails", TestHosts.details("rubylight-serverinfo.xml"));
        mode(AudioManager.MODE_IN_COMMUNICATION, game);
        game.showStreamMenuFromController();
        StreamMenu menu = ReflectionHelpers.getField(game.menuActions, "streamMenuSheet");
        assertNotNull(menu);
        menu.reveal(StreamMenu.Item.KEEP_PLAYING).performClick();
        shadowOf(Looper.getMainLooper()).idle();
        game.windowFocusActions.runPending(true, android.os.SystemClock.uptimeMillis());
        assertNull("it closes the menu", ReflectionHelpers.getField(game.menuActions, "streamMenuSheet"));
        assertPaused(false, game);
    }
}

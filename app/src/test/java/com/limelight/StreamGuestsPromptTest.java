package com.limelight;

import static org.junit.Assert.assertEquals;
import static org.junit.Assert.assertFalse;
import static org.junit.Assert.assertNotNull;
import static org.junit.Assert.assertNull;
import static org.junit.Assert.assertTrue;

import android.app.Application;
import android.content.DialogInterface;
import android.widget.Button;

import androidx.appcompat.app.AlertDialog;

import com.limelight.nativeapi.NativeApiClient;
import com.limelight.nativeapi.NativeGuests;

import org.junit.Test;
import org.junit.runner.RunWith;
import org.robolectric.Robolectric;
import org.robolectric.RobolectricTestRunner;
import org.robolectric.annotation.Config;
import org.robolectric.shadows.ShadowLooper;
import org.robolectric.util.ReflectionHelpers;

import java.util.List;
import java.util.concurrent.CopyOnWriteArrayList;
import java.util.concurrent.CountDownLatch;
import java.util.concurrent.TimeUnit;
import java.util.concurrent.atomic.AtomicLong;

/** Focus and accidental-input protection on guest join prompts. */
@RunWith(RobolectricTestRunner.class)
@Config(sdk = 29, application = Application.class)
public class StreamGuestsPromptTest {
    private StreamGuests twoFriends(Game game, NativeApiClient api) {
        game.setTheme(androidx.appcompat.R.style.Theme_AppCompat);
        game.foreground = true;
        StreamGuests guests = new StreamGuests(game, api);
        ReflectionHelpers.setField(guests, "polling", new Thread());
        NativeGuests.Request one = new NativeGuests.Request(7, "One", 42);
        NativeGuests.Request two = new NativeGuests.Request(8, "Two", 42);
        NativeGuests list = new NativeGuests(true, -1, -1, "PC", NativeGuests.CONTROLLER,
                4, 1, -1, java.util.Collections.emptyList(), java.util.Arrays.asList(one, two));
        ReflectionHelpers.setField(guests, "latest", list);
        guests.askAbout(one);
        ShadowLooper.idleMainLooper();
        AlertDialog first = ReflectionHelpers.getField(guests, "prompt");
        first.cancel();
        ShadowLooper.idleMainLooper();
        assertFalse(first.isShowing());
        AlertDialog second = ReflectionHelpers.getField(guests, "prompt");
        assertNotNull(second);
        assertTrue(second.isShowing());
        assertEquals(Integer.valueOf(8), ReflectionHelpers.getField(guests, "promptFor"));
        return guests;
    }

    @Test
    public void closingTheFirstPromptImmediatelyAsksAboutTheNextFriend() {
        StreamGuests guests = twoFriends(Robolectric.buildActivity(Game.class).get(), null);
        AlertDialog second = ReflectionHelpers.getField(guests, "prompt");
        second.cancel();
        ShadowLooper.idleMainLooper();
        assertNull(ReflectionHelpers.getField(guests, "prompt"));
        guests.stop();
    }

    @Test
    public void aLateFailureForOneFriendDoesNotLoseTheNextQuestion() throws Exception {
        Game game = Robolectric.buildActivity(Game.class).get();
        NativeApiClient api = new NativeApiClient((host, op, arg) ->
                "{\"error\":{\"kind\":\"api\",\"message\":\"Gone\",\"http_status\":404,\"code\":\"not_found\"}}", null);
        StreamGuests guests = twoFriends(game, api);
        AlertDialog second = ReflectionHelpers.getField(guests, "prompt");
        java.util.Set<Integer> asked = ReflectionHelpers.getField(guests, "asked");
        // The answer for One fails after Two is already on screen.
        ReflectionHelpers.callInstanceMethod(guests, "act", ReflectionHelpers.ClassParameter.from(String.class, "approve"),
                ReflectionHelpers.ClassParameter.from(int.class, 7), ReflectionHelpers.ClassParameter.from(String.class, null));
        for (int i = 0; i < 200 && asked.contains(7); i++) {
            ShadowLooper.idleMainLooper();
            if (asked.contains(7)) Thread.sleep(10);
        }
        assertFalse(asked.contains(7));
        assertTrue(second.isShowing());
        assertEquals(second, game.streamMenu);
        // If a different dialog does displace Two, the next list can ask about Two again.
        game.menuActions.showStreamDialog(new AlertDialog.Builder(game).setMessage("Menu").create());
        ShadowLooper.idleMainLooper();
        assertFalse(asked.contains(8));
        NativeGuests read = ReflectionHelpers.getField(guests, "latest");
        assertTrue(StreamGuests.toAsk(read, asked).contains(read.waiting.get(1)));
        guests.stop();
        game.streamMenu.dismiss();
    }

    @Test
    public void promptFocusesDenyFirstAndIgnoresClicksDuringInitialSecond() throws Exception {
        Game game = Robolectric.buildActivity(Game.class).get();
        game.setTheme(androidx.appcompat.R.style.Theme_AppCompat);
        List<String> requests = new CopyOnWriteArrayList<>();
        CountDownLatch sent = new CountDownLatch(1);
        NativeApiClient api = new NativeApiClient((host, op, arg) -> {
            requests.add(op + ":" + arg);
            sent.countDown();
            return "{\"ok\":{\"manage\":true,\"self_id\":1,\"self_name\":\"Host\","
                    + "\"permission\":1,\"max_permission\":4,\"keyboard_mouse\":-1,"
                    + "\"guests\":[],\"waiting\":[]}}";
        }, null);
        StreamGuests guests = new StreamGuests(game, api);
        AtomicLong nowMs = new AtomicLong(5_000L);
        guests.clock = nowMs::get;

        guests.askAbout(new NativeGuests.Request(7, "GuestPad", 42));
        ShadowLooper.idleMainLooper();

        AlertDialog dialog = ReflectionHelpers.getField(guests, "prompt");
        assertNotNull(dialog);
        assertTrue(dialog.isShowing());

        Button approve = dialog.getButton(DialogInterface.BUTTON_POSITIVE);
        Button deny = dialog.getButton(DialogInterface.BUTTON_NEGATIVE);
        assertNotNull(approve);
        assertNotNull(deny);
        assertTrue("Deny must hold initial focus", deny.hasFocus());
        assertFalse(approve.hasFocus());

        // Accidental button presses within the first second must keep the dialog open.
        approve.performClick();
        ShadowLooper.idleMainLooper();
        assertTrue(dialog.isShowing());
        assertEquals(Integer.valueOf(7), ReflectionHelpers.getField(guests, "promptFor"));
        assertTrue(requests.isEmpty());

        nowMs.set(5_999L);
        deny.performClick();
        ShadowLooper.idleMainLooper();
        assertTrue(dialog.isShowing());
        assertEquals(Integer.valueOf(7), ReflectionHelpers.getField(guests, "promptFor"));
        assertTrue(requests.isEmpty());

        // Once the guard window has elapsed, Deny dismisses and sends the deny action.
        nowMs.set(6_000L);
        deny.performClick();
        ShadowLooper.idleMainLooper();
        assertFalse(dialog.isShowing());
        assertNull(ReflectionHelpers.getField(guests, "prompt"));
        assertTrue(sent.await(3, TimeUnit.SECONDS));
        assertEquals(1, requests.size());
        assertTrue(requests.get(0).contains("deny"));
    }

    /** Stream warnings are off by default. The answer to the player's own press is no warning. */
    @Test
    public void aRefusedAnswerSaysWhyWithStreamWarningsOff() throws Exception {
        Game game = Robolectric.buildActivity(Game.class).get();
        game.setTheme(androidx.appcompat.R.style.Theme_AppCompat);
        game.foreground = true;
        game.prefConfig = new com.limelight.preferences.PreferenceConfiguration();
        game.prefConfig.disableWarnings = true;
        CountDownLatch asked = new CountDownLatch(1);
        NativeApiClient api = new NativeApiClient((host, op, arg) -> {
            asked.countDown();
            return "{\"error\":{\"kind\":\"api\",\"message\":\"That guest or request is no longer there.\","
                    + "\"http_status\":404,\"code\":\"not_found\"}}";
        }, null);
        StreamGuests guests = new StreamGuests(game, api);
        ReflectionHelpers.callInstanceMethod(guests, "act", ReflectionHelpers.ClassParameter.from(String.class, "approve"),
                ReflectionHelpers.ClassParameter.from(int.class, 7), ReflectionHelpers.ClassParameter.from(String.class, null));
        assertTrue(asked.await(3, TimeUnit.SECONDS));
        AlertDialog said = null;
        for (int i = 0; i < 200 && said == null; i++) {
            ShadowLooper.idleMainLooper();
            said = (AlertDialog) org.robolectric.shadows.ShadowDialog.getLatestDialog();
            if (said == null) Thread.sleep(10);
        }
        assertNotNull("said on screen", said);
        assertEquals(game.getString(R.string.guests_failed) + ": " + game.getString(R.string.guests_failed_gone),
                String.valueOf(said.<android.widget.TextView>findViewById(android.R.id.message).getText()));
    }
}

package com.limelight.nativeapi;

import static org.junit.Assert.assertEquals;
import static org.junit.Assert.assertFalse;
import static org.junit.Assert.assertNull;
import static org.junit.Assert.assertTrue;

import com.limelight.R;
import com.limelight.nvstream.jni.Json;

import org.junit.Test;

/** GET /session/guests as the host answers it, and the endings that stop a guest's recovery. */
// org.json is only stubbed in android.jar: Robolectric supplies the real one, as for NativeCoopTest.
public class NativeGuestsTest {
    static final String FIXTURE = "{\"policy\":\"ask\",\"default_permission\":\"controller\",\"manage\":true,\"you\":null,"
            + "\"owner\":\"Living room PC\",\"max_guests\":4,\"version\":7,\"keyboard_mouse\":2,"
            + "\"guests\":[{\"id\":2,\"name\":\"Phone\",\"permission\":\"controller-keyboard-mouse\",\"streaming\":true,\"since\":10,\"expires\":null}],"
            + "\"waiting\":[{\"id\":3,\"name\":\"Tablet\",\"seconds_left\":40}]}";

    @Test
    public void readsTheHostsShape() {
        NativeGuests read = NativeGuests.parse(Json.parseObject(FIXTURE));
        assertTrue(read.manage);
        assertEquals(-1, read.you);
        assertEquals("Living room PC", read.owner);
        assertEquals(2, read.keyboardMouse);
        assertEquals(NativeGuests.KEYBOARD_MOUSE, read.guests.get(0).permission);
        assertTrue(read.guests.get(0).streaming);
        assertEquals("Tablet", read.waiting.get(0).name);
        assertEquals(40, read.waiting.get(0).secondsLeft);
    }

    @Test
    public void aSparseAnswerReadsAsNobody() {
        NativeGuests read = NativeGuests.parse(Json.parseObject("{\"policy\":\"allow\",\"owner\":null}"));
        assertFalse(read.manage);
        assertNull(read.owner);
        assertEquals(-1, read.keyboardMouse);
        assertEquals(-1, read.asking);
        assertEquals(3, NativeGuests.parse(Json.parseObject("{\"asking\":3}")).asking);
        assertTrue(read.guests.isEmpty() && read.waiting.isEmpty());
        assertEquals(NativeGuests.CONTROLLER, read.defaultPermission);
    }

    @Test
    public void theHostsEndingsStopRecoveryAndOthersDoNot() {
        assertTrue(NativeGuests.ended("The player removed you from the game"));
        assertTrue(NativeGuests.ended(" The game you joined ended"));
        assertTrue(NativeGuests.ended("Your time as a guest in this game ended"));
        assertTrue(NativeGuests.ended("The player does not let you join this game"));
        assertFalse(NativeGuests.ended("Encoder failed"));
        assertFalse(NativeGuests.ended(""));
        assertFalse(NativeGuests.ended(null));
    }

    @Test
    public void everyWordOfThePcToAGuestHasATextHere() {
        assertEquals(R.string.guest_denied, NativeGuests.noticeText("The player did not let you join"));
        assertEquals(R.string.guest_unanswered, NativeGuests.noticeText("Nobody answered your request to join"));
        assertEquals(R.string.guest_full, NativeGuests.noticeText("This game has as many guests as it takes"));
        assertEquals(R.string.guest_game_ended, NativeGuests.noticeText("The game ended before you could join"));
        assertEquals(R.string.guest_game_ended, NativeGuests.noticeText("The game you joined ended"));
        assertEquals(R.string.guest_blocked, NativeGuests.noticeText("The player does not let you join this game"));
        assertEquals(R.string.guest_removed, NativeGuests.noticeText("The player removed you from the game"));
        assertEquals(R.string.guest_time_ended, NativeGuests.noticeText("Your time as a guest in this game ended"));
        assertEquals(R.string.guest_nothing_to_join,
                NativeGuests.noticeText("You can only join a game someone is playing on this PC"));
        assertEquals(R.string.guest_leave_first,
                NativeGuests.noticeText("You are playing as a guest on this PC. Leave the game first."));
        assertEquals(0, NativeGuests.noticeText("Device disabled"));
        assertEquals(0, NativeGuests.noticeText(null));
    }

    @Test
    public void aGuestDoesNotGetInstructionsToChangeThePairing() {
        for (String code : new String[]{"permission_required", "host_control_required"}) {
            NativeApiException refusal = new NativeApiException(NativeApiException.Kind.API,
                    "This action is unavailable while you play as a guest.", 403, code, null, 0);
            assertEquals(R.string.session_error_guest_action, SessionErrorText.known(refusal));
        }
        NativeApiException ordinary = new NativeApiException(NativeApiException.Kind.API,
                "Turn on Host control.", 403, "host_control_required", null, 0);
        assertEquals(R.string.native_error_host_control, SessionErrorText.known(ordinary));
    }
}

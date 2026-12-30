package com.limelight;

import static org.junit.Assert.assertEquals;
import static org.junit.Assert.assertFalse;
import static org.junit.Assert.assertTrue;

import com.limelight.nativeapi.NativeGuests;

import org.junit.Test;

import java.util.Arrays;
import java.util.Collections;
import java.util.HashSet;
import java.util.List;

/** Which joins the device playing is asked about, and what it may change for each guest. */
public class StreamGuestsTest {
    private static NativeGuests guests(boolean manage, int keyboardMouse, List<NativeGuests.Guest> guests,
            List<NativeGuests.Request> waiting) {
        return new NativeGuests(manage, -1, -1, "PC", NativeGuests.CONTROLLER, 4, 1, keyboardMouse, guests, waiting);
    }

    private static final NativeGuests.Request TABLET = new NativeGuests.Request(3, "Tablet", 40);
    private static final NativeGuests.Request TV = new NativeGuests.Request(4, "TV", 44);
    private static final List<NativeGuests.Guest> NONE = Collections.emptyList();

    @Test
    public void onlyTheManagerIsAskedAndEachRequestOnce() {
        NativeGuests read = guests(true, -1, NONE, Arrays.asList(TABLET, TV));
        assertEquals(Arrays.asList(TABLET, TV), StreamGuests.toAsk(read, new HashSet<>()));
        assertEquals(Collections.singletonList(TV), StreamGuests.toAsk(read, new HashSet<>(Collections.singleton(3))));
        assertTrue(StreamGuests.toAsk(guests(false, -1, NONE, Collections.singletonList(TABLET)), new HashSet<>()).isEmpty());
        assertTrue(StreamGuests.toAsk(null, new HashSet<>()).isEmpty());
    }

    @Test
    public void aPromptClosesOnceTheHostStopsWaiting() {
        NativeGuests waiting = guests(true, -1, NONE, Collections.singletonList(TABLET));
        assertFalse(StreamGuests.stale(waiting, 3));
        assertTrue(StreamGuests.stale(guests(true, -1, NONE, Collections.emptyList()), 3));
        assertTrue(StreamGuests.stale(guests(false, -1, NONE, Collections.singletonList(TABLET)), 3));
        assertFalse(StreamGuests.stale(waiting, -1));
    }

    @Test
    public void aWaitingRequestStaysAnswerableFromTheGuestsMenuWhileNobodyHasJoined() {
        // The prompt was closed with Back: the menu lists the request instead of "Nobody has joined".
        NativeGuests read = guests(true, -1, NONE, Collections.singletonList(TABLET));
        assertEquals(Collections.singletonList(TABLET), StreamGuests.answerable(read));
        assertTrue(StreamGuests.answerable(guests(false, -1, NONE, Collections.singletonList(TABLET))).isEmpty());
        assertTrue(StreamGuests.answerable(null).isEmpty());
        // A failed Let in or Deny asks again; a failed kick does not.
        assertTrue(StreamGuests.answers("approve"));
        assertTrue(StreamGuests.answers("deny"));
        assertFalse(StreamGuests.answers("kick"));
    }

    @Test
    public void repeatedJoinChangesLeaveTimeToAnswerAfterTheInputGuard() {
        for (long delay : new long[] {0, 30_000}) {
            for (int i = 0; i < 50; i++) {
                assertEquals(2_000 - i * 2, StreamGuests.waitMs(true, i * 2, delay));
            }
            assertEquals(1_000, StreamGuests.waitMs(true, StreamGuests.JOIN_PROMPT_INPUT_GUARD_MS, delay));
            assertEquals(1, StreamGuests.waitMs(true, 1_999, delay));
            assertEquals(0, StreamGuests.waitMs(true, 2_000, delay));
            assertEquals(0, StreamGuests.waitMs(true, 60_000, delay));
        }
        assertEquals(-1, StreamGuests.waitMs(false, 60_000, 0));
        assertEquals(1_500, StreamGuests.waitMs(false, 500, 2_000));
    }

    @Test
    public void onlyANegotiatedQuietStreamCanWaitForAChange() {
        NativeGuests quiet = new NativeGuests(true, -1, -1, "PC", NativeGuests.CONTROLLER,
                4, 1, -1, NONE, Collections.emptyList(), true);
        assertEquals(0, StreamGuests.nextPollMs(quiet, true));
        assertEquals(2_000, StreamGuests.nextPollMs(quiet, false));
        assertEquals(30_000, StreamGuests.nextPollMs(guests(true, -1, NONE, Arrays.asList(TABLET, TV)), true));
        assertEquals(StreamGuests.IDLE_POLL_MS, StreamGuests.nextPollMs(null, true));
    }

    @Test
    public void theManagerLooksOftenAndEveryoneElseRarely() {
        assertEquals(NativeGuests.POLL_MS, StreamGuests.nextPollMs(guests(true, -1, NONE, Collections.emptyList()), false));
        assertEquals(StreamGuests.IDLE_POLL_MS, StreamGuests.nextPollMs(guests(false, -1, NONE, Collections.emptyList()), false));
        assertEquals(StreamGuests.IDLE_POLL_MS, StreamGuests.nextPollMs(null, false));
    }

    @Test
    public void aGuestOffersTheOtherPermissionsTheKeyboardWhenItMayHaveItKickAndBlock() {
        NativeGuests.Guest pad = new NativeGuests.Guest(2, "Phone", NativeGuests.CONTROLLER, true);
        assertEquals(Arrays.asList(StreamGuests.Change.VIEW, StreamGuests.Change.KEYBOARD_MOUSE, StreamGuests.Change.KICK,
                StreamGuests.Change.BLOCK), StreamGuests.changes(guests(true, -1, Collections.singletonList(pad), Collections.emptyList()), pad));
        NativeGuests.Guest typing = new NativeGuests.Guest(2, "Phone", NativeGuests.KEYBOARD_MOUSE, true);
        assertTrue(StreamGuests.changes(guests(true, -1, Collections.singletonList(typing), Collections.emptyList()), typing)
                .contains(StreamGuests.Change.GIVE_KEYBOARD));
        assertTrue(StreamGuests.changes(guests(true, 2, Collections.singletonList(typing), Collections.emptyList()), typing)
                .contains(StreamGuests.Change.TAKE_KEYBOARD));
        NativeGuests.Guest away = new NativeGuests.Guest(2, "Phone", NativeGuests.KEYBOARD_MOUSE, false);
        List<StreamGuests.Change> awayChanges = StreamGuests.changes(guests(true, -1, Collections.singletonList(away), Collections.emptyList()), away);
        assertFalse(awayChanges.contains(StreamGuests.Change.GIVE_KEYBOARD));
        assertFalse(awayChanges.contains(StreamGuests.Change.TAKE_KEYBOARD));
    }
}

package com.limelight.ui;

import android.app.Activity;
import android.app.Application;
import android.content.Context;
import android.widget.Toast;

import com.limelight.computers.HostNotices;

import org.junit.Test;
import org.junit.runner.RunWith;
import org.robolectric.Robolectric;
import org.robolectric.RobolectricTestRunner;
import org.robolectric.RuntimeEnvironment;
import org.robolectric.annotation.Config;
import org.robolectric.shadows.ShadowToast;

import java.time.Duration;
import java.util.Arrays;

import static org.junit.Assert.*;
import static org.robolectric.Shadows.shadowOf;

@RunWith(RobolectricTestRunner.class)
@Config(sdk = 29, application = Application.class)
public class StreamMessagesTest {
    private final Context context = RuntimeEnvironment.getApplication();

    @Test
    public void messagesAboveTheControlsReplaceAndExpireWithoutAndroidToasts() {
        StreamMessages messages = new StreamMessages(context);
        android.widget.FrameLayout root = new android.widget.FrameLayout(context);
        messages.setTopNotices(root);
        messages.alert("First", Toast.LENGTH_LONG);
        messages.alert("Second", Toast.LENGTH_SHORT);
        shadowOf(android.os.Looper.getMainLooper()).idle();
        assertEquals(0, ShadowToast.shownToastCount());
        assertEquals(1, root.getChildCount());
        assertEquals("Second", ((android.widget.TextView) root.getChildAt(0)).getText().toString());
        shadowOf(android.os.Looper.getMainLooper()).idleFor(Duration.ofMillis(StreamMessages.LONG_MS));
        assertEquals(0, root.getChildCount());
        messages.setTopNotices(null);
        messages.alert("Normal", Toast.LENGTH_SHORT);
        assertEquals("Normal", ShadowToast.getTextOfLatestToast());
    }

    @Test
    public void aFinalMessageOutlivesTheLowerControls() {
        StreamMessages messages = new StreamMessages(context);
        android.widget.FrameLayout root = new android.widget.FrameLayout(context);
        messages.setTopNotices(root);
        messages.alert("Connection lost", Toast.LENGTH_SHORT);
        messages.alertForce("Connection lost", Toast.LENGTH_LONG);
        messages.dropWaiting();
        shadowOf(android.os.Looper.getMainLooper()).idle();
        assertEquals(0, root.getChildCount());
        assertEquals("Connection lost", ShadowToast.getTextOfLatestToast());
        assertEquals("said once, not again for the same screen closing", 1, ShadowToast.shownToastCount());
    }

    /** Shown a moment before the stream closed, by code that did not know it was the last word. */
    @Test
    public void aMessageStillShowingAboveTheControlsStaysWhenTheStreamCloses() {
        StreamMessages messages = new StreamMessages(context);
        android.widget.FrameLayout root = new android.widget.FrameLayout(context);
        messages.setTopNotices(root);
        messages.alert("Not sent, the stream ended", Toast.LENGTH_LONG);
        messages.follow("Waits for its turn");
        shadowOf(android.os.Looper.getMainLooper()).idle();
        assertEquals(0, ShadowToast.shownToastCount());
        messages.dropWaiting();
        shadowOf(android.os.Looper.getMainLooper()).idle();
        assertEquals(0, root.getChildCount());
        assertEquals(1, ShadowToast.shownToastCount());
        assertEquals("Not sent, the stream ended", ShadowToast.getTextOfLatestToast());
    }

    // What a stream start used to queue as one toast after another.
    private static void start(StreamMessages messages) {
        messages.notice("pc", HostNotices.Notice.HDR_UNAVAILABLE, "This screen can’t show HDR, so the stream is in SDR.");
        messages.notice("pc", HostNotices.Notice.CODEC_UNAVAILABLE, "This device can’t play AV1, so the stream uses another codec.");
        messages.note("External display: frames are shown as soon as they arrive.");
        messages.countedNotice("This PC has no virtual display, so it streams its own screen.");
        messages.notice("pc", HostNotices.Notice.AUTOMATIC_QUALITY_UNAVAILABLE, "Automatic quality is off.");
    }

    @Test
    public void aFollowingNoticeCountsOnlyWhenItsTurnArrivesAfterTheLastAlert() {
        StreamMessages messages = new StreamMessages(context);
        int[] deliveries = {0};
        messages.alert("Metered", Toast.LENGTH_LONG);
        messages.follow("PyroWave → HEVC", () -> deliveries[0]++);
        shadowOf(android.os.Looper.getMainLooper()).idleFor(Duration.ofMillis(500));
        messages.alert("Input blocked", Toast.LENGTH_LONG);
        shadowOf(android.os.Looper.getMainLooper()).idleFor(Duration.ofMillis(StreamMessages.LONG_MS - 400));
        assertEquals(0, deliveries[0]);
        shadowOf(android.os.Looper.getMainLooper()).idleFor(Duration.ofMillis(500));
        assertEquals(1, deliveries[0]);
    }

    @Test
    public void aStreamStartShowsOneMessageAndTheRestWaitInTheStatusLine() {
        StreamMessages messages = new StreamMessages(context);
        start(messages);
        assertEquals("One message instead of a queue", 1, ShadowToast.shownToastCount());
        assertEquals("This screen can’t show HDR, so the stream is in SDR.", ShadowToast.getTextOfLatestToast());
        assertEquals(Arrays.asList("This screen can’t show HDR, so the stream is in SDR.",
                "This device can’t play AV1, so the stream uses another codec.",
                "External display: frames are shown as soon as they arrive.",
                "This PC has no virtual display, so it streams its own screen.",
                "Automatic quality is off."), messages.notes());
        // Facts that did not show are not marked for the PC: the next streams say them, one each.
        assertFalse(HostNotices.claim(context, "pc", HostNotices.Notice.HDR_UNAVAILABLE));

        StreamMessages next = new StreamMessages(context);
        start(next);
        assertEquals(2, ShadowToast.shownToastCount());
        assertEquals("This device can’t play AV1, so the stream uses another codec.", ShadowToast.getTextOfLatestToast());
    }

    @Test
    public void somethingToActOnReplacesAFactAndShowsOnce() {
        StreamMessages messages = new StreamMessages(context);
        messages.notice("pc", HostNotices.Notice.HDR_UNAVAILABLE, "No HDR.");
        Toast fact = ShadowToast.getLatestToast();
        messages.alert("The PC blocks input from this device.", Toast.LENGTH_LONG);
        assertTrue("The fact makes room", shadowOf(fact).isCancelled());
        assertEquals("The PC blocks input from this device.", ShadowToast.getTextOfLatestToast());
        messages.alert("The PC blocks input from this device.", Toast.LENGTH_LONG);
        assertEquals("The same message does not repeat while it shows", 2, ShadowToast.shownToastCount());
        // While it shows, a new fact waits for a later stream; afterwards one may show.
        messages.notice("pc", HostNotices.Notice.CODEC_UNAVAILABLE, "No AV1.");
        assertEquals(2, ShadowToast.shownToastCount());
        shadowOf(android.os.Looper.getMainLooper()).idleFor(Duration.ofMillis(StreamMessages.LONG_MS + 1));
        assertFalse(messages.showing());
        messages.notice("pc", HostNotices.Notice.CODEC_UNAVAILABLE, "No AV1.");
        assertEquals(3, ShadowToast.shownToastCount());
        messages.alert("The PC blocks input from this device.", Toast.LENGTH_SHORT);
        assertEquals("The same alert stays quiet through its cooldown after expiring", 3, ShadowToast.shownToastCount());
        shadowOf(android.os.Looper.getMainLooper()).idleFor(Duration.ofMillis(StreamMessages.ALERT_COOLDOWN_MS));
        messages.alert("The PC blocks input from this device.", Toast.LENGTH_SHORT);
        assertEquals("After the cooldown a message may show again", 4, ShadowToast.shownToastCount());
    }

    @Test
    public void theSameAlertIsNotRepeatedEveryFewSecondsButADifferentOneShows() {
        StreamMessages messages = new StreamMessages(context);
        messages.alert("The bitrate is busy.", Toast.LENGTH_SHORT);
        assertEquals(1, ShadowToast.shownToastCount());
        shadowOf(android.os.Looper.getMainLooper()).idleFor(Duration.ofMillis(StreamMessages.SHORT_MS + 1));
        assertFalse(messages.showing());
        // A retry a few seconds later: same text, no new toast.
        messages.alert("The bitrate is busy.", Toast.LENGTH_SHORT);
        assertEquals("Same text in the cooldown does not re-toast", 1, ShadowToast.shownToastCount());
        // A different text is unaffected by the first one's cooldown.
        messages.alert("The PC could not set the bitrate.", Toast.LENGTH_LONG);
        assertEquals(2, ShadowToast.shownToastCount());
        assertEquals("The PC could not set the bitrate.", ShadowToast.getTextOfLatestToast());
        // Once the first text's cooldown passes it may show again.
        shadowOf(android.os.Looper.getMainLooper()).idleFor(Duration.ofMillis(StreamMessages.ALERT_COOLDOWN_MS));
        messages.alert("The bitrate is busy.", Toast.LENGTH_SHORT);
        assertEquals(3, ShadowToast.shownToastCount());
        assertEquals("The bitrate is busy.", ShadowToast.getTextOfLatestToast());
    }

    /** Why input does nothing shows even while another message does: after it, not instead of it. */
    @Test
    public void aFollowingMessageShowsAfterTheCurrentOneWithoutHidingIt() {
        StreamMessages messages = new StreamMessages(context);
        messages.alert("This connection is metered.", Toast.LENGTH_LONG);
        Toast metered = ShadowToast.getLatestToast();
        messages.follow("Controllers is Off in Settings, so no controller reaches the PC.");
        assertEquals("Shown, not dropped to the status line", 2, ShadowToast.shownToastCount());
        assertEquals("Controllers is Off in Settings, so no controller reaches the PC.", ShadowToast.getTextOfLatestToast());
        assertFalse("The message before it stays", shadowOf(metered).isCancelled());
        assertTrue(messages.notes().contains("Controllers is Off in Settings, so no controller reaches the PC."));
        messages.follow("Controllers is Off in Settings, so no controller reaches the PC.");
        assertEquals("The same message does not repeat while it shows", 2, ShadowToast.shownToastCount());
        // It counts as showing until both have had their time.
        shadowOf(android.os.Looper.getMainLooper()).idleFor(Duration.ofMillis(StreamMessages.LONG_MS + 1));
        assertTrue(messages.showing());
        Toast following = ShadowToast.getLatestToast();
        messages.alert("The PC blocks input from this device.", Toast.LENGTH_LONG);
        assertTrue("Something to act on replaces both", shadowOf(metered).isCancelled() && shadowOf(following).isCancelled());
        assertEquals("The following one, cut short, comes again after it", 4, ShadowToast.shownToastCount());
        assertEquals("Controllers is Off in Settings, so no controller reaches the PC.", ShadowToast.getTextOfLatestToast());
        shadowOf(android.os.Looper.getMainLooper()).idleFor(Duration.ofMillis(2 * StreamMessages.LONG_MS + 1));
        assertFalse(messages.showing());
        messages.follow("Controllers is Off in Settings, so no controller reaches the PC.");
        assertEquals("With nothing showing it shows at once", 5, ShadowToast.shownToastCount());
    }

    /**
     * The device check of #125: the Controllers Off notice showed at once, and the update notice that
     * came 0.4 s later replaced it, so it was never read. It comes again after the update notice.
     */
    @Test
    public void anUpdateNoticeRightAfterTheControllersOffNoticeDoesNotHideIt() {
        StreamMessages messages = new StreamMessages(context);
        String off = "Controllers is Off in Settings, so no controller reaches the PC.";
        String update = "Rubylight 6.1.0 is available. Update it in Rubylight’s Maintenance tab.";
        messages.follow(off);
        Toast first = ShadowToast.getLatestToast();
        assertEquals("Shown at once with nothing else up", 1, ShadowToast.shownToastCount());
        shadowOf(android.os.Looper.getMainLooper()).idleFor(Duration.ofMillis(400));
        messages.alert(update, Toast.LENGTH_LONG);
        assertTrue(shadowOf(first).isCancelled());
        assertEquals("The update notice, then the Off notice again", 3, ShadowToast.shownToastCount());
        assertTrue(ShadowToast.showedToast(update));
        assertEquals(off, ShadowToast.getTextOfLatestToast());
        assertFalse("The Off notice is not cut off", shadowOf(ShadowToast.getLatestToast()).isCancelled());
        // Both have their whole time: the Off notice is still up after the update notice's.
        shadowOf(android.os.Looper.getMainLooper()).idleFor(Duration.ofMillis(StreamMessages.LONG_MS + 1));
        assertTrue(messages.showing());
        shadowOf(android.os.Looper.getMainLooper()).idleFor(Duration.ofMillis(StreamMessages.LONG_MS));
        assertFalse(messages.showing());
    }

    /** A message that replaces one waiting to follow is followed by it: a notice said once is never lost. */
    @Test
    public void aFollowingMessageNotShownYetComesAfterTheOneThatReplacesIt() {
        StreamMessages messages = new StreamMessages(context);
        messages.alert("This connection is metered.", Toast.LENGTH_LONG);
        messages.follow("Controllers is Off.");
        Toast waiting = ShadowToast.getLatestToast();
        messages.alert("The PC blocks input from this device.", Toast.LENGTH_LONG);
        assertTrue(shadowOf(waiting).isCancelled());
        assertEquals("Handed on after the new message", 4, ShadowToast.shownToastCount());
        assertEquals("Controllers is Off.", ShadowToast.getTextOfLatestToast());
        assertTrue(messages.showing());

        // One that already had its whole time is not shown again.
        shadowOf(android.os.Looper.getMainLooper()).idleFor(Duration.ofMillis(2 * StreamMessages.LONG_MS + 1));
        messages.alert("Microphone muted.", Toast.LENGTH_LONG);
        assertEquals(5, ShadowToast.shownToastCount());
        assertEquals("Microphone muted.", ShadowToast.getTextOfLatestToast());
    }

    /** Leaving the stream drops what waits for its turn, and keeps what shows. */
    @Test
    public void leavingTheStreamDropsWaitingMessages() {
        StreamMessages messages = new StreamMessages(context);
        messages.alert("The stream ended.", Toast.LENGTH_LONG);
        Toast last = ShadowToast.getLatestToast();
        messages.follow("Controllers is Off.");
        Toast waiting = ShadowToast.getLatestToast();
        messages.dropWaiting();
        assertTrue("it would show over the screen after the stream", shadowOf(waiting).isCancelled());
        assertFalse("the stream's last word keeps its time", shadowOf(last).isCancelled());
        assertTrue(messages.showing());
        messages.follow("Controllers is Off.");
        assertEquals("After dropping it, it can be handed again", 3, ShadowToast.shownToastCount());
    }

    /** A stream-ending alert forced past the cooldown shows even when the same text showed moments before. */
    @Test
    public void aForcedAlertShowsInsideTheCooldown() {
        StreamMessages messages = new StreamMessages(context);
        messages.alert("Connection lost.", Toast.LENGTH_SHORT);
        assertEquals(1, ShadowToast.shownToastCount());
        shadowOf(android.os.Looper.getMainLooper()).idleFor(Duration.ofMillis(StreamMessages.SHORT_MS + 1));
        assertFalse(messages.showing());
        messages.alert("Connection lost.", Toast.LENGTH_SHORT);
        assertEquals("The routine alert stays quiet in the cooldown", 1, ShadowToast.shownToastCount());
        messages.alertForce("Connection lost.", Toast.LENGTH_LONG);
        assertEquals("A forced alert bypasses the cooldown", 2, ShadowToast.shownToastCount());
        assertEquals("Connection lost.", ShadowToast.getTextOfLatestToast());
    }

    /** Two streams up at once (dual screen): each activity resolves to its own stream's messages. */
    @Test
    public void activeForKeysByActivityNotJustTheApp() {
        Activity firstActivity = Robolectric.buildActivity(Activity.class).create().get();
        Activity secondActivity = Robolectric.buildActivity(Activity.class).create().get();
        StreamMessages first = new StreamMessages(firstActivity);
        StreamMessages second = new StreamMessages(secondActivity);
        try {
            assertSame(first, StreamMessages.activeFor(firstActivity));
            assertSame(second, StreamMessages.activeFor(secondActivity));
            first.dropWaiting();
            assertNotSame("A dropped stream no longer resolves by its activity",
                    first, StreamMessages.activeFor(firstActivity));
            assertSame(second, StreamMessages.activeFor(secondActivity));
        } finally {
            first.dropWaiting();
            second.dropWaiting();
        }
    }

    @Test
    public void factsAppearOnceInTheStatusLine() {
        StreamMessages messages = new StreamMessages(context);
        messages.note("A");
        messages.note("A");
        messages.note("");
        messages.note(null);
        assertEquals(Arrays.asList("A"), messages.notes());
    }

    @Test
    public void aKeyedStatusIsReplacedByItsKeyAndRemovedWhenItClears() {
        StreamMessages messages = new StreamMessages(context);
        messages.note("External display: frames are shown as soon as they arrive.");
        assertTrue(messages.status("refresh", "Screen stays at 60 Hz."));
        assertFalse("The same text is not a change", messages.status("refresh", "Screen stays at 60 Hz."));
        assertTrue(messages.status("hdr", "HDR was asked for, but the PC reports SDR."));
        assertEquals(Arrays.asList("External display: frames are shown as soon as they arrive.",
                "Screen stays at 60 Hz.", "HDR was asked for, but the PC reports SDR."), messages.notes());

        assertTrue(messages.status("refresh", "Screen stays at 90 Hz."));
        assertEquals(Arrays.asList("External display: frames are shown as soon as they arrive.",
                "Screen stays at 90 Hz.", "HDR was asked for, but the PC reports SDR."), messages.notes());

        assertTrue(messages.status("refresh", null));
        assertFalse("Clearing what is not shown is no change", messages.status("refresh", ""));
        assertTrue(messages.status("hdr", ""));
        assertEquals(Arrays.asList("External display: frames are shown as soon as they arrive."), messages.notes());
    }

    @Test
    public void suppressedNoticesStayInStatusLineWithoutToastingOrClaimingHostNotices() {
        ShadowToast.reset();
        StreamMessages messages = new StreamMessages(context, () -> true);
        messages.notice("pc-suppressed", HostNotices.Notice.HDR_UNAVAILABLE, "No HDR.");
        messages.countedNotice("Profile applied.");
        assertEquals("non-fatal notices never toast while suppressed", 0, ShadowToast.shownToastCount());
        assertEquals(Arrays.asList("No HDR.", "Profile applied."), messages.notes());
        assertTrue("HostNotices is not burned while suppressed",
                HostNotices.claim(context, "pc-suppressed", HostNotices.Notice.HDR_UNAVAILABLE));

        // Fatal/blocking alerts still show even while automatic notices are suppressed.
        messages.alertForce("Connection lost.", Toast.LENGTH_LONG);
        assertEquals(1, ShadowToast.shownToastCount());
        assertEquals("Connection lost.", ShadowToast.getTextOfLatestToast());
    }
}

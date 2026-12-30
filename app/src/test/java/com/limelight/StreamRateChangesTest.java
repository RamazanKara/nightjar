package com.limelight;

import com.limelight.nvstream.ClientHintBitrateController;
import com.limelight.nvstream.RateChangeResult;
import com.limelight.preferences.StreamLayers;

import org.junit.Test;

import java.util.ArrayList;
import java.util.EnumSet;
import java.util.List;

import static com.limelight.nvstream.RateChangeResult.*;
import static org.junit.Assert.*;

public class StreamRateChangesTest {
    // What went out: {serial, kbps, mHz}.
    private final List<int[]> sent = new ArrayList<>();
    private boolean sendWorks = true;
    private final StreamRateChanges changes = new StreamRateChanges((serial, kbps, mhz) -> {
        if (!sendWorks) return false;
        sent.add(new int[] {serial, kbps, mhz});
        return true;
    });

    @Test public void aTemporaryCutNeverReplacesThePlayersBitrate() {
        assertFalse(changes.lowerWhileAway(1500, 0));
        assertTrue(changes.lowerWhileAway(12000, 1));
        assertFalse(changes.lowerWhileAway(12000, 2));
        assertTrue(changes.sendTakeover(12000, 3));
        assertTrue(changes.onResult(bitrate(sent.get(1)[0], 12000, STATUS_APPLIED, REASON_NONE), 4).takesBitrate);
        assertFalse(changes.onResult(bitrate(sent.get(0)[0], 2000, STATUS_APPLIED, REASON_NONE), 5).takesBitrate);
        assertEquals(0, changes.nextExpiryMs());
    }

    private void cut() {
        assertTrue(changes.lowerWhileAway(20000, 1));
        changes.onResult(bitrate(sent.get(0)[0], 2000, STATUS_APPLIED, REASON_NONE), 2);
    }

    private StreamRateChanges.Outcome reply(int kbps, int status, long now) {
        return changes.onResult(bitrate(sent.get(sent.size() - 1)[0], kbps, status, REASON_NONE), now);
    }

    @Test public void restoreRetriesAfterLocalSendFailure() {
        cut();
        sendWorks = false;
        changes.restoreAfterAway(10);
        assertEquals(1, sent.size());
        assertTrue(changes.nextExpiryMs() > 10);
        sendWorks = true;
        changes.expire(changes.nextExpiryMs());
        assertEquals(20000, sent.get(1)[1]);
        assertTrue(reply(20000, STATUS_APPLIED, 800).takesBitrate);
        assertEquals(0, changes.nextExpiryMs());
    }

    @Test public void lostRestoreQueriesAndRetriesOnlyWhenStillLow() {
        cut();
        changes.restoreAfterAway(10);
        changes.expire(changes.nextExpiryMs());
        assertEquals(0, sent.get(2)[1]);
        assertFalse(reply(2000, STATUS_UNCHANGED, 5100).takesBitrate);
        changes.expire(changes.nextExpiryMs());
        assertEquals(20000, sent.get(3)[1]);
        // This time only the acknowledgement was lost.
        changes.expire(changes.nextExpiryMs());
        assertEquals(0, sent.get(4)[1]);
        assertEquals(StreamRateChanges.Answer.RESTORED, reply(20000, STATUS_UNCHANGED, 11000).answer);
        assertEquals(0, changes.nextExpiryMs());
        changes.expire(60000);
        assertEquals(5, sent.size());
    }

    @Test public void repeatedRefusalWarnsOnlyAfterThreeConfirmedCuts() {
        cut();
        changes.restoreAfterAway(10);
        for (int i = 1; i <= 3; i++) {
            StreamRateChanges.Outcome outcome = reply(2000, STATUS_REFUSED, i * 1000L);
            assertFalse(outcome.takesBitrate);
            assertEquals(i == 3 ? StreamRateChanges.Answer.RESTORE_LOW :
                    StreamRateChanges.Answer.RESTORE_PENDING, outcome.answer);
            changes.expire(changes.nextExpiryMs());
        }
        assertEquals(4, sent.size());
        assertEquals(0, changes.nextExpiryMs());
    }

    @Test public void unansweredRestoresAndQueriesRecoverWithoutClaimingTheRateIsLow() {
        cut();
        changes.restoreAfterAway(10);
        for (int n = 0; n < 6; n++) assertTrue(changes.expire(changes.nextExpiryMs()).isEmpty());
        assertEquals(8, sent.size());
        assertEquals(20000, sent.get(7)[1]);
        assertEquals(StreamRateChanges.Answer.RESTORED, reply(20000, STATUS_APPLIED, 31000).answer);
        assertEquals(0, changes.nextExpiryMs());
    }

    @Test public void rejectedLastQueryHealsAtACalmPaceWithoutAnotherAppSwitch() {
        cut();
        sendWorks = false;
        changes.restoreAfterAway(10);
        for (long at : new long[]{760, 1510, 2260}) changes.expire(at);
        assertEquals(7260, changes.nextExpiryMs());
        changes.expire(7260);
        assertEquals(12260, changes.nextExpiryMs());
        sendWorks = true;
        changes.expire(12260);
        assertEquals(20000, sent.get(1)[1]);
        assertEquals(StreamRateChanges.Answer.RESTORED, reply(20000, STATUS_APPLIED, 12300).answer);
        assertEquals(0, changes.nextExpiryMs());
    }

    @Test public void lostFinalQueryRetriesWhileVisibleAndParksWhenHidden() {
        cut();
        sendWorks = false;
        changes.restoreAfterAway(10);
        changes.expire(760);
        changes.expire(1510);
        sendWorks = true;
        changes.expire(2260);
        assertEquals(0, sent.get(1)[1]);
        changes.expire(7260);
        assertEquals(20000, sent.get(2)[1]);
        changes.expire(12260, false);
        assertEquals(0, changes.nextExpiryMs());
        assertEquals(3, sent.size());
        changes.restoreAfterAway(13000);
        assertEquals(StreamRateChanges.Answer.RESTORED, reply(20000, STATUS_APPLIED, 13050).answer);
        assertEquals(0, changes.nextExpiryMs());
    }

    @Test public void newerManualBitrateSupersedesARetryAndItsLateAnswer() {
        cut();
        changes.restoreAfterAway(10);
        int old = sent.get(1)[0];
        changes.expire(changes.nextExpiryMs());
        assertTrue(changes.sendManual(30000, 0, 5100));
        assertFalse(changes.onResult(bitrate(old, 20000, STATUS_APPLIED, REASON_NONE), 5200).takesBitrate);
        assertFalse(changes.onResult(bitrate(sent.get(2)[0], 2000, STATUS_UNCHANGED, REASON_NONE), 5300).takesBitrate);
        assertTrue(reply(30000, STATUS_APPLIED, 5400).takesBitrate);
        changes.expire(60000);
        assertEquals(4, sent.size());
    }

    @Test public void automaticControllerCancelsPendingRestore() {
        cut();
        changes.restoreAfterAway(10);
        changes.startAutomatic(30000, 30);
        assertFalse(reply(20000, STATUS_APPLIED, 40).takesBitrate);
        assertEquals(0, changes.nextExpiryMs());
        changes.stopAutomatic();
    }

    /** An automatic reconnect starts loss-based bitrate again from the cut, below the stream's own ceiling. */
    @Test public void aResumedHintControllerReturnsToTheCutAndMayClimbBack() {
        ClientHintBitrateController c = new ClientHintBitrateController(20_000, 0, 0);
        c.resumeFrom(9_000);
        assertEquals("the start delay holds", 0, c.sample(2000, true, 0, 0));
        assertEquals(9_000, c.sample(ClientHintBitrateController.START_DELAY_MS, true, 0, 0));
        c.applied(9_000, 3000);
        assertEquals("the ceiling is the stream's own", 20_000, c.maxKbps());
        int climbed = 0;
        for (long now = 5000; now < 30_000 && climbed == 0; now += 1000) climbed = c.sample(now, true, 0, 0);
        assertTrue("climbs back: " + climbed, climbed > 9_000);
        ClientHintBitrateController higher = new ClientHintBitrateController(20_000, 0, 0);
        higher.resumeFrom(25_000);
        assertEquals("no cut to return to", 0, higher.sample(ClientHintBitrateController.START_DELAY_MS, true, 0, 0));
    }

    private static RateChangeResult bitrate(int serial, int kbps, int status, int reason) {
        return new RateChangeResult(serial, kbps, 0, status, reason, STATUS_UNCHANGED, REASON_NONE);
    }

    // Loss samples until automatic bitrate asks to cut; its request.
    private int[] automaticLossRequest(long fromMs) {
        for (long now = fromMs; now < fromMs + 20_000; now += 1000) {
            int before = sent.size();
            assertTrue(changes.sampleAutomatic(now, true, 10, 0));
            if (sent.size() > before) return sent.get(sent.size() - 1);
        }
        throw new AssertionError("automatic bitrate never asked");
    }

    // Clean samples until automatic bitrate probes back toward the ceiling; its request.
    private int[] automaticProbeRequest(long fromMs) {
        for (long now = fromMs; now < fromMs + 20_000; now += 1000) {
            int before = sent.size();
            assertTrue(changes.sampleAutomatic(now, true, 0, 0));
            if (sent.size() > before) return sent.get(sent.size() - 1);
        }
        throw new AssertionError("automatic bitrate never asked");
    }

    /** The query asks for nothing; its answer is its own, never a takeover's or the menu's, and it can go unanswered. */
    @Test
    public void theQueryAsksForNothingAndItsAnswerIsItsOwn() {
        assertTrue(changes.sendQuery(0));
        int serial = sent.get(0)[0];
        assertArrayEquals(new int[] {serial, 0, 0}, sent.get(0));
        RateChangeResult answer = new RateChangeResult(serial, 14_988, 60_000, STATUS_UNCHANGED, REASON_NONE,
                STATUS_REFUSED, REASON_INVALID);
        StreamRateChanges.Outcome outcome = changes.onResult(answer, 100);
        assertEquals(StreamRateChanges.Answer.QUERY, outcome.answer);
        assertTrue("its bitrate is the stream's", outcome.takesBitrate);
        assertEquals("once", StreamRateChanges.Answer.UNKNOWN, changes.onResult(answer, 200).answer);

        // Unanswered: given up on after ANSWER_MS, and a late answer is for no request.
        assertTrue(changes.sendQuery(1000));
        int late = sent.get(1)[0];
        assertEquals(1000 + StreamRateChanges.ANSWER_MS, changes.nextExpiryMs());
        assertEquals(EnumSet.of(StreamRateChanges.Answer.QUERY_NO_ANSWER), changes.expire(1000 + StreamRateChanges.ANSWER_MS));
        assertEquals(StreamRateChanges.Answer.UNKNOWN, changes.onResult(new RateChangeResult(late, 14_988, 60_000,
                STATUS_UNCHANGED, REASON_NONE, STATUS_REFUSED, REASON_INVALID), 7000).answer);

        sendWorks = false;
        assertFalse(changes.sendQuery(8000));
        assertEquals("nothing waits for it", 0, changes.nextExpiryMs());
    }

    @Test
    public void aRequestFromTheMenuGoesOutWithItsOwnSerialAndComesBackAsManual() {
        assertTrue(changes.sendManual(30_000, 0, 0));
        assertTrue(changes.sendManual(0, 120_000, 0));
        int first = sent.get(0)[0];
        assertArrayEquals(new int[] {first, 30_000, 0}, sent.get(0));
        assertArrayEquals(new int[] {first + 1, 0, 120_000}, sent.get(1));
        assertEquals(StreamRateChanges.Answer.MANUAL,
                changes.onResult(bitrate(first, 30_000, STATUS_APPLIED, REASON_NONE), 0).answer);
        assertEquals("a serial answers once", StreamRateChanges.Answer.UNKNOWN,
                changes.onResult(bitrate(first, 30_000, STATUS_APPLIED, REASON_NONE), 0).answer);
        assertEquals(StreamRateChanges.Answer.UNKNOWN,
                changes.onResult(bitrate(first + 9, 30_000, STATUS_APPLIED, REASON_NONE), 0).answer);
    }

    @Test
    public void theTakeoverIsOneBitrateChangeThatSaysNothingAndStartsNoController() {
        assertTrue(changes.sendTakeover(25_000, 0));
        assertEquals(1, sent.size());
        assertArrayEquals(new int[] {sent.get(0)[0], 25_000, 0}, sent.get(0));
        assertFalse(changes.automaticOn());
        StreamRateChanges.Outcome outcome = changes.onResult(new RateChangeResult(sent.get(0)[0], 25_000, 60_000,
                RateChangeResult.STATUS_APPLIED, RateChangeResult.REASON_NONE,
                RateChangeResult.STATUS_UNCHANGED, RateChangeResult.REASON_NONE), 100);
        assertEquals(StreamRateChanges.Answer.TAKEOVER, outcome.answer);
        assertTrue(outcome.takesBitrate);
        // Unanswered, it is given up on: not kept any more, without a message for the player.
        assertTrue(changes.sendTakeover(25_000, 1000));
        assertEquals(java.util.EnumSet.of(StreamRateChanges.Answer.TAKEOVER_NO_ANSWER),
                changes.expire(1000 + StreamRateChanges.ANSWER_MS));
        sendWorks = false;
        assertFalse(changes.sendTakeover(25_000, 0));
    }

    @Test
    public void aRequestThatCouldNotBeSentIsNotWaitedFor() {
        sendWorks = false;
        assertFalse(changes.sendManual(30_000, 0, 0));
        sendWorks = true;
        changes.startAutomatic(20_000, 0);
        // Nothing outstanding, so automatic bitrate samples and asks.
        int[] request = automaticLossRequest(ClientHintBitrateController.START_DELAY_MS);
        assertEquals(1, sent.size());
        assertEquals(StreamRateChanges.Answer.AUTOMATIC,
                changes.onResult(bitrate(request[0], request[1], STATUS_APPLIED, REASON_NONE), 10_000).answer);
    }

    @Test
    public void automaticBitrateFollowsTheHostsAnswer() {
        changes.startAutomatic(20_000, 0);
        assertTrue("has room to cut at ceiling", changes.hasRoomBeforeQualityReduction());
        int[] cut = automaticLossRequest(ClientHintBitrateController.START_DELAY_MS);
        assertEquals(14_000, cut[1]);
        assertEquals("only bitrate", 0, cut[2]);
        assertTrue(changes.automatic().pending());
        assertEquals(StreamRateChanges.Answer.AUTOMATIC,
                changes.onResult(bitrate(cut[0], 14_000, STATUS_APPLIED, REASON_NONE), 10_000).answer);
        assertEquals(14_000, changes.automatic().currentKbps());

        int[] request = automaticProbeRequest(12_000);
        assertEquals(14_280, request[1]);
        assertEquals(StreamRateChanges.Answer.AUTOMATIC,
                changes.onResult(bitrate(request[0], 14_100, STATUS_CLAMPED, REASON_HOST_LIMIT), 20_000).answer);
        assertEquals("the host's cap is the ceiling", 14_100, changes.automatic().maxKbps());
    }

    @Test
    public void aRefusalStopsAutomaticBitrateForTheStream() {
        changes.startAutomatic(20_000, 0);
        int[] request = automaticLossRequest(ClientHintBitrateController.START_DELAY_MS);
        assertEquals(StreamRateChanges.Answer.AUTOMATIC_STOPPED,
                changes.onResult(bitrate(request[0], 20_000, STATUS_REFUSED, REASON_CODEC), 10_000).answer);
        assertFalse(changes.automaticOn());
        assertFalse(changes.hasRoomBeforeQualityReduction());
        int before = sent.size();
        assertTrue(changes.sampleAutomatic(60_000, true, 10, 0));
        assertEquals(before, sent.size());
    }

    @Test
    public void automaticBitrateWaitsForTheMenuAndStartsAgainFromItsBitrate() {
        changes.startAutomatic(20_000, 0);
        assertTrue(changes.sendManual(50_000, 0, 0));
        for (long now = 0; now < 20_000; now += 1000) assertTrue(changes.sampleAutomatic(now, true, 10, 0));
        assertEquals("nothing while the menu's request is out", 1, sent.size());
        assertEquals(StreamRateChanges.Answer.MANUAL,
                changes.onResult(bitrate(sent.get(0)[0], 50_000, STATUS_APPLIED, REASON_NONE), 20_000).answer);
        assertEquals(50_000, changes.automatic().currentKbps());
        assertEquals(50_000, changes.automatic().maxKbps());
    }

    @Test
    public void aManualBitrateAfterAnAutomaticRequestIsAnsweredAfterIt() {
        // The host answers bitrate-only requests as they come, so automatic bitrate's comes first
        // and the bitrate set by hand is the one that stays.
        changes.startAutomatic(20_000, 0);
        int[] request = automaticLossRequest(ClientHintBitrateController.START_DELAY_MS);
        assertTrue(changes.sendManual(50_000, 0, 10_000));
        int manual = sent.get(sent.size() - 1)[0];
        StreamRateChanges.Outcome automatic =
                changes.onResult(bitrate(request[0], 14_000, STATUS_APPLIED, REASON_NONE), 10_000);
        assertEquals(StreamRateChanges.Answer.AUTOMATIC, automatic.answer);
        assertTrue(automatic.takesBitrate);
        StreamRateChanges.Outcome byHand = changes.onResult(bitrate(manual, 50_000, STATUS_APPLIED, REASON_NONE), 10_100);
        assertEquals(StreamRateChanges.Answer.MANUAL, byHand.answer);
        assertTrue(byHand.takesBitrate);
        assertTrue(changes.automaticOn());
        assertEquals("automatic bitrate starts again from it", 50_000, changes.automatic().currentKbps());
    }

    @Test
    public void anAutomaticResultFromBeforeItStartedAgainIsStale() {
        changes.startAutomatic(20_000, 0);
        int[] request = automaticLossRequest(ClientHintBitrateController.START_DELAY_MS);
        // Turned off and on again from the stream menu while its request was out.
        changes.stopAutomatic();
        changes.startAutomatic(30_000, 9_000);
        StreamRateChanges.Outcome late = changes.onResult(bitrate(request[0], 14_000, STATUS_APPLIED, REASON_NONE), 10_000);
        assertEquals(StreamRateChanges.Answer.STALE, late.answer);
        assertTrue("the host set it, and nothing later did", late.takesBitrate);
        assertTrue(changes.automaticOn());
        assertEquals("the new run keeps its own start", 30_000, changes.automatic().currentKbps());
        assertFalse(changes.automatic().pending());
    }

    @Test
    public void theMobileDataLimitCapsAutomaticBitrateOnlyOnAMobileNetwork() {
        assertEquals(25_000, StreamRateChanges.clientLimitKbps(
                StreamLayers.Network.MOBILE, 25_000));
        assertEquals("no limit set", 0, StreamRateChanges.clientLimitKbps(
                StreamLayers.Network.MOBILE, 0));
        for (StreamLayers.Network other : new StreamLayers.Network[] {
                StreamLayers.Network.HOME_WIFI, StreamLayers.Network.WIFI,
                StreamLayers.Network.OTHER, null}) {
            assertEquals(String.valueOf(other), 0, StreamRateChanges.clientLimitKbps(other, 25_000));
        }

        changes.startAutomatic(28_000, 0);
        assertEquals("never exceeds the stream's start", 28_000, changes.automatic().maxKbps());
        for (long t = ClientHintBitrateController.START_DELAY_MS; t < 40_000; t += 1000) {
            assertTrue("clean links stay quiet at the configured bitrate", changes.sampleAutomatic(t, true, 0, 0));
        }
        assertTrue(sent.isEmpty());

        changes.startAutomatic(40_000, StreamRateChanges.clientLimitKbps(
                StreamLayers.Network.MOBILE, 25_000), 0);
        assertEquals(25_000, changes.automatic().maxKbps());
        changes.automatic().resumeFrom(18_000);
        int[] resumed = automaticProbeRequest(ClientHintBitrateController.START_DELAY_MS);
        assertEquals(18_000, resumed[1]);
        changes.onResult(bitrate(resumed[0], 18_000, STATUS_APPLIED, REASON_NONE), 3_000);
        // Clean seconds probe up to the cap and never past it.
        long now = 5_000;
        for (int i = 0; i < 20; i++, now += 10_000) {
            int[] request = automaticProbeRequest(now);
            assertTrue(request[1] <= 25_000);
            changes.onResult(bitrate(request[0], request[1], STATUS_APPLIED, REASON_NONE), now);
            if (request[1] == 25_000) break;
        }
        assertEquals(25_000, changes.automatic().currentKbps());
        int before = sent.size();
        for (long t = now + 10_000; t < now + 40_000; t += 1000) assertTrue(changes.sampleAutomatic(t, true, 0, 0));
        assertEquals("no probe past the cap", before, sent.size());
    }

    @Test
    public void anAnswerThatComesAfterALaterRequestsKeepsThatOnesBitrate() {
        // The host holds the answer to a request with a rate until its switch ran, with the bitrate
        // it set then; a bitrate-only request sent after it is answered first.
        changes.startAutomatic(20_000, 0);
        assertTrue(changes.sendManual(30_000, 120_000, 0));
        assertTrue(changes.sendManual(40_000, 0, 100));
        int first = sent.get(0)[0];
        int second = sent.get(1)[0];
        StreamRateChanges.Outcome newer = changes.onResult(bitrate(second, 40_000, STATUS_APPLIED, REASON_NONE), 200);
        assertEquals(StreamRateChanges.Answer.MANUAL, newer.answer);
        assertTrue(newer.takesBitrate);
        StreamRateChanges.Outcome older = changes.onResult(new RateChangeResult(first, 30_000, 120_000,
                STATUS_APPLIED, REASON_NONE, STATUS_APPLIED, REASON_NONE), 900);
        assertEquals("still said, as the menu asked", StreamRateChanges.Answer.MANUAL, older.answer);
        assertFalse("its bitrate is older than the stream's", older.takesBitrate);
        assertEquals(40_000, changes.automatic().currentKbps());
        assertEquals("nothing is waited for any more", 0, changes.nextExpiryMs());
    }

    @Test
    public void aFrameRatesLateAnswerLeavesTheBitrateSetMeanwhile() {
        assertTrue(changes.sendManual(0, 120_000, 0));
        changes.bitrateSet();
        StreamRateChanges.Outcome late = changes.onResult(new RateChangeResult(sent.get(0)[0], 20_000, 120_000,
                STATUS_UNCHANGED, REASON_NONE, STATUS_APPLIED, REASON_NONE), 900);
        assertEquals("still said, as the menu asked", StreamRateChanges.Answer.MANUAL, late.answer);
        assertFalse("its bitrate is from before the switch", late.takesBitrate);

        // One asked for afterwards counts, and so does the player's own bitrate that was on its way.
        assertTrue(changes.sendManual(0, 60_000, 1000));
        assertTrue(changes.onResult(new RateChangeResult(sent.get(1)[0], 14_999, 60_000,
                STATUS_UNCHANGED, REASON_NONE, STATUS_APPLIED, REASON_NONE), 1900).takesBitrate);
        assertTrue(changes.sendManual(30_000, 0, 2000));
        changes.bitrateSet();
        assertTrue(changes.onResult(bitrate(sent.get(2)[0], 30_000, STATUS_APPLIED, REASON_NONE), 2020).takesBitrate);
    }

    /** With a frame rate the bitrate is set at once too, but the answer waits for the switch. */
    @Test
    public void aBitrateAskedForWithAFrameRateLeavesTheOneSetMeanwhile() {
        assertTrue(changes.sendManual(30_000, 120_000, 0));
        changes.bitrateSet();
        StreamRateChanges.Outcome late = changes.onResult(new RateChangeResult(sent.get(0)[0], 30_000, 120_000,
                STATUS_APPLIED, REASON_NONE, STATUS_APPLIED, REASON_NONE), 900);
        assertEquals(StreamRateChanges.Answer.MANUAL, late.answer);
        assertFalse("the stream runs at the other one", late.takesBitrate);
        assertTrue("the player's own all the same", late.overtaken);

        // Nothing set since: it is the stream's.
        assertTrue(changes.sendManual(40_000, 60_000, 1000));
        StreamRateChanges.Outcome next = changes.onResult(new RateChangeResult(sent.get(1)[0], 40_000, 60_000,
                STATUS_CLAMPED, REASON_HOST_LIMIT, STATUS_APPLIED, REASON_NONE), 1900);
        assertTrue(next.takesBitrate);
        assertFalse(next.overtaken);
    }

    @Test
    public void aMenuRequestTheHostNeverAnswersIsGivenUpOnLoudly() {
        assertEquals(0, changes.nextExpiryMs());
        assertTrue(changes.sendManual(30_000, 0, 1000));
        int serial = sent.get(0)[0];
        assertEquals(1000 + StreamRateChanges.ANSWER_MS, changes.nextExpiryMs());
        assertTrue(changes.expire(5999).isEmpty());
        assertEquals(EnumSet.of(StreamRateChanges.Answer.MANUAL_NO_ANSWER), changes.expire(6000));
        assertEquals(0, changes.nextExpiryMs());
        assertEquals("too late", StreamRateChanges.Answer.UNKNOWN,
                changes.onResult(bitrate(serial, 30_000, STATUS_APPLIED, REASON_NONE), 7000).answer);
        // Automatic bitrate no longer waits for it.
        changes.startAutomatic(20_000, 7000);
        automaticLossRequest(7000 + ClientHintBitrateController.START_DELAY_MS);
    }

    @Test
    public void anAutomaticRequestTheHostNeverAnswersStopsAutomaticBitrate() {
        changes.startAutomatic(20_000, 0);
        int[] request = automaticLossRequest(ClientHintBitrateController.START_DELAY_MS);
        long sentMs = changes.nextExpiryMs() - StreamRateChanges.ANSWER_MS;
        assertTrue(changes.expire(sentMs + StreamRateChanges.ANSWER_MS - 1).isEmpty());
        assertTrue(changes.automaticOn());
        assertEquals(EnumSet.of(StreamRateChanges.Answer.AUTOMATIC_NO_ANSWER),
                changes.expire(sentMs + StreamRateChanges.ANSWER_MS));
        assertFalse(changes.automaticOn());
        assertEquals(StreamRateChanges.Answer.UNKNOWN,
                changes.onResult(bitrate(request[0], request[1], STATUS_APPLIED, REASON_NONE), sentMs + 6000).answer);

        // One from before automatic bitrate started again stops nothing.
        changes.startAutomatic(20_000, 0);
        automaticLossRequest(ClientHintBitrateController.START_DELAY_MS);
        changes.startAutomatic(20_000, 0);
        assertTrue(changes.expire(60_000).isEmpty());
        assertTrue(changes.automaticOn());
        assertEquals(0, changes.nextExpiryMs());
    }

    @Test
    public void aSendFailureStopsAutomaticBitrate() {
        changes.startAutomatic(20_000, 0);
        sendWorks = false;
        boolean failed = false;
        for (long now = ClientHintBitrateController.START_DELAY_MS; now < 20_000 && !failed; now += 1000) {
            failed = !changes.sampleAutomatic(now, true, 10, 0);
        }
        assertTrue(failed);
        assertFalse(changes.automaticOn());
    }

    @Test
    public void onlyAPcThatAnswersWithTheStartsBitrateCountsAsAStartDoes() {
        assertTrue(StreamRateChanges.countsAsStart(20_000, 20_000));
        assertTrue("rounding", StreamRateChanges.countsAsStart(19_990, 20_000));
        assertFalse("Rubylight 6.0.1 names its encoder's", StreamRateChanges.countsAsStart(14_988, 20_000));
        assertFalse("none named", StreamRateChanges.countsAsStart(0, 20_000));
        assertTrue("PyroWave at its highest", StreamRateChanges.countsAsStart(8_000_000, 8_000_000));
    }

    @Test
    public void aLateResultOfAnEarlierStreamMatchesNoRequestOfTheNext() {
        assertTrue(changes.sendManual(30_000, 0, 0));
        int earlier = sent.get(0)[0];
        // The stream restarts before the host's answer is handled: a new stream, new requests.
        StreamRateChanges next = new StreamRateChanges((serial, kbps, mhz) -> {
            sent.add(new int[] {serial, kbps, mhz});
            return true;
        });
        assertTrue(next.sendManual(40_000, 0, 0));
        next.startAutomatic(20_000, 0);
        assertNotEquals(earlier, sent.get(1)[0]);
        assertEquals(StreamRateChanges.Answer.UNKNOWN,
                next.onResult(bitrate(earlier, 30_000, STATUS_REFUSED, REASON_HOST_LIMIT), 1000).answer);
        assertTrue("the late answer neither stops automatic bitrate", next.automaticOn());
        assertEquals("nor stands in for the menu's request", StreamRateChanges.Answer.MANUAL,
                next.onResult(bitrate(sent.get(1)[0], 40_000, STATUS_APPLIED, REASON_NONE), 1000).answer);
    }
}

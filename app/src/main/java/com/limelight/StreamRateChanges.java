package com.limelight;

import com.limelight.nvstream.ClientHintBitrateController;
import com.limelight.nvstream.RateChangeResult;
import com.limelight.preferences.StreamLayers;

import java.util.EnumSet;
import java.util.HashMap;
import java.util.Iterator;
import java.util.Map;
import java.util.concurrent.atomic.AtomicInteger;

/**
 * Tracks 0x553C stream rate changes requested from the stream menu and client-hint automatic
 * bitrate. Each request gets a serial the host echoes so its result reaches whoever asked,
 * automatic bitrate waits while a manual request is outstanding, and unanswered requests time out
 * after {@link #ANSWER_MS} (matching desktop's {@code stream::rate_change}).
 */
final class StreamRateChanges {
    // A request the host has not answered in this long is given up on, loudly.
    static final long ANSWER_MS = 5000;

    interface Sender {
        // MoonBridge.sendRateChange: false when it could not be sent.
        boolean send(int serial, int bitrateKbps, int fpsMillihz);
    }

    enum Answer {
        // The result of a request from the menu: say what became of it.
        MANUAL,
        // Automatic bitrate's request ran.
        AUTOMATIC,
        // Automatic bitrate's request was refused, so it stopped for this stream: say why.
        AUTOMATIC_STOPPED,
        // Automatic bitrate's request from before a bitrate set by hand, or from before it
        // started again.
        STALE,
        // No request of this stream has the serial.
        UNKNOWN,
        // The one request of "Never: keep my bitrate" ran; it says nothing to the player.
        TAKEOVER,
        // A request from the menu got no answer in ANSWER_MS: say so.
        MANUAL_NO_ANSWER,
        // Automatic bitrate's request got no answer in ANSWER_MS, so it stopped for this stream.
        AUTOMATIC_NO_ANSWER,
        // Keep my bitrate's request got no answer in ANSWER_MS: the PC may still lower the bitrate.
        TAKEOVER_NO_ANSWER,
        // The PC's answer to the query: the stream's bitrate in the unit the PC takes requests in.
        // It changed nothing and says nothing to the player.
        QUERY,
        // The query got no answer in ANSWER_MS: the stream goes on from the setting's bitrate.
        QUERY_NO_ANSWER,
        // The PC's answer to automatic bitrate's question before its first change, which went out with it.
        ASKED,
        // That change could not be sent, so automatic bitrate stopped for this stream: say so.
        AUTOMATIC_NOT_SENT,
        RESTORE_PENDING, RESTORE_LOW, RESTORED,
    }

    // What became of one result.
    static final class Outcome {
        final Answer answer;
        // The result's bitrate is the stream's: no answer to a later request came first. The host
        // answers a request with a rate once its switch ran, with the bitrate it set then, so a
        // bitrate-only request sent after it is answered first and has the newer bitrate.
        final boolean takesBitrate;
        // The menu's request came through, but a bitrate set another way before its answer is the stream's.
        final boolean overtaken;

        Outcome(Answer answer, boolean takesBitrate) {
            this(answer, takesBitrate, false);
        }

        Outcome(Answer answer, boolean takesBitrate, boolean overtaken) {
            this.answer = answer;
            this.takesBitrate = takesBitrate;
            this.overtaken = overtaken;
        }
    }

    private static final class Request {
        final boolean manual;
        // "Never: keep my bitrate": the stream's own bitrate, sent once so the PC stops lowering it.
        final boolean takeover;
        // The query: asks for nothing, so the PC answers with the stream's bitrate in its own unit.
        final boolean query;
        // A temporary app-switch cut never becomes the stream's remembered bitrate.
        boolean background;
        // Automatic bitrate's question what the stream runs at, before its first change.
        boolean ask;
        final long sentMs;
        // This stream's requests in the order they went out.
        final long order;

        Request(boolean manual, long sentMs, long order) {
            this(manual, false, sentMs, order);
        }

        Request(boolean manual, boolean takeover, long sentMs, long order) {
            this(manual, takeover, false, sentMs, order);
        }

        Request(boolean manual, boolean takeover, boolean query, long sentMs, long order) {
            this.manual = manual;
            this.takeover = takeover;
            this.query = query;
            this.sentMs = sentMs;
            this.order = order;
        }
    }

    // Serials count across streams, so a late result of an earlier stream (one queued before a
    // restart) matches no request of this one. 0 is skipped, as automaticSerial 0 means none.
    private static final AtomicInteger lastSerial = new AtomicInteger();

    private final Sender sender;
    private final Map<Integer, Request> outstanding = new HashMap<>();
    private long lastOrder;
    // The order of the newest request whose answer set the bitrate; 0 for none yet.
    private long bitrateOrder;
    // The order of the newest request sent when the bitrate was last set another way (bitrateSet).
    private long setAfterOrder;
    // Owned by this stream. A lost answer needs a query before repeating a write.
    private static final int CUT_KBPS = 2000, FAST_RESTORES = 3;
    private int restoreKbps, restoreSerial, restoreAttempts;
    private boolean checkingRestore;
    private long restoreDue;
    private int manualOutstanding;
    private int automaticSerial;
    private ClientHintBitrateController automatic;
    // Automatic bitrate asks what the PC runs at before its first change (nightjar_policy::own_rate).
    boolean asksFirst;

    StreamRateChanges(Sender sender) {
        this.sender = sender;
    }

    private static int nextSerial() {
        int serial = lastSerial.incrementAndGet();
        return serial != 0 ? serial : lastSerial.incrementAndGet();
    }

    // Quality has its own confirmation deadline and must not take over automatic bitrate.
    int sendQualityRate(int millihz) {
        int serial = nextSerial();
        return sender.send(serial, 0, millihz) ? serial : 0;
    }

    // A request from the menu; 0 keeps that value. False when it could not be sent.
    boolean sendManual(int bitrateKbps, int fpsMillihz, long nowMs) {
        int serial = nextSerial();
        if (!sender.send(serial, bitrateKbps, fpsMillihz)) return false;
        if (bitrateKbps > 0) cancelRestore();
        outstanding.put(serial, new Request(true, nowMs, ++lastOrder));
        manualOutstanding++;
        return true;
    }

    boolean lowerWhileAway(int kbps, long nowMs) {
        if (kbps <= CUT_KBPS || restoreKbps != 0 || !outstanding.isEmpty() || automatic != null) return false;
        int serial = nextSerial();
        if (!sender.send(serial, CUT_KBPS, 0)) return false;
        restoreKbps = kbps;
        Request cut = new Request(false, nowMs, ++lastOrder);
        cut.background = true;
        outstanding.put(serial, cut);
        return true;
    }

    void cancelRestore() {
        restoreSerial = restoreAttempts = restoreKbps = 0;
        restoreDue = 0;
    }

    void restoreAfterAway(long nowMs) {
        if (restoreKbps > 0 && restoreDue == 0) {
            restoreAttempts = 0;
            sendRestore(nowMs, false);
        }
    }

    private void sendRestore(long nowMs, boolean query) {
        checkingRestore = query;
        if (!query) restoreAttempts++;
        int serial = nextSerial();
        if (sender.send(serial, query ? 0 : restoreKbps, 0)) {
            restoreSerial = serial;
            restoreDue = nowMs + ANSWER_MS;
        } else {
            // A rejected local send never reached the PC. Back off before retrying.
            restoreSerial = 0;
            restoreDue = nowMs + (slowRestore() ? ANSWER_MS : 750);
        }
    }

    // A final unanswered query is not evidence that the cut stuck. Keep trying
    // one write per answer interval until the stream confirms or supersedes it.
    private boolean slowRestore() {
        return restoreAttempts > FAST_RESTORES || (restoreAttempts == FAST_RESTORES && checkingRestore);
    }

    private Outcome restoreResult(RateChangeResult result, long nowMs) {
        restoreSerial = 0;
        if (result.bitrateKbps == restoreKbps ||
                (result.bitrateKbps > CUT_KBPS && (checkingRestore || result.bitrateChanged()))) {
            cancelRestore();
            return new Outcome(Answer.RESTORED, true);
        }
        // Never feed the temporary low rate back into the player's chosen bitrate.
        if (slowRestore()) {
            restoreDue = nowMs + ANSWER_MS;
            return new Outcome(Answer.RESTORE_PENDING, false);
        }
        if (restoreAttempts == FAST_RESTORES) {
            restoreDue = 0;
            return new Outcome(result.bitrateKbps == CUT_KBPS ? Answer.RESTORE_LOW : Answer.RESTORE_PENDING, false);
        }
        restoreDue = nowMs + 750;
        return new Outcome(Answer.RESTORE_PENDING, false);
    }

    // "Never: keep my bitrate": the stream's own bitrate as a bitrate change, so the PC's controllers stand
    // back for this stream. False when it could not be sent.
    boolean sendTakeover(int bitrateKbps, long nowMs) {
        int serial = nextSerial();
        if (!sender.send(serial, bitrateKbps, 0)) return false;
        cancelRestore();
        outstanding.put(serial, new Request(false, true, nowMs, ++lastOrder));
        return true;
    }

    // The query (bitrate and rate 0): every PC that takes rate changes answers it without changing
    // anything, with the stream's bitrate as it counts it. Rubylight 6.0.1 and older count in the
    // encoder's unit, newer ones in the launch's, so what Nightjar keeps or steers starts from the
    // answer. False when it could not be sent.
    boolean sendQuery(long nowMs) {
        int serial = nextSerial();
        if (!sender.send(serial, 0, 0)) return false;
        outstanding.put(serial, new Request(false, false, true, nowMs, ++lastOrder));
        return true;
    }

    void startAutomatic(int initialKbps, long nowMs) {
        startAutomatic(initialKbps, 0, nowMs);
    }

    private void closeAutomatic() {
        if (automatic != null) {
            automatic.close();
            automatic = null;
        }
    }

    // limitKbps is this client's cap on the range (see clientLimitKbps), 0 for none.
    void startAutomatic(int initialKbps, int limitKbps, long nowMs) {
        closeAutomatic();
        cancelRestore();
        automatic = new ClientHintBitrateController(initialKbps, limitKbps, nowMs);
        if (asksFirst) automatic.askFirst();
        automaticSerial = 0;
    }

    // This client's cap on the stream's bitrate: the mobile data limit on a mobile network, none
    // elsewhere, as on desktop (Profiles::bitrate_limit).
    static int clientLimitKbps(StreamLayers.Network network, int mobileLimitKbps) {
        return network == StreamLayers.Network.MOBILE && mobileLimitKbps > 0 ? mobileLimitKbps : 0;
    }

    void stopAutomatic() {
        closeAutomatic();
        automaticSerial = 0;
    }

    boolean automaticOn() {
        return automatic != null;
    }

    boolean menuBusy() {
        return manualOutstanding > 0;
    }

    boolean hasRoomBeforeQualityReduction() {
        return automatic != null && automatic.hasRoomBeforeQualityReduction();
    }

    void setThermalLevel(int level) {
        if (automatic != null) automatic.setThermalLevel(level);
    }

    ClientHintBitrateController automatic() {
        return automatic;
    }

    // Automatic bitrate's sample once a second. False when its request could not be sent, which
    // stops it for this stream.
    boolean sampleAutomatic(long nowMs, boolean recentVideo, float lossPercent, float queueMs) {
        if (automatic == null || manualOutstanding > 0) return true;
        int kbps = automatic.sample(nowMs, recentVideo, lossPercent, queueMs);
        return kbps == 0 || sendAutomatic(kbps, nowMs);
    }

    private boolean sendAutomatic(int kbps, long nowMs) {
        boolean ask = kbps == ClientHintBitrateController.ASK;
        int serial = nextSerial();
        if (!sender.send(serial, ask ? 0 : kbps, 0)) {
            stopAutomatic();
            return false;
        }
        Request request = new Request(false, nowMs, ++lastOrder);
        request.ask = ask;
        outstanding.put(serial, request);
        automaticSerial = serial;
        return true;
    }

    // The PC's answer to automatic bitrate's question; the stream still shows its own bitrate until the change's answer.
    private Outcome asked(RateChangeResult result, boolean newest, long nowMs) {
        if (automatic == null || result.serial != automaticSerial) return new Outcome(Answer.STALE, false);
        automaticSerial = 0;
        int kbps = automatic.hostRunsAt(newest && manualOutstanding == 0 ? result.bitrateKbps : 0);
        return new Outcome(kbps == 0 || sendAutomatic(kbps, nowMs) ? Answer.ASKED : Answer.AUTOMATIC_NOT_SENT, false);
    }

    // A bitrate the PC set without a request of this class (GameAdaptation.bitrateOverHttp).
    void bitrateSet() {
        cancelRestore();
        setAfterOrder = lastOrder;
    }

    Outcome onResult(RateChangeResult result, long nowMs) {
        if (restoreSerial != 0 && result.serial == restoreSerial) return restoreResult(result, nowMs);
        Request request = outstanding.remove(result.serial);
        if (request == null) return new Outcome(Answer.UNKNOWN, false);
        if (request.background) return new Outcome(Answer.STALE, false);
        if (request.ask) return asked(result, request.order > bitrateOrder, nowMs);
        // Only a new bitrate asked for alone is answered at once. With a frame rate the answer waits for the switch and
        // names the bitrate from when the request came, and a refused bitrate set none: one set since stays.
        boolean setAtOnce = result.bitrateChanged() && result.fpsStatus == RateChangeResult.STATUS_UNCHANGED;
        boolean counts = result.bitrateKbps > 0 && request.order > bitrateOrder;
        boolean overtaken = counts && request.manual && !setAtOnce && request.order <= setAfterOrder;
        boolean takesBitrate = counts && !overtaken;
        if (takesBitrate) bitrateOrder = request.order;
        if (request.query) return new Outcome(Answer.QUERY, takesBitrate);
        if (request.takeover) return new Outcome(Answer.TAKEOVER, takesBitrate);
        if (request.manual) {
            manualOutstanding--;
            if (automatic != null && takesBitrate && result.bitrateChanged()) {
                automatic.overridden(result.bitrateKbps, nowMs);
            }
            return new Outcome(Answer.MANUAL, takesBitrate, overtaken);
        }
        if (automatic == null || result.serial != automaticSerial || !automatic.pending()) {
            return new Outcome(Answer.STALE, takesBitrate);
        }
        automaticSerial = 0;
        if (result.bitrateChanged()) {
            automatic.applied(result.bitrateKbps, nowMs);
            return new Outcome(Answer.AUTOMATIC, takesBitrate);
        }
        automatic.refused();
        closeAutomatic();
        return new Outcome(Answer.AUTOMATIC_STOPPED, takesBitrate);
    }

    // When the oldest outstanding request is given up on, in uptime; 0 when none is.
    long nextExpiryMs() {
        long next = restoreDue;
        for (Request request : outstanding.values()) {
            long at = request.sentMs + ANSWER_MS;
            if (next == 0 || at < next) next = at;
        }
        return next;
    }

    // Gives up on requests the host has not answered within ANSWER_MS; an answer that still comes
    // is UNKNOWN. Automatic bitrate stops, as for a refusal, when its current request is one.
    // MANUAL_NO_ANSWER and AUTOMATIC_NO_ANSWER say what to tell the user.
    EnumSet<Answer> expire(long nowMs) {
        return expire(nowMs, true);
    }

    EnumSet<Answer> expire(long nowMs, boolean visible) {
        EnumSet<Answer> expired = EnumSet.noneOf(Answer.class);
        for (Iterator<Map.Entry<Integer, Request>> it = outstanding.entrySet().iterator(); it.hasNext(); ) {
            Map.Entry<Integer, Request> entry = it.next();
            Request request = entry.getValue();
            if (nowMs < request.sentMs + ANSWER_MS) continue;
            it.remove();
            int serial = entry.getKey();
            LimeLog.warning("Rate change: serial " + Integer.toUnsignedString(serial) + " got no answer in " +
                    ANSWER_MS + " ms");
            if (request.query) {
                expired.add(Answer.QUERY_NO_ANSWER);
            } else if (request.takeover) {
                expired.add(Answer.TAKEOVER_NO_ANSWER);
            } else if (request.manual) {
                manualOutstanding--;
                expired.add(Answer.MANUAL_NO_ANSWER);
            } else if (automatic != null && serial == automaticSerial) {
                automaticSerial = 0;
                if (request.ask) {
                    // Nothing changed: the next sample that wants a change asks again.
                    automatic.hostRunsAt(0);
                    continue;
                }
                automatic.refused();
                closeAutomatic();
                expired.add(Answer.AUTOMATIC_NO_ANSWER);
            }
        }
        if (restoreDue != 0 && nowMs >= restoreDue) {
            boolean lostWrite = restoreSerial != 0 && !checkingRestore;
            restoreSerial = 0;
            restoreDue = 0;
            if (visible) {
                boolean finalCheck = restoreAttempts == FAST_RESTORES && !checkingRestore;
                sendRestore(nowMs, lostWrite || finalCheck);
            }
        }
        return expired;
    }
}

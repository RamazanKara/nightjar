package com.limelight.tips;

import android.content.Context;
import android.preference.PreferenceManager;
import android.util.AtomicFile;

import com.limelight.LimeLog;
import com.limelight.preferences.TipSettings;
import com.limelight.utils.NumericAddress;

import org.json.JSONArray;
import org.json.JSONException;
import org.json.JSONObject;

import java.io.File;
import java.io.FileNotFoundException;
import java.io.FileOutputStream;
import java.io.IOException;
import java.nio.charset.StandardCharsets;
import java.util.ArrayList;
import java.util.List;

/**
 * This device's stream measurements and the player's answers, in one private file. It lies where Android's backup never
 * looks, and Nightjar's own backup and sync list what they take, which it is not part of. Every method reads or writes
 * the file, so they belong on {@link StreamTips}' thread. While tips are off the file stays only if an automatic
 * change could not be put back yet.
 */
public final class TipBook {
    /** "Stream tips", on by default. */
    public static final String SETTING = "stream_tips";
    static final String FILE = "stream_tips.json";

    private TipBook() { }

    /** The PC of the last stream that counted, and what only that stream could tell about it. */
    static final class LastPc {
        final String uuid;
        final List<String> codecs;
        final boolean automaticBitrate;

        LastPc(String uuid, List<String> codecs, boolean automaticBitrate) {
            this.uuid = uuid;
            this.codecs = codecs;
            this.automaticBitrate = automaticBitrate;
        }

        private static LastPc of(JSONObject json) throws JSONException {
            if (json == null) return null;
            List<String> codecs = new ArrayList<>();
            JSONArray array = json.getJSONArray("codecs");
            for (int i = 0; i < array.length(); i++) codecs.add(array.getString(i));
            return new LastPc(json.getString("uuid"), codecs, json.getBoolean("automatic_bitrate"));
        }

        private JSONObject json() throws JSONException {
            return new JSONObject().put("uuid", uuid).put("codecs", new JSONArray(codecs))
                    .put("automatic_bitrate", automaticBitrate);
        }
    }

    public static boolean enabled(Context context) {
        return PreferenceManager.getDefaultSharedPreferences(context).getBoolean(SETTING, true);
    }

    static File file(Context context) {
        return new File(context.getNoBackupFilesDir(), FILE);
    }

    /** Restore an automatic trial before discarding its Undo. A failed write is retried at startup. */
    static synchronized void delete(Context context) {
        try {
            JSONObject state = load(context);
            JSONObject replaced = state.optJSONObject("replaced");
            if (replaced != null && replaced.optBoolean("automatic")) {
                TipSettings.Undo undo = TipSettings.Undo.of(replaced);
                JSONObject answer = TipCalls.ask(TipCalls.undo(), state.optString("book", null), StreamTips.now());
                if (answer == null) return;
                TipCalls.Change back = TipCalls.change(answer);
                if (back != null && undo != null && TipSettings.covers(undo, undo.pc, back)
                        && !TipSettings.restore(context, undo)) {
                    LimeLog.warning("Stream tips: could not restore the automatic change");
                    return;
                }
            }
        } catch (FileNotFoundException missing) {
            return;
        } catch (IOException | JSONException e) {
            LimeLog.warning("Stream tips: could not check for an automatic change: " + e);
            return;
        }
        new AtomicFile(file(context)).delete();
    }

    /** A local mark for the path to this PC. Never look up a name or wait for a fresh test on launch. */
    public static String network(Context context, String address) {
        return enabled(context) ? networkMark(context, address) : null;
    }

    /** The same private network identity for an explicit Stream Doctor trial, even with tips off. */
    public static String networkMark(Context context, String address) {
        try {
            TipPlace.Way way = TipPlace.way(context, NumericAddress.parse(address));
            return way == null || TipPlace.UNKNOWN.equals(way.link) || way.mark.isEmpty() ? null : way.mark;
        } catch (RuntimeException e) {
            return null;
        }
    }

    /** A manually requested speed test can be the first measurement on this network. */
    public static synchronized void tested(Context context, String peer, String network, double mbps) {
        if (peer == null || peer.isEmpty() || network == null || network.isEmpty()
                || !Double.isFinite(mbps) || mbps <= 0 || !enabled(context)) return;
        try {
            JSONObject test = new JSONObject().put("peer", peer).put("network", network)
                    .put("kbps", (int) (mbps * 1000)).put("at", StreamTips.now());
            write(context, load(context).put("test", test));
        } catch (IOException | JSONException | RuntimeException e) {
            LimeLog.warning("Connection speed could not be saved: " + e);
        }
    }

    /** Called on the launch worker after the PC confirmed a new game. No changes to the saved book. */
    public static synchronized int startKbps(Context context, String peer, String network, int usual) {
        if (peer == null || peer.isEmpty() || network == null || network.isEmpty() || !enabled(context)) return usual;
        try {
            JSONObject state = read(context);
            if (state.isNull("test") && state.isNull("book")) return usual;
            JSONObject request = new JSONObject().put("do", "start").put("usual", usual)
                    .put("peer", peer).put("network", network).putOpt("test", state.optJSONObject("test"));
            JSONObject answer = TipCalls.ask(request, state.optString("book", null), StreamTips.now());
            return answer == null ? usual : answer.optInt("kbps", usual);
        } catch (JSONException | RuntimeException e) {
            return usual;
        }
    }

    /** A stream ended. {@code last} is null for one that says nothing about its PC's settings. */
    static synchronized boolean add(Context context, JSONObject record, LastPc last, long nowSeconds) {
        return call(context, () -> TipCalls.add(record), nowSeconds, (state, answer) -> {
            if (last != null) state.put("last_pc", last.json());
            // Judged, or changed back by hand: there is nothing left to undo.
            if (wayBack(answer.getString("book"), nowSeconds) == null) state.remove("replaced");
            return true;
        }, false);
    }

    /** What an undo would do, which the asking does not: null while no change is being checked. */
    private static TipCalls.Change wayBack(String book, long nowSeconds) throws JSONException {
        JSONObject answer = TipCalls.ask(TipCalls.undo(), book, nowSeconds);
        if (answer == null) throw new JSONException("Could not check the pending change");
        return TipCalls.change(answer);
    }

    /** The way back from the change being checked, or null. Changes nothing. */
    static synchronized TipCalls.Change checking(Context context, long nowSeconds) {
        if (!enabled(context)) return null;
        try {
            JSONObject state = read(context);
            return state.isNull("book") ? null : wayBack(state.getString("book"), nowSeconds);
        } catch (JSONException | RuntimeException e) {
            return null;
        }
    }

    static synchronized LastPc lastPc(Context context) {
        try {
            return enabled(context) ? LastPc.of(read(context).optJSONObject("last_pc")) : null;
        } catch (JSONException e) {
            return null;
        }
    }

    /** The tip there is to show now, or null. Reading it changes nothing. */
    static synchronized TipCalls.Tip peek(Context context, TipCalls.Here here, long nowSeconds) {
        if (!enabled(context)) return null;
        try {
            JSONObject state = read(context);
            if (state.isNull("book")) return null;
            JSONObject answer = TipCalls.ask(TipCalls.show(here), state.getString("book"), nowSeconds);
            return answer == null ? null : TipCalls.tip(answer);
        } catch (JSONException | RuntimeException e) {
            LimeLog.warning("Stream tips: " + e);
            return null;
        }
    }

    /** The player sees the tip. That counts, and only a tip that was seen can be answered. */
    static synchronized TipCalls.Tip show(Context context, TipCalls.Here here, long nowSeconds) {
        return call(context, () -> TipCalls.show(here), nowSeconds, (state, answer) -> TipCalls.tip(answer), null);
    }

    /** False when the tip is no longer on show, or the answer could not be kept: then nothing may be changed. */
    static synchronized boolean answer(Context context, String id, String answer, long nowSeconds) {
        return call(context, () -> TipCalls.answer(id, answer), nowSeconds,
                (state, said) -> said.getBoolean("done"), false);
    }

    /** Validate the offer first, but consume the trial only once the PC has its original value. */
    private static StreamTips.Taken goBack(Context context, TipCalls.Tip tip, long nowSeconds) {
        return call(context, () -> TipCalls.answer(tip.id, TipCalls.ACCEPT), nowSeconds, (state, said) -> {
            if (!said.getBoolean("done")) return StreamTips.Taken.GONE;
            TipSettings.Undo before = TipSettings.Undo.of(state.optJSONObject("replaced"));
            if (!TipSettings.covers(before, tip.peer, tip.change)) throw new IOException("Missing original PC setting");
            // A later manual choice also settles this offer. Leave that setting alone.
            if (!TipSettings.restore(context, before)) throw new IOException("Could not restore the PC setting");
            state.remove("replaced");
            return StreamTips.Taken.DONE;
        }, StreamTips.Taken.FAILED);
    }

    /** Commit both the trial and its exact Undo in the same file write, before changing the setting. */
    static synchronized StreamTips.Taken take(Context context, TipCalls.Tip tip, boolean automatic, long nowSeconds) {
        if (!enabled(context)) return StreamTips.Taken.GONE;
        if (tip.missed) return goBack(context, tip, nowSeconds);
        TipSettings.Undo undo = TipSettings.prepare(context, tip.peer, tip.change);
        if (undo == null) return StreamTips.Taken.FAILED;
        Request accept = automatic ? () -> new JSONObject().put("do", "automatic").put("id", tip.id)
                : () -> TipCalls.answer(tip.id, TipCalls.ACCEPT);
        StreamTips.Taken saved = call(context, accept, nowSeconds, (state, said) -> {
            if (!said.getBoolean("done")) return StreamTips.Taken.GONE;
            JSONObject replaced = undo.json();
            if (automatic) replaced.put("automatic", true);
            state.put("replaced", replaced);
            return StreamTips.Taken.DONE;
        }, StreamTips.Taken.FAILED);
        // A concurrent disable must not discard the Undo between these two writes.
        if (saved != StreamTips.Taken.DONE) return saved;
        if (enabled(context) && TipSettings.apply(context, undo)) return StreamTips.Taken.DONE;
        undo(context, nowSeconds);
        return StreamTips.Taken.FAILED;
    }

    /** Takes the last accepted change back in the book. */
    static synchronized boolean undo(Context context, long nowSeconds) {
        return call(context, TipCalls::undo, nowSeconds, (state, answer) -> {
            if (TipCalls.change(answer) == null) return false;
            state.remove("replaced");
            return true;
        }, false);
    }

    /** What the last change replaced ({@link com.limelight.preferences.TipSettings.Undo}), or null. */
    static synchronized JSONObject replaced(Context context) {
        return enabled(context) ? read(context).optJSONObject("replaced") : null;
    }

    /** The player has read what was changed: it is not said again. The check goes on. */
    static synchronized void close(Context context) {
        if (!enabled(context)) return;
        try {
            JSONObject state = load(context);
            JSONObject replaced = state.optJSONObject("replaced");
            if (replaced == null) return;
            replaced.put("closed", true);
            write(context, state);
        } catch (IOException | JSONException e) {
            LimeLog.warning("Stream tips: " + e);
        }
    }

    private interface Request {
        JSONObject make() throws JSONException;
    }

    private interface Reader<T> {
        T read(JSONObject state, JSONObject answer) throws IOException, JSONException;
    }

    private static <T> T call(Context context, Request request, long nowSeconds, Reader<T> reader, T failed) {
        if (!enabled(context)) {
            // Turned off while a stream still ran, or by a restored backup.
            delete(context);
            return failed;
        }
        try {
            JSONObject state = load(context);
            String before = state.isNull("book") ? null : state.getString("book");
            JSONObject answer = TipCalls.ask(request.make(), before, nowSeconds);
            if (answer == null) return failed;
            String saved = state.toString();
            T result = reader.read(state, answer);
            state.put("book", answer.getString("book"));
            return saved.equals(state.toString()) || write(context, state) ? result : failed;
        } catch (IOException | JSONException | RuntimeException e) {
            LimeLog.warning("Stream tips: " + e);
            return failed;
        }
    }

    /** The saved state. A damaged file is an empty one. */
    private static JSONObject read(Context context) {
        try {
            return load(context);
        } catch (IOException e) {
            return new JSONObject();
        }
    }

    private static JSONObject load(Context context) throws IOException {
        AtomicFile file = new AtomicFile(file(context));
        try {
            return new JSONObject(new String(file.readFully(), StandardCharsets.UTF_8));
        } catch (FileNotFoundException missing) {
            // An inaccessible file may still hold Undo. Only start a book when there is none.
            if (file.getBaseFile().exists()) throw missing;
            return new JSONObject();
        } catch (JSONException e) {
            return new JSONObject();
        }
    }

    private static boolean write(Context context, JSONObject state) {
        AtomicFile file = new AtomicFile(file(context));
        FileOutputStream out = null;
        try {
            out = file.startWrite();
            out.write(state.toString().getBytes(StandardCharsets.UTF_8));
            file.finishWrite(out);
            return true;
        } catch (IOException e) {
            if (out != null) file.failWrite(out);
            LimeLog.warning("Stream tips: could not be saved: " + e);
            return false;
        }
    }
}

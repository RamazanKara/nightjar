package com.limelight.binding.usb;

import android.content.Context;
import android.content.SharedPreferences;

import java.util.Collections;
import java.util.HashSet;
import java.util.Set;
import java.util.concurrent.ConcurrentHashMap;

/**
 * What was answered about USB devices, by model: who comes along by itself, who stays here, and who comes along with the next
 * stream only. The first two are kept; the last goes with that stream ({@link #streamStarts}) or with the app. Any thread reads it.
 */
public final class UsbAnswers {
    static final String PREFS = "usb_forwarding";
    /** Comes along by itself. */
    static final String ALONG = "auto";
    /** "Keep here": not asked about again. */
    static final String KEEP = "ignored";

    /** "Ask about USB devices" in Settings. */
    private static final String ASK_SWITCH = "checkbox_usb_ask";

    private static final Set<String> nextStream = ConcurrentHashMap.newKeySet();
    /** The stream {@link #nextStream} was chosen for has started. */
    private static volatile boolean played;

    private final Context context;
    private final Set<String> along = ConcurrentHashMap.newKeySet(), keep = ConcurrentHashMap.newKeySet();

    public UsbAnswers(Context context) {
        this.context = context;
        SharedPreferences prefs = prefs(context);
        keep.addAll(prefs.getStringSet(KEEP, Collections.emptySet()));
        along.addAll(prefs.getStringSet(ALONG, Collections.emptySet()));
        along.removeAll(keep);
    }

    /** Whether a wheel, pedals, a stick or a drawing tablet gets the question at all when it is plugged in. */
    public static boolean asks(Context context) {
        return android.preference.PreferenceManager.getDefaultSharedPreferences(context).getBoolean(ASK_SWITCH, true);
    }

    static SharedPreferences prefs(Context context) {
        return context.getSharedPreferences(PREFS, Context.MODE_PRIVATE);
    }

    public boolean along(String key) {
        return along.contains(key) && !keep.contains(key);
    }

    public boolean once(String key) {
        return nextStream.contains(key);
    }

    public boolean keep(String key) {
        return keep.contains(key);
    }

    /** Whether nothing would come along. */
    boolean nobodyComes(boolean automatic) {
        return (!automatic || along.isEmpty()) && nextStream.isEmpty();
    }

    /**
     * "Use on PC" or "Keep here" for a model. Play gear is remembered either way ({@link UsbTable.Row#remembers}); everything else
     * goes with the next stream, and "Keep here" only takes it off again.
     */
    public void answer(String key, boolean remembers, boolean yes) {
        boolean cameAlong = along.remove(key);
        nextStream.remove(key);
        keep.remove(key);
        if (yes && (remembers || cameAlong)) along.add(key);
        else if (yes) nextStream.add(key);
        else if (remembers) keep.add(key);
        save();
    }

    /** "Bring it along by itself". Off is "Keep here". */
    public void bringAlong(String key, boolean remembers, boolean on) {
        if (!on) {
            answer(key, remembers, false);
            return;
        }
        nextStream.remove(key);
        keep.remove(key);
        along.add(key);
        save();
    }

    /** It was given back during a stream: no reconnect brings it along again unless its model always comes. */
    void givenBack(String key) {
        nextStream.remove(key);
    }

    private void save() {
        prefs(context).edit().putStringSet(ALONG, new HashSet<>(along)).putStringSet(KEEP, new HashSet<>(keep)).apply();
        UsbForwarding.syncPersistentPermission(context);
    }

    /** A stream screen is made. One that reconnects takes the same devices along; what came along once stays here the next time. */
    public static void streamStarts(boolean reconnect) {
        if (!reconnect && played) nextStream.clear();
        played = true;
    }

    /** The launcher shows or takes answers, which are about the stream after the last one. */
    public static void beforeStream() {
        if (played) nextStream.clear();
        played = false;
    }
}

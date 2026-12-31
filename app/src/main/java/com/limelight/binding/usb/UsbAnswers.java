package com.limelight.binding.usb;

import android.content.Context;
import android.content.SharedPreferences;

import java.util.Collections;
import java.util.HashSet;
import java.util.Locale;
import java.util.Set;
import java.util.concurrent.ConcurrentHashMap;

/**
 * What was answered about USB devices, by model: who comes along by itself, who stays here, and who comes along once, with the next
 * stream from one PC. The first two are kept; the last goes with that stream ({@link #streamStarts}) or with the app. Any thread
 * reads it.
 */
public final class UsbAnswers {
    static final String PREFS = "usb_forwarding";
    /** Comes along by itself. */
    static final String ALONG = "auto";
    /** "Keep here": not asked about again. */
    static final String KEEP = "ignored";
    /** Comes along by itself, but Android's own question about it got a no: not asked again by itself. */
    static final String REFUSED = "refused";

    /** "Ask about USB devices" in Settings. */
    private static final String ASK_SWITCH = "checkbox_usb_ask";

    /** The PC and the model, as {@link #once(String)} joins them. */
    private static final Set<String> nextStream = ConcurrentHashMap.newKeySet();
    /** The PC whose stream has started; empty in between. */
    private static volatile String playing = "";

    private final Context context;
    private final String pc;
    /** "Automatic USB forwarding". Without it nothing comes along by itself, and a yes counts once. */
    private final boolean automatic;
    private final Set<String> along = ConcurrentHashMap.newKeySet(), keep = ConcurrentHashMap.newKeySet(),
            refused = ConcurrentHashMap.newKeySet();

    /** For the stream that starts or plays, whose own settings say what comes along by itself. */
    public UsbAnswers(Context context) {
        this(context, playing, true);
    }

    /** For the launcher, whose answers are about the stream after the last one, from {@code pc}. */
    public static UsbAnswers before(Context context, String pc) {
        if (!playing.isEmpty()) forget(playing);
        playing = "";
        return new UsbAnswers(context, name(pc), android.preference.PreferenceManager.getDefaultSharedPreferences(context)
                .getBoolean(UsbForwarding.AUTO_SWITCH, true));
    }

    private UsbAnswers(Context context, String pc, boolean automatic) {
        this.context = context;
        this.pc = pc;
        this.automatic = automatic;
        SharedPreferences prefs = prefs(context);
        keep.addAll(prefs.getStringSet(KEEP, Collections.emptySet()));
        along.addAll(prefs.getStringSet(ALONG, Collections.emptySet()));
        along.removeAll(keep);
        refused.addAll(prefs.getStringSet(REFUSED, Collections.emptySet()));
    }

    /** Whether a wheel, pedals, a stick or a drawing tablet gets the question at all when it is plugged in. */
    public static boolean asks(Context context) {
        return android.preference.PreferenceManager.getDefaultSharedPreferences(context).getBoolean(ASK_SWITCH, true);
    }

    static SharedPreferences prefs(Context context) {
        return context.getSharedPreferences(PREFS, Context.MODE_PRIVATE);
    }

    private static String name(String pc) {
        return pc == null ? "" : pc.toLowerCase(Locale.ROOT);
    }

    private static void forget(String pc) {
        nextStream.removeIf(chosen -> chosen.startsWith(pc + "|"));
    }

    /** "Automatic USB forwarding", for the launcher. */
    public boolean automatic() {
        return automatic;
    }

    public boolean along(String key) {
        return automatic && along.contains(key) && !keep.contains(key);
    }

    public boolean once(String key) {
        return nextStream.contains(pc + "|" + key);
    }

    public boolean keep(String key) {
        return keep.contains(key);
    }

    boolean refused(String key) {
        return along(key) && refused.contains(key);
    }

    /** Android's own question about a device of this model got a yes or a no. What was chosen once does not come after a no. */
    void android(String key, boolean yes) {
        if (!yes) givenBack(key);
        if (yes ? refused.remove(key) : along.contains(key) && refused.add(key)) save();
    }

    /** Whether nothing would come along. */
    boolean nobodyComes(boolean automatic) {
        return (!automatic || along.isEmpty()) && nextStream.stream().noneMatch(chosen -> chosen.startsWith(pc + "|"));
    }

    /**
     * "Use on PC" or "Keep here" for a model. Play gear is remembered either way ({@link UsbTable.Row#remembers}); everything else
     * goes with the next stream, and "Keep here" only takes it off again. Without "Automatic USB forwarding" every yes is for the
     * next stream, and what was to come along by itself is so again once that is back on.
     */
    public void answer(String key, boolean remembers, boolean yes) {
        boolean lasts = yes && automatic && (remembers || along.contains(key));
        if (automatic || !yes) along.remove(key);
        nextStream.remove(pc + "|" + key);
        keep.remove(key);
        refused.remove(key);
        if (lasts) along.add(key);
        else if (yes) nextStream.add(pc + "|" + key);
        else if (remembers) keep.add(key);
        save();
    }

    /** "Bring it along by itself". Off is "Keep here". */
    public void bringAlong(String key, boolean remembers, boolean on) {
        if (!on) {
            answer(key, remembers, false);
            return;
        }
        nextStream.remove(pc + "|" + key);
        keep.remove(key);
        refused.remove(key);
        along.add(key);
        save();
    }

    /** It was given back during a stream: no reconnect brings it along again unless its model always comes. */
    void givenBack(String key) {
        nextStream.remove(pc + "|" + key);
    }

    private void save() {
        prefs(context).edit().putStringSet(ALONG, new HashSet<>(along)).putStringSet(KEEP, new HashSet<>(keep))
                .putStringSet(REFUSED, new HashSet<>(refused)).apply();
        UsbForwarding.syncPersistentPermission(context);
    }

    /**
     * The screen of a stream from {@code pc} is made. One that reconnects takes the same devices along; what came along once stays
     * here the next time.
     */
    public static void streamStarts(boolean reconnect, String pc) {
        if (!reconnect && !playing.isEmpty()) forget(playing);
        playing = name(pc);
    }
}

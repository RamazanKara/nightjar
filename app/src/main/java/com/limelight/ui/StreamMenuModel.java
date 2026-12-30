package com.limelight.ui;

import androidx.annotation.VisibleForTesting;

import com.limelight.nvstream.jni.NightjarJni;

import org.json.JSONArray;
import org.json.JSONException;
import org.json.JSONObject;

import java.util.ArrayList;
import java.util.Collections;
import java.util.List;

/**
 * The stream menu's model, the same one desktop Nightjar draws its menu from: nightjar-policy's
 * stream_menu (protocol/policy), reached through libnightjar_core (protocol/android/src/stream_menu.rs).
 * It decides where each offered tile sits, in what order, which controller button runs it, which
 * built-in shortcuts show, the key picker's keys and whether a chord can be saved.
 */
public final class StreamMenuModel {
    private StreamMenuModel() { }

    /** The model refused a request or could not answer it; {@code code} names why. */
    public static final class Refused extends Exception {
        public final String code;
        public final String detail;

        Refused(String code, String detail) {
            super(code + (detail.isEmpty() ? "" : ": " + detail));
            this.code = code;
            this.detail = detail;
        }
    }

    @VisibleForTesting
    static Object parseAnswer(String answer) throws Refused {
        // JNI answers null when it could not make the answer's string.
        if (answer == null) throw new Refused("unavailable", "no answer");
        try {
            JSONObject reply = new JSONObject(answer);
            if (reply.has("ok")) return reply.get("ok");
            // The model sends a null detail for errors without one.
            throw new Refused(reply.optString("error", "invalid"), reply.isNull("detail") ? "" : reply.optString("detail", ""));
        } catch (JSONException e) {
            throw new Refused("invalid", "unreadable answer: " + e.getMessage());
        }
    }

    static Object ask(JSONObject request) throws Refused {
        String answer;
        try {
            answer = NightjarJni.streamMenuCall(request.toString());
        } catch (UnsatisfiedLinkError e) {
            // A library from another build that lacks the call: the menu says so instead of crashing the stream.
            throw new Refused("unavailable", String.valueOf(e.getMessage()));
        } catch (LinkageError | RuntimeException e) {
            throw new Refused("unavailable", String.valueOf(e));
        }
        return parseAnswer(answer);
    }

    private static JSONObject op(String name) {
        try {
            return new JSONObject().put("op", name);
        } catch (JSONException impossible) {
            throw new IllegalStateException(impossible);
        }
    }

    public enum LiveBitrate { AUTO, MANUAL, KEEP }

    /** A single selection and the modes offered by this stream, from the desktop policy. */
    static final class BitrateEditor {
        final LiveBitrate selected;
        final List<LiveBitrate> choices = new ArrayList<>();

        BitrateEditor(boolean canAuto, boolean automatic, Boolean kept) throws Refused {
            try {
                JSONObject answer = (JSONObject) ask(op("bitrate_editor")
                        .put("can_auto", canAuto).put("automatic", automatic).put("kept", kept));
                selected = mode(answer.getString("selected"));
                for (String value : strings(answer.getJSONArray("choices"))) choices.add(mode(value));
                if (!choices.contains(selected)) throw new IllegalArgumentException();
            } catch (JSONException | IllegalArgumentException | ClassCastException | NullPointerException e) {
                throw new Refused("invalid", "unreadable bitrate choices: " + e.getMessage());
            }
        }

        private static LiveBitrate mode(String value) {
            return LiveBitrate.valueOf(value.toUpperCase(java.util.Locale.ROOT));
        }
    }

    private static JSONArray array(String[] values) {
        JSONArray array = new JSONArray();
        for (String value : values) array.put(value);
        return array;
    }

    static String[] strings(JSONArray array) throws JSONException {
        String[] values = new String[array.length()];
        for (int i = 0; i < values.length; i++) values[i] = array.getString(i);
        return values;
    }

    /** A tile the stream can show now, and its state when it is a switch (null for an action). */
    public static final class Offer {
        public final String id;
        public final Boolean on;

        public Offer(String id, Boolean on) {
            this.id = id;
            this.on = on;
        }
    }

    /** One place in the grid: a tile, the user's saved shortcut at {@code shortcut}, or Add. */
    public static final class Cell {
        public enum Kind { TILE, SHORTCUT, ADD }

        public final Kind kind;
        /** For a tile: its id, its state when it is a switch, and the controller button that runs it. */
        public final String id;
        public final Boolean on;
        public final String hotkey;
        public final int shortcut;

        Cell(Kind kind, String id, Boolean on, String hotkey, int shortcut) {
            this.kind = kind;
            this.id = id;
            this.on = on;
            this.hotkey = hotkey;
            this.shortcut = shortcut;
        }
    }

    /** Close tile id, as the model names it. */
    public static final String CLOSE = "close";

    /** A built-in shortcut: its id ({@code task_manager}), the keys' text and the keys in their saved names. */
    public static final class BuiltIn {
        public final String id;
        public final String label;
        public final String[] keys;

        BuiltIn(String id, String label, String[] keys) {
            this.id = id;
            this.label = label;
            this.keys = keys;
        }
    }

    /** The built-ins not already saved under a name of their own, given each saved shortcut's keys. */
    public static List<BuiltIn> builtIns(List<String[]> saved) throws Refused {
        return builtIns(saved, null);
    }

    /** Platform-aware {@link #builtIns(List)} using the host's {@code <HostPlatform>} token. */
    public static List<BuiltIn> builtIns(List<String[]> saved, String hostPlatform) throws Refused {
        try {
            JSONArray keys = new JSONArray();
            for (String[] chord : saved) keys.put(array(chord));
            JSONObject req = op("built_ins").put("saved", keys);
            if (hostPlatform != null && !hostPlatform.isEmpty()) req.put("host_platform", hostPlatform);
            JSONArray answer = (JSONArray) ask(req);
            List<BuiltIn> builtIns = new ArrayList<>();
            for (int i = 0; i < answer.length(); i++) {
                JSONObject item = answer.getJSONObject(i);
                builtIns.add(new BuiltIn(item.getString("id"), item.getString("label"), strings(item.getJSONArray("keys"))));
            }
            return builtIns;
        } catch (JSONException | ClassCastException e) {
            throw new Refused("invalid", "unreadable built-ins: " + e.getMessage());
        }
    }

    /** A key the shortcut editor offers: its saved name, its cap's text, and whether it is a modifier. */
    public static final class Key {
        public final String name;
        public final String label;
        public final boolean modifier;

        Key(String name, String label, boolean modifier) {
            this.name = name;
            this.label = label;
            this.modifier = modifier;
        }
    }

    public static List<Key> picker() throws Refused {
        return picker(null);
    }

    /** Platform-aware {@link #picker()} using the host's {@code <HostPlatform>} token. */
    public static List<Key> picker(String hostPlatform) throws Refused {
        try {
            JSONObject req = op("picker");
            if (hostPlatform != null && !hostPlatform.isEmpty()) req.put("host_platform", hostPlatform);
            JSONArray answer = (JSONArray) ask(req);
            List<Key> keys = new ArrayList<>();
            for (int i = 0; i < answer.length(); i++) {
                JSONObject item = answer.getJSONObject(i);
                keys.add(new Key(item.getString("key"), item.getString("label"), item.getBoolean("modifier")));
            }
            return keys;
        } catch (JSONException | ClassCastException e) {
            throw new Refused("invalid", "unreadable picker: " + e.getMessage());
        }
    }

    /** The keys of a shortcut about to be saved, in their saved names, or why it cannot be saved. */
    public static String[] validate(String name, String[] keys) throws Refused {
        try {
            return strings((JSONArray) ask(op("validate").put("name", name).put("keys", array(keys))));
        } catch (JSONException | ClassCastException e) {
            throw new Refused("invalid", "unreadable check: " + e.getMessage());
        }
    }

    /** A chord's text: {@code Ctrl + Shift + Esc}. */
    public static String chordLabel(String[] keys) throws Refused {
        return chordLabel(keys, null);
    }

    /** Platform-aware {@link #chordLabel(String[])} using the host's {@code <HostPlatform>} token. */
    public static String chordLabel(String[] keys, String hostPlatform) throws Refused {
        try {
            JSONObject req = op("chord_label").put("keys", array(keys));
            if (hostPlatform != null && !hostPlatform.isEmpty()) req.put("host_platform", hostPlatform);
            return (String) ask(req);
        } catch (JSONException | ClassCastException e) {
            throw new Refused("invalid", "unreadable label: " + e.getMessage());
        }
    }

    /** A stream hotkey's chord: its saved key names, its text, and what the PC would see (modifier bits, Windows VK). */
    public static final class Chord {
        public final String[] keys;
        public final String label;
        /** Each key's English name in the label's order, for the app to say in the user's language. */
        public final String[] caps;
        public final int modifiers;
        public final int vk;

        Chord(JSONObject chord) throws JSONException {
            keys = strings(chord.getJSONArray("keys"));
            label = chord.getString("label");
            caps = strings(chord.getJSONArray("caps"));
            modifiers = chord.getInt("modifiers");
            vk = chord.getInt("vk");
        }

        private static Chord of(JSONObject owner, String name) throws JSONException {
            return owner.isNull(name) ? null : new Chord(owner.getJSONObject(name));
        }
    }

    /**
     * One of Android's stream hotkeys from the table both clients share: its chord now (null when off), its
     * default, whether the user changed it, and the chords it answered to before, which still work while it is unchanged.
     * Two actions saved with one chord leave the later without one: {@code taken} names the action that has it.
     */
    public static final class Hotkey {
        public final String id;
        public final Chord chord;
        public final Chord standard;
        public final boolean changed;
        public final List<Chord> old;
        public final String taken;

        Hotkey(JSONObject item) throws JSONException {
            id = item.getString("id");
            chord = Chord.of(item, "chord");
            standard = new Chord(item.getJSONObject("default"));
            changed = item.getBoolean("changed");
            taken = item.isNull("taken") ? null : item.getString("taken");
            List<Chord> before = new ArrayList<>();
            JSONArray list = item.getJSONArray("old");
            for (int i = 0; i < list.length(); i++) before.add(new Chord(list.getJSONObject(i)));
            old = Collections.unmodifiableList(before);
        }
    }

    private static JSONObject bindings(java.util.Map<String, String> bindings) throws JSONException {
        JSONObject object = new JSONObject();
        for (java.util.Map.Entry<String, String> entry : bindings.entrySet()) object.put(entry.getKey(), entry.getValue());
        return object;
    }

    /** Android's stream hotkeys with the user's changes ({@code id → "CTRL+F2"} or {@code "off"}), in the table's order. */
    public static List<Hotkey> hotkeys(java.util.Map<String, String> bindings) throws Refused {
        try {
            JSONArray answer = (JSONArray) ask(op("hotkeys").put("bindings", bindings(bindings)));
            List<Hotkey> hotkeys = new ArrayList<>();
            for (int i = 0; i < answer.length(); i++) hotkeys.add(new Hotkey(answer.getJSONObject(i)));
            return hotkeys;
        } catch (JSONException | ClassCastException e) {
            throw new Refused("invalid", "unreadable hotkeys: " + e.getMessage());
        }
    }

    /** A hotkey's new keys in their saved order, or why they are refused ({@code taken} names the action that has them). */
    public static String[] checkHotkey(String id, String[] keys, java.util.Map<String, String> bindings) throws Refused {
        try {
            return strings((JSONArray) ask(op("check_hotkey").put("id", id).put("keys", array(keys)).put("bindings", bindings(bindings))));
        } catch (JSONException | ClassCastException e) {
            throw new Refused("invalid", "unreadable hotkey check: " + e.getMessage());
        }
    }

    /** Whether a hotkey may go back to its default; refused ({@code taken}) while another action has that chord now. */
    public static void checkReset(String id, java.util.Map<String, String> bindings) throws Refused {
        try {
            ask(op("check_reset").put("id", id).put("bindings", bindings(bindings)));
        } catch (JSONException e) {
            throw new Refused("invalid", "unreadable reset check: " + e.getMessage());
        }
    }

    /** The model's id for the grid's Add tile, as {@link #labels} names it. */
    public static final String ADD = "add";

    /**
     * Each tile id's label key ({@code bitrate} → {@code quality}), for the grid, More, Add, Return to stream
     * ({@link #CLOSE}) and the ways out; the label is the {@code stream_tile_<key>} string, as desktop Nightjar's.
     */
    public static java.util.Map<String, String> labels() throws Refused {
        try {
            JSONObject answer = (JSONObject) ask(op("labels"));
            java.util.Map<String, String> labels = new java.util.HashMap<>();
            for (java.util.Iterator<String> ids = answer.keys(); ids.hasNext(); ) {
                String id = ids.next();
                labels.put(id, answer.getString(id));
            }
            return labels;
        } catch (JSONException | ClassCastException e) {
            throw new Refused("invalid", "unreadable labels: " + e.getMessage());
        }
    }

    /**
     * The menu header's line for the stream's mode, as desktop Nightjar shows it: {@code 2560 × 1440 · 144 fps · HEVC HDR}.
     * Null while the mode is not known (a size or rate of 0). {@code format} is Moonlight's video format bits.
     */
    public static String modeLine(int width, int height, int fps, int format, boolean hdr) throws Refused {
        try {
            Object line = ask(op("mode_line").put("width", width).put("height", height).put("fps", fps)
                    .put("format", format).put("hdr", hdr));
            return line == JSONObject.NULL ? null : (String) line;
        } catch (JSONException | ClassCastException e) {
            throw new Refused("invalid", "unreadable mode line: " + e.getMessage());
        }
    }
}

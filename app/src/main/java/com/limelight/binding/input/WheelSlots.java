package com.limelight.binding.input;

import android.content.Context;
import android.content.SharedPreferences;
import android.preference.PreferenceManager;

import com.limelight.LimeLog;
import com.limelight.nvstream.jni.NightjarInputJni;

import org.json.JSONArray;
import org.json.JSONException;
import org.json.JSONObject;

import java.util.ArrayList;
import java.util.List;

/**
 * What sits in the 8 places of the Hold Start wheel, as the player chose it. nightjar-policy's {@code wheel_slots} reads
 * and writes the setting, for desktop Nightjar too; this class carries its answers. Until the player changes the wheel
 * there is no setting, and nothing here asks for one: the usual eight are {@link #USUAL}.
 */
public final class WheelSlots {
    public static final String PREF = "radial_wheel_slots";
    public static final int COUNT = StartRadialWheelState.SECTOR_COUNT;

    /** {@code ACTION}: one of the wheel's own; {@code KEYS}: a built-in chord. */
    public enum Kind { ACTION, TILE, KEYS, SHORTCUT, NONE }

    /** The wheel's own actions as the shared model names them, in {@link StartRadialWheelState.Sector}'s order. */
    private static final String[] ACTIONS = {"control_center", "controller_mouse", "virtual_keyboard", "stats_overlay",
            "screenshot", "save_clip", "mic_mute", "disconnect"};

    /** One place as it shows and runs now. */
    public static final class Seat {
        public final Kind kind;
        /** The setting's text for it. */
        public final String text;
        /** The tile's or the built-in chord's id; null for the other kinds. */
        public final String id;
        /** The shortcut's name, or the tile's label key. */
        public final String name;
        /** For {@link Kind#ACTION}. */
        public final StartRadialWheelState.Sector action;
        /** For {@link Kind#KEYS} and {@link Kind#SHORTCUT}; null when the PC's system has no such chord. */
        private final int[] keys;
        public final KeyboardShortcuts.Shortcut shortcut;
        /** Ends the stream or the game: it counts down first. */
        public final boolean countdown;
        /** The wheel's last way to the Control Center or out of the stream, which has to stay one. */
        public final boolean lastWayOut;

        private Seat(Kind kind, String text, String id, String name, StartRadialWheelState.Sector action, int[] keys,
                     boolean countdown, boolean lastWayOut) {
            this(kind, text, id, name, action, keys, countdown, lastWayOut, null);
        }

        private Seat(Kind kind, String text, String id, String name, StartRadialWheelState.Sector action, int[] keys,
                     boolean countdown, boolean lastWayOut, KeyboardShortcuts.Shortcut shortcut) {
            this.shortcut = shortcut;
            this.kind = kind;
            this.text = text;
            this.id = id;
            this.name = name;
            this.action = action;
            this.keys = keys;
            this.countdown = countdown;
            this.lastWayOut = lastWayOut;
        }

        public int[] keys() {
            return keys == null ? null : keys.clone();
        }
    }

    /** One entry of the list a place is filled from. */
    public static final class Choice {
        public final Seat seat;
        /** Whether the wheel's last way out may become this. */
        public final boolean wayOut;

        private Choice(Seat seat, boolean wayOut) {
            this.seat = seat;
            this.wayOut = wayOut;
        }
    }

    private static final Seat[] USUAL = new Seat[COUNT];

    static {
        for (StartRadialWheelState.Sector sector : StartRadialWheelState.Sector.values()) {
            USUAL[sector.index] = action(sector, false);
        }
    }

    private WheelSlots() { }

    /** The built-in places without reading the player's shortcut list. */
    public static Seat[] usual() {
        return USUAL.clone();
    }

    private static Seat action(StartRadialWheelState.Sector sector, boolean lastWayOut) {
        return new Seat(Kind.ACTION, "action:" + ACTIONS[sector.index], null, null, sector, null,
                sector == StartRadialWheelState.Sector.DISCONNECT, lastWayOut);
    }

    /** The setting's text; empty for the usual wheel. */
    public static String saved(Context context) {
        return PreferenceManager.getDefaultSharedPreferences(context).getString(PREF, "");
    }

    /**
     * The wheel's places now, clockwise from the top, for a PC with this {@code <HostPlatform>} (null: not known). The
     * usual eight when nothing was changed, or when the setting cannot be read.
     */
    public static Seat[] load(Context context, String hostPlatform) {
        return read(saved(context), KeyboardShortcuts.load(context), hostPlatform);
    }

    static Seat[] read(String slots, List<KeyboardShortcuts.Shortcut> shortcuts, String hostPlatform) {
        if (slots.isEmpty()) return USUAL.clone();
        try {
            Object answer = ask(op("read").put("slots", slots).put("saved", json(shortcuts))
                    .put("host_platform", hostPlatform == null ? JSONObject.NULL : hostPlatform));
            JSONArray places = (JSONArray) answer;
            Seat[] seats = new Seat[COUNT];
            for (int i = 0; i < COUNT; i++) seats[i] = seat(places.getJSONObject(i), shortcuts);
            return seats;
        } catch (JSONException | ClassCastException | IllegalArgumentException e) {
            LimeLog.warning("Hold Start wheel unreadable, using the usual one: " + e.getMessage());
            return USUAL.clone();
        }
    }

    private static Seat seat(JSONObject place, List<KeyboardShortcuts.Shortcut> shortcuts) throws JSONException {
        String text = place.getString("text");
        String id = place.optString("id", null);
        boolean countdown = place.optBoolean("countdown"), last = place.optBoolean("last_way_out");
        switch (place.getString("kind")) {
            case "action":
                for (StartRadialWheelState.Sector sector : StartRadialWheelState.Sector.values()) {
                    if (ACTIONS[sector.index].equals(id)) return action(sector, last);
                }
                throw new JSONException("unknown action " + id);
            case "tile":
                return new Seat(Kind.TILE, text, id, place.getString("label"), null, null, countdown, last);
            case "keys": {
                JSONArray names = place.optJSONArray("keys");
                int[] keys = names == null ? null : KeyboardShortcuts.parseChord(names.join("+").replace("\"", ""));
                return new Seat(Kind.KEYS, text, id, null, null, keys, countdown, last);
            }
            case "shortcut":
                for (KeyboardShortcuts.Shortcut shortcut : shortcuts) {
                    if (shortcut.id.equals(id)) {
                        return new Seat(Kind.SHORTCUT, text, null, shortcut.name, null, shortcut.keys(), countdown, last, shortcut);
                    }
                }
                break;
            default:
                break;
        }
        return new Seat(Kind.NONE, text, null, null, null, null, countdown, last);
    }

    /** Everything a place can hold: nothing, the wheel's own actions, built-in chords, tiles, saved shortcuts. */
    public static List<Choice> choices(Context context) {
        List<KeyboardShortcuts.Shortcut> shortcuts = KeyboardShortcuts.load(context);
        List<Choice> choices = new ArrayList<>();
        choices.add(new Choice(new Seat(Kind.NONE, "none", null, null, null, null, false, false), false));
        try {
            JSONObject answer = (JSONObject) ask(op("choices").put("saved", json(shortcuts)));
            JSONArray actions = answer.getJSONArray("actions");
            for (int i = 0; i < actions.length(); i++) {
                JSONObject action = actions.getJSONObject(i);
                choices.add(new Choice(seat(action.put("kind", "action"), shortcuts), action.getBoolean("way_out")));
            }
            for (String[] group : new String[][] {{"keys", "keys"}, {"tiles", "tile"}, {"shortcuts", "shortcut"}}) {
                JSONArray entries = answer.getJSONArray(group[0]);
                for (int i = 0; i < entries.length(); i++) {
                    choices.add(new Choice(seat(entries.getJSONObject(i).put("kind", group[1]), shortcuts), false));
                }
            }
        } catch (JSONException | ClassCastException | IllegalArgumentException e) {
            LimeLog.warning("Hold Start wheel: no choices: " + e.getMessage());
        }
        return choices;
    }

    /** Puts a choice in a place; false when that would take the wheel's last way out, and nothing changes. */
    public static boolean set(Context context, int place, Choice choice) {
        try {
            return store(context, ask(op("set").put("slots", saved(context)).put("place", place)
                    .put("text", choice.seat.text)));
        } catch (JSONException e) {
            LimeLog.warning("Hold Start wheel not changed: " + e.getMessage());
            return false;
        }
    }

    /** The keys a Windows PC needs most, with the ways out where they were. */
    public static void useWindowsSuggestion(Context context) {
        try {
            store(context, ask(op("windows")));
        } catch (JSONException e) {
            LimeLog.warning("Hold Start wheel not changed: " + e.getMessage());
        }
    }

    /** Back to the usual eight. */
    public static void reset(Context context) {
        PreferenceManager.getDefaultSharedPreferences(context).edit().remove(PREF).apply();
    }

    /** The saved shortcuts change from {@code before} to {@code after} in the app: places follow, or empty. */
    static void follow(SharedPreferences preferences, SharedPreferences.Editor editor,
                       List<KeyboardShortcuts.Shortcut> before, List<KeyboardShortcuts.Shortcut> after) {
        String slots = preferences.getString(PREF, "");
        if (slots.isEmpty()) return;
        try {
            put(editor, ask(op("follow").put("slots", slots).put("before", json(before)).put("after", json(after))));
        } catch (JSONException e) {
            LimeLog.warning("Hold Start wheel kept its shortcuts: " + e.getMessage());
        }
    }

    /** An imported list replaces the saved shortcuts: only those with the same ID and keys stay on the wheel. */
    public static void retain(Context context, List<KeyboardShortcuts.Shortcut> shortcuts) {
        String slots = saved(context);
        if (slots.isEmpty()) return;
        try {
            store(context, ask(op("retain").put("slots", slots).put("saved", json(shortcuts))));
        } catch (JSONException e) {
            LimeLog.warning("Hold Start wheel kept its shortcuts: " + e.getMessage());
        }
    }

    private static boolean store(Context context, Object slots) {
        SharedPreferences.Editor editor = PreferenceManager.getDefaultSharedPreferences(context).edit();
        put(editor, slots);
        editor.apply();
        return true;
    }

    private static void put(SharedPreferences.Editor editor, Object slots) {
        String text = String.valueOf(slots);
        if (text.isEmpty()) editor.remove(PREF);
        else editor.putString(PREF, text);
    }

    private static JSONObject op(String name) throws JSONException {
        return new JSONObject().put("op", name);
    }

    private static JSONArray json(List<KeyboardShortcuts.Shortcut> shortcuts) throws JSONException {
        JSONArray saved = new JSONArray();
        for (KeyboardShortcuts.Shortcut shortcut : shortcuts) {
            JSONArray keys = shortcut.bindingKeys();
            saved.put(new JSONObject().put("id", shortcut.id).put("name", shortcut.name).put("keys", keys));
        }
        return saved;
    }

    /** The model's answer; a refusal, or a library without the call, is a JSONException with its reason. */
    private static Object ask(JSONObject request) throws JSONException {
        String answer;
        try {
            answer = NightjarInputJni.wheelCall(request.toString());
        } catch (LinkageError e) {
            throw new JSONException(String.valueOf(e.getMessage()));
        }
        if (answer == null) throw new JSONException("no answer");
        JSONObject reply = new JSONObject(answer);
        if (!reply.has("ok")) throw new JSONException(reply.optString("error", "invalid"));
        return reply.get("ok");
    }
}

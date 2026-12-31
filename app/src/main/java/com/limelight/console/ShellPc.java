package com.limelight.console;

import android.content.Context;
import android.content.SharedPreferences;

import java.util.ArrayList;
import java.util.Collections;
import java.util.List;
import java.util.Objects;

/**
 * The PC the frame's picker names, the PCs behind it and whether it offers Work: what the last page that knew the PCs said. A page
 * without PCs of its own (Settings, a game) shows the same ones. The name survives a restart of the app; until a page has heard from
 * the PC again it counts as offline.
 */
public final class ShellPc {
    private static final String PREFS = "shell_pc", UUID = "uuid", NAME = "name";

    final String uuid;
    final String name;
    final boolean online;

    private static ShellPc shown;
    private static List<HostSheet.Row> rows = Collections.emptyList();
    /** The PC that offers Work; compared with the shown one, so a stale answer never opens another PC's. */
    private static String workOn;

    private ShellPc(String uuid, String name, boolean online) {
        this.uuid = uuid;
        this.name = name == null ? "" : name;
        this.online = online;
    }

    /** The PC to name now; null while the app knows none. */
    static ShellPc shown(Context context) {
        if (shown != null) return shown;
        SharedPreferences saved = context.getSharedPreferences(PREFS, Context.MODE_PRIVATE);
        String uuid = saved.getString(UUID, null);
        return uuid == null ? null : new ShellPc(uuid, saved.getString(NAME, ""), false);
    }

    /** The UUID of the PC to name now, for a page without one of its own; null for none. */
    public static String uuid(Context context) {
        ShellPc now = shown(context);
        return now == null ? null : now.uuid;
    }

    /** What stands behind the picker. */
    static List<HostSheet.Row> rows() {
        return rows;
    }

    /** A page that knows the PCs says which one the picker names, and all it can switch to. Null for no PC at all. */
    static void publish(Context context, HomeModel.HostCard card, List<HostSheet.Row> all) {
        rows = new ArrayList<>(all);
        ShellPc before = shown(context);
        shown = card == null ? null : new ShellPc(card.uuid, card.name, card.online);
        if (before == null ? card == null : card != null && before.uuid.equals(card.uuid) && before.name.equals(card.name)) return;
        SharedPreferences.Editor edit = context.getSharedPreferences(PREFS, Context.MODE_PRIVATE).edit();
        if (card == null) edit.clear();
        else edit.putString(UUID, card.uuid).putString(NAME, card.name);
        edit.apply();
    }

    public static void publishWork(String uuid, boolean offered) {
        if (offered) workOn = uuid;
        else if (Objects.equals(workOn, uuid)) workOn = null;
    }

    public static boolean offersWork() {
        return workPc() != null;
    }

    /** The PC whose Work the bar leads to, or null while the one named offers none. */
    public static String workPc() {
        return workOn != null && shown != null && shown.online && workOn.equals(shown.uuid) ? workOn : null;
    }

    /** For tests: a process that has just started. */
    static void forget() {
        shown = null;
        rows = Collections.emptyList();
        workOn = null;
    }
}

package com.limelight.console;

import android.app.Activity;
import android.graphics.drawable.GradientDrawable;
import android.text.TextUtils;
import android.view.View;
import android.view.ViewGroup;
import android.widget.TextView;

import androidx.activity.ComponentActivity;

import com.google.android.material.color.MaterialColors;
import com.limelight.R;
import com.limelight.nvstream.http.ComputerDetails;
import com.limelight.ui.ShellBar;
import com.limelight.ui.ShellTopBar;

import java.util.ArrayList;
import java.util.List;
import java.util.Map;

/**
 * The frame's PC picker on a page that has no PCs of its own: it names the PC Games shows, or the one the page is about, and a press
 * lists them all. The one picked opens with its games. Home and All games fill the picker themselves ({@link HostCapsule}).
 */
public final class PcPicker {
    /** What the picker of a page keeps. */
    private static final class State {
        HostSheet sheet;
        /** The PC the page is about; null on a page about none. */
        HomeModel.HostCard own;
    }

    private PcPicker() {
    }

    public static void attach(Activity activity) {
        View picker = activity.findViewById(R.id.home_pc);
        if (picker != null) picker.setTag(R.id.home_pc, new State());
    }

    /** The page fills the picker itself from here on. */
    static void own(View picker) {
        if (picker != null) picker.setTag(R.id.home_pc, null);
    }

    /** The page is about this PC: the picker names it. */
    public static void show(Activity activity, String uuid, String name, boolean online) {
        State state = stateOf(activity);
        if (state == null || uuid == null) return;
        state.own = new HomeModel.HostCard(uuid, name == null ? "" : name, online ? HomeModel.HostLine.GAMES : HomeModel.HostLine.OFFLINE, 0, online);
        refresh(activity);
    }

    /**
     * The PCs page's PCs, for the picker of every page: this page may be open before Home has asked any of them. Only paired ones
     * count, and the one named so far stays while it is as reachable as the others. {@code games} are the ones running, by PC.
     */
    public static void publish(Activity activity, List<ComputerDetails> pcs, Map<String, String> games) {
        ShellPc before = ShellPc.shown(activity);
        HomeModel.HostCard shown = null;
        List<ComputerDetails> paired = new ArrayList<>();
        List<HomeModel.HostCard> cards = new ArrayList<>();
        for (ComputerDetails known : pcs) {
            ComputerDetails pc = HostFeed.asPaired(known);
            if (pc == null) continue;
            paired.add(pc);
            boolean online = pc.state == ComputerDetails.State.ONLINE;
            HomeModel.HostCard card = new HomeModel.HostCard(pc.uuid, pc.displayName(),
                    online ? HomeModel.HostLine.GAMES : HomeModel.HostLine.OFFLINE, 0, online);
            cards.add(card);
            boolean named = before != null && before.uuid.equals(card.uuid);
            if (shown == null || card.online && !shown.online || card.online == shown.online && named) shown = card;
        }
        List<HostSheet.Row> rows = new ArrayList<>();
        for (int i = 0; i < cards.size(); i++) {
            rows.add(HostSheet.rowOf(activity, cards.get(i), paired.get(i), games.get(cards.get(i).uuid), cards.get(i) == shown));
        }
        ShellPc.publish(activity, shown, rows);
        refresh(activity);
    }

    /**
     * Names {@code card} and says whether it answers; gone while there is no PC to name. {@code choice}: {@code open} shows several
     * PCs to choose from.
     */
    static void show(View picker, HomeModel.HostCard card, boolean choice, View.OnClickListener open) {
        if (picker == null) return;
        if (card == null) {
            place(picker, View.GONE);
            return;
        }
        TextView name = picker.findViewById(R.id.home_pc_name);
        if (!TextUtils.equals(name.getText(), card.name)) {
            name.setText(card.name);
            // Its width is the row's to share out, so a new text alone asks for neither more room nor less.
            name.requestLayout();
        }
        GradientDrawable dot = new GradientDrawable();
        dot.setShape(GradientDrawable.OVAL);
        dot.setColor(MaterialColors.getColor(picker, card.online ? R.attr.glassOk : R.attr.glassOffline));
        picker.findViewById(R.id.home_pc_dot).setBackground(dot);
        picker.setContentDescription(card.name + ", " + picker.getContext().getString(card.online ? R.string.pc_status_online : R.string.pc_offline));
        picker.setOnClickListener(open);
        ShellTopBar.markChoice(picker, choice);
        place(picker, View.VISIBLE);
    }

    private static void place(View picker, int visibility) {
        if (picker.getVisibility() == visibility) return;
        picker.setVisibility(visibility);
        ShellBar.onPicker(picker);
    }

    private static State stateOf(Activity activity) {
        View picker = activity.findViewById(R.id.home_pc);
        return picker != null && picker.getTag(R.id.home_pc) instanceof State ? (State) picker.getTag(R.id.home_pc) : null;
    }

    /** Whether the page has another PC to choose than this one. */
    private static boolean hasOther(GameDetailActivity game, String uuid) {
        for (HostSheet.Row row : ShellPc.rows()) if (!row.card.uuid.equals(uuid)) return true;
        if (game == null) return false;
        for (ComputerDetails pc : game.pickerHosts()) if (!uuid.equals(pc.uuid) && HostFeed.asPaired(pc) != null) return true;
        return false;
    }

    public static void refresh(Activity activity) {
        State state = stateOf(activity);
        if (state == null) return;
        View picker = activity.findViewById(R.id.home_pc);
        ShellPc pc = ShellPc.shown(activity);
        HomeModel.HostCard card = state.own != null ? state.own : pc == null ? null
                : new HomeModel.HostCard(pc.uuid, pc.name, pc.online ? HomeModel.HostLine.GAMES : HomeModel.HostLine.OFFLINE, 0, pc.online);
        GameDetailActivity game = activity instanceof GameDetailActivity ? (GameDetailActivity) activity : null;
        show(picker, card, card != null && hasOther(game, card.uuid), v -> {
            List<HostSheet.Row> rows = new ArrayList<>();
            for (HostSheet.Row row : ShellPc.rows()) rows.add(row.current(row.card.uuid.equals(card.uuid)));
            if (game != null) {
                rows.removeIf(row -> row.card.uuid.equals(card.uuid));
                rows.add(0, HostSheet.rowOf(activity, card, null, null, true));
                for (ComputerDetails candidate : game.pickerHosts()) {
                    if (HostFeed.asPaired(candidate) == null || rows.stream().anyMatch(row -> row.card.uuid.equals(candidate.uuid))) continue;
                    boolean online = candidate.state == ComputerDetails.State.ONLINE;
                    HomeModel.HostCard other = new HomeModel.HostCard(candidate.uuid, candidate.displayName(),
                            online ? HomeModel.HostLine.GAMES : HomeModel.HostLine.OFFLINE, 0, online);
                    rows.add(HostSheet.rowOf(activity, other, candidate, null, false));
                }
            }
            ViewGroup frame = activity.findViewById(R.id.glass_host);
            if (rows.isEmpty() || frame == null || !(activity instanceof ComponentActivity)) {
                if (state.own == null) HostCapsule.openLibrary(activity, card.uuid, card.name);
                return;
            }
            if (state.sheet == null) state.sheet = HostSheet.attach((ComponentActivity) activity, frame, picker);
            if (state.sheet.isOpen()) return;
            state.sheet.show(rows, picked -> {
                if (game != null) {
                    game.choosePc(picked);
                    return;
                }
                if (state.own != null && picked.uuid.equals(state.own.uuid)) return;
                HostCapsule.openLibrary(activity, picked.uuid, picked.name);
                // One PC's library makes way for the next.
                if (state.own != null) activity.finish();
            });
        });
    }
}

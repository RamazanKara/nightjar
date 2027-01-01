/**
 * The connected controllers as players, in the Control Center during a stream and in Settings before one: a press makes a
 * controller change places as its second line says, and the one that is selected for a moment vibrates briefly.
 */
package com.limelight.ui;

import android.content.Context;

import com.google.android.material.button.MaterialButton;
import com.limelight.R;
import com.limelight.binding.input.PlayerSource;
import com.limelight.nvstream.jni.NightjarInputJni;

import java.util.ArrayList;
import java.util.List;

public final class PlayerRows {
    /** What a page makes of a line: a tile or a row, with its two texts. */
    public interface Look {
        MaterialButton add(CharSequence title, CharSequence action);

        void write(MaterialButton line, CharSequence title, CharSequence action);
    }

    private final Context context;
    private final PlayerSource source;
    private final Look look;
    private final List<MaterialButton> lines = new ArrayList<>();
    private List<PlayerSource.Row> rows = new ArrayList<>();
    // The controller that says hello once its line has had the focus long enough, or has done so.
    private Runnable due;
    private int greeted;
    private boolean anyGreeted;

    public PlayerRows(Context context, PlayerSource source, Look look) {
        this.context = context;
        this.source = source;
        this.look = look;
        rows = source.rows();
        for (PlayerSource.Row row : rows) {
            MaterialButton line = look.add(title(context, row), action(context, row));
            int place = lines.size();
            lines.add(line);
            line.setOnClickListener(pressed -> press(place));
            android.view.View.OnFocusChangeListener before = line.getOnFocusChangeListener();
            line.setOnFocusChangeListener((view, focused) -> {
                if (before != null) before.onFocusChange(view, focused);
                focus(line, place, focused);
            });
        }
    }

    /** "Player 2: Xbox Controller". */
    public static String title(Context context, PlayerSource.Row row) {
        return context.getString(R.string.controller_player_line, row.player + 1, row.name);
    }

    /** What a press does: "Make Player 1", "Swap with Player 2". */
    static String action(Context context, PlayerSource.Row row) {
        return context.getString(row.to == 0 ? R.string.controller_player_first : R.string.controller_player_swap, row.to + 1);
    }

    public int count() {
        return lines.size();
    }

    List<MaterialButton> lines() {
        return lines;
    }

    /** What the connected controllers are now, in the same lines; false when it takes others. */
    public boolean refresh() {
        List<PlayerSource.Row> now = source.rows();
        if (now.size() != lines.size()) return false;
        rows = now;
        for (int i = 0; i < now.size(); i++) look.write(lines.get(i), title(context, now.get(i)), action(context, now.get(i)));
        return true;
    }

    private void press(int place) {
        if (place >= rows.size()) return;
        int id = rows.get(place).id;
        source.change(id);
        // First, so that the focus moving along with it does not make it say hello again.
        greeted = id;
        anyGreeted = true;
        source.hello(id);
        if (!refresh()) return;
        for (int i = 0; i < rows.size(); i++) {
            if (rows.get(i).id == id && !lines.get(i).isInTouchMode()) lines.get(i).requestFocus();
        }
    }

    private void focus(MaterialButton line, int place, boolean focused) {
        if (due != null) line.removeCallbacks(due);
        due = null;
        if (!focused || place >= rows.size()) return;
        int id = rows.get(place).id;
        if (anyGreeted && greeted == id) return;
        anyGreeted = false;
        due = () -> {
            due = null;
            if (!line.isFocused() || place >= rows.size() || rows.get(place).id != id) return;
            greeted = id;
            anyGreeted = true;
            source.hello(id);
        };
        line.postDelayed(due, NightjarInputJni.playersHello()[0]);
    }
}

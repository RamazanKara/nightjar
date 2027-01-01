/**
 * The connected controllers as players, in the Control Center during a stream and in Settings before one: a press makes a
 * controller Player 1, whose own line only says who it is, and the one that is selected for a moment vibrates briefly.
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
    /** What a page makes of a line: a tile or a row, with its two texts. Player 1's has no {@code action} (null). */
    public interface Look {
        MaterialButton add(CharSequence title, CharSequence action);

        void write(MaterialButton line, CharSequence title, CharSequence action);

        void rebuild();
    }

    private final Context context;
    private final PlayerSource source;
    private final Look look;
    private final List<MaterialButton> lines = new ArrayList<>();
    private List<PlayerSource.Row> rows = new ArrayList<>();
    // The controller that says hello once its line has had the focus long enough.
    private Runnable due;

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
            takePress(line, row);
            android.view.View.OnFocusChangeListener before = line.getOnFocusChangeListener();
            line.setOnFocusChangeListener((view, focused) -> {
                if (before != null) before.onFocusChange(view, focused);
                focus(line, place, focused);
            });
        }
    }

    /** "Player 2: Xbox Controller". */
    public static String title(Context context, PlayerSource.Row row) {
        return context.getString(R.string.controller_player_line, row.player + 1, NightjarInputJni.playersName(row.name));
    }

    /** What a press does: "Make Player 1"; null for Player 1. */
    static String action(Context context, PlayerSource.Row row) {
        return row.to < 0 ? null : context.getString(R.string.controller_player_first, row.to + 1);
    }

    // The focus passes Player 1's line by.
    private static void takePress(MaterialButton line, PlayerSource.Row row) {
        line.setFocusable(row.to >= 0);
        line.setClickable(row.to >= 0);
        if (line instanceof ChoiceButton choice) choice.announceAsText(row.to < 0);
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
        for (int i = 0; i < now.size(); i++) {
            look.write(lines.get(i), title(context, now.get(i)), action(context, now.get(i)));
            takePress(lines.get(i), now.get(i));
        }
        return true;
    }

    private void press(int place) {
        if (place >= rows.size() || rows.get(place).to < 0) return;
        int id = rows.get(place).id;
        MaterialButton line = lines.get(place);
        boolean focused = line.isFocused();
        // The line has the one that was Player 1 now, and that one stays still.
        forget(line);
        if (source.change(id)) source.hello(id);
        if (!refresh()) {
            look.rebuild();
            return;
        }
        // The first line can be pressed while Player 1 is away, and takes no focus from then on.
        if (focused && !line.isFocusable()) {
            MaterialButton next = lines.get(1);
            next.requestFocus();
            forget(next);
        }
    }

    private void forget(MaterialButton line) {
        if (due != null) line.removeCallbacks(due);
        due = null;
    }

    private void focus(MaterialButton line, int place, boolean focused) {
        forget(line);
        if (!focused || place >= rows.size()) return;
        due = () -> {
            due = null;
            if (line.isAttachedToWindow() && line.isFocused() && place < rows.size()) source.hello(rows.get(place).id);
        };
        line.postDelayed(due, NightjarInputJni.playersHello()[0]);
    }
}

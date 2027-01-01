/** "Who is Player 1" of the Controller settings: the connected controllers in the order the next stream numbers them. */
package com.limelight.preferences;

import android.app.Activity;

import com.google.android.material.button.MaterialButton;
import com.limelight.R;
import com.limelight.binding.input.ConnectedPlayers;
import com.limelight.binding.input.PlayerSource;
import com.limelight.ui.ActionSheet;
import com.limelight.ui.PlayerRows;

final class PlayerOrderSheet {
    static final String KEY = "controller_players";

    private PlayerOrderSheet() { }

    /** The row is there only while two controllers can change places. */
    static void showRow(StreamSettingsFragment fragment) {
        fragment.setShown(KEY, !new ConnectedPlayers(fragment.getActivity()).rows().isEmpty());
    }

    /** Each player on a line of the row. */
    static CharSequence summary(Activity activity) {
        StringBuilder names = new StringBuilder();
        for (PlayerSource.Row player : new ConnectedPlayers(activity).rows()) {
            if (names.length() > 0) names.append('\n');
            names.append(PlayerRows.title(activity, player));
        }
        return names;
    }

    static ActionSheet show(Activity activity, Runnable changed) {
        ActionSheet sheet = new ActionSheet(activity, activity.getString(R.string.title_controller_players));
        sheet.setSubtitle(activity.getString(R.string.controller_players_help));
        // Two sentences, whole on every width.
        sheet.subtitle().setSingleLine(false);
        new PlayerRows(activity, new ConnectedPlayers(activity), new PlayerRows.Look() {
            private boolean claimed;

            @Override public MaterialButton add(CharSequence title, CharSequence action) {
                MaterialButton line = action == null ? sheet.addAction(R.drawable.ic_gamepad, title)
                        : sheet.addAction(R.drawable.ic_gamepad, title, action);
                // Player 1's line takes no focus.
                if (action != null && !claimed) {
                    sheet.setFirstAction(line);
                    claimed = true;
                }
                return line;
            }

            @Override public void write(MaterialButton line, CharSequence title, CharSequence action) {
                if (action == null) line.setText(title);
                else sheet.setActionText(line, title, action);
            }
        });
        sheet.setOnDismissListener(closed -> changed.run());
        sheet.show();
        return sheet;
    }
}

/** "Who is Player 1" of the Controller settings: the connected controllers in the order the next stream numbers them. */
package com.limelight.preferences;

import android.app.Activity;
import android.content.BroadcastReceiver;
import android.content.Context;
import android.content.Intent;
import android.content.IntentFilter;
import android.hardware.input.InputManager;
import android.hardware.usb.UsbManager;
import android.os.Build;

import com.google.android.material.button.MaterialButton;
import com.limelight.R;
import com.limelight.binding.input.ConnectedPlayers;
import com.limelight.binding.input.PlayerSource;
import com.limelight.ui.ActionSheet;
import com.limelight.ui.PlayerRows;

final class PlayerOrderSheet {
    static final String PLAYERS = "controller_players";

    private PlayerOrderSheet() { }

    /** The row is there only while two controllers can change places. */
    static void showRow(StreamSettingsFragment fragment) {
        Activity activity = fragment.getActivity();
        android.preference.Preference row = fragment.findPreference(PLAYERS);
        if (row != null) row.setTitle(title(activity));
        fragment.setShown(PLAYERS, !new ConnectedPlayers(activity).rows().isEmpty());
    }

    static String title(Activity activity) {
        return activity.getString(R.string.title_controller_players,
                ConnectedPlayers.first(PreferenceConfiguration.readPreferences(activity)) + 1);
    }

    /** Driver-only USB gamepads do not trigger Android's input-device listener. */
    static Runnable watchUsb(Activity activity, Runnable changed) {
        BroadcastReceiver receiver = new BroadcastReceiver() {
            @Override public void onReceive(Context context, Intent intent) { changed.run(); }
        };
        IntentFilter filter = new IntentFilter(UsbManager.ACTION_USB_DEVICE_ATTACHED);
        filter.addAction(UsbManager.ACTION_USB_DEVICE_DETACHED);
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU) {
            activity.registerReceiver(receiver, filter, Context.RECEIVER_NOT_EXPORTED);
        } else {
            activity.registerReceiver(receiver, filter);
        }
        return () -> activity.unregisterReceiver(receiver);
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
        ActionSheet sheet = new ActionSheet(activity, title(activity));
        sheet.setSubtitle(activity.getString(R.string.controller_players_help,
                ConnectedPlayers.first(PreferenceConfiguration.readPreferences(activity)) + 1));
        // Two sentences, whole on every width.
        sheet.subtitle().setSingleLine(false);
        InputManager input = (InputManager) activity.getSystemService(Context.INPUT_SERVICE);
        class Page implements PlayerRows.Look, InputManager.InputDeviceListener {
            private PlayerRows rows;

            void refresh() {
                if (sheet.isShowing() && !rows.refresh()) rebuild();
            }

            @Override public void onInputDeviceAdded(int id) { refresh(); }
            @Override public void onInputDeviceRemoved(int id) { refresh(); }
            @Override public void onInputDeviceChanged(int id) { refresh(); }

            @Override public void rebuild() {
                sheet.clearActions();
                claimed = false;
                rows = new PlayerRows(activity, new ConnectedPlayers(activity), this);
                if (rows.count() == 0) sheet.dismiss();
                else sheet.focusFirstAction();
            }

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
        }
        Page page = new Page();
        page.rebuild();
        if (page.rows.count() == 0) {
            changed.run();
            return sheet;
        }
        Runnable stopUsb = watchUsb(activity, page::refresh);
        if (input != null) input.registerInputDeviceListener(page, null);
        sheet.setOnDismissListener(closed -> {
            stopUsb.run();
            if (input != null) input.unregisterInputDeviceListener(page);
            changed.run();
        });
        sheet.show();
        return sheet;
    }
}

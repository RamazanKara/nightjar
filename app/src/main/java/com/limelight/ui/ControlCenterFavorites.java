/** The Control Center's first page, edited with the same sheet in Settings and on Quick. */
package com.limelight.ui;

import android.app.Activity;
import android.content.Context;
import android.content.SharedPreferences;
import android.preference.PreferenceManager;

import com.google.android.material.button.MaterialButton;
import com.limelight.R;
import com.limelight.ui.StreamMenuModel.Refused;

import org.json.JSONException;
import org.json.JSONObject;

import java.util.Arrays;
import java.util.List;
import java.util.Map;

public final class ControlCenterFavorites {
    public static final String FAVORITES_KEY = "control_center_favorites";
    final boolean compact, automatic;
    final List<String> pins;
    final String saved;
    final String[] choices;
    private final int max;

    ControlCenterFavorites(String value, Integer slot, String id, Boolean layout) throws Refused {
        try {
            JSONObject answer = (JSONObject) StreamMenuModel.ask(new JSONObject().put("op", "favorites")
                    .put("saved", value).put("slot", slot).put("id", id).put("compact", layout));
            JSONObject row = answer.getJSONObject("row");
            compact = row.getBoolean("compact");
            automatic = row.getBoolean("automatic");
            pins = Arrays.asList(StreamMenuModel.strings(row.getJSONArray("pins")));
            choices = StreamMenuModel.strings(answer.getJSONArray("choices"));
            saved = answer.getString("saved");
            max = answer.getInt("max");
        } catch (JSONException | ClassCastException | NullPointerException e) {
            throw new Refused("invalid", String.valueOf(e));
        }
    }

    static ControlCenterFavorites read(Context context) {
        String value = PreferenceManager.getDefaultSharedPreferences(context).getString(FAVORITES_KEY, "");
        if (value.isEmpty()) return null;
        try {
            return new ControlCenterFavorites(value, null, null, null);
        } catch (Refused e) {
            return null;
        }
    }

    public static void show(Activity activity) {
        create(activity, activity).show();
    }

    public static ActionSheet create(Context context, Activity activity) {
        ActionSheet sheet = new ActionSheet(context, activity.getString(R.string.title_control_center_favorites));
        // Over a stream the context is only a theme: focus, the fold, a TV's edges and hidden bars ask the owner.
        sheet.setOwnerActivity(activity);
        sheet.subtitle().setSingleLine(false);
        sheet.subtitle().setMaxLines(3);
        SharedPreferences prefs = PreferenceManager.getDefaultSharedPreferences(activity);
        update(activity, sheet, prefs.getString(FAVORITES_KEY, ""), null, null, null);
        return sheet;
    }

    private static void update(Activity activity, ActionSheet sheet, String value, Integer slot, String id, Boolean layout) {
        sheet.clearActions();
        sheet.setBackHandler(null);
        sheet.setHeading(activity.getString(R.string.title_control_center_favorites));
        sheet.setSubtitle(activity.getString(R.string.summary_control_center_favorites));
        try {
            ControlCenterFavorites next = new ControlCenterFavorites(value, slot, id, layout);
            Map<String, String> labels = StreamMenuModel.labels();
            if (layout != null || slot != null) {
                SharedPreferences.Editor editor = PreferenceManager.getDefaultSharedPreferences(activity).edit();
                if (next.saved.isEmpty()) editor.remove(FAVORITES_KEY);
                else editor.putString(FAVORITES_KEY, next.saved);
                editor.apply();
                com.limelight.backup.ClientBackupManager.scheduleAutoSyncIfEnabled(activity);
            }
            next.fill(activity, sheet, labels, slot);
        } catch (Refused e) {
            sheet.addAction(R.drawable.ic_info, activity.getString(R.string.radial_wheel_unavailable)).setEnabled(false);
        }
        sheet.sizeActionsForTelevision();
        if (sheet.isShowing()) sheet.focusFirstAction();
    }

    private void fill(Activity activity, ActionSheet sheet, Map<String, String> labels, Integer focus) {
        MaterialButton compactButton = sheet.addToggle(sheet.addToggleRow(), R.drawable.ic_picture,
                activity.getString(R.string.overlay_compact), compact);
        compactButton.setOnClickListener(v -> update(activity, sheet, saved, null, null, !compact));
        for (int i = 0; i < Math.min(max, pins.size() + 1); i++) {
            final int at = i;
            boolean add = at == pins.size();
            int label = add ? R.string.pad_edit_add : title(pins.get(at), labels);
            String name = activity.getString(label == 0 ? R.string.radial_wheel_unavailable : label);
            MaterialButton button = sheet.addAction(add ? R.drawable.ic_add : R.drawable.ic_edit, (i + 1) + ". " + name);
            if (focus != null && focus == at) sheet.setFirstAction(button);
            button.setOnClickListener(v -> sheet.showActionPage(v, button.getText(), () -> {
                if (!add) sheet.addAction(R.drawable.ic_delete, activity.getString(R.string.profiles_home_remove))
                        .setOnClickListener(ignored -> update(activity, sheet, saved, at, "", null));
                for (String id : choices) {
                    int res = title(id, labels);
                    int position = pins.indexOf(id);
                    if (res == 0 || (add && position >= 0)) continue;
                    // Keep dormant pins editable. Rear presentation availability is a live stream capability.
                    String prefix = position < 0 ? "" : (position + 1) + ". ";
                    sheet.addAction(position < 0 ? R.drawable.ic_add : R.drawable.ic_check, prefix + activity.getString(res))
                            .setOnClickListener(ignored -> update(activity, sheet, saved, at, id, null));
                }
                sheet.sizeActionsForTelevision();
            }));
        }
        sheet.addAction(R.drawable.ic_refresh, activity.getString(R.string.stream_hotkey_reset))
                .setOnClickListener(v -> update(activity, sheet, "", null, null, false));
        sheet.addAction(R.drawable.ic_check, activity.getString(R.string.pad_edit_done)).setOnClickListener(v -> sheet.dismiss());
    }

    // Module rows use the same local resource as the live menu. Shared tiles already have short names.
    static int title(String id, Map<String, String> labels) {
        if ("rate_change".equals(id)) return 0; // Quality uses the current host’s live editor.
        if (labels.containsKey(id)) return StreamMenuCatalog.tileLabel(labels.get(id));
        return switch (id) {
            case "screenshot" -> R.string.stream_screenshot;
            case "mute_audio" -> R.string.settings_quick_sound;
            case "picture" -> R.string.control_center_picture;
            case "mouse_cursor" -> R.string.stream_cursor_show;
            case "keyboard_keys" -> R.string.pad_picker_keyboard;
            case "controls_below" -> R.string.title_osc_below;
            case "controls_layout" -> R.string.stream_controls_layout;
            case "cover_controls" -> R.string.cover_controls;
            case "mic_button" -> R.string.title_checkbox_mic_button;
            case "menu_button" -> R.string.title_floating_menu_button;
            case "game_controls" -> R.string.touch_layout_title;
            case "color_lut" -> R.string.stream_color_lut;
            case "video_scaling" -> R.string.video_scaling_title;
            case "picture_position" -> R.string.picture_position_title;
            case "flip_screen" -> R.string.stream_flip_screen;
            case "picture_in_picture" -> R.string.stream_picture_in_picture;
            case "automatic_quality" -> R.string.title_adaptive_quality;
            case "frame_generation" -> R.string.frame_generation_menu_title;
            case "monitor_switch" -> R.string.stream_switch_display;
            case "night_mode" -> R.string.stream_night_mode;
            case "headphone_surround" -> R.string.stream_headphone_surround;
            case "audio_haptics" -> R.string.stream_audio_haptics_menu;
            case "mic_input_device" -> R.string.stream_mic_input_menu;
            case "host_menu" -> R.string.stream_host_menu;
            case "privacy_curtain" -> R.string.stream_privacy_curtain;
            case "usb_devices" -> R.string.stream_usb_devices;
            case "waveform_haptics" -> R.string.stream_waveform_haptics_menu;
            case "controller_settings" -> R.string.controller_settings_menu;
            case "guests" -> R.string.guests_title;
            case "split_screen" -> R.string.split_screen;
            case "files" -> R.string.files_menu;
            case "host_web_ui" -> R.string.host_administration_menu;
            case "host_status" -> R.string.stream_host_status;
            case "reconnect" -> R.string.stream_reconnect;
            case "end_host_session" -> R.string.stream_end_session;
            case "save_clip" -> R.string.stream_dvr_save;
            case "record" -> R.string.stream_dvr_record_start;
            case "party_mix" -> R.string.party_audio_title;
            default -> 0;
        };
    }
}

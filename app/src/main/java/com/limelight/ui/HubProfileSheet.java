package com.limelight.ui;

import android.app.Activity;
import android.content.Context;
import android.widget.LinearLayout;

import com.limelight.R;
import com.limelight.nativeapi.HubSyncController;
import com.limelight.nvstream.http.ComputerDetails;
import com.limelight.nvstream.http.NvApp;
import com.limelight.nvstream.jni.Json;
import com.limelight.utils.Dialog;

import java.util.ArrayList;
import java.util.Collections;
import java.util.LinkedHashMap;
import java.util.LinkedHashSet;
import java.util.List;
import java.util.Map;
import java.util.Set;

/**
 * What a PC has set itself for this device and for its games, in Nightjar's zero-blur Material {@link ActionSheet} with full
 * D-pad/TV and TalkBack support.
 */
public final class HubProfileSheet {
    /** Where the PC keeps what it sets for this device in every game. */
    private static final int ALL_GAMES = 0;

    private HubProfileSheet() {}

    /** Whether there is something to open the sheet for: a PC that has set nothing gets no row leading to an empty sheet. */
    public static boolean hasContent(Context context, String hostUuid) {
        return !setOnPc(HubSyncController.lastState(context, hostUuid).snapshot).isEmpty();
    }

    /** Opens the sheet of what {@code computer} has set for this device and its games. */
    public static void show(Activity activity, ComputerDetails computer) {
        ActionSheet sheet = buildSheet(activity, computer);
        if (sheet != null) {
            sheet.show();
        }
    }

    static ActionSheet buildSheet(Activity activity, ComputerDetails computer) {
        if (activity == null || computer == null || computer.uuid == null) return null;
        ActionSheet sheet = new ActionSheet(activity, activity.getString(R.string.hub_sync_sheet_title));
        sheet.setSubtitle(computer.displayName());
        LinearLayout group = sheet.addGroup();
        addSetOnPc(activity, sheet, group, computer, setOnPc(HubSyncController.stateFor(activity, computer.uuid).snapshot));
        for (int i = 0; i < group.getChildCount(); i++) {
            android.view.View child = group.getChildAt(i);
            if (child instanceof com.google.android.material.button.MaterialButton
                    && child.isFocusable() && child.isEnabled()) {
                sheet.setFirstAction(child);
                break;
            }
        }
        return sheet;
    }

    /** The settings the PC has set, by the id of the game they count for, or {@link #ALL_GAMES}. */
    private static Map<Integer, Set<String>> setOnPc(Json.Obj snapshot) {
        Map<Integer, Set<String>> set = new LinkedHashMap<>();
        Json.Arr overrides = snapshot == null ? null : snapshot.optArray("host_overrides_summary");
        for (int i = 0; overrides != null && i < overrides.length(); i++) {
            Json.Obj entry = overrides.optObject(i);
            Json.Arr settings = entry == null ? null : entry.optArray("locked_keys");
            for (int j = 0; settings != null && j < settings.length(); j++) {
                String setting = settings.optString(j, "");
                // A game can come twice: with what is set for it, and with what is set for it on this device.
                if (!setting.isEmpty()) {
                    set.computeIfAbsent((int) entry.optLong("app_id", ALL_GAMES), id -> new LinkedHashSet<>()).add(setting);
                }
            }
        }
        return set;
    }

    /** What counts in every game comes first, then the games by name. A row's press says what goes before what. */
    private static void addSetOnPc(Activity activity, ActionSheet sheet, LinearLayout group, ComputerDetails computer,
                                   Map<Integer, Set<String>> set) {
        List<Integer> games = new ArrayList<>(set.keySet());
        games.remove((Integer) ALL_GAMES);
        Map<Integer, NvApp> known = games.isEmpty() ? Collections.emptyMap() : HubSyncController.loadKnownApps(activity, computer);
        Map<Integer, String> names = new LinkedHashMap<>();
        for (int id : games) {
            NvApp game = known.get(id);
            names.put(id, game != null ? game.getAppName() : activity.getString(R.string.host_details_running_app, id));
        }
        games.sort((a, b) -> names.get(a).compareToIgnoreCase(names.get(b)));
        if (set.containsKey(ALL_GAMES)) {
            addSetRow(activity, sheet, group, R.drawable.ic_monitor, activity.getString(R.string.console_all_games_title), set.get(ALL_GAMES));
        }
        for (int id : games) addSetRow(activity, sheet, group, R.drawable.ic_gamepad, names.get(id), set.get(id));
    }

    private static void addSetRow(Activity activity, ActionSheet sheet, LinearLayout group, int icon, String game, Set<String> set) {
        // Two of the PC's settings can be one here: HEVC and AV1 are both the codec.
        Set<String> names = new LinkedHashSet<>();
        for (String setting : set) names.add(name(activity, setting));
        sheet.addAction(group, icon, ActionSheetRows.withNote(sheet.getContext(), game, String.join(", ", names))).setOnClickListener(v ->
                Dialog.displayInformation(activity, game, activity.getString(R.string.hub_override_explain) + "\n\n• " + String.join("\n• ", names)));
    }

    /** What Nightjar calls one of the PC's settings that it has as well. Any other keeps the PC's own name for it. */
    private static String name(Context context, String setting) {
        int name = switch (setting) {
            case "max_bitrate", "bitrate_adaptation" -> R.string.title_seekbar_bitrate;
            case "hevc_mode", "av1_mode" -> R.string.title_video_format;
            case "dd_hdr_option" -> R.string.title_enable_hdr;
            case "rtx_hdr" -> R.string.title_rtx_hdr;
            case "rtx_video" -> R.string.title_rtx_video;
            case "dd_resolution_option", "dd_manual_resolution" -> R.string.title_resolution_list;
            case "dd_refresh_rate_option", "dd_manual_refresh_rate" -> R.string.settings_category_refresh;
            case "virtual_display_mode", "dd_activate_virtual_display" -> R.string.title_virtual_display;
            case "dd_virtual_display_scale" -> R.string.title_virtual_display_dpi;
            case "phase_lock" -> R.string.title_phase_lock;
            case "fec_percentage" -> R.string.title_fec_choice;
            case "stream_preset" -> R.string.game_preset_title;
            case "stream_audio" -> R.string.settings_section_audio;
            case "play_audio_on_pc" -> R.string.title_checkbox_host_audio;
            case "audio_night_mode" -> R.string.stream_night_mode;
            case "audio_headphone_surround" -> R.string.stream_headphone_surround;
            case "stream_mic" -> R.string.stream_microphone;
            case "controller" -> R.string.title_controllers;
            case "gamepad" -> R.string.title_list_emulated_controller;
            case "keyboard" -> R.string.settings_category_keyboard;
            case "keyboard_layout" -> R.string.pc_keyboard_layout_title;
            case "mouse" -> R.string.stream_tile_mouse;
            case "client_cursor" -> R.string.title_checkbox_local_mouse_cursor;
            case "native_touchpad" -> R.string.title_native_touchpad;
            case "touch_mode" -> R.string.stream_touch_mode;
            case "privacy_curtain_mode" -> R.string.stream_privacy_curtain;
            default -> 0;
        };
        return name == 0 ? setting : context.getString(name);
    }
}

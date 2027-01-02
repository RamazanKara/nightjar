package com.limelight.preferences;

import android.content.Context;
import android.content.SharedPreferences;
import android.os.Build;
import android.preference.ListPreference;
import android.preference.Preference;
import android.preference.PreferenceCategory;
import android.preference.PreferenceScreen;
import android.preference.TwoStatePreference;
import android.text.TextUtils;
import android.view.Display;
import android.widget.ListView;

import com.limelight.R;
import com.limelight.binding.input.WheelSlots;
import com.limelight.binding.input.touch.TouchMode;
import com.limelight.binding.video.DisplayFrameRatePolicy;
import com.limelight.binding.video.GpuDriverStore;
import com.limelight.binding.video.PerformanceHudConfig;
import com.limelight.console.GameInfo;
import com.limelight.console.OpenPlay;
import com.limelight.ui.AppTheme;
import com.limelight.ui.NavigationDialogBuilder;
import com.limelight.ui.PicturePosition;
import com.limelight.ui.VideoScaling;
import com.limelight.utils.UiHelper;

import java.util.List;
import java.util.Map;

/**
 * Customized settings, the second entry of Settings' overview: every setting that is not at its default, from all sections, under
 * the section and group it is in. A row leads to the setting itself, as a search result does, and Back returns here. Desktop
 * Nightjar has it as the "Customized only" switch under its search field (Launcher::customized_switch).
 */
final class SettingsCustomized {
    static final String SECTION = "customized";
    /** The row that says nothing is changed. */
    static final String NOTHING_CHANGED = "customized_empty";

    private SettingsCustomized() { }

    static boolean showing(StreamSettings activity) {
        return SECTION.equals(activity.section) && activity.searchQuery.isEmpty();
    }

    /** Lists every saved override, including inactive choices whose parents can be turned back on. */
    static void fill(StreamSettingsFragment fragment, PreferenceScreen screen) {
        Context context = fragment.getActivity();
        SharedPreferences prefs = fragment.getPreferenceManager().getSharedPreferences();
        Map<String, ?> stored = prefs.getAll();
        for (Map.Entry<PreferenceCategory, List<Preference>> entry : fragment.searchCategories.entrySet()) {
            // Quick settings writes the settings of other sections, which are listed there.
            if (SettingsEssentials.SECTION.equals(StreamSettings.sectionOf(entry.getKey().getKey()))) continue;
            PreferenceCategory group = null;
            for (Preference pref : entry.getValue()) {
                String key = pref.getKey();
                if (fragment.hidden.contains(key) || !changed(context, key, prefs, stored)) continue;
                if (group == null) {
                    group = new PreferenceCategory(context);
                    group.setTitle(StreamSettingsSearchAndSummaries.heading(fragment, entry.getKey()));
                    screen.addPreference(group);
                }
                Preference row = StreamSettingsSearchAndSummaries.link(fragment, pref);
                if (pref instanceof TwoStatePreference) {
                    row.setSummary(state(context, (TwoStatePreference) pref, stored.get(key), row.getSummary()));
                } else if (SwitchPairChoice.SOUND_DESTINATION.key.equals(key)) {
                    row.setSummary(SwitchPairChoice.soundDestinationLabel(context, prefs));
                }
                SettingRules.Block block = fragment.blocked.get(key);
                if (block != null) {
                    // The original row is disabled. Offer its parent and a reset of just this override.
                    Preference parent = fragment.allPreferences.get(block.parent);
                    Preference.OnPreferenceClickListener openParent = row.getOnPreferenceClickListener();
                    row.setOnPreferenceClickListener(clicked -> {
                        NavigationDialogBuilder dialog = new NavigationDialogBuilder(context).startOnCancel();
                        dialog.setTitle(row.getTitle()).setMessage(row.getSummary())
                                .setNegativeButton(android.R.string.cancel, null)
                                .setNeutralButton(R.string.dialog_reset_settings_confirm, (d, which) -> reset(fragment, row, prefs, pref));
                        if (parent != null) dialog.setPositiveButton(parent.getTitle(), (d, which) -> openParent.onPreferenceClick(row));
                        UiHelper.showDialog(fragment.getActivity(), dialog.create());
                        return true;
                    });
                }
                group.addPreference(row);
            }
        }
        if (screen.getPreferenceCount() > 0) return;
        Preference none = new Preference(context);
        none.setKey(NOTHING_CHANGED);
        none.setTitle(R.string.settings_customized_empty);
        none.setSummary(R.string.settings_customized_empty_help);
        none.setSelectable(false);
        screen.addPreference(none);
    }

    /** A switch's value in words, since its row here has no switch, then what its own row says under its name. */
    private static CharSequence state(Context context, TwoStatePreference pref, Object stored, CharSequence summary) {
        boolean on = stored instanceof Boolean ? (Boolean) stored : pref.isChecked();
        String state = context.getString(on ? R.string.stream_enabled : R.string.stream_disabled);
        return TextUtils.isEmpty(summary) ? state : state + "\n" + summary;
    }

    /** Reset the backing values together, leaving the parent and sibling controls untouched. */
    private static void reset(StreamSettingsFragment fragment, Preference row, SharedPreferences prefs, Preference pref) {
        ListView list = fragment.getView() == null ? null : fragment.getView().findViewById(android.R.id.list);
        String neighbor = list == null || list.isInTouchMode() ? null : neighborOf(list, row.getKey());
        String key = pref.getKey();
        SharedPreferences.Editor editor = prefs.edit();
        SwitchPairChoice pair = SwitchPairChoice.forKey(key);
        if (pair != null) {
            editor.remove(pair.firstKey).remove(pair.secondKey);
        } else if (SettingRules.HUD_CUSTOMIZE.equals(key)) {
            PerformanceHudConfig.defaults().save(editor);
        } else if ("radial_wheel_places".equals(key)) {
            editor.remove(WheelSlots.PREF);
        } else if (com.limelight.binding.input.PadCombos.PREF.equals(key)) {
            editor.remove(com.limelight.binding.input.PadCombos.PREF);
        } else {
            editor.remove(key);
            if (LowerRefreshChoice.REDUCE_REFRESH_RATE.equals(key)) editor.remove(LowerRefreshChoice.CONTENT_RATE);
        }
        editor.apply();
        showDefault(pref);
        // The preferences listener rebuilds the list, sometimes removing a category heading too.
        if (neighbor != null) list.post(() -> {
            if (!fragment.isAdded() || !showing((StreamSettings) fragment.getActivity())) return;
            int position = StreamSettings.RootFragment.positionOf(list, neighbor);
            if (position < 0) return;
            list.requestFocus();
            StreamSettingsNavigation.selectInPlace(list, position);
        });
    }

    /** Prefer the next row at the same distance. Skip headings and fall back to the previous row at the end. */
    private static String neighborOf(ListView list, String key) {
        int position = StreamSettings.RootFragment.positionOf(list, key);
        if (position < 0) return null;
        for (int delta = 1; delta < list.getCount(); delta++) {
            for (int index : new int[] {position + delta, position - delta}) {
                if (index >= 0 && index < list.getCount() && list.getAdapter().isEnabled(index)) {
                    return ((Preference) list.getItemAtPosition(index)).getKey();
                }
            }
        }
        return null;
    }

    /** Refresh a cached widget without turning an implicit default into a saved override. */
    static void showDefault(Preference pref) {
        String standard = SettingRules.defaultValue(pref.getContext(), pref.getKey());
        if (standard == null || pref instanceof StoredChoicePreference) return;
        boolean persistent = pref.isPersistent();
        pref.setPersistent(false);
        try {
            if (pref instanceof TwoStatePreference) {
                ((TwoStatePreference) pref).setChecked(Boolean.parseBoolean(standard));
            } else if (pref instanceof ListPreference) {
                ((ListPreference) pref).setValue(standard);
            }
        } finally {
            pref.setPersistent(persistent);
        }
    }

    /**
     * Whether a setting is not at its default. Beyond {@link SettingRules#changed}, which compares with preferences.xml: the size and
     * frame rate start at this screen's own, and some rows keep their choice under other keys or outside the settings.
     */
    static boolean changed(Context context, String key, SharedPreferences prefs, Map<String, ?> stored) {
        switch (key) {
            case PreferenceConfiguration.RESOLUTION_PREF_STRING:
                if (!prefs.contains(PreferenceConfiguration.RESOLUTION_FOLLOWS_SCREEN_PREF_STRING)) break;
                return !prefs.getBoolean(PreferenceConfiguration.RESOLUTION_FOLLOWS_SCREEN_PREF_STRING, false);
            case PreferenceConfiguration.FPS_PREF_STRING:
                return prefs.contains(key) && PreferenceResolution.parseFps(PreferenceResolution.safeString(prefs, key, null))
                        != DisplayFrameRatePolicy.streamFrameRate(PreferenceResolution.panelMaxRefreshRate(context));
            case PreferenceConfiguration.BITRATE_PREF_STRING:
                return PreferenceResolution.isBitrateUserSet(prefs) || !AutoBitrateChoice.PC.equals(AutoBitrateChoice.read(prefs));
            case VideoScaling.PREF:
                return StreamSettingsSearchAndSummaries.storedVideoScaling(prefs) != VideoScaling.FIT;
            case PicturePosition.PREF:
                Display display = PreferenceConfiguration.activeDisplay(context);
                if (display == null) return false;
                int[] offset = PicturePosition.screenOffset(prefs, display);
                return offset[0] != 0 || offset[1] != 0;
            case TouchMode.PREF:
                return StreamSettingsSearchAndSummaries.storedTouchMode(prefs) != TouchMode.TRACKPAD;
            case StreamSettings.MOUSE_MODE_KEY:
                return MouseModeChoice.offered(context) && MouseModeChoice.read(context, prefs) != MouseModeChoice.AUTOMATIC;
            case StreamSettings.CONTROLLERS_KEY:
                return ControllersChoice.read(prefs) != ControllersChoice.PLAYER_EACH;
            case AppTheme.THEME:
                return ThemeChoice.read(prefs) != ThemeChoice.SYSTEM;
            case OpenPlay.SETTING:
                return !StartScreenChoice.HOME.equals(StartScreenChoice.read(prefs));
            case PreferenceConfiguration.LANGUAGE_PREF_STRING:
                // Android keeps an app's language itself from 13 on (LanguagePreference).
                if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU) {
                    return !context.getSystemService(android.app.LocaleManager.class).getApplicationLocales().isEmpty();
                }
                break;
            case "controller_button_mapping":
                return !ControllerMapLayers.mainModels(context).isEmpty();
            case "gpu_driver":
                return GpuDriverStore.selected(context) != null;
            case "game_info_steamgriddb":
                return !GameInfo.keyPrefs(context).getString(GameInfo.KEY_STEAMGRIDDB, "").trim().isEmpty();
            case "game_info_igdb_client_id":
                return !GameInfo.keyPrefs(context).getString(GameInfo.KEY_IGDB_ID, "").trim().isEmpty();
            default:
                break;
        }
        return SettingRules.changed(context, key, prefs, stored);
    }
}

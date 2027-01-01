package com.limelight.preferences;

import android.app.Activity;
import android.content.Context;
import android.content.Intent;
import android.content.SharedPreferences;
import android.os.Build;
import android.preference.ListPreference;
import android.preference.Preference;
import android.preference.PreferenceCategory;
import android.preference.PreferenceGroup;
import android.preference.PreferenceScreen;
import android.preference.SwitchPreference;
import android.text.TextUtils;
import android.widget.TextView;

import com.limelight.LimeLog;
import com.limelight.R;
import com.limelight.binding.input.touch.TouchMode;
import com.limelight.binding.video.DecoderBenchmark;
import com.limelight.binding.video.GpuDriverStore;
import com.limelight.binding.video.PyroWaveDecoderRenderer;
import com.limelight.ui.AppTheme;
import com.limelight.ui.VideoScaling;
import com.limelight.utils.HdrCalibrationStore;

import java.util.ArrayList;
import java.util.Arrays;
import java.util.List;
import java.util.Map;

/**
 * Search result filtering, live value summaries, codec help messages, and when-reason annotations
 * for {@link StreamSettings.SettingsFragment}.
 */
final class StreamSettingsSearchAndSummaries {
    /** The row that says a search found nothing. */
    static final String NOTHING_FOUND = "search_empty";

    private StreamSettingsSearchAndSummaries() { }

    /** What an empty search offers: the connection test, the controller's buttons and Help. */
    private static final String[] INSTEAD = {StreamSettings.NETWORK_TESTS_KEY, "controller_button_mapping", "help"};

    // Every category is built first so the device checks below can find their preferences
    static void filterPreferences(StreamSettingsFragment fragment) {
        StreamSettings activity = (StreamSettings) fragment.getActivity();
        PreferenceScreen screen = fragment.getPreferenceManager().createPreferenceScreen(activity);
        String query = activity.searchQuery;
        if (!query.isEmpty()) {
            fragment.prepareSearchSummaries();
        }
        String section = StreamSettings.normalizeSection(
                fragment.getArguments() == null ? null : fragment.getArguments().getString(StreamSettingsFragment.ARG_SECTION));
        boolean essentials = SettingsEssentials.showing(activity);
        boolean customized = SettingsCustomized.showing(activity);
        // Its rows show the settings' values, as results do.
        if (customized) fragment.prepareSearchSummaries();
        String[] categories = StreamSettings.SECTIONS.get(section);
        int resultCount = 0;
        if (!com.limelight.ui.PluginSession.supported() && !query.isEmpty()
                && SettingsSearch.matches(query, fragment.getString(R.string.plugin_title),
                        fragment.getString(R.string.plugin_subtitle), null)) {
            Preference why = new Preference(activity);
            why.setTitle(R.string.plugin_title);
            why.setSummary(R.string.plugin_android);
            why.setSelectable(false);
            screen.addPreference(why);
            resultCount++;
        }
        if (!query.isEmpty() && SettingsSearch.matches(query, fragment.getString(R.string.stream_presets),
                fragment.getString(R.string.stream_presets_help),
                String.join(" ", fragment.getResources().getStringArray(R.array.stream_preset_names)))) {
            Preference presets = new Preference(activity);
            presets.setTitle(R.string.stream_presets);
            presets.setOnPreferenceClickListener(pref -> {
                ((StreamSettings) fragment.getActivity()).openSearchResult(null, "stream_presets");
                return true;
            });
            screen.addPreference(presets);
            resultCount++;
        }
        // Profiles live on the overview too, outside every section's rows: their result opens them.
        if (!query.isEmpty() && SettingsSearch.matches(query, fragment.getString(R.string.profiles_title),
                profilesSummary(activity), fragment.getString(R.string.settings_overrides))) {
            Preference profiles = new Preference(activity);
            profiles.setKey("search_result_" + StreamSettings.PROFILES_KEY);
            profiles.setTitle(R.string.profiles_title);
            profiles.setSummary(profilesSummary(activity));
            profiles.setOnPreferenceClickListener(pref -> {
                fragment.startActivity(new Intent(fragment.getActivity(), StreamProfilesActivity.class));
                return true;
            });
            screen.addPreference(profiles);
            resultCount++;
        }
        if (essentials) {
            for (PreferenceCategory group : fragment.essentialGroups()) {
                if (group.getPreferenceCount() > 0) screen.addPreference(group);
            }
        } else if (customized) {
            SettingsCustomized.fill(fragment, screen);
        } else if (query.isEmpty()) {
            if (fragment.showsParts() && fragment.partGroup().getPreferenceCount() > 0) screen.addPreference(fragment.partGroup());
            for (PreferenceCategory category : fragment.searchCategories.keySet()) {
                // A group whose rows are all folded waits for its More row (showGroups).
                if ((categories == null || Arrays.asList(categories).contains(category.getKey())) &&
                        category.getPreferenceCount() > 0) {
                    screen.addPreference(category);
                }
            }
        } else {
            resultCount += addResults(fragment, screen, query);
        }
        if (screen.getPreferenceCount() == 0) {
            Preference empty = new Preference(activity);
            empty.setKey(NOTHING_FOUND);
            empty.setTitle(R.string.settings_search_empty);
            empty.setSummary(R.string.settings_search_empty_help);
            empty.setSelectable(false);
            screen.addPreference(empty);
            // The pages that answer most questions, in place of an empty screen.
            for (String key : INSTEAD) {
                Preference page = fragment.allPreferences.get(key);
                if (page != null && !query.isEmpty() && !fragment.hidden.contains(key)) screen.addPreference(link(fragment, page));
            }
        }
        if (!query.isEmpty() || customized) StreamSettingsChrome.stylePreferences(screen);
        StreamSettingsChrome.spaceGroups(screen);
        // Attach/detach header views (Controller Studio card) before binding the new PreferenceScreen adapter.
        fragment.syncStudioCard();
        fragment.setPreferenceScreen(screen);
        fragment.displayedResultCount = resultCount;
        TextView label = activity.contextLabel;
        if (!query.isEmpty() && label != null) {
            label.setText(fragment.getResources().getQuantityString(
                    R.plurals.settings_search_count, resultCount, resultCount));
        }
    }

    /** A row the search found, and what it is called where people know it by another name. */
    static final class Found {
        final Preference pref;
        final PreferenceCategory category;
        final int rank;
        final String also;

        Found(Preference pref, PreferenceCategory category, int rank, String also) {
            this.pref = pref;
            this.category = category;
            this.rank = rank;
            this.also = also;
        }
    }

    /** Every row the search finds, best first and in the settings' order within a rank. */
    static List<Found> find(StreamSettingsFragment fragment, String typed) {
        SettingsSearch.Query query = new SettingsSearch.Query(typed);
        List<Found> found = new ArrayList<>();
        for (Map.Entry<PreferenceCategory, List<Preference>> entry : fragment.searchCategories.entrySet()) {
            String heading = java.util.Objects.toString(heading(fragment, entry.getKey()), "");
            for (Preference pref : entry.getValue()) {
                String key = pref.getKey();
                if (key.startsWith(StreamSettings.MORE_PREFIX)) continue;
                if (fragment.hidden.contains(key) && !query.words.contains(SettingRules.provider(key))) continue;
                String text = java.util.Objects.toString(pref.getSummary(), "") + "\n" + heading + "\n"
                        + java.util.Objects.toString(fragment.descriptions.get(key), "") + SettingsPreviews.keywords(pref);
                List<String> phrases = SettingsSearch.phrases(key);
                int rank = SettingsSearch.rank(query, pref.getTitle(), text, phrases);
                if (rank == SettingsSearch.NOT_FOUND) continue;
                found.add(new Found(pref, entry.getKey(), rank, SettingsSearch.also(query, pref.getTitle(), text, phrases)));
            }
        }
        found.sort(java.util.Comparator.comparingInt(row -> row.rank));
        return found;
    }

    /** The section and group a result stands under. */
    static CharSequence heading(StreamSettingsFragment fragment, PreferenceCategory category) {
        String section = StreamSettings.sectionOf(category.getKey());
        if (section == null) return category.getTitle();
        String title = fragment.getString(StreamSettings.sectionTitle(section));
        return TextUtils.isEmpty(category.getTitle()) ? title :
                fragment.getString(R.string.settings_search_breadcrumb, title, category.getTitle());
    }

    /** Lists the results, each run of rows from one group under its heading. */
    private static int addResults(StreamSettingsFragment fragment, PreferenceScreen screen, String query) {
        StreamSettings activity = (StreamSettings) fragment.getActivity();
        List<Found> found = find(fragment, query);
        PreferenceCategory results = null;
        PreferenceCategory shown = null;
        for (Found row : found) {
            if (row.category != shown) {
                shown = row.category;
                results = new PreferenceCategory(activity);
                results.setTitle(heading(fragment, shown));
                screen.addPreference(results);
            }
            Preference result = link(fragment, row.pref);
            CharSequence summary = result.getSummary();
            String key = row.pref.getKey();
            if (!fragment.blocked.containsKey(key) && (fragment.idle.contains(key) || SettingRules.NOTE_ROWS.contains(key))) {
                // A row that does nothing now says why, in one line of its own: one the list leaves out, or
                // one always listed whose summary (behind a closed More row) doesn't say it yet.
                String reason = SettingRules.whenReason(activity, key,
                        fragment.getPreferenceManager().getSharedPreferences(), activity.devices());
                if (reason != null && (summary == null || !summary.toString().contains(reason))) {
                    summary = TextUtils.isEmpty(summary) ? reason : summary + "\n" + reason;
                }
            }
            CharSequence explanation = row.pref instanceof MaterialSwitchPreference ?
                    ((MaterialSwitchPreference) row.pref).getExplanation() : null;
            if (explanation != null && TextUtils.isEmpty(summary)) summary = HelpLine.of(activity, explanation);
            if (row.also != null) {
                String also = fragment.getString(R.string.settings_search_also, row.also);
                summary = TextUtils.isEmpty(summary) ? also : TextUtils.concat(summary, "\n", also);
            }
            result.setSummary(summary);
            results.addPreference(result);
        }
        return found.size();
    }

    /** Open the setting itself, or the parent that can make an inactive control available. */
    static Preference link(StreamSettingsFragment fragment, Preference pref) {
        Preference link = new Preference(fragment.getActivity());
        SettingRules.Block block = fragment.blocked.get(pref.getKey());
        String target = block != null && fragment.homes.containsKey(block.parent) ? block.parent : pref.getKey();
        PreferenceGroup home = fragment.homes.get(target);
        String section = home == null ? null : StreamSettings.sectionOf(home.getKey());
        link.setKey("search_result_" + pref.getKey());
        link.setTitle(pref.getTitle());
        CharSequence summary = pref.getSummary();
        if (block != null) {
            String reason = block.text(fragment.getActivity());
            // Detached defaults may still have the summary of a previous parent choice.
            if (fragment.idle.contains(pref.getKey()) || fragment.folded.contains(pref.getKey()) || TextUtils.isEmpty(summary)) {
                summary = reason;
            } else if (!summary.toString().contains(reason)) {
                summary = summary + "\n" + reason;
            }
        }
        link.setSummary(summary);
        link.setOnPreferenceClickListener(clicked -> {
            ((StreamSettings) fragment.getActivity()).openSearchResult(section, target);
            return true;
        });
        return link;
    }

    /**
     * A row of SettingRules.WHEN_ROWS in the list while it can do nothing (it holds a changed value, or a search result
     * opened it) says why: a switch in its summary, a list or slider after its value, as unusedReason's rows do.
     * When {@code scope} is non-null, only rows present in {@code scope} are updated so off-screen sections whose
     * base summaries were not reset do not accumulate duplicate reason suffixes.
     */
    static void showWhenReasons(StreamSettingsFragment fragment, SharedPreferences prefs, PreferenceGroup scope) {
        StreamSettings activity = (StreamSettings) fragment.getActivity();
        if (activity == null) return;
        List<String> rows = new ArrayList<>(SettingRules.WHEN_ROWS);
        rows.addAll(SettingRules.NOTE_ROWS);
        for (String key : rows) {
            if (scope != null && scope.findPreference(key) == null) {
                continue;
            }
            Preference pref = fragment.allPreferences.get(key);
            if (pref == null || fragment.blocked.containsKey(key) || SettingRules.TAGGED_SWITCHES.contains(key) || fragment.hidden.contains(key)
                    || fragment.idle.contains(key) || fragment.folded.contains(key)) {
                continue;
            }
            String reason = SettingRules.whenReason(activity, key, prefs, activity.devices());
            if (pref instanceof android.preference.TwoStatePreference) {
                setSummaryIfChanged(pref, reason);
            } else if (SettingRules.IGDB_SECRET.equals(key)) {
                String help = fragment.getString(R.string.game_info_igdb_secret_summary);
                setSummaryIfChanged(pref, reason == null ? help : help + "\n" + reason);
            } else if (reason != null) {
                CharSequence value = pref.getSummary();
                String summary = TextUtils.isEmpty(value) ? reason : value + "\n" + reason;
                // A list formats its summary (updateValueSummaries).
                setSummaryIfChanged(pref, pref instanceof ListPreference ? summary.replace("%", "%%") : summary);
            }
        }
    }

    /** Which profile streams use: none, the one in use, or the network's choice. */
    static String profilesSummary(Context context) {
        StreamProfiles.Snapshot profiles = StreamProfiles.load(context);
        String summary = profiles.exists(profiles.activeId) ?
                context.getString(R.string.profiles_summary_in_use, profiles.name(profiles.activeId)) :
                context.getString(R.string.profiles_summary_none);
        return profiles.auto ? summary + "\n" + context.getString(R.string.profiles_summary_auto) : summary;
    }

    static void updateValueSummaries(StreamSettingsFragment fragment, PreferenceGroup group) {
        updateValueSummaries(fragment, group, ProfileNotes.of(fragment.getActivity()));
    }

    private static void updateValueSummaries(StreamSettingsFragment fragment, PreferenceGroup group, ProfileNotes profile) {
        Activity activity = fragment.getActivity();
        SharedPreferences prefs = fragment.getPreferenceManager().getSharedPreferences();
        for (int i = 0; i < group.getPreferenceCount(); i++) {
            Preference pref = group.getPreference(i);
            if (pref instanceof PreferenceGroup) {
                updateValueSummaries(fragment, (PreferenceGroup) pref, profile);
                continue;
            }
            SettingRules.Block block = fragment.blocked.get(pref.getKey());
            if (block != null && pref instanceof android.preference.TwoStatePreference) {
                setSummaryIfChanged(pref, block.text(activity));
                continue;
            }
            String profileNote = profile == null ? null : profile.at(pref.getKey());
            if (SettingsCatalogGen.ENABLE_HDR_PREF_STRING.equals(pref.getKey()) && pref.isEnabled()) {
                // A switch has no value line; it says what the profile in use sets.
                setSummaryIfChanged(pref, profileNote);
                continue;
            }
            CharSequence value;
            if (pref instanceof ListPreference) {
                value = ((ListPreference) pref).getEntry();
                if (pref instanceof LanguagePreference && Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU) {
                    android.os.LocaleList locales = activity.getSystemService(android.app.LocaleManager.class).getApplicationLocales();
                    if (!locales.isEmpty()) value = locales.get(0).getDisplayName();
                }
            } else if (pref instanceof SeekBarPreference) {
                value = ((SeekBarPreference) pref).getValueText();
            } else if (TouchMode.PREF.equals(pref.getKey())) {
                int mode = storedTouchMode(prefs);
                value = fragment.getResources().getStringArray(R.array.stream_touch_modes)[mode];
            } else if (StreamSettings.SHARP_COLOR_KEY.equals(pref.getKey())) {
                value = fragment.getResources().getStringArray(R.array.sharp_color_names)[
                        PreferenceConfiguration.sharpColor(prefs) ? 1 : 0];
            } else if (SwitchPairChoice.forKey(pref.getKey()) != null) {
                SwitchPairChoice pair = SwitchPairChoice.forKey(pref.getKey());
                int choice = pair.read(prefs);
                value = choice < 0
                        ? fragment.getString(R.string.sound_destination_muted)
                        : fragment.getResources().getStringArray(pair.names)[choice];
                if (pair == SwitchPairChoice.SYSTEM_KEYS) {
                    String note = SwitchPairChoice.systemKeysNote(activity, choice);
                    if (note != null) value = value + "\n" + note;
                } else if (pair == SwitchPairChoice.SOUND_DESTINATION) {
                    value = SwitchPairChoice.soundDestinationNote(activity, prefs, false);
                }
            } else if (StreamSettings.CONTROLLERS_KEY.equals(pref.getKey())) {
                value = fragment.getResources().getStringArray(R.array.controllers_names)[ControllersChoice.read(prefs)];
            } else if (PlayerOrderSheet.PLAYERS.equals(pref.getKey())) {
                value = PlayerOrderSheet.summary(activity);
            } else if (StreamSettings.MOUSE_MODE_KEY.equals(pref.getKey())) {
                value = fragment.getResources().getStringArray(R.array.mouse_mode_names)[MouseModeChoice.read(activity, prefs)];
            } else if (com.limelight.console.OpenPlay.SETTING.equals(pref.getKey())) {
                value = startScreenName(activity, StartScreenChoice.read(prefs));
            } else if (StreamSettings.HOST_DISPLAY_KEY.equals(pref.getKey())) {
                value = DisplayArrangementChoice.names(activity, true)[DisplayArrangementChoice.readMain(prefs)];
            } else if (StreamSettings.PACE_CALIBRATION_KEY.equals(pref.getKey())) {
                continue;
            } else if (VideoScaling.PREF.equals(pref.getKey())) {
                value = fragment.getResources().getStringArray(R.array.video_scaling_modes)[storedVideoScaling(prefs)];
            } else if (OverlayChoice.ENABLED_KEY.equals(pref.getKey())) {
                value = fragment.getResources().getStringArray(R.array.overlay_choice_names)[OverlayChoice.read(prefs)];
            } else if (AppTheme.THEME.equals(pref.getKey())) {
                value = fragment.getResources().getStringArray(R.array.theme_choice_names)[ThemeChoice.read(prefs)];
                // High contrast is always black, whatever the picker says.
                if (prefs.getBoolean(AppTheme.HIGH_CONTRAST, false)) {
                    value = value + "\n" + fragment.getString(R.string.theme_high_contrast_note);
                }
            } else if (SettingRules.TAGGED_SWITCHES.contains(pref.getKey())) {
                // A switch has no value line; where it does nothing with the other settings it says why.
                setSummaryIfChanged(pref, SettingRules.unusedReason(activity, pref.getKey(), prefs));
                continue;
            } else if (SettingRules.micEffect(pref.getKey()) != null && !(pref instanceof ListPreference)) {
                // The switches have no value line; it says when the device lacks the effect.
                setSummaryIfChanged(pref, SettingRules.micEffectMissing(pref.getKey(), prefs, fragment.micEffects()) ?
                        fragment.getString(R.string.mic_effect_not_on_device) : null);
                continue;
            } else if ("gpu_driver".equals(pref.getKey())) {
                GpuDriverStore.Driver driver = GpuDriverStore.selected(activity);
                value = driver == null ? fragment.getString(R.string.gpu_driver_system) : driver.name;
            } else if (StreamSettings.HDR_CALIBRATION_KEY.equals(pref.getKey())) {
                HdrCalibrationStore.Volume calibrated = HdrCalibrationStore.getForCurrentDisplay(activity);
                value = calibrated == null
                        ? fragment.getString(R.string.hdr_calibration_not_calibrated)
                        : calibrated.summary();
            } else if (StreamSettings.COLOR_LUT_KEY.equals(pref.getKey())) {
                value = com.limelight.utils.ColorLutStore.summaryForCurrentDisplay(activity);
            } else if (PreferenceConfiguration.CUSTOM_DECODER_FLAGS_PREF_STRING.equals(pref.getKey())) {
                value = CustomDecoderFlagsDialog.summary(activity, prefs);
            } else if (StreamSettings.RESET_VENDOR_KEY_HANGS_KEY.equals(pref.getKey())) {
                java.util.List<String> decoders = com.limelight.binding.video.VendorKeyHangs.recordedDecoders(activity);
                if (decoders.isEmpty()) continue;
                value = fragment.getString(R.string.summary_reset_vendor_key_hangs, String.join(", ", decoders));
            } else if (SettingRules.hasParent(pref.getKey())) {
                setSummaryIfChanged(pref, block != null ? block.text(activity) : fragment.originalSummaries.get(pref.getKey()));
                continue;
            } else {
                continue;
            }
            if (PreferenceConfiguration.UPSCALING_PREF_STRING.equals(pref.getKey()) &&
                    !"off".equals(((ListPreference) pref).getValue())) {
                // Say in the value line when the chosen upscaler is not the one used.
                if (!SettingRules.upscalingApplies(activity, prefs)) {
                    boolean generated = SettingRules.vulkanPathTitle(activity, prefs) == R.string.title_frame_generation;
                    value = fragment.getString(R.string.settings_joined, value, generated ?
                            SettingRules.unusedWith(activity, R.string.title_frame_generation) :
                            fragment.getString(R.string.upscaling_vulkan_short));
                } else if (prefs.getBoolean("checkbox_enable_hdr", false)) {
                    value = fragment.getString(R.string.settings_joined, value, fragment.getString(R.string.upscaling_hdr_short));
                } else if ("forcepyrowave".equals(prefs.getString("video_format", "auto"))) {
                    value = fragment.getString(R.string.settings_joined, value, fragment.getString(R.string.upscaling_pyrowave_short));
                } else if (prefs.getBoolean("checkbox_enable_sdr_10bit", false) &&
                        // Only when 10-bit SDR is not refused by settings alone (HDR and PyroWave are above).
                        // Sharper colored text gives way per PC (NvConnection), so it does not count here.
                        com.limelight.binding.video.Sdr10Policy.refusal(true, true, false, true, true, false, false) ==
                                com.limelight.binding.video.Sdr10Policy.Refusal.NONE) {
                    value = fragment.getString(R.string.settings_joined, value, fragment.getString(R.string.upscaling_tenbit_short));
                }
            }
            if (block != null) {
                value = TextUtils.isEmpty(value) ? block.text(activity)
                        : fragment.getString(R.string.settings_joined, value, block.text(activity));
            } else if (value != null && !SettingRules.NOTE_ROWS.contains(pref.getKey())) {
                String unused = SettingRules.unusedReason(activity, pref.getKey(), prefs);
                if (unused != null) value = fragment.getString(R.string.settings_joined, value, unused);
            }
            if (value != null && PreferenceConfiguration.BITRATE_PREF_STRING.equals(pref.getKey())) {
                // A chosen bitrate below PyroWave's minimum stays; the value line says what it costs.
                // Measured at the size the stream gets, also when the resolution follows the screen.
                String warning = pyroWaveBelowMinimumWarning(activity, prefs);
                if (warning != null) value = value + "\n" + warning;
            }
            if (value != null && SettingRules.micEffectMissing(pref.getKey(), prefs, fragment.micEffects())) {
                value = fragment.getString(R.string.settings_joined, value, fragment.getString(R.string.mic_effect_not_on_device));
            }
            if (value != null && profileNote != null) value = value + "\n" + profileNote;
            if (value != null) {
                CharSequence nextSummary = pref instanceof ListPreference ? value.toString().replace("%", "%%") : value;
                setSummaryIfChanged(pref, nextSummary);
            }
        }
    }

    private static String pyroWaveBelowMinimumWarning(Context context, SharedPreferences prefs) {
        if (!"forcepyrowave".equals(PreferenceResolution.safeString(
                prefs, PreferenceConfiguration.VIDEO_FORMAT_PREF_STRING, PreferenceConfiguration.DEFAULT_VIDEO_FORMAT))) {
            return null;
        }
        if (!PreferenceResolution.isBitrateUserSet(prefs)) {
            return null;
        }
        String res = PreferenceResolution.streamResolution(context, prefs);
        int width = PreferenceConfiguration.getWidthFromResolutionString(res);
        int height = PreferenceConfiguration.getHeightFromResolutionString(res);
        int fps = PreferenceResolution.parseFps(PreferenceResolution.safeString(
                prefs, PreferenceConfiguration.FPS_PREF_STRING, PreferenceConfiguration.DEFAULT_FPS));
        int bitrate = prefs.getInt(PreferenceConfiguration.BITRATE_PREF_STRING,
                prefs.getInt(PreferenceConfiguration.BITRATE_PREF_OLD_STRING, 0) * 1000);
        if (bitrate == 0) {
            return null;
        }
        int minimum = com.limelight.nvstream.PyroWaveBitrateFloor.minimumKbps(width, height, fps);
        if (bitrate >= minimum) {
            return null;
        }
        return context.getString(R.string.summary_bitrate_pyrowave_below_minimum,
                (minimum + 999) / 1000, width, height, fps);
    }

    private static void setSummaryIfChanged(Preference pref, CharSequence summary) {
        if (!TextUtils.equals(pref.getSummary(), summary)) {
            pref.setSummary(summary);
        }
    }

    private static void setCheckedIfChanged(SwitchPreference pref, boolean checked) {
        if (pref.isChecked() != checked) {
            pref.setChecked(checked);
        }
    }

    static void updateCodecSummary(StreamSettingsFragment fragment, ListPreference codec, String value, boolean hdr) {
        final int generation = ++fragment.codecSummaryGeneration;
        if ("forcepyrowave".equals(value)) {
            Activity activity = fragment.getActivity();
            setCodecSummary(fragment, codec, fragment.getString(R.string.pyrowave_checking));
            new Thread(() -> {
                int summary;
                try {
                    summary = PyroWaveDecoderRenderer.getReadinessSummary(activity.getApplicationContext(), hdr);
                } catch (RuntimeException e) {
                    LimeLog.warning("GPU capability check failed: " + e.getMessage());
                    return;
                }
                activity.runOnUiThread(() -> {
                    if (fragment.isAdded() && fragment.getActivity() == activity && !activity.isFinishing() &&
                            generation == fragment.codecSummaryGeneration) {
                        setCodecSummary(fragment, codec, fragment.getString(summary));
                    }
                });
            }, "GPU capability check").start();
            return;
        }
        CharSequence help = fragment.getString(R.string.summary_video_format);
        String measured = DecoderBenchmark.summary(fragment.getActivity());
        if (measured != null) {
            help = help + "\n\n" + fragment.getString(R.string.video_format_measured, measured);
        }
        setCodecSummary(fragment, codec, help);
    }

    static void setCodecSummary(StreamSettingsFragment fragment, ListPreference codec, CharSequence help) {
        fragment.descriptions.put("video_format", help);
        codec.setDialogMessage(help);
    }

    static int storedTouchMode(SharedPreferences prefs) {
        return TouchMode.resolve(prefs.getString(TouchMode.PREF, null),
                prefs.getBoolean(TouchMode.TRACKPAD_PREF, true), prefs.getBoolean(TouchMode.NATIVE_TOUCH_PREF, false));
    }

    static int storedVideoScaling(SharedPreferences prefs) {
        return VideoScaling.resolve(prefs.getString(VideoScaling.PREF, null),
                prefs.getBoolean(VideoScaling.STRETCH_PREF, false));
    }

    /** A start screen's entry: Home, Show my PCs, Continue my last game, or the chosen game's title. */
    static String startScreenName(Context context, String screen) {
        if (StartScreenChoice.CHOSEN.equals(screen)) {
            String title = com.limelight.console.OpenPlay.chosenTitle(context);
            if (title != null) return title;
        }
        return context.getResources().getStringArray(R.array.start_screen_names)[StartScreenChoice.index(screen)];
    }
}

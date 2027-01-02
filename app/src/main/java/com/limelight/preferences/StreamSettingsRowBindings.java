package com.limelight.preferences;

import android.Manifest;
import android.app.Activity;
import android.content.Context;
import android.content.Intent;
import android.content.SharedPreferences;
import android.content.pm.PackageManager;
import android.net.Uri;
import android.os.Build;
import android.os.Handler;
import android.os.Looper;
import android.os.Vibrator;
import android.preference.ListPreference;
import android.preference.Preference;
import android.preference.PreferenceCategory;
import android.preference.PreferenceScreen;
import android.preference.SwitchPreference;
import android.widget.Toast;

import androidx.appcompat.app.AlertDialog;

import com.limelight.BuildConfig;
import com.limelight.LimeLog;
import com.limelight.R;
import com.limelight.binding.input.touch.TouchMode;
import com.limelight.binding.video.PyroWaveDecoderRenderer;
import com.limelight.binding.video.VideoRendererChoice;
import com.limelight.computers.PrivateNetworks;
import com.limelight.outside.GamesOutside;
import com.limelight.pin.PinGate;
import com.limelight.ui.AppTheme;
import com.limelight.ui.NavigationDialogBuilder;
import com.limelight.ui.PicturePosition;
import com.limelight.ui.StreamOrientation;
import com.limelight.ui.StreamSafeAreaController;
import com.limelight.ui.VideoScaling;
import com.limelight.update.UpdateFlow;
import com.limelight.update.UpdatePrefs;
import com.limelight.utils.HelpLauncher;
import com.limelight.utils.UiHelper;

import java.util.ArrayList;
import java.util.Arrays;
import java.util.List;

/**
 * Preference row listeners, choice dialogs, hardware feature pruning, and saved-PC test rows for
 * {@link StreamSettings.SettingsFragment}.
 */
final class StreamSettingsRowBindings {
    private StreamSettingsRowBindings() { }

    static String networkTestsSummary(Context context) {
        return context.getString(R.string.summary_network_tests);
    }

    /** The saved PCs by name: the network tests are a PC's own, on its settings screen. Reads the database. */
    static List<com.limelight.nvstream.http.ComputerDetails> savedPcs(Context context) {
        List<com.limelight.nvstream.http.ComputerDetails> pcs;
        com.limelight.computers.ComputerDatabaseManager database =
                new com.limelight.computers.ComputerDatabaseManager(context);
        try {
            pcs = new ArrayList<>(database.getAllComputers());
        } finally {
            database.close();
        }
        // The name the user gave a PC and its last known capabilities, as on Home.
        for (com.limelight.nvstream.http.ComputerDetails pc : pcs) {
            pc.alias = com.limelight.computers.HostNames.get(context, pc.uuid);
            if (pc.uuid != null) {
                pc.caps = com.limelight.computers.HostCapabilityCache.load(context, pc.uuid);
            }
        }
        pcs.sort((a, b) -> String.CASE_INSENSITIVE_ORDER.compare(String.valueOf(a.displayName()),
                String.valueOf(b.displayName())));
        return pcs;
    }

    /**
     * The connection test needs a saved PC, and the PyroWave frame pace a saved PC that can measure it or has
     * one saved: without them the rows are hidden (they leave the More count and search).
     */
    static void refreshNetworkTests(StreamSettingsFragment fragment) {
        StreamSettings activity = (StreamSettings) fragment.getActivity();
        if (activity == null) return;
        Context context = activity.getApplicationContext();
        activity.savedPcReader.execute(() -> {
            boolean hasMtk = false;
            boolean hasAv1 = false;
            try {
                hasMtk = com.limelight.binding.video.MediaCodecHelper.hasMediaTekDecoder();
                hasAv1 = com.limelight.binding.video.MediaCodecHelper.hasAv1Decoder();
            } catch (RuntimeException e) {
                LimeLog.warning("Settings could not probe the decoders: " + e);
            }
            List<com.limelight.nvstream.http.ComputerDetails> pcs = null;
            List<com.limelight.nvstream.http.ComputerDetails> pace = null;
            try {
                pcs = savedPcs(context);
                pace = pacePcs(context, pcs);
            } catch (RuntimeException e) {
                LimeLog.warning("Settings could not read the saved PCs: " + e);
            }
            final boolean mtkFound = hasMtk;
            final boolean av1Found = hasAv1;
            final List<com.limelight.nvstream.http.ComputerDetails> finalPcs = pcs;
            final List<com.limelight.nvstream.http.ComputerDetails> finalPace = pace;
            activity.runOnUiThread(() -> {
                if (!fragment.isAdded() || fragment.getActivity() != activity || activity.isFinishing()) return;
                activity.hasMediaTekDecoder = mtkFound;
                activity.hasAv1Decoder = av1Found;
                if (finalPcs != null && finalPace != null) {
                    activity.anySavedPc = !finalPcs.isEmpty();
                    activity.anyPacePc = !finalPace.isEmpty();
                    activity.anyJumboPc = anyJumboPc(finalPcs);
                    activity.anyRtxHdrPc = anyEnhancementPc(finalPcs, com.limelight.nvstream.http.HostCapabilities.RTX_HDR);
                    activity.anyRtxVideoPc = anyEnhancementPc(finalPcs, com.limelight.nvstream.http.HostCapabilities.RTX_VIDEO);
                    activity.anyGamepadOverridePc = anyGamepadOverridePc(finalPcs);
                }
                boolean rowsChanged = showKnownPcRows(fragment);
                if (rowsChanged) {
                    fragment.placeRows();
                    // Results already on screen were found without the rows' new state.
                    if (!activity.searchQuery.isEmpty()) fragment.filterPreferences();
                }
            });
        });
    }

    /**
     * Shows or hides the rows as the last read of the saved PCs found (hidden before the first answers); true when
     * that changed them.
     */
    static boolean showKnownPcRows(StreamSettingsFragment fragment) {
        StreamSettings activity = (StreamSettings) fragment.getActivity();
        boolean testsHidden = fragment.hidden.contains(StreamSettings.NETWORK_TESTS_KEY);
        boolean paceHidden = fragment.hidden.contains(StreamSettings.PACE_CALIBRATION_KEY);
        boolean jumboHidden = fragment.hidden.contains(PreferenceConfiguration.JUMBO_FRAMES_PREF_STRING);
        boolean rtxHdrHidden = fragment.hidden.contains(PreferenceConfiguration.RTX_HDR_PREF_STRING);
        boolean rtxVideoHidden = fragment.hidden.contains(PreferenceConfiguration.RTX_VIDEO_PREF_STRING);
        boolean vendorHangsHidden = fragment.hidden.contains(StreamSettings.RESET_VENDOR_KEY_HANGS_KEY);
        boolean mtkHidden = fragment.hidden.contains(PreferenceConfiguration.MTK_LOW_LATENCY_MODE_PREF_STRING);
        boolean av1Hidden = fragment.hidden.contains(PreferenceConfiguration.AV1_LOW_LATENCY_MODE_PREF_STRING);
        fragment.setShown(StreamSettings.NETWORK_TESTS_KEY, activity.anySavedPc);
        fragment.setShown(StreamSettings.PACE_CALIBRATION_KEY, activity.anyPacePc);
        // Jumbo frames only where a saved PC offers more than stock packets.
        fragment.setShown(PreferenceConfiguration.JUMBO_FRAMES_PREF_STRING, activity.anyJumboPc);
        // RTX HDR / RTX Video only where a saved PC advertises them.
        fragment.setShown(PreferenceConfiguration.RTX_HDR_PREF_STRING, activity.anyRtxHdrPc);
        fragment.setShown(PreferenceConfiguration.RTX_VIDEO_PREF_STRING, activity.anyRtxVideoPc);
        fragment.setShown(StreamSettings.RESET_VENDOR_KEY_HANGS_KEY,
                com.limelight.binding.video.VendorKeyHangs.hasRecords(activity));
        fragment.setShown(PreferenceConfiguration.MTK_LOW_LATENCY_MODE_PREF_STRING,
                activity.hasMediaTekDecoder);
        updateMtkTuningEntries(fragment);
        updatePassthroughEntries(fragment);
        fragment.setShown(PreferenceConfiguration.AV1_LOW_LATENCY_MODE_PREF_STRING, activity.hasAv1Decoder);
        updateEmulatedControllerEntries(fragment, activity.anyGamepadOverridePc);
        return testsHidden != fragment.hidden.contains(StreamSettings.NETWORK_TESTS_KEY)
                || paceHidden != fragment.hidden.contains(StreamSettings.PACE_CALIBRATION_KEY)
                || jumboHidden != fragment.hidden.contains(PreferenceConfiguration.JUMBO_FRAMES_PREF_STRING)
                || rtxHdrHidden != fragment.hidden.contains(PreferenceConfiguration.RTX_HDR_PREF_STRING)
                || rtxVideoHidden != fragment.hidden.contains(PreferenceConfiguration.RTX_VIDEO_PREF_STRING)
                || vendorHangsHidden != fragment.hidden.contains(StreamSettings.RESET_VENDOR_KEY_HANGS_KEY)
                || mtkHidden != fragment.hidden.contains(PreferenceConfiguration.MTK_LOW_LATENCY_MODE_PREF_STRING)
                || av1Hidden != fragment.hidden.contains(PreferenceConfiguration.AV1_LOW_LATENCY_MODE_PREF_STRING);
    }

    /** Whether any saved PC reported a jumbo video packet offer. */
    private static boolean anyJumboPc(List<com.limelight.nvstream.http.ComputerDetails> pcs) {
        for (com.limelight.nvstream.http.ComputerDetails pc : pcs) {
            if (pc.caps != null && pc.caps.maxVideoPacket() > 0) return true;
        }
        return false;
    }

    /** Whether any saved PC advertises the given NVIDIA enhancement bit. */
    private static boolean anyEnhancementPc(List<com.limelight.nvstream.http.ComputerDetails> pcs, int bit) {
        for (com.limelight.nvstream.http.ComputerDetails pc : pcs) {
            if (pc.caps != null && pc.caps.offersEnhancement(bit)) return true;
        }
        return false;
    }

    /** Whether any saved PC advertises per-game emulated controller overrides. */
    private static boolean anyGamepadOverridePc(List<com.limelight.nvstream.http.ComputerDetails> pcs) {
        for (com.limelight.nvstream.http.ComputerDetails pc : pcs) {
            if (pc.caps != null && pc.caps.has(com.limelight.nvstream.http.HostCapabilities.Feature.GAMEPAD_OVERRIDE)) {
                return true;
            }
        }
        return false;
    }

    /** Full frame rate is for TVs: other devices do not see that choice of MediaTek decoder tuning. */
    private static void updateMtkTuningEntries(StreamSettingsFragment fragment) {
        Preference pref = fragment.findPreference(PreferenceConfiguration.MTK_LOW_LATENCY_MODE_PREF_STRING);
        Context context = fragment.getActivity();
        if (!(pref instanceof ListPreference) || context == null || SettingDevices.of(context).television()) return;
        ListPreference list = (ListPreference) pref;
        CharSequence[] names = context.getResources().getTextArray(R.array.mtk_low_latency_mode_names);
        CharSequence[] values = context.getResources().getTextArray(R.array.mtk_low_latency_mode_values);
        list.setEntries(java.util.Arrays.copyOf(names, names.length - 1));
        list.setEntryValues(java.util.Arrays.copyOf(values, values.length - 1));
        // Settings brought over from a TV: the choice does here what Auto does, so the row says so.
        if (list.findIndexOfValue(list.getValue()) < 0) list.setValue("auto");
    }

    /** Dolby Digital for optical or ARC, the last choice, shows where the output takes it now or it is chosen already. */
    private static void updatePassthroughEntries(StreamSettingsFragment fragment) {
        ListPreference list = (ListPreference) fragment.findPreference(
                PreferenceConfiguration.AUDIO_PASSTHROUGH_FORMAT_PREF_STRING);
        if (list == null || fragment.getActivity() == null
                || com.limelight.binding.audio.AudioPassthrough.SPDIF_FORMAT.equals(list.getValue())
                || com.limelight.binding.audio.AudioPassthrough.takesSpdif()) return;
        CharSequence[] names = fragment.getActivity().getResources().getTextArray(R.array.audio_passthrough_format_names);
        CharSequence[] values = fragment.getActivity().getResources().getTextArray(R.array.audio_passthrough_format_values);
        list.setEntries(java.util.Arrays.copyOf(names, names.length - 1));
        list.setEntryValues(java.util.Arrays.copyOf(values, values.length - 1));
    }

    /** Offers the 5 base choices on every host and adds extended models when a saved PC supports them or one is already chosen. */
    static void updateEmulatedControllerEntries(StreamSettingsFragment fragment, boolean supportsGamepadOverride) {
        Preference pref = fragment.findPreference(PreferenceConfiguration.EMULATED_CONTROLLER_PREF_STRING);
        if (!(pref instanceof ListPreference)) return;
        Context context = fragment.getActivity();
        if (context == null) return;
        ListPreference list = (ListPreference) pref;
        SharedPreferences prefs = fragment.getPreferenceManager() == null
                ? null : fragment.getPreferenceManager().getSharedPreferences();
        String current = prefs != null
                ? prefs.getString(PreferenceConfiguration.EMULATED_CONTROLLER_PREF_STRING,
                        PreferenceConfiguration.DEFAULT_EMULATED_CONTROLLER)
                : list.getValue();
        List<String> offered = EmulatedControllerPolicy.offeredValues(supportsGamepadOverride, current);
        CharSequence[] entries = new CharSequence[offered.size()];
        CharSequence[] values = new CharSequence[offered.size()];
        for (int i = 0; i < offered.size(); i++) {
            String value = offered.get(i);
            values[i] = value;
            entries[i] = context.getString(EmulatedControllerPolicy.labelRes(value));
        }
        list.setEntries(entries);
        list.setEntryValues(values);
        CharSequence entry = list.getEntry();
        if (entry != null) {
            list.setSummary(entry);
        }
    }

    /**
     * Reads the saved PCs off the UI thread, and hands them and the ones whose frame pace can be measured to
     * {@code then} on it; nothing happens when this screen is gone by then.
     */
    static void withSavedPcs(StreamSettingsFragment fragment,
            java.util.function.BiConsumer<List<com.limelight.nvstream.http.ComputerDetails>,
                    List<com.limelight.nvstream.http.ComputerDetails>> then) {
        StreamSettings activity = (StreamSettings) fragment.getActivity();
        if (activity == null) return;
        Context context = activity.getApplicationContext();
        activity.savedPcReader.execute(() -> {
            List<com.limelight.nvstream.http.ComputerDetails> pcs;
            List<com.limelight.nvstream.http.ComputerDetails> pace;
            try {
                pcs = savedPcs(context);
                pace = pacePcs(context, pcs);
            } catch (RuntimeException e) {
                LimeLog.warning("Settings could not read the saved PCs: " + e);
                return;
            }
            activity.runOnUiThread(() -> {
                if (fragment.isAdded() && fragment.getActivity() == activity && !activity.isFinishing()) then.accept(pcs, pace);
            });
        });
    }

    /** The saved PCs whose PyroWave frame pace can be measured, or that have one saved. */
    private static List<com.limelight.nvstream.http.ComputerDetails> pacePcs(Context context,
            List<com.limelight.nvstream.http.ComputerDetails> pcs) {
        List<com.limelight.nvstream.http.ComputerDetails> pace = new ArrayList<>();
        for (com.limelight.nvstream.http.ComputerDetails pc : pcs) {
            if (pc.supportsPyroWavePaceCalibration()
                    || (pc.caps != null && pc.caps.has(com.limelight.nvstream.http.HostCapabilities.Feature.PYROWAVE)
                        && pc.serverCert != null)
                    || com.limelight.utils.PyroWavePaceStore.get(context, pc.uuid) != null) {
                pace.add(pc);
            }
        }
        return pace;
    }

    /** One PC opens its tests, where its frame pace is measured; several ask which PC first. */
    static void openPcTests(StreamSettingsFragment fragment, List<com.limelight.nvstream.http.ComputerDetails> pcs, int title) {
        Activity activity = fragment.getActivity();
        if (pcs.isEmpty()) {
            refreshNetworkTests(fragment);
            return;
        }
        if (pcs.size() == 1) {
            HostStreamSettings.showTests(activity, pcs.get(0).uuid, pcs.get(0).name);
            return;
        }
        String[] names = new String[pcs.size()];
        for (int i = 0; i < names.length; i++) names[i] = pcs.get(i).displayName();
        UiHelper.showDialog(activity, new NavigationDialogBuilder(activity)
                .setTitle(title)
                .setItems(names, (dialog, which) ->
                        HostStreamSettings.showTests(activity, pcs.get(which).uuid, pcs.get(which).name))
                .setNegativeButton(android.R.string.cancel, null)
                .create());
    }

    /** One saved PC opens its tests; several ask which PC first. */
    private static void openNetworkTests(StreamSettingsFragment fragment) {
        withSavedPcs(fragment, (pcs, pace) -> openPcTests(fragment, pcs, R.string.network_tests_title));
    }

    static void showInfo(Activity activity, int title, int message) {
        UiHelper.showDialog(activity, new NavigationDialogBuilder(activity).setTitle(title)
                .setMessage(message).setPositiveButton(android.R.string.ok, null).create());
    }

    /** A PIN lock switches games outside the app off, whatever was chosen: the row says so and keeps the choice. */
    static void showGamesOutside(StreamSettingsFragment fragment) {
        Preference row = fragment.findPreference(GamesOutside.PREF);
        if (row == null) return;
        boolean locked = PinGate.lockOn(fragment.getActivity());
        row.setEnabled(!locked);
        row.setSummary(locked ? fragment.getString(R.string.games_outside_locked) : null);
    }

    /**
     * A key row of Artwork and game info: opens a text box holding the key. The key is kept in the game_info_keys
     * file, never in the default preferences, and never shown in the row, whose summary is its help.
     */
    private static void bindGameInfoKey(StreamSettingsFragment fragment, String row, String storedAs, int title) {
        fragment.findPreference(row).setOnPreferenceClickListener(preference -> {
            Activity activity = fragment.getActivity();
            SharedPreferences keys = com.limelight.console.GameInfo.keyPrefs(activity);
            android.widget.EditText input = new android.widget.EditText(activity);
            input.setSingleLine(true);
            input.setInputType(android.text.InputType.TYPE_CLASS_TEXT | android.text.InputType.TYPE_TEXT_FLAG_NO_SUGGESTIONS
                    | android.text.InputType.TYPE_TEXT_VARIATION_VISIBLE_PASSWORD);
            input.setText(keys.getString(storedAs, ""));
            input.setSelection(input.getText().length());
            AlertDialog dialog = new NavigationDialogBuilder(activity).setTitle(title).setView(input)
                    .setPositiveButton(android.R.string.ok, (d, which) -> {
                        String value = input.getText().toString().trim();
                        if (value.isEmpty()) keys.edit().remove(storedAs).apply();
                        else keys.edit().putString(storedAs, value).apply();
                        // The client ID shows the secret's row; the keys live outside the settings' listener.
                        if (fragment.isAdded()) fragment.refreshState();
                    })
                    .setNegativeButton(android.R.string.cancel, null).create();
            UiHelper.showDialog(activity, dialog);
            return true;
        });
    }

    private static final String SOURCE_URL = "https://github.com/RamazanKara/nightjar";
    private static final String SUPPORT_URL = "https://buymeacoffee.com/RamazanKara";

    private static void showAbout(Activity activity) {
        String header = activity.getString(R.string.summary_about, BuildConfig.VERSION_NAME);
        if (UpdateFlow.isHeadsetAlphaBuild()) {
            header = activity.getString(R.string.headset_alpha_title) + " · " + header
                    + "\n\n" + activity.getString(R.string.headset_alpha_summary);
        }
        AlertDialog about = new NavigationDialogBuilder(activity).setTitle(R.string.title_about)
                .setMessage(header + "\n\n"
                        + activity.getString(R.string.game_info_credits))
                .setPositiveButton(android.R.string.ok, null)
                .setNegativeButton(R.string.settings_support_development, (dialog, which) ->
                        openSupportLink(activity))
                .setNeutralButton(R.string.settings_source, (dialog, which) ->
                        HelpLauncher.launchUrl(activity, SOURCE_URL))
                .create();
        UiHelper.showDialog(activity, about);
    }

    /**
     * Opens the optional development-support URL in the default browser on phones and handhelds,
     * falling back to a plain URL dialog on Android TV, Fire TV, or browser-less devices.
     */
    private static void openSupportLink(Activity activity) {
        PackageManager pm = activity.getPackageManager();
        boolean tv = pm.hasSystemFeature(PackageManager.FEATURE_LEANBACK)
                || pm.hasSystemFeature("amazon.hardware.fire_tv");
        if (!tv) {
            try {
                activity.startActivity(new Intent(Intent.ACTION_VIEW, Uri.parse(SUPPORT_URL)));
                return;
            } catch (Exception ignored) {
                // Fall through to plain URL dialog if no browser can handle the intent.
            }
        }
        AlertDialog linkDialog = new NavigationDialogBuilder(activity)
                .setTitle(R.string.settings_support_development)
                .setMessage(SUPPORT_URL)
                .setPositiveButton(android.R.string.ok, null)
                .create();
        UiHelper.showDialog(activity, linkDialog);
    }

    /** A one-of-several picker for a row that is not a list preference; Help explains the choices when given. */
    private static void showChoices(Activity activity, int title, int names, int selected, int help,
            java.util.function.IntConsumer onPick) {
        showChoices(activity, title, activity.getResources().getTextArray(names), selected, help, onPick);
    }

    private static void showChoices(Activity activity, int title, CharSequence[] names, int selected, int help,
            java.util.function.IntConsumer onPick) {
        showChoices(activity, title, names, selected, help != 0 ? () -> showInfo(activity, title, help) : null, onPick);
    }

    private static void showChoices(Activity activity, int title, CharSequence[] names, int selected, Runnable onHelp,
            java.util.function.IntConsumer onPick) {
        com.google.android.material.dialog.MaterialAlertDialogBuilder builder = new NavigationDialogBuilder(activity).setTitle(title)
                .setSingleChoiceItems(names, selected, (dialog, which) -> {
                    onPick.accept(which);
                    dialog.dismiss();
                }).setNegativeButton(android.R.string.cancel, null);
        if (onHelp != null) builder.setNeutralButton(R.string.help, null);
        if (title == SwitchPairChoice.SYSTEM_KEYS.title && com.limelight.BuildConfig.KEYBOARD_ACCESSIBILITY) {
            builder.setPositiveButton(R.string.system_keys_open_accessibility_settings,
                    (dialog, which) -> SwitchPairChoice.openAccessibilitySettings(activity));
        }
        AlertDialog picker = builder.create();
        UiHelper.showDialog(activity, picker);
        if (onHelp != null) {
            picker.getButton(AlertDialog.BUTTON_NEUTRAL).setOnClickListener(view -> onHelp.run());
        }
    }

    private static void confirmReset(StreamSettingsFragment fragment) {
        Activity activity = fragment.getActivity();
        AlertDialog confirm = new NavigationDialogBuilder(activity).setTitle(R.string.dialog_reset_settings_title)
                .setMessage(R.string.dialog_reset_settings_text)
                .setNegativeButton(android.R.string.cancel, null)
                .setPositiveButton(R.string.dialog_reset_settings_confirm, (dialog, which) -> {
                    StreamSettings.resetAllSettings(activity);
                    ((StreamSettings) activity).reloadSettings();
                    Toast.makeText(activity, R.string.toast_reset_settings, Toast.LENGTH_SHORT).show();
                }).create();
        UiHelper.showDialog(activity, confirm);
        UiHelper.markDestructive(confirm);
    }

    /** Binds row listeners/dialogs and prunes hardware-inapplicable rows; returns the HDR toggle before pruning. */
    static SwitchPreference bindRowsAndPruneHardware(StreamSettingsFragment fragment, PreferenceScreen screen,
            SharedPreferences settings) {
        StreamSettings activity = (StreamSettings) fragment.getActivity();
        if (!settings.contains(PreferenceConfiguration.BITRATE_USER_SET_PREF_STRING)) {
            // Decide for older installs before a removed resolution or frame rate is replaced below.
            settings.edit().putBoolean(PreferenceConfiguration.BITRATE_USER_SET_PREF_STRING,
                    PreferenceConfiguration.isBitrateUserSet(settings)).apply();
        }
        if (Build.VERSION.SDK_INT < Build.VERSION_CODES.S) fragment.removeSetting("checkbox_phone_performance_hints");
        if (Build.VERSION.SDK_INT < VideoRendererChoice.MIN_SDK) {
            fragment.removeSetting(PreferenceConfiguration.VULKAN_RENDER_PREF_STRING);
            fragment.removeSetting(PreferenceConfiguration.DIRECT_TO_SCREEN_PREF_STRING);
        }
        if (Build.VERSION.SDK_INT < Build.VERSION_CODES.Q) {
            fragment.removeSetting("list_decoder_cpu_warmup");
        }
        if (Build.VERSION.SDK_INT < Build.VERSION_CODES.UPSIDE_DOWN_CAKE) {
            fragment.removeSetting(PreferenceConfiguration.HDR_WINDOW_COLOR_MODE_PREF_STRING);
        }
        // The same check as the driver screen: custom drivers load on arm64 Adreno and Mali devices.
        if (!activity.supportsGpuDrivers()) {
            fragment.removeSetting("gpu_driver");
        }
        for (SwitchPairChoice pair : SwitchPairChoice.values()) {
            Preference row = fragment.findPreference(pair.key);
            if (row == null) continue;
            row.setOnPreferenceClickListener(preference -> {
                SharedPreferences prefs = fragment.getPreferenceManager().getSharedPreferences();
                CharSequence[] all = fragment.getResources().getTextArray(pair.names);
                int[] order = pair.displayOrder(pair.offered(fragment.getActivity(), prefs));
                CharSequence[] names = new CharSequence[order.length];
                int current = -1;
                for (int i = 0; i < order.length; i++) {
                    names[i] = all[order[i]];
                    if (order[i] == pair.read(prefs)) current = i;
                }
                showChoices(fragment.getActivity(), pair.title, names, current,
                        () -> pair.showHelp(fragment.getActivity()), which -> {
                    SharedPreferences.Editor editor = prefs.edit();
                    pair.save(editor, order[which]);
                    editor.apply();
                });
                return true;
            });
        }
        ListPreference codec = (ListPreference) fragment.findPreference("video_format");
        SwitchPreference hdr = (SwitchPreference) fragment.findPreference("checkbox_enable_hdr");
        // A device that can never run PyroWave says why in the list; its GPU is asked once chosen.
        int noPyroWave = PyroWaveDecoderRenderer.neverAvailableReason();
        if (noPyroWave != 0) StreamSettingsDisplayOptions.labelEntry(codec, "forcepyrowave", fragment.getString(noPyroWave));
        codec.setOnPreferenceChangeListener((preference, value) -> {
            StreamSettingsSearchAndSummaries.updateCodecSummary(fragment, codec, (String) value, hdr.isChecked());
            StreamSettingsDisplayOptions.resetBitrateToDefault(settings, null, null, (String) value);
            return true;
        });
        hdr.setOnPreferenceChangeListener((preference, value) -> {
            TipSettings.picked(activity, TipSettings.AUTO_HDR);
            StreamSettingsSearchAndSummaries.updateCodecSummary(fragment, codec, codec.getValue(), (Boolean) value);
            return true;
        });
        ListPreference generation = (ListPreference) fragment.findPreference(PreferenceConfiguration.FRAME_GENERATION_PREF_STRING);
        if (!FrameGenerationChoice.offered(activity, FrameGenerationChoice.fromPreference(generation.getValue()))
                .contains(FrameGenerationChoice.CHIP)) {
            StreamSettingsDisplayOptions.removeValue(fragment, generation.getKey(), FrameGenerationChoice.CHIP.value, () -> { });
        }
        generation.setOnPreferenceChangeListener((preference, value) -> {
            if (FrameGenerationChoice.fromPreference((String) value).on()) offerItsPacing(fragment);
            return true;
        });
        // The screen row opens Video. Replacing custom video settings needs a separate confirmation.
        Preference simpleScreen = fragment.findPreference("simple_screen");
        if (simpleScreen != null) {
            simpleScreen.setOnPreferenceClickListener(preference -> {
                ((StreamSettings) fragment.getActivity()).nav.openQuickDetail("video", preference.getKey());
                return true;
            });
        }
        Preference recommended = fragment.findPreference("simple_back_to_recommended");
        if (recommended != null) recommended.setOnPreferenceClickListener(fragment::confirmRecommendedReset);
        Preference simpleHdr = fragment.findPreference("simple_hdr");
        if (simpleHdr != null && !SimpleProfile.hdrOffered(activity)) fragment.removeSetting("simple_hdr");
        fragment.findPreference(StreamSettings.SHARP_COLOR_KEY).setOnPreferenceClickListener(preference -> {
            SharedPreferences prefs = fragment.getPreferenceManager().getSharedPreferences();
            showChoices(fragment.getActivity(), R.string.title_sharp_color, R.array.sharp_color_names,
                    PreferenceConfiguration.sharpColor(prefs) ? 1 : 0, R.string.summary_sharp_color, which -> {
                        SharedPreferences.Editor editor = prefs.edit();
                        PreferenceConfiguration.saveSharpColor(editor, which == 1);
                        editor.apply();
                        // Switching it is how to ask again a PC that refused it before.
                        com.limelight.computers.HostPackedModes.clearRefusals(fragment.getActivity());
                    });
            return true;
        });
        fragment.findPreference(StreamSettings.CONTROLLERS_KEY).setOnPreferenceClickListener(preference -> {
            SharedPreferences prefs = fragment.getPreferenceManager().getSharedPreferences();
            showChoices(fragment.getActivity(), R.string.title_controllers, R.array.controllers_names,
                    ControllersChoice.read(prefs), R.string.summary_controllers, which -> {
                        SharedPreferences.Editor editor = prefs.edit();
                        ControllersChoice.save(editor, which);
                        editor.apply();
                    });
            return true;
        });
        Preference mouseMode = fragment.findPreference(StreamSettings.MOUSE_MODE_KEY);
        if (mouseMode != null) {
            mouseMode.setOnPreferenceClickListener(preference -> {
                SharedPreferences prefs = fragment.getPreferenceManager().getSharedPreferences();
                showChoices(fragment.getActivity(), R.string.title_checkbox_absolute_mouse_mode, R.array.mouse_mode_names,
                        MouseModeChoice.read(fragment.getActivity(), prefs), R.string.summary_checkbox_absolute_mouse_mode, which -> {
                            SharedPreferences.Editor editor = prefs.edit();
                            MouseModeChoice.save(editor, which);
                            editor.apply();
                        });
                return true;
            });
        }
        fragment.findPreference(com.limelight.console.OpenPlay.SETTING).setOnPreferenceClickListener(preference -> {
            SharedPreferences prefs = fragment.getPreferenceManager().getSharedPreferences();
            // "A chosen game" is there once a game has been chosen, under its title.
            List<String> screens = new ArrayList<>(Arrays.asList(StartScreenChoice.SCREENS));
            if (com.limelight.console.OpenPlay.chosenTitle(fragment.getActivity()) == null) screens.remove(StartScreenChoice.CHOSEN);
            CharSequence[] names = new CharSequence[screens.size()];
            for (int i = 0; i < names.length; i++) {
                names[i] = StreamSettingsSearchAndSummaries.startScreenName(fragment.getActivity(), screens.get(i));
            }
            showChoices(fragment.getActivity(), R.string.title_open_on_start, names, screens.indexOf(StartScreenChoice.read(prefs)),
                    R.string.summary_open_on_start, which -> {
                        SharedPreferences.Editor editor = prefs.edit();
                        StartScreenChoice.save(prefs, editor, screens.get(which));
                        editor.apply();
                    });
            return true;
        });
        fragment.findPreference(StreamSettings.PACE_CALIBRATION_KEY).setOnPreferenceClickListener(preference -> {
            withSavedPcs(fragment, (pcs, pace) -> openPcTests(fragment, pace, R.string.pace_calibration_title));
            return true;
        });
        Preference customDecoderFlags = fragment.findPreference(PreferenceConfiguration.CUSTOM_DECODER_FLAGS_PREF_STRING);
        if (customDecoderFlags != null) {
            customDecoderFlags.setOnPreferenceClickListener(preference -> {
                SharedPreferences prefs = fragment.getPreferenceManager().getSharedPreferences();
                CustomDecoderFlagsDialog.show(activity, prefs, () -> {
                    if (fragment.isAdded()) fragment.refreshState();
                });
                return true;
            });
        }
        Preference resetVendorHangs = fragment.findPreference(StreamSettings.RESET_VENDOR_KEY_HANGS_KEY);
        if (resetVendorHangs != null) {
            resetVendorHangs.setOnPreferenceClickListener(preference -> {
                com.limelight.binding.video.VendorKeyHangs.clear(activity);
                Toast.makeText(activity, R.string.toast_vendor_key_hangs_reset, Toast.LENGTH_SHORT).show();
                showKnownPcRows(fragment);
                fragment.placeRows();
                if (!activity.searchQuery.isEmpty()) fragment.filterPreferences();
                return true;
            });
        }
        String aboutSummary = fragment.getString(R.string.settings_version, BuildConfig.VERSION_NAME);
        if (UpdateFlow.isHeadsetAlphaBuild()) {
            aboutSummary = aboutSummary + " · " + fragment.getString(R.string.headset_alpha_title);
        }
        fragment.findPreference("about_app").setSummary(aboutSummary);
        fragment.findPreference("about_app").setOnPreferenceClickListener(preference -> {
            showAbout(fragment.getActivity());
            return true;
        });
        bindGameInfoKey(fragment, "game_info_steamgriddb", com.limelight.console.GameInfo.KEY_STEAMGRIDDB, R.string.game_info_sgdb_title);
        bindGameInfoKey(fragment, "game_info_igdb_client_id", com.limelight.console.GameInfo.KEY_IGDB_ID, R.string.game_info_igdb_id_title);
        bindGameInfoKey(fragment, "game_info_igdb_client_secret", com.limelight.console.GameInfo.KEY_IGDB_SECRET, R.string.game_info_igdb_secret_title);
        fragment.findPreference("pin_lock").setOnPreferenceClickListener(preference -> {
            com.limelight.pin.PinLockSettingsActivity.open(fragment.getActivity());
            return true;
        });
        fragment.findPreference(GamesOutside.PREF).setOnPreferenceChangeListener((preference, on) -> {
            // The new value is stored once this returns.
            new Handler(Looper.getMainLooper()).post(() -> GamesOutside.switched(activity));
            return true;
        });
        showGamesOutside(fragment);
        Preference backupAndSync = fragment.findPreference("backup_and_sync");
        if (backupAndSync != null) {
            backupAndSync.setOnPreferenceClickListener(preference -> {
                com.limelight.backup.BackupSyncActivity.open(fragment.getActivity());
                return true;
            });
        }
        fragment.findPreference("help").setOnPreferenceClickListener(preference -> {
            HelpLauncher.showHelp(fragment.getActivity());
            return true;
        });
        // Google Play, or a build made for another store, updates the app itself.
        if (UpdateFlow.isAvailable(activity)) {
            if (UpdateFlow.isHeadsetAlphaBuild()) {
                fragment.removeSetting(UpdatePrefs.BETA_PREF_STRING);
            }
            fragment.findPreference("check_updates_now").setOnPreferenceClickListener(preference -> {
                UpdateFlow.checkNow(fragment.getActivity());
                return true;
            });
        } else {
            fragment.removeSetting(UpdatePrefs.AUTO_CHECK_PREF_STRING);
            fragment.removeSetting(UpdatePrefs.BETA_PREF_STRING);
            fragment.removeSetting("check_updates_now");
        }
        fragment.findPreference(StreamSettings.HOST_DISPLAY_KEY).setOnPreferenceClickListener(preference -> {
            SharedPreferences prefs = fragment.getPreferenceManager().getSharedPreferences();
            showChoices(fragment.getActivity(), R.string.host_display_menu, DisplayArrangementChoice.names(fragment.getActivity(), true),
                    DisplayArrangementChoice.readMain(prefs), R.string.summary_display_arrangement, which -> {
                        SharedPreferences.Editor editor = prefs.edit();
                        DisplayArrangementChoice.saveMain(editor, which);
                        editor.apply();
                    });
            return true;
        });
        fragment.findPreference("latency_benchmark").setOnPreferenceClickListener(preference -> {
            fragment.startActivity(new Intent(fragment.getActivity(), com.limelight.LatencyBenchmarkActivity.class));
            return true;
        });
        Preference hdrCalibration = fragment.findPreference(StreamSettings.HDR_CALIBRATION_KEY);
        if (hdrCalibration != null) {
            hdrCalibration.setOnPreferenceClickListener(preference -> {
                fragment.startActivity(new Intent(fragment.getActivity(), com.limelight.HdrCalibrationActivity.class));
                return true;
            });
        }
        Preference colorLut = fragment.findPreference(StreamSettings.COLOR_LUT_KEY);
        if (colorLut != null) {
            colorLut.setOnPreferenceClickListener(preference -> {
                fragment.startActivity(new Intent(fragment.getActivity(), ColorLutSettings.class));
                return true;
            });
        }
        Preference networks = fragment.findPreference("private_networks");
        fragment.setShown(networks.getKey(), Boolean.TRUE.equals(PrivateNetworks.offered().getValue()));
        networks.setOnPreferenceClickListener(preference -> {
            PrivateNetworks.show(activity, (SwitchPreference) fragment.findPreference(
                    PreferenceConfiguration.INTERNET_PLAY_PREF_STRING));
            return true;
        });
        // Set before the search descriptions are read: the tests' names find the row.
        Preference networkTests = fragment.findPreference(StreamSettings.NETWORK_TESTS_KEY);
        networkTests.setSummary(networkTestsSummary(activity));
        networkTests.setOnPreferenceClickListener(preference -> {
            openNetworkTests(fragment);
            return true;
        });
        Preference gpuDriver = fragment.findPreference("gpu_driver");
        if (gpuDriver != null) {
            gpuDriver.setOnPreferenceClickListener(preference -> {
                fragment.startActivity(new Intent(fragment.getActivity(), GpuDriverSettings.class));
                return true;
            });
        }
        fragment.findPreference("report_problem").setOnPreferenceClickListener(preference -> {
            com.limelight.utils.ProblemReport.show(fragment.getActivity());
            return true;
        });
        fragment.findPreference("reset_all").setOnPreferenceClickListener(preference -> {
            confirmReset(fragment);
            return true;
        });
        bindPickersAndNavigationRows(fragment);
        pruneUnsupportedHardwareRows(fragment, screen, activity);
        return hdr;
    }

    private static void bindPickersAndNavigationRows(StreamSettingsFragment fragment) {
        fragment.findPreference(TouchMode.PREF).setOnPreferenceClickListener(preference -> {
            SharedPreferences prefs = fragment.getPreferenceManager().getSharedPreferences();
            int selected = StreamSettingsSearchAndSummaries.storedTouchMode(prefs);
            AlertDialog picker = new NavigationDialogBuilder(fragment.getActivity()).setTitle(R.string.stream_touch_mode)
                    .setSingleChoiceItems(R.array.stream_touch_modes, selected, (dialog, which) -> {
                        SharedPreferences.Editor editor = prefs.edit();
                        TouchMode.save(editor, which);
                        editor.apply();
                        dialog.dismiss();
                    }).setNeutralButton(R.string.help, null)
                    .setNegativeButton(android.R.string.cancel, null).create();
            UiHelper.showDialog(fragment.getActivity(), picker);
            // Like the other pickers, Help explains the choices without closing the list.
            picker.getButton(AlertDialog.BUTTON_NEUTRAL).setOnClickListener(view ->
                    showInfo(fragment.getActivity(), R.string.stream_touch_mode, R.string.settings_touch_mode_help));
            return true;
        });
        Preference picturePosition = fragment.findPreference(PicturePosition.PREF);
        if (picturePosition != null) picturePosition.setOnPreferenceClickListener(preference -> {
            // Edited in the stream's orientation, not the upright one Settings is usually held in.
            Activity activity = fragment.getActivity();
            android.view.Display display = activity.getWindowManager().getDefaultDisplay();
            // The same inputs as the stream's window (GameVideoOutput.setPreferredOrientationForCurrentDisplay).
            boolean largeScreen = activity.getResources().getConfiguration().smallestScreenWidthDp >= 600
                    || activity.getPackageManager().hasSystemFeature("android.hardware.type.pc");
            boolean squarish = !largeScreen && PreferenceConfiguration.isSquarishScreen(display);
            PreferenceConfiguration config = PreferenceConfiguration.readPreferences(activity);
            boolean keepsShape = config.resolutionFollowsScreen || PreferenceConfiguration.isNativeResolution(config.width, config.height);
            int requested = StreamOrientation.requested(config.streamOrientation, false, largeScreen, squarish,
                    config.onscreenController, keepsShape, config.width, config.height);
            int rotation = PicturePosition.streamRotation(display.getRotation(), PicturePosition.naturalPortrait(display), requested);
            UiHelper.showDialog(activity, StreamSafeAreaController.createPositionDialog(activity, () -> rotation, () -> {}));
            return true;
        });
        fragment.findPreference(VideoScaling.PREF).setOnPreferenceClickListener(preference -> {
            SharedPreferences prefs = fragment.getPreferenceManager().getSharedPreferences();
            // Its choices are cards with the picture of each (SettingsPreviews); Help explains them without closing.
            CharSequence[] names = fragment.getResources().getTextArray(R.array.video_scaling_modes);
            SettingsPreviews.pick(fragment.getActivity(), preference.getTitle(), SettingsPreviewCard.SCALING, names,
                    SettingsPreviews.states(VideoScaling.PREF, null, names.length, prefs),
                    StreamSettingsSearchAndSummaries.storedVideoScaling(prefs),
                    () -> showInfo(fragment.getActivity(), R.string.video_scaling_title, R.string.video_scaling_help), which -> {
                        SharedPreferences.Editor editor = prefs.edit();
                        VideoScaling.save(editor, which);
                        editor.apply();
                    });
            return true;
        });
        fragment.findPreference(OverlayChoice.ENABLED_KEY).setOnPreferenceClickListener(preference -> {
            SharedPreferences prefs = fragment.getPreferenceManager().getSharedPreferences();
            showChoices(fragment.getActivity(), R.string.title_performance_overlay, R.array.overlay_choice_names, OverlayChoice.read(prefs),
                    R.string.overlay_mode_help, which -> {
                        SharedPreferences.Editor editor = prefs.edit();
                        OverlayChoice.save(editor, which);
                        editor.apply();
                    });
            return true;
        });
        if (com.limelight.ui.PluginSession.supported()) {
            fragment.findPreference("plugins").setOnPreferenceClickListener(preference -> {
                com.limelight.ui.PluginsActivity.open(fragment.getActivity());
                return true;
            });
        } else fragment.removeSetting("plugins");
        fragment.findPreference(AppTheme.THEME).setOnPreferenceClickListener(preference -> {
            SharedPreferences prefs = fragment.getPreferenceManager().getSharedPreferences();
            showChoices(fragment.getActivity(), R.string.title_theme, R.array.theme_choice_names, ThemeChoice.read(prefs), 0, which -> {
                SharedPreferences.Editor editor = prefs.edit();
                ThemeChoice.save(editor, which);
                editor.apply();
            });
            return true;
        });
        for (String moreSection : StreamSettings.SECTIONS.keySet()) {
            Preference more = fragment.findPreference(StreamSettings.MORE_PREFIX + moreSection);
            if (more == null) continue;
            more.setOnPreferenceClickListener(preference -> {
                fragment.toggleMore(moreSection);
                return true;
            });
        }
        fragment.findPreference("controller_button_mapping").setOnPreferenceClickListener(preference -> {
            fragment.startActivity(new Intent(fragment.getActivity(), ControllerMappingActivity.class));
            return true;
        });
        fragment.findPreference(PlayerOrderSheet.PLAYERS).setOnPreferenceClickListener(preference -> {
            PlayerOrderSheet.show(fragment.getActivity(), fragment::devicesChanged);
            return true;
        });
        fragment.findPreference("controller_test").setOnPreferenceClickListener(preference -> {
            fragment.startActivity(new Intent(fragment.getActivity(), ControllerTestActivity.class));
            return true;
        });
        Preference stickCal = fragment.findPreference("controller_stick_calibration");
        if (stickCal != null) {
            stickCal.setOnPreferenceClickListener(preference -> {
                fragment.startActivity(new Intent(fragment.getActivity(), StickCalibrationActivity.class));
                return true;
            });
        }
        Preference hudCustomize = fragment.findPreference(SettingRules.HUD_CUSTOMIZE);
        if (hudCustomize != null) {
            hudCustomize.setOnPreferenceClickListener(preference -> {
                SharedPreferences prefs = fragment.getPreferenceManager().getSharedPreferences();
                com.limelight.binding.video.PerformanceHudConfig current =
                        com.limelight.binding.video.PerformanceHudConfig.load(prefs);
                UiHelper.showDialog(fragment.getActivity(),
                        com.limelight.ui.PerformanceHudDialog.create(fragment.getActivity(), current, updated -> {
                            SharedPreferences.Editor editor = prefs.edit();
                            updated.save(editor);
                            editor.apply();
                        }));
                return true;
            });
        }
        fragment.findPreference("gyro_mapping_profiles").setOnPreferenceClickListener(preference -> {
            GyroProfileEditor.open(fragment.getActivity());
            return true;
        });
        for (String shortcuts : new String[] {"keyboard_shortcuts_editor", "controller_shortcut_combos"}) {
            fragment.findPreference(shortcuts).setOnPreferenceClickListener(preference -> {
                fragment.startActivity(new Intent(fragment.getActivity(), KeyboardShortcutsActivity.class));
                return true;
            });
        }
        fragment.findPreference(com.limelight.binding.input.PadCombos.PREF).setOnPreferenceClickListener(preference -> {
            fragment.startActivity(new Intent(fragment.getActivity(), ControllerButtonCombosActivity.class));
            return true;
        });
        fragment.findPreference(com.limelight.ui.ControlCenterFavorites.FAVORITES_KEY).setOnPreferenceClickListener(preference -> {
            com.limelight.ui.ControlCenterFavorites.show(fragment.getActivity());
            return true;
        });
        fragment.findPreference("radial_wheel_places").setOnPreferenceClickListener(preference -> {
            fragment.startActivity(new Intent(fragment.getActivity(), RadialWheelActivity.class));
            return true;
        });
        fragment.findPreference("stream_hotkeys").setOnPreferenceClickListener(preference -> {
            fragment.startActivity(new Intent(fragment.getActivity(), StreamHotkeysActivity.class));
            return true;
        });
        fragment.findPreference("export_latency_csv").setOnPreferenceClickListener(new Preference.OnPreferenceClickListener() {
            @Override
            public boolean onPreferenceClick(Preference preference) {
                ((StreamSettings) fragment.getActivity()).ui.exportLatencyCsv();
                return true;
            }
        });
    }

    private static void pruneUnsupportedHardwareRows(StreamSettingsFragment fragment, PreferenceScreen screen,
            StreamSettings activity) {
        // A TV does not turn and has no handheld vibration motor.
        if (activity.getPackageManager().hasSystemFeature(PackageManager.FEATURE_LEANBACK)) {
            fragment.removeSetting(StreamOrientation.PREF);
            fragment.removeSetting(PicturePosition.PREF);
            fragment.removeSetting(PreferenceConfiguration.STEAM_HAPTICS_TARGET_PREF_STRING);
        }

        // Mobile data rows only where there is mobile data, unless a value set earlier still acts (roaming's
        // choice of it likewise, SwitchPairChoice.offered).
        if (!SettingRules.hasMobileData(activity)) {
            SharedPreferences stored = fragment.getPreferenceManager().getSharedPreferences();
            if (!SettingRules.mobileBitrateShown(activity, stored)) {
                fragment.removeSetting(PreferenceConfiguration.MOBILE_BITRATE_PREF_STRING);
            }
        }

        // hide on-screen controls category on non touch screen devices
        if (!activity.getPackageManager().hasSystemFeature(PackageManager.FEATURE_TOUCHSCREEN)) {
            PreferenceCategory category =
                    (PreferenceCategory) fragment.findPreference("category_onscreen_controls");
            screen.removePreference(category);
            fragment.removeSetting("checkbox_show_onscreen_controls");
            fragment.removeSetting("checkbox_osc_below");
            // The floating menu button is for touch; a TV opens the menu from the remote or controller.
            PreferenceCategory menu = (PreferenceCategory) fragment.findPreference("category_stream_menu");
            Preference floating = fragment.findPreference(PreferenceConfiguration.FLOATING_MENU_BUTTON_PREF_STRING);
            if (menu != null && floating != null) menu.removePreference(floating);
        }

        // Hide the mouse mode on pre-Oreo (which doesn't have pointer capture) and NVIDIA SHIELD devices (which
        // support raw mouse input in pointer capture mode); the mouse is Captured there (MouseModeChoice.offered).
        if (!MouseModeChoice.offered(activity)) {
            fragment.removeSetting("checkbox_absolute_mouse_mode");
        }

        // Hide gamepad motion sensor option when running on OSes before Android 12.
        // Support for motion, LED, battery, and other extensions were introduced in S.
        if (Build.VERSION.SDK_INT < Build.VERSION_CODES.S) {
            fragment.removeSetting("checkbox_gamepad_motion_sensors");
        }

        // Hide gamepad motion sensor fallback option if the device has no gyro or accelerometer
        if (!activity.getPackageManager().hasSystemFeature(PackageManager.FEATURE_SENSOR_ACCELEROMETER) &&
                !activity.getPackageManager().hasSystemFeature(PackageManager.FEATURE_SENSOR_GYROSCOPE)) {
            fragment.removeSetting("checkbox_gamepad_motion_fallback");
            // Nor does a controller's own gyro arrive before Android 12.
            if (Build.VERSION.SDK_INT < Build.VERSION_CODES.S) fragment.removeSetting("list_gyro_button");
        }

        // The microphone switch turns on only once microphone access is allowed.
        SwitchPreference mic = (SwitchPreference) fragment.findPreference(PreferenceConfiguration.ENABLE_MIC_PREF_STRING);
        mic.setOnPreferenceChangeListener((preference, value) -> {
            if (!Boolean.TRUE.equals(value) || fragment.hasMicPermission()) {
                return true;
            }
            fragment.requestPermissions(new String[] {Manifest.permission.RECORD_AUDIO}, StreamSettingsFragment.MIC_PERMISSION_REQUEST);
            return false;
        });

        SwitchPreference dualSense = (SwitchPreference) fragment.findPreference("checkbox_usb_dualsense");
        dualSense.setOnPreferenceChangeListener((preference, value) -> {
            if (!Boolean.TRUE.equals(value)) {
                return true;
            }
            showDualSenseConsent(fragment, dualSense);
            return false;
        });
        if (fragment.dualSenseConsentShowing && fragment.getActivity() != null && !fragment.getActivity().isFinishing()) {
            showDualSenseConsent(fragment, dualSense);
        }

        // Hide USB driver options on devices without USB host support
        if (!activity.supportsUsbHost()) {
            screen.removePreference(fragment.findPreference("category_usb_controllers"));
        }

        // Remove PiP mode on devices pre-Oreo, where the feature is not available (some low RAM devices),
        // and on Fire OS where it violates the Amazon App Store guidelines for some reason.
        if (Build.VERSION.SDK_INT < Build.VERSION_CODES.O ||
                !activity.getPackageManager().hasSystemFeature("android.software.picture_in_picture") ||
                activity.getPackageManager().hasSystemFeature("com.amazon.software.fireos")) {
            fragment.removeSetting("checkbox_enable_pip");
        }

        // Remove the vibration options if the device can't vibrate
        Vibrator vibrator = (Vibrator) activity.getSystemService(Context.VIBRATOR_SERVICE);
        if (vibrator == null || !vibrator.hasVibrator()) {
            fragment.removeSetting("checkbox_vibrate_fallback");
            fragment.removeSetting(PreferenceConfiguration.VIBRATE_ALWAYS_PREF_STRING);
            fragment.removeSetting("seekbar_vibrate_fallback_strength");
            fragment.removeSetting(PreferenceConfiguration.STEAM_HAPTICS_TARGET_PREF_STRING);
            // The entire OSC category may have already been removed by the touchscreen check above
            fragment.removeSetting("checkbox_vibrate_osc");
        } else if (Build.VERSION.SDK_INT < Build.VERSION_CODES.O ||
                !vibrator.hasAmplitudeControl()) {
            // Remove the vibration strength selector of the device doesn't have amplitude control
            fragment.removeSetting("seekbar_vibrate_fallback_strength");
        }
    }

    private static void showDualSenseConsent(StreamSettingsFragment fragment, SwitchPreference dualSense) {
        Activity activity = fragment.getActivity();
        if (activity == null || activity.isFinishing() || activity.isDestroyed()) {
            return;
        }
        fragment.dualSenseConsentShowing = true;
        AlertDialog dialog = new NavigationDialogBuilder(activity)
                .setTitle(R.string.title_usb_dualsense)
                .setMessage(R.string.usb_dualsense_permission_info)
                .setPositiveButton(R.string.usb_dualsense_enable, (d, which) -> {
                    fragment.dualSenseConsentShowing = false;
                    dualSense.setChecked(true);
                })
                .setNegativeButton(android.R.string.cancel, (d, which) -> fragment.dualSenseConsentShowing = false)
                .setOnCancelListener(d -> fragment.dualSenseConsentShowing = false)
                .create();
        UiHelper.showDialog(activity, dialog, d -> {
            if (!activity.isChangingConfigurations()) {
                fragment.dualSenseConsentShowing = false;
            }
        });
    }

    /** Frame generation was turned on: with a lowest-delay pacing it does nothing, so the switch is right here. */
    private static void offerItsPacing(StreamSettingsFragment fragment) {
        SharedPreferences prefs = fragment.getPreferenceManager().getSharedPreferences();
        if (!SettingRules.showsAsTheyCome(prefs) || SettingRules.vrrOn(fragment.getActivity(), prefs)) return;
        String pacing = fragment.getString(FramePacingChoice.isUltra(FramePacingChoice.read(prefs)) ?
                R.string.pacing_ultra : R.string.pacing_latency);
        new NavigationDialogBuilder(fragment.getActivity()).setTitle(R.string.title_frame_generation)
                .setMessage(fragment.getString(R.string.frame_generation_pacing_message, pacing))
                .setPositiveButton(R.string.frame_generation_pacing_switch, (dialog, which) -> {
                    TipSettings.picked(fragment.getActivity(), TipSettings.AUTO_PACING);
                    BalancedPacingNotice.nothingToAsk(fragment.getActivity());
                    ((ListPreference) fragment.findPreference(PreferenceConfiguration.FRAME_PACING_PREF_STRING))
                            .setValue(FramePacingChoice.BALANCED);
                })
                .setNegativeButton(android.R.string.cancel, null).show();
    }
}

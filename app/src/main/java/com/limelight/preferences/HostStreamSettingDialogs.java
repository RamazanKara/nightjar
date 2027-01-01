package com.limelight.preferences;

import android.text.Editable;
import android.text.InputType;
import android.text.TextWatcher;
import android.util.DisplayMetrics;
import android.view.View;
import android.widget.ArrayAdapter;
import android.widget.EditText;
import android.widget.LinearLayout;
import android.widget.ScrollView;
import android.widget.TextView;

import androidx.appcompat.app.AlertDialog;

import com.google.android.material.checkbox.MaterialCheckBox;
import com.google.android.material.slider.Slider;
import com.google.android.material.textfield.TextInputEditText;
import com.google.android.material.textfield.TextInputLayout;
import com.limelight.R;
import com.limelight.binding.video.PyroWaveDecoderRenderer;
import com.limelight.binding.video.UpscalingPolicy;
import com.limelight.nvstream.http.HostCapabilities;
import com.limelight.nvstream.wol.WakeTargets;
import com.limelight.ui.NavigationDialogBuilder;
import com.limelight.ui.GlassSlider;
import com.limelight.ui.StepSlider;
import com.limelight.utils.UiHelper;

import java.util.ArrayList;
import java.util.Collections;
import java.util.List;

import static com.limelight.preferences.HostStreamProfileSummary.*;

/**
 * Interactive picker and form dialogs for per-PC, named-profile, and per-game overrides in {@link HostStreamSettings}.
 */
final class HostStreamSettingDialogs {
    private HostStreamSettingDialogs() {}

    private static ArrayAdapter<CharSequence> choices(HostStreamSettings activity, CharSequence[] items) {
        return new ArrayAdapter<>(activity, R.layout.settings_host_choice, items);
    }

    static void showSwitch(HostStreamSettings.SettingsFragment fragment, HostStreamSettings activity,
                           String key, int title) {
        boolean allPcs = switchValue(activity.global, key);
        Boolean own = switchOverride(activity, key);
        CharSequence[] items = {
                inheritOption(activity, switchField(key), switchText(activity, key, allPcs)),
                switchText(activity, key, true),
                switchText(activity, key, false)};
        int checked = own == null ? 0 : own ? 1 : 2;
        new NavigationDialogBuilder(activity).setTitle(title)
                .setSingleChoiceItems(choices(activity, items), checked, (dialog, which) -> {
                    setSwitchOverride(activity, key, which == 0 ? null : which == 1);
                    fragment.updateSummaries();
                    dialog.dismiss();
                }).setNegativeButton(android.R.string.cancel, null).show();
    }

    static void showSoundDestination(HostStreamSettings.SettingsFragment fragment, HostStreamSettings activity) {
        HostStreamProfile own = activity.overrides;
        int inherited = SwitchPairChoice.soundDestination(activity.global.playHostAudio, activity.global.muteAudio);
        String inheritedLabel = SwitchPairChoice.soundDestinationLabel(activity, inherited);
        HostStreamProfile.Field field = own.playHostAudio == null && own.muteAudio != null
                ? HostStreamProfile.Field.MUTE_AUDIO : HostStreamProfile.Field.PLAY_HOST_AUDIO;
        CharSequence[] items = {
                inheritOption(activity, field, inheritedLabel),
                activity.getString(R.string.sound_destination_this_device),
                activity.getString(R.string.sound_destination_both),
                activity.getString(R.string.sound_destination_pc)};
        int checked = 0;
        if (own.playHostAudio != null || own.muteAudio != null) {
            int resolved = SwitchPairChoice.soundDestination(
                    own.playHostAudio != null ? own.playHostAudio : activity.global.playHostAudio,
                    own.muteAudio != null ? own.muteAudio : activity.global.muteAudio);
            checked = resolved >= 0 ? resolved + 1 : -1;
        }
        new NavigationDialogBuilder(activity).setTitle(R.string.title_sound_destination)
                .setSingleChoiceItems(choices(activity, items), checked, (dialog, which) -> {
                    if (which == 0) {
                        own.playHostAudio = null;
                        own.muteAudio = null;
                    } else {
                        int picked = which - 1;
                        own.playHostAudio = SwitchPairChoice.SOUND_DESTINATION.first(picked);
                        own.muteAudio = SwitchPairChoice.SOUND_DESTINATION.second(picked);
                    }
                    fragment.updateSummaries();
                    dialog.dismiss();
                }).setNegativeButton(android.R.string.cancel, null).show();
    }

    static void showVrr(HostStreamSettings.SettingsFragment fragment, HostStreamSettings activity) {
        HostStreamProfile own = activity.overrides;
        CharSequence[] items = {inheritOption(activity, HostStreamProfile.Field.VRR, vrrText(activity, activity.global)),
                onOff(activity, true), onOff(activity, false)};
        int checked = own.vrr == null ? 0 : own.vrr ? 1 : 2;
        new NavigationDialogBuilder(activity).setTitle(R.string.title_vrr)
                .setSingleChoiceItems(choices(activity, items), checked, (dialog, which) -> {
                    own.vrr = which == 0 ? null : which == 1;
                    fragment.updateSummaries();
                    dialog.dismiss();
                }).setNegativeButton(android.R.string.cancel, null).show();
    }

    static void showPreset(HostStreamSettings.SettingsFragment fragment, HostStreamSettings activity) {
        GameProfilePreset[] presets = GameProfilePreset.values();
        int quality = activity.qualityBitrate();
        CharSequence[] items = new CharSequence[presets.length];
        for (int i = 0; i < presets.length; i++) {
            items[i] = activity.getString(presets[i].title) + "\n" + activity.getString(presets[i].summary);
        }
        new NavigationDialogBuilder(activity).setTitle(R.string.game_preset_title)
                .setSingleChoiceItems(choices(activity, items), activity.overrides.isEmpty() ? -1
                                : GameProfilePreset.of(activity.overrides, quality).ordinal(),
                        (dialog, which) -> {
                            presets[which].apply(activity.overrides, quality);
                            fragment.updateSummaries();
                            dialog.dismiss();
                        }).setNegativeButton(android.R.string.cancel, null).show();
    }

    static void showPacing(HostStreamSettings.SettingsFragment fragment, HostStreamSettings activity) {
        String[] names = activity.getResources().getStringArray(R.array.frame_pacing_choice_names);
        CharSequence[] items = new CharSequence[names.length + 1];
        items[0] = inheritOption(activity, HostStreamProfile.Field.PACING, pacingText(activity, activity.global));
        System.arraycopy(names, 0, items, 1, names.length);
        HostStreamProfile own = activity.overrides;
        int checked = own.pacing == null ? 0 : 1 + Math.max(0, FramePacingChoice.index(FramePacingChoice.of(own.pacing)));
        new NavigationDialogBuilder(activity).setTitle(R.string.title_frame_pacing)
                .setSingleChoiceItems(choices(activity, items), checked, (dialog, which) -> {
                    FramePacingChoice.save(activity.overrides, which == 0 ? null : FramePacingChoice.VALUES[which - 1]);
                    fragment.updateSummaries();
                    dialog.dismiss();
                }).setNegativeButton(android.R.string.cancel, null).show();
    }

    static void showEnhancement(HostStreamSettings.SettingsFragment fragment, HostStreamSettings activity,
                                HostStreamProfile.Field field, int title) {
        String own = field == HostStreamProfile.Field.RTX_HDR ? activity.overrides.rtxHdr : activity.overrides.rtxVideo;
        Boolean below = field == HostStreamProfile.Field.RTX_HDR ? activity.global.rtxHdr : activity.global.rtxVideo;
        String[] values = {
                null,
                HostStreamProfile.RTX_ENHANCE_HOST,
                HostStreamProfile.RTX_ENHANCE_ON,
                HostStreamProfile.RTX_ENHANCE_OFF
        };
        CharSequence[] items = {
                inheritOption(activity, field, enhancementText(activity, below)),
                enhancementText(activity, null),
                onOff(activity, true),
                onOff(activity, false)
        };
        int checked = 0;
        if (HostStreamProfile.RTX_ENHANCE_HOST.equals(own)) checked = 1;
        else if (HostStreamProfile.RTX_ENHANCE_ON.equals(own)) checked = 2;
        else if (HostStreamProfile.RTX_ENHANCE_OFF.equals(own)) checked = 3;
        new NavigationDialogBuilder(activity).setTitle(title)
                .setSingleChoiceItems(choices(activity, items), checked, (dialog, which) -> {
                    String chosen = values[which];
                    if (field == HostStreamProfile.Field.RTX_HDR) activity.overrides.rtxHdr = chosen;
                    else activity.overrides.rtxVideo = chosen;
                    fragment.updateSummaries();
                    dialog.dismiss();
                }).setNegativeButton(android.R.string.cancel, null).show();
    }

    static void showEmulatedController(HostStreamSettings.SettingsFragment fragment, HostStreamSettings activity) {
        String own = activity.overrides.emulatedController;
        String below = EmulatedControllerPolicy.normalize(activity.global.emulatedController);
        List<String> values = EmulatedControllerPolicy.offeredValues(
                activity.supportsExtendedEmulatedControllers(), own, below);
        CharSequence[] items = new CharSequence[values.size() + 1];
        items[0] = inheritOption(activity, HostStreamProfile.Field.EMULATED_CONTROLLER,
                emulatedControllerText(activity, below));
        int checked = 0;
        String ownNormalized = own == null ? null : EmulatedControllerPolicy.normalize(own);
        for (int i = 0; i < values.size(); i++) {
            String value = values.get(i);
            items[i + 1] = emulatedControllerText(activity, value);
            if (value.equals(ownNormalized)) checked = i + 1;
        }
        new NavigationDialogBuilder(activity).setTitle(R.string.title_list_emulated_controller)
                .setSingleChoiceItems(choices(activity, items), checked, (dialog, which) -> {
                    activity.overrides.emulatedController = which == 0 ? null : values.get(which - 1);
                    fragment.updateSummaries();
                    dialog.dismiss();
                }).setNegativeButton(android.R.string.cancel, null).show();
    }

    static void showHdrFormat(HostStreamSettings.SettingsFragment fragment, HostStreamSettings activity) {
        List<HdrFormatChoice> values = HdrFormatChoice.offered(activity, activity.overrides.hdrFormat);
        String[] names = activity.getResources().getStringArray(R.array.hdr_format_names);
        CharSequence[] items = new CharSequence[values.size() + 1];
        items[0] = inheritOption(activity, HostStreamProfile.Field.HDR_FORMAT,
                names[activity.global.hdrFormat.ordinal()]);
        for (int i = 0; i < values.size(); i++) items[i + 1] = names[values.get(i).ordinal()];
        HdrFormatChoice own = activity.overrides.hdrFormat;
        int checked = own == null ? 0 : values.indexOf(own) < 0 ? -1 : values.indexOf(own) + 1;
        new NavigationDialogBuilder(activity).setTitle(R.string.title_hdr_format)
                .setSingleChoiceItems(choices(activity, items), checked, (dialog, which) -> {
                    activity.overrides.hdrFormat = which == 0 ? null : values.get(which - 1);
                    fragment.updateSummaries();
                    dialog.dismiss();
                }).setNegativeButton(android.R.string.cancel, null).show();
    }

    static void showFrameGeneration(HostStreamSettings.SettingsFragment fragment, HostStreamSettings activity) {
        FrameGenerationChoice own = activity.overrides.frameGeneration;
        List<FrameGenerationChoice> values = FrameGenerationChoice.offered(activity, own);
        String[] names = activity.getResources().getStringArray(R.array.frame_generation_choice_names);
        CharSequence[] items = new CharSequence[values.size() + 1];
        items[0] = inheritOption(activity, HostStreamProfile.Field.FRAME_GENERATION,
                names[activity.global.frameGeneration.ordinal()]);
        for (int i = 0; i < values.size(); i++) items[i + 1] = names[values.get(i).ordinal()];
        new NavigationDialogBuilder(activity).setTitle(R.string.title_frame_generation)
                .setSingleChoiceItems(choices(activity, items), own == null ? 0 : values.indexOf(own) + 1, (dialog, which) -> {
                    activity.overrides.frameGeneration = which == 0 ? null : values.get(which - 1);
                    fragment.updateSummaries();
                    dialog.dismiss();
                }).setNegativeButton(android.R.string.cancel, null).show();
    }

    static void showDisplayScale(HostStreamSettings.SettingsFragment fragment, HostStreamSettings activity) {
        int[] values = PreferenceConfiguration.VIRTUAL_DISPLAY_DPI_VALUES;
        CharSequence[] items = new CharSequence[values.length + 1];
        items[0] = inheritOption(activity, HostStreamProfile.Field.DISPLAY_SCALE,
                displayScaleText(activity, activity.global.virtualDisplayDpi));
        int checked = 0;
        for (int i = 0; i < values.length; i++) {
            items[i + 1] = displayScaleText(activity, values[i]);
            if (activity.overrides.displayScale != null && activity.overrides.displayScale == values[i]) checked = i + 1;
        }
        new NavigationDialogBuilder(activity).setTitle(R.string.title_virtual_display_dpi)
                .setSingleChoiceItems(choices(activity, items), checked, (dialog, which) -> {
                    activity.overrides.displayScale = which == 0 ? null : values[which - 1];
                    fragment.updateSummaries();
                    dialog.dismiss();
                }).setNegativeButton(android.R.string.cancel, null).show();
    }

    static void showCodec(HostStreamSettings.SettingsFragment fragment, HostStreamSettings activity) {
        String[] codecs = activity.getResources().getStringArray(R.array.host_profile_codecs);
        int offered = gate(activity, HostCapabilities.Feature.PYROWAVE).isVisible() ? codecs.length :
                PreferenceConfiguration.FormatOption.FORCE_PYROWAVE.ordinal();
        CharSequence[] items = new CharSequence[offered + 1];
        items[0] = inheritOption(activity, HostStreamProfile.Field.CODEC,
                codecs[activity.global.videoFormat.ordinal()]);
        System.arraycopy(codecs, 0, items, 1, offered);
        int noPyroWave = PyroWaveDecoderRenderer.neverAvailableReason();
        int pyroWave = PreferenceConfiguration.FormatOption.FORCE_PYROWAVE.ordinal() + 1;
        if (noPyroWave != 0 && pyroWave < items.length) {
            items[pyroWave] = items[pyroWave] + " · " + activity.getString(noPyroWave);
        }
        PreferenceConfiguration.FormatOption own = activity.overrides.codec;
        int checked = own == null ? 0 : own.ordinal() < offered ? own.ordinal() + 1 : -1;
        new NavigationDialogBuilder(activity).setTitle(R.string.title_video_format)
                .setSingleChoiceItems(choices(activity, items), checked, (dialog, which) -> {
                    activity.overrides.codec = which == 0 ? null :
                            PreferenceConfiguration.FormatOption.values()[which - 1];
                    fragment.updateSummaries();
                    dialog.dismiss();
                }).setNegativeButton(android.R.string.cancel, null).show();
    }

    static void showUpscaling(HostStreamSettings.SettingsFragment fragment, HostStreamSettings activity) {
        String[] modes = activity.getResources().getStringArray(R.array.upscaling_names);
        CharSequence[] items = new CharSequence[modes.length + 1];
        items[0] = inheritOption(activity, HostStreamProfile.Field.UPSCALING,
                modes[activity.global.upscalingMode.ordinal()]);
        System.arraycopy(modes, 0, items, 1, modes.length);
        UpscalingPolicy.Mode own = activity.overrides.upscalingMode;
        AlertDialog picker = new NavigationDialogBuilder(activity).setTitle(R.string.title_upscaling)
                .setSingleChoiceItems(choices(activity, items), own == null ? 0 : own.ordinal() + 1, (dialog, which) -> {
                    activity.overrides.upscalingMode = which == 0 ? null : UpscalingPolicy.Mode.values()[which - 1];
                    fragment.updateSummaries();
                    dialog.dismiss();
                }).setNeutralButton(R.string.help, null)
                .setNegativeButton(android.R.string.cancel, null).create();
        UiHelper.showDialog(activity, picker);
        picker.getButton(AlertDialog.BUTTON_NEUTRAL).setOnClickListener(view ->
                UiHelper.showDialog(activity, new NavigationDialogBuilder(activity).setTitle(R.string.title_upscaling)
                        .setMessage(R.string.summary_upscaling).setPositiveButton(android.R.string.ok, null).create()));
    }

    static void showDisplay(HostStreamSettings.SettingsFragment fragment, HostStreamSettings activity) {
        PreferenceConfiguration config = activity.effective();
        CharSequence allPcs = DisplayArrangementChoice.names(activity, true)[DisplayArrangementChoice.choice(
                HostDisplayChoice.loadMain(activity), switchValue(activity.global, "virtual"), true)];
        AlertDialog picker = HostDisplaySettings.create(activity, activity.hostUuid, activity.computer.displayName(),
                inheritMain(activity, allPcs.toString()), ownDisplay(activity), switchValue(config, "virtual"),
                activity::saveVirtualDisplay, fragment::updateSummaries);
        fragment.showEditor("display", picker);
        HostDisplaySettings.bindHelp(activity, picker);
    }

    static void showSharpness(HostStreamSettings.SettingsFragment fragment, HostStreamSettings activity) {
        PreferenceConfiguration config = activity.effective();
        LinearLayout form = form(activity);
        TextView value = new TextView(activity);
        Slider slider = new GlassSlider(activity);
        slider.setId(R.id.host_profile_sharpness);
        MaterialCheckBox allPcs = sameAsAll(activity, form, HostStreamProfile.Field.SHARPNESS,
                activity.getString(R.string.upscaling_sharpness_value,
                activity.global.upscalingSharpness), activity.overrides.upscalingSharpness == null);
        value.setText(activity.getString(R.string.upscaling_sharpness_value, config.upscalingSharpness));
        value.setTextAppearance(activity, R.style.TextAppearance_Nightjar_ScreenTitle);
        form.addView(value);
        slider.setContentDescription(activity.getString(R.string.title_upscaling_sharpness));
        slider.setValueFrom(0);
        slider.setValueTo(100);
        slider.setStepSize(1);
        slider.setValue(config.upscalingSharpness);
        StepSlider.showValue(slider, strength -> activity.getString(R.string.upscaling_sharpness_value, strength));
        slider.setEnabled(!allPcs.isChecked());
        allPcs.setOnCheckedChangeListener((button, checked) -> slider.setEnabled(!checked));
        slider.addOnChangeListener((view, strength, fromUser) ->
                value.setText(activity.getString(R.string.upscaling_sharpness_value, Math.round(strength))));
        form.addView(slider);
        fragment.showEditor("sharpness", new NavigationDialogBuilder(activity)
                .setTitle(R.string.title_upscaling_sharpness).setView(scrollable(activity, form))
                .setPositiveButton(android.R.string.ok, (dialog, which) -> {
                    activity.overrides.upscalingSharpness = allPcs.isChecked() ? null : Math.round(slider.getValue());
                    fragment.updateSummaries();
                }).setNegativeButton(android.R.string.cancel, null).create());
    }

    /** The inherited slot is distinct from choosing the same rate explicitly, even on a 60 Hz display. */
    static void showRefresh(HostStreamSettings.SettingsFragment fragment, HostStreamSettings activity) {
        List<Integer> rates = new ArrayList<>();
        int panel = Math.round(100 * PreferenceConfiguration.panelMaxRefreshRate(activity));
        for (String preset : activity.getResources().getStringArray(R.array.fps_values)) {
            int rate = HostStreamProfile.parseRefreshRate(preset);
            if (rate <= 6000 || activity.global.unlockFps || panel >= rate - 200) rates.add(rate);
        }
        if (panel >= 100 && panel <= 100000 && !rates.contains(panel)) rates.add(panel);
        int inherited = refreshRate(activity.global);
        if (!rates.contains(inherited)) rates.add(inherited);
        Collections.sort(rates);
        Integer own = activity.overrides.refreshRateX100;
        int custom = rates.size() + 1;
        CharSequence[] choices = new CharSequence[custom + 1];
        choices[0] = inheritOption(activity, HostStreamProfile.Field.REFRESH, refreshText(activity, activity.global));
        for (int i = 0; i < rates.size(); i++) {
            choices[i + 1] = refreshText(activity, rates.get(i));
        }
        boolean other = own != null && !rates.contains(own);
        choices[custom] = other ? activity.getString(R.string.resolution_custom_size, refreshText(activity, own))
                : activity.getString(R.string.resolution_custom);
        int checked = own == null ? 0 : other ? custom : rates.indexOf(own) + 1;
        fragment.showEditor("refresh", new NavigationDialogBuilder(activity).setTitle(R.string.title_fps_list)
                .setSingleChoiceItems(choices(activity, choices), checked, (dialog, which) -> {
                    dialog.dismiss();
                    if (which == custom) {
                        showNumber(fragment, activity, "refresh_custom", R.string.host_profile_refresh);
                        return;
                    }
                    activity.overrides.refreshRateX100 = which == 0 ? null : rates.get(which - 1);
                    fragment.updateSummaries();
                }).setNegativeButton(android.R.string.cancel, null).create());
    }

    /** Follow future screen changes, lock the current dimensions, or choose another fixed size. */
    static void showResolution(HostStreamSettings.SettingsFragment fragment, HostStreamSettings activity) {
        String panel = PreferenceConfiguration.nativeResolution(activity);
        if (panel == null) {
            DisplayMetrics metrics = new DisplayMetrics();
            activity.getWindowManager().getDefaultDisplay().getRealMetrics(metrics);
            panel = Math.max(metrics.widthPixels, metrics.heightPixels) + "x" + Math.min(metrics.widthPixels, metrics.heightPixels);
        }
        int width = PreferenceConfiguration.getWidthFromResolutionString(panel);
        List<String> sizes = new ArrayList<>();
        for (String size : activity.getResources().getStringArray(R.array.resolution_values)) {
            int w = PreferenceConfiguration.getWidthFromResolutionString(size);
            if (w >= 1280 && w <= Math.max(width, 1920)) sizes.add(size);
        }
        int height = PreferenceConfiguration.getHeightFromResolutionString(panel);
        if (!sizes.contains(panel) && width >= 64 && width <= 16384 && height >= 64 && height <= 16384) {
            sizes.add(0, panel);
        }
        String inherited = activity.global.width + "x" + activity.global.height;
        if (!activity.global.resolutionFollowsScreen && !sizes.contains(inherited)) sizes.add(inherited);
        HostStreamProfile own = activity.overrides;
        int custom = sizes.size() + 2;
        CharSequence[] choices = new CharSequence[custom + 1];
        choices[0] = inheritOption(activity, HostStreamProfile.Field.RESOLUTION, resolutionText(activity, activity.global));
        choices[1] = activity.getString(R.string.host_profile_native);
        for (int i = 0; i < sizes.size(); i++) choices[i + 2] = sizes.get(i).replace("x", " × ");
        choices[custom] = activity.getString(R.string.resolution_custom);
        int checked = 0;
        if (Boolean.TRUE.equals(own.nativeResolution)) checked = 1;
        else if (Boolean.FALSE.equals(own.nativeResolution)) {
            String fixed = own.width + "x" + own.height;
            int index = sizes.indexOf(fixed);
            checked = index < 0 ? custom : index + 2;
            if (index < 0) choices[custom] = activity.getString(R.string.resolution_custom_size, fixed.replace("x", " × "));
        }
        fragment.showEditor("resolution", new NavigationDialogBuilder(activity).setTitle(R.string.title_resolution_list)
                .setSingleChoiceItems(choices(activity, choices), checked, (dialog, which) -> {
                    dialog.dismiss();
                    if (which == custom) {
                        showCustomResolution(fragment, activity);
                        return;
                    }
                    if (which < 2) {
                        own.nativeResolution = which == 0 ? null : Boolean.TRUE;
                        own.width = own.height = null;
                    } else {
                        String fixed = sizes.get(which - 2);
                        own.nativeResolution = false;
                        own.width = PreferenceConfiguration.getWidthFromResolutionString(fixed);
                        own.height = PreferenceConfiguration.getHeightFromResolutionString(fixed);
                    }
                    fragment.updateSummaries();
                }).setNegativeButton(android.R.string.cancel, null).create());
    }

    static void showCustomResolution(HostStreamSettings.SettingsFragment fragment, HostStreamSettings activity) {
        PreferenceConfiguration config = activity.effective();
        LinearLayout form = form(activity);
        EditText width = field(activity, form, R.string.host_profile_width, Integer.toString(config.width), false);
        EditText height = field(activity, form, R.string.host_profile_height, Integer.toString(config.height), false);
        AlertDialog dialog = new NavigationDialogBuilder(activity).setTitle(R.string.title_resolution_list)
                .setView(scrollable(activity, form)).setPositiveButton(android.R.string.ok, null)
                .setNegativeButton(android.R.string.cancel, null).create();
        fragment.showEditor("resolution_custom", dialog);
        dialog.getButton(AlertDialog.BUTTON_POSITIVE).setOnClickListener(v -> {
            Integer w = readNumber(activity, width, 64, 16384);
            Integer h = readNumber(activity, height, 64, 16384);
            if (w == null || h == null) return;
            activity.overrides.nativeResolution = false;
            activity.overrides.width = w;
            activity.overrides.height = h;
            fragment.updateSummaries();
            dialog.dismiss();
        });
    }

    static void showNumber(HostStreamSettings.SettingsFragment fragment, HostStreamSettings activity,
                           String key, int title) {
        PreferenceConfiguration config = activity.effective();
        PreferenceConfiguration global = activity.global;
        HostStreamProfile own = activity.overrides;
        LinearLayout form = form(activity);
        String value, inheritedValue;
        MaterialCheckBox inherit;
        boolean refresh = key.equals("refresh_custom");
        boolean bitrate = key.equals("bitrate");
        int mostKbps = config.maxBitrateKbps();
        if (refresh) {
            value = HostStreamProfile.formatRefreshRate(refreshRate(config));
            inherit = null; // The rate list already has the inherit choice.
            inheritedValue = null;
        } else if (bitrate) {
            value = HostStreamProfile.formatBitrateMbps(config.bitrate);
            // Automatic bitrate follows the draft's frame rate and resolution even before Save.
            int inherited = Math.min(mostKbps, global.automaticBitrate ? config.automaticBitrateKbps() : global.bitrate);
            inheritedValue = HostStreamProfile.formatBitrateMbps(inherited);
            inherit = sameAsAll(activity, form, HostStreamProfile.Field.BITRATE,
                    inheritedValue + " Mbps", own.bitrate == null);
        } else {
            value = Integer.toString(config.virtualDisplayScale);
            inheritedValue = Integer.toString(global.virtualDisplayScale);
            inherit = sameAsAll(activity, form, HostStreamProfile.Field.RENDER_SCALE,
                    inheritedValue + "%", own.renderScale == null);
        }
        EditText field = field(activity, form, title, value, refresh || bitrate);
        AlertDialog dialog = new NavigationDialogBuilder(activity).setTitle(title)
                .setView(scrollable(activity, form))
                .setPositiveButton(android.R.string.ok, null).setNegativeButton(android.R.string.cancel, null).create();
        fragment.showEditor(key, dialog);
        if (inherit != null) {
            // Install after restoring the editor so restoring an untouched value never creates an override.
            TextWatcher editing = new TextWatcher() {
                @Override public void beforeTextChanged(CharSequence s, int start, int count, int after) { }
                @Override public void onTextChanged(CharSequence s, int start, int before, int count) { }
                @Override public void afterTextChanged(Editable s) { inherit.setChecked(false); }
            };
            field.addTextChangedListener(editing);
            inherit.setOnCheckedChangeListener((button, checked) -> {
                if (!checked) return;
                field.removeTextChangedListener(editing);
                field.setText(inheritedValue);
                field.selectAll();
                showError(field, null);
                field.addTextChangedListener(editing);
            });
        }
        dialog.getButton(AlertDialog.BUTTON_POSITIVE).setOnClickListener(v -> {
            showError(field, null);
            boolean clear = inherit != null && inherit.isChecked();
            try {
                if (refresh) {
                    own.refreshRateX100 = HostStreamProfile.parseRefreshRate(field.getText().toString());
                } else if (bitrate) {
                    Integer kbps = clear ? null : (Integer) HostStreamProfile.parseBitrateMbps(field.getText().toString(), mostKbps);
                    // A higher bitrate chosen for PyroWave stays while the number shown for this codec is left as it is.
                    if (clear || own.bitrate == null || kbps != config.bitrate) own.bitrate = kbps;
                } else if (clear) {
                    own.renderScale = null;
                } else {
                    Integer scale = readNumber(activity, field, 50, 200);
                    if (scale == null) return;
                    own.renderScale = scale;
                }
                fragment.updateSummaries();
                dialog.dismiss();
            } catch (IllegalArgumentException e) {
                showError(field, refresh ? activity.getString(R.string.host_profile_invalid_refresh) :
                        activity.getString(R.string.host_profile_invalid_bitrate, mostKbps / 1000));
            }
        });
    }

    static void showWakeMacs(HostStreamSettings.SettingsFragment fragment, HostStreamSettings activity) {
        WakeTargets targets = new WakeTargets(activity);
        String uuid = activity.computer.uuid;
        LinearLayout form = form(activity);
        TextView help = new TextView(activity);
        help.setText(R.string.pc_settings_wake_macs_help);
        help.setTextAppearance(activity, R.style.TextAppearance_Nightjar_Body);
        help.setTextColor(com.google.android.material.color.MaterialColors.getColor(help,
                com.google.android.material.R.attr.colorOnSurfaceVariant));
        form.addView(help);
        TextInputLayout container = new TextInputLayout(activity);
        container.setHint(R.string.pc_settings_wake_macs);
        EditText field = new TextInputEditText(container.getContext());
        field.setId(R.id.host_profile_field_primary);
        field.setContentDescription(activity.getString(R.string.pc_settings_wake_macs));
        field.setInputType(InputType.TYPE_CLASS_TEXT | InputType.TYPE_TEXT_FLAG_NO_SUGGESTIONS
                | InputType.TYPE_TEXT_FLAG_MULTI_LINE);
        field.setMinHeight(Math.round(56 * activity.getResources().getDisplayMetrics().density));
        field.setText(android.text.TextUtils.join("\n", targets.manual(uuid)));
        container.addView(field);
        form.addView(container);
        AlertDialog dialog = new NavigationDialogBuilder(activity).setTitle(R.string.pc_settings_wake_macs)
                .setView(scrollable(activity, form)).setPositiveButton(android.R.string.ok, null)
                .setNegativeButton(android.R.string.cancel, null).create();
        dialog.setOnShowListener(ignored -> dialog.getButton(AlertDialog.BUTTON_POSITIVE).setOnClickListener(v -> {
            List<String> macs = WakeTargets.parseMacs(field.getText().toString());
            if (macs == null) {
                showError(field, activity.getString(R.string.pc_settings_wake_macs_invalid));
                return;
            }
            targets.storeManual(uuid, macs);
            fragment.showActions();
            dialog.dismiss();
        }));
        fragment.showEditor("wake_macs", dialog);
    }

    private static LinearLayout form(HostStreamSettings activity) {
        LinearLayout form = new LinearLayout(activity);
        form.setOrientation(LinearLayout.VERTICAL);
        int padding = Math.round(24 * activity.getResources().getDisplayMetrics().density);
        form.setPadding(padding, padding / 3, padding, 0);
        return form;
    }

    private static ScrollView scrollable(HostStreamSettings activity, LinearLayout form) {
        ScrollView scroll = new ScrollView(activity);
        scroll.setFillViewport(true);
        scroll.setClipToPadding(false);
        scroll.addView(form);
        return scroll;
    }

    private static MaterialCheckBox sameAsAll(HostStreamSettings activity, LinearLayout form,
                                              HostStreamProfile.Field field, String allPcsValue, boolean checked) {
        MaterialCheckBox box = new MaterialCheckBox(activity);
        box.setId(R.id.host_profile_follow_all);
        box.setText(inheritOption(activity, field, allPcsValue));
        box.setChecked(checked);
        form.addView(box);
        return box;
    }

    private static EditText field(HostStreamSettings activity, LinearLayout form,
                                  int title, String value, boolean decimal) {
        TextInputLayout container = new TextInputLayout(activity);
        container.setHint(title);
        EditText field = new TextInputEditText(container.getContext());
        field.setId(form.findViewById(R.id.host_profile_field_primary) == null ?
                R.id.host_profile_field_primary : R.id.host_profile_field_secondary);
        field.setContentDescription(activity.getString(title));
        field.setInputType(InputType.TYPE_CLASS_NUMBER | (decimal ? InputType.TYPE_NUMBER_FLAG_DECIMAL : 0));
        field.setSingleLine(true);
        field.setSelectAllOnFocus(true);
        field.setMinHeight(Math.round(56 * activity.getResources().getDisplayMetrics().density));
        field.setText(value);
        container.addView(field);
        form.addView(container);
        return field;
    }

    private static void showError(EditText field, String error) {
        View parent = (View) field.getParent();
        while (!(parent instanceof TextInputLayout)) parent = (View) parent.getParent();
        ((TextInputLayout) parent).setError(error);
    }

    private static Integer readNumber(HostStreamSettings activity, EditText field, int min, int max) {
        showError(field, null);
        try {
            return HostStreamProfile.requireRange(Integer.parseInt(field.getText().toString().trim()), min, max);
        } catch (IllegalArgumentException e) {
            showError(field, activity.getString(R.string.host_profile_invalid_number, min, max));
            return null;
        }
    }
}

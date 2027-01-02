package com.limelight.preferences;

import android.content.Context;
import android.content.Intent;
import android.preference.Preference;
import android.preference.PreferenceCategory;
import android.view.View;
import android.widget.Toast;

import com.limelight.LimeLog;
import com.limelight.R;
import com.limelight.RemoteSetupActivity;
import com.limelight.binding.video.DisplayFrameRatePolicy;
import com.limelight.binding.video.UpscalingPolicy;
import com.limelight.computers.ComputerDatabaseManager;
import com.limelight.computers.HostCapabilityCache;
import com.limelight.nativeapi.ConsoleRepository;
import com.limelight.nvstream.http.ComputerDetails;
import com.limelight.nvstream.http.HostCapabilities;
import com.limelight.nvstream.http.PairingManager;
import com.limelight.nvstream.wol.WakeOnLanSender;
import com.limelight.nvstream.wol.WakeTargets;
import com.limelight.outside.GamesOutside;
import com.limelight.preferences.HostStreamProfile.Field;
import com.limelight.ui.HostFeatureGate;
import com.limelight.ui.NavigationDialogBuilder;
import com.limelight.utils.FrontendExportStore;
import com.limelight.utils.FrontendExporter;
import com.limelight.utils.FrontendSync;
import com.limelight.utils.HelpLauncher;
import com.limelight.utils.HostDetailsDialog;
import com.limelight.utils.PyroWavePaceStore;
import com.limelight.utils.ServerHelper;
import com.limelight.utils.UiHelper;

import java.util.List;

/**
 * Summary formatting, capability gating, and PC action-row rendering for {@link HostStreamSettings}.
 */
final class HostStreamProfileSummary {
    private HostStreamProfileSummary() {}

    static void showActions(HostStreamSettings.SettingsFragment fragment, HostStreamSettings screen,
                            PreferenceCategory connection, PreferenceCategory host) {
        if (connection == null) return;
        ComputerDetails pc = screen.computer;
        boolean online = screen.isOnline();
        boolean unpaired = pc.pairState == PairingManager.PairState.NOT_PAIRED;
        String needsOnline = screen.getString(R.string.pc_settings_needs_online);

        connection.removeAll();
        Preference test = actionRow(screen, connection, "connection_test", R.string.connection_test_title, screen::startConnectionTest);
        test.setSummary(screen.getString(pc.caps.mayHave(HostCapabilities.Feature.PYROWAVE_BANDWIDTH_PROBE) ?
                R.string.pc_settings_test_speed : R.string.pc_settings_test_delay) + (online ? "" : "\n" + needsOnline));
        test.setEnabled(online);
        PyroWavePaceStore.Calibration pace = PyroWavePaceStore.get(screen, pc.uuid);
        if (pc.supportsPyroWavePaceCalibration() || pace != null) {
            Preference calibrate = actionRow(screen, connection, "pace_calibration", R.string.pace_calibration_title,
                    screen::startPaceCalibration);
            calibrate.setSummary((pace != null ? screen.getString(R.string.pace_calibration_saved, pace.paceMbps) :
                    screen.getString(R.string.pace_calibration_summary)) + (online ? "" : "\n" + needsOnline));
            calibrate.setEnabled(online);
        }
        actionRow(screen, connection, "remote_setup", R.string.remote_setup_title, () -> fragment.startActivity(
                new Intent(screen, RemoteSetupActivity.class).putExtra(RemoteSetupActivity.EXTRA_PC_UUID, screen.hostUuid)))
                .setSummary(R.string.pc_settings_remote_summary);
        boolean paired = pc.pairState == PairingManager.PairState.PAIRED || pc.serverCert != null;
        int wakeSummary = !WakeOnLanSender.isEnabled(screen) ? R.string.wol_disabled :
                WakeTargets.hasMac(screen, pc) ? R.string.pc_settings_wake_ready :
                paired ? R.string.pc_settings_wake_needs_mac : R.string.pc_settings_wake_unknown;
        actionRow(screen, connection, "wake", R.string.pc_settings_wake, screen::showWakeHelp).setSummary(wakeSummary);
        List<String> wakeMacs = new WakeTargets(screen).manual(pc.uuid);
        actionRow(screen, connection, "wake_macs", R.string.pc_settings_wake_macs, fragment::showWakeMacs).setSummary(wakeMacs.isEmpty() ?
                screen.getString(R.string.pc_settings_wake_macs_none) : android.text.TextUtils.join(", ", wakeMacs));

        host.removeAll();
        HostFeatureGate webUi = gate(screen, HostCapabilities.Feature.WEB_UI);
        if (webUi.isVisible()) {
            Preference web = actionRow(screen, host, "web_ui", R.string.host_administration_menu, screen::showHostAdministration);
            String url = ServerHelper.getHostSettingsUrl(pc);
            web.setSummary(url != null ? url : needsOnline);
            web.setEnabled(url != null);
            web.setSummary(gatedNote(screen, web, HostCapabilities.Feature.WEB_UI, web.getSummary()));
        }
        actionRow(screen, host, "details", R.string.pcview_menu_details, () -> HostDetailsDialog.show(screen, screen.computer))
                .setSummary(R.string.pc_settings_details_summary);
        screen.showsSetOnPc = hasSetOnPc(screen, pc);
        if (!unpaired) {
            if (screen.showsSetOnPc) {
                actionRow(screen, host, "set_on_pc", R.string.hub_sync_sheet_title, () -> com.limelight.ui.HubProfileSheet.show(screen, pc))
                        .setSummary(R.string.hub_sync_sheet_summary);
            }
            if (GamesOutside.canPublishShortcuts(pc)) {
                actionRow(screen, host, "frontend_export", R.string.frontend_export_menu, screen::startFrontendExport)
                        .setSummary(HostFrontendExporter.exportSummary(screen, pc));
                host.addPreference(onlyFavouritesRow(screen, pc));
            }
            if (screen.canPinShortcuts()) {
                actionRow(screen, host, "shortcut", R.string.pc_settings_shortcut, screen::pinShortcut)
                        .setSummary(R.string.pc_settings_shortcut_summary);
            }
        }
        if (pc.caps.family() == HostCapabilities.Family.GAMESTREAM) {
            actionRow(screen, host, "gamestream_eol", R.string.pcview_menu_eol, () -> HelpLauncher.launchGameStreamEolFaq(screen));
        }
        actionRow(screen, host, "rename", R.string.host_menu_rename, () -> screen.hostActions.rename(screen.computer));
        if (online && pc.pairState == PairingManager.PairState.PAIRED) {
            actionRow(screen, host, "unpair", R.string.pcview_menu_unpair_pc, () -> screen.hostActions.confirmUnpair(screen.computer));
        }
        actionRow(screen, host, "remove", R.string.pcview_menu_delete_pc, () -> screen.hostActions.confirmRemove(screen.computer));
    }

    private static Preference onlyFavouritesRow(HostStreamSettings screen, ComputerDetails pc) {
        MaterialSwitchPreference row = new MaterialSwitchPreference(screen, null);
        row.setKey("frontend_favourites");
        row.setLayoutResource(R.layout.settings_preference);
        row.setPersistent(false);
        row.setTitle(R.string.frontend_only_favourites);
        row.setSummaryOn(R.string.frontend_only_favourites_on);
        row.setSummaryOff(R.string.frontend_only_favourites_off);
        row.setChecked(FrontendExportStore.onlyFavourites(screen, pc.uuid));
        row.setOnPreferenceChangeListener((preference, on) -> {
            if (Boolean.TRUE.equals(on)) {
                Boolean ready = ConsoleRepository.prepareFavouritesExport(screen, false);
                if (ready == null) {
                    Toast.makeText(screen, R.string.frontend_favourites_unreadable, Toast.LENGTH_LONG).show();
                    return false;
                }
                boolean confirm = !ready;
                if (ready && HostFrontendExporter.hasExport(screen, pc.uuid)) {
                    FrontendExporter.Selection proposed = new FrontendExporter(screen, pc).selection(true);
                    if (proposed.error != 0) {
                        Toast.makeText(screen, proposed.error, Toast.LENGTH_LONG).show();
                        return false;
                    }
                    confirm = proposed.apps.isEmpty();
                }
                if (confirm) {
                    UiHelper.showDialog(screen, new NavigationDialogBuilder(screen)
                            .setTitle(R.string.frontend_only_favourites)
                            .setMessage(R.string.frontend_favourites_first)
                            .setNegativeButton(android.R.string.cancel, null)
                            .setPositiveButton(android.R.string.ok, (dialog, which) -> {
                                // Only a missing list at first use may be initialized by this prompt.
                                if (Boolean.TRUE.equals(ConsoleRepository.prepareFavouritesExport(screen, !ready))) {
                                    FrontendExportStore.setOnlyFavourites(screen, pc.uuid, true);
                                    row.setChecked(true);
                                    FrontendSync.appListChanged(screen, pc);
                                } else {
                                    Toast.makeText(screen, R.string.frontend_favourites_unreadable, Toast.LENGTH_LONG).show();
                                }
                            }).create());
                    return false;
                }
            }
            FrontendExportStore.setOnlyFavourites(screen, pc.uuid, (Boolean) on);
            FrontendSync.appListChanged(screen, pc);
            return true;
        });
        return row;
    }

    /** Whether {@code pc} has set something for this device or a game: it may do so, or take it back, with each sync. */
    static boolean hasSetOnPc(HostStreamSettings screen, ComputerDetails pc) {
        return com.limelight.ui.HubProfileSheet.hasContent(screen, pc.uuid) && com.limelight.nativeapi.HubSyncController.hasHubSync(pc);
    }

    /**
     * An action row under Connection or PC: uses {@code settings_preference}'s enabled/disabled color state lists so
     * unavailable actions (such as Connection test while offline) dim visibly while keeping full accessibility text.
     */
    private static Preference actionRow(HostStreamSettings screen, PreferenceCategory category,
                                        String key, int title, Runnable onClick) {
        CharSequence section = category.getTitle();
        Preference preference = new Preference(screen) {
            @Override
            protected void onBindView(View view) {
                super.onBindView(view);
                CharSequence summary = getSummary();
                view.setContentDescription(section + ", " + getTitle() + (summary == null ? "" : ", " + summary));
            }
        };
        preference.setLayoutResource(R.layout.settings_preference);
        preference.setPersistent(false);
        preference.setKey(key);
        preference.setTitle(title);
        preference.setOnPreferenceClickListener(pref -> {
            onClick.run();
            return true;
        });
        category.addPreference(preference);
        return preference;
    }

    static void updateSummaries(HostStreamSettings.SettingsFragment fragment, HostStreamSettings activity) {
        PreferenceConfiguration config = activity.effective();
        HostStreamProfile own = activity.overrides;
        fragment.setting("resolution").setValue(Field.RESOLUTION, resolutionText(activity, config), null);
        fragment.setting("refresh").setValue(Field.REFRESH, refreshText(activity, config), null);
        fragment.setting("bitrate").setValue(Field.BITRATE, HostStreamProfile.formatBitrateMbps(config.bitrate) + " Mbps",
                PreferenceConfiguration.pyroWaveBelowMinimumWarning(activity, config));
        String[] codecs = activity.getResources().getStringArray(R.array.host_profile_codecs);
        String warning = null;
        if (config.videoFormat == PreferenceConfiguration.FormatOption.FORCE_PYROWAVE &&
                !activity.caps.mayHave(HostCapabilities.Feature.PYROWAVE)) {
            warning = activity.getString(R.string.host_pyrowave_unavailable,
                    codecs[PreferenceConfiguration.codecWithoutPyroWave(activity.global.videoFormat).ordinal()]);
        }
        fragment.setting("codec").setValue(Field.CODEC, codecs[config.videoFormat.ordinal()], warning);
        fragment.setting("upscaling").setValue(Field.UPSCALING,
                activity.getResources().getStringArray(R.array.upscaling_names)[config.upscalingMode.ordinal()],
                upscalingNote(activity, config));
        HostStreamRow sharpness = fragment.setting("sharpness");
        sharpness.setEnabled(applies(activity, config, "sharpness"));
        sharpness.setValue(Field.SHARPNESS,
                activity.getString(R.string.upscaling_sharpness_value, config.upscalingSharpness),
                sharpness.isEnabled() ? null : activity.getString(R.string.summary_upscaling_sharpness));
        for (String key : new String[] {"hdr", "yuv444", "full_range"}) {
            fragment.setting(key).setValue(switchField(key), switchText(activity, key, switchValue(config, key)), null);
        }
        fragment.setting("frame_generation").setValue(Field.FRAME_GENERATION,
                activity.getResources().getStringArray(R.array.frame_generation_choice_names)[config.frameGeneration.ordinal()],
                activity.getString(R.string.summary_frame_generation));
        fragment.setting("vulkan_render").setValue(Field.VULKAN_RENDER, onOff(activity, config.vulkanRender),
                activity.getString(R.string.summary_vulkan_render));
        HostStreamRow hdrFormat = fragment.setting("hdr_format");
        if (hdrFormat != null) {
            String[] formats = activity.getResources().getStringArray(R.array.hdr_format_names);
            hdrFormat.setValue(Field.HDR_FORMAT, formats[config.hdrFormat.ordinal()], activity.getString(R.string.summary_hdr_format));
        }
        HostStreamRow vrr = fragment.setting("vrr");
        if (vrr != null) {
            vrr.setValue(Field.VRR, vrrText(activity, config), activity.getString(R.string.summary_vrr));
        }
        fragment.setting("pacing").setValue(Field.PACING, pacingText(activity, config),
                config.vrr ? activity.getString(R.string.layers_pacing_vrr) : null);

        updateDisplayAndExtraSummaries(fragment, activity, config, own);
        activity.updateSaveState();
    }

    private static void updateDisplayAndExtraSummaries(HostStreamSettings.SettingsFragment fragment,
                                                       HostStreamSettings activity,
                                                       PreferenceConfiguration config,
                                                       HostStreamProfile own) {
        HostStreamRow rtxHdr = fragment.setting("rtx_hdr");
        if (rtxHdr != null) {
            rtxHdr.setValue(Field.RTX_HDR, enhancementText(activity, config.rtxHdr), activity.getString(R.string.summary_rtx_hdr));
        }
        HostStreamRow rtxVideo = fragment.setting("rtx_video");
        if (rtxVideo != null) {
            rtxVideo.setValue(Field.RTX_VIDEO, enhancementText(activity, config.rtxVideo), activity.getString(R.string.summary_rtx_video));
        }
        HostStreamRow preset = fragment.setting("preset");
        if (preset != null) {
            GameProfilePreset current = GameProfilePreset.of(own, activity.qualityBitrate());
            if (own.isEmpty()) preset.setChoice(activity.getString(R.string.game_settings_note_none), null);
            else preset.setChoice(activity.getString(current.title), activity.getString(current.summary));
        }
        boolean remaps = activity.mapScope() != null && activity.remaps();
        boolean nothing = own.isEmpty() && !remaps;
        fragment.findPreference("reset").setEnabled(!nothing);
        boolean pc = activity.mode == HostStreamSettings.Mode.PC;
        fragment.findPreference("reset").setSummary(nothing ?
                activity.getString(pc ? R.string.host_profile_status_global : R.string.layers_status_empty) :
                activity.getString(pc ? R.string.host_profile_status_custom : R.string.layers_status_custom));
        int destination = SwitchPairChoice.soundDestination(config.playHostAudio, config.muteAudio);
        Field audioField = soundDestinationField(activity);
        fragment.setting("sound_destination").setValue(audioField,
                SwitchPairChoice.soundDestinationLabel(activity, destination),
                activity.getString(R.string.summary_sound_destination));
        fragment.setting("emulated_controller").setValue(Field.EMULATED_CONTROLLER,
                emulatedControllerText(activity, config.emulatedController), activity.getString(R.string.summary_list_emulated_controller));
        HostStreamRow automaticUsb = fragment.setting("usb_auto_forwarding");
        if (automaticUsb != null) {
            automaticUsb.setValue(Field.USB_AUTO_FORWARDING, onOff(activity, config.usbAutoForwarding),
                    activity.getString(R.string.summary_usb_auto_forwarding));
        }
        HostStreamRow buttons = fragment.setting("controller_buttons");
        if (buttons != null) {
            boolean fromPc = !pc && ControllerMapLayers.remaps(activity, ControllerMapLayers.Scope.pc(activity.hostUuid));
            buttons.setChoice(activity.getString(remaps ? R.string.settings_custom : fromPc ? R.string.controller_remaps_from_pc :
                    R.string.settings_from_main), activity.getString(R.string.controller_remaps_summary));
        }

        HostDisplayChoice displayChoice = pc && activity.caps.mayHave(HostCapabilities.Feature.HOST_DISPLAY_MODES) ?
                HostDisplayChoice.load(activity, activity.hostUuid) : HostDisplayChoice.HOST_DEFAULT;
        HostStreamRow virtual = fragment.setting("virtual");
        if (virtual != null) {
            boolean controlled = displayChoice != HostDisplayChoice.HOST_DEFAULT;
            virtual.setEnabled(!controlled);
            String note = controlled ? activity.getString(R.string.host_display_controls_virtual, activity.getString(displayChoice.label)) : null;
            virtual.setValue(Field.VIRTUAL_DISPLAY, onOff(activity, switchValue(config, "virtual")),
                    gatedNote(activity, virtual, HostCapabilities.Feature.VIRTUAL_DISPLAY, note));
        }
        HostStreamRow scale = fragment.setting("scale");
        if (scale != null) {
            scale.setValue(Field.RENDER_SCALE, config.virtualDisplayScale + "%",
                    gatedNote(activity, scale, HostCapabilities.Feature.VIRTUAL_DISPLAY, activity.getString(R.string.summary_virtual_display_scale)));
        }
        HostStreamRow dpi = fragment.setting("dpi");
        if (dpi != null) {
            dpi.setValue(Field.DISPLAY_SCALE, displayScaleText(activity, config.virtualDisplayDpi),
                    gatedNote(activity, dpi, HostCapabilities.Feature.DISPLAY_SCALE, activity.getString(R.string.summary_virtual_display_dpi)));
        }
        HostStreamRow display = fragment.setting("host_display");
        if (display != null) {
            String name = DisplayArrangementChoice.names(activity, true)[
                    DisplayArrangementChoice.choice(displayChoice, switchValue(config, "virtual"), true)].toString();
            display.setValue(ownDisplay(activity), StreamLayers.Source.MAIN, name,
                    gatedNote(activity, display, HostCapabilities.Feature.HOST_DISPLAY_MODES,
                            activity.getString(R.string.settings_profile_display_immediate)));
        }
    }

    static HostFeatureGate gate(HostStreamSettings activity, HostCapabilities.Feature feature) {
        return HostFeatureGate.of(activity.caps, feature);
    }

    private static CharSequence gatedNote(HostStreamSettings activity, Preference row,
                                          HostCapabilities.Feature feature, CharSequence note) {
        HostFeatureGate gate = gate(activity, feature);
        if (!gate.isEnabled()) {
            row.setEnabled(false);
        }
        return gate.withNote(activity, note);
    }

    static String onOff(HostStreamSettings activity, boolean value) {
        return activity.getString(value ? R.string.host_profile_on : R.string.host_profile_off);
    }

    static String switchText(HostStreamSettings activity, String key, boolean value) {
        if ("yuv444".equals(key)) {
            return activity.getResources().getStringArray(R.array.sharp_color_names)[value ? 1 : 0];
        }
        return onOff(activity, value);
    }

    /** The inherit choice in a picker: "Using main settings · value" when main settings supply the value. */
    static String inheritOption(HostStreamSettings activity, HostStreamProfile.Field field, String value) {
        StreamLayers.Source source = activity.below.source(field);
        if (source == StreamLayers.Source.MAIN) {
            return activity.getString(R.string.settings_joined,
                    activity.getString(R.string.settings_using_main), value);
        }
        return activity.getString(R.string.layers_value_from, value,
                StreamLayersText.source(activity, activity.below, source));
    }

    /** The inherit choice for rows outside the per-stream field layers (the PC display arrangement). */
    static String inheritMain(HostStreamSettings activity, String value) {
        return activity.getString(R.string.settings_joined,
                activity.getString(R.string.settings_using_main), value);
    }

    static Field soundDestinationField(HostStreamSettings activity) {
        HostStreamProfile own = activity.overrides;
        if (own.playHostAudio != null) return Field.PLAY_HOST_AUDIO;
        if (own.muteAudio != null) return Field.MUTE_AUDIO;
        return activity.below.source(Field.MUTE_AUDIO).ordinal()
                > activity.below.source(Field.PLAY_HOST_AUDIO).ordinal()
                ? Field.MUTE_AUDIO : Field.PLAY_HOST_AUDIO;
    }

    static HostStreamProfile.Field switchField(String key) {
        switch (key) {
            case "hdr": return HostStreamProfile.Field.HDR;
            case "virtual": return HostStreamProfile.Field.VIRTUAL_DISPLAY;
            case "yuv444": return HostStreamProfile.Field.YUV444;
            case "host_audio": return HostStreamProfile.Field.PLAY_HOST_AUDIO;
            case "mute_audio": return HostStreamProfile.Field.MUTE_AUDIO;
            case "usb_auto_forwarding": return HostStreamProfile.Field.USB_AUTO_FORWARDING;
            case "vulkan_render": return HostStreamProfile.Field.VULKAN_RENDER;
            default: return HostStreamProfile.Field.FULL_RANGE;
        }
    }

    static String pacingText(HostStreamSettings activity, PreferenceConfiguration config) {
        String[] names = activity.getResources().getStringArray(R.array.frame_pacing_choice_names);
        return names[Math.max(0, FramePacingChoice.index(FramePacingChoice.of(config)))];
    }

    static String resolutionText(HostStreamSettings activity, PreferenceConfiguration config) {
        String dimensions = config.width + " × " + config.height;
        return config.resolutionFollowsScreen ? activity.getString(R.string.resolution_screen, dimensions) : dimensions;
    }

    static int refreshRate(PreferenceConfiguration config) {
        return config.launchRefreshRateX100 == 0 ? config.fps * 100 : config.launchRefreshRateX100;
    }

    static String refreshText(HostStreamSettings activity, PreferenceConfiguration config) {
        return refreshText(activity, refreshRate(config));
    }

    static String refreshText(HostStreamSettings activity, int rate) {
        return HostStreamProfile.formatRefreshRate(rate) + " " + activity.getString(R.string.fps_suffix_fps);
    }

    static String displayScaleText(HostStreamSettings activity, int percent) {
        return percent == 0 ? activity.getString(R.string.virtual_display_dpi_pc_own) : percent + "%";
    }

    /** Render through Vulkan needs Android 10; the main settings leave the row out before it too. */
    private static boolean vulkanOffered() {
        return android.os.Build.VERSION.SDK_INT >= com.limelight.binding.video.VideoRendererChoice.MIN_SDK;
    }

    /**
     * Whether the stream is drawn through Vulkan, which has no upscaler: by the choice in effect or for frame generation, not
     * before Android 10 (VideoRendererChoice), and never with PyroWave, which has its own renderer.
     */
    private static boolean rendersThroughVulkan(PreferenceConfiguration config) {
        return vulkanOffered() && (config.vulkanRender || config.generatesFrames(false))
                && config.videoFormat != PreferenceConfiguration.FormatOption.FORCE_PYROWAVE;
    }

    /** Whether a video row can do something with the values in effect here. */
    static boolean applies(HostStreamSettings activity, PreferenceConfiguration config, String key) {
        boolean vulkan = rendersThroughVulkan(config);
        switch (key) {
            case "upscaling":
                return !vulkan;
            case "sharpness":
                return !vulkan && (config.upscalingMode == UpscalingPolicy.Mode.FSR1
                        || config.upscalingMode == UpscalingPolicy.Mode.SGSR1);
            case "vulkan_render":
                return vulkanOffered();
            case "hdr_format":
                return config.enableHdr;
            case "pacing":
                return !(config.vrr && DisplayFrameRatePolicy.vrrOffered(activity));
            default:
                return true;
        }
    }

    private static String upscalingNote(HostStreamSettings activity, PreferenceConfiguration config) {
        if (config.upscalingMode != UpscalingPolicy.Mode.OFF) {
            if (rendersThroughVulkan(config)) {
                return config.vulkanRender ? activity.getString(R.string.vulkan_overrides_upscaling)
                        : SettingRules.unusedWith(activity, R.string.title_frame_generation);
            } else if (config.enableHdr) {
                return activity.getString(R.string.upscaling_hdr);
            } else if (config.videoFormat == PreferenceConfiguration.FormatOption.FORCE_PYROWAVE) {
                return activity.getString(R.string.upscaling_pyrowave);
            }
        }
        return null;
    }

    static boolean switchValue(PreferenceConfiguration config, String key) {
        switch (key) {
            case "hdr": return config.enableHdr;
            case "virtual": return config.virtualDisplay;
            case "yuv444": return config.enableYuv444;
            case "host_audio": return config.playHostAudio;
            case "mute_audio": return config.muteAudio;
            case "usb_auto_forwarding": return config.usbAutoForwarding;
            case "vulkan_render": return config.vulkanRender;
            default: return config.fullRange;
        }
    }

    static Boolean switchOverride(HostStreamSettings activity, String key) {
        HostStreamProfile own = activity.overrides;
        switch (key) {
            case "hdr": return own.hdr;
            case "virtual": return own.virtualDisplay;
            case "yuv444": return own.yuv444;
            case "host_audio": return own.playHostAudio;
            case "mute_audio": return own.muteAudio;
            case "usb_auto_forwarding": return own.usbAutoForwarding;
            case "vulkan_render": return own.vulkanRender;
            default: return own.fullRange;
        }
    }

    static void setSwitchOverride(HostStreamSettings activity, String key, Boolean value) {
        HostStreamProfile own = activity.overrides;
        switch (key) {
            case "hdr": own.hdr = value; break;
            case "virtual": own.virtualDisplay = value; break;
            case "yuv444": own.yuv444 = value; break;
            case "host_audio": own.playHostAudio = value; break;
            case "mute_audio": own.muteAudio = value; break;
            case "usb_auto_forwarding": own.usbAutoForwarding = value; break;
            case "vulkan_render": own.vulkanRender = value; break;
            default: own.fullRange = value; break;
        }
    }

    static String vrrText(HostStreamSettings activity, PreferenceConfiguration config) {
        return onOff(activity, config.vrr && DisplayFrameRatePolicy.vrrOffered(activity));
    }

    static int savedPcEnhancements(Context context) {
        int offered = 0;
        ComputerDatabaseManager db = new ComputerDatabaseManager(context);
        try {
            for (ComputerDetails pc : db.getAllComputers()) {
                if (pc != null && pc.uuid != null) {
                    offered |= HostCapabilityCache.load(context, pc.uuid).nvidiaEnhancements();
                }
            }
        } catch (RuntimeException e) {
            LimeLog.warning("PC settings could not read saved PCs: " + e);
        } finally {
            db.close();
        }
        return offered;
    }

    static String enhancementText(HostStreamSettings activity, Boolean choice) {
        return choice == null ? activity.getString(R.string.fec_choice_host) : onOff(activity, choice);
    }

    static String emulatedControllerText(HostStreamSettings activity, String value) {
        return activity.getString(EmulatedControllerPolicy.labelRes(value));
    }

    static boolean anySavedPcSupportsGamepadOverride(Context context) {
        ComputerDatabaseManager db = new ComputerDatabaseManager(context);
        try {
            for (ComputerDetails pc : db.getAllComputers()) {
                if (pc != null && pc.uuid != null
                        && HostCapabilityCache.load(context, pc.uuid).has(HostCapabilities.Feature.GAMEPAD_OVERRIDE)) {
                    return true;
                }
            }
        } catch (RuntimeException e) {
            LimeLog.warning("PC settings could not read saved PCs: " + e);
        } finally {
            db.close();
        }
        return false;
    }

    static boolean ownDisplay(HostStreamSettings activity) {
        return HostDisplayChoice.hasOwn(activity, activity.hostUuid) || switchOverride(activity, "virtual") != null;
    }
}

package com.limelight;

import android.graphics.Bitmap;
import android.graphics.drawable.BitmapDrawable;
import android.view.View;
import android.widget.ImageView;
import android.widget.Toast;

import com.google.android.material.snackbar.Snackbar;
import com.limelight.computers.GameAction;
import com.limelight.console.StreamProfileSummary;
import com.limelight.grid.assets.CachedAppAssetLoader;
import com.limelight.nvstream.http.ComputerDetails;
import com.limelight.nvstream.http.HostCapabilities;
import com.limelight.nvstream.http.NvApp;
import com.limelight.nvstream.http.PairingManager;
import com.limelight.nvstream.jni.NightjarPolicyJni;
import com.limelight.preferences.AppQuitOnLeave;
import com.limelight.preferences.AppStreamSettings;
import com.limelight.preferences.ControllerMapLayers;
import com.limelight.preferences.HostStreamSettings;
import com.limelight.preferences.PreferenceConfiguration;
import com.limelight.ui.ActionSheet;
import com.limelight.utils.Dialog;
import com.limelight.utils.LaunchSource;
import com.limelight.utils.ServerHelper;
import com.limelight.utils.UiHelper;

import java.util.List;

/**
 * Per-game action sheet construction and menu action handling extracted from {@link AppView}:
 * launch/resume/quit, small-stream input-only, profile picker, quit-on-leave, per-game stream
 * settings, frame generation, controls import trigger, hide/unhide, shortcuts, and app details.
 */
final class AppViewMenu {
    private static final int START_OR_RESUME_ID = 1;
    private static final int QUIT_ID = 2;
    private static final int START_INSTEAD_ID = 4;
    private static final int VIEW_DETAILS_ID = 5;
    private static final int CREATE_SHORTCUT_ID = 6;
    private static final int HIDE_APP_ID = 7;
    private static final int OPEN_ON_START_ID = 8;
    private static final int COPY_LINK_ID = 9;
    private static final int CHOOSE_PICTURE_ID = 10;
    private static final int START_BIG_SCREEN_ID = 11;

    private final AppView view;
    private ActionSheet activeSheet;
    private AppView.GameSelection selection;

    AppViewMenu(AppView view) {
        this.view = view;
    }

    void dismiss() {
        ActionSheet sheet = activeSheet;
        activeSheet = null;
        selection = null;
        view.suspendGridUpdates = false;
        if (sheet != null && sheet.isShowing()) sheet.dismiss();
    }

    boolean invalidateIfChanged(ComputerDetails pc, List<NvApp> apps) {
        if (selection == null) return false;
        int issue = selection.problem(pc, apps, false);
        if (issue == 0 && view.computer.hasPermission(ComputerDetails.PERMISSION_LAUNCH)
                && !pc.hasPermission(ComputerDetails.PERMISSION_LAUNCH)) issue = R.string.host_launch_permission_denied;
        if (issue == 0 && pc.hasRunningGame() && view.hostConfirmsReplacement()
                && !pc.caps.has(HostCapabilities.Feature.HOST_CONFIRMS_REPLACEMENT)) issue = R.string.library_replace_changed;
        if (issue == selection.problem(view.computer, null, false)) {
            // The PC can move to another address during the sheet. Use it without changing the selection.
            return view.computer.permission != pc.permission
                    || com.limelight.nativeapi.HostEndpoint.endpointChanged(view.computer, pc);
        }
        dismiss();
        if (issue != 0) GameAction.allowed(view, issue);
        return true;
    }

    void showAppMenu(AppView.AppObject selectedApp, View selectedView) {
        if (activeSheet != null) return;
        ActionSheet sheet = new ActionSheet(view, selectedApp.app.getAppName());
        activeSheet = sheet;
        selection = view.new GameSelection(selectedApp);
        view.suspendGridUpdates = true;
        boolean canLaunch = view.computer.hasPermission(ComputerDetails.PERMISSION_LAUNCH);
        if (selectedApp.app.getControl() != NvApp.Control.NONE) {
            addAppAction(sheet, selectedApp, selectedView, START_OR_RESUME_ID,
                    R.drawable.ic_play, selectedApp.app.getAppName().trim());
        } else if (selectedApp.isRunning) {
            addAppAction(sheet, selectedApp, selectedView, START_OR_RESUME_ID,
                    R.drawable.ic_play, view.getString(R.string.applist_menu_resume));
            if (view.computer.canQuitGame()) {
                addAppAction(sheet, selectedApp, selectedView, QUIT_ID,
                        R.drawable.ic_stop, view.getString(GameAction.quitLabel(view.computer)));
            }
        } else if (view.hostRunningGame && canLaunch) {
            AppView.AppObject running = view.runningApp();
            if (view.hostConfirmsReplacement()) {
                // The host asks before it closes the running game; nothing is quit from here.
                CharSequence note = running != null ? view.getString(R.string.library_host_asks_named, running.app.getAppName()) :
                        view.getString(R.string.library_host_asks);
                sheet.addAction(R.drawable.ic_play, view.getString(R.string.library_play), note)
                        .setOnClickListener(v -> onAppAction(sheet, selectedApp, selectedView, START_OR_RESUME_ID));
            } else {
                addAppAction(sheet, selectedApp, selectedView, START_INSTEAD_ID, R.drawable.ic_play, running != null ?
                        view.getString(R.string.library_quit_named_and_play, running.app.getAppName()) :
                        view.getString(R.string.library_quit_and_play));
            }
        } else if (canLaunch) {
            addAppAction(sheet, selectedApp, selectedView, START_OR_RESUME_ID,
                    R.drawable.ic_play, view.getString(R.string.library_play));
        }
        CharSequence bigScreenLabel = ServerHelper.headsetBigScreenLabel(view);
        if (bigScreenLabel != null && selectedApp.app.getControl() == NvApp.Control.NONE
                && (selectedApp.isRunning || canLaunch)) {
            addAppAction(sheet, selectedApp, selectedView, START_BIG_SCREEN_ID,
                    R.drawable.ic_play, bigScreenLabel.toString());
        }
        addSmallStreamInputOnlyAction(sheet, selectedApp);
        addProfileAction(sheet);
        if (LaunchPolicy.offersQuitOnLeave(canLaunch, selectedApp.app.getControl(), selectedApp.app.getRole(),
                selectedApp.app.isDesktop(), AppQuitOnLeave.isEnabled(view, view.uuidString,
                        selectedApp.app.getAppUuid(), selectedApp.app.getAppId()))) {
            addQuitOnLeaveAction(sheet, selectedApp);
        }
        if (selectedApp.app.getControl() == NvApp.Control.NONE || selectedApp.app.getControl() == NvApp.Control.MONITOR ||
                (selectedApp.app.getControl() == NvApp.Control.RESUME && selectedApp.app.getRole() == NvApp.Role.REMOTE_MONITOR)) {
            addGameSettingsAction(sheet, selectedApp);
            addControllerAction(sheet, selectedApp);
        }
        if (selectedApp.app.getRole() != NvApp.Role.REMOTE_MONITOR) {
            sheet.addAction(R.drawable.ic_touch_controls, view.getString(R.string.library_import_controls),
                    view.getString(R.string.library_import_controls_note)).setOnClickListener(v -> {
                sheet.dismiss();
                view.launchControlsPicker(
                        com.limelight.binding.input.TouchLayout.savedKey(view, view.uuidString,
                                selectedApp.app.getAppUuid(), null, selectedApp.app.getAppId()),
                        selectedApp.app.getAppName());
            });
        }
        if (selectedApp.app.getControl() == NvApp.Control.NONE) {
            addAppAction(sheet, selectedApp, selectedView, CHOOSE_PICTURE_ID, R.drawable.ic_picture, view.getString(R.string.picture_choose));
        }
        if (!selectedApp.isRunning || selectedApp.isHidden) {
            addAppAction(sheet, selectedApp, selectedView, HIDE_APP_ID,
                    selectedApp.isHidden ? R.drawable.ic_visibility : R.drawable.ic_visibility_off,
                    view.getString(selectedApp.isHidden ? R.string.applist_menu_show_app : R.string.applist_menu_hide_app));
        }
        if (view.shortcutHelper != null && view.shortcutHelper.canPinGame(view.computer)) {
            addAppAction(sheet, selectedApp, selectedView, CREATE_SHORTCUT_ID,
                    R.drawable.ic_add, view.getString(R.string.applist_menu_scut));
        }
        if (selectedApp.app.getControl() == NvApp.Control.NONE
                && com.limelight.utils.PlayLinks.offered(view, view.computer)) {
            addAppAction(sheet, selectedApp, selectedView, COPY_LINK_ID, R.drawable.ic_link,
                    view.getString(R.string.play_link_copy));
        }
        addAppAction(sheet, selectedApp, selectedView, OPEN_ON_START_ID, R.drawable.ic_play,
                com.limelight.console.OpenPlay.menuLabel(view, view.computer.uuid, selectedApp.app.getAppId(),
                        selectedApp.app.getAppUuid()));
        addAppAction(sheet, selectedApp, selectedView, VIEW_DETAILS_ID,
                R.drawable.ic_info, view.getString(R.string.applist_menu_details));
        sheet.setOnDismissListener(dialog -> {
            if (activeSheet == sheet) {
                activeSheet = null;
                selection = null;
                view.suspendGridUpdates = false;
                if (view.inForeground) view.pollLibraryNow();
            }
        });
        sheet.show();
    }

    /**
     * Input-only on a PC whose host has no Input-only mode of its own, when the setting is on: a
     * small stream this device does not show. It joins the running game or starts one on an idle
     * PC, and never replaces a game that runs.
     */
    private void addSmallStreamInputOnlyAction(ActionSheet sheet, AppView.AppObject app) {
        if (app.app.getControl() != NvApp.Control.NONE || (view.hostRunningGame && !app.isRunning)) {
            return;
        }
        boolean hostListsInputOnly = false;
        for (AppView.AppObject listed : view.appGridAdapter.getAllApps()) {
            if (listed.app.getRole() == NvApp.Role.INPUT_ONLY) {
                hostListsInputOnly = true;
                break;
            }
        }
        if (NightjarPolicyJni.inputOnlyMode(PreferenceConfiguration.readPreferences(view).inputOnlyAnyHost,
                view.computer.caps.has(HostCapabilities.Feature.REMOTE_SESSION_TILES),
                hostListsInputOnly) != NightjarPolicyJni.INPUT_ONLY_MODE_SMALL_STREAM) {
            return;
        }
        int blocker = inputOnlyBlocker();
        com.google.android.material.button.MaterialButton action = sheet.addAction(R.drawable.ic_input_only,
                view.getString(R.string.input_only_start), blocker != 0 ? view.getString(blocker) :
                        view.getString(R.string.input_only_small_stream_note,
                                NightjarPolicyJni.INPUT_ONLY_ESTIMATED_KBPS / 1000f,
                                NightjarPolicyJni.INPUT_ONLY_ESTIMATED_MB_PER_HOUR));
        action.setEnabled(blocker == 0);
        action.setOnClickListener(v -> {
            if (sheet != activeSheet) return;
            AppView.GameSelection choice = selection;
            sheet.dismiss();
            if (choice == null || !choice.ready(false) || !GameAction.allowed(view, inputOnlyBlocker())) return;
            ServerHelper.doStart(view, choice.selected, view.computer, view.managerBinder, true, LaunchSource.LIBRARY_INPUT_ONLY);
        });
    }

    private int inputOnlyBlocker() {
        int code = NightjarPolicyJni.inputOnlySmallStreamBlocker(
                view.computer.pairState == PairingManager.PairState.PAIRED, view.computer.permission);
        return code == NightjarPolicyJni.INPUT_ONLY_BLOCKER_PAIR ? HostCapabilities.Reason.PAIR.text
                : code == NightjarPolicyJni.INPUT_ONLY_BLOCKER_VIEW_PERMISSION ? HostCapabilities.Reason.VIEW_PERMISSION.text
                : code == NightjarPolicyJni.INPUT_ONLY_BLOCKER_INPUT_PERMISSION ? R.string.input_only_reason_input_permission : 0;
    }

    /** Turns quit on leave on or off for this game in place; the sheet stays open and says what leaving now does. */
    private void addQuitOnLeaveAction(ActionSheet sheet, AppView.AppObject app) {
        String appUuid = app.app.getAppUuid();
        int appId = app.app.getAppId();
        com.google.android.material.button.MaterialButton action = sheet.addAction(R.drawable.ic_power,
                view.getString(R.string.library_quit_on_leave),
                quitOnLeaveNote(AppQuitOnLeave.isEnabled(view, view.uuidString, appUuid, appId)));
        action.setOnClickListener(v -> {
            boolean enabled = !AppQuitOnLeave.isEnabled(view, view.uuidString, appUuid, appId);
            AppQuitOnLeave.setEnabled(view, view.uuidString, appUuid, appId, enabled);
            sheet.setActionText(action, view.getString(R.string.library_quit_on_leave), quitOnLeaveNote(enabled));
            action.announceForAccessibility(quitOnLeaveNote(enabled));
        });
    }

    /** Opens this game's own stream values; the note says whether it has any. */
    private void addGameSettingsAction(ActionSheet sheet, AppView.AppObject app) {
        boolean monitor = app.app.getRole() == NvApp.Role.REMOTE_MONITOR;
        String appUuid = AppStreamSettings.profileUuid(app.app);
        int appId = AppStreamSettings.profileId(app.app);
        int own = AppStreamSettings.load(view, view.uuidString, appUuid, appId).count()
                + (ControllerMapLayers.remaps(view, ControllerMapLayers.Scope.of(view.uuidString, app.app)) ? 1 : 0);
        sheet.addAction(R.drawable.ic_tune, view.getString(monitor ? R.string.console_detail_profile : R.string.game_settings_action), own == 0 ?
                view.getString(R.string.game_settings_note_none) :
                view.getResources().getQuantityString(R.plurals.game_settings_note_own, own, own)).setOnClickListener(v -> {
            sheet.dismiss();
            showGameSettings(app, null);
        });
    }

    /** This game's own values at their Controller rows; the note says whose controller settings it plays with. */
    private void addControllerAction(ActionSheet sheet, AppView.AppObject app) {
        String whose = StreamProfileSummary.of(view, view.computer, AppStreamSettings.profileUuid(app.app),
                AppStreamSettings.profileStableId(app.app), AppStreamSettings.profileId(app.app), app.app.getAppName()).controller;
        sheet.addAction(R.drawable.ic_gamepad, view.getString(R.string.settings_section_controller), whose).setOnClickListener(v -> {
            sheet.dismiss();
            showGameSettings(app, HostStreamSettings.CONTROLLER_ROW);
        });
    }

    private void showGameSettings(AppView.AppObject app, String focusKey) {
        String host = view.getIntent().getStringExtra(AppView.NAME_EXTRA);
        String uuid = AppStreamSettings.profileUuid(app.app);
        String stableId = AppStreamSettings.profileStableId(app.app);
        int id = AppStreamSettings.profileId(app.app);
        if (uuid.isEmpty() && !stableId.isEmpty()) {
            HostStreamSettings.showLibraryGame(view, view.uuidString, host, stableId, id, app.app.getAppName(), focusKey);
        } else {
            HostStreamSettings.showGame(view, view.uuidString, host, uuid, id,
                    app.app.getRole() == NvApp.Role.REMOTE_MONITOR ? view.getString(R.string.stream_monitor_title) : app.app.getAppName(), focusKey);
        }
    }

    /**
     * Switches the profile in use before a stream, as the Profiles page does. Not offered without profiles. When "Choose by
     * network" has a rule for this network the rule decides, so the entry shows what the next stream uses and opens the page.
     */
    private void addProfileAction(ActionSheet sheet) {
        String shown = com.limelight.preferences.StreamProfilePicker.inUse(view);
        if (shown == null) return;
        sheet.addAction(R.drawable.ic_folder, view.getString(R.string.profiles_subtitle), shown).setOnClickListener(v -> {
            sheet.dismiss();
            showProfilePicker();
        });
    }

    private void showProfilePicker() {
        ActionSheet picker = com.limelight.preferences.StreamProfilePicker.chooser(view, null);
        if (picker == null) return;
        activeSheet = picker;
        selection = null;
        view.suspendGridUpdates = true;
        picker.setOnDismissListener(dialog -> {
            if (activeSheet == picker) {
                activeSheet = null;
                view.suspendGridUpdates = false;
                if (view.inForeground) view.pollLibraryNow();
            }
        });
        picker.show();
    }

    private String quitOnLeaveNote(boolean enabled) {
        return view.getString(enabled ? R.string.library_quit_on_leave_on : R.string.library_quit_on_leave_off);
    }

    private void addAppAction(ActionSheet sheet, AppView.AppObject app, View itemView, int action, int icon, String label) {
        sheet.addAction(icon, label).setOnClickListener(v -> onAppAction(sheet, app, itemView, action));
    }

    private boolean onAppAction(ActionSheet sheet, AppView.AppObject app, View itemView, int action) {
        if (sheet != activeSheet) return false;
        AppView.GameSelection choice = selection;
        sheet.dismiss();
        if (action == START_OR_RESUME_ID || action == START_INSTEAD_ID || action == START_BIG_SCREEN_ID || action == QUIT_ID) {
            if (choice == null) return true;
            boolean launch = action == QUIT_ID || choice.selected.getControl() == NvApp.Control.TERMINATE
                    || choice.selected.getControl() == NvApp.Control.NONE && !choice.resume;
            if (!choice.ready(launch)) return true;
        }
        switch (action) {
            case START_INSTEAD_ID:
                view.startInsteadOfRunning(app);
                return true;

            case START_OR_RESUME_ID:
                // Resume is the same as start for us
                ServerHelper.doStart(view, choice.selected, view.computer, view.managerBinder, LaunchSource.LIBRARY_MENU);
                return true;

            case START_BIG_SCREEN_ID:
                ServerHelper.doStartBigScreen(view, choice.selected, view.computer, view.managerBinder, LaunchSource.LIBRARY_MENU);
                return true;

            case QUIT_ID:
                // Display a confirmation dialog first
                UiHelper.displayQuitConfirmationDialog(view, GameAction.quitQuestion(view.computer),
                        GameAction.quitLabel(view.computer), () -> {
                    if (!choice.ready(true)) return;
                    if (!choice.shown.sameQuit(view.computer, choice.selected)) {
                        GameAction.say(view, R.string.library_replace_changed);
                        return;
                    }
                    view.suspendGridUpdates = true;
                    ServerHelper.doQuit(view, view.computer, choice.selected, view.managerBinder, () -> {
                        // Trigger a poll immediately
                        view.suspendGridUpdates = false;
                        view.pollLibraryIfReady();
                    });
                }, null);
                return true;

            case VIEW_DETAILS_ID:
                Dialog.displayInformation(view, view.getString(R.string.title_details),
                        view.getString(R.string.app_details, app.app.getAppName(),
                                view.getString(app.app.isHdrSupported() ? R.string.yes : R.string.app_hdr_unknown),
                                app.app.getAppId()));
                return true;

            case HIDE_APP_ID:
                if (app.isHidden) {
                    // Transitioning hidden to shown
                    view.hiddenAppIds.remove(app.app.getAppId());
                } else {
                    // Transitioning shown to hidden
                    view.hiddenAppIds.add(app.app.getAppId());
                }
                boolean wasHidden = app.isHidden;
                view.updateHiddenApps(true);
                if (!wasHidden) {
                    Snackbar.make(view.findViewById(R.id.appFragmentContainer), R.string.library_hidden_notice, Snackbar.LENGTH_LONG)
                            .setAction(R.string.library_undo, v -> {
                                view.hiddenAppIds.remove(app.app.getAppId());
                                view.updateHiddenApps(true);
                            }).show();
                }
                return true;

            case CHOOSE_PICTURE_ID:
                view.pictures.open(new com.limelight.console.PictureChoice(view.computer.uuid, app.app));
                return true;

            case OPEN_ON_START_ID:
                com.limelight.console.OpenPlay.toggle(view, view.computer.uuid, view.computer.displayName(), app.app.getAppId(), app.app.getAppUuid(), app.app.getAppName());
                return true;

            case COPY_LINK_ID:
                com.limelight.utils.PlayLinks.copy(view, view.computer, app.app.getAppUuid() == null
                        || app.app.getAppUuid().isEmpty() ? Integer.toString(app.app.getAppId()) : app.app.getAppUuid(),
                        app.app.getAppName());
                return true;

            case CREATE_SHORTCUT_ID:
                // The game's artwork when it has some; the PC icon otherwise.
                ImageView appImageView = itemView == null ? null : itemView.findViewById(R.id.grid_image);
                Bitmap appBits = appImageView != null && CachedAppAssetLoader.hasArtwork(appImageView) ?
                        ((BitmapDrawable) appImageView.getDrawable()).getBitmap() : null;
                if (!view.shortcutHelper.createPinnedGameShortcut(view.computer, app.app, appBits)) {
                    Toast.makeText(view, view.getResources().getString(R.string.unable_to_pin_shortcut), Toast.LENGTH_LONG).show();
                }
                return true;

            default:
                return false;
        }
    }
}

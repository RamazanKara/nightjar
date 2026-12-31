package com.limelight.computers;

import android.app.Activity;
import android.content.pm.PackageManager;

import com.limelight.LimeLog;
import com.limelight.R;
import com.limelight.grid.PcGridAdapter;
import com.limelight.nativeapi.KnownCapabilities;
import com.limelight.nativeapi.KnownUpdates;
import com.limelight.nativeapi.NativeCapabilities;
import com.limelight.nativeapi.UsbHostState;
import com.limelight.nvstream.http.ComputerDetails;
import com.limelight.nvstream.http.HostCapabilities;
import com.limelight.nvstream.http.NvApp;
import com.limelight.nvstream.http.PairingManager.PairState;
import com.limelight.nvstream.wol.WakeOnLanSender;
import com.limelight.nvstream.wol.WakeTargets;
import com.limelight.ui.ActionSheet;
import com.limelight.ui.AppTheme;

import com.google.android.material.button.MaterialButton;

import org.json.JSONException;

import java.util.function.Consumer;
import java.util.function.IntConsumer;

/**
 * The PC options shared by Home and the PCs screen. Keep the current session, connection and settings
 * close at hand. A page change stays in the same sheet so it cannot resume polling or dispatch a command.
 * The owning screen still checks the chosen PC and handles confirmations.
 */
public final class HostMenu {
    /** How the Sleep, Restart PC or Shut down PC entry appears. */
    enum SleepEntry { HIDDEN, ENABLED, DISABLED }

    /** Material's opacity for disabled content, on a row that stays focusable. */
    static final float DISABLED_ALPHA = 0.38f;

    public static final int PAIR = 2;
    public static final int UNPAIR = 3;
    public static final int WAKE = 4;
    public static final int REMOVE = 5;
    public static final int RESUME = 6;
    public static final int QUIT = 7;
    public static final int LIBRARY = 8;
    public static final int PC_SETTINGS = 12;
    public static final int OTP_PAIR = 13;
    public static final int PAIRING_HELP = 14;
    public static final int RENAME = 15;
    public static final int SLEEP = 16;
    public static final int SHARED_FOLDERS = 17;
    public static final int FILES = 18;
    public static final int COOP = 19;
    public static final int CONNECTION_ADDRESS = 20;
    public static final int MIC_ONLY = 21;
    public static final int RESTART = 22;
    public static final int SHUT_DOWN = 23;
    public static final int UPDATE_HOST = 24;
    public static final int PAIR_ANOTHER = 25;
    public static final int WEB_UI = 26;
    public static final int HIBERNATE = 27;
    public static final int DVR_CLIPS = 28;
    public static final int SPEAKERS_ONLY = 29;
    public static final int STOP_SPEAKERS = 30;

    public static final int HIDE_DEVICE = 31;
    public static final int UNHIDE_DEVICE = 32;
    public static final int SET_UP_USB = 33;

    private final Activity activity;
    private final ActionSheet sheet;
    private final IntConsumer onAction;

    private HostMenu(Activity activity, ComputerDetails details, IntConsumer onAction) {
        this.activity = activity;
        this.sheet = new ActionSheet(activity, details.displayName());
        this.onAction = onAction;
    }

    /**
     * The sheet for {@code details}, not shown yet. {@code onAction} gets one of the ids above after the sheet
     * has closed. {@code runningGame} is the name of the game on the PC when the library knows it.
     */
    public static ActionSheet build(Activity activity, ComputerDetails details, PcGridAdapter.RowState state,
                                    String runningGame, IntConsumer onAction) {
        return build(activity, details, state, runningGame, onAction, null);
    }

    /** Home supplies its games filter once, alongside the primary actions. */
    public static ActionSheet build(Activity activity, ComputerDetails details, PcGridAdapter.RowState state,
                                    String runningGame, IntConsumer onAction, Consumer<ActionSheet> leading) {
        HostMenu menu = new HostMenu(activity, details, onAction);
        menu.populate(details, state, runningGame, leading);
        menu.sheet.sizeActionsForTelevision();
        return menu.sheet;
    }

    private void populate(ComputerDetails details, PcGridAdapter.RowState state, String runningGame,
                          Consumer<ActionSheet> leading) {
        HostCapabilities caps = known(details, state);
        boolean running = state == PcGridAdapter.RowState.RUNNING;
        boolean ready = running || state == PcGridAdapter.RowState.READY;
        boolean address = details.knownAddresses().size() > 1 || details.pinnedAddress != null;
        boolean webUi = offersWebUi(details, state);
        boolean update = updateOffer(details, caps) != null;
        UsbHostState usb = usbSetup(activity, details, state);

        if (running) {
            primary(RESUME, R.drawable.ic_play, runningGame != null
                    ? activity.getString(R.string.pc_menu_resume_game, runningGame)
                    : activity.getString(R.string.applist_menu_resume));
        }
        if (ready) {
            sheet.setSubtitle(activity.getString(R.string.pc_status_online));
            if (running) action(LIBRARY, R.drawable.ic_library, R.string.library_open);
            else primary(LIBRARY, R.drawable.ic_library, activity.getString(R.string.library_open));
        } else {
            connection(details, state);
            if (address) action(CONNECTION_ADDRESS, R.drawable.ic_network, R.string.host_menu_connection_address);
        }
        action(PC_SETTINGS, R.drawable.ic_settings, R.string.pc_menu_settings);
        if (leading != null) leading.accept(sheet);

        sheet.addDivider();
        if (caps.has(HostCapabilities.Feature.COOP)) {
            choose(sheet.addAction(R.drawable.ic_gamepad, activity.getString(R.string.host_menu_coop),
                    activity.getString(R.string.host_menu_coop_note)), COOP);
        }
        if (com.limelight.mic.MicOnlyService.playingSpeakers(details.uuid)) {
            action(STOP_SPEAKERS, R.drawable.ic_stop, R.string.speakers_only_stop);
        } else if (caps.has(HostCapabilities.Feature.SPEAKERS_ONLY)) {
            action(SPEAKERS_ONLY, R.drawable.ic_speaker, R.string.speakers_only_action);
        }
        if (caps.has(HostCapabilities.Feature.MIC_ONLY)) {
            action(MIC_ONLY, R.drawable.ic_mic, R.string.mic_only_action);
        }
        if (offersFiles(details, state) && hasSharedFolders(details, state)) {
            page(R.drawable.ic_files, R.string.files_menu, summary(R.string.files_transfers, R.string.folders_title), () -> {
                action(FILES, R.drawable.ic_files, R.string.files_transfers);
                action(SHARED_FOLDERS, R.drawable.ic_folder, R.string.folders_title);
            });
        }
        if (offersDvrClips(details, state)) {
            action(DVR_CLIPS, R.drawable.ic_video, R.string.dvr_clips_title);
        }
        SleepEntry pairing = pairAnotherEntry(caps);
        if (pairing == SleepEntry.ENABLED) {
            action(PAIR_ANOTHER, R.drawable.ic_add, R.string.host_menu_pair_another);
        } else if (pairing == SleepEntry.DISABLED) {
            locked(PAIR_ANOTHER, R.string.host_menu_pair_another, R.string.host_feature_reason_pairing_approve_permission);
        }
        int detail = webUi ? R.string.host_feature_web_ui
                : ready ? R.string.pcview_menu_unpair_pc : R.string.pcview_menu_delete_pc;
        page(R.drawable.ic_tune, R.string.host_menu_manage, summary(R.string.host_menu_rename, detail),
                () -> manage(details.uuid, ready, ready && address, webUi, update, usb));
        power(details, caps, webUi);
        if (running && details.canQuitGame()) {
            sheet.addDivider();
            choose(sheet.addDestructiveAction(R.drawable.ic_stop, runningGame != null && !details.runsDesktop()
                    ? activity.getString(R.string.pc_menu_quit_game, runningGame)
                    : activity.getString(GameAction.quitLabel(details))), QUIT);
        }
    }

    private void connection(ComputerDetails details, PcGridAdapter.RowState state) {
        if (state == PcGridAdapter.RowState.NOT_PAIRED) {
            sheet.setSubtitle(activity.getString(R.string.pc_status_not_paired));
            primary(PAIR, R.drawable.ic_lock, activity.getString(R.string.pcview_menu_pair_pc));
            if (details.caps.has(HostCapabilities.Feature.OTP_PAIRING)) {
                action(OTP_PAIR, R.drawable.ic_keyboard, R.string.pair_otp_title);
            }
        } else {
            sheet.setSubtitle(activity.getString(state == PcGridAdapter.RowState.WAKING ? R.string.pc_status_waking
                    : state == PcGridAdapter.RowState.OFFLINE ? Away.offlineText(details) : Away.checkingText(details)));
            boolean again = state == PcGridAdapter.RowState.OFFLINE && details.anotherCertificate;
            if (again) primary(PAIR, R.drawable.ic_lock, activity.getString(R.string.pair_again));
            if (WakeOnLanSender.isEnabled(activity)) {
                if (details.state != ComputerDetails.State.ONLINE && WakeTargets.hasMac(activity, details)) {
                    if (again) action(WAKE, R.drawable.ic_power, R.string.pcview_menu_send_wol);
                    else primary(WAKE, R.drawable.ic_power, activity.getString(R.string.pcview_menu_send_wol));
                } else if (state == PcGridAdapter.RowState.OFFLINE) {
                    boolean paired = details.pairState == PairState.PAIRED || details.serverCert != null;
                    sheet.addNote(sheet.addGroup(), activity.getString(
                            paired ? R.string.host_wake_needs_mac : R.string.host_wake_needs_pairing), false);
                }
            }
        }
        if (details.pairState != PairState.PAIRED) {
            action(PAIRING_HELP, R.drawable.ic_help, R.string.discovery_help);
        }
    }

    private void manage(String key, boolean ready, boolean address, boolean webUi, boolean update,
                        UsbHostState usb) {
        action(RENAME, R.drawable.ic_edit, R.string.host_menu_rename);
        if (activity instanceof com.limelight.PcView && key != null && !key.isEmpty()) {
            if (HiddenDevices.keys(activity).contains(key)) {
                action(UNHIDE_DEVICE, R.drawable.ic_visibility, R.string.unhide_device);
            } else {
                action(HIDE_DEVICE, R.drawable.ic_visibility_off, R.string.hide_device);
            }
        }
        if (address) action(CONNECTION_ADDRESS, R.drawable.ic_network, R.string.host_menu_connection_address);
        if (webUi) action(WEB_UI, R.drawable.ic_web, R.string.host_administration_menu);
        if (update) action(UPDATE_HOST, R.drawable.ic_download, R.string.host_menu_update);
        if (usb != null) {
            String label = activity.getString(R.string.usb_setup);
            choose(usb.waitsFor == 0 ? sheet.addAction(R.drawable.ic_usb, label)
                    : sheet.addAction(R.drawable.ic_usb, label, activity.getString(usb.waitsFor)), SET_UP_USB);
        }
        sheet.addDivider();
        if (ready) {
            choose(sheet.addDestructiveAction(R.drawable.ic_unpair, activity.getString(R.string.pcview_menu_unpair_pc)), UNPAIR);
        }
        choose(sheet.addDestructiveAction(R.drawable.ic_delete, activity.getString(R.string.pcview_menu_delete_pc)), REMOVE);
    }

    private void power(ComputerDetails details, HostCapabilities caps, boolean webUi) {
        SleepEntry sleep = sleepEntry(details);
        SleepEntry hibernate = pcPowerEntry(caps, HostCapabilities.Feature.PC_HIBERNATE);
        SleepEntry restart = pcPowerEntry(caps, HostCapabilities.Feature.PC_RESTART);
        SleepEntry shutdown = pcPowerEntry(caps, HostCapabilities.Feature.PC_SHUTDOWN);
        if (sleep == SleepEntry.HIDDEN && hibernate == SleepEntry.HIDDEN
                && restart == SleepEntry.HIDDEN && shutdown == SleepEntry.HIDDEN) return;

        boolean available = sleep == SleepEntry.ENABLED || hibernate == SleepEntry.ENABLED
                || restart == SleepEntry.ENABLED || shutdown == SleepEntry.ENABLED;
        String note = available ? null : activity.getString(R.string.stream_permissions_help);
        page(R.drawable.ic_power, R.string.control_center_power, note, () -> {
            // A second OK after entering this page should take the user back, even on a PC with only Shut down.
            sheet.setFirstAction(sheet.findViewById(R.id.action_sheet_back));
            if (sleep == SleepEntry.ENABLED) action(SLEEP, R.drawable.ic_power, R.string.host_menu_sleep);
            if (hibernate == SleepEntry.ENABLED) action(HIBERNATE, R.drawable.ic_power, R.string.host_menu_hibernate);
            if (restart == SleepEntry.ENABLED) action(RESTART, R.drawable.ic_refresh, R.string.host_menu_restart);
            if (shutdown == SleepEntry.ENABLED) {
                choose(sheet.addDestructiveAction(R.drawable.ic_power, activity.getString(R.string.host_menu_shutdown)), SHUT_DOWN);
            }

            // Sleep and hibernate share a grant, as do restart and shutdown. Show each missing grant once.
            boolean sleepLocked = sleep == SleepEntry.DISABLED
                    || (sleep == SleepEntry.HIDDEN && hibernate == SleepEntry.DISABLED);
            boolean restartLocked = restart == SleepEntry.DISABLED
                    || (restart == SleepEntry.HIDDEN && shutdown == SleepEntry.DISABLED);
            if (!sleepLocked && !restartLocked) return;
            if (available) sheet.addDivider();
            sheet.addNote(sheet.addGroup(), activity.getString(R.string.stream_permissions_help), false);
            if (sleepLocked) {
                locked(sleep == SleepEntry.DISABLED ? SLEEP : HIBERNATE,
                        sleep == SleepEntry.DISABLED ? R.string.host_menu_sleep : R.string.host_menu_hibernate,
                        R.string.host_feature_reason_sleep_permission);
            }
            if (restartLocked) {
                locked(restart == SleepEntry.DISABLED ? RESTART : SHUT_DOWN,
                        restart == SleepEntry.DISABLED ? R.string.host_menu_restart : R.string.host_menu_shutdown,
                        R.string.host_feature_reason_restart_shutdown_permission);
            }
            if (webUi) action(WEB_UI, R.drawable.ic_web, R.string.host_administration_menu);
        });
    }

    private String summary(int first, int second) {
        return activity.getString(R.string.settings_joined, activity.getString(first), activity.getString(second));
    }

    private void page(int icon, int title, String note, Runnable fill) {
        String label = activity.getString(title);
        MaterialButton button = sheet.addPageAction(icon, label);
        if (note != null) sheet.setActionText(button, label, note);
        button.setOnClickListener(v -> sheet.showActionPage(v, label, () -> {
            fill.run();
            sheet.sizeActionsForTelevision();
        }));
    }

    /** The grant can change while the menu is open. The row checks again and keeps its reason readable. */
    private void locked(int id, int label, int reason) {
        choose(sheet.addAction(R.drawable.ic_lock, activity.getString(label), activity.getString(reason)), id);
    }

    private void primary(int id, int icon, String label) {
        MaterialButton button = sheet.addAction(icon, label);
        button.setTypeface(AppTheme.strongFace(activity));
        button.setTextSize(android.util.TypedValue.COMPLEX_UNIT_PX,
                Math.max(button.getTextSize(), activity.getResources().getDimension(R.dimen.nj_type_body_size)));
        choose(button, id);
    }

    private void action(int id, int icon, int label) {
        choose(sheet.addAction(icon, activity.getString(label)), id);
    }

    private void choose(MaterialButton button, int id) {
        button.setOnClickListener(v -> {
            if (!sheet.isShowing() || !v.isShown()) return;
            sheet.dismiss();
            onAction.accept(id);
        });
    }

    /**
     * Sleep while the PC is online and its host offers Sleep PC; locked with the reason when the host withholds
     * it from this device. Hidden otherwise, also while the host is unknown: a stock host has no such action.
     */
    static SleepEntry sleepEntry(ComputerDetails details) {
        if (details.state != ComputerDetails.State.ONLINE) {
            return SleepEntry.HIDDEN;
        }
        HostCapabilities.Availability sleep = details.caps.availability(HostCapabilities.Feature.SLEEP);
        if (sleep.isSupported()) {
            return SleepEntry.ENABLED;
        }
        return sleep.reason == HostCapabilities.Reason.SLEEP_PERMISSION ? SleepEntry.DISABLED : SleepEntry.HIDDEN;
    }

    /**
     * Restart PC or Shut down PC on a ready PC whose host listed {@code feature}'s native feature the last time its
     * capabilities were read in this process; locked when this device lacks the grant. Hidden until then, and on
     * every host that has no such action.
     */
    static SleepEntry pcPowerEntry(ComputerDetails details, PcGridAdapter.RowState state,
                                   HostCapabilities.Feature feature) {
        return pcPowerEntry(known(details, state), feature);
    }

    private static SleepEntry pcPowerEntry(HostCapabilities caps, HostCapabilities.Feature feature) {
        HostCapabilities.Availability availability = caps.availability(feature);
        if (availability.isSupported()) {
            return SleepEntry.ENABLED;
        }
        HostCapabilities.Reason needed = feature == HostCapabilities.Feature.PC_HIBERNATE
                ? HostCapabilities.Reason.SLEEP_PERMISSION
                : HostCapabilities.Reason.RESTART_SHUTDOWN_PERMISSION;
        return availability.reason == needed ? SleepEntry.DISABLED : SleepEntry.HIDDEN;
    }

    /**
     * Pair another device: on every ready PC whose capabilities list it, locked where this device lacks the permission,
     * so that it can be found. The banner never shows without it ({@link #mayApprovePairing}).
     */
    static SleepEntry pairAnotherEntry(ComputerDetails details, PcGridAdapter.RowState state) {
        return pairAnotherEntry(known(details, state));
    }

    private static SleepEntry pairAnotherEntry(HostCapabilities caps) {
        HostCapabilities.Availability availability = caps.availability(HostCapabilities.Feature.PAIRING_APPROVE);
        if (availability.isSupported()) {
            return SleepEntry.ENABLED;
        }
        return availability.reason == HostCapabilities.Reason.PAIRING_APPROVE_PERMISSION ? SleepEntry.DISABLED
                : SleepEntry.HIDDEN;
    }

    /**
     * Set up USB devices: where a ready PC stands with them, as last read in this process. Null where nothing is
     * missing or nothing this device could do about it, and on a device that has no USB devices to hand over.
     */
    static UsbHostState usbSetup(Activity activity, ComputerDetails details, PcGridAdapter.RowState state) {
        boolean ready = state == PcGridAdapter.RowState.RUNNING || state == PcGridAdapter.RowState.READY;
        if (!ready || !activity.getPackageManager().hasSystemFeature(PackageManager.FEATURE_USB_HOST)) return null;
        NativeCapabilities known = NativeCapabilities.parseOptional(KnownCapabilities.of(details.uuid));
        return known != null && known.usbState != null && known.usbState.inMenu() ? known.usbState : null;
    }

    /**
     * The version "Update the PC's host" installs: only on a ready PC whose host listed {@code update} and lets this
     * device control it, and whose last answer in this process had a newer release to install. Null otherwise.
     */
    public static String updateOffer(ComputerDetails details, PcGridAdapter.RowState state) {
        return details != null ? updateOffer(details, known(details, state)) : null;
    }

    private static String updateOffer(ComputerDetails details, HostCapabilities caps) {
        return details != null && caps.has(HostCapabilities.Feature.HOST_UPDATE)
                ? KnownUpdates.offered(details.uuid)
                : null;
    }

    /**
     * The version an active stream's host can install in place: requires {@link HostCapabilities.Feature#HOST_UPDATE}
     * and an offered release from {@link KnownUpdates}. Null otherwise.
     */
    public static String streamUpdateOffer(ComputerDetails details) {
        return updateOffer(details, PcGridAdapter.RowState.RUNNING);
    }

    /** Whether Home asks this online PC which devices wait to pair, as last read: its capability, with Host control. */
    public static boolean mayApprovePairing(ComputerDetails details) {
        return details.state == ComputerDetails.State.ONLINE && details.activeAddress != null
                && known(details, PcGridAdapter.RowState.READY).has(HostCapabilities.Feature.PAIRING_APPROVE);
    }

    /** {@code details}' capabilities with the native ones last read in this process, on a ready PC; else as they are. */
    private static HostCapabilities known(ComputerDetails details, PcGridAdapter.RowState state) {
        if (details == null) {
            return HostCapabilities.UNKNOWN;
        }
        boolean ready = state == PcGridAdapter.RowState.RUNNING || state == PcGridAdapter.RowState.READY;
        String known = ready ? KnownCapabilities.of(details.uuid) : null;
        if (known == null) {
            return HostCapabilities.UNKNOWN;
        }
        try {
            return details.caps.withNativeCapabilities(known);
        } catch (JSONException e) {
            LimeLog.warning("Unreadable native capabilities of " + details.uuid + ": " + e.getMessage());
            return HostCapabilities.UNKNOWN;
        }
    }

    private static boolean hasKnownCapability(ComputerDetails details, PcGridAdapter.RowState state,
                                              HostCapabilities.Feature feature) {
        return known(details, state).has(feature);
    }

    /**
     * Join co-op on a paired PC whose host listed {@code coop} the last time its native capabilities were read in this
     * process (the computer manager reads them when a poll first finds the PC online). Hidden until then, and on every
     * other host: whether this device may take a free slot is per session, so the co-op sheet says that.
     */
    static boolean offersCoop(ComputerDetails details, PcGridAdapter.RowState state) {
        return hasKnownCapability(details, state, HostCapabilities.Feature.COOP);
    }

    /**
     * Microphone only on a paired PC whose host listed {@code session.mic_only} the last time its native capabilities
     * were read in this process, and lets this device start sessions. Hidden on every other host, stock ones too.
     */
    static boolean offersMicOnly(ComputerDetails details, PcGridAdapter.RowState state) {
        return hasKnownCapability(details, state, HostCapabilities.Feature.MIC_ONLY);
    }

    /**
     * Saved DVR clips browser on a paired, online PC whose host advertises both
     * {@link HostCapabilities.Feature#STREAM_DVR} and {@link HostCapabilities.Feature#DVR_DOWNLOAD}.
     */
    static boolean offersDvrClips(ComputerDetails details, PcGridAdapter.RowState state) {
        HostCapabilities caps = known(details, state);
        return caps.has(HostCapabilities.Feature.STREAM_DVR)
                && caps.has(HostCapabilities.Feature.DVR_DOWNLOAD);
    }

    /**
     * Shared folders on a paired, online PC with the native API. Whether it shares any with this device takes a
     * request, so the folders screen answers that; serverinfo does not say.
     */
    static boolean hasSharedFolders(ComputerDetails details, PcGridAdapter.RowState state) {
        return (state == PcGridAdapter.RowState.RUNNING || state == PcGridAdapter.RowState.READY)
                && details.caps.has(HostCapabilities.Feature.NATIVE_API);
    }

    /**
     * Files on a paired PC whose host speaks the native API. Whether this device may send or download is known
     * only once the screen asked the PC, so the screen says what is missing; stock hosts never show the entry.
     */
    static boolean offersFiles(ComputerDetails details, PcGridAdapter.RowState state) {
        boolean ready = state == PcGridAdapter.RowState.RUNNING || state == PcGridAdapter.RowState.READY;
        return ready && details.caps.has(HostCapabilities.Feature.NATIVE_API);
    }

    /** Embedded TLS-pinned host Web Console on a paired, online PC with a known server certificate and Web UI URL. */
    public static boolean offersWebUi(ComputerDetails details, PcGridAdapter.RowState state) {
        boolean ready = state == PcGridAdapter.RowState.RUNNING || state == PcGridAdapter.RowState.READY;
        return ready && details != null && details.serverCert != null
                && com.limelight.utils.ServerHelper.getHostSettingsUrl(details) != null;
    }

    /** The running game as its library lists it, or else one with the host's own ID and UUID. */
    public static NvApp runningApp(NvApp known, ComputerDetails details) {
        if (known != null) {
            return known;
        }
        NvApp app = new NvApp("app", details.runningGameId, false);
        app.setAppUuid(details.runningGameUuid);
        return app;
    }
}

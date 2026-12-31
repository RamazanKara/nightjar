package com.limelight.preferences;

import android.app.Activity;
import android.app.Service;
import android.content.ActivityNotFoundException;
import android.content.ComponentName;
import android.content.Intent;
import android.content.ServiceConnection;
import android.content.pm.ShortcutManager;
import android.net.Uri;
import android.os.Build;
import android.os.Bundle;
import android.os.IBinder;
import android.preference.Preference;
import android.preference.PreferenceCategory;
import android.preference.PreferenceFragment;
import android.preference.PreferenceScreen;
import android.view.LayoutInflater;
import android.view.View;
import android.view.ViewGroup;
import android.widget.LinearLayout;
import android.widget.ListView;
import android.widget.TextView;
import android.widget.Toast;

import androidx.activity.OnBackPressedCallback;
import androidx.appcompat.app.AlertDialog;

import com.google.android.material.appbar.MaterialToolbar;
import com.google.android.material.dialog.MaterialAlertDialogBuilder;
import com.limelight.binding.video.HdrPolicy;
import com.limelight.R;
import com.limelight.binding.audio.Surround714;
import com.limelight.binding.video.DisplayFrameRatePolicy;
import com.limelight.computers.ComputerManagerService;
import com.limelight.computers.HostActions;
import com.limelight.computers.HostCapabilityCache;
import com.limelight.computers.HostNames;
import com.limelight.computers.IdentityManager;
import com.limelight.nvstream.http.ComputerDetails;
import com.limelight.nvstream.http.HostCapabilities;
import com.limelight.nvstream.wol.WakeOnLanSender;
import com.limelight.nvstream.wol.WakeTargets;
import com.limelight.ui.NavigationDialogBuilder;
import com.limelight.ui.NightjarActivity;
import com.limelight.ui.TopAppBar;
import com.limelight.utils.PyroWaveBandwidthTest;
import com.limelight.utils.PyroWavePaceCalibration;
import com.limelight.utils.ServerHelper;
import com.limelight.utils.ShortcutHelper;
import com.limelight.utils.UiHelper;

import java.util.LinkedHashMap;
import java.util.Map;
import java.util.Objects;

/**
 * One PC's settings, titled with its name: its own stream values, its display, its connection
 * and its host. A custom stream value belongs to this PC. Other values follow the profile in use
 * or the main settings. Save keeps the stream values. The other rows act at once.
 *
 * The same stream rows edit a named profile's values and one game's values (see {@link Mode});
 * a value not set there comes from the layers below it ({@link StreamLayers}).
 */
public class HostStreamSettings extends NightjarActivity {
    static final String EXTRA_MODE = "mode";
    static final String EXTRA_PROFILE_ID = "profile_id";
    static final String EXTRA_APP_UUID = "app_uuid";
    /** The game's UUID when its settings may still be under the numeric ID alone (see {@link AppStreamSettings#raw}). */
    static final String EXTRA_APP_STABLE_ID = "app_stable_id";
    static final String EXTRA_APP_ID = "app_id";
    static final String EXTRA_APP_NAME = "app_name";
    /** The row the list starts at. */
    static final String EXTRA_FOCUS_KEY = "focus_key";
    /** The first of the network tests, as Settings' Network tests row opens them. */
    static final String NETWORK_TESTS_ROW = "connection_test";
    /** The first row under Controller, as the Controller row of a game's page and menu opens them. */
    public static final String CONTROLLER_ROW = "emulated_controller";
    private static final String STATE_DETAILS_OPEN = "details_open";
    private static final String STATE_MORE_VIDEO = "more_video";
    private static final String STATE_CLEAR_REMAPS = "clear_remaps";
    private static final String STATE_REMAPS_BEFORE = "remaps_before";

    /** Whose values this screen edits. */
    enum Mode { PC, PROFILE, GAME }

    Mode mode = Mode.PC;
    private String profileId, appUuid, appStableId, appName;
    int appId;
    StreamLayers.Result below;
    PreferenceConfiguration global;
    HostStreamProfile overrides;
    String hostUuid;
    HostCapabilities caps = HostCapabilities.UNKNOWN;
    private int profileEnhancements;
    private boolean profileGamepadOverride;
    private boolean hadRtxHdrOverride, hadRtxVideoOverride;
    ComputerDetails computer;
    private boolean managerBound;
    private ComputerManagerService.ComputerManagerBinder manager;
    private boolean foreground;
    private boolean polling;
    final HostActions hostActions = new HostActions(this, new HostActions.Callbacks() {
        @Override public ComputerManagerService.ComputerManagerBinder binder() { return manager; }
        @Override public boolean isForeground() { return foreground; }
        @Override public void onPaired(ComputerDetails details) { }
        @Override public void onRemoved(ComputerDetails details) { finish(); }
        @Override public void onRenamed(ComputerDetails details) { showName(); }
        @Override public void onWakeSent(ComputerDetails details) { }
        @Override public void pausePolling() { }
        @Override public void resumePolling() { }
    });
    private PyroWaveBandwidthTest connectionTest;
    private PyroWavePaceCalibration paceCalibration;
    private final HostFrontendExporter frontendExporter = new HostFrontendExporter(this, this::refreshActions);
    private String savedProfile;
    String editorKey;
    AlertDialog editorDialog;
    Bundle restoredEditor;
    String restoredEditorKey;
    private boolean detailsOpen;
    private boolean moreVideo;
    boolean showsSetOnPc;
    /** Reset overrides also takes the controller remaps back, on Save like the rest of the draft. */
    private boolean clearRemaps;
    /** The remaps from before a reset the editor had to go ahead with, for Discard; null without one. */
    private String remapsBefore;

    private final ServiceConnection managerConnection = new ServiceConnection() {
        @Override
        public void onServiceConnected(ComponentName name, IBinder binder) {
            if (!(binder instanceof ComputerManagerService.ComputerManagerBinder)) return;
            ComputerManagerService.ComputerManagerBinder bound = (ComputerManagerService.ComputerManagerBinder) binder;
            manager = bound;
            if (foreground) startPolling();
            new Thread(() -> {
                if (!bound.waitForReady()) return;
                ComputerDetails known = bound.getComputer(hostUuid);
                if (known == null) return;
                ComputerDetails copy = new ComputerDetails(known);
                runOnUiThread(() -> {
                    if (!isFinishing() && !isDestroyed()) showComputer(copy);
                });
            }, "PC settings").start();
        }

        @Override
        public void onServiceDisconnected(ComponentName name) { }
    };

    public static void show(Activity activity, String hostUuid, String hostName) {
        activity.startActivity(new Intent(activity, HostStreamSettings.class)
                .putExtra("host_uuid", hostUuid).putExtra("host_name", hostName));
    }

    /** A PC's settings, opened at its network tests: the connection test and the frame pace calibration. */
    public static void showTests(Activity activity, String hostUuid, String hostName) {
        activity.startActivity(new Intent(activity, HostStreamSettings.class)
                .putExtra("host_uuid", hostUuid).putExtra("host_name", hostName)
                .putExtra(EXTRA_FOCUS_KEY, NETWORK_TESTS_ROW));
    }

    /** A named profile's values. */
    public static void showProfile(Activity activity, String profileId) {
        activity.startActivity(new Intent(activity, HostStreamSettings.class)
                .putExtra(EXTRA_MODE, Mode.PROFILE.name()).putExtra(EXTRA_PROFILE_ID, profileId));
    }

    /** One game's values on one PC. */
    public static void showGame(Activity activity, String hostUuid, String hostName, String appUuid, int appId,
                                String appName) {
        showGame(activity, hostUuid, hostName, appUuid, appId, appName, null);
    }

    /** As above, opened at the row {@code focusKey}, or at the top for null. */
    public static void showGame(Activity activity, String hostUuid, String hostName, String appUuid, int appId,
                                String appName, String focusKey) {
        activity.startActivity(intentForGame(activity, hostUuid, hostName, appUuid, appId, appName)
                .putExtra(EXTRA_FOCUS_KEY, focusKey));
    }

    /**
     * As above for a game of a native library, whose entry has no UUID: {@code listedUuid} is the one the PC's app list
     * gives it. Earlier versions saved such a game under its numeric ID alone, so that is read until the next Save.
     */
    public static void showLibraryGame(Activity activity, String hostUuid, String hostName, String listedUuid,
                                       int appId, String appName, String focusKey) {
        activity.startActivity(intentForGame(activity, hostUuid, hostName, null, appId, appName)
                .putExtra(EXTRA_APP_STABLE_ID, listedUuid).putExtra(EXTRA_FOCUS_KEY, focusKey));
    }

    static Intent intentForGame(android.content.Context context, String hostUuid, String hostName, String appUuid,
                                int appId, String appName) {
        return new Intent(context, HostStreamSettings.class)
                .putExtra(EXTRA_MODE, Mode.GAME.name()).putExtra("host_uuid", hostUuid).putExtra("host_name", hostName)
                .putExtra(EXTRA_APP_UUID, appUuid).putExtra(EXTRA_APP_ID, appId).putExtra(EXTRA_APP_NAME, appName);
    }

    @Override
    protected void onCreate(Bundle state) {
        super.onCreate(state);
        UiHelper.setLocale(this);
        try {
            String requested = getIntent().getStringExtra(EXTRA_MODE);
            mode = requested == null ? Mode.PC : Mode.valueOf(requested);
        } catch (IllegalArgumentException e) {
            finish();
            return;
        }
        hostUuid = getIntent().getStringExtra("host_uuid");
        profileId = getIntent().getStringExtra(EXTRA_PROFILE_ID);
        appUuid = getIntent().getStringExtra(EXTRA_APP_UUID);
        appStableId = getIntent().getStringExtra(EXTRA_APP_STABLE_ID);
        appId = getIntent().getIntExtra(EXTRA_APP_ID, 0);
        appName = getIntent().getStringExtra(EXTRA_APP_NAME);
        StreamProfiles.Snapshot profiles = StreamProfiles.load(this);
        if (mode == Mode.PROFILE ? !profiles.exists(profileId) : hostUuid == null) {
            finish();
            return;
        }
        caps = mode == Mode.PROFILE ? HostCapabilities.UNKNOWN : HostCapabilityCache.load(this, hostUuid);
        profileEnhancements = mode == Mode.PROFILE ? HostStreamProfileSummary.savedPcEnhancements(this) : 0;
        profileGamepadOverride = mode == Mode.PROFILE && HostStreamProfileSummary.anySavedPcSupportsGamepadOverride(this);
        computer = new ComputerDetails();
        computer.uuid = hostUuid;
        computer.name = getIntent().getStringExtra("host_name");
        computer.alias = HostNames.get(this, hostUuid);
        computer.caps = caps;
        PreferenceConfiguration.migratePcProfilesToOverrides(this);
        StreamLayers.Input input = PreferenceConfiguration.layerInput(this, PreferenceConfiguration.readPreferences(this),
                hostUuid, appUuid, appId);
        input.mobileLimitKbps = 0;
        if (mode == Mode.PROFILE) {
            input.profiles = StreamProfiles.Snapshot.EMPTY;
        } else {
            StreamNetwork.fill(this, input);
        }
        if (mode != Mode.GAME) input.pcValues = null;
        input.gameValues = null;
        below = StreamLayers.resolve(input);
        global = baseConfig();
        overrides = loadOwn(profiles);
        hadRtxHdrOverride = overrides.rtxHdr != null;
        hadRtxVideoOverride = overrides.rtxVideo != null;
        savedProfile = overrides.serialize();
        if (state != null && state.getString("draft") != null) {
            overrides = HostStreamProfile.deserializeLenient(state.getString("draft"));
            restoredEditorKey = state.getString("editor_key");
            restoredEditor = state.getBundle("editor_state");
            frontendExporter.restoreState(state);
        } else {
            frontendExporter.bind();
        }
        if (state != null) {
            detailsOpen = state.getBoolean(STATE_DETAILS_OPEN);
            moreVideo = state.getBoolean(STATE_MORE_VIDEO);
            clearRemaps = state.getBoolean(STATE_CLEAR_REMAPS);
            remapsBefore = state.getString(STATE_REMAPS_BEFORE);
        }
        setContentView(R.layout.activity_host_stream_settings);
        String title = mode == Mode.PROFILE ? profiles.name(profileId) : mode == Mode.GAME ? appName : computer.displayName();
        setTitle(title);
        MaterialToolbar toolbar = TopAppBar.configure(this, R.id.host_profile_toolbar, title, R.menu.host_profile);
        toolbar.setSubtitle(mode == Mode.PROFILE ? getString(R.string.profiles_subtitle) :
                mode == Mode.GAME ? getString(R.string.game_settings_subtitle, computer.displayName()) : caps.familyLabel(this));
        TopAppBar.setUpNavigation(toolbar, R.id.host_profile_back, v -> leaveSettings());
        SubPage.place(this, toolbar, this::leaveSettings);
        getOnBackPressedDispatcher().addCallback(this, new OnBackPressedCallback(true) {
            @Override
            public void handleOnBackPressed() {
                leaveSettings();
            }
        });
        toolbar.setOnMenuItemClickListener(item -> {
            String message;
            if (mode == Mode.PROFILE) message = getString(R.string.profile_settings_explanation);
            else if (mode == Mode.GAME) message = getString(R.string.game_settings_explanation);
            else message = getString(R.string.settings_scope_pc) + "\n\n" + getString(R.string.profiles_order_no_mobile);
            UiHelper.showDialog(this, new NavigationDialogBuilder(this).setTitle(mode == Mode.PROFILE ? R.string.profiles_title :
                            mode == Mode.GAME ? R.string.game_settings_title : R.string.pc_settings_title)
                    .setMessage(message)
                    .setPositiveButton(android.R.string.ok, null).create());
            return true;
        });
        View save = findViewById(R.id.host_profile_save);
        if (getResources().getConfiguration().screenWidthDp >= 600) {
            // A short landscape window should not lose a second row of settings when the draft appears.
            LinearLayout footer = findViewById(R.id.host_profile_footer);
            footer.setOrientation(LinearLayout.HORIZONTAL);
            LinearLayout.LayoutParams status = (LinearLayout.LayoutParams) findViewById(R.id.host_profile_status).getLayoutParams();
            status.width = 0;
            status.weight = 1;
            save.getLayoutParams().width = ViewGroup.LayoutParams.WRAP_CONTENT;
        }
        save.setOnClickListener(v -> {
            saveOwn();
            Toast.makeText(this, mode != Mode.PC ? R.string.layers_saved :
                    overrides.isEmpty() ? R.string.host_profile_reset_done : R.string.host_profile_saved,
                    Toast.LENGTH_SHORT).show();
            finish();
        });
        updateSaveState();
        if (state == null) {
            getFragmentManager().beginTransaction().replace(R.id.host_profile_settings, new SettingsFragment()).commit();
        }
        UiHelper.notifyNewRootView(this);
        if (mode == Mode.PC) {
            managerBound = bindService(new Intent(this, ComputerManagerService.class), managerConnection, Service.BIND_AUTO_CREATE);
        }
    }

    private HostStreamProfile loadOwn(StreamProfiles.Snapshot profiles) {
        String raw = mode == Mode.PROFILE ? profiles.rawValues(profileId) : mode == Mode.GAME ?
                AppStreamSettings.raw(this, hostUuid, appUuid, appStableId, appId) : HostStreamProfile.raw(this, hostUuid);
        return raw == null ? new HostStreamProfile() : HostStreamProfile.deserializeLenient(raw);
    }

    boolean showsEnhancement(int bit) {
        boolean hasOverride = bit == HostCapabilities.RTX_HDR
                ? (overrides.rtxHdr != null || hadRtxHdrOverride)
                : (overrides.rtxVideo != null || hadRtxVideoOverride);
        if (hasOverride) return true;
        return mode == Mode.PROFILE
                ? (profileEnhancements & bit) == bit
                : caps.offersEnhancement(bit);
    }

    boolean supportsExtendedEmulatedControllers() {
        return mode == Mode.PROFILE
                ? profileGamepadOverride
                : caps.has(HostCapabilities.Feature.GAMEPAD_OVERRIDE);
    }

    void saveVirtualDisplay(Boolean value) {
        overrides.virtualDisplay = value;
        HostStreamProfile saved = HostStreamProfile.deserializeLenient(savedProfile);
        saved.virtualDisplay = value;
        saved.save(this, hostUuid);
        savedProfile = saved.serialize();
    }

    /** Whose controller remaps this page has; null for a profile, which has none. */
    ControllerMapLayers.Scope mapScope() {
        return mode == Mode.PC ? ControllerMapLayers.Scope.pc(hostUuid) : mode == Mode.GAME ?
                ControllerMapLayers.Scope.game(hostUuid, appUuid, appStableId, appId) : null;
    }

    /** Whether this PC or game has controller remaps of its own, as far as the draft keeps them. */
    boolean remaps() {
        return !clearRemaps && ControllerMapLayers.remaps(this, mapScope());
    }

    /** The editor saves at once, so a reset of the remaps that waits for Save comes first. Discard still takes it back. */
    private void showRemaps() {
        if (clearRemaps) {
            if (remapsBefore == null) remapsBefore = ControllerMapLayers.snapshot(this, mapScope());
            ControllerMapLayers.clear(this, mapScope());
            clearRemaps = false;
        }
        ControllerMappingActivity.show(this, mapScope(), mode == Mode.GAME ? appName : computer.displayName());
    }

    private boolean isChanged() {
        return clearRemaps || remapsBefore != null || !savedProfile.equals(overrides.serialize());
    }

    /** Takes back a reset of the remaps, with what was set in the editor after it. */
    private void discardRemaps() {
        if (remapsBefore != null) ControllerMapLayers.restore(this, mapScope(), remapsBefore);
        remapsBefore = null;
        clearRemaps = false;
    }

    private void saveOwn() {
        if (clearRemaps) ControllerMapLayers.clear(this, mapScope());
        remapsBefore = null;
        switch (mode) {
            case PROFILE: StreamProfiles.saveValues(this, profileId, overrides); break;
            case GAME:
                AppStreamSettings.save(this, hostUuid, appUuid == null || appUuid.isEmpty() ? appStableId : appUuid,
                        appId, overrides);
                break;
            default: overrides.save(this, hostUuid); break;
        }
    }

    private PreferenceConfiguration baseConfig() {
        PreferenceConfiguration config = PreferenceConfiguration.readPreferences(this);
        applyWithScreen(below.values, config, below.values.pacing);
        config.automaticBitrate &= !below.bitrateLayered;
        return config;
    }

    int qualityBitrate() {
        PreferenceConfiguration main = PreferenceConfiguration.readPreferences(this);
        String raw = HostStreamProfile.raw(this, hostUuid);
        HostStreamProfile pc = raw == null ? null : HostStreamProfile.deserializeLenient(raw);
        return GameProfilePreset.qualityBitrate(GameProfilePreset.baseBitrate(main.bitrate, pc));
    }

    private void applyWithScreen(HostStreamProfile values, PreferenceConfiguration config, String pacing) {
        boolean followedScreen = config.resolutionFollowsScreen;
        values.applyTo(config);
        if (com.limelight.nvstream.jni.MoonBridge.AUDIO_CONFIGURATION_714_SURROUND.equals(config.audioConfiguration)
                && !Surround714.playable(this)) {
            config.audioConfiguration = com.limelight.nvstream.jni.MoonBridge.AUDIO_CONFIGURATION_71_SURROUND;
        }
        config.vrr &= DisplayFrameRatePolicy.vrrOffered(this);
        if (config.resolutionFollowsScreen && !followedScreen) {
            String nativeResolution = PreferenceConfiguration.nativeResolution(this);
            if (nativeResolution != null) {
                config.width = PreferenceConfiguration.getWidthFromResolutionString(nativeResolution);
                config.height = PreferenceConfiguration.getHeightFromResolutionString(nativeResolution);
            }
        }
        if (config.automaticBitrate && values.bitrate == null) config.bitrate = config.automaticBitrateKbps();
        PreferenceReader.applyLayeredFramePacing(this, config, pacing);
    }

    @Override
    protected void onResume() {
        super.onResume();
        foreground = true;
        startPolling();
    }

    @Override
    protected void onPause() {
        super.onPause();
        foreground = false;
        stopPolling();
        if (paceCalibration != null) {
            paceCalibration.cancel();
            paceCalibration = null;
        }
        if (connectionTest != null) {
            connectionTest.cancel();
            connectionTest = null;
        }
    }

    @Override
    protected void onDestroy() {
        super.onDestroy();
        frontendExporter.destroy();
        hostActions.destroy();
        stopPolling();
        if (managerBound) {
            unbindService(managerConnection);
            managerBound = false;
        }
    }

    void showComputer(ComputerDetails details) {
        details.alias = HostNames.get(this, hostUuid);
        computer = details;
        showName();
        boolean capsChanged = details.caps.isKnown() && !details.caps.equals(caps);
        if (details.caps.isKnown()) {
            caps = details.caps;
            if (mode == Mode.PC) {
                ((MaterialToolbar) findViewById(R.id.host_profile_toolbar)).setSubtitle(caps.familyLabel(this));
            }
        }
        if (capsChanged) {
            SettingsFragment fragment = (SettingsFragment) getFragmentManager().findFragmentById(R.id.host_profile_settings);
            if (fragment != null && fragment.isAdded()) {
                fragment.rebuildForCapabilities();
                return;
            }
        }
        refreshActions();
    }

    private void showName() {
        if (mode == Mode.PROFILE) return;
        MaterialToolbar toolbar = findViewById(R.id.host_profile_toolbar);
        if (mode == Mode.GAME) {
            toolbar.setSubtitle(getString(R.string.game_settings_subtitle, computer.displayName()));
        } else {
            setTitle(computer.displayName());
            toolbar.setTitle(computer.displayName());
        }
    }

    void followComputer(ComputerDetails details) {
        if (sameRows(computer, details) && (mode != Mode.PC || showsSetOnPc == HostStreamProfileSummary.hasSetOnPc(this, details))) {
            details.alias = computer.alias;
            computer = details;
        } else {
            showComputer(details);
        }
    }

    private static boolean sameRows(ComputerDetails shown, ComputerDetails polled) {
        return isOnline(shown) == isOnline(polled) && shown.pairState == polled.pairState
                && Objects.equals(shown.name, polled.name) && Objects.equals(shown.activeAddress, polled.activeAddress)
                && shown.httpsPort == polled.httpsPort && Objects.equals(shown.macAddress, polled.macAddress)
                && shown.caps.equals(polled.caps);
    }

    boolean isOnline() {
        return isOnline(computer);
    }

    private static boolean isOnline(ComputerDetails pc) {
        return pc.state == ComputerDetails.State.ONLINE && pc.activeAddress != null;
    }

    void startConnectionTest() {
        if (connectionTest != null) connectionTest.cancel();
        connectionTest = new PyroWaveBandwidthTest(this, computer, new IdentityManager(this).getUniqueId(), effective().bitrate);
        connectionTest.show();
    }

    void startPaceCalibration() {
        if (paceCalibration != null) paceCalibration.cancel();
        PreferenceConfiguration config = effective();
        paceCalibration = new PyroWavePaceCalibration(this, computer, new IdentityManager(this).getUniqueId(),
                config.bitrate, config.fps, this::refreshActions);
        paceCalibration.show();
    }

    void showHostAdministration() {
        String url = ServerHelper.getHostSettingsUrl(computer);
        if (url == null) return;
        if (computer != null && computer.serverCert != null) {
            com.limelight.HostWebUiActivity.openForComputer(this, computer);
            return;
        }
        AlertDialog dialog = new NavigationDialogBuilder(this)
                .setTitle(R.string.host_administration_menu)
                .setMessage(getString(R.string.host_administration_help, url))
                .setNegativeButton(android.R.string.cancel, null)
                .setPositiveButton(R.string.host_administration_open, (prompt, which) -> {
                    try {
                        startActivity(new Intent(Intent.ACTION_VIEW, Uri.parse(url)));
                    } catch (ActivityNotFoundException | SecurityException e) {
                        Toast.makeText(this, R.string.host_administration_no_browser, Toast.LENGTH_LONG).show();
                    }
                }).show();
        ((TextView) dialog.findViewById(android.R.id.message)).setTextIsSelectable(true);
    }

    void showWakeHelp() {
        MaterialAlertDialogBuilder dialog = new NavigationDialogBuilder(this).setTitle(R.string.wol_help_title)
                .setMessage(R.string.wol_help_text);
        if (WakeOnLanSender.isEnabled(this)
                && computer.state != ComputerDetails.State.ONLINE
                && WakeTargets.hasMac(this, computer)) {
            dialog.setNegativeButton(android.R.string.cancel, null)
                    .setPositiveButton(R.string.pcview_menu_send_wol, (prompt, which) -> hostActions.wake(computer));
        } else {
            dialog.setPositiveButton(android.R.string.ok, null);
        }
        UiHelper.showDialog(this, dialog.create());
    }

    private void startPolling() {
        if (polling || manager == null) return;
        polling = true;
        manager.startPolling(details -> {
            if (!hostUuid.equalsIgnoreCase(details.uuid)) return;
            ComputerDetails copy = new ComputerDetails(details);
            runOnUiThread(() -> {
                if (!isFinishing() && !isDestroyed()) followComputer(copy);
            });
        });
    }

    private void stopPolling() {
        if (polling) {
            polling = false;
            manager.stopPolling();
        }
    }

    void pinShortcut() {
        if (!new ShortcutHelper(this).createPinnedPcShortcut(computer)) {
            Toast.makeText(this, R.string.unable_to_pin_shortcut, Toast.LENGTH_LONG).show();
        }
    }

    boolean canPinShortcuts() {
        if (Build.VERSION.SDK_INT < Build.VERSION_CODES.O) return false;
        ShortcutManager shortcuts = getSystemService(ShortcutManager.class);
        return shortcuts != null && shortcuts.isRequestPinShortcutSupported();
    }

    void startFrontendExport() {
        frontendExporter.start();
    }

    private void refreshActions() {
        SettingsFragment fragment = (SettingsFragment) getFragmentManager().findFragmentById(R.id.host_profile_settings);
        if (fragment != null && fragment.activity != null) {
            fragment.showActions();
        }
    }

    @Override
    protected void onActivityResult(int requestCode, int resultCode, Intent data) {
        super.onActivityResult(requestCode, resultCode, data);
        frontendExporter.onActivityResult(requestCode, resultCode, data);
    }

    private void leaveSettings() {
        leaveSettings(this::finish);
    }

    /** Goes on with {@code then} at once, or after the question about changes that are not saved. */
    private void leaveSettings(Runnable then) {
        if (!isChanged()) {
            then.run();
            return;
        }
        UiHelper.showDialog(this, new NavigationDialogBuilder(this).setTitle(R.string.host_profile_unsaved_title)
                .setMessage(mode == Mode.PC ? R.string.host_profile_unsaved_message : R.string.layers_unsaved_message)
                .setPositiveButton(R.string.host_profile_save, (dialog, which) -> {
                    saveOwn();
                    then.run();
                })
                .setNegativeButton(R.string.host_profile_discard, (dialog, which) -> {
                    discardRemaps();
                    then.run();
                })
                .setNeutralButton(android.R.string.cancel, null).create());
    }

    void updateSaveState() {
        boolean changed = isChanged();
        findViewById(R.id.host_profile_save).setEnabled(changed);
        int foot = changed ? View.VISIBLE : View.GONE;
        findViewById(R.id.host_profile_save).setVisibility(foot);
        findViewById(R.id.host_profile_status).setVisibility(foot);
        ((TextView) findViewById(R.id.host_profile_status)).setText(mode != Mode.PC ?
                (changed ? R.string.layers_unsaved_context : R.string.layers_saved_context) : changed ?
                R.string.settings_profile_unsaved_context : R.string.settings_profile_saved_context);
    }

    PreferenceConfiguration effective() {
        PreferenceConfiguration config = baseConfig();
        applyWithScreen(overrides, config, overrides.pacing != null ? overrides.pacing : below.values.pacing);
        config.automaticBitrate &= overrides.bitrate == null;
        config.limitBitrateToCodec();
        return config;
    }

    @Override
    protected void onSaveInstanceState(Bundle state) {
        super.onSaveInstanceState(state);
        if (overrides != null) state.putString("draft", overrides.serialize());
        state.putBoolean(STATE_DETAILS_OPEN, detailsOpen);
        state.putBoolean(STATE_MORE_VIDEO, moreVideo);
        state.putBoolean(STATE_CLEAR_REMAPS, clearRemaps);
        state.putString(STATE_REMAPS_BEFORE, remapsBefore);
        frontendExporter.saveState(state);
        if (editorDialog != null && editorDialog.isShowing()) {
            state.putString("editor_key", editorKey);
            state.putBundle("editor_state", editorDialog.onSaveInstanceState());
        }
    }

    public static class SettingsFragment extends PreferenceFragment {
        HostStreamSettings activity;
        private PreferenceCategory connection;
        private PreferenceCategory host;
        private PreferenceCategory video;
        private FoldPreference scope;
        private FoldPreference more;
        private final Map<String, HostStreamRow> advanced = new LinkedHashMap<>();
        /** The row a link opened this page for: it shows even while it does nothing. */
        private String opened;

        // Like the main settings screen, keep folded rows available to summary and capability updates.
        @Override
        public Preference findPreference(CharSequence key) {
            Preference visible = super.findPreference(key);
            return visible != null ? visible : advanced.get(key.toString());
        }

        HostStreamRow setting(String key) {
            return (HostStreamRow) findPreference(key);
        }

        @Override
        public void onActivityCreated(Bundle state) {
            super.onActivityCreated(state);
            activity = (HostStreamSettings) getActivity();
            String focus = state == null ? activity.getIntent().getStringExtra(EXTRA_FOCUS_KEY) : null;
            buildPreferenceScreen();
            if (focus != null && advanced.containsKey(focus)) {
                activity.moreVideo = true;
                opened = focus;
                placeVideoRows();
            }
            View root = getView();
            ListView list = root == null ? null : root.findViewById(android.R.id.list);
            if (list != null) list.post(() -> {
                int position = StreamSettings.RootFragment.positionOf(list, focus);
                if (position >= 0) list.setSelection(position);
                else if (state == null && !list.isInTouchMode()) {
                    // Start a remote on a setting. One Up still reaches the scope explanation.
                    int first = StreamSettings.RootFragment.positionOf(list,
                            activity.mode == Mode.GAME ? "preset" : "resolution");
                    View row = list.getChildAt(first - list.getFirstVisiblePosition());
                    if (first >= 0) list.setSelectionFromTop(first, row == null ? 0 : row.getTop());
                }
                if (!list.isInTouchMode() && !list.hasFocus()) list.requestFocus();
            });
        }

        void rebuildForCapabilities() {
            if (activity == null) return;
            View root = getView();
            ListView list = root != null && root.findViewById(android.R.id.list) instanceof ListView
                    ? (ListView) root.findViewById(android.R.id.list) : null;
            int firstVisible = list == null ? -1 : list.getFirstVisiblePosition();
            int topOffset = firstVisible >= 0 && list.getChildCount() > 0
                    ? list.getChildAt(0).getTop() - list.getPaddingTop() : 0;
            String topKey = preferenceKeyAt(list, firstVisible);
            int selectedPos = list == null ? ListView.INVALID_POSITION : list.getSelectedItemPosition();
            String focusedKey = preferenceKeyAt(list, selectedPos);
            boolean hadFocus = list != null && list.hasFocus();

            buildPreferenceScreen();

            View rebuiltRoot = getView();
            ListView rebuiltList = rebuiltRoot != null && rebuiltRoot.findViewById(android.R.id.list) instanceof ListView
                    ? (ListView) rebuiltRoot.findViewById(android.R.id.list) : null;
            if (rebuiltList != null) {
                rebuiltList.post(() -> restoreListState(rebuiltList, topKey, firstVisible, topOffset, focusedKey, hadFocus));
            }
        }

        private static String preferenceKeyAt(ListView list, int position) {
            if (list == null || list.getAdapter() == null || position < 0 || position >= list.getAdapter().getCount()) {
                return null;
            }
            Object item = list.getAdapter().getItem(position);
            return item instanceof Preference ? ((Preference) item).getKey() : null;
        }

        private static void restoreListState(ListView list, String topKey, int fallbackPos, int topOffset,
                                             String focusedKey, boolean hadFocus) {
            if (list.getAdapter() == null || list.getAdapter().getCount() == 0) return;
            int anchor = topKey != null ? StreamSettings.RootFragment.positionOf(list, topKey) : -1;
            if (anchor < 0 && fallbackPos >= 0) {
                anchor = Math.min(fallbackPos, list.getAdapter().getCount() - 1);
            }
            if (anchor >= 0) {
                list.setSelectionFromTop(anchor, topOffset);
            }
            int focusPos = focusedKey != null ? StreamSettings.RootFragment.positionOf(list, focusedKey) : -1;
            if (focusPos >= 0 && !list.isInTouchMode()) {
                list.setSelection(focusPos);
            }
            if (hadFocus && !list.isInTouchMode() && !list.hasFocus()) {
                list.requestFocus();
            }
        }

        private void buildPreferenceScreen() {
            PreferenceScreen screen = getPreferenceManager().createPreferenceScreen(activity);
            setPreferenceScreen(screen);
            connection = null;
            host = null;
            advanced.clear();
            scope = new FoldPreference(activity, null) {
                @Override
                protected void onBindView(View view) {
                    super.onBindView(view);
                    String action = getString(isExpanded() ? R.string.settings_hide_details : R.string.settings_show_details);
                    view.setContentDescription(getTitle() + ", " + action + "\n" + getSummary());
                }
            };
            scope.setKey("scope");
            scope.setLayoutResource(R.layout.settings_host_fold);
            scope.setOnPreferenceClickListener(row -> {
                activity.detailsOpen = !activity.detailsOpen;
                renderScope();
                return true;
            });
            screen.addPreference(scope);
            video = category(screen, R.string.settings_section_video);
            if (activity.mode == Mode.GAME) {
                row(video, "preset", R.string.game_preset_title, this::showPreset);
            }
            row(video, "resolution", R.string.title_resolution_list, this::showResolution);
            row(video, "refresh", R.string.title_fps_list, this::showRefresh);
            row(video, "bitrate", R.string.title_seekbar_bitrate, () -> showNumber("bitrate", R.string.host_profile_bitrate));
            row(video, "hdr", R.string.title_enable_hdr, () -> showSwitch("hdr", R.string.title_enable_hdr));

            more = new FoldPreference(activity, null);
            more.setKey(STATE_MORE_VIDEO);
            more.setLayoutResource(R.layout.settings_host_fold);
            more.setOnPreferenceClickListener(row -> {
                activity.moreVideo = !activity.moreVideo;
                placeVideoRows();
                return true;
            });
            video.addPreference(more);
            int start = video.getPreferenceCount();
            row(video, "codec", R.string.title_video_format, this::showCodec);
            row(video, "upscaling", R.string.title_upscaling, this::showUpscaling);
            row(video, "sharpness", R.string.title_upscaling_sharpness, this::showSharpness);
            if (HdrPolicy.offersHdr10(activity, activity.getWindowManager().getDefaultDisplay())) {
                row(video, "hdr_format", R.string.title_hdr_format, this::showHdrFormat);
            }
            if (DisplayFrameRatePolicy.vrrOffered(activity)) {
                row(video, "vrr", R.string.title_vrr, this::showVrr);
            }
            row(video, "pacing", R.string.title_frame_pacing, this::showPacing);
            row(video, "yuv444", R.string.title_sharp_color, () -> showSwitch("yuv444", R.string.title_sharp_color));
            row(video, "full_range", R.string.title_full_range, () -> showSwitch("full_range", R.string.title_full_range));
            row(video, "frame_generation", R.string.title_frame_generation, this::showFrameGeneration);
            row(video, "vulkan_render", R.string.title_vulkan_render, () -> showSwitch("vulkan_render", R.string.title_vulkan_render));
            if (activity.showsEnhancement(HostCapabilities.RTX_HDR)) {
                row(video, "rtx_hdr", R.string.title_rtx_hdr, () -> showEnhancement(HostStreamProfile.Field.RTX_HDR, R.string.title_rtx_hdr));
            }
            if (activity.showsEnhancement(HostCapabilities.RTX_VIDEO)) {
                row(video, "rtx_video", R.string.title_rtx_video, () -> showEnhancement(HostStreamProfile.Field.RTX_VIDEO, R.string.title_rtx_video));
            }
            boolean pc = activity.mode == Mode.PC;
            int reset = R.string.settings_reset_overrides;
            row(video, "reset", reset, () -> UiHelper.showDialog(activity,
                    new NavigationDialogBuilder(activity).startOnCancel().setTitle(reset)
                            .setMessage(pc ? R.string.settings_profile_reset_message : R.string.layers_reset_message)
                            .setPositiveButton(reset, (dialog, which) -> {
                                activity.clearRemaps |= activity.remaps()
                                        || ControllerMapLayers.mayReturn(activity, activity.mapScope());
                                activity.overrides = new HostStreamProfile();
                                updateSummaries();
                            }).setNegativeButton(android.R.string.cancel, null).create()));

            for (int i = start; i < video.getPreferenceCount(); i++) {
                HostStreamRow row = (HostStreamRow) video.getPreference(i);
                advanced.put(row.getKey(), row);
            }

            // Keep Reset directly below the scope explanation when the draft has changes.
            advanced.get("reset").setOrder(-1);
            if (pc) connection = category(screen, R.string.pc_settings_connection);
            boolean displayModes = pc && HostStreamProfileSummary.gate(activity, HostCapabilities.Feature.HOST_DISPLAY_MODES).isVisible();
            boolean virtualDisplay = activity.mode != Mode.PROFILE
                    && HostStreamProfileSummary.gate(activity, HostCapabilities.Feature.VIRTUAL_DISPLAY).isVisible();
            boolean displayScale = activity.mode != Mode.PROFILE
                    && HostStreamProfileSummary.gate(activity, HostCapabilities.Feature.DISPLAY_SCALE).isVisible();
            if (displayModes || virtualDisplay || displayScale) {
                PreferenceCategory display = category(screen, R.string.pc_settings_display);
                if (displayModes) {
                    row(display, "host_display", R.string.host_display_menu, this::showDisplay);
                }
                if (virtualDisplay) {
                    if (!(displayModes && HostStreamProfileSummary.gate(activity, HostCapabilities.Feature.HOST_DISPLAY_MODES).isEnabled())) {
                        row(display, "virtual", R.string.title_virtual_display, () -> showSwitch("virtual", R.string.title_virtual_display));
                    }
                    row(display, "scale", R.string.title_virtual_display_scale, () -> showNumber("scale", R.string.host_profile_scale));
                }
                if (displayScale) {
                    row(display, "dpi", R.string.title_virtual_display_dpi, this::showDisplayScale);
                }
            }
            PreferenceCategory audio = category(screen, R.string.settings_section_audio);
            row(audio, "host_audio", R.string.title_checkbox_host_audio,
                    () -> showSwitch("host_audio", R.string.title_checkbox_host_audio));
            row(audio, "mute_audio", R.string.title_checkbox_mute_audio,
                    () -> showSwitch("mute_audio", R.string.title_checkbox_mute_audio));
            PreferenceCategory controller = category(screen, R.string.settings_section_controller);
            row(controller, CONTROLLER_ROW, R.string.title_list_emulated_controller, this::showEmulatedController);
            if (activity.global.usbForwarding && activity.getPackageManager()
                    .hasSystemFeature(android.content.pm.PackageManager.FEATURE_USB_HOST)) {
                row(controller, "usb_auto_forwarding", R.string.title_usb_auto_forwarding,
                        () -> showSwitch("usb_auto_forwarding", R.string.title_usb_auto_forwarding));
            }
            if (activity.mapScope() != null) {
                row(controller, "controller_buttons", R.string.controller_mapping_title, activity::showRemaps);
            }
            if (pc) {
                host = category(screen, R.string.pc_settings_host);
                showActions();
            }
            updateSummaries();
        }

        /** The whole sentence unfolds the explanation. Both scroll with the list, even at large text sizes. */
        private void renderScope() {
            if (activity.mode == Mode.PROFILE) {
                int count = activity.overrides.count();
                scope.setTitle(count == 0 ? getString(R.string.settings_using_main)
                        : getResources().getQuantityString(R.plurals.profiles_values_count, count, count));
            } else {
                scope.setTitle(activity.mode == Mode.PC ? R.string.settings_scope_pc : R.string.settings_scope_game);
            }
            scope.setExpanded(activity.detailsOpen);
            scope.setSummary(getString(R.string.settings_only_changes) + (activity.detailsOpen
                    ? "\n\n" + getString(R.string.profiles_order_no_mobile) + "\n\n"
                    + getString(activity.mode == Mode.PC ? R.string.host_profile_footer : R.string.layers_footer) : ""));
        }

        /** Only values from main settings fold away. A profile, a PC and this draft all stay visible. */
        private void placeVideoRows() {
            int hidden = 0;
            boolean foldColor = setting("yuv444").followsMain() && setting("full_range").followsMain();
            boolean foldUpscaling = setting("upscaling").followsMain() && setting("sharpness").followsMain();
            PreferenceConfiguration config = activity.effective();
            for (HostStreamRow row : advanced.values()) {
                // As in the main settings, a row that does nothing leaves unless a value was chosen for it.
                if (row.followsMain() && !row.getKey().equals(opened)
                        && !HostStreamProfileSummary.applies(activity, config, row.getKey())) {
                    video.removePreference(row);
                    continue;
                }
                boolean optional;
                switch (row.getKey()) {
                    case "yuv444": case "full_range": optional = foldColor; break;
                    case "upscaling": case "sharpness": optional = foldUpscaling; break;
                    case "reset": optional = !row.isEnabled(); break;
                    default: optional = row.followsMain(); break;
                }
                if (optional && !"reset".equals(row.getKey())) hidden++;
                if (!optional || (activity.moreVideo && !"reset".equals(row.getKey()))) video.addPreference(row);
                else video.removePreference(row);
            }
            if (hidden == 0) {
                video.removePreference(more);
            } else {
                more.setExpanded(activity.moreVideo);
                more.setTitle(activity.moreVideo ? getString(R.string.settings_fewer, video.getTitle())
                        : getString(R.string.settings_more_count, video.getTitle(), hidden));
                video.addPreference(more);
            }
        }

        private PreferenceCategory category(PreferenceScreen screen, int title) {
            PreferenceCategory category = new PreferenceCategory(activity);
            category.setTitle(title);
            category.setLayoutResource(R.layout.settings_category);
            screen.addPreference(category);
            return category;
        }

        Preference row(PreferenceCategory category, String key, int title, Runnable onClick) {
            Preference preference = new HostStreamRow(activity, category.getTitle());
            preference.setKey(key);
            preference.setTitle(title);
            preference.setOnPreferenceClickListener(pref -> {
                onClick.run();
                return true;
            });
            category.addPreference(preference);
            return preference;
        }

        void showActions() {
            HostStreamProfileSummary.showActions(this, activity, connection, host);
        }

        void updateSummaries() {
            HostStreamProfileSummary.updateSummaries(this, activity);
            renderScope();
            placeVideoRows();
        }

        void showEditor(String key, AlertDialog dialog) {
            activity.editorKey = key;
            activity.editorDialog = dialog;
            UiHelper.showDialog(activity, dialog);
            if (key.equals(activity.restoredEditorKey) && activity.restoredEditor != null) {
                // A folded phone may have a different set of screen sizes or rates. These two lists
                // apply each tap immediately to the draft, so a saved row index must not replace it.
                if (!"resolution".equals(key) && !"refresh".equals(key)) {
                    dialog.onRestoreInstanceState(activity.restoredEditor);
                }
                activity.restoredEditor = null;
                activity.restoredEditorKey = null;
            }
        }

        @Override
        public void onResume() {
            super.onResume();
            // The remaps' own page saves at once.
            if (activity.mapScope() != null) updateSummaries();
            String key = activity.restoredEditorKey;
            if (key == null) return;
            switch (key) {
                case "display": showDisplay(); break;
                case "resolution": showResolution(); break;
                case "sharpness": showSharpness(); break;
                case "resolution_custom": HostStreamSettingDialogs.showCustomResolution(this, activity); break;
                case "refresh": showRefresh(); break;
                case "refresh_custom": showNumber(key, R.string.host_profile_refresh); break;
                case "bitrate": showNumber(key, R.string.host_profile_bitrate); break;
                case "scale": showNumber(key, R.string.host_profile_scale); break;
                case "wake_macs": showWakeMacs(); break;
                default: activity.restoredEditorKey = null; break;
            }
        }

        private void showSwitch(String key, int title) { HostStreamSettingDialogs.showSwitch(this, activity, key, title); }
        private void showVrr() { HostStreamSettingDialogs.showVrr(this, activity); }
        private void showPreset() { HostStreamSettingDialogs.showPreset(this, activity); }
        private void showPacing() { HostStreamSettingDialogs.showPacing(this, activity); }
        private void showEnhancement(HostStreamProfile.Field field, int title) { HostStreamSettingDialogs.showEnhancement(this, activity, field, title); }
        private void showEmulatedController() { HostStreamSettingDialogs.showEmulatedController(this, activity); }
        private void showDisplayScale() { HostStreamSettingDialogs.showDisplayScale(this, activity); }
        private void showCodec() { HostStreamSettingDialogs.showCodec(this, activity); }
        private void showHdrFormat() { HostStreamSettingDialogs.showHdrFormat(this, activity); }
        private void showFrameGeneration() { HostStreamSettingDialogs.showFrameGeneration(this, activity); }
        private void showUpscaling() { HostStreamSettingDialogs.showUpscaling(this, activity); }
        private void showDisplay() { HostStreamSettingDialogs.showDisplay(this, activity); }
        private void showSharpness() { HostStreamSettingDialogs.showSharpness(this, activity); }
        private void showRefresh() { HostStreamSettingDialogs.showRefresh(this, activity); }
        private void showResolution() { HostStreamSettingDialogs.showResolution(this, activity); }
        private void showNumber(String key, int title) { HostStreamSettingDialogs.showNumber(this, activity, key, title); }
        void showWakeMacs() { HostStreamSettingDialogs.showWakeMacs(this, activity); }

        @Override
        public View onCreateView(LayoutInflater inflater, ViewGroup container, Bundle state) {
            View view = super.onCreateView(inflater, container, state);
            ListView list = GroupedListView.adoptPage(view);
            // The first group has no heading that would keep it from the page's.
            list.setPadding(0, getResources().getDimensionPixelSize(R.dimen.settings_first_gap), 0, list.getPaddingBottom());
            list.setNextFocusUpId(R.id.host_profile_back);
            list.setNextFocusDownId(R.id.host_profile_save);
            // A remote need not cross every row to save one change. The opposite direction returns to the list.
            View save = getActivity().findViewById(R.id.host_profile_save);
            if (getResources().getConfiguration().getLayoutDirection() == View.LAYOUT_DIRECTION_RTL) {
                list.setNextFocusLeftId(R.id.host_profile_save);
                save.setNextFocusRightId(android.R.id.list);
            } else {
                list.setNextFocusRightId(R.id.host_profile_save);
                save.setNextFocusLeftId(android.R.id.list);
            }
            return view;
        }
    }
}

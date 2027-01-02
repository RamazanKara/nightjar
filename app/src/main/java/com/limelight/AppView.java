package com.limelight;

import java.io.IOException;
import java.io.StringReader;
import java.util.HashSet;
import java.util.List;
import java.util.Set;

import com.limelight.computers.ComputerManagerListener;
import com.limelight.computers.ComputerManagerService;
import com.limelight.computers.GameAction;
import com.limelight.computers.RelaySender;
import com.limelight.console.HomeView;
import com.limelight.console.PluginViews;
import com.limelight.console.HomeWake;
import com.limelight.console.HostWaker;
import com.limelight.grid.AppGridAdapter;
import com.limelight.nativeapi.HiddenStore;
import com.limelight.nativeapi.KnownCapabilities;
import com.limelight.nativeapi.NativeCapabilities;
import com.limelight.nvstream.AutoRateCheck;
import com.limelight.nvstream.http.ComputerDetails;
import com.limelight.nvstream.http.HostCapabilities;
import com.limelight.nvstream.http.NvApp;
import com.limelight.nvstream.http.NvHTTP;
import com.limelight.nvstream.http.PairingManager;
import com.limelight.nvstream.wol.WakeOnLanSender;
import com.limelight.preferences.PreferenceConfiguration;
import com.limelight.ui.AdapterFragment;
import com.limelight.ui.AdapterFragmentCallbacks;
import com.limelight.ui.GlassForm;
import com.limelight.ui.RateCheckPage;
import com.limelight.utils.Dialog;
import com.limelight.utils.FrontendSync;
import com.limelight.utils.LaunchSource;
import com.limelight.utils.ServerHelper;
import com.limelight.utils.ShortcutHelper;
import com.limelight.utils.UiHelper;

import androidx.activity.OnBackPressedCallback;
import android.app.Service;
import android.content.ComponentName;
import android.content.Intent;
import android.content.ServiceConnection;
import android.content.res.Configuration;
import android.os.Build;
import android.os.Bundle;
import android.os.Handler;
import android.os.IBinder;
import android.os.Looper;
import android.view.View;
import android.widget.AbsListView;
import android.widget.Toast;

import org.xmlpull.v1.XmlPullParserException;

/**
 * Per-host game library activity displaying paired PC apps, search, running-game controls,
 * and cached box art.
 */
public class AppView extends RateCheckPage implements AdapterFragmentCallbacks {
    final AppViewChrome viewChrome = new AppViewChrome(this);
    private final AppViewMenu viewMenu = new AppViewMenu(this);
    final com.limelight.console.PictureSheet pictures = new com.limelight.console.PictureSheet(this,
            new com.limelight.console.PictureSheet.Screen() {
                @Override public ComputerDetails host(String uuid) { return computer; }
                @Override public String uniqueId() { return managerBinder == null ? null : managerBinder.getUniqueId(); }
                @Override public void onPictureChanged() {
                    if (appGridAdapter != null) appGridAdapter.notifyDataSetChanged();
                }
            });

    AppGridAdapter appGridAdapter;
    boolean enterPlayed;
    String uuidString;
    ShortcutHelper shortcutHelper;

    volatile ComputerDetails computer;
    volatile ComputerManagerService.ApplistPoller poller;
    private final Object pollerLock = new Object();
    private final Handler mainHandler = new Handler(Looper.getMainLooper());
    private static final long REFRESH_TIMEOUT_MS = 15_000L;
    private final Runnable refreshTimeout = this::onRefreshTimeout;
    private final HomeWake wake = new HomeWake(this, mainHandler, this::wakeTarget,
            new RelaySender(this, this::sendWake), this::refreshLibrary);

    private ComputerDetails wakeTarget(String uuid) {
        if (!inForeground || isFinishing() || isDestroyed() || managerBinder == null
                || !uuidString.equals(uuid)) return null;
        ComputerDetails current = managerBinder.getComputer(uuid);
        if (current == null || !uuid.equals(current.uuid) || current.serverCert == null
                || current.pairState != null && current.pairState != PairingManager.PairState.PAIRED
                || computer == null || !current.serverCert.equals(computer.serverCert)) return null;
        return current;
    }

    protected void sendWake(ComputerDetails pc) throws IOException {
        WakeOnLanSender.sendWolPacket(this, pc);
    }

    boolean canWake() {
        ComputerDetails pc = computer;
        return managerBinder != null && pc != null && pc.state == ComputerDetails.State.OFFLINE
                && uuidString.equals(pc.uuid) && pc.serverCert != null
                && (pc.pairState == null || pc.pairState == PairingManager.PairState.PAIRED)
                && HostWaker.canWake(this, pc);
    }

    void wakePc() {
        if (inForeground && (!canWake() || !wake.wake(uuidString))) refreshLibrary();
    }

    private void armRefreshTimeout() {
        mainHandler.removeCallbacks(refreshTimeout);
        if (inForeground && loadingApps) mainHandler.postDelayed(refreshTimeout, REFRESH_TIMEOUT_MS);
    }

    private void onRefreshTimeout() {
        if (loadingApps && inForeground && !isFinishing() && !isDestroyed()) {
            showAppListStatus(computer != null && computer.state == ComputerDetails.State.OFFLINE
                    ? R.string.library_offline : computer != null && !computer.hasPermission(ComputerDetails.PERMISSION_LIST)
                    ? R.string.applist_permission_required : R.string.applist_load_failed);
        }
    }

    void pollLibraryNow() {
        pollLibraryIfReady();
    }
    String searchQuery = "";
    boolean loadingApps = true;
    int libraryStatus;
    private boolean runningPolling;
    private int pollingGeneration;
    volatile String lastRawApplist;
    boolean lastAppListEmpty;
    // The host reports a running game, possibly by its UUID alone (Apollo's input-only mode).
    volatile boolean hostRunningGame;
    volatile boolean suspendGridUpdates;
    volatile boolean inForeground;
    boolean showHiddenApps;
    HashSet<Integer> hiddenAppIds = new HashSet<>();
    /** What {@link #hiddenAppIds} was when last read from or written to the list. */
    private HashSet<Integer> savedHiddenAppIds = new HashSet<>();

    public final static String HIDDEN_APPS_PREF_FILENAME = "HiddenApps";

    public final static String NAME_EXTRA = "Name";
    public final static String UUID_EXTRA = "UUID";
    public final static String NEW_PAIR_EXTRA = "NewPair";
    public final static String SHOW_HIDDEN_APPS_EXTRA = "ShowHiddenApps";

    volatile ComputerManagerService.ComputerManagerBinder managerBinder;
    private final com.limelight.computers.UsbQuestions usbQuestions = com.limelight.computers.UsbQuestions.on(this,
            new com.limelight.computers.UsbQuestions.Page() {
                @Override public ComputerManagerService.ComputerManagerBinder binder() { return managerBinder; }
                @Override public String pc() { return uuidString; }
            }, this::followFormSoon);
    private boolean managerServiceBound;
    /** This PC was just paired: a TV asks once whether its channel may go on the home screen. */
    private boolean newPair;
    private volatile Thread serviceWaitThread;
    private final ServiceConnection serviceConnection = new ServiceConnection() {
        public void onServiceConnected(ComponentName className, IBinder binder) {
            // No binder (as under Robolectric) leaves nothing to wait for.
            if (!(binder instanceof ComputerManagerService.ComputerManagerBinder)) return;
            final ComputerManagerService.ComputerManagerBinder localBinder =
                    ((ComputerManagerService.ComputerManagerBinder)binder);
            com.limelight.console.HostFeed.invalidateRecentStreams(localBinder);

            // Wait in a separate thread to avoid stalling the UI
            serviceWaitThread = new Thread() {
                @Override
                public void run() {
                    // Wait for the binder to be ready
                    if (!localBinder.waitForReady() || serviceWaitThread != this || isFinishing() || isDestroyed()) {
                        return;
                    }

                    // Get the computer object
                    ComputerDetails found = localBinder.getComputer(uuidString);
                    if (serviceWaitThread != this) return;
                    if (found == null || !uuidString.equalsIgnoreCase(found.uuid)) {
                        runOnUiThread(() -> {
                            if (serviceWaitThread == this) finish();
                        });
                        return;
                    }
                    ComputerDetails pc = new ComputerDetails(found);

                    // Add a launcher shortcut for this PC (forced, since this is user interaction)
                    if (localBinder.isPersistent()) {
                        shortcutHelper.createAppViewShortcut(pc, true, takeNewPair());
                        shortcutHelper.reportComputerShortcutUsed(pc);
                    }

                    final AppGridAdapter adapter;
                    try {
                        adapter = new AppGridAdapter(launcherContext(),
                                pc, localBinder.getUniqueId(),
                                showHiddenApps);
                    } catch (Exception e) {
                        e.printStackTrace();
                        runOnUiThread(() -> {
                            if (serviceWaitThread == this) showAppListStatus(R.string.applist_load_failed);
                        });
                        return;
                    }

                    runOnUiThread(() -> {
                        if (!managerServiceBound || serviceWaitThread != this || isFinishing() || isDestroyed()) {
                            adapter.destroy();
                            return;
                        }
                        if (appGridAdapter != null) appGridAdapter.destroy();
                        computer = pc;
                        lastRawApplist = null;
                        lastAppListEmpty = false;
                        appGridAdapter = adapter;
                        appGridAdapter.updateHiddenApps(hiddenAppIds, true);
                        appGridAdapter.setSearchQuery(searchQuery);
                        managerBinder = localBinder;
                        viewChrome.showPcState(pc.state == ComputerDetails.State.ONLINE);
                        viewChrome.updateWorkTab();
                        applyLibrarySort();
                        populateAppGridWithCache();
                        startComputerUpdates();
                        if (!inForeground) {
                            appGridAdapter.cancelQueuedOperations();
                        }

                        // Despite my best efforts to catch all conditions that could
                        // cause the activity to be destroyed when we try to commit
                        // I haven't been able to, so we have this try-catch block.
                        try {
                            getFragmentManager().beginTransaction()
                                    .replace(R.id.appFragmentContainer, new AdapterFragment())
                                    .commitAllowingStateLoss();
                        } catch (IllegalStateException e) {
                            e.printStackTrace();
                        }
                    });
                }
            };
            serviceWaitThread.start();
        }

        public void onServiceDisconnected(ComponentName className) {
            if (serviceWaitThread != null) serviceWaitThread.interrupt();
            serviceWaitThread = null;
            managerBinder = null;
            wake.cancel();
            viewChrome.updateWorkTab();
            viewChrome.showPcState(false);
            runningPolling = false;
            pollingGeneration++;
            stopAndClearPoller();
            showAppListStatus(R.string.applist_load_failed);
        }
    };

    // A Nightjar layout, or an Artemis keyboard layout and/or Custom Keys file, for the game the menu was opened on.
    // Kept across recreation while the picker is open.
    private String controlsProfile, controlsGame;
    private final androidx.activity.result.ActivityResultLauncher<String[]> controlsPicker = registerForActivityResult(
            new androidx.activity.result.contract.ActivityResultContracts.OpenMultipleDocuments(), this::importControls);

    @Override
    public void onConfigurationChanged(Configuration newConfig) {
        super.onConfigurationChanged(newConfig);
        if (recreatingForForm()) return;

        // If appGridAdapter is initialized, let it know about the configuration change.
        // If not, it will pick it up when it initializes.
        if (appGridAdapter != null) {
            // Update the app grid adapter to create grid items with the correct layout
            appGridAdapter.updateLayout(launcherContext());

            UiHelper.notifyNewRootView(this);
        }
    }

    private void stopAndClearPoller() {
        ComputerManagerService.ApplistPoller oldPoller;
        synchronized (pollerLock) {
            oldPoller = poller;
            poller = null;
        }
        if (oldPoller != null) oldPoller.stop();
    }

    void pollLibraryIfReady() {
        ComputerManagerService.ApplistPoller current;
        synchronized (pollerLock) {
            current = poller;
        }
        if (current != null && !current.needsRestart()) {
            current.pollNow();
        }
    }

    private void startComputerUpdates() {
        // Don't start polling if we're not bound or in the foreground
        if (managerBinder == null || !inForeground || runningPolling) {
            return;
        }

        runningPolling = true;
        final int generation = ++pollingGeneration;
        managerBinder.startPolling(new ComputerManagerListener() {
            @Override
            public void notifyAppListUpdated(ComputerDetails details, boolean success) {
                applyUpdate(details, true, success);
            }

            @Override
            public void notifyComputerUpdated(final ComputerDetails details) {
                applyUpdate(details, false, true);
            }

            private void applyUpdate(ComputerDetails incoming, boolean appListReply, boolean success) {
                // Fast-path skip on polling thread; re-checked authoritatively on the UI thread.
                if (!inForeground || isFinishing() || isDestroyed()) {
                    return;
                }

                // Don't care about other computers
                if (!uuidString.equalsIgnoreCase(incoming.uuid)) {
                    return;
                }

                final ComputerDetails details = new ComputerDetails(incoming);
                final String rawAppList = success ? details.rawAppList : null;
                final String knownRaw = lastRawApplist;
                List<NvApp> parsedApps = null;
                Exception parseError = null;
                if (rawAppList != null && !rawAppList.equals(knownRaw)) {
                    try {
                        parsedApps = NvHTTP.getAppListByReader(new StringReader(rawAppList), details.caps);
                    } catch (XmlPullParserException | IOException e) {
                        parseError = e;
                    }
                }
                final List<NvApp> readyApps = parsedApps;
                final Exception readyParseError = parseError;

                runOnUiThread(() -> {
                    if (generation != pollingGeneration || !inForeground
                            || isFinishing() || isDestroyed()) {
                        return;
                    }
                    // A sheet holds the grid still, but a change to the games it names invalidates its actions.
                    if (suspendGridUpdates && !viewMenu.invalidateIfChanged(details, readyApps)) return;

                    // Refresh our live computer snapshot (address, ports, state, caps, running game) before
                    // handling state transitions so launches, cover art, and applist polling never stay stale.
                    ComputerDetails previous = computer;
                    boolean endpointChanged = com.limelight.nativeapi.HostEndpoint.endpointChanged(previous, details);
                    boolean becameOnline = previous != null && previous.state != ComputerDetails.State.ONLINE
                            && details.state == ComputerDetails.State.ONLINE;
                    ComputerDetails updated = new ComputerDetails(details);
                    if (updated.rawAppList == null && previous != null) {
                        updated.rawAppList = previous.rawAppList;
                    }
                    computer = updated;
                    rateTargetReady();
                    viewChrome.showPcState(details.state == ComputerDetails.State.ONLINE);
                    viewChrome.updateWorkTab();
                    AppGridAdapter adapter = appGridAdapter;
                    if (adapter != null) {
                        adapter.updateComputer(updated);
                    }
                    ComputerManagerService.ComputerManagerBinder binder = managerBinder;
                    if (runningPolling && binder != null && details.state == ComputerDetails.State.ONLINE
                            && details.pairState == PairingManager.PairState.PAIRED
                            && details.hasPermission(ComputerDetails.PERMISSION_LIST)) {
                        ComputerManagerService.ApplistPoller oldPoller = null;
                        synchronized (pollerLock) {
                            if (runningPolling && (poller == null || endpointChanged || becameOnline
                                    || previous != null && !previous.hasPermission(ComputerDetails.PERMISSION_LIST)
                                    || poller.needsRestart())) {
                                oldPoller = poller;
                                poller = binder.createAppListPoller(updated);
                                poller.start();
                            }
                        }
                        if (oldPoller != null) oldPoller.stop();
                    }

                    if (details.state == ComputerDetails.State.OFFLINE) {
                        showAppListStatus(R.string.library_offline);
                        return;
                    }

                    if (details.accessEnded()) {
                        stopAndClearPoller();
                        showAppListStatus(R.string.device_access_ended);
                        return;
                    }

                    // Close immediately if the PC is no longer paired
                    if (details.state == ComputerDetails.State.ONLINE && details.pairState != PairingManager.PairState.PAIRED) {
                        // Disable shortcuts referencing this PC for now
                        shortcutHelper.disableComputerShortcut(details,
                                getResources().getString(R.string.scut_not_paired));

                        // Display a toast to the user and quit the activity
                        Toast.makeText(AppView.this, getString(R.string.library_unpaired, details.displayName()),
                                Toast.LENGTH_LONG).show();
                        finish();
                        return;
                    }

                    if (!details.hasPermission(ComputerDetails.PERMISSION_LIST)) {
                        stopAndClearPoller();
                        showAppListStatus(R.string.applist_permission_required);
                        return;
                    } else if (appListReply && (!success || rawAppList == null)) {
                        showAppListStatus(R.string.applist_load_failed);
                        return;
                    } else if (details.state == ComputerDetails.State.ONLINE) {
                        if (libraryStatus == R.string.library_offline || libraryStatus == R.string.applist_permission_required
                                || libraryStatus == R.string.device_access_ended) {
                            // With no saved games the returning PC still owes us an app list.
                            if (lastRawApplist == null) loadAppsBlocking();
                            else showAppListStatus(lastAppListEmpty
                                    ? (details.isJoinOnlyGuest() ? R.string.library_nobody_playing : R.string.library_no_apps) : 0);
                        }
                    }

                    // App list is the same or empty
                    if (rawAppList == null || rawAppList.equals(lastRawApplist)) {
                        // UUID changes and hidden/search-filtered apps also need their running state updated.
                        hostRunningGame = details.hasRunningGame();
                        updateUiWithServerinfo(details);
                        if ((loadingApps || appListReply) && rawAppList != null) {
                            showAppListStatus(lastAppListEmpty
                                    ? (details.isJoinOnlyGuest() ? R.string.library_nobody_playing : R.string.library_no_apps) : 0);
                        }
                        return;
                    }

                    hostRunningGame = details.hasRunningGame();
                    if (readyParseError != null) {
                        readyParseError.printStackTrace();
                        showAppListStatus(R.string.applist_load_failed);
                        return;
                    }
                    List<NvApp> apps = readyApps;
                    if (apps == null) {
                        try {
                            apps = NvHTTP.getAppListByReader(new StringReader(rawAppList), details.caps);
                        } catch (XmlPullParserException | IOException e) {
                            e.printStackTrace();
                            showAppListStatus(R.string.applist_load_failed);
                            return;
                        }
                    }
                    lastRawApplist = rawAppList;
                    updateUiWithAppList(apps);
                    updateUiWithServerinfo(details);
                });
            }
        });

        ComputerManagerService.ApplistPoller created;
        synchronized (pollerLock) {
            if (!runningPolling || managerBinder == null || computer == null
                    || !computer.hasPermission(ComputerDetails.PERMISSION_LIST)) return;
            if (poller == null) {
                poller = managerBinder.createAppListPoller(computer);
            }
            created = poller;
        }
        if (created != null) created.start();
    }

    private void stopComputerUpdates() {
        runningPolling = false;
        pollingGeneration++;
        mainHandler.removeCallbacks(refreshTimeout);
        ComputerManagerService.ApplistPoller current;
        synchronized (pollerLock) {
            current = poller;
        }
        if (current != null) {
            current.stop();
        }

        if (managerBinder != null) {
            managerBinder.stopPolling();
        }

        if (appGridAdapter != null) {
            appGridAdapter.cancelQueuedOperations();
        }
    }

    /** Its chrome follows the form: a rotation into another form lays it out again. */
    @Override
    protected boolean followsForm() {
        return true;
    }

    /** An open question about a USB device keeps this screen; it then follows the form. */
    @Override
    protected boolean holdsForm() {
        return usbQuestions.isOpen();
    }

    @Override
    protected void onCreate(Bundle savedInstanceState) {
        super.onCreate(savedInstanceState);

        // Assume we're in the foreground when created to avoid a race
        // between binding to CMS and onResume()
        inForeground = true;

        shortcutHelper = new ShortcutHelper(this);

        UiHelper.setLocale(this);

        setLauncherContent(R.layout.activity_app_view);
        viewChrome.setUpChrome();
        getOnBackPressedDispatcher().addCallback(this, new OnBackPressedCallback(true) {
            @Override public void handleOnBackPressed() { viewChrome.navigateBack(); }
        });

        // Allow floating expanded PiP overlays while browsing apps
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU) {
            setShouldDockBigOverlays(false);
        }

        UiHelper.notifyNewRootView(this);
        viewChrome.setUpAmbience();

        showHiddenApps = savedInstanceState != null ? savedInstanceState.getBoolean("showHiddenApps") :
                getIntent().getBooleanExtra(SHOW_HIDDEN_APPS_EXTRA, false);
        if (savedInstanceState != null) {
            searchQuery = savedInstanceState.getString("libraryQuery", "");
            controlsProfile = savedInstanceState.getString("controlsProfile");
            controlsGame = savedInstanceState.getString("controlsGame");
            viewChrome.restoreSearchState(savedInstanceState);
        }
        newPair = savedInstanceState == null ? getIntent().getBooleanExtra(NEW_PAIR_EXTRA, false)
                : savedInstanceState.getBoolean(NEW_PAIR_EXTRA);
        uuidString = getIntent().getStringExtra(UUID_EXTRA);
        if (uuidString == null || uuidString.isEmpty()) {
            finish();
            return;
        }

        hiddenAppIds.addAll(new HiddenStore.Preferences(this).of(uuidString));
        savedHiddenAppIds = new HashSet<>(hiddenAppIds);

        String computerName = getIntent().getStringExtra(NAME_EXTRA);

        setTitle(computerName);

        bindManager();
    }

    /** Whether to ask for the channel now. The PC service connects again after it was lost, and so does a new screen. */
    @androidx.annotation.VisibleForTesting
    synchronized boolean takeNewPair() {
        boolean ask = newPair;
        newPair = false;
        return ask;
    }

    private void bindManager() {
        managerServiceBound = bindService(new Intent(this, ComputerManagerService.class), serviceConnection,
                Service.BIND_AUTO_CREATE);
        if (!managerServiceBound) showAppListStatus(R.string.applist_load_failed);
        else armRefreshTimeout();
    }

    void updateHiddenApps(boolean hideImmediately) {
        // Only what changed here: the list may have followed a renumber since this screen read it.
        HashSet<Integer> shown = new HashSet<>(savedHiddenAppIds);
        shown.removeAll(hiddenAppIds);
        HashSet<Integer> hidden = new HashSet<>(hiddenAppIds);
        hidden.removeAll(savedHiddenAppIds);
        Set<Integer> now = new HiddenStore.Preferences(this).changed(uuidString, shown, hidden);
        hiddenAppIds.clear();
        hiddenAppIds.addAll(now);
        savedHiddenAppIds = new HashSet<>(now);

        appGridAdapter.updateHiddenApps(hiddenAppIds, hideImmediately);
        updateLibraryState();
        // A hidden game leaves the PC's launcher exports too.
        FrontendSync.appListChanged(this, computer);
    }

    private void populateAppGridWithCache() {
        AppViewReconciler.populateAppGridWithCache(this);
    }

    // Keep navigation and any cached apps usable while the host responds.
    void loadAppsBlocking() {
        loadingApps = true;
        libraryStatus = 0;
        armRefreshTimeout();
        updateLibraryState();
    }

    void showAppListStatus(int message) {
        runOnUiThread(() -> {
            if (!inForeground || isFinishing() || isDestroyed()) return;
            mainHandler.removeCallbacks(refreshTimeout);
            loadingApps = false;
            libraryStatus = message;
            updateLibraryState();
        });
    }

    /**
     * The caption over the grid: a search's matches out of the games it looked through, or the count with hidden games
     * shown. Null when the grid simply shows every game that is not hidden, or shows nothing (the status panel speaks).
     */
    static String librarySummary(android.content.res.Resources res, String query, boolean showHidden, int shown, int searched) {
        if (shown == 0) return null;
        if (!query.trim().isEmpty()) return res.getQuantityString(R.plurals.library_results, searched, shown, searched);
        if (showHidden) return res.getQuantityString(R.plurals.library_showing_hidden, shown, shown);
        return null;
    }

    @Override
    public boolean dispatchTouchEvent(android.view.MotionEvent event) {
        viewChrome.onTouchEvent(event);
        return super.dispatchTouchEvent(event);
    }

    @Override
    public boolean dispatchGenericMotionEvent(android.view.MotionEvent event) {
        viewChrome.onGenericMotionEvent(event);
        return super.dispatchGenericMotionEvent(event);
    }

    @Override
    public boolean dispatchKeyEvent(android.view.KeyEvent event) {
        rateInput();
        if (viewChrome.onKeyEvent(event)) return true;
        return super.dispatchKeyEvent(event);
    }

    void updateLibraryState() {
        viewChrome.updateLibraryState();
    }

    public void openLibrarySearch() {
        viewChrome.openLibrarySearch();
    }

    void refreshLibrary() {
        if (!inForeground || isFinishing() || isDestroyed()) return;
        if (managerBinder == null) {
            if (serviceWaitThread != null) serviceWaitThread.interrupt();
            serviceWaitThread = null;
            if (managerServiceBound) unbindService(serviceConnection);
            loadAppsBlocking();
            bindManager();
            return;
        }
        if (computer == null || !uuidString.equalsIgnoreCase(computer.uuid)) {
            showAppListStatus(R.string.applist_load_failed);
            return;
        }
        if (computer.state == ComputerDetails.State.OFFLINE) {
            managerBinder.invalidateStateForComputer(uuidString);
            showAppListStatus(R.string.library_offline);
            return;
        }
        if (!computer.hasPermission(ComputerDetails.PERMISSION_LIST)) {
            loadAppsBlocking();
            managerBinder.invalidateStateForComputer(uuidString);
            return;
        }
        ComputerManagerService.ApplistPoller current;
        boolean started = false;
        synchronized (pollerLock) {
            ComputerManagerService.ComputerManagerBinder binder = managerBinder;
            // Android's native poller only publishes changed XML. An explicit refresh of a known
            // list needs a fresh first response, including when the same empty list comes back.
            if (binder != null && runningPolling && (poller == null || poller.needsRestart()
                    || lastRawApplist != null && !loadingApps)) {
                if (poller != null) poller.stop();
                poller = binder.createAppListPoller(computer);
                poller.start();
                started = true;
            }
            current = poller;
        }
        if (current == null || current.needsRestart()) {
            showAppListStatus(R.string.applist_load_failed);
            return;
        }
        loadAppsBlocking();
        if (!started) current.pollNow();
    }

    void setShowHiddenApps(boolean show) {
        showHiddenApps = show;
        if (appGridAdapter != null) appGridAdapter.setShowHiddenApps(show);
        updateLibraryState();
    }

    @Override protected void onSaveInstanceState(Bundle state) {
        super.onSaveInstanceState(state);
        state.putBoolean(NEW_PAIR_EXTRA, newPair);
        state.putString("libraryQuery", searchQuery);
        state.putString("controlsProfile", controlsProfile);
        state.putString("controlsGame", controlsGame);
        state.putBoolean("showHiddenApps", showHiddenApps);
        viewChrome.saveSearchState(state);
    }

    @Override
    protected void onDestroy() {
        super.onDestroy();

        mainHandler.removeCallbacks(refreshTimeout);
        stopAndClearPoller();
        Dialog.closeDialogs(AppView.this);
        viewMenu.dismiss();
        viewChrome.onDestroy();
        if (appGridAdapter != null) {
            appGridAdapter.destroy();
        }

        if (serviceWaitThread != null) {
            serviceWaitThread.interrupt();
            serviceWaitThread = null;
        }
        if (managerServiceBound) {
            unbindService(serviceConnection);
            managerServiceBound = false;
        }
        managerBinder = null;
    }

    @Override
    protected void onResume() {
        super.onResume();

        // Display a decoder crash notification if we've returned after a crash
        UiHelper.showDecoderCrashDialog(this);

        inForeground = true;
        armRefreshTimeout();
        viewChrome.onResume();
        if (managerBinder == null && !loadingApps && appGridAdapter != null) {
            showAppListStatus(R.string.applist_load_failed);
        }
        startComputerUpdates();
        com.limelight.console.HostFeed.invalidateRecentStreams(managerBinder);
        if (appGridAdapter != null) appGridAdapter.notifyDataSetChanged();
        // Home may have changed the sort, and read the PC's play times again, while this list was away.
        applyLibrarySort();
        applyLibraryView(com.limelight.grid.LibraryView.read(this));
        updateLibraryState();
    }

    /** The sort chosen for Home, which this PC's list follows: one choice for Home, All games and every PC's list. */
    HomeView librarySort() {
        return PluginViews.read(this, GlassForm.of(this) == GlassForm.TELEVISION);
    }

    /** Saves a sort chosen from this PC's list, for Home and All games too, and puts the list in it. */
    void setLibrarySort(HomeView chosen) {
        PluginViews.save(this, librarySort(), chosen);
        if (appGridAdapter != null) appGridAdapter.setSort(chosen.sort, chosen.order);
    }

    /** Shows the list in the layout and size chosen in its options or in Settings. */
    void applyLibraryView(com.limelight.grid.LibraryView chosen) {
        if (appGridAdapter == null) return;
        appGridAdapter.setView(chosen);
        View grid = findViewById(R.id.fragmentView);
        if (grid instanceof com.limelight.ui.AdaptiveGridView) {
            ((com.limelight.ui.AdaptiveGridView) grid).setColumnPolicy(false, chosen.size);
        }
    }

    /** Puts the list in the chosen sort and reads what the PC says of when and how long its apps were played. */
    private void applyLibrarySort() {
        if (appGridAdapter == null) return;
        HomeView chosen = librarySort();
        appGridAdapter.setSort(chosen.sort, chosen.order);
        AppViewReconciler.readPlayed(this);
    }

    @Override
    protected void onPause() {
        super.onPause();

        inForeground = false;
        wake.cancel();
        viewMenu.dismiss();
        viewChrome.onPause();
        stopComputerUpdates();
    }

    /** The game the host reports as running, if the library lists it. */
    AppObject runningApp() {
        if (appGridAdapter == null) return null;
        for (AppObject app : appGridAdapter.getAllApps()) {
            if (app.isRunning) return app;
        }
        return null;
    }

    /** True when the host itself asks before it replaces the running game, so the client does not quit first. */
    boolean hostConfirmsReplacement() {
        return computer != null && computer.caps.has(HostCapabilities.Feature.HOST_CONFIRMS_REPLACEMENT);
    }

    /** A poll can update an AppObject in place. Keep the entries shown when the player opened the prompt. */
    final class GameSelection {
        final NvApp selected;
        final NvApp running;
        final boolean resume;
        final GameAction shown = new GameAction(computer, managerBinder);

        GameSelection(AppObject choice) {
            selected = choice.app;
            resume = choice.isRunning;
            AppObject other = runningApp();
            running = other != null ? other.app : null;
        }

        int problem(ComputerDetails current, List<NvApp> apps, boolean launch) {
            int issue = shown.problem(current, managerBinder, launch);
            if (issue != 0) return issue;
            if (!current.hasPermission(ComputerDetails.PERMISSION_LIST)) return R.string.applist_permission_required;
            if (!shown.sameSession(current)
                    || resume && !selected.matchesRunningApp(current.runningGameId, current.runningGameUuid)
                    || running != null && !running.matchesRunningApp(current.runningGameId, current.runningGameUuid)) {
                return R.string.library_replace_changed;
            }
            if (apps != null) {
                boolean targetFound = false, runningFound = running == null;
                for (NvApp app : apps) {
                    if (GameAction.sameApp(selected, app)) targetFound = true;
                    if (GameAction.sameApp(running, app)) runningFound = true;
                }
                if (!runningFound) return R.string.library_replace_changed;
                if (!targetFound) return R.string.startup_app_missing;
            }
            return 0;
        }

        boolean ready(boolean launch) {
            List<NvApp> apps = new java.util.ArrayList<>();
            if (appGridAdapter != null) {
                for (AppObject item : appGridAdapter.getAllApps()) apps.add(item.app);
            }
            return GameAction.allowed(AppView.this, problem(computer, apps, launch));
        }
    }

    void launchControlsPicker(String profile, String gameName) {
        controlsProfile = profile;
        controlsGame = gameName;
        try {
            controlsPicker.launch(new String[] {"*/*"});
        } catch (android.content.ActivityNotFoundException e) {
            controlsProfile = null;
            Toast.makeText(this, R.string.library_import_controls_error, Toast.LENGTH_LONG).show();
        }
    }

    private void importControls(List<android.net.Uri> files) {
        String profile = controlsProfile, game = controlsGame;
        controlsProfile = null;
        if (profile == null || files == null || files.isEmpty()) return;
        java.util.ArrayList<String> texts = new java.util.ArrayList<>();
        try {
            for (android.net.Uri file : files) {
                try (java.io.InputStream input = getContentResolver().openInputStream(file)) {
                    texts.add(com.limelight.binding.input.TouchLayout.readText(input));
                }
            }
        } catch (IOException | SecurityException e) {
            Toast.makeText(this, R.string.library_import_controls_error, Toast.LENGTH_LONG).show();
            return;
        }
        // Artemis stores pixels; read them against this screen held the way a stream holds it.
        android.util.DisplayMetrics screen = new android.util.DisplayMetrics();
        getWindowManager().getDefaultDisplay().getRealMetrics(screen);
        int width = Math.max(screen.widthPixels, screen.heightPixels), height = Math.min(screen.widthPixels, screen.heightPixels);
        com.limelight.binding.input.TouchLayoutImport.Result result;
        try {
            result = com.limelight.binding.input.TouchLayoutImport.importFiles(texts, width, height);
        } catch (IllegalArgumentException e) {
            UiHelper.showDialog(this, new com.limelight.ui.NavigationDialogBuilder(this)
                    .setTitle(getString(R.string.library_import_controls_title, game))
                    .setMessage(com.limelight.ui.GameTouchControls.errorMessage(this, e))
                    .setPositiveButton(android.R.string.ok, null).create());
            return;
        }
        UiHelper.showDialog(this, new com.limelight.ui.NavigationDialogBuilder(this).startOnCancel()
                .setTitle(getString(R.string.library_import_controls_title, game))
                .setMessage(com.limelight.ui.GameTouchControls.importSummary(this, result) + "\n\n" +
                        getString(R.string.library_import_controls_replace))
                .setPositiveButton(R.string.keyboard_shortcuts_replace_button, (dialog, which) -> {
                    result.layout.save(this, profile);
                    com.limelight.binding.input.TouchLayout.setEnabled(this, profile, true);
                })
                .setNegativeButton(android.R.string.cancel, null).create());
    }

    /**
     * Starts a game while another runs. A host that confirms replacement asks the player itself;
     * elsewhere the client quits the running game first, so it asks here.
     */
    void startInsteadOfRunning(AppObject app) {
        if (hostConfirmsReplacement()) {
            ServerHelper.doStart(this, app.app, computer, managerBinder, LaunchSource.LIBRARY_REPLACE);
            return;
        }
        GameSelection choice = new GameSelection(app);
        UiHelper.showDialog(this, new com.limelight.ui.NavigationDialogBuilder(this).startOnCancel()
                .setMessage(choice.running != null ?
                        getString(R.string.library_replace_message_named, choice.running.getAppName(), app.app.getAppName()) :
                        getString(R.string.library_replace_message, app.app.getAppName()))
                .setPositiveButton(R.string.library_replace_confirm, (dialog, which) -> {
                    if (choice.ready(true)) ServerHelper.doStart(this, choice.selected, computer, managerBinder,
                            LaunchSource.LIBRARY_REPLACE);
                })
                .setNegativeButton(android.R.string.cancel, null).create());
    }

    private void updateUiWithServerinfo(final ComputerDetails details) {
        AppViewReconciler.updateUiWithServerinfo(this, details);
    }

    void updateUiWithAppList(final List<NvApp> appList) {
        AppViewReconciler.updateUiWithAppList(this, appList);
        rateTargetReady();
    }

    @Override protected boolean checkSelectedPc(AutoRateCheck candidate) {
        if (managerBinder == null || appGridAdapter == null || appGridAdapter.getCount() == 0) return false;
        AbsListView grid = findViewById(R.id.fragmentView);
        if (grid == null || !grid.isShown()) return false;
        ComputerManagerService.ApplistPoller current = poller;
        if (computer == null || !libraryQuiet((current != null && current.busy()) || appGridAdapter.coversPending()
                || com.limelight.nativeapi.HubSyncController.syncPending(computer.uuid))) return false;
        Object selected = grid.getSelectedItem();
        return candidate.start(this, computer, managerBinder::getUniqueId,
                selected instanceof AppObject ? ((AppObject) selected).app : null);
    }

    @Override
    public int getAdapterFragmentLayoutId() {
        return PreferenceConfiguration.readPreferences(AppView.this).smallIconMode ?
                    R.layout.app_grid_view_small : R.layout.app_grid_view;
    }

    @Override
    public void receiveAbsListView(AbsListView listView) {
        // A recreated activity gets its grid fragment back before the service connects and the adapter exists;
        // the connection adds a fresh fragment once it does.
        if (appGridAdapter == null) return;
        viewChrome.applyGridPadding();
        listView.setAccessibilityTraversalAfter(R.id.library_games_header);
        listView.setAdapter(appGridAdapter);
        rateTargetReady();
        viewChrome.bindAmbience(listView);
        if (appGridAdapter.getCount() > 0) viewChrome.playEnterOnce(listView);
        listView.setOnItemClickListener((arg0, arg1, pos, id) ->
                play((AppObject) appGridAdapter.getItem(pos), arg1));
        listView.setOnItemLongClickListener((parent, view, position, id) -> {
            viewMenu.showAppMenu((AppObject) appGridAdapter.getItem(position), view);
            return true;
        });
        // The PC can answer after the player has already started typing, or after search was restored.
        if (!viewChrome.searchHasFocus()) listView.requestFocus();
    }

    /** A tap plays or resumes; another game running first needs the player's go-ahead. */
    void play(AppObject app, View from) {
        if (computer == null || managerBinder == null || computer.state == ComputerDetails.State.OFFLINE) {
            showAppListStatus(R.string.library_offline);
            return;
        }
        boolean ordinary = app.app.getControl() == NvApp.Control.NONE;
        boolean running = app.app.matchesRunningApp(computer.runningGameId, computer.runningGameUuid);
        // The PC names its running game only to the device that plays it. A device that may join another one's game, but
        // start none, asks the PC, which lets it join or says that there is nothing to join.
        boolean mayJoin = !computer.hasRunningGame()
                && NativeCapabilities.offersJoining(KnownCapabilities.of(computer.uuid));
        boolean launch = ordinary && !running && !mayJoin || app.app.getControl() == NvApp.Control.TERMINATE;
        int issue = GameAction.accessProblem(computer, launch);
        if (!computer.hasPermission(ComputerDetails.PERMISSION_LIST)) issue = R.string.applist_permission_required;
        if (ordinary && app.isRunning && !running) issue = R.string.library_replace_changed;
        if (!GameAction.allowed(this, issue)) return;
        if (computer.hasRunningGame() && !running && ordinary) {
            startInsteadOfRunning(app);
        } else {
            com.limelight.ui.Haptics.feedback(from, com.limelight.ui.Haptics.Event.LAUNCH_START);
            ServerHelper.doStart(this, app.app, computer, managerBinder, from, LaunchSource.LIBRARY_TAP);
        }
    }

    public static class AppObject {
        public NvApp app;
        public boolean isRunning;
        public boolean isHidden;

        public AppObject(NvApp app) {
            if (app == null) {
                throw new IllegalArgumentException("app must not be null");
            }
            this.app = app;
        }

        @Override
        public String toString() {
            return app.getAppName();
        }
    }
}

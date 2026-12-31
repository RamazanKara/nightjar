/** Shared PC actions and library refreshes for Home and All games. */
package com.limelight.console;

import android.app.Activity;
import android.os.Handler;
import android.os.Looper;

import com.limelight.computers.ComputerManagerService;
import com.limelight.computers.HostActions;
import com.limelight.nativeapi.ConsoleRepository;
import com.limelight.nvstream.AutoRateCheck;
import com.limelight.nvstream.http.ComputerDetails;
import com.limelight.nvstream.http.HostCapabilities;
import com.limelight.ui.RateCheckPage;

import java.util.HashSet;
import java.util.List;
import java.util.Set;

abstract class LibraryActivity extends RateCheckPage implements HostFeed.Listener {
    static final int COVER_WIDTH_DP = 140;
    private static final long DEBOUNCE_MS = 250;

    final Handler handler = new Handler(Looper.getMainLooper());
    final HostsDrawn drawn = new HostsDrawn();
    HostFeed feed;
    CoverLoaders covers;
    private volatile ConsoleRepository repository;
    int generation;
    boolean shown;
    String refreshedSignature;
    private boolean pausedOnce;
    private boolean loadStarted, firstLoadDue;

    private boolean libraryQuiet(String uuid, boolean refreshing) {
        return libraryQuiet(refreshing || (covers != null && covers.coversPending(uuid))
                || com.limelight.nativeapi.HubSyncController.syncPending(uuid));
    }

    final boolean checkCard(AutoRateCheck candidate, HomeModel model, ShelfAdapter.Item item, boolean refreshing) {
        if (item != null && item.game != null) {
            HomeModel.GameCard card = item.game;
            return !card.addable && card.hostCount <= 1 && libraryQuiet(card.hostUuid, refreshing)
                    && candidate.start(this, feed.host(card.hostUuid),
                    feed::uniqueId, CoverLoaders.appOf(card.title, card.appId, card.source));
        }
        return model.hosts.size() == 1 && !model.allGames.isEmpty()
                && libraryQuiet(model.hosts.get(0).uuid, refreshing)
                && candidate.start(this, feed.host(model.hosts.get(0).uuid), feed::uniqueId, null);
    }

    private final Runnable reload = this::reloadNow;
    private final Runnable followUpRefresh = () -> {
        if (!shown || isFinishing() || isDestroyed()) return;
        if (feed != null) HostFeed.invalidateRecentStreams(feed.binder());
        refreshedSignature = null;
        reloadNow();
    };

    /** The data behind the screen; the debug demo overrides this with canned hosts. */
    protected ConsoleRepository createRepository(String uniqueId) {
        return ConsoleRepository.forLibrary(this, uniqueId);
    }

    /** The screen a game opens; the debug demo returns its own. */
    protected Class<? extends GameDetailActivity> detailActivity() {
        return GameDetailActivity.class;
    }

    /** The games this screen is adding on a host now; see {@link GameOpener.Screen#adding}. */
    final Set<String> adding = new HashSet<>();
    final GameOpener.Screen opener = new GameOpener.Screen() {
        @Override public Activity activity() { return LibraryActivity.this; }
        @Override public ConsoleRepository repository() { return repository; }
        @Override public ComputerDetails host(String uuid) { return feed.host(uuid); }
        @Override public CoverLoaders covers() { return LibraryActivity.this.covers; }
        @Override public Class<? extends GameDetailActivity> detailActivity() { return LibraryActivity.this.detailActivity(); }
        @Override public Set<String> adding() { return adding; }
        @Override public void onAdded() { onGameAdded(); }
    };

    void onGameAdded() {
        scheduleRefresh();
    }

    final HostActions hostActions = new HostActions(this, new HostActions.Callbacks() {
        @Override public ComputerManagerService.ComputerManagerBinder binder() { return feed == null ? null : feed.binder(); }
        @Override public boolean isForeground() { return shown; }
        @Override public void onPaired(ComputerDetails computer) { }
        @Override public void onRemoved(ComputerDetails computer) {
            feed.forget(computer.uuid);
            scheduleRefresh();
        }
        @Override public void onRenamed(ComputerDetails computer) {
            scheduleRefresh();
        }
        @Override public void pairingChanged() { onPairingChanged(); }
        @Override public void onWakeSent(ComputerDetails computer) { }
        // A form change waited for the wake.
        @Override public void onWakeEnded(ComputerDetails computer) { followFormSoon(); }
        @Override public void pausePolling() { feed.pause(); }
        @Override public void resumePolling() { if (shown) feed.resume(); }
    });

    private final com.limelight.computers.UsbQuestions usbQuestions = com.limelight.computers.UsbQuestions.on(this,
            new com.limelight.computers.UsbQuestions.Page() {
                @Override public ComputerManagerService.ComputerManagerBinder binder() { return feed == null ? null : feed.binder(); }
                @Override public String pc() { return ShellPc.uuid(LibraryActivity.this); }
            }, this::followFormSoon);

    void onPairingChanged() { }

    /** Its chrome follows the form: a rotation into another form lays it out again. */
    @Override
    protected boolean followsForm() {
        return true;
    }

    /** A pairing or a wake from the PC capsule, or a question, keeps this screen until it is done; it then follows the form. */
    @Override
    protected boolean holdsForm() {
        return hostActions.isPairing() || hostActions.isWaking() || hostActions.isShowingError() || usbQuestions.isOpen();
    }

    /** Recheck after returning from another screen, once the host has had time to end a session. */
    final void scheduleFollowUpRefresh(long delay) {
        handler.removeCallbacks(followUpRefresh);
        if (pausedOnce) handler.postDelayed(followUpRefresh, delay);
    }

    final void pauseRefreshes() {
        pausedOnce = true;
        feed.pause();
        handler.removeCallbacks(reload);
        handler.removeCallbacks(followUpRefresh);
        firstLoadDue = false;
    }

    final void scheduleRefresh() {
        refreshedSignature = null;
        scheduleReload();
    }

    /** Every report waits for the ones right after it, but none puts off the first load, and nothing waits once every PC is known. */
    final void scheduleReload() {
        long delay = DEBOUNCE_MS;
        if (!loadStarted && feed.uniqueId() != null) {
            if (!feed.waiting()) delay = 0;
            else if (firstLoadDue) return;
            firstLoadDue = true;
        }
        handler.removeCallbacks(reload);
        handler.postDelayed(reload, delay);
    }

    final void refreshGames() {
        refreshedSignature = null;
        handler.removeCallbacks(reload);
        reloadNow();
    }

    final void reloadNow() {
        firstLoadDue = false;
        if (!shown || isFinishing() || isDestroyed()) return;
        String uniqueId = feed.uniqueId();
        if (uniqueId != null) loadStarted = true;
        loadLibrary(uniqueId);
    }

    /** The manager may still be starting up, in which case uniqueId is null. */
    abstract void loadLibrary(String uniqueId);

    /** Record this load before the worker starts so an unchanged host poll does not start another refresh. */
    final boolean needsRefresh(List<ComputerDetails> hosts, boolean waiting) {
        drawn.set(hosts, waiting);
        String signature = signature(hosts);
        boolean refresh = !signature.equals(refreshedSignature);
        refreshedSignature = signature;
        return refresh;
    }

    /** What changes how Home looks or what it asks the hosts: a host's identity, state, address and game. */
    static String signature(List<ComputerDetails> hosts) {
        StringBuilder sb = new StringBuilder();
        for (ComputerDetails host : hosts) {
            sb.append(host.uuid).append('|').append(host.displayName()).append('|').append(host.state).append('|')
                    .append(host.activeAddress == null ? "" : host.activeAddress.address + ":" + host.activeAddress.port)
                    .append('|').append(host.runningGameId).append('|').append(host.runningGameUuid)
                    .append('|').append(host.sessionIdle).append('|').append(host.permission)
                    .append('|').append(host.caps.has(HostCapabilities.Feature.NATIVE_API)).append(';');
        }
        return sb.toString();
    }

    final ConsoleRepository currentRepository() {
        return repository;
    }

    /** On the worker: this reads the app's certificate and key, which takes a slow device a while. */
    final ConsoleRepository openRepository(String uniqueId) {
        ConsoleRepository open = repository;
        if (open == null) repository = open = createRepository(uniqueId);
        return open;
    }

    /** Clears the refreshed signature if no newer reload took over, so the next poll retries the refresh. */
    final void clearRefreshedSignature(int mine) {
        runOnUiThread(() -> {
            if (mine == generation) refreshedSignature = null;
        });
    }

    /** A read of the PCs changed what is saved, and a failed load drew nothing: the next poll draws again, once. */
    final void redrawAtNextPoll(int mine) {
        runOnUiThread(() -> {
            if (mine == generation) drawn.forget();
        });
    }
}

package com.limelight.console;

import android.content.Context;
import android.content.Intent;
import android.content.pm.ShortcutInfo;
import android.os.Bundle;
import android.os.Handler;
import android.os.Looper;
import android.os.SystemClock;

import androidx.annotation.VisibleForTesting;

import com.limelight.LimeLog;
import com.limelight.R;
import com.limelight.computers.Away;
import com.limelight.computers.GameAction;
import com.limelight.computers.RelaySender;
import com.limelight.nativeapi.ConsoleRepository;
import com.limelight.nativeapi.ConsoleSnapshot;
import com.limelight.nativeapi.NativeApiException;
import com.limelight.nativeapi.NativeCapabilities;
import com.limelight.nvstream.AutoRateCheck;
import com.limelight.nvstream.http.ComputerDetails;
import com.limelight.nvstream.http.HostCapabilities;
import com.limelight.nvstream.http.NvApp;
import com.limelight.nvstream.wol.WakeOnLanSender;
import com.limelight.ui.InputSource;
import com.limelight.ui.RateCheckPage;
import com.limelight.ui.ShellBar;
import com.limelight.utils.FrontendSync;
import com.limelight.utils.LaunchSource;
import com.limelight.utils.ServerHelper;
import com.limelight.utils.UiHelper;

import org.json.JSONObject;

import java.io.IOException;
import java.lang.ref.WeakReference;
import java.util.Collections;
import java.util.List;
import java.util.concurrent.ExecutorService;
import java.util.concurrent.Executors;
import java.util.function.Consumer;

/**
 * One game on one host: Play, or Resume when it runs or is suspended there; Close game when this device
 * has host control on the host, otherwise the classic Quit; and the stream settings the game would start
 * with. Back returns to Home.
 */
public class GameDetailActivity extends RateCheckPage implements HostFeed.Listener {
    public static final String EXTRA_HOST_UUID = "com.limelight.console.HOST_UUID";
    public static final String EXTRA_APP_ID = "com.limelight.console.APP_ID";
    public static final String EXTRA_TITLE = "com.limelight.console.TITLE";
    public static final String EXTRA_HOST_NAME = "com.limelight.console.HOST_NAME";
    /** "When Nightjar opens": the page counts down and starts the game by itself (see {@link OpenPlay}). */
    static final String EXTRA_OPEN_PLAY = "com.limelight.console.OPEN_PLAY";
    /** With {@link #EXTRA_OPEN_PLAY}: what the host calls the saved game, whatever its app id is by now. */
    static final String EXTRA_STABLE_ID = "com.limelight.console.STABLE_ID";
    /** Wake up was pressed on Home: the page wakes the PC at once and starts the game when it answers. */
    static final String EXTRA_WAKE_PLAY = "com.limelight.console.WAKE_PLAY";
    /** A link opened the page: it asks the PC for nothing until the player does something. */
    static final String EXTRA_QUIET = "com.limelight.console.QUIET";

    private static final long DEBOUNCE_MS = 250;
    private static final long TOUCH_CLOSES_MS = 500;
    /** As long as Pair stays off on a pairing link's question ({@code nightjar_policy::play_link}). */
    static final long LINK_PRESS_GUARD_MS = 1000;
    /** A store takes a moment to start the update it was asked for; the page then reads the PC again. */
    private static final long UPDATE_TAKEN_UP_MS = 3_000;

    /** An automatic start: waiting for the PIN screen to clear, then the network, counting down, then going to the game. */
    enum Auto { OFF, WAITING, NETWORK, COUNTING, GOING }

    private final Handler handler = new Handler(Looper.getMainLooper());
    private final ExecutorService worker = Executors.newSingleThreadExecutor(r -> {
        Thread thread = new Thread(r, "console-detail");
        thread.setDaemon(true);
        return thread;
    });
    /** Makes shortcuts, one at a time: a read of the PC can hold {@link #worker} for seconds. It has no thread until the first. */
    private final ExecutorService shortcuts = Executors.newSingleThreadExecutor(r -> {
        Thread thread = new Thread(r, "console-shortcut");
        thread.setDaemon(true);
        return thread;
    });
    private final GameDetailView views = new GameDetailView(this);
    private final GameDetailOpenPlay openPlay = new GameDetailOpenPlay(this, handler);
    private final PictureSheet pictures = new PictureSheet(this, new PictureSheet.Screen() {
        @Override public ComputerDetails host(String uuid) { return feed.host(uuid); }
        @Override public String uniqueId() { return feed.uniqueId(); }
        @Override public void onPictureChanged() { views.refreshPicture(); }
    });

    private HostFeed feed;
    private GameClips clips;
    CoverLoaders covers;
    private volatile ConsoleRepository repository;
    private boolean savedDrawn;
    /** An automatic start closed the page: the stream comes up, no cover goes back. */
    private boolean leftForStream;
    String hostUuid;
    int appId;
    String titleExtra;
    String hostNameExtra;
    private int generation;
    /** Counts what ends a pressed Create shortcut: a pause, another game, a removed PC. */
    private int shortcutGeneration;
    /** A Create shortcut of this {@link #shortcutGeneration} is still on its way to the launcher. */
    private boolean shortcutPending;
    /** When the page first came to the front, in the time of input events; 0 before that. */
    private long shownAt;
    /** When a finger last left the page, or 0: the button or the pull that closes it. */
    private long touchedAt;
    /** A link opened this page, whatever has moved on it since. */
    private boolean openedByLink;
    String loadedSignature;
    /** What the last reload drew the PC from; a poll that brings nothing else does not reload. */
    private final HostsDrawn drawn = new HostsDrawn();
    private boolean shown;
    boolean focusPending = true;
    GameDetailModel model;
    private ConsoleSnapshot.Host similarHost;
    private int similarRead;
    private ExecutorService recommendations;
    private java.util.concurrent.Future<?> pendingMatches;
    /** Waking an offline PC to play: the wait, and the Play that follows once the PC answers and the page is fresh. */
    private HostWaker waker;
    private boolean playWhenReady;
    /** While the Play that waited for the PC to wake carries on by itself. */
    private boolean playsAfterWake;
    /** The press on Home that opened this page, until the page knows how its PC is ({@link #actOnHomeWake}). */
    private boolean wakePressedOnHome;
    private NvApp wakeGame;
    private GameAction startTarget;
    Auto auto = Auto.OFF;
    /** The way the device was held when the page was laid out. */
    private int laidOutFor;
    /** The way it is held now, as the system last said: this screen's resources keep the configuration they were made with. */
    private int heldNow;
    long countdownEnd;
    String stableId;
    /** The UUID a start from the PC's app list knows {@link #model}'s game by, or "": a native library entry has none. */
    String listedUuid = "";
    /** The native library install id whose entry in the PC's app list has no UUID, or "". */
    String listedWithoutUuidFor = "";
    /** The PC's app list says that this page is of its desktop, which has no game to quit. */
    boolean listedDesktop;
    /** {@link #model}'s entry in the PC's app list, read with it off the UI thread, or null: its library has the game or no list does. */
    NvApp listedApp;
    /** {@link #model} comes from a finished read of the PC, not from what was saved or a poll's redraw of it. */
    boolean modelLive;

    /** Whether the game is starred, as last read; the toggle flips it and re-renders without a reload. */
    boolean favouriteCache;
    /** An Update now is on its way to the PC. */
    private boolean askingUpdate;
    /** Whether this device hides the game, as last read or chosen. */
    boolean hiddenCache;
    /** Count toggles, so a read that began before one cannot undo it. */
    private int favouriteVersion, hiddenVersion;
    /** Host control as last read; a host that did not answer counts as without. */
    private volatile boolean controlCache;
    /** The PC's classic list, as last saved, has this id: a tile its native library does not list. */
    volatile boolean classicListCache;

    private final Runnable reload = this::reloadNow;
    private final Runnable stopWaiting = () -> feed.stopWaiting();

    /** The page of {@code game} for a link to it. */
    public static Intent fromLink(Context context, ComputerDetails pc, NvApp game) {
        return new Intent(context, GameDetailActivity.class)
                .putExtra(EXTRA_HOST_UUID, pc.uuid)
                .putExtra(EXTRA_HOST_NAME, pc.displayName())
                .putExtra(EXTRA_APP_ID, game.getAppId())
                .putExtra(EXTRA_TITLE, game.getAppName())
                .putExtra(EXTRA_STABLE_ID, game.getAppUuid())
                .putExtra(EXTRA_QUIET, true);
    }

    /**
     * Any web page can open a link, so what one opened shows what is saved here. It lives in the intent, so that
     * turning the device does not end it.
     */
    boolean quiet() {
        return getIntent().getBooleanExtra(EXTRA_QUIET, false);
    }

    /**
     * Whether a press comes too soon after a link opened the page to be meant for it: a tap on the web page that
     * opened the link, or a button held since then, must not land on Play.
     */
    boolean tooSoon(long pressedAt) {
        return openedByLink && (shownAt == 0 || pressedAt < shownAt + LINK_PRESS_GUARD_MS);
    }

    /** The data behind the screen; the debug demo overrides this with canned hosts. */
    protected ConsoleRepository createRepository(String uniqueId) {
        return ConsoleRepository.create(this, uniqueId);
    }

    /** Starts the stream in the opt-in OpenXR Big Screen activity from the game page. */
    void playBigScreenFromPage(ComputerDetails pc) {
        playFromPage(pc, true);
    }

    /** Starts the stream; the debug demo overrides this so no stream is opened. */
    protected void play(NvApp app, ComputerDetails computer) {
        startStream(app, computer, false);
    }

    private void launchPlay(NvApp app, ComputerDetails computer, boolean bigScreen) {
        if (bigScreen) startStream(app, computer, true);
        else play(app, computer);
    }

    private void startStream(NvApp app, ComputerDetails computer, boolean bigScreen) {
        boolean automatic = auto == Auto.GOING;
        openPlay.endAuto();
        // Only a start somebody pressed for just now is felt.
        if (!automatic && !playsAfterWake) {
            com.limelight.ui.Haptics.feedback(getWindow().getDecorView(), com.limelight.ui.Haptics.Event.LAUNCH_START);
        }
        String source = automatic ? LaunchSource.OPEN_PLAY : LaunchSource.CONSOLE_PLAY;
        if (bigScreen) {
            ServerHelper.doStartBigScreen(this, app, computer, feed.binder(), source);
        } else {
            ServerHelper.doStart(this, app, computer, feed.binder(), source);
        }
        // The stream's end lands on Home, not on this page.
        if (automatic) {
            leftForStream = true;
            finish();
        }
    }

    /** Sends the wake packets to an offline host (off the UI thread); the debug demo and tests override this. */
    protected void sendWake(ComputerDetails computer) throws IOException {
        WakeOnLanSender.sendWolPacket(this, computer);
    }

    /** Ends the game on the host, then calls {@code onComplete} on any thread. */
    protected void end(NvApp app, ComputerDetails computer, Runnable onComplete) {
        ServerHelper.doQuit(this, computer, app, feed.binder(), onComplete);
    }

    /** Closes the game on the host; {@code onDone} learns on any thread whether it is closed. */
    protected void close(NvApp app, ComputerDetails computer, Consumer<Boolean> onDone) {
        ServerHelper.doQuitReporting(this, computer, app, feed.binder(), onDone);
    }

    /** Its chrome follows the form: a rotation into another form lays it out again. */
    @Override
    protected boolean followsForm() {
        return true;
    }

    /**
     * An automatic start (its wait for the network, its countdown), a press of Play that waits for the PC and a wake run
     * on this page, and laying it out again would end them: a pause cancels each, and none is saved. The turn waits.
     */
    @Override
    protected boolean holdsForm() {
        return startsOrWakes() || usbQuestions.isOpen();
    }

    private boolean startsOrWakes() {
        return auto != Auto.OFF || playWhenReady || isWakeWaiting();
    }

    /** A start or a wake under way has the page to itself. */
    private final com.limelight.computers.UsbQuestions usbQuestions = com.limelight.computers.UsbQuestions.on(this,
            new com.limelight.computers.UsbQuestions.Page() {
                @Override public com.limelight.computers.ComputerManagerService.ComputerManagerBinder binder() {
                    return feed == null || openedByLink || startsOrWakes() ? null : feed.binder();
                }
                @Override public String pc() { return hostUuid; }
            }, this::followTurnSoon);

    boolean isWakeWaiting() {
        return waker != null && waker.isWaiting();
    }

    /** That work is over, or may be: the page asks again whether it was turned meanwhile. */
    void followTurnSoon() {
        followFormSoon();
        handler.post(this::followTurn);
    }

    @Override
    protected void onCreate(Bundle state) {
        super.onCreate(state);
        openedByLink = quiet();
        hostUuid = getIntent().getStringExtra(EXTRA_HOST_UUID);
        appId = getIntent().getIntExtra(EXTRA_APP_ID, 0);
        titleExtra = getIntent().getStringExtra(EXTRA_TITLE);
        hostNameExtra = getIntent().getStringExtra(EXTRA_HOST_NAME);
        stableId = getIntent().getStringExtra(EXTRA_STABLE_ID);
        if (stableId == null) stableId = "";
        if (hostUuid == null) {
            finish();
            return;
        }
        laidOutFor = getResources().getConfiguration().orientation;
        heldNow = laidOutFor;
        setLauncherContent(R.layout.activity_game_detail);
        UiHelper.notifyNewRootView(this);
        ShellBar.install(this, ShellBar.Destination.HOME);
        getOnBackPressedDispatcher().addCallback(this, new androidx.activity.OnBackPressedCallback(true) {
            @Override
            public void handleOnBackPressed() {
                if (!views.onBackPressed()) {
                    setEnabled(false);
                    getOnBackPressedDispatcher().onBackPressed();
                    setEnabled(true);
                }
            }
        });
        views.bind(this::onEnd, this::onFavourite, this::onUpdate);
        CoverGlide.Carried cover = state == null ? CoverGlide.take(gameKey()) : null;
        if (cover != null) views.arrive(cover);

        feed = new HostFeed(this, this);
        clips = new GameClips(this, feed, findViewById(R.id.detail_clips));
        feed.bind();
        // Only the start that opened this page: a page recreated later does nothing by itself.
        if (state == null && getIntent().getBooleanExtra(EXTRA_OPEN_PLAY, false)) auto = Auto.WAITING;
        wakePressedOnHome = state == null && auto == Auto.OFF && getIntent().getBooleanExtra(EXTRA_WAKE_PLAY, false);
        KeptHome.Detail kept = KeptHome.of(this).take(KeptHome.Detail.class);
        if (kept != null && state != null) takeOver(kept);
    }

    /** The page this one replaces had its game: it is there from the first frame, and the next read of the PC brings the news. */
    private void takeOver(KeptHome.Detail kept) {
        savedDrawn = true;
        feed.start(kept.hosts);
        loadCovers(kept.uniqueId);
        similarHost = kept.similar;
        favouriteCache = kept.favourite;
        hiddenCache = kept.hidden;
        render(kept.model, kept.computer);
        if (kept.facts != null) views.applyFacts(kept.facts);
        views.setLoading(false);
    }

    @Override
    protected void onSaveInstanceState(@androidx.annotation.NonNull Bundle out) {
        super.onSaveInstanceState(out);
        ComputerDetails computer = currentHost();
        if (!isChangingConfigurations() || model == null || computer == null || feed.uniqueId() == null) return;
        KeptHome.of(this).put(new KeptHome.Detail(model, new ComputerDetails(computer), feed.hosts(), feed.uniqueId(), similarHost, views.facts(), favouriteCache, hiddenCache));
        KeptHome.holdPcs(this);
    }

    private String gameKey() {
        return HomeAmbience.gameKey(hostUuid, appId, titleExtra);
    }

    /**
     * Whether closing the page now sends its cover back to its card. The system's own back gesture shows Home behind a shrinking page
     * from Android 15 on, and closes it that way.
     */
    boolean coverGoesBack() {
        if (!shown || hostUuid == null || leftForStream || auto != Auto.OFF || !CoverGlide.returns(this, gameKey())) return false;
        if (android.os.Build.VERSION.SDK_INT < 35 || SystemClock.uptimeMillis() - touchedAt < TOUCH_CLOSES_MS) return true;
        androidx.core.view.WindowInsetsCompat insets = androidx.core.view.ViewCompat.getRootWindowInsets(getWindow().getDecorView());
        return insets == null || insets.getInsets(androidx.core.view.WindowInsetsCompat.Type.systemGestures()).left == 0;
    }

    @Override
    public void finish() {
        boolean glides = !isFinishing() && coverGoesBack() && views.leave(gameKey());
        super.finish();
        if (glides) overridePendingTransition(R.anim.cover_page_still, R.anim.cover_page_out);
    }

    void stopAutoLimit() {
        openPlay.stopAutoLimit();
    }

    @VisibleForTesting
    void bindFactsForTest(JSONObject facts) {
        views.applyFacts(facts);
    }

    private boolean refreshingLibrary;

    @Override protected boolean checkSelectedPc(AutoRateCheck candidate) {
        return !openedByLink && shown && !leftForStream && auto == Auto.OFF && model != null && feed != null
                && libraryQuiet(refreshingLibrary || (covers != null && covers.coversPending(hostUuid))
                        || com.limelight.nativeapi.HubSyncController.syncPending(hostUuid))
                && candidate.start(this, currentHost(), feed::uniqueId, shortcutApp(model));
    }

    @Override
    public void onUserInteraction() {
        super.onUserInteraction();
        if (quiet()) {
            getIntent().removeExtra(EXTRA_QUIET);
            loadedSignature = null;
            views.refreshPicture();
            scheduleReload();
        }
        views.onInteraction();
    }

    @Override
    public boolean dispatchTouchEvent(android.view.MotionEvent event) {
        if (tooSoon(event.getDownTime())) return true;
        if (event.getActionMasked() == android.view.MotionEvent.ACTION_DOWN) remember(InputSource.of(event), 0);
        // The system takes a back gesture's touch away; one that ends here was meant for the page.
        touchedAt = event.getActionMasked() == android.view.MotionEvent.ACTION_UP ? SystemClock.uptimeMillis() : 0;
        return super.dispatchTouchEvent(event);
    }

    @Override
    public boolean dispatchKeyEvent(android.view.KeyEvent event) {
        rateInput();
        // Back always works.
        if (event.getKeyCode() != android.view.KeyEvent.KEYCODE_BACK && tooSoon(event.getDownTime())) return true;
        if (event.getAction() == android.view.KeyEvent.ACTION_DOWN) remember(InputSource.of(event), InputSource.vendorOf(event));
        if (views.onKeyEvent(event)) return true;
        return super.dispatchKeyEvent(event);
    }

    @Override
    public boolean dispatchGenericMotionEvent(android.view.MotionEvent event) {
        remember(InputSource.of(event), event.getDevice() == null ? 0 : event.getDevice().getVendorId());
        return super.dispatchGenericMotionEvent(event);
    }

    /** The keys' line names the keys of what is in the hand, and the next page starts with it. */
    private void remember(InputSource source, int vendor) {
        if (source == null || hostUuid == null) return;
        InputSource.remember(source);
        views.onInput(source, vendor);
    }

    /** Why Play cannot start the game on this page. */
    String whyNot(GameDetailModel m) {
        if (m.blockedNote() != 0) return getString(m.blockedNote(), m.hostName);
        if (m.canWake() && !WakeOnLanSender.isEnabled(this)) return getString(R.string.wol_disabled);
        return getString(m.canWake() ? R.string.wol_no_mac : R.string.error_pc_offline);
    }

    @Override
    protected void onResume() {
        super.onResume();
        if (shownAt == 0) shownAt = SystemClock.uptimeMillis();
        shown = true;
        followTurn();
        feed.resume();
        if (feed.waiting()) handler.postDelayed(stopWaiting, HostFeed.WAIT_LIMIT_MS);
        // The game may have started or ended while the stream was in front.
        loadedSignature = null;
        scheduleReload();
        UiHelper.showDecoderCrashDialog(this);
        openPlay.onResume();
    }

    @Override
    protected void onPause() {
        shown = false;
        cancelShortcut();
        CoverGlide.end(this);
        wakePressedOnHome = false;
        openPlay.onPause();
        pauseAndPlay.cancel();
        // The feed stops polling with the screen, so a wait could not see the PC come up: it ends here.
        cancelWake();
        if (feed != null) {
            feed.pause();
        }
        handler.removeCallbacks(stopWaiting);
        super.onPause();
    }

    @Override
    public void onConfigurationChanged(android.content.res.Configuration newConfig) {
        super.onConfigurationChanged(newConfig);
        heldNow = newConfig.orientation;
        followTurn();
    }

    /**
     * The page is laid out from the window's size and handles the turn itself, so it is laid out again for the new one. A
     * turn that changes the form did that already; this is the turn that does not, a window under 600 dp wide on its side,
     * which is a phone's form either way. A start or a wake under way keeps the page as it is ({@link #holdsForm}); it
     * asks again when that ends, with each drawing of the page and on a resume.
     */
    private void followTurn() {
        int now = heldNow;
        if (now == android.content.res.Configuration.ORIENTATION_UNDEFINED || now == laidOutFor || isFinishing() || isDestroyed() || recreatingForForm() || holdsForm()) return;
        laidOutFor = now;
        recreate();
    }

    @Override
    protected void onDestroy() {
        cancelShortcut();
        shortcuts.shutdownNow();
        if (recommendations != null) recommendations.shutdownNow();
        views.destroy();
        com.limelight.utils.Dialog.closeDialogs(this);
        handler.removeCallbacksAndMessages(null);
        if (feed != null) {
            feed.unbind();
        }
        RunningGameRead.dropped(worker.shutdownNow());
        if (covers != null) {
            covers.release();
        }
        super.onDestroy();
    }

    @Override
    public void onCheckChanged() {
        if (model != null && currentHost() != null) views.renderCheck(model);
    }

    @Override
    public void onHostsChanged() {
        ComputerDetails current = currentHost();
        if (current == null) {
            // Drop even a pending read, and redraw if a PC with the same details is paired again.
            generation++;
            drawn.forget();
            loadedSignature = null;
            listedApp = null;
            cancelShortcut();
            clips.clear();
            if (model != null) views.pcRemoved();
            return;
        }
        // onOnline starts a fresh read now. Don't queue another one behind it.
        if (waker != null && waker.finishIfOnline()) return;
        // An unchanged poll must not supersede a slow read after the countdown or wake.
        // redrawAtNextPoll lets the next poll redraw once the refresh has finished.
        List<ComputerDetails> hosts = drawnFrom(current);
        boolean checking = feed.checking(hostUuid);
        boolean starting = auto != Auto.OFF || playWhenReady || wakePressedOnHome;
        if (starting ? drawn.hostsChanged(hosts, checking) : drawn.changed(hosts, checking)) {
            scheduleReload();
        }
    }

    private static List<ComputerDetails> drawnFrom(ComputerDetails host) {
        return host == null ? Collections.<ComputerDetails>emptyList() : Collections.singletonList(host);
    }

    void scheduleReload() {
        drawSaved();
        scheduleReloadDelayed(DEBOUNCE_MS);
    }

    /**
     * The page opens with what is saved of the game, without the wait that bundles the news of a PC: its words and buttons are there
     * while it comes in, not a moment later. Only the first drawing; a reload drops it if that comes first.
     */
    private void drawSaved() {
        if (savedDrawn || model != null || !shown || isFinishing() || isDestroyed()) return;
        // A start or a wake under way acts on what the page shows: it waits for the reload.
        if (auto != Auto.OFF || wakePressedOnHome || playWhenReady || isWakeWaiting()) return;
        String uniqueId = feed.uniqueId();
        ComputerDetails current = feed.host(hostUuid);
        if (uniqueId == null || current == null) return;
        savedDrawn = true;
        loadCovers(uniqueId);
        final ComputerDetails computer = new ComputerDetails(current);
        final int mine = generation, starVersion = favouriteVersion, hideVersion = hiddenVersion;
        final boolean online = computer.state == ComputerDetails.State.ONLINE;
        final boolean nativeHost = computer.caps.has(HostCapabilities.Feature.NATIVE_API);
        worker.execute(() -> {
            try {
                ConsoleRepository repo = openRepository(uniqueId);
                ConsoleSnapshot snapshot = repo.cached(Collections.singletonList(computer));
                Boolean starred = repo.isFavourite(hostUuid, keyIn(snapshot), appId);
                // A game the saved library does not know waits for the PC's answer, as it did.
                if (modelOf(snapshot, computer, online, nativeHost, false).source == null) return;
                show(mine, computer, online, nativeHost, snapshot, false, false, false, starVersion, starred, hideVersion);
            } catch (RuntimeException e) {
                LimeLog.warning("Saved game detail could not load: " + e);
            }
        });
    }

    private void loadCovers(String uniqueId) {
        if (covers != null) return;
        covers = new CoverLoaders(this, uniqueId, LibraryActivity.COVER_WIDTH_DP);
        covers.setArtListener(app -> {
            if (app.getAppId() == appId) views.refreshPicture();
        });
        views.refreshPicture();
    }

    void scheduleReloadDelayed(long delayMs) {
        handler.removeCallbacks(reload);
        handler.postDelayed(reload, delayMs);
    }

    void forceLiveReload() {
        generation++;
        // If the service isn't ready for the read yet, the next poll must try again.
        drawn.forget();
        modelLive = false;
        handler.removeCallbacks(reload);
        reloadNow();
    }

    /** On the worker: this reads the app's certificate and key, which takes a slow device a while. */
    private ConsoleRepository openRepository(String uniqueId) {
        ConsoleRepository open = repository;
        if (open == null) repository = open = createRepository(uniqueId);
        return open;
    }

    private void reloadNow() {
        if (!shown || isFinishing() || isDestroyed()) {
            return;
        }
        String uniqueId = feed.uniqueId();
        ComputerDetails current = feed.host(hostUuid);
        if (uniqueId == null || current == null) {
            return;
        }
        loadCovers(uniqueId);
        final ComputerDetails computer = new ComputerDetails(current);
        drawn.set(drawnFrom(current), feed.checking(hostUuid));
        final String signature = LibraryActivity.signature(Collections.singletonList(computer));
        final boolean changed = !signature.equals(loadedSignature);
        // A poll of another PC must not replace the live recovery read with a cached redraw.
        if (auto == Auto.NETWORK && !changed) return;
        // An automatic start acts only on a live page: a redraw of what the page has will not do.
        final boolean refresh = !quiet() && (changed || (auto == Auto.GOING && !modelLive));
        loadedSignature = signature;
        final int mine = ++generation;
        final int starVersion = favouriteVersion, hideVersion = hiddenVersion;
        final boolean online = computer.state == ComputerDetails.State.ONLINE;
        final boolean nativeHost = computer.caps.has(HostCapabilities.Feature.NATIVE_API);
        // A session retry must still refer to the pairing that began the automatic read.
        if (refresh && online && auto == Auto.GOING && startTarget == null) {
            startTarget = new GameAction(computer, feed.binder());
        }
        refreshingLibrary = refresh;
        if (refresh) {
            views.setLoading(true);
        }
        worker.execute(() -> {
            try {
                ConsoleRepository repo = openRepository(uniqueId);
                ConsoleSnapshot snapshot = repo.cached(Collections.singletonList(computer));
                // Read here, after the saved library says which id the host gives the game, and in this task:
                // a toggle made meanwhile bumps the version and the stale answer is dropped.
                Boolean starred = repo.isFavourite(hostUuid, keyIn(snapshot), appId);
                boolean control = false;
                if (refresh) {
                    show(mine, computer, online, nativeHost, snapshot, false, false, false, starVersion, starred, hideVersion);
                    snapshot = repo.refresh(Collections.singletonList(computer));
                    NativeCapabilities capabilities = online ? repo.capabilities(computer) : null;
                    control = capabilities != null && capabilities.hostControl;
                    controlCache = control;
                    classicListCache = repo.classicListHas(computer, OpenPlay.listedAs(snapshot.host(hostUuid), stableId, appId), stableId);
                } else {
                    control = controlCache;
                }
                show(mine, computer, online, nativeHost, snapshot, control, true, refresh, starVersion, starred, hideVersion);
                if (refresh) {
                    redrawAtNextPoll(mine);
                }
            } catch (InterruptedException e) {
                Thread.currentThread().interrupt();
                clearLoadedSignature(mine);
                redrawAtNextPoll(mine);
            } catch (RuntimeException e) {
                LimeLog.warning("Game detail could not load: " + e);
                clearLoadedSignature(mine);
                show(mine, computer, online, nativeHost, ConsoleSnapshot.empty(), false, true, false, starVersion, null, hideVersion);
                redrawAtNextPoll(mine);
            }
        });
    }

    /** Clears the loaded signature if no newer reload took over, so the next poll retries the refresh. */
    private void clearLoadedSignature(int mine) {
        runOnUiThread(() -> {
            if (mine == generation) {
                loadedSignature = null;
            }
        });
    }

    /** A read of the PC changed what is saved, and a failed load drew nothing: the next poll draws again, once. */
    private void redrawAtNextPoll(int mine) {
        runOnUiThread(() -> {
            if (mine == generation) {
                drawn.forget();
            }
        });
    }

    /** The host's stable id of this game in the library, or empty. */
    private String keyIn(ConsoleSnapshot snapshot) {
        ConsoleSnapshot.Host listed = snapshot.host(hostUuid);
        if (listed != null) {
            for (ConsoleSnapshot.Source candidate : listed.sources) {
                if (candidate.appId == appId) {
                    return candidate.stableId();
                }
            }
        }
        return "";
    }

    private GameDetailModel modelOf(ConsoleSnapshot snapshot, ComputerDetails computer, boolean online, boolean nativeHost,
                                    boolean control) {
        return GameDetailModel.of(snapshot, hostUuid, OpenPlay.listedAs(snapshot.host(hostUuid), stableId, appId), titleExtra, hostNameExtra, online,
                nativeHost, control, online ? computer.hasRunningGame() : null);
    }

    private void show(int mine, ComputerDetails computer, boolean online, boolean nativeHost, ConsoleSnapshot snapshot,
                      boolean control, boolean done, boolean live, int starVersion, Boolean starred, int hideVersion) {
        GameDetailModel next = modelOf(snapshot, computer, online, nativeHost, control);
        com.limelight.nativeapi.CachedAppListSource appList = new com.limelight.nativeapi.CachedAppListSource(getCacheDir());
        String listed = next.source == null ? "" : appList.uuidOf(computer, next.source.installId, next.appId);
        String noUuid = next.source != null && next.source.installId != null && !next.source.installId.isEmpty()
                && listed.isEmpty() ? next.source.installId : "";
        boolean desktop = next.source != null && appList.isDesktop(computer, next.source.installId);
        NvApp inList = next.source == null
                ? GameShortcut.listed(this, computer, shortcutApp(next)) : null;
        runOnUiThread(() -> {
            if (mine != generation || !shown || isFinishing() || isDestroyed()
                    || !HostFeed.samePc(computer, currentHost())) {
                return;
            }
            if (model != null && !GameAction.sameApp(shortcutApp(model), shortcutApp(next))) cancelShortcut();
            model = next;
            similarHost = snapshot.host(hostUuid);
            listedUuid = listed;
            listedWithoutUuidFor = noUuid;
            listedDesktop = desktop;
            listedApp = inList;
            com.limelight.preferences.AppStreamSettings.adoptIdOnly(this, hostUuid, listed, next.appId);
            com.limelight.preferences.AppQuitOnLeave.adoptIdOnly(this, hostUuid, listed, next.appId);
            modelLive = live;
            if (starred != null && starVersion == favouriteVersion) {
                favouriteCache = starred;
            }
            if (hideVersion == hiddenVersion) hiddenCache = next.source != null && next.source.hidden;
            render(next, computer);
            refreshingLibrary = !done;
            rateTargetReady();
            actOnHomeWake();
            if (done) {
                views.setLoading(false);
                if (auto == Auto.NETWORK && live) {
                    openPlay.onNetworkRead(snapshot.host(hostUuid));
                }
                if (isWakeWaiting() || (auto == Auto.GOING && !live)) return;
                boolean actOnAuto = auto == Auto.GOING && !openPlay.autoActed;
                if (playWhenReady || actOnAuto) {
                    int issue = 0;
                    if (startTarget != null) {
                        // Open Play can still wait for a poll or wake the same PC.
                        issue = actOnAuto && !playWhenReady
                                ? startTarget.pairingProblem(currentHost(), feed.binder())
                                : startTarget.problem(currentHost(), feed.binder(), false);
                    }
                    playWhenReady = false;
                    if (issue != 0) {
                        openPlay.wakeFailed(issue, null);
                    } else if (actOnAuto) {
                        openPlay.actOnAuto();
                    } else if (auto == Auto.GOING) {
                        openPlay.startAuto(next);
                    } else if (!GameAction.sameApp(wakeGame, next.app())) {
                        openPlay.wakeFailed(R.string.startup_app_missing, null);
                    } else if (next.canStart()) {
                        playsAfterWake = true;
                        onPlay();
                        playsAfterWake = false;
                    } else {
                        WakeFeedback.said(this, next.hostName, whyNot(next));
                    }
                }
            }
        });
    }

    @VisibleForTesting
    void render(GameDetailModel m, ComputerDetails computer) {
        this.model = m;
        // A direct launch can have only the last PC's name in the shell, without a fresh status.
        PcPicker.show(this, m.hostUuid, m.hostName, m.hostOnline);
        // A wake or a start that ended is drawn here: a turn it kept waiting is followed now.
        if (heldNow != laidOutFor) followTurnSoon();
        views.render(m, computer);
        if (!quiet()) clips.load(m, computer);
    }

    /** The game a shortcut to the page of {@code m} starts. */
    NvApp shortcutApp(GameDetailModel m) {
        NvApp app = CoverLoaders.appOf(m.title, m.appId, m.source);
        if (m.source == null && !stableId.isEmpty()) app.setAppUuid(stableId);
        return app;
    }

    /**
     * Create shortcut. The PC's app list may have changed after the page was drawn, so the game is looked up there once
     * more. A second press while that runs does nothing, and the page is not held by it.
     */
    void createShortcut(ComputerDetails pc) {
        if (shortcutPending || !shown || model == null) return;
        shortcutPending = true;
        final int mine = shortcutGeneration;
        ComputerDetails latest = currentHost();
        final ComputerDetails asked = new ComputerDetails(HostFeed.samePc(pc, latest) ? latest : pc);
        final NvApp app = shortcutApp(model);
        final ConsoleSnapshot.Source source = model.source;
        final Context context = getApplicationContext();
        final Handler ui = handler;
        final WeakReference<GameDetailActivity> page = new WeakReference<>(this);
        shortcuts.execute(() -> {
            ShortcutInfo shortcut = GameShortcut.prepare(context, asked, app, source);
            ui.post(() -> {
                GameDetailActivity open = page.get();
                if (open != null) open.askForShortcut(mine, asked, app, shortcut);
            });
        });
    }

    private void askForShortcut(int mine, ComputerDetails asked, NvApp app, ShortcutInfo shortcut) {
        if (mine != shortcutGeneration) return;
        shortcutPending = false;
        ComputerDetails current = currentHost();
        if (!shown || isFinishing() || isDestroyed() || !HostFeed.samePc(asked, current)
                || model == null || !GameAction.sameApp(app, shortcutApp(model))) return;
        // The PC may have taken the permission away meanwhile: this asks for it again.
        GameShortcut.ask(this, current, shortcut);
    }

    /** What a Create shortcut under way finds is no longer wanted. */
    private void cancelShortcut() {
        shortcutGeneration++;
        shortcutPending = false;
    }

    static boolean offersQuitOnLeave(GameDetailModel m, ComputerDetails computer) {
        return GameDetailRows.offersQuitOnLeave(m, computer);
    }

    /** With more than one PC the page says which one this copy of the game is on. */
    boolean severalPcs() {
        return feed.hosts().size() > 1;
    }

    List<ComputerDetails> pickerHosts() { return feed == null ? Collections.emptyList() : feed.hosts(); }

    void choosePc(HomeModel.HostCard picked) {
        GamePcChoice.open(this, picked, model, repository, feed.hosts(), worker);
    }

    /** What IGDB knows of {@code game}, kept on disk or looked up; {@code show} runs on the main thread, or never. The debug demo has its own. */
    void similarGames(PluginAbout block, GameInfoModel.Details details) {
        int mine = ++similarRead;
        if (pendingMatches != null) pendingMatches.cancel(true);
        ConsoleSnapshot.Host host = similarHost;
        if (host == null || details == null || details.genres.isEmpty() || quiet()) {
            block.similar(this, Collections.emptyList());
            return;
        }
        if (recommendations == null) {
            recommendations = Executors.newSingleThreadExecutor(r -> new Thread(() -> {
                android.os.Process.setThreadPriority(android.os.Process.THREAD_PRIORITY_BACKGROUND);
                r.run();
            }, "console-similar"));
        }
        pendingMatches = recommendations.submit(() -> {
            List<ConsoleSnapshot.Source> list = PluginAbout.matches(GameInfo.get(this), host, appId, details.genres);
            runOnUiThread(() -> {
                if (mine == similarRead && !isDestroyed() && !isFinishing()) block.similar(this, list);
            });
        });
    }

    protected void lookUpFacts(GameInfo.Game game, Consumer<JSONObject> show) {
        boolean online = GameInfo.factsWanted(this);
        Long steam = GameInfo.steamId(game);
        if (!online && steam == null) return;
        GameInfo info = GameInfo.get(this);
        Thread thread = new Thread(() -> {
            JSONObject kept = info.pageFacts(game);
            if (kept != null) runOnUiThread(() -> show.accept(kept));
            // What Steam gave does not stand in for IGDB: a lookup still due runs, and fills the gaps.
            if (online && (kept == null || kept.has("steam_id"))) info.facts(game, show);
        }, "game-info-facts");
        thread.setDaemon(true);
        thread.start();
    }

    /** The PC is away and Wake-on-LAN is enabled with a usable address. */
    boolean wakeable(GameDetailModel m) {
        return m.canWake() && HostWaker.canWake(this, currentHost());
    }

    boolean checking() {
        return feed.checking(hostUuid);
    }

    boolean rechecking() {
        return feed.rechecking();
    }

    void checkAgain(ComputerDetails pc) {
        if (!shown || auto != Auto.OFF || playWhenReady || isWakeWaiting() || pc == null || !hostUuid.equals(pc.uuid)) return;
        feed.checkAgain(pc);
    }

    /** Manual Play and Wake must still match the PC and permissions used to label the button. */
    void playFromPage(ComputerDetails expected) {
        playFromPage(expected, false);
    }

    private void playFromPage(ComputerDetails expected, boolean bigScreen) {
        if (!shown || isFinishing() || isDestroyed() || playWhenReady || isWakeWaiting() || feed.rechecking()) return;
        ComputerDetails current = currentHost();
        if (feed.binder() == null || !HostFeed.samePc(expected, current) || expected.state != current.state
                || !model.hostOnline && !current.hasPermission(ComputerDetails.PERMISSION_LAUNCH)) {
            scheduleReload();
            return;
        }
        onPlay(true, bigScreen);
    }

    /** Draws the page again from what it has, so notes that depended on the wait (waiting for the PC) clear. */
    void rerender() {
        ComputerDetails computer = currentHost();
        if (model != null && computer != null) {
            render(model, computer);
        } else if (model != null) {
            clips.clear();
            views.pcRemoved();
        }
    }

    /**
     * Home's Wake up carries on here once, and only where this page offers the same button. A PC that answers by now
     * leaves the page with its Play: nothing starts that was not asked for in those words.
     */
    private void actOnHomeWake() {
        if (!wakePressedOnHome || checking()) return;
        wakePressedOnHome = false;
        if (views.offersWake(model)) wakeAndPlay();
    }

    void cancelWake() {
        // A late answer must not start a game once the wait has ended.
        generation++;
        handler.removeCallbacks(reload);
        playWhenReady = false;
        startTarget = null;
        if (waker != null) {
            waker.cancel();
        }
        followTurnSoon();
    }

    /** What the page says while it waits for the PC. */
    String wakeWaitText(String hostName) {
        String away = Away.wakeHint(this, currentHost());
        return away != null ? away : getString(R.string.console_wake_waiting, hostName);
    }

    /** Play on a PC that is away: send the wake packets, wait for it, and let {@link #show} carry on with the game. */
    void wakeAndPlay() {
        ComputerDetails computer = currentHost();
        if (isWakeWaiting()) {
            return;
        }
        if (computer == null) {
            openPlay.wakeFailed(R.string.error_pc_offline, null);
            return;
        }
        startTarget = new GameAction(computer, feed.binder());
        if (computer.state == ComputerDetails.State.ONLINE) {
            // It woke by itself since the page was drawn: refresh, then the second press plays.
            // An automatic start has no second press: it plays once the page is fresh.
            playWhenReady = auto == Auto.GOING;
            // No wake to time this: without a limit, a read that never comes back would leave it waiting for good.
            if (auto == Auto.GOING) openPlay.startAutoLimit();
            modelLive = false;
            loadedSignature = null;
            scheduleReload();
            return;
        }
        if (!WakeOnLanSender.isEnabled(this)) {
            openPlay.wakeFailed(R.string.wol_disabled, null);
            return;
        }
        if (!HostWaker.canWake(this, computer)) {
            openPlay.wakeFailed(R.string.wol_no_mac, null);
            return;
        }
        if (waker == null) {
            waker = new HostWaker(handler, r -> new Thread(r, "console-wake").start(), new RelaySender(this, this::sendWake),
                    () -> feed.host(hostUuid), SystemClock::elapsedRealtime, new HostWaker.Listener() {
                @Override
                public void onOnline() {
                    if (feed.uniqueId() == null) {
                        // The service is gone, so the page cannot reload or start anything: say so, start nothing.
                        playWhenReady = false;
                        rerender();
                        openPlay.wakeFailed(R.string.error_manager_not_running, null);
                        return;
                    }
                    // Reload at once: the page needs the PC's library and its running game before it plays.
                    // The wake's limit ended with the wake; a read that never comes back needs its own.
                    if (auto == Auto.GOING) openPlay.startAutoLimit();
                    loadedSignature = null;
                    forceLiveReload();
                }

                @Override
                public void onTimedOut() {
                    playWhenReady = false;
                    rerender();
                    openPlay.autoFailed(WakeFeedback.timedOut(GameDetailActivity.this, model.hostName,
                            Away.wakeHint(GameDetailActivity.this, currentHost()),
                            auto == Auto.GOING ? null : GameDetailActivity.this::wakeAndPlay));
                }

                @Override
                public void onSendFailed(IOException error) {
                    playWhenReady = false;
                    rerender();
                    openPlay.wakeFailed(R.string.wol_fail, GameDetailActivity.this::wakeAndPlay);
                }
            });
        }
        wakeGame = model.app();
        playWhenReady = true;
        waker.start();
        render(model, computer);
    }

    /** Update now: the PC asks the game's store. No stream starts, and the page's line says when the store acts on it. */
    private void onUpdate() {
        ConsoleRepository repo = repository;
        ComputerDetails computer = currentHost();
        GameDetailModel asked = model;
        if (askingUpdate || repo == null || computer == null || asked == null || !asked.offersUpdate()) return;
        // The button stays enabled: disabling it would throw a controller's focus off it.
        askingUpdate = true;
        ComputerDetails pc = new ComputerDetails(computer);
        String installId = asked.source.installId;
        String storeName = Stores.name(asked.source.storeSource, asked.source.storeName);
        worker.execute(() -> {
            boolean sent = false;
            NativeApiException refused = null;
            try {
                sent = repo.updateGame(pc, installId);
            } catch (NativeApiException e) {
                com.limelight.LimeLog.warning("Could not ask for the game's update: " + e);
                refused = e;
            }
            final boolean told = sent;
            final NativeApiException error = refused;
            runOnUiThread(() -> {
                askingUpdate = false;
                if (isFinishing() || isDestroyed()) return;
                if (error != null) {
                    if (shown) {
                        com.limelight.utils.Dialog.displayDialog(this, getString(R.string.game_update_failed, asked.title),
                                com.limelight.nativeapi.HostErrorText.of(getResources(), error), false);
                    }
                    return;
                }
                // Not asked: up to date or updating by now, which the fresh line says.
                if (told) {
                    android.widget.Toast.makeText(this, getString(R.string.game_update_asked,
                            storeName == null ? asked.hostName : storeName, asked.title), android.widget.Toast.LENGTH_LONG).show();
                }
                loadedSignature = null;
                scheduleReloadDelayed(UPDATE_TAKEN_UP_MS);
            });
        });
    }

    private void onFavourite() {
        ConsoleRepository repo = repository;
        if (model == null || repo == null) {
            return;
        }
        boolean starred = !favouriteCache;
        favouriteCache = starred;
        favouriteVersion++;
        views.renderFavourite(favouriteCache);
        String starTitle = model.title;
        String starHost = model.hostName;
        String starKey = model.source != null ? model.source.stableId() : "";
        ComputerDetails starPc = feed.host(hostUuid);
        worker.execute(() -> {
            repo.setFavourite(hostUuid, starHost, starKey, appId, starTitle, starred);
            FrontendSync.favouritesChanged(this, starPc);
        });
    }

    /** Hides the game on this device or shows it again, on every PC that has it: Home shows them as one game. */
    void setHidden(boolean hide) {
        ConsoleRepository repo = repository;
        ConsoleSnapshot.Source source = model == null ? null : model.source;
        if (source == null || repo == null) return;
        hiddenCache = hide;
        hiddenVersion++;
        views.renderHidden(hide);
        List<ComputerDetails> hosts = feed.hosts();
        worker.execute(() -> {
            List<ConsoleSnapshot.Source> copies = Collections.singletonList(source);
            try {
                copies = HomeModel.of(repo.cached(hosts), Collections.emptySet()).copiesOf(source);
                repo.setHidden(copies, hide);
            } catch (RuntimeException e) {
                LimeLog.warning("The game's page could not hide it: " + e);
            }
            List<ConsoleSnapshot.Source> changed = copies;
            runOnUiThread(() -> {
                if (isFinishing() || isDestroyed()) return;
                for (ConsoleSnapshot.Source copy : changed) FrontendSync.appListChanged(this, feed.host(copy.hostUuid));
                scheduleReload();
            });
        });
    }

    /** Gives the game another picture, on every PC that has it: Home shows them as one game. */
    void choosePicture() {
        GameDetailModel shownModel = model;
        ConsoleRepository repo = repository;
        if (shownModel == null || shownModel.appId == 0) return;
        ConsoleSnapshot.Source source = shownModel.source;
        List<ComputerDetails> hosts = feed.hosts();
        worker.execute(() -> {
            List<ConsoleSnapshot.Source> copies = Collections.emptyList();
            try {
                if (source != null && repo != null) copies = HomeModel.of(repo.cached(hosts), Collections.emptySet()).copiesOf(source);
            } catch (RuntimeException e) {
                LimeLog.warning("The game's page could not read its copies: " + e);
            }
            PictureChoice choice = PictureChoice.of(shownModel.title, hostUuid, shownModel.appId, source, copies);
            runOnUiThread(() -> pictures.open(choice));
        });
    }

    ComputerDetails currentHost() {
        return feed.host(hostUuid);
    }

    private final PauseAndPlay pauseAndPlay = new PauseAndPlay();

    void onPlay() { onPlay(true, false); }

    private void onPlay(boolean offerPause, boolean bigScreen) {
        ComputerDetails computer = currentHost();
        if (model != null && wakeable(model)) {
            wakeAndPlay();
            return;
        }
        if (model == null || !model.canStart()) {
            return;
        }
        if (computer == null) {
            openPlay.wakeFailed(R.string.error_pc_offline, null);
            return;
        }
        if (feed.binder() == null) {
            // The computer manager service is not connected yet: say so instead of ignoring the press.
            openPlay.wakeFailed(R.string.error_manager_not_running, null);
            return;
        }
        NvApp app = model.app();
        boolean reported = app.matchesRunningApp(computer.runningGameId, computer.runningGameUuid);
        // Playing a game another device plays joins it, which a friend with an invite may do too: the PC decides.
        int issue = GameAction.accessProblem(computer, !model.resumes() && !reported && !model.runsForOtherDevice);
        if (issue == 0 && model.resumes() && !model.stillRunning(app, computer)) issue = R.string.library_replace_changed;
        if (issue != 0) {
            openPlay.wakeFailed(issue, null);
            return;
        }
        if (offerPause && auto != Auto.GOING && pauseAndPlay.ask(this, feed, worker, computer, app,
                model.otherRunningTitle, () -> model == null ? null : model.app(), () -> onPlay(false, bigScreen))) return;
        boolean confirms = computer.caps.has(HostCapabilities.Feature.HOST_CONFIRMS_REPLACEMENT);
        boolean launch = computer.hasPermission(ComputerDetails.PERMISSION_LAUNCH);
        boolean nativeHost = computer.caps.has(HostCapabilities.Feature.NATIVE_API);
        // A poll can report a game that started after this page was drawn, including during a wake.
        PlayPlan plan = PlayPlan.automatic(model, confirms, launch, nativeHost, controlCache,
                computer.hasRunningGame() && !reported, computer.runningGameId, computer.runningGameUuid);
        if (plan.kind == PlayPlan.Kind.START) {
            if (auto == Auto.GOING && model.source == null && !classicListCache) {
                // Nothing says this id is still good: the PC's list could not be read, and none is saved.
                openPlay.autoFailed(WakeFeedback.said(this, model.hostName, getString(R.string.open_play_no_list, model.hostName)));
                return;
            }
            launchPlay(app, computer, bigScreen);
            return;
        }
        if (auto == Auto.GOING) {
            // Another game runs there: the player decides now, so this is no longer an automatic start.
            openPlay.endAuto();
            OpenPlay.disarm(this);
        }
        // A host that confirms replacement asks the player itself; elsewhere the client asks, then closes the game.
        UiHelper.showDialog(this, ReplaceRunningPrompt.ask(this, plan, model, app, new ReplaceRunningPrompt.Screen() {
            @Override public HostFeed feed() {
                return feed;
            }

            @Override public GameDetailModel currentModel(ComputerDetails pc) {
                return model;
            }

            @Override public void start(NvApp starting, ComputerDetails on) {
                launchPlay(starting, on, bigScreen);
            }

            @Override public void resume(NvApp running, ComputerDetails on) {
                launchPlay(running, on, bigScreen);
            }

            @Override public void close(NvApp running, ComputerDetails on, Consumer<Boolean> onDone) {
                GameDetailActivity.this.close(running, on, onDone);
            }

            @Override public void reload() {
                loadedSignature = null;
                scheduleReload();
            }
        }));
    }

    private void onEnd() {
        ComputerDetails computer = currentHost();
        if (model == null || computer == null || feed.binder() == null
                || model.endAction == GameDetailModel.EndAction.NONE) {
            return;
        }
        GameAction actionShown = new GameAction(computer, feed.binder());
        NvApp app = model.app();
        int message = model.playingElsewhere ? R.string.applist_quit_other_device_confirm
                : model.endAction == GameDetailModel.EndAction.CLOSE_GAME
                && !computer.runsDesktop() ? R.string.stream_close_game_confirm : GameAction.quitQuestion(computer);
        int action = GameAction.quitLabel(computer);
        UiHelper.showDialog(this, new com.limelight.ui.NavigationDialogBuilder(this).startOnCancel()
                .setMessage(message)
                .setPositiveButton(action, (dialog, which) -> {
                    ComputerDetails current = currentHost();
                    int issue = actionShown.problem(current, feed.binder(), true);
                    if (issue == 0 && (!actionShown.sameQuit(current, app) || model == null
                            || !model.stillRunning(app, current))) issue = R.string.library_replace_changed;
                    if (issue == 0 && RunningGameRead.needed(current)) {
                        RunningGameRead.start(this, worker, repository, app, current,
                                read -> endIfRead(actionShown, app, read));
                    } else {
                        endUnless(issue, app, current);
                    }
                })
                .setNegativeButton(android.R.string.cancel, null).create());
    }

    /** Ends the game the question named only if {@code read}, made after the answer, still has it running. */
    private void endIfRead(GameAction actionShown, NvApp app, ConsoleSnapshot read) {
        ComputerDetails current = currentHost();
        int issue = actionShown.problem(current, feed.binder(), true);
        if (issue == 0) {
            issue = !actionShown.sameQuit(current, app) ? R.string.library_replace_changed : modelOf(read, current, true,
                    current.caps.has(HostCapabilities.Feature.NATIVE_API), controlCache).quitProblem(app, current);
        }
        endUnless(issue, app, current);
    }

    private void endUnless(int issue, NvApp app, ComputerDetails current) {
        if (!GameAction.allowed(this, issue)) {
            loadedSignature = null;
            scheduleReload();
            return;
        }
        end(app, current, () -> runOnUiThread(() -> {
            loadedSignature = null;
            scheduleReload();
        }));
    }
}

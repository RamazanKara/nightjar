/** Home, its pages and their shared input handling. */
package com.limelight.console;

import android.app.Activity;
import android.content.Intent;
import android.content.res.Configuration;
import android.os.Bundle;
import android.os.Handler;
import android.preference.PreferenceManager;
import android.view.KeyEvent;
import android.view.MotionEvent;
import android.view.View;
import android.widget.Button;
import android.widget.TextView;

import androidx.recyclerview.widget.GridLayoutManager;
import androidx.recyclerview.widget.RecyclerView;

import com.limelight.LimeLog;
import com.limelight.R;
import com.limelight.binding.PlatformBinding;
import com.limelight.binding.video.DecoderBenchmark;
import com.limelight.computers.Away;
import com.limelight.computers.ComputerManagerService;
import com.limelight.computers.HostActions;
import com.limelight.computers.HostMenu;
import com.limelight.computers.PairingWatch;
import com.limelight.files.RunningTransfers;
import com.limelight.nativeapi.ConsoleRepository;
import com.limelight.nativeapi.ConsoleSnapshot;
import com.limelight.nativeapi.HostEndpoint;
import com.limelight.nativeapi.JniNativeApiTransport;
import com.limelight.nativeapi.KnownCapabilities;
import com.limelight.nativeapi.NativeApiClient;
import com.limelight.nvstream.AutoRateCheck;
import com.limelight.nvstream.http.ComputerDetails;
import com.limelight.nvstream.http.HostCapabilities;
import com.limelight.nvstream.http.NvApp;
import com.limelight.nvstream.http.PairingManager;
import com.limelight.nvstream.jni.NightjarJni;
import com.limelight.nvstream.wol.WakeOnLanSender;
import com.limelight.preferences.BalancedPacingNotice;
import com.limelight.tips.TipCard;
import com.limelight.ui.GlassForm;
import com.limelight.ui.InputSource;
import com.limelight.ui.ShellBar;
import com.limelight.ui.ShellFocus;
import com.limelight.ui.TopAppBar;
import com.limelight.update.UpdateFlow;
import com.limelight.utils.AppStart;
import com.limelight.utils.ServerHelper;
import com.limelight.utils.UiHelper;
import com.limelight.workstation.JniWorkSessionBridge;
import com.limelight.workstation.WorkFileStore;
import com.limelight.workstation.WorkSessionBridge;
import com.limelight.workstation.WorkSessionController;

import org.json.JSONException;

import java.io.IOException;
import java.lang.ref.WeakReference;
import java.util.Collections;
import java.util.HashSet;
import java.util.List;
import java.util.Set;
import java.util.concurrent.ExecutorService;
import java.util.concurrent.Executors;
import java.util.function.Consumer;

/**
 * Home: the games to continue, the library across the paired hosts and the hosts. It paints what is saved
 * first and refreshes from the hosts that answer; a host without the native API shows its classic app list
 * and opens the classic library when tapped. The back button leaves the app.
 */
public class ConsoleHomeActivity extends LibraryActivity {
    /** How long after coming to the front "no hosts" waits for the first host to answer. */
    private static final long SETTLE_MS = 1500;
    /** Follow-up refresh after returning from another screen so host session teardown is reflected on Home. */
    private static final long RESUME_REFRESH_MS = 1500;

    private final ExecutorService worker = Executors.newSingleThreadExecutor(r -> {
        Thread thread = new Thread(r, "console-home");
        thread.setDaemon(true);
        return thread;
    });
    /** Stars have their own thread, so a toggle does not wait behind a refresh from the hosts. */
    private final ExecutorService starWorker = Executors.newSingleThreadExecutor(r -> {
        Thread thread = new Thread(r, "console-home-star");
        thread.setDaemon(true);
        return thread;
    });
    private PairingWatch pairingWatch;
    private Button pairingBanner;
    /** Says after the first pairing that everything is ready ({@link SetupCard}); gone for nearly everyone. */
    private View setupCard;
    /** Whether the card's PC was among the hosts when the card was last worked out: a poll asks again only when that changed. */
    private boolean setupCardHostThere;
    /** A stream tip, in the set-up card's place ({@link TipCard}). */
    private TipCard tipCard;
    /** The game Up left for the card in that place; Down from the card returns to it. */
    private WeakReference<View> setupCardCameFrom;
    private List<PairingWatch.Waiting> waitingToPair = Collections.emptyList();
    /** The phone's Home: one grid of headers and cards. Null on TV. */
    private ConsoleHomeListAdapter adapter;
    private GridLayoutManager grid;
    /** The TV's Home: shelves under a hero. Null on a phone. */
    private ConsoleHomeAdapter shelves;
    private RecyclerView list;
    private HomeAmbience ambience;
    public static final String EXTRA_OPEN_GAMES = "open_games";
    /** Opens on the PC's Work, once it offers that. */
    public static final String EXTRA_OPEN_WORK = "open_work";
    /** With {@link #EXTRA_OPEN_WORK}: the UUID of the PC whose Work it is; without it, the one in the selector. */
    public static final String EXTRA_WORK_PC = "work_pc";
    /** Opens with the search over the games. */
    public static final String EXTRA_SEARCH = "search";
    private HomeChrome chrome;
    private HomeDestinations destinations;
    /** The PC Work was opened for. The selector names it until another one is chosen or it stops answering. */
    private String workPc;
    private HomeHints hints;
    private HostCapsule capsule;
    private HomeSearch search;
    private ShelfAdapter.Env searchEnv;
    private View loading;
    private View empty;
    private LibraryRecovery recovery;
    private boolean settled;
    private boolean focusPending = true;
    /**
     * Until the first key or touch Home is at its start, whatever arrives. The hosts' answer comes right after what was saved and
     * can change the shelves: the start follows it, from the top of the list.
     */
    private boolean atStart = true;

    private final HomeWake wake = new HomeWake(this, handler, uuid -> feed == null ? null : feed.host(uuid),
            this::sendWake, () -> {
        scheduleRefresh();
        // A form change waited for the wake.
        followForm();
    }, this::followFormSoon);
    /** Grid or rows, by store or not, the card size: the stored choice, else this device's look. */
    private HomeView view;
    private GameClips clips;
    private HomeModel model = HomeModel.empty();
    /** What {@link #model} was made from: the hero's Play reads it as the game's page reads its own. */
    private ConsoleSnapshot shownSnapshot = ConsoleSnapshot.empty();
    private final HomeViewSheet viewSheet = new HomeViewSheet(this);
    private final PictureSheet pictures = new PictureSheet(this, new PictureSheet.Screen() {
        @Override public ComputerDetails host(String uuid) { return feed.host(uuid); }
        @Override public String uniqueId() { return feed.uniqueId(); }
        @Override public void onPictureChanged() {
            focus.submitKeepingFocus(model);
            if (search != null) search.onModel();
        }
    });
    private final HomeFocusManager focus = new HomeFocusManager(new HomeFocusManager.Host() {
        @Override public Activity activity() { return ConsoleHomeActivity.this; }
        @Override public RecyclerView list() { return list; }
        @Override public GridLayoutManager grid() { return grid; }
        @Override public void setGrid(GridLayoutManager g) { grid = g; }
        @Override public ConsoleHomeListAdapter adapter() { return adapter; }
        @Override public void setAdapter(ConsoleHomeListAdapter a) { adapter = a; }
        @Override public ConsoleHomeAdapter shelves() { return shelves; }
        @Override public void setShelves(ConsoleHomeAdapter s) { shelves = s; }
        @Override public HomeAmbience ambience() { return ambience; }
        @Override public void setAmbience(HomeAmbience a) { ambience = a; }
        @Override public HomeHints hints() { return hints; }
        @Override public void setHints(HomeHints h) { hints = h; }
        @Override public HomeChrome chrome() { return chrome; }
        @Override public HomeView view() { return view; }
        @Override public HostFeed feed() { return feed; }
        @Override public CoverLoaders covers() { return covers; }
        @Override public boolean isTelevision() { return ConsoleHomeActivity.this.isTelevision(); }
        @Override public boolean isFocusPending() { return focusPending; }
        @Override public void setFocusPending(boolean pending) { focusPending = pending; }
        @Override public boolean isAtStart() { return atStart; }
        @Override public void onInput(InputSource source, int vendor) { ConsoleHomeActivity.this.onInput(source, vendor); }
    });
    private final HomeGameActions gameActions = new HomeGameActions(new HomeGameActions.Host() {
        @Override public Activity activity() { return ConsoleHomeActivity.this; }
        @Override public HostFeed feed() { return feed; }
        @Override public HostActions hostActions() { return hostActions; }
        @Override public ConsoleRepository repository() { return currentRepository(); }
        @Override public ConsoleSnapshot shownSnapshot() { return shownSnapshot; }
        @Override public HomeModel model() { return model; }
        @Override public HomeView view() { return view; }
        @Override public GameOpener.Screen opener() { return opener; }
        @Override public ExecutorService worker() { return worker; }
        @Override public ExecutorService starWorker() { return starWorker; }
        @Override public Handler handler() { return handler; }
        @Override public boolean isShown() { return shown; }
        @Override public void play(NvApp app, ComputerDetails pc, String source) { ConsoleHomeActivity.this.play(app, pc, source); }
        @Override public void end(NvApp app, ComputerDetails pc, Runnable onComplete) { ConsoleHomeActivity.this.end(app, pc, onComplete); }
        @Override public void close(NvApp app, ComputerDetails pc, Consumer<Boolean> onDone) { ConsoleHomeActivity.this.close(app, pc, onDone); }
        @Override public void openGameOn(String uuid, int appId, String title, String hostName) { ConsoleHomeActivity.this.openGameOn(uuid, appId, title, hostName); }
        @Override public void invalidateAndReload() {
            scheduleRefresh();
        }
        @Override public void applyModel(HomeModel next) {
            model = next;
            focus.submitKeepingFocus(next);
        }
        @Override public void choosePicture(PictureChoice choice) { pictures.open(choice); }
    });

    // Takes the button of transfers a closed Files page left running away again (RunningTransfers.showOn).
    private Runnable transfersButton;
    private final Runnable settle = () -> {
        settled = true;
        reloadNow();
    };
    private final Runnable stopWaiting = () -> feed.stopWaiting();
    private Object markedHostOwner;
    private Runnable clearMarkedHost;
    private final androidx.activity.OnBackPressedCallback unmarkBack =
            new androidx.activity.OnBackPressedCallback(false) {
                @Override
                public void handleOnBackPressed() {
                    Runnable clear = clearMarkedHost;
                    clearMarkedHost = null;
                    markedHostOwner = null;
                    setEnabled(false);
                    if (clear != null) clear.run();
                }
            };
    /** Showcase first-press Play overlay and Back-to-card state; null outside Showcase. */
    private ShowcaseCoverPlay coverPlay;
    private final androidx.activity.OnBackPressedCallback coverPlayBack =
            new androidx.activity.OnBackPressedCallback(false) {
                @Override
                public void handleOnBackPressed() {
                    if (coverPlay == null || !coverPlay.onBackPressed()) {
                        setEnabled(false);
                        getOnBackPressedDispatcher().onBackPressed();
                    }
                }
            };

    @Override
    void onPairingChanged() {
        pairingWatch.refreshSoon();
        if (shown) pairingWatch.poll(feed.hosts());
    }

    @Override
    void onGameAdded() {
        super.onGameAdded();
        // A form change waited for the add.
        followFormSoon();
    }

    /** A pairing, a wake or a game being added keeps this screen until it is done; it then follows the form. */
    @Override
    protected boolean holdsForm() {
        return super.holdsForm() || wake.isWaiting() || !adding.isEmpty();
    }

    @Override
    protected void onCreate(Bundle state) {
        super.onCreate(state);
        if (state != null) workPc = state.getString(EXTRA_WORK_PC);
        if (state == null) {
            com.limelight.files.FileShareIntents.releaseStaleGrants(this, com.limelight.files.RunningTransfers.activeGrantUris());
        }
        // Once per phone and app version; a task brought back with Home in front never creates the PC list, which asks too.
        final android.content.Context app = getApplicationContext();
        AppStart.whenUsable(() -> DecoderBenchmark.runIfNeeded(app));
        setLauncherContent(R.layout.activity_console_home);
        UiHelper.notifyNewRootView(this);

        TopAppBar.configure(this, R.id.console_toolbar, getString(R.string.console_title), 0);
        ShellBar.install(this, ShellBar.Destination.HOME);
        ShellBar.installBack(this, ShellBar.Destination.HOME);
        list = findViewById(R.id.console_list);
        installTrialBack();
        ShellBar.installBackToTop(this, list);
        getOnBackPressedDispatcher().addCallback(this, unmarkBack);
        getOnBackPressedDispatcher().addCallback(this, coverPlayBack);
        if (PluginLibrary.isShowcase(list.getContext())) {
            coverPlay = new ShowcaseCoverPlay(new ShowcaseCoverPlay.Host() {
                @Override public Activity activity() { return ConsoleHomeActivity.this; }
                @Override public ComputerDetails host(String uuid) { return feed == null ? null : feed.host(uuid); }
                @Override public boolean resumes(HomeModel.GameCard card) {
                    ComputerDetails pc = feed == null ? null : feed.host(card.hostUuid);
                    return pc != null && HomeHero.modelOf(card, pc, shownSnapshot).resumes();
                }
                @Override public String playingOn(HomeModel.GameCard card) {
                    return feed == null ? null : HomeHero.playingOn(card, feed.host(card.hostUuid), shownSnapshot);
                }
                @Override public void turnStage(HomeModel.GameCard card) {
                    if (ambience != null && isTelevision()) {
                        ambience.refresh(new ShelfAdapter.Item(card.key, card, null));
                    } else if (adapter != null) {
                        adapter.turn(card);
                    } else if (shelves != null) {
                        shelves.turn(card);
                    }
                }
                @Override public void centerYoursCard(View card) {
                    if (adapter != null) adapter.centerYoursCard(card);
                    else if (shelves != null) shelves.centerYoursCard(card);
                }
                @Override public View stagePlay() {
                    GameStage s = findViewById(R.id.home_stage);
                    return s != null && s.isShown() ? s.play() : null;
                }
                @Override public View stageView() { return findViewById(R.id.home_stage); }
                @Override public View yoursCardFor(String key) {
                    if (adapter != null) return adapter.yoursFocusTarget(key);
                    return shelves == null ? null : shelves.yoursCardFor(key);
                }
                @Override public void play(HomeModel.GameCard card) { playHero(card); }
                @Override public void wake(HomeModel.GameCard card) { GameOpener.wakeAndPlay(opener, card); }
                @Override public void openGame(HomeModel.GameCard card) { gameActions.openGame(card); }
                @Override public void openMenu(HomeModel.GameCard card) { askFavourite(card); }
                @Override public void onBackStateChanged(boolean active) { coverPlayBack.setEnabled(active); }
            });
            list.getViewTreeObserver().addOnGlobalFocusChangeListener((before, now) -> {
                if (coverPlay != null) coverPlay.onFocusChanged(now);
            });
        }

        loading = findViewById(R.id.console_loading);
        empty = findViewById(R.id.console_empty);
        recovery = findViewById(R.id.library_recovery);

        // A RecyclerView makes itself focusable in touch mode whatever its layout says. A finger that ends key navigation then
        // hands the keys' focus to the list, which gives it to the first shelf strip below Play; that shelf's snap starts a
        // scroll, and the list takes the finger's down to stop it, so the tap never reached Play. Keys still focus the list.
        list.setFocusableInTouchMode(false);
        feed = new HostFeed(this, this);
        clips = new GameClips(this, feed, null);
        pairingBanner = findViewById(R.id.home_pairing_banner);
        pairingBanner.setOnClickListener(v -> hostActions.approvePairing(waitingToPair));
        setupCard = findViewById(R.id.home_setup_card);
        findViewById(R.id.home_setup_dismiss).setOnClickListener(v -> {
            boolean focused = v.isFocused();
            SetupCard.dismiss(this);
            showSetupCard();
            // A pad or a remote was on the button that just went: focus goes back to the games.
            if (focused) (empty.isShown() ? recovery.firstAction() : list).requestFocus();
        });
        tipCard = findViewById(R.id.stream_tip_card);
        tipCard.attach(new TipCard.Page() {
            @Override public boolean hasRoom() {
                return setupCard.getVisibility() != View.VISIBLE && waitingToPair.isEmpty() && !destinations.showingWork();
            }
            @Override public boolean blank() { return list.getChildCount() == 0 && !empty.isShown(); }
            @Override public void changed() { chrome.fitSetupCard(); }
            @Override public void takeFocus() { (empty.isShown() ? recovery.firstAction() : list).requestFocus(); }
        });
        pairingWatch = new PairingWatch(hostActions.pairingReader(), HostMenu::mayApprovePairing,
                task -> new Thread(task, "Devices waiting to pair").start(), handler::post, this::showWaitingToPair);
        ConsoleHomeAdapter.Listener listener = cardListener();
        view = PluginLibrary.view(list.getContext(),
                PluginViews.read(this, isTelevision()));
        if (view.layout == HomeView.Layout.ROWS) {
            focus.setUpShelves(listener);
            if (coverPlay != null && shelves != null) shelves.setCoverBindListener(coverPlay::rebindIfArmed);
        } else {
            focus.setUpGrid(listener);
            if (coverPlay != null && adapter != null) adapter.setCoverBindListener(coverPlay::rebindIfArmed);
        }
        destinations = new HomeDestinations(this, this::activeHost, this::destinationChanged, new HomeDestinations.Actions() {
            @Override public ComputerDetails hostUnlessOtherChosen(String uuid) {
                ComputerDetails asked = askedWorkPc();
                if (asked != null && !asked.uuid.equals(uuid)) return null;
                String filter = HomeHostFilter.chosen(ConsoleHomeActivity.this);
                return feed == null || feed.binder() == null
                        || filter != null && feed.host(filter) != null && !filter.equals(uuid)
                        ? null : feed.host(uuid);
            }
            @Override public boolean canOpenDetails(ComputerDetails pc) {
                return pc != null && feed != null && feed.host(pc.uuid) != null;
            }
            @Override public void openDetails(ComputerDetails pc) {
                if (capsule == null || pc == null) return;
                var toolbar = destinations.workView().workToolbar();
                capsule.showOptionsFor(pc.uuid, toolbar == null ? null : toolbar::addOverflow);
            }
            @Override public void recheck(ComputerDetails pc) {
                if (feed != null && pc != null) {
                    ComputerManagerService.ComputerManagerBinder binder = feed.binder();
                    if (binder != null) binder.invalidateStateForComputer(pc.uuid);
                }
                scheduleRefresh();
            }
            @Override public boolean canSwitchPc() {
                return countKnownHosts() > 1;
            }
            @Override public boolean canOpenPcs() {
                return true;
            }
            @Override public void openPcs(ComputerDetails pc) {
                if (capsule != null && countKnownHosts() > 1) {
                    capsule.showWorkSwitcher(pc == null ? null : pc.uuid);
                } else {
                    openHosts();
                }
            }
        });
        destinations.setSessionFactory(new HomeDestinations.SessionFactory() {
            @Override public WorkSessionController create(Activity activity, ComputerDetails pc, WorkSessionController.Host host) {
                return createWorkSessionController(activity, pc, host);
            }
            @Override public void moved(WorkSessionController session, ComputerDetails pc) {
                followWorkspace(session.bridge(), pc.uuid);
            }
        });
        destinations.setToTop(this::toTop);
        chrome = new HomeChrome(this, list, view.layout == HomeView.Layout.ROWS, focus, destinations);
        capsule = new HostCapsule(this, findViewById(R.id.glass_host), findViewById(R.id.home_pc), new HostCapsule.Screen() {
            @Override public HomeModel model() { return model; }
            @Override public ComputerDetails openWorkPc() {
                ComputerDetails open = destinations.openWorkPc();
                return open != null ? open : askedWorkPc();
            }
            @Override public void switchWork(String uuid) {
                askWorkOf(uuid);
                destinations.switchWork(uuid);
                capsule.show(model);
                scheduleReload();
            }
            @Override public ComputerDetails host(String uuid) { return feed.host(uuid); }
            @Override public ComputerManagerService.ComputerManagerBinder binder() { return feed.binder(); }
            @Override public HostActions actions() { return hostActions; }
            @Override public void setHostFilter(String uuid) {
                workPc = null;
                HomeHostFilter.set(ConsoleHomeActivity.this, uuid);
                destinations.refresh();
                scheduleReload();
            }
            @Override public List<ComputerDetails> allHosts() {
                return feed == null ? Collections.emptyList() : feed.hosts();
            }
        });
        focus.setUpAmbience(listener);
        setUpSearch(listener);
        if (search != null && HomeSearch.saved(state)) {
            // Its covers take their width from the list, which is laid out first.
            list.post(() -> {
                if (isFinishing() || isDestroyed()) return;
                destinations.searchGames();
                search.restore(state, findViewById(R.id.home_search));
            });
        }
        KeptHome.Page kept = KeptHome.of(this).take(KeptHome.Page.class);
        if (kept != null && state != null) takeOver(kept);
        feed.bind();
    }

    /** The page this one replaces had its games: they are there from the first frame, at the same place. */
    private void takeOver(KeptHome.Page kept) {
        settled = true;
        atStart = kept.atStart;
        feed.start(kept.hosts);
        openCovers(kept.uniqueId);
        if (shelves != null) shelves.setHero(kept.heroKey);
        else adapter.setHero(kept.heroKey);
        // Who had chosen something gets it back below: Play must not take the focus first.
        if (kept.place != null) focusPending = false;
        apply(kept.snapshot, kept.model, false, true);
        loading.setVisibility(View.GONE);
        focus.returnTo(kept.place);
    }

    private void keep() {
        if (!isChangingConfigurations() || model.isEmpty() || feed == null || feed.uniqueId() == null) return;
        ShelfAdapter.Item hero = shelves != null ? shelves.heroItem() : adapter.heroItem();
        KeptHome.of(this).put(new KeptHome.Page(model, shownSnapshot, feed.hosts(), feed.uniqueId(), hero == null ? null : hero.key, focus.place(), atStart));
        KeptHome.holdPcs(this);
    }

    @Override
    protected void onSaveInstanceState(@androidx.annotation.NonNull Bundle out) {
        super.onSaveInstanceState(out);
        keep();
        if (search != null) search.save(out);
        out.putString(EXTRA_WORK_PC, workPc);
    }

    /** The frame on another page opens Home that is there already: on Games, on Work or with the search. */
    @Override
    protected void onNewIntent(Intent intent) {
        super.onNewIntent(intent);
        setIntent(intent);
    }

    /** Games pressed while it is shown: the page starts over. */
    private void toTop() {
        if (search != null && search.isOpen()) search.close();
        if (list.canScrollVertically(-1)) list.smoothScrollToPosition(0);
    }

    private int countKnownHosts() {
        Set<String> seen = new HashSet<>();
        for (HomeModel.HostCard card : model.hosts) seen.add(card.uuid);
        if (feed != null) {
            for (ComputerDetails host : feed.hosts()) {
                if (host != null && host.uuid != null) seen.add(host.uuid);
            }
        }
        return seen.size();
    }

    /** Opens Home on this PC's Work from a page below it, which makes way. */
    public static void openWork(Activity from, String uuid) {
        from.startActivity(ShellBar.intentFor(from, ShellBar.Destination.WORK).putExtra(EXTRA_WORK_PC, uuid)
                .addFlags(Intent.FLAG_ACTIVITY_CLEAR_TOP | Intent.FLAG_ACTIVITY_SINGLE_TOP));
        from.finish();
    }

    /** Home shows this PC's Work from now on; one that showed only another PC's games shows this one's. */
    private void askWorkOf(String uuid) {
        if (uuid == null) return;
        workPc = uuid;
        // Before the report below, which would drop a PC that Home doesn't show.
        String filter = HomeHostFilter.chosen(this);
        if (filter != null && !filter.equals(uuid)) HomeHostFilter.set(this, uuid);
        // Home's own record may be from before another page woke the PC.
        feed.takeCurrent(uuid);
    }

    /** The PC Work was opened for, or null once another one was chosen, or it is gone or off. */
    private ComputerDetails askedWorkPc() {
        ComputerManagerService.ComputerManagerBinder binder = workPc == null || feed == null ? null : feed.binder();
        if (binder == null) return null;
        ComputerDetails pc = feed.host(workPc);
        if (pc == null) {
            // A new Home hears of its PCs one after the other: until its turn this one is only waited for.
            ComputerDetails saved = binder.getComputer(workPc);
            pc = saved == null ? null : HostFeed.asPaired(saved);
            if (pc == null) return null;
        } else if (pc.state == ComputerDetails.State.OFFLINE && !feed.checking(workPc)) {
            return null;
        }
        String filter = HomeHostFilter.chosen(this);
        return filter == null || filter.equals(workPc) || feed.host(filter) == null ? pc : null;
    }

    /** Work belongs to the PC actually named in the selector, never another PC in the merged library. */
    private ComputerDetails activeHost() {
        ComputerDetails asked = askedWorkPc();
        if (asked != null) return asked.state == ComputerDetails.State.ONLINE ? asked : null;
        HomeModel.HostCard selected = HostCapsule.shownHost(model);
        String filter = HomeHostFilter.chosen(this);
        if (selected == null || !selected.online || feed.binder() == null
                || filter != null && feed.host(filter) != null && !filter.equals(selected.uuid)) return null;
        return feed.host(selected.uuid);
    }

    @Override protected boolean checkSelectedPc(AutoRateCheck candidate) {
        if (feed == null || !shown || destinations.showingWork() || list == null || !list.isShown()
                || list.getScrollState() != RecyclerView.SCROLL_STATE_IDLE || search != null && search.isOpen()) return false;
        ShelfAdapter.Item item = null;
        if (shelves != null) {
            item = shelves.itemAt(shelves.focusedCard(list));
            if (item == null) item = shelves.heroItem();
        } else if (adapter != null) {
            item = adapter.focusedShelfItem();
            View focused = list.getFocusedChild();
            if (item == null && focused != null) item = adapter.itemAt(list.getChildAdapterPosition(focused));
            if (item == null && !list.canScrollVertically(-1)) item = adapter.heroItem();
        }
        return checkCard(candidate, model, item, loading.getVisibility() == View.VISIBLE);
    }

    private void destinationChanged() {
        boolean work = destinations.showingWork();
        // Work names its own PC, Games the first that answers.
        if (capsule != null && !model.hosts.isEmpty()) capsule.show(model);
        if (work && search != null) search.close();
        findViewById(R.id.home_content).setVisibility(work ? View.INVISIBLE : View.VISIBLE);
        if (work) {
            focusPending = false;
            if (hints != null) hints.onFocus(null, null);
        }
        showSetupCard();
        chrome.onDestination();
    }

    private ConsoleHomeAdapter.Listener cardListener() {
        return new ConsoleHomeAdapter.Listener() {
            @Override public void onGame(HomeModel.GameCard card) { gameActions.openGame(card); }
            @Override public void onGamePressed(View cardView, String shelf, HomeModel.GameCard card, boolean listLine) {
                boolean searching = search != null && search.isOpen();
                if (!searching && coverPlay != null && coverPlay.onCardPress(cardView, shelf, card, listLine)) return;
                gameActions.openGame(card);
            }
            @Override public void onGameMenu(HomeModel.GameCard card) { askFavourite(card); }
            @Override public void onGameToggleFavourite(HomeModel.GameCard card) { gameActions.setFavourite(card, !card.favourite); }
            @Override public void onHost(HomeModel.HostCard card) { openHost(card); }
            @Override public void onHostOptions(HomeModel.HostCard card) { capsule.showOptions(card); }
            @Override public void onAllGames(String filter) {
                startActivity(new Intent(ConsoleHomeActivity.this, allGamesActivity())
                        .putExtra(AllGamesActivity.EXTRA_FILTER, filter));
            }
            @Override public void onView(View button) {
                viewSheet.show(() -> view, next -> view = next, model, isTelevision());
            }
            @Override public void onHeroPlay(HomeModel.GameCard card) { playHero(card); }
            @Override public void onHeroWake(HomeModel.GameCard card) { GameOpener.wakeAndPlay(opener, card); }
            @Override public String playingOn(HomeModel.GameCard card) {
                return HomeHero.playingOn(card, feed.host(card.hostUuid), shownSnapshot);
            }
            @Override public boolean resumes(HomeModel.GameCard card) {
                ComputerDetails pc = feed.host(card.hostUuid);
                return pc != null && HomeHero.modelOf(card, pc, shownSnapshot).resumes();
            }
            @Override public boolean checking(String uuid) { return feed.checking(uuid) || feed.rechecking(uuid); }
            @Override public void onCheckAgain(ComputerDetails pc) {
                if (!shown || destinations.showingWork()) return;
                String filter = HomeHostFilter.chosen(ConsoleHomeActivity.this);
                if (filter != null && feed.host(filter) != null && !filter.equals(pc.uuid)) return;
                feed.checkAgain(pc);
            }
            @Override public void onHeroQuit(HomeModel.GameCard card) { gameActions.quitHero(card); }
            @Override public void onHeroFocus(CharSequence go) {
                if (go != null && hints != null) hints.onFocus(go, getString(R.string.console_hint_options));
            }
            @Override public void onHostMoreMark(Object owner, Runnable clear) {
                if (clear != null) {
                    markedHostOwner = owner;
                    clearMarkedHost = clear;
                } else if (markedHostOwner == owner) {
                    markedHostOwner = null;
                    clearMarkedHost = null;
                }
                unmarkBack.setEnabled(clearMarkedHost != null);
            }
        };
    }

    private void setUpSearch(ConsoleHomeAdapter.Listener listener) {
        searchEnv = new ShelfAdapter.Env(list.getContext(), covers, feed::host, listener);
        searchEnv.gridCovers = true;
        search = focus.setUpSearch(this, searchEnv, () -> model, destinations);
    }

    /** By the window's type; every layout has the backdrop now. */
    private boolean isTelevision() {
        return GlassForm.of(this) == GlassForm.TELEVISION;
    }

    /** For tests and the demo's captures: the view Home shows. */
    HomeView view() {
        return view;
    }

    /** The last input names the keys in the hints: on the next input, with no animation. */
    private void onInput(InputSource source, int vendor) {
        if (source == null) return;
        InputSource.remember(source);
        if (hints != null) hints.onInput(source, vendor);
        if (chrome != null) chrome.fitHints();
    }

    @Override
    public boolean dispatchTouchEvent(MotionEvent event) {
        if (event.getActionMasked() == MotionEvent.ACTION_DOWN) {
            atStart = false;
            onInput(InputSource.of(event), 0);
            if (coverPlay != null) coverPlay.onTouchDown(event);
        }
        return super.dispatchTouchEvent(event);
    }

    @Override
    public boolean dispatchGenericMotionEvent(MotionEvent event) {
        if (destinations != null && destinations.workFullScreen()) {
            return getWindow().superDispatchGenericMotionEvent(event);
        }
        if (InputSource.of(event) != null) atStart = false;
        onInput(InputSource.of(event), event.getDevice() == null ? 0 : event.getDevice().getVendorId());
        return super.dispatchGenericMotionEvent(event);
    }

    @Override
    public boolean dispatchKeyEvent(KeyEvent event) {
        if (destinations != null && destinations.workFullScreen()) {
            // Work already dispatches to the focused surface. Leave unhandled keys to Android.
            return destinations.workView().viewport.key(event);
        }
        rateInput();
        if (event.getAction() == KeyEvent.ACTION_DOWN) {
            atStart = false;
            // The key that ends touch mode never gets here: focus stands, and this one moves it. A refresh must not take it back.
            if (InputSource.isDpad(event.getKeyCode())) focusPending = false;
            onInput(InputSource.of(event), InputSource.vendorOf(event));
        }
        View top = chrome == null ? null : chrome.topRow();
        if (destinations != null && destinations.downFromHeader(event, top)) return true;
        if (passCard(event)) return true;
        if (focus != null && focus.steer(event)) return true;
        // Up from the top of the page goes to the current destination, whatever the focus search would pick. A phone has its
        // destinations at the foot: there it stays in the page's top row.
        if (chrome != null && chrome.form() != GlassForm.PHONE) {
            for (View content : new View[] {recovery, list, findViewById(R.id.home_stage)}) {
                if (ShellFocus.upToCurrentTab(this, event, content, top)) return true;
            }
        }
        // Down from the top row opens the page at its beginning. On a low phone Play can stand behind the tabs at the foot, and the
        // focus search would take a tab.
        if (chrome != null && top != null) {
            if (event.getAction() == KeyEvent.ACTION_DOWN && event.hasNoModifiers()
                    && event.getKeyCode() == KeyEvent.KEYCODE_DPAD_DOWN && top.hasFocus()) {
                if (search != null && search.isOpen()) return search.focusField();
                if (!destinations.showingWork() && focus.focusDownFromTopRow(pairingBanner, chrome.cardEntry(), empty)) return true;
            }
        }
        return super.dispatchKeyEvent(event);
    }

    /**
     * The card over the list, a stream tip or the set-up card, takes its turn on the way up and down: between the stage and the games
     * where the stage is over them, over the stage on a TV, and over the first row where no stage is. Its buttons are at the card's
     * far end, where a focus search from the left columns never looks. Down from it goes back to where Up came from.
     */
    private boolean passCard(KeyEvent event) {
        boolean up = event.getKeyCode() == KeyEvent.KEYCODE_DPAD_UP;
        if (event.getAction() != KeyEvent.ACTION_DOWN || !event.hasNoModifiers() || !up && event.getKeyCode() != KeyEvent.KEYCODE_DPAD_DOWN) {
            return false;
        }
        View card = chrome == null ? null : chrome.card();
        View entry = card == null ? null : chrome.cardEntry();
        if (entry == null) return false;
        boolean underStage = focus.isCardUnderStage(), beside = focus.stageAt() == HomeFocusManager.StageAt.BESIDE;
        if (card.hasFocus()) {
            View line = chrome.nextInCard(up);
            if (line != null) return line.requestFocus();
            return up ? upFromCard(event, card, underStage) : downFromCard();
        }
        if (up && empty.hasFocus() && recovery.firstAction().isFocused() && !recovery.canScrollVertically(-1)) {
            return entry.requestFocus();
        }
        View focused = getWindow().getDecorView().findFocus();
        boolean onStage = isIn(findViewById(R.id.home_stage), focused);
        if (!onStage && !isIn(list, focused)) return false;
        // Where the key would go without the card: its button may be the nearest itself.
        boolean inReach = chrome.isCardReachable();
        chrome.setCardReachable(false);
        View next = focused.focusSearch(up ? View.FOCUS_UP : View.FOCUS_DOWN);
        chrome.setCardReachable(inReach);
        // Asked after the search: that brings a stage in which had scrolled away.
        boolean toStage = isIn(findViewById(R.id.home_stage), next);
        boolean passes;
        if (underStage) passes = up ? !onStage && toStage : onStage && !toStage;
        else passes = up && !isIn(list, next) && (beside ? !onStage : !toStage);
        if (!passes) return false;
        // The first row may have scrolled the card under the bar: its button brings it back when it gets the focus.
        chrome.setCardReachable(true);
        if (!entry.requestFocus()) return false;
        setupCardCameFrom = new WeakReference<>(up ? focused : next);
        return true;
    }

    /** On a phone the tabs are at the foot: with no stage over the card, Up stays where the focus search leaves it. */
    private boolean upFromCard(KeyEvent event, View card, boolean underStage) {
        if (underStage) return focus.focusPlay();
        return chrome.form() != GlassForm.PHONE && ShellFocus.upToCurrentTab(this, event, card, chrome.topRow());
    }

    private boolean downFromCard() {
        if (empty.isShown()) return recovery.firstAction().requestFocus();
        View back = setupCardCameFrom == null ? null : setupCardCameFrom.get();
        setupCardCameFrom = null;
        // The card it left may be gone since (a reload, a scroll): then the page finds its own.
        if (back != null && back.isAttachedToWindow() && (isIn(list, back) || isIn(findViewById(R.id.home_stage), back)) && back.requestFocus()) {
            return true;
        }
        return isTelevision() && focus.focusPlay() || list.requestFocus();
    }

    private static boolean isIn(View parent, View view) {
        for (View at = view; at != null; at = at.getParent() instanceof View ? (View) at.getParent() : null) {
            if (at == parent) return true;
        }
        return false;
    }

    @Override
    protected void onResume() {
        super.onResume();
        shown = true;
        CoverGlide.arriveHome(this);
        if (findViewById(R.id.hero_profile) != null) focus.refreshStage();
        // Settings may have been changed since: the card speaks for Auto only.
        showSetupCard();
        tipCard.resume();
        ShellBar.refresh(this);
        feed.prune();
        feed.resume();
        Intent asked = getIntent();
        boolean find = asked.getBooleanExtra(EXTRA_SEARCH, false) && search != null;
        boolean openWork = asked.getBooleanExtra(EXTRA_OPEN_WORK, false);
        if (openWork) askWorkOf(asked.getStringExtra(EXTRA_WORK_PC));
        destinations.resume(asked.getBooleanExtra(EXTRA_OPEN_GAMES, false) || find || search != null && search.isOpen(),
                openWork, workPc);
        if (find) search.open(findViewById(R.id.home_search));
        for (String once : new String[] {EXTRA_OPEN_GAMES, EXTRA_OPEN_WORK, EXTRA_WORK_PC, EXTRA_SEARCH}) asked.removeExtra(once);
        // A game may have started or ended while another screen was in front.
        refreshedSignature = null;
        scheduleFollowUpRefresh(RESUME_REFRESH_MS);
        handler.removeCallbacks(settle);
        handler.postDelayed(settle, SETTLE_MS);
        handler.removeCallbacks(stopWaiting);
        if (feed.waiting()) {
            handler.postDelayed(stopWaiting, HostFeed.WAIT_LIMIT_MS);
        }
        scheduleReload();
        // However Home was opened: after pairing or from a task brought back, no PC list is under it to ask.
        if (!UiHelper.showDecoderCrashDialog(this)) BalancedPacingNotice.show(this);
        checkForUpdates();
        transfersButton = RunningTransfers.showOn(this);
    }

    /** At most every 12 hours, a limit shared with the PC list; the offer shows only while Home is in front. */
    protected void checkForUpdates() {
        UpdateFlow.autoCheck(this, () -> shown);
    }

    @Override
    public void onRequestPermissionsResult(int requestCode, String[] permissions, int[] grantResults) {
        super.onRequestPermissionsResult(requestCode, permissions, grantResults);
        if (destinations != null) {
            destinations.onRequestPermissionsResult(requestCode, permissions, grantResults);
        }
    }

    @Override
    protected void onPause() {
        shown = false;
        if (coverPlay != null) coverPlay.disarm();
        CoverGlide.end(this);
        tipCard.pause();
        gameActions.pauseAndPlay.cancel();
        if (transfersButton != null) { transfersButton.run(); transfersButton = null; }
        destinations.pause();
        pairingWatch.pause();
        wake.cancel();
        pauseRefreshes();
        handler.removeCallbacks(settle);
        handler.removeCallbacks(stopWaiting);
        super.onPause();
    }

    @Override
    protected void onStop() {
        tipCard.stop();
        super.onStop();
    }

    @Override
    protected void onDestroy() {
        viewSheet.dismiss();
        if (capsule != null) capsule.dismiss();
        com.limelight.utils.Dialog.closeDialogs(this);
        handler.removeCallbacksAndMessages(null);
        if (transfersButton != null) { transfersButton.run(); transfersButton = null; }
        if (destinations != null) destinations.destroy();
        if (pairingWatch != null) pairingWatch.close();
        hostActions.destroy();
        feed.unbind();
        worker.shutdownNow();
        RunningGameRead.dropped(starWorker.shutdownNow());
        if (ambience != null) ambience.destroy();
        if (shelves != null) shelves.destroy();
        if (adapter != null) adapter.destroy();
        if (covers != null) covers.release();
        super.onDestroy();
    }

    @Override
    public void onWindowFocusChanged(boolean hasFocus) {
        super.onWindowFocusChanged(hasFocus);
        if (destinations != null) {
            WorkSessionController active = destinations.sessionController();
            if (active != null) {
                if (hasFocus) active.onFocusGained();
                else active.onFocusLost();
            }
        }
    }

    @Override
    public void onConfigurationChanged(Configuration newConfig) {
        super.onConfigurationChanged(newConfig);
        if (recreatingForForm()) return;
        UiHelper.notifyNewRootView(this);
        focus.resetWidth();
    }

    @Override
    public void onCheckChanged() {
        focus.refreshStage();
        if (feed.rechecking()) loading.setVisibility(View.VISIBLE);
        else scheduleReload();
    }

    @Override
    public void onHostsChanged() {
        // Off: Home goes on with a PC that answers, and doesn't jump back when this one does.
        if (workPc != null && feed.binder() != null && askedWorkPc() == null && destinations.openWorkPc() == null) {
            workPc = null;
            destinations.stopAsking();
        }
        destinations.refresh();
        // Every poll reports its PC, changed or not; only news is worth reading the library and binding the cards for.
        if (feed.binder() == null || drawn.changed(feed.hosts(), feed.waiting())) {
            scheduleReload();
        }
        // The card waits for its PC to be among the hosts and goes when that PC is unpaired or removed. A poll works it
        // out again only then: the settings it speaks for change on other screens, and a resume reads them.
        String cardFor = setupCardHost();
        if (cardFor != null && (feed.host(cardFor) != null) != setupCardHostThere) {
            showSetupCard();
        }
        // The watch has no timer of its own: it counts on every report.
        if (shown) {
            pairingWatch.poll(feed.hosts());
        }
    }

    /**
     * The set-up card, while there is one: its PC is paired, the settings are Recommended's Auto, and nothing waits to
     * pair (the banner stands in the same place and asks for an answer; the card only tells).
     */
    private void showSetupCard() {
        String uuid = setupCardHost();
        ComputerDetails host = uuid == null ? null : feed.host(uuid);
        setupCardHostThere = host != null;
        SetupCard.Text text = host == null || !waitingToPair.isEmpty() || destinations.showingWork() ? null : SetupCard.text(this, host);
        setupCard.setVisibility(text == null ? View.GONE : View.VISIBLE);
        if (tipCard != null && chrome != null) tipCard.roomChanged();
        if (chrome != null) chrome.fitSetupCard();
        if (text == null) return;
        ((TextView) setupCard.findViewById(R.id.home_setup_title)).setText(text.title);
        ((TextView) setupCard.findViewById(R.id.home_setup_line)).setText(text.line);
        setupCard.findViewById(R.id.home_setup_text).setContentDescription(text.title + ". " + text.line);
    }

    private String setupCardHost() {
        String uuid = SetupCard.host(this);
        return uuid != null && com.limelight.computers.HiddenDevices.keys(this).contains(uuid) ? null : uuid;
    }

    /** "TV wants to pair" while something waits. */
    protected void showWaitingToPair(List<PairingWatch.Waiting> waiting) {
        waitingToPair = waiting;
        showSetupCard();
        pairingBanner.setVisibility(waiting.isEmpty() ? View.GONE : View.VISIBLE);
        chrome.placeRecovery();
        if (waiting.size() == 1) {
            pairingBanner.setText(getString(R.string.pairing_wants_to_pair, waiting.get(0).shownName()));
        } else if (!waiting.isEmpty()) {
            pairingBanner.setText(getString(R.string.pairing_many_want_to_pair, waiting.size()));
        }
    }

    @Override
    void loadLibrary(String uniqueId) {
        if (uniqueId == null) {
            // A manager that never reported its PCs cannot tell us whether any were paired.
            if (!feed.waiting() && feed.binder() == null) {
                drawn.forget();
                refreshedSignature = null;
                show(++generation, ConsoleSnapshot.empty(), HomeModel.empty(), true, true);
            }
            return;
        }
        if (currentRepository() == null) openCovers(uniqueId);
        final List<ComputerDetails> hosts = feed.hosts();
        final boolean refresh = needsRefresh(hosts, feed.waiting());
        final int mine = ++generation;
        final Set<String> online = HomeGameActions.onlineOf(hosts);
        final String hostFilter = HomeHostFilter.chosen(this);
        if (refresh) {
            loading.setVisibility(View.VISIBLE);
        }
        worker.execute(() -> {
            try {
                ConsoleRepository repo = openRepository(uniqueId);
                Set<String> denied = HomeModel.launchDenied(hosts);
                ConsoleSnapshot saved = repo.cached(hosts);
                show(mine, saved, HomeModel.of(saved, online, denied, hostFilter).sorted(view), hosts.isEmpty(), !refresh);
                if (refresh) {
                    ConsoleSnapshot fresh = repo.refresh(hosts);
                    show(mine, fresh, HomeModel.of(fresh, online, denied, hostFilter).sorted(view), hosts.isEmpty(), true);
                    redrawAtNextPoll(mine);
                }
            } catch (InterruptedException e) {
                clearRefreshedSignature(mine);
                Thread.currentThread().interrupt();
            } catch (RuntimeException e) {
                clearRefreshedSignature(mine);
                LimeLog.warning("Home could not load: " + e);
                show(mine, ConsoleSnapshot.empty(), HomeModel.empty(), hosts.isEmpty(), true);
                redrawAtNextPoll(mine);
            }
        });
    }

    private void openCovers(String uniqueId) {
        if (covers != null) return;
        covers = new CoverLoaders(this, uniqueId, COVER_WIDTH_DP);
        covers.setArtListener(focus::onArt);
        if (searchEnv != null) searchEnv.covers = covers;
        if (shelves != null) shelves.setCovers(covers);
        else adapter.setCovers(covers);
    }

    private void show(int mine, ConsoleSnapshot snapshot, HomeModel model, boolean noHosts, boolean done) {
        runOnUiThread(() -> {
            if (mine == generation && shown && !isFinishing() && !isDestroyed()) apply(snapshot, model, noHosts, done);
        });
    }

    private void apply(ConsoleSnapshot snapshot, HomeModel model, boolean noHosts, boolean done) {
        shownSnapshot = snapshot;
        clips.offerRecent();
        this.model = model;
        rateTargetReady();
        if (capsule != null) {
            capsule.show(model);
            capsule.showSplitScreen(findViewById(R.id.home_split));
        }
        destinations.refresh();
        focus.submitKeepingFocus(model);
        chrome.onContent();
        if (search != null) search.onModel();
        // Keep loading visible while Home is empty and still waiting for hosts or settling, so it never flashes blank black,
        // or while background reachability checks for saved paired PCs are still in flight (with cached greyed apps already rendered).
        boolean waitingEmpty = model.isEmpty() && ((noHosts && feed.waiting()) || !settled);
        if (waitingEmpty || feed.waiting() || feed.rechecking()) {
            loading.setVisibility(View.VISIBLE);
        } else if (done) {
            loading.setVisibility(View.GONE);
        }
        boolean hadFocus = list.hasFocus() || empty.hasFocus();
        boolean searching = search != null && search.isOpen();
        boolean showEmpty = !waitingEmpty && bindRecovery(noHosts, done);
        boolean stateChanged = (empty.getVisibility() == View.VISIBLE) != showEmpty;
        empty.setVisibility(showEmpty ? (searching ? View.INVISIBLE : View.VISIBLE) : View.GONE);
        list.setVisibility(showEmpty || searching ? View.INVISIBLE : View.VISIBLE);
        if (stateChanged && !searching && !destinations.showingWork()) {
            com.limelight.ui.Motion.arrive(showEmpty ? empty : list);
        }
        if (showEmpty) {
            if (ambience != null) ambience.clear();
            if (hints != null) hints.onFocus(null, null);
        }
        if (hadFocus && !list.hasFocus() && !empty.hasFocus()) focusPending = true;
        if (!searching && !destinations.showingWork() && !destinations.tabs().hasFocus()
                && !empty.hasFocus()) focusFirstCard(showEmpty);
        if (showEmpty || !model.isEmpty()) AppStart.homeUsable(this, model.library.size());
    }

    /** A single empty PC gets a way forward. Multiple PCs and cached games keep their own cards. */
    private boolean bindRecovery(boolean noHosts, boolean done) {
        View.OnClickListener pcs = v -> openHosts();
        if (model.isEmpty()) {
            if (feed.binder() == null) {
                recovery.bind(null, R.string.error_manager_not_running, R.string.library_retry, v -> {
                    if (!shown) return;
                    feed.retryBinding();
                    handler.removeCallbacks(stopWaiting);
                    if (feed.waiting()) handler.postDelayed(stopWaiting, HostFeed.WAIT_LIMIT_MS);
                    loading.setVisibility(View.VISIBLE);
                    scheduleReload();
                }, pcs, null);
            } else if (noHosts) {
                recovery.bind(null, R.string.console_empty_body, 0, null, pcs,
                        v -> startActivity(new Intent(this, com.limelight.preferences.AddComputerManually.class)));
            } else {
                recovery.bind(null, R.string.applist_load_failed, R.string.library_retry, v -> refreshGames(), pcs, null);
            }
            return true;
        }
        if (model.hosts.size() != 1 || !model.library.isEmpty() || !model.continuePlaying.isEmpty()
                || !model.favourites.isEmpty() || !model.rows.isEmpty()) return false;
        String uuid = model.hosts.get(0).uuid;
        ComputerDetails pc = feed.host(uuid);
        ConsoleSnapshot.Host host = shownSnapshot.host(uuid);
        if (pc == null || host == null || !host.sources.isEmpty() || feed.checking(uuid)) return false;

        int message;
        int action;
        if (pc.state != ComputerDetails.State.ONLINE) {
            message = R.string.console_pc_off_body;
            action = pc.state == ComputerDetails.State.OFFLINE && pc.serverCert != null && HostWaker.canWake(this, pc)
                    ? R.string.console_empty_wake_pc : pc.state == ComputerDetails.State.OFFLINE
                    ? R.string.files_refresh : R.string.library_retry;
        } else if (!pc.hasPermission(ComputerDetails.PERMISSION_LIST)) {
            message = R.string.applist_permission_required;
            action = R.string.library_refresh;
        } else if (!pc.caps.has(HostCapabilities.Feature.NATIVE_API)) {
            // Home only reads a classic PC's disk cache. Its app list is polled inside AppView.
            message = R.string.console_host_no_library;
            action = R.string.library_open;
        } else if (!done) {
            message = R.string.library_loading;
            action = 0;
        } else if (host.error != null || host.status == ConsoleSnapshot.Status.UNAVAILABLE) {
            message = R.string.applist_load_failed;
            action = R.string.library_retry;
        } else {
            message = pc.isJoinOnlyGuest() ? R.string.library_nobody_playing : R.string.library_no_apps;
            action = R.string.library_refresh;
        }
        recovery.setOfflineHint(com.limelight.computers.Away.adviceText(pc, R.string.console_pc_off_body));
        recovery.bind(pc.displayName(), message, action, v -> recoverLibrary(pc, action), pcs, null);
        if (action == R.string.console_empty_wake_pc) {
            recovery.offerCheck(v -> recoverLibrary(pc, R.string.files_refresh));
        }
        return true;
    }

    private void recoverLibrary(ComputerDetails expected, int action) {
        if (!shown || !empty.isShown() || destinations.showingWork()) return;
        ComputerDetails pc = feed.host(expected.uuid);
        ComputerManagerService.ComputerManagerBinder binder = feed.binder();
        String filter = HomeHostFilter.chosen(this);
        if (binder == null || pc == null || pc.pairState != PairingManager.PairState.PAIRED
                || !java.util.Objects.equals(expected.serverCert, pc.serverCert)
                || filter != null && feed.host(filter) != null && !filter.equals(pc.uuid)) {
            scheduleReload();
            return;
        }
        if (action == R.string.console_empty_wake_pc && pc.state == ComputerDetails.State.OFFLINE
                && wakePc(pc)) return;
        if (action == R.string.files_refresh) {
            feed.checkAgain(expected);
            return;
        }
        if (action == R.string.library_open && pc.state == ComputerDetails.State.ONLINE
                && pc.hasPermission(ComputerDetails.PERMISSION_LIST) && !pc.caps.has(HostCapabilities.Feature.NATIVE_API)) {
            openLibrary(pc.uuid, pc.displayName());
            return;
        }
        binder.invalidateStateForComputer(pc.uuid);
        refreshGames();
    }

    private void focusFirstCard(boolean emptyShown) {
        focus.focusFirstCard(emptyShown);
    }

    private void restoreFocus(ConsoleHomeAdapter.Cursor target, int attempt) {
        focus.restoreFocus(target, attempt);
    }

    /** Where the grid starts the list for the card at {@code position}, from what the list has laid out. */
    ConsoleHomeListAdapter.Reveal revealFor(int position) {
        return focus.revealFor(position);
    }

    private void playHero(HomeModel.GameCard card) {
        gameActions.playHero(card);
    }

    /** The long-press menu of a game card: star or unstar it, hide it. A game not added has no app id for either. */
    void askFavourite(HomeModel.GameCard card) {
        gameActions.askFavourite(card);
    }

    /** Starts the stream; the debug demo overrides this so no stream is opened. */
    protected void play(NvApp app, ComputerDetails computer, String source) {
        ServerHelper.doStart(this, app, computer, feed.binder(), source);
    }

    /** Ends the game on the host, then calls {@code onComplete} on any thread. */
    protected void end(NvApp app, ComputerDetails computer, Runnable onComplete) {
        ServerHelper.doQuit(this, computer, app, feed.binder(), onComplete);
    }

    /** Closes the game on the host; {@code onDone} learns on any thread whether it is closed. */
    protected void close(NvApp app, ComputerDetails computer, Consumer<Boolean> onDone) {
        ServerHelper.doQuitReporting(this, computer, app, feed.binder(), onDone);
    }

    private void openGameOn(String hostUuid, int appId, String title, String hostName) {
        startActivity(new Intent(this, detailActivity())
                .putExtra(GameDetailActivity.EXTRA_HOST_UUID, hostUuid)
                .putExtra(GameDetailActivity.EXTRA_APP_ID, appId)
                .putExtra(GameDetailActivity.EXTRA_TITLE, title)
                .putExtra(GameDetailActivity.EXTRA_HOST_NAME, hostName));
    }

    /** Sends the wake packets to a PC that is away (off the UI thread); the debug demo and tests override this. */
    protected void sendWake(ComputerDetails computer) throws IOException {
        WakeOnLanSender.sendWolPacket(this, computer);
    }

    /**
     * Creates the live Work session controller for Home's active PC. It binds the typed native
     * API client and the pending native TLS Work session bridge; the controller itself gates on
     * the host's {@code workstation.control.v1} feature and never starts on restore or refresh.
     * The debug demo and tests may override this.
     */
    protected WorkSessionController createWorkSessionController(Activity activity, ComputerDetails pc,
                                                                WorkSessionController.Host host) {
        if (activity == null || pc == null || pc.serverCert == null || feed == null) return null;
        ComputerManagerService.ComputerManagerBinder binder = feed.binder();
        if (binder == null) return null;
        HostEndpoint endpoint;
        try {
            endpoint = HostEndpoint.of(pc, binder.getUniqueId(),
                    PlatformBinding.getCryptoProvider(activity));
        } catch (RuntimeException e) {
            LimeLog.warning("Work session endpoint unavailable: " + e);
            return null;
        }
        if (endpoint == null) return null;
        byte[] certDer;
        try {
            certDer = pc.serverCert.getEncoded();
        } catch (Exception e) {
            LimeLog.warning("Work session certificate unavailable: " + e);
            return null;
        }
        NativeApiClient client = new NativeApiClient(new JniNativeApiTransport(), endpoint);
        WorkSessionBridge sessionBridge = createWorkSessionBridge(pc, endpoint);
        followWorkspace(sessionBridge, pc.uuid);
        android.content.Context app = activity.getApplicationContext();
        WorkFileStore.ioExecutor().execute(() -> WorkFileStore.deleteLeftovers(app));
        return new WorkSessionController(client, sessionBridge, certDer, host);
    }

    private void followWorkspace(WorkSessionBridge sessionBridge, String uuid) {
        if (sessionBridge instanceof JniWorkSessionBridge) {
            ((JniWorkSessionBridge) sessionBridge).setWorkspaceListener(handle -> handler.post(() -> {
                if (destinations != null && uuid != null) {
                    destinations.workspaceChanged(uuid, handle);
                }
            }));
        }
    }

    /**
     * Binds the native JNI Work session when {@code nightjar_core} is loaded and the host offers
     * {@code workstation.control.v1}; otherwise keeps the unbound placeholder (JVM tests or a
     * build without the native library).
     */
    private WorkSessionBridge createWorkSessionBridge(ComputerDetails pc, HostEndpoint endpoint) {
        if (!NightjarJni.isAvailable() || pc.caps == null) return WorkSessionBridge.UNBOUND;
        HostCapabilities caps;
        try {
            String listing = KnownCapabilities.current(pc.uuid);
            caps = listing == null ? pc.caps : pc.caps.withNativeCapabilities(listing);
        } catch (JSONException | RuntimeException unavailable) {
            caps = pc.caps;
        }
        if (caps == null || !caps.has(HostCapabilities.Feature.WORKSTATION_CONTROL)) {
            return WorkSessionBridge.UNBOUND;
        }
        return new JniWorkSessionBridge(endpoint,
                caps.has(HostCapabilities.Feature.WORKSTATION_WORKSPACES));
    }

    /** The screen an "All N" tile opens; the debug demo returns its own. */
    protected Class<? extends AllGamesActivity> allGamesActivity() {
        return AllGamesActivity.class;
    }

    /** Wakes the offline PC, away from home through its wake relay; false when it cannot be woken from here. */
    private boolean wakePc(ComputerDetails pc) {
        if (WakeOnLanSender.isEnabled(this) && Away.wakesThroughRelay(this, pc)) {
            if (!hostActions.isWaking()) hostActions.wake(pc);
            return true;
        }
        return wake.wake(pc.uuid);
    }

    private void openHost(HomeModel.HostCard card) {
        ComputerDetails pc = feed.host(card.uuid);
        if (!shown || feed.binder() == null || pc == null || pc.pairState != PairingManager.PairState.PAIRED
                || card.online != (pc.state == ComputerDetails.State.ONLINE)) {
            scheduleReload();
            return;
        }
        if (!card.online) {
            if (pc.state != ComputerDetails.State.OFFLINE || !WakeOnLanSender.isEnabled(this)) {
                openHosts();
                return;
            }
            // A PC that is away is woken from here; one that cannot be (no MAC address yet) goes to the list of PCs.
            if (!wakePc(pc)) {
                openHosts();
            }
            return;
        }
        openLibrary(pc.uuid, pc.displayName());
    }

    private void openLibrary(String uuid, String name) {
        HostCapsule.openLibrary(this, uuid, name);
    }

    /** The list of PCs: pairing and adding a PC. */
    private void openHosts() {
        ShellBar.open(this, ShellBar.Destination.HOME, ShellBar.Destination.PCS);
    }
}

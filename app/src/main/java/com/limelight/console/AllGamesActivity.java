package com.limelight.console;

import android.app.Activity;
import android.content.Context;
import android.os.Bundle;
import android.os.Handler;
import android.os.Looper;
import android.preference.PreferenceManager;
import android.view.KeyEvent;
import android.view.MotionEvent;
import android.view.View;
import android.widget.TextView;

import androidx.annotation.NonNull;
import androidx.recyclerview.widget.GridLayoutManager;
import androidx.recyclerview.widget.RecyclerView;

import com.google.android.material.button.MaterialButton;
import com.limelight.LimeLog;
import com.limelight.R;
import com.limelight.computers.ComputerManagerService;
import com.limelight.computers.HostActions;
import com.limelight.nativeapi.ConsoleRepository;
import com.limelight.nativeapi.ConsoleSnapshot;
import com.limelight.nvstream.http.ComputerDetails;
import com.limelight.ui.GlassFilterPopover;
import com.limelight.ui.GlassForm;
import com.limelight.ui.InputSource;
import com.limelight.ui.NavigationDialogBuilder;
import com.limelight.ui.NightjarActivity;
import com.limelight.ui.PageHead;
import com.limelight.ui.SearchField;
import com.limelight.ui.ShellBar;
import com.limelight.ui.StreamMenuHint;
import com.limelight.ui.TopAppBar;
import com.limelight.utils.FrontendSync;
import com.limelight.utils.PlayLinks;
import com.limelight.utils.UiHelper;

import java.text.NumberFormat;
import java.util.ArrayList;
import java.util.HashSet;
import java.util.List;
import java.util.Set;
import java.util.concurrent.ExecutorService;
import java.util.concurrent.Executors;

/**
 * All games: every game of the paired hosts as one grid of covers, under a filter for each source the library has (All, Installed,
 * each store, Other apps, Not added), a sort order and, where known, genre and length. A shelf's heading on Home opens it under that
 * shelf's filter. It paints what is saved first and refreshes from the hosts once each time it comes to the front.
 */
public class AllGamesActivity extends NightjarActivity implements HostFeed.Listener {
    /** The filter to start under: {@link HomeModel#FILTER_ALL}, "store:steam", ... */
    public static final String EXTRA_FILTER = "filter";
    /** Words to open the search with ({@link com.limelight.outside.GameSearchActivity}). */
    public static final String EXTRA_QUERY = "search";
    private static final int COVER_WIDTH_DP = 140;
    private static final long DEBOUNCE_MS = 250;
    private static final String SHELF = "all-games";
    private static final String STATE_QUERY = "query";
    private static final String STATE_FOCUSED = "focused";

    private final Handler handler = new Handler(Looper.getMainLooper());
    private final ExecutorService worker = Executors.newSingleThreadExecutor(r -> {
        Thread thread = new Thread(r, "all-games");
        thread.setDaemon(true);
        return thread;
    });
    private HostFeed feed;
    private ShelfAdapter.Env env;
    private ShelfAdapter adapter;
    private GridLayoutManager grid;
    private AllGamesFrame frame;
    private SearchField search;
    private HomeHints hints;
    private AllGamesFactFilter factFilter;
    private RecyclerView list;
    private MaterialButton platformTrigger;
    private MaterialButton sortTrigger;
    private MaterialButton genreTrigger;
    private MaterialButton lengthTrigger;
    private GlassFilterPopover activePopover;
    private View loading;
    private View empty;
    private PageHead head;
    private volatile ConsoleRepository repository;
    private CoverLoaders covers;
    private HomeModel unsortedModel = HomeModel.empty();
    private HomeModel model = HomeModel.empty();
    /** Home's View, whose Sort by and Order All games follows. */
    private HomeView view = HomeView.defaults(false);
    /** Explicit sort chosen while on Not added, overriding its default Host order. */
    private HomeView unaddedSortOverride;
    private String filter = HomeModel.FILTER_ALL;
    private String refreshedSignature;
    /** What the last reload drew the PCs from; a poll that brings nothing else does not reload. */
    private final HostsDrawn drawn = new HostsDrawn();
    private static final long RESUME_REFRESH_MS = 500L;
    /** A load has read the library, or the first one is on its way ({@link #scheduleReload}). */
    private boolean loadStarted, firstLoadDue;
    private int generation;
    private boolean shown;
    private boolean pausedOnce;
    private boolean loaded;
    private boolean focusPending = true;
    /** The card that has focus last, by key and place; a bind keeps focus on it even before the grid lays out. */
    private String focusedKey;
    private int focusedAt = -1;
    /** Each focus request outdates the ones still posted. */
    private int focusTicket;
    private final Runnable reload = this::reloadNow;
    private final Runnable followUpRefresh = () -> {
        if (!shown || isFinishing() || isDestroyed()) return;
        if (feed != null) HostFeed.invalidateRecentStreams(feed.binder());
        refreshedSignature = null;
        reloadNow();
    };

    /** The data behind the screen; the debug demo overrides this with canned hosts. */
    protected ConsoleRepository createRepository(String uniqueId) {
        return ConsoleRepository.create(this, uniqueId);
    }

    /** The screen a game opens; the debug demo returns its own. */
    protected Class<? extends GameDetailActivity> detailActivity() {
        return GameDetailActivity.class;
    }

    /** The games this screen is adding on a host now; see {@link GameOpener.Screen#adding}. */
    private final Set<String> adding = new HashSet<>();
    private final GameOpener.Screen opener = new GameOpener.Screen() {
        @Override public Activity activity() { return AllGamesActivity.this; }
        @Override public ConsoleRepository repository() { return repository; }
        @Override public ComputerDetails host(String uuid) { return feed.host(uuid); }
        @Override public CoverLoaders covers() { return AllGamesActivity.this.covers; }
        @Override public Class<? extends GameDetailActivity> detailActivity() { return AllGamesActivity.this.detailActivity(); }
        @Override public Set<String> adding() { return adding; }
        @Override public void onAdded() {
            refreshedSignature = null;
            scheduleReload();
        }
    };

    /** The PC capsule's options act through these, as on Home. */
    private final HostActions hostActions = new HostActions(this, new HostActions.Callbacks() {
        @Override public ComputerManagerService.ComputerManagerBinder binder() { return feed == null ? null : feed.binder(); }
        @Override public boolean isForeground() { return shown; }
        @Override public void onPaired(ComputerDetails computer) { }
        @Override public void onRemoved(ComputerDetails computer) {
            feed.forget(computer.uuid);
            refreshedSignature = null;
            scheduleReload();
        }
        @Override public void onRenamed(ComputerDetails computer) {
            refreshedSignature = null;
            scheduleReload();
        }
        @Override public void onWakeSent(ComputerDetails computer) { }
        // A form change waited for the wake.
        @Override public void onWakeEnded(ComputerDetails computer) { followFormSoon(); }
        @Override public void pausePolling() { feed.pause(); }
        @Override public void resumePolling() { if (shown) feed.resume(); }
    });
    private HostCapsule capsule;
    private final PictureSheet pictures = new PictureSheet(this, new PictureSheet.Screen() {
        @Override public ComputerDetails host(String uuid) { return feed.host(uuid); }
        @Override public String uniqueId() { return feed.uniqueId(); }
        @Override public void onPictureChanged() { bindGrid(false); }
    });

    /** Its chrome follows the form: a rotation into another form lays it out again. */
    @Override
    protected boolean followsForm() {
        return true;
    }

    /** A pairing or a wake from the PC capsule keeps this screen until it is done; it then follows the form. */
    @Override
    protected boolean holdsForm() {
        return hostActions.isPairing() || hostActions.isWaking() || hostActions.isShowingError();
    }

    @Override
    protected void onCreate(Bundle state) {
        super.onCreate(state);
        String requested = state != null ? state.getString(EXTRA_FILTER) : getIntent().getStringExtra(EXTRA_FILTER);
        if (requested != null) filter = requested;
        if (state != null) focusedKey = state.getString(STATE_FOCUSED);
        setContentView(R.layout.activity_all_games);
        UiHelper.notifyNewRootView(this);
        view = HomeView.read(PreferenceManager.getDefaultSharedPreferences(this), isTelevision());

        TopAppBar.configure(this, R.id.all_games_toolbar, getString(R.string.console_all_games_title), 0);
        // All games belongs to Home: Games in the bar is the page it came from, so it closes this one.
        ShellBar.install(this, ShellBar.Destination.HOME);
        findViewById(R.id.shell_home).setOnClickListener(v -> finish());

        loading = findViewById(R.id.all_games_loading);
        empty = findViewById(R.id.all_games_empty);
        platformTrigger = findViewById(R.id.all_games_platform_trigger);
        sortTrigger = findViewById(R.id.all_games_sort_trigger);
        genreTrigger = findViewById(R.id.all_games_genre_trigger);
        lengthTrigger = findViewById(R.id.all_games_length_trigger);
        setUpFilterDropdowns();
        head = findViewById(R.id.all_games_header);
        head.setTitle(getString(R.string.console_all_games_title));
        list = findViewById(R.id.all_games_grid);

        feed = new HostFeed(this, this);
        env = new ShelfAdapter.Env(this, null, feed::host, new ConsoleHomeAdapter.Listener() {
            @Override public void onGame(HomeModel.GameCard card) { GameOpener.open(opener, worker, card); }
            @Override public void onGameMenu(HomeModel.GameCard card) { askFavourite(card); }
            @Override public void onGameToggleFavourite(HomeModel.GameCard card) { setFavourite(card, !card.favourite); }
            @Override public void onHost(HomeModel.HostCard card) { }
            @Override public void onHostOptions(HomeModel.HostCard card) { }
        });
        env.focus = (shelf, item, card) -> {
            focusedKey = item.key;
            focusedAt = adapter.positionOfKey(item.key);
            showFocused(item.game);
        };
        adapter = new ShelfAdapter(env);
        grid = new GridLayoutManager(this, 2) {
            // The filters stand at the head's far end, where a search from the first columns finds the bar over them instead.
            @Override public View onInterceptFocusSearch(View focused, int direction) {
                View card = direction == View.FOCUS_UP ? findContainingItemView(focused) : null;
                boolean first = card != null && getPosition(card) >= 0 && getPosition(card) < getSpanCount();
                return first && !isSearching() ? platformTrigger : super.onInterceptFocusSearch(focused, direction);
            }
        };
        list.setLayoutManager(grid);
        list.setItemAnimator(null);
        list.setAdapter(adapter);
        list.setFocusableInTouchMode(false);
        frame = new AllGamesFrame(this, list, grid, adapter, env);
        setUpHints();
        factFilter = new AllGamesFactFilter(this, () -> model, () -> filter, this::bindGrid);
        if (state != null) {
            factFilter.restore(state);
            HomeView.Sort sort = HomeView.parse(HomeView.Sort.class, state.getString("unaddedSort"), null);
            HomeView.Order order = HomeView.parse(HomeView.Order.class, state.getString("unaddedOrder"), null);
            if (sort != null && order != null) unaddedSortOverride = view.with(sort).with(order);
        }
        factFilter.setOnFactsBound(this::updateFactDropdowns);
        capsule = new HostCapsule(this, findViewById(R.id.glass_host), findViewById(R.id.home_pc), new HostCapsule.Screen() {
            @Override public HomeModel model() { return model; }
            @Override public ComputerDetails host(String uuid) { return feed.host(uuid); }
            @Override public ComputerManagerService.ComputerManagerBinder binder() { return feed.binder(); }
            @Override public HostActions actions() { return hostActions; }
            @Override public void setHostFilter(String uuid) {
                HomeHostFilter.set(AllGamesActivity.this, uuid);
                scheduleReload();
            }
        });
        search = new SearchField(this, new SearchField.Page() {
            @Override public void onSearch(boolean open) {
                focusPending = false;
                frame.place();
                if (!open) bindGrid(true);
            }
            @Override public void onQuery(String query) { bindGrid(true); }
            @Override public boolean toResults() { return focusFirstMatch(); }
        });
        findViewById(R.id.home_search).setOnClickListener(v -> openSearch());
        frame.install(search);
        String query = state != null ? state.getString(STATE_QUERY) : getIntent().getStringExtra(EXTRA_QUERY);
        if (query != null) search.open(findViewById(R.id.home_search), query);
        feed.bind();
    }

    /** The keys of the cover in focus, for a remote and a pad; a phone's page says what its covers do. */
    private void setUpHints() {
        InputSource start = InputSource.last() != null ? InputSource.last() : isTelevision()
                ? (StreamMenuHint.hasGamepad() ? InputSource.PAD : InputSource.REMOTE) : InputSource.NONE;
        hints = new HomeHints(this, GlassForm.of(this) == GlassForm.PHONE ? null : findViewById(R.id.all_games_hints), start);
        list.getViewTreeObserver().addOnGlobalFocusChangeListener((before, now) -> {
            boolean card = now != null && list.findContainingItemView(now) != null;
            if (now != null && now.getParent() == platformTrigger.getParent() && !now.isInTouchMode()) frame.bringHeadBack();
            hints.onFocus(card ? getString(R.string.console_hint_open) : null, card ? getString(R.string.console_hint_options) : null);
        });
    }

    private void onInput(InputSource source, int vendor) {
        if (source == null) return;
        InputSource.remember(source);
        hints.onInput(source, vendor);
    }

    @Override
    public boolean dispatchTouchEvent(MotionEvent event) {
        if (event.getActionMasked() == MotionEvent.ACTION_DOWN) onInput(InputSource.of(event), 0);
        return super.dispatchTouchEvent(event);
    }

    @Override
    public boolean dispatchGenericMotionEvent(MotionEvent event) {
        onInput(InputSource.of(event), event.getDevice() == null ? 0 : event.getDevice().getVendorId());
        return super.dispatchGenericMotionEvent(event);
    }

    @Override
    public boolean dispatchKeyEvent(KeyEvent event) {
        if (event.getAction() == KeyEvent.ACTION_DOWN) onInput(InputSource.of(event), InputSource.vendorOf(event));
        return super.dispatchKeyEvent(event);
    }

    private void setUpFilterDropdowns() {
        for (MaterialButton trigger : new MaterialButton[] {platformTrigger, sortTrigger, genreTrigger, lengthTrigger}) {
            GlassFilterPopover.styleTrigger(trigger, false);
        }
        platformTrigger.setOnClickListener(v -> openPlatformPopover());
        sortTrigger.setOnClickListener(v -> openSortPopover());
        genreTrigger.setOnClickListener(v -> openGenrePopover());
        lengthTrigger.setOnClickListener(v -> openLengthPopover());
    }

    /** Genre and Length are there while some game's facts are known. */
    private void updateFactDropdowns() {
        genreTrigger.setVisibility(factFilter.hasGenres() ? View.VISIBLE : View.GONE);
        genreTrigger.setText(factFilter.genreTriggerLabel());
        lengthTrigger.setVisibility(factFilter.hasLengths() ? View.VISIBLE : View.GONE);
        lengthTrigger.setText(factFilter.lengthTriggerLabel());
    }

    void openPlatformPopover() {
        if (activePopover != null) {
            activePopover.dismiss();
            activePopover = null;
        }
        if (model == null || model.filters.isEmpty()) return;
        List<GlassFilterPopover.Option> options = new ArrayList<>(model.filters.size());
        for (HomeModel.Filter f : model.filters) {
            CharSequence label = HomeModel.FILTER_ALL.equals(f.key)
                    ? getString(R.string.console_filter_all_platforms)
                    : labelOf(this, f);
            String store = f.key.startsWith(HomeModel.STORE_FILTER)
                    ? f.key.substring(HomeModel.STORE_FILTER.length()) : null;
            int icon = HomeModel.FILTER_ALL.equals(f.key) ? R.drawable.ic_glass_grid : Stores.glyph(store);
            options.add(new GlassFilterPopover.Option(f.key, label, String.valueOf(f.count), icon, filter.equals(f.key)));
        }
        activePopover = GlassFilterPopover.show(this, platformTrigger, options,
                chosen -> choose(chosen.key), () -> activePopover = null);
    }

    void openGenrePopover() {
        if (activePopover != null) {
            activePopover.dismiss();
            activePopover = null;
        }
        if (!factFilter.hasGenres()) return;
        activePopover = GlassFilterPopover.show(this, genreTrigger, factFilter.genreOptions(),
                chosen -> factFilter.selectGenre(chosen.key), () -> activePopover = null);
    }

    void openLengthPopover() {
        if (activePopover != null) {
            activePopover.dismiss();
            activePopover = null;
        }
        if (!factFilter.hasLengths()) return;
        activePopover = GlassFilterPopover.show(this, lengthTrigger, factFilter.lengthOptions(),
                chosen -> factFilter.selectLength(chosen.key), () -> activePopover = null);
    }

    void openSortPopover() {
        if (activePopover != null) {
            activePopover.dismiss();
            activePopover = null;
        }
        boolean forUnadded = HomeModel.FILTER_UNADDED.equals(filter);
        HomeView current = forUnadded ? HomeModel.effectiveSortForFilter(filter, view, unaddedSortOverride) : view;
        List<HomeView.Sort> sorts = new ArrayList<>();
        sorts.add(HomeView.Sort.LAST_PLAYED);
        sorts.add(HomeView.Sort.TITLE);
        if (model.hasPlaytime()) sorts.add(HomeView.Sort.PLAYTIME);
        sorts.add(HomeView.Sort.HOST_ORDER);

        List<GlassFilterPopover.Option> options = new ArrayList<>();
        for (HomeView.Sort s : sorts) {
            boolean selected = current.sort == s;
            String dir = selected ? (current.order == HomeView.Order.ASCENDING ? "↑" : "↓") : "";
            options.add(new GlassFilterPopover.Option(s.name(), sortLabel(s), dir, 0, selected));
        }
        activePopover = GlassFilterPopover.show(this, sortTrigger, options, chosen -> {
            HomeView.Sort picked = HomeView.Sort.valueOf(chosen.key);
            HomeView next = picked == current.sort
                    ? new HomeView(current.layout, current.group, current.size, picked,
                            current.order == HomeView.Order.ASCENDING ? HomeView.Order.DESCENDING : HomeView.Order.ASCENDING)
                    : current.with(picked);
            if (forUnadded) {
                unaddedSortOverride = next;
            } else {
                view = next;
                view.save(PreferenceManager.getDefaultSharedPreferences(this));
                model = unsortedModel.sorted(view);
            }
            updateDropdownLabels();
            bindGrid(false);
        }, () -> activePopover = null);
    }

    private CharSequence sortLabel(HomeView.Sort sort) {
        switch (sort) {
            case TITLE: return getString(R.string.home_view_sort_title);
            case PLAYTIME: return getString(R.string.home_view_sort_playtime);
            case HOST_ORDER: return getString(R.string.home_view_sort_host_order);
            case LAST_PLAYED:
            default: return getString(R.string.home_view_sort_last_played);
        }
    }

    private void updateDropdownLabels() {
        HomeModel.Filter active = filterOf(model, filter);
        if (active != null) {
            CharSequence name = HomeModel.FILTER_ALL.equals(active.key)
                    ? getString(R.string.console_filter_all_platforms) : labelOf(this, active);
            platformTrigger.setText(name);
        } else {
            platformTrigger.setText(R.string.console_filter_all_platforms);
        }
        boolean forUnadded = HomeModel.FILTER_UNADDED.equals(filter);
        HomeView current = forUnadded ? HomeModel.effectiveSortForFilter(filter, view, unaddedSortOverride) : view;
        sortTrigger.setText(sortLabel(current.sort));
        platformTrigger.setContentDescription(active == null ? null : getResources().getQuantityString(
                R.plurals.console_filter_description, active.count, platformTrigger.getText(), active.count));
        sortTrigger.setContentDescription(getString(R.string.home_view_sort) + ", " + sortTrigger.getText());
        updateFactDropdowns();
    }

    boolean isSearching() {
        return search != null && search.isOpen();
    }

    void openSearch() {
        search.open(findViewById(R.id.home_search), "");
    }

    private boolean focusFirstMatch() {
        if (adapter.getItemCount() == 0) return false;
        focusCard(0, 0);
        return true;
    }

    private boolean isTelevision() {
        return GlassForm.of(this) == GlassForm.TELEVISION;
    }

    @Override
    protected void onSaveInstanceState(@NonNull Bundle out) {
        super.onSaveInstanceState(out);
        out.putString(EXTRA_FILTER, filter);
        out.putString(STATE_FOCUSED, focusedKey);
        factFilter.save(out);
        if (unaddedSortOverride != null) {
            out.putString("unaddedSort", unaddedSortOverride.sort.name());
            out.putString("unaddedOrder", unaddedSortOverride.order.name());
        }
        if (isSearching()) out.putString(STATE_QUERY, search.query());
    }

    @Override
    protected void onResume() {
        super.onResume();
        shown = true;
        CoverGlide.arriveHome(this);
        ShellBar.refresh(this);
        feed.prune();
        feed.resume();
        refreshedSignature = null;
        scheduleReload();
        handler.removeCallbacks(followUpRefresh);
        if (pausedOnce) {
            handler.postDelayed(followUpRefresh, RESUME_REFRESH_MS);
        }
    }

    @Override
    protected void onPause() {
        shown = false;
        CoverGlide.end(this);
        pausedOnce = true;
        feed.pause();
        handler.removeCallbacks(followUpRefresh);
        handler.removeCallbacks(reload);
        firstLoadDue = false;
        super.onPause();
    }

    @Override
    protected void onDestroy() {
        if (capsule != null) {
            capsule.dismiss();
        }
        if (activePopover != null) {
            activePopover.dismiss();
            activePopover = null;
        }
        handler.removeCallbacksAndMessages(null);
        if (factFilter != null) factFilter.destroy();
        hostActions.destroy();
        feed.unbind();
        worker.shutdownNow();
        if (covers != null) covers.release();
        super.onDestroy();
    }

    @Override
    public void onHostsChanged() {
        // Every poll reports its PC, changed or not; only news is worth reading the library and binding the grid for.
        if (drawn.changed(feed.hosts(), false)) scheduleReload();
    }

    /** Every report waits for the ones right after it, but none puts off the first load, and nothing waits once every PC is known. */
    private void scheduleReload() {
        long delay = DEBOUNCE_MS;
        if (!loadStarted && feed.uniqueId() != null) {
            if (!feed.waiting()) delay = 0;
            else if (firstLoadDue) return;
            firstLoadDue = true;
        }
        handler.removeCallbacks(reload);
        handler.postDelayed(reload, delay);
    }

    /** On the worker: this reads the app's certificate and key, which takes a slow device a while. */
    private ConsoleRepository openRepository(String uniqueId) {
        ConsoleRepository open = repository;
        if (open == null) repository = open = createRepository(uniqueId);
        return open;
    }

    private void reloadNow() {
        firstLoadDue = false;
        if (!shown || isFinishing() || isDestroyed()) return;
        String uniqueId = feed.uniqueId();
        if (uniqueId == null) return;
        loadStarted = true;
        if (repository == null && covers == null) {
            covers = new CoverLoaders(this, uniqueId, COVER_WIDTH_DP);
            env.covers = covers;
        }
        final List<ComputerDetails> hosts = feed.hosts();
        drawn.set(hosts, false);
        final String signature = ConsoleHomeActivity.signature(hosts);
        final boolean refresh = !signature.equals(refreshedSignature);
        refreshedSignature = signature;
        final int mine = ++generation;
        final Set<String> online = onlineOf(hosts);
        final String hostFilter = HomeHostFilter.chosen(this);
        if (refresh) loading.setVisibility(View.VISIBLE);
        worker.execute(() -> {
            try {
                ConsoleRepository repo = openRepository(uniqueId);
                HomeModel cached = HomeModel.of(repo.cached(hosts), online, HomeModel.launchDenied(hosts), hostFilter);
                show(mine, cached, cached.sorted(view), !refresh);
                if (refresh) {
                    ConsoleSnapshot fresh = repo.refresh(hosts);
                    HomeModel freshModel = HomeModel.of(fresh, online, HomeModel.launchDenied(hosts), hostFilter);
                    show(mine, freshModel, freshModel.sorted(view), true);
                    redrawAtNextPoll(mine);
                }
            } catch (InterruptedException e) {
                Thread.currentThread().interrupt();
                clearRefreshedSignature(mine);
                redrawAtNextPoll(mine);
            } catch (RuntimeException e) {
                LimeLog.warning("All games could not load: " + e);
                clearRefreshedSignature(mine);
                show(mine, HomeModel.empty(), HomeModel.empty(), true);
                redrawAtNextPoll(mine);
            }
        });
    }

    /** Clears the refreshed signature if no newer reload took over, so the next poll retries the refresh. */
    private void clearRefreshedSignature(int mine) {
        runOnUiThread(() -> {
            if (mine == generation) refreshedSignature = null;
        });
    }

    /** A read of the PCs changed what is saved, and a failed load drew nothing: the next poll draws again, once. */
    private void redrawAtNextPoll(int mine) {
        runOnUiThread(() -> {
            if (mine == generation) drawn.forget();
        });
    }

    private static Set<String> onlineOf(List<ComputerDetails> hosts) {
        Set<String> online = new HashSet<>();
        for (ComputerDetails host : hosts) {
            if (host.state == ComputerDetails.State.ONLINE) online.add(host.uuid);
        }
        return online;
    }

    private void show(int mine, HomeModel raw, HomeModel next, boolean done) {
        runOnUiThread(() -> {
            if (mine != generation || isFinishing() || isDestroyed()) return;
            unsortedModel = raw;
            model = next;
            if (done) {
                loaded = true;
                loading.setVisibility(View.GONE);
            }
            // A filter the library no longer has (the last game of a store went) falls back to All once it has loaded.
            if (loaded && !next.filters.isEmpty() && filterOf(next, filter) == null) filter = HomeModel.FILTER_ALL;
            capsule.show(next);
            updateDropdownLabels();
            bindGrid(false);
            if (done) factFilter.loadFacts();
        });
    }

    static HomeModel.Filter filterOf(HomeModel model, String key) {
        for (HomeModel.Filter f : model.filters) {
            if (f.key.equals(key)) return f;
        }
        return null;
    }

    /** The cards a filter shows, in the order All games lists them. */
    static List<HomeModel.GameCard> cardsOf(HomeModel model, String filter) {
        return model.cardsUnder(filter);
    }

    /** The cards a filter shows whose titles have every word of the search, in Home's search's order; all without one. */
    static List<HomeModel.GameCard> cardsOf(HomeModel model, String filter, String query) {
        List<HomeModel.GameCard> cards = cardsOf(model, filter);
        return query.trim().isEmpty() ? cards : HomeSearch.matches(cards, query);
    }

    /** A chip's name: All, Installed, Games, the store's or collection's, Other apps, Not added or Hidden. */
    static CharSequence labelOf(Context context, HomeModel.Filter f) {
        if (f.storeName != null) return f.storeName;
        switch (f.key) {
            case HomeModel.FILTER_INSTALLED:
                return context.getString(R.string.console_filter_installed);
            case HomeModel.FILTER_NOT_INSTALLED:
                return context.getString(R.string.console_chip_not_installed);
            case HomeModel.FILTER_GAMES:
                return context.getString(R.string.console_row_games);
            case HomeModel.FILTER_OTHER:
                return context.getString(R.string.console_row_other);
            case HomeModel.FILTER_UNADDED:
                return context.getString(R.string.console_chip_not_added);
            case HomeModel.FILTER_NO_COLLECTION:
                return context.getString(R.string.console_row_no_collection);
            case HomeModel.FILTER_HIDDEN:
                return context.getString(R.string.console_filter_hidden);
            default:
                return context.getString(R.string.console_filter_all);
        }
    }

    private void choose(String key) {
        if (key.equals(filter)) return;
        filter = key;
        updateDropdownLabels();
        bindGrid(true);
    }

    /** Shows the filter's cards; the focused card keeps focus across a refresh, a new filter starts at the top. */
    private void bindGrid(boolean newFilter) {
        // By key, not by the focused view's position: a bind that comes before the grid laid out the last one has
        // no position for it (the cached library, then a refresh that answers at once).
        String before = list.hasFocus() ? focusedKey : null;
        int at = focusedAt;
        String query = search == null ? "" : search.query();
        List<HomeModel.GameCard> filtered = HomeModel.FILTER_UNADDED.equals(filter) && unaddedSortOverride != null
                ? (query.trim().isEmpty() ? model.cardsUnder(filter, unaddedSortOverride)
                        : HomeSearch.matches(model.cardsUnder(filter, unaddedSortOverride), query))
                : cardsOf(model, filter, query);
        List<ShelfAdapter.Item> items = new ArrayList<>();
        for (HomeModel.GameCard card : factFilter.withFacts(filtered)) {
            items.add(new ShelfAdapter.Item(card.key, card, null));
        }
        adapter.setItems(SHELF, items);
        head.setCount(items.isEmpty() ? null : NumberFormat.getIntegerInstance().format(items.size()));
        boolean none = items.isEmpty();
        ((TextView) empty).setText(query.trim().isEmpty() ? R.string.console_all_games_empty : R.string.library_no_matches);
        empty.setVisibility(none && loaded ? View.VISIBLE : View.GONE);
        if (newFilter) {
            grid.scrollToPosition(0);
            showFocused(null);
        }
        if (before != null) {
            int target = adapter.positionOfKey(before);
            if (target < 0) target = Math.min(at, items.size() - 1);
            if (target >= 0) focusCard(target, 0);
            else platformTrigger.requestFocus();
            return;
        }
        if (focusPending && !list.isInTouchMode()) {
            if (!none) {
                focusPending = false;
                // The first game, or the one that had focus before Android made this screen again.
                focusCard(Math.max(0, adapter.positionOfKey(focusedKey)), 0);
            } else if (loaded) {
                focusPending = false;
                platformTrigger.requestFocus();
            }
        }
    }

    private void focusCard(int position, int attempt) {
        focusCard(position, attempt, ++focusTicket);
    }

    private void focusCard(int position, int attempt, int ticket) {
        list.post(() -> {
            if (ticket != focusTicket) return;
            RecyclerView.ViewHolder holder = list.findViewHolderForAdapterPosition(position);
            if (holder != null) {
                if (!holder.itemView.hasFocus()) holder.itemView.requestFocus();
                else showFocused(adapter.item(position).game);
            } else if (attempt < 3) {
                grid.scrollToPosition(position);
                focusCard(position, attempt + 1, ticket);
            }
        });
    }

    /** A TV's covers have no names: the head has the one of the game the keys are on, and what is worth knowing about it. */
    private void showFocused(HomeModel.GameCard card) {
        if (!isTelevision()) return;
        head.setName(card == null ? null : card.title);
        head.setAbout(card == null ? null : ShelfAdapter.CardHolder.metaOf(this, card));
        head.setNamed(card != null);
    }

    private void askFavourite(HomeModel.GameCard card) {
        if (repository == null || card.notAdded()) return;
        boolean remove = card.favourite;
        List<ConsoleSnapshot.Source> copies = model.copiesOf(card);
        boolean hide = !card.hidden();
        CharSequence star = getString(remove ? R.string.console_favourite_remove : R.string.console_favourite_add);
        CharSequence hiding = getString(hide ? R.string.applist_menu_hide_app : R.string.applist_menu_show_app);
        CharSequence openPlay = OpenPlay.menuLabel(this, card.hostUuid, card.appId,
                card.source != null ? card.source.stableId() : "");
        List<CharSequence> labels = new ArrayList<>();
        List<Runnable> actions = new ArrayList<>();
        labels.add(star);
        actions.add(() -> setFavourite(card, !remove));
        labels.add(openPlay);
        actions.add(() -> OpenPlay.toggle(this, card.hostUuid, card.hostName, card.appId,
                card.source != null ? card.source.stableId() : "", card.title));
        labels.add(getString(R.string.picture_choose));
        actions.add(() -> pictures.open(PictureChoice.of(card.title, card.hostUuid, card.appId, card.source, copies)));
        ComputerDetails linked = feed.host(card.hostUuid);
        if (PlayLinks.offered(this, linked)) {
            labels.add(getString(R.string.play_link_copy));
            actions.add(() -> PlayLinks.copy(this, linked, card.source, card.appId, card.title));
        }
        if (!copies.isEmpty()) {
            labels.add(hiding);
            actions.add(() -> setHidden(copies, hide));
        }
        UiHelper.showDialog(this, new NavigationDialogBuilder(this)
                .setTitle(card.title)
                .setItems(labels.toArray(new CharSequence[0]), (dialog, which) -> actions.get(which).run())
                .setNegativeButton(android.R.string.cancel, null).create());
    }

    private void setHidden(List<ConsoleSnapshot.Source> copies, boolean hide) {
        final ConsoleRepository repo = repository;
        if (repo == null) return;
        worker.execute(() -> {
            try {
                repo.setHidden(copies, hide);
            } catch (RuntimeException e) {
                LimeLog.warning("All games could not hide a game: " + e);
            }
            runOnUiThread(() -> {
                for (ConsoleSnapshot.Source copy : copies) {
                    FrontendSync.appListChanged(this, feed.host(copy.hostUuid));
                }
                scheduleReload();
            });
        });
    }

    private void setFavourite(HomeModel.GameCard card, boolean starred) {
        final ConsoleRepository repo = repository;
        if (repo == null || card.notAdded()) return;
        final String key = card.source != null ? card.source.stableId() : "";
        worker.execute(() -> {
            try {
                repo.setFavourite(card.hostUuid, card.hostName, key, card.appId, card.title, starred);
            } catch (RuntimeException e) {
                LimeLog.warning("All games could not update a favourite: " + e);
            }
            runOnUiThread(this::scheduleReload);
        });
    }

    /** For tests: the filter shown now. */
    String filter() {
        return filter;
    }

    /** For tests: injects cached IGDB facts into the fact filter. */
    void putFactsForTest(java.util.Map<String, org.json.JSONObject> facts) {
        factFilter.putFactsForTest(facts);
    }
}

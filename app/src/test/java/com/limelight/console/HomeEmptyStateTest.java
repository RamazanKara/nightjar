package com.limelight.console;

import static com.limelight.nativeapi.NativeApiFixtures.nativeHost;
import static org.junit.Assert.assertEquals;
import static org.junit.Assert.assertFalse;
import static org.junit.Assert.assertNull;
import static org.junit.Assert.assertTrue;
import static org.robolectric.Shadows.shadowOf;

import android.app.Application;
import android.content.Context;
import android.content.Intent;
import android.content.ServiceConnection;
import android.os.Build;
import android.os.Looper;
import android.preference.PreferenceManager;
import android.view.View;
import android.widget.TextView;

import com.limelight.AppView;
import com.limelight.PcViewLifecycleTest;
import com.limelight.R;
import com.limelight.computers.ComputerManagerListener;
import com.limelight.computers.ComputerManagerService;
import com.limelight.nativeapi.ConsoleRepository;
import com.limelight.nvstream.http.ComputerDetails;
import com.limelight.nvstream.http.PairingManager;
import com.limelight.preferences.GlPreferences;

import org.junit.After;
import org.junit.Before;
import org.junit.Rule;
import org.junit.Test;
import org.junit.rules.TemporaryFolder;
import org.junit.runner.RunWith;
import org.robolectric.Robolectric;
import org.robolectric.RobolectricTestRunner;
import org.robolectric.RuntimeEnvironment;
import org.robolectric.android.controller.ActivityController;
import org.robolectric.annotation.Config;
import org.robolectric.util.ReflectionHelpers;

import java.time.Duration;
import java.util.concurrent.ExecutorService;
import java.util.concurrent.TimeUnit;

/** "No PCs yet" on a start: only once no saved, paired PC is left to answer, never while one still may. */
@RunWith(RobolectricTestRunner.class)
@Config(sdk = 28, application = Application.class, qualifiers = "television",
        shadows = PcViewLifecycleTest.NoNativeMoonBridge.class, instrumentedPackages = "com.limelight.nvstream.jni")
public class HomeEmptyStateTest {
    @Rule public TemporaryFolder temporary = new TemporaryFolder();

    static ConsoleRepository repository;
    /** The bind "works" but the manager never connects, as when it hangs on its start. */
    static boolean managerHangs;

    /** Home without the computer manager service, over the test's repository. */
    public static class Home extends ConsoleHomeActivity {
        final java.util.List<String> invalidated = new java.util.ArrayList<>();
        final java.util.List<String> polls = new java.util.concurrent.CopyOnWriteArrayList<>();
        final java.util.List<String> woken = new java.util.concurrent.CopyOnWriteArrayList<>();
        @Override protected void sendWake(ComputerDetails pc) { woken.add(pc.uuid); }
        /** The real check would ask GitHub. */
        @Override protected void checkForUpdates() { }

        @Override public boolean bindService(Intent intent, ServiceConnection connection, int flags) {
            return managerHangs;
        }

        @Override public void unbindService(ServiceConnection connection) { }

        @Override protected ConsoleRepository createRepository(String uniqueId) {
            return repository;
        }
    }

    private Context context;
    private ConsoleRig rig;
    private ActivityController<Home> controller;

    @Before
    public void setUp() throws Exception {
        context = RuntimeEnvironment.getApplication();
        PreferenceManager.getDefaultSharedPreferences(context).edit().clear().commit();
        GlPreferences gl = GlPreferences.readPreferences(context);
        gl.savedFingerprint = Build.FINGERPRINT;
        gl.glRenderer = "Test renderer";
        gl.writePreferences();
        rig = new ConsoleRig(temporary.newFolder());
        repository = rig.repository;
    }

    @After
    public void tearDown() {
        if (controller != null) controller.pause().stop().destroy();
        rig.close();
        repository = null;
        managerHangs = false;
        PreferenceManager.getDefaultSharedPreferences(context).edit().clear().commit();
    }

    /** The PC as the manager reads it back from its saved list on a start: paired once, not polled yet. */
    private static ComputerDetails savedTower() {
        ComputerDetails saved = nativeHost("tower", "Tower", false);
        saved.state = null;
        saved.pairState = null;
        return saved;
    }

    /** Opens Home with a manager that reports {@code saved} when polling starts, as the real one does. */
    private Home open(ComputerDetails... saved) {
        controller = createHome(saved);
        return controller.get();
    }

    static ActivityController<Home> createHome(ComputerDetails... saved) {
        ActivityController<Home> controller = Robolectric.buildActivity(Home.class).create();
        Home home = controller.get();
        HostFeed feed = ReflectionHelpers.getField(home, "feed");
        ReflectionHelpers.setField(feed, "binder", new ComputerManagerService().new ComputerManagerBinder() {
            @Override public boolean isPersistent() { return false; }
            @Override public void startPolling(ComputerManagerListener listener) {
                for (ComputerDetails details : saved) listener.notifyComputerUpdated(details);
            }
            @Override public void stopPolling() { }
            @Override public void invalidateStateForComputer(String uuid) { home.invalidated.add(uuid); }
            @Override public ComputerDetails pollComputerNow(String uuid) {
                home.polls.add(uuid);
                return getComputer(uuid);
            }
            @Override public String getUniqueId() { return "unique"; }
            @Override public ComputerDetails getComputer(String uuid) {
                for (ComputerDetails details : saved) if (details.uuid.equals(uuid)) return details;
                return null;
            }
            @Override public void waitForPollingStopped() { }
        });
        controller.start().resume().visible();
        return controller;
    }

    /** Past the settle delay, then every load Home started and what it posts back. */
    static void settle(Home home) throws Exception {
        ExecutorService worker = ReflectionHelpers.getField(home, "worker");
        for (int i = 0; i < 3; i++) {
            shadowOf(Looper.getMainLooper()).idleFor(Duration.ofMillis(2000));
            worker.submit(() -> { }).get(5, TimeUnit.SECONDS);
            shadowOf(Looper.getMainLooper()).idle();
        }
    }

    private static boolean shows(Home home, int id) {
        return home.findViewById(id).getVisibility() == View.VISIBLE;
    }

    @Test
    public void withNoSavedPcHomeSaysSoOnceItSettles() throws Exception {
        Home home = open();
        settle(home);
        assertTrue("no PC saved: nothing to wait for", shows(home, R.id.console_empty));
        assertFalse(shows(home, R.id.console_loading));
    }

    /**
     * Review, TV preview: the focused Open PCs button showed only its ring's corners, with dark squares at them: the empty
     * state clipped the ring and halo the button draws outside its bounds. Nothing between it and the screen cuts them now.
     */
    @Test
    @Config(qualifiers = "w960dp-h540dp-land-television-xhdpi")
    public void onATvTheOpenPcsButtonsRingAndHaloAreDrawnWhole() throws Exception {
        ringAndHaloDrawnWhole();
    }

    @Test
    @Config(qualifiers = "w411dp-h891dp-port-xxhdpi")
    public void onAPhoneTooTheOpenPcsButtonsRingAndHaloAreDrawnWhole() throws Exception {
        ringAndHaloDrawnWhole();
    }

    private void ringAndHaloDrawnWhole() throws Exception {
        Home home = open();
        settle(home);
        assertTrue(shows(home, R.id.console_empty));
        View root = home.getWindow().getDecorView();
        android.util.DisplayMetrics metrics = home.getResources().getDisplayMetrics();
        root.measure(View.MeasureSpec.makeMeasureSpec(metrics.widthPixels, View.MeasureSpec.EXACTLY),
                View.MeasureSpec.makeMeasureSpec(metrics.heightPixels, View.MeasureSpec.EXACTLY));
        root.layout(0, 0, metrics.widthPixels, metrics.heightPixels);
        View button = home.findViewById(R.id.console_empty_hosts);
        assertTrue("laid out", button.getWidth() > 0);
        android.content.res.Resources res = home.getResources();
        float reach = res.getDimension(R.dimen.glass_ring_gap) + res.getDimension(R.dimen.glass_ring_width);
        android.graphics.RectF drawn = new android.graphics.RectF(-reach, -reach, button.getWidth() + reach, button.getHeight() + reach);
        // Focused, the button grows about its centre, and the ring and halo with it.
        float grown = androidx.core.content.res.ResourcesCompat.getFloat(res, R.dimen.nj_focus_scale_control);
        android.graphics.Matrix transform = new android.graphics.Matrix();
        transform.setScale(grown, grown, button.getWidth() / 2f, button.getHeight() / 2f);
        View child = button;
        for (android.view.ViewParent p = button.getParent(); p instanceof android.view.ViewGroup; p = p.getParent()) {
            android.view.ViewGroup parent = (android.view.ViewGroup) p;
            String where = parent.getClass().getSimpleName() + " " + idOf(parent) + " cuts " + drawn.toShortString();
            if (parent.getClipChildren()) {
                assertTrue(where + " at its child's bounds",
                        drawn.left >= 0 && drawn.top >= 0 && drawn.right <= child.getWidth() && drawn.bottom <= child.getHeight());
            }
            (child == button ? transform : child.getMatrix()).mapRect(drawn);
            drawn.offset(child.getLeft(), child.getTop());
            boolean padded = parent.getPaddingLeft() > 0 || parent.getPaddingTop() > 0 || parent.getPaddingRight() > 0
                    || parent.getPaddingBottom() > 0;
            if (parent.getClipToPadding() && padded) {
                int x = parent.getScrollX(), y = parent.getScrollY();
                assertTrue(where + " at its padding", drawn.left >= x + parent.getPaddingLeft()
                        && drawn.top >= y + parent.getPaddingTop()
                        && drawn.right <= x + parent.getWidth() - parent.getPaddingRight()
                        && drawn.bottom <= y + parent.getHeight() - parent.getPaddingBottom());
            }
            drawn.offset(-parent.getScrollX(), -parent.getScrollY());
            child = parent;
        }
    }

    private static String idOf(View view) {
        return view.getId() == View.NO_ID || view.getId() < 0x01000000 ? "" : view.getResources().getResourceEntryName(view.getId());
    }

    @Test
    public void aSavedPcThatHasNotAnsweredKeepsHomeLoadingNotEmpty() throws Exception {
        rig.transport.reply("tower", "library", com.limelight.nativeapi.NativeApiFixtures.ok(
                com.limelight.nativeapi.NativeApiFixtures.library("r1",
                        com.limelight.nativeapi.NativeApiFixtures.game("steam:11", 11, "Portal", "steam:11", false))));
        Home home = open(savedTower());
        settle(home);
        assertFalse("the saved PC may still answer", shows(home, R.id.console_empty));
        assertTrue("Home says it is still loading", shows(home, R.id.console_loading));
        // Its first answer: paired and awake. Its games come, and "No PCs yet" never showed.
        HostFeed feed = ReflectionHelpers.getField(home, "feed");
        feed.update(nativeHost("tower", "Tower", true));
        settle(home);
        assertFalse(shows(home, R.id.console_empty));
        assertFalse("Home has its games", ReflectionHelpers.<HomeModel>getField(home, "model").library.isEmpty());
        // Beside games the PC stands in the frame's picker, not on a card.
        assertFalse(hasHostCard(home, "tower"));
        assertTrue(shows(home, R.id.home_pc));
        assertFalse(feed.waiting());
    }

    @Test
    public void savedGamesDoNotClaimAPcIsOfflineWhenJustTheLibraryFailed() {
        HomeModel.HostCard online = new HomeModel.HostCard("tower", "Tower", HomeModel.HostLine.SAVED_GAMES, 3, true);
        HomeModel.HostCard offline = new HomeModel.HostCard("tower", "Tower", HomeModel.HostLine.SAVED_GAMES, 3, false);
        assertEquals(context.getString(R.string.console_host_cached_games, 3), ShelfAdapter.CardHolder.hostLine(context, online));
        assertEquals(context.getString(R.string.console_host_saved_games, 3), ShelfAdapter.CardHolder.hostLine(context, offline));
    }

    @Test
    public void aSavedPcIsWaitedForOnlyUntilItsFirstAnswer() {
        ComputerDetails saved = savedTower();
        assertTrue(HostFeed.waitsForFirstAnswer(saved));
        ComputerDetails unpaired = savedTower();
        unpaired.serverCert = null;
        assertFalse("never paired: nothing to wait for", HostFeed.waitsForFirstAnswer(unpaired));
        ComputerDetails answered = savedTower();
        answered.state = ComputerDetails.State.OFFLINE;
        assertFalse("its poll has answered", HostFeed.waitsForFirstAnswer(answered));
        ComputerDetails expired = nativeHost("tower", "Tower", true);
        expired.state = ComputerDetails.State.UNKNOWN;
        assertFalse("paired, its state only timed out", HostFeed.waitsForFirstAnswer(expired));
    }

    @Test
    public void theFeedWaitsUntilEverySavedPcAnsweredAndAnOfflineOneStaysPaired() throws Exception {
        Home home = open(savedTower());
        HostFeed feed = ReflectionHelpers.getField(home, "feed");
        assertTrue(feed.waiting());
        assertEquals("saved paired PC is exposed immediately for cached greyed rendering", 1, feed.hosts().size());
        assertEquals(ComputerDetails.State.OFFLINE, feed.hosts().get(0).state);
        assertEquals(PairingManager.PairState.PAIRED, feed.hosts().get(0).pairState);
        ComputerDetails offline = savedTower();
        offline.state = ComputerDetails.State.OFFLINE;
        feed.update(offline);
        assertFalse("it answered", feed.waiting());
        assertEquals(1, feed.hosts().size());
        ComputerDetails shown = feed.hosts().get(0);
        assertEquals(ComputerDetails.State.OFFLINE, shown.state);
        assertEquals("paired as far as anyone knows", PairingManager.PairState.PAIRED, shown.pairState);
        // A PC that answers as not paired leaves Home.
        ComputerDetails unpaired = nativeHost("tower", "Tower", true);
        unpaired.pairState = PairingManager.PairState.NOT_PAIRED;
        feed.update(unpaired);
        assertTrue(feed.hosts().isEmpty());
    }

    /** nightjar#7: saved paired PCs render cached greyed apps immediately on startup while reachability checks run. */
    @Test
    public void aSavedPcWithCachedGamesRendersGreyedAppsImmediatelyBeforeFirstAnswer() throws Exception {
        cachedGamesBeforeFirstAnswer();
    }

    @Test
    @Config(qualifiers = "w960dp-h540dp-land-television-xhdpi")
    public void aTvWithCachedGamesShowsThePcInItsPickerDuringTheFirstCheck() throws Exception {
        cachedGamesBeforeFirstAnswer();
    }

    @Test
    @Config(qualifiers = "w411dp-h891dp-port-xxhdpi")
    public void aPhoneWithCachedGamesShowsTheSinglePcInItsFooterDuringTheFirstCheck() throws Exception {
        cachedGamesBeforeFirstAnswer();
    }

    private void cachedGamesBeforeFirstAnswer() throws Exception {
        rig.transport.reply("tower", "library", com.limelight.nativeapi.NativeApiFixtures.ok(
                com.limelight.nativeapi.NativeApiFixtures.library("r1",
                        com.limelight.nativeapi.NativeApiFixtures.game("steam:11", 11, "Portal", "steam:11", false))));
        // Seed the cached library on disk from an earlier online session.
        rig.repository.refresh(java.util.Collections.singletonList(nativeHost("tower", "Tower", true)));

        Home home = open(savedTower());
        // Let only the initial cached load run (well before the 10 s WAIT_LIMIT_MS timeout).
        ExecutorService worker = ReflectionHelpers.getField(home, "worker");
        shadowOf(Looper.getMainLooper()).idleFor(Duration.ofMillis(400));
        worker.submit(() -> { }).get(5, TimeUnit.SECONDS);
        shadowOf(Looper.getMainLooper()).idle();

        HostFeed feed = ReflectionHelpers.getField(home, "feed");
        assertTrue("background reachability check is still running", feed.waiting());
        assertFalse("not hidden behind an empty screen", shows(home, R.id.console_empty));
        assertFalse("beside games a PC has no card", hasHostCard(home, "tower"));
        assertTrue("the saved PC is in the frame's picker", shows(home, R.id.home_pc));
        HomeModel model = ReflectionHelpers.getField(home, "model");
        assertFalse("cached games are populated immediately", model.library.isEmpty());
        assertEquals("Portal", model.library.get(0).title);
        assertTrue("cached games render greyed/away while host has not answered online",
                OfflineLook.allAway(model.library.get(0).hostUuids, feed::host));

        // Once the PC answers online, waiting ends and games un-grey.
        feed.update(nativeHost("tower", "Tower", true));
        settle(home);
        assertFalse(feed.waiting());
        assertFalse(shows(home, R.id.console_loading));
        assertFalse("games are full-brightness once online",
                OfflineLook.allAway(model.library.get(0).hostUuids, feed::host));
    }

    /** Whether Home has a card for the host: on a TV's shelves, or a phone's list. */
    private static boolean hasHostCard(Home home, String uuid) {
        ConsoleHomeAdapter shelves = ReflectionHelpers.getField(home, "shelves");
        if (shelves != null) return shelves.positionOfKey("host:" + uuid) != null;
        ConsoleHomeListAdapter adapter = ReflectionHelpers.getField(home, "adapter");
        return adapter.positionOfKey("host:" + uuid) >= 0;
    }

    @Test
    public void aSavedPcThatAnswersOfflineWithNothingSavedIsAnOfflineCardWithWake() throws Exception {
        offlineCardWithWake();
    }

    @Test
    @Config(qualifiers = "w411dp-h891dp-port-xxhdpi")
    public void onAPhoneTooASavedOfflinePcIsACardWithWake() throws Exception {
        offlineCardWithWake();
    }

    @Test
    public void inTheListLayoutTooASavedOfflinePcIsACardWithWake() throws Exception {
        PreferenceManager.getDefaultSharedPreferences(context).edit().putString(HomeView.KEY_LAYOUT, "list").commit();
        offlineCardWithWake();
    }

    @Test
    @Config(qualifiers = "w411dp-h891dp-port-xxhdpi")
    public void inAPhonesListLayoutTooASavedOfflinePcIsACardWithWake() throws Exception {
        PreferenceManager.getDefaultSharedPreferences(context).edit().putString(HomeView.KEY_LAYOUT, "list").commit();
        offlineCardWithWake();
    }

    private void offlineCardWithWake() throws Exception {
        ComputerDetails saved = savedTower();
        saved.macAddress = "aa:bb:cc:dd:ee:ff";
        Home home = open(saved);
        settle(home);
        HostFeed feed = ReflectionHelpers.getField(home, "feed");
        ComputerDetails offline = new ComputerDetails(saved);
        offline.state = ComputerDetails.State.OFFLINE;
        feed.update(offline);
        settle(home);
        assertTrue("the paired PC has recovery choices", shows(home, R.id.console_empty));
        assertEquals(home.getString(R.string.console_empty_wake_pc), label(home, R.id.library_retry));
        assertEquals("Tower", label(home, R.id.console_empty_title));
        assertFalse(shows(home, R.id.console_empty_add));
        assertFalse(shows(home, R.id.console_loading));
        assertTrue("its card", hasHostCard(home, "tower"));
        assertTrue("and Wake", HostWaker.canWake(home, feed.host("tower")));
        assertTrue(shows(home, R.id.library_check_again));
        assertEquals(home.getString(R.string.files_refresh), label(home, R.id.library_check_again));
    }

    @Test
    public void anUnpairedPcThatIsAwayIsNotACard() throws Exception {
        // Unpairing (or a poll that answered "not paired") forgot its certificate; then it went away.
        ComputerDetails unpaired = savedTower();
        unpaired.serverCert = null;
        Home home = open(unpaired);
        settle(home);
        HostFeed feed = ReflectionHelpers.getField(home, "feed");
        ComputerDetails offline = new ComputerDetails(unpaired);
        offline.state = ComputerDetails.State.OFFLINE;
        feed.update(offline);
        settle(home);
        assertFalse("not paired: no card", hasHostCard(home, "tower"));
        assertNull(feed.host("tower"));
        assertFalse(feed.waiting());
        assertTrue(shows(home, R.id.console_empty));
    }

    @Test
    public void aSavedPcThatNeverAnswersShowsOfflineAfterTheLimitNotAnEndlessBar() throws Exception {
        Home home = open(savedTower());
        settle(home);
        assertTrue(shows(home, R.id.console_loading));
        shadowOf(Looper.getMainLooper()).idleFor(Duration.ofSeconds(10));
        settle(home);
        HostFeed feed = ReflectionHelpers.getField(home, "feed");
        assertFalse(feed.waiting());
        assertFalse("the bar stops", shows(home, R.id.console_loading));
        assertTrue(shows(home, R.id.console_empty));
        assertEquals(home.getString(R.string.console_pc_off_title), label(home, R.id.app_list_status));
        assertEquals(home.getString(R.string.console_pc_off_body), label(home, R.id.console_empty_body));
        assertTrue("the PC shows offline", hasHostCard(home, "tower"));
        assertEquals(ComputerDetails.State.OFFLINE, feed.host("tower").state);
    }

    @Test
    public void aManagerThatNeverBecomesReadyOffersRetryWithoutClaimingNoPcs() throws Exception {
        managerHangs = true;
        controller = Robolectric.buildActivity(Home.class).setup().visible();
        Home home = controller.get();
        settle(home);
        assertTrue("still waiting for the manager", shows(home, R.id.console_loading));
        assertFalse(shows(home, R.id.console_empty));
        shadowOf(Looper.getMainLooper()).idleFor(Duration.ofSeconds(10));
        settle(home);
        assertFalse("the bar stops", shows(home, R.id.console_loading));
        assertTrue("Home says what it knows, with its way to the PCs", shows(home, R.id.console_empty));
        assertEquals(home.getString(R.string.error_manager_not_running), label(home, R.id.app_list_status));
        assertTrue(home.findViewById(R.id.library_retry).performClick());
        assertTrue(shows(home, R.id.console_loading));
        shadowOf(Looper.getMainLooper()).idleFor(Duration.ofSeconds(11));
        settle(home);
        assertFalse(shows(home, R.id.console_loading));
    }

    static String label(Home home, int id) {
        return ((TextView) home.findViewById(id)).getText().toString();
    }

    @Test
    public void emptyNativePcRefreshesOnTheSameScreenEvenAfterAListPermissionChange() throws Exception {
        ComputerDetails pc = nativeHost("studio", "Studio PC", true);
        rig.transport.reply("studio", "library", com.limelight.nativeapi.NativeApiFixtures.ok(
                com.limelight.nativeapi.NativeApiFixtures.library("empty")));
        Home home = open(pc);
        settle(home);
        assertTrue(home.findViewById(R.id.console_empty_body).isShown());
        assertEquals(home.getString(R.string.library_empty_hint), label(home, R.id.console_empty_body));
        assertEquals(home.getString(R.string.library_refresh), label(home, R.id.library_retry));
        rig.transport.calls.clear();
        home.findViewById(R.id.library_retry).performClick();
        settle(home);
        assertTrue(rig.transport.calls.contains("studio|library"));
        assertEquals(java.util.List.of("studio"), home.invalidated);

        HostFeed feed = ReflectionHelpers.getField(home, "feed");
        ComputerDetails denied = new ComputerDetails(pc);
        denied.permission = 0;
        feed.update(denied);
        settle(home);
        assertEquals(home.getString(R.string.applist_permission_required), label(home, R.id.app_list_status));
        assertFalse(home.findViewById(R.id.console_empty_body).isShown());
        home.findViewById(R.id.library_retry).performClick();
        settle(home);
        assertEquals(2, home.invalidated.size());
        rig.transport.calls.clear();
        feed.update(pc);
        settle(home);
        assertTrue("a restored grant causes a live read", rig.transport.calls.contains("studio|library"));
        assertEquals(home.getString(R.string.library_no_apps), label(home, R.id.app_list_status));
        assertNull(shadowOf(home).getNextStartedActivity());
    }

    @Test
    public void missingClassicCacheOpensThePcLibraryWithoutResumingTheRunningGame() throws Exception {
        ComputerDetails pc = com.limelight.nativeapi.NativeApiFixtures.classicHost("studio", "Studio PC");
        pc.runningGameId = 7;
        Home home = open(pc);
        settle(home);
        assertEquals(home.getString(R.string.library_open), label(home, R.id.library_retry));
        home.findViewById(R.id.library_retry).performClick();
        Intent library = shadowOf(home).getNextStartedActivity();
        assertEquals(AppView.class.getName(), library.getComponent().getClassName());
        assertEquals("studio", library.getStringExtra(AppView.UUID_EXTRA));
        assertNull(shadowOf(home).getNextStartedActivity());
    }

    @Test @Config(qualifiers = "w393dp-h851dp-port-xhdpi")
    public void aFailedLibraryOffersRetryAndDoesNotCoverAnActiveSearch() throws Exception {
        rig.transport.unreachable("studio");
        Home home = open(nativeHost("studio", "Studio PC", true));
        settle(home);
        assertEquals(home.getString(R.string.applist_load_failed), label(home, R.id.app_list_status));
        home.findViewById(R.id.home_search).performClick();
        assertFalse(home.findViewById(R.id.library_retry).isShown());
        settle(home);
        assertTrue(home.findViewById(R.id.home_search_bar).isShown());
        home.getOnBackPressedDispatcher().onBackPressed();
        assertTrue(home.findViewById(R.id.library_retry).isShown());
        rig.transport.reply("studio", "library", com.limelight.nativeapi.NativeApiFixtures.ok(
                com.limelight.nativeapi.NativeApiFixtures.library("empty")));
        home.findViewById(R.id.library_retry).performClick();
        settle(home);
        assertEquals(home.getString(R.string.library_no_apps), label(home, R.id.app_list_status));
    }

    @Test
    public void anOutdatedWakePressCannotWakeAnUnpairedPcOrOverrideTheSetting() throws Exception {
        ComputerDetails pc = nativeHost("studio", "Studio PC", false);
        pc.macAddress = "02:00:00:00:00:01";
        Home home = open(pc);
        settle(home);
        assertEquals(home.getString(R.string.console_empty_wake_pc), label(home, R.id.library_retry));
        PreferenceManager.getDefaultSharedPreferences(home).edit()
                .putBoolean(com.limelight.preferences.PreferenceConfiguration.WAKE_ON_LAN_PREF_STRING, false).commit();
        home.findViewById(R.id.library_retry).performClick();
        settle(home);
        assertTrue(home.woken.isEmpty());
        assertEquals(home.getString(R.string.files_refresh), label(home, R.id.library_retry));
        assertEquals(java.util.List.of("studio"), home.invalidated);
        HostFeed feed = ReflectionHelpers.getField(home, "feed");
        home.findViewById(R.id.library_retry).performClick();
        HomeShellCase.await(() -> !feed.rechecking());
        assertEquals(java.util.List.of("studio"), home.polls);
        feed.forget("studio");
        home.findViewById(R.id.library_retry).performClick();
        settle(home);
        assertTrue(home.woken.isEmpty());
        assertEquals(java.util.List.of("studio"), home.polls);
        assertEquals(java.util.List.of("studio"), home.invalidated);
        assertEquals(home.getString(R.string.console_empty_title), label(home, R.id.console_empty_title));
    }

    @Test
    @Config(qualifiers = "w411dp-h891dp-port-xxhdpi")
    public void whileSettlingWithNoSavedPcsHomeShowsLoadingInsteadOfBlankCanvas() throws Exception {
        Home home = open();
        ExecutorService worker = ReflectionHelpers.getField(home, "worker");
        // Let the initial cached/refresh load finish BEFORE the 1500ms settle timer expires.
        shadowOf(Looper.getMainLooper()).idleFor(Duration.ofMillis(400));
        worker.submit(() -> { }).get(5, TimeUnit.SECONDS);
        shadowOf(Looper.getMainLooper()).idle();
        assertTrue("loading stays visible while settling instead of flashing a blank screen", shows(home, R.id.console_loading));
        assertFalse(shows(home, R.id.console_empty));
        settle(home);
        assertFalse(shows(home, R.id.console_loading));
        assertTrue(shows(home, R.id.console_empty));
    }

    @Test
    @Config(qualifiers = "w411dp-h891dp-port-xxhdpi")
    public void whenPairedHostsExistButModelIsEmptyAfterSettleHomeShowsEmptyStateWithOpenPcs() throws Exception {
        Home home = open();
        settle(home);
        // Simulate show() receiving an empty model even when noHosts is false (e.g., offline/unreachable refresh failure or filtered host).
        ReflectionHelpers.callInstanceMethod(home, "show",
                ReflectionHelpers.ClassParameter.from(int.class, ReflectionHelpers.getField(home, "generation")),
                ReflectionHelpers.ClassParameter.from(com.limelight.nativeapi.ConsoleSnapshot.class, com.limelight.nativeapi.ConsoleSnapshot.empty()),
                ReflectionHelpers.ClassParameter.from(HomeModel.class, HomeModel.empty()),
                ReflectionHelpers.ClassParameter.from(boolean.class, false),
                ReflectionHelpers.ClassParameter.from(boolean.class, true));
        shadowOf(Looper.getMainLooper()).idle();
        assertFalse(shows(home, R.id.console_loading));
        assertTrue("console_empty must show when settled and model is empty even with !noHosts (R-1)", shows(home, R.id.console_empty));
        View openPcs = home.findViewById(R.id.console_empty_hosts);
        assertTrue("Open PCs action is visible and focusable", openPcs.getVisibility() == View.VISIBLE && openPcs.isFocusable());
    }

    @Test
    @Config(qualifiers = "w411dp-h891dp-port-xxhdpi")
    public void invitedFriendWithNoRunningGameSeesNobodyPlayingAndKeepsButtons() throws Exception {
        ComputerDetails pc = nativeHost("studio", "Studio PC", true);
        pc.permission = ComputerDetails.PERMISSION_LIST | ComputerDetails.PERMISSION_VIEW;
        rig.transport.reply("studio", "library", com.limelight.nativeapi.NativeApiFixtures.ok(
                com.limelight.nativeapi.NativeApiFixtures.library("empty")));
        Home home = open(pc);
        settle(home);
        assertEquals(home.getString(R.string.library_nobody_playing), label(home, R.id.app_list_status));
        assertEquals(home.getString(R.string.library_nobody_playing_hint, "Studio PC"),
                label(home, R.id.console_empty_body));
        assertTrue(shows(home, R.id.library_retry));
        assertTrue(shows(home, R.id.console_empty_hosts));
    }
}

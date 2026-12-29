/** Checks that a game's page offers Create shortcut from a list read in the background, never on the UI thread. */
package com.limelight.console;

import static com.limelight.nativeapi.NativeApiFixtures.library;
import static com.limelight.nativeapi.NativeApiFixtures.nativeHost;
import static org.junit.Assert.assertEquals;
import static org.junit.Assert.assertFalse;
import static org.junit.Assert.assertNull;
import static org.junit.Assert.assertTrue;

import android.app.Application;
import android.os.Looper;
import android.view.View;

import com.limelight.Game;
import com.limelight.PcViewLifecycleTest;
import com.limelight.R;
import com.limelight.nativeapi.CachedAppListSource;
import com.limelight.nativeapi.ConsoleSnapshot;
import com.limelight.nvstream.http.ComputerDetails;
import com.limelight.nvstream.http.NvApp;
import com.limelight.utils.CacheHelper;

import org.junit.After;
import org.junit.Before;
import org.junit.Test;
import org.junit.runner.RunWith;
import org.robolectric.RobolectricTestRunner;
import org.robolectric.annotation.Config;
import org.robolectric.annotation.Implementation;
import org.robolectric.annotation.Implements;
import org.robolectric.annotation.RealObject;
import org.robolectric.shadow.api.Shadow;
import org.robolectric.shadows.ShadowToast;
import org.robolectric.util.ReflectionHelpers;
import org.robolectric.util.ReflectionHelpers.ClassParameter;

import java.io.OutputStream;
import java.nio.charset.StandardCharsets;
import java.util.Collections;
import java.util.List;
import java.util.concurrent.CountDownLatch;
import java.util.concurrent.ExecutorService;
import java.util.concurrent.TimeUnit;
import java.util.concurrent.atomic.AtomicInteger;

@RunWith(RobolectricTestRunner.class)
@Config(sdk = 28, application = Application.class,
        shadows = {PcViewLifecycleTest.NoNativeMoonBridge.class, GameShortcutTest.Launcher.class, GameDetailShortcutTest.ListReads.class},
        instrumentedPackages = {"com.limelight.nvstream.jni", "com.limelight.nativeapi"})
public class GameDetailShortcutTest extends GameDetailOpenPlayCase {
    private static final String UUID = "7b1c0e16-0000-4000-8000-000000000002";

    /** Every read of a saved app list, and whether the UI thread made it. */
    @Implements(CachedAppListSource.class)
    public static class ListReads {
        static final AtomicInteger all = new AtomicInteger(), onUi = new AtomicInteger();
        /** While set, a read waits for {@link #go} after it says it {@link #began}. */
        static volatile CountDownLatch began, go;
        @RealObject private CachedAppListSource real;

        @Implementation
        protected List<NvApp> apps(ComputerDetails computer) throws InterruptedException {
            all.incrementAndGet();
            if (Looper.myLooper() == Looper.getMainLooper()) onUi.incrementAndGet();
            CountDownLatch wait = go;
            if (wait != null) {
                began.countDown();
                wait.await(5, TimeUnit.SECONDS);
            }
            return Shadow.directlyOn(real, CachedAppListSource.class, "apps", ClassParameter.from(ComputerDetails.class, computer));
        }

        static void hold() {
            began = new CountDownLatch(1);
            go = new CountDownLatch(1);
        }

        static void release() {
            CountDownLatch wait = go;
            go = null;
            if (wait != null) wait.countDown();
        }
    }

    @Before
    public void aLauncherThatPins() {
        ListReads.release();
        ListReads.all.set(0);
        ListReads.onUi.set(0);
        GameShortcutTest.Launcher.takes = true;
        GameShortcutTest.Launcher.refuses = false;
        GameShortcutTest.Launcher.asked = null;
        GameShortcutTest.Launcher.requests = 0;
    }

    @After
    public void letReadsEnd() {
        ListReads.release();
        CacheHelper.deleteCacheFile(context.getCacheDir(), "applist", "tower");
    }

    private static String list(String title, String uuid) {
        return "<root status_code=\"200\"><App><AppTitle>" + title + "</AppTitle><ID>11</ID>"
                + (uuid.isEmpty() ? "" : "<UUID>" + uuid + "</UUID>") + "</App></root>";
    }

    private void save(String list) throws Exception {
        try (OutputStream out = CacheHelper.openCacheFileForOutput(context.getCacheDir(), "applist", "tower")) {
            out.write(list.getBytes(StandardCharsets.UTF_8));
        }
    }

    /** Portal is in the PC's app list alone: its library has other games. */
    private void openListed() throws Exception {
        libraryThere = library("r", ZELDA_APP);
        open(true, null, null, false);
        rig.classicApps.put("tower", Collections.singletonList(new NvApp("Portal", 11, false)));
    }

    private View row() {
        return screen.findViewById(R.id.detail_create_shortcut);
    }

    private boolean offered() {
        return row().getVisibility() == View.VISIBLE && row().isEnabled();
    }

    /** Until every shortcut the page was asked for is made and its answer has run on the UI thread. */
    private void shortcutsDone() throws Exception {
        // One at a time: once this one runs, the ones before it are over and have posted their answer.
        ReflectionHelpers.<ExecutorService>getField(screen, "shortcuts").submit(() -> { }).get(5, TimeUnit.SECONDS);
        pass(20);
    }

    /** The page of a listed game, with a pressed Create shortcut held in its lookup. */
    private void pressAndHold() throws Exception {
        save(list("Portal", ""));
        openListed();
        loaded();
        ListReads.hold();
        assertTrue(row().performClick());
        assertTrue(ListReads.began.await(5, TimeUnit.SECONDS));
    }

    private void assertDropped() {
        assertEquals(0, GameShortcutTest.Launcher.requests);
        assertNull(ShadowToast.getTextOfLatestToast());
    }

    private void assertRefused() {
        assertEquals(screen.getString(R.string.unable_to_pin_shortcut), ShadowToast.getTextOfLatestToast());
    }

    /** The PC reports {@code list}, or no list for null, and the page has read it. */
    private void reported(String list) throws Exception {
        ComputerDetails tower = nativeHost("tower", "Tower", true);
        tower.rawAppList = list;
        feed.update(tower);
        pass(300);
        readsDone();
    }

    @Test
    public void drawingAndOptionsNeverReadTheListOnTheUiThread() throws Exception {
        save(list("Portal", UUID));
        stableThere = UUID;
        openListed();
        loaded();
        assertTrue("offered once the read is over", offered());
        assertEquals(0, ListReads.onUi.get());
        int reads = ListReads.all.get();
        assertTrue("read in the background", reads > 0);

        for (int i = 0; i < 3; i++) screen.rerender();
        assertTrue(offered());
        assertTrue(screen.findViewById(R.id.detail_options).performClick());
        shown();
        assertEquals("a drawing and a menu use what was read", reads, ListReads.all.get());
        assertEquals(0, ListReads.onUi.get());
    }

    @Test
    public void aLibraryGameIsOfferedWithoutAListAndWithoutReadingOnTheUiThread() throws Exception {
        open(true, null, null, false);
        loaded();
        assertTrue(offered());
        int reads = ListReads.all.get();
        screen.rerender();
        assertEquals(reads, ListReads.all.get());
        assertTrue(row().performClick());
        shortcutsDone();
        assertEquals(1, GameShortcutTest.Launcher.requests);
        assertEquals(0, ListReads.onUi.get());
    }

    @Test
    public void onlyAListThatNamesThisGameOffersItAndANewListIsFollowed() throws Exception {
        openListed();
        loaded();
        assertFalse("no list is saved", offered());
        reported(list("Another game", ""));
        assertFalse("its number went to another game", offered());
        reported(list("Portal", ""));
        assertTrue(offered());
        reported("<root status_code=\"200\"></root>");
        assertFalse("the game is gone", offered());
        reported("not a list");
        assertFalse(offered());
        assertEquals(0, ListReads.onUi.get());
    }

    @Test
    public void aGameWithAnotherLastingIdIsNotOffered() throws Exception {
        save(list("Portal", "7b1c0e16-0000-4000-8000-00000000000f"));
        stableThere = UUID;
        openListed();
        loaded();
        assertFalse(offered());
    }

    @Test
    public void aDenialHidesTheOfferWithoutAnotherRead() throws Exception {
        save(list("Portal", ""));
        openListed();
        loaded();
        assertTrue(offered());
        int reads = ListReads.all.get();
        ComputerDetails denied = nativeHost("tower", "Tower", true);
        denied.permission = ComputerDetails.PERMISSION_VIEW;
        screen.render(screen.model, denied);
        assertFalse(offered());
        assertEquals(reads, ListReads.all.get());
    }

    @Test
    public void aFindOfAnotherGameIsNotUsedForTheOneShown() throws Exception {
        save(list("Portal", ""));
        openListed();
        loaded();
        assertTrue(offered());
        screen.listedApp = new NvApp("Zelda", 22, false);
        screen.rerender();
        assertFalse(offered());
    }

    @Test
    public void aReadThatEndsAfterThePcIsRemovedOffersNothing() throws Exception {
        save(list("Portal", ""));
        openListed();
        loaded();
        assertTrue(offered());
        ListReads.hold();
        ComputerDetails renamed = nativeHost("tower", "Desk", true);
        feed.update(renamed);
        pass(300);
        assertTrue(ListReads.began.await(5, TimeUnit.SECONDS));
        feed.forget("tower");
        assertFalse(offered());
        ListReads.release();
        readsDone();
        assertNull("the late read is dropped", screen.listedApp);
        assertFalse(offered());
        assertEquals(0, ListReads.onUi.get());
    }

    @Test
    public void aReadThatEndsAfterThePageClosedChangesNothing() throws Exception {
        save(list("Portal", ""));
        openListed();
        ListReads.hold();
        pass(300);
        assertTrue(ListReads.began.await(5, TimeUnit.SECONDS));
        ExecutorService worker = ReflectionHelpers.getField(screen, "worker");
        controller.pause().stop().destroy();
        ListReads.release();
        assertTrue(worker.awaitTermination(5, TimeUnit.SECONDS));
        pass(50);
        assertNull(screen.model);
        assertNull(screen.listedApp);
    }

    @Test
    public void aPressLooksTheGameUpAgainOffTheUiThread() throws Exception {
        save(list("Portal", UUID));
        openListed();
        loaded();
        int reads = ListReads.all.get();
        assertTrue(row().performClick());
        shortcutsDone();
        assertEquals(1, GameShortcutTest.Launcher.requests);
        assertTrue("looked up again", ListReads.all.get() > reads);
        assertEquals("by the lasting id of the list", UUID,
                GameShortcutTest.Launcher.asked.getIntent().getStringExtra(Game.EXTRA_APP_UUID));

        GameShortcutTest.Launcher.asked = null;
        save(list("Another game", UUID));
        assertTrue(row().performClick());
        shortcutsDone();
        assertRefused();
        assertNull(GameShortcutTest.Launcher.asked);
        assertEquals(0, ListReads.onUi.get());
    }

    @Test
    public void aPauseEndsAPressEvenWhenThePageIsBackBeforeTheLookupEnds() throws Exception {
        pressAndHold();
        controller.pause();
        controller.resume();
        ListReads.release();
        shortcutsDone();
        assertDropped();
        assertTrue("the next press is a new one", row().performClick());
        shortcutsDone();
        assertEquals(1, GameShortcutTest.Launcher.requests);
    }

    @Test
    public void aSecondPressWaitsForTheFirstToEnd() throws Exception {
        pressAndHold();
        int reads = ListReads.all.get();
        assertTrue(row().performClick());
        assertTrue(row().performClick());
        ListReads.release();
        shortcutsDone();
        assertEquals("one question to the launcher", 1, GameShortcutTest.Launcher.requests);
        assertEquals("one lookup", reads, ListReads.all.get());
        assertTrue(row().performClick());
        shortcutsDone();
        assertEquals(2, GameShortcutTest.Launcher.requests);
    }

    @Test
    public void aPermissionTakenAwayDuringTheLookupIsRespected() throws Exception {
        pressAndHold();
        ComputerDetails denied = nativeHost("tower", "Tower", true);
        denied.permission = ComputerDetails.PERMISSION_VIEW;
        feed.update(denied);
        ListReads.release();
        shortcutsDone();
        assertEquals(0, GameShortcutTest.Launcher.requests);
        assertRefused();
    }

    @Test
    public void aRemovedPcEndsAPressEvenWhenItIsPairedAgainBeforeTheLookupEnds() throws Exception {
        pressAndHold();
        feed.forget("tower");
        feed.update(nativeHost("tower", "Tower", true));
        ListReads.release();
        shortcutsDone();
        assertDropped();
    }

    @Test
    public void aPcThatIsGoneWhenTheLookupEndsGetsNoShortcut() throws Exception {
        pressAndHold();
        feed.forget("tower");
        ListReads.release();
        shortcutsDone();
        assertDropped();
    }

    @Test
    public void anotherGameOnThePageGetsNoShortcutOfTheOneBefore() throws Exception {
        pressAndHold();
        screen.model = GameDetailModel.of(ConsoleSnapshot.empty(), "tower", 22, "Zelda", "Tower", true, true, false);
        ListReads.release();
        shortcutsDone();
        assertDropped();
    }

    @Test
    public void aClosedPageAsksTheLauncherForNothing() throws Exception {
        pressAndHold();
        ExecutorService shortcuts = ReflectionHelpers.getField(screen, "shortcuts");
        controller.pause().stop().destroy();
        ListReads.release();
        assertTrue(shortcuts.awaitTermination(5, TimeUnit.SECONDS));
        pass(50);
        assertDropped();
    }
}

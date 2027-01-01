/** Home's first-row stage stays at the very top when returning from a stream or when its status line changes. */
package com.limelight.console;

import static org.junit.Assert.assertEquals;
import static org.junit.Assert.assertNotNull;
import static org.junit.Assert.assertTrue;

import android.app.Application;
import android.graphics.Rect;
import android.view.View;
import android.widget.TextView;

import androidx.recyclerview.widget.RecyclerView;

import com.limelight.PcViewLifecycleTest;
import com.limelight.R;
import com.limelight.nativeapi.NativeApiFixtures;
import com.limelight.nvstream.http.ComputerDetails;
import com.limelight.ui.ShellFrame;

import org.junit.Test;
import org.junit.runner.RunWith;
import org.robolectric.RobolectricTestRunner;
import org.robolectric.annotation.Config;
import org.robolectric.util.ReflectionHelpers;

import java.util.Collections;

@RunWith(RobolectricTestRunner.class)
@Config(sdk = 33, application = Application.class,
        shadows = {PcViewLifecycleTest.NoNativeMoonBridge.class, PluginHomeCase.NoTable.class},
        instrumentedPackages = {"com.limelight.nvstream.jni", "com.limelight.ui.PluginContext$Loader"})
public class ShowcaseReturnTest extends PluginHomeCase {
    private static final String[] SIZES = {"w832dp-h750dp-land", "w1280dp-h800dp-land", "w852dp-h393dp-land"};
    private static final String[] ALL_LOOKS = {"showcase", "panorama", "almanac", "high-score", "ledger", "own"};

    @Test public void stageRowReturnsToTopWhenFocusIsOnPlayAndStatusChanges() throws Exception {
        ConsoleRig rig = new ConsoleRig(temporary.newFolder());
        try {
            ComputerDetails pc = NativeApiFixtures.nativeHost("tower", "Tower", true);
            rig.transport.reply("tower", "library", NativeApiFixtures.ok(NativeApiFixtures.library("r1",
                    NativeApiFixtures.game("t-portal", 11, "Portal", "steam:400", false),
                    NativeApiFixtures.game("t-zelda", 12, "Zelda", null, false),
                    NativeApiFixtures.game("t-desktop", 13, "Desktop", null, false))));
            for (String size : SIZES) for (String look : ALL_LOOKS) {
                try (org.robolectric.android.controller.ActivityController<HomeShellTest.Home> controller = open(look, size)) {
                    HomeShellTest.Home home = controller.get();
                    String at = look + " " + size;
                    HomeFocusManager focus = ReflectionHelpers.getField(home, "focus");
                    RecyclerView list = list(home);
                    if (!focus.hasStageRow()) continue;
                    // User has interacted with Home (e.g. clicked Play to start a stream).
                    ReflectionHelpers.setField(home, "atStart", false);
                    View play = stage(home).findViewById(R.id.hero_play);
                    assertTrue(at + " play focus", play.requestFocusFromTouch());
                    lay(home);
                    // Simulate a small scroll offset on row 0 (status line partially tucked under top bar).
                    int shift = Math.round(36 * home.getResources().getDisplayMetrics().density);
                    list.scrollBy(0, shift);
                    lay(home);
                    int scrolledTop = stage(home).getTop();
                    // Only assert the setup if the list actually scrolled.
                    if (scrolledTop == 0) continue;
                    assertTrue(at + " expected negative top before return, got " + scrolledTop, scrolledTop < 0);

                    // Return from stream: game is now running/paused ("Running on Tower" / "Suspended on Tower").
                    for (String state : new String[]{"streaming", "paused", "idle"}) {
                        boolean live = !"idle".equals(state);
                        pc.runningGameId = live ? 11 : 0;
                        rig.transport.reply("tower", "session", NativeApiFixtures.ok(
                                live ? NativeApiFixtures.session(state, "you",
                                        "{\"install_id\":\"t-portal\",\"app_id\":11,\"title\":\"Portal\"}", "[]")
                                        : NativeApiFixtures.IDLE));
                        HomeModel next = HomeModel.of(
                                rig.repository.refresh(Collections.singletonList(pc)),
                                Collections.singleton("tower"));
                        focus.submitKeepingFocus(next);
                        ReflectionHelpers.<HomeChrome>getField(home, "chrome").onContent();
                        lay(home);

                        View currentStage = stage(home);
                        assertEquals(at + " (" + state + ") stage top", 0, currentStage.getTop());
                        View statusLine = currentStage.findViewById(R.id.stage_status_line);
                        ShellFrame frame = home.findViewById(R.id.glass_host);
                        if (statusLine.getVisibility() == View.VISIBLE) {
                            int topBarFoot = frame.topRow() != null && frame.topRow().isShown()
                                    ? bounds(home, frame.topRow()).bottom : 0;
                            Rect statusBounds = bounds(home, statusLine);
                            assertTrue(at + " (" + state + ") status line " + statusBounds
                                    + " hidden under top bar foot " + topBarFoot,
                                    statusBounds.top >= topBarFoot);
                        }
                        TextView title = currentStage.findViewById(R.id.hero_title);
                        assertNotNull(at + " title", title.getText());
                        // Re-scroll for the next state transition so every state is verified.
                        if (!"idle".equals(state)) {
                            list.scrollBy(0, shift);
                            lay(home);
                        }
                    }
                }
            }
        } finally {
            rig.close();
        }
    }

    @Test public void playerFurtherDownKeepsScrollPositionOnRefresh() throws Exception {
        ConsoleRig rig = new ConsoleRig(temporary.newFolder());
        try {
            ComputerDetails pc = NativeApiFixtures.nativeHost("tower", "Tower", true);
            String[] games = new String[14];
            for (int i = 0; i < games.length; i++) {
                games[i] = NativeApiFixtures.game("t-" + (i + 1), i + 1, "Game " + (i + 1), i < 4 ? "steam:" + (i + 1) : i < 8 ? "epic:" + (i + 1) : null, false);
            }
            rig.transport.reply("tower", "library", NativeApiFixtures.ok(NativeApiFixtures.library("r1", games)));
            rig.transport.reply("tower", "session", NativeApiFixtures.ok(NativeApiFixtures.IDLE));
            int checked = 0;
            for (String size : SIZES) for (String look : ALL_LOOKS) {
                try (org.robolectric.android.controller.ActivityController<HomeShellTest.Home> controller = open(look, size)) {
                    HomeShellTest.Home home = controller.get();
                    String at = look + " " + size;
                    HomeFocusManager focus = ReflectionHelpers.getField(home, "focus");
                    RecyclerView list = list(home);
                    if (!focus.hasStageRow()) continue;
                    // Seed the list with the idle rig model so the later refresh keeps the same shelf keys.
                    pc.runningGameId = 0;
                    rig.transport.reply("tower", "session", NativeApiFixtures.ok(NativeApiFixtures.IDLE));
                    HomeModel idle = HomeModel.of(
                            rig.repository.refresh(Collections.singletonList(pc)),
                            Collections.singleton("tower"));
                    focus.submitKeepingFocus(idle);
                    ReflectionHelpers.<HomeChrome>getField(home, "chrome").onContent();
                    lay(home);
                    ReflectionHelpers.setField(home, "atStart", false);
                    // Scroll well past the stage row; skip looks/sizes that fit on one screen without leaving row 0.
                    list.scrollBy(0, list.getHeight());
                    lay(home);
                    int beforeFirst = list.getChildCount() == 0 ? -1 : list.getChildAdapterPosition(list.getChildAt(0));
                    if (!list.canScrollVertically(-1) || beforeFirst <= 0) continue;
                    checked++;
                    int offsetBefore = list.computeVerticalScrollOffset();
                    assertTrue(at + " scrolled down", offsetBefore > 0);
                    // Refresh with a running game while user is scrolled down.
                    pc.runningGameId = 1;
                    rig.transport.reply("tower", "session", NativeApiFixtures.ok(
                            NativeApiFixtures.session("streaming", "you",
                                    "{\"install_id\":\"t-1\",\"app_id\":1,\"title\":\"Game 1\"}", "[]")));
                    HomeModel next = HomeModel.of(
                            rig.repository.refresh(Collections.singletonList(pc)),
                            Collections.singleton("tower"));
                    View beforeFocused = list.getFocusedChild();
                    int beforeFocusedPos = beforeFocused == null ? -1 : list.getChildAdapterPosition(beforeFocused);
                    int beforeFocusedBottom = beforeFocused == null ? -1 : beforeFocused.getBottom();
                    focus.submitKeepingFocus(next);
                    ReflectionHelpers.<HomeChrome>getField(home, "chrome").onContent();
                    lay(home);
                    int afterFirst = list.getChildCount() == 0 ? -1 : list.getChildAdapterPosition(list.getChildAt(0));
                    assertTrue(at + " stays scrolled down (offset " + offsetBefore + " -> " + list.computeVerticalScrollOffset()
                            + ", first " + beforeFirst + " -> " + afterFirst
                            + ", focusedPos=" + beforeFocusedPos + " bottom=" + beforeFocusedBottom
                            + ", listH=" + list.getHeight() + ")", list.canScrollVertically(-1));
                    assertTrue(at + " did not jump to top", list.computeVerticalScrollOffset() > 0);
                }
            }
            assertTrue("expected at least one scrollable look/size past row 0", checked > 0);
        } finally {
            rig.close();
        }
    }

    @Test public void stageStatusToggleWithoutScrollNeverClipsUnderTopBar() throws Exception {
        ConsoleRig rig = new ConsoleRig(temporary.newFolder());
        try {
            ComputerDetails pc = NativeApiFixtures.nativeHost("tower", "Tower", true);
            rig.transport.reply("tower", "library", NativeApiFixtures.ok(NativeApiFixtures.library("r1",
                    NativeApiFixtures.game("t-desktop", 11, "Desktop", null, false),
                    NativeApiFixtures.game("t-portal", 12, "Portal", "steam:400", false))));
            for (String size : SIZES) for (String look : ALL_LOOKS) {
                try (org.robolectric.android.controller.ActivityController<HomeShellTest.Home> controller = open(look, size)) {
                    HomeShellTest.Home home = controller.get();
                    String at = look + " " + size;
                    HomeFocusManager focus = ReflectionHelpers.getField(home, "focus");
                    if (!focus.hasStageRow()) continue;
                    ReflectionHelpers.setField(home, "atStart", false);
                    for (String state : new String[]{"idle", "streaming", "paused", "idle"}) {
                        boolean live = !"idle".equals(state);
                        pc.runningGameId = live ? 11 : 0;
                        rig.transport.reply("tower", "session", NativeApiFixtures.ok(
                                live ? NativeApiFixtures.session(state, "you",
                                        "{\"install_id\":\"t-desktop\",\"app_id\":11,\"title\":\"Desktop\"}", "[]")
                                        : NativeApiFixtures.IDLE));
                        HomeModel next = HomeModel.of(
                                rig.repository.refresh(Collections.singletonList(pc)),
                                Collections.singleton("tower"));
                        focus.submitKeepingFocus(next);
                        ReflectionHelpers.<HomeChrome>getField(home, "chrome").onContent();
                        lay(home);
                        View currentStage = stage(home);
                        assertEquals(at + " (" + state + ") top", 0, currentStage.getTop());
                        View statusLine = currentStage.findViewById(R.id.stage_status_line);
                        ShellFrame frame = home.findViewById(R.id.glass_host);
                        if (statusLine.getVisibility() == View.VISIBLE) {
                            int topBarFoot = frame.topRow() != null && frame.topRow().isShown()
                                    ? bounds(home, frame.topRow()).bottom : 0;
                            Rect statusBounds = bounds(home, statusLine);
                            assertTrue(at + " (" + state + ") status " + statusBounds + " vs bar " + topBarFoot,
                                    statusBounds.top >= topBarFoot);
                        }
                    }
                }
            }
        } finally {
            rig.close();
        }
    }
}

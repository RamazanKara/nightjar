/**
 * Regression tests for AAU-33, AAU-34, and AAU-38 across {@link AppView}, {@link AppViewMenu},
 * {@link AppViewChrome}, {@link PcView}, and {@link PcViewActions}: UI-thread confinement,
 * volatile cross-thread state, unified sheet tracking without async suspend clobbering, and
 * {@code onDestroy()} sheet dismissal.
 */
package com.limelight;

import android.app.Application;
import android.content.Intent;
import android.os.Looper;
import android.view.View;

import com.limelight.console.HomeView;
import com.limelight.console.PluginViews;
import com.limelight.grid.AppGridAdapter;
import com.limelight.nvstream.http.ComputerDetails;
import com.limelight.nvstream.http.NvApp;
import com.limelight.ui.ActionSheet;
import com.limelight.ui.PluginSession;

import org.json.JSONObject;
import org.junit.Test;
import org.junit.runner.RunWith;
import org.robolectric.Robolectric;
import org.robolectric.RobolectricTestRunner;
import org.robolectric.RuntimeEnvironment;
import org.robolectric.Shadows;
import org.robolectric.android.controller.ActivityController;
import org.robolectric.annotation.Config;
import org.robolectric.util.ReflectionHelpers;

import java.lang.reflect.Modifier;

import static org.junit.Assert.*;

@RunWith(RobolectricTestRunner.class)
@Config(sdk = 28, application = Application.class,
        shadows = PcViewLifecycleTest.NoNativeMoonBridge.class,
        instrumentedPackages = "com.limelight.nvstream.jni")
public class AppViewMenuAndStateTest {
    @Test
    public void pluginLibrarySortBelongsOnlyToTheLookAndBackDropsATrialSort() throws Exception {
        Intent intent = new Intent(RuntimeEnvironment.getApplication(), AppViewLifecycleTest.Library.class)
                .putExtra(AppView.UUID_EXTRA, "sort-host").putExtra(AppView.NAME_EXTRA, "PC");
        try (ActivityController<AppViewLifecycleTest.Library> controller =
                     Robolectric.buildActivity(AppViewLifecycleTest.Library.class, intent).setup()) {
            AppView page = controller.get();
            HomeView own = page.librarySort();
            JSONObject old = ReflectionHelpers.getStaticField(PluginSession.class, "active");
            JSONObject state = ReflectionHelpers.getStaticField(PluginSession.class, "state");
            try {
                ReflectionHelpers.setStaticField(PluginSession.class, "active", new JSONObject().put("id", "panorama"));
                page.setLibrarySort(page.librarySort().with(HomeView.Sort.PLAYTIME));
                assertEquals(HomeView.Sort.PLAYTIME, page.librarySort().sort);
                ReflectionHelpers.setStaticField(PluginSession.class, "state", new JSONObject().put("trial", new JSONObject()));
                page.setLibrarySort(page.librarySort().with(HomeView.Sort.LAST_PLAYED));
                assertEquals(HomeView.Sort.LAST_PLAYED, page.librarySort().sort);
                PluginViews.finish(page, "");
                assertEquals(HomeView.Sort.PLAYTIME, page.librarySort().sort);
            } finally {
                PluginViews.finish(page, "");
                ReflectionHelpers.setStaticField(PluginSession.class, "active", old);
                ReflectionHelpers.setStaticField(PluginSession.class, "state", state);
            }
            assertEquals(own, page.librarySort());
        }
    }

    @Test
    public void appViewCrossThreadStateFieldsAreVolatile() throws NoSuchFieldException {
        for (String field : new String[] {"computer", "lastRawApplist", "hostRunningGame", "suspendGridUpdates"}) {
            assertTrue(field + " must be volatile",
                    Modifier.isVolatile(AppView.class.getDeclaredField(field).getModifiers()));
        }
    }

    /** The head of a PC's page says where it is looked for, as the PCs page does. */
    @Test
    public void aPcLookedForOverTheInternetSaysSoOnItsPage() {
        Intent intent = new Intent(RuntimeEnvironment.getApplication(), AppViewLifecycleTest.Library.class)
                .putExtra(AppView.UUID_EXTRA, "away-host")
                .putExtra(AppView.NAME_EXTRA, "AwayHost");
        try (ActivityController<AppViewLifecycleTest.Library> controller =
                     Robolectric.buildActivity(AppViewLifecycleTest.Library.class, intent).setup()) {
            AppViewLifecycleTest.Library activity = controller.get();
            ComputerDetails computer = new ComputerDetails();
            computer.uuid = "away-host";
            computer.name = "AwayHost";
            computer.state = ComputerDetails.State.UNKNOWN;
            computer.awayAdvice = ReflectionHelpers.getStaticField(com.limelight.computers.Away.class, "LOOKING");
            ReflectionHelpers.setField(activity, "computer", computer);
            AppViewChrome chrome = ReflectionHelpers.getField(activity, "viewChrome");
            chrome.showPcState(false);
            assertEquals(activity.getString(R.string.pc_looking), String.valueOf(
                    androidx.core.view.ViewCompat.getStateDescription(activity.findViewById(R.id.page_title))));
        }
    }

    /** Controller in a game's menu opens that game's settings, as Stream settings beside it does. */
    @Test
    public void controllerInAGamesMenuOpensTheGamesOwnSettings() {
        Intent intent = new Intent(RuntimeEnvironment.getApplication(), AppViewLifecycleTest.Library.class)
                .putExtra(AppView.UUID_EXTRA, "menu-host")
                .putExtra(AppView.NAME_EXTRA, "MenuHost");
        try (ActivityController<AppViewLifecycleTest.Library> controller =
                     Robolectric.buildActivity(AppViewLifecycleTest.Library.class, intent).setup()) {
            AppViewLifecycleTest.Library activity = controller.get();
            ComputerDetails computer = new ComputerDetails();
            computer.uuid = "menu-host";
            computer.name = "MenuHost";
            computer.state = ComputerDetails.State.ONLINE;
            ReflectionHelpers.setField(activity, "computer", computer);
            ReflectionHelpers.setField(activity, "uuidString", "menu-host");
            ReflectionHelpers.setField(activity, "appGridAdapter", new AppGridAdapter(activity, computer, "u", false));
            AppViewMenu menu = ReflectionHelpers.getField(activity, "viewMenu");
            NvApp target = new NvApp("Halo", 101, false);
            target.setStableId("halo-install");
            menu.showAppMenu(new AppView.AppObject(target), new View(activity));
            ActionSheet sheet = ReflectionHelpers.getField(menu, "activeSheet");
            java.util.ArrayList<View> rows = new java.util.ArrayList<>();
            sheet.getWindow().getDecorView().findViewsWithText(rows, activity.getString(R.string.settings_section_controller),
                    View.FIND_VIEWS_WITH_TEXT);
            assertEquals(1, rows.size());
            assertTrue(((android.widget.TextView) rows.get(0)).getText().toString()
                    .contains(activity.getString(R.string.game_uses_defaults)));
            while (Shadows.shadowOf(activity).getNextStartedActivity() != null) { }
            assertTrue(rows.get(0).performClick());
            Intent next = Shadows.shadowOf(activity).getNextStartedActivity();
            assertEquals(com.limelight.preferences.HostStreamSettings.class.getName(), next.getComponent().getClassName());
            assertEquals("GAME", next.getStringExtra("mode"));
            assertEquals("menu-host", next.getStringExtra("host_uuid"));
            assertEquals(101, next.getIntExtra("app_id", -1));
            assertEquals("halo-install", next.getStringExtra("app_stable_id"));
            assertEquals("emulated_controller", next.getStringExtra("focus_key"));

            // Resume stands for whichever game runs: nothing to set up, and never the main settings.
            menu.dismiss();
            menu.showAppMenu(new AppView.AppObject(new NvApp("Resume", 99, false) {
                @Override public Control getControl() { return Control.RESUME; }
            }), new View(activity));
            ActionSheet resume = ReflectionHelpers.getField(menu, "activeSheet");
            rows.clear();
            resume.getWindow().getDecorView().findViewsWithText(rows, activity.getString(R.string.settings_section_controller),
                    View.FIND_VIEWS_WITH_TEXT);
            assertTrue(rows.isEmpty());
        }
    }

    @Test
    public void appViewMenuPreservesSuspendGridUpdatesAcrossProfilePickerTransitionAndDismissesOnDestroy() {
        Intent intent = new Intent(RuntimeEnvironment.getApplication(), AppViewLifecycleTest.Library.class)
                .putExtra(AppView.UUID_EXTRA, "menu-host")
                .putExtra(AppView.NAME_EXTRA, "MenuHost");
        try (ActivityController<AppViewLifecycleTest.Library> controller =
                     Robolectric.buildActivity(AppViewLifecycleTest.Library.class, intent).setup()) {
            AppViewLifecycleTest.Library activity = controller.get();
            ComputerDetails computer = new ComputerDetails();
            computer.uuid = "menu-host";
            computer.name = "MenuHost";
            computer.state = ComputerDetails.State.ONLINE;
            ReflectionHelpers.setField(activity, "computer", computer);
            AppGridAdapter adapter = new AppGridAdapter(
                    activity, computer, "u", false);
            ReflectionHelpers.setField(activity, "appGridAdapter", adapter);

            AppViewMenu menu = ReflectionHelpers.getField(activity, "viewMenu");
            AppViewChrome chrome = ReflectionHelpers.getField(activity, "viewChrome");
            assertNotNull(chrome);

            AppView.AppObject appObj = new AppView.AppObject(new NvApp("Halo", 101, false));
            menu.showAppMenu(appObj, new View(activity));
            ActionSheet firstSheet = ReflectionHelpers.getField(menu, "activeSheet");
            assertNotNull(firstSheet);
            assertTrue(firstSheet.isShowing());
            assertTrue(activity.suspendGridUpdates);

            // Simulate transitioning to a nested profile sheet while the old sheet dismiss callback fires later.
            ActionSheet picker = new ActionSheet(activity, "Profiles");
            ReflectionHelpers.setField(menu, "activeSheet", picker);
            picker.setOnDismissListener(d -> {
                if (ReflectionHelpers.getField(menu, "activeSheet") == picker) {
                    ReflectionHelpers.setField(menu, "activeSheet", null);
                    activity.suspendGridUpdates = false;
                }
            });
            picker.show();
            firstSheet.dismiss();
            Shadows.shadowOf(Looper.getMainLooper()).idle();

            assertSame("First sheet dismiss must not clear nested activeSheet",
                    picker, ReflectionHelpers.getField(menu, "activeSheet"));
            assertTrue("suspendGridUpdates must stay true while nested picker is open",
                    activity.suspendGridUpdates);

            controller.pause().stop().destroy();
            assertNull("onDestroy must clear activeSheet", ReflectionHelpers.getField(menu, "activeSheet"));
            assertFalse("nested picker must be dismissed on destroy", picker.isShowing());
            assertNull("AppViewChrome libraryMenu must stay null/dismissed on destroy",
                    ReflectionHelpers.getField(chrome, "libraryMenu"));
        }
    }

    @Test
    public void pcViewActionsAddPcSheetIsDismissedOnPcViewDestroy() {
        TestCamera.plugIn();
        try (ActivityController<PcViewLifecycleTest.Library> controller =
                     Robolectric.buildActivity(PcViewLifecycleTest.Library.class).setup()) {
            PcViewLifecycleTest.Library activity = controller.get();
            PcViewActions actions = new PcViewActions(activity);
            actions.offerAddPc();
            Shadows.shadowOf(Looper.getMainLooper()).idle();

            ActionSheet addSheet = ReflectionHelpers.getField(activity, "addPcSheet");
            assertNotNull(addSheet);
            assertTrue(addSheet.isShowing());

            controller.pause().stop().destroy();
            assertNull("PcView.onDestroy must dismiss and clear addPcSheet",
                    ReflectionHelpers.getField(activity, "addPcSheet"));
            assertFalse(addSheet.isShowing());
        }
    }
}

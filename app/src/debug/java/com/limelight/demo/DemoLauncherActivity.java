package com.limelight.demo;

import android.app.Activity;
import android.content.ComponentName;
import android.content.Context;
import android.content.Intent;
import android.content.pm.PackageManager;
import android.os.Bundle;

import com.limelight.AppView;
import com.limelight.console.GameDetailActivity;
import com.limelight.console.HomeView;
import com.limelight.pin.PinGate;
import com.limelight.pin.PinLockActivity;
import com.limelight.pin.PinStore;
import com.limelight.ui.AppTheme;

import java.io.IOException;

/**
 * Entry activity for offline demo mode that applies intent flags for layout, theme, glass tier,
 * and fixtures before launching the requested demo screen.
 */
public final class DemoLauncherActivity extends Activity {
    @Override protected void attachBaseContext(Context base) {
        super.attachBaseContext(new DemoContext(base));
    }

    @Override protected void onCreate(Bundle state) {
        super.onCreate(state);
        // "--es ui tv" or "--es ui handheld" sets the Interface layout setting (in the demo's own preferences) for this
        // run; without it the demo uses the automatic layout. "--ez tv true" is the older, TV-only form.
        String ui = getIntent().getStringExtra("ui");
        android.preference.PreferenceManager.getDefaultSharedPreferences(this).edit()
                .putString(AppTheme.UI_MODE, AppTheme.UI_MODE_TV.equals(ui) ? AppTheme.UI_MODE_TV
                        : AppTheme.UI_MODE_HANDHELD.equals(ui) ? AppTheme.UI_MODE_HANDHELD : AppTheme.UI_MODE_AUTO).commit();
        // "--es view grid,store,large" sets Home's View (layout, group by, card size) for this run; "--es view default"
        // forgets it, so each device's own look shows. Without it the last one stays.
        // "--es glass baked" (lens, live, baked, solid) forces the glass tier; "--es glass auto" lands it as a device would.
        String glass = getIntent().getStringExtra("glass");
        if (glass != null) com.limelight.ui.GlassTier.force(this, "auto".equals(glass) ? null : com.limelight.ui.GlassTier.valueOf(glass.toUpperCase(java.util.Locale.ROOT)));
        // "--es look day", "dark", "oled" or "contrast" sets that appearance for this run, "--ez reduced true" reduces motion.
        // Day and dark take the system's setting out of the picture: the Theme setting's System would follow the device.
        String look = getIntent().getStringExtra("look");
        DemoContext.forceNight = DemoContext.nightOf(look);
        // The PIN pad and the other real screens a demo reaches have no DemoContext: AppCompat carries the look to them.
        androidx.appcompat.app.AppCompatDelegate.setDefaultNightMode(DemoContext.appCompatNightOf(look));
        DemoContext.putLook(android.preference.PreferenceManager.getDefaultSharedPreferences(this).edit(), look)
                .putString(com.limelight.ui.Motion.REDUCE_MOTION, getIntent().getBooleanExtra("reduced", false)
                        ? com.limelight.ui.Motion.REDUCE : com.limelight.ui.Motion.FOLLOW_SYSTEM)
                .apply();
        // Exercise the same policy with the demo's own preferences. Leave the normal startup path alone.
        String plugin = getIntent().getStringExtra("plugin");
        if (plugin != null && com.limelight.ui.PluginSession.supported()) {
            com.limelight.ui.PluginSession.choose(this, getIntent().getBooleanExtra("trial", false) ? "try" : "use",
                    plugin.equals("own") ? "" : plugin, getIntent().getStringExtra("palette"));
        }
        String view = getIntent().getStringExtra("view");
        if (view != null) {
            String[] parts = view.split(",");
            android.content.SharedPreferences.Editor edit = android.preference.PreferenceManager.getDefaultSharedPreferences(this).edit()
                    .remove(HomeView.KEY_LAYOUT).remove(HomeView.KEY_GROUP).remove(HomeView.KEY_SIZE);
            if (parts.length == 3) {
                edit.putString(HomeView.KEY_LAYOUT, parts[0]).putString(HomeView.KEY_GROUP, parts[1])
                        .putString(HomeView.KEY_SIZE, parts[2]);
            }
            edit.commit();
        }
        if ("input-workspace".equals(getIntent().getStringExtra("state"))) {
            Intent preview = new Intent(this, DemoInputWorkspaceActivity.class);
            if (getIntent().getExtras() != null) preview.putExtras(getIntent().getExtras());
            startActivity(preview.addFlags(Intent.FLAG_ACTIVITY_NEW_TASK | Intent.FLAG_ACTIVITY_CLEAR_TASK));
            finish();
            return;
        }
        String home = getIntent().getStringExtra("home");
        if (home != null) {
            // adb's shell may not change component state on current Android, but the app can change its own:
            // "--es home enable" / "--es home disable" toggles the stand-in home screen used for the PiP capture.
            getPackageManager().setComponentEnabledSetting(new ComponentName(this, DemoHomeActivity.class),
                    "enable".equals(home) ? PackageManager.COMPONENT_ENABLED_STATE_ENABLED
                            : PackageManager.COMPONENT_ENABLED_STATE_DEFAULT, PackageManager.DONT_KILL_APP);
            finish();
            return;
        }
        // The demo screens that are not NightjarActivities have no setting to read; they follow the wrapper.
        DemoFocusLatency.wanted = getIntent().getBooleanExtra("focusLatency", false);
        DemoContext.forceTelevision = getIntent().getBooleanExtra("tv", false) || AppTheme.UI_MODE_TV.equals(ui);
        DemoFixtures.smallTiles = getIntent().getBooleanExtra("small", true);
        DemoFixtures.fourthPc = getIntent().getBooleanExtra("fourth", false);
        DemoFixtures.noPcs = getIntent().getBooleanExtra("nopcs", false);
        DemoFixtures.found = getIntent().getBooleanExtra("found", false);
        DemoFixtures.noApps = getIntent().getBooleanExtra("noapps", false);
        DemoFixtures.apps = getIntent().getIntExtra("apps", DemoFixtures.TITLES.length);
        DemoFixtures.noArt = getIntent().getBooleanExtra("noart", false);
        DemoFixtures.roleTiles = getIntent().getBooleanExtra("roles", false);
        DemoFixtures.sunshineHost = "sunshine".equals(getIntent().getStringExtra("host"));
        // "arr": a screen with adaptive refresh, so Variable refresh rate is offered on any device.
        com.limelight.binding.video.DisplayFrameRatePolicy.vrrOfferedOverride =
                getIntent().getBooleanExtra("arr", false) ? Boolean.TRUE : null;
        // "--ez asleep true": the Laptop is away with a saved library and wakes a few seconds after Wake (DemoAsleep).
        boolean asleep = getIntent().getBooleanExtra("asleep", false);
        DemoFixtures.nativeApiHost = "native".equals(getIntent().getStringExtra("host")) || asleep;
        DemoConsole.longTitle = getIntent().getBooleanExtra("longtitle", false);
        DemoConsole.hostControl = getIntent().getBooleanExtra("control", true);
        String stars = getIntent().getStringExtra("stars");
        DemoConsole.starred = stars == null || stars.isEmpty() ? new int[0]
                : java.util.Arrays.stream(stars.split(",")).mapToInt(Integer::parseInt).toArray();
        DemoConsole.more = getIntent().getIntExtra("games", 0);
        DemoRadeon.reset(getIntent().getStringExtra("radeon"));
        DemoConsole.racingRuns = !"idle".equals(getIntent().getStringExtra("session"));
        try {
            DemoFixtures.prepare(this);
            DemoAsleep.prepare(this, asleep);
            // "--es covers list" (none, offline, refused): what "Choose picture" finds; "chosen" and "own": what Desktop shows.
            com.limelight.console.DemoCovers.use(this, getIntent().getStringExtra("covers"), DemoFixtures.PC_UUID,
                    new com.limelight.nvstream.http.NvApp(DemoConsole.titleOf(1), 1, true));
        } catch (IOException e) {
            throw new IllegalStateException("Demo assets missing; run scripts/demo/generate-assets.ps1", e);
        }
        String screen = getIntent().getStringExtra("state");
        // PIN lock (real pin_lock prefs of this install): "pin-set" opens the set-PIN pad; "pin-lock" sets the PIN
        // 1234 for opening the app (asked every time) and opens Home behind the app-entry pad; "pin-off" removes it.
        PinStore pin = new PinStore(getApplication());
        // The pad is a real screen with this install's own preferences, so the look goes there too.
        if (screen != null && screen.startsWith("pin-")) {
            DemoContext.putLook(android.preference.PreferenceManager.getDefaultSharedPreferences(getApplication()).edit(), look).commit();
        }
        if ("pin-set".equals(screen) || "pin-off".equals(screen)) {
            pin.removePin();
            pin.setMode(PinStore.Mode.OFF);
            if ("pin-set".equals(screen)) {
                startActivity(PinLockActivity.forSet(this).addFlags(Intent.FLAG_ACTIVITY_NEW_TASK | Intent.FLAG_ACTIVITY_CLEAR_TASK));
            }
            finish();
            return;
        }
        if ("pin-lock".equals(screen)) {
            pin.removePin();
            pin.setPin(new byte[] {'1', '2', '3', '4'});
            pin.setMode(PinStore.Mode.APP);
            pin.setGraceMinutes(0);
            PinGate.resetForTests();
        }
        // "--es state pair" taps the Studio PC (not paired) to show the PIN; "--es state options" opens a PC card's
        // options on Home (use --es host native for both Home states).
        DemoFixtures.studioAddress = "pair".equals(screen);
        Class<?> target;
        DemoConsole.hostAdds = getIntent().getBooleanExtra("add", true);
        if ("home".equals(screen) || "options".equals(screen) || "choose".equals(screen) || "pin-lock".equals(screen)) target = DemoConsoleHome.class;
        // "--es state allgames --es filter store:steam": All games under a filter (with --es host native).
        else if ("allgames".equals(screen)) target = DemoAllGames.class;
        else if ("detail".equals(screen)) target = DemoGameDetail.class;
        else if ("plugins".equals(screen)) target = DemoPlugins.class;
        else if ("split".equals(screen) || "split-top".equals(screen)) target = com.limelight.DemoTvSplit.class;
        else if ("connecting".equals(screen) || "starting".equals(screen) || "conn-error".equals(screen)) target = DemoConnecting.class;
        else if ("library".equals(screen)) target = DemoAppView.class;
        else if ("settings".equals(screen)) target = DemoStreamSettings.class;
        else if ("pc-settings".equals(screen)) target = DemoHostStreamSettings.class;
        else if ("controller".equals(screen)) target = DemoControllerMappingActivity.class;
        else if ("gpu-driver".equals(screen)) target = DemoGpuDriverSettings.class;
        else if ("stream".equals(screen) || "compact".equals(screen) || "statistics".equals(screen) ||
                "advanced".equals(screen) || "debug".equals(screen) || "touch".equals(screen) ||
                "pip".equals(screen)) target = DemoGameActivity.class;
        else target = DemoPcView.class;
        DemoGameActivity.forceH264 = "h264".equals(getIntent().getStringExtra("codec"));
        Intent intent = new Intent(this, target).putExtra("state", screen).putExtra("fit", getIntent().getStringExtra("fit"))
                .putExtra("dlg", getIntent().getStringExtra("dlg"))
                .putExtra("facts", getIntent().getBooleanExtra("facts", false))
                .putExtra("checkShelf", getIntent().getBooleanExtra("checkShelf", false))
                .putExtra("align", getIntent().getStringExtra("align"))
                .putExtra("pairwait", getIntent().getBooleanExtra("pairwait", false))
                .putExtra("setupcard", getIntent().getBooleanExtra("setupcard", false))
                .putExtra("orientation", getIntent().getStringExtra("orientation"))
                .putExtra("hint", getIntent().getBooleanExtra("hint", false))
                .putExtra("touch", getIntent().getStringExtra("touch"))
                .putExtra("pckeyboard", getIntent().getBooleanExtra("pckeyboard", false))
                .putExtra("modern", getIntent().getBooleanExtra("modern", false))
                .putExtra("edit", getIntent().getBooleanExtra("edit", false))
                .putExtra("align", getIntent().getStringExtra("align"))
                .putExtra("orientation", getIntent().getStringExtra("orientation"))
                .putExtra("size", getIntent().getStringExtra("size"))
                .putExtra("page", getIntent().getStringExtra("page"))
                .putExtra(com.limelight.preferences.StreamSettings.EXTRA_SECTION, getIntent().getStringExtra("page"))
                // Settings as the shell bar opens it: a top-level page with no back arrow.
                .putExtra(com.limelight.ui.ShellBar.EXTRA_FROM_SHELL, "settings".equals(screen))
                .putExtra(com.limelight.console.AllGamesActivity.EXTRA_FILTER, getIntent().getStringExtra("filter"))
                .putExtra("position", getIntent().getStringExtra("position"))
                .putExtra(AppView.UUID_EXTRA, DemoFixtures.PC_UUID).putExtra(AppView.NAME_EXTRA, "Living-room PC")
                .putExtra("host_uuid", DemoFixtures.PC_UUID).putExtra("host_name", "Living-room PC")
                // The game detail: "--ei app 2" opens Racing Game (the running one), any other id its own card.
                .putExtra(GameDetailActivity.EXTRA_HOST_UUID, DemoFixtures.PC_UUID)
                .putExtra(GameDetailActivity.EXTRA_HOST_NAME, "Living-room PC")
                .putExtra(GameDetailActivity.EXTRA_APP_ID, getIntent().getIntExtra("app", 2))
                .putExtra(GameDetailActivity.EXTRA_TITLE, DemoConsole.titleOf(getIntent().getIntExtra("app", 2)));
        if (target == DemoPlugins.class) {
            intent.putExtra("return", new ComponentName(this, DemoConsoleHome.class));
            intent.putExtra("detail", getIntent().getStringExtra("detail"));
        }
        if (asleep && "detail".equals(screen)) {
            // The Laptop's own game, so the page offers Wake PC and play.
            intent.putExtra(GameDetailActivity.EXTRA_HOST_UUID, DemoAsleep.LAPTOP_UUID)
                    .putExtra(GameDetailActivity.EXTRA_HOST_NAME, "Laptop")
                    .putExtra(GameDetailActivity.EXTRA_APP_ID, 11)
                    .putExtra(GameDetailActivity.EXTRA_TITLE, DemoAsleep.LAPTOP_ONLY[0]);
        }
        DemoLibraryTime.askedAt = android.os.SystemClock.elapsedRealtime();
        startActivity(intent.addFlags(Intent.FLAG_ACTIVITY_NEW_TASK | Intent.FLAG_ACTIVITY_CLEAR_TASK));
        finish();
    }
}

/** Pins a launchable PC game to a supported Android launcher. */
package com.limelight.console;

import android.content.Context;
import android.content.pm.ShortcutInfo;
import android.content.pm.ShortcutManager;
import android.os.Build;
import android.widget.Toast;

import androidx.annotation.WorkerThread;

import com.limelight.LimeLog;
import com.limelight.R;
import com.limelight.grid.assets.DiskAssetLoader;
import com.limelight.nativeapi.CachedAppListSource;
import com.limelight.nativeapi.ConsoleSnapshot;
import com.limelight.nvstream.http.ComputerDetails;
import com.limelight.nvstream.http.NvApp;
import com.limelight.outside.GamesOutside;
import com.limelight.utils.ServerHelper;
import com.limelight.utils.ShortcutHelper;

import java.util.Collections;
import java.util.List;
import java.util.function.Supplier;

/** Create shortcut: asks the launcher to keep a game, which it then starts without Nightjar's own pages. */
final class GameShortcut {
    private GameShortcut() {
    }

    /** A recent or favourite alone cannot prove that the PC still uses that number for this game. */
    private static NvApp verified(Context context, ComputerDetails pc, NvApp app, ConsoleSnapshot.Source source,
                                  Supplier<NvApp> listed) {
        if (!GamesOutside.canPublishShortcuts(pc) || app.getAppId() == 0
                || Build.VERSION.SDK_INT < Build.VERSION_CODES.O) return null;
        ShortcutManager manager = context.getSystemService(ShortcutManager.class);
        if (manager == null || !manager.isRequestPinShortcutSupported()) return null;
        if (source != null) {
            if (!pc.uuid.equals(source.hostUuid) || source.appId != app.getAppId() || !source.added
                    || Boolean.FALSE.equals(source.installed) || Boolean.FALSE.equals(source.launchable)) return null;
            return app;
        }
        NvApp found = listed.get();
        return found != null && names(found, app) ? found : null;
    }

    private static boolean names(NvApp listed, NvApp app) {
        return listed.getAppId() == app.getAppId()
                && (app.getAppUuid().isEmpty() ? listed.getAppName().equals(app.getAppName())
                : app.getAppUuid().equalsIgnoreCase(listed.getAppUuid()));
    }

    /** The entry of the PC's saved app list that is {@code app}, or null. Reads and parses that list. */
    @WorkerThread
    static NvApp listed(Context context, ComputerDetails pc, NvApp app) {
        List<NvApp> apps = new CachedAppListSource(context.getCacheDir()).apps(pc);
        if (apps == null) return null;
        for (NvApp candidate : apps) {
            if (names(candidate, app)) return candidate;
        }
        return null;
    }

    static boolean offered(Context context, ComputerDetails pc, NvApp app, ConsoleSnapshot.Source source) {
        return verified(context, pc, app, source, () -> listed(context, pc, app)) != null;
    }

    /** For a page that draws often: {@code listed} is what {@link #listed} found earlier, so this reads no file. */
    static boolean offered(Context context, ComputerDetails pc, NvApp app, ConsoleSnapshot.Source source, NvApp listed) {
        return verified(context, pc, app, source, () -> listed) != null;
    }

    /** {@code source} is null for a game only the PC's own list has, which {@code app} then names in full. */
    static void create(Context context, ComputerDetails pc, NvApp app, ConsoleSnapshot.Source source) {
        ask(context, pc, prepare(context, pc, app, source));
    }

    /** The shortcut {@link #ask} hands to the launcher, or null for a game that cannot have one. Reads the PC's saved app list and the cover. */
    @WorkerThread
    static ShortcutInfo prepare(Context context, ComputerDetails pc, NvApp app, ConsoleSnapshot.Source source) {
        try {
            NvApp target = verified(context, pc, app, source, () -> listed(context, pc, app));
            return target == null ? null : shortcutOf(context, new KnownGames.Game(pc, target, 0, source));
        } catch (RuntimeException e) {
            LimeLog.warning("Create shortcut: it could not be made: " + e);
            return null;
        }
    }

    /** Asks the launcher to keep {@code shortcut}, or says that it cannot be. {@code pc} is the PC as it is now. */
    static void ask(Context context, ComputerDetails pc, ShortcutInfo shortcut) {
        boolean asked = false;
        try {
            asked = shortcut != null && GamesOutside.canPublishShortcuts(pc) && request(context, shortcut);
        } catch (RuntimeException e) {
            LimeLog.warning("Create shortcut: the launcher refused: " + e);
        }
        if (!asked) Toast.makeText(context, R.string.unable_to_pin_shortcut, Toast.LENGTH_LONG).show();
    }

    private static ShortcutInfo shortcutOf(Context context, KnownGames.Game game) {
        if (Build.VERSION.SDK_INT < Build.VERSION_CODES.O) return null;
        NvApp app = game.forShortcut(context);
        String artKey = game.artKey(context);
        // The game's name alone: launchers show it under a small icon, and look covers up by it.
        return new ShortcutInfo.Builder(context, ShortcutHelper.getShortcutIdForGame(game.pc, app))
                .setIntent(ServerHelper.createAppShortcutIntent(context, game.pc, app, artKey))
                .setShortLabel(game.title())
                .setLongLabel(game.title())
                .setIcon(ShortcutHelper.gameIcon(context, new DiskAssetLoader(context).getFile(game.pc.uuid, artKey)))
                .build();
    }

    private static boolean request(Context context, ShortcutInfo shortcut) {
        if (Build.VERSION.SDK_INT < Build.VERSION_CODES.O) return false;
        ShortcutManager manager = context.getSystemService(ShortcutManager.class);
        // One that was turned off with its PC or its game cannot be asked for again until it is back on.
        manager.enableShortcuts(Collections.singletonList(shortcut.getId()));
        return manager.requestPinShortcut(shortcut, null);
    }
}

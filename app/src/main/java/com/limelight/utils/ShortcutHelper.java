package com.limelight.utils;

import android.annotation.TargetApi;
import android.app.Activity;
import android.content.Context;
import android.content.Intent;
import android.content.pm.ShortcutInfo;
import android.content.pm.ShortcutManager;
import android.graphics.Bitmap;
import android.graphics.BitmapFactory;
import android.graphics.Canvas;
import android.graphics.Paint;
import android.graphics.Rect;
import android.graphics.drawable.Icon;
import android.os.Build;

import com.limelight.AppView;
import com.limelight.LimeLog;
import com.limelight.R;
import com.limelight.grid.assets.PlaceholderArt;
import com.limelight.nvstream.http.ComputerDetails;
import com.limelight.nvstream.http.NvApp;
import com.limelight.outside.GamesOutside;

import java.io.File;
import java.util.Collections;
import java.util.ArrayList;
import java.util.HashSet;
import java.util.LinkedHashSet;
import java.util.LinkedList;
import java.util.List;
import java.util.Map;
import java.util.Set;
import java.util.UUID;
import java.util.concurrent.ConcurrentHashMap;

/**
 * Publishes, updates, pins, and disables Android dynamic launcher shortcuts and delegates
 * Android TV home-screen channel updates to {@link TvChannelHelper}.
 */
public class ShortcutHelper {
    public static final String CONTINUE_SUFFIX = ":continue";
    /** An adaptive icon is 108 dp wide, which is 432 px on the sharpest screens. */
    private static final int ICON_PX = 432;

    private final ShortcutManager sm;
    private final Activity context;
    private final TvChannelHelper tvChannelHelper;
    /**
     * The name each PC's shortcut was last published under by {@link #createAppViewShortcutForOnlineHost}, by UUID.
     * The shortcut is built from the UUID and that name alone, so a poll that changed neither asks the system's
     * shortcut service nothing. Polls come from several threads.
     */
    private final Map<String, String> published = new ConcurrentHashMap<>();

    public ShortcutHelper(Activity context) {
        this.context = context;
        sm = context.getSystemService(ShortcutManager.class);
        this.tvChannelHelper = new TvChannelHelper(context);
    }

    private void reapShortcutsForDynamicAdd() {
        if (sm == null) return;
        // Any PC's shortcut may be the one that goes.
        published.clear();
        List<ShortcutInfo> dynamicShortcuts = new ArrayList<>(sm.getDynamicShortcuts());
        while (!dynamicShortcuts.isEmpty() && dynamicShortcuts.size() >= sm.getMaxShortcutCountPerActivity()) {
            ShortcutInfo maxRankShortcut = dynamicShortcuts.get(0);
            for (ShortcutInfo scut : dynamicShortcuts) {
                if (maxRankShortcut.getRank() < scut.getRank()) {
                    maxRankShortcut = scut;
                }
            }
            sm.removeDynamicShortcuts(Collections.singletonList(maxRankShortcut.getId()));
            dynamicShortcuts.remove(maxRankShortcut);
        }
    }

    private List<ShortcutInfo> getAllShortcuts() {
        if (sm == null) return Collections.emptyList();
        LinkedList<ShortcutInfo> list = new LinkedList<>();
        list.addAll(sm.getDynamicShortcuts());
        list.addAll(sm.getPinnedShortcuts());
        return list;
    }

    private ShortcutInfo getInfoForId(String id) {
        List<ShortcutInfo> shortcuts = getAllShortcuts();

        for (ShortcutInfo info : shortcuts) {
            if (info.getId().equals(id)) {
                return info;
            }
        }

        return null;
    }

    private boolean isExistingDynamicShortcut(String id) {
        if (sm == null) return false;
        for (ShortcutInfo si : sm.getDynamicShortcuts()) {
            if (si.getId().equals(id)) {
                return true;
            }
        }

        return false;
    }

    public void reportComputerShortcutUsed(ComputerDetails computer) {
        if (sm != null && getInfoForId(computer.uuid) != null) {
            sm.reportShortcutUsed(computer.uuid);
        }
    }

    /** {@code artKey}: the launch's cover key ({@code Game.EXTRA_APP_ART_KEY}), or null. */
    public void reportGameLaunched(ComputerDetails computer, NvApp app, String artKey) {
        GamesOutside.hostAnswered(context, computer);
        if (!GamesOutside.canPublishShortcuts(computer)) return;
        tvChannelHelper.createTvChannel(computer);
        String resolvedArtKey = tvChannelHelper.addGameToChannel(computer, app, artKey);
        if (app.getRole() == NvApp.Role.STREAM) {
            // A convenience: the system's shortcut service failing must not stop the stream being started.
            try {
                reportContinue(computer, app, resolvedArtKey != null ? resolvedArtKey : artKey);
            } catch (RuntimeException e) {
                LimeLog.warning("Could not update the Continue shortcut: " + e);
            }
        }
    }

    void reportContinue(ComputerDetails computer, NvApp app) {
        reportContinue(computer, app, null);
    }

    /**
     * Long-pressing the app icon offers the last game first. There is one Continue shortcut across all PCs. It names
     * no game: a player who lets the names show outside the app gets the last games instead ({@code IconGames}).
     */
    void reportContinue(ComputerDetails computer, NvApp app, String artKey) {
        if (sm == null || !GamesOutside.canPublishShortcuts(computer) || GamesOutside.allowed(context)) return;
        String id = computer.uuid + CONTINUE_SUFFIX;
        List<String> others = new ArrayList<>();
        for (ShortcutInfo info : sm.getDynamicShortcuts()) {
            if (info.getId().endsWith(CONTINUE_SUFFIX) && !info.getId().equals(id)) others.add(info.getId());
        }
        if (!others.isEmpty()) sm.removeDynamicShortcuts(others);
        String label = context.getString(R.string.console_section_continue);
        ShortcutInfo info = new ShortcutInfo.Builder(context, id)
                .setIntent(ServerHelper.createAppShortcutIntent(context, computer, app, artKey))
                .setShortLabel(label)
                .setLongLabel(label)
                .setIcon(Icon.createWithResource(context, R.mipmap.ic_pc_scut))
                .setRank(0)
                .build();
        if (!isExistingDynamicShortcut(id)) reapShortcutsForDynamicAdd();
        // Also replaces this PC's previous one: the same id.
        sm.addDynamicShortcuts(Collections.singletonList(info));
        sm.reportShortcutUsed(id);
    }

    /**
     * Takes the Continue shortcut away where the games themselves are {@code listed}, and the game's name out of one
     * that an earlier version made.
     */
    public static void tidyContinue(Context context, ShortcutManager manager, boolean listed) {
        List<String> dynamic = new ArrayList<>();
        for (ShortcutInfo info : manager.getDynamicShortcuts()) {
            if (info.getId().endsWith(CONTINUE_SUFFIX)) dynamic.add(info.getId());
        }
        if (listed) {
            if (!dynamic.isEmpty()) manager.removeDynamicShortcuts(dynamic);
            return;
        }
        String label = context.getString(R.string.console_section_continue);
        List<ShortcutInfo> renamed = new ArrayList<>();
        List<ShortcutInfo> all = new ArrayList<>(manager.getDynamicShortcuts());
        all.addAll(manager.getPinnedShortcuts());
        for (ShortcutInfo info : all) {
            if (info.getId().endsWith(CONTINUE_SUFFIX) && !label.contentEquals(String.valueOf(info.getShortLabel()))) {
                // What is not set here stays as it is.
                renamed.add(new ShortcutInfo.Builder(context, info.getId()).setShortLabel(label).setLongLabel(label).build());
            }
        }
        if (!renamed.isEmpty()) manager.updateShortcuts(renamed);
    }

    public void createAppViewShortcut(ComputerDetails computer, boolean forceAdd, boolean newlyPaired) {
        if (sm != null) {
            ShortcutInfo sinfo = new ShortcutInfo.Builder(context, computer.uuid)
                    .setIntent(ServerHelper.createPcShortcutIntent(context, computer))
                    .setShortLabel(computer.displayName())
                    .setLongLabel(computer.displayName())
                    .setIcon(Icon.createWithResource(context, R.mipmap.ic_pc_scut))
                    .build();

            ShortcutInfo existingSinfo = getInfoForId(computer.uuid);
            if (existingSinfo != null) {
                // Update in place
                sm.updateShortcuts(Collections.singletonList(sinfo));
                sm.enableShortcuts(Collections.singletonList(computer.uuid));
            }

            // Reap shortcuts to make space for this if it's new
            // NOTE: This CAN'T be an else on the above if, because it's
            // possible that we have an existing shortcut but it's not a dynamic one.
            if (!isExistingDynamicShortcut(computer.uuid)) {
                // To avoid a random carousel of shortcuts popping in and out based on polling status,
                // we only add shortcuts if it's not at the limit or the user made a conscious action
                // to interact with this PC.

                if (forceAdd) {
                    // This should free an entry for us to add one below
                    reapShortcutsForDynamicAdd();
                }

                // We still need to check the maximum shortcut count even after reaping,
                // because there's a possibility that it could be zero.
                if (sm.getDynamicShortcuts().size() < sm.getMaxShortcutCountPerActivity()) {
                    // Add a shortcut if there is room
                    sm.addDynamicShortcuts(Collections.singletonList(sinfo));
                }
            }
        }

        if (newlyPaired) {
            // Avoid hammering the channel API for each computer poll because it will throttle us
            tvChannelHelper.createTvChannel(computer);
            // Games stand in it only when the player lets their names out: no question about an empty channel.
            if (GamesOutside.allowed(context)) tvChannelHelper.requestChannelOnHomeScreen(computer);
        }
    }

    public void createAppViewShortcutForOnlineHost(ComputerDetails details) {
        String uuid = details.uuid;
        String name = details.displayName();
        if (uuid == null || name == null) {
            createAppViewShortcut(details, false, false);
            return;
        }
        if (name.equals(published.get(uuid))) {
            return;
        }
        createAppViewShortcut(details, false, false);
        // Remembered only once it is among the dynamic shortcuts: with no room for it yet, the next poll tries again.
        if (isExistingDynamicShortcut(uuid)) {
            published.put(uuid, name);
        }
    }

    /** The next poll of each PC publishes its shortcut again; shortcuts may have changed behind this helper's back. */
    public void forgetPublished() {
        published.clear();
    }

    /** Asks the launcher to pin a shortcut that opens this PC's library. */
    public boolean createPinnedPcShortcut(ComputerDetails computer) {
        if (sm == null || Build.VERSION.SDK_INT < Build.VERSION_CODES.O || !sm.isRequestPinShortcutSupported()) {
            return false;
        }
        ShortcutInfo info = new ShortcutInfo.Builder(context, computer.uuid)
                .setIntent(ServerHelper.createPcShortcutIntent(context, computer))
                .setShortLabel(computer.displayName())
                .setLongLabel(computer.displayName())
                .setIcon(Icon.createWithResource(context, R.mipmap.ic_pc_scut))
                .build();
        return sm.requestPinShortcut(info, null);
    }

    /** Validate the shortcut's key syntax only. All lookups use the full, unchanged key. */
    public static boolean validHostKey(String key) {
        if (key == null) return false;
        int separator = key.indexOf('#');
        try {
            UUID.fromString(separator < 0 ? key : key.substring(0, separator));
            if (separator < 0) return true;
            String port = key.substring(separator + 1);
            return port.matches("[1-9][0-9]{0,4}") && Integer.parseInt(port) <= 65535;
        } catch (IllegalArgumentException e) {
            return false;
        }
    }

    public static String getShortcutIdForGame(ComputerDetails computer, NvApp app) {
        if (!app.getAppUuid().isEmpty()) return computer.uuid + ":app:" + app.getAppUuid();
        // Keep legacy IDs for plain keys. A numeric app ID must not extend a port.
        return computer.uuid + (computer.uuid.contains("#") ? ":id:" : "") + app.getAppId();
    }

    /** The middle of the cover, which is taller than an icon; the app's PC icon without one. */
    public static Icon gameIcon(Context context, File file) {
        Bitmap cover = PlaceholderArt.isCover(file) ? BitmapFactory.decodeFile(file.getPath()) : null;
        if (cover == null) return Icon.createWithResource(context, R.mipmap.ic_pc_scut);
        int side = Math.min(cover.getWidth(), cover.getHeight());
        int left = (cover.getWidth() - side) / 2;
        int top = (cover.getHeight() - side) / 2;
        Bitmap square = Bitmap.createBitmap(ICON_PX, ICON_PX, Bitmap.Config.ARGB_8888);
        new Canvas(square).drawBitmap(cover, new Rect(left, top, left + side, top + side),
                new Rect(0, 0, ICON_PX, ICON_PX), new Paint(Paint.FILTER_BITMAP_FLAG));
        cover.recycle();
        return Build.VERSION.SDK_INT >= Build.VERSION_CODES.O ? Icon.createWithAdaptiveBitmap(square)
                : Icon.createWithBitmap(square);
    }

    public boolean canPinGame(ComputerDetails computer) {
        return Build.VERSION.SDK_INT >= Build.VERSION_CODES.O && GamesOutside.canPublishShortcuts(computer)
                && sm != null && sm.isRequestPinShortcutSupported();
    }

    @TargetApi(Build.VERSION_CODES.O)
    public boolean createPinnedGameShortcut(ComputerDetails computer, NvApp app, Bitmap iconBits) {
        if (canPinGame(computer)) {
            Icon appIcon;

            if (iconBits != null) {
                appIcon = Icon.createWithAdaptiveBitmap(iconBits);
            } else {
                appIcon = Icon.createWithResource(context, R.mipmap.ic_pc_scut);
            }

            ShortcutInfo sInfo = new ShortcutInfo.Builder(context, getShortcutIdForGame(computer, app))
                .setIntent(ServerHelper.createAppShortcutIntent(context, computer, app))
                .setShortLabel(app.getAppName() + " (" + computer.displayName() + ")")
                .setIcon(appIcon)
                .build();

            return sm.requestPinShortcut(sInfo, null);
        } else {
            return false;
        }
    }

    public void disableComputerShortcut(ComputerDetails computer, CharSequence reason) {
        if (computer.uuid != null) {
            published.remove(computer.uuid);
        }
        tvChannelHelper.deleteChannel(computer);
        if (sm == null) return;
        // Delete the computer shortcut itself
        if (getInfoForId(computer.uuid) != null) {
            sm.disableShortcuts(Collections.singletonList(computer.uuid), reason);
        }

        // Delete all associated app shortcuts too
        List<ShortcutInfo> shortcuts = getAllShortcuts();
        LinkedList<String> appShortcutIds = new LinkedList<>();
        for (ShortcutInfo info : shortcuts) {
            Intent intent = info.getIntent();
            if (intent != null && computer.uuid.equals(intent.getStringExtra(AppView.UUID_EXTRA))) {
                appShortcutIds.add(info.getId());
            }
        }
        sm.disableShortcuts(appShortcutIds, reason);
    }

    /** Takes the pins of games that left the PC out of use. One question to the system, however many left. */
    public void disableAppShortcuts(ComputerDetails computer, List<NvApp> apps, CharSequence reason) {
        for (NvApp app : apps) tvChannelHelper.deleteProgram(computer, app);
        List<String> ids = existingShortcutIds(computer, apps);
        if (!ids.isEmpty()) sm.disableShortcuts(ids, reason);
    }

    /** Puts the pins of games that are back into use, as {@link #disableAppShortcuts}. */
    public void enableAppShortcuts(ComputerDetails computer, List<NvApp> apps) {
        if (!GamesOutside.canPublishShortcuts(computer)) return;
        List<String> ids = existingShortcutIds(computer, apps);
        if (!ids.isEmpty()) sm.enableShortcuts(ids);
    }

    private List<String> existingShortcutIds(ComputerDetails computer, List<NvApp> apps) {
        if (sm == null || apps.isEmpty()) return Collections.emptyList();
        Set<String> wanted = new HashSet<>();
        for (NvApp app : apps) wanted.add(getShortcutIdForGame(computer, app));
        Set<String> found = new LinkedHashSet<>();
        for (ShortcutInfo info : getAllShortcuts()) {
            if (wanted.contains(info.getId())) found.add(info.getId());
        }
        return new ArrayList<>(found);
    }
}

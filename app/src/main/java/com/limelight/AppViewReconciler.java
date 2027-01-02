package com.limelight;

import android.content.Context;

import com.limelight.computers.HostCapabilityCache;
import com.limelight.nativeapi.ConsoleRepository;
import com.limelight.nativeapi.ConsoleSnapshot;
import com.limelight.nvstream.http.ComputerDetails;
import com.limelight.nvstream.http.NvApp;
import com.limelight.nvstream.http.NvHTTP;
import com.limelight.utils.CacheHelper;

import org.xmlpull.v1.XmlPullParserException;

import java.io.IOException;
import java.io.StringReader;
import java.util.ArrayDeque;
import java.util.ArrayList;
import java.util.Collections;
import java.util.HashMap;
import java.util.HashSet;
import java.util.List;
import java.util.Map;

/**
 * Cached app-list loading, server-info running-state sync, and UUID/ID-aware app catalogue
 * reconciliation with hidden-app ID remapping extracted from {@link AppView}.
 */
final class AppViewReconciler {
    private AppViewReconciler() {}

    static void populateAppGridWithCache(AppView view) {
        // The grid says it is loading until the saved list (or the host's) paints; a cache miss
        // must not wait for the reader to say so.
        view.loadAppsBlocking();
        Context app = view.getApplicationContext();
        String uuid = view.uuidString;
        com.limelight.grid.AppGridAdapter adapter = view.appGridAdapter;
        Thread reader = new Thread(() -> {
            String raw = null;
            List<NvApp> parsed = null;
            try {
                // The cache can hold a few hundred games: read and parse it off the UI thread.
                raw = CacheHelper.readInputStreamToString(CacheHelper.openCacheFileForInput(app.getCacheDir(), "applist", uuid));
                parsed = NvHTTP.getAppListByReader(new StringReader(raw), HostCapabilityCache.load(app, uuid));
            } catch (IOException | XmlPullParserException e) {
                if (raw != null) {
                    LimeLog.warning("Saved applist corrupted");
                    e.printStackTrace();
                }
                LimeLog.info("Loading applist from the network");
            }
            String rawList = raw;
            List<NvApp> apps = parsed;
            if (apps == null) return;
            view.runOnUiThread(() -> {
                if (view.isFinishing() || view.isDestroyed() || view.appGridAdapter != adapter || adapter == null) return;
                // A poll may have brought the host's own list while the cache was read: it is newer.
                if (view.lastRawApplist != null) return;
                view.lastRawApplist = rawList;
                updateUiWithAppList(view, apps, true);
                LimeLog.info("Loaded applist from cache");
            });
        }, "applist-cache");
        reader.setDaemon(true);
        reader.start();
    }

    /**
     * Reads when and how long this PC says its apps were played, from the library Home last saved, and hands them to
     * the grid for the sort chosen on Home. A PC without a saved library says nothing, and its list sorts by title.
     */
    static void readPlayed(AppView view) {
        ComputerDetails pc = view.computer;
        com.limelight.computers.ComputerManagerService.ComputerManagerBinder binder = view.managerBinder;
        if (pc == null || binder == null || view.appGridAdapter == null) return;
        Context app = view.getApplicationContext();
        String uniqueId = binder.getUniqueId();
        Thread reader = new Thread(() -> {
            Map<Integer, Long> lastPlayed = new HashMap<>();
            Map<Integer, Long> playtimeMinutes = new HashMap<>();
            try {
                ConsoleSnapshot snapshot = ConsoleRepository.create(app, uniqueId).cached(Collections.singletonList(pc));
                for (ConsoleSnapshot.Host host : snapshot.hosts) {
                    if (host.uuid == null || !host.uuid.equalsIgnoreCase(pc.uuid)) continue;
                    for (ConsoleSnapshot.Source source : host.sources) {
                        // A game the PC found in a store but has not added has no app in this list.
                        if (!source.added) continue;
                        if (source.lastPlayed != null) lastPlayed.put(source.appId, source.lastPlayed);
                        if (source.playtimeMinutes != null) playtimeMinutes.put(source.appId, source.playtimeMinutes.longValue());
                    }
                }
            } catch (RuntimeException | LinkageError e) {
                LimeLog.warning("The PC's play times could not be read: " + e);
                return;
            }
            view.runOnUiThread(() -> {
                if (view.isFinishing() || view.isDestroyed() || view.appGridAdapter == null) return;
                view.appGridAdapter.setPlayed(lastPlayed, playtimeMinutes);
            });
        }, "applist-played");
        reader.setDaemon(true);
        reader.start();
    }

    static void updateUiWithServerinfo(AppView view, final ComputerDetails details) {
        view.runOnUiThread(() -> {
            if (view.isFinishing() || view.isDestroyed()) {
                return;
            }
            if (view.appGridAdapter == null) return;
            boolean updated = false;

            // Update the full catalogue so a filtered or hidden running app never keeps a stale badge.
            for (AppView.AppObject app : view.appGridAdapter.getAllApps()) {
                boolean running = app.app.matchesRunningApp(details.runningGameId, details.runningGameUuid);
                if (app.isRunning != running) {
                    app.isRunning = running;
                    updated = true;
                }
            }

            if (updated) {
                view.appGridAdapter.notifyDataSetChanged();
                view.updateLibraryState();
            }
            view.viewChrome.showPcState(details.state == ComputerDetails.State.ONLINE);
        });
    }

    static void updateUiWithAppList(AppView view, final List<NvApp> appList) {
        updateUiWithAppList(view, appList, false);
    }

    private static void updateUiWithAppList(AppView view, List<NvApp> appList, boolean cached) {
        view.runOnUiThread(() -> {
            if (view.isFinishing() || view.isDestroyed()) {
                return;
            }
            view.lastAppListEmpty = appList.isEmpty();
            // The first saved list of a PC without the native API makes Home available.
            view.viewChrome.refreshBar();
            boolean updated = false;
            List<AppView.AppObject> removedApps = view.appGridAdapter.getAllApps();
            Map<NvApp, AppView.AppObject> matches = matchApps(appList, removedApps);
            List<AppView.AppObject> addedApps = new ArrayList<>();
            HashSet<Integer> remappedIds = new HashSet<>();
            HashSet<Integer> remappedHiddenIds = new HashSet<>();

            // First handle app updates and additions
            for (NvApp app : appList) {
                AppView.AppObject existingApp = matches.get(app);
                if (existingApp != null) {
                    if (existingApp.app.getAppId() != app.getAppId()) {
                        remappedIds.add(existingApp.app.getAppId());
                        if (existingApp.isHidden) remappedHiddenIds.add(app.getAppId());
                    }
                    // Found the app; update its properties
                    if (existingApp.app.getAppId() != app.getAppId() ||
                            !existingApp.app.getAppName().equals(app.getAppName()) ||
                            !existingApp.app.getAppUuid().equals(app.getAppUuid()) ||
                            existingApp.app.getHostIndex() != app.getHostIndex() ||
                            !existingApp.app.getArtVersion().equals(app.getArtVersion()) ||
                            existingApp.app.getRole() != app.getRole() ||
                            existingApp.app.isHdrSupported() != app.isHdrSupported()) {
                        existingApp.app = app;
                        updated = true;
                    }
                } else {
                    // This app must be new
                    addedApps.add(new AppView.AppObject(app));

                    updated = true;
                }
            }

            // We could have leftover shortcuts from last time this PC was paired or if an app was removed then
            // added again. Enable those shortcuts again if present.
            List<NvApp> added = new ArrayList<>(addedApps.size());
            for (AppView.AppObject app : addedApps) added.add(app.app);
            view.shortcutHelper.enableAppShortcuts(view.computer, added);

            // Next handle app removals
            if (!removedApps.isEmpty()) {
                Map<Integer, String> nonEmptyUuidById = new HashMap<>(appList.size());
                for (NvApp app : appList) {
                    if (!app.getAppUuid().isEmpty()) {
                        String prev = nonEmptyUuidById.get(app.getAppId());
                        if (prev == null) nonEmptyUuidById.put(app.getAppId(), app.getAppUuid());
                        else if (!prev.equals(app.getAppUuid())) nonEmptyUuidById.put(app.getAppId(), "");
                    }
                }
                for (AppView.AppObject existingApp : removedApps) {
                    if (!existingApp.app.getAppUuid().isEmpty()) {
                        String replacementUuid = nonEmptyUuidById.get(existingApp.app.getAppId());
                        if (replacementUuid != null && !replacementUuid.equals(existingApp.app.getAppUuid())) {
                            // A different known game owns this number now; it must not inherit hiding.
                            remappedIds.add(existingApp.app.getAppId());
                        }
                    }
                    updated = true;
                }
                List<NvApp> removed = new ArrayList<>(removedApps.size());
                for (AppView.AppObject app : removedApps) removed.add(app.app);
                view.shortcutHelper.disableAppShortcuts(view.computer, removed, "App removed from PC");
            }

            view.appGridAdapter.applyAppChanges(addedApps, removedApps, remappedIds.isEmpty() && updated);

            if (!remappedIds.isEmpty()) {
                // Apply all ID moves together so hosts swapping IDs cannot lose a hidden choice.
                view.hiddenAppIds.removeAll(remappedIds);
                view.hiddenAppIds.addAll(remappedHiddenIds);
                view.updateHiddenApps(true);
            }
            // A disk read can finish after the network already reported a failure or disconnection.
            if (cached && view.libraryStatus == R.string.applist_load_failed) {
                view.updateLibraryState();
            } else {
                view.showAppListStatus(view.computer.state == ComputerDetails.State.OFFLINE ? R.string.library_offline
                        : !view.computer.hasPermission(ComputerDetails.PERMISSION_LIST) ? R.string.applist_permission_required
                        : appList.isEmpty() ? (view.computer.isJoinOnlyGuest() ? R.string.library_nobody_playing : R.string.library_no_apps) : 0);
            }
        });
    }

    private static Map<NvApp, AppView.AppObject> matchApps(List<NvApp> apps, List<AppView.AppObject> unmatched) {
        Map<NvApp, AppView.AppObject> matches = new HashMap<>(apps.size());
        if (unmatched.isEmpty() || apps.isEmpty()) return matches;
        boolean[] taken = new boolean[unmatched.size()];
        Map<String, ArrayDeque<Integer>> byUuid = new HashMap<>(unmatched.size());
        for (int i = 0; i < unmatched.size(); i++) {
            String uuid = unmatched.get(i).app.getAppUuid();
            if (!uuid.isEmpty()) {
                byUuid.computeIfAbsent(uuid, k -> new ArrayDeque<>(1)).addLast(i);
            }
        }
        // Resolve UUIDs before legacy numbers, using the original catalogue throughout. Otherwise
        // an ID move can make a legacy item consume a known game's identity later in the same poll.
        for (NvApp app : apps) {
            String uuid = app.getAppUuid();
            if (uuid.isEmpty()) continue;
            ArrayDeque<Integer> q = byUuid.get(uuid);
            if (q != null && !q.isEmpty()) {
                int idx = q.pollFirst();
                taken[idx] = true;
                matches.put(app, unmatched.get(idx));
            }
        }
        Map<Integer, ArrayDeque<Integer>> byId = new HashMap<>(unmatched.size());
        Map<Integer, ArrayDeque<Integer>> legacyById = new HashMap<>();
        for (int i = 0; i < unmatched.size(); i++) {
            if (taken[i]) continue;
            NvApp previous = unmatched.get(i).app;
            int id = previous.getAppId();
            byId.computeIfAbsent(id, k -> new ArrayDeque<>(1)).addLast(i);
            if (previous.getAppUuid().isEmpty()) {
                legacyById.computeIfAbsent(id, k -> new ArrayDeque<>(1)).addLast(i);
            }
        }
        for (NvApp app : apps) {
            if (matches.containsKey(app)) continue;
            ArrayDeque<Integer> q = app.getAppUuid().isEmpty()
                    ? byId.get(app.getAppId())
                    : legacyById.get(app.getAppId());
            if (q == null) continue;
            while (!q.isEmpty() && taken[q.peekFirst()]) q.pollFirst();
            if (!q.isEmpty()) {
                int idx = q.pollFirst();
                taken[idx] = true;
                matches.put(app, unmatched.get(idx));
            }
        }
        List<AppView.AppObject> remaining = new ArrayList<>();
        for (int i = 0; i < unmatched.size(); i++) {
            if (!taken[i]) remaining.add(unmatched.get(i));
        }
        unmatched.clear();
        unmatched.addAll(remaining);
        return matches;
    }
}

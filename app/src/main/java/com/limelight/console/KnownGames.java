/**
 * The games of the paired PCs as this device has them saved, for what shows them outside the app
 * ({@link com.limelight.outside.GamesOutside}). Asks no PC for anything; hidden games are left out.
 */
package com.limelight.console;

import android.content.Context;

import com.limelight.computers.ComputerDatabaseManager;
import com.limelight.computers.HostCapabilityCache;
import com.limelight.grid.assets.ChosenPictures;
import com.limelight.grid.assets.DiskAssetLoader;
import com.limelight.grid.assets.PlaceholderArt;
import com.limelight.nativeapi.ConsoleRepository;
import com.limelight.nativeapi.ConsoleSnapshot;
import com.limelight.nativeapi.RecentsStore;
import com.limelight.nvstream.http.ComputerDetails;
import com.limelight.nvstream.http.NvApp;
import com.limelight.nvstream.http.PairingManager;
import com.limelight.nvstream.http.PlayLink;
import com.limelight.utils.PlayLinks;

import java.util.ArrayList;
import java.util.Collections;
import java.util.Comparator;
import java.util.HashMap;
import java.util.List;
import java.util.Map;

public final class KnownGames {
    public static final class Game {
        public final ComputerDetails pc;
        public final NvApp app;
        /** When it was played last, here or as its PC says; 0 for never or unknown. */
        public final long playedAtMs;
        private final ConsoleSnapshot.Source source;
        private String link;

        Game(ComputerDetails pc, NvApp app, long playedAtMs, ConsoleSnapshot.Source source) {
            this.pc = pc;
            this.app = app;
            this.playedAtMs = playedAtMs;
            this.source = source;
        }

        public String title() {
            return app.getAppName();
        }

        /** The link to the game's page, or null when none can be made. */
        public synchronized String link(Context context) {
            if (link == null) link = PlayLink.make(pc.uuid, appKey(context), title());
            return link;
        }

        private String appKey(Context context) {
            return source == null && !app.getAppUuid().isEmpty() ? app.getAppUuid()
                    : PlayLinks.appKey(context, pc, source, app.getAppId());
        }

        /** The game as a shortcut names it: by the PC's lasting id where it has one, so a renumbered list is no harm. */
        public NvApp forShortcut(Context context) {
            NvApp out = new NvApp(title(), app.getAppId(), app.isHdrSupported());
            String key = appKey(context);
            if (!key.equals(Integer.toString(app.getAppId()))) out.setAppUuid(key);
            return out;
        }

        /** The key of the game's cover on this device, or the one it would have. */
        public String artKey(Context context) {
            DiskAssetLoader disk = new DiskAssetLoader(context);
            String key = ChosenPictures.artKey(context, pc.uuid, app);
            if (ChosenPictures.isChosen(key)) return key;
            // A native host that says the game has no cover sends a grey stand-in for one.
            if (PlaceholderArt.isCover(disk.getFile(pc.uuid, key))
                    || source != null && source.installId != null && source.coverPath == null) {
                return key;
            }
            String cached = disk.findCachedCoverKey(pc.uuid, app.getAppId());
            return cached == null ? key : cached;
        }
    }

    /** Those played last first, then in the order of the PCs. */
    public final List<Game> games;
    /** The PCs whose games were never read here. */
    public final List<String> unread;
    /** What was played on this device, newest first; may name games that are hidden or gone by now. */
    public final List<Game> recents;

    private KnownGames(List<Game> games, List<String> unread, List<Game> recents) {
        this.games = Collections.unmodifiableList(games);
        this.unread = Collections.unmodifiableList(unread);
        this.recents = Collections.unmodifiableList(recents);
    }

    /** Reads files: not on the main thread. */
    public static KnownGames read(Context context) {
        Map<String, ComputerDetails> pcs = new HashMap<>();
        List<ComputerDetails> paired = new ArrayList<>();
        java.util.Set<String> hidden = com.limelight.computers.HiddenDevices.keys(context);
        ComputerDatabaseManager saved = new ComputerDatabaseManager(context);
        try {
            for (ComputerDetails pc : saved.getAllComputers()) {
                if (pc.uuid == null || pc.serverCert == null || hidden.contains(pc.uuid)) continue;
                pc.caps = HostCapabilityCache.load(context, pc.uuid);
                // As saved: nobody has asked it anything, and it counts as away.
                pc.pairState = PairingManager.PairState.PAIRED;
                pc.state = ComputerDetails.State.OFFLINE;
                pcs.put(pc.uuid, pc);
                paired.add(pc);
            }
        } finally {
            saved.close();
        }

        List<RecentsStore.Recent> played = ConsoleRepository.loadRecents(context);
        List<Game> games = new ArrayList<>();
        List<String> unread = new ArrayList<>();
        for (ConsoleSnapshot.Host host : ConsoleRepository.saved(context, paired).hosts) {
            ComputerDetails pc = pcs.get(host.uuid);
            if (pc == null) continue;
            if (host.status == ConsoleSnapshot.Status.UNAVAILABLE) unread.add(host.uuid);
            for (ConsoleSnapshot.Source source : host.sources) {
                if (source.hidden || !source.added || Boolean.FALSE.equals(source.launchable)
                        || source.title == null || source.title.trim().isEmpty()) {
                    continue;
                }
                NvApp app = CoverLoaders.appOf(source.title, source.appId, source);
                app.setHostCapabilities(pc.caps);
                // Tiles that control the PC are no games.
                if (app.getControl() != NvApp.Control.NONE) continue;
                games.add(new Game(pc, app, playedAt(source, played), source));
            }
        }
        // A stable sort: equals keep the order of their PC.
        games.sort(Comparator.comparingLong((Game game) -> game.playedAtMs).reversed());

        List<Game> recents = new ArrayList<>();
        for (RecentsStore.Recent recent : played) {
            ComputerDetails pc = pcs.get(recent.hostUuid);
            if (pc == null) continue;
            Game known = find(games, recent);
            if (known == null) {
                NvApp app = new NvApp(recent.title, recent.appId, false);
                app.setAppUuid(recent.stableId);
                known = new Game(pc, app, recent.playedAtMs, null);
            }
            recents.add(known);
        }
        return new KnownGames(games, unread, recents);
    }

    private static long playedAt(ConsoleSnapshot.Source source, List<RecentsStore.Recent> played) {
        long at = source.lastPlayed == null ? 0 : source.lastPlayed * 1000L;
        for (RecentsStore.Recent recent : played) {
            if (recent.hostUuid.equals(source.hostUuid) && same(source.stableId(), source.appId, recent)) {
                at = Math.max(at, recent.playedAtMs);
            }
        }
        return at;
    }

    private static Game find(List<Game> games, RecentsStore.Recent recent) {
        for (Game game : games) {
            if (game.pc.uuid.equals(recent.hostUuid)
                    && same(game.app.getStableId(), game.app.getAppId(), recent)) {
                return game;
            }
        }
        return null;
    }

    private static boolean same(String stableId, int appId, RecentsStore.Recent recent) {
        return stableId.isEmpty() || recent.stableId.isEmpty() ? appId != 0 && appId == recent.appId
                : stableId.equalsIgnoreCase(recent.stableId);
    }
}

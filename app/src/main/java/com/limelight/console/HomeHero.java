package com.limelight.console;

import android.content.Context;

import com.google.android.material.button.MaterialButton;
import com.limelight.R;
import com.limelight.computers.GameAction;
import com.limelight.nativeapi.ConsoleSnapshot;
import com.limelight.nativeapi.KnownCapabilities;
import com.limelight.nativeapi.NativeCapabilities;
import com.limelight.nativeapi.NativeSession;
import com.limelight.nativeapi.StreamMove;
import com.limelight.utils.ContinueHereGate;
import com.limelight.nvstream.http.ComputerDetails;
import com.limelight.nvstream.http.HostCapabilities;
import com.limelight.nvstream.http.NvApp;
import com.limelight.ui.GlassForm;

import java.util.ArrayList;
import java.util.List;

/**
 * The games Home's stage can have on a phone and a handheld and what its Play does. The games to continue; without any the
 * favourites, without any the first games of the library; with no game at all there is no stage.
 */
final class HomeHero {
    static final String SHELF = "shelf:hero";
    /** How many games there are to choose from when they come from the library. */
    private static final int FROM_LIBRARY = 5;

    enum Source { CONTINUE, FAVOURITES, RECENT, LIBRARY }

    final List<HomeModel.GameCard> games;
    final Source source;
    /** The game the stage turned to, which need not be one to continue. */
    private HomeModel.GameCard turned;

    HomeHero(List<HomeModel.GameCard> games, Source source) {
        this.games = games;
        this.source = source;
    }

    /** The hero of this library, or null when it has no game to show. */
    static HomeHero pick(HomeModel model, HomeView.Group group) {
        if (!model.continuePlaying.isEmpty()) return new HomeHero(model.continuePlaying, Source.CONTINUE);
        if (!model.favourites.isEmpty()) return new HomeHero(model.favourites, Source.FAVOURITES);
        for (HomeModel.Row row : model.rows(group)) {
            List<HomeModel.GameCard> games = new ArrayList<>();
            for (HomeModel.GameCard card : row.cards) {
                if (!card.notAdded() && games.size() < FROM_LIBRARY) games.add(card);
            }
            if (!games.isEmpty()) {
                return new HomeHero(games, row.kind == HomeModel.RowKind.RECENT ? Source.RECENT : Source.LIBRARY);
            }
        }
        return null;
    }

    /**
     * Whether the stage turns to the game the player is at, as a TV's does: a look whose artwork is the ground of the whole page has
     * no other place for it. Elsewhere it keeps the game to continue.
     */
    static boolean follows(Context context) {
        com.limelight.ui.PluginContext look = com.limelight.ui.PluginContext.of(context);
        return look != null && (look.artPage || "center".equals(look.home.optString("stage"))) && GlassForm.of(context) != GlassForm.TELEVISION;
    }

    void turn(HomeModel.GameCard game) {
        turned = game;
    }

    /** The game with this key while the stage is turned to it or it is one to continue, else the first of those. */
    HomeModel.GameCard shown(String key) {
        return turned != null && turned.key.equals(key) ? turned : games.get(indexOf(key));
    }

    /** The game with this key as this read of the PCs has it, or null. */
    static HomeModel.GameCard find(HomeModel model, String key) {
        if (key == null) return null;
        for (List<HomeModel.GameCard> games : List.of(model.continuePlaying, model.favourites, model.library)) {
            for (HomeModel.GameCard game : games) {
                if (game.key.equals(key)) return game;
            }
        }
        for (HomeModel.Row row : model.rows) {
            for (HomeModel.GameCard game : row.all) {
                if (game.key.equals(key)) return game;
            }
        }
        return null;
    }

    /**
     * The game to show after a refresh. A game that newly leads takes the hero: it has just started running, or the first read
     * of the PC found it, and it is what the screen is for. Otherwise the hero stays where the person left it.
     */
    String shownAfterRefresh(String shown, String lastLead) {
        String lead = games.get(0).key;
        // A page that takes over from another one starts with its game.
        return shown != null && (lastLead == null || lead.equals(lastLead)) ? shown : lead;
    }

    int indexOf(String key) {
        for (int i = 0; key != null && i < games.size(); i++) {
            if (games.get(i).key.equals(key)) return i;
        }
        return 0;
    }

    /** Whether a press on Play needs the game's page: it adds, installs, wakes or asks which PC there. */
    static boolean opensPage(HomeModel.GameCard card, ComputerDetails host) {
        if (card.notAdded() || card.notInstalled() || host == null || host.state != ComputerDetails.State.ONLINE
                || !host.hasPermission(ComputerDetails.PERMISSION_LAUNCH)) {
            return true;
        }
        return needsPc(card);
    }

    static boolean needsPc(HomeModel.GameCard card) {
        return card.hostCount > 1 && card.badge == HomeModel.Badge.NONE;
    }

    /**
     * Whether Play can wake the game's own PC and start the game, by the same facts as the game's page
     * ({@link GameDetailView#offersWake}), which does it.
     */
    private static boolean wakesAndPlays(Context context, HomeModel.GameCard card, ComputerDetails pc) {
        return !card.notInstalled() && (card.source == null || !Boolean.FALSE.equals(card.source.launchable))
                && pc.serverCert != null && pc.hasPermission(ComputerDetails.PERMISSION_LAUNCH) && HostWaker.canWake(context, pc);
    }

    /**
     * A PC that is away and can be woken is woken, and the game starts once it answers; any other is checked again. Both
     * target exactly one PC. A shared game still asks which PC in Details.
     */
    static void bindAction(MaterialButton button, ConsoleHomeAdapter.Listener listener,
                           HomeModel.GameCard card, ComputerDetails pc, boolean away) {
        // A hidden device contributes only a Continue card. Its game page reads the full
        // session before offering Resume, including for classic hosts without a native API.
        boolean open = opensPage(card, pc) || (card.source == null
                && com.limelight.computers.HiddenDevices.keys(button.getContext()).contains(card.hostUuid));
        boolean saved = away && !card.notAdded();
        boolean check = saved && card.hostCount == 1 && pc != null && card.hostUuid.equals(pc.uuid);
        boolean checking = check && listener.checking(pc.uuid);
        if (check && !checking && wakesAndPlays(button.getContext(), card, pc)) {
            button.setIconResource(R.drawable.ic_glass_power);
            button.setText(R.string.console_empty_wake_pc);
            button.setEnabled(true);
            button.setContentDescription(button.getContext().getString(R.string.console_wake_and_play) + ", " + card.title);
            button.setOnClickListener(v -> listener.onHeroWake(card));
            return;
        }
        int label = checking ? R.string.pc_checking : check ? R.string.files_refresh : saved ? R.string.title_details
                : open ? R.string.console_hint_open : listener.playingOn(card) != null ? R.string.continue_here_action
                : playLabel(listener.resumes(card));
        button.setIconResource(check ? R.drawable.ic_refresh : open ? R.drawable.ic_glass_right : R.drawable.ic_glass_play);
        button.setText(label);
        button.setEnabled(!checking);
        button.setContentDescription(button.getText() + ", " + (check ? card.hostName : card.title));
        // Keep the action that was drawn, even if a poll arrives between binding and the press.
        button.setOnClickListener(v -> {
            if (!v.isEnabled()) return;
            if (check) listener.onCheckAgain(pc);
            else if (open) listener.onGame(card);
            else {
                com.limelight.ui.Haptics.feedback(v, com.limelight.ui.Haptics.Event.LAUNCH_START);
                listener.onHeroPlay(card);
            }
        });
    }

    /** The same game and grant that Continue here checks again when pressed. No extra poll on Home. */
    static String playingOn(HomeModel.GameCard card, ComputerDetails pc, ConsoleSnapshot snapshot) {
        if (card.badge != HomeModel.Badge.RUNNING || opensPage(card, pc) || GameAction.accessProblem(pc, true) != 0
                || pc.serverCert == null || !card.hostUuid.equals(pc.uuid)) return null;
        ConsoleSnapshot.Host host = snapshot.host(pc.uuid);
        if (host == null || host.status != ConsoleSnapshot.Status.LIVE) return null;
        NvApp app = CoverLoaders.appOf(card.title, card.appId, card.source);
        if (pc.hasRunningGame() && !app.matchesRunningApp(pc.runningGameId, pc.runningGameUuid)) return null;
        return playingOn(app, host.session, NativeCapabilities.offersContinueHere(KnownCapabilities.of(pc.uuid)));
    }

    static String playingOn(NvApp app, NativeSession session, boolean offered) {
        if (!offered || session == null || !session.heldByOtherDevice()
                || session.state != NativeSession.State.STREAMING) return null;
        StreamMove move = session.move;
        if (move == null || move.ownedHere || move.movedTo != null || move.playingOn == null
                || move.playingOn.trim().isEmpty() || !ContinueHereGate.asks(true, true, move, app)) return null;
        return move.playingOn.trim();
    }

    /** What the game's page would know of this game, from what Home last read of the PC. */
    static GameDetailModel modelOf(HomeModel.GameCard card, ComputerDetails host, ConsoleSnapshot snapshot) {
        String stableId = card.source != null ? card.source.stableId() : "";
        boolean nativeHost = host.caps.has(HostCapabilities.Feature.NATIVE_API);
        boolean online = host.state == ComputerDetails.State.ONLINE;
        return GameDetailModel.of(snapshot, card.hostUuid, OpenPlay.listedAs(snapshot.host(card.hostUuid), stableId, card.appId),
                card.title, host.displayName(), online, nativeHost, false, online ? host.hasRunningGame() : null);
    }

    /**
     * What Play does, as on the game's page. Home's read can be older than a press, so what the PC itself reports running counts
     * too. A native host's close tries Close game and falls back to the classic Quit by itself, so no read of its permissions
     * has to stand between the press and the prompt.
     */
    static PlayPlan planOf(GameDetailModel model, NvApp app, ComputerDetails host) {
        boolean nativeHost = host.caps.has(HostCapabilities.Feature.NATIVE_API);
        return PlayPlan.automatic(model, host.caps.has(HostCapabilities.Feature.HOST_CONFIRMS_REPLACEMENT),
                host.hasPermission(ComputerDetails.PERMISSION_LAUNCH), nativeHost, nativeHost,
                host.hasRunningGame() && !app.matchesRunningApp(host.runningGameId, host.runningGameUuid),
                host.runningGameId, host.runningGameUuid);
    }

    /** A game this device left running resumes. One another device started is on the PC too, but there is nothing to resume here. */
    static int playLabel(boolean resumes) {
        return resumes ? R.string.applist_menu_resume : R.string.library_play;
    }
}

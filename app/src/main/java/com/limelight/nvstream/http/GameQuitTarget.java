/** The PC’s immutable identity for one run of a game, including each return from another game. */
package com.limelight.nvstream.http;

import com.limelight.nvstream.jni.Json;

import java.util.Objects;

/**
 * Rust validates the wire value and includes the PC app ID only for a foreground game.
 * A separate game has its own target. Only a legacy host may omit the target when quitting.
 */
public final class GameQuitTarget {
    public static final GameQuitTarget LEGACY = new GameQuitTarget(null, 0, false);

    private final String target;
    private final int foregroundAppId;
    private final boolean desktop;

    private GameQuitTarget(String target, int foregroundAppId, boolean desktop) {
        this.target = target;
        this.foregroundAppId = foregroundAppId;
        this.desktop = desktop;
    }

    static GameQuitTarget read(Json.Obj reply) {
        if (!reply.optBoolean("targeted_quit", false)) return LEGACY;
        return new GameQuitTarget(NvHttpJson.optNullString(reply, "game_quit_target"),
                reply.optInt("game_quit_app_id", 0), reply.optBoolean("game_is_desktop", false));
    }

    /** The PC says that what runs is its desktop: no game closes with it. An older PC never says so. */
    public boolean isDesktop() {
        return desktop;
    }

    public boolean canQuit() {
        return this == LEGACY || target != null && !target.isEmpty();
    }

    /** An older host can close a separate game on End session. Only offer it for a known foreground game. */
    public boolean canRestorePc() {
        return foregroundAppId != 0 && canQuit();
    }

    /** The menu names an app, whereas a stream's successful launch already resolved any control tile or alias. */
    public boolean matches(NvApp app) {
        return this == LEGACY || app.getRole() != NvApp.Role.STREAM
                || canRestorePc() && foregroundAppId == app.getAppId();
    }

    /** Even a new run of the same installed game needs its own confirmation. */
    public boolean sameRun(GameQuitTarget other) {
        return this == other || this != LEGACY && other != LEGACY
                && foregroundAppId == other.foregroundAppId && Objects.equals(target, other.target);
    }

    public String checked() throws HostHttpResponseException {
        if (!canQuit()) throw new HostHttpResponseException(409, "The running game changed.");
        return target;
    }
}

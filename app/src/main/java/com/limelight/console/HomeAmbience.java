package com.limelight.console;

import android.os.Handler;
import android.os.Looper;
import android.view.Choreographer;
import android.view.View;

import java.util.function.BooleanSupplier;

/**
 * A TV's stage follows the card the keys are on. The words change with the next frame, at most once in each, since a TV's covers have
 * no names of their own; the art follows once the keys rest, so a held key costs neither a picture nor a fade per card.
 */
final class HomeAmbience implements ShelfAdapter.FocusListener, Choreographer.FrameCallback {
    private static final long REST_MS = 120;

    private final HomeStage stage;
    private final BooleanSupplier fast;
    private final Handler main = new Handler(Looper.getMainLooper());
    private final Runnable settle = this::settle;
    private ShelfAdapter.Item pending;
    private String shown;
    private String settled;
    private boolean queued;

    /** {@code stage} is null where the page's stage is a row of its list and keeps its game (a phone, a handheld). */
    HomeAmbience(HomeStage stage, BooleanSupplier fast) {
        this.stage = stage;
        this.fast = fast;
    }

    /** The picture's key for a game on a host: Home and the game's page use the same one, so the page opens on Home's picture. */
    static String gameKey(String hostUuid, int appId, String title) {
        // A game not added has no app id yet: its title tells it from the others.
        String id = appId != 0 ? String.valueOf(appId) : "title:" + title;
        return "game:" + hostUuid + ":" + id;
    }

    /** What Go does on a card: a game opens its page, a PC its library. */
    static CharSequence goWord(android.content.Context context, boolean game) {
        return context.getString(game ? com.limelight.R.string.console_hint_open : com.limelight.R.string.library_open);
    }

    @Override
    public void onCardFocus(String shelf, ShelfAdapter.Item item, View card) {
        select(item);
    }

    private void select(ShelfAdapter.Item item) {
        pending = item;
        if (stage == null || queued) return;
        queued = true;
        Choreographer.getInstance().postFrameCallback(this);
    }

    /** The focused card's state can change under it (it starts or stops running): the stage is written again. */
    void refresh(ShelfAdapter.Item item) {
        if (item == null) return;
        shown = null;
        settled = null;
        select(item);
    }

    /** What the stage says of the same card may have changed: its PC is being asked, or has answered. */
    void refresh() {
        refresh(pending);
    }

    /** The key of the game or PC the stage follows now; null when none. */
    String current() {
        return pending == null ? null : pending.key;
    }

    /** A cover that was still loading has arrived: if it is the stage's, it can have it. */
    void onArt(com.limelight.nvstream.http.NvApp app) {
        if (stage != null && stage.game() != null && stage.game().appId == app.getAppId() && pending != null && pending.key.equals(settled)) {
            stage.refreshPicture();
        }
    }

    @Override
    public void doFrame(long frameTimeNanos) {
        queued = false;
        ShelfAdapter.Item item = pending;
        if (item == null || item.key.equals(shown)) return;
        boolean first = shown == null && settled == null;
        shown = item.key;
        main.removeCallbacks(settle);
        if (item.host != null) stage.show(item.host, true);
        else stage.show(item.game, first, !first);
        if (first) settled = item.key;
        else main.postDelayed(settle, REST_MS);
    }

    private void settle() {
        ShelfAdapter.Item item = pending;
        if (item == null || item.game == null || item.key.equals(settled)) return;
        if (fast.getAsBoolean()) {
            main.postDelayed(settle, REST_MS);
            return;
        }
        settled = item.key;
        stage.show(item.game, true, true);
    }

    void setSearching(boolean searching) {
        if (stage != null) stage.setSearching(searching);
    }

    /** No card has focus (the shelves are empty). */
    void clear() {
        pending = null;
        shown = null;
        settled = null;
        main.removeCallbacks(settle);
        if (stage != null) stage.clear();
    }

    /** Drops what is still to come: the screen is going away. */
    void destroy() {
        Choreographer.getInstance().removeFrameCallback(this);
        main.removeCallbacks(settle);
        queued = false;
        pending = null;
        if (stage != null) stage.destroy();
    }
}

/** A game starts with the artwork already on screen. Android animates its window in parallel with decoding. */
package com.limelight.console;

import android.app.Activity;
import android.app.ActivityOptions;
import android.content.Intent;
import android.graphics.Bitmap;
import android.graphics.Rect;
import android.os.Bundle;
import android.os.SystemClock;
import android.view.View;

import com.limelight.Game;
import com.limelight.R;
import com.limelight.ui.Motion;
import com.limelight.utils.LaunchSource;

import java.lang.ref.WeakReference;

public final class GameLaunchArt {
    private static final String EXTRA = "nightjar.stage.launch";
    private static final String EXTRA_SHOWCASE = "nightjar.stage.showcase";
    private static long issued;
    private static GameLaunchArt pending;

    /** Snapshot of Showcase's stage when Play was pressed, so ConnectingScreen keeps Play in place. */
    public static final class ShowcaseStage {
        public final boolean fromDetail;
        public final boolean wasStrip;
        public final int windowWidth, windowHeight;
        public final int playSizePx, playCenterX, playCenterY;
        public final int accentColor, onAccentColor;

        ShowcaseStage(boolean fromDetail, boolean wasStrip, int windowWidth, int windowHeight,
                      int playSizePx, int playCenterX, int playCenterY, int accentColor, int onAccentColor) {
            this.fromDetail = fromDetail;
            this.wasStrip = wasStrip;
            this.windowWidth = windowWidth;
            this.windowHeight = windowHeight;
            this.playSizePx = playSizePx;
            this.playCenterX = playCenterX;
            this.playCenterY = playCenterY;
            this.accentColor = accentColor;
            this.onAccentColor = onAccentColor;
        }
    }

    private final String host;
    private final int app;
    private final WeakReference<Bitmap> art;
    /** Strong hold on wide hero art during a Showcase launch so it is never evicted before the curtain lifts. */
    private Bitmap keptWide;
    private ShowcaseStage showcase;

    GameLaunchArt(StagePicture.Subject game, Bitmap picture) {
        host = game.hostUuid;
        app = game.appId;
        art = new WeakReference<>(picture);
    }

    private boolean matches(Intent stream) {
        return app > 0 && app == stream.getIntExtra(Game.EXTRA_APP_ID, 0)
                && host != null && host.equals(stream.getStringExtra(Game.EXTRA_PC_UUID));
    }

    /** Called after permission checks, just before starting the game. Never carry pixels in an intent. */
    public static Bundle open(Activity page, Intent stream, String source) {
        if (!LaunchSource.CONSOLE_PLAY.equals(source) && !LaunchSource.CONSOLE_RESUME.equals(source)) return null;
        GameStage detailStage = page.findViewById(R.id.detail_stage);
        GameStage stage = detailStage != null ? detailStage : page.findViewById(R.id.home_stage);
        if (stage == null || !stage.isShown()) return null;
        com.limelight.ui.PluginContext look = com.limelight.ui.PluginContext.of(stage.getContext());
        boolean showcaseLook = look != null && look.showcase;
        if (showcaseLook) {
            stream.putExtra(EXTRA_SHOWCASE, true);
        }
        if (stage.launchArt == null || !stage.launchArt.matches(stream)) {
            if (!showcaseLook) return null;
            stage.launchArt = new GameLaunchArt(
                    new StagePicture.Subject("", "", stream.getStringExtra(Game.EXTRA_PC_UUID),
                            stream.getIntExtra(Game.EXTRA_APP_ID, 0), null), null);
        }
        if (showcaseLook) {
            Bitmap pic = stage.launchArt.art.get();
            if (pic != null && !pic.isRecycled()) stage.launchArt.keptWide = pic;
            View play = stage.play();
            int[] loc = new int[2];
            play.getLocationOnScreen(loc);
            Rect vis = new Rect();
            boolean playVisible = play.isShown() && play.getGlobalVisibleRect(vis) && vis.height() >= play.getHeight() - 2;
            View decor = page.getWindow().getDecorView();
            boolean wasStrip = stage.plugin != null && stage.plugin.isStrip();
            stage.launchArt.showcase = new ShowcaseStage(
                    detailStage != null,
                    wasStrip,
                    decor.getWidth(),
                    decor.getHeight(),
                    play.getHeight(),
                    playVisible ? loc[0] + play.getWidth() / 2 : 0,
                    playVisible ? loc[1] + play.getHeight() / 2 : 0,
                    look.getColor(R.color.nj_color_moon),
                    look.getColor(R.color.nj_color_on_moon));
            pending = stage.launchArt;
            issued = Math.max(issued + 1, SystemClock.elapsedRealtimeNanos());
            stream.putExtra(EXTRA, issued);
            // Showcase keeps its stage in place across the launch transition without a scale-up jump.
            return null;
        }
        View origin = stage.coverShown() ? stage.cover() : stage.art();
        Rect visible = new Rect();
        if (!origin.getLocalVisibleRect(visible) || visible.isEmpty()) return null;
        pending = stage.launchArt;
        issued = Math.max(issued + 1, SystemClock.elapsedRealtimeNanos());
        stream.putExtra(EXTRA, issued);
        if (!Motion.canAnimate(page)) return null;
        return ActivityOptions.makeScaleUpAnimation(origin, visible.left, visible.top,
                visible.width(), visible.height()).toBundle();
    }

    public static boolean isShowcase(Intent stream) {
        return stream != null && stream.getBooleanExtra(EXTRA_SHOWCASE, false);
    }

    /** Returns the Showcase stage snapshot for this launch intent (without consuming the art bitmap). */
    public static ShowcaseStage peekShowcase(Intent stream) {
        GameLaunchArt shown = pending;
        if (shown == null || stream == null || stream.getLongExtra(EXTRA, -1) != issued || !shown.matches(stream)) {
            return null;
        }
        return shown.showcase;
    }

    /** A single use. A process restart, a recycled image or a reconnect falls back to the disk cache. */
    public static Bitmap take(Intent stream) {
        GameLaunchArt shown = pending;
        if (shown == null || stream.getLongExtra(EXTRA, -1) != issued || !shown.matches(stream)) return null;
        pending = null;
        Bitmap picture = shown.keptWide != null ? shown.keptWide : shown.art.get();
        shown.keptWide = null;
        return picture == null || picture.isRecycled() ? null : picture;
    }

    /** Leave returns to the stage. An internal stream restart bypasses this transition. */
    public static void returning(Activity game) {
        Intent stream = game.getIntent();
        if (stream != null && stream.hasExtra(EXTRA) && !game.isInPictureInPictureMode() && Motion.canAnimate(game)) {
            game.overridePendingTransition(R.anim.tv_close_enter, R.anim.tv_close_exit);
        }
    }
}

package com.limelight;

import android.content.Context;
import android.content.SharedPreferences;
import android.os.Build;
import android.view.KeyEvent;
import android.view.MotionEvent;
import android.view.View;
import android.view.ViewTreeObserver;
import android.widget.FrameLayout;
import android.widget.Toast;

import com.limelight.binding.input.touch.Magnifier;
import com.limelight.binding.video.MagnifierLens;
import com.limelight.binding.video.StreamMagnifier;
import com.limelight.ui.DesktopViewport;
import com.limelight.ui.MagnifierView;

import java.util.Arrays;
import java.util.function.Consumer;

/**
 * The magnifier over one stream (docs/designs/38-magnifier.md): opens and closes it from the Control Center, tells
 * the shared model where the picture is and hands what it places to the view and to the presenter. Nothing of it
 * exists before it is first opened. UI thread only.
 */
final class GameMagnifier implements MagnifierView.Host {
    static final String PREFS = "magnifier";
    private static final String[] KEYS = {"spot_x", "spot_y", "width", "height", "zoom"};
    // Long enough for the picture without the lens to be drawn and shown, also over one that stands still.
    private static final long SCREENSHOT_SETTLE_MS = 150;
    // A decoder that is set up again has its next presenter well within this.
    private static final long PRESENTER_REBUILD_MS = 1000;

    private final Game game;
    private final ViewTreeObserver.OnPreDrawListener follow = () -> {
        followPicture();
        restoreAfterScreenshots();  // A copy may have finished while the stream was in the background.
        return true;
    };
    private Magnifier model;
    private MagnifierView view;
    private StreamMagnifier presenter;
    private boolean open, leftOut;
    private int pendingScreenshots;
    private float[] picture, screen, surface;

    GameMagnifier(Game game) {
        this.game = game;
    }

    boolean isOpen() {
        return open;
    }

    /** The Control Center's tile: closes the lens, or opens it, or says what this stream lacks for it. */
    void toggle() {
        if (open) {
            close();
            return;
        }
        StreamMagnifier.Support support = support();
        if (support != StreamMagnifier.Support.AVAILABLE) {
            explain(support);
            return;
        }
        // Until it was used once.
        boolean first = !store().contains(KEYS[0]);
        open();
        if (view.getVisibility() != View.VISIBLE) {
            close();
            game.messages.alert(R.string.stream_magnifier_no_room, Toast.LENGTH_LONG);
        } else if (first) {
            game.messages.alert(R.string.stream_magnifier_help, Toast.LENGTH_LONG);
        }
    }

    /** The stream runs, for the first time or again: a lens the player had open comes back. */
    void onStreamReady() {
        if (!game.getIntent().getBooleanExtra(Game.EXTRA_MAGNIFIER_OPEN, false) || game.externalPresentation != null) return;
        StreamMagnifier.Support support = support();
        if (support == StreamMagnifier.Support.AVAILABLE || support == StreamMagnifier.Support.STARTING) {
            open();
        } else {
            close();
            explain(support);
        }
    }

    /** Picture in picture hides the lens with the other overlays, and shows it again after. */
    void onOverlaysHidden() {
        if (!open) return;
        if (game.isHidingOverlays) {
            view.cancel();
            show();
        } else {
            showAgain();
        }
    }

    /** The on-screen controls came over the stream: the lens stays above them. */
    void raise() {
        if (open) view.bringToFront();
    }

    /** Whether an event on its way to the stream belongs to a mouse, touchpad or pen button pressed on the lens. */
    boolean takes(MotionEvent event) {
        return view != null && view.takes(event);
    }

    /** The same for a button that Android sends as a key. */
    boolean takes(KeyEvent event) {
        return view != null && view.takes(event);
    }

    /** Each capture releases its hold once, on copy or cancellation. The last one brings the lens back. */
    void withoutLens(Consumer<Runnable> capture) {
        if (++pendingScreenshots == 1) {
            leftOut = true;
            if (open) show();
        }
        Runnable release = () -> {
            pendingScreenshots--;
            restoreAfterScreenshots();
        };
        if (open) view.postDelayed(() -> capture.accept(release), SCREENSHOT_SETTLE_MS);
        else capture.accept(release);
    }

    private void restoreAfterScreenshots() {
        if (!leftOut || pendingScreenshots != 0) return;
        if (open && (!game.foreground || !game.connected || game.isFinishing() || game.isDestroyed())) return;
        leftOut = false;
        if (open) showAgain();
    }

    @Override
    public void changed() {
        show();
    }

    @Override
    public void settled() {
        DualScreen.saveSettings(store(), game.getIntent(), editor -> {
            float[] saved = model.saved();
            for (int i = 0; i < KEYS.length; i++) editor.putFloat(KEYS[i], saved[i]);
        });
    }

    @Override
    public void closed() {
        close();
    }

    private void open() {
        if (model == null) {
            SharedPreferences store = store();
            float[] saved = new float[KEYS.length];
            for (int i = 0; i < KEYS.length; i++) saved[i] = store.getFloat(KEYS[i], Float.NaN);
            model = new Magnifier(saved);
            view = new MagnifierView(game, model, this);
            ((FrameLayout) game.streamView.getParent()).addView(view, view.layoutParams());
        }
        if (!open) {
            open = true;
            model.setOpen(true);
            view.getViewTreeObserver().addOnPreDrawListener(follow);
            // A recovery starts from this screen's intent, a stream the player starts does not.
            game.getIntent().putExtra(Game.EXTRA_MAGNIFIER_OPEN, true);
        }
        view.bringToFront();
        picture = null;
        followPicture();
    }

    private void close() {
        game.getIntent().removeExtra(Game.EXTRA_MAGNIFIER_OPEN);
        if (!open) return;
        open = false;
        view.getViewTreeObserver().removeOnPreDrawListener(follow);
        model.setOpen(false);
        show();
    }

    /** Before each frame of the interface: pinch zoom, rotation, a keyboard or a new video size move the picture. */
    private void followPicture() {
        View parent = (View) view.getParent();
        View video = game.streamView.getSurfaceView();
        if (parent == null || video == null) return;
        float scale = 1, x = game.streamView.getX(), y = game.streamView.getY();
        if (game.desktopGestures != null) {
            DesktopViewport viewport = game.desktopGestures.viewport();
            scale = viewport.scale();
            x += viewport.x();
            y += viewport.y();
        }
        float[] nextPicture = {x, y, game.streamView.getWidth() * scale, game.streamView.getHeight() * scale};
        // Larger than the picture where the decoder leaves the encoder's padding in it (StreamView.setDecodedPadding).
        float[] nextSurface = {x, y, video.getWidth() * scale, video.getHeight() * scale};
        float[] nextScreen = {parent.getPaddingLeft(), parent.getPaddingTop(),
                parent.getWidth() - parent.getPaddingLeft() - parent.getPaddingRight(),
                parent.getHeight() - parent.getPaddingTop() - parent.getPaddingBottom()};
        if (picture != null && Arrays.equals(nextPicture, picture) && Arrays.equals(nextSurface, surface) &&
                Arrays.equals(nextScreen, screen)) return;
        picture = nextPicture;
        surface = nextSurface;
        screen = nextScreen;
        model.setView(picture, screen, game.getResources().getDisplayMetrics().density);
        show();
    }

    /** Gives the lens as it is now to the view and to the presenter. */
    private void show() {
        Magnifier.Placement placement = open && !game.isHidingOverlays && surface != null ? model.placement(surface) : null;
        view.place(placement);
        StreamMagnifier now = game.decoderRenderer == null ? null : game.decoderRenderer.getMagnifier();
        if (now != presenter) {
            presenter = now;
            if (now != null) now.setLostListener(() -> view.postDelayed(this::checkPresenter, PRESENTER_REBUILD_MS));
        }
        if (now != null) now.set(placement == null || leftOut ? MagnifierLens.CLOSED : placement.draw);
    }

    /** The lens comes back after it was hidden, when a presenter that gave up had none to report as lost. */
    private void showAgain() {
        checkPresenter();
        show();
    }

    /** Closes a lens that no presenter draws any more, and says why. */
    private void checkPresenter() {
        if (!open || game.isFinishing() || game.isDestroyed() || support() != StreamMagnifier.Support.DIRECT) return;
        close();
        explain(StreamMagnifier.Support.DIRECT);
    }

    private StreamMagnifier.Support support() {
        return game.decoderRenderer == null ? StreamMagnifier.Support.STARTING : game.decoderRenderer.getMagnifier().support();
    }

    private void explain(StreamMagnifier.Support support) {
        game.messages.alert(explanation(game, support, Build.VERSION.SDK_INT >= Build.VERSION_CODES.Q &&
                !game.prefConfig.vulkanRender), Toast.LENGTH_LONG);
    }

    /** @param canDraw Render through Vulkan is off, and this Android has it */
    static String explanation(Context context, StreamMagnifier.Support support, boolean canDraw) {
        switch (support) {
            case FRONT_BUFFER:
                return context.getString(R.string.stream_magnifier_front_buffer, context.getString(R.string.direct_to_screen_fastest));
            case DIRECT:
                return canDraw ? context.getString(R.string.stream_magnifier_direct, context.getString(R.string.title_vulkan_render))
                        : context.getString(R.string.stream_magnifier_unavailable);
            default:
                return context.getString(R.string.stream_magnifier_starting);
        }
    }

    private SharedPreferences store() {
        return game.getSharedPreferences(PREFS, Context.MODE_PRIVATE);
    }
}

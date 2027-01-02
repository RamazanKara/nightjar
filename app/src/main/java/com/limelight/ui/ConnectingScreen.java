/** Connecting, recovery and launch curtain over the stream. */
package com.limelight.ui;

import android.app.Activity;
import android.app.Dialog;
import android.content.Context;
import android.graphics.Bitmap;
import android.graphics.drawable.ColorDrawable;
import android.os.Build;
import android.text.StaticLayout;
import android.text.TextPaint;
import android.text.TextUtils;
import android.util.TypedValue;
import android.view.Gravity;
import android.view.InputDevice;
import android.view.KeyEvent;
import android.view.View;
import android.view.ViewGroup;
import android.view.Window;
import android.view.WindowManager;
import android.widget.FrameLayout;
import android.widget.ImageView;
import android.widget.LinearLayout;
import android.widget.ScrollView;
import android.widget.TextView;

import androidx.core.view.OneShotPreDrawListener;
import androidx.core.view.ViewCompat;
import androidx.core.view.WindowInsetsCompat;
import androidx.core.widget.TextViewCompat;

import com.google.android.material.color.MaterialColors;
import com.limelight.R;
import com.limelight.nvstream.jni.NightjarSessionJni;

/**
 * Connecting, launching and a failed connection, in one window of its own over the stream's still empty surface: the game's art fills
 * it, and over the art stand its title, what is happening and how far it has come, or what went wrong and what to do about it
 * (client/design/README.md, "The stage"). It goes away (the window is removed, as the spinner's was) the moment the connection stands,
 * so it adds nothing to the stream; nothing waits for it.
 */
public final class ConnectingScreen {
    /** What a failed connection offers; each runs on the main thread. */
    public interface Failure {
        /** Zero when repeating this request cannot fix the problem. */
        default int retryLabel() { return R.string.pair_try_again; }

        void onTryAgain();

        default boolean offerNetworkTest() { return true; }

        /** Tests the network on a worker and returns the words for the result. */
        CharSequence testNetwork();

        void onBack();

        /** The stream's size, rate and bitrate for the row that opens its settings; null shows no such row. */
        default CharSequence streamSettings() {
            return null;
        }

        /** The row was pressed: this start has ended, and the settings take over. */
        default void onStreamSettings() {
        }
    }

    private static final long CANCEL_FOCUS_MS = 600;
    private static final long SHOWCASE_GRACE_MS = 1000;
    /** After a lost stream OK and Back count once no button came for this long (desktop's QUIET_BEFORE_PRESS). */
    @androidx.annotation.VisibleForTesting
    static final long QUIET_BEFORE_PRESS_MS = 1000;

    /** Wide art fills the window as it is; a cover is taller than wide. */
    private static final float WIDE_ART = 1.2f;
    private static final float[] TITLE_STEPS = {1f, .85f, .7f, .6f, .5f};
    private static final long FADE_MS = 220;
    /** A phone's words end this far below a failure's art. */
    private static final int BELOW_ART = 74;

    private final Activity activity;
    private final Dialog dialog;
    private final Context context;
    private final String title;
    private final FrameLayout host;
    private final WordsScrim scrim;
    private final ConnectingRing ring;
    private final ConnectingSteps steps;
    private final ImageView coverImage;
    private final NoArtTile coverTile;
    private final View coverCard;
    private final TextView word;
    private final TextView line;
    private final TextView hint;
    private final View cancel;
    private final View progress;
    private final ScrollView page;
    private StageArt art;
    private PageMetrics metrics;
    private Bitmap picture;
    private int pictures;
    private float titleSize;
    private int safeLeft, safeTop, safeRight, safeBottom, clock;
    private boolean drawn;
    private Runnable onMenu;
    private boolean failed;
    private boolean failurePlaced;
    private boolean backIsAll;
    private boolean testingNetwork;
    private volatile boolean dismissed;
    /** The stream was lost under a player who may go on pressing: until a quiet second has passed, buttons are the game's. */
    private boolean forTheGame;
    /** True when launched from Showcase: artwork, title and round Play stay in place with a ring around Play. */
    private final boolean showcase;
    private final com.limelight.console.GameLaunchArt.ShowcaseStage showcaseStage;
    private View showcaseDot;
    private TextView showcaseRetryLabel;
    private int showcasePlayPx;
    private final Runnable offerCancel = this::offerCancel;

    public void setOnMenuListener(Runnable onMenu) {
        this.onMenu = onMenu;
    }

    private ConnectingScreen(Activity activity, String title, String pc, Runnable onCancel) {
        this.activity = activity;
        this.title = title == null ? "" : title;
        android.content.Intent launchIntent = activity.getIntent();
        this.showcaseStage = com.limelight.console.GameLaunchArt.peekShowcase(launchIntent);
        this.showcase = showcaseStage != null
                || com.limelight.console.GameLaunchArt.isShowcase(launchIntent)
                || "showcase".equals(PluginSession.id());
        // The app's own look, by day too, so the screen a game was picked on goes over into this one.
        dialog = new Dialog(AppTheme.wrapped(activity), R.style.ThemeOverlay_Nightjar_ConnectingWindow) {
            @Override public void cancel() {
                if (dismissed || !isShowing()) return;
                // Dialog's cancel listener posts to the looper. A queued hand-off could run first.
                dismissed = true;
                super.cancel();
                onCancel.run();
            }
        };
        context = dialog.getContext();
        Window window = dialog.getWindow();
        dialog.setContentView(R.layout.connecting_screen);
        if (window != null) {
            window.setLayout(ViewGroup.LayoutParams.MATCH_PARENT, ViewGroup.LayoutParams.MATCH_PARENT);
            window.setBackgroundDrawable(new ColorDrawable(MaterialColors.getColor(context, R.attr.glassCanvas, 0xFF000000)));
            window.addFlags(WindowManager.LayoutParams.FLAG_LAYOUT_NO_LIMITS | WindowManager.LayoutParams.FLAG_FULLSCREEN);
            if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.R) {
                window.getAttributes().layoutInDisplayCutoutMode = WindowManager.LayoutParams.LAYOUT_IN_DISPLAY_CUTOUT_MODE_ALWAYS;
            } else if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.P) {
                window.getAttributes().layoutInDisplayCutoutMode = WindowManager.LayoutParams.LAYOUT_IN_DISPLAY_CUTOUT_MODE_SHORT_EDGES;
            }
            // The stream hides the bars; this window must not bring them back.
            window.getDecorView().setSystemUiVisibility(activity.getWindow().getDecorView().getSystemUiVisibility());
        }
        host = dialog.findViewById(R.id.conn_host);
        host.setTag(this);
        ViewCompat.setOnApplyWindowInsetsListener(host, (v, insets) -> {
            var safe = insets.getInsets(WindowInsetsCompat.Type.displayCutout() | WindowInsetsCompat.Type.systemBars());
            safeLeft = safe.left;
            safeTop = safe.top;
            safeRight = safe.right;
            safeBottom = safe.bottom;
            // Nothing where the stream hides the status bar.
            clock = insets.getInsets(WindowInsetsCompat.Type.statusBars()).top;
            v.post(this::fit);
            return insets;
        });
        scrim = dialog.findViewById(R.id.conn_scrim);
        ring = dialog.findViewById(R.id.conn_ring);
        steps = dialog.findViewById(R.id.conn_steps);
        coverCard = dialog.findViewById(R.id.conn_cover);
        coverImage = dialog.findViewById(R.id.conn_cover_image);
        coverTile = dialog.findViewById(R.id.conn_cover_tile);
        // The title stands in large words on the same screen.
        coverTile.setBesideName(true);
        word = dialog.findViewById(R.id.conn_word);
        line = dialog.findViewById(R.id.conn_line);
        hint = dialog.findViewById(R.id.conn_menu_hint);
        cancel = dialog.findViewById(R.id.conn_cancel);
        progress = dialog.findViewById(R.id.conn_progress);
        page = dialog.findViewById(R.id.conn_error_scroll);
        // Android's ScrollView makes itself focusable after it has read the layout, whatever the layout says. The words are no
        // stop for a stick or a remote: the keys below scroll them while the button keeps the focus (nightjar#448).
        dialog.findViewById(R.id.conn_text_scroll).setFocusable(false);
        // The page holds the focus while a long reason has moved its buttons out of sight. That needs no grey box over all of it.
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.O) page.setDefaultFocusHighlightEnabled(false);
        // The art and its scrim lie behind the page and go with it.
        page.setOnScrollChangeListener((v, x, y, oldX, oldY) -> follow(y));
        ((TextView) dialog.findViewById(R.id.conn_title)).setText(this.title);
        TextView pcName = dialog.findViewById(R.id.conn_pc);
        pcName.setText(pc);
        coverTile.setText(this.title);
        OneShotPreDrawListener.add(host, () -> drawn = true);

        dialog.setCancelable(true);
        dialog.setCanceledOnTouchOutside(false);
        cancel.setOnClickListener(v -> dialog.cancel());
        DpadEchoFilter echoes = new DpadEchoFilter();
        boolean[] touchShowArmed = {false};
        int[] backPressed = {KeyEvent.KEYCODE_UNKNOWN};
        dialog.setOnKeyListener((target, key, event) -> {
            if (echoes.drop(event)) return true;
            if (event.getAction() == KeyEvent.ACTION_DOWN) {
                InputSource source = InputSource.of(event);
                if (source != null) InputSource.remember(source);
            }
            if (dropForTheGame(event)) {
                touchShowArmed[0] = false;
                return true;
            }
            if (!event.hasNoModifiers()) return false;
            if (key == KeyEvent.KEYCODE_BUTTON_B || key == KeyEvent.KEYCODE_ESCAPE) {
                touchShowArmed[0] = false;
                if (event.getAction() == KeyEvent.ACTION_DOWN) {
                    if (event.getRepeatCount() == 0) backPressed[0] = key;
                    return true;
                }
                // Only a press that began here, as for Back: Android sends this screen the release of a
                // button the player held in the game as the connection dropped.
                boolean pressedHere = backPressed[0] == key;
                backPressed[0] = KeyEvent.KEYCODE_UNKNOWN;
                if (pressedHere && !event.isCanceled()) dialog.onBackPressed();
                return true;
            }
            if (onMenu != null && (key == KeyEvent.KEYCODE_BUTTON_MODE || key == KeyEvent.KEYCODE_MENU)) {
                touchShowArmed[0] = false;
                if (event.getAction() == KeyEvent.ACTION_UP && !event.isCanceled()) onMenu.run();
                return true;
            }
            if (!failed && event.getAction() == KeyEvent.ACTION_DOWN
                    && (key == KeyEvent.KEYCODE_DPAD_UP || key == KeyEvent.KEYCODE_DPAD_DOWN)) {
                // At large font sizes the explanation can scroll independently of the pinned buttons.
                // Let Android move between stacked buttons first, and keep focus there while reading.
                int direction = key == KeyEvent.KEYCODE_DPAD_UP ? View.FOCUS_UP : View.FOCUS_DOWN;
                View focused = dialog.getCurrentFocus();
                if (focused != null && focused.focusSearch(direction) == null) {
                    ScrollView text = dialog.findViewById(R.id.conn_text_scroll);
                    return text.executeKeyEvent(event);
                }
            }
            if (!failed && (key == KeyEvent.KEYCODE_BUTTON_A || key == KeyEvent.KEYCODE_DPAD_CENTER
                    || key == KeyEvent.KEYCODE_ENTER || key == KeyEvent.KEYCODE_NUMPAD_ENTER)) {
                View show = dialog.findViewById(R.id.conn_show_screen);
                if (event.getAction() == KeyEvent.ACTION_DOWN && dialog.getCurrentFocus() == null
                        && show != null && show.getVisibility() == View.VISIBLE && show.isEnabled()) {
                    touchShowArmed[0] = true;
                    show.requestFocus();
                    return true;
                }
                if (touchShowArmed[0] && event.getAction() == KeyEvent.ACTION_UP) {
                    touchShowArmed[0] = false;
                    if (!event.isCanceled() && show != null
                            && show.getVisibility() == View.VISIBLE && show.isEnabled()) {
                        show.performClick();
                    }
                    return true;
                }
            }
            return false;
        });
        host.addOnLayoutChangeListener((v, l, t, r, b, ol, ot, or, ob) -> {
            if (r - l == or - ol && b - t == ob - ot) return;
            // The stream rotates without a new window: everything is placed again for the new shape.
            v.post(this::fit);
        });
        setForm();
        if (showcase) configureShowcaseProgress();
        showCover(null);
    }

    /** Reuses the existing connecting views in Showcase's centered kept-stage layout with the ring around Play. */
    private void configureShowcaseProgress() {
        art.center();
        scrim.setVisibility(View.GONE);
        coverCard.setVisibility(View.GONE);
        steps.setVisibility(View.GONE);
        LinearLayout status = dialog.findViewById(R.id.conn_status);
        LinearLayout stage = dialog.findViewById(R.id.conn_stage);
        status.removeView(ring);
        showcaseDot = new View(context);
        int dot = px(8);
        LinearLayout.LayoutParams dlp = new LinearLayout.LayoutParams(dot, dot);
        dlp.setMarginEnd(dot);
        android.graphics.drawable.GradientDrawable circle = new android.graphics.drawable.GradientDrawable();
        circle.setShape(android.graphics.drawable.GradientDrawable.OVAL);
        circle.setColor(MaterialColors.getColor(context, R.attr.glassOk, 0xFF4CAF50));
        showcaseDot.setBackground(circle);
        status.addView(showcaseDot, 0, dlp);

        stage.setGravity(Gravity.CENTER_HORIZONTAL);
        TextView titleView = dialog.findViewById(R.id.conn_title);
        titleView.setGravity(Gravity.CENTER);
        int afterTitle = stage.indexOfChild(titleView) + 1;
        LinearLayout.LayoutParams rlp = new LinearLayout.LayoutParams(ViewGroup.LayoutParams.WRAP_CONTENT, ViewGroup.LayoutParams.WRAP_CONTENT);
        rlp.gravity = Gravity.CENTER_HORIZONTAL;
        stage.addView(ring, afterTitle, rlp);

        word.setGravity(Gravity.CENTER);
        word.setTextColor(0xFFFFFFFF);
        word.setTextSize(16);
        word.setTypeface(AppTheme.strongFace(context));
        word.setMaxLines(2);
        line.setGravity(Gravity.CENTER);
        hint.setGravity(Gravity.CENTER);
        TextView attTitle = dialog.findViewById(R.id.conn_attention_title);
        TextView attHint = dialog.findViewById(R.id.conn_attention_hint);
        attTitle.setGravity(Gravity.CENTER);
        attHint.setGravity(Gravity.CENTER);
        if (cancel instanceof TextView) {
            ((TextView) cancel).setSingleLine(false);
            ((TextView) cancel).setMaxLines(2);
        }
        TextView showBtn = dialog.findViewById(R.id.conn_show_screen);
        showBtn.setSingleLine(false);
        showBtn.setMaxLines(2);
        updateShowcaseRingMetrics();
    }

    private void updateShowcaseRingMetrics() {
        int fallbackDp = metrics.form == GlassForm.TELEVISION ? 84 : metrics.phone() ? 80 : 76;
        showcasePlayPx = showcaseStage != null && showcaseStage.playSizePx > 0 && !showcaseStage.wasStrip
                ? showcaseStage.playSizePx : px(fallbackDp);
        int accent = showcaseStage != null && showcaseStage.accentColor != 0
                ? showcaseStage.accentColor : context.getColor(R.color.nj_color_moon);
        int onAccent = showcaseStage != null && showcaseStage.onAccentColor != 0
                ? showcaseStage.onAccentColor : context.getColor(R.color.nj_color_on_moon);
        ring.setShowcaseMode(showcasePlayPx, accent, onAccent, R.drawable.ic_glass_play);
    }

    private void setShowcaseDotColor(int attr) {
        if (showcaseDot == null) return;
        android.graphics.drawable.Drawable bg = showcaseDot.getBackground();
        if (bg instanceof android.graphics.drawable.GradientDrawable) {
            ((android.graphics.drawable.GradientDrawable) bg).setColor(MaterialColors.getColor(context, attr, 0xFF4CAF50));
        }
    }

    /** Opens the screen, on the main thread. {@code word} is the big word, {@code detail} the small line under it. Null when the activity is ending. */
    public static ConnectingScreen show(Activity activity, String title, String pc, String word, String detail, Runnable onCancel) {
        if (activity.isFinishing() || activity.isDestroyed()) return null;
        ConnectingScreen screen = new ConnectingScreen(activity, title, pc, onCancel);
        screen.word.setText(word);
        screen.countStage(word);
        screen.setDetail(detail);
        screen.dialog.show();
        screen.ring.setMoving(true);
        screen.focusCancelSoon();
        return screen;
    }

    /** The press that started the game can come twice: for a moment Cancel can't be pressed by keys. Back and B work throughout. */
    private void focusCancelSoon() {
        cancel.setFocusable(false);
        cancel.postDelayed(offerCancel, showcase ? SHOWCASE_GRACE_MS : CANCEL_FOCUS_MS);
    }

    private void offerCancel() {
        forTheGame = false;
        if (failed || dismissed || activity.isFinishing() || activity.isDestroyed()) return;
        cancel.setFocusable(true);
        // A launch curtain's Show PC screen keeps the keys once it is offered.
        if (dialog.findViewById(R.id.conn_show_screen).getVisibility() != View.VISIBLE) focusFirst(cancel);
    }

    /**
     * This screen follows a stream that was lost. A player who still presses the game's buttons must not end the
     * reconnect with them: OK and Back count after a quiet second, when Cancel takes the focus. Touch, the mouse
     * and a remote's Back count at once.
     */
    public void followsLostStream() {
        forTheGame = true;
        if (showcase) setShowcaseDotColor(R.attr.glassWarn);
        waitForQuiet();
    }

    private void waitForQuiet() {
        if (!failed) cancel.setFocusable(false);
        cancel.removeCallbacks(offerCancel);
        cancel.postDelayed(offerCancel, QUIET_BEFORE_PRESS_MS);
    }

    /** Whether this OK or Back is still meant for the game that was lost. */
    public boolean dropForTheGame(KeyEvent event) {
        if (!forTheGame) return false;
        int key = event.getKeyCode();
        boolean pad = event.isFromSource(InputDevice.SOURCE_GAMEPAD) || event.isFromSource(InputDevice.SOURCE_JOYSTICK);
        // A remote's or a phone's Back is never a button of the game.
        if (key == KeyEvent.KEYCODE_BACK && !pad) return false;
        boolean fresh = event.getAction() == KeyEvent.ACTION_DOWN && event.getRepeatCount() == 0;
        // A stick comes as D-pad presses Android made up: one that drifts must not shut the way out for good.
        if (fresh && !(DpadEchoFilter.isDpadKey(key) && (event.getFlags() & KeyEvent.FLAG_FALLBACK) != 0)) {
            waitForQuiet();
        }
        return switch (key) {
            case KeyEvent.KEYCODE_BUTTON_A, KeyEvent.KEYCODE_BUTTON_B, KeyEvent.KEYCODE_BACK, KeyEvent.KEYCODE_ESCAPE,
                 KeyEvent.KEYCODE_DPAD_CENTER, KeyEvent.KEYCODE_ENTER, KeyEvent.KEYCODE_NUMPAD_ENTER, KeyEvent.KEYCODE_SPACE -> true;
            default -> false;
        };
    }

    /** Reads a cover at no more than the size this window can show, off the main thread. Null when there is none or no memory for it. */
    public static Bitmap readCover(String path, int windowWidth, int windowHeight) {
        return readCover(path, windowWidth, windowHeight, android.graphics.BitmapFactory::decodeFile);
    }

    @androidx.annotation.VisibleForTesting
    interface CoverDecoder {
        Bitmap decode(String path, android.graphics.BitmapFactory.Options options);
    }

    @androidx.annotation.VisibleForTesting
    static Bitmap readCover(String path, int windowWidth, int windowHeight, CoverDecoder decoder) {
        android.graphics.BitmapFactory.Options options = new android.graphics.BitmapFactory.Options();
        try {
            options.inJustDecodeBounds = true;
            decoder.decode(path, options);
            options.inJustDecodeBounds = false;
            options.inSampleSize = sampleSize(options.outWidth, options.outHeight, windowWidth, windowHeight);
            return decoder.decode(path, options);
        } catch (OutOfMemoryError e) {
            com.limelight.LimeLog.warning("No memory for the connecting cover " + options.outWidth + "x" + options.outHeight + ": " + e);
            return null;
        }
    }

    /** The largest power of two that still leaves the picture covering the window. */
    @androidx.annotation.VisibleForTesting
    static int sampleSize(int width, int height, int windowWidth, int windowHeight) {
        int sample = 1;
        while (windowWidth > 0 && windowHeight > 0 && width / (sample * 2) >= windowWidth && height / (sample * 2) >= windowHeight) sample *= 2;
        return sample;
    }

    /** Opens straight on a failure, with the cover of what failed. */
    public static ConnectingScreen failure(Activity activity, String title, String pc, Bitmap cover, CharSequence heading, CharSequence message, Failure actions) {
        if (activity.isFinishing() || activity.isDestroyed()) return null;
        ConnectingScreen screen = new ConnectingScreen(activity, title, pc, actions::onBack);
        screen.showCover(cover);
        screen.fail(heading, message, actions);
        return screen;
    }

    public boolean isDismissed() {
        return dismissed;
    }

    public Dialog dialog() {
        return dialog;
    }

    /** The connecting screen or failure page that {@code dialog} is; null for any other dialog. */
    public static ConnectingScreen of(Dialog dialog) {
        View host = dialog.findViewById(R.id.conn_host);
        return host == null ? null : (ConnectingScreen) host.getTag();
    }

    public boolean isRingTurning() {
        return ring.isTurning();
    }

    /** The stream's settings in a line, {@code 1920 × 1080, 60 fps, 20 Mbps}. */
    public static String settingsLine(android.content.Context context, int width, int height, int fps, int bitrateKbps) {
        return width + " × " + height + ", " + fps + " fps, " + BitrateSlider.text(context, bitrateKbps);
    }

    /** The word changes when the protocol's stage does. The small line says only what the first word needs. */
    public void setWord(String text) {
        if (dismissed || activity.isFinishing() || activity.isDestroyed()) return;
        activity.runOnUiThread(() -> {
            if (dismissed || activity.isFinishing() || activity.isDestroyed()) return;
            countStage(text);
            if (setIfChanged(word, text)) fit();
        });
    }

    /** The protocol's stages in the order they come. Any other word, such as a lost connection's, leaves the bars as they are. */
    private void countStage(String text) {
        int[] stages = {R.string.conn_stage_finding, R.string.conn_stage_setup, R.string.conn_stage_stream,
                R.string.conn_stage_video, R.string.conn_stage_audio, R.string.conn_stage_input};
        int step = -1;
        if (TextUtils.equals(text, activity.getString(R.string.conn_establishing_title))) step = 1;
        for (int i = 0; i < stages.length; i++) {
            if (TextUtils.equals(text, activity.getString(stages[i]))) step = i + 1;
        }
        if (step > 0) {
            steps.setStep(step);
            if (showcase) ring.setProgress(step / (float) ConnectingSteps.STEPS);
        }
    }

    public void setDetail(String text) {
        if (dismissed || activity.isFinishing() || activity.isDestroyed()) return;
        activity.runOnUiThread(() -> {
            if (dismissed || activity.isFinishing() || activity.isDestroyed()) return;
            boolean changed = setIfChanged(line, text);
            line.setVisibility(text == null || text.isEmpty() ? View.GONE : View.VISIBLE);
            if (changed) fit();
        });
    }

    /**
     * How to open the Control Center, under the progress; a failure or the launch curtain's question hides it. It is there from the
     * first frame when it is known by then, and fades in when it comes later.
     */
    public void showMenuHint(CharSequence text) {
        if (dismissed || failed) return;
        hint.setText(text);
        boolean asking = dialog.findViewById(R.id.conn_attention).getVisibility() == View.VISIBLE;
        boolean show = !asking && !TextUtils.isEmpty(text);
        if (show && drawn && hint.getVisibility() != View.VISIBLE && Motion.canAnimate(activity)) {
            hint.setAlpha(0f);
            hint.animate().alpha(1f).setDuration(FADE_MS).start();
        }
        hint.setVisibility(show ? View.VISIBLE : View.GONE);
        fit();
    }

    /** The stage has moved on: the word changes and the small line has nothing left to add. */
    public void setStage(String text) {
        setWord(text);
        setDetail(null);
    }

    /** The game's art: a cover, or wide art, or null for the title's tile. The layer behind it comes from the same picture. */
    public void showCover(Bitmap cover) {
        if (dismissed || activity.isFinishing() || activity.isDestroyed()) return;
        activity.runOnUiThread(() -> {
            if (dismissed || activity.isFinishing() || activity.isDestroyed()) return;
            picture = cover;
            pictures++;
            boolean sharp = cover != null && !isWide(cover);
            coverImage.setImageBitmap(sharp ? cover : null);
            coverImage.setVisibility(sharp ? View.VISIBLE : View.GONE);
            coverTile.setVisibility(cover == null ? View.VISIBLE : View.GONE);
            showArt(drawn);
            fit();
        });
    }

    private static boolean isWide(Bitmap art) {
        return art.getWidth() >= art.getHeight() * WIDE_ART;
    }

    private void showArt(boolean animate) {
        boolean wide = picture != null && isWide(picture);
        // Two pictures of one game, the menu's small copy and the cover itself, are two pictures here.
        String key = "connecting:" + title + (picture == null ? "" : ":" + System.identityHashCode(this) + ":" + pictures);
        art.show(key, wide ? picture : null, wide ? null : picture, title, animate);
    }

    /**
     * The launch curtain over the running stream ({@link LaunchCurtainController}), on the main thread: the stage word
     * (null keeps the word shown), the card while a launcher or Windows wants the player (null for none) with the
     * waiting window's title, and Show PC screen while {@code onShowScreen} is not null. Cancel stays as it is.
     */
    public void showCurtain(String stageWord, CharSequence attention, CharSequence windowTitle, Runnable onShowScreen) {
        showCurtain(stageWord, attention, windowTitle, false, onShowScreen);
    }

    void showCurtain(String stageWord, CharSequence attention, CharSequence windowTitle,
                     boolean download, Runnable onShowScreen) {
        if (dismissed || failed) return;
        if (stageWord != null && !TextUtils.equals(word.getText(), stageWord)) setStage(stageWord);
        View card = dialog.findViewById(R.id.conn_attention);
        boolean asking = attention != null;
        boolean cardToggled = asking != (card.getVisibility() == View.VISIBLE);
        boolean cardChanged = cardToggled;
        // The host speaks once the picture runs: every stage is behind it.
        steps.setStep(ConnectingSteps.STEPS);
        if (showcase) {
            ring.setProgress(1f);
            ring.setWaiting(asking);
            setShowcaseDotColor(asking ? R.attr.glassWarn : R.attr.glassOk);
            card.setVisibility(View.GONE);
            CharSequence headline = asking ? attention : (stageWord != null ? stageWord : word.getText());
            cardChanged |= setIfChanged(word, headline);
            dialog.findViewById(R.id.conn_status).setVisibility(View.VISIBLE);
            word.setVisibility(View.VISIBLE);
            steps.setVisibility(View.GONE);
            dialog.findViewById(R.id.conn_attention_hint).setVisibility(asking && !download ? View.VISIBLE : View.GONE);
            hint.setVisibility(asking || hint.getText().length() == 0 ? View.GONE : View.VISIBLE);
            TextView titleView = dialog.findViewById(R.id.conn_attention_title);
            if (asking) cardChanged |= setIfChanged(titleView, windowTitle);
            titleView.setVisibility(!asking || TextUtils.isEmpty(windowTitle) || TextUtils.equals(windowTitle, title)
                    ? View.GONE : View.VISIBLE);
        } else {
            card.setVisibility(asking ? View.VISIBLE : View.GONE);
            // The question stands where the PC was, and what the player can do about it where the progress was.
            for (int id : new int[] {R.id.conn_status, R.id.conn_word, R.id.conn_steps}) {
                dialog.findViewById(id).setVisibility(asking ? View.GONE : View.VISIBLE);
            }
            dialog.findViewById(R.id.conn_attention_hint).setVisibility(asking && !download ? View.VISIBLE : View.GONE);
            hint.setVisibility(asking || hint.getText().length() == 0 ? View.GONE : View.VISIBLE);
            TextView titleView = dialog.findViewById(R.id.conn_attention_title);
            if (asking) {
                // The host's heartbeat repeats a state: unchanged words are not set again, so TalkBack says them once.
                cardChanged |= setIfChanged(dialog.findViewById(R.id.conn_attention_line), attention);
                cardChanged |= setIfChanged(titleView, windowTitle);
            }
            titleView.setVisibility(!asking || TextUtils.isEmpty(windowTitle) || TextUtils.equals(windowTitle, title)
                    ? View.GONE : View.VISIBLE);
        }
        View show = dialog.findViewById(R.id.conn_show_screen);
        boolean buttonChanged = (onShowScreen != null) != (show.getVisibility() == View.VISIBLE);
        show.setVisibility(onShowScreen == null ? View.GONE : View.VISIBLE);
        show.setOnClickListener(onShowScreen == null ? null : v -> onShowScreen.run());
        if (cardChanged || buttonChanged) fit();
        // Keys, OK and A land on Show PC screen as soon as it is offered, and again when a card asks the player to
        // act; Back and B still cancel.
        if ((cardToggled || buttonChanged) && onShowScreen != null) focusFirst(show);
    }

    private static boolean setIfChanged(TextView view, CharSequence text) {
        CharSequence now = text == null ? "" : text;
        if (TextUtils.equals(view.getText(), now)) return false;
        view.setText(now);
        return true;
    }

    public void dismiss() {
        dismissed = true;
        activity.runOnUiThread(() -> {
            ring.setMoving(false);
            if (dialog.isShowing()) {
                try {
                    dialog.dismiss();
                } catch (IllegalArgumentException ignored) {
                }
            }
        });
    }

    /** The failure's page takes the place of the start's words over the same art. Nothing is under way now. */
    private void fail(CharSequence heading, CharSequence message, Failure actions) {
        failed = true;
        ring.setMoving(false);
        progress.setVisibility(View.GONE);
        cancel.setVisibility(View.GONE);
        dialog.findViewById(R.id.conn_show_screen).setVisibility(View.GONE);
        page.setVisibility(View.VISIBLE);
        ((TextView) dialog.findViewById(R.id.conn_error_title)).setText(heading);
        TextView what = dialog.findViewById(R.id.conn_error_what);
        TextView pc = dialog.findViewById(R.id.conn_pc);
        what.setText(title.isEmpty() ? pc.getText() : pc.getText().length() == 0 ? title :
                activity.getString(R.string.library_item_description, title, pc.getText()));
        dialog.findViewById(R.id.conn_error_status).setVisibility(what.getText().length() == 0 ? View.GONE : View.VISIBLE);
        String whole = message == null ? "" : message.toString().trim();
        String summary = NightjarSessionJni.failureLead(whole);
        String detail = whole.substring(summary.length()).trim();
        ((TextView) dialog.findViewById(R.id.conn_error_message)).setText(summary);
        MenuRow settings = dialog.findViewById(R.id.conn_settings);
        CharSequence facts = actions.streamSettings();
        settings.setVisibility(facts == null ? View.GONE : View.VISIBLE);
        if (facts != null) {
            settings.setDetail(activity.getString(R.string.console_detail_profile), facts);
            settings.setMaxLines(4);
            settings.setOnClickListener(v -> {
                if (dismissed || !dialog.isShowing()) return;
                dismiss();
                actions.onStreamSettings();
            });
        }
        TextView retry = dialog.findViewById(R.id.conn_retry);
        int retryLabel = actions.retryLabel();
        retry.setVisibility(retryLabel == 0 ? View.GONE : View.VISIBLE);
        if (retryLabel != 0) {
            retry.setText(retryLabel);
            retry.setOnClickListener(v -> {
                if (dismissed || !dialog.isShowing()) return;
                dismiss();
                actions.onTryAgain();
            });
        }
        GlassButton back = dialog.findViewById(R.id.conn_back);
        back.setOnClickListener(v -> dialog.cancel());
        boolean test = actions.offerNetworkTest();
        dialog.findViewById(R.id.conn_test).setVisibility(test ? View.VISIBLE : View.GONE);
        LinearLayout rows = dialog.findViewById(R.id.conn_rows);
        int target = rows.getResources().getDimensionPixelSize(R.dimen.touch_target);
        int inset = rows.getResources().getDimensionPixelSize(R.dimen.row_padding);
        for (int i = 0; i < rows.getChildCount(); i++) {
            View row = rows.getChildAt(i);
            row.setMinimumHeight(Math.max(row.getMinimumHeight(), target));
            ((MenuRow) row).setInsets(inset, inset - Math.round(4 * rows.getResources().getDisplayMetrics().density));
        }
        rows.setVisibility(facts != null || test ? View.VISIBLE : View.GONE);
        backIsAll = retryLabel == 0 && rows.getVisibility() != View.VISIBLE;
        // A setting that is the primary action stays in sight. Additional ways to investigate
        // a failure belong with its details, including the result of a network test.
        boolean foldRows = retryLabel != 0 && rows.getVisibility() == View.VISIBLE;
        if (foldRows || !TextUtils.isEmpty(detail)) {
            GlassButton more = dialog.findViewById(R.id.conn_error_details);
            TextView diagnostic = dialog.findViewById(R.id.conn_error_detail_text);
            View status = dialog.findViewById(R.id.conn_test_status);
            diagnostic.setText(detail);
            more.setVisibility(View.VISIBLE);
            if (foldRows) {
                rows.setVisibility(View.GONE);
            } else if (!backIsAll) {
                // With no Retry, the row is the primary action. Keep the disclosure below
                // it so a large text size cannot push a focused row off a short screen.
                LinearLayout body = dialog.findViewById(R.id.conn_error_body);
                body.removeView(rows);
                body.addView(rows, body.indexOfChild(more));
            }
            more.setOnClickListener(v -> {
                boolean open = !more.isSelected();
                more.setSelected(open);
                more.setText(open ? R.string.settings_hide_details : R.string.settings_show_details);
                more.setIconResource(open ? R.drawable.ic_expand_less : R.drawable.ic_expand_more);
                diagnostic.setVisibility(open && !TextUtils.isEmpty(detail) ? View.VISIBLE : View.GONE);
                if (foldRows) {
                    rows.setVisibility(open ? View.VISIBLE : View.GONE);
                    status.setVisibility(open ? View.VISIBLE : View.GONE);
                }
                fit();
            });
        }
        if (backIsAll) {
            // Going back is all there is to do: it stands where the action would.
            LinearLayout body = dialog.findViewById(R.id.conn_error_body);
            body.removeView(back);
            body.addView(back, body.indexOfChild(retry));
            back.setMinHeight(rows.getResources().getDimensionPixelSize(R.dimen.stage_action));
            back.setIcon(null);
            back.setText(R.string.conn_back);
            back.setPaddingRelative(inset, back.getPaddingTop(), inset, back.getPaddingBottom());
        }
        if (test) offerTest(actions);
        if (showcase) configureShowcaseFailure(retryLabel != 0 ? retry : backIsAll ? back : null);
        focusFirst(retryLabel != 0 ? retry : facts != null ? settings : back);
    }

    /** Formats the failed-start primary action as a centered round button in Play's place with its label underneath. */
    private void configureShowcaseFailure(TextView primary) {
        scrim.setVisibility(View.GONE);
        coverCard.setVisibility(View.GONE);
        LinearLayout body = dialog.findViewById(R.id.conn_error_body);
        for (int id : new int[] {R.id.conn_error_status, R.id.conn_error_details, R.id.conn_rows}) {
            View v = dialog.findViewById(id);
            if (v.getLayoutParams() instanceof LinearLayout.LayoutParams) {
                ((LinearLayout.LayoutParams) v.getLayoutParams()).gravity = Gravity.CENTER_HORIZONTAL;
            }
        }
        for (int id : new int[] {R.id.conn_error_title, R.id.conn_error_message, R.id.conn_error_detail_text}) {
            ((TextView) dialog.findViewById(id)).setGravity(Gravity.CENTER);
        }
        if (primary instanceof GlassButton) {
            GlassButton round = (GlassButton) primary;
            CharSequence label = round.getText();
            round.setContentDescription(label);
            round.setTextSize(0);
            round.setPadding(0, 0, 0, 0);
            round.setIconPadding(0);
            round.setIconGravity(GlassButton.ICON_GRAVITY_TEXT_START);
            if (round.getIcon() == null) round.setIconResource(backIsAll ? R.drawable.ic_arrow_back : R.drawable.ic_refresh);
            if (round.getLayoutParams() instanceof LinearLayout.LayoutParams) {
                ((LinearLayout.LayoutParams) round.getLayoutParams()).gravity = Gravity.CENTER_HORIZONTAL;
            }
            if (showcaseRetryLabel == null) {
                showcaseRetryLabel = new TextView(context);
                showcaseRetryLabel.setGravity(Gravity.CENTER);
                showcaseRetryLabel.setTextSize(16);
                showcaseRetryLabel.setTypeface(AppTheme.strongFace(context));
                showcaseRetryLabel.setTextColor(0xFFFFFFFF);
                showcaseRetryLabel.setMaxLines(2);
                showcaseRetryLabel.setImportantForAccessibility(View.IMPORTANT_FOR_ACCESSIBILITY_NO);
                LinearLayout.LayoutParams lp = new LinearLayout.LayoutParams(ViewGroup.LayoutParams.WRAP_CONTENT, ViewGroup.LayoutParams.WRAP_CONTENT);
                lp.gravity = Gravity.CENTER_HORIZONTAL;
                lp.topMargin = px(10);
                body.addView(showcaseRetryLabel, body.indexOfChild(round) + 1, lp);
            }
            showcaseRetryLabel.setText(label);
        }
    }

    private void offerTest(Failure actions) {
        TextView result = dialog.findViewById(R.id.conn_test_result);
        View test = dialog.findViewById(R.id.conn_test);
        View working = dialog.findViewById(R.id.conn_test_working);
        test.setOnClickListener(v -> {
            // Stays enabled, a disabled row would hand a remote's focus to the row above it.
            if (dismissed || !dialog.isShowing() || testingNetwork) return;
            testingNetwork = true;
            if (!Motion.reduced(activity)) working.setVisibility(View.VISIBLE);
            showNetworkStatus(test, result, activity.getString(R.string.pc_checking));
            new Thread(() -> {
                CharSequence words;
                try {
                    words = actions.testNetwork();
                } catch (RuntimeException e) {
                    words = null;
                }
                CharSequence shown = words;
                activity.runOnUiThread(() -> {
                    if (dismissed || !dialog.isShowing() || activity.isFinishing() || activity.isDestroyed()) return;
                    testingNetwork = false;
                    working.setVisibility(View.GONE);
                    showNetworkStatus(test, result, TextUtils.isEmpty(shown) ? activity.getString(R.string.nettest_text_unknown) : shown);
                });
            }, "Network test").start();
        });
    }

    private void showNetworkStatus(View test, TextView result, CharSequence status) {
        result.setText(status);
        result.setVisibility(View.VISIBLE);
        result.post(() -> {
            if (!dismissed && dialog.isShowing() && (test.hasFocus() || dialog.getCurrentFocus() == null)) {
                result.requestRectangleOnScreen(new android.graphics.Rect(0, 0, result.getWidth(), result.getHeight()),
                        Motion.reduced(activity));
            }
        });
    }

    public void showFailure() {
        if (dismissed || activity.isFinishing() || activity.isDestroyed()) return;
        dialog.show();
        fit();
    }

    /** A window starts in touch mode: one opened by keys asks the stream's window behind it which it was. */
    private void focusFirst(View view) {
        InputSource source = InputSource.last();
        boolean byKeys = !activity.getWindow().getDecorView().isInTouchMode()
                || source == InputSource.PAD || source == InputSource.REMOTE || source == InputSource.KEYBOARD;
        if (byKeys) view.post(view::requestFocusFromTouch);
    }

    private int px(float dp) {
        return metrics.px(dp);
    }

    /** The sizes for the window's form, and art drawn for it. A window that turns from upright to wide gets both anew. */
    private void setForm() {
        PageMetrics now = PageMetrics.of(context);
        if (metrics != null && now.form == metrics.form && now.large == metrics.large) {
            metrics = now;
            return;
        }
        metrics = now;
        if (art != null) host.removeView(art);
        art = new StageArt(context);
        // There is no bar here: the picture goes up to the window's edge.
        art.setBar(false);
        if (showcase) art.center();
        host.addView(art, 0, new FrameLayout.LayoutParams(ViewGroup.LayoutParams.MATCH_PARENT, ViewGroup.LayoutParams.MATCH_PARENT));
        if (pictures > 0) showArt(false);
        int type = metrics.phone() ? R.style.TextAppearance_Nightjar_Stage_Phone
                : metrics.form == GlassForm.HANDHELD && !metrics.large ? R.style.TextAppearance_Nightjar_Stage_Handheld
                : R.style.TextAppearance_Nightjar_Stage;
        for (int id : new int[] {R.id.conn_title, R.id.conn_error_title}) {
            TextView view = dialog.findViewById(id);
            TextViewCompat.setTextAppearance(view, type);
            view.setTextColor(MaterialColors.getColor(view, com.google.android.material.R.attr.colorOnSurface));
            titleSize = view.getTextSize();
        }
        GlassButton back = dialog.findViewById(R.id.conn_back);
        if (!backIsAll) {
            // A phone's Back is the arrow alone, as on every page of the app.
            boolean arrow = metrics.phone();
            int side = arrow ? px(14) : px(18);
            back.setText(arrow ? null : context.getString(R.string.conn_back));
            back.setIconPadding(arrow ? 0 : px(6));
            back.setPaddingRelative(arrow ? side : px(12), back.getPaddingTop(), side, back.getPaddingBottom());
        }
    }

    /** Places everything by what the window has, and again when it changes shape. */
    private void fit() {
        int width = host.getWidth();
        int height = host.getHeight();
        if (width == 0 || height == 0 || dismissed) return;
        setForm();
        art.setTopInset(clock);
        boolean rtl = host.getLayoutDirection() == View.LAYOUT_DIRECTION_RTL;
        int start = (rtl ? safeRight : safeLeft) + metrics.marginPx();
        int end = (rtl ? safeLeft : safeRight) + metrics.marginPx();
        int room = Math.max(1, width - start - end);
        int words = room;
        if (!metrics.phone()) {
            // Large type gets more of the width rather than twice the lines.
            boolean large = host.getResources().getConfiguration().fontScale >= 1.3f;
            words = large ? Math.round(room * .62f)
                    : Math.min(host.getResources().getDimensionPixelSize(R.dimen.connecting_words_width), Math.round(room * .5f));
        }
        if (failed) fitFailure(width, height, start, end, room, words);
        else fitProgress(width, height, start, end, room, words);
    }

    private static int measured(View view, int width, boolean exactly) {
        view.measure(View.MeasureSpec.makeMeasureSpec(Math.max(1, width), exactly ? View.MeasureSpec.EXACTLY : View.MeasureSpec.AT_MOST),
                View.MeasureSpec.makeMeasureSpec(0, View.MeasureSpec.UNSPECIFIED));
        return view.getMeasuredHeight();
    }

    private static boolean resize(View view, int width, int height) {
        ViewGroup.LayoutParams p = view.getLayoutParams();
        if (p.width == width && p.height == height) return false;
        p.width = width;
        p.height = height;
        view.setLayoutParams(p);
        return true;
    }

    private static void margins(View view, int start, int top, int end, int bottom) {
        ViewGroup.MarginLayoutParams p = (ViewGroup.MarginLayoutParams) view.getLayoutParams();
        if (p.getMarginStart() == start && p.topMargin == top && p.getMarginEnd() == end && p.bottomMargin == bottom) return;
        p.setMarginStart(start);
        p.topMargin = top;
        p.setMarginEnd(end);
        p.bottomMargin = bottom;
        view.setLayoutParams(p);
    }

    /** The largest step of the title that breaks no word and stays on the lines a stage has for it: two, and three on a phone. */
    private void fitTitle(TextView view, int width) {
        HyphenBreaks.fit(view, titleSize, width);
        CharSequence text = view.getText();
        int lines = metrics.phone() ? 3 : 2;
        TextPaint paint = new TextPaint(view.getPaint());
        float size = titleSize;
        for (float step : TITLE_STEPS) {
            size = titleSize * step;
            paint.setTextSize(size);
            boolean whole = true;
            for (String part : text.toString().split("[\\s" + HyphenBreaks.BREAK + "]+")) whole &= paint.measureText(part) <= width;
            if (whole && StaticLayout.Builder.obtain(text, 0, text.length(), paint, width).build().getLineCount() <= lines) break;
        }
        if (view.getTextSize() != size) view.setTextSize(TypedValue.COMPLEX_UNIT_PX, size);
        int line = Math.round(size * (metrics.phone() ? 38f / 32f : 1.09f));
        if (view.getLineHeight() != line) TextViewCompat.setLineHeight(view, line);
    }

    /** How far the widest line of the words reaches from their start, once they are measured. */
    private static int reach(ViewGroup words) {
        float reach = 0;
        for (int i = 0; i < words.getChildCount(); i++) {
            View child = words.getChildAt(i);
            if (child.getVisibility() != View.VISIBLE) continue;
            if (child instanceof TextView && ((TextView) child).getLayout() != null) {
                android.text.Layout layout = ((TextView) child).getLayout();
                for (int at = 0; at < layout.getLineCount(); at++) reach = Math.max(reach, layout.getLineMax(at));
            } else if (child.getId() == R.id.conn_status || child.getId() == R.id.conn_attention || child.getId() == R.id.conn_error_status) {
                reach = Math.max(reach, child.getMeasuredWidth());
            }
        }
        return Math.round(reach);
    }

    /** The dot belongs to the first line of what it stands before, however many there are. Answers how high the two are. */
    private int fitDot(LinearLayout status, TextView line, int words) {
        int dot = px(8), high = measured(status, words, false);
        margins(status.getChildAt(0), 0, (line.getLayout().getLineBottom(0) - dot) / 2, dot, 0);
        return high;
    }

    /** The words stand at the foot of the window with Cancel under them. What does not fit scrolls; the buttons stay. */
    private void fitProgress(int width, int height, int start, int end, int room, int words) {
        if (showcase) {
            fitShowcaseProgress(width, height, start, end, room);
            return;
        }
        boolean phone = metrics.phone();
        LinearLayout stage = dialog.findViewById(R.id.conn_stage);
        View text = dialog.findViewById(R.id.conn_text_scroll);
        LinearLayout actions = dialog.findViewById(R.id.conn_actions);
        fitTitle(dialog.findViewById(R.id.conn_title), words);
        LinearLayout attention = dialog.findViewById(R.id.conn_attention);
        if (attention.getVisibility() == View.VISIBLE) fitDot(attention, dialog.findViewById(R.id.conn_attention_line), words);
        resize(steps, phone ? ViewGroup.LayoutParams.MATCH_PARENT
                : Math.min(words, steps.getResources().getDimensionPixelSize(R.dimen.connecting_steps_width)), ViewGroup.LayoutParams.WRAP_CONTENT);
        fitButtons(room, phone);
        int buttons = measured(actions, room, phone);
        int needed = measured(stage, words, true);
        int gap = px(phone ? 16 : 24);
        int foot = safeBottom + px(48);
        int least = safeTop + px(16);
        if (needed > height - foot - buttons - gap - least) {
            gap = px(16);
            foot = safeBottom + px(16);
        }
        int textHeight = Math.max(1, Math.min(needed, height - foot - buttons - gap - least));
        resize(text, words, textHeight);
        margins(actions, 0, gap, 0, 0);
        resize(progress, room, ViewGroup.LayoutParams.WRAP_CONTENT);
        margins(progress, start, 0, end, foot);
        int wordsTop = height - foot - buttons - gap - textHeight;
        // Under a phone's words is the plain canvas.
        resize(art, ViewGroup.LayoutParams.MATCH_PARENT, phone ? Math.round(height * .78f) : ViewGroup.LayoutParams.MATCH_PARENT);
        if (phone) scrim.rise(wordsTop, height);
        else scrim.reach(start + Math.min(words, reach(stage)), width);

        int top = safeTop + px(24);
        if (phone) {
            int free = wordsTop - px(24) - top;
            int high = Math.min(px(360), Math.min(free, room * 3 / 2));
            placeCover(high, true, top + (free - high) / 2, 0);
        } else {
            int high = Math.min(Math.round(height * .6f), height - foot - top);
            int free = room - Math.max(words, actions.getMeasuredWidth()) - px(48);
            high = Math.min(high, free * 3 / 2);
            placeCover(high, false, height - foot - high, end);
        }
    }

    /** The sharp cover of a game without wide art, {@code high} pixels; a window without room for it does without. */
    private void placeCover(int high, boolean centred, int top, int end) {
        boolean shown = high >= px(108) && (picture == null || !isWide(picture));
        coverCard.setVisibility(shown ? View.VISIBLE : View.GONE);
        if (!shown) return;
        FrameLayout.LayoutParams p = (FrameLayout.LayoutParams) coverCard.getLayoutParams();
        int gravity = Gravity.TOP | (centred ? Gravity.CENTER_HORIZONTAL : Gravity.END);
        if (p.gravity == gravity && p.height == high && p.topMargin == top && p.getMarginEnd() == end) return;
        p.gravity = gravity;
        p.height = high;
        p.width = high * 2 / 3;
        p.topMargin = top;
        p.setMarginEnd(end);
        coverCard.setLayoutParams(p);
    }

    /** A phone's one button is as wide as its words; two share the row, or stand under each other where a translation needs it. */
    private void fitButtons(int room, boolean phone) {
        TextView show = dialog.findViewById(R.id.conn_show_screen);
        LinearLayout buttons = dialog.findViewById(R.id.conn_actions);
        boolean both = show.getVisibility() == View.VISIBLE;
        if (both && show.getMaxWidth() != room) show.setMaxWidth(room);
        int gap = px(8);
        int unspecified = View.MeasureSpec.makeMeasureSpec(0, View.MeasureSpec.UNSPECIFIED);
        show.measure(unspecified, unspecified);
        cancel.measure(unspecified, unspecified);
        boolean stack = both && show.getMeasuredWidth() + cancel.getMeasuredWidth() + gap > room;
        buttons.setOrientation(stack ? LinearLayout.VERTICAL : LinearLayout.HORIZONTAL);
        resize(buttons, phone ? ViewGroup.LayoutParams.MATCH_PARENT : ViewGroup.LayoutParams.WRAP_CONTENT, ViewGroup.LayoutParams.WRAP_CONTENT);
        share(show, phone, !stack);
        share(cancel, phone && (stack || !both), !stack);
        margins(cancel, both && !stack ? gap : 0, stack ? gap : 0, 0, 0);
    }

    private static void share(View button, boolean grows, boolean inRow) {
        LinearLayout.LayoutParams p = (LinearLayout.LayoutParams) button.getLayoutParams();
        int width = !grows ? ViewGroup.LayoutParams.WRAP_CONTENT : inRow ? 0 : ViewGroup.LayoutParams.MATCH_PARENT;
        float weight = grows && inRow ? 1f : 0f;
        if (p.width == width && p.weight == weight) return;
        p.width = width;
        p.weight = weight;
        button.setLayoutParams(p);
    }

    private void follow(int scrolled) {
        art.setTranslationY(-scrolled);
        scrim.setTranslationY(-scrolled);
        coverCard.setTranslationY(-scrolled);
    }

    /** Showcase connecting / launch curtain: centered wide artwork, title + round Play with turning ring in place, Cancel at foot. */
    private void fitShowcaseProgress(int width, int height, int start, int end, int room) {
        updateShowcaseRingMetrics();
        resize(art, ViewGroup.LayoutParams.MATCH_PARENT, ViewGroup.LayoutParams.MATCH_PARENT);
        coverCard.setVisibility(View.GONE);
        scrim.setVisibility(View.GONE);

        LinearLayout stage = dialog.findViewById(R.id.conn_stage);
        View textScroll = dialog.findViewById(R.id.conn_text_scroll);
        LinearLayout actions = dialog.findViewById(R.id.conn_actions);
        TextView titleView = dialog.findViewById(R.id.conn_title);
        int wordsRoom = Math.round(room * 0.88f);
        fitTitle(titleView, wordsRoom);

        int outerRing = ConnectingRing.showcaseOuterSize(context, showcasePlayPx);
        resize(ring, outerRing, outerRing);
        margins(ring, 0, px(16), 0, px(10));

        fitButtons(room, false);
        actions.setGravity(Gravity.CENTER_HORIZONTAL);
        if (actions.getLayoutParams() instanceof LinearLayout.LayoutParams) {
            ((LinearLayout.LayoutParams) actions.getLayoutParams()).gravity = Gravity.CENTER_HORIZONTAL;
        }
        int actionsH = measured(actions, room, false);

        int stageH = measured(stage, wordsRoom, true);
        int safeTopPad = safeTop + px(16);
        int safeFootPad = safeBottom + px(16);
        int actionsBottomTarget = Math.min(height - safeFootPad, Math.round(height * 0.864f) + actionsH / 2);
        int actionsTop = Math.max(safeTopPad + stageH + px(12), actionsBottomTarget - actionsH);
        int maxStageH = Math.max(1, actionsTop - px(10) - safeTopPad);
        int shownStageH = Math.min(stageH, maxStageH);

        // Keep Play at the exact Y where it stood on Home / Game detail when window size matches and stage wasn't a low strip.
        int targetTop;
        if (showcaseStage != null && !showcaseStage.wasStrip
                && showcaseStage.playCenterY > 0
                && Math.abs(showcaseStage.windowHeight - height) <= px(48)) {
            int ringCenterInStage = ring.getTop() + outerRing / 2;
            if (ringCenterInStage <= 0) {
                int statusH = dialog.findViewById(R.id.conn_status).getMeasuredHeight();
                ringCenterInStage = statusH + titleView.getMeasuredHeight() + px(18) + outerRing / 2;
            }
            targetTop = showcaseStage.playCenterY - ringCenterInStage;
        } else {
            targetTop = safeTopPad + Math.max(0, (actionsTop - safeTopPad - shownStageH) / 2);
        }
        targetTop = Math.max(safeTopPad, Math.min(targetTop, actionsTop - px(10) - shownStageH));

        FrameLayout.LayoutParams plp = (FrameLayout.LayoutParams) progress.getLayoutParams();
        plp.gravity = Gravity.TOP | Gravity.CENTER_HORIZONTAL;
        plp.width = room;
        plp.height = ViewGroup.LayoutParams.MATCH_PARENT;
        progress.setLayoutParams(plp);
        margins(progress, start, 0, end, 0);

        resize(textScroll, wordsRoom, shownStageH);
        if (textScroll.getLayoutParams() instanceof LinearLayout.LayoutParams) {
            ((LinearLayout.LayoutParams) textScroll.getLayoutParams()).gravity = Gravity.CENTER_HORIZONTAL;
        }
        margins(textScroll, 0, targetTop, 0, 0);
        int gapToActions = Math.max(px(10), actionsTop - (targetTop + shownStageH));
        margins(actions, 0, gapToActions, 0, 0);
    }

    /**
     * The words and the action stand at the foot of the stage, as on every page with one, and the rows follow. An explanation too long
     * to leave the action in sight moves under it.
     */
    private void fitFailure(int width, int height, int start, int end, int room, int words) {
        if (showcase) {
            fitShowcaseFailure(width, height, start, end, room);
            return;
        }
        boolean phone = metrics.phone();
        LinearLayout body = dialog.findViewById(R.id.conn_error_body);
        View back = dialog.findViewById(R.id.conn_back);
        LinearLayout status = dialog.findViewById(R.id.conn_error_status);
        TextView what = dialog.findViewById(R.id.conn_error_what);
        TextView heading = dialog.findViewById(R.id.conn_error_title);
        View message = dialog.findViewById(R.id.conn_error_message);
        View retry = dialog.findViewById(R.id.conn_retry);
        View rows = dialog.findViewById(R.id.conn_rows);
        View action = retry.getVisibility() == View.VISIBLE ? retry : backIsAll ? back : rows;
        // A TV may cut off its edge, and Back takes focus here.
        int top = safeTop + (metrics.form == GlassForm.TELEVISION
                ? body.getResources().getDimensionPixelSize(R.dimen.shell_overscan_vertical) : px(phone ? 16 : 12));
        body.setPaddingRelative(start, top, end, safeBottom + px(24));
        int wrap = ViewGroup.LayoutParams.WRAP_CONTENT;
        fitTitle(heading, words);
        resize(heading, words, wrap);
        resize(message, words, wrap);
        int surface = Math.min(room, rows.getResources().getDimensionPixelSize(R.dimen.connecting_rows_width));
        resize(rows, surface, wrap);
        resize(retry, phone ? ViewGroup.LayoutParams.MATCH_PARENT : wrap, wrap);
        if (backIsAll) resize(back, phone ? ViewGroup.LayoutParams.MATCH_PARENT : wrap, wrap);
        margins(action, 0, px(action == rows ? 20 : metrics.large ? 24 : 16), 0, 0);

        int statusHigh = 0;
        if (status.getVisibility() == View.VISIBLE) {
            HyphenBreaks.fit(what, what.getTextSize(), words - 2 * px(8));
            statusHigh = fitDot(status, what, words);
        }
        int titleHigh = measured(heading, words, true) + px(metrics.titleTop);
        int messageHigh = measured(message, words, true) + px(metrics.factsTop);
        int actionHigh = action == rows ? measured(rows, surface, true) : measured(action, room, phone);
        actionHigh += ((LinearLayout.LayoutParams) action.getLayoutParams()).topMargin;
        int bar = top + (backIsAll ? 0 : measured(back, room, false));
        int least = px(phone ? 24 : 4);
        boolean fits = bar + least + statusHigh + titleHigh + messageHigh + actionHigh + px(8) <= height;
        margins(heading, 0, px(metrics.titleTop), 0, 0);
        margins(message, 0, px(fits ? metrics.factsTop : 16), 0, 0);

        // Move only the explanation so a keyboard user's focused control never detaches.
        int current = body.indexOfChild(message);
        int primary = body.indexOfChild(action);
        int index = fits ? body.indexOfChild(heading) + 1 : current < primary ? primary : primary + 1;
        if (current != index) {
            body.removeView(message);
            body.addView(message, index);
        }
        // The rows are no part of the stage: only a button stands on it.
        int onStage = statusHigh + titleHigh + (fits ? messageHigh : 0) + (action == rows ? 0 : actionHigh);
        int stage = safeTop + (phone ? Math.max(px(300), Math.min(px(460), Math.round(height * .45f))) : px(metrics.stage));
        int foot = stage + (phone ? px(action == rows ? 0 : BELOW_ART) : -px(metrics.underActions));
        // Large type and a low window take the free space before they push the action out of sight.
        foot = Math.min(foot, height - px(8) - (action == rows ? actionHigh : 0));
        // Words that need more height than that keep clear of Back as long as the window has it.
        int clear = Math.max(least, Math.min(px(12), height - px(8) - bar - onStage - (action == rows ? actionHigh : 0)));
        int gap = Math.max(fits ? clear : px(4), foot - bar - onStage);
        foot = bar + gap + onStage;
        resize(dialog.findViewById(R.id.conn_error_gap), ViewGroup.LayoutParams.MATCH_PARENT, gap);

        int artHigh = phone ? foot - px(action == rows ? 0 : BELOW_ART) : foot + px(metrics.underActions + StageArt.BELOW_DP);
        resize(art, ViewGroup.LayoutParams.MATCH_PARENT, Math.max(1, artHigh));
        int wordsTop = bar + gap;
        if (phone) scrim.rise(wordsTop, foot);
        else scrim.reach(start + Math.min(words, reach(body)), width);
        resize(scrim, ViewGroup.LayoutParams.MATCH_PARENT, Math.max(phone ? foot : artHigh, 1));

        if (phone) {
            int high = Math.min(px(222), wordsTop - px(12) - top);
            placeCover(high, false, top, end);
        } else {
            int free = room - words - px(48);
            int high = Math.min(foot - top, free * 3 / 2);
            placeCover(high, false, foot - high, end);
        }
        if (!failurePlaced) {
            failurePlaced = true;
            // Android can remember the scroll position of a preliminary focus pass. The primary
            // control now fits beside its heading. Leave any later scrolling to the user.
            OneShotPreDrawListener.add(page, () -> page.scrollTo(0, 0));
        }
    }

    /** Showcase failed start: centered words, round Try again button in Play's place, Details/Network below, clear of Back. */
    private void fitShowcaseFailure(int width, int height, int start, int end, int room) {
        updateShowcaseRingMetrics();
        resize(art, ViewGroup.LayoutParams.MATCH_PARENT, ViewGroup.LayoutParams.MATCH_PARENT);
        scrim.setVisibility(View.GONE);
        coverCard.setVisibility(View.GONE);

        LinearLayout body = dialog.findViewById(R.id.conn_error_body);
        View back = dialog.findViewById(R.id.conn_back);
        LinearLayout status = dialog.findViewById(R.id.conn_error_status);
        TextView what = dialog.findViewById(R.id.conn_error_what);
        TextView heading = dialog.findViewById(R.id.conn_error_title);
        View message = dialog.findViewById(R.id.conn_error_message);
        View retry = dialog.findViewById(R.id.conn_retry);
        View rows = dialog.findViewById(R.id.conn_rows);
        View primary = retry.getVisibility() == View.VISIBLE ? retry : backIsAll ? back : rows;

        int top = safeTop + (metrics.form == GlassForm.TELEVISION
                ? body.getResources().getDimensionPixelSize(R.dimen.shell_overscan_vertical) : px(metrics.phone() ? 16 : 12));
        body.setPaddingRelative(start, top, end, safeBottom + px(24));

        int wordsRoom = Math.round(room * 0.88f);
        int wrap = ViewGroup.LayoutParams.WRAP_CONTENT;
        fitTitle(heading, wordsRoom);
        resize(heading, wordsRoom, wrap);
        resize(message, wordsRoom, wrap);
        int surface = Math.min(room, rows.getResources().getDimensionPixelSize(R.dimen.connecting_rows_width));
        resize(rows, surface, wrap);

        if (primary instanceof GlassButton && (primary == retry || backIsAll)) {
            GlassButton round = (GlassButton) primary;
            round.setRound(true);
            round.setIconSize(showcasePlayPx * 7 / 16);
            resize(round, showcasePlayPx, showcasePlayPx);
            margins(round, 0, px(16), 0, 0);
        }

        int statusHigh = 0;
        if (status.getVisibility() == View.VISIBLE) {
            HyphenBreaks.fit(what, what.getTextSize(), wordsRoom - 2 * px(8));
            statusHigh = fitDot(status, what, wordsRoom);
        }
        int titleHigh = measured(heading, wordsRoom, true) + px(metrics.titleTop);
        int messageHigh = measured(message, wordsRoom, true) + px(metrics.factsTop);
        int primaryHigh = primary == rows ? measured(rows, surface, true) : showcasePlayPx + px(16);
        int labelHigh = showcaseRetryLabel != null ? measured(showcaseRetryLabel, wordsRoom, false) + px(10) : 0;
        int blockH = statusHigh + titleHigh + messageHigh + primaryHigh + labelHigh;

        // Keep clear of the top-start Back button when multi-line error words are centered.
        int backH = backIsAll ? 0 : measured(back, room, false);
        int minGap = backIsAll ? px(16) : px(12);
        int desiredTop;
        if (showcaseStage != null && !showcaseStage.wasStrip
                && showcaseStage.playCenterY > 0
                && Math.abs(showcaseStage.windowHeight - height) <= px(48)) {
            int primaryCenterInBlock = statusHigh + titleHigh + messageHigh + px(16) + showcasePlayPx / 2;
            desiredTop = showcaseStage.playCenterY - primaryCenterInBlock;
        } else {
            desiredTop = top + backH + Math.max(minGap, (height - top - backH - safeBottom - blockH) / 2);
        }
        int gap = Math.max(minGap, desiredTop - (top + backH));
        resize(dialog.findViewById(R.id.conn_error_gap), ViewGroup.LayoutParams.MATCH_PARENT, gap);
        if (!failurePlaced) {
            failurePlaced = true;
            OneShotPreDrawListener.add(page, () -> page.scrollTo(0, 0));
        }
    }
}

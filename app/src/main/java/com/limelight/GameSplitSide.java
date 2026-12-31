package com.limelight;

import android.content.ComponentName;
import android.content.Context;
import android.content.Intent;
import android.content.pm.ActivityInfo;
import android.content.pm.PackageManager;
import android.graphics.Point;
import android.graphics.Rect;
import android.os.Build;
import android.os.Bundle;
import android.view.Display;
import android.view.KeyEvent;
import android.view.MotionEvent;

import androidx.window.RequiresWindowSdkExtension;
import androidx.window.WindowSdkExtensions;
import androidx.window.embedding.ActivityFilter;
import androidx.window.embedding.ActivityRule;
import androidx.window.embedding.DividerAttributes;
import androidx.window.embedding.EmbeddingAspectRatio;
import androidx.window.embedding.RuleController;
import androidx.window.embedding.SplitAttributes;
import androidx.window.embedding.SplitController;
import androidx.window.embedding.SplitInfo;
import androidx.window.embedding.SplitPairFilter;
import androidx.window.embedding.SplitPairRule;
import androidx.window.embedding.SplitRule;
import androidx.window.java.embedding.SplitControllerCallbackAdapter;

import com.limelight.ui.StreamOrientation;

import java.util.Arrays;
import java.util.Collections;
import java.util.HashSet;
import java.util.List;

/**
 * One side's stream in split screen (see {@link SplitScreen}): the same activity as {@link Game}, in a
 * process of its own because the streaming engines keep one stream's state per process. Both sides
 * share one task. The first side starts the second beside it, with activity embedding or two TV windows.
 * Whichever side has the focus receives the keys and pads; it hands the other side's on to it
 * ({@link SplitSide}).
 */
public abstract class GameSplitSide extends Game {
    /** The second side's stream intent, on the first side's. */
    static final String EXTRA_SECOND = "nightjar.split.second";
    /**
     * The side was made again in place to start a new stream (a reconnect, or taking the whole screen):
     * a new start, not the restore of a stream whose process died.
     */
    static final String EXTRA_REMADE = "nightjar.split.remade";

    /** Streams alive in this process; only the main thread touches it. */
    private static int alive;

    boolean tvWindows;
    SplitSide split;
    SplitSelector splitSelector;
    SplitStage splitStage;

    @Override
    protected void onCreate(Bundle savedInstanceState) {
        if (getIntent().getBooleanExtra(EXTRA_REMADE, false)) {
            getIntent().removeExtra(EXTRA_REMADE);
            savedInstanceState = null;
        }
        alive++;
        tvWindows = GameSplitTvSecond.television(this);
        if (!tvWindows) setPairRule(this, SplitScreen.layout(getIntent()));
        // Split screen started from the main process, past the PIN lock for both PCs; the unlock lives there.
        com.limelight.pin.PinGate.followFirstScreen();
        com.limelight.preferences.PreferenceConfiguration.pinProfileForProcess(
                getIntent().getStringExtra(SplitScreen.EXTRA_PROFILE));
        split = new SplitSide(this);
        // The controllers count and announce only this side's pads, from their very start.
        com.limelight.binding.input.ControllerHandler.setPadsOfThisProcess(split::ownsPad);
        split.bind();
        splitSelector = new SplitSelector(this);
        splitStage = new SplitStage(this);
        super.onCreate(savedInstanceState);
        if (tvWindows) {
            GameSplitTvSecond.place(this, getWindow(), false);
        } else if (split.side() == 0) {
            halvesFollower = new SplitControllerCallbackAdapter(SplitController.getInstance(this));
            halvesFollower.addSplitListener(this, Runnable::run, halvesChanged);
        }
        Intent second = getIntent().getParcelableExtra(EXTRA_SECOND);
        if (second != null) {
            getIntent().removeExtra(EXTRA_SECOND);
            startActivity(new Intent(second).setClass(this, tvWindows ? GameSplitTvSecond.class : GameSplitSecond.class));
        }
    }

    @Override
    protected void onStart() {
        super.onStart();
        // Under the translucent second window Android can go straight to Started, even after a reconnect.
        if (tvWindows && split.side() == 0 && !split.alone()) playWhileVisibleBehind();
    }

    @Override
    public void onConfigurationChanged(android.content.res.Configuration configuration) {
        super.onConfigurationChanged(configuration);
        followTurn();
        if (tvWindows) {
            GameSplitTvSecond.place(this, getWindow(), false);
            if (spinner != null) GameSplitTvSecond.place(this, spinner.dialog().getWindow(), false);
            if (streamConnection.launchConfirmationDialog != null) {
                GameSplitTvSecond.place(this, streamConnection.launchConfirmationDialog.getWindow(), true);
            }
        }
    }

    @Override
    protected void onDestroy() {
        bitrateHandler.removeCallbacks(takeTurn);
        splitSelector.dismiss();
        if (halvesFollower != null) halvesFollower.removeSplitListener(halvesChanged);
        super.onDestroy();
        splitStage.release();
        alive--;
        split.release(isFinishing());
        if (isFinishing()) endUnusedProcess(connectionStopThread);
    }

    /** Ends this process once no stream is left in it and the other side does not need it ({@link SplitKeeper}). */
    static void endUnusedProcess(Thread stopping) {
        GameSecondary.endProcessLater(() -> alive + (SplitKeeper.holds() ? 1 : 0), stopping);
    }

    @Override
    protected boolean playsWhilePaused() {
        return split != null && !split.alone();
    }

    /** Android gives one window the focus; the side without it plays all the same, on what the other hands over. */
    @Override
    protected boolean controllersPlay(boolean hasFocus) {
        if (split == null || split.alone()) return hasFocus;
        return foreground && !split.inputTaken();
    }

    /** The selector or a side's question takes every key and controller, or gives them back. What is held goes up: its release never comes here. */
    void splitInputTaken(boolean taken) {
        if (taken) {
            keyboardInput.releaseKeyboardInput();
            touchInput.releaseMouseButtons();
        }
        if (controllerHandler != null) controllerHandler.setInputEnabled(grabbedInput && controllersPlay(hasWindowFocus()));
    }

    @Override
    public android.view.Window dialogWindow() {
        return splitStage == null ? null : splitStage.window();
    }

    /** Made again in place: the stops on the way must not finish it (a root's finish ends the whole task). */
    private boolean remaking;
    /** Another split screen starts in this side's place: it brings its own state. */
    private boolean startsAnew;

    @Override
    protected void onNewIntent(Intent intent) {
        startsAnew = true;
        super.onNewIntent(intent);
    }

    /** Starts {@code next} in this side's place, without leaving the half or the task (see GameRecovery.handOff). */
    void remake(Intent next) {
        remaking = true;
        if (!startsAnew) split.carryTo(next);
        setIntent(next.putExtra(EXTRA_REMADE, true));
        recreate();
    }

    @Override
    public void finish() {
        if (!remaking) super.finish();
    }

    @Override
    public boolean dispatchKeyEvent(KeyEvent event) {
        return split.route(event, false) || super.dispatchKeyEvent(event);
    }

    @Override
    public boolean dispatchGenericMotionEvent(MotionEvent event) {
        return split.route(event, false) || super.dispatchGenericMotionEvent(event);
    }

    // The stream view hands keys over before the window dispatches them (StreamView.onKeyPreIme): the
    // other side's are handed on from here too.
    @Override
    public boolean handleKeyDown(KeyEvent event) {
        return split.route(event, false) || super.handleKeyDown(event);
    }

    @Override
    public boolean handleKeyUp(KeyEvent event) {
        return split.route(event, false) || super.handleKeyUp(event);
    }

    /** A key the other side received for this one: played as the stream view plays its own. */
    void playForwardedKey(KeyEvent event) {
        boolean played = event.getAction() == KeyEvent.ACTION_DOWN ? super.handleKeyDown(event)
                : event.getAction() == KeyEvent.ACTION_UP && super.handleKeyUp(event);
        if (!played) super.dispatchKeyEvent(event);
    }

    /** A pad's or mouse's motion the other side received for this one. */
    void playForwardedMotion(MotionEvent event) {
        super.dispatchGenericMotionEvent(event);
    }

    /** The share changed, and this side's stream does not have its new bitrate yet. */
    private boolean shareDue;
    /** The other side ended, or the layout changed, before this side's stream could start again for it. */
    private boolean restartDue;
    private final Runnable applyShare = this::applyShare;

    /** The bitrate share moved: this side's bitrate changes live, as the stream menu's slider does. */
    void splitShareChanged() {
        shareDue = true;
        applyShare();
    }

    /** The stream is up: what changed while it was on its way is due. */
    void splitStreamStarted() {
        if (restartDue) bitrateHandler.post(this::startAgain);
        else {
            applyShare();
            followTurn();
        }
    }

    private void applyShare() {
        bitrateHandler.removeCallbacks(applyShare);
        if (!shareDue || split.alone() || prefConfig == null || !connected) return;
        if (adaptation.bitrateWaiting() || hostActionInProgress) {
            // The PC takes no new bitrate until it answered.
            bitrateHandler.postDelayed(applyShare, 250);
            return;
        }
        shareDue = false;
        getIntent().putExtra(SplitScreen.EXTRA_SHARE, split.share());
        int[] full = getIntent().getIntArrayExtra(SplitScreen.EXTRA_FULL_SIZE);
        if (full == null) return;
        int kbps = SplitScreen.sideStream(SplitScreen.layout(getIntent()), full[0], full[1], prefConfig.fps,
                getIntent().getIntExtra(SplitScreen.EXTRA_BITRATE, 0), split.share(), split.side())[2];
        // One the player had set was for the share before: a reconnect before the PC answers does not bring it back.
        sessionManualBitrate = 0;
        adaptation.applyBitrateFromMenu(kbps);
    }

    /** TV windows can always move. Embedded activities need version 3 of the window extensions. */
    boolean layoutChanges() {
        return tvWindows || WindowSdkExtensions.getInstance().getExtensionVersion() >= 3;
    }

    /** The screen is cut the other way: this side takes its new half, and its stream reconnects at that size. */
    void splitLayoutChanged(SplitScreen.Layout layout) {
        getIntent().putExtra(SplitScreen.EXTRA_LAYOUT, layout.key);
        if (!tvWindows) setPairRule(this, layout);
        // The first side's process put the two together, so it moves both.
        // layoutChanges()'s own check, spelled out where Android's lint looks for it.
        if (halves != null && WindowSdkExtensions.getInstance().getExtensionVersion() >= 3) moveHalves(halves, layout);
        startAgain();
    }

    /**
     * The whole screen's stream size in the shape the screen has now, and on a foldable at the size of the panel in use
     * where the size is the screen's own; in a window it stays as it was. Null without one.
     */
    int[] fullSizeNow() {
        int[] full = getIntent().getIntArrayExtra(SplitScreen.EXTRA_FULL_SIZE);
        if (full == null || full.length != 2 || inOwnWindow()
                || getIntent().getIntExtra(GameVideoOutput.EXTRA_OUTPUT_DISPLAY, Display.DEFAULT_DISPLAY) != Display.DEFAULT_DISPLAY) return full;
        // Only a foldable: elsewhere a screen's size changes with its mode, which a stream picks itself.
        if (getIntent().getBooleanExtra(SplitScreen.EXTRA_OWN_SIZE, false) && Build.VERSION.SDK_INT >= Build.VERSION_CODES.R
                && getPackageManager().hasSystemFeature(PackageManager.FEATURE_SENSOR_HINGE_ANGLE)) {
            Point panel = new Point();
            getWindowManager().getDefaultDisplay().getRealSize(panel);
            full = new int[] {panel.x, panel.y};
        }
        return SplitScreen.turned(full, SplitScreen.upright(this, split.alone() ? getRequestedOrientation()
                : ActivityInfo.SCREEN_ORIENTATION_UNSPECIFIED));
    }

    /** Whether both sides together stand in a window on the screen, or this one in picture-in-picture. */
    private boolean inOwnWindow() {
        if (!isInMultiWindowMode() || isInPictureInPictureMode() || Build.VERSION.SDK_INT < Build.VERSION_CODES.R) return inWindow();
        Point screen = new Point();
        getWindowManager().getDefaultDisplay().getRealSize(screen);
        Rect window = windowBounds();
        return !SplitScreen.fillsScreen(window.width(), window.height(), screen, SplitScreen.layout(getIntent()), split.alone());
    }

    @androidx.annotation.RequiresApi(Build.VERSION_CODES.R)
    Rect windowBounds() {
        return getWindowManager().getCurrentWindowMetrics().getBounds();
    }

    private final Runnable takeTurn = this::takeTurn;

    /** The screen may have been turned, or folded: once it rests, a stream of another shape or size starts again in the new one. */
    private void followTurn() {
        bitrateHandler.removeCallbacks(takeTurn);
        bitrateHandler.postDelayed(takeTurn, StreamOrientation.ROTATION_SETTLE_MS);
    }

    private void takeTurn() {
        // A stream on its way looks again once it is up.
        if (!connected || isFinishing()) return;
        // Alone with Rotate, the stream turns as any other does (GameVideoReconfigure).
        if (split.alone() && StreamOrientation.followsRotation(streamOrientation, hostShapesStream)) return;
        if (!Arrays.equals(fullSizeNow(), getIntent().getIntArrayExtra(SplitScreen.EXTRA_FULL_SIZE))) startAgain();
    }

    /** Reconnects at what is this side's now, at once or as soon as its stream is up. A reconnect on its way takes it along ({@link #remake}). */
    void startAgain() {
        restartDue = !connected && !connecting;
        if (!restartDue) streamRecovery.reconnectStream();
    }

    /** The two halves as Android has them now, on the first side. */
    private SplitInfo halves;
    private SplitControllerCallbackAdapter halvesFollower;
    private final androidx.core.util.Consumer<List<SplitInfo>> halvesChanged =
            splits -> halves = splits.isEmpty() ? null : splits.get(splits.size() - 1);

    @RequiresWindowSdkExtension(version = 3)
    private void moveHalves(SplitInfo split, SplitScreen.Layout layout) {
        SplitController.getInstance(this).updateSplitAttributes(split, attributes(layout));
    }

    /** Who plays where, the share, a side's game or the selector changed. */
    void splitStateChanged() {
        if (splitSelector != null) splitSelector.refresh();
    }

    /** What the Control Center needs of split screen: the two sides it shows, and the split screen module. */
    com.limelight.ui.StreamMenu.Split splitOptions() {
        com.limelight.ui.StreamMenu.Split options = new com.limelight.ui.StreamMenu.Split();
        for (int i = 0; i < 2; i++) options.names[i] = splitSelector.sideTitle(i);
        options.shown = split.side();
        options.showOther = split::showOtherInPanel;
        options.share = split.share();
        options.shareText = splitSelector::shareText;
        options.shareChange = split::setShare;
        options.layoutLabel = !layoutChanges() ? 0 : otherLayout() == SplitScreen.Layout.TOP_BOTTOM
                ? R.string.split_screen_to_top_bottom : R.string.split_screen_to_side_by_side;
        if (audioRenderer != null && !prefConfig.muteAudio) {
            options.output = SplitScreenSetup.choiceName(this, R.array.audio_output_device_names,
                    R.array.audio_output_device_values, prefConfig.audioOutputDevice);
        }
        options.microphoneOn = conn != null && conn.getMicrophoneStatus().canMute();
        options.microphone = options.microphoneOn ? SplitScreenSetup.choiceName(this, R.array.mic_input_device_names,
                R.array.mic_input_device_values, prefConfig.micInputDevice) : getString(R.string.overlay_off);
        return options;
    }

    /** Where this side's sound plays, picked from the Control Center: it moves at once, and stays there after a reconnect. */
    void pickSoundOutput() {
        if (!connected || isFinishing()) return;
        com.limelight.ui.ActionSheet sheet = new com.limelight.ui.ActionSheet(this, getString(R.string.split_screen_sound_output));
        sheet.setSubtitle(getString(R.string.split_screen_sound_output_help));
        String[] labels = getResources().getStringArray(R.array.audio_output_device_names);
        String[] keys = getResources().getStringArray(R.array.audio_output_device_values);
        for (int i = 0; i < keys.length && i < labels.length; i++) {
            String key = keys[i];
            sheet.addChoice(labels[i], null, key.equals(prefConfig.audioOutputDevice)).setOnClickListener(chosen -> {
                prefConfig.audioOutputDevice = key;
                getIntent().putExtra(SplitScreen.EXTRA_AUDIO_OUTPUT, key);
                if (audioRenderer != null) audioRenderer.setOutputPreference(key);
                sheet.dismiss();
            });
        }
        menuActions.showStreamDialog(sheet);
    }

    /** The other side ended: this one reconnects across the whole screen, at the whole bitrate. */
    void splitTakeWholeScreen() {
        if (isFinishing() || isDestroyed()) return;
        // Its share of the bitrate went with the other side.
        sessionManualBitrate = 0;
        startAgain();
    }

    @RequiresWindowSdkExtension(version = 6)
    private static void setDivider(SplitAttributes.Builder builder) {
        builder.setDividerAttributes(new DividerAttributes.FixedDividerAttributes.Builder()
                .setWidthDp(2).setColor(0xff000000).build());
    }

    /** Whether this device can show two activities of one task side by side. */
    static boolean available(Context context) {
        return GameSplitTvSecond.television(context)
                || SplitController.getInstance(context).getSplitSupportStatus() == SplitController.SplitSupportStatus.SPLIT_AVAILABLE;
    }

    /** The layout's other way of cutting the screen. */
    SplitScreen.Layout otherLayout() {
        return SplitScreen.layout(getIntent()) == SplitScreen.Layout.TOP_BOTTOM ? SplitScreen.Layout.SIDE_BY_SIDE
                : SplitScreen.Layout.TOP_BOTTOM;
    }

    /** Half each, along the layout's cut, with a thin fixed divider. */
    private static SplitAttributes attributes(SplitScreen.Layout layout) {
        SplitAttributes.Builder builder = new SplitAttributes.Builder()
                .setSplitType(SplitAttributes.SplitType.ratio(0.5f))
                .setLayoutDirection(layout == SplitScreen.Layout.TOP_BOTTOM
                        ? SplitAttributes.LayoutDirection.TOP_TO_BOTTOM
                        : SplitAttributes.LayoutDirection.LEFT_TO_RIGHT);
        // A drawn divider needs window extensions 6; before that the halves meet as the platform draws them.
        if (WindowSdkExtensions.getInstance().getExtensionVersion() >= 6) setDivider(builder);
        return builder.build();
    }

    /**
     * The rule that puts the two sides' activities next to each other: half each, along the layout's
     * cut, with a thin fixed divider, on any window size. Neither side ends with the other: the one
     * left takes the whole task. Each process keeps its own rules, so both sides set it.
     */
    static void setPairRule(Context context, SplitScreen.Layout layout) {
        SplitAttributes attributes = attributes(layout);
        SplitPairFilter filter = new SplitPairFilter(new ComponentName(context, GameSplitFirst.class),
                new ComponentName(context, GameSplitSecond.class), null);
        SplitPairRule rule = new SplitPairRule.Builder(Collections.singleton(filter))
                .setDefaultSplitAttributes(attributes)
                .setMinWidthDp(0)
                .setMinHeightDp(0)
                .setMinSmallestWidthDp(0)
                .setMaxAspectRatioInPortrait(EmbeddingAspectRatio.ALWAYS_ALLOW)
                .setMaxAspectRatioInLandscape(EmbeddingAspectRatio.ALWAYS_ALLOW)
                .setFinishPrimaryWithSecondary(SplitRule.FinishBehavior.NEVER)
                .setFinishSecondaryWithPrimary(SplitRule.FinishBehavior.NEVER)
                .setClearTop(false)
                .build();
        // What stands over both sides: across the whole task, never beside one of them.
        ActivityRule over = new ActivityRule.Builder(new HashSet<>(Arrays.asList(
                new ActivityFilter(new ComponentName(context, SplitOverlayFirst.class), null),
                new ActivityFilter(new ComponentName(context, SplitOverlaySecond.class), null))))
                .setAlwaysExpand(true)
                .build();
        RuleController.getInstance(context).setRules(new HashSet<>(Arrays.asList(rule, over)));
    }
}

package com.limelight.ui;

import android.content.SharedPreferences;
import android.os.Build;
import android.os.Bundle;
import android.preference.PreferenceManager;
import android.window.OnBackInvokedDispatcher;

import androidx.annotation.RequiresApi;
import androidx.appcompat.app.AppCompatActivity;

import com.limelight.binding.input.BluetoothControllerPrompt;
import com.limelight.binding.input.haptics.RumbleUsbPermission;
import com.limelight.preferences.LinkGate;
import com.limelight.preferences.PairLinkActivity;
import com.limelight.update.UpdateInstallReceiver;

/** Applies appearance before views or restored fragments are created, including on deep links. */
public abstract class NightjarActivity extends AppCompatActivity {
    @Override
    protected void attachBaseContext(android.content.Context base) {
        // Before AppCompat's delegate reads the night mode: the Light theme is day resources on any system.
        AppTheme.applyNightMode(base);
        android.content.Context localized = com.limelight.utils.UiHelper.localeContext(base);
        android.content.Context scaled = AppTheme.scaled(localized, compactOnTelevision());
        if (scaled != localized && compactOnTelevision()) {
            android.content.res.Configuration full = AppTheme.scaled(localized).getResources().getConfiguration();
            if (full.densityDpi != scaled.getResources().getConfiguration().densityDpi) fullSize = new android.content.res.Configuration(full);
        }
        super.attachBaseContext(scaled);
    }

    /** The configuration at the app's interface size while this screen is compact on a TV, else null. */
    private android.content.res.Configuration fullSize;

    /** Whether this screen lays out at {@link AppTheme#TV_COMPACT_PERCENT} on a TV: Settings' screens do. */
    protected boolean compactOnTelevision() {
        return false;
    }

    /** {@link #fullSizeContext}'s density, without making the context: the TV margin's (AdaptiveLayout). */
    public float fullSizeDensity() {
        return fullSize == null ? getResources().getDisplayMetrics().density
                : fullSize.densityDpi / (float) android.util.DisplayMetrics.DENSITY_DEFAULT;
    }

    /**
     * A context for views that keep the app's interface size on a screen that is compact on a TV: the shell bar, which
     * must not change size between its tabs. Without the compact size, the screen itself.
     */
    public android.content.Context fullSizeContext() {
        if (fullSize == null) return pageContext == null ? this : pageContext;
        // The screen's theme, overlays included, on the full-size resources. Only a TV's screen is compact.
        android.view.ContextThemeWrapper wrapper = new android.view.ContextThemeWrapper(this, AppTheme.televisionTheme(this));
        wrapper.applyOverrideConfiguration(fullSize);
        AppTheme.applyOverlays(this, wrapper.getTheme());
        return PluginSession.wrap(wrapper);
    }

    /** Use this context for launcher content, including adapters and fragment rows. */
    public final android.content.Context launcherContext() {
        return pageContext == null ? this : pageContext;
    }

    public static android.content.Context launcherContext(android.app.Activity activity) {
        return activity instanceof NightjarActivity ? ((NightjarActivity) activity).launcherContext() : activity;
    }

    /** What the screen was themed with; see {@link AppTheme#appearance}. */
    private String appearance;
    private boolean recreatingForTheme;
    private final SharedPreferences.OnSharedPreferenceChangeListener appearanceListener = (prefs, key) -> {
        // Android 11+ can report clear() as a null key when all settings are reset.
        if (AppTheme.affectsAppearance(key)) refreshAppearance();
    };

    @Override
    protected void onCreate(Bundle state) {
        appearance = AppTheme.appearance(this);
        AppTheme.apply(this);
        super.onCreate(state);
        created = true;
        InterfaceSounds.follow(getWindow());
        form = GlassForm.of(this);
        PluginSession.start(this);
        pluginRevision = PluginSession.revision();
        pendingPromptState = state;
    }

    @Override
    protected void onSaveInstanceState(Bundle outState) {
        super.onSaveInstanceState(outState);
        if (bluetoothControllerPrompt != null) bluetoothControllerPrompt.save(outState);
        if (usbControllerPrompt != null) usbControllerPrompt.save(outState);
    }

    /**
     * From Android 14 on the pages get Back here and never as a key. While it creates a page Android puts in its own Back,
     * which leaves the page, through a method that only its own dispatcher has.
     */
    @Override
    @RequiresApi(Build.VERSION_CODES.TIRAMISU)
    public OnBackInvokedDispatcher getOnBackInvokedDispatcher() {
        if (Build.VERSION.SDK_INT < Build.VERSION_CODES.UPSIDE_DOWN_CAKE || !created) return super.getOnBackInvokedDispatcher();
        if (backSounds == null) backSounds = new BackSounds(super.getOnBackInvokedDispatcher(), own -> InterfaceSounds.back(this, own));
        return backSounds;
    }

    private BackSounds backSounds;
    private boolean created;

    private int pluginRevision;
    private android.content.Context pageContext;
    private PluginTrial trial;
    private android.content.res.Configuration pageSize;

    /** Installed on Home below search, selection, wake and connection handlers. */
    protected final void installTrialBack() {
        if (!PluginSession.trial()) return;
        getOnBackPressedDispatcher().addCallback(this, new androidx.activity.OnBackPressedCallback(true) {
            @Override public void handleOnBackPressed() {
                if (trial != null && PluginSession.trial()) trial.back();
                else {
                    setEnabled(false);
                    getOnBackPressedDispatcher().onBackPressed();
                }
            }
        });
    }

    /** Only the views of launcher pages use the wrapper. Dialogs and setup receive this activity. */
    protected final void setLauncherContent(int layout) {
        pageContext = PluginSession.wrap(this);
        if (pageContext == this) {
            setContentView(layout);
        } else {
            android.view.ViewGroup root = findViewById(android.R.id.content);
            android.view.View page;
            try {
                page = getLayoutInflater().cloneInContext(pageContext).inflate(layout, root, false);
            } catch (android.view.InflateException | LinkageError failure) {
                android.util.Log.w("Plugins", "Cannot inflate plugin page", failure);
                pageContext = this;
                PluginSession.fail(this);
                pluginRevision = PluginSession.revision();
                setContentView(layout);
                return;
            }
            pageSize = new android.content.res.Configuration(getResources().getConfiguration());
            setContentView(page);
        }
    }

    @Override protected void onPostCreate(Bundle state) {
        super.onPostCreate(state);
        if (shellDestination != null && PluginSession.trial()) trial = new PluginTrial(this);
    }

    @Override public void onUserInteraction() {
        super.onUserInteraction();
        if (trial != null) PluginSession.event(this, "input", null);
    }

    public final boolean trialFocused() { return trial != null && trial.focused(); }

    void refreshPlugin() {
        if (pluginRevision != PluginSession.revision() && !recreatingForTheme && !recreatingForForm
                && !isDestroyed() && !isFinishing() && !(this instanceof OwnLookActivity)) {
            recreatingForTheme = true;
            recreate();
        }
    }

    /** What Android calls for a Back that nothing on the page took. */
    @Override
    public void finishAfterTransition() {
        super.finishAfterTransition();
        InterfaceSounds.closed(this);
    }

    /** The form this screen was laid out for. */
    private GlassForm form;

    /**
     * Rotating, split screen, folding or unfolding can move the window into another form: a shell page whose chrome
     * follows the form is laid out again for the new one. Saved state keeps focus and scroll.
     */
    @Override
    public void onConfigurationChanged(android.content.res.Configuration newConfig) {
        super.onConfigurationChanged(newConfig);
        formHandler.removeCallbacks(resize);
        if (pageSize != null && isInMultiWindowMode()) {
            // Keep the filled page under a moving divider. Rebuild once after the drag settles.
            formHandler.postDelayed(resize, 250);
        } else {
            followForm();
        }
    }

    /**
     * Whether this screen is laid out again when the form changes. Only the shell pages whose chrome depends on the
     * form say yes; every other screen survives a rotation as it is, with whatever it was doing.
     */
    protected boolean followsForm() {
        return false;
    }

    /** Pairing, a wake or an add runs on this screen: a new form waits until it is done (see {@link #followForm}). */
    protected boolean holdsForm() {
        return false;
    }

    /**
     * Lays the screen out again when it follows the form, the form changed and nothing on it holds the old one. A screen
     * that held it calls this when its work is done; a resume and the window's focus coming back ask again.
     */
    protected final void followForm() {
        // A new theme lays the screen out again anyway, for the form it then has.
        if (!followsForm() || form == null || recreatingForForm || recreatingForTheme || isFinishing() || isDestroyed()) return;
        GlassForm now = GlassForm.of(this);
        android.content.res.Configuration size = getResources().getConfiguration();
        boolean resized = pageSize != null && (pageSize.screenWidthDp != size.screenWidthDp
                || pageSize.screenHeightDp != size.screenHeightDp || pageSize.densityDpi != size.densityDpi
                || pageSize.orientation != size.orientation || pageSize.fontScale != size.fontScale
                || pageSize.getLayoutDirection() != size.getLayoutDirection());
        if ((!resized && now == form) || holdsForm()) return;
        form = now;
        recreatingForForm = true;
        recreate();
    }

    /**
     * {@link #followForm} once the call running now is done: work that ends can be followed at once by more (a wake moved
     * to another PC, an error dialog), and what holds the form is known only then.
     */
    protected final void followFormSoon() {
        formHandler.post(() -> {
            followForm();
            evaluatePrompts();
        });
    }

    private final android.os.Handler formHandler = new android.os.Handler(android.os.Looper.getMainLooper());
    private final Runnable resize = this::followForm;
    private boolean recreatingForForm;

    /** This screen is being laid out again for a new form: a subclass's own handling of the change has nothing left to do. */
    protected boolean recreatingForForm() {
        return recreatingForForm;
    }

    @Override
    protected void onStart() {
        super.onStart();
        PluginSession.start(this);
        PreferenceManager.getDefaultSharedPreferences(this).registerOnSharedPreferenceChangeListener(appearanceListener);
    }

    @Override
    protected void onResume() {
        super.onResume();
        PluginSession.resume(this);
        refreshPlugin();
        // Back on this screen: L1/R1 and L2/R2 may step again.
        shoulderStepping = false;
        resetTriggers();
        refreshAppearance();
        followForm();
        hideBarsOnForcedTelevision();
        if (!(this instanceof PairLinkActivity)) LinkGate.showWaiting(this);
        UpdateInstallReceiver.screenResumed(this);
        if (shellDestination != null) {
            if (rumblePermission == null) rumblePermission = new RumbleUsbPermission(this);
            rumblePermission.resume();
            if (bluetoothControllerPrompt == null) {
                bluetoothControllerPrompt = new BluetoothControllerPrompt(this,
                        () -> hasWindowFocus() && !hasBlockingOverlay() && !holdsForm()
                                && (usbControllerPrompt == null || !usbControllerPrompt.isShowing()),
                        () -> {
                            if (usbControllerPrompt != null) usbControllerPrompt.look();
                        });
                bluetoothControllerPrompt.restore(pendingPromptState);
            }
            bluetoothControllerPrompt.resume();
            if (usbControllerPrompt == null) {
                usbControllerPrompt = new UsbControllerPromptHost(this, false,
                        () -> hasWindowFocus() && !hasBlockingOverlay() && !holdsForm()
                                && (bluetoothControllerPrompt == null || !bluetoothControllerPrompt.isShowing()),
                        null,
                        null,
                        () -> {
                            if (bluetoothControllerPrompt != null) bluetoothControllerPrompt.evaluate();
                        });
                usbControllerPrompt.restore(pendingPromptState);
            }
            usbControllerPrompt.resume();
            pendingPromptState = null;
        }
    }

    /**
     * A TV has no system bars; the forced TV layout on a handheld fills the screen the same way. Back on Automatic or
     * Handheld the bars this hid return: the screen recreates itself in its own window, which kept them hidden.
     */
    private void hideBarsOnForcedTelevision() {
        if (AppTheme.forcedTelevision(this)) AppTheme.hideSystemBars(this);
        else AppTheme.showSystemBars(this);
    }

    @Override
    protected void onPause() {
        PluginSession.pause(this);
        UpdateInstallReceiver.screenPaused();
        if (rumblePermission != null) rumblePermission.pause();
        if (bluetoothControllerPrompt != null) bluetoothControllerPrompt.pause();
        if (usbControllerPrompt != null) usbControllerPrompt.pause();
        dpadEchoes.reset();
        resetTriggers();
        super.onPause();
    }

    @Override
    protected void onDestroy() {
        if (bluetoothControllerPrompt != null) bluetoothControllerPrompt.destroy();
        if (usbControllerPrompt != null) usbControllerPrompt.destroy();
        super.onDestroy();
    }

    @Override
    public void onRequestPermissionsResult(int requestCode, String[] permissions, int[] grantResults) {
        super.onRequestPermissionsResult(requestCode, permissions, grantResults);
        if (bluetoothControllerPrompt != null) {
            bluetoothControllerPrompt.onRequestPermissionsResult(requestCode, permissions, grantResults);
        }
    }

    @Override
    protected void onStop() {
        PreferenceManager.getDefaultSharedPreferences(this).unregisterOnSharedPreferenceChangeListener(appearanceListener);
        PluginSession.stop(this);
        super.onStop();
    }

    private final DpadEchoFilter dpadEchoes = new DpadEchoFilter();

    /** Asks for the USB access a controller's rumble needs, on the pages with the shell bar. */
    private RumbleUsbPermission rumblePermission;
    /** Asks once for Nearby devices when a Bluetooth controller connects outside a stream. */
    private BluetoothControllerPrompt bluetoothControllerPrompt;
    /** Asks once when a wired DualSense or Switch Pro is plugged in while its driver switch is off. */
    private UsbControllerPromptHost usbControllerPrompt;
    private Bundle pendingPromptState;

    @androidx.annotation.VisibleForTesting
    public BluetoothControllerPrompt bluetoothControllerPromptForTest() {
        return bluetoothControllerPrompt;
    }

    @androidx.annotation.VisibleForTesting
    public UsbControllerPromptHost usbControllerPromptForTest() {
        return usbControllerPrompt;
    }
    /** The shell bar's destination this screen belongs to, once {@link ShellBar#install} put the bar on it. */
    private ShellBar.Destination shellDestination;
    /** L1/R1 or L2/R2 has opened another destination and this screen has not come back since: a second press waits. */
    private boolean shoulderStepping;
    /** Coalesce window for controllers that report both digital L2/R2 and analog axis for the same pull. */
    private static final long TRIGGER_DEDUP_MS = 220L;
    /**
     * Cross-activity held-analog-trigger latch: set only when an analog trigger actually steps across a
     * {@link ShellBar#step} transition so the destination screen ignores the held trigger until released (<= 0.25f),
     * while a fresh first pull after launch or {@link #onResume()} steps immediately without needing a prior zero event.
     */
    private static final boolean[] HELD_AXIS_LATCH = new boolean[2];
    /** Set after a digital L2/R2 step so any delayed analog axis report from the same pull latches instead of double-stepping. */
    private static final boolean[] PENDING_AXIS_LATCH = new boolean[2];
    private static final long[] LAST_TRIGGER_STEP_MS = new long[2];
    /** Local per-screen digital key and analog axis state: one pull steps once. */
    private final boolean[] triggerKey = new boolean[2];
    private final boolean[] triggerAxis = new boolean[2];
    /** Active modal popover overlays that trap focus and suspend shoulder/trigger tab switching while open. */
    private int blockingOverlays;

    void setShellDestination(ShellBar.Destination destination) {
        boolean first = shellDestination == null;
        shellDestination = destination;
        // Games and Work switch on the page they are on: the pull that did it is still the same pull, also on its other channel.
        if (!first) return;
        shoulderStepping = false;
        resetTriggers();
    }

    final boolean hasBlockingOverlay() {
        return blockingOverlays != 0;
    }

    /** Marks a modal in-window popover (such as {@link GlassFilterPopover}) open or closed for tab-switch gating. */
    void setBlockingOverlay(boolean open) {
        blockingOverlays = Math.max(0, blockingOverlays + (open ? 1 : -1));
        if (!open && blockingOverlays == 0) {
            evaluatePrompts();
        }
    }

    private void evaluatePrompts() {
        if (bluetoothControllerPrompt != null) bluetoothControllerPrompt.evaluate();
        if (usbControllerPrompt != null) usbControllerPrompt.look();
    }

    /** Clears cross-activity trigger latch state (for tests). */
    public static void clearTriggerLatchForTest() {
        HELD_AXIS_LATCH[0] = HELD_AXIS_LATCH[1] = false;
        PENDING_AXIS_LATCH[0] = PENDING_AXIS_LATCH[1] = false;
        LAST_TRIGGER_STEP_MS[0] = LAST_TRIGGER_STEP_MS[1] = 0L;
    }

    private void resetTriggers() {
        triggerKey[0] = triggerKey[1] = false;
        triggerAxis[0] = HELD_AXIS_LATCH[0];
        triggerAxis[1] = HELD_AXIS_LATCH[1];
    }

    /** A pad that reports its D-pad as keys and as a hat must not move the focus twice. */
    @Override
    public boolean dispatchKeyEvent(android.view.KeyEvent event) {
        if (trial != null && trial.key(event)) return true;
        return dpadEchoes.drop(event) || shoulderStep(event) || super.dispatchKeyEvent(event);
    }

    /** Analog LT/RT triggers switch top-level main menu tabs with edge-trigger hysteresis (nightjar#330). */
    @Override
    public boolean dispatchGenericMotionEvent(android.view.MotionEvent event) {
        if (shellDestination != null && blockingOverlays == 0
                && !(getCurrentFocus() instanceof android.widget.EditText)
                && (event.getSource() & android.view.InputDevice.SOURCE_JOYSTICK) == android.view.InputDevice.SOURCE_JOYSTICK
                && event.getActionMasked() == android.view.MotionEvent.ACTION_MOVE) {
            stepTriggerAxis(0, Math.max(
                    event.getAxisValue(android.view.MotionEvent.AXIS_LTRIGGER),
                    event.getAxisValue(android.view.MotionEvent.AXIS_BRAKE)));
            stepTriggerAxis(1, Math.max(
                    event.getAxisValue(android.view.MotionEvent.AXIS_RTRIGGER),
                    event.getAxisValue(android.view.MotionEvent.AXIS_GAS)));
        }
        return super.dispatchGenericMotionEvent(event);
    }

    private void stepTriggerAxis(int side, float value) {
        if (value <= 0.25f) {
            HELD_AXIS_LATCH[side] = false;
            PENDING_AXIS_LATCH[side] = false;
            LAST_TRIGGER_STEP_MS[side] = 0L;
            if (triggerAxis[side]) {
                pullTrigger(side, false, false);
            }
        } else if (value >= 0.5f && !triggerAxis[side]) {
            long now = android.os.SystemClock.uptimeMillis();
            if (PENDING_AXIS_LATCH[side]
                    || (LAST_TRIGGER_STEP_MS[side] != 0L && now - LAST_TRIGGER_STEP_MS[side] < TRIGGER_DEDUP_MS)) {
                // Same physical pull already stepped via digital L2/R2: latch analog axis without double-stepping.
                triggerAxis[side] = true;
                HELD_AXIS_LATCH[side] = true;
                PENDING_AXIS_LATCH[side] = false;
                return;
            }
            pullTrigger(side, false, true);
        }
    }

    private void pullTrigger(int side, boolean fromKey, boolean pressed) {
        boolean was = triggerKey[side] || triggerAxis[side] || HELD_AXIS_LATCH[side];
        if (fromKey) triggerKey[side] = pressed;
        else triggerAxis[side] = pressed;
        if (!pressed) {
            HELD_AXIS_LATCH[side] = false;
            PENDING_AXIS_LATCH[side] = false;
            LAST_TRIGGER_STEP_MS[side] = 0L;
            return;
        }
        long now = android.os.SystemClock.uptimeMillis();
        if (fromKey && LAST_TRIGGER_STEP_MS[side] != 0L && now - LAST_TRIGGER_STEP_MS[side] < TRIGGER_DEDUP_MS) {
            return;
        }
        if (!was && !shoulderStepping && shellDestination != null && blockingOverlays == 0) {
            boolean stepped = ShellBar.step(this, shellDestination, side == 1);
            shoulderStepping = stepped;
            if (stepped) {
                LAST_TRIGGER_STEP_MS[side] = now;
                if (fromKey) PENDING_AXIS_LATCH[side] = true;
                else HELD_AXIS_LATCH[side] = true;
            }
        }
    }

    /**
     * L1/R1 (LB/RB) and L2/R2 (LT/RT, nightjar#330) switch to the shell bar's destination left or right of this one,
     * wrapping at the ends. A dialog or open filter popover blocks switching; a text field keeps keys.
     */
    private boolean shoulderStep(android.view.KeyEvent event) {
        if (shellDestination == null || blockingOverlays > 0 || getCurrentFocus() instanceof android.widget.EditText) {
            return false;
        }
        int code = event.getKeyCode();
        if (code == android.view.KeyEvent.KEYCODE_BUTTON_L1 || code == android.view.KeyEvent.KEYCODE_BUTTON_R1) {
            // A quick second press lands before the opened screen takes the keys; it would open the same tab again.
            if (event.getAction() == android.view.KeyEvent.ACTION_DOWN && event.getRepeatCount() == 0 && !shoulderStepping) {
                shoulderStepping = ShellBar.step(this, shellDestination, code == android.view.KeyEvent.KEYCODE_BUTTON_R1);
            }
            return true;
        }
        if (code == android.view.KeyEvent.KEYCODE_BUTTON_L2 || code == android.view.KeyEvent.KEYCODE_BUTTON_R2) {
            int side = code == android.view.KeyEvent.KEYCODE_BUTTON_R2 ? 1 : 0;
            if (event.getAction() == android.view.KeyEvent.ACTION_DOWN && event.getRepeatCount() == 0) {
                pullTrigger(side, true, true);
            } else if (event.getAction() == android.view.KeyEvent.ACTION_UP) {
                pullTrigger(side, true, false);
            }
            return true;
        }
        return false;
    }

    /** Releases that arrive while another window has focus never reach this one. */
    @Override
    public void onWindowFocusChanged(boolean hasFocus) {
        if (bluetoothControllerPrompt != null) {
            bluetoothControllerPrompt.onWindowFocusChanged(hasFocus);
        }
        if (!hasFocus) {
            dpadEchoes.reset();
            resetTriggers();
        } else {
            hideBarsOnForcedTelevision();
        }
        super.onWindowFocusChanged(hasFocus);
        // A pairing's dialogs closed: a form change it held can go ahead now.
        if (hasFocus) {
            followForm();
            evaluatePrompts();
        }
    }

    private void refreshAppearance() {
        if (!recreatingForTheme && !isFinishing() && !isDestroyed() &&
                !AppTheme.appearance(this).equals(appearance)) {
            recreatingForTheme = true;
            recreate();
        }
    }
}

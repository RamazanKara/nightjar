package com.limelight.binding.input.pad;

import android.content.Context;
import android.content.SharedPreferences;
import android.content.res.Configuration;
import android.graphics.Rect;
import android.os.Build;
import android.os.Handler;
import android.os.Looper;
import android.os.SystemClock;
import android.view.Gravity;
import android.view.View;
import android.widget.FrameLayout;

import androidx.core.view.ViewCompat;

import com.limelight.R;
import com.limelight.binding.input.ControllerHandler;
import com.limelight.binding.input.HeldInputState;
import com.limelight.binding.input.LayoutGamepad;
import com.limelight.binding.input.touch.PointerAcceleration;
import com.limelight.preferences.PreferenceConfiguration;
import com.limelight.ui.AdaptiveLayout;

import java.util.ArrayList;
import java.util.Collections;
import java.util.EnumMap;
import java.util.List;
import java.util.Map;
import java.util.Objects;
import java.util.function.BooleanSupplier;

/**
 * The modern on-screen controller: analog sticks that float or stay put, a D-pad, the face cluster,
 * shoulders, triggers, stick clicks and View, Menu and Home, a WASD stick and a pointer touchpad the layout
 * editor can add, the face buttons and the D-pad's directions as separate controls when the editor splits them,
 * and Xbox, PlayStation or Nintendo glyphs. Controls are separate views in the stream's frame
 * so touches between them reach the stream. Its input is the on-screen gamepad, the same report the classic
 * controller sends (the WASD stick sends keys, the pointer touchpad mouse input), and its layout is kept per
 * orientation for all games, for one game or for one physical controller, which brings its own layout while it is
 * connected ({@link PadControllerLayouts}). With the Steam Controller controls setting it adds that
 * controller's trackpads, back buttons and grip touch — a tap on a trackpad clicks the pad — sent as
 * the classic controller sends them.
 */
public final class ModernController {
    static final String PREFS = "osc_modern";
    /** The classic controller's resends: some hosts drop a report that follows another closely. */
    private static final long RESEND_INTERVAL_MS = 25L;
    private static final int RESEND_COUNT = 3;

    private final Context context;
    private final FrameLayout frame;
    private final float belowMm;
    private final PreferenceConfiguration prefs;
    private final String gameKey;
    /** The game's names, {@link #gameKey} first: what is taken away under one must not come back under the other. */
    private final List<String> gameNames;
    private final SharedPreferences store;
    private final LayoutGamepad gamepad;
    private final PadHeldInputs heldInputs;
    /** The WASD stick's keys, Windows virtual-key codes through the sink's {@code key}. */
    private final WasdKeys.Keys keys;
    private final PadPainter painter;
    private final PadCustomOverlay overlay;
    private final AdaptiveLayout.SafeInsetsListener safeInsetsListener = this::setSafeInsets;
    private final Handler handler = new Handler(Looper.getMainLooper());
    private final Map<PadLayout.Control, PadControlView> views = new EnumMap<>(PadLayout.Control.class);
    private final Runnable resend;
    private boolean resendScheduled;
    private long lastChangedUptimeMs;
    private int resendsSentForChange;
    private final View.OnLayoutChangeListener resize;
    private PadLayout layout;
    private boolean perGame, shown = true, landscape;
    /** What a short-lived card covers of the window, or null. */
    private Rect aside;
    private int lastPadL, lastPadT, lastPadR, lastPadB;
    private PadEditor editor;
    private final float[] box = new float[4];
    private TouchSink touchSink;
    private PointerSink pointerSink;
    /** The connected external controllers, {model, name} pairs in the order they connected. */
    private List<String[]> controllers = Collections.emptyList();
    /** The controller whose own layout shows, or null while the layout for this game or all games shows. */
    private String controllerModel;
    /** Whether {@link #controllerModel}'s active layout is scoped to {@link #gameKey} (nightjar#282). */
    private boolean controllerPerGame;
    /** The controller the open editor's Only with switch saves for, or null when none is connected. */
    private String editTarget;
    private String editTargetName;
    /** Transient runtime named preset override (set by SWITCH_LAYOUT or quick switch; never persisted). */
    private String transientPresetId;
    /** Previous transient preset id for {@code toggleBack} round-trips (null returns to base layout). */
    private String previousTransientPresetId;

    /** Where the Steam Controller trackpads' touches go: touchpad 0 of the on-screen controls' pad. */
    public interface TouchSink {
        void touch(byte eventType, int pointerId, float x, float y, float pressure);
    }

    /** Where the pointer touchpad's mouse output goes; without one it sends nothing. */
    public interface PointerSink {
        /** Relative pointer movement in pixels. */
        void move(int dx, int dy);
        /** Camera counts always go to the PC as relative movement. */
        void aim(int dx, int dy);
        /** The old layout's per-axis gain before rounding, fixed on first use. */
        default float legacyAimGain(boolean horizontal) { return 1; }
        /** A mouse button from {@link com.limelight.nvstream.input.MouseButtonPacket}. */
        void button(int button, boolean down);
        /** Scroll in high-resolution units, 120 to a notch; either may be zero. */
        void scroll(int vertical, int horizontal);
    }

    /**
     * @param gameKey {@link com.limelight.binding.input.TouchLayout#profileKey} of the game, or null when
     *                the stream has none; then only the layout for all games exists.
     */
    public ModernController(Context context, FrameLayout frame, HeldInputState.Sink sink,
                            PreferenceConfiguration prefs, String gameKey) {
        this(context, frame, sink, prefs, gameKey, null);
    }

    /** @param otherGameKey the name another way to start this game saves under, or null */
    public ModernController(Context context, FrameLayout frame, HeldInputState.Sink sink,
                            PreferenceConfiguration prefs, String gameKey, String otherGameKey) {
        this(context, frame, sink, prefs, gameKey, otherGameKey, 0);
    }

    public ModernController(Context context, FrameLayout frame, HeldInputState.Sink sink,
                            PreferenceConfiguration prefs, String gameKey, String otherGameKey, float belowMm) {
        this.belowMm = belowMm;
        this.context = context;
        this.frame = frame;
        this.prefs = prefs;
        this.gameKey = gameKey == null || gameKey.isEmpty() ? null : gameKey;
        List<String> names = new ArrayList<>();
        if (this.gameKey != null) names.add(this.gameKey);
        if (this.gameKey != null && otherGameKey != null) names.add(otherGameKey);
        this.gameNames = names;
        this.store = context.getSharedPreferences(PREFS, Context.MODE_PRIVATE);
        this.gamepad = new LayoutGamepad(sink,
                PadLayout.Control.values().length + 48);
        this.heldInputs = new PadHeldInputs(sink);
        this.keys = heldInputs.asWasdKeys();
        this.painter = new PadPainter(context);
        this.overlay = new PadCustomOverlay(context, frame, painter.skin, heldInputs, gamepad, this::changed, views);
        this.overlay.setLayoutSwitchListener(this::switchToPreset);
        this.landscape = landscape();
        resend = new Runnable() {
            @Override
            public void run() {
                resendScheduled = false;
                long now = SystemClock.uptimeMillis();
                long elapsed = now - lastChangedUptimeMs;
                if (elapsed < RESEND_INTERVAL_MS) {
                    resendScheduled = true;
                    handler.postDelayed(this, RESEND_INTERVAL_MS - elapsed);
                    return;
                }
                gamepad.resend();
                resendsSentForChange++;
                if (resendsSentForChange < RESEND_COUNT) {
                    resendScheduled = true;
                    handler.postDelayed(this, RESEND_INTERVAL_MS);
                }
            }
        };
        resize = (v, l, t, r, b, ol, ot, or, ob) -> {
            if (r - l != or - ol || b - t != ob - ot
                    || frame.getPaddingLeft() != lastPadL || frame.getPaddingTop() != lastPadT
                    || frame.getPaddingRight() != lastPadR || frame.getPaddingBottom() != lastPadB) {
                place();
            }
        };
        ClassicLayoutMigration.carryOverOnce(context, store, prefs.flipFaceButtons);
        load();
    }

    private boolean landscape() {
        return context.getResources().getConfiguration().orientation == Configuration.ORIENTATION_LANDSCAPE;
    }

    private void load() {
        if (belowMm > 0) {
            layout = PadLayout.parse(store.getString(PadLayoutKeys.below(landscape), null));
            layout.belowPicture(belowMm);
            return;
        }
        loadLayout();
        // Buttons and zones can fall back to the other orientation. Sensor opt-in cannot.
        if (PadGyroConfig.owner(layout) == null) return;
        String preset = activePresetId();
        String key = preset != null ? PadNamedPresets.layoutKey(preset, landscape)
                : controllerModel != null ? PadControllerLayouts.key(landscape, controllerModel, perGame ? gameKey : null)
                : PadLayoutKeys.key(landscape, perGame ? gameKey : null);
        if (!store.contains(key)) PadGyroConfig.select(layout, null, null);
    }

    private void loadLayout() {
        // 1. Transient runtime preset override (SWITCH_LAYOUT or quick switcher; cleared on exit).
        if (transientPresetId != null) {
            String presetText = PadNamedPresets.read(store, transientPresetId, landscape);
            if (presetText != null) {
                controllerModel = chooseController();
                controllerPerGame = false;
                perGame = false;
                layout = PadLayout.parse(presetText);
                painter.setGlyph(layout.glyph());
                painter.setFacesSwapped(layout.facesSwapped());
                return;
            }
            transientPresetId = null;
            previousTransientPresetId = null;
        }
        // 2. Connected physical controller layout (per-game explicit -> per-game named preset -> controller all-games).
        controllerModel = chooseController();
        controllerPerGame = false;
        if (controllerModel != null) {
            String text = gameKey != null
                    ? PadControllerLayouts.readForGame(store, landscape, controllerModel, gameKey) : null;
            if (text != null) {
                perGame = true;
                controllerPerGame = true;
            } else {
                String padPresetId = gameKey != null
                        ? PadNamedPresets.boundPresetForGameController(store, gameKey, controllerModel) : null;
                if (padPresetId != null) {
                    text = PadNamedPresets.read(store, padPresetId, landscape);
                    perGame = text != null;
                    controllerPerGame = text != null;
                }
                if (text == null) {
                    perGame = false;
                    text = PadControllerLayouts.read(store, landscape, controllerModel);
                }
            }
            layout = PadLayout.parse(text);
            painter.setGlyph(layout.glyph());
            painter.setFacesSwapped(layout.facesSwapped());
            return;
        }
        // 3. Per-game bound named preset or explicit per-game layout.
        String text = null;
        perGame = false;
        if (gameKey != null) {
            String boundPresetId = PadNamedPresets.boundPresetForGame(store, gameKey);
            if (boundPresetId != null) {
                text = PadNamedPresets.read(store, boundPresetId, landscape);
                perGame = text != null;
            }
            if (text == null) {
                text = store.getString(PadLayoutKeys.key(landscape, gameKey), null);
                perGame = text != null;
            }
            if (text == null) {
                text = store.getString(PadLayoutKeys.legacyKey(gameKey), null);
                perGame = text != null;
            }
        }
        // 4. Shared all-games layout.
        if (text == null) text = store.getString(PadLayoutKeys.key(landscape, null), null);
        if (text == null) text = store.getString(PadLayoutKeys.legacyKey(null), null);
        layout = PadLayout.parse(text);
        painter.setGlyph(layout.glyph());
        painter.setFacesSwapped(layout.facesSwapped());
    }

    private String chooseController() {
        return chooseController(store, controllers, gameKey);
    }

    private static String chooseController(SharedPreferences store, List<String[]> connected, String gameKey) {
        List<String> models = new ArrayList<>(connected.size());
        for (String[] pair : connected) models.add(pair[0]);
        return PadControllerLayouts.choose(models, model -> PadControllerLayouts.hasAny(store, model, gameKey)
                || PadNamedPresets.boundPresetForGameController(store, gameKey, model) != null);
    }

    /**
     * Whether one of the connected controllers brings a layout of its own (for all games or for {@code gameKey}):
     * the player saved it to use touch with that controller, so a connected controller does not hide the controls then.
     */
    public static boolean controllerBringsLayout(Context context, List<String[]> connected) {
        return controllerBringsLayout(context, connected, null);
    }

    public static boolean controllerBringsLayout(Context context, List<String[]> connected, String gameKey) {
        if (connected == null || connected.isEmpty()) return false;
        return chooseController(context.getSharedPreferences(PREFS, Context.MODE_PRIVATE), connected, gameKey) != null;
    }

    /**
     * The connected controllers changed: shows the layout saved for the last one to connect that has one, or the
     * layout for this game or all games when none has, as before. An open editor keeps its draft; Done saves where
     * its switches say and the layout to show is chosen then.
     */
    public void setControllers(List<String[]> connected) {
        controllers = connected == null ? Collections.emptyList() : new ArrayList<>(connected);
        if (belowMm > 0 || editor != null || Objects.equals(controllerModel, chooseController())) return;
        releaseInput();
        load();
        overlay.sync(layout, shown, editor != null, opacity());
        applyAppearance();
        place();
        if (onLayoutChanged != null) onLayoutChanged.run();
    }

    /** The name a connected controller model shows under, or the model itself. */
    private String controllerName(String model) {
        for (String[] pair : controllers) if (pair[0].equals(model)) return pair[1];
        return model;
    }

    /** Sends the Steam Controller trackpads' touches here; without a sink they send nothing. */
    public void setTouchSink(TouchSink sink) {
        touchSink = sink;
    }

    private void touch(byte eventType, int pointerId, float x, float y, float pressure) {
        if (touchSink != null) touchSink.touch(eventType, pointerId, x, y, pressure);
    }

    /** Sends the pointer touchpad's mouse output here; without a sink it sends nothing. */
    public void setPointerSink(PointerSink sink) {
        pointerSink = sink;
        for (PadControlView view : views.values()) view.setPointerSink(sink);
        overlay.setPointerSink(sink);
    }

    /** Supply the stream's sensor owner and live input gate before the first layout refresh. */
    public void setGyroInput(ControllerHandler handler, BooleanSupplier playing) {
        overlay.controller = handler;
        overlay.playing = playing;
    }

    public void refreshGyro() {
        if (overlay.gyro != null) overlay.gyro.setVisible(shown && editor == null);
    }

    /** Repositions custom buttons and edge-to-edge touch zones when Safe Fit or cutout padding flips. */
    public void setSafeInsets(int left, int top, int right, int bottom) {
        if (belowMm > 0) return;
        if (overlay.setSafeInsets(left, top, right, bottom)) {
            place();
        }
    }

    /** Whether the settings keep this control off whatever the layout says. */
    boolean forcedHidden(PadLayout.Control control) {
        // As on the classic controller, the Steam Controller controls follow their own setting alone.
        if (control.steam) return !prefs.oscSteamControls;
        if (prefs.onlyL3R3) return control != PadLayout.Control.L3 && control != PadLayout.Control.R3;
        return (control == PadLayout.Control.HOME && !prefs.showGuideButton) ||
                (control == PadLayout.Control.TOUCHPAD && !prefs.showTouchpadButton);
    }

    boolean shows(PadLayout layout, PadLayout.Control control) {
        return !forcedHidden(control) && layout.shown(control);
    }

    /** Builds the controls again from the saved layout and the settings. */
    public void refreshLayout() {
        releaseInput();
        removeElements();
        load();
        painter.setGlyph(layout.glyph());
        painter.setFacesSwapped(layout.facesSwapped());
        // The acceleration curve and the Trackpad speed reach the pointer touchpad's motion model, here and in
        // applyAppearance; the speed sets how far Camera mode turns, PointerMove applies it to the pointer.
        String curve = prefs.trackpadAcceleration ? prefs.trackpadAccelerationCurve : PointerAcceleration.LINEAR;
        overlay.setDefaultStickAimConfig(curve, prefs.trackpadSpeed);
        for (PadLayout.Control control : PadLayout.Control.values()) {
            if (forcedHidden(control)) continue;
            PadControlView view = new PadControlView(context, control, painter, gamepad, this::changed, keys);
            view.configureStick(prefs.oscFloatingSticks, prefs.oscStickDeadzone / 100f);
            view.setHaptics(prefs.vibrateOsc);
            view.setHapticStyle(layout.spec(control).haptic);
            view.setDragAim(layout.spec(control).dragAim);
            view.setAimForwarder(overlay.aimForwarder(),
                    PadCustomOverlay.CONTROL_TOKEN_BASE + control.ordinal(),
                    () -> overlay.prepareButtonAim(true));
            view.setStickTouch(prefs.oscSteamControls);
            view.setTouchSink(this::touch);
            view.setPointerSink(pointerSink);
            view.setAreas(this::nearestArea);
            if (control == PadLayout.Control.POINTER_PAD) {
                view.configurePointer(layout.pointerMode() == PadLayout.PointerMode.CAMERA, curve, prefs.trackpadSpeed);
            }
            views.put(control, view);
        }
        // Each control's glow under every control, so one never covers a neighbour's glyph; then the controls.
        for (PadControlView view : views.values()) {
            frame.addView(view.haloLayer(), new FrameLayout.LayoutParams(0, 0, Gravity.TOP | Gravity.START));
        }
        for (PadControlView view : views.values()) {
            frame.addView(view, new FrameLayout.LayoutParams(0, 0, Gravity.TOP | Gravity.START));
        }
        // A split cluster's members slide into each other: a finger that lands on one holds whichever it is over.
        for (PadLayout.Control cluster : new PadLayout.Control[] {PadLayout.Control.FACE, PadLayout.Control.DPAD}) {
            PadLayout.Control[] members = PadLayout.members(cluster);
            PadControlView[] group = new PadControlView[members.length];
            for (int i = 0; i < members.length; i++) group[i] = views.get(members[i]);
            new PadControlView.Group(group);
        }
        // The sticks' knobs above every control, so a knob pushed past its base covers a neighbour.
        for (PadControlView view : views.values()) {
            View knob = view.knobLayer();
            if (knob != null) frame.addView(knob, new FrameLayout.LayoutParams(0, 0, Gravity.TOP | Gravity.START));
        }
        overlay.setHaptics(prefs.vibrateOsc);
        overlay.setPointerSink(pointerSink);
        overlay.sync(layout, shown, editor != null, opacity());
        applyPassiveFrameRateCategory();
        frame.setTag(R.id.pad_safe_insets_observer, safeInsetsListener);
        frame.addOnLayoutChangeListener(resize);
        place();
    }

    /** Puts every control where the layout says on the frame's current size. */
    void place() {
        int padL = frame.getPaddingLeft(), padT = frame.getPaddingTop();
        int padR = frame.getPaddingRight(), padB = frame.getPaddingBottom();
        lastPadL = padL;
        lastPadT = padT;
        lastPadR = padR;
        lastPadB = padB;
        int width = Math.max(0, frame.getWidth() - padL - padR);
        int height = Math.max(0, frame.getHeight() - padT - padB);
        float density = context.getResources().getDisplayMetrics().density;
        for (Map.Entry<PadLayout.Control, PadControlView> entry : views.entrySet()) {
            PadLayout.Control control = entry.getKey();
            PadControlView view = entry.getValue();
            boolean visible = shown && editor == null && shows(layout, control) && !covered(control, width, height, density);
            if (!visible) view.release();
            view.setVisibility(visible ? View.VISIBLE : View.GONE);
            float reach = layout.spec(control).reach;
            View area = view.reachLayer();
            boolean reaching = visible && reach > PadLayout.MIN_REACH;
            // A touch area past the box (#172) joins the frame only once the layout grows one, under the controls'
            // glows and so under every control; at the default the frame holds what it always held.
            int under = frame.indexOfChild(view.haloLayer());
            if (reaching && area.getParent() == null && under >= 0) {
                if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.VANILLA_ICE_CREAM) {
                    area.setRequestedFrameRate(View.REQUESTED_FRAME_RATE_CATEGORY_NO_PREFERENCE);
                }
                frame.addView(area, under, new FrameLayout.LayoutParams(0, 0, Gravity.TOP | Gravity.START));
            }
            area.setVisibility(reaching ? View.VISIBLE : View.GONE);
            if (width == 0 || height == 0) continue;
            layout.bounds(control, width, height, density, box);
            FrameLayout.LayoutParams params = (FrameLayout.LayoutParams) view.getLayoutParams();
            params.width = Math.round(box[2]);
            params.height = Math.round(box[3]);
            params.leftMargin = Math.round(box[0]);
            params.topMargin = Math.round(box[1]);
            view.setLayoutParams(params);
            // Its glow's view: the box grown by the glow's reach on every side.
            around(view.haloLayer(), params, view.haloReach());
            // Its touch area: the box grown to the reach, centred on it.
            if (area.getVisibility() == View.VISIBLE) {
                FrameLayout.LayoutParams grown = (FrameLayout.LayoutParams) area.getLayoutParams();
                grown.width = Math.round(params.width * reach);
                grown.height = Math.round(params.height * reach);
                grown.leftMargin = params.leftMargin - (grown.width - params.width) / 2;
                grown.topMargin = params.topMargin - (grown.height - params.height) / 2;
                area.setLayoutParams(grown);
            }
            View knob = view.knobLayer();
            if (knob != null) {
                // The control's box grown by the knob's overhang on every side; the control keeps the box.
                around(knob, params, view.knobOverhang(params.width, params.height));
            }
            view.setRestingAlpha(opacity() * layout.spec(control).opacity / 100f);
        }
        overlay.place(shown, editor != null, opacity());
        updateGestureExclusion(padL, padT, width, height, density);
    }

    /**
     * Excludes edge-adjacent controls from Android 10+ back-gesture swipes, capping each vertical
     * edge at Android's 200 dp per-edge budget.
     */
    private void updateGestureExclusion(int padL, int padT, int contentW, int contentH, float density) {
        if (Build.VERSION.SDK_INT < Build.VERSION_CODES.Q) return;
        if (!shown || editor != null || contentW <= 0 || contentH <= 0) {
            ViewCompat.setSystemGestureExclusionRects(frame, Collections.emptyList());
            return;
        }
        int frameW = frame.getWidth();
        int frameH = frame.getHeight();
        int edgeZone = Math.round(32 * density);
        int maxEdgeBudget = Math.round(200 * density);
        List<Rect> leftRects = new ArrayList<>();
        List<Rect> rightRects = new ArrayList<>();
        for (PadControlView view : views.values()) {
            if (view.getVisibility() != View.VISIBLE) continue;
            FrameLayout.LayoutParams lp = (FrameLayout.LayoutParams) view.getLayoutParams();
            int left = padL + lp.leftMargin;
            int top = Math.max(0, padT + lp.topMargin);
            int right = left + lp.width;
            int bottom = Math.min(frameH, top + lp.height);
            if (bottom <= top) continue;
            if (left <= padL + edgeZone) {
                leftRects.add(new Rect(0, top, Math.min(frameW, Math.max(right, padL + edgeZone)), bottom));
            }
            if (right >= padL + contentW - edgeZone) {
                rightRects.add(new Rect(Math.max(0, Math.min(left, frameW - edgeZone)), top, frameW, bottom));
            }
        }
        for (PadCustomButton btn : layout.customButtons()) {
            btn.bounds(contentW, contentH, density, box);
            int left = padL + Math.round(box[0]);
            int top = Math.max(0, padT + Math.round(box[1]));
            int right = left + Math.round(box[2]);
            int bottom = Math.min(frameH, top + Math.round(box[3]));
            if (bottom <= top) continue;
            if (left <= padL + edgeZone) {
                leftRects.add(new Rect(0, top, Math.min(frameW, Math.max(right, padL + edgeZone)), bottom));
            }
            if (right >= padL + contentW - edgeZone) {
                rightRects.add(new Rect(Math.max(0, Math.min(left, frameW - edgeZone)), top, frameW, bottom));
            }
        }
        List<Rect> combined = new ArrayList<>();
        addCappedEdgeRects(leftRects, maxEdgeBudget, combined);
        addCappedEdgeRects(rightRects, maxEdgeBudget, combined);
        ViewCompat.setSystemGestureExclusionRects(frame, combined);
    }

    private static void addCappedEdgeRects(List<Rect> edgeRects, int budgetPx, List<Rect> out) {
        if (edgeRects.isEmpty() || budgetPx <= 0) return;
        edgeRects.sort((a, b) -> Integer.compare(a.top, b.top));
        int used = 0;
        for (Rect r : edgeRects) {
            if (used >= budgetPx) break;
            int remaining = budgetPx - used;
            int h = r.height();
            if (h <= remaining) {
                out.add(r);
                used += h;
            } else {
                out.add(new Rect(r.left, r.top, r.right, r.top + remaining));
                used = budgetPx;
            }
        }
    }

    /**
     * The control a finger at the frame's point ({@code x}, {@code y}) works when it lands in {@code owner}'s touch
     * area (#172): the shown control with the nearest box among those whose area holds the point, {@code owner} on a
     * tie, so overlapping areas split between their controls instead of the topmost taking all.
     */
    private PadControlView nearestArea(PadControlView owner, float x, float y) {
        PadControlView best = owner;
        float bestDistance = distance(owner, x, y);
        for (PadControlView view : views.values()) {
            View area = view.reachLayer();
            if (view == owner || view.getVisibility() != View.VISIBLE || area.getVisibility() != View.VISIBLE
                    || area.getParent() == null || x < area.getLeft() || x >= area.getRight() || y < area.getTop()
                    || y >= area.getBottom()) continue;
            float distance = distance(view, x, y);
            if (distance < bestDistance) {
                best = view;
                bestDistance = distance;
            }
        }
        return best;
    }

    /** The squared distance from the frame's point to a view's box, 0 inside it. */
    private static float distance(View box, float x, float y) {
        float dx = Math.max(0, Math.max(box.getLeft() - x, x - box.getRight()));
        float dy = Math.max(0, Math.max(box.getTop() - y, y - box.getBottom()));
        return dx * dx + dy * dy;
    }

    /** Lays {@code layer} out as the box of {@code control} grown by {@code reach} pixels on every side. */
    private static void around(View layer, FrameLayout.LayoutParams control, int reach) {
        FrameLayout.LayoutParams params = (FrameLayout.LayoutParams) layer.getLayoutParams();
        params.width = control.width + 2 * reach;
        params.height = control.height + 2 * reach;
        params.leftMargin = control.leftMargin - reach;
        params.topMargin = control.topMargin - reach;
        layer.setLayoutParams(params);
    }

    private void changed() {
        lastChangedUptimeMs = SystemClock.uptimeMillis();
        resendsSentForChange = 0;
        if (!resendScheduled) {
            resendScheduled = true;
            handler.postDelayed(resend, RESEND_INTERVAL_MS);
        }
    }

    private float opacity() {
        return belowMm > 0 ? 1f : prefs.oscOpacity / 100f;
    }

    public void show() {
        shown = true;
        place();
        // What sits below the top row (the microphone button) follows the controls back, as when they hide.
        if (onLayoutChanged != null) onLayoutChanged.run();
    }

    public void hide() {
        shown = false;
        releaseInput();
        place();
    }

    /**
     * The window turned: loads this orientation's own layout. An editor's unsaved draft is left alone, since its
     * Done writes to the orientation the stream is in when it closes.
     */
    public void onOrientationChanged() {
        boolean now = landscape();
        if (now == landscape) return;
        landscape = now;
        // An open editor keeps its draft; Done saves it to the orientation the stream is in when it closes.
        if (editor != null) return;
        releaseInput();
        load();
        overlay.sync(layout, shown, editor != null, opacity());
        applyAppearance();
        place();
        if (onLayoutChanged != null) onLayoutChanged.run();
    }

    /** Redraws the controls after the glyphs or the pointer touchpad's mode changed. */
    private void applyAppearance() {
        painter.setGlyph(layout.glyph());
        painter.setFacesSwapped(layout.facesSwapped());
        String curve = prefs.trackpadAcceleration ? prefs.trackpadAccelerationCurve : PointerAcceleration.LINEAR;
        overlay.setDefaultStickAimConfig(curve, prefs.trackpadSpeed);
        for (Map.Entry<PadLayout.Control, PadControlView> entry : views.entrySet()) {
            PadControlView view = entry.getValue();
            PadLayout.Spec spec = layout.spec(entry.getKey());
            view.setHapticStyle(spec.haptic);
            view.setDragAim(spec.dragAim);
            if (entry.getKey() == PadLayout.Control.POINTER_PAD) {
                view.configurePointer(layout.pointerMode() == PadLayout.PointerMode.CAMERA, curve, prefs.trackpadSpeed);
            }
            view.invalidate();
        }
    }

    public void releaseInput() {
        // Neutralize the combined report before individual controls (including gyro) let go.
        gamepad.releaseAll();
        for (PadControlView view : views.values()) view.release();
        overlay.releaseInput();
        handler.removeCallbacks(resend);
        resendScheduled = false;
        resendsSentForChange = 0;
        heldInputs.releaseAll();
    }

    public void removeElements() {
        frame.removeOnLayoutChangeListener(resize);
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.Q) {
            ViewCompat.setSystemGestureExclusionRects(frame, Collections.emptyList());
        }
        if (frame.getTag(R.id.pad_safe_insets_observer) == safeInsetsListener) {
            frame.setTag(R.id.pad_safe_insets_observer, null);
        }
        overlay.removeViews();
        for (PadControlView view : views.values()) {
            frame.removeView(view);
            frame.removeView(view.haloLayer());
            frame.removeView(view.reachLayer());
            if (view.knobLayer() != null) frame.removeView(view.knobLayer());
        }
        views.clear();
    }

    /** Removes the controls and any open editor for good, clearing any transient runtime preset override. */
    public void destroy() {
        transientPresetId = null;
        previousTransientPresetId = null;
        if (editor != null) finishEditing(false);
        releaseInput();
        removeElements();
    }

    /**
     * Switches to a named preset transiently for the remainder of this session (or toggles back to
     * the previous layout when {@code toggleBack} is true and already on {@code targetPresetId}).
     * Unconditionally releases all held keys, mouse buttons, sticks, and zones before swapping views.
     */
    public boolean switchToPreset(String targetPresetId, boolean toggleBack) {
        if (belowMm > 0) return false;
        String cleanId = PadNamedPresets.sanitizeId(targetPresetId);
        if (cleanId.isEmpty()) return false;
        if (toggleBack && cleanId.equals(transientPresetId)) {
            String restore = previousTransientPresetId;
            previousTransientPresetId = null;
            transientPresetId = restore != null && PadNamedPresets.exists(store, restore) ? restore : null;
        } else {
            if (!PadNamedPresets.exists(store, cleanId)) return false;
            if (!cleanId.equals(transientPresetId)) {
                previousTransientPresetId = transientPresetId;
                transientPresetId = cleanId;
            }
        }
        releaseInput();
        load();
        overlay.sync(layout, shown, editor != null, opacity());
        applyAppearance();
        place();
        if (onLayoutChanged != null) onLayoutChanged.run();
        return true;
    }

    /** Clears any transient runtime preset override and reloads the persisted game/controller/shared layout. */
    public void clearTransientPreset() {
        if (transientPresetId == null && previousTransientPresetId == null) return;
        transientPresetId = null;
        previousTransientPresetId = null;
        releaseInput();
        load();
        overlay.sync(layout, shown, editor != null, opacity());
        applyAppearance();
        place();
        if (onLayoutChanged != null) onLayoutChanged.run();
    }

    /** Returns the currently active transient or per-game bound named preset id, or null. */
    public String activePresetId() {
        if (transientPresetId != null && PadNamedPresets.exists(store, transientPresetId)) {
            return transientPresetId;
        }
        if (controllerModel != null && gameKey != null) {
            String padPreset = PadNamedPresets.boundPresetForGameController(store, gameKey, controllerModel);
            if (padPreset != null && PadControllerLayouts.readForGame(store, landscape, controllerModel, gameKey) == null) {
                return padPreset;
            }
        }
        if (controllerModel == null && gameKey != null) {
            return PadNamedPresets.boundPresetForGame(store, gameKey);
        }
        return null;
    }

    /** Returns the human-readable name of the active named preset, or null when using a custom/default layout. */
    public String activePresetName() {
        String id = activePresetId();
        if (id == null) return null;
        PadNamedPresets.Entry entry = PadNamedPresets.meta(store, id);
        return entry != null ? entry.name : null;
    }

    /** True when a transient {@code SWITCH_LAYOUT} or quick-switch preset override is currently active. */
    public boolean hasTransientPreset() {
        return transientPresetId != null;
    }

    /** Binds {@code presetId} as this game's persisted preset and clears conflicting per-game explicit layout keys. */
    boolean bindPresetForThisGame(String presetId) {
        if (gameKey == null || presetId == null || !PadNamedPresets.exists(store, presetId)) return false;
        transientPresetId = null;
        previousTransientPresetId = null;
        SharedPreferences.Editor edit = store.edit();
        edit.remove(PadLayoutKeys.key(true, gameKey))
                .remove(PadLayoutKeys.key(false, gameKey))
                .remove(PadLayoutKeys.legacyKey(gameKey));
        edit.putString(PadNamedPresets.gamePresetKey(gameKey), PadNamedPresets.sanitizeId(presetId));
        edit.apply();
        return true;
    }

    /** Only the binding goes: a layout made under the game's other name was never on screen here, so it stays. */
    void unbindPresetForThisGame() {
        for (String game : gameNames) PadNamedPresets.unbindGame(store, game);
    }

    String boundPresetForThisGame() {
        return gameKey == null ? null : PadNamedPresets.boundPresetForGame(store, gameKey);
    }

    /** Whether on-screen controls should auto-hide on Desktop / non-game streams (#294). */
    public static boolean isAutoHideDesktop(Context context) {
        if (context == null) return false;
        return context.getSharedPreferences(PREFS, Context.MODE_PRIVATE)
                .getBoolean(PadLayoutKeys.AUTO_HIDE_DESKTOP, false);
    }

    /** Persists the Desktop auto-hide preference in {@code osc_modern} (#294). */
    public static void setAutoHideDesktop(Context context, boolean enabled) {
        if (context == null) return;
        context.getSharedPreferences(PREFS, Context.MODE_PRIVATE)
                .edit().putBoolean(PadLayoutKeys.AUTO_HIDE_DESKTOP, enabled).apply();
    }

    boolean isAutoHideDesktop() {
        return store.getBoolean(PadLayoutKeys.AUTO_HIDE_DESKTOP, false);
    }

    void setAutoHideDesktop(boolean enabled) {
        store.edit().putBoolean(PadLayoutKeys.AUTO_HIDE_DESKTOP, enabled).apply();
    }

    SharedPreferences store() {
        return store;
    }

    public boolean isLandscape() {
        return landscape;
    }

    /**
     * Something short-lived stands at {@code over}, in the window's coordinates: a control it touches lets go and is off the
     * screen until this is null again, instead of looking out from under it. The rest stays in play.
     */
    public void stepAside(Rect over) {
        if (java.util.Objects.equals(over, aside)) return;
        aside = over == null ? null : new Rect(over);
        place();
    }

    private boolean covered(PadLayout.Control control, int width, int height, float density) {
        if (aside == null || width == 0 || height == 0) return false;
        int[] at = new int[2];
        frame.getLocationInWindow(at);
        layout.bounds(control, width, height, density, box);
        float left = at[0] + frame.getPaddingLeft() + box[0], top = at[1] + frame.getPaddingTop() + box[1];
        return aside.intersects(Math.round(left), Math.round(top), Math.round(left + box[2]), Math.round(top + box[3]));
    }

    /** The visible controls, in the frame's coordinates, so overlays keep clear of them. */
    public void collectVisibleBounds(List<Rect> out) {
        int first = out.size();
        for (PadControlView view : views.values()) {
            com.limelight.ui.OverlayPlacement.addVisible(view, frame, out);
        }
        overlay.collectVisibleBounds(out);
        if (belowMm > 0) {
            for (int i = first; i < out.size(); i++) out.get(i).offset(frame.getLeft(), frame.getTop());
        }
    }

    /** Keeps passive on-screen controller views from casting Android 15+ frame-rate votes. */
    public void applyPassiveFrameRateCategory() {
        if (Build.VERSION.SDK_INT < Build.VERSION_CODES.VANILLA_ICE_CREAM) {
            return;
        }
        for (PadControlView view : views.values()) {
            view.setRequestedFrameRate(View.REQUESTED_FRAME_RATE_CATEGORY_NO_PREFERENCE);
            view.haloLayer().setRequestedFrameRate(View.REQUESTED_FRAME_RATE_CATEGORY_NO_PREFERENCE);
            view.reachLayer().setRequestedFrameRate(View.REQUESTED_FRAME_RATE_CATEGORY_NO_PREFERENCE);
            View knob = view.knobLayer();
            if (knob != null) {
                knob.setRequestedFrameRate(View.REQUESTED_FRAME_RATE_CATEGORY_NO_PREFERENCE);
            }
        }
        overlay.applyPassiveFrameRateCategory();
    }

    /**
     * The bottom of the top row (View, Home, Menu, and the Touchpad below them) in the frame's pixels, so the microphone button can sit
     * below it; NaN when none of them shows.
     */
    public float topRowBottom() {
        if (belowMm > 0) return Float.NaN;
        int padL = frame.getPaddingLeft(), padT = frame.getPaddingTop();
        int padR = frame.getPaddingRight(), padB = frame.getPaddingBottom();
        int width = Math.max(0, frame.getWidth() - padL - padR);
        int height = Math.max(0, frame.getHeight() - padT - padB);
        if (!shown || editor != null || width == 0 || height == 0) return Float.NaN;
        float density = context.getResources().getDisplayMetrics().density, bottom = Float.NaN;
        for (PadLayout.Control control : new PadLayout.Control[] {PadLayout.Control.SELECT, PadLayout.Control.HOME,
                PadLayout.Control.START, PadLayout.Control.TOUCHPAD}) {
            if (!shows(layout, control)) continue;
            layout.bounds(control, width, height, density, box);
            // Only the middle of the top edge counts: a row moved elsewhere leaves the button its own place.
            if (box[1] > height / 3f || Math.abs(box[0] + box[2] / 2 - width / 2f) > width / 4f) continue;
            float rowBottom = padT + box[1] + box[3];
            bottom = Float.isNaN(bottom) ? rowBottom : Math.max(bottom, rowBottom);
        }
        return bottom;
    }

    public boolean isEditing() {
        return editor != null;
    }

    /** Whether the open layout editor has unsaved edits that Back should confirm before discarding. */
    public boolean hasUnsavedEdits() {
        return editor != null && editor.hasUnsavedChanges();
    }

    /** Leaves the layout editor on Back, prompting to confirm when unsaved edits exist. */
    public void requestCancelEditing() {
        if (editor == null) return;
        if (editor.hasUnsavedChanges()) {
            editor.confirmDiscard();
        } else {
            finishEditing(false);
        }
    }

    /** Whether the controls are on screen, unless the editor covers them. */
    public boolean isShown() {
        return shown;
    }

    /** Opens the layout editor over the stream; input pauses until it closes. */
    public void startEditing() {
        if (editor != null) return;
        releaseInput();
        // Only with names the controller whose layout shows, else the controller that connected last.
        editTarget = belowMm > 0 ? null : controllerModel != null ? controllerModel
                : controllers.isEmpty() ? null : controllers.get(controllers.size() - 1)[0];
        editTargetName = editTarget == null ? null : controllerName(editTarget);
        editor = new PadEditor(context, this, painter, layout.copy(), perGame, belowMm == 0 && gameKey != null,
                editTargetName, controllerModel != null);
        place();
        frame.addView(editor, new FrameLayout.LayoutParams(FrameLayout.LayoutParams.MATCH_PARENT,
                FrameLayout.LayoutParams.MATCH_PARENT));
    }

    /** Active named preset bound to this stream's game in storage, or null. */
    String boundPresetForCurrentGame() {
        return gameKey == null ? null : PadNamedPresets.boundPresetForGame(store, gameKey);
    }

    /** Closes the editor, keeping its layout when {@code save} is true. */
    public void finishEditing(boolean save) {
        if (editor == null) return;
        PadEditor closing = editor;
        editor = null;
        closing.dismissSubDialogs();
        frame.removeView(closing);
        if (save) {
            setAutoHideDesktop(closing.autoHideDesktop());
            String pendingPresetId = closing.pendingGamePresetId();
            if (belowMm > 0) {
                store.edit().putString(PadLayoutKeys.below(landscape), closing.draftForSave().serialize()).apply();
                load();
            } else if (transientPresetId != null && !closing.hasLayoutChanges()) {
                // A preset switched to for this session, left as it was: Done keeps it nowhere.
                load();
            } else if (pendingPresetId != null && !closing.forController()) {
                if (controllerModel != null) {
                    SharedPreferences.Editor edit = store.edit();
                    if (controllerPerGame && gameKey != null) {
                        removeControllerGame(edit, Collections.singletonList(gameKey));
                    } else {
                        PadControllerLayouts.removeAllGames(edit, store, controllerModel);
                    }
                    edit.apply();
                    controllerModel = null;
                    controllerPerGame = false;
                }
                bindPresetForThisGame(pendingPresetId);
                load();
            } else if (closing.shouldUnbindGamePresetOnSave()) {
                unbindPresetForThisGame();
                load();
            } else {
                save(closing.draftForSave(), closing.perGame(), closing.forController() ? editTarget : null);
            }
        } else load(); // Cancel after a rotation shows the new orientation's saved layout, not the old one.
        PadPictures.removeUnused(store);
        // Cancel also restores the glyphs and pointer mode the editor previewed.
        overlay.sync(layout, shown, false, opacity());
        applyAppearance();
        place();
        if (onLayoutChanged != null) onLayoutChanged.run();
    }

    /**
     * Removes the layout kept for the controller whose layout shows (#154 / nightjar#282) and closes the editor
     * without saving: a per-game controller layout drops back to the controller's all-games layout (or the game/shared
     * layout); an all-games controller layout drops back to the game/shared layout while leaving other games'
     * controller layouts untouched.
     */
    void forgetControllerLayout() {
        if (controllerModel == null) return;
        SharedPreferences.Editor edit = store.edit();
        if (controllerPerGame && gameKey != null) {
            removeControllerGame(edit, gameNames);
        } else {
            PadControllerLayouts.removeAllGames(edit, store, controllerModel);
        }
        edit.apply();
        controllerModel = null;
        controllerPerGame = false;
        finishEditing(false);
    }

    /**
     * Takes the game's layouts and preset for the controller whose layout shows out of the store. Something new
     * saved for this game decides from then on, so {@code names} needs the game's other name only without that.
     */
    private void removeControllerGame(SharedPreferences.Editor edit, List<String> names) {
        for (String game : names) {
            PadControllerLayouts.removeForGame(edit, store, controllerModel, game);
            edit.remove(PadNamedPresets.padGamePresetKey(game, controllerModel));
        }
    }

    private Runnable onLayoutChanged;

    /** Runs when the editor closes, so what sits below the top row (the microphone button) can move with it. */
    public void setOnLayoutChanged(Runnable listener) {
        onLayoutChanged = listener;
    }

    void save(PadLayout draft, boolean forThisGame) {
        save(draft, forThisGame, null);
    }

    /**
     * Keeps {@code draft} for {@code forController} (optionally scoped to this game when {@code forThisGame} is also
     * set, nightjar#282), else for this game or all games without a controller scope.
     */
    void save(PadLayout draft, boolean forThisGame, String forController) {
        transientPresetId = null;
        previousTransientPresetId = null;
        layout.copyFrom(draft);
        SharedPreferences.Editor edit = store.edit();
        String text = draft.serialize();
        if (forController != null) {
            String name = editTargetName != null && Objects.equals(forController, editTarget)
                    ? editTargetName : controllerName(forController);
            boolean scopedToGame = forThisGame && gameKey != null;
            if (scopedToGame) {
                PadControllerLayouts.save(edit, landscape, forController, gameKey, name, text);
                edit.remove(PadNamedPresets.padGamePresetKey(gameKey, forController));
            } else {
                PadControllerLayouts.save(edit, landscape, forController, null, name, text);
                // Saving the controller's layout for all games drops this game's override in this orientation so the
                // shared controller layout shows here immediately, matching how all-games no-pad saving works.
                for (String game : gameNames) {
                    edit.remove(PadControllerLayouts.key(landscape, forController, game));
                    edit.remove(PadNamedPresets.padGamePresetKey(game, forController));
                }
            }
            edit.apply();
            editTargetName = null;
            if (!Objects.equals(forController, chooseController())) {
                load();
            } else {
                perGame = scopedToGame;
                controllerPerGame = scopedToGame;
                controllerModel = forController;
            }
            applyAppearance();
            return;
        }
        editTargetName = null;
        if (controllerModel != null) {
            if (controllerPerGame && gameKey != null) {
                removeControllerGame(edit, forThisGame ? Collections.singletonList(gameKey) : gameNames);
            } else {
                PadControllerLayouts.removeAllGames(edit, store, controllerModel);
            }
            controllerModel = null;
            controllerPerGame = false;
        }
        if (forThisGame && gameKey != null) {
            edit.putString(PadLayoutKeys.key(landscape, gameKey), text);
            edit.remove(PadNamedPresets.gamePresetKey(gameKey));
        } else {
            // Saving for all games drops this game's own layout in this orientation so the shared one shows
            // here. The other orientation keeps its own, so saving in portrait never deletes a landscape one.
            edit.putString(PadLayoutKeys.key(landscape, null), text);
            for (String game : gameNames) {
                edit.remove(PadLayoutKeys.key(landscape, game));
                edit.remove(PadNamedPresets.gamePresetKey(game));
                // The old single per-game layout is both orientations' fallback: hand it to the other orientation
                // before removing it, so a downgrade-sized layout is not lost there.
                String legacy = store.getString(PadLayoutKeys.legacyKey(game), null);
                String other = PadLayoutKeys.key(!landscape, game);
                if (legacy != null && !store.contains(other)) edit.putString(other, legacy);
                edit.remove(PadLayoutKeys.legacyKey(game));
            }
        }
        edit.apply();
        perGame = forThisGame && gameKey != null;
        // Another connected controller with its own layout still brings it.
        if (chooseController() != null) load();
        overlay.sync(layout, shown, editor != null, opacity());
        applyAppearance();
    }

    /** Forgets every saved modern layout, for all games and for each game; Reset means default, not the old classic layout. */
    public static void clearLayouts(Context context) {
        // The carry-over stays done, and the retired style stays read, so a reset means the defaults.
        context.getSharedPreferences(PREFS, Context.MODE_PRIVATE).edit().clear()
                .putBoolean(ClassicLayoutMigration.MIGRATED, true)
                .putBoolean(ClassicLayoutMigration.STYLE_RETIRED, true).apply();
    }

    /**
     * Where the player left the layout editor's panel in this orientation, its top-left corner in pixels; null when
     * it was never moved. The editor keeps it on the surface, so a place from a larger screen or a fold still shows.
     */
    int[] panelPosition() {
        return position(PadLayoutKeys.panelKey(landscape));
    }

    /** Where the editor's Test inputs bar was left in this orientation, or null in its own place. */
    int[] barPosition() {
        return position(PadLayoutKeys.barKey(landscape));
    }

    void saveBarPosition(int left, int top) {
        store.edit().putString(PadLayoutKeys.barKey(landscape), left + "," + top).apply();
    }

    private int[] position(String key) {
        String value = store.getString(key, null);
        if (value == null) return null;
        String[] parts = value.split(",");
        if (parts.length != 2) return null;
        try {
            return new int[] {Integer.parseInt(parts[0].trim()), Integer.parseInt(parts[1].trim())};
        } catch (NumberFormatException e) {
            return null;
        }
    }

    /** Remembers where the editor's panel was left, for this orientation. */
    void savePanelPosition(int left, int top) {
        store.edit().putString(PadLayoutKeys.panelKey(landscape), left + "," + top).apply();
    }

    PadLayout layout() {
        return layout;
    }

    PreferenceConfiguration prefs() {
        return prefs;
    }

    PadControlView view(PadLayout.Control control) {
        return views.get(control);
    }

    FrameLayout frame() {
        return frame;
    }

    PadCustomOverlay customOverlay() {
        return overlay;
    }

    PadHeldInputs heldInputs() {
        return heldInputs;
    }
}

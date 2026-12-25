package com.limelight.ui;

import android.app.Dialog;
import android.content.Context;
import android.graphics.Rect;
import android.media.AudioManager;
import android.os.Build;
import android.os.Handler;
import android.os.Looper;
import android.os.SystemClock;
import android.provider.Settings;
import android.view.KeyEvent;
import android.view.MotionEvent;
import android.view.View;
import android.view.ViewConfiguration;
import android.view.ViewGroup;
import android.view.Window;
import android.widget.AbsListView;
import android.widget.CompoundButton;
import android.window.OnBackInvokedDispatcher;

import com.limelight.R;

import java.lang.ref.WeakReference;
import java.lang.reflect.InvocationTargetException;
import java.lang.reflect.Proxy;
import java.util.Arrays;
import java.util.HashSet;
import java.util.Set;
import java.util.function.Predicate;

/**
 * What a page, a sheet or a dialog sounds like under a controller, a remote, a keyboard or a finger: a tick when the
 * focus moves, a chime for a press and for Back ({@link UiSoundscape}). Every window hands its input through here, so no
 * button needs a sound of its own. What a press did is known only once the views are done, so it is looked at then, and a
 * press that already played something else, such as a game starting, keeps that.
 */
final class InterfaceSounds {
    /** What leaves a page or a sheet: its arrows and crosses, and the page beside a sheet. */
    private static final Set<Integer> BACK_BUTTONS = new HashSet<>(Arrays.asList(R.id.settings_back, R.id.detail_back,
            R.id.action_sheet_back, R.id.action_sheet_close, R.id.conn_back, R.id.webui_back, R.id.webui_error_back,
            R.id.stream_menu_close, R.id.home_search_close, com.google.android.material.R.id.touch_outside));
    /** Not the window's own queue: a press that closes its dialog takes that along. */
    private static final Handler AFTER = new Handler(Looper.getMainLooper());
    /** How long after a press its page can still be closing by itself, which is no second Back. */
    private static final long SAME_PRESS_MS = 300;
    /** Whether a key or a finger is down, and {@link UiSoundscape#asked} when it went down. */
    private static boolean pressing;
    private static int askedAtPress;
    /** The window the key that is held now went down in, and whether that took it. */
    private static WeakReference<Window> pressedIn = new WeakReference<>(null);
    private static boolean pressTaken;
    /** Where the finger that is down now came down in its window. */
    private static float downX, downY;

    private InterfaceSounds() { }

    /** Gives {@code event} to {@code views} and answers what it did in {@code window}. */
    static boolean key(Window window, KeyEvent event, Predicate<KeyEvent> views) {
        View decor = window == null ? null : window.peekDecorView();
        if (decor == null) return views.test(event);
        int key = event.getKeyCode();
        boolean back = key == KeyEvent.KEYCODE_BACK || key == KeyEvent.KEYCODE_BUTTON_B || key == KeyEvent.KEYCODE_ESCAPE;
        if (moves(key)) {
            return event.getAction() == KeyEvent.ACTION_DOWN ? move(window, event, views) : views.test(event);
        }
        if (back || confirms(key)) return press(window, decor, event, back, views);
        // The keys that open a card's options, wherever a page reads them: see opened.
        if (event.getAction() == KeyEvent.ACTION_DOWN && event.getRepeatCount() == 0) begin();
        boolean taken = views.test(event);
        if (event.getAction() == KeyEvent.ACTION_UP) pressing = false;
        return taken;
    }

    private static void begin() {
        pressing = true;
        askedAtPress = UiSoundscape.asked();
    }

    private static boolean move(Window window, KeyEvent event, Predicate<KeyEvent> views) {
        View focused = window.getCurrentFocus();
        int row = row(focused), asked = UiSoundscape.asked();
        boolean marked = marked(focused);
        boolean taken = views.test(event);
        View then = window.getCurrentFocus();
        // Where a list, a sheet's rows or Android itself moves the focus there is a sound of Android's, but none where the page did.
        boolean byPage = then != focused && !together(focused, then, AbsListView.class)
                && !together(focused, then, ActionSheetLayoutViews.StillScrollBase.class);
        // A key the views leave alone moves the focus only after this.
        AFTER.post(() -> {
            View now = window.getCurrentFocus();
            boolean stays = now == focused && row(now) == row, stepped = stays && marked(now) != marked;
            if (now == null || (stays && !stepped)) return;
            if (UiSoundscape.asked() == asked) tick(now, byPage || stepped);
        });
        return taken;
    }

    private static boolean press(Window window, View decor, KeyEvent event, boolean back, Predicate<KeyEvent> views) {
        View focused = window.getCurrentFocus();
        // Some pages click as the key goes down.
        Runnable loud = !back && answers(focused) ? quiet(focused) : null;
        if (event.getAction() != KeyEvent.ACTION_UP) {
            boolean first = event.getAction() == KeyEvent.ACTION_DOWN && event.getRepeatCount() == 0;
            if (first) {
                begin();
                pressing = !back;
                pressedIn = new WeakReference<>(window);
            }
            boolean taken = views.test(event);
            if (first) pressTaken = taken;
            if (loud != null) loud.run();
            return taken;
        }
        pressing = false;
        int asked = askedAtPress;
        // Holding a card opens its options, and the key is let go over those.
        boolean held = event.getEventTime() - event.getDownTime() >= ViewConfiguration.getLongPressTimeout();
        boolean press = loud != null && pressedIn.get() == window && !(held && heldForOptions(focused));
        boolean downTaken = pressTaken;
        boolean taken = views.test(event);
        // Android sends A again as the D-pad's centre when nothing took it, and that one is the press.
        boolean again = event.getKeyCode() == KeyEvent.KEYCODE_BUTTON_A && !taken && !downTaken;
        boolean heard = (back || press) && !again && !event.isCanceled();
        Context context = decor.getContext();
        AFTER.post(() -> {
            if (loud != null) loud.run();
            if (heard && UiSoundscape.asked() == asked) {
                UiSoundscape.play(context, back ? Haptics.Event.BACK : pressed(focused));
            }
        });
        return taken;
    }

    /** Tells of a finger or a mouse before {@code window}'s views see it. */
    static void touch(Window window, MotionEvent event) {
        int action = event.getActionMasked();
        if (action == MotionEvent.ACTION_DOWN) {
            downX = event.getX();
            downY = event.getY();
            begin();
        }
        if (action == MotionEvent.ACTION_UP || action == MotionEvent.ACTION_CANCEL) pressing = false;
        if (action != MotionEvent.ACTION_UP) return;
        View decor = window == null ? null : window.peekDecorView();
        if (decor == null || !UiSoundscape.shouldPlay(window.getContext())) return;
        boolean held = event.getEventTime() - event.getDownTime() >= ViewConfiguration.getLongPressTimeout();
        int x = (int) event.getX(), y = (int) event.getY();
        if (Math.hypot(x - downX, y - downY) > 2 * ViewConfiguration.get(decor.getContext()).getScaledTouchSlop()) return;
        int asked = UiSoundscape.asked();
        // A list may click its row in the midst of this very event, and mark it as pressed only before or only after.
        View list = at(decor, x, y, 0, new Rect(), one -> one instanceof AbsListView);
        View marked = at(decor, x, y, 0, new Rect(), InterfaceSounds::isPressed);
        Runnable listLoud = list == null ? () -> { } : quiet(list);
        // Any other view marks what the finger let go of now and clicks it in a message of its own, after this one.
        AFTER.post(() -> {
            View view = marked != null ? marked : at(decor, x, y, 0, new Rect(), InterfaceSounds::isPressed);
            // A small button also takes a finger that comes down beside it.
            if (view == null) {
                int reach = decor.getResources().getDimensionPixelSize(R.dimen.touch_target) / 2;
                view = at(decor, x, y, reach, new Rect(), InterfaceSounds::isPressed);
            }
            if (view == null || (held && view.isLongClickable())) {
                listLoud.run();
                return;
            }
            Haptics.Event sound = pressed(view);
            Runnable loud = quiet(view);
            Context context = decor.getContext();
            // A list shows the row as pressed for a moment before it clicks it.
            AFTER.postDelayed(() -> {
                loud.run();
                listLoud.run();
                if (UiSoundscape.asked() == asked) UiSoundscape.play(context, sound);
            }, around(view, AbsListView.class) == null ? 0 : ViewConfiguration.getPressedStateDuration() + 1);
        });
    }

    /**
     * A Back that Android hands over itself, as from Android 14 on for a gesture, a button and a remote's key alike:
     * {@code own} is what it does. A press of its own, so it is heard however soon after another.
     */
    static void back(Context context, Runnable own) {
        int asked = UiSoundscape.asked();
        own.run();
        if (UiSoundscape.asked() == asked) UiSoundscape.play(context, Haptics.Event.BACK);
    }

    /** A page, a sheet or a dialog closed as by Back. Silent where the press behind it already has its sound. */
    static void closed(Context context) {
        if (!UiSoundscape.askedWithin(SAME_PRESS_MS)) UiSoundscape.play(context, Haptics.Event.BACK);
    }

    /** A sheet or a dialog opens: with a key or a finger still down, by a long press or a key for options, and this is its sound. */
    static void opened(Context context) {
        if (pressing && UiSoundscape.asked() == askedAtPress) UiSoundscape.play(context, Haptics.Event.CONFIRM);
    }

    /** Hears all of a window's input before its own callback does, a page's own handling of keys included. */
    static void follow(Window window) {
        follow(window, null);
    }

    /** For a dialog whose class is not ours to change: also its Back, and the tap beside it that closes it. */
    static void follow(Dialog dialog) {
        follow(dialog.getWindow(), dialog);
        opened(dialog.getContext());
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.UPSIDE_DOWN_CAKE) {
            dialog.getOnBackInvokedDispatcher().registerOnBackInvokedCallback(OnBackInvokedDispatcher.PRIORITY_DEFAULT, () -> {
                int asked = UiSoundscape.asked();
                dialog.onBackPressed();
                if (!dialog.isShowing() && UiSoundscape.asked() == asked) UiSoundscape.play(dialog.getContext(), Haptics.Event.BACK);
            });
        }
    }

    private static void follow(Window window, Dialog dialog) {
        if (window == null || window.getCallback() == null) return;
        Window.Callback own = window.getCallback();
        window.setCallback((Window.Callback) Proxy.newProxyInstance(Window.Callback.class.getClassLoader(),
                new Class<?>[] {Window.Callback.class}, (proxy, method, args) -> {
                    if (method.getName().equals("dispatchKeyEvent")) {
                        return key(window, (KeyEvent) args[0], own::dispatchKeyEvent);
                    }
                    boolean touch = method.getName().equals("dispatchTouchEvent");
                    if (touch) touch(window, (MotionEvent) args[0]);
                    boolean shown = touch && dialog != null && dialog.isShowing();
                    try {
                        return method.invoke(own, args);
                    } catch (InvocationTargetException e) {
                        throw e.getCause();
                    } finally {
                        if (shown && !dialog.isShowing()) closed(dialog.getContext());
                    }
                }));
    }

    private static boolean moves(int key) {
        switch (key) {
            case KeyEvent.KEYCODE_DPAD_UP: case KeyEvent.KEYCODE_DPAD_DOWN:
            case KeyEvent.KEYCODE_DPAD_LEFT: case KeyEvent.KEYCODE_DPAD_RIGHT:
            case KeyEvent.KEYCODE_TAB:
                return true;
            default:
                return false;
        }
    }

    private static boolean confirms(int key) {
        switch (key) {
            case KeyEvent.KEYCODE_DPAD_CENTER: case KeyEvent.KEYCODE_ENTER: case KeyEvent.KEYCODE_NUMPAD_ENTER:
            case KeyEvent.KEYCODE_SPACE: case KeyEvent.KEYCODE_BUTTON_A:
                return true;
            default:
                return false;
        }
    }

    /** A list keeps the focus while the choice moves from row to row. */
    private static int row(View view) {
        return view instanceof AbsListView ? ((AbsListView) view).getSelectedItemPosition() : -1;
    }

    /** The PCs' grid steps onto a card's own button and back by itself, without a sound of Android's. */
    private static boolean marked(View view) {
        return view instanceof AdaptiveGridView && ((AdaptiveGridView) view).isActionMarked();
    }

    /** Whether a held key had its long press on {@code view}: a list has let go of its row then. A card's own button has none. */
    private static boolean heldForOptions(View view) {
        return view instanceof AbsListView ? !view.isPressed() && !marked(view) : view.isLongClickable();
    }

    /** Whether a press on {@code view} does something. A sheet's body takes touches too, only to keep them from the page. */
    private static boolean answers(View view) {
        if (view == null || !view.isEnabled() || UiNavigation.takesText(view)) return false;
        if (view instanceof AbsListView) return ((AbsListView) view).getSelectedItemPosition() >= 0;
        return view.hasOnClickListeners() || view instanceof CompoundButton || view.getParent() instanceof AbsListView;
    }

    private static Haptics.Event pressed(View view) {
        if (BACK_BUTTONS.contains(view.getId())) return Haptics.Event.BACK;
        return view instanceof CompoundButton ? Haptics.Event.TOGGLE : Haptics.Event.CONFIRM;
    }

    private static boolean isPressed(View view) {
        return view.isPressed() && !(view instanceof AbsListView) && answers(view);
    }

    /**
     * The outermost view at {@code x}, {@code y}, or up to {@code reach} pixels beside it, that is {@code wanted}. A list can
     * leave the mark of a press on a row it has filled anew, so the mark alone says too little.
     */
    private static View at(View view, int x, int y, int reach, Rect bounds, Predicate<View> wanted) {
        if (!view.getGlobalVisibleRect(bounds)) return null;
        bounds.inset(-reach, -reach);
        if (!bounds.contains(x, y)) return null;
        if (wanted.test(view)) return view;
        if (!(view instanceof ViewGroup)) return null;
        ViewGroup group = (ViewGroup) view;
        for (int i = group.getChildCount() - 1; i >= 0; i--) {
            View found = at(group.getChildAt(i), x, y, reach, bounds, wanted);
            if (found != null) return found;
        }
        return null;
    }

    /**
     * Keeps Android's own click for {@code view} from sounding along with ours, until what it returns is run. Where ours are
     * off, Android's stays.
     */
    static Runnable quiet(View view) {
        if (!UiSoundscape.shouldPlay(view.getContext())) return () -> { };
        View list = around(view, AbsListView.class);
        boolean own = view.isSoundEffectsEnabled(), lists = list != null && list != view && list.isSoundEffectsEnabled();
        if (own) view.setSoundEffectsEnabled(false);
        if (lists) list.setSoundEffectsEnabled(false);
        return () -> {
            if (own) view.setSoundEffectsEnabled(true);
            if (lists) list.setSoundEffectsEnabled(true);
        };
    }

    /** The {@code kind} that {@code view} is or stands in: a list clicks its rows itself. */
    private static View around(View view, Class<? extends View> kind) {
        for (Object at = view; at instanceof View; at = ((View) at).getParent()) {
            if (kind.isInstance(at)) return (View) at;
        }
        return null;
    }

    private static boolean together(View one, View other, Class<? extends View> kind) {
        View in = around(one, kind);
        return in != null && in == around(other, kind);
    }

    private static void tick(View now, boolean byPage) {
        Context context = now.getContext();
        if (!UiSoundscape.shouldPlay(context) || (!byPage && androidTicks(context))) return;
        if (Haptics.haptic(Haptics.Event.FOCUS_TICK, false, SystemClock.uptimeMillis()) == null) return;
        UiSoundscape.play(context, Haptics.Event.FOCUS_TICK);
    }

    /** Android plays a sound of its own when a key moves the focus, unless its touch sounds are off or can't be heard. */
    static boolean androidTicks(Context context) {
        try {
            AudioManager audio = (AudioManager) context.getSystemService(Context.AUDIO_SERVICE);
            return Settings.System.getInt(context.getContentResolver(), Settings.System.SOUND_EFFECTS_ENABLED, 0) != 0
                    && audio != null && audio.getRingerMode() == AudioManager.RINGER_MODE_NORMAL
                    && audio.getStreamVolume(AudioManager.STREAM_SYSTEM) > 0;
        } catch (RuntimeException ignored) {
            return false;
        }
    }
}

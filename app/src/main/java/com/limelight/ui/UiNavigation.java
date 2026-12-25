package com.limelight.ui;

import android.app.Activity;
import android.content.Intent;
import android.view.KeyEvent;
import android.view.View;
import android.widget.EditText;
import android.widget.GridView;
import android.widget.ListView;

import androidx.core.view.ViewCompat;

import com.limelight.R;
import com.limelight.AppView;
import com.limelight.preferences.AddComputerManually;
import com.limelight.preferences.StreamSettings;
import com.limelight.utils.HelpLauncher;

/**
 * Global keyboard and gamepad navigation shortcuts, unhandled pad-Y swallowing, and grid or
 * preference list focus bindings for Nightjar activities.
 */
public final class UiNavigation {
    public static void install(Activity activity, View root) {
        ViewCompat.addOnUnhandledKeyEventListener(root, (view, event) -> handleKey(activity, event));
    }

    /**
     * A pad's Y that nothing on the page took. Left alone, Android sends it again as Space, and Space presses whatever
     * has focus: an "All" tile, a Settings row, a dialog's button (Nightjar #81). Y means options where a card shows
     * that hint, and those cards take it first; everywhere else it does nothing. In a text field the Space types a
     * space and presses nothing, so there it is left alone, as it always was.
     */
    public static boolean swallowsPadY(int key, View focused) {
        return key == KeyEvent.KEYCODE_BUTTON_Y && !takesText(focused);
    }

    /** A text field, or any view that opens the keyboard for text. */
    static boolean takesText(View focused) {
        return focused != null && (focused instanceof EditText || focused.onCheckIsTextEditor());
    }

    static boolean handleKey(Activity activity, KeyEvent event) {
        int key = event.getKeyCode();
        // This runs after the page's views, before the activity's own key methods; no screen of ours reads Y there.
        if (swallowsPadY(key, activity.getCurrentFocus())) return true;
        boolean control = event.hasModifiers(KeyEvent.META_CTRL_ON);
        boolean back = event.hasNoModifiers() && (key == KeyEvent.KEYCODE_ESCAPE || key == KeyEvent.KEYCODE_BUTTON_B);
        boolean help = event.hasNoModifiers() && key == KeyEvent.KEYCODE_F1;
        boolean findLibrary = control && key == KeyEvent.KEYCODE_F && activity instanceof AppView;
        boolean find = findLibrary || (control && key == KeyEvent.KEYCODE_F && activity instanceof StreamSettings);
        if (!back && !help && !find && !(control && (key == KeyEvent.KEYCODE_N || key == KeyEvent.KEYCODE_COMMA))) {
            return false;
        }
        if (event.getAction() == KeyEvent.ACTION_UP && !event.isCanceled()) {
            if (back) {
                // Android hands this release straight here, past the window that plays a press's sound.
                UiSoundscape.play(activity, Haptics.Event.BACK);
                activity.onBackPressed();
            }
            else if (help) {
                if (!(activity instanceof com.limelight.HelpTopicsActivity)) HelpLauncher.showHelp(activity);
            }
            else if (find) {
                if (findLibrary) ((AppView) activity).openLibrarySearch();
                else ((StreamSettings) activity).openSearch();
            } else if (key == KeyEvent.KEYCODE_N && !(activity instanceof AddComputerManually)) {
                activity.startActivity(new Intent(activity, AddComputerManually.class));
            } else if (key == KeyEvent.KEYCODE_COMMA && !(activity instanceof StreamSettings)) {
                activity.startActivity(new Intent(activity, StreamSettings.class));
            }
        }
        return true;
    }

    public static void bindGrid(GridView grid) {
        boolean[] armed = new boolean[1];
        View.OnFocusChangeListener previous = grid.getOnFocusChangeListener();
        grid.setOnFocusChangeListener((view, hasFocus) -> {
            armed[0] = false;
            if (previous != null) previous.onFocusChange(view, hasFocus);
        });
        grid.setOnKeyListener((view, key, event) -> {
            // Match the card hints: Y and F open More, as do Menu, Shift+F10 and X.
            if (key != KeyEvent.KEYCODE_MENU && key != KeyEvent.KEYCODE_BUTTON_X
                    && !InputSource.isMoreKey(event)
                    && !(key == KeyEvent.KEYCODE_F10 && event.hasModifiers(KeyEvent.META_SHIFT_ON))) {
                if (event.getAction() == KeyEvent.ACTION_DOWN) armed[0] = false;
                return false;
            }
            if (grid.getSelectedItemPosition() < 0 || grid.getOnItemLongClickListener() == null) {
                armed[0] = false;
                // Nothing to open, but a pad's Y is still taken: left alone Android makes Space of it,
                // which a grid reads as a press of the card it then selects (Nightjar #81).
                return swallowsPadY(key, view);
            }
            if (event.getAction() == KeyEvent.ACTION_DOWN) {
                if (event.getRepeatCount() == 0) armed[0] = true;
                return true;
            }
            if (event.getAction() == KeyEvent.ACTION_UP) {
                boolean wasArmed = armed[0];
                armed[0] = false;
                if (wasArmed && !event.isCanceled()) {
                    grid.getOnItemLongClickListener().onItemLongClick(grid, grid.getSelectedView(),
                            grid.getSelectedItemPosition(), grid.getSelectedItemId());
                }
            }
            return true;
        });
    }

    public static void bindPreferences(ListView list) {
        // The explanation opens when the key is released on the row it was pressed on. A press that moved focus
        // onto this list (Right from the section list) is released here too, and must not open anything.
        boolean[] pressed = new boolean[1];
        // A press that was armed here but released elsewhere must not arm a later release.
        View.OnFocusChangeListener previous = list.getOnFocusChangeListener();
        list.setOnFocusChangeListener((view, hasFocus) -> {
            if (!hasFocus) pressed[0] = false;
            if (previous != null) previous.onFocusChange(view, hasFocus);
        });
        list.setOnKeyListener((view, key, event) -> {
            int helpDirection = ViewCompat.getLayoutDirection(list) == ViewCompat.LAYOUT_DIRECTION_RTL ?
                    KeyEvent.KEYCODE_DPAD_LEFT : KeyEvent.KEYCODE_DPAD_RIGHT;
            boolean helpKey = key == helpDirection || key == KeyEvent.KEYCODE_F1
                    || key == KeyEvent.KEYCODE_INFO || key == KeyEvent.KEYCODE_BUTTON_X
                    || key == KeyEvent.KEYCODE_BUTTON_Y;
            if (!helpKey) return false;
            View row = list.getSelectedView();
            Object explanation = row == null ? null : row.getTag(R.id.preference_help);
            // A disabled row's explanation says why it is unavailable, so it opens there too.
            // Without an explanation, still swallow pad Y so Android never synthesizes Space (#81).
            if (!(explanation instanceof Runnable)) return swallowsPadY(key, list);
            if (event.getAction() == KeyEvent.ACTION_DOWN) {
                pressed[0] = true;
            } else if (event.getAction() == KeyEvent.ACTION_UP) {
                boolean armed = pressed[0];
                pressed[0] = false;
                if (armed && !event.isCanceled()) ((Runnable) explanation).run();
            }
            return true;
        });
    }

    /** PreferenceFragment replaces the key listener before attaching its first adapter. */
    public static void bindPreferencesWhenReady(ListView list) {
        class Binding implements android.view.ViewTreeObserver.OnGlobalLayoutListener, View.OnAttachStateChangeListener {
            private void remove() {
                list.getViewTreeObserver().removeOnGlobalLayoutListener(this);
                list.removeOnAttachStateChangeListener(this);
            }
            @Override public void onGlobalLayout() {
                if (list.getAdapter() == null) return;
                remove();
                bindPreferences(list);
            }
            @Override public void onViewAttachedToWindow(View view) { }
            @Override public void onViewDetachedFromWindow(View view) { remove(); }
        }
        Binding binding = new Binding();
        list.addOnAttachStateChangeListener(binding);
        list.getViewTreeObserver().addOnGlobalLayoutListener(binding);
    }
}

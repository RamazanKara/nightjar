package com.limelight.ui;

import android.app.Activity;
import android.content.Context;
import android.content.Intent;
import android.view.LayoutInflater;
import android.view.Menu;
import android.view.MenuItem;
import android.view.View;
import android.view.ViewGroup;
import android.widget.LinearLayout;
import android.widget.PopupMenu;

import androidx.activity.ComponentActivity;
import androidx.activity.OnBackPressedCallback;
import androidx.annotation.IdRes;
import androidx.core.view.OneShotPreDrawListener;
import androidx.core.view.ViewCompat;
import androidx.recyclerview.widget.RecyclerView;

import com.limelight.R;
import com.limelight.console.ConsoleHomeActivity;
import com.limelight.console.HomeSettings;
import com.limelight.console.PcPicker;
import com.limelight.console.ShellPc;
import com.limelight.nativeapi.ConsoleRepository;
import com.limelight.preferences.StreamSettings;

/**
 * The shell bar of the frame ({@link ShellFrame}): Games, Work, PCs and Settings, the same on every page. It also holds the
 * navigation rules the destinations share:
 * <ul>
 * <li>The root is Home, the page of Games and Work, when the app opens on it ({@link HomeSettings#opensOnHome}), otherwise PCs.
 * <li>Back from a destination that is not the root goes to the root; Back on the root leaves the app.
 * <li>Switching destinations replaces the current one instead of stacking: the root is brought back with
 *     CLEAR_TOP and SINGLE_TOP, and a screen that is not the root finishes when it opens a sibling.
 * <li>Games is hidden while no host has games to show ({@link #homeAvailable}), except on Home's own screens. A host
 *     without the native API shows its games there but does not make Home the root.
 * <li>Work is shown while the PC the frame names offers it ({@link ShellPc}). Games and Work are one page: on it a press switches in
 *     place, from anywhere else it opens that page on the one pressed.
 * <li>A page below Games (a PC's library, a game, All games) marks Games, and a press on it goes back up there.
 * </ul>
 */
public final class ShellBar {
    public enum Destination {
        HOME(R.id.shell_home), WORK(R.id.shell_work), PCS(R.id.shell_pcs), SETTINGS(R.id.shell_settings);

        @IdRes public final int buttonId;

        Destination(@IdRes int buttonId) {
            this.buttonId = buttonId;
        }
    }

    /**
     * Set on the intent that opens Settings from the bar. Settings applies the shell Back rule only then;
     * opened any other way (Ctrl+comma, a menu), Back simply returns to the screen it came from.
     */
    public static final String EXTRA_FROM_SHELL = "com.limelight.ui.FROM_SHELL";

    private ShellBar() {
    }

    /** Where Back from any other destination ends: Home when the app opens on it, else the list of PCs. */
    public static Destination root(Context context) {
        return HomeSettings.opensOnHome(context) ? Destination.HOME : Destination.PCS;
    }

    /**
     * Home appears in the bar once some host has games to show there: the library of a host with the native API, or
     * the saved app list of a paired host without it. Until then it would be an empty screen.
     */
    public static boolean homeAvailable(Context context) {
        return ConsoleRepository.hasAnyLibrary(context) || ConsoleRepository.hasClassicAppList(context);
    }

    /** The intent that opens a destination, without the task flags {@link #open} adds. */
    public static Intent intentFor(Context context, Destination destination) {
        switch (destination) {
            case HOME:
                return new Intent(context, ConsoleHomeActivity.class);
            case WORK:
                return new Intent(context, ConsoleHomeActivity.class).putExtra(ConsoleHomeActivity.EXTRA_OPEN_WORK, true)
                        .putExtra(ConsoleHomeActivity.EXTRA_WORK_PC, ShellPc.workPc());
            case SETTINGS:
                return new Intent(context, StreamSettings.class).putExtra(EXTRA_FROM_SHELL, true);
            default:
                // Stays on the list instead of forwarding to Home the way a launcher start does.
                return HomeSettings.pcList(context);
        }
    }

    /**
     * Fills the frame's bar and marks {@code current}. Each button keeps the id of its menu item, so tests and the smoke run can
     * find it. The PC picker and Search get what a page without PCs or a search of its own does; Home and a library set theirs after.
     */
    public static void install(Activity activity, Destination current) {
        View bar = activity.findViewById(R.id.shell_bar);
        GlassTabs items = bar.findViewById(R.id.shell_bar_items);
        items.removeAllViews();
        ViewCompat.setAccessibilityPaneTitle(bar, activity.getString(R.string.shell_destinations));
        PageMetrics metrics = PageMetrics.of(activity);
        boolean stacked = metrics.phone();
        boolean tv = metrics.form == GlassForm.TELEVISION;

        Menu menu = new PopupMenu(activity, bar).getMenu();
        activity.getMenuInflater().inflate(R.menu.shell, menu);
        // The bar's own context: on a screen that is compact on a TV the bar keeps the full size (NightjarActivity.fullSizeContext).
        LayoutInflater inflater = LayoutInflater.from(bar.getContext());
        float density = bar.getResources().getDisplayMetrics().density;
        // A TV frame reaches outside its tab. Trade inner padding for space between the tabs so
        // the frame never crosses a neighbour's selected fill or makes the bar wider (#445).
        int gap = Math.round(2 * density) + (tv ? PageMetrics.ringReach(bar.getContext()) : 0);
        int inset = Math.round((tv ? 8 : 14) * density);
        for (int i = 0; i < menu.size(); i++) {
            MenuItem item = menu.getItem(i);
            ShellItem button = (ShellItem) inflater.inflate(R.layout.view_shell_item, items, false);
            button.setId(item.getItemId());
            button.setText(item.getTitle());
            button.setIcon(item.getIcon());
            Destination destination = destinationOf(item.getItemId());
            button.setOnClickListener(v -> {
                Haptics.perform(v, Haptics.Kind.NAVIGATION);
                open(activity, currentOf(activity), destination);
            });
            if (destination == Destination.SETTINGS) PluginTrial.rescue(activity, button);
            LinearLayout.LayoutParams params;
            if (stacked) {
                button.setStacked();
                params = new LinearLayout.LayoutParams(0, ViewGroup.LayoutParams.MATCH_PARENT, 1f);
            } else {
                if (metrics.large || tv) button.setPaddingRelative(inset, 0, inset, 0);
                params = new LinearLayout.LayoutParams(ViewGroup.LayoutParams.WRAP_CONTENT, bar.getResources().getDimensionPixelSize(R.dimen.shell_item_height));
                params.setMarginStart(i == 0 ? 0 : gap);
            }
            items.addView(button, params);
        }
        select(activity, current);
        View search = activity.findViewById(R.id.home_search);
        if (search != null) {
            search.setOnClickListener(v -> activity.startActivity(new Intent(activity, ConsoleHomeActivity.class)
                    .putExtra(ConsoleHomeActivity.EXTRA_SEARCH, true)));
        }
        View back = activity.findViewById(R.id.shell_back);
        if (back != null && activity instanceof ComponentActivity) {
            back.setOnClickListener(v -> {
                Haptics.perform(v, Haptics.Kind.NAVIGATION);
                UiSoundscape.play(v.getContext(), Haptics.Event.BACK);
                ((ComponentActivity) activity).getOnBackPressedDispatcher().onBackPressed();
            });
        }
        PcPicker.attach(activity);
        refresh(activity);
        // A phone's bar is at the foot of the page, away from its top row.
        if (!stacked) linkTopRow(activity, R.id.home_search, R.id.home_split, R.id.home_pc);
    }

    /** Marks {@code current} as the destination shown: when the page is made, and when Games and Work switch in place. */
    public static void select(Activity activity, Destination current) {
        GlassTabs items = activity.findViewById(R.id.shell_bar_items);
        if (items == null) return;
        items.setTag(R.id.shell_bar, current);
        for (int i = 0; i < items.getChildCount(); i++) {
            View item = items.getChildAt(i);
            boolean selected = item.getId() == current.buttonId;
            item.setSelected(selected);
            ViewCompat.setStateDescription(item, selected ? activity.getString(R.string.shell_current_page) : null);
        }
        items.followSelection();
        if (activity instanceof NightjarActivity) ((NightjarActivity) activity).setShellDestination(current);
    }

    private static Destination currentOf(Activity activity) {
        View items = activity.findViewById(R.id.shell_bar_items);
        Object current = items == null ? null : items.getTag(R.id.shell_bar);
        return current instanceof Destination ? (Destination) current : Destination.PCS;
    }

    /**
     * The destination L1 or L2 ({@code forward} false) or R1 or R2 leads to from {@code current}: the bar's next item, round from
     * the last to the first. Games and Work count only while the bar shows them.
     */
    public static Destination next(Destination current, boolean forward, boolean homeShown, boolean workShown) {
        Destination[] all = Destination.values();
        int at = current.ordinal();
        for (int i = 1; i < all.length; i++) {
            Destination candidate = all[Math.floorMod(at + (forward ? i : -i), all.length)];
            if ((candidate != Destination.HOME || homeShown) && (candidate != Destination.WORK || workShown)) return candidate;
        }
        return current;
    }

    /** Presses the item L1 or R1 leads to from {@code current}; true when that leaves this screen for another. */
    public static boolean step(Activity activity, Destination current, boolean forward) {
        View home = activity.findViewById(R.id.shell_home), work = activity.findViewById(R.id.shell_work);
        Destination target = next(current, forward, home != null && home.getVisibility() == View.VISIBLE,
                work != null && work.getVisibility() == View.VISIBLE);
        View button = activity.findViewById(target.buttonId);
        if (target == current || button == null) return false;
        Runnable loud = InterfaceSounds.quiet(button);
        button.performClick();
        loud.run();
        UiSoundscape.play(activity, Haptics.Event.CONFIRM);
        return currentOf(activity) != target;
    }

    /**
     * Shows or hides Games and Work; screens call it when they come back, since a library can appear while they are away.
     * On Home's own screens Games stays: Home opens before its first library is saved (a new PC, cleared data), and
     * a hidden current tab left the bar without it and sent Up from the shelves to PCs.
     */
    public static void refresh(Activity activity) {
        Destination current = currentOf(activity);
        boolean own = current == Destination.HOME || current == Destination.WORK;
        View home = activity.findViewById(R.id.shell_home);
        if (home != null) home.setVisibility(own || homeAvailable(activity) ? View.VISIBLE : View.GONE);
        // Home reads what its PC offers itself (HomeDestinations).
        View work = activity.findViewById(R.id.shell_work);
        if (work != null && !switchesInPlace(activity)) work.setVisibility(ShellPc.offersWork() ? View.VISIBLE : View.GONE);
        PcPicker.refresh(activity);
    }

    /**
     * Right past the last tab goes on along the top row, for a remote that has no other way to reach those controls, and
     * the row's end is the wall the last tab was. Focus skips what is hidden on the way; the wall is at the last shown now,
     * so call it again when that one comes or goes.
     */
    public static void linkTopRow(Activity activity, int... ids) {
        linkTopRow(activity.getWindow().getDecorView(), ids);
    }

    /** The PC picker or split screen's button beside it came or went: the top row's end is another one. */
    public static void onPicker(View picker) {
        if (picker.getParent() instanceof ShellTopBar) linkTopRow((View) picker.getParent(), R.id.home_search, R.id.home_split, R.id.home_pc);
    }

    private static void linkTopRow(View top, int... ids) {
        ViewGroup tabs = top.findViewById(R.id.shell_bar_items);
        if (tabs == null || tabs.getChildCount() == 0) return;
        View previous = tabs.getChildAt(tabs.getChildCount() - 1);
        View wall = previous;
        for (int id : ids) {
            View next = top.findViewById(id);
            if (next == null) continue;
            // Split screen's button is no part of the row until there are two PCs for it.
            if (id == R.id.home_split && next.getVisibility() != View.VISIBLE) continue;
            previous.setNextFocusRightId(id);
            next.setNextFocusLeftId(previous.getId());
            previous = next;
            if (next.getVisibility() == View.VISIBLE) wall = next;
        }
        wall.setNextFocusRightId(wall.getId());
    }

    /** The control of the top row straight above {@code from}: the selected tab, or one of {@code ids} where shown. */
    public static View nearestInTopRow(Activity activity, View from, int... ids) {
        ViewGroup tabs = activity.findViewById(R.id.shell_bar_items);
        View best = null;
        // A phone has its destinations at the foot, not over the page.
        if (tabs != null && GlassForm.of(activity) != GlassForm.PHONE) {
            for (int i = 0; i < tabs.getChildCount(); i++) {
                if (tabs.getChildAt(i).isSelected()) best = tabs.getChildAt(i);
            }
        }
        int centre = centreAcross(from);
        int distance = best == null ? Integer.MAX_VALUE : Math.abs(centreAcross(best) - centre);
        for (int id : ids) {
            View view = activity.findViewById(id);
            if (view == null || view.getVisibility() != View.VISIBLE) continue;
            int d = Math.abs(centreAcross(view) - centre);
            if (d < distance) {
                distance = d;
                best = view;
            }
        }
        return best;
    }

    private static int centreAcross(View view) {
        int[] where = new int[2];
        view.getLocationInWindow(where);
        return where[0] + view.getWidth() / 2;
    }

    private static Destination destinationOf(@IdRes int id) {
        for (Destination destination : Destination.values()) {
            if (destination.buttonId == id) return destination;
        }
        throw new IllegalArgumentException("Not a destination: " + id);
    }

    /** Games and Work are one page. */
    private static Destination page(Destination destination) {
        return destination == Destination.WORK ? Destination.HOME : destination;
    }

    /** Home has both Games and Work; the pages below it, a PC's library too, have neither. */
    private static boolean switchesInPlace(Activity activity) {
        return activity.findViewById(R.id.home_work_area) != null;
    }

    /** Opens {@code target} from {@code current}, replacing the current screen unless it is the root. */
    public static void open(Activity activity, Destination current, Destination target) {
        if (page(target) != page(current)) {
            go(activity, current, target, asked(activity, target));
        } else if (page(target) == Destination.HOME && !switchesInPlace(activity)) {
            up(activity, target);
        }
    }

    /** From a page below Games up to every PC's games. */
    public static void up(Activity activity) {
        up(activity, Destination.HOME);
    }

    private static void up(Activity activity, Destination target) {
        // The page is under this one, or starts now.
        activity.startActivity(asked(activity, target).addFlags(Intent.FLAG_ACTIVITY_CLEAR_TOP | Intent.FLAG_ACTIVITY_SINGLE_TOP));
        activity.finish();
    }

    /** The press says Games, whichever of the two the PC had last. */
    private static Intent asked(Activity activity, Destination target) {
        Intent intent = intentFor(activity, target);
        return target == Destination.HOME ? intent.putExtra(ConsoleHomeActivity.EXTRA_OPEN_GAMES, true) : intent;
    }

    private static void go(Activity activity, Destination current, Destination target, Intent intent) {
        Destination root = root(activity);
        if (page(target) == root) {
            intent.addFlags(Intent.FLAG_ACTIVITY_CLEAR_TOP | Intent.FLAG_ACTIVITY_SINGLE_TOP);
        }
        activity.startActivity(intent);
        // The root stays under whatever it opens; any other destination makes way for the next.
        if (page(current) != root) {
            activity.finish();
        }
    }

    /** Back from {@code current}: to the root, or out of the app when {@code current} is the root. */
    public static void leave(Activity activity, Destination current) {
        if (page(current) == root(activity)) {
            activity.finish();
        } else {
            go(activity, current, root(activity), intentFor(activity, root(activity)));
        }
    }

    /**
     * Makes system Back leave a destination the shell way. On the root it falls through to the activity's
     * own Back, so a launcher screen still moves its task to the back instead of being destroyed.
     */
    public static void installBack(ComponentActivity activity, Destination current) {
        activity.getOnBackPressedDispatcher().addCallback(activity, new OnBackPressedCallback(true) {
            @Override
            public void handleOnBackPressed() {
                if (page(current) == root(activity)) {
                    // Let the activity's own Back run, then take Back over again for the next press.
                    setEnabled(false);
                    activity.getOnBackPressedDispatcher().onBackPressed();
                    setEnabled(true);
                } else {
                    leave(activity, current);
                }
            }
        });
    }

    /** Back on a TV returns to Games in the bar. A second press leaves even during the scroll.
     * Later callbacks, such as a search's, still come first. */
    public static void installBackToTop(ComponentActivity activity, RecyclerView list) {
        if (GlassForm.of(activity) != GlassForm.TELEVISION) return;
        activity.getOnBackPressedDispatcher().addCallback(activity, new OnBackPressedCallback(true) {
            @Override
            public void handleOnBackPressed() {
                View bar = activity.findViewById(R.id.shell_bar);
                View tab = bar == null ? null : ShellFocus.currentTab(bar);
                if (!list.isShown() || !list.canScrollVertically(-1)) {
                    setEnabled(false);
                    activity.getOnBackPressedDispatcher().onBackPressed();
                    setEnabled(true);
                    return;
                }
                if (tab != null) tab.requestFocus();
                // scrollToPosition takes effect on the next layout. Until then, let a second Back through.
                setEnabled(false);
                list.scrollToPosition(0);
                OneShotPreDrawListener.add(list, () -> setEnabled(true));
            }
        });
    }
}

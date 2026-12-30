package com.limelight.console;

import android.app.Activity;
import android.preference.PreferenceManager;
import android.view.View;
import android.view.ViewGroup;
import android.widget.LinearLayout;

import com.google.android.material.button.MaterialButton;
import com.limelight.R;
import com.limelight.ui.ActionSheet;
import com.limelight.ui.GlassForm;

import java.util.ArrayList;
import java.util.Arrays;
import java.util.List;
import java.util.function.Consumer;
import java.util.function.IntConsumer;
import java.util.function.Supplier;

/**
 * The View sheet on Home: grid, list or rows, grouping, sort order and card size. Changes apply once the
 * sheet closes so trying several choices costs a single rebuild.
 */
public final class HomeViewSheet {
    private final Activity activity;
    private ActionSheet viewSheet;

    HomeViewSheet(Activity activity) {
        this.activity = activity;
    }

    /** Opens the View sheet if not already showing; saves and recreates the activity on close when changed. */
    void show(Supplier<HomeView> current, Consumer<HomeView> setView, HomeModel model, boolean television) {
        if (viewSheet != null) {
            return;
        }
        final HomeView before = current.get();
        final Consumer<HomeView> persist = updated -> {
            HomeView previous = current.get();
            setView.accept(updated);
            updated.save(PreferenceManager.getDefaultSharedPreferences(activity),
                    previous.layout != updated.layout, previous.group != updated.group);
        };
        // Off a phone the panel hangs under its button, at the end of the first heading.
        ActionSheet sheet = GlassForm.of(activity) == GlassForm.PHONE
                ? new ActionSheet(activity, activity.getString(R.string.home_view))
                : ActionSheet.under(activity, activity.getString(R.string.home_view),
                        activity.findViewById(R.id.console_view));
        viewSheet = sheet;
        // A TV's panel hangs under View with no room below: its parts go in two columns so the whole sheet fits with
        // nothing to scroll. Phones and tablets keep one column.
        LinearLayout[] columns = television ? sheet.addColumns(2) : null;
        LinearLayout left = columns == null ? null : columns[0];
        LinearLayout right = columns == null ? null : columns[1];
        if (GlassForm.of(activity) == GlassForm.PHONE && activity instanceof ConsoleHomeActivity) {
            sheet.addAction(R.drawable.ic_library, activity.getString(R.string.console_all_games_title)).setOnClickListener(v -> {
                sheet.dismiss();
                activity.startActivity(new android.content.Intent(activity, ((ConsoleHomeActivity) activity).allGamesActivity()));
            });
        }
        addSection(sheet, left, R.string.home_view_layout);
        // A list's lines have one size, so Size shows only for the covers' layouts.
        View[] sizeSection = new View[2];
        addChoices(sheet, left, new int[] {R.drawable.ic_library, R.drawable.ic_view_list, R.drawable.ic_view_rows},
                new int[] {R.string.home_view_layout_grid, R.string.home_view_layout_list, R.string.home_view_layout_rows},
                current.get().layout.ordinal(), at -> {
                    HomeView next = current.get().with(HomeView.Layout.values()[at]);
                    com.limelight.ui.PluginStore.saveLibrary(activity, next.layout.name().toLowerCase(java.util.Locale.ROOT));
                    persist.accept(next);
                    for (View part : sizeSection) {
                        part.setVisibility(next.layout == HomeView.Layout.LIST ? View.GONE : View.VISIBLE);
                    }
                });
        addSection(sheet, left, R.string.home_view_group);
        HomeView.Group[] groups = HomeView.offeredGroups(model.hasCollections(), model.hasInstallationSplit());
        int[] groupIcons = new int[groups.length];
        int[] groupLabels = new int[groups.length];
        for (int i = 0; i < groups.length; i++) {
            groupIcons[i] = groupIcon(groups[i]);
            groupLabels[i] = groupLabel(groups[i]);
        }
        // Collection chosen while no PC names any shows by store, and says so.
        addChoices(sheet, left, groupIcons, groupLabels, Math.max(0, Arrays.asList(groups).indexOf(current.get().group)),
                at -> persist.accept(current.get().with(groups[at])));
        addSection(sheet, right, R.string.home_view_sort);
        addSortChoices(activity, sheet, right, current, persist, model.hasPlaytime());
        sizeSection[0] = addSection(sheet, right, R.string.home_view_size);
        sizeSection[1] = addSizes(sheet, right, current.get().size, size -> persist.accept(current.get().with(size)));
        for (View part : sizeSection) {
            part.setVisibility(current.get().layout == HomeView.Layout.LIST ? View.GONE : View.VISIBLE);
        }
        if (com.limelight.ui.PluginSession.supported()) {
            sheet.addAction(R.drawable.ic_tune, activity.getString(R.string.plugin_title)).setOnClickListener(v -> {
                sheet.dismiss();
                com.limelight.ui.PluginsActivity.open(activity);
            });
        }
        sheet.setOnClosed(() -> {
            viewSheet = null;
            HomeView after = current.get();
            if (!after.equals(before) && !activity.isFinishing() && !activity.isDestroyed()) {
                after.save(PreferenceManager.getDefaultSharedPreferences(activity));
                activity.recreate();
            }
        });
        sheet.show();
    }

    /** Dismisses an open View sheet without triggering a recreate when the activity is tearing down. */
    void dismiss() {
        ActionSheet sheet = viewSheet;
        viewSheet = null;
        if (sheet != null) {
            sheet.setOnClosed(null);
            if (sheet.isShowing()) sheet.dismiss();
        }
    }

    /**
     * Layout and Card size for a PC's own list, in the sheet itself: the same words and pictures as Home's, without Rows,
     * which are Home's shelves. {@code lines} says whether the list stands as lines now; {@code choose} saves and shows a choice.
     */
    public static void addLibraryChoices(ActionSheet sheet, boolean lines, HomeView.Size size,
                                         Consumer<HomeView.Layout> chooseLayout, Consumer<HomeView.Size> chooseSize) {
        sheet.addSection(R.string.home_view_layout);
        View[] sizeSection = new View[2];
        addChoices(sheet, null, new int[] {R.drawable.ic_library, R.drawable.ic_view_list},
                new int[] {R.string.home_view_layout_grid, R.string.home_view_layout_list}, lines ? 1 : 0, at -> {
                    chooseLayout.accept(at == 0 ? HomeView.Layout.GRID : HomeView.Layout.LIST);
                    for (View part : sizeSection) part.setVisibility(at == 0 ? View.VISIBLE : View.GONE);
                });
        // As on Home: a list's lines have one size.
        sizeSection[0] = sheet.addSection(R.string.home_view_size);
        sizeSection[1] = addSizes(sheet, null, size, chooseSize);
        for (View part : sizeSection) part.setVisibility(lines ? View.GONE : View.VISIBLE);
    }

    private static LinearLayout addSizes(ActionSheet sheet, ViewGroup column, HomeView.Size size, Consumer<HomeView.Size> choose) {
        return addChoices(sheet, column,
                new int[] {R.drawable.ic_view_size_small, R.drawable.ic_view_size_medium, R.drawable.ic_view_size_large},
                new int[] {R.string.home_view_size_small, R.string.home_view_size_medium, R.string.home_view_size_large},
                size.ordinal(), at -> choose.accept(HomeView.Size.values()[at]));
    }

    private static int groupIcon(HomeView.Group group) {
        return group == HomeView.Group.STORE ? R.drawable.ic_view_group_store
                : group == HomeView.Group.TYPE ? R.drawable.ic_view_group_type
                : group == HomeView.Group.COLLECTION ? R.drawable.ic_folder
                : group == HomeView.Group.INSTALLATION ? R.drawable.ic_download : R.drawable.ic_view_group_none;
    }

    private static int groupLabel(HomeView.Group group) {
        return group == HomeView.Group.STORE ? R.string.home_view_group_store
                : group == HomeView.Group.TYPE ? R.string.home_view_group_type
                : group == HomeView.Group.COLLECTION ? R.string.home_view_group_collection
                : group == HomeView.Group.INSTALLATION ? R.string.home_view_group_installation : R.string.home_view_group_none;
    }

    /** A heading in one of the sheet's columns, or in the sheet itself for null. */
    private static View addSection(ActionSheet sheet, ViewGroup column, int title) {
        return column == null ? sheet.addSection(title) : sheet.addSection(column, title);
    }

    /**
     * Sort by: Title, Last played or Play time, one row. Choosing the one already chosen turns its order around, as a
     * column header does; the chosen one's arrow shows which way. One row, not two, so the sheet still fits a TV whole.
     * A PC's own list offers the same row for the same choice ({@code column} null: in the sheet itself); {@code playtime}
     * says whether Play time is offered.
     */
    public static void addSortChoices(Activity activity, ActionSheet sheet, ViewGroup column, Supplier<HomeView> current,
                                      Consumer<HomeView> setView, boolean playtime) {
        // Play time only while some PC sends it, as Group by offers Collection only with collections.
        List<HomeView.Sort> sorts = new ArrayList<>(Arrays.asList(HomeView.Sort.TITLE, HomeView.Sort.LAST_PLAYED));
        if (playtime) sorts.add(HomeView.Sort.PLAYTIME);
        sorts.add(HomeView.Sort.HOST_ORDER);
        LinearLayout row = sheet.addToggleRow(column);
        MaterialButton[] toggles = new MaterialButton[sorts.size()];
        Runnable mark = () -> {
            HomeView now = current.get();
            HomeView.Sort shown = sorts.contains(now.sort) ? now.sort : HomeView.Sort.TITLE;
            for (int i = 0; i < toggles.length; i++) {
                boolean chosen = sorts.get(i) == shown;
                toggles[i].setChecked(chosen);
                toggles[i].setIconResource(!chosen ? sortIcon(sorts.get(i))
                        : now.order == HomeView.Order.ASCENDING ? R.drawable.ic_expand_less : R.drawable.ic_expand_more);
                String label = activity.getString(sortLabel(sorts.get(i)));
                toggles[i].setContentDescription(!chosen ? label : label + ", " + activity.getString(
                        now.order == HomeView.Order.ASCENDING
                                ? R.string.home_view_order_ascending : R.string.home_view_order_descending));
            }
        };
        for (int i = 0; i < toggles.length; i++) {
            final HomeView.Sort sort = sorts.get(i);
            toggles[i] = sheet.addToggle(row, sortIcon(sort), activity.getString(sortLabel(sort)), false);
            toggles[i].setOnClickListener(v -> {
                HomeView now = current.get();
                HomeView.Sort shown = sorts.contains(now.sort) ? now.sort : HomeView.Sort.TITLE;
                HomeView next = sort == shown
                        ? now.with(sort).with(now.order == HomeView.Order.ASCENDING
                                ? HomeView.Order.DESCENDING : HomeView.Order.ASCENDING)
                        : now.with(sort);
                setView.accept(next);
                mark.run();
            });
        }
        mark.run();
    }

    private static int sortIcon(HomeView.Sort sort) {
        return sort == HomeView.Sort.TITLE ? R.drawable.ic_view_list
                : sort == HomeView.Sort.LAST_PLAYED ? R.drawable.ic_refresh
                : sort == HomeView.Sort.HOST_ORDER ? R.drawable.ic_library : R.drawable.ic_timer;
    }

    private static int sortLabel(HomeView.Sort sort) {
        return sort == HomeView.Sort.TITLE ? R.string.home_view_sort_title
                : sort == HomeView.Sort.LAST_PLAYED ? R.string.home_view_sort_last_played
                : sort == HomeView.Sort.HOST_ORDER ? R.string.home_view_sort_host_order : R.string.home_view_sort_playtime;
    }

    /** One choice of the View sheet: a row of toggles of which exactly one is on; the row is returned. */
    private static LinearLayout addChoices(ActionSheet sheet, ViewGroup column, int[] icons, int[] labels,
                                           int chosen, IntConsumer choose) {
        LinearLayout row = sheet.addToggleRow(column);
        MaterialButton[] toggles = new MaterialButton[labels.length];
        for (int i = 0; i < labels.length; i++) {
            final int at = i;
            toggles[i] = sheet.addToggle(row, icons[i], sheet.getContext().getString(labels[i]), i == chosen);
            toggles[i].setOnClickListener(v -> {
                for (int j = 0; j < toggles.length; j++) toggles[j].setChecked(j == at);
                choose.accept(at);
            });
        }
        return row;
    }
}

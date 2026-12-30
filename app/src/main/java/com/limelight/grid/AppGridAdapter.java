package com.limelight.grid;

import android.content.Context;
import android.graphics.Bitmap;
import android.os.Handler;
import android.os.Looper;
import android.view.View;
import android.view.ViewGroup;
import android.widget.ImageView;
import android.widget.ProgressBar;
import android.widget.TextView;

import com.limelight.AppView;
import com.limelight.LimeLog;
import com.limelight.R;
import com.google.android.material.color.MaterialColors;
import com.limelight.computers.GameAction;
import com.limelight.console.HomeView;
import com.limelight.ui.GlassForm;
import com.limelight.console.LibraryOrder;
import com.limelight.grid.assets.ArtMemory;
import com.limelight.grid.assets.CachedAppAssetLoader;
import com.limelight.grid.assets.DiskAssetLoader;
import com.limelight.grid.assets.MemoryAssetLoader;
import com.limelight.grid.assets.NetworkAssetLoader;
import com.limelight.nvstream.http.ComputerDetails;
import com.limelight.nvstream.http.NvApp;

import java.util.ArrayList;
import java.util.Collection;
import java.util.Collections;
import java.util.Comparator;
import java.util.HashSet;
import java.util.IdentityHashMap;
import java.util.List;
import java.util.Locale;
import java.text.Normalizer;
import java.util.Set;
import java.util.regex.Pattern;

/**
 * Grid adapter rendering a host's app library with search filtering, hidden-app toggling,
 * sorting, playtime metadata, and cached box-art loading.
 */
@SuppressWarnings("unchecked")
public class AppGridAdapter extends GenericGridAdapter<AppView.AppObject> {
    private static final int ART_WIDTH_PX = 300;
    private static final int SMALL_WIDTH_DP = 104;
    private static final int LARGE_WIDTH_DP = 160;
    private static final float HIDDEN_ALPHA = 0.45f;
    private static final Pattern COMBINING_MARKS = Pattern.compile("\\p{M}+");
    private static final Comparator<AppView.AppObject> HOST_COMPARATOR =
            Comparator.comparing((AppView.AppObject app) -> !app.isRunning)
                    .thenComparing((lhs, rhs) -> lhs.app.compareForDisplay(rhs.app));
    /** The covers that step back while one has the selection. */
    private final Handler mainHandler = new Handler(Looper.getMainLooper());

    private ComputerDetails computer;
    private final String uniqueId;
    private boolean showHiddenApps;
    private LibraryView view;
    private String searchQuery = "";
    private double scalingDivisor = 1.0;

    private CachedAppAssetLoader loader;
    private Set<Integer> hiddenAppIds = new HashSet<>();
    private ArrayList<AppView.AppObject> allApps = new ArrayList<>();
    private boolean hostSorted = true;
    private final java.util.Map<String, String> normalizedTitles = new java.util.HashMap<>();
    /** The sort chosen for Home, which this PC's list follows; by title A to Z the list stays in the PC's order. */
    private HomeView.Sort sort = HomeView.Sort.TITLE;
    private HomeView.Order order = HomeView.Order.ASCENDING;
    /** When and how long this PC says each app was played, by app id; an app it says nothing about is absent. */
    private java.util.Map<Integer, Long> lastPlayed = Collections.emptyMap();
    private java.util.Map<Integer, Long> playtimeMinutes = Collections.emptyMap();

    public AppGridAdapter(Context context, ComputerDetails computer, String uniqueId, boolean showHiddenApps) {
        super(context, layoutOf(LibraryView.read(context)));

        this.computer = computer;
        this.uniqueId = uniqueId;
        this.showHiddenApps = showHiddenApps;

        view = LibraryView.read(context);
        updateLayout(context);
    }

    public void updateHiddenApps(Set<Integer> newHiddenAppIds, boolean hideImmediately) {
        this.hiddenAppIds.clear();
        this.hiddenAppIds.addAll(newHiddenAppIds);

        for (AppView.AppObject app : allApps) {
            app.isHidden = hiddenAppIds.contains(app.app.getAppId());
        }
        notifyDataSetChanged();
    }

    public void setSearchQuery(String query) {
        String normalized = normalizeSearch(query);
        if (normalized.equals(searchQuery)) return;
        searchQuery = normalized;
        rebuildVisibleItems();
    }

    public void setShowHiddenApps(boolean show) {
        if (showHiddenApps == show) return;
        showHiddenApps = show;
        rebuildVisibleItems();
    }

    public int getLibraryCount() {
        int count = 0;
        for (AppView.AppObject app : allApps) {
            if (showHiddenApps || !app.isHidden) count++;
        }
        return count;
    }

    private static String normalizeSearch(String value) {
        String raw = value == null ? "" : value;
        return COMBINING_MARKS.matcher(Normalizer.normalize(raw, Normalizer.Form.NFD))
                .replaceAll("").toLowerCase(Locale.ROOT).trim();
    }

    private String normalizedTitle(String name) {
        String cached = normalizedTitles.get(name);
        if (cached == null) {
            cached = normalizeSearch(name);
            normalizedTitles.put(name, cached);
        }
        return cached;
    }

    private boolean isVisible(AppView.AppObject app) {
        return (showHiddenApps || !app.isHidden) &&
                (searchQuery.isEmpty() || normalizedTitle(app.app.getAppName()).contains(searchQuery));
    }

    private static int layoutOf(LibraryView view) {
        return view.size == HomeView.Size.SMALL ? R.layout.app_grid_item_small : R.layout.app_grid_item;
    }

    /** The layout and size chosen for every PC's list ({@link LibraryView}); the list shows them at once. */
    public void setView(LibraryView next) {
        boolean lines = showsRows();
        boolean resized = next.size != view.size;
        view = next;
        if (resized) updateLayout(context);
        // A cover's height is set as it is bound: a card kept from the other size would keep that one's.
        if (resized || showsRows() != lines) notifyDataSetChanged();
    }

    public LibraryView view() {
        return view;
    }

    public void updateLayout(Context context) {
        int dpi = context.getResources().getDisplayMetrics().densityDpi;
        int dp = view.size == HomeView.Size.SMALL ? SMALL_WIDTH_DP : LARGE_WIDTH_DP;

        double scalingDivisor = ART_WIDTH_PX / (dp * (dpi / 160.0));
        if (scalingDivisor < 1.0) {
            // We don't want to make them bigger before draw-time
            scalingDivisor = 1.0;
        }
        this.scalingDivisor = scalingDivisor;
        LimeLog.info("Art scaling divisor: " + scalingDivisor);

        rebuildLoader();

        // This will trigger the view to reload with the new layout
        setLayoutId(layoutOf(view));
    }

    /** Refreshes the bound PC details and recreates the asset loader when its reachability endpoint changes. */
    public void updateComputer(ComputerDetails updated) {
        if (updated == null) return;
        if (Looper.myLooper() != Looper.getMainLooper()) {
            mainHandler.post(() -> updateComputer(updated));
            return;
        }
        ComputerDetails previous = this.computer;
        boolean endpointChanged = com.limelight.nativeapi.HostEndpoint.endpointChanged(previous, updated);
        this.computer = updated;
        if (endpointChanged && loader != null) {
            rebuildLoader();
        }
        notifyDataSetChanged();
    }

    private void rebuildLoader() {
        if (loader != null) {
            // Shut down the replaced loader's thread pools without wiping shared memory cache.
            loader.shutdown();
        }

        ArtMemory.watch(context);
        this.loader = new CachedAppAssetLoader(computer, scalingDivisor,
                new NetworkAssetLoader(context, uniqueId),
                new MemoryAssetLoader(),
                new DiskAssetLoader(context),
                // Without artwork the tile shows its title on the cover's own surface.
                Bitmap.createBitmap(1, 1, Bitmap.Config.ARGB_8888));
    }

    public boolean coversPending() {
        return loader != null && loader.coversPending();
    }

    public void cancelQueuedOperations() {
        if (loader == null) return;
        loader.cancelForegroundLoads();
        loader.cancelBackgroundLoads();
    }

    /** Tears down worker pools owned by this adapter when its Activity is destroyed. */
    public void destroy() {
        if (loader != null) {
            loader.shutdown();
        }
    }

    /** The sort chosen for Home ({@link HomeView}); the list is put in it at once. */
    public void setSort(HomeView.Sort sort, HomeView.Order order) {
        if (this.sort == sort && this.order == order) return;
        this.sort = sort;
        this.order = order;
        notifyDataSetChanged();
    }

    /** When (seconds since the epoch) and how long (minutes) this PC says its apps were played, each by app id. */
    public void setPlayed(java.util.Map<Integer, Long> lastPlayed, java.util.Map<Integer, Long> playtimeMinutes) {
        if (this.lastPlayed.equals(lastPlayed) && this.playtimeMinutes.equals(playtimeMinutes)) return;
        this.lastPlayed = lastPlayed;
        this.playtimeMinutes = playtimeMinutes;
        if (sort != HomeView.Sort.TITLE && sort != HomeView.Sort.HOST_ORDER) notifyDataSetChanged();
    }

    /** Whether this PC says how long any app of its list was played: the list can be sorted by play time. */
    public boolean hasPlaytime() {
        for (AppView.AppObject app : allApps) {
            if (playtimeMinutes.containsKey(app.app.getAppId())) return true;
        }
        return false;
    }

    /** The running game first, then the host's order. */
    private static void sortByHost(List<AppView.AppObject> list) {
        Collections.sort(list, HOST_COMPARATOR);
    }

    private static void insertSortedByHost(List<AppView.AppObject> list, AppView.AppObject app) {
        int pos = Collections.binarySearch(list, app, HOST_COMPARATOR);
        if (pos < 0) {
            pos = -pos - 1;
        } else {
            while (pos < list.size() && HOST_COMPARATOR.compare(list.get(pos), app) == 0) {
                pos++;
            }
        }
        list.add(pos, app);
    }

    /**
     * The running game first, then the order the sort chosen for Home gives this PC's list ({@link LibraryOrder#ofPc}):
     * the host's order by title A to Z, or when the shared code cannot answer.
     */
    private void sortList(List<AppView.AppObject> list) {
        sortByHost(list);
        if ((sort == HomeView.Sort.TITLE || sort == HomeView.Sort.HOST_ORDER) && order == HomeView.Order.ASCENDING) {
            hostSorted = true;
            return;
        }
        List<LibraryOrder.Facts> facts = new ArrayList<>(list.size());
        for (AppView.AppObject app : list) {
            int id = app.app.getAppId();
            facts.add(new LibraryOrder.Facts(app.app.getAppName(), lastPlayed.get(id), playtimeMinutes.get(id)));
        }
        int[] places = LibraryOrder.ofPc(facts, sort, order);
        if (places == null) {
            hostSorted = true;
            return;
        }
        List<AppView.AppObject> sorted = new ArrayList<>(list.size());
        for (int at : places) {
            if (list.get(at).isRunning) sorted.add(list.get(at));
        }
        for (int at : places) {
            if (!list.get(at).isRunning) sorted.add(list.get(at));
        }
        list.clear();
        list.addAll(sorted);
        hostSorted = false;
    }

    private void stageAddedApps(Collection<AppView.AppObject> apps) {
        for (AppView.AppObject app : apps) {
            app.isHidden = hiddenAppIds.contains(app.app.getAppId());
            allApps.add(app);
            if (isVisible(app)) {
                loader.queueCacheLoad(app.app);
            }
        }
    }

    /** Adds a batch of apps, sorting and notifying observers once. */
    public void addApps(Collection<AppView.AppObject> apps) {
        if (apps == null || apps.isEmpty()) return;
        stageAddedApps(apps);
        notifyDataSetChanged();
    }

    /** Removes a batch of apps in linear time without notifying observers until the caller flushes. */
    public void removeApps(Collection<AppView.AppObject> apps) {
        if (apps == null || apps.isEmpty()) return;
        Set<AppView.AppObject> toRemove = Collections.newSetFromMap(new IdentityHashMap<>(apps.size()));
        toRemove.addAll(apps);
        allApps.removeAll(toRemove);
        itemList.removeAll(toRemove);
    }

    /** Applies batched additions and removals, sorting and notifying at most once when {@code notify} is true. */
    public void applyAppChanges(Collection<AppView.AppObject> added, Collection<AppView.AppObject> removed, boolean notify) {
        removeApps(removed);
        if (added != null && !added.isEmpty()) {
            stageAddedApps(added);
        }
        if (notify) {
            notifyDataSetChanged();
        }
    }

    public void addApp(AppView.AppObject app) {
        // Update hidden state
        app.isHidden = hiddenAppIds.contains(app.app.getAppId());

        // Always add the app to the all apps list
        // The host's order while apps arrive one by one; the chosen sort follows in notifyDataSetChanged.
        if (hostSorted) {
            insertSortedByHost(allApps, app);
        } else {
            allApps.add(app);
            sortByHost(allApps);
        }

        // Add the app to the adapter data if it's not hidden
        if (isVisible(app)) {
            // Queue a request to fetch this bitmap into cache
            loader.queueCacheLoad(app.app);

            // Add the app to our sorted list
            if (hostSorted) {
                insertSortedByHost(itemList, app);
            } else {
                itemList.add(app);
                sortByHost(itemList);
            }
        }
        hostSorted = true;
    }

    /** A snapshot of the full catalogue, including apps omitted from the visible grid. */
    public List<AppView.AppObject> getAllApps() {
        return new ArrayList<>(allApps);
    }

    @Override
    public void notifyDataSetChanged() {
        sortList(allApps);
        rebuildVisibleItems();
    }

    private void rebuildVisibleItems() {
        itemList.clear();
        for (AppView.AppObject app : allApps) {
            if (isVisible(app)) itemList.add(app);
        }
        super.notifyDataSetChanged();
    }

    @Override
    public void clear() {
        super.clear();
        allApps.clear();
        normalizedTitles.clear();
        hostSorted = true;
    }

    /** Whether the games stand as lines ({@link LibraryView#lines}). A search must not turn a poster wall into a list under the
     * pointer: the whole library counts, not what was found in it. */
    public boolean showsRows() {
        // Asked for every card: the whole catalogue is not walked for each search result while nothing is hidden.
        int games = searchQuery.isEmpty() ? getCount()
                : showHiddenApps || hiddenAppIds.isEmpty() ? allApps.size() : getLibraryCount();
        return view.lines(games, context.getResources().getConfiguration().fontScale);
    }

    public int rowColumns(float widthDp) {
        float fontScale = Math.max(1f, context.getResources().getConfiguration().fontScale);
        int target = GlassForm.of(context) == GlassForm.TELEVISION ? 380 : 320;
        int columns = Math.max(1, (int) (widthDp / (target * fontScale)));
        return Math.min(columns, Math.max(2, searchQuery.isEmpty() ? getCount() : getLibraryCount()));
    }

    @Override int itemLayout() {
        return showsRows() ? R.layout.app_grid_item_row : super.itemLayout();
    }

    // GridView holds on to scrap when a poll crosses the row/poster threshold, or a choice changes the cards.
    @Override public int getViewTypeCount() { return 3; }
    @Override public int getItemViewType(int position) {
        return showsRows() ? 1 : view.size == HomeView.Size.SMALL ? 2 : 0;
    }

    private void bindRow(View card, TextView title, AppView.AppObject obj, int roleLabel) {
        title.setText(obj.app.getAppName());
        boolean tv = GlassForm.of(context) == GlassForm.TELEVISION;
        float dp = context.getResources().getDisplayMetrics().density;
        boolean largeType = context.getResources().getConfiguration().fontScale > 1.3f;
        int art = tv ? 96 : largeType ? 56 : view.size == HomeView.Size.SMALL ? 72 : 88;
        View thumbnail = card.findViewById(R.id.library_thumbnail);
        ViewGroup.LayoutParams media = thumbnail.getLayoutParams();
        media.width = Math.round(art * dp);
        media.height = Math.round(art * 1.5f * dp);
        ViewGroup.LayoutParams more = card.findViewById(R.id.grid_more).getLayoutParams();
        more.width = more.height = Math.round((tv ? 72 : 48) * dp);

        TextView state = card.findViewById(R.id.library_item_state);
        int word = stateWord(obj);
        boolean playable = word == 0 && roleLabel == 0 && obj.app.getControl() == NvApp.Control.NONE
                && GameAction.accessProblem(computer, true) == 0
                && computer.hasPermission(ComputerDetails.PERMISSION_LIST) && !computer.hasRunningGame();
        if (playable) word = R.string.library_play;
        state.setVisibility(word == 0 ? View.GONE : View.VISIBLE);
        if (word != 0) {
            state.setText(word);
            int color = MaterialColors.getColor(state, playable ? androidx.appcompat.R.attr.colorPrimary
                    : com.google.android.material.R.attr.colorOnSurfaceVariant);
            state.setTextColor(color);
            setIcon(state, playable ? R.drawable.ic_glass_play : 0, 16);
            state.setCompoundDrawableTintList(android.content.res.ColorStateList.valueOf(color));
        }
    }

    private void setIcon(TextView line, int resource, int dp) {
        android.graphics.drawable.Drawable icon = resource == 0 ? null
                : androidx.core.content.ContextCompat.getDrawable(context, resource);
        if (icon != null) {
            int size = Math.round(dp * context.getResources().getDisplayMetrics().density);
            icon = icon.mutate();
            icon.setBounds(0, 0, size, size);
        }
        line.setCompoundDrawablesRelative(icon, null, null, null);
    }

    @Override
    public void populateView(View parentView, ImageView imgView, ProgressBar prgView, TextView txtView, AppView.AppObject obj) {
        // Let the cached asset loader handle it
        loader.populateImageView(obj.app, imgView, txtView);

        if (parentView instanceof com.limelight.ui.GridCover) ((com.limelight.ui.GridCover) parentView).reset();
        // A hidden game, shown on request, stands back.
        float art = obj.isHidden ? HIDDEN_ALPHA : 1f;
        imgView.setAlpha(art);
        txtView.setAlpha(art);

        TextView roleView = parentView.findViewById(R.id.grid_role);
        TextView title = parentView.findViewById(R.id.library_item_title);
        TextView name = parentView.findViewById(R.id.grid_name);
        if (name != null) {
            name.setText(obj.app.getAppName());
            name.setVisibility(GlassForm.of(context) == GlassForm.TELEVISION ? View.GONE : View.VISIBLE);
            name.setAlpha(art);
        }
        NvApp.Role role = obj.app.getRole();
        int roleLabel = roleLabel(obj.app);
        if (title != null) {
            bindRow(parentView, title, obj, roleLabel);
            roleView.setCompoundDrawableTintList(roleView.getTextColors());
        }
        roleView.setVisibility(roleLabel == 0 ? View.GONE : View.VISIBLE);
        if (roleLabel != 0) {
            roleView.setText(roleLabel);
            setIcon(roleView, role == NvApp.Role.REMOTE_MONITOR ? R.drawable.ic_remote_monitor : R.drawable.ic_input_only,
                    title != null ? 16 : view.size == HomeView.Size.SMALL ? 10 : 12);
        }
        // A row's chip stands beside its small cover, a grid's on it.
        if (txtView instanceof com.limelight.ui.NoArtTile) {
            ((com.limelight.ui.NoArtTile) txtView).setFoot(roleLabel == 0 || title != null ? 0 : footOf(roleView));
        }

        parentView.setActivated(obj.isRunning);
        TextView status = parentView.findViewById(R.id.grid_status);
        bindStatus(status, obj);
        String description = obj.app.getAppName();
        if (roleLabel != 0) {
            description = context.getString(R.string.library_item_description, description, roleView.getText());
        }
        if (obj.isRunning || obj.isHidden) {
            description = context.getString(R.string.library_item_description, description, status.getText());
        }
        parentView.setContentDescription(description);
    }

    /** The room a chip takes at a cover's foot, with its margin on both sides. */
    private static int footOf(TextView chip) {
        int free = View.MeasureSpec.makeMeasureSpec(0, View.MeasureSpec.UNSPECIFIED);
        chip.measure(free, free);
        return chip.getMeasuredHeight() + 2 * ((ViewGroup.MarginLayoutParams) chip.getLayoutParams()).bottomMargin;
    }

    /**
     * A game's state: a green dot on a running game's cover. The word stays the view's text, for screen readers and the hero's line;
     * a hidden game has no dot and stands back instead.
     */
    public static void bindStatus(TextView status, AppView.AppObject obj) {
        status.setVisibility(obj.isRunning ? View.VISIBLE : View.GONE);
        status.setActivated(obj.isRunning);
        int word = stateWord(obj);
        status.setText(word == 0 ? "" : status.getContext().getString(word));
    }

    /** Running, Hidden, both, or 0 for neither. */
    public static int stateWord(AppView.AppObject obj) {
        return obj.isRunning ? (obj.isHidden ? R.string.app_running_hidden : R.string.app_running) : obj.isHidden ? R.string.app_hidden : 0;
    }

    static int roleLabel(NvApp app) {
        if (app.getControl() == NvApp.Control.DISCONNECT_MONITOR) return R.string.stream_end_monitor;
        if (app.getControl() == NvApp.Control.DISCONNECT_INPUT) return R.string.stream_end_input;
        if (app.getRole() == NvApp.Role.REMOTE_MONITOR) return R.string.role_view_only;
        if (app.getRole() == NvApp.Role.INPUT_ONLY) return R.string.role_input_only;
        return 0;
    }
}

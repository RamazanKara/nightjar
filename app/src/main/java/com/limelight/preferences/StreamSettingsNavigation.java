package com.limelight.preferences;

import android.content.Context;
import android.content.Intent;
import android.content.SharedPreferences;
import android.os.Build;
import android.os.Bundle;
import android.os.Handler;
import android.view.Display;
import android.view.KeyEvent;
import android.view.View;
import android.widget.ListView;

import androidx.appcompat.widget.SearchView;

import com.limelight.PcView;
import com.limelight.R;
import com.limelight.ui.ShellBar;

import java.util.ArrayList;
import java.util.HashMap;
import java.util.HashSet;
import java.util.Map;
import java.util.Set;

/**
 * Two-pane focus coordination, TV rail selection/preview, search query state, back-stack
 * navigation, and fragment transaction orchestration for {@link StreamSettings}.
 */
final class StreamSettingsNavigation {
    private static final String MORE_STATE_PREFS = "SettingsScreenState";
    private static final String MORE_STATE_OPEN = "more_open";

    private final StreamSettings activity;
    PreferenceConfiguration previousPrefs;
    /** The shell root when Settings opened, and whether the bar opened it; see finishSettings. */
    ShellBar.Destination startRoot;
    int previousDisplayId = Display.INVALID_DISPLAY;
    int previousDisplayPixelCount;
    /** The next right-pane list takes focus: a section was opened by the D-pad, or a result or deep link picked a row. */
    boolean enterPane;
    /** The section shown is the one a wide page has to show, not one that was picked. */
    boolean unpicked;
    private boolean firstFocusPlaced;
    private boolean swallowReturnKeyUp;
    private boolean swallowEnterKeyUp;
    /** The row each section's pane had selected when focus last left it, so entering it again returns there. */
    private final Map<String, Integer> paneSelection = new HashMap<>();
    String returnSearchSection;
    String returnQuickRow;
    /** The section Back just left for a phone's list, whose row takes the focus there. */
    String leftSection;
    /** The query search showed last, which opening search again brings back with its results; empty once cleared. */
    String lastSearchQuery = "";
    private boolean changingQuery;
    boolean stateSaved;
    boolean renderPending;
    private boolean searchPending;
    private final Handler navigationHandler = new Handler();
    private final Runnable searchUpdate = this::renderSearch;
    private final Runnable sectionPreview = this::runSectionPreview;
    StreamSettingsDisplayOptions.DisplayCapabilities displayCapabilities;
    private StreamSettings.SettingsFragment.DecoderWidthProbe cachedDecoderProbe;
    private Integer cachedDecoderResW;

    synchronized Integer cachedDecoderWidth(StreamSettings.SettingsFragment.DecoderWidthProbe probe) {
        return cachedDecoderProbe == probe ? cachedDecoderResW : null;
    }

    synchronized void cacheDecoderWidth(StreamSettings.SettingsFragment.DecoderWidthProbe probe, int width) {
        cachedDecoderProbe = probe;
        cachedDecoderResW = width;
    }

    private synchronized void invalidateHardwareCache() {
        displayCapabilities = null;
        cachedDecoderProbe = null;
        cachedDecoderResW = null;
    }

    StreamSettingsNavigation(StreamSettings activity) {
        this.activity = activity;
    }

    private void runSectionPreview() {
        String key = activity.previewSection;
        activity.previewSection = null;
        if (key != null && activity.searchQuery.isEmpty()) showSection(key);
    }

    /** A section or overview row behind More settings is about to show (a link, a search result): the fold opens for this visit. */
    void unfoldRailFor(String row) {
        if (row != null && StreamSettings.RAIL_FOLDED.contains(row)) activity.moreOpen.add(StreamSettings.RAIL);
    }

    /** More settings was chosen: the rows below it show or go, and the choice is kept for the next visit. */
    void toggleRail() {
        boolean open = !activity.moreOpen.remove(StreamSettings.RAIL);
        if (open) activity.moreOpen.add(StreamSettings.RAIL);
        rememberMore(StreamSettings.RAIL, open);
        // The pane cannot keep showing a section whose row just went: it goes back to the first one.
        if (!open && activity.twoPane && activity.searchQuery.isEmpty()
                && activity.section != null && StreamSettings.RAIL_FOLDED.contains(activity.section)) {
            showSection(defaultSection());
            return;
        }
        applyRailFold();
        markSection();
    }

    void applyRailFold() {
        android.app.Fragment fragment = activity.getFragmentManager()
                .findFragmentById(activity.twoPane ? R.id.settings_sections : R.id.stream_settings);
        if (fragment instanceof StreamSettings.RootFragment) ((StreamSettings.RootFragment) fragment).applyFold();
    }

    /** The section the right pane shows before one is picked: Essentials, the first row of the list. */
    private String defaultSection() {
        return SettingsEssentials.SECTION;
    }

    void reloadSettings() {
        reloadSettings(true);
    }

    private void reloadSettings(boolean refreshOptions) {
        navigationHandler.removeCallbacks(searchUpdate);
        navigationHandler.removeCallbacks(sectionPreview);
        activity.previewSection = null;
        searchPending = false;
        if (activity.isFinishing() || activity.isDestroyed()) return;
        if (stateSaved) {
            renderPending = true;
            return;
        }
        activity.section = StreamSettings.normalizeSection(activity.section);
        if (activity.twoPane && activity.section == null) {
            activity.section = defaultSection();
            unpicked = true;
        }
        // A section behind More settings shows with its row: the fold is open while it does, and on a phone when Back
        // returns from it to the list.
        if (activity.searchQuery.isEmpty()) unfoldRailFor(activity.section);
        applyRailFold();
        Display active = PreferenceConfiguration.activeDisplay(activity);
        if (active == null) active = activity.getWindowManager().getDefaultDisplay();
        int displayId = active != null ? active.getDisplayId() : Display.INVALID_DISPLAY;
        Display.Mode mode = active != null ? active.getMode() : null;
        int pixelCount = mode != null ? mode.getPhysicalWidth() * mode.getPhysicalHeight() : 0;
        boolean displayChanged = previousDisplayId != Display.INVALID_DISPLAY
                && (displayId != previousDisplayId || pixelCount != previousDisplayPixelCount);
        previousDisplayId = displayId;
        previousDisplayPixelCount = pixelCount;
        if (displayChanged) {
            invalidateHardwareCache();
        }
        android.app.FragmentManager fragments = activity.getFragmentManager();
        boolean needSections = activity.twoPane && fragments.findFragmentById(R.id.settings_sections) == null;
        // Search results count as one page, so typing does not bring the pane in again on every key.
        if (activity.rail != null) activity.rail.enterPane(activity.searchQuery.isEmpty() ? String.valueOf(activity.section) : "");
        boolean wantRoot = activity.section == null && activity.searchQuery.isEmpty();
        android.app.Fragment current = fragments.findFragmentById(R.id.stream_settings);
        if (!wantRoot && !displayChanged && current instanceof StreamSettings.SettingsFragment
                && !current.isRemoving() && ((StreamSettingsFragment) current).isInitialized()) {
            if (needSections) {
                fragments.beginTransaction().add(R.id.settings_sections, new StreamSettings.RootFragment()).commit();
            }
            ((StreamSettingsFragment) current).switchSectionInPlace(activity.section, refreshOptions);
        } else {
            android.app.FragmentTransaction transaction = fragments.beginTransaction();
            if (needSections) {
                transaction.add(R.id.settings_sections, new StreamSettings.RootFragment());
            }
            transaction.replace(R.id.stream_settings, wantRoot ?
                    new StreamSettings.RootFragment() : StreamSettings.SettingsFragment.forSection(activity.section)).commit();
        }
        activity.ui.updateHeader();
        markSection();
        // Rows More settings just unfolded reach the list with its next pass (PreferenceGroupAdapter queues it): the
        // section's row is marked once it is there.
        ListView sections = listOf(R.id.settings_sections);
        if (activity.twoPane && sections != null) {
            sections.post(() -> { if (!activity.isFinishing() && !activity.isDestroyed()) markRail(); });
        }
    }

    /** The preference list of the fragment in a pane, or null while it has no view. */
    ListView listOf(int container) {
        android.app.Fragment fragment = activity.getFragmentManager().findFragmentById(container);
        View view = fragment == null ? null : fragment.getView();
        return view == null ? null : view.findViewById(android.R.id.list);
    }

    /** The list of sections: the left pane, or the whole screen while a phone shows the overview. */
    ListView sectionList() {
        return listOf(activity.twoPane ? R.id.settings_sections : R.id.stream_settings);
    }

    /** The view holding focus in this screen's tree, which is set before the window reports focus. */
    private View focusOwner() {
        return activity.findViewById(android.R.id.content).findFocus();
    }

    private boolean inContentPane(View view) {
        for (android.view.ViewParent parent = view == null ? null : view.getParent(); parent != null; parent = parent.getParent()) {
            if (parent instanceof View && ((View) parent).getId() == R.id.stream_settings) return true;
        }
        return false;
    }

    /** Marks the section the right pane shows in the list of sections. */
    void markSection() {
        placeFirstFocus();
        markRail();
    }

    /** Marks the shown section's row in the list beside it, and moves TV's bar to it. */
    private void markRail() {
        String row = markedRow();
        android.app.Fragment fragment = activity.getFragmentManager().findFragmentById(R.id.settings_sections);
        if (activity.twoPane && fragment instanceof StreamSettings.RootFragment) {
            ((StreamSettings.RootFragment) fragment).mark(row);
        }
        if (activity.rail != null) {
            ListView list = listOf(R.id.settings_sections);
            activity.rail.setList(list);
            activity.rail.mark(list == null ? -1 : StreamSettings.RootFragment.positionOf(list, row));
        }
    }

    /** With the D-pad, the list of sections starts on the section shown, not on its first row: one row is highlighted from the start. */
    void placeFirstFocus() {
        ListView list = activity.twoPane && !firstFocusPlaced ? listOf(R.id.settings_sections) : null;
        // Not before the list has focus: a selected row moves a list that overflows, and nothing needs it yet.
        if (list == null || list.getAdapter() == null || !list.hasFocus()) return;
        int position = StreamSettings.RootFragment.positionOf(list, markedRow());
        // In touch mode nothing is selected: the first D-pad press, which leaves it, places it (onCreate's listener).
        // The section shown is no longer the rail's first row, so the list's own pick on leaving would be another.
        if (position < 0 || list.isInTouchMode()) return;
        firstFocusPlaced = true;
        if (list.getChildCount() > 0) selectInPlace(list, position);
        else androidx.core.view.OneShotPreDrawListener.add(list, () -> selectInPlace(list, position));
    }

    /**
     * Selects a row without moving it: setSelection puts it at the list's top, so a rail that fits its screen opened scrolled,
     * Presets cut in half, with Video below it selected. A row off screen still comes into view.
     */
    static void selectInPlace(ListView list, int position) {
        View row = list.getChildAt(position - list.getFirstVisiblePosition());
        if (row == null || row.getTop() < list.getListPaddingTop() || row.getBottom() > list.getHeight() - list.getListPaddingBottom()) {
            list.setSelection(position);
        } else {
            int top = row.getTop();
            list.setSelectionFromTop(position, top - list.getListPaddingTop());
            // A row bound again before the list's next layout (a new summary, the mark) makes the list forget where the row should
            // stand, and a rail longer than its screen jumped to its end. Put back before anything is drawn.
            androidx.core.view.OneShotPreDrawListener.add(list, () -> {
                View now = list.getChildAt(position - list.getFirstVisiblePosition());
                if (now != null && list.getSelectedItemPosition() == position && now.getTop() != top) list.scrollListBy(now.getTop() - top);
            });
        }
    }

    /**
     * The section the right pane shows: search results are no section, so no row stands for them. A row with no page of its
     * own (Presets, Profiles) can hold the ring beside this mark: the ring says where focus is, the pill what is on the right.
     */
    String markedRow() {
        return activity.searchQuery.isEmpty() ? activity.section : null;
    }

    /** Moves focus from the content pane back to the section it shows. */
    private void focusSectionList() {
        ListView list = sectionList();
        if (list == null) return;
        ListView content = activity.twoPane ? listOf(R.id.stream_settings) : null;
        // Search results are not the section's rows: their position is not the one to come back to.
        if (content != null && activity.section != null && activity.section.equals(markedRow()) && content.hasFocus()) {
            paneSelection.put(activity.section, content.getSelectedItemPosition());
        }
        markSection();
        int position = StreamSettings.RootFragment.positionOf(list, markedRow());
        if (position >= 0) list.setSelection(position);
        list.requestFocus();
    }

    /** Moves focus into the right pane, onto the row it was left on or else its first focusable row. */
    void focusContentPane(ListView list) {
        android.widget.ListAdapter adapter = list.getAdapter();
        // Customized settings with nothing changed has no row to stand on: the focus stays where it shows.
        if (SettingsCustomized.showing(activity) && adapter != null
                && PaneFocus.target(-1, adapter.getCount(), adapter::isEnabled) < 0) return;
        // Taking the focus may scroll the list already: where it stood counts.
        boolean atTop = list.getFirstVisiblePosition() == 0;
        list.requestFocus();
        if (adapter == null) return;
        Integer remembered = activity.section == null ? null : paneSelection.get(activity.section);
        int position = PaneFocus.target(remembered == null ? -1 : remembered, adapter.getCount(), adapter::isEnabled);
        // setSelection puts the row at the list's top, and so does the list as it takes focus. For the first row that scrolled
        // its group's gap out of sight, and the list, now scrolled, laid its top fade over the row and took the top edge of its
        // ring (nightjar#7, Shield TV). The row stands at least the fade's length down instead, and stays in place below any
        // header card (e.g. Controller Studio) when the list is already at its top and the row fits in view.
        if (position >= 0) {
            int fade = list.getVerticalFadingEdgeLength();
            int offset = fade;
            View row = list.getChildAt(position - list.getFirstVisiblePosition());
            // A row the header leaves too little room for comes up just far enough to show whole.
            if (atTop && list.getFirstVisiblePosition() == 0 && row != null) {
                offset = Math.max(fade, Math.min(row.getTop() - list.getListPaddingTop(), StreamSettingsFragment.lowest(list, position)));
            } else if (atTop && list.isLaidOut() && position == PaneFocus.target(-1, adapter.getCount(), adapter::isEnabled)) {
                offset = StreamSettingsFragment.lowest(list, position);
            }
            list.setSelectionFromTop(position, offset);
            // ListView may apply its own selection after the initial focus transfer.
            // Keep the gap above the first row so the fade cannot cover its ring.
            if (position == 1 && list.getFirstVisiblePosition() > 0) {
                int firstOffset = offset;
                list.getViewTreeObserver().addOnPreDrawListener(new android.view.ViewTreeObserver.OnPreDrawListener() {
                    @Override public boolean onPreDraw() {
                        list.getViewTreeObserver().removeOnPreDrawListener(this);
                        if (list.hasFocus() && list.getFirstVisiblePosition() > 0 && list.getSelectedItemPosition() == position) {
                            list.scrollListBy(-firstOffset);
                            return false;
                        }
                        return true;
                    }
                });
            }
        }
    }

    /** Called when a section row is selected: the right pane follows after a short pause, so a fast scroll does not rebuild it per row. */
    void previewSection(String key) {
        if (!activity.twoPane || !activity.searchQuery.isEmpty()) return;
        navigationHandler.removeCallbacks(sectionPreview);
        // Back on the section already shown: nothing is pending any more.
        activity.previewSection = key.equals(activity.section) ? null : key;
        if (activity.previewSection != null) navigationHandler.postDelayed(sectionPreview, 100);
    }

    /**
     * The D-pad moved to a row of the list of sections. A row without a page drops a preview still on its way, or the pane
     * would change under it. While a preview is on its way the mark waits for it, and moves with the pane.
     */
    void sectionRowSelected(String key) {
        if (StreamSettings.normalizeSection(key) != null) {
            previewSection(key);
        } else {
            navigationHandler.removeCallbacks(sectionPreview);
            activity.previewSection = null;
        }
        if (activity.previewSection == null) markSection();
    }

    /** Opens a section from its row; {@code enter} moves focus into it, which is what Center does after the D-pad. */
    void activateSection(String key, boolean enter) {
        returnQuickRow = null;
        navigationHandler.removeCallbacks(sectionPreview);
        activity.previewSection = null;
        if (activity.twoPane && enter) {
            enterPane = true;
            if (key.equals(activity.section) && activity.searchQuery.isEmpty()) {
                ListView list = listOf(R.id.stream_settings);
                if (list != null) {
                    enterPane = false;
                    focusContentPane(list);
                }
                return;
            }
        }
        showSection(key);
    }

    /** Called by a content list when it is built: whether it takes focus (see {@link #enterPane}). */
    boolean takesFocus(boolean contentPane) {
        if (!activity.twoPane) return StreamSettings.isTelevision(activity);
        if (!contentPane) return StreamSettings.isTelevision(activity) && !enterPane;
        boolean enter = enterPane;
        enterPane = false;
        return enter;
    }

    void renderSearch() {
        searchPending = false;
        if (activity.isFinishing() || activity.isDestroyed()) return;
        if (stateSaved) {
            renderPending = true;
            return;
        }
        android.app.Fragment fragment = activity.getFragmentManager().findFragmentById(R.id.stream_settings);
        if (fragment instanceof StreamSettings.SettingsFragment && !activity.searchQuery.isEmpty()) {
            ((StreamSettings.SettingsFragment) fragment).filterPreferences();
            activity.ui.updateHeader();
            // The pane turned from a section into results in place: on a TV the search row takes the mark.
            markSection();
        } else {
            reloadSettings(false);
        }
    }

    void setSearchQuery(String query) {
        if (!query.isEmpty()) lastSearchQuery = query;
        changingQuery = true;
        activity.searchQuery = query;
        activity.searchView.setQuery(query, false);
        changingQuery = false;
        activity.searchView.clearFocus();
        activity.ui.showSearch(!query.isEmpty());
        reloadSettings(false);
    }

    /**
     * Focuses the search field, which a phone shows only then. A search left for a section or by Back comes back as it was, its
     * query and its results.
     */
    void openSearch() {
        if (activity.searchQuery.isEmpty() && !lastSearchQuery.isEmpty()) {
            activity.returnSearchQuery = null;
            returnSearchSection = null;
            setSearchQuery(lastSearchQuery);
        }
        activity.ui.showSearch(true);
        activity.ui.updateNavigation();
        activity.searchView.setIconified(false);
        activity.searchView.requestFocus();
    }

    void openSearchResult(String targetSection, String key) {
        returnQuickRow = null;
        activity.returnSearchQuery = activity.searchQuery;
        returnSearchSection = activity.section;
        unpicked = false;
        // The right pane always shows a section; a result that lives in the list of sections (the presets) keeps the one it had.
        if (targetSection != null || !activity.twoPane) {
            activity.section = targetSection;
        } else if (activity.section == null) {
            activity.section = defaultSection();
        }
        activity.searchResultKey = key;
        if (SettingRules.leavesWhenIdle(key)) activity.revealed.add(key);
        unfoldFor(targetSection, key);
        // A result that is a row of the overview itself (the presets) shows there.
        if (targetSection == null) unfoldRailFor(key);
        enterPane = activity.focusRow = activity.twoPane && inContentPane(focusOwner());
        setSearchQuery("");
    }

    void bindSearchView(SearchView searchView) {
        activity.ui.showSearch(!activity.searchQuery.isEmpty());
        searchView.setIconifiedByDefault(false);
        android.widget.TextView text = searchView.findViewById(androidx.appcompat.R.id.search_src_text);
        android.content.res.ColorStateList ink = text.getTextColors(), hint = text.getHintTextColors();
        androidx.core.widget.TextViewCompat.setTextAppearance(text, R.style.TextAppearance_Nightjar_Body);
        text.setTextColor(ink);
        text.setHintTextColor(hint);
        searchView.setQueryHint(activity.getString(R.string.settings_search_hint));
        searchView.setQuery(activity.searchQuery, false);
        searchView.clearFocus();
        searchView.setOnQueryTextListener(new SearchView.OnQueryTextListener() {
            @Override public boolean onQueryTextSubmit(String query) {
                navigationHandler.removeCallbacks(searchUpdate);
                renderSearch();
                searchView.clearFocus();
                return true;
            }

            @Override public boolean onQueryTextChange(String query) {
                if (changingQuery) return true;
                activity.searchQuery = query.trim();
                lastSearchQuery = activity.searchQuery;
                activity.returnSearchQuery = null;
                returnSearchSection = null;
                navigationHandler.removeCallbacks(searchUpdate);
                searchPending = true;
                navigationHandler.postDelayed(searchUpdate, 120);
                return true;
            }
        });
        // Once the focus has moved: while it moves, the field still counts as holding it.
        com.limelight.ui.GlassSurface field = activity.findViewById(R.id.settings_search_field);
        searchView.setOnQueryTextFocusChangeListener((view, focused) -> {
            // The ring stands around the whole field, not around the text in it.
            field.setFocusShown(focused);
            if (!focused) searchView.post(activity.ui::closeEmptySearch);
        });
    }

    /** The sections whose More row the user left open, kept between visits apart from the settings themselves. */
    Set<String> rememberedMore() {
        return activity.getSharedPreferences(MORE_STATE_PREFS, Context.MODE_PRIVATE)
                .getStringSet(MORE_STATE_OPEN, new HashSet<>());
    }

    /** Only the user's own choice is kept: a search result or link unfolding a section lasts for this visit. */
    void rememberMore(String section, boolean open) {
        rememberMore(activity, section, open);
    }

    static void rememberMore(Context context, String section, boolean open) {
        SharedPreferences state = context.getSharedPreferences(MORE_STATE_PREFS, Context.MODE_PRIVATE);
        Set<String> remembered = new HashSet<>(state.getStringSet(MORE_STATE_OPEN, new HashSet<>()));
        if (open) remembered.add(section);
        else remembered.remove(section);
        state.edit().putStringSet(MORE_STATE_OPEN, remembered).apply();
    }

    /**
     * What a search result or a link lands on has to be in the list: a row of a part of the controller chooses that part,
     * whether or not it folds, and any other folded row opens its section's More row.
     */
    void unfoldFor(String keySection, String key) {
        com.limelight.ui.ControllerPart part = StreamSettings.CONTROLLER_SECTION.equals(keySection)
                ? com.limelight.ui.ControllerPart.of(key) : null;
        if (part != null) activity.controllerPart = part;
        else if (keySection != null && StreamSettings.foldsInSection(activity, keySection, key)) activity.moreOpen.add(keySection);
    }

    void openQuickDetail(String section, String row) {
        boolean fromQuick = SettingsEssentials.SECTION.equals(activity.section) && activity.searchQuery.isEmpty();
        enterPane = activity.twoPane && inContentPane(focusOwner());
        showSection(section);
        if (fromQuick) returnQuickRow = row;
    }

    void showSection(String newSection) {
        returnQuickRow = null;
        newSection = StreamSettings.normalizeSection(newSection);
        if (!java.util.Objects.equals(newSection, activity.section)) unpicked = false;
        activity.section = newSection;
        if (activity.twoPane && !activity.searchQuery.isEmpty()) {
            // Picking a section ends the search; setSearchQuery shows the section.
            activity.returnSearchQuery = null;
            returnSearchSection = null;
            setSearchQuery("");
            return;
        }
        reloadSettings(false);
    }

    void navigateBack() {
        if (!activity.twoPane && activity.searchQuery.isEmpty() && activity.searchView.getVisibility() == View.VISIBLE) {
            activity.searchView.clearFocus();
            activity.ui.showSearch(false);
            activity.ui.updateNavigation();
            // Back to what opened it. By touch this asks for nothing: the button takes no focus there.
            activity.findViewById(R.id.settings_search_button).requestFocus();
        } else if (!activity.searchQuery.isEmpty()) {
            setSearchQuery("");
        } else if (returnQuickRow != null) {
            activity.searchResultKey = returnQuickRow;
            activity.focusRow = activity.twoPane && !activity.findViewById(R.id.stream_settings).isInTouchMode();
            showSection(SettingsEssentials.SECTION);
        } else if (activity.returnSearchQuery != null) {
            String query = activity.returnSearchQuery;
            activity.section = returnSearchSection;
            activity.returnSearchQuery = null;
            returnSearchSection = null;
            setSearchQuery(query);
        } else if (activity.twoPane && inContentPane(focusOwner())) {
            focusSectionList();
        } else if (!activity.twoPane && activity.section != null) {
            leftSection = activity.section;
            showSection(null);
        } else {
            finishSettings();
        }
    }

    /** A recreated activity gets back the fragments of the layout it had; the other layout has no place for them. */
    void dropMisplacedPanes() {
        android.app.FragmentManager fragments = activity.getFragmentManager();
        android.app.Fragment sections = fragments.findFragmentById(R.id.settings_sections);
        android.app.Fragment content = fragments.findFragmentById(R.id.stream_settings);
        android.app.FragmentTransaction transaction = fragments.beginTransaction();
        boolean changed = false;
        if (!activity.twoPane && sections != null) {
            transaction.remove(sections);
            changed = true;
        }
        // A wide screen's section that nobody picked would open inside it on a narrow one; the list shows instead.
        boolean unpicked = !activity.twoPane && activity.section == null && activity.searchQuery.isEmpty()
                && content instanceof StreamSettings.SettingsFragment;
        if (unpicked || (activity.twoPane && content instanceof StreamSettings.RootFragment)) {
            transaction.remove(content);
            changed = true;
        }
        if (changed) {
            transaction.commitAllowingStateLoss();
            fragments.executePendingTransactions();
        }
    }

    void flushPendingSearchBeforeSave() {
        // Save the screen for the latest query, including a last keystroke before rotation.
        navigationHandler.removeCallbacks(searchUpdate);
        if (searchPending) renderSearch();
        activity.getFragmentManager().executePendingTransactions();
        stateSaved = true;
    }

    void saveInstanceState(Bundle outState, String stateSection, String stateMoreOpen) {
        outState.putString(stateSection, activity.section);
        outState.putBoolean("unpicked", unpicked);
        outState.putString("search", activity.searchQuery);
        outState.putString("return_search", activity.returnSearchQuery);
        outState.putString("return_section", returnSearchSection);
        outState.putString("return_quick_row", returnQuickRow);
        outState.putString("last_search", lastSearchQuery);
        outState.putString("search_result", activity.searchResultKey);
        outState.putStringArrayList(stateMoreOpen, new ArrayList<>(activity.moreOpen));
        outState.putStringArrayList("revealed", new ArrayList<>(activity.revealed));
        outState.putInt("controller_part", activity.controllerPart.ordinal());
    }

    void onDestroy() {
        navigationHandler.removeCallbacksAndMessages(null);
        if (activity.rail != null) activity.rail.detach();
    }

    boolean handlePaneKeyBeforeSuper(KeyEvent event) {
        // Right (Left in RTL) from the list of sections enters the pane on a known row: the focus search would
        // pick whichever row is nearest, and the key's release must not reach the row that gets focus.
        int towardPane = activity.getResources().getConfiguration().getLayoutDirection() == View.LAYOUT_DIRECTION_RTL ?
                KeyEvent.KEYCODE_DPAD_LEFT : KeyEvent.KEYCODE_DPAD_RIGHT;
        if (activity.twoPane && event.getKeyCode() == towardPane && event.hasNoModifiers()) {
            if (event.getAction() == KeyEvent.ACTION_DOWN) {
                View owner = focusOwner();
                ListView sections = sectionList();
                ListView content = listOf(R.id.stream_settings);
                if (owner != null && sections != null && content != null && owner == sections && activity.searchQuery.isEmpty()) {
                    swallowEnterKeyUp = true;
                    if (event.getRepeatCount() == 0) {
                        // The pane follows the selected row after a pause: a press inside it opens the row's section.
                        if (activity.previewSection != null && !activity.previewSection.equals(activity.section)) activateSection(activity.previewSection, true);
                        else focusContentPane(content);
                    }
                    return true;
                }
            } else if (event.getAction() == KeyEvent.ACTION_UP && swallowEnterKeyUp) {
                swallowEnterKeyUp = false;
                return true;
            }
        }
        return false;
    }

    boolean handlePaneKeyAfterSuper(KeyEvent event) {
        // Left (Right in RTL) from the content pane returns to the list. A slider moves in the dialog that OK opens.
        int towardList = activity.getResources().getConfiguration().getLayoutDirection() == View.LAYOUT_DIRECTION_RTL ?
                KeyEvent.KEYCODE_DPAD_RIGHT : KeyEvent.KEYCODE_DPAD_LEFT;
        if (activity.twoPane && event.getKeyCode() == towardList) {
            if (event.getAction() == KeyEvent.ACTION_DOWN && inContentPane(focusOwner())) {
                swallowReturnKeyUp = true;
                if (event.getRepeatCount() == 0) focusSectionList();
                return true;
            }
            if (event.getAction() == KeyEvent.ACTION_UP && swallowReturnKeyUp) {
                swallowReturnKeyUp = false;
                return true;
            }
        }
        return false;
    }

    private void finishSettings() {
        // Language changes are handled via configuration changes in Android 13+,
        // so manual activity relaunching is no longer required.
        if (Build.VERSION.SDK_INT < Build.VERSION_CODES.TIRAMISU) {
            PreferenceConfiguration newPrefs = PreferenceConfiguration.readPreferences(activity);
            if (!newPrefs.language.equals(previousPrefs.language)) {
                activity.finish();
                // Restart the PC view to apply UI changes
                Intent intent = new Intent(activity, PcView.class);
                intent.setFlags(Intent.FLAG_ACTIVITY_CLEAR_TASK | Intent.FLAG_ACTIVITY_NEW_TASK);
                activity.startActivity(intent, null);
                return;
            }
        }
        // Turning Home on or off here moves the root; restart the task on the new one so Back does not
        // land on a screen that is no longer the first.
        ShellBar.Destination root = ShellBar.root(activity);
        if (root != startRoot) {
            activity.finish();
            activity.startActivity(ShellBar.intentFor(activity, root)
                    .addFlags(Intent.FLAG_ACTIVITY_NEW_TASK | Intent.FLAG_ACTIVITY_CLEAR_TASK));
            return;
        }
        if (activity.fromShell) {
            // Back from Settings opened by the bar goes to the root: Home, or the list of PCs when the app opens there.
            ShellBar.leave(activity, ShellBar.Destination.SETTINGS);
        } else {
            activity.finish();
        }
    }
}

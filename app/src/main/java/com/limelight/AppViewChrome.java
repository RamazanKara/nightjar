package com.limelight;

import android.os.Bundle;
import android.view.KeyEvent;
import android.view.MotionEvent;
import android.view.View;
import android.view.ViewGroup;
import android.widget.AbsListView;
import android.widget.TextView;

import com.limelight.computers.GameAction;
import com.limelight.console.ConsoleHomeActivity;
import com.limelight.console.HomeDestinations;
import com.limelight.console.HomeHints;
import com.limelight.console.HomeSettings;
import com.limelight.console.HomeView;
import com.limelight.console.HomeViewSheet;
import com.limelight.console.LibraryRecovery;
import com.limelight.console.PcPicker;
import com.limelight.console.ShellPc;
import com.limelight.grid.AppGridAdapter;
import com.limelight.nativeapi.KnownCapabilities;
import com.limelight.nvstream.http.ComputerDetails;
import com.limelight.nvstream.http.NvApp;
import com.limelight.ui.ActionSheet;
import com.limelight.ui.AdaptiveGridView;
import com.limelight.ui.GlassButton;
import com.limelight.ui.GlassForm;
import com.limelight.ui.Haptics;
import com.limelight.ui.InputSource;
import com.limelight.ui.LibraryAmbience;
import com.limelight.ui.PageHead;
import com.limelight.ui.PageMetrics;
import com.limelight.ui.SearchField;
import com.limelight.ui.ShellBar;
import com.limelight.ui.ShellFocus;
import com.limelight.ui.ShellFrame;

/**
 * One PC's library in the frame: the head with its name and tools, the state it is in, the search, and where the grid stands. The head
 * keeps its place over the grid; while searching, the field has it.
 */
final class AppViewChrome {
    /** Under the frame's bar, and what the grid keeps free over its first row: a focused cover's ring. */
    private static final int OVER_HEAD_DP = 8, OVER_GRID_DP = 12;
    private static final int UNDER_LAST_DP = 16;
    private final AppView view;

    private PageMetrics metrics;
    private LibraryAmbience ambience;
    private SearchField search;
    private ActionSheet libraryMenu;
    private LibraryRecovery recovery;
    private final KnownCapabilities.Listener offers = this::onOffers;
    private ShellFrame frame;
    private PageHead head;
    private InputSource hintSource;
    private int hintVendor;
    /** What the window and the frame's bars take. */
    private int left, top, right, bottom;
    /** What the grid keeps free: start, end, foot. */
    private int gridStart, gridEnd, gridFoot;

    AppViewChrome(AppView view) {
        this.view = view;
    }

    void restoreSearchState(Bundle savedInstanceState) {
        if (savedInstanceState.getBoolean("librarySearchVisible")) search.open(view.findViewById(R.id.home_search), view.searchQuery);
    }

    void saveSearchState(Bundle state) {
        state.putBoolean("librarySearchVisible", search.isOpen());
    }

    void onResume() {
        KnownCapabilities.observe(offers);
        refreshBar();
    }

    /** The bar follows the PC that Home names; Work here follows this page's. */
    void refreshBar() {
        ShellBar.refresh(view);
        updateWorkTab();
    }

    private void onOffers(String uuid) {
        view.runOnUiThread(() -> {
            if (view.computer != null && uuid.equals(view.computer.uuid)) updateWorkTab();
        });
    }

    /** Work stands in the bar while this PC offers it. Its page is Home's, the only one that can start a session. */
    void updateWorkTab() {
        View work = view.findViewById(R.id.shell_work);
        boolean offered = view.managerBinder != null && HomeDestinations.offered(view.computer);
        if (!offered && work.isFocused() && !work.isInTouchMode()) view.findViewById(R.id.shell_home).requestFocus();
        work.setVisibility(offered ? View.VISIBLE : View.GONE);
        if (view.computer != null) ShellPc.publishWork(view.computer.uuid, offered);
    }

    void onPause() {
        KnownCapabilities.removeObserver(offers);
        if (libraryMenu != null) libraryMenu.dismiss();
    }

    void onDestroy() {
        if (libraryMenu != null) {
            if (libraryMenu.isShowing()) libraryMenu.dismiss();
            libraryMenu = null;
        }
    }

    void setUpChrome() {
        metrics = PageMetrics.of(view);
        frame = view.findViewById(R.id.glass_host);
        head = view.findViewById(R.id.library_heading);
        recovery = view.findViewById(R.id.library_recovery);
        // Its games stand under Games. That one goes up to every PC's, and PCs to the list this page is usually opened from.
        ShellBar.install(view, ShellBar.Destination.HOME);
        view.findViewById(R.id.shell_work).setOnClickListener(v -> {
            Haptics.perform(v, Haptics.Kind.NAVIGATION);
            if (view.computer != null) ConsoleHomeActivity.openWork(view, view.computer.uuid);
        });
        view.findViewById(R.id.shell_pcs).setOnClickListener(v -> openPcList());
        view.findViewById(R.id.home_search).setOnClickListener(v -> openLibrarySearch());
        View refresh = view.findViewById(R.id.library_refresh);
        refresh.setOnClickListener(v -> view.refreshLibrary());
        View options = view.findViewById(R.id.library_options);
        options.setOnClickListener(v -> showLibraryOptions());
        for (View control : new View[] {options, refresh}) {
            androidx.appcompat.widget.TooltipCompat.setTooltipText(control, control.getContentDescription());
        }
        // The head already names this PC: the empty page starts with what is wrong.
        recovery.findViewById(R.id.console_empty_title).setVisibility(View.GONE);
        head.setTitle(view.getIntent().getStringExtra(AppView.NAME_EXTRA));
        android.graphics.drawable.GradientDrawable dot = new android.graphics.drawable.GradientDrawable();
        dot.setShape(android.graphics.drawable.GradientDrawable.OVAL);
        dot.setColor(com.google.android.material.color.MaterialColors.getColor(head, R.attr.glassOk));
        view.findViewById(R.id.library_resume_dot).setBackground(dot);
        showPcState(false);
        view.findViewById(R.id.library_resume_button).setOnClickListener(v -> {
            AppView.AppObject running = view.runningApp();
            if (running != null) view.play(running, v);
        });
        hintSource = InputSource.last() != null ? InputSource.last() : metrics.form == GlassForm.TELEVISION
                ? (com.limelight.ui.StreamMenuHint.hasGamepad() ? InputSource.PAD : InputSource.REMOTE) : InputSource.NONE;
        frame.getViewTreeObserver().addOnTouchModeChangeListener(touch -> {
            if (touch || hintSource != InputSource.NONE) return;
            onInput(InputSource.leavingTouch(com.limelight.ui.StreamMenuHint.hasGamepad(),
                    view.getResources().getConfiguration().keyboard == android.content.res.Configuration.KEYBOARD_QWERTY), 0);
        });
        search = new SearchField(view, new SearchField.Page() {
            @Override public void onSearch(boolean open) {
                place();
                if (!open) setQuery("");
            }
            @Override public void onQuery(String query) {
                setQuery(query);
            }
            @Override public boolean toResults() {
                View grid = view.findViewById(R.id.fragmentView);
                return grid != null && view.appGridAdapter != null && view.appGridAdapter.getCount() > 0 && grid.requestFocus();
            }
        });
        search.setOnMoved(this::place);
        View header = view.findViewById(R.id.library_games_header);
        header.addOnLayoutChangeListener((v, l, t, r, b, ol, ot, or, ob) -> {
            // From a layout listener: on the next turn, or the request is lost in this pass.
            if (b != ob) header.post(this::place);
        });
        // Last: the frame reports the safe area at once, and that needs everything in its place.
        frame.setSafeAreaListener((left, top, right, bottom) -> {
            this.left = left;
            this.top = top;
            this.right = right;
            this.bottom = bottom;
            place();
        });
    }

    private void setQuery(String query) {
        view.searchQuery = query;
        if (view.appGridAdapter != null) view.appGridAdapter.setSearchQuery(query);
        view.updateLibraryState();
    }

    private void openPcList() {
        view.startActivity(HomeSettings.pcList(view).addFlags(android.content.Intent.FLAG_ACTIVITY_CLEAR_TOP
                | android.content.Intent.FLAG_ACTIVITY_SINGLE_TOP));
        view.finish();
    }

    /** Keep the name and spoken connection state together, here and in the frame's picker. */
    void showPcState(boolean online) {
        String name = view.computer == null ? view.getIntent().getStringExtra(AppView.NAME_EXTRA) : view.computer.displayName();
        if (name != null) head.setTitle(name);
        int state = online ? R.string.pc_status_online
                : view.computer != null && view.computer.state == ComputerDetails.State.OFFLINE
                ? R.string.pc_offline : com.limelight.computers.Away.checkingText(view.computer);
        androidx.core.view.ViewCompat.setStateDescription(view.findViewById(R.id.page_title), view.getString(state));
        PcPicker.show(view, view.computer == null ? view.getIntent().getStringExtra(AppView.UUID_EXTRA) : view.computer.uuid, name, online);
    }

    /** The head, or the field that has its place, then the grid or what stands for it. */
    private void place() {
        int margin = metrics.marginPx();
        boolean searching = search.isOpen();
        gridStart = left + margin;
        gridEnd = right + margin;
        gridFoot = bottom + (metrics.phone() ? metrics.px(UNDER_LAST_DP) : HomeHints.room(metrics));
        search.place(left, top, right);
        head.place(left, right);
        head.setVisibility(searching ? View.GONE : View.VISIBLE);
        for (int id : new int[] {R.id.library_summary, R.id.library_status_banner, R.id.library_resume}) {
            ViewGroup.MarginLayoutParams line = (ViewGroup.MarginLayoutParams) view.findViewById(id).getLayoutParams();
            if (line.leftMargin == gridStart && line.rightMargin == gridEnd) continue;
            line.leftMargin = gridStart;
            line.rightMargin = gridEnd;
            view.findViewById(id).setLayoutParams(line);
        }
        View header = view.findViewById(R.id.library_games_header);
        int from = searching ? search.foot() : top + metrics.px(OVER_HEAD_DP);
        moveTo(header, from);
        int foot = from + (header.getHeight() == 0 ? metrics.px(OVER_HEAD_DP) : header.getHeight());
        moveTo(view.findViewById(R.id.appFragmentContainer), foot);
        recovery.place(left, foot, right, bottom);
        ((ViewGroup.MarginLayoutParams) view.findViewById(R.id.library_loading).getLayoutParams()).topMargin = frame.windowTop();
        HomeHints.place(view.findViewById(R.id.library_focus_status), metrics, left, right, bottom);
        applyGridPadding();
    }

    private static void moveTo(View part, int top) {
        ViewGroup.MarginLayoutParams at = (ViewGroup.MarginLayoutParams) part.getLayoutParams();
        if (at.topMargin == top) return;
        at.topMargin = top;
        part.setLayoutParams(at);
    }

    void applyGridPadding() {
        View grid = view.findViewById(R.id.fragmentView);
        if (grid == null) return;
        int over = metrics.px(OVER_GRID_DP);
        if (grid.getPaddingLeft() != gridStart || grid.getPaddingRight() != gridEnd || grid.getPaddingTop() != over || grid.getPaddingBottom() != gridFoot) {
            grid.setPadding(gridStart, over, gridEnd, gridFoot);
        }
    }

    /** The last input names the keys on the line: on the next input, with no animation. */
    private void onInput(InputSource source, int vendor) {
        if (source == null) return;
        InputSource.remember(source);
        if (source == hintSource && vendor == hintVendor) return;
        hintSource = source;
        hintVendor = vendor;
        if (ambience != null) {
            ambience.refresh();
            updateHints();
        }
    }

    void onTouchEvent(MotionEvent event) {
        if (event.getActionMasked() == MotionEvent.ACTION_DOWN) onInput(InputSource.of(event), 0);
    }

    void onGenericMotionEvent(MotionEvent event) {
        onInput(InputSource.of(event), event.getDevice() == null ? 0 : event.getDevice().getVendorId());
    }

    /** The keys' line, in the page's bottom margin; a phone's page says what its covers do. */
    private void updateHints() {
        boolean hints = !metrics.phone() && hintSource != InputSource.NONE && view.libraryStatus == 0
                && view.appGridAdapter != null && view.appGridAdapter.getCount() > 0;
        view.findViewById(R.id.library_focus_status).setVisibility(hints ? View.VISIBLE : View.GONE);
    }

    boolean onKeyEvent(KeyEvent event) {
        if (event.getAction() == KeyEvent.ACTION_DOWN) onInput(InputSource.of(event), InputSource.vendorOf(event));
        View topRow = frame.topRow();
        View banner = view.findViewById(R.id.library_retry_banner), resume = view.findViewById(R.id.library_resume_button);
        View tools = (View) view.findViewById(R.id.library_refresh).getParent();
        AbsListView grid = view.findViewById(R.id.fragmentView);
        // From the bar straight to the running game or the first cover; Up from there passes the head's tools.
        if (ShellFocus.downFromTopRow(event, topRow, resume, grid, recovery.firstAction())) return true;
        // From the head back to the cover that Up left.
        if (ShellFocus.downFromHead(event, tools, banner, resume, grid, recovery.firstAction())) return true;
        if (ShellFocus.downFromHead(event, banner, resume, grid)) return true;
        if (ShellFocus.downFromHead(event, resume, grid)) return true;
        if (event.getAction() == KeyEvent.ACTION_DOWN && event.hasNoModifiers() && event.getKeyCode() == KeyEvent.KEYCODE_DPAD_UP
                && grid != null && grid.hasFocus()) {
            int columns = grid instanceof android.widget.GridView ? ((android.widget.GridView) grid).getNumColumns() : 1;
            if (grid.getSelectedItemPosition() < Math.max(1, columns)) {
                if (search.isOpen()) return search.focus();
                for (View over : new View[] {resume, banner, view.findViewById(R.id.library_refresh)}) {
                    if (over.isShown() && over.requestFocus()) return true;
                }
            }
        }
        // Up from the head goes to the current destination, as on Home; a phone has those at the foot.
        return !metrics.phone() && (ShellFocus.upToCurrentTab(view, event, view.findViewById(R.id.library_games_header), topRow)
                || ShellFocus.upToCurrentTab(view, event, recovery, topRow));
    }

    /** What the game in focus is, then what the keys do on it. What OK does is what a tap does: the word promises nothing else. */
    private CharSequence focusLine(AppView.AppObject app) {
        if (view.computer == null || view.computer.state != ComputerDetails.State.ONLINE) return "";
        AdaptiveGridView grid = view.findViewById(R.id.fragmentView);
        String options = view.getString(R.string.console_hint_options);
        if (grid != null && grid.isActionMarked()) {
            CharSequence hint = HomeHints.line(view, hintSource, hintVendor, options, null);
            return hint == null ? "" : hint;
        }
        NvApp.Control control = app.app.getControl();
        boolean launch = control == NvApp.Control.NONE && !app.isRunning || control == NvApp.Control.TERMINATE;
        boolean allowed = GameAction.accessProblem(view.computer, launch) == 0
                && view.computer.hasPermission(ComputerDetails.PERMISSION_LIST);
        int action = control == NvApp.Control.TERMINATE ? GameAction.quitLabel(view.computer)
                : control == NvApp.Control.RESUME || app.isRunning ? R.string.applist_menu_resume
                : control == NvApp.Control.NONE ? R.string.library_play : R.string.console_hint_open;
        int state = AppGridAdapter.stateWord(app);
        CharSequence keys = HomeHints.line(view, hintSource, hintVendor,
                allowed ? view.getString(action) : null, options);
        android.text.SpannableStringBuilder line = new android.text.SpannableStringBuilder();
        if (state != 0 && !metrics.phone()) {
            line.append(view.getString(state));
            line.setSpan(new android.text.style.ForegroundColorSpan(com.google.android.material.color.MaterialColors.getColor(view.findViewById(R.id.library_focus_status), com.google.android.material.R.attr.colorOnSurfaceVariant)),
                    0, line.length(), android.text.Spanned.SPAN_EXCLUSIVE_EXCLUSIVE);
        }
        if (keys != null) {
            if (line.length() > 0) line.append("    ");
            line.append(keys);
        }
        return line;
    }

    /** Follow the selection for the head's name and the hints only: the page keeps one opaque canvas. */
    void setUpAmbience() {
        HomeHints.fade(view.findViewById(R.id.library_focus_status));
        ambience = new LibraryAmbience(metrics.phone() ? null : head.nameView(),
                metrics.phone() ? null : view.findViewById(R.id.library_focus_status));
        ambience.setLine(this::focusLine);
    }

    /** The first time the grid holds games: a PC's cached list reaches the adapter before the grid exists, a fresh one after. */
    void playEnterOnce(View grid) {
        if (view.enterPlayed || !(grid instanceof AdaptiveGridView)) return;
        view.enterPlayed = true;
        ((AdaptiveGridView) grid).playEnter();
    }

    void updateLibraryState() {
        if (search == null) return;
        int visible = view.appGridAdapter == null ? 0 : view.appGridAdapter.getCount();
        GlassForm form = metrics.form;
        head.setCount(visible == 0 ? null : java.text.NumberFormat.getIntegerInstance().format(visible));
        // A TV's covers have no names: the head has the one of the game the keys are on.
        head.setNamed(form == GlassForm.TELEVISION && visible > 0 && !view.appGridAdapter.showsRows());
        updateHints();
        updateResume();
        if (ambience != null) {
            if (visible == 0) {
                ambience.clear();
            } else {
                ambience.refresh();
                playEnterOnce(view.findViewById(R.id.fragmentView));
            }
        }
        view.findViewById(R.id.library_loading).setVisibility(view.loadingApps ? View.VISIBLE : View.GONE);
        String summary = view.appGridAdapter == null ? null
                : AppView.librarySummary(view.getResources(), view.searchQuery, view.showHiddenApps, visible, view.appGridAdapter.getLibraryCount());
        TextView summaryLine = view.findViewById(R.id.library_summary);
        if (summary == null) {
            summaryLine.setVisibility(View.GONE);
        } else {
            if (!summary.contentEquals(summaryLine.getText())) summaryLine.setText(summary);
            summaryLine.setVisibility(View.VISIBLE);
        }

        int message = view.libraryStatus;
        int action = R.string.library_retry;
        View.OnClickListener retry = v -> view.refreshLibrary();
        boolean localFilter = visible == 0 && view.appGridAdapter != null && !view.appGridAdapter.getAllApps().isEmpty();
        if (localFilter) {
            if (!view.searchQuery.trim().isEmpty()) {
                message = R.string.library_no_matches;
                action = R.string.library_clear_search;
                retry = v -> search.setQuery("");
            } else {
                message = R.string.library_all_hidden;
                action = R.string.library_show_hidden;
                retry = v -> view.setShowHiddenApps(true);
            }
        } else if (view.loadingApps && visible == 0) {
            message = R.string.library_loading;
        } else if (message == R.string.library_offline) {
            if (visible == 0) {
                message = R.string.console_pc_off_body;
                action = R.string.files_refresh;
            }
            if (view.canWake()) {
                action = R.string.console_empty_wake_pc;
                retry = v -> view.wakePc();
            }
        } else if (message == R.string.library_no_apps || message == R.string.library_nobody_playing || message == R.string.applist_permission_required) {
            action = R.string.library_refresh;
        }
        // Keep saved tiles readable and selectable on every form, including phones.
        boolean inline = message != 0 && visible > 0;
        boolean offered = message != 0 && (!view.loadingApps || localFilter);
        GlassButton bannerRetry = view.findViewById(R.id.library_retry_banner);
        boolean returnToGrid = recovery.hasFocus() || bannerRetry.hasFocus() && !(inline && offered);
        view.findViewById(R.id.library_status_banner).setVisibility(inline ? View.VISIBLE : View.GONE);
        TextView bannerText = view.findViewById(R.id.app_list_status_banner);
        if (inline) bannerText.setText(message == R.string.library_offline && form != GlassForm.TELEVISION
                ? R.string.console_host_offline : message);
        View panel = view.findViewById(R.id.library_status_panel);
        int visibility = message == 0 || inline ? View.GONE : View.VISIBLE;
        if (panel.getVisibility() != visibility) {
            panel.setVisibility(visibility);
            if (visibility == View.VISIBLE) com.limelight.ui.Motion.arrive(panel);
        }
        String pc = ((TextView) view.findViewById(R.id.page_title)).getText().toString();
        recovery.setOfflineHint(com.limelight.computers.Away.adviceText(view.computer, R.string.console_pc_off_body));
        recovery.bind(pc, inline ? 0 : message, !inline && offered ? action : 0, retry,
                localFilter ? null : v -> openPcList(), null);
        if (!inline && offered && action == R.string.console_empty_wake_pc) {
            recovery.offerCheck(v -> view.refreshLibrary());
        }
        // A wide translated button can otherwise squeeze the instructions down to a single character.
        boolean compact = form == GlassForm.PHONE && (message != R.string.library_offline
                || view.getResources().getConfiguration().fontScale > 1.3f);
        bannerRetry.setText(compact ? "" : view.getString(action));
        bannerRetry.setContentDescription(compact ? view.getString(action) : null);
        bannerRetry.setIconResource(!compact ? 0 : action == R.string.console_empty_wake_pc
                ? R.drawable.ic_glass_power : R.drawable.ic_refresh);
        bannerRetry.setOnClickListener(retry);
        bannerRetry.setVisibility(inline && offered ? View.VISIBLE : View.GONE);
        // An empty grid has nothing for a remote to land on: what can be done about it takes the focus.
        View focused = view.getCurrentFocus();
        if (!recovery.isInTouchMode() && !search.hasFocus()) {
            if (returnToGrid && visible > 0) {
                View grid = view.findViewById(R.id.fragmentView);
                if (grid != null) grid.requestFocus();
            } else if (offered && visible == 0 && (focused == null || focused.getId() == R.id.fragmentView)) {
                recovery.firstAction().requestFocus();
            }
        }
    }

    /** The running game, one press from coming back; a TV has it as its first cover. */
    private void updateResume() {
        AppView.AppObject running = metrics.form == GlassForm.TELEVISION || search.isOpen()
                || view.computer == null || view.computer.state != ComputerDetails.State.ONLINE
                || view.managerBinder == null ? null : view.runningApp();
        View resume = view.findViewById(R.id.library_resume);
        resume.setVisibility(running == null ? View.GONE : View.VISIBLE);
        if (running == null) return;
        TextView name = view.findViewById(R.id.library_resume_name);
        if (!running.app.getAppName().contentEquals(name.getText())) name.setText(running.app.getAppName());
    }

    boolean searchHasFocus() {
        return search.hasFocus();
    }

    void openLibrarySearch() {
        search.open(view.findViewById(R.id.home_search), "");
    }

    private void showLibraryOptions() {
        if (libraryMenu != null) return;
        ActionSheet sheet = new ActionSheet(view, view.getString(R.string.library_options));
        libraryMenu = sheet;
        sheet.addAction(view.showHiddenApps ? R.drawable.ic_visibility_off : R.drawable.ic_visibility,
                view.getString(view.showHiddenApps ? R.string.library_hide_hidden : R.string.library_show_hidden)).setOnClickListener(v -> {
            sheet.dismiss();
            view.setShowHiddenApps(!view.showHiddenApps);
        });
        if (view.appGridAdapter != null) {
            HomeViewSheet.addLibraryChoices(sheet, view.appGridAdapter.showsRows(), view.appGridAdapter.view().size,
                    layout -> setLibraryView(view.appGridAdapter.view().with(layout)),
                    size -> setLibraryView(view.appGridAdapter.view().with(size)));
        }
        // The sort chosen for Home orders this list too, and can be changed from here.
        sheet.addSection(R.string.home_view_sort);
        HomeView[] chosen = {view.librarySort()};
        HomeViewSheet.addSortChoices(view, sheet, null, () -> chosen[0], next -> {
            chosen[0] = next;
            view.setLibrarySort(next);
        }, view.appGridAdapter != null && view.appGridAdapter.hasPlaytime());
        sheet.setOnDismissListener(dialog -> libraryMenu = null);
        sheet.show();
    }

    private void setLibraryView(com.limelight.grid.LibraryView chosen) {
        chosen.save(view);
        view.applyLibraryView(chosen);
    }

    void navigateBack() {
        View grid = view.findViewById(R.id.fragmentView);
        if (grid instanceof com.limelight.ui.AdaptiveGridView && ((com.limelight.ui.AdaptiveGridView) grid).clearMarkedAction()) {
            return;
        }
        if (search.isOpen()) search.close();
        else view.finish();
    }

    void bindAmbience(AbsListView listView) {
        if (ambience == null) return;
        ambience.bind(listView, view.appGridAdapter);
        if (listView instanceof AdaptiveGridView) ((AdaptiveGridView) listView).setOnMarkChanged(ambience::refresh);
    }
}

/** Per-PC Games and Work, the bar's first two destinations, on Home. */
package com.limelight.console;

import android.app.Activity;
import android.content.Context;
import android.content.SharedPreferences;
import android.view.KeyEvent;
import android.view.View;
import android.widget.FrameLayout;
import android.widget.ScrollView;

import com.limelight.R;
import com.limelight.nativeapi.KnownCapabilities;
import com.limelight.nativeapi.NativeCapabilities;
import com.limelight.nvstream.http.ComputerDetails;
import com.limelight.nvstream.http.HostCapabilities;
import com.limelight.nvstream.http.PairingManager;
import com.limelight.nvstream.jni.NightjarJni;
import com.limelight.ui.Motion;
import com.limelight.ui.ShellBar;
import com.limelight.ui.ShellFocus;
import com.limelight.workstation.WorkFilePickerFragment;
import com.limelight.workstation.WorkHostState;
import com.limelight.workstation.WorkSessionController;
import com.limelight.workstation.WorkSubViews;
import com.limelight.workstation.WorkSurfaceHost;
import com.limelight.workstation.WorkToolbar;
import com.limelight.workstation.WorkWindowSwitcher;
import com.limelight.workstation.WorkspaceBinding;

import org.json.JSONException;

import java.util.Objects;
import java.util.function.Supplier;

/** A remembered selection can only choose a page. It never requests a connection or starts a game. */
public final class HomeDestinations {
    /** Real host-backed actions exposed inside the Work destination without inventing backend state. */
    public interface Actions {
        /** This PC, also while it doesn't answer, unless another one was chosen. */
        default ComputerDetails hostUnlessOtherChosen(String uuid) { return null; }
        default boolean canOpenDetails(ComputerDetails pc) { return false; }
        default void openDetails(ComputerDetails pc) { }
        default void recheck(ComputerDetails pc) { }
        default boolean canSwitchPc() { return false; }
        default boolean canOpenPcs() { return false; }
        default void openPcs(ComputerDetails pc) { }
    }

    interface BindingFactory {
        WorkspaceBinding create(Activity activity, long handle);
    }

    /** Creates the live Work session controller for the active PC; returning null keeps the unbound guidance. */
    public interface SessionFactory {
        WorkSessionController create(Activity activity, ComputerDetails pc,
                                     WorkSessionController.Host host);

        /** The session of the screen this one replaced goes on here: what follows it moves along. */
        default void moved(WorkSessionController session, ComputerDetails pc) { }
    }

    /** Where a session finds the home screen: the one in front, or none while Android recreates it. */
    static final class SessionHost implements WorkSessionController.Host {
        private HomeDestinations screen;

        SessionHost(HomeDestinations screen) {
            this.screen = screen;
        }

        @Override public void bindWorkState(WorkHostState state) {
            if (screen != null) screen.workView().bindHostState(state);
        }
        @Override public WorkToolbar toolbar() {
            return screen == null ? null : screen.workView().workToolbar();
        }
        @Override public WorkWindowSwitcher windowSwitcher() {
            return screen == null ? null : screen.workView().windowSwitcher();
        }
        @Override public WorkSurfaceHost primarySurfaceHost() {
            return screen == null ? null : screen.workView().primarySurfaceHost();
        }
        @Override public Context context() {
            return screen == null ? null : screen.activity;
        }
    }

    private final Activity activity;
    private final SharedPreferences choices;
    private final Supplier<ComputerDetails> current;
    private final Runnable changed;
    private final Actions actions;
    private final View tabs;
    private final View games, work;
    private final FrameLayout area;
    /** Work's page, built when it is first opened: most starts of the app never show it. */
    private WorkDestinationView workPage;
    private final KnownCapabilities.Listener observer;
    private BindingFactory bindingFactory = WorkspaceBinding::new;
    private SessionFactory sessionFactory;
    private WorkSessionController controller;
    private String controllerUuid;
    private SessionHost sessionHost = new SessionHost(this);
    private final KeptWorkSession kept;
    private String uuid;
    /** The PC the page was last shown for. */
    private String displayed;
    private boolean listening;
    private boolean available;
    private boolean showingWork;
    private boolean preferGames;
    /** The bar's Work was pressed on another page: open it as soon as the PC offers it. */
    private boolean preferWork;
    /** The PC that Work was asked for; null for the one in the selector. */
    private String preferredPc;
    private WorkspaceBinding binding;
    private long panelHandle;

    public HomeDestinations(Activity activity, Supplier<ComputerDetails> current, Runnable changed) {
        this(activity, current, changed, new Actions() { });
    }

    public HomeDestinations(Activity activity, Supplier<ComputerDetails> current, Runnable changed, Actions actions) {
        this.activity = activity;
        this.current = current;
        this.changed = changed;
        this.actions = actions == null ? new Actions() { } : actions;
        kept = KeptWorkSession.of(activity);
        // Kept out of settings, sync, saved instance state and the host's data.
        choices = activity.getSharedPreferences("home_destinations", Context.MODE_PRIVATE);
        tabs = activity.findViewById(R.id.shell_bar_items);
        games = activity.findViewById(R.id.shell_home);
        work = activity.findViewById(R.id.shell_work);
        work.setVisibility(View.GONE);
        area = activity.findViewById(R.id.home_work_area);
        games.setOnClickListener(v -> {
            // Games is where Games leads already: a press goes back to the top of it.
            if (showingWork) choose(false);
            else toTop.run();
        });
        work.setOnClickListener(v -> choose(true));
        observer = id -> activity.runOnUiThread(() -> {
            if (listening && id.equals(uuid)) refresh();
        });
    }

    void setBindingFactory(BindingFactory factory) {
        this.bindingFactory = factory == null ? WorkspaceBinding::new : factory;
    }

    /** Supplies the live Work session controller when the active PC advertises workstation.control.v1. */
    public void setSessionFactory(SessionFactory factory) {
        this.sessionFactory = factory;
    }

    WorkDestinationView workView() {
        if (workPage == null) workPage = buildWorkPage();
        return workPage;
    }

    private WorkDestinationView buildWorkPage() {
        ScrollView status = activity.findViewById(R.id.home_work_status);
        return new WorkDestinationView(activity, area, status, new WorkDestinationView.Callbacks() {
            @Override public void onDetails() {
                ComputerDetails pc = activeWorkPc();
                if (pc != null && HomeDestinations.this.actions.canOpenDetails(pc)) {
                    HomeDestinations.this.actions.openDetails(pc);
                }
            }
            @Override public void onRefresh() {
                ComputerDetails pc = activeWorkPc();
                if (pc == null) return;
                refresh();
                if (showingWork && Objects.equals(uuid, pc.uuid)) {
                    HomeDestinations.this.actions.recheck(pc);
                    workView().announceRechecked();
                }
            }
            @Override public void onGames() {
                choose(false);
            }
            @Override public void onPcs() {
                // Another PC can be chosen also while Work waits for its own.
                ComputerDetails waiting = shown();
                ComputerDetails pc = awaited(waiting) ? waiting : activeWorkPc();
                if (pc != null && HomeDestinations.this.actions.canOpenPcs()) {
                    HomeDestinations.this.actions.openPcs(pc);
                }
            }
        });
    }

    /** Lets go of the page's session; a page never opened has none. */
    private void unbindWork() {
        if (workPage != null && workPage.hostState() != null) workPage.bindHostState(null);
    }

    WorkSessionController sessionController() {
        return controller;
    }

    /** {@code workPc} is the PC that Work was asked for, or null for the one in the selector. */
    public void resume(boolean explicitGames, boolean explicitWork, String workPc) {
        preferGames = explicitGames;
        preferWork = explicitWork && !explicitGames;
        preferredPc = workPc;
        listening = true;
        KnownCapabilities.observe(observer);
        kept.screenResumed();
        refresh();
        if (controller != null && showingWork) controller.onResume();
    }

    /** Another PC was chosen on Work's page: that PC's Work, and the session of the one before ends. */
    void switchWork(String pc) {
        preferGames = false;
        preferWork = true;
        preferredPc = pc;
        refresh();
    }

    /** The PC whose Work was asked for is off: when it comes back, nobody waits for that any more. */
    void stopAsking() {
        preferWork = false;
    }

    public void pause() {
        if (workPage != null) workPage.viewport.leave();
        listening = false;
        KnownCapabilities.removeObserver(observer);
        WorkFilePickerFragment picker = WorkFilePickerFragment.find(activity);
        boolean answerDue = picker != null && picker.isPickInFlight() || askingForPermission();
        if (activity.isChangingConfigurations()) {
            if (keepSession()) return;
        } else if (answerDue) {
            kept.hold();
        } else {
            kept.end();
        }
        if (answerDue && controller != null) {
            // Retain the authorized session attachment across the external SAF document picker or
            // Android's permission dialog, while still immediately blanking video and stopping
            // mic/audio/clipboard/polling.
            controller.onPause();
            return;
        }
        if (picker != null) picker.clearPendingOperation();
        clearPanel();
        releaseSessionController();
        unbindWork();
    }

    /** Whether Android's question for a permission is in front, also one that the screen before this one asked. */
    private boolean askingForPermission() {
        WorkSubViews subViews = workPage == null ? null : workPage.workSubViews();
        return kept.isAnswerDue() || subViews != null && subViews.isAskingForPermission();
    }

    /** Releases every retained Work resource when the host Activity is destroyed. */
    public void destroy() {
        listening = false;
        KnownCapabilities.removeObserver(observer);
        // Recreated while a file picker or permission dialog was in front: that pause was no farewell yet.
        if (activity.isChangingConfigurations()) keepSession();
        clearPanel();
        releaseSessionController();
        unbindWork();
    }

    public static boolean offered(ComputerDetails pc) {
        if (pc == null || pc.uuid == null || pc.uuid.isEmpty() || pc.caps == null
                || pc.state != ComputerDetails.State.ONLINE || pc.pairState != PairingManager.PairState.PAIRED
                || pc.activeAddress == null || pc.serverCert == null
                || !pc.hasPermission(ComputerDetails.PERMISSION_VIEW)) return false;
        String listing = KnownCapabilities.current(pc.uuid);
        if (listing == null) return false;
        try {
            // Only the paired native listing carries the feature and current View grant.
            // Idle 8.0+ hosts advertise workstation.control.v1 before a session activates
            // workstation.workspaces.v1, so either feature unlocks the Work destination.
            HostCapabilities caps = pc.caps.withNativeCapabilities(listing);
            return caps.has(HostCapabilities.Feature.WORKSTATION_WORKSPACES)
                    || caps.has(HostCapabilities.Feature.WORKSTATION_CONTROL);
        } catch (JSONException invalid) {
            return false;
        }
    }

    static boolean workspacesOffered(ComputerDetails pc) {
        if (pc == null || pc.uuid == null || pc.uuid.isEmpty() || pc.caps == null
                || pc.state != ComputerDetails.State.ONLINE || pc.pairState != PairingManager.PairState.PAIRED
                || pc.activeAddress == null || pc.serverCert == null
                || !pc.hasPermission(ComputerDetails.PERMISSION_VIEW)) return false;
        String listing = KnownCapabilities.current(pc.uuid);
        if (listing == null) return false;
        try {
            return pc.caps.withNativeCapabilities(listing).has(HostCapabilities.Feature.WORKSTATION_WORKSPACES);
        } catch (JSONException invalid) {
            return false;
        }
    }

    /** True when the PC advertises the live Work controller feature; status still gates the view. */
    static boolean controlOffered(ComputerDetails pc) {
        return workOffered(pc, HostCapabilities.Feature.WORKSTATION_CONTROL);
    }

    private static boolean workOffered(ComputerDetails pc, HostCapabilities.Feature feature) {
        if (pc == null || pc.uuid == null || pc.uuid.isEmpty() || pc.caps == null
                || pc.state != ComputerDetails.State.ONLINE || pc.pairState != PairingManager.PairState.PAIRED
                || pc.activeAddress == null || pc.serverCert == null
                || !pc.hasPermission(ComputerDetails.PERMISSION_VIEW)) return false;
        String listing = KnownCapabilities.current(pc.uuid);
        if (listing == null) return false;
        try {
            return pc.caps.withNativeCapabilities(listing).has(feature);
        } catch (JSONException invalid) {
            return false;
        }
    }

    /** True when the PC's current paired capabilities advertise {@code workstation_agent}. */
    static boolean agentOffered(ComputerDetails pc) {
        if (pc == null || pc.uuid == null || pc.uuid.isEmpty() || pc.caps == null
                || pc.state != ComputerDetails.State.ONLINE || pc.pairState != PairingManager.PairState.PAIRED
                || pc.activeAddress == null || pc.serverCert == null
                || !pc.hasPermission(ComputerDetails.PERMISSION_VIEW)) return false;
        String listing = KnownCapabilities.current(pc.uuid);
        if (listing == null) return false;
        try {
            return pc.caps.withNativeCapabilities(listing).hasWorkstationAgent();
        } catch (JSONException invalid) {
            return false;
        }
    }

    static boolean agentControlAllowed(ComputerDetails pc) {
        return pc != null && KnownCapabilities.agentControlAllowed(pc.uuid);
    }

    /** Recheck even for polls that leave all games unchanged. */
    public void refresh() {
        if (!listening) return;
        ComputerDetails pc = shown();
        if (awaited(pc)) {
            retirePanel();
            controller.setAgentControlAllowed(false);
            return;
        }
        String next = pc == null ? null : pc.uuid;
        if (!Objects.equals(uuid, next)) {
            // Both PCs can remember Work. Drop the old page, including its scroll position,
            // before a poll can make the new PC's actions available in the same slot.
            if (area.hasFocus() && !area.isInTouchMode()) work.requestFocus();
            clearPanel();
            if (showingWork) workView().clear();
        }
        uuid = next;
        boolean eligible = offered(pc);
        if (!workspacesOffered(pc)) retirePanel();
        if (preferWork && eligible && (preferredPc == null || preferredPc.equals(uuid))) {
            preferWork = false;
            choices.edit().putBoolean(uuid, true).apply();
        }
        boolean lastWork = eligible && !preferGames && choices.getBoolean(uuid, false);
        display(eligible, NightjarJni.openWorkHome(eligible, lastWork), pc);
        syncSession(pc, false);
    }

    /** Search is a deliberate navigation to Games, including while capabilities are still arriving. */
    public void searchGames() {
        preferGames = true;
        preferWork = false;
        if (available) choose(false);
    }

    /**
     * The PC of the Work session in front doesn't answer at the moment, or hasn't listed its features
     * again since. That ends nothing: the session itself says when it is over.
     */
    private boolean awaited(ComputerDetails pc) {
        return listening && workOpen() && pc != null && Objects.equals(controllerUuid, pc.uuid)
                && pc.serverCert != null && pc.pairState != PairingManager.PairState.NOT_PAIRED
                && KnownCapabilities.of(pc.uuid) != null
                && (pc.state != ComputerDetails.State.ONLINE || KnownCapabilities.current(pc.uuid) == null);
    }

    /** Work is in front, attached or offering to resume, and nobody asked for Games. */
    private boolean workOpen() {
        return showingWork && !preferGames && controller != null && controller.isKept();
    }

    /**
     * The PC in the selector. That names another one by itself when a PC stops or starts answering;
     * open Work stays with its own PC until somebody chooses another.
     */
    private ComputerDetails shown() {
        ComputerDetails own = openWorkPc();
        return own != null ? own : current.get();
    }

    /** The PC of the open Work, or null without one or once another PC was chosen. */
    ComputerDetails openWorkPc() {
        return workOpen() ? actions.hostUnlessOtherChosen(controllerUuid) : null;
    }

    private ComputerDetails activeWorkPc() {
        ComputerDetails pc = shown();
        if (!listening || !available || !showingWork || !offered(pc) || !pc.uuid.equals(uuid)) {
            refresh();
            return null;
        }
        return pc;
    }

    private void choose(boolean selectWork) {
        // A click can have been queued for a PC or a permission that is no longer current.
        ComputerDetails pc = shown();
        if (!listening || !available || !(offered(pc) || !selectWork && awaited(pc)) || !pc.uuid.equals(uuid)) {
            refresh();
            return;
        }
        preferGames = false;
        if (!selectWork) kept.end();
        preferWork = false;
        choices.edit().putBoolean(uuid, selectWork).apply();
        display(true, selectWork, pc);
        syncSession(pc, selectWork);
    }

    /**
     * Keeps the Work session controller aligned with the selected destination and PC. Only an
     * explicit selection or PC change reads status; restoring or polling never starts a session.
     */
    private void syncSession(ComputerDetails pc, boolean force) {
        boolean wanted = listening && showingWork && pc != null && controlOffered(pc)
                && uuid != null && uuid.equals(pc.uuid);
        if (!wanted) {
            if (controller != null && pc != null && Objects.equals(controllerUuid, pc.uuid)
                    && (!agentOffered(pc) || !agentControlAllowed(pc))) {
                controller.setAgentControlAllowed(false);
            }
            releaseSessionController();
            unbindWork();
            return;
        }
        if (controller != null && !Objects.equals(controllerUuid, pc.uuid)) {
            releaseSessionController();
        }
        boolean agent = agentOffered(pc);
        if (controller == null) resumeKeptSession(pc);
        if (controller == null) {
            if (sessionFactory != null) {
                try {
                    controller = sessionFactory.create(activity, pc, sessionHost);
                } catch (RuntimeException ignored) {
                    controller = null;
                }
            }
            if (controller == null) {
                unbindWork();
                return;
            }
            final String hostUuid = pc.uuid;
            controller.setAgentAuthEpochSupplier(() -> KnownCapabilities.agentAuthEpoch(hostUuid));
            controller.setAgentAuthAllowedSupplier(() -> KnownCapabilities.agentControlAllowed(hostUuid));
            controller.setHostVersionSupplier(() -> {
                NativeCapabilities known = NativeCapabilities.parseOptional(KnownCapabilities.of(hostUuid));
                return known == null ? null : known.hostVersion;
            });
            controllerUuid = hostUuid;
            force = true;
        }
        controller.setDesktopInputOffered(workOffered(pc, HostCapabilities.Feature.WORKSTATION_DESKTOP_INPUT));
        controller.setAgentControlAllowed(agent && agentControlAllowed(pc));
        if (force || !controller.isProjected()) {
            controller.refresh(true, agent);
        } else {
            controller.setWorkstationAgentAdvertised(agent);
        }
    }

    /**
     * Android recreates this screen for a new font, language, dark mode or form. An attached session doesn't end with it:
     * it waits, paused, for the new screen.
     */
    private boolean keepSession() {
        if (controller == null || !controller.state().hasAttachment()) return false;
        boolean askingForPermission = askingForPermission();
        clearPanel();
        if (!controller.isPaused()) controller.onPause();
        controller.bindPrimarySurfaceHost(null);
        kept.keep(new KeptWorkSession.Held(controller, controllerUuid, sessionHost), askingForPermission);
        sessionHost.screen = null;
        controller = null;
        controllerUuid = null;
        if (workPage != null) workPage.bindHostState(null);
        return true;
    }

    /** The other end of {@link #keepSession}: the new screen shows the PC again. */
    private void resumeKeptSession(ComputerDetails pc) {
        KeptWorkSession.Held session = kept.take(pc.uuid);
        if (session == null) return;
        controller = session.controller;
        controllerUuid = pc.uuid;
        sessionHost = session.host;
        sessionHost.screen = this;
        workView().bindHostState(controller.state());
        controller.onHostRecreated();
        if (sessionFactory != null) sessionFactory.moved(controller, pc);
        controller.onResume();
        if (activity.hasWindowFocus()) controller.onFocusGained();
    }

    private void releaseSessionController() {
        if (controller == null) return;
        WorkSessionController released = controller;
        controller = null;
        controllerUuid = null;
        released.release();
    }

    /** A press on Games while Games is shown. */
    private Runnable toTop = () -> { };

    /** What a press on the current Games does: back to the top of the page. */
    public void setToTop(Runnable toTop) {
        this.toTop = toTop;
    }

    private void display(boolean eligible, boolean selected, ComputerDetails pc) {
        ShellPc.publishWork(uuid, eligible);
        if (eligible == available && showingWork == selected) {
            if (selected && pc != null) {
                if (!workspacesOffered(pc)) retirePanel();
                bindWorkView(pc);
            }
            // The page stays, but the selector above it has to name this PC.
            if (selected && !Objects.equals(displayed, uuid)) changed.run();
            displayed = uuid;
            return;
        }
        boolean switching = available && eligible && showingWork != selected;
        // PCs and Settings share the row with these two and keep their focus.
        boolean restoreFocus = games.isFocused() || work.isFocused() || area.hasFocus();
        boolean usingController = !tabs.isInTouchMode();
        available = eligible;
        showingWork = selected;
        displayed = uuid;
        // Move off the retiring Work controls before their removal can send focus to the shell.
        if (eligible && !selected && restoreFocus && usingController) games.requestFocus();
        if (!selected) {
            clearPanel();
            if (workPage != null) workPage.clear();
        } else if (pc != null) {
            if (!workspacesOffered(pc)) clearPanel();
            bindWorkView(pc);
        }
        work.setVisibility(eligible ? View.VISIBLE : View.GONE);
        ShellBar.select(activity, selected ? ShellBar.Destination.WORK : ShellBar.Destination.HOME);
        area.setVisibility(selected ? View.VISIBLE : View.GONE);
        changed.run();
        if (switching) {
            View incoming = selected ? area : activity.findViewById(R.id.home_content);
            if (incoming != null) Motion.arrive(incoming);
        }
        if (eligible && (selected || restoreFocus) && usingController) {
            (selected ? work : games).requestFocus();
        }
        if (!eligible && restoreFocus && usingController) games.requestFocus();
    }

    private void bindWorkView(ComputerDetails pc) {
        String name = pc.displayName();
        workView().bind(name == null ? "" : name,
                actions.canOpenDetails(pc), actions.canSwitchPc(), actions.canOpenPcs());
    }

    /** Main-thread projection callback for a live native controller. No handle is persisted or read from intents. */
    public void workspaceChanged(String hostUuid, long handle) {
        if (!listening || !showingWork || !Objects.equals(uuid, hostUuid)) return;
        refresh();
        if (!showingWork || !Objects.equals(uuid, hostUuid)) return;
        if (!workspacesOffered(shown())) {
            clearPanel();
            return;
        }
        if (handle != panelHandle) {
            boolean hadFocus = workView().contentSlot().hasFocus();
            clearPanel();
            if (handle > 0) {
                panelHandle = handle;
                binding = bindingFactory.create(activity, handle);
                binding.setProjectionListener(this::projectionChanged);
                projectionChanged(binding, hadFocus);
            } else if (hadFocus && !tabs.isInTouchMode()) {
                workView().refreshButton().requestFocus();
            }
        } else if (binding != null) {
            binding.refresh();
        }
    }

    /** A synchronous action reply can change the panel even when there is no further native wake. */
    private void projectionChanged(WorkspaceBinding source, boolean hadFocus) {
        ComputerDetails pc = activeWorkPc();
        if (source != binding || pc == null) return;
        if (!workspacesOffered(pc) || source.panel().getVisibility() != View.VISIBLE) clearPanel();
        else workView().attachPanel(source.panel());
        if (hadFocus && !tabs.isInTouchMode() && !workView().contentSlot().hasFocus()) {
            View control = workView().firstContentControl();
            if ((control == null || !control.requestFocus()) && !workView().detailsButton().requestFocus()) {
                work.requestFocus();
            }
        }
    }

    /** Drops the panel of a PC that offers no workspaces now. The keys stay on the page they were on, not on what stands next to it. */
    private void retirePanel() {
        boolean hadFocus = workPage != null && workPage.contentSlot().hasFocus();
        clearPanel();
        if (hadFocus && !tabs.isInTouchMode()) workPage.refreshButton().requestFocus();
    }

    private void clearPanel() {
        if (binding != null) {
            binding.close();
            binding = null;
            panelHandle = 0;
        }
        if (workPage != null) workPage.detachPanel();
    }

    public boolean available() { return available; }
    public boolean showingWork() { return showingWork; }
    public View tabs() { return tabs; }

    /** Work fills the page between the frame's bars, inside these margins. */
    public void place(int left, int top, int right, int bottom) {
        if (workPage == null) area.setPadding(left, top, right, bottom);
        else workPage.viewport.place(left, top, right, bottom);
    }

    /** Forwards runtime permission results (such as Work microphone access) to the active Work sub-views. */
    public boolean onRequestPermissionsResult(int requestCode, String[] permissions,
                                              int[] grantResults) {
        if (requestCode == WorkSubViews.REQUEST_MICROPHONE_PERMISSION) kept.answered();
        WorkSubViews subViews = workPage == null ? null : workPage.workSubViews();
        return subViews != null
                && subViews.onRequestPermissionsResult(requestCode, permissions, grantResults);
    }

    boolean workFullScreen() {
        return showingWork && workPage != null && workPage.viewport.full();
    }

    public boolean downFromHeader(KeyEvent event, View header) {
        if (!showingWork || event.getAction() != KeyEvent.ACTION_DOWN || event.getKeyCode() != KeyEvent.KEYCODE_DPAD_DOWN) {
            return false;
        }
        return ShellFocus.downFromTopRow(event, header, workView().firstFocusable(), area)
                || workView().menuInHeader() && workView().detailsButton().hasFocus()
                && ShellFocus.downFromTopRow(event, workView().detailsButton(), workView().firstContentControl());
    }
}

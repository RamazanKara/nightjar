/** Truthful Work destination surface shared by Home and the PC library. */
package com.limelight.console;

import android.annotation.SuppressLint;
import android.content.Context;
import android.content.res.Resources;
import android.graphics.Color;
import android.graphics.drawable.GradientDrawable;
import android.os.Build;
import android.text.TextUtils;
import android.view.Gravity;
import android.view.LayoutInflater;
import android.view.View;
import android.view.ViewGroup;
import android.widget.FrameLayout;
import android.widget.LinearLayout;
import android.widget.ScrollView;
import android.widget.TextView;

import androidx.annotation.NonNull;
import androidx.annotation.Nullable;
import androidx.core.view.ViewCompat;
import androidx.core.widget.TextViewCompat;

import com.google.android.material.button.MaterialButton;
import com.google.android.material.color.MaterialColors;
import com.limelight.R;
import com.limelight.nativeapi.NativeApiException;
import com.limelight.nativeapi.NativeWorkstationAgent;
import com.limelight.ui.PageMetrics;
import com.limelight.ui.RowGroup;
import com.limelight.ui.WrapRow;
import com.limelight.workstation.WorkHostState;
import com.limelight.workstation.WorkSessionController;
import com.limelight.workstation.WorkSubViews;
import com.limelight.workstation.WorkSurfaceHost;
import com.limelight.workstation.WorkToolbar;
import com.limelight.workstation.WorkWindowSwitcher;
import com.limelight.workstation.WorkspacePanel;

import java.util.Locale;
import java.util.function.Consumer;

/**
 * Work's page in {@code R.id.home_work_area}: the PC's state, its name as the page's title and how the session stands, as Home's stage
 * has them for a game. Under them come the session's actions and sections, a live {@link com.limelight.workstation.WorkspacePanel},
 * or in {@code R.id.home_work_status} what this PC still needs before Work can start.
 */
final class WorkDestinationView {
    interface Callbacks {
        void onDetails();
        void onRefresh();
        void onGames();
        void onPcs();
    }

    private final Context context;
    final WorkScreen viewport;
    private final View status;
    private final FrameLayout contentSlot;
    private final TextView titleView;
    private final TextView onlineView;
    private final View stateDot;
    private final TextView sessionStatusView;
    private final MaterialButton detailsButton;
    private final LinearLayout headerBand;
    private final TextView workspacesTitle;
    private final TextView limitationView;
    private final TextView hostStepView;
    private final TextView countsView;
    private final MaterialButton refreshButton;
    private final MaterialButton gamesButton;
    private final MaterialButton pcsButton;

    private final PageMetrics metrics;
    private final int spaceXs;
    private final int spaceS;
    private final int spaceM;
    private final int spaceL;
    private final int spaceXl;

    private enum Session { NONE, CONNECTED, INTERRUPTED }
    @Nullable private Session session;
    @Nullable private WorkspacePanel attachedPanel;
    @Nullable private WorkHostState hostState;
    @Nullable private WorkSessionController boundController;
    @Nullable private Consumer<NativeWorkstationAgent.Action> agentActionHandler;
    @Nullable private NativeWorkstationAgent.Status agentStatus;
    @Nullable private String agentFeedback;
    private boolean agentFeedbackError;
    @Nullable private LinearLayout boundRoot;
    @Nullable private WorkToolbar boundToolbar;
    @Nullable private LinearLayout boundAgentBanner;
    @Nullable private TextView boundAgentTitle;
    @Nullable private TextView boundAgentDetail;
    @Nullable private TextView boundAgentFeedback;
    @Nullable private LinearLayout boundAgentAuditList;
    @Nullable private MaterialButton boundAgentApproveButton;
    @Nullable private MaterialButton boundAgentDenyButton;
    @Nullable private MaterialButton boundAgentPauseButton;
    @Nullable private MaterialButton boundAgentTakeOverButton;
    @Nullable private MaterialButton boundAgentResetButton;
    @Nullable private WorkWindowSwitcher boundSwitcher;
    @Nullable private WorkSurfaceHost boundSurfaceHost;
    @Nullable private WorkSubViews boundSubViews;
    private final WorkSessionController.AgentStatusListener boundAgentListener =
            (status, feedback, isError) -> renderAgentStatus(status, feedback, isError);
    private final WorkHostState.Listener boundListener = new WorkHostState.Listener() {
        @Override public void onWorkStateChanged(@NonNull WorkHostState state) {
            if (state == hostState) renderBoundChrome();
        }
        @Override public void onWorkError(@NonNull String action, @NonNull NativeApiException error) {
            if (hostState != null) renderBoundChrome();
        }
    };

    /** The widest a line of guidance runs. */
    private static final int WORDS_MOST_DP = 600;

    WorkDestinationView(@NonNull Context context, @NonNull FrameLayout area, @NonNull ScrollView status,
                        @NonNull Callbacks callbacks) {
        this.context = context;
        this.status = status;

        Resources res = context.getResources();
        metrics = PageMetrics.of(context);
        spaceXs = res.getDimensionPixelSize(R.dimen.nj_space_xs);
        spaceS = res.getDimensionPixelSize(R.dimen.nj_space_s);
        spaceM = res.getDimensionPixelSize(R.dimen.nj_space_m);
        spaceL = res.getDimensionPixelSize(R.dimen.nj_space_l);
        spaceXl = res.getDimensionPixelSize(R.dimen.nj_space_xl);

        // The area ends at the frame's bars. The page scrolls inside it and keeps room for a focus ring at its edges.
        area.setClipChildren(true);
        area.setClipToPadding(false);
        area.setSaveEnabled(false);
        area.setSaveFromParentEnabled(false);

        if (status.getParent() instanceof ViewGroup) {
            ((ViewGroup) status.getParent()).removeView(status);
        }

        // The entire page has one scroll range. A large PC name or larger type must never
        // pin the guidance or a live panel below the visible area on a landscape phone.
        int ring = res.getDimensionPixelSize(R.dimen.work_ring_room);
        MaxWidthLinearLayout shell = new MaxWidthLinearLayout(context, res.getDimensionPixelSize(R.dimen.work_page_most) + 2 * ring);
        viewport = new WorkScreen(context, area, shell, ring);
        viewport.setFocusable(false);
        viewport.setFocusableInTouchMode(false);
        viewport.setSaveEnabled(false);
        viewport.setSaveFromParentEnabled(false);
        viewport.setSmoothScrollingEnabled(false);
        viewport.setVerticalScrollBarEnabled(false);
        viewport.setClipToPadding(false);
        viewport.setVerticalFadingEdgeEnabled(true);
        viewport.setFadingEdgeLength(spaceL);
        FrameLayout.LayoutParams whole = new FrameLayout.LayoutParams(
                ViewGroup.LayoutParams.MATCH_PARENT, ViewGroup.LayoutParams.MATCH_PARENT);
        whole.setMargins(-ring, 0, -ring, 0);
        area.addView(viewport, whole);

        shell.setPadding(ring, metrics.px(metrics.large ? 32 : metrics.phone() ? 20 : 8), ring, 0);
        shell.setOrientation(LinearLayout.VERTICAL);
        shell.setClipChildren(false);
        shell.setClipToPadding(false);
        shell.setSaveEnabled(false);
        shell.setSaveFromParentEnabled(false);

        headerBand = new LinearLayout(context);
        headerBand.setOrientation(LinearLayout.HORIZONTAL);
        headerBand.setClipChildren(false);
        headerBand.setClipToPadding(false);
        headerBand.setSaveEnabled(false);
        headerBand.setSaveFromParentEnabled(false);
        shell.addView(headerBand, new LinearLayout.LayoutParams(
                ViewGroup.LayoutParams.MATCH_PARENT, ViewGroup.LayoutParams.WRAP_CONTENT));

        LinearLayout identity = new LinearLayout(context);
        identity.setOrientation(LinearLayout.VERTICAL);
        identity.setClipChildren(false);
        identity.setClipToPadding(false);
        identity.setSaveEnabled(false);
        identity.setSaveFromParentEnabled(false);
        headerBand.addView(identity, new LinearLayout.LayoutParams(0, ViewGroup.LayoutParams.WRAP_CONTENT, 1f));

        LinearLayout stateLine = new LinearLayout(context);
        stateLine.setOrientation(LinearLayout.HORIZONTAL);
        stateLine.setGravity(Gravity.CENTER_VERTICAL);
        stateLine.setSaveEnabled(false);
        int dotPx = metrics.px(8);
        stateDot = new View(context);
        stateDot.setImportantForAccessibility(View.IMPORTANT_FOR_ACCESSIBILITY_NO);
        stateLine.addView(stateDot, new LinearLayout.LayoutParams(dotPx, dotPx));
        onlineView = text(R.style.TextAppearance_Nightjar_Body, com.google.android.material.R.attr.colorOnSurface);
        onlineView.setText(R.string.pc_status_online);
        LinearLayout.LayoutParams onlineParams = new LinearLayout.LayoutParams(
                ViewGroup.LayoutParams.WRAP_CONTENT, ViewGroup.LayoutParams.WRAP_CONTENT);
        onlineParams.setMarginStart(spaceS);
        stateLine.addView(onlineView, onlineParams);
        identity.addView(stateLine);

        titleView = text(GameStage.titleStyle(metrics), com.google.android.material.R.attr.colorOnSurface);
        titleView.setIncludeFontPadding(false);
        titleView.setMaxLines(2);
        titleView.setEllipsize(TextUtils.TruncateAt.END);
        ViewCompat.setAccessibilityHeading(titleView, true);
        identity.addView(titleView, below(metrics.px(metrics.titleTop)));

        WrapRow factsLine = new WrapRow(context);
        factsLine.setSaveEnabled(false);
        sessionStatusView = text(R.style.TextAppearance_Nightjar_Body, com.google.android.material.R.attr.colorOnSurfaceVariant);
        ViewCompat.setAccessibilityLiveRegion(sessionStatusView, ViewCompat.ACCESSIBILITY_LIVE_REGION_POLITE);
        factsLine.addView(sessionStatusView);
        countsView = text(R.style.TextAppearance_Nightjar_Body, com.google.android.material.R.attr.colorOnSurfaceVariant);
        ViewGroup.MarginLayoutParams countsParams = new ViewGroup.MarginLayoutParams(
                ViewGroup.LayoutParams.WRAP_CONTENT, ViewGroup.LayoutParams.WRAP_CONTENT);
        countsParams.setMarginStart(spaceM);
        factsLine.addView(countsView, countsParams);
        identity.addView(factsLine, below(metrics.px(metrics.factsTop)));

        // The PC's own menu, where a PC's card has it.
        detailsButton = iconButton(R.drawable.ic_glass_more);
        detailsButton.setOnClickListener(v -> callbacks.onDetails());
        detailsButton.setVisibility(View.GONE);
        headerBand.addView(detailsButton, new LinearLayout.LayoutParams(
                ViewGroup.LayoutParams.WRAP_CONTENT, ViewGroup.LayoutParams.WRAP_CONTENT));

        contentSlot = new FrameLayout(context);
        contentSlot.setClipChildren(false);
        contentSlot.setClipToPadding(false);
        contentSlot.setSaveEnabled(false);
        contentSlot.setSaveFromParentEnabled(false);
        shell.addView(contentSlot, below(metrics.px(metrics.actionsTop)));

        status.setFocusable(false);
        status.setFocusableInTouchMode(false);
        status.setSaveEnabled(false);
        status.setSaveFromParentEnabled(false);
        status.setDescendantFocusability(ViewGroup.FOCUS_AFTER_DESCENDANTS);
        status.setVerticalScrollBarEnabled(false);
        status.setClipChildren(false);
        status.setClipToPadding(false);
        status.removeAllViews();

        LinearLayout body = new LinearLayout(context);
        body.setOrientation(LinearLayout.VERTICAL);
        body.setClipChildren(false);
        body.setClipToPadding(false);
        body.setSaveEnabled(false);
        body.setSaveFromParentEnabled(false);
        body.setPadding(0, 0, 0, spaceXl);

        WrapRow actionsRow = wrapRow();
        refreshButton = button(R.layout.work_button_primary, context.getString(R.string.ws_refresh), R.drawable.ic_refresh);
        refreshButton.setOnClickListener(v -> callbacks.onRefresh());
        addTo(actionsRow, refreshButton);
        gamesButton = button(R.layout.work_button, context.getString(R.string.home_games), 0);
        gamesButton.setOnClickListener(v -> callbacks.onGames());
        addTo(actionsRow, gamesButton);
        pcsButton = button(R.layout.work_button, context.getString(R.string.console_empty_open_hosts), 0);
        pcsButton.setOnClickListener(v -> callbacks.onPcs());
        pcsButton.setVisibility(View.GONE);
        addTo(actionsRow, pcsButton);

        // What is missing and where to change it, then what can be done from here.
        workspacesTitle = text(R.style.TextAppearance_Nightjar_Title, com.google.android.material.R.attr.colorOnSurface);
        workspacesTitle.setText(R.string.home_workspaces);
        ViewCompat.setAccessibilityHeading(workspacesTitle, true);
        body.addView(workspacesTitle, below(spaceS));
        limitationView = text(R.style.TextAppearance_Nightjar_Body, com.google.android.material.R.attr.colorOnSurface);
        limitationView.setText(R.string.ws_cannot_start);
        limitationView.setMaxWidth(metrics.px(WORDS_MOST_DP));
        body.addView(limitationView, below(spaceS));
        hostStepView = text(R.style.TextAppearance_Nightjar_Body, com.google.android.material.R.attr.colorOnSurfaceVariant);
        hostStepView.setMaxWidth(metrics.px(WORDS_MOST_DP));
        body.addView(hostStepView, below(spaceXs));
        body.addView(actionsRow, below(spaceXl));

        status.addView(body, new ViewGroup.LayoutParams(
                ViewGroup.LayoutParams.MATCH_PARENT, ViewGroup.LayoutParams.WRAP_CONTENT));

        contentSlot.addView(status, new FrameLayout.LayoutParams(
                ViewGroup.LayoutParams.MATCH_PARENT, ViewGroup.LayoutParams.WRAP_CONTENT));

        updateSession();
        updateFocusLinks();
    }

    void bind(@NonNull String pcName, boolean openDetails, boolean switchPc, boolean openPcs) {
        boolean renamed = !TextUtils.equals(titleView.getText(), pcName) || hostStepView.length() == 0;
        if (renamed) {
            titleView.setText(pcName);
            hostStepView.setText(context.getString(R.string.ws_check_device, pcName));
        }

        if (openDetails && (renamed || detailsButton.getVisibility() != View.VISIBLE)) {
            detailsButton.setContentDescription(context.getString(
                    R.string.library_item_description, context.getString(R.string.title_details), pcName));
        }
        detailsButton.setVisibility(openDetails ? View.VISIBLE : View.GONE);

        pcsButton.setVisibility(openPcs ? View.VISIBLE : View.GONE);
        if (openPcs) {
            String label = context.getString(switchPc ? R.string.console_section_hosts : R.string.console_empty_open_hosts);
            if (!TextUtils.equals(pcsButton.getText(), label)) pcsButton.setText(label);
        }

        updateFocusLinks();
    }

    /**
     * Binds or clears the live Workstation Mode state. A non-null state replaces the truthful
     * unbound guidance with the 8.0 Work destination (sub-navigation, auto-hiding toolbar,
     * window switcher and integrated WorkspacePanel). Restoring or rendering this view never
     * starts a workstation or a stream; only explicit controls call the host.
     */
    void bindHostState(@Nullable WorkHostState state) {
        if (hostState == state && (state == null || boundRoot != null)) {
            if (state != null) renderBoundChrome();
            return;
        }
        if (hostState != null) hostState.removeListener(boundListener);
        if (boundController != null) boundController.removeAgentStatusListener(boundAgentListener);
        if (attachedPanel != null && attachedPanel.getParent() instanceof ViewGroup) {
            ((ViewGroup) attachedPanel.getParent()).removeView(attachedPanel);
        }
        if (boundSubViews != null) boundSubViews.dispose();
        placeMenu(false);
        viewport.unbind();
        if (boundRoot != null) contentSlot.removeView(boundRoot);
        hostState = state;
        boundController = null;
        agentStatus = null;
        agentFeedback = null;
        agentFeedbackError = false;
        boundRoot = null;
        boundToolbar = null;
        boundAgentBanner = null;
        boundAgentTitle = null;
        boundAgentDetail = null;
        boundAgentFeedback = null;
        boundAgentAuditList = null;
        boundAgentApproveButton = null;
        boundAgentDenyButton = null;
        boundAgentPauseButton = null;
        boundAgentTakeOverButton = null;
        boundAgentResetButton = null;
        boundSwitcher = null;
        boundSurfaceHost = null;
        boundSubViews = null;

        if (state == null) {
            if (attachedPanel != null) {
                status.setVisibility(View.GONE);
                FrameLayout.LayoutParams params = new FrameLayout.LayoutParams(
                        ViewGroup.LayoutParams.MATCH_PARENT, ViewGroup.LayoutParams.WRAP_CONTENT);
                params.bottomMargin = spaceXl;
                contentSlot.addView(attachedPanel, params);
            } else {
                status.setVisibility(View.VISIBLE);
            }
            updateSession();
            updateFocusLinks();
            return;
        }

        LinearLayout root = new LinearLayout(context);
        root.setOrientation(LinearLayout.VERTICAL);
        root.setClipChildren(false);
        root.setClipToPadding(false);
        root.setSaveEnabled(false);
        root.setSaveFromParentEnabled(false);
        root.setPadding(0, 0, 0, spaceXl);

        WorkToolbar toolbar = new WorkToolbar(context, state, new WorkToolbar.Callbacks() {
            @Override
            public void onToggleWindowSwitcher() {
                if (boundSwitcher != null) boundSwitcher.toggle();
            }

            @Override
            public void onAgentTakeOver() {
                dispatchAgentAction(NativeWorkstationAgent.Action.TAKEOVER);
            }

            @Override
            public void onAgentPause() {
                dispatchAgentAction(NativeWorkstationAgent.Action.PAUSE);
            }
        });
        // The page keeps the session actions beside the picture, whatever section is open.
        toolbar.setActionsInHead();
        WorkSubViews subViews = new WorkSubViews(context, state);
        subViews.setAppOpener(appId -> {
            WorkSessionController controller = boundController != null
                    ? boundController : WorkSessionController.forState(state);
            if (controller != null) controller.openApp(appId);
            else state.launchApp(appId);
        });
        WorkSurfaceHost surfaceHost = new WorkSurfaceHost(context);
        surfaceHost.setBlanked(true);
        LinearLayout.LayoutParams surfaceParams = below(0);
        surfaceParams.gravity = Gravity.CENTER_HORIZONTAL;
        View actions = subViews.overviewView().releaseActions();
        View buttons = (View) subViews.overviewView().primaryButton().getParent();
        root.addView(viewport.bind(surfaceHost, iconButton(R.drawable.ic_full_screen), headerBand,
                contentSlot, toolbar, buttons), surfaceParams);
        root.addView(toolbar, below(spaceM));
        root.addView(actions, below(spaceM));

        LinearLayout agentBanner = createAgentSupervisionBanner();
        root.addView(agentBanner, below(spaceM));

        WorkWindowSwitcher switcher = new WorkWindowSwitcher(context, state);
        root.addView(switcher, below(spaceM));
        root.addView(subViews, below(spaceXl));

        boundRoot = root;
        boundToolbar = toolbar;
        boundAgentBanner = agentBanner;
        boundSwitcher = switcher;
        boundSurfaceHost = surfaceHost;
        boundSubViews = subViews;
        contentSlot.addView(root, new FrameLayout.LayoutParams(
                ViewGroup.LayoutParams.MATCH_PARENT, ViewGroup.LayoutParams.WRAP_CONTENT));
        status.setVisibility(View.GONE);
        state.addListener(boundListener);
        boundController = WorkSessionController.forState(state);
        if (boundController != null) {
            boundController.addAgentStatusListener(boundAgentListener);
        }
        if (attachedPanel != null) subViews.overviewView().setWorkspacePanel(attachedPanel);
        renderBoundChrome();
        viewport.scrollTo(0, 0);
        updateSession();
        updateFocusLinks();
    }

    private LinearLayout createAgentSupervisionBanner() {
        RowGroup banner = new RowGroup(context);
        banner.setId(View.generateViewId());
        banner.setSaveEnabled(false);
        banner.setSaveFromParentEnabled(false);
        banner.setVisibility(View.GONE);
        LinearLayout words = new LinearLayout(context);
        words.setOrientation(LinearLayout.VERTICAL);
        words.setClipChildren(false);
        words.setClipToPadding(false);
        words.setPadding(spaceL, spaceL, spaceL, spaceL);
        banner.addView(words, below(0));

        TextView title = text(R.style.TextAppearance_Nightjar_Title, com.google.android.material.R.attr.colorOnSurface);
        title.setId(View.generateViewId());
        ViewCompat.setAccessibilityLiveRegion(title, ViewCompat.ACCESSIBILITY_LIVE_REGION_POLITE);
        words.addView(title, below(0));

        TextView detail = text(R.style.TextAppearance_Nightjar_Supporting, com.google.android.material.R.attr.colorOnSurfaceVariant);
        detail.setId(View.generateViewId());
        detail.setVisibility(View.GONE);
        words.addView(detail, below(spaceXs));

        WrapRow buttonRow = wrapRow();
        words.addView(buttonRow, below(spaceM));

        MaterialButton approveButton = createAgentActionButton(R.string.pairing_approve, NativeWorkstationAgent.Action.APPROVE);
        MaterialButton denyButton = createAgentActionButton(R.string.pairing_deny, NativeWorkstationAgent.Action.DENY);
        MaterialButton pauseButton = createAgentActionButton(R.string.ws_toolbar_agent_pause, NativeWorkstationAgent.Action.PAUSE);
        MaterialButton takeOverButton = createAgentActionButton(R.string.ws_toolbar_agent_take_over, NativeWorkstationAgent.Action.TAKEOVER);
        MaterialButton resetButton = createAgentActionButton(R.string.stream_hotkey_reset, NativeWorkstationAgent.Action.RESET);
        for (MaterialButton button : new MaterialButton[] {approveButton, denyButton, pauseButton, takeOverButton, resetButton}) {
            addTo(buttonRow, button);
        }

        LinearLayout auditList = new LinearLayout(context);
        auditList.setOrientation(LinearLayout.VERTICAL);
        auditList.setFocusable(false);
        auditList.setSaveEnabled(false);
        auditList.setVisibility(View.GONE);
        words.addView(auditList, below(spaceM));

        TextView feedbackView = text(R.style.TextAppearance_Nightjar_Supporting, com.google.android.material.R.attr.colorOnSurfaceVariant);
        feedbackView.setId(View.generateViewId());
        feedbackView.setVisibility(View.GONE);
        ViewCompat.setAccessibilityLiveRegion(feedbackView, ViewCompat.ACCESSIBILITY_LIVE_REGION_POLITE);
        words.addView(feedbackView, below(spaceXs));

        boundAgentTitle = title;
        boundAgentDetail = detail;
        boundAgentAuditList = auditList;
        boundAgentFeedback = feedbackView;
        boundAgentApproveButton = approveButton;
        boundAgentDenyButton = denyButton;
        boundAgentPauseButton = pauseButton;
        boundAgentTakeOverButton = takeOverButton;
        boundAgentResetButton = resetButton;
        return banner;
    }

    private MaterialButton createAgentActionButton(int label, @NonNull NativeWorkstationAgent.Action action) {
        MaterialButton button = button(R.layout.work_button, context.getString(label), 0);
        button.setVisibility(View.GONE);
        button.setOnClickListener(v -> dispatchAgentAction(action));
        return button;
    }

    /** Optional direct test seam overriding controller dispatch for agent actions. */
    void setAgentActionHandler(@Nullable Consumer<NativeWorkstationAgent.Action> handler) {
        this.agentActionHandler = handler;
        updateAgentBanner();
    }

    void dispatchAgentAction(@NonNull NativeWorkstationAgent.Action action) {
        if (hostState != null && (action == NativeWorkstationAgent.Action.PAUSE
                || action == NativeWorkstationAgent.Action.TAKEOVER
                || action == NativeWorkstationAgent.Action.DENY)) {
            hostState.releaseLocalInput();
        }
        Consumer<NativeWorkstationAgent.Action> custom = agentActionHandler;
        if (custom != null) {
            custom.accept(action);
            if (boundToolbar != null) boundToolbar.render();
            return;
        }
        WorkSessionController controller = boundController != null
                ? boundController : WorkSessionController.forState(hostState);
        if (controller != null) {
            controller.dispatchAgentAction(action);
        }
        if (boundToolbar != null) boundToolbar.render();
    }

    /** Projects live host AI agent state and action feedback onto the bound Work HUD banner. */
    void renderAgentStatus(@Nullable NativeWorkstationAgent.Status status,
                           @Nullable String feedback,
                           boolean isError) {
        this.agentStatus = status;
        this.agentFeedback = feedback;
        this.agentFeedbackError = isError;
        updateAgentBanner();
    }

    private void updateAgentBanner() {
        if (boundAgentBanner == null || boundAgentTitle == null || boundAgentDetail == null
                || boundAgentFeedback == null || boundAgentAuditList == null
                || boundAgentApproveButton == null || boundAgentDenyButton == null
                || boundAgentPauseButton == null || boundAgentTakeOverButton == null
                || boundAgentResetButton == null) {
            return;
        }
        NativeWorkstationAgent.Status status = agentStatus;
        boolean hasFeedback = agentFeedback != null && !agentFeedback.trim().isEmpty();
        boolean show = (status != null && status.requiresAttentionBanner()) || hasFeedback;
        if (!show) {
            boundAgentBanner.setVisibility(View.GONE);
            boundAgentAuditList.removeAllViews();
            boundAgentAuditList.setVisibility(View.GONE);
            return;
        }

        boolean available = status != null && status.available;
        boolean awaiting = available
                && (status.state == NativeWorkstationAgent.State.AWAITING_APPROVAL || status.awaitingApproval);
        boolean killed = available
                && (status.state == NativeWorkstationAgent.State.KILLED || status.killed);
        boolean paused = available
                && (status.state == NativeWorkstationAgent.State.PAUSED || status.paused);
        boolean active = available
                && (status.state == NativeWorkstationAgent.State.ACTIVE || status.active);

        String heading = null;
        if (killed) {
            heading = context.getString(R.string.ws_toolbar_agent_killed);
        } else if (awaiting) {
            heading = context.getString(R.string.ws_toolbar_agent_awaiting_approval);
        } else if (paused) {
            heading = context.getString(R.string.ws_toolbar_agent_paused);
        } else if (active) {
            heading = status.panicHotkeyRegistered && !status.panicHotkey.isEmpty()
                    ? context.getString(R.string.ws_toolbar_agent_active_hotkey, status.panicHotkey)
                    : context.getString(R.string.ws_toolbar_agent_active);
        }
        if (heading != null) {
            boundAgentTitle.setText(heading);
            boundAgentTitle.setVisibility(View.VISIBLE);
        } else {
            boundAgentTitle.setText("");
            boundAgentTitle.setVisibility(View.GONE);
        }

        StringBuilder details = new StringBuilder();
        if (available) {
            if (status.agentName != null && !status.agentName.isEmpty()) {
                details.append(status.agentName);
            }
            if (status.reason != null && !status.reason.isEmpty()) {
                if (details.length() > 0) details.append(" · ");
                details.append(status.reason);
            }
            if (status.maxActionsPerSec > 0) {
                if (details.length() > 0) details.append(" · ");
                details.append(String.format(Locale.US, "%d/%d/s",
                        status.actionsPerSec, status.maxActionsPerSec));
            }
            if (paused && status.cooldownRemainingMs > 0L) {
                if (details.length() > 0) details.append(" · ");
                details.append(String.format(Locale.US, "%.1fs",
                        status.cooldownRemainingMs / 1000.0));
            }
        }
        if (details.length() > 0) {
            boundAgentDetail.setText(details.toString());
            boundAgentDetail.setVisibility(View.VISIBLE);
        } else {
            boundAgentDetail.setVisibility(View.GONE);
        }

        boolean canControl = agentActionHandler != null
                || (boundController != null && boundController.canControlAgent());
        boundAgentApproveButton.setVisibility(canControl && awaiting ? View.VISIBLE : View.GONE);
        boundAgentDenyButton.setVisibility(canControl && awaiting ? View.VISIBLE : View.GONE);
        boundAgentPauseButton.setVisibility(canControl && active ? View.VISIBLE : View.GONE);
        boundAgentTakeOverButton.setVisibility(canControl && (active || paused) ? View.VISIBLE : View.GONE);
        boundAgentResetButton.setVisibility(canControl && killed ? View.VISIBLE : View.GONE);

        boundAgentAuditList.removeAllViews();
        if (available && !status.auditTail.isEmpty()) {
            boundAgentAuditList.setVisibility(View.VISIBLE);
            for (NativeWorkstationAgent.AuditRow row : status.auditTail) {
                String line = row.summary.isEmpty()
                        ? row.tool
                        : (row.tool.isEmpty() ? row.summary : row.tool + " · " + row.summary);
                if (!row.outcome.isEmpty()) {
                    line = line + " [" + row.outcome + "]";
                }
                TextView tv = text(R.style.TextAppearance_Nightjar_Supporting, com.google.android.material.R.attr.colorOnSurfaceVariant);
                tv.setText(line);
                tv.setSingleLine(true);
                tv.setEllipsize(TextUtils.TruncateAt.END);
                boundAgentAuditList.addView(tv, new LinearLayout.LayoutParams(
                        ViewGroup.LayoutParams.MATCH_PARENT, ViewGroup.LayoutParams.WRAP_CONTENT));
            }
        } else {
            boundAgentAuditList.setVisibility(View.GONE);
        }

        if (hasFeedback) {
            boundAgentFeedback.setText(agentFeedback);
            int color = agentFeedbackError
                    ? colorAttr(androidx.appcompat.R.attr.colorError)
                    : colorAttr(com.google.android.material.R.attr.colorOnSurfaceVariant);
            boundAgentFeedback.setTextColor(color);
            boundAgentFeedback.setVisibility(View.VISIBLE);
        } else {
            boundAgentFeedback.setVisibility(View.GONE);
        }

        boundAgentBanner.setVisibility(View.VISIBLE);
    }

    private void placeMenu(boolean inRow) {
        if (boundToolbar == null || inRow == (detailsButton.getParent() != headerBand)) return;
        if (inRow) {
            headerBand.removeView(detailsButton);
            boundToolbar.setPageMenu(detailsButton);
        } else {
            boundToolbar.setPageMenu(null);
            headerBand.addView(detailsButton);
        }
        updateFocusLinks();
    }

    private void renderBoundChrome() {
        if (hostState == null) return;
        if (boundToolbar != null) {
            placeMenu(hostState.hasAttachment());
            boundToolbar.render();
            boundToolbar.setVisibility(boundToolbar.isNeeded() ? View.VISIBLE : View.GONE);
        }
        updateAgentBanner();
        if (boundSwitcher != null) boundSwitcher.render();
        if (boundSurfaceHost != null) {
            viewport.showPicture(hostState.hasAttachment(), hostState.grants().control
                    && hostState.presentationKind() == WorkHostState.PresentationKind.FULL_DESKTOP);
        }
        updateSession();
    }

    void attachPanel(@NonNull WorkspacePanel panel) {
        if (hostState != null && boundSubViews != null) {
            if (attachedPanel == panel
                    && panel.getParent() == boundSubViews.overviewView().workspaceSlot()) {
                updateSession();
                return;
            }
            detachPanel();
            attachedPanel = panel;
            boundSubViews.overviewView().setWorkspacePanel(panel);
            updateSession();
            updateFocusLinks();
            return;
        }
        if (attachedPanel == panel && panel.getParent() == contentSlot) {
            updateSession();
            return;
        }
        detachPanel();
        attachedPanel = panel;
        if (panel.getParent() instanceof ViewGroup) {
            ((ViewGroup) panel.getParent()).removeView(panel);
        }
        FrameLayout.LayoutParams params = new FrameLayout.LayoutParams(
                ViewGroup.LayoutParams.MATCH_PARENT, ViewGroup.LayoutParams.WRAP_CONTENT);
        params.bottomMargin = spaceXl;
        contentSlot.addView(panel, params);
        status.setVisibility(View.GONE);
        viewport.scrollTo(0, 0);
        updateSession();
        updateFocusLinks();
    }

    void detachPanel() {
        if (attachedPanel == null) return;
        if (hostState != null && boundSubViews != null) {
            boundSubViews.overviewView().clearWorkspacePanel();
            attachedPanel = null;
            updateSession();
            updateFocusLinks();
            return;
        }
        contentSlot.removeView(attachedPanel);
        attachedPanel = null;
        viewport.scrollTo(0, 0);
        status.setVisibility(View.VISIBLE);
        updateSession();
        updateFocusLinks();
    }

    void clear() {
        viewport.leave();
        viewport.scrollTo(0, 0);
        titleView.setText("");
        hostStepView.setText("");
        detailsButton.setContentDescription(null);
        detailsButton.setVisibility(View.GONE);
        pcsButton.setVisibility(View.GONE);
        detachPanel();
    }

    void announceRechecked() {
        CharSequence state = sessionStatusView.getText();
        if (state != null && state.length() > 0) {
            sessionStatusView.announceForAccessibility(state);
        }
    }

    @Nullable
    View firstFocusable() {
        if (hostState != null && hostState.hasAttachment()) return viewport.expandButton();
        if (detailsButton.getVisibility() == View.VISIBLE && detailsButton.isFocusable()) {
            return detailsButton;
        }
        return firstContentControl();
    }

    @Nullable
    View firstContentControl() {
        if (hostState != null && boundRoot != null) {
            for (View control : boundRoot.getFocusables(View.FOCUS_FORWARD)) {
                if (control.isEnabled() && control.isFocusable() && control.isShown()) return control;
            }
            return null;
        }
        if (attachedPanel == null) return refreshButton;
        // The panel and its scroll container are deliberately not focusable. In particular,
        // an interrupted session's sole control is Retry inside a freshly rebuilt scroll body.
        for (View control : attachedPanel.getFocusables(View.FOCUS_FORWARD)) {
            if (control.isEnabled() && control.isFocusable()) return control;
        }
        return null;
    }

    private boolean menuInHeader() {
        return detailsButton.getParent() == headerBand;
    }

    @Nullable
    View belowMenu() {
        // Once attached the first content control is a sibling on this same row.
        return menuInHeader() ? firstContentControl() : detailsButton.focusSearch(View.FOCUS_DOWN);
    }

    private void updateFocusLinks() {
        if (!menuInHeader()) {
            detailsButton.setNextFocusUpId(viewport.expandButton().getId());
            detailsButton.setNextFocusDownId(View.NO_ID);
            return;
        }
        int downId = View.NO_ID;
        if (hostState != null) {
            View first = firstContentControl();
            if (first != null && first.getId() != View.NO_ID) downId = first.getId();
        } else if (attachedPanel == null) {
            downId = refreshButton.getId();
        }
        detailsButton.setNextFocusUpId(R.id.shell_work);
        detailsButton.setNextFocusDownId(downId);
        refreshButton.setNextFocusUpId(detailsButton.getVisibility() == View.VISIBLE ? detailsButton.getId() : R.id.shell_work);
    }

    private void updateSession() {
        Session next;
        if (hostState != null) {
            if (hostState.isBlocked()) {
                next = Session.INTERRUPTED;
            } else if (hostState.isActive()
                    && (hostState.hasAttachment() || attachedPanel != null)) {
                next = Session.CONNECTED;
            } else if (attachedPanel != null) {
                next = attachedPanel.isInterrupted() ? Session.INTERRUPTED : Session.CONNECTED;
            } else {
                next = Session.NONE;
            }
        } else {
            next = attachedPanel == null ? Session.NONE
                    : attachedPanel.isInterrupted() ? Session.INTERRUPTED : Session.CONNECTED;
        }
        updateCounts();
        if (session == next) return;
        session = next;
        boolean interrupted = session == Session.INTERRUPTED;
        GradientDrawable dot = new GradientDrawable();
        dot.setShape(GradientDrawable.OVAL);
        dot.setColor(colorAttr(interrupted ? R.attr.glassWarn : R.attr.glassOk));
        stateDot.setBackground(dot);
        sessionStatusView.setText(session == Session.CONNECTED ? R.string.ws_session_connected
                : interrupted ? R.string.ws_interrupted : R.string.ws_no_active_session);
        // What needs a look is in the page's own ink.
        sessionStatusView.setTextColor(colorAttr(interrupted ? com.google.android.material.R.attr.colorOnSurface
                : com.google.android.material.R.attr.colorOnSurfaceVariant));
    }

    /** What runs in the workstation, once the PC has said so. */
    private void updateCounts() {
        boolean known = hostState != null && hostState.hasStatus() && !hostState.isEnded();
        countsView.setVisibility(known ? View.VISIBLE : View.GONE);
        if (!known) return;
        String counts = context.getString(R.string.ws_apps) + ": " + hostState.appCount()
                + " · " + context.getString(R.string.ws_displays) + ": " + hostState.displayCount();
        if (!TextUtils.equals(counts, countsView.getText())) countsView.setText(counts);
    }

    private TextView text(int appearance, int ink) {
        TextView view = new TextView(context);
        TextViewCompat.setTextAppearance(view, appearance);
        view.setTextColor(colorAttr(ink));
        view.setFocusable(false);
        view.setSaveEnabled(false);
        return view;
    }

    /** The app's own button, reached by a remote and never focused by a touch. */
    private MaterialButton iconButton(int icon) {
        MaterialButton button = button(R.layout.work_button, "", icon);
        button.setText(null);
        button.setIconPadding(0);
        button.setIconGravity(MaterialButton.ICON_GRAVITY_TEXT_START);
        int touch = context.getResources().getDimensionPixelSize(R.dimen.touch_target);
        int inset = (touch - button.getIconSize()) / 2;
        button.setPadding(inset, 0, inset, 0);
        return button;
    }

    private MaterialButton button(int layout, CharSequence label, int icon) {
        MaterialButton button = (MaterialButton) LayoutInflater.from(context).inflate(layout, null);
        button.setId(View.generateViewId());
        button.setText(label);
        if (icon != 0) button.setIconResource(icon);
        button.setFocusableInTouchMode(false);
        button.setSaveEnabled(false);
        button.setSaveFromParentEnabled(false);
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.O) button.setDefaultFocusHighlightEnabled(false);
        return button;
    }

    private WrapRow wrapRow() {
        WrapRow row = new WrapRow(context);
        row.setClipChildren(false);
        row.setClipToPadding(false);
        row.setSaveEnabled(false);
        row.setSaveFromParentEnabled(false);
        return row;
    }

    private void addTo(WrapRow row, View button) {
        ViewGroup.MarginLayoutParams params = new ViewGroup.MarginLayoutParams(
                ViewGroup.LayoutParams.WRAP_CONTENT, ViewGroup.LayoutParams.WRAP_CONTENT);
        params.setMarginStart(spaceS);
        row.addView(button, params);
    }

    /** Over the whole width, {@code gap} pixels under what is above it. */
    private static LinearLayout.LayoutParams below(int gap) {
        LinearLayout.LayoutParams params = new LinearLayout.LayoutParams(
                ViewGroup.LayoutParams.MATCH_PARENT, ViewGroup.LayoutParams.WRAP_CONTENT);
        params.topMargin = gap;
        return params;
    }

    private int colorAttr(int attr) {
        return MaterialColors.getColor(context, attr, Color.TRANSPARENT);
    }

    TextView titleView() { return titleView; }
    TextView onlineView() { return onlineView; }
    TextView sessionStatusView() { return sessionStatusView; }
    TextView workspacesTitleView() { return workspacesTitle; }
    TextView limitationView() { return limitationView; }
    TextView hostStepView() { return hostStepView; }
    MaterialButton detailsButton() { return detailsButton; }
    MaterialButton refreshButton() { return refreshButton; }
    MaterialButton gamesButton() { return gamesButton; }
    MaterialButton pcsButton() { return pcsButton; }
    FrameLayout contentSlot() { return contentSlot; }
    @Nullable WorkHostState hostState() { return hostState; }
    @Nullable WorkToolbar workToolbar() { return boundToolbar; }
    @Nullable LinearLayout agentBanner() { return boundAgentBanner; }
    @Nullable TextView agentTitleView() { return boundAgentTitle; }
    @Nullable TextView agentDetailView() { return boundAgentDetail; }
    @Nullable TextView agentFeedbackView() { return boundAgentFeedback; }
    @Nullable MaterialButton agentApproveButton() { return boundAgentApproveButton; }
    @Nullable MaterialButton agentDenyButton() { return boundAgentDenyButton; }
    @Nullable MaterialButton agentPauseButton() { return boundAgentPauseButton; }
    @Nullable MaterialButton agentTakeOverButton() { return boundAgentTakeOverButton; }
    @Nullable MaterialButton agentResetButton() { return boundAgentResetButton; }
    @Nullable WorkWindowSwitcher windowSwitcher() { return boundSwitcher; }
    @Nullable WorkSurfaceHost primarySurfaceHost() { return boundSurfaceHost; }
    @Nullable WorkSubViews workSubViews() { return boundSubViews; }

    /** Constrains wide-screen content width while keeping full width on phones. */
    @SuppressLint("ViewConstructor")
    private static final class MaxWidthLinearLayout extends LinearLayout {
        private final int maxWidthPx;

        MaxWidthLinearLayout(Context context, int maxWidthPx) {
            super(context);
            this.maxWidthPx = maxWidthPx;
        }

        @Override
        protected void onMeasure(int widthMeasureSpec, int heightMeasureSpec) {
            int mode = MeasureSpec.getMode(widthMeasureSpec);
            int size = MeasureSpec.getSize(widthMeasureSpec);
            if (maxWidthPx > 0 && mode != MeasureSpec.UNSPECIFIED && size > maxWidthPx) {
                widthMeasureSpec = MeasureSpec.makeMeasureSpec(maxWidthPx, mode);
            }
            super.onMeasure(widthMeasureSpec, heightMeasureSpec);
        }
    }
}

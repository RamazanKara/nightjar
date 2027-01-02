/** Overview tab for a live Nightjar Work destination: readiness, members and primary actions. */
package com.limelight.workstation;

import android.content.Context;
import android.view.View;
import android.view.ViewGroup;
import android.widget.LinearLayout;
import android.widget.TextView;

import androidx.annotation.NonNull;

import com.google.android.material.button.MaterialButton;
import com.limelight.R;
import com.limelight.ui.FailureMessage;
import com.limelight.ui.RowGroup;

/**
 * Shows readiness, controller and viewer membership, the local biometric/PIN notice and the
 * primary Start / Resume / Continue here / Watch actions. It never starts a workstation merely
 * by being rendered; only an explicit tap on a primary action asks the host.
 */
public final class WorkOverviewView extends LinearLayout {
    private final WorkHostState state;
    private final TextView readinessView;
    private final TextView controllerView;
    private final TextView viewersView;
    private final TextView noticeView;
    private final TextView workspaceHeading;
    private final LinearLayout workspaceSlot;
    private final TextView workspaceHint;
    private final TextView statusMessageView;
    private final LinearLayout details;
    private String shownError;
    private final WorkViewersView viewerManagement;
    private final WorkBrowserInviteView browserInvite;
    private final MaterialButton continueButton;
    private final MaterialButton cancelButton;
    private final MaterialButton disconnectButton;
    private final MaterialButton endButton;
    private final LinearLayout actions;
    private final RowGroup session;
    private final LinearLayout columns;
    private final MaterialButton watchButton;
    private final MaterialButton handoffButton;
    private final MaterialButton refreshButton;

    public WorkOverviewView(@NonNull Context context, @NonNull WorkHostState state) {
        super(context);
        this.state = state;
        setOrientation(VERTICAL);
        setClipChildren(false);
        setClipToPadding(false);
        setSaveEnabled(false);
        setSaveFromParentEnabled(false);

        // What to do comes first. Only what continues the work is ruby: leaving it is a quiet button.
        continueButton = WorkStyle.button(context, context.getString(R.string.ws_overview_start), true);
        continueButton.setId(View.generateViewId());
        cancelButton = WorkStyle.button(context, context.getString(R.string.ws_dialog_cancel), false);
        cancelButton.setId(View.generateViewId());
        cancelButton.setVisibility(View.GONE);
        disconnectButton = WorkStyle.button(context, context.getString(R.string.ws_toolbar_disconnect), false);
        disconnectButton.setId(View.generateViewId());
        disconnectButton.setContentDescription(context.getString(R.string.ws_toolbar_disconnect_desc));
        watchButton = WorkStyle.button(context, context.getString(R.string.ws_overview_watch), false);
        watchButton.setId(View.generateViewId());
        handoffButton = WorkStyle.button(context, context.getString(R.string.ws_overview_handoff), false);
        handoffButton.setId(View.generateViewId());
        endButton = WorkStyle.danger(context, context.getString(R.string.ws_toolbar_end));
        endButton.setId(View.generateViewId());
        disconnectButton.setIconResource(R.drawable.ic_stream_leave);
        endButton.setIconResource(R.drawable.ic_glass_power);
        int height = getResources().getDimensionPixelSize(R.dimen.stage_action);
        for (MaterialButton button : new MaterialButton[] {continueButton, cancelButton, disconnectButton, watchButton, handoffButton, endButton}) {
            button.setMinHeight(height);
            button.setMinimumHeight(height);
        }
        actions = WorkStyle.column(context);
        WorkStyle.add(actions, new WorkActions(context, continueButton, cancelButton, disconnectButton, watchButton, handoffButton, endButton), 0);
        WorkStyle.add(this, actions, 0);

        statusMessageView = WorkStyle.supporting(context, "");
        statusMessageView.setAccessibilityLiveRegion(View.ACCESSIBILITY_LIVE_REGION_POLITE);
        WorkStyle.add(actions, statusMessageView, R.dimen.nj_space_m);
        details = WorkStyle.column(context);
        actions.addView(details);

        columns = WorkStyle.column(context);
        WorkStyle.addSection(this, columns);
        LinearLayout workspaces = WorkStyle.column(context);
        columns.addView(workspaces);
        workspaceHeading = WorkStyle.sectionTitle(context,
                context.getString(R.string.ws_overview_recent_workspaces));
        WorkStyle.add(workspaces, workspaceHeading, 0);
        workspaceHint = WorkStyle.supporting(context,
                context.getString(R.string.ws_overview_recent_workspaces_hint));
        WorkStyle.add(workspaces, workspaceHint, R.dimen.nj_space_xs);
        workspaceSlot = WorkStyle.column(context);
        WorkStyle.add(workspaces, workspaceSlot, 0);

        LinearLayout sessionColumn = WorkStyle.column(context);
        columns.addView(sessionColumn);
        WorkStyle.add(sessionColumn, WorkRow.heading(context,
                WorkStyle.sectionTitle(context, context.getString(R.string.native_section_session))), 0);
        session = WorkStyle.group(context);
        WorkStyle.add(sessionColumn, session, R.dimen.nj_space_xs);

        refreshButton = WorkStyle.button(context,
                context.getString(R.string.ws_overview_check_readiness), false);
        refreshButton.setId(View.generateViewId());
        WorkRow readiness = new WorkRow(context, context.getString(R.string.ws_overview_readiness_title), null)
                .add(refreshButton);
        readinessView = readiness.name();
        noticeView = readiness.addNote("");
        session.addView(readiness);

        WorkRow controller = new WorkRow(context, context.getString(R.string.ws_overview_controller_none), null);
        controllerView = controller.name();
        session.addView(controller);

        viewerManagement = new WorkViewersView(context, state);
        WorkRow viewers = new WorkRow(context, context.getString(R.string.ws_overview_none), null)
                .add(viewerManagement.inviteToggle());
        viewersView = viewers.name();
        LinearLayout viewerRows = WorkStyle.column(context);
        viewerRows.addView(viewers);
        viewerRows.addView(viewerManagement);
        session.addView(viewerRows);

        browserInvite = new WorkBrowserInviteView(context, state, this::render);
        session.addView(browserInvite);

        continueButton.setOnClickListener(v -> {
            if (!state.hasStatus() || state.isEnded()) {
                state.start();
            } else if (state.isDetached()) {
                state.resume();
            } else if (state.hasAttachment()) {
                render();
            } else if (state.grants().control) {
                state.handoff();
            } else {
                state.watch();
            }
        });
        cancelButton.setOnClickListener(v -> state.cancelStart());
        disconnectButton.setOnClickListener(v -> {
            if (state.hasAttachment()) state.disconnect();
            else render();
        });
        watchButton.setOnClickListener(v -> state.watch());
        handoffButton.setOnClickListener(v -> {
            WorkHostState.AttachmentIdentity confirmed = state.currentAttachmentIdentity();
            WorkLifecycleDialogs.confirmHandoff(getContext(), () -> state.releaseControl(confirmed));
        });
        endButton.setOnClickListener(v ->
                WorkLifecycleDialogs.confirmEnd(getContext(), () -> state.end(true)));
        refreshButton.setOnClickListener(v -> state.refreshStatus());

        render();
    }

    /** Updates the existing controls in place; the workspace slot stays mounted for its panel. */
    public void render() {
        Context context = getContext();
        if (!state.hasStatus()) {
            readinessView.setText(context.getString(R.string.ws_overview_readiness_format,
                    context.getString(R.string.ws_overview_readiness_not_checked)));
        } else {
            String phase = state.phase();
            String label;
            if ("active".equals(phase)) {
                label = context.getString(state.isReady()
                        ? R.string.ws_overview_readiness_active_ready
                        : R.string.ws_overview_readiness_active_not_ready);
            } else if ("detached".equals(phase)) {
                label = context.getString(R.string.ws_overview_readiness_detached);
            } else if ("blocked".equals(phase)) {
                label = context.getString(R.string.ws_overview_readiness_blocked);
            } else if ("ended".equals(phase)) {
                label = context.getString(R.string.ws_overview_readiness_ended);
            } else {
                label = context.getString(R.string.ws_overview_readiness_phase, phase);
            }
            readinessView.setText(context.getString(R.string.ws_overview_readiness_format, label));
        }

        WorkHostState.Member controller = state.controller();
        controllerView.setText(controller == null
                ? context.getString(R.string.ws_overview_controller_none)
                : context.getString(R.string.ws_overview_controller_format,
                        WorkViewersView.memberLabel(context, controller)));
        String viewersValue;
        if (state.viewers().isEmpty()) {
            viewersValue = context.getString(R.string.ws_overview_none);
        } else {
            StringBuilder viewerList = new StringBuilder();
            for (int i = 0; i < state.viewers().size(); i++) {
                if (i > 0) viewerList.append(", ");
                WorkHostState.Member viewer = state.viewers().get(i);
                viewerList.append(WorkViewersView.memberLabel(context, viewer));
            }
            viewersValue = viewerList.toString();
        }
        viewersView.setText(context.getString(R.string.ws_overview_viewers_format, viewersValue));

        WorkHostState.Grants grants = state.grants();
        noticeView.setText(context.getString(grants.approvalRequired
                ? R.string.ws_overview_notice_approval
                : R.string.ws_overview_notice_biometric));
        boolean attached = state.hasStatus() && !state.isEnded() && !state.isDetached() && state.hasAttachment();
        // What has to happen before connecting is no news to somebody who is connected.
        noticeView.setVisibility(attached ? View.GONE : View.VISIBLE);

        boolean primaryIsWatch = false;
        if (!state.hasStatus() || state.isEnded()) {
            continueButton.setText(context.getString(R.string.ws_overview_start));
        } else if (state.isDetached()) {
            continueButton.setText(context.getString(R.string.ws_files_resume));
        } else if (grants.control) {
            continueButton.setText(context.getString(R.string.ws_toolbar_continue_here));
        } else {
            continueButton.setText(context.getString(R.string.ws_overview_watch));
            primaryIsWatch = !attached;
        }
        // Starting has the play mark, as a game does; the other words say what they do.
        continueButton.setIconResource(!state.hasStatus() || state.isEnded() || state.isDetached() ? R.drawable.ic_glass_play : 0);
        // The one that takes over keeps the focus the other had.
        boolean starting = state.isStarting() && !attached;
        View shown = attached ? disconnectButton : starting ? cancelButton : continueButton;
        View hidden = attached ? continueButton : disconnectButton;
        boolean focused = hidden.isFocused() || (starting && continueButton.isFocused());
        boolean ending = state.isEnding();
        shown.setVisibility(ending ? View.GONE : View.VISIBLE);
        if (focused) shown.requestFocus();
        if (attached) {
            continueButton.setVisibility(View.GONE);
            cancelButton.setVisibility(View.GONE);
        } else if (starting) {
            continueButton.setVisibility(View.GONE);
            disconnectButton.setVisibility(View.GONE);
        } else {
            cancelButton.setVisibility(View.GONE);
            disconnectButton.setVisibility(View.GONE);
        }
        boolean showWatch = !ending && !starting && state.hasStatus() && !state.isEnded() && !state.isDetached()
                && !state.hasAttachment() && !primaryIsWatch;
        watchButton.setVisibility(showWatch ? View.VISIBLE : View.GONE);
        watchButton.setEnabled(showWatch);
        handoffButton.setVisibility(state.canReleaseControl() && !ending ? View.VISIBLE : View.GONE);
        handoffButton.setEnabled(state.canReleaseControl());
        endButton.setVisibility(attached && grants.control && !ending ? View.VISIBLE : View.GONE);

        viewerManagement.render();
        browserInvite.render();
        // A live refresh must preserve the open explanation and TV focus on its button.
        String error = state.lastError();
        if (error == null || !error.equals(shownError)) {
            shownError = error;
            details.removeAllViews();
            String waiting = starting
                    ? context.getString(grants.approvalRequired
                            ? R.string.ws_overview_notice_approval
                            : R.string.ws_app_state_starting)
                    : null;
            String message = error != null ? error
                    : waiting != null ? waiting
                    : state.lastMessage() != null ? state.lastMessage() : "";
            statusMessageView.setText(message);
            statusMessageView.setVisibility(message.isEmpty() ? View.GONE : View.VISIBLE);
            statusMessageView.setTextColor(error != null ? WorkStyle.error(context) : WorkStyle.onSurfaceVariant(context));
            if (error != null) FailureMessage.inline(statusMessageView, details);
        }

        showWorkspaceHint();
        requestLayout();
    }

    /**
     * Hands the page the actions and what came of them, to stand under the PC's name whatever section is shown. This view goes on
     * keeping them up to date.
     */
    public View releaseActions() {
        removeView(actions);
        ((LayoutParams) columns.getLayoutParams()).topMargin = 0;
        return actions;
    }

    /** Mounts a live WorkspacePanel inside the overview without replacing the surrounding controls. */
    public void setWorkspacePanel(View panel) {
        if (panel != null && panel.getParent() == workspaceSlot
                && workspaceSlot.getChildCount() == 1 && workspaceSlot.getChildAt(0) == panel) {
            showWorkspaceHint();
            return;
        }
        workspaceSlot.removeAllViews();
        if (panel != null) {
            if (panel.getParent() instanceof ViewGroup) {
                ((ViewGroup) panel.getParent()).removeView(panel);
            }
            workspaceSlot.addView(panel, new LayoutParams(
                    ViewGroup.LayoutParams.MATCH_PARENT, ViewGroup.LayoutParams.WRAP_CONTENT));
        }
        showWorkspaceHint();
    }

    /** The panel brings its own heading; until it is there, the section says what it is for. */
    private void showWorkspaceHint() {
        boolean empty = workspaceSlot.getChildCount() == 0;
        workspaceHeading.setVisibility(empty ? View.VISIBLE : View.GONE);
        workspaceHint.setVisibility(empty ? View.VISIBLE : View.GONE);
        workspaceSlot.setVisibility(empty ? View.GONE : View.VISIBLE);
    }

    /** Workspaces and the session stand beside each other where both have the width of a phone, and under each other elsewhere. */
    @Override
    protected void onMeasure(int widthMeasureSpec, int heightMeasureSpec) {
        int gap = getResources().getDimensionPixelSize(R.dimen.work_section_gap);
        int least = Math.round(getResources().getDimension(R.dimen.work_column)
                * Math.max(1f, getResources().getConfiguration().fontScale));
        boolean beside = MeasureSpec.getMode(widthMeasureSpec) != MeasureSpec.UNSPECIFIED
                && MeasureSpec.getSize(widthMeasureSpec) - getPaddingLeft() - getPaddingRight() >= 2 * least + gap;
        columns.setOrientation(beside ? HORIZONTAL : VERTICAL);
        for (int i = 0; i < columns.getChildCount(); i++) {
            LayoutParams params = (LayoutParams) columns.getChildAt(i).getLayoutParams();
            params.width = beside ? 0 : LayoutParams.MATCH_PARENT;
            params.weight = beside ? 1f : 0f;
            params.setMarginStart(beside && i > 0 ? gap : 0);
            params.topMargin = beside || i == 0 ? 0 : gap;
        }
        super.onMeasure(widthMeasureSpec, heightMeasureSpec);
    }

    /** What the session shows, full desktop or app windows, stands with the session's other facts. */
    void setPresentationRow(View row) {
        session.addView(row, 1);
    }

    public void clearWorkspacePanel() {
        setWorkspacePanel(null);
    }

    public LinearLayout workspaceSlot() { return workspaceSlot; }
    /** The action the page is about: continuing the work, or leaving it while this device is in it. */
    public MaterialButton primaryButton() {
        return disconnectButton.getVisibility() == View.VISIBLE ? disconnectButton : continueButton;
    }
    public MaterialButton watchButton() { return watchButton; }
    public MaterialButton handoffButton() { return handoffButton; }
    public MaterialButton endButton() { return endButton; }
    public MaterialButton refreshButton() { return refreshButton; }
    public TextView readinessView() { return readinessView; }
    public TextView controllerView() { return controllerView; }
    public TextView viewersView() { return viewersView; }
    public TextView noticeView() { return noticeView; }
    public TextView statusMessageView() { return statusMessageView; }
    WorkViewersView viewerManagement() { return viewerManagement; }
}

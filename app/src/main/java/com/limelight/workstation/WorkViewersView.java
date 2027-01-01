/** Controller-only viewer invitations and exact-visit removal for the Work overview. */
package com.limelight.workstation;

import android.content.Context;
import android.view.View;
import android.widget.LinearLayout;
import android.widget.TextView;

import androidx.annotation.NonNull;
import androidx.annotation.Nullable;
import androidx.core.view.ViewCompat;

import com.google.android.material.button.MaterialButton;
import com.limelight.R;

import java.util.ArrayList;
import java.util.List;

/**
 * Compact, collapsible paired-device invitation list plus exact-visit removal for the live
 * controller. Idle render never contacts the host; only explicit button presses do. Opaque
 * device keys are never rendered, announced or logged, and eligibility collapses on detach or
 * role loss.
 */
final class WorkViewersView extends LinearLayout {
    private final WorkHostState state;
    private final LinearLayout activeViewersList;
    private final MaterialButton inviteToggle;
    private final LinearLayout inviteCard;
    private final TextView instructionView;
    private final MaterialButton refreshButton;
    private final LinearLayout eligibleList;
    private final TextView emptyView;
    private final List<ViewerRow> viewerRows = new ArrayList<>();
    private final List<EligibleRow> eligibleRows = new ArrayList<>();
    @Nullable private WorkHostState.AttachmentIdentity owner;
    private boolean expanded;
    private String viewerSignature = "";
    private String eligibleSignature = "";

    private static final class ViewerRow {
        final MaterialButton action;

        ViewerRow(MaterialButton action) {
            this.action = action;
        }
    }

    private static final class EligibleRow {
        final WorkHostState.Invitee invitee;
        final MaterialButton action;

        EligibleRow(WorkHostState.Invitee invitee, MaterialButton action) {
            this.invitee = invitee;
            this.action = action;
        }
    }

    WorkViewersView(@NonNull Context context, @NonNull WorkHostState state) {
        super(context);
        this.state = state;
        setOrientation(VERTICAL);
        setClipChildren(false);
        setClipToPadding(false);
        setSaveEnabled(false);
        setSaveFromParentEnabled(false);

        activeViewersList = WorkStyle.column(context);
        addView(activeViewersList);

        inviteToggle = WorkStyle.button(context, context.getString(R.string.ws_viewers_invite), false);
        inviteToggle.setId(View.generateViewId());

        inviteCard = WorkStyle.column(context);
        addView(inviteCard);
        refreshButton = WorkStyle.button(context, context.getString(R.string.ws_viewers_refresh), false);
        refreshButton.setId(View.generateViewId());
        WorkRow instruction = new WorkRow(context, "", null).add(refreshButton);
        instructionView = instruction.addNote(context.getString(R.string.ws_viewers_instruction));
        inviteCard.addView(instruction);

        eligibleList = WorkStyle.column(context);
        inviteCard.addView(eligibleList);

        emptyView = WorkStyle.supporting(context, "");
        emptyView.setAccessibilityLiveRegion(View.ACCESSIBILITY_LIVE_REGION_POLITE);
        int side = getResources().getDimensionPixelSize(R.dimen.row_padding);
        emptyView.setPaddingRelative(side, 0, side, side);
        inviteCard.addView(emptyView);

        inviteToggle.setOnClickListener(v -> {
            expanded = !expanded;
            if (expanded && canAct() && !state.hasViewerListLoaded()) {
                state.refreshViewers();
            }
            render();
        });
        refreshButton.setOnClickListener(v -> {
            if (!canAct()) return;
            state.refreshViewers();
            render();
        });
    }

    private boolean canAct() {
        return owner != null && state.hasLiveControlAttachment()
                && state.matchesAttachment(owner) && !state.viewerRequestPending();
    }

    void render() {
        final Context context = getContext();
        final WorkHostState.AttachmentIdentity current = state.hasLiveControlAttachment()
                ? state.currentAttachmentIdentity() : null;
        if (current == null || !current.equals(owner)) {
            owner = current;
            expanded = false;
            clearRows();
        }
        if (current == null) {
            setVisibility(GONE);
            inviteToggle.setVisibility(GONE);
            inviteToggle.setText("");
            inviteToggle.setSelected(false);
            ViewCompat.setStateDescription(inviteToggle, null);
            inviteCard.setVisibility(GONE);
            instructionView.setText("");
            refreshButton.setText("");
            emptyView.setText("");
            return;
        }
        setVisibility(VISIBLE);
        inviteToggle.setVisibility(VISIBLE);
        boolean pending = state.viewerRequestPending();
        instructionView.setText(context.getString(R.string.ws_viewers_instruction));
        refreshButton.setText(context.getString(pending
                ? R.string.folders_loading : R.string.ws_viewers_refresh));

        List<WorkHostState.Member> viewers = state.viewers();
        String nextViewerSignature = viewerSignature(viewers);
        if (!nextViewerSignature.equals(viewerSignature)) {
            viewerSignature = nextViewerSignature;
            rebuildViewerRows(context, current, viewers);
        }
        activeViewersList.setVisibility(viewerRows.isEmpty() ? GONE : VISIBLE);
        for (ViewerRow row : viewerRows) {
            row.action.setEnabled(!pending);
        }

        inviteToggle.setText(context.getString(expanded
                ? R.string.ws_viewers_hide : R.string.ws_viewers_invite));
        inviteToggle.setSelected(expanded);
        ViewCompat.setStateDescription(inviteToggle, context.getString(expanded
                ? R.string.ws_state_expanded : R.string.ws_state_collapsed));
        inviteCard.setVisibility(expanded ? VISIBLE : GONE);
        refreshButton.setEnabled(!pending);

        List<WorkHostState.Invitee> invitees = state.invitees();
        String nextEligibleSignature = inviteeSignature(invitees);
        if (!nextEligibleSignature.equals(eligibleSignature)) {
            eligibleSignature = nextEligibleSignature;
            rebuildEligibleRows(context, current, invitees);
        }
        if (pending && (!state.hasInviteeSnapshot() || invitees.isEmpty())) {
            eligibleList.setVisibility(GONE);
            emptyView.setVisibility(VISIBLE);
            emptyView.setText(context.getString(R.string.folders_loading));
        } else if (!state.hasInviteeSnapshot()) {
            eligibleList.setVisibility(GONE);
            emptyView.setVisibility(VISIBLE);
            emptyView.setText(context.getString(state.hasViewerListLoaded()
                    ? R.string.ws_viewers_unsupported : R.string.ws_viewers_refresh_hint));
        } else if (invitees.isEmpty()) {
            eligibleList.setVisibility(GONE);
            emptyView.setVisibility(VISIBLE);
            emptyView.setText(context.getString(R.string.ws_viewers_none));
        } else if (pending) {
            eligibleList.setVisibility(VISIBLE);
            emptyView.setVisibility(VISIBLE);
            emptyView.setText(context.getString(R.string.folders_loading));
        } else {
            eligibleList.setVisibility(VISIBLE);
            emptyView.setVisibility(GONE);
            emptyView.setText("");
        }
        for (EligibleRow row : eligibleRows) {
            row.action.setEnabled(!pending && !row.invitee.invited);
        }
        requestLayout();
    }

    private void clearRows() {
        activeViewersList.removeAllViews();
        eligibleList.removeAllViews();
        viewerRows.clear();
        eligibleRows.clear();
        viewerSignature = "";
        eligibleSignature = "";
    }

    private void rebuildViewerRows(@NonNull Context context,
                                   @NonNull WorkHostState.AttachmentIdentity bound,
                                   @NonNull List<WorkHostState.Member> viewers) {
        activeViewersList.removeAllViews();
        viewerRows.clear();
        for (int i = 0; i < viewers.size(); i++) {
            final WorkHostState.Member viewer = viewers.get(i);
            if (viewer.visit == 0L) continue;
            final String displayName = memberLabel(context, viewer);
            MaterialButton remove = WorkStyle.button(context,
                    context.getString(R.string.ws_viewers_remove), false);
            remove.setId(View.generateViewId());
            remove.setContentDescription(context.getString(
                    R.string.ws_viewers_remove_a11y, displayName));
            remove.setOnClickListener(v -> {
                if (!canAct() || !state.matchesAttachment(bound)) return;
                state.removeViewer(viewer.visit);
                render();
            });
            activeViewersList.addView(new WorkRow(context, displayName, null).add(remove));
            viewerRows.add(new ViewerRow(remove));
        }
    }

    private void rebuildEligibleRows(@NonNull Context context,
                                     @NonNull WorkHostState.AttachmentIdentity bound,
                                     @NonNull List<WorkHostState.Invitee> invitees) {
        eligibleList.removeAllViews();
        eligibleRows.clear();
        for (int i = 0; i < invitees.size(); i++) {
            final WorkHostState.Invitee invitee = invitees.get(i);
            final String displayName = displayName(context, invitee.name);
            MaterialButton action = WorkStyle.button(context, context.getString(
                    invitee.invited ? R.string.ws_viewers_invited
                            : R.string.ws_viewers_invite_action), false);
            action.setId(View.generateViewId());
            action.setContentDescription(context.getString(
                    invitee.invited ? R.string.ws_viewers_invited_a11y
                            : R.string.ws_viewers_invite_a11y, displayName));
            action.setOnClickListener(v -> {
                if (!canAct() || !state.matchesAttachment(bound) || invitee.invited) return;
                state.inviteViewer(invitee);
                render();
            });
            eligibleList.addView(new WorkRow(context, displayName, null).add(action));
            eligibleRows.add(new EligibleRow(invitee, action));
        }
    }

    /** Opens the invitation. It stands in the row that says who is watching. */
    MaterialButton inviteToggle() {
        return inviteToggle;
    }

    @NonNull
    static String memberLabel(Context context, WorkHostState.Member member) {
        String name = displayName(context, member.device);
        return member.away ? name + " · " + context.getString(R.string.pcview_menu_header_offline) : name;
    }

    @NonNull
    private static String displayName(@NonNull Context context, @Nullable String name) {
        String value = name == null ? "" : name;
        return value.trim().isEmpty()
                ? context.getString(R.string.ws_overview_unknown_device)
                : value;
    }

    @NonNull
    private static String viewerSignature(@NonNull List<WorkHostState.Member> viewers) {
        StringBuilder out = new StringBuilder();
        for (WorkHostState.Member viewer : viewers) {
            if (viewer.visit == 0L) continue;
            out.append(viewer.visit).append('|').append(viewer.device.length())
                    .append(':').append(viewer.device).append('|').append(viewer.away).append('\n');
        }
        return out.toString();
    }

    @NonNull
    private static String inviteeSignature(@NonNull List<WorkHostState.Invitee> invitees) {
        StringBuilder out = new StringBuilder();
        for (WorkHostState.Invitee invitee : invitees) {
            out.append(invitee.device.length()).append(':').append(invitee.device)
                    .append('|').append(invitee.name.length()).append(':')
                    .append(invitee.name).append('|').append(invitee.invited).append('\n');
        }
        return out.toString();
    }
}

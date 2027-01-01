/** Compact, auto-hiding, zero-blur toolbar for a live Nightjar Work destination. */
package com.limelight.workstation;

import android.content.Context;
import android.os.Handler;
import android.os.Looper;
import android.text.TextUtils;
import android.view.Gravity;
import android.view.View;
import android.view.ViewGroup;
import android.widget.HorizontalScrollView;
import android.widget.LinearLayout;
import android.widget.TextView;

import androidx.annotation.NonNull;
import androidx.annotation.Nullable;

import com.google.android.material.button.MaterialButton;
import com.limelight.R;
import com.limelight.ui.ActionSheet;
import com.limelight.ui.AppTheme;
import com.limelight.ui.GlassButton;

import java.util.ArrayList;
import java.util.List;

/**
 * Work controls stay reachable by touch and controller on phones, foldables, tablets, TV and
 * handhelds. The secondary action row auto-hides after a short idle period while the local input
 * release and indicators remain visible. Surfaces are opaque and never use blur.
 */
public final class WorkToolbar extends LinearLayout {
    private static final long AUTO_HIDE_DELAY_MS = 4000L;

    /** Parent hook for opening the shared window/display switcher strip and agent preemption. */
    public interface Callbacks {
        void onToggleWindowSwitcher();
        /** Called when the user clicks the one-click Take over chip to preempt the AI agent. */
        default void onAgentTakeOver() { }
        /** Called when the user explicitly requests pausing the AI agent. */
        default void onAgentPause() { }
    }

    private static final int AGENT_VISUAL_INACTIVE = 0;
    private static final int AGENT_VISUAL_ACTIVE = 1;
    private static final int AGENT_VISUAL_PAUSED = 2;

    private final WorkHostState state;
    private final Callbacks callbacks;
    @Nullable private final Handler handler;
    private final Runnable autoHide = this::hideControls;

    private final LinearLayout compactRow;
    private final MaterialButton releaseButton;
    private final TextView agentBadge;
    private final MaterialButton agentTakeOverButton;
    private final MaterialButton agentFeedToggleButton;
    private final LinearLayout agentFeedContainer;
    private final MaterialButton toggleButton;
    private final TextView sharingIndicator;
    private final TextView recordingIndicator;
    private final TextView audienceIndicator;
    private final HorizontalScrollView controlsScroll;
    private final LinearLayout controlsRow;
    private final MaterialButton switcherButton;
    private final MaterialButton continueButton;
    private final MaterialButton disconnectButton;
    private final MaterialButton restartButton;
    private final MaterialButton endButton;
    private boolean autoHidden;
    /** The page has Disconnect, Hand off and End in its head: the bar leaves them to it. */
    private boolean actionsInHead;
    @Nullable private MaterialButton[] pageButtons;
    @Nullable private View pageMenu;
    private boolean agentFeedExpanded;
    private int lastAgentVisualState = -1;
    private boolean lastHighContrast;
    @Nullable private Runnable agentTakeOverHandler;
    @Nullable private Runnable agentPauseHandler;

    public WorkToolbar(@NonNull Context context, @NonNull WorkHostState state,
                       @NonNull Callbacks callbacks) {
        super(context);
        this.state = state;
        this.callbacks = callbacks;
        setOrientation(VERTICAL);
        setBackground(surface(context, false, false));
        int pad = getResources().getDimensionPixelSize(R.dimen.nj_space_m);
        setPadding(pad, pad, pad, pad);
        setClipChildren(false);
        setClipToPadding(false);
        setSaveEnabled(false);
        setSaveFromParentEnabled(false);
        setFocusable(false);
        setDescendantFocusability(FOCUS_AFTER_DESCENDANTS);
        Looper looper = Looper.getMainLooper();
        handler = looper == null ? null : new Handler(looper);

        compactRow = WorkStyle.row(context);
        releaseButton = WorkStyle.button(context,
                context.getString(R.string.ws_toolbar_release_input), false);
        releaseButton.setId(View.generateViewId());
        releaseButton.setOnClickListener(v -> {
            WorkSessionController controller = WorkSessionController.forState(state);
            if (controller != null) controller.toggleLocalInput();
            else state.releaseLocalInput();
            render();
        });
        compactRow.addView(releaseButton);

        agentBadge = WorkStyle.text(context,
                context.getString(R.string.ws_toolbar_agent_active));
        agentBadge.setId(View.generateViewId());
        agentBadge.setTextAppearance(context, R.style.TextAppearance_Nightjar_Name);
        agentBadge.setSingleLine(true);
        agentBadge.setEllipsize(TextUtils.TruncateAt.END);
        agentBadge.setGravity(Gravity.CENTER_VERTICAL);
        agentBadge.setPadding(WorkStyle.dp(context, 10), WorkStyle.dp(context, 6),
                WorkStyle.dp(context, 10), WorkStyle.dp(context, 6));
        agentBadge.setFocusable(false);
        agentBadge.setVisibility(View.GONE);
        LayoutParams agentBadgeParams = new LayoutParams(
                ViewGroup.LayoutParams.WRAP_CONTENT, ViewGroup.LayoutParams.WRAP_CONTENT);
        agentBadgeParams.setMarginStart(WorkStyle.dp(context, 8));
        compactRow.addView(agentBadge, agentBadgeParams);

        agentTakeOverButton = WorkStyle.button(context,
                context.getString(R.string.ws_toolbar_agent_take_over), false);
        agentTakeOverButton.setId(View.generateViewId());
        agentTakeOverButton.setContentDescription(
                context.getString(R.string.ws_toolbar_agent_take_over_desc));
        agentTakeOverButton.setVisibility(View.GONE);
        agentTakeOverButton.setOnClickListener(v -> {
            Runnable handler = agentTakeOverHandler;
            if (handler != null) {
                handler.run();
            } else {
                callbacks.onAgentTakeOver();
            }
        });
        LayoutParams takeOverParams = new LayoutParams(
                ViewGroup.LayoutParams.WRAP_CONTENT, ViewGroup.LayoutParams.WRAP_CONTENT);
        takeOverParams.setMarginStart(WorkStyle.dp(context, 8));
        compactRow.addView(agentTakeOverButton, takeOverParams);

        agentFeedToggleButton = WorkStyle.segment(context,
                context.getString(R.string.ws_toolbar_agent_actions));
        agentFeedToggleButton.setId(View.generateViewId());
        agentFeedToggleButton.setContentDescription(
                context.getString(R.string.ws_toolbar_agent_actions_desc));
        agentFeedToggleButton.setVisibility(View.GONE);
        agentFeedToggleButton.setOnClickListener(v -> setAgentFeedExpanded(!agentFeedExpanded));
        LayoutParams feedToggleParams = new LayoutParams(
                ViewGroup.LayoutParams.WRAP_CONTENT, ViewGroup.LayoutParams.WRAP_CONTENT);
        feedToggleParams.setMarginStart(WorkStyle.dp(context, 8));
        compactRow.addView(agentFeedToggleButton, feedToggleParams);

        toggleButton = WorkStyle.button(context,
                context.getString(R.string.ws_toolbar_hide_controls), false);
        toggleButton.setId(View.generateViewId());
        toggleButton.setOnClickListener(v -> {
            if (autoHidden) showControls(); else hideControls();
        });
        toggleButton.setOnFocusChangeListener((v, hasFocus) -> {
            if (hasFocus && autoHidden) showControls();
        });
        LayoutParams toggleParams = new LayoutParams(
                ViewGroup.LayoutParams.WRAP_CONTENT, ViewGroup.LayoutParams.WRAP_CONTENT);
        toggleParams.setMarginStart(WorkStyle.dp(context, 8));
        compactRow.addView(toggleButton, toggleParams);

        sharingIndicator = WorkStyle.supporting(context,
                context.getString(R.string.ws_toolbar_not_sharing));
        sharingIndicator.setSingleLine(true);
        LayoutParams indicatorParams = new LayoutParams(
                ViewGroup.LayoutParams.WRAP_CONTENT, ViewGroup.LayoutParams.WRAP_CONTENT);
        indicatorParams.setMarginStart(WorkStyle.dp(context, 8));
        compactRow.addView(sharingIndicator, indicatorParams);

        recordingIndicator = WorkStyle.supporting(context,
                context.getString(R.string.ws_toolbar_not_recording));
        recordingIndicator.setSingleLine(true);
        LayoutParams recordingParams = new LayoutParams(
                ViewGroup.LayoutParams.WRAP_CONTENT, ViewGroup.LayoutParams.WRAP_CONTENT);
        recordingParams.setMarginStart(WorkStyle.dp(context, 8));
        compactRow.addView(recordingIndicator, recordingParams);

        audienceIndicator = WorkStyle.supporting(context,
                context.getString(R.string.ws_toolbar_audience_count, 0));
        audienceIndicator.setSingleLine(true);
        LayoutParams audienceParams = new LayoutParams(
                ViewGroup.LayoutParams.WRAP_CONTENT, ViewGroup.LayoutParams.WRAP_CONTENT);
        audienceParams.setMarginStart(WorkStyle.dp(context, 8));
        compactRow.addView(audienceIndicator, audienceParams);
        HorizontalScrollView compactScroll = WorkStyle.strip(context, compactRow);
        compactScroll.setHorizontalFadingEdgeEnabled(true);
        compactScroll.setFadingEdgeLength(getResources().getDimensionPixelSize(R.dimen.nj_space_l));
        addView(compactScroll);

        agentFeedContainer = new LinearLayout(context);
        agentFeedContainer.setId(View.generateViewId());
        agentFeedContainer.setOrientation(VERTICAL);
        agentFeedContainer.setPadding(WorkStyle.dp(context, 10), WorkStyle.dp(context, 6),
                WorkStyle.dp(context, 10), WorkStyle.dp(context, 6));
        agentFeedContainer.setSaveEnabled(false);
        agentFeedContainer.setSaveFromParentEnabled(false);
        agentFeedContainer.setFocusable(false);
        agentFeedContainer.setVisibility(View.GONE);
        LayoutParams feedParams = new LayoutParams(
                ViewGroup.LayoutParams.MATCH_PARENT, ViewGroup.LayoutParams.WRAP_CONTENT);
        feedParams.topMargin = WorkStyle.dp(context, 6);
        addView(agentFeedContainer, feedParams);

        controlsRow = WorkStyle.row(context);
        controlsScroll = WorkStyle.strip(context, controlsRow);
        controlsScroll.setHorizontalFadingEdgeEnabled(true);
        controlsScroll.setFadingEdgeLength(getResources().getDimensionPixelSize(R.dimen.nj_space_l));

        switcherButton = addControl(context.getString(R.string.ws_toolbar_switch_window));
        switcherButton.setOnClickListener(v -> callbacks.onToggleWindowSwitcher());
        continueButton = addControl(context.getString(R.string.ws_toolbar_continue_here));
        continueButton.setOnClickListener(v -> {
            if (!state.hasStatus() || state.isEnded()) {
                state.start();
            } else if (state.isDetached()) {
                state.resume();
            } else if (state.hasAttachment()) {
                WorkHostState.AttachmentIdentity confirmed = state.currentAttachmentIdentity();
                WorkLifecycleDialogs.confirmHandoff(getContext(),
                        () -> state.releaseControl(confirmed));
            } else if (state.grants().control) {
                state.handoff();
            } else {
                state.watch();
            }
        });
        disconnectButton = addControl(context.getString(R.string.ws_toolbar_disconnect));
        disconnectButton.setContentDescription(
                context.getString(R.string.ws_toolbar_disconnect_desc));
        disconnectButton.setOnClickListener(v -> state.disconnect());
        restartButton = addControl(context.getString(R.string.ws_toolbar_restart));
        restartButton.setOnClickListener(v -> {
            List<String> affected = new ArrayList<>();
            for (WorkHostState.App app : state.apps()) {
                affected.add(getContext().getString(R.string.ws_apps_item_id, app.appId));
            }
            if (affected.isEmpty() && state.appCount() > 0) {
                affected.add(getContext().getString(
                        R.string.ws_apps_reported_by_host, state.appCount()));
            }
            WorkLifecycleDialogs.confirmRestart(getContext(), affected, () -> state.restart(true));
        });
        endButton = addControl(context.getString(R.string.ws_toolbar_end));
        ((GlassButton) endButton).setDanger();
        endButton.setOnClickListener(v ->
                WorkLifecycleDialogs.confirmEnd(getContext(), () -> state.end(true)));

        LayoutParams controlsParams = new LayoutParams(controlsScroll.getLayoutParams().width,
                controlsScroll.getLayoutParams().height);
        int ring = getResources().getDimensionPixelSize(R.dimen.work_ring_room);
        controlsParams.setMargins(-ring, 0, -ring, -ring);
        addView(controlsScroll, controlsParams);

        setOnFocusChangeListener((v, hasFocus) -> {
            if (hasFocus) {
                showControls();
            } else if (!controlsRow.hasFocus()) {
                scheduleAutoHide();
            }
        });
        render();
        scheduleAutoHide();
    }

    /** The bar's fill, with a coloured rim while an AI agent has or had the input. */
    private static android.graphics.drawable.Drawable surface(Context context, boolean agent, boolean paused) {
        boolean rimmed = agent || AppTheme.isHighContrast(context);
        return WorkStyle.rounded(context, WorkStyle.color(context, R.attr.glassGroupFill, WorkStyle.surface(context)),
                agent ? WorkStyle.agentBorder(context, paused) : WorkStyle.separator(context), 18, rimmed ? 2 : 0);
    }

    private MaterialButton addControl(String label) {
        MaterialButton button = WorkStyle.button(getContext(), label, false);
        button.setId(View.generateViewId());
        button.setOnFocusChangeListener((v, hasFocus) -> {
            if (hasFocus) {
                showControls();
            } else if (!controlsRow.hasFocus()) {
                scheduleAutoHide();
            }
        });
        LinearLayout.LayoutParams params = new LinearLayout.LayoutParams(
                ViewGroup.LayoutParams.WRAP_CONTENT, ViewGroup.LayoutParams.WRAP_CONTENT);
        params.setMarginEnd(WorkStyle.dp(getContext(), 8));
        controlsRow.addView(button, params);
        return button;
    }

    /** For a page that has the session's actions in its head ({@link WorkOverviewView#releaseActions}). */
    public void setActionsInHead() {
        if (!actionsInHead) {
            actionsInHead = true;
            // Leave the live sharing, microphone and supervision indicators in their own strip.
            removeView(controlsScroll);
            controlsScroll.removeView(controlsRow);
            controlsRow.removeAllViews();
            compactRow.removeView(releaseButton);
            compactRow.removeView(toggleButton);
            pageButtons = new MaterialButton[]{switcherButton, releaseButton, restartButton, toggleButton};
            for (MaterialButton button : pageButtons) {
                LayoutParams params = new LayoutParams(LayoutParams.WRAP_CONTENT, LayoutParams.WRAP_CONTENT);
                params.setMarginEnd(getResources().getDimensionPixelSize(R.dimen.nj_space_s));
                controlsRow.addView(button, params);
            }
            controlsRow.addView(new View(getContext()), new LayoutParams(0, 0, 1));
            addView(controlsRow, 0, new LayoutParams(LayoutParams.MATCH_PARENT, LayoutParams.WRAP_CONTENT));
            lastAgentVisualState = -1;
        }
        render();
    }

    /** The page's PC menu stays at the end of the row even when the heading doesn't fit. */
    public void setPageMenu(@Nullable View menu) {
        if (pageMenu == menu) return;
        if (pageMenu != null) controlsRow.removeView(pageMenu);
        pageMenu = menu;
        if (menu != null) controlsRow.addView(menu);
    }

    @Override protected void onMeasure(int widthSpec, int heightSpec) {
        if (pageButtons != null && pageMenu != null && pageMenu.getVisibility() == VISIBLE) {
            int free = MeasureSpec.getSize(widthSpec) - getPaddingLeft() - getPaddingRight();
            int gap = getResources().getDimensionPixelSize(R.dimen.nj_space_s);
            pageMenu.measure(0, 0);
            free -= pageMenu.getMeasuredWidth();
            for (MaterialButton button : pageButtons) {
                boolean hidden = autoHidden && (button == switcherButton || button == restartButton);
                if (hidden || button == restartButton && state.isEnding()) {
                    button.setVisibility(GONE);
                    continue;
                }
                button.measure(0, 0);
                free -= button.getMeasuredWidth() + gap;
                button.setVisibility(free >= 0 ? VISIBLE : GONE);
            }
        }
        super.onMeasure(widthSpec, heightSpec);
    }

    /** Hidden actions use the same handlers and confirmations as their buttons. */
    public void addOverflow(ActionSheet sheet) {
        WorkHostState.AttachmentIdentity owner = state.currentAttachmentIdentity();
        if (pageButtons == null || owner == null) return;
        boolean wasHidden = autoHidden;
        for (MaterialButton button : pageButtons) {
            if (button.getVisibility() == VISIBLE || button == restartButton && state.isEnding()) continue;
            int icon = button == switcherButton ? R.drawable.ic_app
                    : button == releaseButton ? R.drawable.ic_mouse_pointer
                    : button == restartButton ? R.drawable.ic_refresh
                    : autoHidden ? R.drawable.ic_visibility : R.drawable.ic_visibility_off;
            sheet.addAction(icon, button.getText()).setOnClickListener(v -> {
                sheet.dismiss();
                if (!isAttachedToWindow() || !state.matchesAttachment(owner) || !button.isEnabled()) return;
                if (button == restartButton && state.isEnding()) return;
                if (button == toggleButton && wasHidden != autoHidden) return;
                button.performClick();
            });
        }
    }

    /** Whether the bar has anything to do or to say: nothing of it works before this device is in the session. */
    public boolean isNeeded() {
        return state.hasAttachment() || state.isRecording() || state.isMicrophoneActive() || state.isSharing() || isAgentBorderActive();
    }

    /** Updates indicators and labels without touching visibility or blur. */
    public void render() {
        Context context = getContext();
        sharingIndicator.setText(state.isSharing()
                ? context.getString(R.string.ws_toolbar_sharing_count, state.audienceCount())
                : context.getString(R.string.ws_toolbar_not_sharing));
        sharingIndicator.setTextColor(WorkStyle.onSurface(context));
        boolean recording = state.isRecording() || state.isMicrophoneActive();
        recordingIndicator.setText(context.getString(
                recording ? R.string.ws_toolbar_recording : R.string.ws_toolbar_not_recording));
        recordingIndicator.setContentDescription(context.getString(recording
                ? (state.isMicrophoneActive()
                        ? R.string.ws_toolbar_mic_recording_desc
                        : R.string.ws_toolbar_recording_desc)
                : R.string.ws_toolbar_mic_off_desc));
        recordingIndicator.setTextColor(recording
                ? WorkStyle.accentInk(context) : WorkStyle.onSurfaceVariant(context));
        audienceIndicator.setText(context.getString(R.string.ws_toolbar_audience_count,
                state.audienceCount()));
        // Only what is going on is worth a word.
        sharingIndicator.setVisibility(state.isSharing() ? View.VISIBLE : View.GONE);
        recordingIndicator.setVisibility(recording ? View.VISIBLE : View.GONE);
        audienceIndicator.setVisibility(!state.isSharing() && state.audienceCount() > 0 ? View.VISIBLE : View.GONE);
        releaseButton.setText(context.getString(state.isInputReleased()
                ? R.string.ws_toolbar_input_released : R.string.ws_toolbar_release_input));
        releaseButton.setContentDescription(context.getString(state.isInputReleased()
                ? R.string.ws_toolbar_agent_take_over : R.string.ws_toolbar_release_input_desc));
        boolean canContinue = state.hasAttachment() ? state.canReleaseControl() : state.grants().control;
        boolean ending = state.isEnding();
        continueButton.setVisibility(canContinue && !actionsInHead && !ending ? View.VISIBLE : View.GONE);
        disconnectButton.setVisibility(actionsInHead || ending ? View.GONE : View.VISIBLE);
        endButton.setVisibility(actionsInHead || ending ? View.GONE : View.VISIBLE);
        restartButton.setVisibility(ending ? View.GONE : View.VISIBLE);
        String continueLabel;
        if (!state.hasStatus() || state.isEnded()) {
            continueLabel = context.getString(R.string.ws_overview_start);
        } else if (state.isDetached()) {
            continueLabel = context.getString(R.string.ws_files_resume);
        } else if (state.hasAttachment()) {
            continueLabel = context.getString(R.string.ws_overview_handoff);
        } else {
            continueLabel = context.getString(R.string.ws_toolbar_continue_here);
        }
        continueButton.setText(continueLabel);
        toggleButton.setText(context.getString(autoHidden
                ? R.string.ws_toolbar_show_controls : R.string.ws_toolbar_hide_controls));
        renderAgentHud(context);
        if (actionsInHead) {
            boolean indicators = state.isSharing() || recording || state.audienceCount() > 0
                    || isAgentBorderActive();
            ((View) compactRow.getParent()).setVisibility(indicators ? VISIBLE : GONE);
        }
    }

    private void renderAgentHud(Context context) {
        WorkHostState.AgentHudInfo hud = state.agentHud();
        boolean showAgent = hud.active() || hud.paused();
        boolean paused = hud.paused();
        boolean highContrast = AppTheme.isHighContrast(context);
        int visualState = !showAgent
                ? AGENT_VISUAL_INACTIVE
                : (paused ? AGENT_VISUAL_PAUSED : AGENT_VISUAL_ACTIVE);

        if (visualState != lastAgentVisualState || highContrast != lastHighContrast) {
            lastAgentVisualState = visualState;
            lastHighContrast = highContrast;
            boolean plain = actionsInHead && !showAgent;
            int edge = plain ? 0 : getResources().getDimensionPixelSize(R.dimen.nj_space_m);
            setPadding(edge, edge, edge, edge);
            setBackground(plain ? null : surface(context, showAgent, paused));
            if (showAgent) {
                int fill = WorkStyle.agentFill(context, paused);
                int rim = WorkStyle.agentRim(context, paused);
                int ink = WorkStyle.agentInk(context, paused);
                int stroke = highContrast ? 2 : 0;
                agentBadge.setBackground(WorkStyle.rounded(context, fill, rim, 12, stroke));
                agentBadge.setTextColor(ink);
                agentFeedContainer.setBackground(WorkStyle.rounded(context, fill, rim, 12, stroke));
            }
        }

        if (!showAgent) {
            agentFeedExpanded = false;
            agentBadge.setVisibility(View.GONE);
            agentTakeOverButton.setVisibility(View.GONE);
            agentFeedToggleButton.setVisibility(View.GONE);
            agentFeedContainer.setVisibility(View.GONE);
            agentFeedContainer.removeAllViews();
            return;
        }

        String badgeText;
        if (paused) {
            badgeText = context.getString(R.string.ws_toolbar_agent_paused);
        } else if (!hud.takeoverHotkey().isEmpty()) {
            badgeText = context.getString(
                    R.string.ws_toolbar_agent_active_hotkey, hud.takeoverHotkey());
        } else {
            badgeText = context.getString(R.string.ws_toolbar_agent_active);
        }
        agentBadge.setText(badgeText);
        agentBadge.setContentDescription(badgeText);
        agentBadge.setVisibility(View.VISIBLE);
        // Only show the one-click Take over chip while the agent is actively driving input.
        agentTakeOverButton.setVisibility(!paused && hud.active() ? View.VISIBLE : View.GONE);
        agentFeedToggleButton.setVisibility(View.VISIBLE);
        renderAgentFeed(context, hud, paused);
    }

    private void renderAgentFeed(Context context, WorkHostState.AgentHudInfo hud, boolean paused) {
        agentFeedToggleButton.setSelected(agentFeedExpanded);
        androidx.core.view.ViewCompat.setStateDescription(agentFeedToggleButton,
                context.getString(agentFeedExpanded ? R.string.native_on : R.string.native_off));
        agentFeedContainer.removeAllViews();
        if (!agentFeedExpanded) {
            agentFeedContainer.setVisibility(View.GONE);
            return;
        }
        agentFeedContainer.setVisibility(View.VISIBLE);
        int ink = WorkStyle.agentInk(context, paused);
        int secondary = (ink & 0x00FFFFFF) | 0xD9000000;
        List<WorkHostState.AgentActionItem> actions = hud.recentActions();
        if (actions.isEmpty()) {
            TextView empty = WorkStyle.supporting(context,
                    context.getString(R.string.ws_toolbar_agent_feed_empty));
            empty.setTextColor(ink);
            empty.setSingleLine(true);
            empty.setEllipsize(TextUtils.TruncateAt.END);
            agentFeedContainer.addView(empty);
            return;
        }
        int limit = Math.min(actions.size(), WorkHostState.AgentHudInfo.MAX_RECENT_ACTIONS);
        for (int i = 0; i < limit; i++) {
            WorkHostState.AgentActionItem item = actions.get(i);
            LinearLayout row = WorkStyle.row(context);
            String leftText = item.summary().isEmpty()
                    ? item.tool()
                    : (item.tool().isEmpty() ? item.summary() : item.tool() + " · " + item.summary());
            TextView actionView = WorkStyle.supporting(context, leftText);
            actionView.setTextColor(ink);
            actionView.setSingleLine(true);
            actionView.setEllipsize(TextUtils.TruncateAt.END);
            LayoutParams actionParams = new LayoutParams(
                    0, ViewGroup.LayoutParams.WRAP_CONTENT, 1f);
            row.addView(actionView, actionParams);

            if (!item.outcome().isEmpty()) {
                TextView outcomeView = WorkStyle.supporting(context, item.outcome());
                outcomeView.setTextColor(secondary);
                outcomeView.setSingleLine(true);
                LayoutParams outcomeParams = new LayoutParams(
                        ViewGroup.LayoutParams.WRAP_CONTENT, ViewGroup.LayoutParams.WRAP_CONTENT);
                outcomeParams.setMarginStart(WorkStyle.dp(context, 8));
                row.addView(outcomeView, outcomeParams);
            }
            LayoutParams rowParams = new LayoutParams(
                    ViewGroup.LayoutParams.MATCH_PARENT, ViewGroup.LayoutParams.WRAP_CONTENT);
            if (i > 0) rowParams.topMargin = WorkStyle.dp(context, 2);
            agentFeedContainer.addView(row, rowParams);
        }
    }

    /**
     * Installs optional live session-transport handlers for agent takeover and pause.
     * When set, clicking the Take over chip invokes {@code onTakeOver} directly instead
     * of the fallback {@link Callbacks#onAgentTakeOver()} hook.
     */
    public void setAgentControlHandlers(@Nullable Runnable onTakeOver,
                                        @Nullable Runnable onPause) {
        this.agentTakeOverHandler = onTakeOver;
        this.agentPauseHandler = onPause;
    }

    /** Triggers the active agent pause callback (preferring the live transport handler). */
    public void requestAgentPause() {
        Runnable handler = agentPauseHandler;
        if (handler != null) {
            handler.run();
        } else {
            callbacks.onAgentPause();
        }
    }

    /** True while an AI agent is actively driving or paused; parent viewports draw a 2dp border. */
    public boolean isAgentBorderActive() {
        WorkHostState.AgentHudInfo hud = state.agentHud();
        return hud.active() || hud.paused();
    }

    /** Expands or collapses the compact 5-row recent AI agent actions strip. */
    public void setAgentFeedExpanded(boolean expanded) {
        agentFeedExpanded = expanded && isAgentBorderActive();
        renderAgentFeed(getContext(), state.agentHud(), state.agentHud().paused());
    }

    public boolean isAgentFeedExpanded() {
        return agentFeedExpanded;
    }

    /** Shows the secondary action row and schedules auto-hide after the idle delay. */
    public void showControls() {
        autoHidden = false;
        if (actionsInHead) requestLayout();
        else controlsScroll.setVisibility(View.VISIBLE);
        toggleButton.setText(getContext().getString(R.string.ws_toolbar_hide_controls));
        scheduleAutoHide();
    }

    /** Hides the secondary action row while keeping input release and indicators reachable. */
    public void hideControls() {
        boolean inside = actionsInHead ? switcherButton.hasFocus() || restartButton.hasFocus() : controlsRow.hasFocus();
        if (inside && !isInTouchMode()) {
            // A controller user is still inside the actions; keep them visible.
            scheduleAutoHide();
            return;
        }
        autoHidden = true;
        if (actionsInHead) requestLayout();
        else controlsScroll.setVisibility(View.GONE);
        toggleButton.setText(getContext().getString(R.string.ws_toolbar_show_controls));
    }

    public boolean isAutoHidden() {
        return autoHidden;
    }

    public void scheduleAutoHide() {
        if (handler == null) return;
        handler.removeCallbacks(autoHide);
        if (autoHidden) return;
        handler.postDelayed(autoHide, AUTO_HIDE_DELAY_MS);
    }

    @Override
    protected void onDetachedFromWindow() {
        if (handler != null) handler.removeCallbacks(autoHide);
        super.onDetachedFromWindow();
    }

    @Override
    protected void onAttachedToWindow() {
        super.onAttachedToWindow();
        scheduleAutoHide();
    }

    public View compactRow() { return compactRow; }
    public TextView agentBadge() { return agentBadge; }
    public MaterialButton agentTakeOverButton() { return agentTakeOverButton; }
    public MaterialButton agentFeedToggleButton() { return agentFeedToggleButton; }
    public LinearLayout agentFeedContainer() { return agentFeedContainer; }
    public MaterialButton releaseInputButton() { return releaseButton; }
    public MaterialButton toggleButton() { return toggleButton; }
    public MaterialButton switcherButton() { return switcherButton; }
    public MaterialButton continueButton() { return continueButton; }
    public MaterialButton disconnectButton() { return disconnectButton; }
    public MaterialButton restartButton() { return restartButton; }
    public MaterialButton endButton() { return endButton; }
    public TextView sharingIndicator() { return sharingIndicator; }
    public TextView recordingIndicator() { return recordingIndicator; }
    public TextView audienceIndicator() { return audienceIndicator; }
    @Nullable public View controlsRow() { return controlsRow; }
    @Nullable public View controlsScroll() { return controlsScroll; }
}

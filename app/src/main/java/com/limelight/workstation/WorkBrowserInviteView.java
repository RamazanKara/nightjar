/** Controller-only browser invitations for the Work overview. */
package com.limelight.workstation;

import android.content.Context;
import android.content.SharedPreferences;
import android.graphics.Rect;
import android.graphics.Typeface;
import android.os.Build;
import android.preference.PreferenceManager;
import android.view.View;
import android.widget.LinearLayout;
import android.widget.TextView;
import android.widget.Toast;

import androidx.annotation.NonNull;
import androidx.annotation.Nullable;
import androidx.core.view.OneShotPreDrawListener;
import androidx.core.view.ViewCompat;

import com.google.android.material.button.MaterialButton;
import com.limelight.R;
import com.limelight.nvstream.jni.NightjarUiPolicyJni;
import com.limelight.ui.ChoiceButton;
import com.limelight.utils.BrowserInviteClipboard;

import java.util.Objects;

/** The address never contains the code. Revealed text exists only in this visible panel. */
final class WorkBrowserInviteView extends LinearLayout {
    /** How long a visit may last, as last chosen on this device. */
    static final String LENGTH_PREF = "work_browser_seconds";
    /** The words for {@link NightjarUiPolicyJni#workBrowserChoices}. */
    private static final int[] LENGTHS = {R.string.ws_browser_1_hour, R.string.ws_browser_4_hours,
            R.string.ws_browser_8_hours, R.string.ws_browser_1_day, R.string.ws_browser_7_days};
    private final WorkHostState state;
    private final MaterialButton toggle;
    private final LinearLayout details;
    private final TextView address;
    private final TextView pendingView;
    private final LinearLayout length;
    private final MaterialButton[] lengths = new MaterialButton[LENGTHS.length];
    private final TextView lapsed;
    private final MaterialButton issue;
    private final MaterialButton copy;
    private final MaterialButton reveal;
    private final TextView code;
    private final MaterialButton revoke;
    private final Runnable mask = this::hideCode;
    private final Runnable tick;
    @Nullable private WorkHostState.AttachmentIdentity owner;
    private boolean expanded;

    WorkBrowserInviteView(@NonNull Context context, @NonNull WorkHostState state,
                          @NonNull Runnable refreshOverview) {
        super(context);
        this.state = state;
        tick = refreshOverview;
        setOrientation(VERTICAL);
        setSaveFromParentEnabled(false);
        setClipChildren(false);
        setClipToPadding(false);
        toggle = WorkStyle.button(context, "", false);
        WorkRow invite = new WorkRow(context, "", null).add(toggle);
        invite.addNote(context.getString(R.string.ws_browser_hint));
        addView(invite);
        details = WorkStyle.block(context);
        details.setPaddingRelative(details.getPaddingStart(), 0, details.getPaddingEnd(), details.getPaddingBottom());
        addView(details);
        address = WorkStyle.text(context, "");
        address.setTextDirection(TEXT_DIRECTION_LTR);
        address.setTextIsSelectable(true);
        details.addView(address);
        pendingView = WorkStyle.supporting(context, context.getString(R.string.pcview_menu_header_unknown));
        pendingView.setAccessibilityLiveRegion(View.ACCESSIBILITY_LIVE_REGION_POLITE);
        pendingView.setVisibility(GONE);
        WorkStyle.add(details, pendingView, R.dimen.nj_space_s);
        length = WorkStyle.column(context);
        length.addView(WorkStyle.text(context, context.getString(R.string.ws_browser_length)));
        int[] choices = NightjarUiPolicyJni.workBrowserChoices(true);
        for (int i = 0; i < LENGTHS.length; i++) {
            int seconds = choices[i];
            lengths[i] = WorkStyle.segment(context, context.getString(LENGTHS[i]));
            lengths[i].setTag(seconds);
            ((ChoiceButton) lengths[i]).announceChecked(lengths[i]::isSelected);
            lengths[i].setOnClickListener(v -> {
                // The only choice of an older PC leaves the remembered one alone.
                if (seconds == chosenSeconds()) return;
                PreferenceManager.getDefaultSharedPreferences(context).edit().putInt(LENGTH_PREF, seconds).apply();
                render();
            });
        }
        WorkStyle.add(length, WorkStyle.buttons(context, lengths), R.dimen.nj_space_s);
        WorkStyle.add(details, length, R.dimen.nj_space_m);
        lapsed = WorkStyle.supporting(context, context.getString(R.string.ws_browser_lapsed));
        WorkStyle.add(details, lapsed, R.dimen.nj_space_m);
        issue = action(R.string.ws_browser_create);
        copy = action(R.string.ws_browser_copy);
        reveal = action(R.string.ws_browser_show);
        revoke = action(R.string.ws_browser_revoke);
        WorkStyle.add(details, WorkStyle.buttons(context, issue, copy, reveal, revoke), R.dimen.nj_space_m);
        code = WorkStyle.text(context, "");
        code.setTextDirection(TEXT_DIRECTION_LTR);
        code.setTypeface(Typeface.MONOSPACE);
        code.setSaveFromParentEnabled(false);
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.O) {
            code.setImportantForAutofill(IMPORTANT_FOR_AUTOFILL_NO);
        }
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.R) {
            code.setImportantForContentCapture(IMPORTANT_FOR_CONTENT_CAPTURE_NO);
        }
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.VANILLA_ICE_CREAM) {
            code.setContentSensitivity(CONTENT_SENSITIVITY_SENSITIVE);
        }
        WorkStyle.add(details, code, R.dimen.nj_space_m);

        toggle.setOnClickListener(v -> {
            expanded = !expanded;
            render();
        });
        issue.setOnClickListener(v -> {
            if (canAct()) state.issueBrowserGrant(chosenSeconds());
        });
        copy.setOnClickListener(v -> {
            WorkHostState.IssuedBrowserGrant grant = state.issuedBrowserGrant();
            WorkHostState.AttachmentIdentity identity = state.currentAttachmentIdentity();
            if (canAct() && grant != null && grant.codeRemainingMs() > 0 && identity != null) {
                boolean copied = BrowserInviteClipboard.copy(context, grant.token);
                if (copied) state.notifyLocalBrowserCodeCopied(identity);
                Toast.makeText(context, copied ? R.string.ws_browser_copied
                        : R.string.ws_browser_copy_error, Toast.LENGTH_SHORT).show();
            }
        });
        reveal.setOnClickListener(v -> {
            WorkHostState.IssuedBrowserGrant grant = state.issuedBrowserGrant();
            if (code.getVisibility() == VISIBLE || !canAct() || grant == null || grant.codeRemainingMs() == 0) {
                hideCode();
            } else {
                code.setText(grant.token);
                code.setVisibility(VISIBLE);
                reveal.setText(R.string.ws_browser_hide);
                // The code may be just below the fold on a phone or TV.
                // Wait for wrapping to finish and keep Hide in reach too.
                OneShotPreDrawListener.add(code, () -> {
                    if (code.isShown() && canAct()) {
                        details.requestRectangleOnScreen(new Rect(
                                code.getLeft(), ((View) reveal.getParent()).getTop() + reveal.getTop(), code.getRight(), code.getBottom() + WorkStyle.dp(context, 12)), true);
                    }
                });
                postDelayed(mask, Math.min(30_000L, grant.codeRemainingMs()));
            }
        });
        revoke.setOnClickListener(v -> {
            WorkHostState.IssuedBrowserGrant grant = state.issuedBrowserGrant();
            if (canAct() && grant != null) {
                hideCode();
                state.revokeBrowserGrant(grant.token);
            }
        });
    }

    private MaterialButton action(int label) {
        return WorkStyle.button(getContext(), getContext().getString(label), false);
    }

    private int chosenSeconds() {
        int saved = 0;
        SharedPreferences prefs = PreferenceManager.getDefaultSharedPreferences(getContext());
        try {
            saved = prefs.getInt(LENGTH_PREF, 0);
        } catch (ClassCastException damaged) {
            // The default below.
        }
        return NightjarUiPolicyJni.workBrowserSeconds(saved, state.browserCodesExpire());
    }

    private String timeLeft(long remainingMs) {
        int[] left = NightjarUiPolicyJni.workBrowserTimeLeft(remainingMs);
        int days = left[0], hours = left[1], minutes = left[2];
        Context context = getContext();
        if (days > 0) {
            return hours == 0 ? context.getString(R.string.ws_browser_time_days, days)
                    : context.getString(R.string.ws_browser_time_days_hours, days, hours);
        }
        if (hours == 0) return context.getString(R.string.ws_browser_time, minutes);
        return minutes == 0 ? context.getString(R.string.ws_browser_time_hours, hours)
                : context.getString(R.string.ws_browser_time_hours_minutes, hours, minutes);
    }

    private boolean canAct() {
        return expanded && state.canInviteBrowser() && state.matchesAttachment(owner)
                && !state.browserRequestPending();
    }

    void render() {
        removeCallbacks(tick);
        String url = state.canInviteBrowser() ? state.browserAddress() : null;
        WorkHostState.AttachmentIdentity current = url != null ? state.currentAttachmentIdentity() : null;
        if (!Objects.equals(owner, current)) {
            owner = current;
            expanded = false;
        }
        setVisibility(current == null ? GONE : VISIBLE);
        details.setVisibility(expanded ? VISIBLE : GONE);
        address.setText(url);
        WorkHostState.IssuedBrowserGrant grant = state.issuedBrowserGrant();
        boolean pending = state.browserRequestPending();
        long codeRemaining = grant == null ? 0 : grant.codeRemainingMs();
        if (!expanded || codeRemaining == 0 || pending) hideCode();
        if (current == null) {
            ViewCompat.setStateDescription(toggle, null);
            pendingView.setVisibility(GONE);
            return;
        }
        ViewCompat.setStateDescription(toggle, getContext().getString(
                expanded ? R.string.ws_state_expanded : R.string.ws_state_collapsed));
        pendingView.setVisibility(pending ? VISIBLE : GONE);
        if (grant == null) {
            toggle.setText(R.string.ws_browser_invite);
        } else {
            long remaining = Math.max(1, grant.remainingMs());
            toggle.setText(timeLeft(remaining));
            long next = Math.min(60_000L, codeRemaining > 0 ? codeRemaining : remaining);
            if (isAttachedToWindow()) postDelayed(tick, next);
        }
        length.setVisibility(grant == null ? VISIBLE : GONE);
        int chosen = chosenSeconds();
        int offered = NightjarUiPolicyJni.workBrowserChoices(state.browserCodesExpire()).length;
        for (int i = 0; i < lengths.length; i++) {
            MaterialButton choice = lengths[i];
            choice.setVisibility(i < offered ? VISIBLE : GONE);
            choice.setSelected(choice.getTag().equals(chosen));
            choice.setEnabled(!pending);
        }
        lapsed.setVisibility(grant != null && codeRemaining == 0 ? VISIBLE : GONE);
        issue.setVisibility(grant == null ? VISIBLE : GONE);
        issue.setEnabled(!pending);
        copy.setVisibility(codeRemaining == 0 ? GONE : VISIBLE);
        reveal.setVisibility(codeRemaining == 0 ? GONE : VISIBLE);
        revoke.setVisibility(grant == null ? GONE : VISIBLE);
        copy.setEnabled(!pending);
        reveal.setEnabled(!pending);
        revoke.setEnabled(!pending);
    }

    private void hideCode() {
        removeCallbacks(mask);
        code.setText("");
        code.setVisibility(GONE);
        reveal.setText(R.string.ws_browser_show);
    }

    @Override protected void onAttachedToWindow() {
        super.onAttachedToWindow();
        render();
    }

    @Override protected void onDetachedFromWindow() {
        removeCallbacks(tick);
        hideCode();
        super.onDetachedFromWindow();
    }

    @Override protected void onVisibilityChanged(@NonNull View changedView, int visibility) {
        super.onVisibilityChanged(changedView, visibility);
        if (visibility != VISIBLE && code != null) hideCode();
    }

    @Override public void onWindowFocusChanged(boolean hasWindowFocus) {
        super.onWindowFocusChanged(hasWindowFocus);
        if (!hasWindowFocus) hideCode();
    }
}

/** One localized sentence above the action. More context, including native PC diagnostics, stays available on demand. */
package com.limelight.ui;

import android.content.Context;
import android.text.TextUtils;
import android.util.TypedValue;
import android.view.Gravity;
import android.view.ViewGroup;
import android.widget.FrameLayout;
import android.widget.TextView;

import com.limelight.R;

import java.text.BreakIterator;

public final class FailureMessage {
    private FailureMessage() { }

    /** Respect explicit paragraphs as well as sentence boundaries in the current app language. */
    static int summaryEnd(Context context, CharSequence message) {
        if (TextUtils.isEmpty(message)) return 0;
        int line = TextUtils.indexOf(message, '\n');
        if (line < 1) line = message.length();
        BreakIterator sentences = BreakIterator.getSentenceInstance(context.getResources().getConfiguration().locale);
        sentences.setText(message.subSequence(0, line).toString());
        int end = sentences.next();
        if (end == BreakIterator.DONE) end = line;
        while (end > 0 && Character.isWhitespace(message.charAt(end - 1))) end--;
        return end;
    }

    /** PC and file errors can also carry a diagnostic after a localized colon. */
    private static CharSequence explanation(Context context, CharSequence message) {
        int end = summaryEnd(context, message);
        if (end == 0) return message;
        int detail = TextUtils.indexOf(message, ": ");
        if (detail < 0) detail = TextUtils.indexOf(message, '：');
        if (detail > 0 && detail < end) end = detail;
        while (end > 0 && Character.isSpaceChar(message.charAt(end - 1))) end--;
        return message.subSequence(0, end);
    }

    /** Use the dialog's own scrollable message so opening Details cannot cover the action on small screens. */
    public static NavigationDialogBuilder dialog(Context context, CharSequence message) {
        NavigationDialogBuilder builder = new NavigationDialogBuilder(context);
        CharSequence summary = explanation(context, message);
        builder.setMessage(summary);
        if (!TextUtils.equals(summary, message)) builder.setView(disclosure(context, null, summary, message, messageInset(context)));
        return builder;
    }

    /** The clip and file pages show failures in place, keeping their own Retry action. */
    public static void inline(TextView label, ViewGroup column) {
        CharSequence message = label.getText();
        CharSequence summary = explanation(label.getContext(), message);
        if (TextUtils.equals(summary, message)) return;
        label.setText(summary);
        column.addView(disclosure(label.getContext(), label, summary, message,
                label.getResources().getDimensionPixelSize(R.dimen.row_padding)));
    }

    /** Where a dialog starts its message, so the button below starts at the same edge. */
    private static int messageInset(Context context) {
        TypedValue padding = new TypedValue();
        context.getTheme().resolveAttribute(androidx.appcompat.R.attr.dialogPreferredPadding, padding, true);
        return TypedValue.complexToDimensionPixelSize(padding.data, context.getResources().getDisplayMetrics());
    }

    private static FrameLayout disclosure(Context context, TextView label, CharSequence summary, CharSequence message, int inset) {
        FrameLayout disclosure = new FrameLayout(context);
        disclosure.setPaddingRelative(inset, PageMetrics.ringReach(context), inset, PageMetrics.ringReach(context));
        // The padding is the room of the button's focus ring.
        disclosure.setClipToPadding(false);
        disclosure.setClipChildren(false);
        GlassButton toggle = new GlassButton(context, null);
        toggle.setId(R.id.conn_error_details);
        toggle.setText(R.string.settings_show_details);
        toggle.setIconResource(R.drawable.ic_expand_more);
        toggle.setOnClickListener(v -> {
            TextView shown = label != null ? label : v.getRootView().findViewById(android.R.id.message);
            if (shown == null) return;
            boolean expand = !toggle.isSelected();
            toggle.setSelected(expand);
            toggle.setText(expand ? R.string.settings_hide_details : R.string.settings_show_details);
            toggle.setIconResource(expand ? R.drawable.ic_expand_less : R.drawable.ic_expand_more);
            shown.setText(expand ? message : summary);
        });
        disclosure.addView(toggle, new FrameLayout.LayoutParams(ViewGroup.LayoutParams.WRAP_CONTENT,
                ViewGroup.LayoutParams.WRAP_CONTENT, Gravity.START));
        return disclosure;
    }
}

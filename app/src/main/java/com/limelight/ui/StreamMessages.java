package com.limelight.ui;

import android.app.Activity;
import android.content.Context;
import android.content.Intent;
import android.os.Handler;
import android.os.Looper;
import android.os.SystemClock;
import android.view.Gravity;
import android.widget.FrameLayout;
import android.widget.TextView;
import android.widget.Toast;

import com.limelight.R;
import com.limelight.computers.HostNotices;

import java.util.ArrayList;
import java.util.HashMap;
import java.util.LinkedHashMap;
import java.util.LinkedHashSet;
import java.util.List;
import java.util.Map;
import java.util.Set;

/**
 * What a stream tells the person, one message at a time. Something to act on, or that failed,
 * replaces whatever shows. A lasting "not supported" fact goes to the overlay's status line, and
 * shows as a message once per PC, and only while nothing else shows; otherwise a later stream says it.
 */
public final class StreamMessages {
    // How long Android keeps a toast up.
    static final long LONG_MS = 3500;
    static final long SHORT_MS = 2000;
    // After an alert's own time, the same text stays quiet this long: a caller that retries every
    // few seconds (a busy bitrate change, an unavailable display) must not re-toast it forever.
    // A different text is unaffected, and the same text may show again once the window passes.
    static final long ALERT_COOLDOWN_MS = 30_000;

    // The running streams' messages, keyed by the context each was built with, for binding code
    // that holds only a context (the video and input layers cannot reach Game's package-private
    // field). Game builds its messages with its activity, so a lookup by that activity lands on
    // that stream's screen even while a second (dual-screen) Game activity runs; keying by the
    // application context alone would route the second screen's alerts to the first. Set at
    // construction, cleared when the stream's screen goes (dropWaiting), so nothing routes into
    // a dead stream. Guarded by the map itself.
    private static final Map<Context, StreamMessages> activeByContext = new HashMap<>();

    /** Returns {@code true} while automatic non-fatal stream notices should stay in the status line only. */
    public interface NoticeSuppressor {
        boolean suppress();
    }

    private static final String FULL_COLOR_LOST_TOLD = "rubylight.fullColorLostTold";

    private final Context context;
    private final NoticeSuppressor suppressNotices;
    private final Set<String> notes = new LinkedHashSet<>();
    private final Map<String, String> statuses = new LinkedHashMap<>();
    // When an alerted text may show again (its showing time plus ALERT_COOLDOWN_MS), keyed by text.
    private final Map<String, Long> alertCoolingUntil = new HashMap<>();
    // The messages handed to Android, in the order it shows them; the last is the newest.
    private final List<Message> shown = new ArrayList<>();

    private static final class Message {
        final Runnable cancel;
        final CharSequence text;
        // When Android shows it (after the messages before it) and when it is gone.
        final long from, until;
        // A follow(): it must be seen in full, so a message that replaces it before its time is up
        // hands it on.
        final boolean follows;
        // Drawn in the stream's own window, which takes it along when it closes; a toast stays.
        final boolean inWindow;

        Message(Runnable cancel, CharSequence text, long from, long until, boolean follows, boolean inWindow) {
            this.cancel = cancel;
            this.text = text;
            this.from = from;
            this.until = until;
            this.follows = follows;
            this.inWindow = inWindow;
        }
    }

    public StreamMessages(Context context) {
        this(context, () -> false);
    }

    public StreamMessages(Context context, NoticeSuppressor suppressNotices) {
        this.context = context;
        this.suppressNotices = suppressNotices != null ? suppressNotices : () -> false;
        synchronized (activeByContext) {
            activeByContext.put(context, this);
        }
    }

    /**
     * The running stream's messages for {@code context}, or null when no stream is up. The exact
     * context wins (Game's activity, as the binding layers hold it), then the application
     * context (a stream built with it, or a caller holding only it). A caller holding some other
     * context of the app (UsbDriverService's service context) resolves to the sole running
     * stream; with several streams up that lookup is ambiguous and returns null rather than
     * landing on the wrong screen, and the caller falls back to its own toast.
     */
    public static StreamMessages activeFor(Context context) {
        synchronized (activeByContext) {
            if (context == null) {
                return activeByContext.size() == 1 ? activeByContext.values().iterator().next() : null;
            }
            StreamMessages messages = activeByContext.get(context);
            if (messages != null) return messages;
            Context app = context.getApplicationContext();
            if (app != null && app != context) {
                messages = activeByContext.get(app);
                if (messages != null) return messages;
            }
            return activeByContext.size() == 1 ? activeByContext.values().iterator().next() : null;
        }
    }

    /**
     * Something to act on, or a failure: shown now in place of what shows, unless it already shows
     * or the same text was shown within the cooldown after its time ran out.
     */
    public void alert(CharSequence text, int duration) {
        alert(text, duration, false);
    }

    /**
     * {@link #alert(CharSequence, int)} without the cooldown: for a stream-ending or
     * failure-dialog message, which must show even when the same text was shown moments earlier
     * (a lost-connection retry alert, say) — that text is the stream's last word, and dropping
     * it would leave the ending silent. Routine alerts keep the cooldown.
     */
    public void alertForce(CharSequence text, int duration) {
        alert(text, duration, true);
    }

    private void alert(CharSequence text, int duration, boolean force) {
        if (text == null || text.length() == 0) return;
        if (showing() && text.toString().contentEquals(newest().text) && !(force && newest().inWindow)) return;
        long now = SystemClock.uptimeMillis();
        if (!force) {
            Long coolingUntil = alertCoolingUntil.get(text.toString());
            if (coolingUntil != null) {
                if (coolingUntil > now) return;
                alertCoolingUntil.remove(text.toString());
            }
        }
        show(text, duration, false, force);
        alertCoolingUntil.put(text.toString(),
                now + (duration == Toast.LENGTH_LONG ? LONG_MS : SHORT_MS) + ALERT_COOLDOWN_MS);
    }

    public void alert(int text, int duration) {
        alert(context.getString(text), duration);
    }

    /** A terminal message stays until the player has read it, even with alerts off. */
    public static android.app.Dialog accessEndedDialog(Activity activity) {
        return new NavigationDialogBuilder(activity)
                .setTitle(R.string.device_access_title)
                .setMessage(R.string.device_access_ended)
                .setCancelable(false)
                .setPositiveButton(android.R.string.ok, (dialog, which) -> activity.finish())
                .create();
    }

    public void alertForce(int text, int duration) {
        alertForce(context.getString(text), duration);
    }

    /**
     * A fact that stays true for this PC. It joins the status line, and shows once per PC when nothing
     * else shows; while something does, the PC is not marked, so a later stream says it instead.
     * When automatic warnings/notices are suppressed, it records the status line only without toasting.
     */
    public void notice(String pcUuid, HostNotices.Notice notice, CharSequence text) {
        note(text);
        if (suppressNotices.suppress()) return;
        if (!showing() && HostNotices.claim(context, pcUuid, notice)) {
            show(text, Toast.LENGTH_LONG);
        }
    }

    /** A fact the connection already counted once for this PC: it shows only when nothing else does. */
    public void countedNotice(CharSequence text) {
        note(text);
        if (suppressNotices.suppress()) return;
        if (!showing()) show(text, Toast.LENGTH_LONG);
    }

    /**
     * Something the person must see that should not hide what shows, such as why their input does
     * nothing: it joins the status line and shows now, or right after the current message (Android
     * shows an app's messages in turn). A message that replaces it before its time is up is followed
     * by it again, in full: the person may not have read it.
     */
    public void follow(CharSequence text) {
        if (text == null || text.length() == 0) return;
        note(text);
        if (!showing()) {
            show(text, Toast.LENGTH_LONG, true);
            return;
        }
        if (text.toString().contentEquals(newest().text)) return;
        hand(text, Toast.LENGTH_LONG, newest().until, true);
    }

    /** Count a notice only when its turn starts. A reconnect can cancel a waiting toast. */
    public void follow(String text, Runnable onShown) {
        follow(text);
        whenShown(text, onShown);
    }

    /**
     * The stream runs without the 4:4:4 the player chose: said whatever "Hide connection warnings"
     * says, once per stream. Its start, which a reconnect copies, remembers that.
     */
    public void fullColorLost(String text) {
        Intent launch = context instanceof Activity activity ? activity.getIntent() : null;
        if (launch != null && launch.getBooleanExtra(FULL_COLOR_LOST_TOLD, false)) {
            note(text);
            return;
        }
        follow(text, () -> {
            if (launch != null) launch.putExtra(FULL_COLOR_LOST_TOLD, true);
        });
    }

    private void whenShown(String text, Runnable onShown) {
        // An intervening alert can move the notice back. Check its current place again
        // when the original slot arrives. A notice removed by dropWaiting has no slot.
        for (int i = shown.size() - 1; i >= 0; i--) {
            Message message = shown.get(i);
            if (!text.contentEquals(message.text)) continue;
            if (message.from <= SystemClock.uptimeMillis()) {
                onShown.run();
            } else {
                new Handler(Looper.getMainLooper()).postAtTime(() -> whenShown(text, onShown), message.from);
            }
            return;
        }
    }

    /**
     * The stream screen is going: messages still waiting for their turn are dropped, so none shows
     * over the screen after it. One showing keeps its time, as a stream's last word may be in it.
     */
    public void dropWaiting() {
        synchronized (activeByContext) {
            if (activeByContext.get(context) == this) activeByContext.remove(context);
        }
        long now = SystemClock.uptimeMillis();
        for (int i = shown.size() - 1; i >= 0; i--) {
            if (shown.get(i).from > now) shown.remove(i).cancel.run();
        }
        if (showing() && newest().inWindow) {
            Message last = shown.remove(shown.size() - 1);
            last.cancel.run();
            hand(last.text, Toast.LENGTH_LONG, now, false, true);
        }
    }

    /** A fact for the overlay's status line alone. */
    public void note(CharSequence text) {
        if (text != null && text.length() != 0) notes.add(text.toString());
    }

    /**
     * A fact for the overlay's status line that can stop being true, such as a screen that did not
     * follow the frame rate vote. One line per key; null or empty text removes it. Returns whether
     * the line changed.
     */
    public boolean status(String key, CharSequence text) {
        if (text == null || text.length() == 0) return statuses.remove(key) != null;
        return !text.toString().equals(statuses.put(key, text.toString()));
    }

    public List<String> notes() {
        List<String> all = new ArrayList<>(notes);
        all.addAll(statuses.values());
        return all;
    }

    public boolean showing() {
        return !shown.isEmpty() && SystemClock.uptimeMillis() < newest().until;
    }

    private Message newest() {
        return shown.get(shown.size() - 1);
    }

    private void show(CharSequence text, int duration) {
        show(text, duration, false);
    }

    /**
     * Shows `text` now in place of every message handed over. A follow() whose time is not up, shown
     * or still waiting, comes after it again: a stream start's alert (an update, a metered connection)
     * would otherwise cut it off before it could be read.
     */
    private void show(CharSequence text, int duration, boolean follows) {
        show(text, duration, follows, false);
    }

    private void show(CharSequence text, int duration, boolean follows, boolean forceToast) {
        long now = SystemClock.uptimeMillis();
        List<CharSequence> waiting = new ArrayList<>();
        for (Message message : shown) {
            if (message.follows && message.until > now) waiting.add(message.text);
            message.cancel.run();
        }
        shown.clear();
        hand(text, duration, now, follows, forceToast);
        for (CharSequence follow : waiting) {
            if (!follow.toString().contentEquals(newest().text)) hand(follow, Toast.LENGTH_LONG, newest().until, true);
        }
    }

    private FrameLayout topNotices;

    /** Android positions its text toasts over the lower controls. Use the stream HUD there. */
    public void setTopNotices(FrameLayout root) {
        topNotices = root;
    }

    private void hand(CharSequence text, int duration, long from, boolean follows) {
        hand(text, duration, from, follows, false);
    }

    private void hand(CharSequence text, int duration, long from, boolean follows, boolean forceToast) {
        long until = from + (duration == Toast.LENGTH_LONG ? LONG_MS : SHORT_MS);
        Runnable cancel;
        // The stream's last word must outlive the screen that showed it.
        boolean inWindow = !forceToast && topNotices != null && !leaving();
        if (!inWindow) {
            Toast toast = Toast.makeText(context, text, duration);
            toast.show();
            cancel = toast::cancel;
        } else {
            cancel = showAtTop(topNotices, text, from, until);
        }
        shown.add(new Message(cancel, text, from, until, follows, inWindow));
    }

    /** The stream's screen is closing, or something else is in front of it. */
    private boolean leaving() {
        return context instanceof android.app.Activity activity && activity.isFinishing()
                || topNotices.isAttachedToWindow() && topNotices.getWindowVisibility() != android.view.View.VISIBLE;
    }

    private Runnable showAtTop(FrameLayout root, CharSequence text, long from, long until) {
        Handler handler = new Handler(Looper.getMainLooper());
        TextView notice = new TextView(context);
        int edge = context.getResources().getDimensionPixelSize(R.dimen.space_m);
        notice.setTextAppearance(R.style.TextAppearance_Nightjar_Supporting);
        notice.setTextColor(context.getColor(R.color.nj_surface_hud_label));
        notice.setPadding(edge, edge / 2, edge, edge / 2);
        notice.setGravity(Gravity.CENTER);
        notice.setMaxWidth(Math.round(560 * context.getResources().getDisplayMetrics().density));
        notice.setAccessibilityLiveRegion(android.view.View.ACCESSIBILITY_LIVE_REGION_POLITE);
        notice.setText(text);
        StreamGlass.dressHud(notice);
        FrameLayout.LayoutParams lp = new FrameLayout.LayoutParams(
                FrameLayout.LayoutParams.WRAP_CONTENT, FrameLayout.LayoutParams.WRAP_CONTENT,
                Gravity.TOP | Gravity.CENTER_HORIZONTAL);
        lp.setMargins(edge, edge, edge, 0);
        Runnable show = () -> root.addView(notice, lp);
        Runnable remove = () -> root.removeView(notice);
        handler.postAtTime(show, from);
        handler.postAtTime(remove, until);
        return () -> {
            handler.removeCallbacks(show);
            handler.removeCallbacks(remove);
            remove.run();
        };
    }
}

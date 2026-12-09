package com.limelight.ui;

import android.content.Context;

import com.limelight.R;
import com.limelight.nativeapi.NativeApiClient;
import com.limelight.nativeapi.NativeApiException;
import com.limelight.nativeapi.NativeQuickSuspend;
import com.limelight.nvstream.http.NvApp;
import com.limelight.ui.StreamMenu.Entry;
import com.limelight.ui.StreamMenu.Item;
import com.limelight.ui.StreamMenu.Options;
import com.limelight.ui.StreamMenu.Section;

import java.util.List;

/**
 * Quick Suspend in the stream menu: Suspend game while the host can pause this device's game, Resume game while it is
 * paused, through the native API ({@code session.quick_suspend}). The host decides who may and answers each request; a
 * refusal shows in the player's language by its reason, with the same words as desktop Nightjar
 * ({@code nightjar_policy::quick_suspend}). Reads and requests run on the stream's native menu thread, never on the
 * render, decode or input threads; their answers come back on the UI thread.
 */
public final class StreamMenuSuspendSection {
    /** What the section needs from the stream. */
    public interface Host {
        /** The host lists Quick Suspend and lets this device ask, on a stream of its own game. */
        boolean offered();

        /** The stream's native API client; null when there is none. */
        NativeApiClient client();

        /** Runs {@code task} on the native menu thread; false once the stream is over. */
        boolean background(Runnable task);

        /** Runs {@code task} on the UI thread unless the stream's screen is closing. */
        void ui(Runnable task);

        /** Shows a line over the stream. */
        void say(CharSequence text);

        /** An open stream menu shows the new state. */
        void refreshMenu();

        /** The game entered the suspended state: stop any active controller vibration. */
        default void onSuspended() {}

        /** The game entered or left the paused state, for a persistent stream status line. */
        default void onPausedChanged(boolean paused) {}
    }

    private final Context context;
    private final Host host;
    // The host's last state other than a refusal, for the menu; null until it answers. UI thread.
    private NativeQuickSuspend state;
    private int inFlight;
    private int resumeInFlight;
    // True once the host has pushed or answered Quick Suspend over control message 0x554B. UI thread.
    private boolean controlSynced;
    // Bumped on every 0x554B state update so an older in-flight HTTP refresh cannot overwrite newer live state.
    private long controlSeq;
    // Bumped on reset() so callbacks from an older stream cannot alter this stream's state or in-flight counter.
    private long sessionSeq;

    public StreamMenuSuspendSection(Context context, Host host) {
        this.context = context;
        this.host = host;
    }

    /** Adds the tile the host's last state offers, beside the host's own page. */
    static void addTo(List<Entry> entries, Options o) {
        if (o.role != NvApp.Role.STREAM || !o.quickSuspendOffered) return;
        entries.add(o.quickSuspendPaused
                ? StreamMenuCatalog.action(Section.HOST, Item.RESUME_GAME, R.string.stream_tile_resume_game, R.drawable.ic_resume)
                : StreamMenuCatalog.action(Section.HOST, Item.SUSPEND_GAME, R.string.stream_tile_suspend_game, R.drawable.ic_pause));
    }

    /** The menu offers Suspend game or Resume game. */
    public boolean offered() {
        return state != null && state.offersTile();
    }

    /**
     * Whether Quick Suspend can be invoked automatically on sleep: uses the host's live state once known,
     * falling back to the host's advertised capability before the Control Center or 0x554B syncs.
     */
    public boolean offeredForAutoSuspend() {
        return state != null ? state.offersTile() : host.offered();
    }

    /** The game is paused on the PC: the menu offers Resume game. */
    public boolean paused() {
        return state != null && state.paused();
    }

    /**
     * Whether the game is paused and not already resuming: when a resume is in flight on the FIFO
     * menu executor, an immediate sleep must still queue a follow-up suspend behind it.
     */
    public boolean pausedForAutoSuspend() {
        return paused() && resumeInFlight == 0;
    }

    /** The menu opens: without live control-stream updates it waits for the host's answer, as the audio switches do. */
    public void forget() {
        if (!controlSynced) state = null;
    }

    /** The stream ended: drop cached state and clear any paused status line. */
    public void reset() {
        boolean wasPaused = paused();
        state = null;
        controlSynced = false;
        controlSeq++;
        sessionSeq++;
        inFlight = 0;
        resumeInFlight = 0;
        if (wasPaused) host.onPausedChanged(false);
    }

    /**
     * The host's Quick Suspend state on control message 0x554B: the answer to the initial state query or a change
     * pushed when the PC console or another device pauses or resumes the game ({@code requestId} 0). Refusals on the
     * control stream are ignored here because Android sends suspend/resume requests through the native API. UI thread.
     */
    public void onControlState(int requestId, int wireState, int wireReason, int suspendedCount,
                               long suspendedSinceUnixMs) {
        NativeQuickSuspend next = NativeQuickSuspend.fromControlState(
                wireState, wireReason, suspendedCount, suspendedSinceUnixMs);
        if (next == null || next.refused()) return;
        controlSynced = true;
        controlSeq++;
        applyState(next, true);
    }

    /** Reads the host's state; the open menu shows the tile once it answers. */
    public void refresh() {
        if (!host.offered()) return;
        NativeApiClient client = host.client();
        if (client == null) return;
        final long seq = controlSeq;
        host.background(() -> {
            NativeQuickSuspend answer = null;
            try {
                answer = client.quickSuspend();
            } catch (NativeApiException | RuntimeException e) {
                com.limelight.LimeLog.warning("Quick Suspend not read: " + e.getMessage());
            }
            NativeQuickSuspend read = answer;
            host.ui(() -> {
                if (seq != controlSeq) return;
                if (read != null && !read.refused()) applyState(read, false);
                else host.refreshMenu();
            });
        });
    }

    /** Suspend game or Resume game, chosen in the menu. */
    public void choose(Item item) {
        NativeApiClient client = host.client();
        if (inFlight > 0 || client == null) return;
        boolean resume = item == Item.RESUME_GAME;
        final long session = sessionSeq;
        inFlight++;
        if (resume) resumeInFlight++;
        boolean queued = host.background(() -> {
            NativeQuickSuspend answer = null;
            String failure = null;
            try {
                answer = resume ? client.resumeGame() : client.suspendGame();
            } catch (NativeApiException | RuntimeException e) {
                failure = e.getMessage() != null ? e.getMessage() : e.toString();
            }
            NativeQuickSuspend done = answer;
            String failed = failure;
            host.ui(() -> {
                if (session != sessionSeq) return;
                inFlight = Math.max(0, inFlight - 1);
                if (resume) resumeInFlight = Math.max(0, resumeInFlight - 1);
                if (done != null) {
                    answered(done);
                } else {
                    com.limelight.LimeLog.warning("Quick Suspend request failed: " + failed);
                    host.say(context.getString(R.string.stream_host_action_failed, failed));
                }
            });
        });
        if (!queued) {
            inFlight = Math.max(0, inFlight - 1);
            if (resume) resumeInFlight = Math.max(0, resumeInFlight - 1);
        }
    }

    /**
     * Suspends the game automatically as the device goes to sleep. Runs on the native menu thread, logs refusals or
     * errors quietly without showing a toast or dialog while sleeping, and always runs {@code onComplete} on the
     * background thread once the request finishes so stream teardown can bound its wait before closing ENet.
     */
    public boolean suspendForSleep(Runnable onComplete) {
        return suspendForSleep(onComplete, null);
    }

    /**
     * Like {@link #suspendForSleep(Runnable)}, also running {@code onRefused} on the UI thread when the host
     * explicitly refuses to pause the game (for example anti-cheat or a protected process). Queues FIFO on the
     * single-threaded native menu executor so a quick wake followed immediately by sleep never drops the suspend.
     */
    public boolean suspendForSleep(Runnable onComplete, Runnable onRefused) {
        NativeApiClient client = host.client();
        if (client == null) return false;
        final long session = sessionSeq;
        inFlight++;
        boolean queued = host.background(() -> {
            NativeQuickSuspend answer = null;
            String failure = null;
            try {
                answer = client.suspendGame();
            } catch (NativeApiException | RuntimeException e) {
                failure = e.getMessage() != null ? e.getMessage() : e.toString();
            } finally {
                if (onComplete != null) onComplete.run();
            }
            NativeQuickSuspend done = answer;
            String failed = failure;
            host.ui(() -> {
                if (session != sessionSeq) return;
                inFlight = Math.max(0, inFlight - 1);
                if (done != null) {
                    if (done.refused()) {
                        com.limelight.LimeLog.info("Auto Quick Suspend refused by host: " + done.reason);
                        if (onRefused != null) onRefused.run();
                    } else {
                        applyState(done, false);
                    }
                } else {
                    com.limelight.LimeLog.warning("Auto Quick Suspend request failed: " + failed);
                }
            });
        });
        if (!queued) inFlight = Math.max(0, inFlight - 1);
        return queued;
    }

    /**
     * Resumes a game suspended by {@link #suspendForSleep} on a quick wake while the stream is still connected.
     * Queues behind any in-flight sleep-suspend on the single-threaded native menu executor so a fast wake never
     * drops the resume. Logs refusals and failures quietly.
     */
    public boolean resumeFromSleep() {
        NativeApiClient client = host.client();
        if (client == null) return false;
        final long session = sessionSeq;
        inFlight++;
        resumeInFlight++;
        boolean queued = host.background(() -> {
            NativeQuickSuspend answer = null;
            String failure = null;
            try {
                answer = client.resumeGame();
            } catch (NativeApiException | RuntimeException e) {
                failure = e.getMessage() != null ? e.getMessage() : e.toString();
            }
            NativeQuickSuspend done = answer;
            String failed = failure;
            host.ui(() -> {
                if (session != sessionSeq) return;
                inFlight = Math.max(0, inFlight - 1);
                resumeInFlight = Math.max(0, resumeInFlight - 1);
                if (done != null) {
                    if (done.refused()) {
                        com.limelight.LimeLog.info("Auto Quick Suspend resume refused by host: " + done.reason);
                    } else {
                        applyState(done, false);
                    }
                } else {
                    com.limelight.LimeLog.warning("Auto Quick Suspend resume failed: " + failed);
                }
            });
        });
        if (!queued) {
            inFlight = Math.max(0, inFlight - 1);
            resumeInFlight = Math.max(0, resumeInFlight - 1);
        }
        return queued;
    }

    /** The host's answer to this device's request: a refusal leaves the game as it was and says why. */
    void answered(NativeQuickSuspend answer) {
        if (answer.refused()) {
            host.say(context.getString(refusal(answer.reason)));
            return;
        }
        applyState(answer, true);
    }

    private void applyState(NativeQuickSuspend next, boolean announce) {
        boolean wasPaused = paused();
        state = next;
        boolean nowPaused = paused();
        if (nowPaused != wasPaused) host.onPausedChanged(nowPaused);
        if (nowPaused && !wasPaused) {
            host.onSuspended();
            if (announce) host.say(context.getString(R.string.quick_suspend_paused));
        } else if (wasPaused && NativeQuickSuspend.READY.equals(next.state)) {
            if (announce) host.say(context.getString(R.string.quick_suspend_resumed));
        }
        host.refreshMenu();
    }

    /** The words for a refusal by the host's stable reason name, as {@code nightjar_policy::quick_suspend::refusal} has them. */
    static int refusal(String reason) {
        switch (reason == null ? "" : reason) {
            case "anti_cheat_detected": return R.string.quick_suspend_refused_anti_cheat;
            case "protected_process":
            case "denylisted_process": return R.string.quick_suspend_refused_protected;
            case "guests_active":
            case "coop_session": return R.string.quick_suspend_refused_others;
            case "not_owner": return R.string.quick_suspend_refused_not_owner;
            case "session_busy": return R.string.quick_suspend_refused_busy;
            case "no_session":
            case "no_owned_process":
            case "disabled_for_app": return R.string.quick_suspend_refused_nothing;
            default: return R.string.quick_suspend_refused_failed;
        }
    }
}

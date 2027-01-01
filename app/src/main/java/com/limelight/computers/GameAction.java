/** The PC and game a menu or confirmation was shown for, checked against the latest poll before dispatch. */
package com.limelight.computers;

import android.app.Activity;
import android.widget.Toast;

import androidx.annotation.StringRes;
import androidx.lifecycle.Lifecycle;
import androidx.lifecycle.LifecycleOwner;

import com.limelight.R;
import com.limelight.computers.ComputerManagerService.ComputerManagerBinder;
import com.limelight.nvstream.http.ComputerDetails;
import com.limelight.nvstream.http.GameQuitTarget;
import com.limelight.nvstream.http.NvApp;
import com.limelight.nvstream.http.PairingManager;
import com.limelight.ui.NavigationDialogBuilder;
import com.limelight.utils.ServerHelper;
import com.limelight.utils.UiHelper;

import java.security.cert.X509Certificate;
import java.util.Objects;
import java.util.function.IntConsumer;
import java.util.function.Supplier;

public final class GameAction {
    private final ComputerManagerBinder binder;
    private final String host;
    private final X509Certificate certificate;
    private final int runningId;
    private final String runningUuid;
    private final GameQuitTarget quitTarget;

    public GameAction(ComputerDetails pc, ComputerManagerBinder binder) {
        this.binder = binder;
        host = pc.uuid;
        certificate = pc.serverCert;
        runningId = pc.runningGameId;
        runningUuid = pc.runningGameUuid;
        quitTarget = pc.caps.gameQuitTarget();
    }

    /** The words for quitting what the PC runs: no game closes when that is its desktop. */
    @StringRes
    public static int quitLabel(ComputerDetails pc) {
        return pc != null && pc.runsDesktop() ? R.string.pc_menu_end_session : R.string.applist_menu_quit;
    }

    /** What is asked before {@link #quitLabel}. */
    @StringRes
    public static int quitQuestion(ComputerDetails pc) {
        return pc != null && pc.runsDesktop() ? R.string.pc_menu_end_session_confirm : R.string.applist_quit_confirmation;
    }

    /** A number alone is not enough on hosts that reuse it. A stable identity also survives a custom title. */
    public static boolean sameApp(NvApp shown, NvApp current) {
        if (shown == null || current == null) return shown == current;
        return shown.getAppId() == current.getAppId() && shown.getControl() == current.getControl()
                && shown.getRole() == current.getRole()
                && shown.getStableId().equalsIgnoreCase(current.getStableId())
                && (shown.getGameId() == null || current.getGameId() == null || shown.getGameId().equals(current.getGameId()))
                && (!shown.getStableId().isEmpty() || Objects.equals(shown.getAppName(), current.getAppName()));
    }

    public boolean sameSession(ComputerDetails pc) {
        return pc != null && runningId == pc.runningGameId
                && Objects.toString(runningUuid, "").equalsIgnoreCase(Objects.toString(pc.runningGameUuid, ""));
    }

    /** A title, app number and install ID can all repeat after a fresh start or a return from another game. */
    public boolean sameQuit(ComputerDetails pc, NvApp app) {
        return sameSession(pc) && (app.getRole() != NvApp.Role.STREAM
                || quitTarget.matches(app) && quitTarget.sameRun(pc.caps.gameQuitTarget()));
    }

    /** Use the new address for the same paired PC. Never carry consent over a service rebind or lost grant. */
    public int problem(ComputerDetails pc, ComputerManagerBinder current, boolean launch) {
        int issue = pairingProblem(pc, current);
        return issue == 0 ? accessProblem(pc, launch) : issue;
    }

    /** Check the original pairing while the PC may still be asleep or waiting for a poll. */
    public int pairingProblem(ComputerDetails pc, ComputerManagerBinder current) {
        if (current == null || binder != current) return R.string.error_manager_not_running;
        if (pc != null && (host == null || !host.equalsIgnoreCase(pc.uuid)
                || !Objects.equals(certificate, pc.serverCert))) return R.string.scut_not_paired;
        return 0;
    }

    public static int accessProblem(ComputerDetails pc, boolean launch) {
        if (pc == null || pc.state != ComputerDetails.State.ONLINE || pc.activeAddress == null) {
            return R.string.error_pc_offline;
        }
        if (pc.accessEnded()) return R.string.device_access_ended;
        if (pc.pairState != PairingManager.PairState.PAIRED) return R.string.scut_not_paired;
        if (!pc.hasPermission(ComputerDetails.PERMISSION_VIEW | ComputerDetails.PERMISSION_LAUNCH)) {
            return R.string.startup_permission_denied;
        }
        return launch && !pc.hasPermission(ComputerDetails.PERMISSION_LAUNCH)
                ? R.string.host_launch_permission_denied : 0;
    }

    /** The player still looks at the screen that asked. */
    public static boolean inFront(Activity activity) {
        return !activity.isFinishing() && !activity.isDestroyed() && (!(activity instanceof LifecycleOwner)
                || ((LifecycleOwner) activity).getLifecycle().getCurrentState().isAtLeast(Lifecycle.State.RESUMED));
    }

    public static boolean allowed(Activity activity, int problem) {
        if (!inFront(activity)) return false;
        if (problem == 0) return true;
        say(activity, problem);
        return false;
    }

    /** What the player can do about a missing permission stays until it is read: Android 12 and later cut a toast after two lines. */
    public static void say(Activity activity, int problem) {
        if (problem == R.string.device_access_ended) {
            UiHelper.showDialog(activity, new NavigationDialogBuilder(activity)
                    .setTitle(R.string.device_access_title).setMessage(problem)
                    .setPositiveButton(android.R.string.ok, null).create());
        } else if (problem == R.string.host_launch_permission_denied) {
            UiHelper.showDialog(activity, new NavigationDialogBuilder(activity).setMessage(problem)
                    .setPositiveButton(android.R.string.ok, null).create());
        } else {
            Toast.makeText(activity, problem, Toast.LENGTH_LONG).show();
        }
    }

    /** Resume and Quit in the PC options on both Home and the PCs page. */
    public static IntConsumer pcOptions(Activity activity, Supplier<ComputerDetails> host, Supplier<NvApp> running,
                                        Supplier<ComputerManagerBinder> manager, String source, IntConsumer other) {
        ComputerDetails pc = host.get();
        if (pc == null) return ignored -> allowed(activity, R.string.error_pc_offline);
        GameAction shown = new GameAction(pc, manager.get());
        NvApp known = running.get();
        NvApp game = HostMenu.runningApp(known, pc);
        return action -> {
            if (action != HostMenu.RESUME && action != HostMenu.QUIT) {
                other.accept(action);
                return;
            }
            boolean quit = action == HostMenu.QUIT;
            Runnable dispatch = () -> {
                ComputerDetails current = host.get();
                ComputerManagerBinder binder = manager.get();
                int issue = shown.problem(current, binder, quit);
                if (issue == 0 && (!(quit ? shown.sameQuit(current, game) : shown.sameSession(current))
                        || known != null && !sameApp(known, running.get())
                        || !game.matchesRunningApp(current.runningGameId, current.runningGameUuid))) {
                    issue = R.string.library_replace_changed;
                }
                if (!allowed(activity, issue)) return;
                if (quit) ServerHelper.doQuit(activity, current, game, binder, null);
                else ServerHelper.doStart(activity, game, current, binder, source);
            };
            ComputerDetails asked = host.get();
            if (quit) UiHelper.displayQuitConfirmationDialog(activity, quitQuestion(asked), quitLabel(asked), dispatch, null);
            else dispatch.run();
        };
    }
}

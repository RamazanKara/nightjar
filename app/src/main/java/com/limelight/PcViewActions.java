package com.limelight;

import android.content.Intent;
import android.text.Layout;
import android.widget.TextView;
import android.widget.Toast;

import androidx.appcompat.app.AlertDialog;

import com.limelight.computers.ComputerManagerService;
import com.limelight.computers.GameAction;
import com.limelight.computers.HostMenu;
import com.limelight.files.FileTransferActivity;
import com.limelight.grid.PcGridAdapter;
import com.limelight.nativeapi.NativePcPower;
import com.limelight.nvstream.http.ComputerDetails;
import com.limelight.nvstream.http.HostCapabilities;
import com.limelight.nvstream.http.NvApp;
import com.limelight.nvstream.http.NvHTTP;
import com.limelight.nvstream.wol.WakeOnLanSender;
import com.limelight.preferences.AddComputerManually;
import com.limelight.preferences.HostStreamSettings;
import com.limelight.preferences.PreferenceConfiguration;
import com.limelight.ui.ActionSheet;
import com.limelight.ui.GlassForm;
import com.limelight.ui.NavigationDialogBuilder;
import com.limelight.utils.CacheHelper;
import com.limelight.utils.HelpLauncher;
import com.limelight.utils.LaunchSource;
import com.limelight.utils.UiHelper;

import org.xmlpull.v1.XmlPullParserException;

import java.io.IOException;
import java.io.StringReader;
import java.util.Objects;
import java.util.function.IntConsumer;

/**
 * Per-host action routing, tap dispatch, Add PC chooser, pairing guide, app-list opening,
 * and background running-game lookup extracted from {@link PcView}.
 */
final class PcViewActions {
    private final PcView view;

    PcViewActions(PcView view) {
        this.view = view;
    }

    /**
     * Scan the code a host shows or type its address. + goes straight to the address without a camera, and on a TV,
     * whose webcam nobody holds up to the PC's screen: that page has the scan too.
     */
    void offerAddPc() {
        Intent add = new Intent(view, AddComputerManually.class);
        if (GlassForm.of(view) == GlassForm.TELEVISION || !com.limelight.preferences.QrScanActivity.hasCamera(view)) {
            view.startActivity(add);
            return;
        }
        if (view.addPcSheet != null) return;
        ActionSheet sheet = new ActionSheet(view, view.getString(R.string.title_add_pc));
        view.addPcSheet = sheet;
        sheet.subtitle().setSingleLine(false);
        sheet.setSubtitle(view.getString(R.string.addpc_either));
        sheet.addAction(R.drawable.ic_camera, view.getString(R.string.addpc_scan_qr)).setOnClickListener(v -> {
            sheet.dismiss();
            scanCode();
        });
        sheet.addAction(R.drawable.ic_keyboard, view.getString(R.string.addpc_type_address)).setOnClickListener(v -> {
            sheet.dismiss();
            view.startActivity(add);
        });
        sheet.setOnDismissListener(dialog -> view.addPcSheet = null);
        sheet.show();
    }

    /** The code on the PC adds and pairs it at once. */
    void scanCode() {
        view.startActivity(new Intent(view, AddComputerManually.class).putExtra(AddComputerManually.EXTRA_SCAN, true));
    }

    void showPairingGuide() {
        // On a TV all of it is read at once: Material keeps more of the screen free than the words leave over.
        int margin = view.getResources().getDimensionPixelSize(R.dimen.space_xl);
        AlertDialog guide = new NavigationDialogBuilder(view)
                .setBackgroundInsetTop(margin).setBackgroundInsetBottom(margin)
                .setTitle(R.string.guide_title)
                .setMessage(FirstRunWords.guide(view))
                .setPositiveButton(R.string.guide_done, null)
                .setNeutralButton(R.string.guide_troubleshooting,
                        (dialog, which) -> HelpLauncher.showHelp(view))
                .create();
        TextView words = guide.findViewById(android.R.id.message);
        // No last word alone in its row.
        //noinspection WrongConstant
        words.setBreakStrategy(Layout.BREAK_STRATEGY_BALANCED);
        UiHelper.showDialog(view, guide);
    }

    void doAppList(ComputerDetails computer, boolean newlyPaired, boolean showHiddenGames) {
        if (computer.state == ComputerDetails.State.OFFLINE && computer.anotherCertificate) {
            view.hostActions.offerPairAgain(computer);
            return;
        }
        if (computer.state == ComputerDetails.State.OFFLINE) {
            String reason = PcGridAdapter.offlineReason(view, computer, view.getString(R.string.error_pc_offline));
            // Below what to do, the paths that were tried: for whoever looks for the cause.
            if (computer.unreachable != null && !reason.equals(computer.unreachable)) {
                reason += "\n\n" + computer.unreachable;
            }
            view.hostActions.showError(computer.displayName(), reason, null);
            return;
        }
        if (view.managerBinder == null) {
            view.hostActions.showError(computer.displayName(), view.getString(R.string.error_manager_not_running), null);
            return;
        }

        Intent i = new Intent(view, AppView.class);
        i.putExtra(AppView.NAME_EXTRA, computer.displayName());
        i.putExtra(AppView.UUID_EXTRA, computer.uuid);
        i.putExtra(AppView.NEW_PAIR_EXTRA, newlyPaired);
        i.putExtra(AppView.SHOW_HIDDEN_APPS_EXTRA, showHiddenGames);
        view.startActivity(i);
    }

    IntConsumer menuActions(PcView.ComputerObject computer) {
        String uuid = computer.details.uuid;
        return GameAction.pcOptions(view, () -> view.findComputer(uuid) == computer ? computer.details : null,
                () -> computer.runningGame, () -> view.managerBinder, LaunchSource.PC_RESUME,
                action -> onOtherAction(computer, action));
    }

    boolean onComputerAction(PcView.ComputerObject computer, int action) {
        if (action != HostMenu.RESUME && action != HostMenu.QUIT) return onOtherAction(computer, action);
        menuActions(computer).accept(action);
        return true;
    }

    private boolean onOtherAction(PcView.ComputerObject computer, int action) {
        switch (action) {
            case HostMenu.HIDE_DEVICE:
            case HostMenu.UNHIDE_DEVICE:
                view.setDeviceHidden(computer, action == HostMenu.HIDE_DEVICE);
                return true;

            case HostMenu.PAIR:
                view.hostActions.pair(computer.details);
                return true;

            case HostMenu.OTP_PAIR:
                view.hostActions.pairWithOneTimePin(computer.details);
                return true;

            case HostMenu.UNPAIR:
                view.hostActions.confirmUnpair(computer.details);
                return true;

            case HostMenu.RENAME:
                view.hostActions.rename(computer.details);
                return true;

            case HostMenu.CONNECTION_ADDRESS:
                view.hostActions.chooseAddress(computer.details);
                return true;

            case HostMenu.WAKE:
                if (WakeOnLanSender.isEnabled(view)) {
                    view.doWakeOnLan(computer.details);
                }
                return true;

            case HostMenu.SLEEP:
                view.hostActions.sleep(computer.details);
                return true;

            case HostMenu.HIBERNATE:
                view.hostActions.pcPower(computer.details, NativePcPower.Action.HIBERNATE);
                return true;

            case HostMenu.RESTART:
                view.hostActions.pcPower(computer.details, NativePcPower.Action.RESTART);
                return true;

            case HostMenu.SHUT_DOWN:
                view.hostActions.pcPower(computer.details, NativePcPower.Action.SHUT_DOWN);
                return true;

            case HostMenu.UPDATE_HOST:
                view.hostActions.updateHost(computer.details);
                return true;

            case HostMenu.USB_DEVICES:
                UsbDevicesActivity.open(view, computer.details);
                return true;

            case HostMenu.PAIR_ANOTHER:
                view.hostActions.pairAnother(computer.details);
                return true;

            case HostMenu.COOP:
                view.hostActions.joinCoop(computer.details);
                return true;

            case HostMenu.STOP_SPEAKERS:
                view.hostActions.stopSpeakers(computer.details);
                return true;

            case HostMenu.SPEAKERS_ONLY:
                view.hostActions.speakersOnly(computer.details);
                return true;

            case HostMenu.MIC_ONLY:
                view.hostActions.micOnly(computer.details);
                return true;

            case HostMenu.FILES:
                view.startActivity(FileTransferActivity.forPc(view, computer.details.uuid));
                return true;

            case HostMenu.WEB_UI:
                HostWebUiActivity.openForComputer(view, computer.details);
                return true;

            case HostMenu.REMOVE:
                view.hostActions.confirmRemove(computer.details);
                return true;

            case HostMenu.LIBRARY:
                doAppList(computer.details, false, false);
                return true;

            case HostMenu.PC_SETTINGS:
                HostStreamSettings.show(view, computer.details.uuid, computer.details.displayName());
                return true;

            case HostMenu.SHARED_FOLDERS:
                FolderBrowserActivity.open(view, computer.details);
                return true;

            case HostMenu.DVR_CLIPS:
                DvrClipsActivity.open(view, computer.details);
                return true;

            case HostMenu.PAIRING_HELP:
                showPairingGuide();
                return true;

            default:
                return false;
        }
    }

    /** A tap does the row's main action; a PC with nothing to do opens its menu. */
    void onComputerTapped(PcView.ComputerObject computer) {
        PcGridAdapter.RowState state = computer.rowState();
        if (LaunchPolicy.resumesOnPcTap(PreferenceConfiguration.readPreferences(view).quickResume,
                state == PcGridAdapter.RowState.RUNNING)) {
            onComputerAction(computer, HostMenu.RESUME);
            return;
        }
        switch (state) {
            case RUNNING:
                // The keys stop at a PC as a whole, so its Resume is the first row of what OK opens.
                if (PcGridAdapter.opensMenu(view, state)) {
                    view.showComputerMenu(computer);
                    break;
                }
                doAppList(computer.details, false, false);
                break;
            case READY:
                doAppList(computer.details, false, false);
                break;
            case NOT_PAIRED:
                view.hostActions.pair(computer.details);
                break;
            case WAKING:
            case OFFLINE:
                if (state == PcGridAdapter.RowState.OFFLINE && computer.details.anotherCertificate) {
                    view.hostActions.offerPairAgain(computer.details);
                } else if (PcGridAdapter.wakes(view, computer)) {
                    view.doWakeOnLan(computer.details);
                } else if (state == PcGridAdapter.RowState.OFFLINE) {
                    checkAgain(computer);
                } else {
                    view.showComputerMenu(computer);
                }
                break;
            default:
                view.showComputerMenu(computer);
                break;
        }
    }

    /** Asks a PC that nothing can wake once more, now, and says what came of it: the same Check again as on Home. */
    private void checkAgain(PcView.ComputerObject computer) {
        ComputerManagerService.ComputerManagerBinder manager = view.managerBinder;
        if (manager == null) {
            Toast.makeText(view, R.string.error_manager_not_running, Toast.LENGTH_SHORT).show();
            return;
        }
        if (computer.checking) return;
        ComputerDetails asked = computer.details;
        computer.checking = true;
        view.pcGridAdapter.notifyDataSetChanged();
        new Thread(() -> {
            ComputerDetails answer = null;
            try {
                answer = manager.pollComputerNow(asked.uuid);
            } catch (RuntimeException e) {
                LimeLog.warning("Could not check the PC: " + e);
            }
            ComputerDetails result = answer;
            view.runOnUiThread(() -> {
                computer.checking = false;
                if (view.isFinishing() || view.isDestroyed()) return;
                // The list has its own polls: a report that came in the meantime is the newer one.
                boolean listed = view.findComputer(asked.uuid) == computer;
                if (listed && result != null && computer.details == asked) view.updateComputer(result);
                view.pcGridAdapter.notifyDataSetChanged();
                if (!listed || !view.isInForeground()) return;
                int state = result == null ? R.string.error_manager_not_running
                        : computer.details.state == ComputerDetails.State.ONLINE ? R.string.pc_status_online : R.string.pc_offline;
                Toast.makeText(view, view.getString(R.string.settings_joined, computer.details.displayName(), view.getString(state)),
                        Toast.LENGTH_SHORT).show();
            });
        }, "check-pc").start();
    }

    /** Looks the running game up in the PC's app list, off the main thread, whenever it changes. */
    void findRunningGame(PcView.ComputerObject computer) {
        ComputerDetails details = computer.details;
        String key = details.hasRunningGame() ? details.runningGameId + "/" + details.runningGameUuid : null;
        if (Objects.equals(key, computer.runningGameKey)
                && (details.rawAppList == null || Objects.equals(details.rawAppList, computer.runningGameList))) {
            return;
        }
        computer.runningGameKey = key;
        computer.runningGameList = details.rawAppList;
        computer.runningGame = null;
        if (key == null) {
            return;
        }
        String uuid = details.uuid;
        String rawAppList = details.rawAppList;
        HostCapabilities caps = details.caps;
        ComputerDetails running = new ComputerDetails();
        running.runningGameId = details.runningGameId;
        running.runningGameUuid = details.runningGameUuid;
        new Thread(() -> {
            NvApp game = null;
            try {
                String list = rawAppList != null ? rawAppList : CacheHelper.readInputStreamToString(
                        CacheHelper.openCacheFileForInput(view.getCacheDir(), "applist", uuid));
                game = PcGridAdapter.runningApp(NvHTTP.getAppListByReader(new StringReader(list), caps), running);
            } catch (IOException | XmlPullParserException e) {
                // No app list yet: the row says a game is running without naming it.
            }
            final NvApp found = game;
            view.runOnUiThread(() -> {
                if (found != null && key.equals(computer.runningGameKey) && Objects.equals(rawAppList, computer.runningGameList)
                        && !view.isFinishing() && !view.isDestroyed()) {
                    computer.runningGame = found;
                    view.pcGridAdapter.notifyDataSetChanged();
                }
            });
        }, "Running game").start();
    }
}

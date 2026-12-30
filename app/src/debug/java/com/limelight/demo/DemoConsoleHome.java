package com.limelight.demo;

import android.content.Context;
import android.content.Intent;
import android.os.Bundle;
import android.widget.Toast;

import com.limelight.AppView;
import com.limelight.PcView;
import com.limelight.R;
import com.limelight.console.AllGamesActivity;
import com.limelight.console.ConsoleHomeActivity;
import com.limelight.console.GameDetailActivity;
import com.limelight.nativeapi.ConsoleRepository;
import com.limelight.preferences.StreamSettings;

/** Home on the demo hosts: canned library, and every other screen it opens is the demo's own. */
public final class DemoConsoleHome extends ConsoleHomeActivity {
    @Override protected void attachBaseContext(Context base) {
        super.attachBaseContext(new DemoContext(base));
    }

    @Override protected ConsoleRepository createRepository(String uniqueId) {
        return DemoConsole.repository(this);
    }

    /** The demo is for looking at screens: no update offer over them, and nothing asked of the network. */
    @Override protected void checkForUpdates() { }

    private boolean optionsOpened;
    private DemoFocusLatency focusLatency;

    @Override public boolean dispatchKeyEvent(android.view.KeyEvent event) {
        if (focusLatency != null) focusLatency.onKey(event);
        boolean handled = super.dispatchKeyEvent(event);
        if (event.getAction() == android.view.KeyEvent.ACTION_UP && getIntent().getBooleanExtra("checkShelf", false)) {
            findViewById(R.id.console_list).postDelayed(() -> DemoShelfCheck.check(this), 600);
        }
        return handled;
    }

    @Override protected void onStart() {
        super.onStart();
        DemoLibraryTime.watch(this, R.id.console_list);
        // "--ez focusLatency true": scripts/home-speed.py reads D-pad press to moved-focus frame from logcat.
        if (focusLatency == null && DemoFocusLatency.wanted) {
            focusLatency = new DemoFocusLatency(this);
        }
    }

    /** "--es state home --es dlg quit|delete|reconnect|error|list|three": one of the app's dialogs over Home, to look at. */
    private void showDemoDialog() {
        String dlg = getIntent().getStringExtra("dlg");
        if (dlg == null) return;
        getIntent().removeExtra("dlg");
        switch (dlg) {
            case "quit":
                com.limelight.utils.UiHelper.displayQuitConfirmationDialog(this, () -> { }, () -> { });
                break;
            case "delete":
                com.limelight.nvstream.http.ComputerDetails pc = new com.limelight.nvstream.http.ComputerDetails();
                pc.name = "Living-room PC";
                com.limelight.utils.UiHelper.displayDeletePcConfirmationDialog(this, pc, () -> { }, () -> { });
                break;
            case "reconnect":
                new com.limelight.ui.NavigationDialogBuilder(this).setTitle(com.limelight.R.string.conn_terminated_title)
                        .setMessage(getString(com.limelight.R.string.lost_connection)).setCancelable(false)
                        .setNegativeButton(com.limelight.R.string.stream_disconnect, null)
                        .setPositiveButton(com.limelight.R.string.stream_reconnect, null).show();
                break;
            case "error":
                com.limelight.utils.Dialog.displayDialog(this, "Pairing failed", "The PC did not answer.", false);
                break;
            case "list":
                new com.limelight.ui.NavigationDialogBuilder(this).setTitle(com.limelight.R.string.title_resolution_list)
                        .setSingleChoiceItems(new String[] {"720p", "1080p", "1440p", "4K"}, 1, null)
                        .setNegativeButton(android.R.string.cancel, null).show();
                break;
            case "three":
                ReplaceDemo.show(this);
                break;
            default:
                break;
        }
    }

    @Override protected void onResume() {
        // "--ez setupcard true": the card the first pairing leaves on Home, for the first PC. Once: closed, it stays closed.
        // The card speaks for Recommended's Auto, which a new install is on and the demo's settings are not.
        if (getIntent().getBooleanExtra("setupcard", false)) {
            getIntent().removeExtra("setupcard");
            com.limelight.preferences.SimpleProfile.applyRecommended(this);
            com.limelight.console.SetupCard.show(this, DemoFixtures.PC_UUID);
        }
        if (getIntent().getBooleanExtra("pairwait", false)) {
            com.limelight.nvstream.http.ComputerDetails pc = new com.limelight.nvstream.http.ComputerDetails();
            pc.name = "Living-room PC";
            showWaitingToPair(java.util.Collections.singletonList(new com.limelight.computers.PairingWatch.Waiting(pc,
                    new com.limelight.nativeapi.NativePairing.Request("1", DemoConsole.PAIRING_DEVICE, "192.168.4.2", 3))));
        }
        super.onResume();
        showDemoDialog();
        // Once: coming back from the PC settings the sheet is not wanted again.
        if (!optionsOpened && "options".equals(getIntent().getStringExtra("state"))) {
            optionsOpened = true;
            openOptions(0);
        }
        // "--es state choose --ez asleep true": opens Open World, which both the Living-room PC and the Laptop have.
        if (!optionsOpened && "choose".equals(getIntent().getStringExtra("state"))) {
            optionsOpened = true;
            choose(0);
        }
    }

    /** Never a real packet from the demo; with "--ez asleep true" the Laptop answers a few seconds later. */
    @Override protected void sendWake(com.limelight.nvstream.http.ComputerDetails computer) {
        DemoAsleep.wake(computer);
    }

    /** Presses the Open World card that is on two PCs once Home has painted it, so Home asks which PC. */
    private void choose(int attempt) {
        androidx.recyclerview.widget.RecyclerView list = findViewById(R.id.console_list);
        android.view.View card = cardOf(list, "Open World, ", getString(R.string.console_card_on_hosts, 2));
        if (card != null) {
            card.performClick();
            return;
        }
        // The phone's library is one long grid with the card somewhere down it: walk down half a screen at a time
        // (a jump to the end would pass it). The TV has it in Recently played, on the first screen.
        if (attempt >= 3) list.scrollBy(0, list.getHeight() / 2);
        if (attempt >= 60) {
            throw new IllegalStateException("No Open World card on two PCs on Home: start the demo with --ez asleep true");
        }
        list.postDelayed(() -> choose(attempt + 1), 250);
    }

    /** The laid-out card whose description starts with the title and names the PCs it is on, else null. */
    private static android.view.View cardOf(android.view.View view, String title, String where) {
        CharSequence description = view.getContentDescription();
        if (description != null && description.toString().startsWith(title) && description.toString().contains(where)
                && view.isClickable()) {
            return view;
        }
        if (view instanceof android.view.ViewGroup) {
            android.view.ViewGroup group = (android.view.ViewGroup) view;
            for (int i = 0; i < group.getChildCount(); i++) {
                android.view.View found = cardOf(group.getChildAt(i), title, where);
                if (found != null) return found;
            }
        }
        return null;
    }

    /** Presses the three dots on the Living-room PC's card once Home has painted it. */
    private void openOptions(int attempt) {
        androidx.recyclerview.widget.RecyclerView list = findViewById(R.id.console_list);
        android.view.View more = moreOf(list);
        if (more != null) {
            more.performClick();
            return;
        }
        // A short screen leaves the PCs row below the fold, where it is not laid out: scroll to it.
        if (attempt == 3 && list.getAdapter() != null && list.getAdapter().getItemCount() > 0) {
            list.scrollToPosition(list.getAdapter().getItemCount() - 1);
        }
        if (attempt < 30) list.postDelayed(() -> openOptions(attempt + 1), 300);
    }

    /** The three dots of the Living-room PC's card, in a shelf or in the grid; null while it is not laid out. */
    private static android.view.View moreOf(android.view.View view) {
        if (view.getId() == R.id.console_more) {
            // The card's title may sit beside the dots or higher up in the card.
            for (android.view.ViewParent up = view.getParent(); up instanceof android.view.View; up = up.getParent()) {
                android.widget.TextView title = ((android.view.View) up).findViewById(R.id.console_title);
                if (title != null) {
                    return "Living-room PC".contentEquals(title.getText()) ? view : null;
                }
            }
        }
        if (view instanceof android.view.ViewGroup) {
            android.view.ViewGroup group = (android.view.ViewGroup) view;
            for (int i = 0; i < group.getChildCount(); i++) {
                android.view.View found = moreOf(group.getChildAt(i));
                if (found != null) return found;
            }
        }
        return null;
    }

    @Override protected void play(com.limelight.nvstream.http.NvApp app, com.limelight.nvstream.http.ComputerDetails computer,
                                  String source) {
        startActivity(new Intent(this, DemoGameActivity.class).putExtra("state", "compact"));
    }

    @Override protected void end(com.limelight.nvstream.http.NvApp app, com.limelight.nvstream.http.ComputerDetails computer, Runnable onComplete) {
        runOnUiThread(() -> Toast.makeText(this, R.string.demo_offline, Toast.LENGTH_SHORT).show());
        if (onComplete != null) onComplete.run();
    }

    @Override protected void close(com.limelight.nvstream.http.NvApp app, com.limelight.nvstream.http.ComputerDetails computer, java.util.function.Consumer<Boolean> onDone) {
        onDone.accept(true);
    }

    @Override protected Class<? extends GameDetailActivity> detailActivity() {
        return DemoGameDetail.class;
    }

    @Override protected Class<? extends AllGamesActivity> allGamesActivity() {
        return DemoAllGames.class;
    }

    @Override public void startActivity(Intent intent, Bundle options) {
        String target = intent.getComponent() != null ? intent.getComponent().getClassName() : null;
        if (AppView.class.getName().equals(target)) {
            super.startActivity(new Intent(intent).setClass(this, DemoAppView.class), options);
        } else if (PcView.class.getName().equals(target)) {
            super.startActivity(new Intent(intent).setClass(this, DemoPcView.class), options);
        } else if (StreamSettings.class.getName().equals(target)) {
            // The extras come along: from the shell bar, Settings is a top-level page with no back arrow.
            super.startActivity(new Intent(intent).setClass(this, DemoStreamSettings.class), options);
        } else if (target != null && (target.startsWith("com.limelight.demo.") || target.startsWith("com.limelight.pin."))) {
            // The demo's own screens, and the PIN lock pad the app lock puts over Home.
            super.startActivity(intent, options);
        } else {
            Toast.makeText(this, R.string.demo_offline, Toast.LENGTH_SHORT).show();
        }
    }
}

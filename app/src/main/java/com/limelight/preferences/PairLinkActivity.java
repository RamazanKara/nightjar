package com.limelight.preferences;

import android.content.Intent;
import android.os.Bundle;
import android.os.Handler;
import android.os.Looper;
import android.view.View;
import android.widget.Button;

import androidx.annotation.NonNull;
import androidx.appcompat.app.AlertDialog;

import com.limelight.PcView;
import com.limelight.R;
import com.limelight.computers.ComputerDatabaseManager;
import com.limelight.computers.HostCapabilityCache;
import com.limelight.computers.Invites;
import com.limelight.console.GameDetailActivity;
import com.limelight.console.HomeSettings;
import com.limelight.nativeapi.CachedAppListSource;
import com.limelight.nvstream.http.ComputerDetails;
import com.limelight.nvstream.http.InviteLink;
import com.limelight.nvstream.http.NvApp;
import com.limelight.nvstream.http.PairingLink;
import com.limelight.nvstream.http.PlayLink;
import com.limelight.pin.PinGate;
import com.limelight.ui.NavigationDialogBuilder;
import com.limelight.ui.NightjarActivity;
import com.limelight.utils.UiHelper;

import java.util.List;

/**
 * Takes a rubylight://pair link, or a rubylight://invite link to play on a friend's PC over the internet, from a
 * browser, a QR reader or any other app. Any web page can open one, so nothing is added or paired until the user says
 * so; the scanner and the address field in {@link AddComputerManually} go straight to pairing.
 *
 * <p>A rubylight://play link names a game on a paired PC. It starts and wakes nothing: it opens the game's page, where
 * the player presses Play.
 *
 * <p>This screen is a window with only the question in it, in a task of its own that leaves no trace in Recents.
 * While the gate is held ({@link LinkGate}) it ends before it is ever shown: a stream under it does not stop, because
 * only {@code Game.onStop} stops one and a screen that ends in onCreate never covers it.
 */
public class PairLinkActivity extends NightjarActivity {
    /** How long Pair stays off after a question appears: a tap meant for what was there before must not land on it. */
    static final long PAIR_DELAY_MS = 1000;

    private final Handler main = new Handler(Looper.getMainLooper());
    private AlertDialog question;
    /** The link {@link #question} is about. */
    private String asked;

    @Override
    protected void onCreate(Bundle state) {
        super.onCreate(state);
        // AppTheme.apply has just replaced the theme the manifest names.
        getTheme().applyStyle(R.style.ThemeOverlay_Nightjar_PairLink, true);
        UiHelper.setLocale(this);
        receive(getIntent());
        askNext();
    }

    @Override
    protected void onNewIntent(@NonNull Intent intent) {
        super.onNewIntent(intent);
        receive(intent);
        // A question already up stays as it is, whatever comes in: no link can swap it under a finger.
        if (question == null) {
            askNext();
        }
    }

    /** Files the link and drops the intent that carries its PIN and passphrase. */
    private void receive(Intent intent) {
        if (Intent.ACTION_VIEW.equals(intent.getAction()) && intent.getData() != null
                && (intent.getFlags() & Intent.FLAG_ACTIVITY_LAUNCHED_FROM_HISTORY) == 0) {
            LinkGate.put(intent.getDataString());
        }
        setIntent(new Intent());
    }

    private void askNext() {
        question = null;
        main.removeCallbacksAndMessages(null);
        if (!LinkGate.hasWaiting() || LinkGate.held()) {
            finish();
        } else if (PinGate.needsPinForApp(this)) {
            // This screen would be gone behind the PIN screen; the link is asked about after it.
            startActivity(new Intent(this, PcView.class).addFlags(Intent.FLAG_ACTIVITY_NEW_TASK));
            finish();
        } else {
            String text = LinkGate.take();
            asked = text;
            if (PlayLink.looksLikeLink(text)) {
                openPlay(text);
                return;
            }
            if (InviteLink.looksLikeLink(text)) {
                InviteLink invite = InviteLink.parse(text);
                if (invite == null) {
                    refuse(InviteLink.fromNewer(text) ? R.string.invite_newer : R.string.invite_not_a_link);
                } else {
                    confirmInvite(invite);
                }
                return;
            }
            PairingLink link = PairingLink.parse(text);
            if (link == null) {
                refuse(R.string.addpc_qr_invalid);
            } else {
                confirm(link);
            }
        }
    }

    private void openPlay(String text) {
        PlayLink link = PlayLink.parse(text);
        if (link == null) {
            // Home, or the list of PCs where that is the first screen.
            say(PlayLink.fromNewer(text) ? R.string.play_link_newer : R.string.play_link_invalid,
                    android.R.string.ok, new Intent(this, PcView.class));
            return;
        }
        ComputerDetails pc;
        ComputerDatabaseManager saved = new ComputerDatabaseManager(this);
        try {
            pc = saved.getComputerByUUID(link.pc);
        } finally {
            saved.close();
        }
        NvApp game = null;
        if (pc != null) {
            pc.caps = HostCapabilityCache.load(this, pc.uuid);
            game = find(new CachedAppListSource(getCacheDir()).apps(pc), link);
        }
        PlayLink.Pc known = pc == null ? PlayLink.Pc.UNKNOWN
                : pc.serverCert == null ? PlayLink.Pc.NOT_PAIRED : PlayLink.Pc.PAIRED;
        switch (PlayLink.action(known, game != null)) {
            case GAME:
                // In place of a page that is there already: a web page opening links in a loop piles up nothing.
                go(GameDetailActivity.fromLink(this, pc, game).addFlags(Intent.FLAG_ACTIVITY_CLEAR_TOP));
                break;
            case NOT_PAIRED:
                say(R.string.play_link_not_paired, R.string.console_empty_open_hosts, HomeSettings.pcList(this));
                break;
            case ADD_PC:
                say(R.string.play_link_no_pc, R.string.title_add_pc, new Intent(this, AddComputerManually.class));
                break;
            default:
                say(R.string.play_link_no_game, android.R.string.ok, new Intent(this, PcView.class));
                break;
        }
    }

    private static NvApp find(List<NvApp> games, PlayLink link) {
        if (games == null) return null;
        for (NvApp game : games) {
            if (link.app.equalsIgnoreCase(game.getAppUuid())
                    || link.appNumber != 0 && link.appNumber == game.getAppId()) {
                return game;
            }
        }
        return null;
    }

    /** On top of the app as it is: what the player had open there is one press of Back away. */
    private void go(Intent next) {
        question = null;
        startActivity(next.addFlags(Intent.FLAG_ACTIVITY_NEW_TASK));
        finish();
    }

    /** Says why a link to a game leads nowhere; the button goes to the nearest page there is. */
    private void say(int message, int button, Intent next) {
        question = new NavigationDialogBuilder(this)
                .setTitle(R.string.play_link_failed)
                .setMessage(message)
                .setPositiveButton(button, (ignored, which) -> go(next))
                .setOnCancelListener(ignored -> askNext())
                .create();
        question.show();
    }

    private void refuse(int message) {
        question = new NavigationDialogBuilder(this)
                .setTitle(R.string.conn_error_title)
                .setMessage(message)
                .setPositiveButton(android.R.string.ok, (ignored, which) -> askNext())
                .setOnCancelListener(ignored -> askNext())
                .create();
        question.show();
    }

    private void confirm(PairingLink link) {
        String name = link.shownName();
        String address = getString(R.string.pair_link_address, link.shownAddress());
        AlertDialog dialog = new NavigationDialogBuilder(this)
                .setTitle(R.string.pair_pairing_title)
                .setMessage(name.isEmpty() ? address : name + "\n" + address)
                .setNegativeButton(android.R.string.cancel, (ignored, which) -> askNext())
                .setPositiveButton(R.string.pcview_menu_pair_pc, (ignored, which) -> pair(link.text))
                .setOnCancelListener(ignored -> askNext())
                .create();
        guard(dialog);
        question = dialog;
        dialog.show();
    }

    /**
     * An invite says whose PC, that this device pairs with it as a guest and what the friend may do; Join opens it.
     * One whose own end has passed only says so.
     */
    private void confirmInvite(InviteLink invite) {
        String name = Invites.shownName(this, invite);
        if (invite.expired(System.currentTimeMillis() / 1000)) {
            question = new NavigationDialogBuilder(this)
                    .setTitle(R.string.invite_failed_title)
                    .setMessage(R.string.invite_expired)
                    .setPositiveButton(android.R.string.ok, (ignored, which) -> askNext())
                    .setOnCancelListener(ignored -> askNext())
                    .create();
            question.show();
            return;
        }
        AlertDialog dialog = new NavigationDialogBuilder(this)
                .setTitle(getString(R.string.invite_confirm_join_title, name))
                .setMessage(Invites.endsIn(this, invite.expires) + "\n"
                        + getString(R.string.invite_permission, Invites.permissionLabel(this, invite.permission))
                        + "\n\n" + getString(R.string.invite_sees_address))
                .setNegativeButton(android.R.string.cancel, (ignored, which) -> askNext())
                .setPositiveButton(R.string.guests_join, (ignored, which) -> pair(invite.text))
                .setOnCancelListener(ignored -> askNext())
                .create();
        guard(dialog);
        question = dialog;
        dialog.show();
    }

    /** Cancel has focus: a key or button already held down must not pair. An overlay cannot tap Pair for the user. */
    private void guard(AlertDialog dialog) {
        dialog.setOnShowListener(ignored -> {
            Button pair = dialog.getButton(AlertDialog.BUTTON_POSITIVE);
            pair.setFilterTouchesWhenObscured(true);
            pair.setEnabled(false);
            main.postDelayed(() -> pair.setEnabled(true), PAIR_DELAY_MS);
            View cancel = dialog.getButton(AlertDialog.BUTTON_NEGATIVE);
            cancel.setFocusable(true);
            cancel.setFocusableInTouchMode(true);
            cancel.requestFocus();
        });
    }

    private void pair(String link) {
        question = null;
        LinkGate.confirm(link);
        startActivity(new Intent(this, AddComputerManually.class)
                .addFlags(Intent.FLAG_ACTIVITY_NEW_TASK)
                .putExtra(AddComputerManually.EXTRA_FROM_LINK, true));
        finish();
    }

    @Override
    protected void onDestroy() {
        main.removeCallbacksAndMessages(null);
        if (question != null) {
            // The dark theme or a language change makes this screen again: it asks once more, unless a newer link waits.
            if (isChangingConfigurations() && !LinkGate.hasWaiting()) LinkGate.put(asked);
            question.dismiss();
            question = null;
        }
        super.onDestroy();
    }
}

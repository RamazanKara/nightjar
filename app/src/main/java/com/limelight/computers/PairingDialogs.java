package com.limelight.computers;

import android.app.Activity;
import android.content.res.Configuration;
import android.graphics.Typeface;
import android.text.SpannableString;
import android.text.Spanned;
import android.text.style.StyleSpan;
import android.view.KeyEvent;
import android.view.View;
import android.view.ViewGroup;
import android.widget.GridLayout;
import android.widget.TextView;
import android.widget.Toast;

import androidx.annotation.VisibleForTesting;
import androidx.appcompat.app.AlertDialog;

import com.google.android.material.button.MaterialButton;
import com.limelight.R;
import com.limelight.nativeapi.HostErrorText;
import com.limelight.nativeapi.NativeApiException;
import com.limelight.nativeapi.NativePairing;
import com.limelight.nvstream.http.ComputerDetails;
import com.limelight.ui.NavigationDialogBuilder;

import java.util.ArrayList;
import java.util.List;
import java.util.concurrent.Executor;

/** Approving a device from this one: the waiting list, and the PIN that device shows, typed on a digit pad. */
final class PairingDialogs {
    private static final int PIN_LENGTH = 4;

    /** A failure, as HostActions shows them. */
    interface Errors {
        void show(CharSequence title, CharSequence message);
    }

    interface ClientOf {
        SleepFlow.Client of(PairingWatch.Waiting waiting);
    }

    private final Activity activity;
    private final Errors errors;
    private final Executor worker;
    private final Executor main;
    private final Runnable changed;
    private final java.util.function.Consumer<AlertDialog> onShow;

    PairingDialogs(Activity activity, Errors errors, Executor worker, Executor main, Runnable changed) {
        this(activity, errors, worker, main, changed, dialog -> {});
    }

    PairingDialogs(Activity activity, Errors errors, Executor worker, Executor main, Runnable changed,
                   java.util.function.Consumer<AlertDialog> onShow) {
        this.activity = activity;
        this.errors = errors;
        this.worker = worker;
        this.main = main;
        this.changed = changed;
        this.onShow = onShow;
    }

    private boolean gone() {
        return activity.isFinishing() || activity.isDestroyed();
    }

    /** The menu's Pair another device: what {@code host} has waiting, read fresh. */
    void showRequests(ComputerDetails host, SleepFlow.Client client) {
        fetchRequests(host, client, null);
    }

    private void fetchRequests(ComputerDetails host, SleepFlow.Client client, AlertDialog empty) {
        worker.execute(() -> {
            List<PairingWatch.Waiting> waiting = new ArrayList<>();
            try {
                for (NativePairing.Request request : client.open().pairingRequests()) {
                    waiting.add(new PairingWatch.Waiting(host, request));
                }
            } catch (NativeApiException e) {
                main.execute(() -> {
                    if (gone() || (empty != null && !empty.isShowing())) return;
                    CharSequence message = HostErrorText.of(activity.getResources(), e);
                    if (empty == null) {
                        errors.show(activity.getString(R.string.host_menu_pair_another), message);
                    } else {
                        empty.setMessage(message);
                        empty.getButton(AlertDialog.BUTTON_POSITIVE).setEnabled(true);
                    }
                });
                return;
            }
            main.execute(() -> {
                if (gone() || (empty != null && !empty.isShowing())) return;
                if (waiting.isEmpty()) {
                    showNoneWaiting(host, client, empty);
                    return;
                }
                if (empty != null) empty.dismiss();
                if (waiting.size() == 1) {
                    showPin(waiting.get(0), client);
                } else {
                    showList(waiting, entry -> client);
                }
            });
        });
    }

    private void showNoneWaiting(ComputerDetails host, SleepFlow.Client client, AlertDialog empty) {
        String message = activity.getString(R.string.pairing_none_waiting, host.displayName());
        if (empty != null) {
            empty.setMessage(message);
            empty.getButton(AlertDialog.BUTTON_POSITIVE).setEnabled(true);
            return;
        }
        AlertDialog dialog = new NavigationDialogBuilder(activity).setTitle(R.string.host_menu_pair_another)
                .setMessage(message)
                .setNegativeButton(R.string.host_details_close, null)
                .setPositiveButton(R.string.webui_refresh, null)
                .show();
        dialog.getButton(AlertDialog.BUTTON_POSITIVE).setOnClickListener(button -> {
            if (!button.isEnabled() || gone() || !dialog.isShowing()) return;
            button.setEnabled(false);
            fetchRequests(host, client, dialog);
        });
        onShow.accept(dialog);
    }

    /** More than one device waits. The address stands beside the name, which is the device's to choose. */
    void showList(List<PairingWatch.Waiting> waiting, ClientOf clients) {
        if (gone()) {
            return;
        }
        CharSequence[] rows = new CharSequence[waiting.size()];
        for (int i = 0; i < rows.length; i++) {
            NativePairing.Request request = waiting.get(i).request;
            rows[i] = activity.getString(R.string.pairing_request_row, waiting.get(i).shownName(), request.address,
                    waiting.get(i).host.displayName());
        }
        AlertDialog dialog = new NavigationDialogBuilder(activity).setTitle(R.string.host_menu_pair_another)
                .setItems(rows, (d, which) -> showPin(waiting.get(which), clients.of(waiting.get(which))))
                .setNegativeButton(android.R.string.cancel, null)
                .show();
        onShow.accept(dialog);
    }

    private static final int PIN_WIDE_DP = 640;

    /** Approve stays off until the PIN is whole, and takes the focus then. Back leaves the request waiting. */
    @VisibleForTesting
    AlertDialog showPin(final PairingWatch.Waiting waiting, final SleepFlow.Client client) {
        if (gone()) {
            return null;
        }
        final NativePairing.Request request = waiting.request;
        View content = activity.getLayoutInflater().inflate(R.layout.dialog_pairing_pin, null);
        ((TextView) content.findViewById(R.id.pairing_pin_from)).setText(from(waiting));
        final com.limelight.ui.PinSlots value = content.findViewById(R.id.pairing_pin_value);
        value.show("");
        announcePinCount(value, 0);
        final GridLayout pad = content.findViewById(R.id.pairing_pin_pad);
        final StringBuilder pin = new StringBuilder();

        NavigationDialogBuilder builder = new NavigationDialogBuilder(activity);
        // Material leaves 80dp above and below a dialog, more than a handheld in landscape can spare from the pad's rows.
        if (activity.getResources().getConfiguration().orientation == Configuration.ORIENTATION_LANDSCAPE) {
            int inset = activity.getResources().getDimensionPixelSize(R.dimen.space_l);
            builder.setBackgroundInsetTop(inset);
            builder.setBackgroundInsetBottom(inset);
        }
        final AlertDialog dialog = builder
                .setTitle(activity.getString(R.string.pairing_wants_to_pair, waiting.shownName()))
                .setView(content)
                .setNegativeButton(R.string.pairing_deny, null)
                .setPositiveButton(R.string.pairing_approve, null)
                .setOnKeyListener((shown, key, event) -> {
                    int digit = digitOf(key);
                    boolean erase = key == KeyEvent.KEYCODE_DEL;
                    if (digit < 0 && !erase) {
                        return false;
                    }
                    if (event.getAction() == KeyEvent.ACTION_DOWN) {
                        if (erase) {
                            eraseDigit((AlertDialog) shown, pad, pin, value);
                        } else {
                            typeDigit((AlertDialog) shown, pad, pin, value, digit);
                        }
                    }
                    return true;
                })
                .create();

        for (int digit = 1; digit <= 9; digit++) {
            addDigit(dialog, pad, pin, value, digit);
        }
        // Delete at the end of the last row, as on every pad of ours; nothing stands at its start here.
        pad.addView(new android.widget.Space(pad.getContext()));
        addDigit(dialog, pad, pin, value, 0);
        MaterialButton erase = padButton(pad);
        erase.setIconResource(R.drawable.ic_backspace);
        erase.setIconGravity(MaterialButton.ICON_GRAVITY_TEXT_START);
        erase.setIconPadding(0);
        erase.setContentDescription(activity.getString(R.string.pairing_pin_erase));
        erase.setOnClickListener(v -> eraseDigit(dialog, pad, pin, value));

        dialog.setOnShowListener(shown -> {
            View approve = dialog.getButton(AlertDialog.BUTTON_POSITIVE);
            approve.setEnabled(false);
            approve.setOnClickListener(v -> approve(dialog, pad, waiting, client, pin.toString(), content.findViewById(R.id.pairing_pin_from)));
            dialog.getButton(AlertDialog.BUTTON_NEGATIVE).setOnClickListener(v -> deny(dialog, pad, waiting, client));
            pad.getChildAt(0).requestFocus();
        });
        dialog.show();
        onShow.accept(dialog);
        // Beside the pad's width in landscape, the slots and who asks need their own, or the four slots stand as slits.
        if (activity.getResources().getConfiguration().orientation == Configuration.ORIENTATION_LANDSCAPE) {
            android.content.res.Resources res = activity.getResources();
            int wide = Math.round(PIN_WIDE_DP * res.getDisplayMetrics().density);
            int room = res.getDisplayMetrics().widthPixels - 2 * res.getDimensionPixelSize(R.dimen.space_l);
            dialog.getWindow().setLayout(Math.min(wide, room), ViewGroup.LayoutParams.WRAP_CONTENT);
        }
        return dialog;
    }

    /** Where the request came from, the address in bold: the one part of it the device can't choose. */
    private CharSequence from(PairingWatch.Waiting waiting) {
        String address = waiting.request.address;
        String text = activity.getString(R.string.pairing_pin_from, address, waiting.host.displayName());
        SpannableString shown = new SpannableString(text);
        int start = text.indexOf(address);
        if (start >= 0) {
            shown.setSpan(new StyleSpan(Typeface.BOLD), start, start + address.length(),
                    Spanned.SPAN_EXCLUSIVE_EXCLUSIVE);
        }
        return shown;
    }

    private static int digitOf(int key) {
        if (key >= KeyEvent.KEYCODE_0 && key <= KeyEvent.KEYCODE_9) {
            return key - KeyEvent.KEYCODE_0;
        }
        if (key >= KeyEvent.KEYCODE_NUMPAD_0 && key <= KeyEvent.KEYCODE_NUMPAD_9) {
            return key - KeyEvent.KEYCODE_NUMPAD_0;
        }
        return -1;
    }

    private MaterialButton padButton(GridLayout pad) {
        MaterialButton button = new MaterialButton(pad.getContext(), null, R.attr.nightjarPinKeyStyle);
        GridLayout.LayoutParams params = new GridLayout.LayoutParams();
        int margin = activity.getResources().getDimensionPixelSize(R.dimen.space_xs);
        params.setMargins(margin, margin, margin, margin);
        params.width = activity.getResources().getDimensionPixelSize(R.dimen.touch_target) * 2;
        button.setLayoutParams(params);
        pad.addView(button);
        return button;
    }

    private void addDigit(AlertDialog dialog, GridLayout pad, StringBuilder pin, com.limelight.ui.PinSlots value, int digit) {
        MaterialButton button = padButton(pad);
        button.setText(String.valueOf(digit));
        button.setOnClickListener(v -> typeDigit(dialog, pad, pin, value, digit));
    }

    private void typeDigit(AlertDialog dialog, ViewGroup pad, StringBuilder pin, com.limelight.ui.PinSlots value, int digit) {
        // A pad that is off means the host is answering; keys reach this too.
        if (pin.length() >= PIN_LENGTH || !pad.getChildAt(0).isEnabled()) {
            return;
        }
        pin.append(digit);
        value.show(pin);
        announcePinCount(value, pin.length());
        if (pin.length() == PIN_LENGTH) {
            View approve = dialog.getButton(AlertDialog.BUTTON_POSITIVE);
            approve.setEnabled(true);
            approve.requestFocus();
        }
    }

    private void eraseDigit(AlertDialog dialog, ViewGroup pad, StringBuilder pin, com.limelight.ui.PinSlots value) {
        if (pin.length() == 0 || !pad.getChildAt(0).isEnabled()) {
            return;
        }
        pin.setLength(pin.length() - 1);
        value.show(pin);
        announcePinCount(value, pin.length());
        dialog.getButton(AlertDialog.BUTTON_POSITIVE).setEnabled(false);
    }

    /** TalkBack hears how many digits are in, as PinLockActivity's dots say it. */
    private void announcePinCount(com.limelight.ui.PinSlots value, int count) {
        value.setContentDescription(activity.getString(R.string.pin_dots_description, count, PIN_LENGTH));
    }

    /** Buttons and pad wait, and Back with them: the host is finishing the handshake. */
    private static void setBusy(AlertDialog dialog, ViewGroup pad) {
        dialog.setCancelable(false);
        dialog.getButton(AlertDialog.BUTTON_POSITIVE).setEnabled(false);
        dialog.getButton(AlertDialog.BUTTON_NEGATIVE).setEnabled(false);
        for (int i = 0; i < pad.getChildCount(); i++) {
            pad.getChildAt(i).setEnabled(false);
        }
    }

    private void approve(AlertDialog dialog, ViewGroup pad, PairingWatch.Waiting waiting, SleepFlow.Client client,
                         String pin, TextView line) {
        final String name = waiting.shownName();
        setBusy(dialog, pad);
        line.setText(activity.getString(R.string.pairing_waiting_for, name));
        worker.execute(() -> {
            NativeApiException failure = null;
            String paired = null;
            try {
                paired = client.open().approvePairing(waiting.request.id, pin);
            } catch (NativeApiException e) {
                failure = e;
            }
            final NativeApiException failed = failure;
            final String approved = paired;
            main.execute(() -> {
                finish(dialog);
                if (failed != null) {
                    errors.show(activity.getString(R.string.pairing_wants_to_pair, name), HostErrorText.of(activity.getResources(), failed));
                } else {
                    Toast.makeText(activity.getApplicationContext(),
                            activity.getString(R.string.pairing_approved, approved), Toast.LENGTH_LONG).show();
                }
                changed.run();
            });
        });
    }

    private void deny(AlertDialog dialog, ViewGroup pad, PairingWatch.Waiting waiting, SleepFlow.Client client) {
        setBusy(dialog, pad);
        worker.execute(() -> {
            NativeApiException failure = null;
            try {
                client.open().denyPairing(waiting.request.id);
            } catch (NativeApiException e) {
                failure = e;
            }
            final NativeApiException failed = failure;
            main.execute(() -> {
                finish(dialog);
                if (failed != null) {
                    errors.show(activity.getString(R.string.pairing_wants_to_pair, waiting.shownName()),
                            HostErrorText.of(activity.getResources(), failed));
                }
                changed.run();
            });
        });
    }

    private void finish(AlertDialog dialog) {
        if (!gone()) {
            dialog.dismiss();
        }
    }
}

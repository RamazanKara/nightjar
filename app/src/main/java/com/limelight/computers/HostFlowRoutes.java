package com.limelight.computers;

import android.app.Activity;
import android.content.Context;
import android.os.Build;
import android.text.InputFilter;
import android.text.InputType;
import android.util.Base64;
import android.view.View;
import android.view.WindowManager;
import android.view.inputmethod.EditorInfo;
import android.widget.EditText;
import android.widget.TextView;
import android.widget.Toast;

import com.limelight.LimeLog;
import com.limelight.R;
import com.limelight.binding.PlatformBinding;
import com.limelight.nativeapi.ConsoleRepository;
import com.limelight.nativeapi.KnownUpdates;
import com.limelight.nativeapi.HostErrorText;
import com.limelight.nativeapi.HubSyncController;
import com.limelight.nativeapi.NativeApiClient;
import com.limelight.nativeapi.NativeApiException;
import com.limelight.nativeapi.NativePcPower;
import com.limelight.nativeapi.UsbHostState;
import com.limelight.nvstream.http.ComputerDetails;
import com.limelight.nvstream.http.HostCapabilities;
import com.limelight.nvstream.http.LimelightCryptoProvider;
import com.limelight.nvstream.http.NvApp;
import com.limelight.nvstream.http.NvHTTP;
import com.limelight.nvstream.http.PairingLink;
import com.limelight.nvstream.http.PairingManager.PairState;
import com.limelight.nvstream.jni.NightjarHostsJni;
import com.limelight.nvstream.jni.NightjarHttpJni;
import com.limelight.nvstream.jni.NightjarPolicyJni;
import com.limelight.ui.NavigationDialogBuilder;
import com.limelight.utils.LaunchSource;
import com.limelight.utils.ServerHelper;

import org.json.JSONException;
import org.json.JSONObject;
import org.xmlpull.v1.XmlPullParserException;

import androidx.appcompat.app.AlertDialog;

import java.io.ByteArrayInputStream;
import java.io.IOException;
import java.security.cert.CertificateEncodingException;
import java.security.cert.CertificateException;
import java.security.cert.CertificateFactory;
import java.security.cert.X509Certificate;
import java.util.List;
import java.util.function.BiConsumer;
import java.util.function.Consumer;

/**
 * UI-thread routing and localized string translation for Sleep PC, Restart/Shut down PC,
 * Host Update, Pairing, and Unpair flows backed by Rust {@code nightjar_core::hosts}.
 */
final class HostFlowRoutes {
    private HostFlowRoutes() {
    }

    /** A pre-pairing capability selects local instructions only. Never open a URL supplied by an unpaired PC. */
    static int pairingGuide(ComputerDetails computer) {
        if (computer.caps.has(HostCapabilities.Feature.PAIRING_GUIDE)) return R.string.pair_guide_devices;
        if (computer.caps.has(HostCapabilities.Feature.WEB_UI)) return R.string.pair_pairing_help;
        return R.string.pair_guide_generic;
    }

    private static String pairingDeviceName() {
        return Build.MODEL != null && !Build.MODEL.isEmpty() ? Build.MODEL : "Nightjar";
    }

    /** Name the model in the UI only when the unchanged request label is readable. */
    static String pairingModel(String model) {
        if (model == null || model.length() > 64 || Build.UNKNOWN.equalsIgnoreCase(model.trim())) return null;
        boolean readable = false;
        for (int i = 0; i < model.length();) {
            int c = model.codePointAt(i);
            // Some manufacturer strings contain separators or punctuation the PC refuses as a device name.
            if (Character.isISOControl(c) || Character.getType(c) == Character.FORMAT
                    || Character.getType(c) == Character.SURROGATE || !Character.isDefined(c)
                    || c == 0x2028 || c == 0x2029 || "<>\"`%$\\|;^".indexOf(c) >= 0) return null;
            readable |= Character.isLetterOrDigit(c);
            i += Character.charCount(c);
        }
        return readable ? model : null;
    }

    static boolean refused(int status) {
        return NightjarPolicyJni.pairingRefusedStatus(status);
    }

    static int refusalMessage(boolean fromLink, boolean oneTimePin) {
        int code = NightjarPolicyJni.classifyPairingHttpRefusal(fromLink, oneTimePin);
        if (code == 2) return R.string.pair_qr_incorrect_pin;
        if (code == 1) return R.string.pair_otp_incorrect_pin;
        return R.string.pair_fail;
    }

    static int failureMessage(PairState state, boolean fromLink, boolean oneTimePin, boolean inGame) {
        return pairFailureRes(NightjarPolicyJni.classifyPairingFailure(
                state.ordinal(), fromLink, oneTimePin, inGame));
    }

    private static int pairFailureRes(int kind) {
        switch (kind) {
            case 0: return R.string.pair_incorrect_pin;
            case 1: return R.string.pair_otp_incorrect_pin;
            case 2: return R.string.pair_qr_incorrect_pin;
            case 3: return R.string.pair_already_in_progress;
            case 4: return R.string.pair_unverified;
            case 5: return R.string.pair_pc_ingame;
            case 7: return R.string.pair_qr_cert_mismatch;
            case 8: return R.string.pair_connection_fix;
            case 11: return R.string.pair_older_way;
            default: return R.string.pair_fail;
        }
    }

    /**
     * Why a pairing failed: the PC's own words, quoted, when they say what to do; else Nightjar's advice, followed
     * by those words. The native side sends only cleaned words that came from the PC being paired.
     */
    static String pairFailureText(Context context, JSONObject result) {
        String advice = context.getString(pairFailureRes(result.optInt("kind", 10)));
        String reason = result.optString("reason", "");
        if (reason.isEmpty()) return advice;
        String says = context.getString(R.string.pair_pc_says, reason);
        return result.optBoolean("reason_complete") ? says : advice + "\n\n" + says;
    }

    static boolean alreadyPaired(PairState state, PairingLink link, X509Certificate pinned) {
        return NightjarPolicyJni.alreadyPaired(state == PairState.PAIRED, link != null, pinned != null);
    }

    static int unpairErrorMessage(int kind) {
        switch (kind) {
            case 0: return R.string.unpair_error;
            case 1: return R.string.error_unknown_host;
            case 2: return R.string.error_404;
            default: return R.string.unpair_fail;
        }
    }

    static int powerTitle(NativePcPower.Action action) {
        switch (action) {
            case RESTART: return R.string.host_menu_restart;
            case HIBERNATE: return R.string.host_menu_hibernate;
            default: return R.string.host_menu_shutdown;
        }
    }

    static String sleepUnavailableText(Context context, NativeApiClient.PowerReply offer) {
        switch (NightjarPolicyJni.sleepUnavailableReason(offer.sleepSupported, offer.sleepAllowed)) {
            case 0: return context.getString(R.string.host_sleep_unsupported);
            case 1: return context.getString(R.string.host_feature_reason_sleep_permission) + "\n\n"
                    + context.getString(R.string.host_sleep_permission_help);
            default: return context.getString(R.string.host_sleep_busy);
        }
    }

    static String sleepRefusedText(Context context, String message, int httpStatus) {
        return message.isEmpty() ? context.getString(R.string.host_sleep_refused, httpStatus) : message;
    }

    static boolean sleepRetries(NativeApiException error) {
        return error.getKind() == NativeApiException.Kind.NETWORK
                || error.getKind() == NativeApiException.Kind.TLS;
    }

    static String sleepFailedText(Context context, NativeApiException error) {
        if (sleepRetries(error)) return context.getString(R.string.host_sleep_failed);
        if (error.getKind() == NativeApiException.Kind.NOT_PAIRED) return context.getString(R.string.host_feature_reason_pair);
        return HostErrorText.around(context.getResources(),
                context.getString(R.string.host_sleep_error, error.getMessage()), error);
    }

    static String powerUnavailableText(Context context, String reason) {
        return reason.isEmpty() ? context.getString(R.string.host_power_busy) : reason;
    }

    static String powerConfirmText(Context context, NativePcPower.Action action, boolean wakeFromOff) {
        String text = context.getString(action == NativePcPower.Action.HIBERNATE
                ? R.string.host_hibernate_message : R.string.host_power_message);
        if ((action == NativePcPower.Action.SHUT_DOWN || action == NativePcPower.Action.HIBERNATE) && !wakeFromOff) {
            text += "\n\n" + context.getString(R.string.host_shutdown_no_wake);
        }
        return text;
    }

    static String powerAcceptedText(Context context, NativePcPower.Action action, String name) {
        int id;
        switch (action) {
            case RESTART: id = R.string.host_restart_accepted; break;
            case HIBERNATE: id = R.string.host_hibernate_accepted; break;
            default: id = R.string.host_shutdown_accepted; break;
        }
        return context.getString(id, name);
    }

    static class Route {
        final Context app;
        private final String what;
        private HostActions screen;
        private boolean dropped;

        Route(Context app, HostActions screen, String what) {
            this.app = app;
            this.screen = screen;
            this.what = what;
        }

        void detach() { screen = null; }
        void drop() { dropped = true; }
        HostActions screen() { return dropped ? null : screen; }

        void deliver(String outcome, Consumer<HostActions> shown, String toast) {
            LimeLog.info(what + " " + outcome);
            if (dropped) {
                LimeLog.info(what + " " + outcome + " after it was replaced or cancelled; not shown");
            } else if (screen != null) {
                shown.accept(screen);
            } else if (toast != null) {
                Toast.makeText(app, toast, Toast.LENGTH_LONG).show();
            }
        }
    }

    static SleepFlow.Ui sleepUi(final ComputerDetails computer, final Route route) {
        final Context app = route.app;
        final String title = app.getString(R.string.host_menu_sleep);
        return new SleepFlow.Ui() {
            @Override public void confirm(Runnable sleep) {
                route.deliver("offer", screen -> {
                    screen.dismissSleepProgress();
                    screen.showSleepConfirm(computer, sleep);
                }, null);
            }
            @Override public void accepted() {
                String text = app.getString(R.string.host_sleep_accepted);
                route.deliver("acceptance", screen -> {
                    screen.dismissSleepProgress();
                    if (!screen.gone()) Toast.makeText(screen.activity(), text, Toast.LENGTH_LONG).show();
                }, text);
            }
            @Override public void unavailable(NativeApiClient.PowerReply offer) {
                String text = sleepUnavailableText(app, offer);
                boolean busy = offer.sleepSupported && offer.sleepAllowed;
                route.deliver("answer", screen -> {
                    screen.dismissSleepProgress();
                    screen.showError(title, text, busy ? () -> screen.sleep(computer) : null);
                }, text);
            }
            @Override public void refused(String message, int httpStatus) {
                String text = sleepRefusedText(app, message, httpStatus);
                route.deliver("refusal", screen -> {
                    screen.dismissSleepProgress();
                    screen.showError(title, text, httpStatus == 409 ? () -> screen.sleep(computer) : null);
                }, text);
            }
            @Override public void failed(NativeApiException error) {
                String text = sleepFailedText(app, error);
                route.deliver("failure", screen -> {
                    screen.dismissSleepProgress();
                    screen.showError(title, text, sleepRetries(error) ? () -> screen.sleep(computer) : null);
                }, text);
            }
        };
    }

    static PcPowerFlow.Ui pcPowerUi(
            final ComputerDetails computer, final NativePcPower.Action action, final Route route) {
        final Context app = route.app;
        final String title = app.getString(powerTitle(action));
        final String name = computer.displayName();
        return new PcPowerFlow.Ui() {
            @Override public void confirm(boolean wakeFromOff, Runnable go) {
                route.deliver("offer", screen -> {
                    screen.dismissPowerProgress();
                    int confirmTitle;
                    int confirmAction;
                    switch (action) {
                        case RESTART:
                            confirmTitle = R.string.host_restart_title;
                            confirmAction = R.string.host_restart_action;
                            break;
                        case HIBERNATE:
                            confirmTitle = R.string.host_hibernate_title;
                            confirmAction = R.string.host_hibernate_action;
                            break;
                        default:
                            confirmTitle = R.string.host_shutdown_title;
                            confirmAction = R.string.host_shutdown_action;
                            break;
                    }
                    screen.confirmWithCancelFocused(
                            app.getString(confirmTitle, name),
                            powerConfirmText(app, action, wakeFromOff),
                            confirmAction,
                            () -> { screen.showPowerProgress(powerTitle(action), true); go.run(); });
                }, null);
            }
            @Override public void accepted() {
                String text = powerAcceptedText(app, action, name);
                route.deliver("acceptance", screen -> {
                    screen.dismissPowerProgress();
                    if (!screen.gone()) Toast.makeText(screen.activity(), text, Toast.LENGTH_LONG).show();
                }, text);
            }
            @Override public void unavailable(String reason) {
                String text = powerUnavailableText(app, reason);
                route.deliver("answer: " + reason, screen -> {
                    screen.dismissPowerProgress();
                    screen.showError(title, text, null);
                }, text);
            }
            @Override public void refused(String message) {
                route.deliver("refusal: " + message, screen -> {
                    screen.dismissPowerProgress();
                    screen.showError(title, message, null);
                }, message);
            }
            @Override public void failed(NativeApiException error) {
                String text = sleepFailedText(app, error);
                route.deliver("failure: " + error.getKind() + " " + error.getMessage(), screen -> {
                    screen.dismissPowerProgress();
                    screen.showError(title, text, sleepRetries(error) ? () -> screen.pcPower(computer, action) : null);
                }, text);
            }
            @Override public void refusedLater(String refusal, boolean unconfirmed) {
                int laterId;
                switch (action) {
                    case RESTART:
                        laterId = unconfirmed ? R.string.host_restart_unconfirmed_title : R.string.host_restart_refused_title;
                        break;
                    case HIBERNATE:
                        laterId = unconfirmed ? R.string.host_hibernate_unconfirmed_title : R.string.host_hibernate_refused_title;
                        break;
                    default:
                        laterId = unconfirmed ? R.string.host_shutdown_unconfirmed_title : R.string.host_shutdown_refused_title;
                        break;
                }
                String laterTitle = app.getString(laterId, name);
                route.deliver((unconfirmed ? "unconfirmed: " : "refusal later: ") + refusal, screen -> {
                    screen.dismissPowerProgress();
                    screen.showError(laterTitle, refusal, null);
                }, laterTitle + ": " + refusal);
            }
        };
    }

    static HostUpdateFlow.Ui updateUi(final ComputerDetails computer, final Route route) {
        final Context app = route.app;
        final String name = computer.displayName();
        final String uuid = computer.uuid;
        final String failedTitle = app.getString(R.string.host_update_failed_title, name);
        return new HostUpdateFlow.Ui() {
            @Override public void started(String version) {
                route.deliver("start " + version, screen -> screen.showProgress(
                        app.getString(R.string.host_update_started_title, name),
                        app.getString(R.string.host_update_started, version)), null);
            }
            @Override public void waiting(String reason) {
                route.deliver("waiting: " + reason, screen -> screen.showProgress(
                        app.getString(R.string.host_update_started_title, name),
                        app.getString(R.string.host_update_waiting, reason)), null);
            }
            @Override public void back(String version) {
                KnownUpdates.forget(uuid);
                String title = app.getString(R.string.host_update_back_title, name);
                String text = app.getString(R.string.host_update_back, version);
                route.deliver("back on " + version, screen -> {
                    screen.dismissProgress();
                    screen.showError(title, text, null);
                }, title);
            }
            @Override public void timedOut(String version) {
                endAndShow(route, failedTitle, app.getString(R.string.host_update_timeout, version), "timeout");
            }
            @Override public void nothingToInstall() {
                endAndShow(route, failedTitle, app.getString(R.string.host_update_none), "nothing to install");
            }
            @Override public void updateFailed(String error) {
                endAndShow(route, failedTitle, error != null ? error : app.getString(R.string.host_update_failed),
                        "failed on the PC: " + error);
            }
            @Override public void cameBackOn(String version, String error) {
                String back = app.getString(R.string.host_update_old_version, version);
                endAndShow(route, failedTitle, error != null ? back + " " + error : back, "back on old " + version);
            }
            @Override public void refused(String message) {
                endAndShow(route, failedTitle, message, "refusal: " + message);
            }
            @Override public void failed(NativeApiException error) {
                endAndShow(route, failedTitle, sleepFailedText(app, error),
                        "failure: " + error.getKind() + " " + error.getMessage());
            }
        };
    }

    static UsbSetupFlow.Ui usbSetupUi(final ComputerDetails computer, final Route route) {
        final Context app = route.app;
        final String name = computer.displayName();
        final String failedTitle = app.getString(R.string.usb_setup_failed_title, name);
        return new UsbSetupFlow.Ui() {
            @Override public void settingUp() {
                route.deliver("installs", screen -> screen.showProgress(app.getString(R.string.usb_setup),
                        app.getString(R.string.usb_setup_started, name)), null);
            }
            @Override public void ended(UsbHostState state) {
                if (state == UsbHostState.NEEDS_RESTART) {
                    String title = app.getString(R.string.usb_setup_restart_title, name);
                    endAndShow(route, title, app.getString(R.string.usb_setup_restart), "needs a restart");
                    return;
                }
                String text = app.getString(R.string.usb_setup_ready, name);
                route.deliver("ended " + state, screen -> {
                    screen.dismissProgress();
                    if (!screen.gone()) Toast.makeText(screen.activity(), text, Toast.LENGTH_LONG).show();
                }, text);
            }
            @Override public void timedOut() {
                endAndShow(route, failedTitle, app.getString(R.string.usb_setup_timeout), "timeout");
            }
            @Override public void refused(String message) {
                endAndShow(route, failedTitle, message, "refusal: " + message);
            }
            @Override public void failed(NativeApiException error) {
                endAndShow(route, failedTitle, sleepFailedText(app, error),
                        "failure: " + error.getKind() + " " + error.getMessage());
            }
        };
    }

    private static void endAndShow(Route route, String title, String text, String outcome) {
        route.deliver(outcome, screen -> {
            screen.dismissProgress();
            screen.showError(title, text, null);
        }, text);
    }

    static AlertDialog showPairOneTimePinDialog(
            Activity activity, ComputerDetails computer, BiConsumer<String, String> onSubmit) {
        View fields = activity.getLayoutInflater().inflate(R.layout.dialog_pair_otp, null);
        TextView name = fields.findViewById(R.id.pair_otp_pc);
        if (android.text.TextUtils.isEmpty(computer.displayName())) name.setVisibility(View.GONE);
        else name.setText(computer.displayName());
        com.limelight.ui.FieldLook.apply(fields.findViewById(R.id.pair_pin_field));
        com.limelight.ui.FieldLook.apply(fields.findViewById(R.id.pair_passphrase_field));
        EditText pin = fields.findViewById(R.id.pair_pin);
        pin.setInputType(InputType.TYPE_CLASS_NUMBER | InputType.TYPE_NUMBER_VARIATION_PASSWORD);
        // A password's type brings a typewriter's face with it.
        pin.setTypeface(com.limelight.ui.AppTheme.face(activity));
        pin.setFilters(new InputFilter[] {new InputFilter.LengthFilter(4)});
        pin.setSaveEnabled(false);
        EditText passphrase = fields.findViewById(R.id.pair_passphrase);
        passphrase.setInputType(InputType.TYPE_CLASS_TEXT | InputType.TYPE_TEXT_VARIATION_PASSWORD);
        passphrase.setTypeface(com.limelight.ui.AppTheme.face(activity));
        passphrase.setSingleLine(true);
        passphrase.setSaveEnabled(false);
        pin.setImeOptions(android.view.inputmethod.EditorInfo.IME_ACTION_NEXT);
        passphrase.setImeOptions(android.view.inputmethod.EditorInfo.IME_ACTION_DONE);
        AlertDialog dialog = new NavigationDialogBuilder(activity)
                .setTitle(R.string.pair_otp_title).setView(fields)
                .setNegativeButton(android.R.string.cancel, null)
                .setPositiveButton(R.string.pcview_menu_pair_pc, null).create();
        pin.setOnEditorActionListener((view, action, event) -> {
            if (action != android.view.inputmethod.EditorInfo.IME_ACTION_NEXT) return false;
            passphrase.requestFocus();
            return true;
        });
        passphrase.setOnEditorActionListener((view, action, event) -> {
            if (action != android.view.inputmethod.EditorInfo.IME_ACTION_DONE) return false;
            android.widget.Button pair = dialog.getButton(AlertDialog.BUTTON_POSITIVE);
            if (pair != null) pair.performClick();
            return true;
        });
        dialog.setOnShowListener(ignored -> {
            // The PIN is what the PC shows first: focus it, not the Pair button.
            pin.requestFocus();
            dialog.getButton(AlertDialog.BUTTON_POSITIVE).setOnClickListener(view -> {
                if (!dialog.isShowing() || activity.isFinishing() || activity.isDestroyed()) return;
                String pinValue = pin.getText().toString();
                String passphraseValue = passphrase.getText().toString();
                if (!pinValue.matches("[0-9]{4}")) {
                    pin.requestFocus();
                    pin.setError(activity.getString(R.string.pair_otp_invalid_pin));
                    return;
                }
                if (passphraseValue.codePointCount(0, passphraseValue.length()) < 4) {
                    passphrase.requestFocus();
                    passphrase.setError(activity.getString(R.string.pair_otp_invalid_passphrase));
                    return;
                }
                dialog.dismiss();
                onSubmit.accept(pinValue, passphraseValue);
            });
        });
        dialog.setOnDismissListener(ignored -> { pin.getText().clear(); passphrase.getText().clear(); });
        dialog.getWindow().setSoftInputMode(WindowManager.LayoutParams.SOFT_INPUT_ADJUST_RESIZE
                | WindowManager.LayoutParams.SOFT_INPUT_STATE_VISIBLE);
        dialog.show();
        return dialog;
    }

    static AlertDialog showRenameDialog(Activity activity, ComputerDetails computer, Consumer<String> onSave) {
        View fields = activity.getLayoutInflater().inflate(R.layout.dialog_rename_host, null);
        EditText name = fields.findViewById(R.id.rename_name);
        name.setFilters(new InputFilter[] {new InputFilter.LengthFilter(HostNames.MAX_LENGTH)});
        ((com.google.android.material.textfield.TextInputLayout) fields.findViewById(R.id.rename_field))
                .setPlaceholderText(computer.name);
        name.setSaveEnabled(false);
        name.setText(computer.displayName());
        name.setSelection(name.getText().length());
        AlertDialog dialog = new NavigationDialogBuilder(activity)
                .setTitle(R.string.host_rename_title).setView(fields)
                .setNegativeButton(android.R.string.cancel, null)
                .setPositiveButton(R.string.host_rename_save, (d, w) -> onSave.accept(name.getText().toString()))
                .create();
        name.setOnEditorActionListener((view, action, event) -> {
            if (action != EditorInfo.IME_ACTION_DONE) return false;
            dialog.getButton(AlertDialog.BUTTON_POSITIVE).performClick();
            return true;
        });
        dialog.getWindow().setSoftInputMode(WindowManager.LayoutParams.SOFT_INPUT_ADJUST_RESIZE
                | WindowManager.LayoutParams.SOFT_INPUT_STATE_VISIBLE);
        dialog.show();
        return dialog;
    }

    static AlertDialog showChooseAddressDialog(
            Activity activity, ComputerDetails computer, Consumer<ComputerDetails.AddressTuple> onSelect) {
        List<ComputerDetails.AddressTuple> known = computer.knownAddresses();
        if (computer.pinnedAddress != null && !known.contains(computer.pinnedAddress)) known.add(computer.pinnedAddress);
        String[] items = new String[known.size() + 1];
        items[0] = activity.getString(R.string.host_address_automatic);
        int checked = 0;
        for (int i = 0; i < known.size(); i++) {
            items[i + 1] = known.get(i).toString();
            if (known.get(i).equals(computer.pinnedAddress)) checked = i + 1;
        }
        return new NavigationDialogBuilder(activity)
                .setTitle(R.string.host_menu_connection_address)
                .setSingleChoiceItems(items, checked, (d, which) -> {
                    d.dismiss();
                    onSelect.accept(which == 0 ? null : known.get(which - 1));
                })
                .setNegativeButton(android.R.string.cancel, null).show();
    }

    private static byte[] encodeCert(X509Certificate cert) throws CertificateEncodingException {
        return cert == null ? new byte[0] : cert.getEncoded();
    }

    static void runUnpairWorker(
            Activity activity, HostActions actions, HostActions.Callbacks callbacks,
            ComputerManagerService.ComputerManagerBinder binder, ComputerDetails computer) {
        String failure = null;
        boolean retry = true;
        boolean unpaired = false;
        try {
            LimelightCryptoProvider crypto = PlatformBinding.getCryptoProvider(activity);
            byte[] clientCert = crypto == null ? new byte[0] : encodeCert(crypto.getClientCertificate());
            byte[] clientKey = crypto == null || crypto.getClientPrivateKey() == null
                    ? new byte[0] : crypto.getClientPrivateKey().getEncoded();
            String deviceName = pairingDeviceName();
            ComputerDetails.AddressTuple addr = ServerHelper.getCurrentAddressFromComputer(computer);
            int res = addr == null ? 3 : NightjarHostsJni.hostFlowUnpair(
                    addr.address, addr.port, computer.httpsPort, binder.getUniqueId(),
                    clientCert, clientKey, encodeCert(computer.serverCert), deviceName);
            if (res == -1) {
                unpaired = true;
                binder.forgetCertificate(computer.uuid);
                binder.invalidateStateForComputer(computer.uuid);
            } else {
                failure = activity.getString(unpairErrorMessage(res));
                if (res == 0) retry = false;
            }
        } catch (CertificateEncodingException | IOException e) {
            LimeLog.warning("Unpair failed: " + e);
            failure = activity.getString(unpairErrorMessage(3));
        }
        final boolean done = unpaired;
        final String message = failure;
        final boolean canRetry = retry;
        activity.runOnUiThread(() -> {
            if (done) {
                ConsoleRepository.forgetHost(activity, computer.uuid);
                if (!actions.gone()) Toast.makeText(activity, R.string.unpair_success, Toast.LENGTH_LONG).show();
            } else if (callbacks.isForeground() && !actions.gone()) {
                actions.showError(R.string.pcview_menu_unpair_pc, message, canRetry ? () -> actions.unpair(computer) : null);
            } else {
                Toast.makeText(activity, message, Toast.LENGTH_LONG).show();
            }
        });
    }

    /** Whether pairing starts over with a PC whose certificate is not the saved one any more. */
    static boolean pairsAgain(ComputerDetails computer, PairingLink link, boolean oneTimePin) {
        return computer.anotherCertificate && link == null && !oneTimePin;
    }

    /**
     * Who answers at the addresses of a PC whose certificate changed: the PC itself, else the first other one, else
     * null. This is only what it says of itself. The PIN decides whether it is trusted.
     */
    private static ComputerDetails whoAnswers(
            Activity activity, ComputerManagerService.ComputerManagerBinder binder, ComputerDetails computer) {
        ComputerDetails other = null;
        for (ComputerDetails.AddressTuple address : computer.pollAddresses()) {
            try (NvHTTP http = new NvHTTP(address, 0, binder.getUniqueId(), null,
                    PlatformBinding.getCryptoProvider(activity.getApplicationContext()))) {
                ComputerDetails found = http.getComputerDetails(true);
                found.activeAddress = address;
                if (computer.serverId().equals(found.uuid)) return found;
                if (other == null) other = found;
            } catch (IOException | XmlPullParserException e) {
                LimeLog.info("Pair again: no answer at one address: " + e.getMessage());
            }
        }
        return other;
    }

    /**
     * Finds the PC itself and takes over where it answers now: null then, else what to tell the player. Another PC at
     * its address gets a card of its own and the saved PC stays as it is.
     */
    private static String meetAgain(
            Activity activity, ComputerManagerService.ComputerManagerBinder binder, ComputerDetails computer) {
        ComputerDetails found = whoAnswers(activity, binder, computer);
        if (found == null) return activity.getString(R.string.pair_pc_offline);
        if (computer.serverId().equals(found.uuid)) {
            computer.activeAddress = found.activeAddress;
            computer.runningGameId = found.runningGameId;
            // It may listen elsewhere now; its answer to the pairing says where.
            computer.httpsPort = 0;
            return null;
        }
        ComputerDetails beside = new ComputerDetails();
        beside.manualAddress = found.activeAddress;
        try {
            if (binder.addTypedComputer(beside) == ComputerManagerService.LinkAdd.ADDED) {
                return activity.getString(R.string.pair_again_other_pc, beside.displayName(), computer.displayName());
            }
        } catch (InterruptedException e) {
            Thread.currentThread().interrupt(); // cancelled
        }
        return activity.getString(R.string.pair_connection_fix);
    }

    static void runPairWorker(
            Activity activity, HostActions actions, ComputerManagerService.ComputerManagerBinder binder,
            ComputerDetails selected, PairingLink link, String pin, boolean oneTimePin,
            String passphrase, int generation) {
        ComputerDetails computer = new ComputerDetails(selected);
        String message = null;
        boolean success = false;
        boolean again = pairsAgain(computer, link, oneTimePin);
        long httpHandle = 0;
        try {
            binder.waitForPollingStopped();
            if (!actions.currentPairing(generation)) return;
            if (again) {
                message = meetAgain(activity, binder, computer);
                if (!actions.currentPairing(generation)) return;
            }
            // Names the saved certificate too: that one stays until the PIN was right.
            String selection = binder.pairingSelection(computer);
            ComputerDetails.AddressTuple addr = message != null ? null : ServerHelper.getCurrentAddressFromComputer(computer);
            if (addr == null) {
                if (message == null) message = activity.getString(R.string.pair_connection_fix);
            } else {
                LimelightCryptoProvider crypto = PlatformBinding.getCryptoProvider(activity.getApplicationContext());
                byte[] clientCert = crypto == null ? new byte[0] : encodeCert(crypto.getClientCertificate());
                byte[] clientKey = crypto == null || crypto.getClientPrivateKey() == null
                        ? new byte[0] : crypto.getClientPrivateKey().getEncoded();
                String deviceName = pairingDeviceName();
                httpHandle = NightjarHttpJni.clientCreate(addr.address, addr.port, computer.httpsPort,
                        binder.getUniqueId(), clientCert, clientKey,
                        encodeCert(again ? null : computer.serverCert), deviceName);
                if (httpHandle <= 0) {
                    message = activity.getString(R.string.pair_connection_fix);
                } else if (!actions.acceptPairingRequest(generation, Long.valueOf(httpHandle))) {
                    NightjarHttpJni.clientCancelPendingRequests(httpHandle);
                    return;
                } else {
                    int mode = link != null ? 2 : (oneTimePin ? 1 : 0);
                    JSONObject res = new JSONObject(NightjarHostsJni.hostFlowPair(
                            httpHandle, binder.hostManagerHandle(), selection, mode, pin,
                            passphrase == null ? "" : passphrase, link == null ? "" : link.text,
                            computer.serverCert != null, computer.runningGameId != 0));
                    if (res.optBoolean("ok")) {
                        byte[] der = Base64.decode(res.optString("cert_b64", ""), Base64.DEFAULT);
                        ComputerDetails stored = binder.getComputer(computer.uuid);
                        if (stored != null && der.length > 0 && computer.serverId().equals(stored.serverId())
                                && java.util.Objects.equals(stored.serverCert, computer.serverCert)) {
                            X509Certificate certificate = (X509Certificate) CertificateFactory.getInstance("X.509")
                                    .generateCertificate(new ByteArrayInputStream(der));
                            // The HTTP call can return while a cancellation or a replacement request is in flight.
                            if (!actions.currentPairing(generation)) return;
                            if (binder.savePairing(selection, der)) {
                                if (again) {
                                    // What the old pairing brought does not hold for the new certificate.
                                    InternetPlay.forget(activity.getApplicationContext(), computer.uuid);
                                    HubSyncController.forget(activity.getApplicationContext(), computer.uuid);
                                    computer.state = ComputerDetails.State.ONLINE;
                                    computer.anotherCertificate = false;
                                }
                                stored.serverCert = certificate;
                                binder.invalidateStateForComputer(computer.uuid);
                                success = true;
                                com.limelight.console.SetupCard.offer(activity.getApplicationContext(), stored);
                            } else {
                                message = activity.getString(R.string.pair_fail);
                            }
                        } else {
                            message = activity.getString(R.string.pair_fail);
                        }
                    } else {
                        message = pairFailureText(activity, res);
                    }
                }
            }
        } catch (CertificateException | IOException | JSONException e) {
            LimeLog.warning("Pairing failed: " + e.getMessage());
            message = activity.getString(R.string.pair_connection_fix);
        } finally {
            if (httpHandle > 0) {
                actions.clearPairingRequest(generation, httpHandle);
                NightjarHttpJni.clientDestroy(httpHandle);
            }
        }
        final boolean paired = success;
        final String failure = message;
        final boolean fromLink = link != null;
        activity.runOnUiThread(() -> actions.showPairingResult(generation, paired, failure, computer, oneTimePin, fromLink));
    }

    static CoopSheet.Ui coopUi(
            Activity activity, HostActions actions, HostActions.Callbacks callbacks, ComputerDetails computer) {
        return new CoopSheet.Ui() {
            @Override public void problem(CharSequence title, CharSequence message, Runnable retry) {
                actions.showError(title, message, retry);
            }
            @Override public void start(NvApp app) {
                ComputerManagerService.ComputerManagerBinder binder = callbacks.binder();
                if (binder == null) {
                    actions.showError(R.string.host_menu_coop, activity.getString(R.string.error_manager_not_running), null);
                    return;
                }
                ServerHelper.doStart(activity, app, computer, binder, LaunchSource.COOP_JOIN);
            }
            @Override public void reopen() { actions.joinCoop(computer); }
        };
    }
}

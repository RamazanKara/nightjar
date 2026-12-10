/**
 * Settings activity for password-encrypted full-client backups, pre-apply restore diff previews,
 * and Storage Access Framework (SAF) cloud-folder sync.
 *
 * Adapted in workflow from Moonlight V+ (https://github.com/qiin2333/moonlight-vplus,
 * BACKUP_AND_MIGRATION_EN.md, GPL-3.0).
 */
package com.limelight.backup;

import android.app.Activity;
import android.content.ActivityNotFoundException;
import android.content.Intent;
import android.net.Uri;
import android.os.Bundle;
import android.text.InputType;
import android.text.format.DateFormat;
import android.view.ViewGroup;
import android.widget.CheckBox;
import android.widget.EditText;
import android.widget.FrameLayout;
import android.widget.LinearLayout;
import android.widget.ScrollView;
import android.widget.TextView;
import android.widget.Toast;

import com.google.android.material.button.MaterialButton;
import com.google.android.material.materialswitch.MaterialSwitch;
import com.limelight.LimeLog;
import com.limelight.R;
import com.limelight.ui.NavigationDialogBuilder;
import com.limelight.ui.NightjarActivity;
import com.limelight.ui.StageView;
import com.limelight.ui.TopAppBar;
import com.limelight.utils.UiHelper;

import java.util.Arrays;
import java.util.Date;
import java.util.List;
import java.util.concurrent.ExecutorService;
import java.util.concurrent.Executors;

/**
 * Provides encrypted backup export, password-protected restore with a pre-apply diff preview,
 * and optional SAF folder backup sync using Nightjar's Obsidian Ruby UI.
 */
public class BackupSyncActivity extends NightjarActivity {
    private static final int REQ_EXPORT_FILE = 101;
    private static final int REQ_RESTORE_FILE = 102;
    private static final int REQ_PICK_FOLDER = 103;
    private static final int MAX_PREVIEW_KEYS = 8;

    private final ExecutorService ioExecutor = Executors.newSingleThreadExecutor();
    private ClientBackupManager manager;
    private TextView folderStatusText;
    private MaterialSwitch autoSyncSwitch;
    private MaterialButton syncNowButton;
    private MaterialButton restoreFolderButton;
    private MaterialButton clearFolderButton;
    private boolean updatingFolderUi;

    public static void open(Activity from) {
        from.startActivity(new Intent(from, BackupSyncActivity.class));
    }

    @Override
    protected void onCreate(Bundle savedInstanceState) {
        UiHelper.setLocale(this);
        super.onCreate(savedInstanceState);
        manager = new ClientBackupManager(this);

        FrameLayout content = TopAppBar.setUpPage(this, R.string.backup_sync_title, this::finish);
        StageView.behind(this);

        float d = getResources().getDisplayMetrics().density;
        int pad = Math.round(20 * d);
        int gap = Math.round(12 * d);

        ScrollView scroll = new ScrollView(this);
        LinearLayout column = new LinearLayout(this);
        column.setOrientation(LinearLayout.VERTICAL);
        column.setPadding(pad, pad, pad, pad);

        TextView intro = new TextView(this);
        intro.setText(R.string.backup_sync_intro);
        intro.setTextColor(getColor(R.color.on_surface_variant));
        intro.setPadding(0, 0, 0, gap);
        column.addView(intro);

        MaterialButton exportBtn = new MaterialButton(this);
        exportBtn.setText(R.string.backup_export_button);
        exportBtn.setOnClickListener(v -> launchExportPicker());
        column.addView(exportBtn, matchWrap(gap));

        MaterialButton restoreBtn = new MaterialButton(this, null, com.google.android.material.R.attr.materialButtonOutlinedStyle);
        restoreBtn.setText(R.string.backup_restore_button);
        restoreBtn.setOnClickListener(v -> launchRestorePicker());
        column.addView(restoreBtn, matchWrap(gap * 2));

        TextView folderHeader = new TextView(this);
        folderHeader.setText(R.string.backup_folder_section_title);
        folderHeader.setTextColor(getColor(R.color.on_surface));
        folderHeader.setTextSize(16f);
        column.addView(folderHeader);

        folderStatusText = new TextView(this);
        folderStatusText.setTextColor(getColor(R.color.on_surface_variant));
        folderStatusText.setPadding(0, Math.round(6 * d), 0, gap);
        column.addView(folderStatusText);

        MaterialButton pickFolderBtn = new MaterialButton(this, null, com.google.android.material.R.attr.materialButtonOutlinedStyle);
        pickFolderBtn.setText(R.string.backup_choose_folder_button);
        pickFolderBtn.setOnClickListener(v -> launchFolderPicker());
        column.addView(pickFolderBtn, matchWrap(gap));

        autoSyncSwitch = new MaterialSwitch(this);
        autoSyncSwitch.setText(R.string.backup_auto_sync_toggle);
        autoSyncSwitch.setTextColor(getColor(R.color.on_surface));
        autoSyncSwitch.setOnCheckedChangeListener((buttonView, isChecked) -> {
            if (updatingFolderUi) {
                return;
            }
            if (isChecked) {
                // Keep toggle OFF until the user confirms an encryption passphrase sealed in Keystore.
                updatingFolderUi = true;
                autoSyncSwitch.setChecked(false);
                updatingFolderUi = false;
                promptPasswordToEnableAutoSync();
            } else {
                manager.setAutoSyncEnabled(false);
                refreshFolderUi();
            }
        });
        column.addView(autoSyncSwitch, matchWrap(gap));

        syncNowButton = new MaterialButton(this);
        syncNowButton.setText(R.string.backup_sync_now_button);
        syncNowButton.setOnClickListener(v -> promptPasswordForFolderSync());
        column.addView(syncNowButton, matchWrap(gap));

        restoreFolderButton = new MaterialButton(this, null, com.google.android.material.R.attr.materialButtonOutlinedStyle);
        restoreFolderButton.setText(R.string.backup_restore_folder_button);
        restoreFolderButton.setOnClickListener(v -> promptPasswordForFolderRestore());
        column.addView(restoreFolderButton, matchWrap(gap));

        clearFolderButton = new MaterialButton(this, null, com.google.android.material.R.attr.materialButtonOutlinedStyle);
        clearFolderButton.setText(R.string.backup_clear_folder_button);
        clearFolderButton.setOnClickListener(v -> {
            manager.clearBackupFolder();
            refreshFolderUi();
        });
        column.addView(clearFolderButton, matchWrap(0));

        scroll.addView(column, new ViewGroup.LayoutParams(
                ViewGroup.LayoutParams.MATCH_PARENT, ViewGroup.LayoutParams.WRAP_CONTENT));
        content.addView(scroll, new FrameLayout.LayoutParams(
                FrameLayout.LayoutParams.MATCH_PARENT, FrameLayout.LayoutParams.MATCH_PARENT));

        refreshFolderUi();
        UiHelper.notifyNewRootView(this);
    }

    @Override
    protected void onDestroy() {
        super.onDestroy();
        // Allow in-flight encrypted backup/restore writes to finish cleanly without mid-write truncation.
        ioExecutor.shutdown();
    }

    private static LinearLayout.LayoutParams matchWrap(int bottomMargin) {
        LinearLayout.LayoutParams lp = new LinearLayout.LayoutParams(
                LinearLayout.LayoutParams.MATCH_PARENT, LinearLayout.LayoutParams.WRAP_CONTENT);
        lp.bottomMargin = bottomMargin;
        return lp;
    }

    private void refreshFolderUi() {
        ClientBackupManager.FolderSyncState state = manager.getFolderSyncState();
        if (!state.isConfigured()) {
            folderStatusText.setText(R.string.backup_folder_not_set);
        } else if (state.isPermissionRevoked()) {
            folderStatusText.setText(R.string.backup_folder_revoked);
        } else if (state.lastSyncAtMs > 0L) {
            String time = DateFormat.getMediumDateFormat(this).format(new Date(state.lastSyncAtMs))
                    + " " + DateFormat.getTimeFormat(this).format(new Date(state.lastSyncAtMs));
            folderStatusText.setText(getString(R.string.backup_folder_last_synced, time));
        } else {
            folderStatusText.setText(R.string.backup_folder_ready);
        }

        boolean usable = state.isConfigured() && !state.isPermissionRevoked();
        updatingFolderUi = true;
        autoSyncSwitch.setEnabled(usable);
        if (autoSyncSwitch.isChecked() != state.autoSyncEnabled) {
            autoSyncSwitch.setChecked(state.autoSyncEnabled);
        }
        updatingFolderUi = false;
        syncNowButton.setEnabled(usable);
        restoreFolderButton.setEnabled(usable);
        clearFolderButton.setEnabled(state.isConfigured());
    }

    private void startSafPicker(Intent intent, int requestCode) {
        try {
            startActivityForResult(intent, requestCode);
        } catch (ActivityNotFoundException | SecurityException e) {
            Toast.makeText(this, R.string.folders_no_picker, Toast.LENGTH_LONG).show();
        }
    }

    private void launchExportPicker() {
        Intent intent = new Intent(Intent.ACTION_CREATE_DOCUMENT);
        intent.addCategory(Intent.CATEGORY_OPENABLE);
        intent.setType(ClientBackupManager.BACKUP_MIME_TYPE);
        intent.putExtra(Intent.EXTRA_TITLE, ClientBackupManager.BACKUP_FILENAME);
        startSafPicker(intent, REQ_EXPORT_FILE);
    }

    private void launchRestorePicker() {
        Intent intent = new Intent(Intent.ACTION_OPEN_DOCUMENT);
        intent.addCategory(Intent.CATEGORY_OPENABLE);
        intent.setType("*/*");
        startSafPicker(intent, REQ_RESTORE_FILE);
    }

    private void launchFolderPicker() {
        Intent intent = new Intent(Intent.ACTION_OPEN_DOCUMENT_TREE);
        intent.addFlags(Intent.FLAG_GRANT_READ_URI_PERMISSION
                | Intent.FLAG_GRANT_WRITE_URI_PERMISSION
                | Intent.FLAG_GRANT_PERSISTABLE_URI_PERMISSION);
        startSafPicker(intent, REQ_PICK_FOLDER);
    }

    @Override
    protected void onActivityResult(int requestCode, int resultCode, Intent data) {
        super.onActivityResult(requestCode, resultCode, data);
        if (resultCode != RESULT_OK || data == null || data.getData() == null) {
            return;
        }
        Uri uri = data.getData();
        if (requestCode == REQ_EXPORT_FILE) {
            promptExportPassword(uri);
        } else if (requestCode == REQ_RESTORE_FILE) {
            promptRestorePasswordForFile(uri);
        } else if (requestCode == REQ_PICK_FOLDER) {
            manager.saveBackupFolder(uri);
            refreshFolderUi();
            Toast.makeText(this, R.string.backup_folder_saved, Toast.LENGTH_SHORT).show();
        }
    }

    private void promptExportPassword(Uri targetUri) {
        promptSavePasswordDialog(R.string.backup_export_dialog_title, true, (password, includeKeys) ->
                ioExecutor.execute(() -> {
                    try {
                        manager.writeEncryptedToUri(targetUri, password, includeKeys);
                        runOnUiThread(() -> Toast.makeText(this, R.string.backup_export_success, Toast.LENGTH_SHORT).show());
                    } catch (Exception e) {
                        LimeLog.warning("Backup export failed: " + e);
                        runOnUiThread(() -> showError(getString(R.string.backup_export_failed_generic)));
                    } finally {
                        Arrays.fill(password, '\0');
                    }
                }));
    }

    private void promptPasswordToEnableAutoSync() {
        promptSavePasswordDialog(R.string.backup_auto_sync_toggle, false, (password, ignoredIncludeKeys) ->
                ioExecutor.execute(() -> {
                    try {
                        if (!BackupPasswordVault.storePassphrase(this, password)) {
                            LimeLog.warning("Backup auto-sync: Android Keystore unavailable");
                            runOnUiThread(() -> {
                                refreshFolderUi();
                                showError(getString(R.string.backup_keystore_unavailable));
                            });
                            return;
                        }
                        manager.setAutoSyncEnabled(true);
                        manager.syncBackupToConfiguredFolder(password, false);
                        runOnUiThread(() -> {
                            refreshFolderUi();
                            Toast.makeText(this, R.string.backup_folder_sync_success, Toast.LENGTH_SHORT).show();
                        });
                    } catch (ClientBackupManager.FolderPermissionRevokedException e) {
                        manager.setAutoSyncEnabled(false);
                        runOnUiThread(() -> {
                            refreshFolderUi();
                            showError(getString(R.string.backup_folder_revoked));
                        });
                    } catch (Exception e) {
                        LimeLog.warning("Backup auto-sync enable failed: " + e);
                        manager.setAutoSyncEnabled(false);
                        runOnUiThread(() -> {
                            refreshFolderUi();
                            showError(getString(R.string.backup_sync_failed_generic));
                        });
                    } finally {
                        Arrays.fill(password, '\0');
                    }
                }));
    }

    private void promptPasswordForFolderSync() {
        promptSavePasswordDialog(R.string.backup_sync_now_button, true, (password, includeKeys) ->
                ioExecutor.execute(() -> {
                    try {
                        manager.syncBackupToConfiguredFolder(password, includeKeys);
                        runOnUiThread(() -> {
                            refreshFolderUi();
                            Toast.makeText(this, R.string.backup_folder_sync_success, Toast.LENGTH_SHORT).show();
                        });
                    } catch (ClientBackupManager.FolderPermissionRevokedException e) {
                        runOnUiThread(() -> {
                            refreshFolderUi();
                            showError(getString(R.string.backup_folder_revoked));
                        });
                    } catch (Exception e) {
                        LimeLog.warning("Backup folder sync failed: " + e);
                        runOnUiThread(() -> {
                            refreshFolderUi();
                            showError(getString(R.string.backup_sync_failed_generic));
                        });
                    } finally {
                        Arrays.fill(password, '\0');
                    }
                }));
    }

    private void promptRestorePasswordForFile(Uri sourceUri) {
        promptUnlockPasswordDialog(password -> ioExecutor.execute(() -> {
            try {
                String envelope = manager.readEncryptedFromUri(sourceUri);
                ClientBackupManager.BackupPreview preview = manager.previewEncrypted(envelope, password);
                runOnUiThread(() -> showPreApplyPreviewDialog(envelope, password, preview));
            } catch (BackupCrypto.BackupDecryptionException e) {
                Arrays.fill(password, '\0');
                runOnUiThread(() -> showError(getString(R.string.backup_wrong_password)));
            } catch (Exception e) {
                LimeLog.warning("Backup restore (file) failed: " + e);
                Arrays.fill(password, '\0');
                runOnUiThread(() -> showError(getString(R.string.backup_restore_failed_generic)));
            }
        }));
    }

    private void promptPasswordForFolderRestore() {
        promptUnlockPasswordDialog(password -> ioExecutor.execute(() -> {
            try {
                String envelope = manager.readBackupFromConfiguredFolder();
                ClientBackupManager.BackupPreview preview = manager.previewEncrypted(envelope, password);
                runOnUiThread(() -> showPreApplyPreviewDialog(envelope, password, preview));
            } catch (ClientBackupManager.FolderPermissionRevokedException e) {
                Arrays.fill(password, '\0');
                runOnUiThread(() -> {
                    refreshFolderUi();
                    showError(getString(R.string.backup_folder_revoked));
                });
            } catch (BackupCrypto.BackupDecryptionException e) {
                Arrays.fill(password, '\0');
                runOnUiThread(() -> showError(getString(R.string.backup_wrong_password)));
            } catch (Exception e) {
                LimeLog.warning("Backup restore (folder) failed: " + e);
                Arrays.fill(password, '\0');
                runOnUiThread(() -> showError(getString(R.string.backup_restore_failed_generic)));
            }
        }));
    }

    private void showPreApplyPreviewDialog(String envelope, char[] password,
                                           ClientBackupManager.BackupPreview preview) {
        if (isFinishing() || isDestroyed()) {
            Arrays.fill(password, '\0');
            return;
        }
        StringBuilder sb = new StringBuilder();
        sb.append(getString(R.string.backup_preview_section_line,
                getString(R.string.backup_section_preferences),
                preview.preferences.incomingCount, preview.preferences.added,
                preview.preferences.changed, preview.preferences.removed));
        sb.append('\n');
        sb.append(getString(R.string.backup_preview_section_line,
                getString(R.string.backup_section_profiles),
                preview.profiles.incomingCount, preview.profiles.added,
                preview.profiles.changed, preview.profiles.removed));
        sb.append('\n');
        sb.append(getString(R.string.backup_preview_section_line,
                getString(R.string.backup_section_touch_layouts),
                preview.touchLayouts.incomingCount, preview.touchLayouts.added,
                preview.touchLayouts.changed, preview.touchLayouts.removed));

        List<String> highlights = preview.preferences.changedKeys;
        if (!highlights.isEmpty()) {
            sb.append("\n\n");
            int count = Math.min(MAX_PREVIEW_KEYS, highlights.size());
            for (int i = 0; i < count; i++) {
                sb.append(highlights.get(i)).append('\n');
            }
        }
        if (preview.includesPairingIdentity) {
            sb.append('\n').append(getString(R.string.backup_preview_pairing_warning));
        }

        final CheckBox applyKeysCheckbox = preview.includesPairingIdentity ? new CheckBox(this) : null;
        LinearLayout container = new LinearLayout(this);
        container.setOrientation(LinearLayout.VERTICAL);
        int pad = Math.round(20 * getResources().getDisplayMetrics().density);
        container.setPadding(pad, pad / 2, pad, 0);
        TextView summary = new TextView(this);
        summary.setText(sb.toString().trim());
        summary.setTextColor(getColor(R.color.on_surface));
        container.addView(summary);
        if (applyKeysCheckbox != null) {
            applyKeysCheckbox.setText(R.string.backup_restore_include_keys_opt_in);
            applyKeysCheckbox.setChecked(false);
            container.addView(applyKeysCheckbox);
        }

        final boolean[] startedRestore = {false};
        new NavigationDialogBuilder(this)
                .setTitle(R.string.backup_preview_title)
                .setView(container)
                .setNegativeButton(android.R.string.cancel, null)
                .setOnDismissListener(d -> {
                    if (!startedRestore[0]) {
                        Arrays.fill(password, '\0');
                    }
                })
                .setPositiveButton(R.string.backup_apply_restore_button, (d, w) -> {
                    startedRestore[0] = true;
                    boolean applyKeys = applyKeysCheckbox != null && applyKeysCheckbox.isChecked();
                    ioExecutor.execute(() -> {
                        try {
                            ClientBackupManager.RestoreResult res =
                                    manager.restoreEncrypted(envelope, password, applyKeys);
                            runOnUiThread(() -> Toast.makeText(this,
                                    getString(R.string.backup_restore_success, res.totalApplied()),
                                    Toast.LENGTH_LONG).show());
                        } catch (Exception e) {
                            LimeLog.warning("Backup restore apply failed: " + e);
                            runOnUiThread(() -> showError(getString(R.string.backup_restore_failed_generic)));
                        } finally {
                            Arrays.fill(password, '\0');
                        }
                    });
                })
                .show();
    }

    private interface SavePasswordCallback {
        void onConfirmed(char[] password, boolean includePairingKeys);
    }

    private interface UnlockPasswordCallback {
        void onPassword(char[] password);
    }

    private void promptSavePasswordDialog(int titleRes, boolean allowIncludeKeys, SavePasswordCallback callback) {
        int pad = Math.round(20 * getResources().getDisplayMetrics().density);
        LinearLayout box = new LinearLayout(this);
        box.setOrientation(LinearLayout.VERTICAL);
        box.setPadding(pad, pad / 2, pad, 0);

        EditText pass1 = new EditText(this);
        pass1.setHint(R.string.backup_password_hint);
        pass1.setInputType(InputType.TYPE_CLASS_TEXT | InputType.TYPE_TEXT_VARIATION_PASSWORD);
        box.addView(pass1);

        EditText pass2 = new EditText(this);
        pass2.setHint(R.string.backup_password_confirm_hint);
        pass2.setInputType(InputType.TYPE_CLASS_TEXT | InputType.TYPE_TEXT_VARIATION_PASSWORD);
        box.addView(pass2);

        final CheckBox includeKeys;
        if (allowIncludeKeys) {
            includeKeys = new CheckBox(this);
            includeKeys.setText(R.string.backup_include_keys_checkbox);
            includeKeys.setChecked(false);
            box.addView(includeKeys);

            TextView keyWarning = new TextView(this);
            keyWarning.setText(R.string.backup_include_keys_warning);
            keyWarning.setTextColor(getColor(R.color.on_surface_variant));
            keyWarning.setTextSize(12f);
            box.addView(keyWarning);
        } else {
            includeKeys = null;
        }

        new NavigationDialogBuilder(this)
                .setTitle(titleRes)
                .setView(box)
                .setNegativeButton(android.R.string.cancel, null)
                .setPositiveButton(android.R.string.ok, (dialog, which) -> {
                    String p1 = pass1.getText().toString();
                    String p2 = pass2.getText().toString();
                    if (p1.isEmpty()) {
                        showError(getString(R.string.backup_password_empty));
                        return;
                    }
                    if (!p1.equals(p2)) {
                        showError(getString(R.string.backup_password_mismatch));
                        return;
                    }
                    callback.onConfirmed(p1.toCharArray(), includeKeys != null && includeKeys.isChecked());
                })
                .show();
    }

    private void promptUnlockPasswordDialog(UnlockPasswordCallback callback) {
        int pad = Math.round(20 * getResources().getDisplayMetrics().density);
        LinearLayout box = new LinearLayout(this);
        box.setOrientation(LinearLayout.VERTICAL);
        box.setPadding(pad, pad / 2, pad, 0);

        EditText pass = new EditText(this);
        pass.setHint(R.string.backup_password_hint);
        pass.setInputType(InputType.TYPE_CLASS_TEXT | InputType.TYPE_TEXT_VARIATION_PASSWORD);
        box.addView(pass);

        new NavigationDialogBuilder(this)
                .setTitle(R.string.backup_unlock_title)
                .setView(box)
                .setNegativeButton(android.R.string.cancel, null)
                .setPositiveButton(android.R.string.ok, (dialog, which) -> {
                    String value = pass.getText().toString();
                    if (value.isEmpty()) {
                        showError(getString(R.string.backup_password_empty));
                        return;
                    }
                    callback.onPassword(value.toCharArray());
                })
                .show();
    }

    private void showError(String message) {
        if (isFinishing() || isDestroyed()) {
            return;
        }
        new NavigationDialogBuilder(this)
                .setTitle(R.string.backup_sync_title)
                .setMessage(message)
                .setPositiveButton(android.R.string.ok, null)
                .show();
    }
}

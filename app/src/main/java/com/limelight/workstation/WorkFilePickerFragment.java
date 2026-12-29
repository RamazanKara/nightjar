/** Headless SAF document picker fragment for Nightjar Work shared-folder files. */
package com.limelight.workstation;

import android.app.Activity;
import android.app.Fragment;
import android.app.FragmentManager;
import android.content.Intent;
import android.net.Uri;
import android.os.Bundle;

import androidx.annotation.NonNull;
import androidx.annotation.Nullable;

import com.limelight.nativeapi.NativeWorkstation;

/**
 * Owns Android Storage Access Framework activity results independently of the Work subviews
 * lifecycle so uploads and downloads survive {@code onPause}/{@code onResume} and Activity
 * recreation while carrying an immutable {@link WorkHostState.AttachmentIdentity} (never an
 * attachment token or host path).
 */
public final class WorkFilePickerFragment extends Fragment {
    private static final String TAG = "nightjar-work-file-picker";
    private static final int REQUEST_UPLOAD = 8401;
    private static final int REQUEST_DOWNLOAD = 8402;
    private static final int REQUEST_CLIPBOARD_UPLOAD = 8403;
    private static final int REQUEST_CLIPBOARD_DOWNLOAD = 8404;

    /** One-shot SAF operation retained across pause/resume and view rebind. */
    public static final class PendingOperation {
        public enum Kind { UPLOAD, DOWNLOAD, CLIPBOARD_UPLOAD, CLIPBOARD_DOWNLOAD }

        @NonNull public final Kind kind;
        @Nullable public final WorkHostState.AttachmentIdentity attachmentIdentity;
        public final long shareId;
        @Nullable public final Long parentEntryId;
        @Nullable public final NativeWorkstation.FileEntrySummary downloadEntry;
        @Nullable public final String clipboardOfferId;
        @Nullable Uri deliveredUri;
        boolean resultReady;
        boolean launching;
        int requestCode;
        long accessRevision;

        PendingOperation(@NonNull Kind kind,
                         @Nullable WorkHostState.AttachmentIdentity attachmentIdentity,
                         long shareId, @Nullable Long parentEntryId,
                         @Nullable NativeWorkstation.FileEntrySummary downloadEntry,
                         @Nullable String clipboardOfferId) {
            this.kind = kind;
            this.attachmentIdentity = attachmentIdentity;
            this.shareId = shareId;
            this.parentEntryId = parentEntryId;
            this.downloadEntry = downloadEntry;
            this.clipboardOfferId = clipboardOfferId;
        }
    }

    /** Receives the picked upload document or chosen download destination, or null on cancel. */
    public interface Listener {
        /** The permission epoch is captured at launch, before leaving Nightjar. */
        default long accessRevision(@NonNull PendingOperation.Kind kind) { return 0; }

        void onUploadPicked(@Nullable Uri uri);

        void onDownloadCreated(@Nullable Uri uri);

        /**
         * Receives a retained one-shot SAF result with its captured attachment identity.
         * Default falls back to legacy callbacks for tests that do not bind a {@link PendingOperation}.
         */
        default void onOperationResult(@NonNull PendingOperation op, @Nullable Uri uri) {
            if (op.kind == PendingOperation.Kind.UPLOAD
                    || op.kind == PendingOperation.Kind.CLIPBOARD_UPLOAD) {
                onUploadPicked(uri);
            } else {
                onDownloadCreated(uri);
            }
        }
    }

    @Nullable private Listener listener;
    @Nullable private PendingOperation pendingOperation;
    private final int[] launches = new int[PendingOperation.Kind.values().length];

    /** Finds or synchronously attaches the headless fragment to {@code activity}. */
    @NonNull
    public static WorkFilePickerFragment ensure(@NonNull Activity activity) {
        FragmentManager manager = activity.getFragmentManager();
        Fragment existing = manager.findFragmentByTag(TAG);
        if (existing instanceof WorkFilePickerFragment) {
            return (WorkFilePickerFragment) existing;
        }
        WorkFilePickerFragment fragment = new WorkFilePickerFragment();
        manager.beginTransaction().add(fragment, TAG).commitNowAllowingStateLoss();
        return fragment;
    }

    /** Returns an already-attached picker fragment if present without attaching a new one. */
    @Nullable
    public static WorkFilePickerFragment find(@Nullable Activity activity) {
        if (activity == null) return null;
        Fragment existing = activity.getFragmentManager().findFragmentByTag(TAG);
        return existing instanceof WorkFilePickerFragment ? (WorkFilePickerFragment) existing : null;
    }

    /** True while an external SAF picker is actively on top of the Activity. */
    public boolean isPickInFlight() {
        return pendingOperation != null && pendingOperation.launching;
    }

    /** True when a retained SAF result is waiting for listener rebind. */
    public boolean hasPendingResult() {
        return pendingOperation != null && pendingOperation.resultReady;
    }

    /** Drops any pending retained SAF operation cleanly (e.g. on explicit session teardown). */
    public void clearPendingOperation() {
        pendingOperation = null;
    }

    public void setListener(@Nullable Listener listener) {
        this.listener = listener;
        if (listener != null && pendingOperation != null && pendingOperation.resultReady) {
            PendingOperation ready = pendingOperation;
            pendingOperation = null;
            listener.onOperationResult(ready, ready.deliveredUri);
        }
    }

    /** Launches ACTION_OPEN_DOCUMENT for a single upload source file (legacy entry point). */
    public void pickUpload() {
        pickUpload(null, 0L, null);
    }

    /** Launches ACTION_OPEN_DOCUMENT bound to an immutable attachment identity and target folder. */
    public void pickUpload(@Nullable WorkHostState.AttachmentIdentity identity,
                           long shareId, @Nullable Long parentEntryId) {
        PendingOperation op = new PendingOperation(PendingOperation.Kind.UPLOAD, identity,
                shareId, parentEntryId, null, null);
        launchOpenDocument(op, REQUEST_UPLOAD);
    }

    /** Launches ACTION_OPEN_DOCUMENT for a clipboard file upload bound to {@code identity}. */
    public void pickClipboardUpload(@Nullable WorkHostState.AttachmentIdentity identity) {
        PendingOperation op = new PendingOperation(PendingOperation.Kind.CLIPBOARD_UPLOAD,
                identity, 0L, null, null, null);
        launchOpenDocument(op, REQUEST_CLIPBOARD_UPLOAD);
    }

    /** Launches ACTION_CREATE_DOCUMENT with a suggested display name (legacy entry point). */
    public void pickDownload(@NonNull String suggestedName) {
        pickDownload(null, 0L, null, suggestedName);
    }

    /** Launches ACTION_CREATE_DOCUMENT bound to an immutable attachment identity and file entry. */
    public void pickDownload(@Nullable WorkHostState.AttachmentIdentity identity, long shareId,
                             @Nullable NativeWorkstation.FileEntrySummary entry,
                             @NonNull String suggestedName) {
        PendingOperation op = new PendingOperation(PendingOperation.Kind.DOWNLOAD, identity,
                shareId, null, entry, null);
        launchCreateDocument(op, suggestedName, REQUEST_DOWNLOAD);
    }

    /** Launches ACTION_CREATE_DOCUMENT for an inbound clipboard file offer. */
    public void pickClipboardDownload(@Nullable WorkHostState.AttachmentIdentity identity,
                                      @NonNull String offerId, @NonNull String suggestedName) {
        PendingOperation op = new PendingOperation(PendingOperation.Kind.CLIPBOARD_DOWNLOAD,
                identity, 0L, null, null, offerId);
        launchCreateDocument(op, suggestedName, REQUEST_CLIPBOARD_DOWNLOAD);
    }

    private boolean begin(@NonNull PendingOperation op, int base) {
        if (pendingOperation != null) return false;
        // Keep the low 16 bits for the platform Fragment. A late reply
        // from an earlier picker must not complete a later selection.
        int index = op.kind.ordinal();
        op.requestCode = base + (launches[index]++ & 0x1fff) * 4;
        if (listener != null) op.accessRevision = listener.accessRevision(op.kind);
        pendingOperation = op;
        op.launching = true;
        return true;
    }

    private void launchOpenDocument(@NonNull PendingOperation op, int requestCode) {
        if (!begin(op, requestCode)) return;
        try {
            Intent intent = new Intent(Intent.ACTION_OPEN_DOCUMENT);
            intent.addCategory(Intent.CATEGORY_OPENABLE);
            intent.setType("*/*");
            intent.addFlags(Intent.FLAG_GRANT_READ_URI_PERMISSION);
            startActivityForResult(intent, op.requestCode);
        } catch (RuntimeException unavailable) {
            op.launching = false;
            pendingOperation = null;
            Listener current = listener;
            if (current != null) current.onOperationResult(op, null);
        }
    }

    private void launchCreateDocument(@NonNull PendingOperation op,
                                      @NonNull String suggestedName, int requestCode) {
        if (!begin(op, requestCode)) return;
        try {
            Intent intent = new Intent(Intent.ACTION_CREATE_DOCUMENT);
            intent.addCategory(Intent.CATEGORY_OPENABLE);
            intent.setType("application/octet-stream");
            intent.putExtra(Intent.EXTRA_TITLE,
                    suggestedName == null || suggestedName.isEmpty() ? "download" : suggestedName);
            intent.addFlags(Intent.FLAG_GRANT_WRITE_URI_PERMISSION);
            startActivityForResult(intent, op.requestCode);
        } catch (RuntimeException unavailable) {
            op.launching = false;
            pendingOperation = null;
            Listener current = listener;
            if (current != null) current.onOperationResult(op, null);
        }
    }

    @Override
    public void onCreate(@Nullable Bundle savedInstanceState) {
        super.onCreate(savedInstanceState);
        setRetainInstance(true);
    }

    @Override
    public void onActivityResult(int requestCode, int resultCode, @Nullable Intent data) {
        super.onActivityResult(requestCode, resultCode, data);
        PendingOperation op = pendingOperation;
        if (op == null || !op.launching || requestCode != op.requestCode) return;
        Uri raw = resultCode == Activity.RESULT_OK && data != null ? data.getData() : null;
        Uri uri = WorkFileStore.isAuthorizedSafUri(raw) ? raw : null;
        op.launching = false;
        Listener current = listener;
        if (current != null) {
            pendingOperation = null;
            current.onOperationResult(op, uri);
        } else {
            op.deliveredUri = uri;
            op.resultReady = true;
            pendingOperation = op;
        }
    }
}

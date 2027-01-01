/** Sub-navigation and detail tabs for Nightjar's 8.0 Work destination. */
package com.limelight.workstation;

import android.Manifest;
import android.app.Activity;
import android.app.Presentation;
import android.content.Context;
import android.content.ContextWrapper;
import android.content.pm.PackageManager;
import android.hardware.display.DisplayManager;
import android.net.Uri;
import android.os.Looper;
import android.text.Editable;
import android.text.InputType;
import android.text.TextWatcher;
import android.util.DisplayMetrics;
import android.view.Display;
import android.view.Gravity;
import android.view.View;
import android.view.ViewGroup;
import android.widget.EditText;
import android.widget.HorizontalScrollView;
import android.widget.LinearLayout;
import android.widget.TextView;
import android.widget.Toast;

import androidx.annotation.NonNull;
import androidx.annotation.Nullable;
import androidx.appcompat.widget.AppCompatEditText;
import androidx.core.app.ActivityCompat;

import com.google.android.material.button.MaterialButton;
import com.google.android.material.materialswitch.MaterialSwitch;
import com.limelight.R;
import com.limelight.nativeapi.NativeApiException;
import com.limelight.nativeapi.NativeWorkstation;
import com.limelight.ui.StepSlider;

import java.util.ArrayList;
import java.util.LinkedHashMap;
import java.util.List;
import java.util.Locale;
import java.util.Map;
import java.util.Set;

/**
 * Hosts the Overview, Applications, Displays, Devices, Files and Performance tabs over one
 * {@link WorkHostState}. Selecting a tab or rendering never starts a stream; only explicit
 * controls invoke the host routes or confirmation dialogs.
 */
public final class WorkSubViews extends LinearLayout {
    public static final String TAB_OVERVIEW = "Overview";
    public static final String TAB_APPLICATIONS = "Applications";
    public static final String TAB_DISPLAYS = "Displays";
    public static final String TAB_DEVICES = "Devices";
    public static final String TAB_FILES = "Files";
    public static final String TAB_PERFORMANCE = "Performance";
    public static final int REQUEST_MICROPHONE_PERMISSION = 73;

    private static final String[] TABS = {
            TAB_OVERVIEW, TAB_APPLICATIONS, TAB_DISPLAYS,
            TAB_DEVICES, TAB_FILES, TAB_PERFORMANCE
    };
    private final WorkDeviceAccess deviceAccess;
    @Nullable private WorkHostState.AttachmentIdentity microphoneRequest;

    private final WorkHostState state;
    private java.util.function.LongConsumer appOpener;
    private final Map<String, MaterialButton> tabButtons = new LinkedHashMap<>();
    private final LinearLayout webAuthnBanner;
    private final TextView webAuthnMessage;
    private final TextView webAuthnDetail;
    private final MaterialButton webAuthnApproveButton;
    private final MaterialButton webAuthnCancelButton;
    private final LinearLayout tabRow;
    private final HorizontalScrollView tabScroll;
    private final LinearLayout content;
    private final WorkOverviewView overviewView;
    private final LinearLayout appsPage = new LinearLayout(getContext());
    private final LinearLayout displaysPage = new LinearLayout(getContext());
    private final LinearLayout devicesPage = new LinearLayout(getContext());
    private final LinearLayout filesPage = new LinearLayout(getContext());
    private final LinearLayout performancePage = new LinearLayout(getContext());
    @Nullable private WorkFilePickerFragment filePicker;
    @Nullable private NativeWorkstation.FileEntrySummary pendingDownloadEntry;
    private long pendingDownloadShare;
    @Nullable private WorkHostState.AttachmentIdentity pendingDownloadIdentity;
    @Nullable private String uploadStatus;
    @Nullable private WorkHostState.AttachmentIdentity filePageOwner;
    private final MaterialButton fullDesktopButton;
    private final MaterialButton appsPresentationButton;
    private final TextView presentationHint;
    private final TextView microphoneHint;
    private boolean microphonePermissionDenied;
    /** Android's question for the microphone is in front, and its answer comes back to this view. */
    private boolean askingForPermission;

    private final EditText appSearch;
    private final LinearLayout appsList;
    private final TextView appsSummary;
    private final LinearLayout taskManagerList;
    private final MaterialButton refreshManage;
    private final LinearLayout terminalSection;

    private final LinearLayout displaysList;
    private final TextView externalDisplayView;
    private final MaterialButton externalDisplayButton;
    @Nullable private Presentation externalPresentation;

    private final Map<String, MaterialSwitch> peripheralSwitches = new LinkedHashMap<>();
    private final MaterialSwitch clipboardReadSwitch;
    private final MaterialSwitch clipboardWriteSwitch;
    private final MaterialSwitch notificationsSwitch;

    private final WorkHostState.Listener stateListener = new WorkHostState.Listener() {
        @Override public void onWorkStateChanged(@NonNull WorkHostState ignored) {
            retireStaleDownloadSelection();
            render();
        }

        @Override public void onWorkError(@NonNull String action, @NonNull NativeApiException error) {
            if (("clipboard upload".equals(action) || "file offer".equals(action)
                    || "upload".equals(action) || "download".equals(action)
                    || "files".equals(action) || "file transfer".equals(action))
                    && error.getMessage() != null) {
                uploadStatus = error.getMessage();
                runOnUi(WorkSubViews.this::render);
            }
        }
    };

    private void retireStaleDownloadSelection() {
        if (pendingDownloadIdentity != null
                && (!state.matchesAttachment(pendingDownloadIdentity) || !state.canReadFiles())) {
            pendingDownloadEntry = null;
            pendingDownloadShare = 0;
            pendingDownloadIdentity = null;
        }
    }

    private void clearPendingDownloadSelection() {
        pendingDownloadEntry = null;
        pendingDownloadShare = 0;
        pendingDownloadIdentity = null;
    }

    private String controlUnavailableMessage() {
        return getContext().getString(R.string.ws_err_control_unavailable);
    }

    private String clipboardUploadDeniedMessage() {
        if (!state.hasLiveControlAttachment()) return controlUnavailableMessage();
        return getContext().getString(!state.grants().canClipboardWrite()
                ? R.string.ws_err_clipboard_write_denied
                : R.string.ws_err_files_write_denied);
    }

    private String clipboardDownloadDeniedMessage() {
        if (!state.hasLiveControlAttachment()) return controlUnavailableMessage();
        return getContext().getString(!state.grants().canClipboardRead()
                ? R.string.ws_err_clipboard_read_denied
                : R.string.ws_err_files_read_denied);
    }

    private String filesReadDeniedMessage() {
        if (!state.hasLiveControlAttachment()) return controlUnavailableMessage();
        return getContext().getString(R.string.ws_files_read_denied);
    }

    private String filesWriteDeniedMessage() {
        if (!state.hasLiveControlAttachment()) return controlUnavailableMessage();
        return getContext().getString(R.string.ws_files_write_denied);
    }

    private String filesBrowseDeniedMessage() {
        if (!state.hasLiveControlAttachment()) return controlUnavailableMessage();
        return getContext().getString(R.string.ws_files_no_grant);
    }

    private String transferDeniedMessage(@NonNull WorkHostState.FileTransfer transfer) {
        boolean upload = WorkHostState.isUploadDirection(transfer.direction);
        if (!state.hasLiveControlAttachment()) return controlUnavailableMessage();
        if (transfer.clipboard) {
            if (upload) {
                return getContext().getString(!state.grants().canClipboardWrite()
                        ? R.string.ws_err_clipboard_write_denied
                        : R.string.ws_err_files_write_denied);
            }
            return getContext().getString(!state.grants().canClipboardRead()
                    ? R.string.ws_err_clipboard_read_denied
                    : R.string.ws_err_files_read_denied);
        }
        return getContext().getString(upload
                ? R.string.ws_files_write_denied : R.string.ws_files_read_denied);
    }

    private boolean canAcceptOffer(@NonNull WorkHostState.FileOffer offer) {
        if (offer.isWireBacked()) return state.canAcceptClipboardFiles();
        return WorkHostState.isUploadDirection(offer.direction)
                ? state.canWriteFiles() : state.canReadFiles();
    }

    private String offerDeniedMessage(@NonNull WorkHostState.FileOffer offer) {
        if (offer.isWireBacked()) return clipboardDownloadDeniedMessage();
        return WorkHostState.isUploadDirection(offer.direction)
                ? filesWriteDeniedMessage() : filesReadDeniedMessage();
    }

    private final WorkWebAuthnBridge.Listener webAuthnListener = ignored -> runOnUi(this::renderWebAuthnBanner);
    @Nullable private WorkWebAuthnBridge boundWebAuthnBridge;

    private static void runOnUi(Runnable work) {
        if (Looper.myLooper() == Looper.getMainLooper()) work.run();
        else new android.os.Handler(Looper.getMainLooper()).post(work);
    }

    private String selectedTab = TAB_OVERVIEW;
    private List<WorkHostState.Display> displayDraft = new ArrayList<>();
    private List<WorkHostState.Display> displaySource = new ArrayList<>();
    private long displayDraftRevision = -1;
    private int customCpu;
    private int customBandwidth;
    private int customFrameRate;
    private int customGpu;
    private boolean customInitialized;
    private boolean renderingDevices;
    private boolean listening;
    private boolean disposed;

    public WorkSubViews(@NonNull Context context, @NonNull WorkHostState state) {
        this(context, state, null);
    }

    public WorkSubViews(@NonNull Context context, @NonNull WorkHostState state,
                        @Nullable WorkWebAuthnBridge webAuthnBridge) {
        super(context);
        this.state = state;
        appOpener = state::launchApp;
        setOrientation(VERTICAL);
        setClipChildren(false);
        setClipToPadding(false);
        setSaveEnabled(false);
        setSaveFromParentEnabled(false);

        webAuthnBanner = WorkStyle.group(context);
        webAuthnBanner.setVisibility(GONE);
        LinearLayout webAuthnAsk = WorkStyle.block(context);
        webAuthnBanner.addView(webAuthnAsk);
        webAuthnMessage = WorkStyle.text(context, "");
        webAuthnMessage.setAccessibilityLiveRegion(View.ACCESSIBILITY_LIVE_REGION_ASSERTIVE);
        webAuthnAsk.addView(webAuthnMessage);
        webAuthnDetail = WorkStyle.supporting(context, "");
        webAuthnAsk.addView(webAuthnDetail);
        webAuthnApproveButton = WorkStyle.button(context,
                context.getString(R.string.ws_webauthn_use_key), true);
        webAuthnApproveButton.setOnClickListener(v -> {
            WorkWebAuthnBridge bridge = boundWebAuthnBridge;
            if (bridge != null) bridge.approve();
        });
        webAuthnCancelButton = WorkStyle.button(context,
                context.getString(R.string.ws_dialog_cancel), false);
        webAuthnCancelButton.setOnClickListener(v -> {
            WorkWebAuthnBridge bridge = boundWebAuthnBridge;
            if (bridge != null) bridge.cancel();
        });
        WorkStyle.add(webAuthnAsk, WorkStyle.buttons(context, webAuthnApproveButton, webAuthnCancelButton), R.dimen.nj_space_m);
        LayoutParams webAuthnParams = new LayoutParams(
                ViewGroup.LayoutParams.MATCH_PARENT, ViewGroup.LayoutParams.WRAP_CONTENT);
        webAuthnParams.bottomMargin = getResources().getDimensionPixelSize(R.dimen.nj_space_l);
        addView(webAuthnBanner, webAuthnParams);

        tabRow = WorkStyle.row(context);
        for (String tab : TABS) {
            MaterialButton button = WorkStyle.segment(context, tabLabel(context, tab));
            button.setId(View.generateViewId());
            button.setOnClickListener(v -> selectTab(tab));
            LinearLayout.LayoutParams params = new LinearLayout.LayoutParams(
                    ViewGroup.LayoutParams.WRAP_CONTENT, ViewGroup.LayoutParams.WRAP_CONTENT);
            params.setMarginEnd(getResources().getDimensionPixelSize(R.dimen.nj_space_xs));
            tabRow.addView(button, params);
            tabButtons.put(tab, button);
        }
        tabScroll = WorkStyle.strip(context, tabRow);
        addView(tabScroll);

        content = WorkStyle.column(context);
        WorkStyle.add(this, content, R.dimen.nj_space_xl);

        overviewView = new WorkOverviewView(context, state);
        content.addView(overviewView, new LayoutParams(
                ViewGroup.LayoutParams.MATCH_PARENT, ViewGroup.LayoutParams.WRAP_CONTENT));

        for (LinearLayout page : new LinearLayout[]{
                appsPage, displaysPage, devicesPage, filesPage, performancePage}) {
            page.setOrientation(VERTICAL);
            page.setClipChildren(false);
            page.setClipToPadding(false);
            page.setSaveEnabled(false);
            page.setSaveFromParentEnabled(false);
            content.addView(page, new LayoutParams(
                    ViewGroup.LayoutParams.MATCH_PARENT, ViewGroup.LayoutParams.WRAP_CONTENT));
        }

        // Applications page structure with a stable search field and lists.
        appsSummary = WorkStyle.sectionTitle(context,
                context.getString(R.string.ws_tab_applications));
        MaterialButton refreshApps = WorkStyle.link(context,
                context.getString(R.string.ws_apps_refresh));
        refreshApps.setOnClickListener(v -> state.refreshApps());
        WorkStyle.addSection(appsPage, WorkRow.heading(context, appsSummary, refreshApps));
        appSearch = new AppCompatEditText(context);
        appSearch.setHint(context.getString(R.string.ws_apps_search_hint));
        appSearch.setInputType(InputType.TYPE_CLASS_TEXT);
        appSearch.setSingleLine(true);
        appSearch.setSaveEnabled(false);
        WorkStyle.field(appSearch);
        appSearch.addTextChangedListener(new TextWatcher() {
            @Override public void beforeTextChanged(CharSequence s, int start, int count, int after) { }
            @Override public void onTextChanged(CharSequence s, int start, int before, int count) { }
            @Override public void afterTextChanged(Editable s) { renderAppsList(); }
        });
        WorkStyle.add(appsPage, appSearch, R.dimen.nj_space_xs);

        appsList = WorkStyle.column(context);
        WorkStyle.add(appsPage, appsList, R.dimen.work_heading_gap);

        refreshManage = WorkStyle.link(context,
                context.getString(R.string.ws_task_manager_refresh));
        refreshManage.setOnClickListener(v -> state.refreshManage());
        WorkStyle.addSection(appsPage, WorkRow.heading(context, WorkStyle.sectionTitle(context,
                context.getString(R.string.ws_task_manager_title)), refreshManage));
        taskManagerList = WorkStyle.column(context);
        WorkStyle.add(appsPage, taskManagerList, R.dimen.nj_space_xs);

        WorkStyle.addSection(appsPage, WorkRow.heading(context, WorkStyle.sectionTitle(context,
                context.getString(R.string.ws_terminal_title))));
        terminalSection = WorkStyle.group(context);
        WorkStyle.add(appsPage, terminalSection, R.dimen.nj_space_xs);

        // Displays page structure with a draft layout that only applies on request.
        MaterialButton refreshDisplays = WorkStyle.link(context,
                context.getString(R.string.ws_displays_refresh));
        refreshDisplays.setOnClickListener(v -> state.refreshDisplays());
        WorkStyle.addSection(displaysPage, WorkRow.heading(context, WorkStyle.sectionTitle(context,
                context.getString(R.string.ws_tab_displays)), refreshDisplays));
        displaysList = WorkStyle.column(context);
        WorkStyle.add(displaysPage, displaysList, R.dimen.nj_space_xs);
        MaterialButton matchClient = WorkStyle.button(context,
                context.getString(R.string.ws_displays_match_client), false);
        matchClient.setOnClickListener(v -> state.matchScreenOf(context, true));
        WorkStyle.add(displaysPage, WorkStyle.buttons(context, matchClient), R.dimen.nj_space_m);
        externalDisplayButton = WorkStyle.button(context,
                context.getString(R.string.ws_displays_map_external), false);
        externalDisplayButton.setOnClickListener(v -> mapToExternalDisplay());
        WorkRow external = new WorkRow(context, "", null).add(externalDisplayButton);
        externalDisplayView = external.addNote("");
        LinearLayout externals = WorkStyle.group(context);
        externals.addView(external);
        WorkStyle.add(displaysPage, externals, R.dimen.nj_space_xl);

        // Devices page structure with live grant gating.
        MaterialButton refreshDevices = WorkStyle.link(context,
                context.getString(R.string.ws_devices_refresh));
        refreshDevices.setOnClickListener(v -> state.refreshPeripherals());
        WorkStyle.addSection(devicesPage, WorkRow.heading(context, WorkStyle.sectionTitle(context,
                context.getString(R.string.ws_tab_devices)), refreshDevices));
        deviceAccess = new WorkDeviceAccess(devicesPage, state);
        LinearLayout peripherals = WorkStyle.group(context);
        TextView microphoneNote = null;
        for (String cls : WorkDeviceAccess.PERIPHERALS) {
            WorkRow row = switchRow(peripherals, peripheralLabel(context, cls));
            peripheralSwitches.put(cls, (MaterialSwitch) row.getTag());
            // What the microphone still needs stands with its switch.
            if ("microphone".equals(cls)) microphoneNote = row.addNote("");
        }
        microphoneHint = microphoneNote;
        WorkStyle.add(deviceAccess.controls, peripherals, R.dimen.work_heading_gap);
        WorkStyle.addSection(deviceAccess.controls, WorkRow.heading(context, WorkStyle.sectionTitle(context,
                context.getString(R.string.ws_devices_clipboard_notifications))));
        LinearLayout sharing = WorkStyle.group(context);
        clipboardReadSwitch = (MaterialSwitch) switchRow(sharing,
                context.getString(R.string.ws_devices_clipboard_read)).getTag();
        clipboardWriteSwitch = (MaterialSwitch) switchRow(sharing,
                context.getString(R.string.ws_devices_clipboard_write)).getTag();
        notificationsSwitch = (MaterialSwitch) switchRow(sharing,
                context.getString(R.string.ws_devices_notifications)).getTag();
        WorkStyle.add(deviceAccess.controls, sharing, R.dimen.nj_space_xs);

        // The files and performance pages are rebuilt on each render.

        // What the session shows stands with its other facts on the overview.
        fullDesktopButton = WorkStyle.trackSegment(context,
                context.getString(R.string.ws_presentation_full_desktop));
        fullDesktopButton.setId(View.generateViewId());
        fullDesktopButton.setOnClickListener(v -> switchToFullDesktop());
        appsPresentationButton = WorkStyle.trackSegment(context,
                context.getString(R.string.ws_presentation_apps));
        appsPresentationButton.setId(View.generateViewId());
        appsPresentationButton.setOnClickListener(v -> state.setPresentationKind(
                WorkHostState.PresentationKind.APPS));
        WorkRow presentation = new WorkRow(context, context.getString(R.string.pad_edit_show), null)
                .add(WorkStyle.track(context, fullDesktopButton, appsPresentationButton));
        presentationHint = presentation.addNote("");
        overviewView.setPresentationRow(presentation);

        bindWebAuthnBridge(webAuthnBridge != null ? webAuthnBridge : state.webAuthnBridge());
        reattachExistingPicker();
        listen();
        render();
    }

    private final WorkFilePickerFragment.Listener pickerListener =
            new WorkFilePickerFragment.Listener() {
                @Override public long accessRevision(@NonNull WorkFilePickerFragment.PendingOperation.Kind kind) {
                    switch (kind) {
                        case UPLOAD: return state.fileAccessRevision(true, false);
                        case DOWNLOAD: return state.fileAccessRevision(false, false);
                        case CLIPBOARD_UPLOAD: return state.fileAccessRevision(true, true);
                        case CLIPBOARD_DOWNLOAD: return state.fileAccessRevision(false, true);
                        default: throw new IllegalArgumentException("Unknown file selection");
                    }
                }

                @Override
                public void onUploadPicked(@Nullable Uri uri) {
                    WorkSubViews.this.onUploadPicked(uri);
                }

                @Override
                public void onDownloadCreated(@Nullable Uri uri) {
                    WorkSubViews.this.onDownloadCreated(uri);
                }

                @Override
                public void onOperationResult(
                        @NonNull WorkFilePickerFragment.PendingOperation operation,
                        @Nullable Uri uri) {
                    WorkSubViews.this.onPickerOperationResult(operation, uri);
                }
            };

    private void reattachExistingPicker() {
        Context context = getContext();
        if (!(context instanceof Activity)) return;
        WorkFilePickerFragment existing = WorkFilePickerFragment.find((Activity) context);
        if (existing != null) {
            filePicker = existing;
            existing.setListener(pickerListener);
        }
    }

    @Nullable
    private WorkFilePickerFragment pickerFragment() {
        Context context = getContext();
        if (!(context instanceof Activity)) return null;
        WorkFilePickerFragment fragment = WorkFilePickerFragment.ensure((Activity) context);
        if (fragment == null) return null;
        filePicker = fragment;
        fragment.setListener(pickerListener);
        return fragment;
    }

    private void switchToFullDesktop() {
        if (!state.hasAttachment() || !state.supportsDesktopPresentation()
                || !state.grants().control) {
            return;
        }
        WorkHostState.AttachmentIdentity dialogIdentity = state.currentAttachmentIdentity();
        if (dialogIdentity == null) return;
        if (state.isSharing() && state.audienceCount() > 0) {
            Set<String> audienceSnapshot = state.captureViewerAudienceSnapshot();
            WorkLifecycleDialogs.confirmViewerSharing(getContext(), audienceSnapshot.size(),
                    () -> state.switchToFullDesktopDisconnectingViewers(
                            audienceSnapshot, dialogIdentity));
            return;
        }
        state.setPresentationKind(WorkHostState.PresentationKind.FULL_DESKTOP);
    }

    private void onPickerOperationResult(@NonNull WorkFilePickerFragment.PendingOperation op,
                                         @Nullable Uri uri) {
        if (disposed) return;
        if (uri == null) {
            if (op.kind == WorkFilePickerFragment.PendingOperation.Kind.DOWNLOAD) {
                clearPendingDownloadSelection();
            }
            return;
        }
        if (!WorkFileStore.isAuthorizedSafUri(uri)) {
            clearPendingDownloadSelection();
            uploadStatus = getContext().getString(R.string.ws_err_file_uri_not_allowed);
            renderFilesPage();
            return;
        }
        if (!state.matchesAttachment(op.attachmentIdentity)) {
            clearPendingDownloadSelection();
            // Attachment ended or changed while the external picker was open: drop stale result.
            return;
        }
        if (op.accessRevision != pickerListener.accessRevision(op.kind)) {
            clearPendingDownloadSelection();
            if (!state.hasLiveControlAttachment()) {
                uploadStatus = getContext().getString(R.string.ws_err_control_unavailable);
            } else {
                uploadStatus = getContext().getString(R.string.ws_files_state_cancelled);
            }
            renderFilesPage();
            return;
        }
        switch (op.kind) {
            case UPLOAD:
                if (!state.canWriteFiles() || !writableShare(op.shareId)) {
                    uploadStatus = filesWriteDeniedMessage();
                    renderFilesPage();
                    return;
                }
                stageAndPrepareUpload(op.attachmentIdentity, op.shareId, op.parentEntryId, uri);
                break;
            case DOWNLOAD:
                completeSafDownload(op.attachmentIdentity, op.shareId, op.downloadEntry, uri);
                break;
            case CLIPBOARD_UPLOAD:
                if (!state.canSendClipboardFiles()) {
                    uploadStatus = clipboardUploadDeniedMessage();
                    renderFilesPage();
                    return;
                }
                stageAndSendClipboardUpload(op.attachmentIdentity, uri);
                break;
            case CLIPBOARD_DOWNLOAD:
                if (!state.canAcceptClipboardFiles()) {
                    uploadStatus = clipboardDownloadDeniedMessage();
                    renderFilesPage();
                    return;
                }
                if (op.clipboardOfferId != null) {
                    boolean accepted = state.acceptFileOffer(op.clipboardOfferId, true, uri);
                    if (!accepted && !disposed) {
                        String error = state.lastError();
                        uploadStatus = error == null || error.isEmpty()
                                ? clipboardDownloadDeniedMessage() : error;
                        renderFilesPage();
                    }
                }
                break;
        }
    }

    private void stageAndPrepareUpload(@NonNull WorkHostState.AttachmentIdentity identity,
                                       long shareId, @Nullable Long parentDirId,
                                       @NonNull Uri uri) {
        Context context = getContext();
        long selected = state.fileAccessRevision(true, false);
        WorkFileStore.stageUpload(context, uri, WorkFileStore.ioExecutor(),
                WorkSubViews::runOnUi, new WorkFileStore.UploadCallback() {
                    @Override public void onStaged(@NonNull WorkFileStore.StagedUpload upload) {
                        if (disposed || !state.matchesAttachment(identity)) {
                            WorkFileStore.deleteQuietly(new java.io.File(upload.path));
                            return;
                        }
                        if (!state.canWriteFiles() || !writableShare(shareId)
                                || selected != state.fileAccessRevision(true, false)) {
                            WorkFileStore.deleteQuietly(new java.io.File(upload.path));
                            if (!disposed) {
                                uploadStatus = state.canWriteFiles()
                                        ? context.getString(R.string.ws_files_state_cancelled)
                                        : filesWriteDeniedMessage();
                                renderFilesPage();
                            }
                            return;
                        }
                        uploadStatus = getContext().getString(R.string.ws_files_preparing,
                                upload.name);
                        renderFilesPage();
                        state.prepareUpload(shareId, parentDirId, upload.name, upload.size,
                                upload.sha256, upload.path, identity);
                    }

                    @Override public void onFailed(@NonNull String message) {
                        if (disposed || !state.matchesAttachment(identity)) return;
                        uploadStatus = state.canWriteFiles() ? message
                                : filesWriteDeniedMessage();
                        renderFilesPage();
                    }
                });
    }

    private void stageAndSendClipboardUpload(@NonNull WorkHostState.AttachmentIdentity identity,
                                             @NonNull Uri uri) {
        Context context = getContext();
        long selected = state.fileAccessRevision(true, true);
        WorkFileStore.stageUpload(context, uri, WorkFileStore.ioExecutor(),
                WorkSubViews::runOnUi, new WorkFileStore.UploadCallback() {
                    @Override public void onStaged(@NonNull WorkFileStore.StagedUpload upload) {
                        if (disposed || !state.matchesAttachment(identity)) {
                            WorkFileStore.deleteQuietly(new java.io.File(upload.path));
                            return;
                        }
                        if (!state.canSendClipboardFiles()
                                || selected != state.fileAccessRevision(true, true)) {
                            WorkFileStore.deleteQuietly(new java.io.File(upload.path));
                            if (!disposed) {
                                uploadStatus = state.canSendClipboardFiles()
                                        ? context.getString(R.string.ws_files_state_cancelled)
                                        : clipboardUploadDeniedMessage();
                                renderFilesPage();
                            }
                            return;
                        }
                        uploadStatus = getContext().getString(R.string.ws_files_preparing,
                                upload.name);
                        renderFilesPage();
                        boolean started = state.sendClipboardFile(upload.name, upload.size,
                                upload.sha256, upload.path, identity);
                        if (!started && !disposed) {
                            String error = state.lastError();
                            uploadStatus = error == null || error.isEmpty()
                                    ? getContext().getString(
                                            R.string.ws_err_clipboard_file_failed)
                                    : error;
                            renderFilesPage();
                        }
                    }

                    @Override public void onFailed(@NonNull String message) {
                        if (disposed || !state.matchesAttachment(identity)) return;
                        uploadStatus = state.canSendClipboardFiles() ? message
                                : clipboardUploadDeniedMessage();
                        renderFilesPage();
                    }
                });
    }

    private void completeSafDownload(@NonNull WorkHostState.AttachmentIdentity identity,
                                     long shareId,
                                     @Nullable NativeWorkstation.FileEntrySummary carriedEntry,
                                     @NonNull Uri uri) {
        NativeWorkstation.FileEntrySummary entry = carriedEntry;
        if (entry == null && pendingDownloadEntry != null && pendingDownloadShare == shareId) {
            entry = pendingDownloadEntry;
        }
        clearPendingDownloadSelection();
        if (entry == null || !state.matchesAttachment(identity)) return;
        if (!state.canReadFiles()) {
            uploadStatus = filesReadDeniedMessage();
            renderFilesPage();
            return;
        }
        state.downloadEntry(shareId, entry, uri, identity);
    }

    private void onUploadPicked(@Nullable Uri uri) {
        if (uri == null) return;
        WorkHostState.AttachmentIdentity identity = state.currentAttachmentIdentity();
        Long share = state.currentShareId();
        if (identity == null || share == null) return;
        if (!state.canWriteFiles() || !writableShare(share)) {
            uploadStatus = filesWriteDeniedMessage();
            renderFilesPage();
            return;
        }
        Long parent = state.browseTrail().isEmpty() ? null
                : state.browseTrail().get(state.browseTrail().size() - 1).directoryEntryId;
        stageAndPrepareUpload(identity, share, parent, uri);
    }

    private void onDownloadCreated(@Nullable Uri uri) {
        NativeWorkstation.FileEntrySummary entry = pendingDownloadEntry;
        long share = pendingDownloadShare;
        WorkHostState.AttachmentIdentity identity = pendingDownloadIdentity;
        clearPendingDownloadSelection();
        if (uri == null || entry == null) return;
        if (identity != null && !state.matchesAttachment(identity)) return;
        if (!state.canReadFiles()) {
            uploadStatus = filesReadDeniedMessage();
            renderFilesPage();
            return;
        }
        state.downloadEntry(share, entry, uri, identity);
    }

    /** Test/preview entry point mirroring the SAF upload picker callback. */
    void pickUpload(@Nullable Uri uri) {
        onUploadPicked(uri);
    }

    /** Selects the security-key bridge whose RP ID confirmation banner this view shows. */
    public void setWebAuthnBridge(@Nullable WorkWebAuthnBridge bridge) {
        bindWebAuthnBridge(bridge);
        renderWebAuthnBanner();
    }

    private void bindWebAuthnBridge(@Nullable WorkWebAuthnBridge bridge) {
        if (boundWebAuthnBridge == bridge) return;
        if (boundWebAuthnBridge != null) {
            boundWebAuthnBridge.removeListener(webAuthnListener);
        }
        boundWebAuthnBridge = bridge;
        if (boundWebAuthnBridge != null && listening) {
            boundWebAuthnBridge.addListener(webAuthnListener);
        }
    }

    private void renderWebAuthnBanner() {
        Context context = getContext();
        WorkWebAuthnBridge bridge = boundWebAuthnBridge;
        WorkWebAuthnBridge.Prompt prompt = bridge == null ? null : bridge.prompt();
        if (prompt == null) {
            webAuthnBanner.setVisibility(GONE);
            return;
        }
        String pcLabel = WorkWebAuthnBridge.DEFAULT_PC_NAME.equals(prompt.pcName)
                ? context.getString(R.string.ws_webauthn_default_pc_name)
                : prompt.pcName;
        webAuthnMessage.setText(context.getString(
                R.string.ws_webauthn_prompt_message, pcLabel, prompt.rpId));
        webAuthnDetail.setText(context.getString(prompt.awaitingApproval
                ? R.string.ws_webauthn_detail_confirm
                : R.string.ws_webauthn_detail_in_flight));
        webAuthnApproveButton.setVisibility(prompt.awaitingApproval ? VISIBLE : GONE);
        webAuthnCancelButton.setVisibility(VISIBLE);
        webAuthnBanner.setVisibility(VISIBLE);
    }

    private void listen() {
        if (listening || disposed) return;
        state.addListener(stateListener);
        bindWebAuthnBridge(boundWebAuthnBridge != null
                ? boundWebAuthnBridge : state.webAuthnBridge());
        if (boundWebAuthnBridge != null) {
            boundWebAuthnBridge.addListener(webAuthnListener);
        }
        listening = true;
    }

    private void unlisten() {
        if (!listening) return;
        state.removeListener(stateListener);
        if (boundWebAuthnBridge != null) {
            boundWebAuthnBridge.removeListener(webAuthnListener);
        }
        listening = false;
    }

    @Override
    protected void onAttachedToWindow() {
        super.onAttachedToWindow();
        reattachExistingPicker();
        listen();
        if (!disposed) render();
    }

    @Override
    protected void onDetachedFromWindow() {
        unlisten();
        super.onDetachedFromWindow();
    }

    @Override
    public void onWindowFocusChanged(boolean hasWindowFocus) {
        super.onWindowFocusChanged(hasWindowFocus);
        if (hasWindowFocus && !disposed) {
            renderDevicesPage();
        }
    }

    /** A switch at the end of its row, which holds it as its tag; the words say what it is for. */
    private WorkRow switchRow(LinearLayout group, String labelText) {
        MaterialSwitch toggle = new MaterialSwitch(getContext());
        toggle.setContentDescription(labelText);
        toggle.setSaveEnabled(false);
        toggle.setMinimumHeight(getResources().getDimensionPixelSize(R.dimen.touch_target));
        WorkRow row = new WorkRow(getContext(), labelText, null).add(toggle);
        row.name().setImportantForAccessibility(View.IMPORTANT_FOR_ACCESSIBILITY_NO);
        // The whole row switches, as rows in Settings do.
        row.setOnClickListener(v -> {
            if (toggle.isEnabled()) toggle.performClick();
        });
        row.setFocusable(false);
        row.setImportantForAccessibility(View.IMPORTANT_FOR_ACCESSIBILITY_NO);
        row.setTag(toggle);
        group.addView(row);
        return row;
    }

    private static String tabLabel(@NonNull Context context, @NonNull String tab) {
        switch (tab) {
            case TAB_OVERVIEW: return context.getString(R.string.ws_tab_overview);
            case TAB_APPLICATIONS: return context.getString(R.string.ws_tab_applications);
            case TAB_DISPLAYS: return context.getString(R.string.ws_tab_displays);
            case TAB_DEVICES: return context.getString(R.string.ws_tab_devices);
            case TAB_FILES: return context.getString(R.string.ws_tab_files);
            case TAB_PERFORMANCE: return context.getString(R.string.ws_tab_performance);
            default: return tab;
        }
    }

    private static String qualityModeLabel(@NonNull Context context,
                                           @NonNull WorkHostState.QualityMode mode) {
        switch (mode) {
            case TEXT_FULL_CHROMA: return context.getString(R.string.ws_quality_text_full_chroma);
            case DRAWING_3D: return context.getString(R.string.ws_quality_drawing_3d);
            case VIDEO: return context.getString(R.string.ws_quality_video);
            case CREATIVE_COLOR: return context.getString(R.string.ws_quality_creative_color);
            case LOSSLESS_DESKTOP: return context.getString(R.string.ws_quality_lossless_desktop);
            default: return mode.label;
        }
    }

    private static String resourceProfileLabel(@NonNull Context context,
                                               @NonNull WorkHostState.ResourceProfile profile) {
        switch (profile) {
            case BALANCED: return context.getString(R.string.ws_profile_balanced);
            case PROTECT_LOCAL_GAMING:
                return context.getString(R.string.ws_profile_protect_local_gaming);
            case WORKSTATION_PRIORITY:
                return context.getString(R.string.ws_profile_workstation_priority);
            case CUSTOM: return context.getString(R.string.ws_profile_custom);
            default: return profile.label;
        }
    }

    private static String peripheralLabel(@NonNull Context context, String cls) {
        switch (cls) {
            case "playback": return context.getString(R.string.ws_peripheral_playback);
            case "microphone": return context.getString(R.string.ws_peripheral_microphone);
            case "webcam": return context.getString(R.string.ws_peripheral_webcam);
            case "printer": return context.getString(R.string.ws_peripheral_printer);
            case "usb": return context.getString(R.string.ws_peripheral_usb);
            case "tablet": return context.getString(R.string.ws_peripheral_tablet);
            case "security_key": return context.getString(R.string.ws_peripheral_security_key);
            default: return cls;
        }
    }

    private static String localizedDirection(@NonNull Context context, @Nullable String direction) {
        if (direction == null) return context.getString(R.string.ws_files_direction_incoming);
        switch (direction.toLowerCase(Locale.ROOT)) {
            case "download": return context.getString(R.string.ws_files_direction_download);
            case "upload": return context.getString(R.string.ws_files_direction_upload);
            case "incoming": return context.getString(R.string.ws_files_direction_incoming);
            case "outgoing": return context.getString(R.string.ws_files_direction_outgoing);
            default: return direction;
        }
    }

    private static String localizedTransferState(@NonNull Context context, @Nullable String state) {
        if (state == null) return context.getString(R.string.ws_files_state_active);
        switch (state.toLowerCase(Locale.ROOT)) {
            case "negotiating": return context.getString(R.string.ws_files_state_negotiating);
            case "active": return context.getString(R.string.ws_files_state_active);
            case "uploading": return context.getString(R.string.ws_files_state_uploading);
            case "downloading": return context.getString(R.string.ws_files_state_downloading);
            case "finishing": return context.getString(R.string.ws_files_state_finishing);
            case "resumable": return context.getString(R.string.ws_files_state_resumable);
            case "done":
            case "completed": return context.getString(R.string.ws_files_state_done);
            case "failed": return context.getString(R.string.ws_files_state_failed);
            case "cancelled":
            case "canceled": return context.getString(R.string.ws_files_state_cancelled);
            default: return state;
        }
    }

    private static String localizedMountAccess(@NonNull Context context, @Nullable String access) {
        if (access == null) return context.getString(R.string.ws_files_read_only);
        switch (access.toLowerCase(Locale.ROOT)) {
            case "read":
            case "read_only":
            case "read-only":
                return context.getString(R.string.ws_files_read_only);
            case "write":
            case "read_write":
            case "read/write":
                return context.getString(R.string.ws_files_read_write);
            default:
                return access;
        }
    }

    /** Removes the state listener; call before discarding this view. */
    public void dispose() {
        disposed = true;
        deviceAccess.dismiss();
        microphoneRequest = null;
        unlisten();
        if (filePicker != null) {
            try {
                filePicker.setListener(null);
            } catch (RuntimeException ignored) {
            }
            filePicker = null;
        }
        if (boundWebAuthnBridge != null) {
            boundWebAuthnBridge.removeListener(webAuthnListener);
        }
        dismissExternalPresentation();
    }

    /** Selects one of the six Work tabs by its visible label. */
    public void selectTab(String label) {
        if (label == null || !tabButtons.containsKey(label)) return;
        selectedTab = label;
        render();
        MaterialButton tab = tabButtons.get(label);
        tab.post(() -> tabScroll.requestChildRectangleOnScreen(tabRow,
                new android.graphics.Rect(tab.getLeft(), tab.getTop(), tab.getRight(), tab.getBottom()), false));
    }

    public String selectedTab() {
        return selectedTab;
    }

    @Nullable
    public MaterialButton tabButton(String label) {
        return tabButtons.get(label);
    }

    /** Re-renders every tab from the current WorkHostState without contacting the host. */
    public void render() {
        Context context = getContext();
        for (Map.Entry<String, MaterialButton> entry : tabButtons.entrySet()) {
            entry.getValue().setSelected(entry.getKey().equals(selectedTab));
        }
        boolean overview = TAB_OVERVIEW.equals(selectedTab);
        overviewView.setVisibility(overview ? View.VISIBLE : View.GONE);
        appsPage.setVisibility(TAB_APPLICATIONS.equals(selectedTab) ? View.VISIBLE : View.GONE);
        displaysPage.setVisibility(TAB_DISPLAYS.equals(selectedTab) ? View.VISIBLE : View.GONE);
        devicesPage.setVisibility(TAB_DEVICES.equals(selectedTab) ? View.VISIBLE : View.GONE);
        filesPage.setVisibility(TAB_FILES.equals(selectedTab) ? View.VISIBLE : View.GONE);
        performancePage.setVisibility(TAB_PERFORMANCE.equals(selectedTab) ? View.VISIBLE : View.GONE);

        overviewView.render();
        renderAppsPage();
        renderDisplaysPage();
        renderDevicesPage();
        renderWebAuthnBanner();
        renderFilesPage();
        renderPerformancePage();
        requestLayout();
    }

    // ------------------------------------------------------------------
    // Applications
    // ------------------------------------------------------------------

    private void renderAppsPage() {
        Context context = getContext();
        boolean desktop = state.presentationKind() == WorkHostState.PresentationKind.FULL_DESKTOP;
        boolean canDesktop = state.supportsDesktopPresentation()
                && state.grants().control && state.hasAttachment();
        appsPresentationButton.setSelected(!desktop);
        fullDesktopButton.setSelected(desktop);
        fullDesktopButton.setEnabled(canDesktop);
        if (!state.supportsDesktopPresentation()) {
            presentationHint.setText(context.getString(R.string.ws_presentation_unavailable));
        } else if (!state.grants().control) {
            presentationHint.setText(context.getString(R.string.ws_presentation_controller_only));
        } else if (state.isSharing() && state.audienceCount() > 0) {
            int audience = state.audienceCount();
            presentationHint.setText(context.getResources().getQuantityString(
                    R.plurals.ws_presentation_viewers_hint, audience, audience));
        } else {
            presentationHint.setText(context.getString(R.string.ws_presentation_hint));
        }
        appsSummary.setText(context.getString(R.string.ws_apps_summary_count, state.appCount())
                + (state.supportsMultiApp()
                        ? " " + context.getString(R.string.ws_apps_multi_app_suffix).trim() : ""));
        renderAppsList();
        renderTaskManager();
        renderTerminal();
    }

    /** Who starts a program of the list, or shows it if it runs. Alone, the PC refuses the second start. */
    public void setAppOpener(@NonNull java.util.function.LongConsumer opener) {
        appOpener = opener;
    }

    private void renderAppsList() {
        WorkStyle.keepFocus(appsList, this::buildAppsList);
    }

    private void buildAppsList() {
        Context context = getContext();
        appsList.removeAllViews();
        String query = appSearch.getText() == null ? "" : appSearch.getText().toString().trim().toLowerCase(Locale.ROOT);
        List<WorkHostState.App> ordered = new ArrayList<>();
        for (WorkHostState.App app : state.apps()) {
            if (state.isPinned(app.appId)) ordered.add(0, app);
            else ordered.add(app);
        }
        int shown = 0;
        LinearLayout group = WorkStyle.group(context);
        for (WorkHostState.App app : ordered) {
            String appLabel = context.getString(R.string.ws_apps_item_id, app.appId);
            String stateLabel = localizedAppState(context, app.state);
            String presLabel = app.presentation == null ? ""
                    : context.getString(R.string.ws_apps_item_presentation, app.presentation);
            String haystack = (appLabel + " app " + app.appId + " " + app.state + " " + stateLabel
                    + (app.presentation == null ? ""
                            : " " + presLabel + " presentation " + app.presentation))
                    .toLowerCase(Locale.ROOT);
            if (!query.isEmpty() && !haystack.contains(query)) continue;
            shown++;
            boolean pinned = state.isPinned(app.appId);
            String fact = stateLabel + (app.presentation == null ? "" : " · " + presLabel)
                    + (pinned ? " · " + context.getString(R.string.ws_apps_pinned) : "");
            WorkRow row = new WorkRow(context, appLabel, fact);
            MaterialButton launch = WorkStyle.button(context,
                    context.getString(R.string.ws_apps_launch), false);
            launch.setContentDescription(context.getString(R.string.library_item_description,
                    launch.getText(), appLabel));
            launch.setOnClickListener(v -> appOpener.accept(app.appId));
            row.add(launch);
            final long targetPresentation = app.presentation != null && app.presentation == 1L ? 2L : 1L;
            row.add(WorkStyle.more(context, appLabel, sheet -> {
                WorkStyle.sheetAction(sheet, context.getString(pinned
                        ? R.string.ws_apps_unpin : R.string.ws_apps_pin), false, () -> {
                    state.togglePinned(app.appId);
                    renderAppsList();
                });
                if (WorkFreeformLauncher.isSupported(context)) {
                    WorkStyle.sheetAction(sheet, context.getString(R.string.ws_apps_open_in_window), false, () -> {
                        if (!WorkFreeformLauncher.launch(context, app.appId, null)) {
                            appOpener.accept(app.appId);
                        }
                    });
                }
                WorkStyle.sheetAction(sheet, context.getString(R.string.ws_apps_transfer), false,
                        () -> WorkLifecycleDialogs.confirmTransfer(context, app.appId, targetPresentation,
                                () -> state.transferApp(app.appId, targetPresentation)));
                WorkStyle.sheetAction(sheet, context.getString(R.string.ws_apps_close_window), true,
                        () -> state.closeAppWindow(app.appId));
            }));
            group.addView(row);
        }
        if (shown > 0) appsList.addView(group);
        if (state.apps().isEmpty()) {
            appsList.addView(WorkStyle.supporting(context,
                    context.getString(R.string.ws_apps_none_loaded)));
        } else if (shown == 0) {
            appsList.addView(WorkStyle.supporting(context,
                    context.getString(R.string.ws_apps_no_match)));
        }
    }

    private void renderTaskManager() {
        WorkStyle.keepFocus(taskManagerList, refreshManage, this::buildTaskManager);
    }

    private void buildTaskManager() {
        Context context = getContext();
        taskManagerList.removeAllViews();
        if (state.processes().isEmpty()) {
            taskManagerList.addView(WorkStyle.supporting(context,
                    context.getString(R.string.ws_task_manager_empty)));
            return;
        }
        LinearLayout group = WorkStyle.group(context);
        for (WorkHostState.Process process : state.processes()) {
            String said = context.getString(R.string.ws_task_manager_process_row,
                    process.pid, process.createdUnixMs, process.kind);
            MaterialButton terminate = WorkStyle.actsOn(WorkStyle.danger(context,
                    context.getString(R.string.ws_task_manager_end_process)), "end:" + process.pid + ":" + process.createdUnixMs);
            terminate.setContentDescription(context.getString(R.string.library_item_description,
                    terminate.getText(), said));
            terminate.setOnClickListener(v ->
                    state.terminateProcess(process.pid, process.createdUnixMs));
            WorkRow row = new WorkRow(context, "", null).add(terminate);
            row.addNote(said);
            group.addView(row);
        }
        taskManagerList.addView(group);
    }

    private void renderTerminal() {
        Context context = getContext();
        terminalSection.removeAllViews();
        WorkRow row = new WorkRow(context, "", null);
        terminalSection.addView(row);
        if (!state.grants().terminal) {
            row.addNote(context.getString(R.string.ws_terminal_grant_required));
            return;
        }
        if (state.terminal() != null) {
            row.addNote(context.getString(R.string.ws_terminal_running,
                    state.terminal().appId, state.terminal().sinceUnixMs));
        }
        MaterialButton open = WorkStyle.button(context,
                context.getString(R.string.ws_terminal_open), false);
        open.setOnClickListener(v -> state.openTerminal());
        row.add(open);
    }

    // ------------------------------------------------------------------
    // Displays
    // ------------------------------------------------------------------

    private void renderDisplaysPage() {
        if (displayDraftRevision != state.displaysRevision()
                || !sameDisplays(displaySource, state.displays())) {
            displaySource = new ArrayList<>(state.displays());
            displayDraft = new ArrayList<>(state.displays());
            displayDraftRevision = state.displaysRevision();
        }
        renderDisplaysList();
        renderExternalDisplay();
    }

    private static boolean sameDisplays(List<WorkHostState.Display> a,
                                        List<WorkHostState.Display> b) {
        if (a.size() != b.size()) return false;
        for (int i = 0; i < a.size(); i++) {
            WorkHostState.Display x = a.get(i);
            WorkHostState.Display y = b.get(i);
            if (x.id != y.id || x.x != y.x || x.y != y.y || x.width != y.width
                    || x.height != y.height || x.scalePct != y.scalePct
                    || !x.orientation.equals(y.orientation) || x.primary != y.primary) return false;
        }
        return true;
    }

    private void renderDisplaysList() {
        WorkStyle.keepFocus(displaysList, this::buildDisplaysList);
    }

    private void buildDisplaysList() {
        Context context = getContext();
        displaysList.removeAllViews();
        if (displayDraft.isEmpty()) {
            displaysList.addView(WorkStyle.supporting(context,
                    context.getString(R.string.ws_displays_none_loaded)));
            return;
        }
        LinearLayout group = WorkStyle.group(context);
        for (int i = 0; i < displayDraft.size(); i++) {
            final int index = i;
            WorkHostState.Display display = displayDraft.get(i);
            WorkRow row = new WorkRow(context, context.getString(
                    display.primary ? R.string.ws_displays_item_primary : R.string.ws_displays_item_title,
                    i + 1), context.getString(R.string.ws_displays_item_details,
                    display.width, display.height, display.x, display.y,
                    display.scalePct, localizedOrientation(context, display.orientation)));
            row.add(displayAction(R.string.ws_displays_scale_down, index,
                    current -> current.withScale(current.scalePct - 25)));
            row.add(displayAction(R.string.ws_displays_scale_up, index,
                    current -> current.withScale(current.scalePct + 25)));
            row.add(displayAction(R.string.ws_displays_rotate, index, WorkHostState.Display::rotated));
            group.addView(row);
        }
        displaysList.addView(group);
        MaterialButton apply = WorkStyle.button(context,
                context.getString(R.string.ws_displays_apply), true);
        apply.setOnClickListener(v -> state.applyDisplays(new ArrayList<>(displayDraft)));
        WorkStyle.add(displaysList, WorkStyle.buttons(context, apply), R.dimen.nj_space_l);
    }

    /** Changes one display of the draft, which only Apply sends to the PC. */
    private MaterialButton displayAction(int label, int index,
                                         java.util.function.UnaryOperator<WorkHostState.Display> change) {
        MaterialButton button = WorkStyle.button(getContext(), getContext().getString(label), false);
        button.setOnClickListener(v -> {
            displayDraft.set(index, change.apply(displayDraft.get(index)));
            renderDisplaysList();
        });
        return button;
    }

    private void renderExternalDisplay() {
        List<Display> externals = externalDisplays();
        Context context = getContext();
        if (externals.isEmpty()) {
            externalDisplayView.setText(context.getString(R.string.ws_displays_no_external));
            externalDisplayButton.setEnabled(false);
        } else {
            Display display = externals.get(0);
            DisplayMetrics metrics = new DisplayMetrics();
            display.getMetrics(metrics);
            externalDisplayView.setText(context.getString(R.string.ws_displays_external_format,
                    display.getName(), metrics.widthPixels, metrics.heightPixels));
            externalDisplayButton.setEnabled(true);
        }
    }

    private List<Display> externalDisplays() {
        List<Display> result = new ArrayList<>();
        DisplayManager manager = (DisplayManager) getContext().getSystemService(Context.DISPLAY_SERVICE);
        if (manager == null) return result;
        Display[] displays = manager.getDisplays(DisplayManager.DISPLAY_CATEGORY_PRESENTATION);
        for (Display display : displays) {
            if (display != null && display.getDisplayId() != Display.DEFAULT_DISPLAY) result.add(display);
        }
        return result;
    }

    public int externalDisplayCount() {
        return externalDisplays().size();
    }

    private void mapToExternalDisplay() {
        List<Display> externals = externalDisplays();
        if (externals.isEmpty()) return;
        dismissExternalPresentation();
        try {
            Presentation presentation = new Presentation(getContext(), externals.get(0));
            TextView text = new TextView(presentation.getContext());
            text.setText(getContext().getString(R.string.ws_displays_external_mapped));
            text.setGravity(Gravity.CENTER);
            presentation.setContentView(text);
            presentation.show();
            externalPresentation = presentation;
        } catch (RuntimeException ignored) {
            // Some contexts cannot host a Presentation (for example a non-visual wrapper).
        }
    }

    private void dismissExternalPresentation() {
        if (externalPresentation != null) {
            try {
                externalPresentation.dismiss();
            } catch (RuntimeException ignored) {
            }
            externalPresentation = null;
        }
    }

    // ------------------------------------------------------------------
    // Devices
    // ------------------------------------------------------------------

    private void renderDevicesPage() {
        Context context = getContext();
        renderingDevices = true;
        try {
            for (String cls : WorkDeviceAccess.PERIPHERALS) {
                MaterialSwitch toggle = peripheralSwitches.get(cls);
                if (toggle == null) continue;
                boolean granted = state.grants().hasPeripheral(cls);
                if ("security_key".equals(cls)) granted = granted && state.supportsSecurityKeys();
                if ("microphone".equals(cls)) granted = granted && state.supportsMicrophone();
                if ("tablet".equals(cls)) granted = granted && state.supportsPenInput();
                toggle.setOnCheckedChangeListener(null);
                toggle.setEnabled(granted);
                boolean checkedState = granted && state.isPeripheralClassEnabled(cls);
                if ("microphone".equals(cls) && !WorkMicrophoneCapture.hasPermission(getContext())) {
                    checkedState = false;
                }
                toggle.setChecked(checkedState);
                dimRow(toggle, granted);
                toggle.setOnCheckedChangeListener((button, checked) -> {
                    if (renderingDevices) return;
                    if ("microphone".equals(cls) && checked
                            && !WorkMicrophoneCapture.hasPermission(getContext())) {
                        microphonePermissionDenied = false;
                        renderingDevices = true;
                        try {
                            button.setChecked(false);
                        } finally {
                            renderingDevices = false;
                        }
                        Activity activity = findActivity(getContext());
                        if (activity != null) {
                            askingForPermission = true;
                            microphoneRequest = state.currentAttachmentIdentity();
                            ActivityCompat.requestPermissions(activity,
                                    new String[]{Manifest.permission.RECORD_AUDIO},
                                    REQUEST_MICROPHONE_PERMISSION);
                        } else {
                            microphonePermissionDenied = true;
                            microphoneHint.setAccessibilityLiveRegion(View.ACCESSIBILITY_LIVE_REGION_POLITE);
                            Toast.makeText(getContext(),
                                    getContext().getString(R.string.ws_microphone_permission),
                                    Toast.LENGTH_SHORT).show();
                        }
                        renderDevicesPage();
                        return;
                    }
                    if ("microphone".equals(cls)) {
                        microphonePermissionDenied = false;
                    }
                    if (checked && ("microphone".equals(cls) || "webcam".equals(cls)
                            || "usb".equals(cls) || "security_key".equals(cls))) {
                        askToShare(toggle, () -> state.setPeripheralClassEnabled(cls, true));
                    } else {
                        state.setPeripheralClassEnabled(cls, checked);
                    }
                });
            }
            if (!state.supportsMicrophone()) {
                microphonePermissionDenied = false;
                microphoneHint.setText(context.getString(R.string.ws_microphone_unavailable));
            } else if (state.grants().hasPeripheral("microphone")) {
                if (WorkMicrophoneCapture.hasPermission(getContext())) {
                    microphonePermissionDenied = false;
                    microphoneHint.setText(context.getString(R.string.ws_microphone_ready));
                } else {
                    microphoneHint.setText(context.getString(microphonePermissionDenied
                            ? R.string.mic_permission_denied
                            : R.string.ws_microphone_permission));
                }
            } else {
                microphonePermissionDenied = false;
                microphoneHint.setText(context.getString(R.string.ws_microphone_not_granted));
            }
            microphoneHint.setVisibility(View.VISIBLE);

            configureGrantSwitch(clipboardReadSwitch, state.grants().clipboardRead,
                    state.clipboardReadEnabled(), state::setClipboardReadEnabled);
            configureGrantSwitch(clipboardWriteSwitch, state.grants().clipboardWrite,
                    state.clipboardWriteEnabled(), state::setClipboardWriteEnabled);
            configureGrantSwitch(notificationsSwitch, state.grants().notifications,
                    state.notificationsEnabled(), state::setNotificationsEnabled);
            if (!state.supportsMicrophone() || !state.grants().hasPeripheral("microphone")) microphoneRequest = null;
            deviceAccess.render();
        } finally {
            renderingDevices = false;
        }
    }

    /** Whether the screen is only paused for a permission this view asked for. */
    public boolean isAskingForPermission() {
        return askingForPermission;
    }

    /** Handles runtime permission results for Work controls (microphone capture). */
    public boolean onRequestPermissionsResult(int requestCode, @Nullable String[] permissions,
                                              @Nullable int[] grantResults) {
        if (requestCode != REQUEST_MICROPHONE_PERMISSION || disposed) return false;
        askingForPermission = false;
        WorkHostState.AttachmentIdentity request = microphoneRequest;
        microphoneRequest = null;
        if (!state.matchesAttachment(request) || !state.hasLiveControlAttachment()) {
            renderDevicesPage();
            return true;
        }
        boolean granted = false;
        if (permissions != null && grantResults != null) {
            for (int i = 0; i < permissions.length && i < grantResults.length; i++) {
                if (Manifest.permission.RECORD_AUDIO.equals(permissions[i])) {
                    granted = grantResults[i] == PackageManager.PERMISSION_GRANTED;
                    break;
                }
            }
        }
        if (granted) {
            microphonePermissionDenied = false;
            if (state.supportsMicrophone() && state.grants().hasPeripheral("microphone")
                    && WorkMicrophoneCapture.hasPermission(getContext())) {
                state.setPeripheralClassEnabled("microphone", true);
            }
        } else {
            microphonePermissionDenied = true;
            if (state.grants().hasPeripheral("microphone")
                    && state.isPeripheralClassEnabled("microphone")) {
                state.setPeripheralClassEnabled("microphone", false);
            }
            Activity activity = findActivity(getContext());
            boolean permanentlyDenied = activity != null
                    && !ActivityCompat.shouldShowRequestPermissionRationale(
                            activity, Manifest.permission.RECORD_AUDIO);
            microphoneHint.setAccessibilityLiveRegion(View.ACCESSIBILITY_LIVE_REGION_POLITE);
            Toast.makeText(getContext(),
                    getContext().getString(permanentlyDenied
                            ? R.string.mic_permission_denied
                            : R.string.ws_microphone_permission),
                    Toast.LENGTH_SHORT).show();
        }
        renderDevicesPage();
        return true;
    }

    @Nullable
    private static Activity findActivity(@Nullable Context context) {
        Context current = context;
        while (current instanceof ContextWrapper) {
            if (current instanceof Activity) return (Activity) current;
            Context base = ((ContextWrapper) current).getBaseContext();
            if (base == current) break;
            current = base;
        }
        return null;
    }

    /** A row that can't be used now fades with its switch. */
    private static void dimRow(MaterialSwitch toggle, boolean usable) {
        for (android.view.ViewParent at = toggle.getParent(); at != null; at = at.getParent()) {
            if (at instanceof WorkRow) {
                ((WorkRow) at).name().setAlpha(usable ? 1f : 0.5f);
                return;
            }
        }
    }

    private void askToShare(MaterialSwitch toggle, Runnable allow) {
        renderingDevices = true;
        try {
            toggle.setChecked(false);
        } finally {
            renderingDevices = false;
        }
        deviceAccess.confirm(toggle, allow);
    }

    private void configureGrantSwitch(MaterialSwitch toggle, boolean granted, boolean checked,
                                      java.util.function.Consumer<Boolean> setter) {
        toggle.setOnCheckedChangeListener(null);
        toggle.setEnabled(granted);
        toggle.setChecked(granted && checked);
        dimRow(toggle, granted);
        toggle.setOnCheckedChangeListener((button, isChecked) -> {
            if (renderingDevices) return;
            if (isChecked && toggle != notificationsSwitch) {
                askToShare(toggle, () -> setter.accept(true));
            } else {
                setter.accept(isChecked);
            }
        });
    }

    public MaterialSwitch peripheralSwitch(String cls) {
        return peripheralSwitches.get(cls);
    }

    public LinearLayout webAuthnBanner() { return webAuthnBanner; }
    public TextView webAuthnMessage() { return webAuthnMessage; }
    public TextView webAuthnDetail() { return webAuthnDetail; }
    public MaterialButton webAuthnApproveButton() { return webAuthnApproveButton; }
    public MaterialButton webAuthnCancelButton() { return webAuthnCancelButton; }
    public MaterialSwitch clipboardReadSwitch() { return clipboardReadSwitch; }
    public MaterialSwitch clipboardWriteSwitch() { return clipboardWriteSwitch; }
    public MaterialSwitch notificationsSwitch() { return notificationsSwitch; }

    // ------------------------------------------------------------------
    // Files
    // ------------------------------------------------------------------

    private MaterialButton uploadButton(long shareId, @Nullable Long parent) {
        Context context = getContext();
        WorkHostState.AttachmentIdentity owner = state.currentAttachmentIdentity();
        MaterialButton upload = WorkStyle.button(context,
                context.getString(R.string.ws_files_upload), false);
        upload.setOnClickListener(v -> {
            if (owner == null || !state.matchesAttachment(owner)) return;
            if (!state.canWriteFiles() || !writableShare(shareId)) {
                uploadStatus = filesWriteDeniedMessage();
            } else {
                WorkFilePickerFragment picker = pickerFragment();
                if (picker != null) {
                    uploadStatus = null;
                    picker.pickUpload(owner, shareId, parent);
                    return;
                }
                uploadStatus = context.getString(R.string.ws_files_picker_unavailable);
            }
            renderFilesPage();
        });
        return upload;
    }

    private boolean writableShare(long shareId) {
        for (NativeWorkstation.ShareSummary share : state.shares()) {
            if (share.shareId == shareId) return !share.readOnly;
        }
        return false;
    }

    private void renderFilesPage() {
        WorkStyle.keepFocus(filesPage, this::buildFilesPage);
    }

    private void buildFilesPage() {
        Context context = getContext();
        WorkHostState.AttachmentIdentity owner = state.currentAttachmentIdentity();
        if (!java.util.Objects.equals(owner, filePageOwner)) {
            uploadStatus = null;
            filePageOwner = owner;
        }
        boolean liveControl = state.hasLiveControlAttachment();
        boolean canBrowse = state.canBrowseFiles();
        boolean canReadFiles = state.canReadFiles();
        boolean canWriteFiles = state.canWriteFiles();
        filesPage.removeAllViews();

        // Shared-folder browser (POST /workstation/files + RWBN kind 11 / kind 8).
        MaterialButton refreshShares = WorkStyle.link(context,
                context.getString(R.string.ws_files_refresh_shares));
        refreshShares.setEnabled(canBrowse);
        refreshShares.setOnClickListener(v -> state.refreshShares());
        WorkStyle.addSection(filesPage, WorkRow.heading(context, WorkStyle.sectionTitle(context,
                context.getString(R.string.ws_files_shared_folders)), refreshShares));

        if (!canBrowse) {
            filesPage.addView(WorkStyle.supporting(context, filesBrowseDeniedMessage()));
        } else if (state.shares().isEmpty()) {
            filesPage.addView(WorkStyle.supporting(context,
                    context.getString(R.string.ws_files_no_shares)));
        } else {
            LinearLayout shares = WorkStyle.group(context);
            for (NativeWorkstation.ShareSummary share : state.shares()) {
                boolean uploadOnly = !canReadFiles && canWriteFiles && !share.readOnly;
                int access = uploadOnly ? R.string.ws_files_direction_upload
                        : share.readOnly || !canWriteFiles
                        ? R.string.ws_files_read_only : R.string.ws_files_read_write;
                WorkRow row = new WorkRow(context, share.name, context.getString(access));
                if (uploadOnly) {
                    // A write-only grant permits an explicit root upload without a listing.
                    row.add(uploadButton(share.shareId, null));
                } else {
                    MaterialButton open = WorkStyle.button(context,
                            context.getString(R.string.ws_files_open), false);
                    open.setContentDescription(context.getString(R.string.library_item_description,
                            open.getText(), share.name));
                    open.setEnabled(liveControl && canReadFiles);
                    open.setOnClickListener(v -> state.openShare(share));
                    row.add(open);
                }
                shares.addView(row);
            }
            WorkStyle.add(filesPage, shares, R.dimen.nj_space_xs);
        }

        if (canReadFiles && state.currentShareId() != null) {
            StringBuilder trail = new StringBuilder();
            List<WorkHostState.BrowseCrumb> crumbs = state.browseTrail();
            for (int i = 0; i < crumbs.size(); i++) {
                if (i > 0) trail.append(" / ");
                trail.append(crumbs.get(i).name);
            }
            MaterialButton up = WorkStyle.link(context, context.getString(R.string.ws_files_up));
            up.setEnabled(canReadFiles && state.browseTrail().size() > 1);
            up.setOnClickListener(v -> state.navigateUp());
            MaterialButton refreshFolder = WorkStyle.link(context,
                    context.getString(R.string.ws_files_refresh_folder));
            refreshFolder.setOnClickListener(v -> state.refreshDirectory());
            WorkStyle.addSection(filesPage, WorkRow.heading(context,
                    WorkStyle.sectionTitle(context, trail.toString()), up, refreshFolder));
            if (state.directoryEntries().isEmpty()) {
                // A page can be empty before the last one: the PC leaves out links and the like.
                if (state.nextDirectoryCursor() == null) {
                    filesPage.addView(WorkStyle.supporting(context,
                            context.getString(R.string.ws_files_empty)));
                }
            } else {
                LinearLayout entries = WorkStyle.group(context);
                for (NativeWorkstation.FileEntrySummary entry : state.directoryEntries()) {
                    String label = entry.isDir
                            ? context.getString(R.string.ws_files_entry_folder, entry.name)
                            : context.getString(R.string.ws_files_entry_bytes, entry.name,
                                    entry.size);
                    WorkRow row = new WorkRow(context, label, null);
                    if (entry.isDir) {
                        MaterialButton open = WorkStyle.button(context,
                                context.getString(R.string.ws_files_open), false);
                        open.setContentDescription(context.getString(R.string.library_item_description,
                                open.getText(), entry.name));
                        open.setEnabled(liveControl && canReadFiles);
                        open.setOnClickListener(v -> state.openDirectory(entry));
                        row.add(open);
                    } else {
                        boolean canDownload = state.supportsFilesDownload()
                                && canReadFiles;
                        MaterialButton download = WorkStyle.button(context,
                                context.getString(R.string.ws_files_download), false);
                        download.setContentDescription(context.getString(R.string.library_item_description,
                                download.getText(), entry.name));
                        download.setEnabled(canDownload);
                        download.setOnClickListener(v -> {
                            if (!state.canReadFiles()) {
                                uploadStatus = filesReadDeniedMessage();
                                renderFilesPage();
                                return;
                            }
                            WorkHostState.AttachmentIdentity identity =
                                    state.currentAttachmentIdentity();
                            long shareId = state.currentShareId() == null
                                    ? 0 : state.currentShareId();
                            if (identity == null || shareId == 0) return;
                            pendingDownloadEntry = entry;
                            pendingDownloadShare = shareId;
                            pendingDownloadIdentity = identity;
                            WorkFilePickerFragment picker = pickerFragment();
                            if (picker != null) {
                                picker.pickDownload(identity, shareId, entry, entry.name);
                            } else {
                                uploadStatus = context.getString(
                                        R.string.ws_files_picker_unavailable);
                                renderFilesPage();
                            }
                        });
                        row.add(download);
                        if (!state.supportsFilesDownload()) {
                            row.addNote(context.getString(R.string.ws_files_no_downloads));
                        }
                    }
                    entries.addView(row);
                }
                WorkStyle.add(filesPage, entries, R.dimen.nj_space_xs);
            }
            if (state.nextDirectoryCursor() != null) {
                MaterialButton more = WorkStyle.button(context,
                        context.getString(R.string.ws_files_load_more), false);
                more.setOnClickListener(v -> state.loadMoreDirectoryEntries());
                WorkStyle.add(filesPage, WorkStyle.buttons(context, more), R.dimen.nj_space_m);
            }
            if (!state.currentShareReadOnly() && canWriteFiles) {
                Long parent = crumbs.isEmpty() ? null : crumbs.get(crumbs.size() - 1).directoryEntryId;
                WorkStyle.add(filesPage,
                        WorkStyle.buttons(context, uploadButton(state.currentShareId(), parent)), R.dimen.nj_space_m);
            } else if (!state.currentShareReadOnly()) {
                WorkStyle.add(filesPage, WorkStyle.supporting(context, filesWriteDeniedMessage()), R.dimen.nj_space_m);
            } else {
                WorkStyle.add(filesPage, WorkStyle.supporting(context,
                        context.getString(R.string.ws_files_read_only_hint)), R.dimen.nj_space_m);
            }
        }
        if (uploadStatus != null && !uploadStatus.isEmpty()) {
            TextView notice = WorkStyle.supporting(context, uploadStatus);
            notice.setAccessibilityLiveRegion(View.ACCESSIBILITY_LIVE_REGION_POLITE);
            WorkStyle.add(filesPage, notice, R.dimen.nj_space_m);
        }

        WorkRow offersHeading = WorkRow.heading(context, WorkStyle.sectionTitle(context,
                context.getString(R.string.ws_files_offers_title)));
        WorkStyle.addSection(filesPage, offersHeading);
        if (state.hasAttachment()) {
            boolean canClipUpload = state.canSendClipboardFiles();
            MaterialButton clipUpload = WorkStyle.button(context,
                    context.getString(R.string.ws_files_clipboard_upload), false);
            clipUpload.setEnabled(canClipUpload);
            clipUpload.setOnClickListener(v -> {
                if (!state.canSendClipboardFiles()) {
                    uploadStatus = clipboardUploadDeniedMessage();
                    renderFilesPage();
                    return;
                }
                WorkHostState.AttachmentIdentity identity = state.currentAttachmentIdentity();
                if (identity == null) return;
                WorkFilePickerFragment picker = pickerFragment();
                if (picker != null) {
                    picker.pickClipboardUpload(identity);
                } else {
                    uploadStatus = context.getString(R.string.ws_files_picker_unavailable);
                    renderFilesPage();
                }
            });
            offersHeading.add(clipUpload);
            if (!canClipUpload) {
                filesPage.addView(WorkStyle.supporting(context, clipboardUploadDeniedMessage()));
            }
        }
        if (state.fileOffers().isEmpty()) {
            filesPage.addView(WorkStyle.supporting(context,
                    context.getString(R.string.ws_files_no_offers)));
        } else {
            LinearLayout offers = WorkStyle.group(context);
            for (WorkHostState.FileOffer offer : state.fileOffers()) {
                WorkRow row = new WorkRow(context, offer.name,
                        localizedDirection(context, offer.direction)
                        + " · " + context.getString(R.string.ws_files_size_bytes,
                                offer.sizeBytes));
                if (offer.requiresConsent) {
                    row.addNote(context.getString(R.string.ws_files_consent_entry_only));
                }
                boolean canAcceptOffer = canAcceptOffer(offer);
                MaterialButton accept = WorkStyle.actsOn(WorkStyle.button(context,
                        context.getString(R.string.ws_files_accept), false), "accept:" + offer.id);
                accept.setEnabled(canAcceptOffer);
                accept.setOnClickListener(v -> {
                    if (!canAcceptOffer(offer)) {
                        uploadStatus = offerDeniedMessage(offer);
                        renderFilesPage();
                        return;
                    }
                    WorkLifecycleDialogs.confirmFileTransfer(context,
                            offer.name, false, () -> {
                                if (!canAcceptOffer(offer)) {
                                    uploadStatus = offerDeniedMessage(offer);
                                    renderFilesPage();
                                    return;
                                }
                                if (offer.isWireBacked()) {
                                    WorkHostState.AttachmentIdentity identity =
                                            state.currentAttachmentIdentity();
                                    if (identity == null || !canAcceptOffer(offer)) {
                                        uploadStatus = offerDeniedMessage(offer);
                                        renderFilesPage();
                                        return;
                                    }
                                    WorkFilePickerFragment picker = pickerFragment();
                                    if (picker != null) {
                                        picker.pickClipboardDownload(identity, offer.id,
                                                offer.name);
                                    } else {
                                        uploadStatus = context.getString(
                                                R.string.ws_files_picker_unavailable);
                                        renderFilesPage();
                                    }
                                } else {
                                    boolean accepted = state.acceptFileOffer(offer.id, true);
                                    if (!accepted && !disposed) {
                                        String error = state.lastError();
                                        uploadStatus = error == null || error.isEmpty()
                                                ? offerDeniedMessage(offer) : error;
                                        renderFilesPage();
                                    }
                                }
                            });
                });
                MaterialButton decline = WorkStyle.actsOn(WorkStyle.button(context,
                        context.getString(R.string.ws_files_decline), false), "decline:" + offer.id);
                decline.setOnClickListener(v -> state.declineFileOffer(offer));
                row.add(accept).add(decline);
                if (!canAcceptOffer) row.addNote(offerDeniedMessage(offer));
                offers.addView(row);
            }
            WorkStyle.add(filesPage, offers, R.dimen.nj_space_xs);
        }

        WorkStyle.addSection(filesPage, WorkRow.heading(context, WorkStyle.sectionTitle(context,
                context.getString(R.string.ws_files_mounts_title))));
        if (state.mounts().isEmpty()) {
            filesPage.addView(WorkStyle.supporting(context, context.getString(
                    state.shares().isEmpty()
                            ? R.string.ws_files_no_mounts
                            : R.string.ws_files_no_extra_mounts)));
        } else {
            LinearLayout mounts = WorkStyle.group(context);
            for (WorkHostState.MountSummary mount : state.mounts()) {
                WorkRow row = new WorkRow(context, mount.name, localizedMountAccess(context, mount.access));
                row.addNote(mount.path);
                mounts.addView(row);
            }
            WorkStyle.add(filesPage, mounts, R.dimen.nj_space_xs);
        }

        WorkStyle.addSection(filesPage, WorkRow.heading(context, WorkStyle.sectionTitle(context,
                context.getString(R.string.ws_files_transfers_title))));
        if (state.transfers().isEmpty()) {
            filesPage.addView(WorkStyle.supporting(context,
                    context.getString(R.string.ws_files_no_transfers)));
        } else {
            LinearLayout transfers = WorkStyle.group(context);
            for (WorkHostState.FileTransfer transfer : state.transfers()) {
                WorkRow row = new WorkRow(context, transfer.name,
                        localizedTransferState(context, transfer.state) + " · " + context.getString(
                                R.string.ws_files_transfer_progress,
                                transfer.bytesDone, transfer.totalBytes));
                if (transfer.isResumable() && !transfer.isCancelled()) {
                    boolean canResume = state.canResumeTransfer(transfer);
                    MaterialButton resume = WorkStyle.actsOn(WorkStyle.button(context,
                            context.getString(R.string.ws_files_resume), false), "resume:" + transfer.id);
                    resume.setEnabled(canResume);
                    resume.setOnClickListener(v -> {
                        if (!state.canResumeTransfer(transfer)) {
                            uploadStatus = transferDeniedMessage(transfer);
                            renderFilesPage();
                            return;
                        }
                        WorkLifecycleDialogs.confirmFileTransfer(context,
                                transfer.name, true, () -> {
                                    if (!state.canResumeTransfer(transfer)) {
                                        uploadStatus = transferDeniedMessage(transfer);
                                        renderFilesPage();
                                        return;
                                    }
                                    boolean resumed = state.resumeTransfer(transfer.id, true);
                                    if (!resumed && !disposed) {
                                        String error = state.lastError();
                                        uploadStatus = error == null || error.isEmpty()
                                                ? transferDeniedMessage(transfer) : error;
                                        renderFilesPage();
                                    }
                                });
                    });
                    row.add(resume);
                    if (!canResume) row.addNote(transferDeniedMessage(transfer));
                }
                if (transfer.canCancel()) {
                    MaterialButton cancel = WorkStyle.actsOn(WorkStyle.button(context,
                            context.getString(R.string.ws_dialog_cancel), false), "cancel:" + transfer.id);
                    cancel.setOnClickListener(v -> {
                        if (state.transfers().contains(transfer)) state.cancelTransfer(transfer.id);
                    });
                    row.add(cancel);
                }
                transfers.addView(row);
            }
            WorkStyle.add(filesPage, transfers, R.dimen.nj_space_xs);
        }
    }

    // ------------------------------------------------------------------
    // Performance
    // ------------------------------------------------------------------

    private void renderPerformancePage() {
        WorkStyle.keepFocus(performancePage, this::buildPerformancePage);
    }

    private void buildPerformancePage() {
        Context context = getContext();
        performancePage.removeAllViews();
        WorkHostState.VideoLimits active = state.pcVideoLimits();
        if (active != null) {
            WorkStyle.addSection(performancePage, WorkStyle.sectionTitle(context,
                    context.getString(R.string.ws_perf_resource_profile)));
            WorkStyle.add(performancePage, WorkStyle.supporting(context,
                    String.format(Locale.getDefault(), "PC · %s · ≤ %d fps · %.1f Mbps",
                            resourceProfileLabel(context, active.profile), active.fps,
                            active.bitrateKbps / 1000.0)), R.dimen.nj_space_s);
        }
        WorkStyle.add(performancePage, WorkStyle.supporting(context,
                context.getString(R.string.ws_perf_custom_hint)), R.dimen.nj_space_s);
        WorkStyle.addSection(performancePage, WorkStyle.sectionTitle(context,
                context.getString(R.string.ws_perf_image_quality)));
        List<View> qualities = new ArrayList<>();
        for (WorkHostState.QualityMode mode : WorkHostState.QualityMode.values()) {
            MaterialButton button = WorkStyle.segment(context, qualityModeLabel(context, mode));
            button.setSelected(mode == state.qualityMode());
            button.setOnClickListener(v -> state.setQualityMode(mode));
            qualities.add(button);
        }
        WorkStyle.add(performancePage, choices(qualities), R.dimen.nj_space_s);
        WorkStyle.add(performancePage, WorkStyle.supporting(context,
                context.getString(R.string.ws_perf_lossless_badge)), R.dimen.nj_space_s);

        WorkStyle.addSection(performancePage, WorkStyle.sectionTitle(context,
                context.getString(R.string.ws_perf_resource_profile)));
        List<View> profiles = new ArrayList<>();
        for (WorkHostState.ResourceProfile profile : WorkHostState.ResourceProfile.values()) {
            MaterialButton button = WorkStyle.segment(context, resourceProfileLabel(context, profile));
            button.setSelected(profile == state.resourceProfile());
            button.setOnClickListener(v -> state.setResourceProfile(profile));
            profiles.add(button);
        }
        WorkStyle.add(performancePage, choices(profiles), R.dimen.nj_space_s);

        if (state.resourceProfile() == WorkHostState.ResourceProfile.CUSTOM) {
            if (!customInitialized) {
                customCpu = state.customCpuLimitPercent();
                customBandwidth = state.customBandwidthLimitKbps();
                customFrameRate = state.customFrameRateLimitHz();
                customGpu = state.customGpuLimitPercent();
                customInitialized = true;
            }
            LinearLayout limits = WorkStyle.group(context);
            WorkStyle.add(performancePage, limits, R.dimen.work_heading_gap);
            addCustomSlider(limits, context.getString(R.string.ws_perf_cpu_limit),
                    5, 100, customCpu, percent -> percent + "%", value -> customCpu = value);
            addCustomSlider(limits, context.getString(R.string.ws_perf_bandwidth_limit),
                    1000, 100000, customBandwidth, speed -> com.limelight.ui.BitrateSlider.text(context, speed), value -> customBandwidth = value);
            addCustomSlider(limits, context.getString(R.string.ws_perf_framerate_limit),
                    15, 240, customFrameRate, rate -> rate + " fps", value -> customFrameRate = value);
            addCustomSlider(limits, context.getString(R.string.ws_perf_gpu_limit),
                    5, 100, customGpu, percent -> percent + "%", value -> customGpu = value);
            MaterialButton apply = WorkStyle.button(context,
                    context.getString(R.string.ws_perf_apply_custom), true);
            apply.setOnClickListener(v -> state.setCustomLimits(customCpu, customBandwidth,
                    customFrameRate, customGpu));
            WorkStyle.add(performancePage, WorkStyle.buttons(context, apply), R.dimen.nj_space_l);
        }

        WorkStyle.addSection(performancePage, WorkStyle.sectionTitle(context,
                context.getString(R.string.ws_perf_telemetry_title)));
        WorkHostState.Telemetry telemetry = state.telemetry();
        if (telemetry == null) {
            WorkStyle.add(performancePage, WorkStyle.supporting(context,
                    context.getString(R.string.ws_perf_telemetry_empty)), R.dimen.nj_space_xs);
        } else {
            String fps = String.format(Locale.getDefault(), "%.3f fps", telemetry.videoRateMillihz / 1000.0);
            TextView figures = WorkStyle.supporting(context, context.getString(
                    R.string.ws_perf_telemetry_row,
                    fps, telemetry.bitrateKbps / 1000.0, telemetry.sampleAgeMs));
            figures.setFontFeatureSettings("tnum");
            WorkStyle.add(performancePage, figures, R.dimen.nj_space_xs);
        }
    }

    private interface IntSetter {
        void set(int value);
    }

    /** Choices of which one is on, side by side and on as many lines as they need. */
    private View choices(List<View> segments) {
        return WorkStyle.buttons(getContext(), segments.toArray(new View[0]));
    }

    private void addCustomSlider(LinearLayout group, String label, int min, int max, int value,
                                 java.util.function.IntFunction<String> unit, IntSetter setter) {
        Context context = getContext();
        LinearLayout block = WorkStyle.block(context);
        TextView labelView = WorkStyle.text(context, context.getString(R.string.profiles_now_value, label, unit.apply(value)));
        labelView.setFontFeatureSettings("tnum");
        block.addView(labelView);
        StepSlider slider = new StepSlider(context);
        slider.setMax(max - min);
        slider.setPosition(value - min);
        slider.setContentDescription(label);
        slider.setPositionText(position -> unit.apply(min + position));
        slider.showValueAboveOnly();
        slider.setSaveEnabled(false);
        slider.setOnPositionChangeListener((bar, position) -> {
            int actual = min + position;
            setter.set(actual);
            labelView.setText(context.getString(R.string.profiles_now_value, label, unit.apply(actual)));
        });
        block.addView(slider);
        group.addView(block);
    }

    static String localizedAppState(@NonNull Context context, @Nullable String state) {
        if (state == null) return context.getString(R.string.ws_app_state_unknown);
        switch (state.toLowerCase(Locale.ROOT)) {
            case "running": return context.getString(R.string.ws_app_state_running);
            case "starting": return context.getString(R.string.ws_app_state_starting);
            case "preparing": return context.getString(R.string.ws_app_state_preparing);
            case "closed": return context.getString(R.string.ws_app_state_closed);
            case "stopped": return context.getString(R.string.ws_app_state_stopped);
            case "available": return context.getString(R.string.ws_app_state_available);
            case "ready": return context.getString(R.string.ws_app_state_ready);
            case "suspended": return context.getString(R.string.ws_app_state_suspended);
            case "uncertain": return context.getString(R.string.ws_app_state_uncertain);
            default: return context.getString(R.string.ws_app_state_unknown);
        }
    }

    static String localizedOrientation(@NonNull Context context, @Nullable String orientation) {
        if (orientation == null) return context.getString(R.string.ws_orientation_unknown);
        switch (orientation.toLowerCase(Locale.ROOT)) {
            case "landscape": return context.getString(R.string.ws_orientation_landscape);
            case "portrait": return context.getString(R.string.ws_orientation_portrait);
            case "landscape_flipped": return context.getString(R.string.ws_orientation_landscape_flipped);
            case "portrait_flipped": return context.getString(R.string.ws_orientation_portrait_flipped);
            default: return context.getString(R.string.ws_orientation_unknown);
        }
    }

    // ------------------------------------------------------------------
    // Accessors for tests and parent wiring
    // ------------------------------------------------------------------

    public WorkOverviewView overviewView() { return overviewView; }
    public LinearLayout appsPage() { return appsPage; }
    public LinearLayout displaysPage() { return displaysPage; }
    public LinearLayout devicesPage() { return devicesPage; }
    public LinearLayout filesPage() { return filesPage; }
    public LinearLayout performancePage() { return performancePage; }
    public EditText appSearch() { return appSearch; }
    public LinearLayout appsList() { return appsList; }
    public LinearLayout taskManagerList() { return taskManagerList; }
    public LinearLayout terminalSection() { return terminalSection; }
    public LinearLayout displaysList() { return displaysList; }
    public TextView externalDisplayView() { return externalDisplayView; }
    public MaterialButton externalDisplayButton() { return externalDisplayButton; }
    public List<WorkHostState.Display> displayDraft() { return displayDraft; }
    public LinearLayout tabRow() { return tabRow; }
}

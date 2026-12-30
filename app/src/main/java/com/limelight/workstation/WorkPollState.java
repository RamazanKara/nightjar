/** A Work transport snapshot can change without an event, for example when typing becomes available again. */
package com.limelight.workstation;

import java.util.List;
import java.util.Objects;

final class WorkPollState {
    private List<WorkSessionBridge.Surface> previous;
    private boolean negotiating, video, input, held, noWindow, fileRead, fileWrite;
    private int windows, shown;
    private String noPicture, typing;

    boolean changed(WorkSessionBridge bridge, List<WorkSessionBridge.Surface> surfaces) {
        boolean negotiating = bridge.isNegotiationInFlight();
        boolean video = bridge.isVideoLive();
        boolean input = bridge.isInputLive();
        boolean held = bridge.isInputHeldBack();
        boolean noWindow = bridge.isNoWindowOpen();
        boolean fileRead = bridge.isClipboardFilesReadLive();
        boolean fileWrite = bridge.isClipboardFilesWriteLive();
        int windows = bridge.openWindows();
        int shown = bridge.windowShown();
        String noPicture = bridge.noPicture();
        String typing = bridge.typingNote();
        boolean changed = !sameSurfaces(previous, surfaces) ||
                negotiating != this.negotiating || video != this.video || input != this.input ||
                held != this.held || noWindow != this.noWindow || fileRead != this.fileRead ||
                fileWrite != this.fileWrite || windows != this.windows || shown != this.shown ||
                !Objects.equals(noPicture, this.noPicture) || !Objects.equals(typing, this.typing);
        previous = surfaces;
        this.negotiating = negotiating;
        this.video = video;
        this.input = input;
        this.held = held;
        this.noWindow = noWindow;
        this.fileRead = fileRead;
        this.fileWrite = fileWrite;
        this.windows = windows;
        this.shown = shown;
        this.noPicture = noPicture;
        this.typing = typing;
        return changed;
    }

    private static boolean sameSurfaces(List<WorkSessionBridge.Surface> a, List<WorkSessionBridge.Surface> b) {
        if (a == null || a.size() != b.size()) return false;
        for (int i = 0; i < a.size(); i++) {
            WorkSessionBridge.Surface x = a.get(i), y = b.get(i);
            if (x != y && (x.surfaceId != y.surfaceId || x.incarnation != y.incarnation ||
                    x.width != y.width || x.height != y.height || x.kind != y.kind || x.appId != y.appId ||
                    x.displayId != y.displayId || x.focused != y.focused || x.presented != y.presented)) return false;
        }
        return true;
    }
}

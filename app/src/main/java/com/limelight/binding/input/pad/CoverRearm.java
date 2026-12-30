/** A revoked rear session waits for an explicit retry or a genuine posture cycle. */
package com.limelight.binding.input.pad;

final class CoverRearm {
    enum Status { UNKNOWN, ACTIVE, UNAVAILABLE, AVAILABLE }

    private boolean revoked, unavailable, recovered;

    void status(Status status) {
        if (status == Status.UNAVAILABLE) {
            unavailable = true;
        } else if (status == Status.AVAILABLE && unavailable) {
            recovered = true;
            unavailable = false;
        }
    }

    void ended() { revoked = true; }

    boolean blocked() { return revoked && !recovered; }

    // Consume a posture cycle only when a new request starts. Both notifications can
    // precede the old session's end, or arrive on either side of it.
    void reset() { revoked = unavailable = recovered = false; }
}

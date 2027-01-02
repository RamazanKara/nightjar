/**
 * Physical monitor privacy curtain status and mode cycling ({@code session.privacy_curtain} and
 * {@code session.privacy_curtain.set}) gated strictly on {@link HostCapabilities.Feature#PRIVACY_CURTAIN}.
 */
package com.limelight.nativeapi;

import com.limelight.LimeLog;
import com.limelight.nvstream.http.ComputerDetails;
import com.limelight.nvstream.http.HostCapabilities;
import com.limelight.nvstream.jni.Json;

import org.json.JSONException;

import java.util.ArrayList;
import java.util.Arrays;
import java.util.Collections;
import java.util.List;
import java.util.Locale;

/** Typed representation of {@code GET/POST /session/privacy-curtain} responses and capability gating. */
public final class NativePrivacyCurtain {
    private NativePrivacyCurtain() { }

    /** Privacy curtain operating mode supported by the host native API. */
    public enum Mode {
        OFF("off"),
        BLANK("blank"),
        POSTER("poster"),
        UNKNOWN("unknown");

        public final String wire;

        Mode(String wire) {
            this.wire = wire;
        }

        public static Mode fromWire(String raw) {
            if (raw == null) return UNKNOWN;
            switch (raw.trim().toLowerCase(Locale.ROOT)) {
                case "off": return OFF;
                case "blank": return BLANK;
                case "poster": return POSTER;
                default: return UNKNOWN;
            }
        }

        /** Cycles {@code Off -> Blank -> Poster -> Off} (unknown resets safely to {@code Off}). */
        public Mode next() {
            return next(Arrays.asList(BLANK, POSTER));
        }

        /** Cycles through the offered active modes (e.g. {@code Off -> Blank -> Off} on a Mac). */
        public Mode next(List<Mode> offered) {
            if (offered == null || offered.isEmpty()) return OFF;
            List<Mode> activeModes = new ArrayList<>(offered.size());
            for (Mode mode : offered) {
                if (mode == BLANK || mode == POSTER) activeModes.add(mode);
            }
            if (activeModes.isEmpty()) return OFF;
            if (this == OFF) return activeModes.get(0);
            int idx = activeModes.indexOf(this);
            if (idx >= 0 && idx + 1 < activeModes.size()) {
                return activeModes.get(idx + 1);
            }
            return OFF;
        }
    }

    /** Current host privacy curtain snapshot. */
    public static final class Status {
        public final Mode mode;
        public final boolean active;
        public final boolean emergencyDismissed;
        public final boolean canToggle;
        public final int monitorsCovered;
        /** -1 on legacy hosts, which cannot verify complete coverage. */
        public final int monitorsTotal;
        public final boolean coverageComplete;

        public Status(Mode mode, boolean active, boolean emergencyDismissed, boolean canToggle, int monitorsCovered) {
            this(mode, active, emergencyDismissed, canToggle, monitorsCovered, -1, false);
        }

        public Status(Mode mode, boolean active, boolean emergencyDismissed, boolean canToggle,
                      int monitorsCovered, int monitorsTotal, boolean coverageComplete) {
            this.monitorsTotal = monitorsTotal;
            this.coverageComplete = coverageComplete;
            this.mode = mode == null ? Mode.UNKNOWN : mode;
            this.active = active;
            this.emergencyDismissed = emergencyDismissed;
            this.canToggle = canToggle;
            this.monitorsCovered = Math.max(0, monitorsCovered);
        }

        public static Status parse(Json.Obj json) {
            Mode parsed = Mode.fromWire(json.optString("mode", "unknown"));
            boolean isActive = json.optBoolean("active", parsed == Mode.BLANK || parsed == Mode.POSTER);
            return new Status(
                    parsed,
                    isActive,
                    json.optBoolean("emergency_dismissed", false),
                    json.optBoolean("can_toggle", false),
                    json.optInt("monitors_covered", 0),
                    json.optInt("monitors_total", json.has("coverage_complete") ? 0 : -1),
                    json.optBoolean("coverage_complete", false));
        }

        public boolean acknowledged() {
            return active && !emergencyDismissed && monitorsCovered > 0
                    && (monitorsTotal == -1 || (coverageComplete && monitorsCovered == monitorsTotal));
        }

        @Override
        public boolean equals(Object other) {
            if (this == other) return true;
            if (!(other instanceof Status)) return false;
            Status that = (Status) other;
            return mode == that.mode
                    && active == that.active
                    && emergencyDismissed == that.emergencyDismissed
                    && canToggle == that.canToggle
                    && monitorsCovered == that.monitorsCovered
                    && monitorsTotal == that.monitorsTotal
                    && coverageComplete == that.coverageComplete;
        }

        @Override
        public int hashCode() {
            return java.util.Objects.hash(mode, active, emergencyDismissed, canToggle, monitorsCovered, monitorsTotal, coverageComplete);
        }
    }

    /** Whether {@code host} offers physical privacy curtain control via {@link HostCapabilities.Feature#PRIVACY_CURTAIN}. */
    public static boolean hostOffers(ComputerDetails host) {
        return !hostModes(host).isEmpty();
    }

    /** Active privacy curtain modes offered by {@code host} ({@code [BLANK]} on Mac, {@code [BLANK, POSTER]} on Windows/Linux). */
    public static List<Mode> hostModes(ComputerDetails host) {
        HostCapabilities caps = effectiveCapabilities(host);
        if (caps == null || !caps.has(HostCapabilities.Feature.PRIVACY_CURTAIN)) {
            return Collections.emptyList();
        }
        List<String> raw = caps.privacyCurtainModes();
        if (raw.isEmpty()) {
            return Arrays.asList(Mode.BLANK, Mode.POSTER);
        }
        List<Mode> out = new ArrayList<>(raw.size());
        for (String name : raw) {
            Mode parsed = Mode.fromWire(name);
            if ((parsed == Mode.BLANK || parsed == Mode.POSTER) && !out.contains(parsed)) {
                out.add(parsed);
            }
        }
        return out.isEmpty() ? Collections.emptyList() : Collections.unmodifiableList(out);
    }

    private static HostCapabilities effectiveCapabilities(ComputerDetails host) {
        if (host == null || host.caps == null) return null;
        if (host.caps.has(HostCapabilities.Feature.PRIVACY_CURTAIN)) return host.caps;
        String known = KnownCapabilities.of(host.uuid);
        if (known == null) return host.caps;
        try {
            return host.caps.withNativeCapabilities(known);
        } catch (JSONException e) {
            LimeLog.warning("Privacy curtain: unreadable native capabilities: " + e.getMessage());
            return null;
        }
    }
}

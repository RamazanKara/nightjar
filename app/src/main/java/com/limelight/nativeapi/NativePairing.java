package com.limelight.nativeapi;

import com.limelight.nvstream.jni.Json;

import java.util.ArrayList;
import java.util.Collections;
import java.util.List;

/** The devices waiting to pair with a host (GET /pairing/requests), never with their certificates. */
public final class NativePairing {
    private NativePairing() {
    }

    /** Friend-invite details attached to a pending pairing request, when it came from an invite link. */
    public static final class Invite {
        public final int inviteId;
        public final String code;
        public final String permission;
        public final String action;
        public final long expires;
        public final boolean fromInternet;
        public final String origin;
        public final boolean requireCode;
        public final String reason;

        public Invite(int inviteId, String code, String permission, String action, long expires,
                      boolean fromInternet, String origin, boolean requireCode, String reason) {
            this.inviteId = inviteId;
            this.code = code;
            this.permission = permission;
            this.action = action;
            this.expires = expires;
            this.fromInternet = fromInternet;
            this.origin = origin;
            this.requireCode = requireCode;
            this.reason = reason;
        }
    }

    /** One waiting device. {@link #name} is the device's own choice; {@link #address} is what the host saw. */
    public static final class Request {
        public final String id;
        public final String name;
        public final String address;
        public final long ageSeconds;
        public final Invite invite;

        public Request(String id, String name, String address, long ageSeconds) {
            this(id, name, address, ageSeconds, null);
        }

        public Request(String id, String name, String address, long ageSeconds, Invite invite) {
            this.id = id;
            this.name = name;
            this.address = address;
            this.ageSeconds = ageSeconds;
            this.invite = invite;
        }
    }

    static List<Request> parseRequests(Json.Obj json) {
        Json.Arr requests = json.getArray("requests");
        List<Request> parsed = new ArrayList<>(requests.length());
        for (int i = 0; i < requests.length(); i++) {
            Json.Obj request = requests.getObject(i);
            Invite invite = null;
            if (!request.isNull("invite")) {
                Json.Obj inv = request.getObject("invite");
                invite = new Invite(
                        inv.optInt("invite_id", 0),
                        inv.optString("code", ""),
                        inv.optString("permission", "controller"),
                        inv.optString("action", ""),
                        inv.optLong("expires", 0L),
                        inv.optBoolean("from_internet", false),
                        inv.optString("origin", ""),
                        inv.optBoolean("require_code", false),
                        inv.isNull("reason") ? null : inv.optString("reason", ""));
            }
            parsed.add(new Request(request.getString("id"), request.getString("name"), request.getString("address"),
                    request.getLong("age_seconds"), invite));
        }
        return Collections.unmodifiableList(parsed);
    }
}

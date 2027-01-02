// The Lock Screen only sees the stream state, its start time, and a random per-stream number.
// Game titles, PC names, pairing data and identifiers never leave Nightjar's process.
import ActivityKit
import AppIntents
import Foundation

@available(iOS 16.2, *)
struct StreamAttributes: ActivityAttributes {
    enum ContentState: Int32, Codable, Hashable {
        case playing = 1
        case reconnecting = 2
        case background = 3
    }

    var started: Date
    // Random non-zero number made for this stream; carries no host, game or pairing identifier.
    var token: UInt64
}

@available(iOS 17.0, *)
struct LeaveStreamIntent: LiveActivityIntent {
    static let title: LocalizedStringResource = "Leave"
    static let openAppWhenRun = false
    static let isDiscoverable = false

    @Parameter(title: "Stream")
    var token: String

    init() {
        self.token = ""
    }

    init(token: UInt64) {
        self.token = token == 0 ? "" : String(token, radix: 16)
    }

    @MainActor
    func perform() async throws -> some IntentResult {
        guard let streamToken = UInt64(token, radix: 16), streamToken != 0 else {
            return .result()
        }
        #if !NIGHTJAR_WIDGET
        await StreamActivity.leave(token: streamToken)
        #else
        for activity in Activity<StreamAttributes>.activities
            where activity.attributes.token == streamToken
        {
            await activity.end(nil, dismissalPolicy: .immediate)
        }
        #endif
        return .result()
    }
}

#if !NIGHTJAR_WIDGET
@available(iOS 16.2, *)
@MainActor
private enum StreamActivity {
    static var current: Activity<StreamAttributes>?
    // ActivityKit calls suspend. Preserve callback order across rapid app switches and exits.
    static var pending: Task<Void, Never>?
    static var onLeave: (@convention(c) (UInt64) -> Bool)?
    static var teardownBusy: (@convention(c) () -> Bool)?

    static func update(_ value: Int32, token: UInt64) {
        guard let state = StreamAttributes.ContentState(rawValue: value) else {
            // This also runs once at start, in case the last process was killed.
            var ending = Activity<StreamAttributes>.activities
            if let current, !ending.contains(where: { $0.id == current.id }) {
                ending.append(current)
            }
            current = nil
            pending = Task { [pending, ending] in
                await pending?.value
                for activity in ending {
                    await activity.end(nil, dismissalPolicy: .immediate)
                }
            }
            return
        }

        // If iOS suspends or kills Nightjar, stop claiming that the session is live.
        let content = ActivityContent(state: state, staleDate: Date().addingTimeInterval(180))
        if let activity = current, activity.attributes.token == token {
            // A swipe to dismiss is final for this stream.
            if activity.activityState == .active || activity.activityState == .stale {
                pending = Task { [pending] in
                    await pending?.value
                    guard current?.id == activity.id else { return }
                    await activity.update(content)
                }
            }
        } else if state == .playing && token != 0 && ActivityAuthorizationInfo().areActivitiesEnabled {
            let previous = current
            current = try? Activity.request(
                attributes: StreamAttributes(started: Date(), token: token),
                content: content,
                pushType: nil
            )
            if let previous, previous.id != current?.id {
                pending = Task { [pending] in
                    await pending?.value
                    await previous.end(nil, dismissalPolicy: .immediate)
                }
            }
        }
    }

    static func leave(token: UInt64) async {
        var matching = Activity<StreamAttributes>.activities.filter { $0.attributes.token == token }
        if let current, current.attributes.token == token,
           !matching.contains(where: { $0.id == current.id })
        {
            matching.append(current)
        }
        // Only an active (non-stale) activity for this stream may end a running stream.
        // If stale, already gone, or launched after a kill, only dismiss the matching activity.
        let live = matching.contains { $0.activityState == .active }
        var endedStream = false
        if live, let handler = onLeave {
            endedStream = handler(token)
        }
        if current?.attributes.token == token {
            current = nil
        }
        let previous = pending
        let endTask = Task {
            await previous?.value
            for activity in matching {
                await activity.end(nil, dismissalPolicy: .immediate)
            }
        }
        pending = endTask
        await endTask.value

        if endedStream, let busy = teardownBusy {
            // Keep background intent execution alive briefly until the host disconnect finishes.
            for _ in 0..<100 {
                if !busy() { break }
                try? await Task.sleep(nanoseconds: 25_000_000)
            }
        }
    }
}

// SDL calls on UIKit's main thread. A refused request never blocks playback or starts a service.
@_cdecl("nj_ios_stream_activity")
public func streamActivity(_ state: Int32, _ token: UInt64) {
    if #available(iOS 16.2, *) {
        MainActor.assumeIsolated { StreamActivity.update(state, token: token) }
    }
}

@_cdecl("nj_ios_set_stream_leave_handler")
public func setStreamLeaveHandler(
    _ onLeave: (@convention(c) (UInt64) -> Bool)?,
    _ teardownBusy: (@convention(c) () -> Bool)?
) {
    if #available(iOS 16.2, *) {
        MainActor.assumeIsolated {
            StreamActivity.onLeave = onLeave
            StreamActivity.teardownBusy = teardownBusy
        }
    }
}
#endif

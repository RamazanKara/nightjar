// The Lock Screen only sees the stream state and its start time. Game titles, PC names,
// pairing data and identifiers never leave Nightjar's process.
import ActivityKit
import Foundation

@available(iOS 16.2, *)
struct StreamAttributes: ActivityAttributes {
    enum ContentState: Int32, Codable, Hashable {
        case playing = 1
        case reconnecting = 2
        case background = 3
    }

    var started: Date
}

#if !NIGHTJAR_WIDGET
@available(iOS 16.2, *)
@MainActor
private enum StreamActivity {
    static var current: Activity<StreamAttributes>?
    // ActivityKit calls suspend. Preserve callback order across rapid app switches and exits.
    static var pending: Task<Void, Never>?

    static func update(_ value: Int32) {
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
        if let activity = current {
            // A swipe to dismiss is final for this stream.
            if activity.activityState == .active || activity.activityState == .stale {
                pending = Task { [pending] in
                    await pending?.value
                    guard current?.id == activity.id else { return }
                    await activity.update(content)
                }
            }
        } else if state == .playing && ActivityAuthorizationInfo().areActivitiesEnabled {
            current = try? Activity.request(
                attributes: StreamAttributes(started: Date()),
                content: content,
                pushType: nil
            )
        }
    }
}

// SDL calls on UIKit's main thread. A refused request never blocks playback or starts a service.
@_cdecl("nj_ios_stream_activity")
public func streamActivity(_ state: Int32) {
    if #available(iOS 16.2, *) {
        MainActor.assumeIsolated { StreamActivity.update(state) }
    }
}
#endif

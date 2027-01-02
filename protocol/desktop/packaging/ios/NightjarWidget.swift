// Widget taps carry only a destination. Nightjar resolves the most recent visible game
// locally, after its normal PIN and navigation checks, and waits for Play.
import ActivityKit
import SwiftUI
import WidgetKit

private struct Shortcuts: TimelineProvider {
    struct Entry: TimelineEntry {
        let date = Date()
    }

    func placeholder(in context: Context) -> Entry { Entry() }

    func getSnapshot(in context: Context, completion: @escaping (Entry) -> Void) {
        completion(Entry())
    }

    func getTimeline(in context: Context, completion: @escaping (Timeline<Entry>) -> Void) {
        completion(Timeline(entries: [Entry()], policy: .never))
    }
}

private struct QuickPlay: View {
    @Environment(\.widgetFamily) private var family
    private let ruby = Color(red: 0.96, green: 0.21, blue: 0.34)
    private let backdrop = LinearGradient(
        colors: [Color(red: 0.21, green: 0.06, blue: 0.12), Color(red: 0.05, green: 0.04, blue: 0.07)],
        startPoint: .topLeading, endPoint: .bottomTrailing
    )

    @ViewBuilder private var shortcuts: some View {
        if family == .accessoryRectangular {
            Label("Continue", systemImage: "gamecontroller.fill")
                .font(.headline)
        } else {
            HStack(spacing: 12) {
                VStack(alignment: .leading, spacing: 6) {
                    Label("Nightjar", systemImage: "gamecontroller.fill")
                        .font(.subheadline.bold())
                        .lineLimit(1)
                        .minimumScaleFactor(0.7)
                    Spacer(minLength: 4)
                    Image(systemName: "play.circle.fill")
                        .font(.largeTitle)
                        .foregroundStyle(ruby)
                        .accessibilityHidden(true)
                    Text("Continue")
                        .font(.headline)
                        .lineLimit(2)
                        .minimumScaleFactor(0.75)
                }
                .frame(maxWidth: .infinity, alignment: .leading)
                .accessibilityElement(children: .combine)
                if family == .systemMedium {
                    VStack(alignment: .leading, spacing: 2) {
                        Link(destination: URL(string: "rubylight://nightjar/games")!) {
                            Label("Games", systemImage: "square.grid.2x2.fill")
                                .frame(maxWidth: .infinity, minHeight: 48, alignment: .leading)
                                .contentShape(Rectangle())
                        }
                        Link(destination: URL(string: "rubylight://nightjar/pcs")!) {
                            Label("PCs", systemImage: "desktopcomputer")
                                .frame(maxWidth: .infinity, minHeight: 48, alignment: .leading)
                                .contentShape(Rectangle())
                        }
                    }
                    .font(.subheadline.weight(.medium))
                    .lineLimit(2)
                    .minimumScaleFactor(0.75)
                    .padding(.horizontal, 10)
                    .background(.white.opacity(0.09), in: RoundedRectangle(cornerRadius: 16))
                }
            }
            .foregroundStyle(.white)
        }
    }

    var body: some View {
        Group {
            if #available(iOSApplicationExtension 17.0, *) {
                shortcuts.containerBackground(for: .widget) {
                    if family != .accessoryRectangular { backdrop }
                }
            } else if family == .accessoryRectangular {
                shortcuts
            } else {
                shortcuts.padding().background(backdrop)
            }
        }
        .widgetURL(URL(string: "rubylight://nightjar/continue"))
    }
}

private struct QuickPlayWidget: Widget {
    var body: some WidgetConfiguration {
        StaticConfiguration(kind: "NightjarQuickPlay", provider: Shortcuts()) { _ in
            QuickPlay()
        }
        .configurationDisplayName("Nightjar")
        .description("Recently played")
        .supportedFamilies([.systemSmall, .systemMedium, .accessoryRectangular])
    }
}

@available(iOSApplicationExtension 16.2, *)
private struct NowPlaying: Widget {
    private func title(_ context: ActivityViewContext<StreamAttributes>) -> LocalizedStringKey {
        if context.isStale { return "Open" }
        switch context.state {
        case .playing: return "Streaming"
        case .reconnecting: return "Reconnecting…"
        case .background: return "Return to stream"
        }
    }

    private func symbol(_ context: ActivityViewContext<StreamAttributes>) -> String {
        if context.isStale { return "gamecontroller" }
        switch context.state {
        case .playing: return "gamecontroller.fill"
        case .reconnecting: return "wifi.exclamationmark"
        case .background: return "pause.circle"
        }
    }

    @ViewBuilder private func elapsed(_ context: ActivityViewContext<StreamAttributes>) -> some View {
        if !context.isStale && context.state == .playing {
            Text(context.attributes.started, style: .timer)
                .monospacedDigit()
                .multilineTextAlignment(.trailing)
                .lineLimit(1)
                .frame(maxWidth: 64)
        }
    }

    @ViewBuilder private func leaveButton(_ context: ActivityViewContext<StreamAttributes>) -> some View {
        if #available(iOSApplicationExtension 17.0, *), !context.isStale {
            Button(intent: LeaveStreamIntent(token: context.attributes.token)) {
                Text("Leave")
                    .foregroundStyle(.primary)
                    .lineLimit(1)
                    .minimumScaleFactor(0.8)
            }
            .buttonStyle(.bordered)
            .buttonBorderShape(.capsule)
            .controlSize(.small)
            .tint(.secondary)
            .accessibilityLabel(Text("Leave"))
        }
    }

    var body: some WidgetConfiguration {
        ActivityConfiguration(for: StreamAttributes.self) { context in
            HStack(spacing: 12) {
                Image(systemName: symbol(context))
                    .font(.title2)
                    .foregroundStyle(.pink)
                    .accessibilityHidden(true)
                VStack(alignment: .leading) {
                    Text("Nightjar").font(.headline)
                    Text(title(context))
                        .font(.subheadline)
                        .lineLimit(1)
                        .minimumScaleFactor(0.8)
                }
                Spacer(minLength: 4)
                elapsed(context)
                leaveButton(context)
            }
            .padding()
        } dynamicIsland: { context in
            DynamicIsland {
                DynamicIslandExpandedRegion(.leading) {
                    Label("Nightjar", systemImage: symbol(context))
                }
                DynamicIslandExpandedRegion(.trailing) {
                    elapsed(context)
                }
                DynamicIslandExpandedRegion(.bottom) {
                    if #available(iOSApplicationExtension 17.0, *), !context.isStale {
                        HStack(spacing: 12) {
                            Text(title(context))
                                .font(.headline)
                                .lineLimit(1)
                                .minimumScaleFactor(0.8)
                            Spacer(minLength: 8)
                            leaveButton(context)
                        }
                        .padding(.horizontal, 4)
                    } else {
                        Text(title(context)).font(.headline)
                    }
                }
            } compactLeading: {
                Image(systemName: symbol(context)).accessibilityLabel(Text(title(context)))
            } compactTrailing: {
                if context.isStale || context.state != .playing {
                    Image(systemName: "arrow.up.right").accessibilityLabel(Text(title(context)))
                } else {
                    elapsed(context).font(.caption2).frame(width: 50)
                }
            } minimal: {
                Image(systemName: symbol(context)).accessibilityLabel(Text(title(context)))
            }
        }
    }
}

@main
struct NightjarWidgets: WidgetBundle {
    var body: some Widget {
        QuickPlayWidget()
        if #available(iOSApplicationExtension 16.2, *) {
            NowPlaying()
        }
    }
}

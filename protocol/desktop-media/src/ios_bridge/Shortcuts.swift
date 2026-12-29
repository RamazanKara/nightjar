// Siri, Spotlight and the Shortcuts app. Like the widget, they learn no game title and no PC name:
// Nightjar finds the last game itself, after its PIN and its usual checks.
import AppIntents

/// What the player asked for, until Nightjar's next pass takes it. It never travels as a link: any web
/// page may hold one of those, so a link only shows a page, and only this can start a game.
@MainActor
private enum Request {
    static var page = 0
}

@available(iOS 16.0, *)
struct ContinueLastGame: AppIntent {
    static let title: LocalizedStringResource = "Continue my last game"
    static let openAppWhenRun = true

    @MainActor
    func perform() async throws -> some IntentResult {
        Request.page = 1
        return .result()
    }
}

@available(iOS 16.0, *)
struct ShowGames: AppIntent {
    static let title: LocalizedStringResource = "Show games"
    static let openAppWhenRun = true

    @MainActor
    func perform() async throws -> some IntentResult {
        Request.page = 2
        return .result()
    }
}

@available(iOS 16.0, *)
struct ShowPCs: AppIntent {
    static let title: LocalizedStringResource = "Show PCs"
    static let openAppWhenRun = true

    @MainActor
    func perform() async throws -> some IntentResult {
        Request.page = 3
        return .result()
    }
}

@available(iOS 16.0, *)
struct NightjarShortcuts: AppShortcutsProvider {
    static var appShortcuts: [AppShortcut] {
        AppShortcut(intent: ContinueLastGame(), phrases: ["Continue my last game in \(.applicationName)"],
                    shortTitle: "Continue", systemImageName: "play.fill")
        AppShortcut(intent: ShowGames(), phrases: ["Show games in \(.applicationName)"],
                    shortTitle: "Games", systemImageName: "gamecontroller.fill")
        AppShortcut(intent: ShowPCs(), phrases: ["Show PCs in \(.applicationName)"],
                    shortTitle: "PCs", systemImageName: "desktopcomputer")
    }
}

/// 1 to continue the last game, 2 for the games, 3 for the PCs, 0 for nothing. Main thread only.
@_cdecl("nj_ios_take_shortcut")
public func takeShortcut() -> Int32 {
    MainActor.assumeIsolated {
        defer { Request.page = 0 }
        return Int32(Request.page)
    }
}

// The Apple TV's Top Shelf: the games Nightjar left in the folder it shares with this
// extension (ios_bridge/top_shelf.m). Without any it shows three fixed shortcuts.
import Foundation
import TVServices

@objc(NightjarTopShelfProvider)
final class NightjarTopShelfProvider: TVTopShelfContentProvider {
    private struct Game: Decodable {
        let title: String
        let link: URL
        let image: String
    }

    /// Whoever signs the app may rename it, and the group with it, so neither name is fixed here.
    private static var folder: URL? {
        guard let id = Bundle.main.bundleIdentifier, let end = id.lastIndex(of: ".") else { return nil }
        return FileManager.default
            .containerURL(forSecurityApplicationGroupIdentifier: "group." + id[..<end])?
            .appendingPathComponent("Library/Caches/TopShelf", isDirectory: true)
    }

    private static let cards = [
        (title: "Continue", art: "continue", link: "rubylight://nightjar/continue"),
        (title: "Games", art: "games", link: "rubylight://nightjar/games"),
        (title: "PCs", art: "pcs", link: "rubylight://nightjar/pcs"),
    ]

    override func loadTopShelfContent(completionHandler: @escaping (TVTopShelfContent?) -> Void) {
        completionHandler(games() ?? shortcuts())
    }

    private func games() -> TVTopShelfContent? {
        guard let folder = Self.folder,
              let data = try? Data(contentsOf: folder.appendingPathComponent("games.json")),
              let games = try? JSONDecoder().decode([Game].self, from: data), !games.isEmpty
        else { return nil }
        let items = games.map { game in
            let item = TVTopShelfSectionedItem(identifier: game.link.absoluteString)
            item.title = game.title
            item.imageShape = .poster
            let image = folder.appendingPathComponent(game.image)
            item.setImageURL(image, for: .screenScale1x)
            item.setImageURL(image, for: .screenScale2x)
            item.displayAction = TVTopShelfAction(url: game.link)
            item.playAction = TVTopShelfAction(url: game.link)
            return item
        }
        let row = TVTopShelfItemCollection(items: items)
        row.title = Bundle(for: NightjarTopShelfProvider.self)
            .localizedString(forKey: "Recently played", value: nil, table: nil)
        return TVTopShelfSectionedContent(sections: [row])
    }

    private func shortcuts() -> TVTopShelfContent? {
        let bundle = Bundle(for: NightjarTopShelfProvider.self)
        let missing = "\u{1}"
        var items: [TVTopShelfSectionedItem] = []
        for card in Self.cards {
            let title = bundle.localizedString(forKey: card.title, value: missing, table: nil)
            guard title != missing,
                  let small = bundle.url(forResource: "\(card.art)-1x", withExtension: "png"),
                  let large = bundle.url(forResource: "\(card.art)-2x", withExtension: "png"),
                  let link = URL(string: card.link)
            else { return nil }
            let item = TVTopShelfSectionedItem(identifier: card.art)
            item.title = title
            item.imageShape = .square
            item.setImageURL(small, for: .screenScale1x)
            item.setImageURL(large, for: .screenScale2x)
            item.displayAction = TVTopShelfAction(url: link)
            items.append(item)
        }
        return TVTopShelfSectionedContent(sections: [TVTopShelfItemCollection(items: items)])
    }
}

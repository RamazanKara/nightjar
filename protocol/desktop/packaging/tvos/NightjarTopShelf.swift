// A generic Top Shelf: three fixed shortcuts with bundled art. Nothing here comes from the app,
// so no game, PC or person shows on the Home Screen. Returning nil shows the app's static image.
import Foundation
import TVServices

// Info.plist names this class as NSExtensionPrincipalClass; a different name fails silently.
@objc(NightjarTopShelfProvider)
final class NightjarTopShelfProvider: TVTopShelfContentProvider {
    private static let cards = [
        (title: "Continue", art: "continue", link: "rubylight://nightjar/continue"),
        (title: "Games", art: "games", link: "rubylight://nightjar/games"),
        (title: "PCs", art: "pcs", link: "rubylight://nightjar/pcs"),
    ]

    override func loadTopShelfContent(completionHandler: @escaping (TVTopShelfContent?) -> Void) {
        completionHandler(shortcuts())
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

import FileProvider

/// Lists a folder, the spaces, or the trash.
final class FolderEnumerator: NSObject, NSFileProviderEnumerator, Sendable {
    private let server: Server
    private let place: String
    private let container: NSFileProviderItemIdentifier

    init(_ server: Server, _ container: NSFileProviderItemIdentifier, place: String = "") {
        self.place = place
        (self.server, self.container) = (server, container)
    }

    func invalidate() {}

    func enumerateItems(for observer: any NSFileProviderEnumerationObserver, startingAt page: NSFileProviderPage) {
        let observer = Handed(observer)
        Task {
            do {
                let page = try await list(from: page, limit: observer.value.suggestedPageSize ?? 500)
                observer.value.didEnumerate(page.items.map { FileItem($0, place: self.place) })
                observer.value.finishEnumerating(upTo: page.next.map { NSFileProviderPage(Data($0.utf8)) })
            } catch {
                observer.value.finishEnumeratingWithError(providerError(error))
            }
        }
    }

    static func spaces(_ server: Server) async throws -> [Item] {
        try await server.call("GET", "/api/spaces", as: Page.self).items
    }

    private func list(from page: NSFileProviderPage, limit: Int) async throws -> Page {
        switch container {
        case .rootContainer:
            return Page(items: try await Self.spaces(server), next: nil)
        case .trashContainer:
            return Page(items: try await server.call("GET", "/api/trash", as: [Item].self), next: nil)
        default:
            var query = ["limit": "\(min(max(limit, 1), 1000))"]
            let first = [NSFileProviderPage.initialPageSortedByName as Data, NSFileProviderPage.initialPageSortedByDate as Data]
            let isFirst = first.contains(page.rawValue)
            if !isFirst { query["after"] = String(decoding: page.rawValue, as: UTF8.self) }
            // The web also shows what is in a folder in the trash. Here, that
            // would bring back what the system was just told is deleted.
            async let folder = isFirst ? server.visible(container.rawValue) : nil
            let inside = try await server.call("GET", "/api/items/\(container.rawValue)/children", query: query, as: Page.self)
            _ = try await folder
            return inside
        }
    }
}

/// Legacy anchors contain only a server cursor. Local changes attach a
/// receipt that comes back only after the system accepts the page.
struct ChangeAnchor {
    let cursor: String
    let receipt: String?

    init(_ anchor: NSFileProviderSyncAnchor) {
        let fields = String(decoding: anchor.rawValue, as: UTF8.self).split(separator: "\n", maxSplits: 1, omittingEmptySubsequences: false)
        cursor = String(fields[0])
        receipt = fields.count == 2 ? String(fields[1]) : nil
    }

    static func make(_ cursor: String, _ receipt: String?) -> NSFileProviderSyncAnchor {
        let value = cursor + (receipt.map { "\n" + $0 } ?? "")
        return NSFileProviderSyncAnchor(Data(value.utf8))
    }
}

final class ChangeEnumerator: NSObject, NSFileProviderEnumerator, Sendable {
    private let server: Server
    private let place: String
    private let here: KeptHere
    private let startOver: @Sendable () async -> Void

    init(_ server: Server, place: String = "", here: KeptHere = .shared, startOver: @escaping @Sendable () async -> Void = {}) {
        (self.server, self.place, self.here, self.startOver) = (server, place, here, startOver)
    }

    func invalidate() {}

    /// Nothing needs to be on the Mac before someone looks for it.
    func enumerateItems(for observer: any NSFileProviderEnumerationObserver, startingAt page: NSFileProviderPage) {
        observer.finishEnumerating(upTo: nil)
    }

    func enumerateChanges(for observer: any NSFileProviderChangeObserver, from anchor: NSFileProviderSyncAnchor) {
        let observer = Handed(observer)
        Task {
            do {
                let since = ChangeAnchor(anchor)
                here.acknowledge(since.receipt, in: place)
                var server = server
                if !place.isEmpty { server.keepsApart = here.isApart(place) }
                let changes = try await server.call("GET", "/api/changes", query: ["since": since.cursor], as: Changes.self)
                let offer = here.offer(in: place)
                let known = Set(changes.changed.map(\.id)).union(changes.deleted)
                let changed = changes.changed + (try await decidedHere(offer.ids.subtracting(known), server))
                if !changed.isEmpty { observer.value.didUpdate(changed.map { FileItem($0, here, place: place) }) }
                if !changes.deleted.isEmpty { observer.value.didDeleteItems(withIdentifiers: changes.deleted.map { .init($0) }) }
                let reached = ChangeAnchor.make(changes.cursor, offer.receipt)
                observer.value.finishEnumeratingChanges(upTo: reached, moreComing: changes.more || offer.receipt != nil)
            } catch {
                // The server was restored from a backup, or this Mac was away
                // very long. The system stops asking for changes after this
                // error, whatever its documentation says, until told to
                // compare everything. It then does the folders someone opens
                // first, and the others when it finds the time.
                let expired = (error as? Problem)?.code == "cursor_expired"
                observer.value.finishEnumeratingWithError(providerError(error))
                if expired { await startOver() }
            }
        }
    }

    /// Items that only this Mac treats in another way than before.
    private func decidedHere(_ ids: Set<String>, _ server: Server) async throws -> [Item] {
        var items: [Item] = []
        for id in ids {
            do {
                items.append(try await server.visible(id))
            } catch where (error as? Problem)?.code == "not_found" || (error as? NSFileProviderError)?.code == .noSuchItem {}
        }
        return items
    }

    func currentSyncAnchor(completionHandler: @escaping (NSFileProviderSyncAnchor?) -> Void) {
        let handler = Handed(completionHandler)
        Task {
            let now = try? await server.call("GET", "/api/changes", as: Changes.self)
            handler.value(now.map { NSFileProviderSyncAnchor(Data($0.cursor.utf8)) })
        }
    }
}

#if os(macOS)
/// Finds files that were never on this Mac, for Finder and Spotlight: by name,
/// and by what they say.
@available(macOS 26, *)
final class SearchEnumerator: NSObject, NSFileProviderSearchEnumerator {
    private let server: Server
    private let text: String
    private var task: Task<Void, Never>?

    private let place: String
    init(_ server: Server, _ text: String, place: String = "") { (self.server, self.text, self.place) = (server, text, place) }

    func invalidate() { task?.cancel() }

    func enumerateSearchResults(for observer: any NSFileProviderSearchEnumerationObserver, startingAt page: NSFileProviderPage?) {
        let (observer, server, text, place) = (Handed(observer), server, text, place)
        task = Task {
            do {
                async let texts = Self.inside(server, text)
                let found = try await server.call("GET", "/api/search", query: ["q": text], as: [Item].self)
                // The system ends an extension that names more.
                let most = observer.value.maximumNumberOfResultsPerPage
                let names = found.prefix(most)
                // They are quicker, and more likely what is meant.
                if !names.isEmpty { observer.value.didEnumerate(names.map { FileItem($0, place: place) }) }
                let known = Set(names.map(\.id))
                let more = await texts.filter { !known.contains($0.id) }.prefix(most - names.count)
                if !more.isEmpty { observer.value.didEnumerate(more.map { FileItem($0, place: place) }) }
                observer.value.finishEnumerating(upTo: nil)
            } catch {
                observer.value.finishEnumeratingWithError(providerError(error))
            }
        }
    }

    /// Nothing from an older server. The names count without this.
    private static func inside(_ server: Server, _ text: String) async -> [Item] {
        struct Answer: Decodable, Sendable { let found: [Item] }
        return (try? await server.call("GET", "/api/search/text", query: ["q": text], as: Answer.self))?.found ?? []
    }
}
#endif

import FileProvider

/// The two commands in Finder's menu for what stays on this Mac. Both are of
/// Filgruvan's own, as the system doesn't say who used one of its own.
struct Keeping: Sendable {
    let server: Server
    let place: String
    let copies: any Copies
    var here = KeptHere.shared
    /// How long the system may take to let go of what was kept until now, if it
    /// still says so, and if it says something else. It took up to six seconds.
    var patience: (still: Duration, else: Duration) = (.seconds(30), .seconds(10))
    var pause: Duration = .seconds(1)

    // MARK: Keep Downloaded

    /// Whoever asks for it here wants it here, whether or not it fits well.
    func keep(_ ids: [String]) async throws {
        for id in ids {
            let item: Item
            do {
                item = try await server.keep(id, true)
            } catch where Server.isTooOld(error) {
                // It may be the item that isn't there.
                _ = try await server.visible(id)
                throw Refusal(errorDescription: "This server can’t keep folders downloaded yet. It needs a newer version of Filgruvan.")
            }
            if item.keep == true {
                here.take([id], in: place)
            } else if let folder = try await nearest(id), !here.contains(folder.id) {
                // It needs no choice of its own in a folder that is kept.
                throw Refusal(errorDescription: "“\(item.name)” is in “\(folder.name)”, which isn’t kept on this Mac. You can change that in Filgruvan’s account window.")
            }
        }
        try? await copies.refresh()
        for id in ids { try? await copies.download(id) }
    }

    /// The folder whose choice keeps an item, or the item itself.
    private func nearest(_ id: String) async throws -> Kept.Step? {
        struct Answer: Decodable { let path: [Kept.Step] }
        let path = try await server.call("GET", "/api/items/\(id)", as: Answer.self).path
        return path.last { $0.keep != nil }.flatMap { $0.keep == true ? $0 : nil }
    }

    // MARK: Remove Download

    /// Also ends the keeping, on all Macs, if it is what holds the item here.
    /// Without any, it works with every server, or none.
    func remove(_ ids: [String]) async throws {
        var stuck: [String] = []
        for id in ids {
            // The system doesn't tell: it says that it removed what is kept
            // but hasn't come yet, and has no reason if something inside is kept.
            let isKept = try await isKept(id)
            if isKept {
                try await server.keep(id, false)
                here.drop([id], in: place)
                try? await copies.refresh()
            }
            stuck += try await insist(id, wasKept: isKept)
        }
        guard let first = stuck.first else { return }
        let all = stuck.count == 1 ? "“\(first)”" : "“\(first)” and \(stuck.count - 1) more"
        throw Refusal(errorDescription: "\(all) couldn’t be removed from this Mac. Something that is open or not uploaded yet has to stay.")
    }

    /// Whether an item is kept on this Mac, or something in it.
    private func isKept(_ id: String) async throws -> Bool {
        let taken = here.taken(in: place)
        guard !taken.isEmpty else { return false }
        do {
            if let folder = try await nearest(id), taken.contains(folder.id) { return true }
            let kept = try await server.kept() ?? []
            return kept.contains { taken.contains($0.item.id) && $0.path.contains { $0.id == id } }
        } catch where error is URLError && !taken.contains(id) {
            // Most likely it isn't. If it is, the system refuses.
            return false
        }
    }

    /// Goes on until the system lets go of what was kept, and then without
    /// what it won't. Returns the names of those.
    private func insist(_ id: String, wasKept: Bool) async throws -> [String] {
        let clock = ContinuousClock(), start = clock.now
        var limit = patience.still
        repeat {
            do {
                try await copies.remove(id)
                return []
            } catch {
                limit = Self.isRefusedAsKept(error) ? patience.still : patience.else
                if wasKept { try await Task.sleep(for: pause) }
            }
        } while wasKept && clock.now - start < limit
        let all = try await copies.all()
        guard let this = all.first(where: { $0.id == id }) else { return [] }
        return try await pieces(this, Dictionary(grouping: all, by: \.parent))
    }

    private static func isRefusedAsKept(_ error: any Error) -> Bool {
        ([error] + (error as NSError).underlyingErrors).contains { ($0 as? NSFileProviderError)?.code == .nonEvictable }
    }

    private func pieces(_ copy: Copy, _ inside: [String: [Copy]]) async throws -> [String] {
        try Task.checkCancellation()
        do {
            try await copies.remove(copy.id)
            return []
        } catch {
            guard copy.isFolder else { return [copy.name] }
            var stuck: [String] = []
            for one in inside[copy.id] ?? [] { stuck += try await pieces(one, inside) }
            // A folder that is only listed takes no space.
            return stuck
        }
    }
}

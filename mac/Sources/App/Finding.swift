import Foundation

/// Something on a server that Siri, Shortcuts or a person asked for by name.
struct Found: Decodable, Sendable, Equatable {
    struct Step: Decodable, Sendable, Equatable { let id: String, name: String }

    let item: Item
    /// From the top down to the item itself.
    let path: [Step]
    /// The account it is in, and that account's name.
    var server = "", drive = ""

    private enum CodingKeys: CodingKey { case path }

    init(from decoder: any Decoder) throws {
        item = try Item(from: decoder)
        path = try decoder.container(keyedBy: CodingKeys.self).decode([Step].self, forKey: .path)
    }

    var isInTrash: Bool { item.trashed != nil || item.gone == true }

    /// What someone who says a name most likely means: that very name, with or
    /// without its extension, then names that start so, then the rest.
    func rank(for text: String) -> Int {
        let text = text.trimmingCharacters(in: .whitespacesAndNewlines)
        func isSame(_ name: String) -> Bool { name.compare(text, options: [.caseInsensitive, .diacriticInsensitive]) == .orderedSame }
        if isSame(item.name) || isSame((item.name as NSString).deletingPathExtension) { return 0 }
        return item.name.range(of: text, options: [.anchored, .caseInsensitive, .diacriticInsensitive]) == nil ? 2 : 1
    }
}

/// Why something that was asked for can't be done, in words to say aloud.
struct Refusal: LocalizedError, Equatable {
    let words: String
    var errorDescription: String? { words }
}

extension Servers {
    /// What was found, and the servers that said nothing.
    struct Finds: Sendable {
        var found: [Found] = []
        var silent: [String] = []
    }

    /// Asks every server at once. One that can't be reached is named, unless
    /// none can: then there is nothing to show.
    func find(_ text: String) async throws -> Finds {
        guard text.contains(where: { !$0.isWhitespace }) else { return Finds() }
        var finds = try await ask { try await $0.call("GET", "/api/search", query: ["q": text], as: [Found].self) }
        finds.found.sort {
            let ranks = ($0.rank(for: text), $1.rank(for: text))
            return ranks.0 == ranks.1 ? $0.item.modified > $1.item.modified : ranks.0 < ranks.1
        }
        return finds
    }

    /// The folders at the top, to choose from before anything is typed.
    func tops() async throws -> [Found] {
        try await ask { server in
            try await server.call("GET", "/api/spaces", as: Tops.self).items.map { Found($0) }
        }.found
    }

    private struct Tops: Decodable, Sendable { let items: [Item] }

    private func ask(_ question: @escaping @Sendable (Server) async throws -> [Found]) async throws -> Finds {
        let asked = try signedIn().map { ($0.id, $0.account.name, $0.account.server) }
        var finds = Finds()
        await withTaskGroup(of: (name: String, found: [Found]?).self) { group in
            for (id, name, server) in asked {
                group.addTask {
                    let found = try? await within(10) { try await question(server) }
                    return (name, found?.map { $0.on(id, name) })
                }
            }
            for await (name, found) in group {
                if let found { finds.found += found } else { finds.silent.append(name) }
            }
        }
        finds.silent.sort()
        if finds.silent.count == asked.count { throw Refusal(words: Self.unreachable(finds.silent)) }
        return finds
    }

    /// Looks one up again, with its present name. None if it is gone or in the
    /// trash, or this device is no longer signed in there.
    func look(up item: String, on server: String) async throws -> Found? {
        guard let sync = try signedIn().first(where: { $0.id == server }) else { return nil }
        let (account, name) = (sync.account.server, sync.account.name)
        do {
            let found = try await within(10) { try await account.call("GET", "/api/items/\(item)", as: Found.self) }
            return found.isInTrash ? nil : found.on(server, name)
        } catch let problem as Problem where problem.code == "not_found" {
            return nil
        } catch {
            throw Refusal(words: Self.unreachable([name]))
        }
    }

    /// Opens it in its own app or in Finder, or shows it in Files.
    func open(_ item: String, on server: String) async throws {
        guard let sync = try signedIn().first(where: { $0.id == server }), let found = try await look(up: item, on: server) else {
            throw Refusal(words: "That file isn’t there any more.")
        }
        try await sync.open(found)
    }

    private func signedIn() throws -> [Sync] {
        if let problem { throw Refusal(words: "\(problem).") }
        guard !active.isEmpty else { throw Refusal(words: "You aren’t signed in to a server.") }
        return active
    }

    nonisolated static func unreachable(_ names: [String]) -> String { "\(names.formatted(.list(type: .and))) can’t be reached." }

    /// How things are with every server, asked anew: an iPhone's app may have
    /// been asleep since it last heard.
    func check() async throws -> (isSynced: Bool, words: String) {
        if let problem { throw Refusal(words: "\(problem).") }
        guard !all.isEmpty else { throw Refusal(words: "You aren’t signed in to a server.") }
        let checks = all.map { sync in (sync.account.name, Task { await sync.check() }) }
        var odd: [String] = []
        for (name, check) in checks {
            if let words = await check.value { odd.append(all.count == 1 ? words : "\(name): \(words)") }
        }
        return (odd.isEmpty, odd.isEmpty ? "Everything is synced." : odd.joined(separator: ", "))
    }
}

extension Found {
    init(_ top: Item) { (item, path) = (top, [Step(id: top.id, name: top.name)]) }

    fileprivate func on(_ server: String, _ drive: String) -> Found {
        var found = self
        (found.server, found.drive) = (server, drive)
        return found
    }
}

/// Siri doesn't wait for long. A server that is away can take a minute to be
/// given up, and the system may not answer at all, whatever is cancelled.
func within<Answer: Sendable>(_ seconds: Double, _ work: @escaping @Sendable () async throws -> Answer) async throws -> Answer {
    let (answers, answer) = AsyncThrowingStream.makeStream(of: Answer.self)
    let working = Task {
        do {
            answer.yield(try await work())
            answer.finish()
        } catch { answer.finish(throwing: error) }
    }
    let waiting = Task {
        try await Task.sleep(for: .seconds(seconds))
        answer.finish(throwing: URLError(.timedOut))
    }
    defer {
        working.cancel()
        waiting.cancel()
    }
    for try await answer in answers { return answer }
    throw CancellationError()
}

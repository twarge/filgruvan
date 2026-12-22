import FileProvider
import Foundation
import Observation

/// A file or subfolder in a historical snapshot.
struct Past: Decodable, Sendable, Identifiable, Hashable {
    enum Now: String, Decodable, Sendable { case same, changed, moved, deleted }
    let id: String
    let name: String
    let kind: Item.Kind
    /// None if its contents of that time are no longer kept.
    let version: String?
    let size: Int64
    let modified: Int64?
    let now: Now

    /// Something with contents, and so with versions.
    var isFile: Bool { kind == .file || kind == .package }
    var isFolder: Bool { kind.isFolder }
}

struct Step: Decodable, Sendable, Identifiable, Hashable {
    let id: String
    let name: String
}

struct Moment: Decodable, Sendable {
    let at: Int64
    let path: [Step]
    let existed: Bool
    let role: Item.Role
    let items: [Past]
}

struct Restored: Decodable, Sendable {
    let items: [Item]
    let restored: Int
    let missing: Int
}

extension Server {
    func moment(_ folder: String, at: Int64) async throws -> Moment {
        try await call("GET", "/api/history/\(folder)", query: ["at": String(at)], as: Moment.self)
    }

    /// When something changed in a folder, below it, or to a file. The newest first.
    func moments(_ id: String) async throws -> [Int64] {
        try await call("GET", "/api/history/\(id)/moments", as: [Int64].self)
    }

    func restore(_ items: [String], from folder: String, at: Int64) async throws -> Restored {
        struct Question: Encodable { let at: Int64, items: [String] }
        return try await call("POST", "/api/history/\(folder)/restore", body: Question(at: at, items: items), as: Restored.self)
    }
}

/// A folder and its revision history.
@MainActor @Observable
final class History {
    let server: Server
    private(set) var spaces: [Item] = []
    /// The stops on the way back, the newest first. That one is the present.
    private(set) var stops: [Int64] = []
    private(set) var at: Int64 = 0
    private(set) var moment: Moment?
    private(set) var isBusy = false
    /// Whether the last step went back in time, for the animation.
    private(set) var isGoingBack = true
    var selection: Set<String> = []
    var note: String?
    var problem: String?

    private var folder = ""
    private var turn = 0
    /// Two servers may have the same IDs for different contents.
    private let previews = History.previews.appending(path: UUID().uuidString, directoryHint: .isDirectory)

    init(server: Server) { self.server = server }

    var isNow: Bool { at == stops.first }
    var index: Int { stops.firstIndex { $0 <= at } ?? max(stops.count - 1, 0) }
    var chosen: [Past] { moment?.items.filter { selection.contains($0.id) } ?? [] }
    var canRestore: Bool {
        !isBusy && moment?.role == .editor && chosen.contains { $0.now != .same || $0.isFolder }
    }

    // MARK: Going places

    /// Opens a folder in the present, or the folder of a file.
    func open(_ id: String?) async {
        await work {
            struct Answer: Decodable { let items: [Item] }
            spaces = try await server.call("GET", "/api/spaces", as: Answer.self).items
            guard let id = id ?? spaces.first?.id else { return }
            let item = try await server.call("GET", "/api/items/\(id)", as: Item.self)
            let folder = item.kind.isFolder ? item.id : item.parent!
            stops = try await server.moments(folder)
            try await show(folder, at: stops.first ?? Date.now.milliseconds, selecting: item.kind.isFolder ? [] : [id])
        }
    }

    /// Another folder, at the same moment.
    func enter(_ id: String) async {
        await work {
            let (now, all) = (isNow, try await server.moments(id))
            let at = now ? all.first ?? at : at
            try await show(id, at: at)
            stops = all.isEmpty ? [at] : all
        }
    }

    func go(to at: Int64) async {
        guard at != self.at else { return }
        await work { try await show(folder, at: at, selecting: selection) }
    }

    /// One stop back. With one thing chosen, back to where that was different.
    func goBack() async {
        guard let next = stops.first(where: { $0 < at }) else { return }
        guard selection.count == 1, let id = selection.first else { return await go(to: next) }
        await work {
            let changes = try await server.moments(id)
            let last = changes.first { $0 <= at }
            let before = last.flatMap { last in stops.first { $0 < last } }
            try await show(folder, at: before ?? next, selecting: selection)
        }
    }

    func goForward() async {
        guard let next = stops.last(where: { $0 > at }) else { return }
        guard selection.count == 1, let id = selection.first else { return await go(to: next) }
        await work {
            let change = try await server.moments(id).last { $0 > at }
            let after = change.flatMap { change in stops.last { $0 >= change } }
            try await show(folder, at: after ?? next, selecting: selection)
        }
    }

    private func show(_ folder: String, at: Int64, selecting: Set<String> = []) async throws {
        turn += 1
        let mine = turn
        let moment = try await server.moment(folder, at: at)
        // Someone may have gone on before this answer came.
        guard mine == turn else { return }
        isGoingBack = at < self.at
        (self.folder, self.at, self.moment) = (folder, at, moment)
        selection = selecting.intersection(moment.items.map(\.id))
        note = nil
    }

    // MARK: Bringing back

    func restore() async {
        let ids = chosen.map(\.id)
        await work {
            let done = try await server.restore(ids, from: folder, at: at)
            stops = try await server.moments(folder)
            // Its folder may have been gone, and be a new one now.
            let home = done.items.first?.parent ?? folder
            if home != folder { stops = try await server.moments(home) }
            try await show(home, at: stops.first ?? Date.now.milliseconds, selecting: Set(done.items.map(\.id)))
            note = Self.words(done)
        }
    }

    static func words(_ done: Restored) -> String {
        let missing = done.missing == 0 ? "" : done.missing == 1
            ? " One file’s contents from then are no longer kept."
            : " The contents of \(done.missing) files from then are no longer kept."
        return switch done.restored {
        case 0: done.missing == 0 ? "Everything was already as it was then." : "Nothing was restored." + missing
        case 1: "Restored one item. Newer versions are kept." + missing
        default: "Restored \(done.restored) items. Newer versions are kept." + missing
        }
    }

    /// Fetches a file as it was, to look at.
    func preview(_ past: Past) async -> URL? {
        guard past.isFile, let version = past.version else {
            problem = past.isFile ? "The contents of “\(past.name)” from then are no longer kept." : nil
            return nil
        }
        var file: URL?
        await work {
            let folder = previews.appending(path: version, directoryHint: .isDirectory)
            let place = folder.appending(path: past.name.replacing("/", with: ":"), directoryHint: .notDirectory)
            if !FileManager.default.fileExists(atPath: place.path) {
                try FileManager.default.createDirectory(at: folder, withIntermediateDirectories: true)
                if past.kind == .package {
                    _ = try await server.download(package: past.id, version: version, to: place, progress: Progress())
                } else {
                    try await server.download(past.id, version: version, to: place)
                }
            }
            file = place
        }
        return file
    }

    private static let previews = FileManager.default.temporaryDirectory.appending(path: "History", directoryHint: .isDirectory)

    /// Old files that were only looked at don't stay on this Mac.
    static func forgetPreviews() { try? FileManager.default.removeItem(at: previews) }

    private func work(_ work: () async throws -> Void) async {
        isBusy = true
        defer { isBusy = false }
        do {
            try await work()
            problem = nil
        } catch is CancellationError {
        } catch {
            problem = error is URLError ? "The server can’t be reached." : error.localizedDescription
        }
    }
}

import Foundation
import Observation

/// Contents that the server still keeps.
struct Version: Decodable, Sendable, Identifiable {
    let id: String
    let size: Int64
    let created: Int64
    let current: Bool
}

/// Something that was done to a file or package, as the server tells it.
struct Deed: Decodable, Sendable, Identifiable {
    let id: Int64
    let what: String
    /// When the server heard of it; of several saves, of the first and the last.
    let since: Int64
    let at: Int64
    let saves: Int
    /// None if that isn't known.
    let by: String?
    let size: Int64?
    let dated: Int64?
    let name: String?
    let was: String?
    let from: String?
    let to: String?
    let of: String?
    let versions: [Version]

    /// Contents that someone made. The rest is shown quieter.
    var isChange: Bool { what == "saved" }
    /// Saves whose contents are gone.
    var lost: Int { saves - versions.count }

    /// The web says the same.
    var words: String {
        func more(_ word: String, _ name: String?) -> String { name.map { " \(word) “\($0)”" } ?? "" }
        let done = switch what {
        case "made": "Added"
        case "saved": "Changed"
        case "conflict": "Conflicting change" + more("to", of)
        case "copied": "Restored as a copy" + more("of", of)
        case "restored": "Restored"
        case "renamed": "Renamed" + more("from", was) + more("to", name)
        case "moved": "Moved" + more("from", from) + more("to", to)
        case "trashed": "Moved to the Trash"
        case "back": "Put back"
        default: what
        }
        return done + (by.map { " by \($0)" } ?? "")
    }

    var details: String {
        let (since, at) = (Self.time(since), Self.time(at))
        var all = [at]
        if what == "conflict" { all.append("kept as this copy") }
        if saves > 1 { all.append("\(saves) saves" + (since == at ? "" : " since \(since)")) }
        if let dated { all.append((["restored", "copied"].contains(what) ? "as it was " : "edited ") + Self.time(dated)) }
        return all.joined(separator: ", ")
    }

    static func time(_ at: Int64) -> String { Date(milliseconds: at).formatted(date: .abbreviated, time: .shortened) }
}

/// The file in the timeline window, and what happened to it.
@MainActor @Observable
final class FileTimeline {
    let server: Server
    private(set) var file: Item?
    /// The newest first.
    private(set) var deeds: [Deed] = []
    /// From where to ask for earlier ones, if there are any.
    private(set) var next: Int64?
    /// Since when everything is known, if the file is older than that.
    private(set) var completeSince: Int64?
    private(set) var isBusy = false
    private(set) var note: String?
    private(set) var problem: String?
    private let previews: Previews

    init(server: Server) { (self.server, previews) = (server, Previews(server, for: "Timeline")) }

    private struct Page: Decodable { let lines: [Deed], next: Int64?, completeSince: Int64? }

    private func page(_ id: String, before: Int64? = nil) async throws -> Page {
        do {
            return try await server.call("GET", "/api/items/\(id)/timeline", query: before.map { ["before": String($0)] } ?? [:], as: Page.self)
        } catch let problem as Problem where problem.code == "not_found" {
            // Either the file is gone, or the server is too old to know this question.
            _ = try await server.call("GET", "/api/items/\(id)", as: Item.self)
            throw Problem(status: 0, code: "old", message: "This server has no timelines yet. It needs a newer version of Filgruvan.")
        }
    }

    func open(_ id: String) async {
        await work {
            file = try await server.call("GET", "/api/items/\(id)", as: Item.self)
            let page = try await page(id)
            (deeds, next, completeSince) = (page.lines, page.next, page.completeSince)
        }
    }

    func showEarlier() async {
        guard let file, let next, !isBusy else { return }
        await work {
            let page = try await page(file.id, before: next)
            deeds += page.lines
            self.next = page.next
        }
    }

    var canRestore: Bool { file?.role == .editor && !isBusy }

    func restore(_ version: Version) async {
        guard let file else { return }
        await work {
            try await server.call("POST", "/api/items/\(file.id)/versions/\(version.id)/restore")
        }
        guard problem == nil else { return }
        await open(file.id)
        note = "Restored. The newer version is still in the list."
    }

    /// Fetches an old version, to look at.
    func preview(_ version: Version) async -> URL? {
        guard let file else { return nil }
        var place: URL?
        await work { place = try await previews.file(file.id, file.kind, version: version.id, name: file.name) }
        return place
    }

    static func forgetPreviews() { Previews.forget("Timeline") }

    private func work(_ work: () async throws -> Void) async {
        isBusy = true
        defer { isBusy = false }
        note = nil
        do {
            try await work()
            problem = nil
        } catch is CancellationError {
        } catch URLError.cancelled {
        } catch {
            problem = error is URLError ? "The server can’t be reached." : error.localizedDescription
        }
    }
}

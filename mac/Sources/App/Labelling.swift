import Foundation
import Observation

/// What the label window is about, and what it can get.
@MainActor @Observable
final class Labelling {
    let server: Server
    private(set) var item: Item?
    /// Those that the server offers, and the one it has.
    private(set) var labels: [String] = []
    private(set) var problem: String?
    private(set) var isDone = false
    var choice: String?

    init(server: Server) { self.server = server }

    /// Whether they may only leave it as it is.
    var isFixed: Bool { item.map { $0.role == .viewer || $0.label != nil && $0.canUnlabel != true } ?? true }

    func open(_ id: String) async {
        struct Me: Decodable { let labels: [String]? }
        await work {
            let item = try await server.call("GET", "/api/items/\(id)", as: Item.self)
            guard let offered = try await server.call("GET", "/api/me", as: Me.self).labels else {
                throw Refusal(words: "This server has no labels yet. It needs a newer version of Filgruvan.")
            }
            (self.item, choice) = (item, item.label)
            labels = offered + (item.label.map { offered.contains($0) ? [] : [$0] } ?? [])
        }
    }

    func save() async {
        guard let item else { return }
        await work {
            if choice != item.label { self.item = try await server.label(item.id, choice) }
            isDone = true
        }
    }

    private func work(_ work: () async throws -> Void) async {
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

import Foundation
import Observation

/// A person or a group, as the server lists them to choose from.
struct Person: Codable, Sendable, Hashable, Identifiable {
    enum Kind: String, Codable, Sendable { case user, group, local }
    let kind: Kind
    let principal: String
    let name: String
    /// An email address.
    var detail: String?

    var id: String { "\(kind) \(principal)" }
    var symbol: String { kind == .user ? "person" : "person.2" }
    /// Tells a group from a person in one list.
    var more: String { detail.flatMap { $0.isEmpty ? nil : $0 } ?? [.group: "Group in Pocket ID", .local: "Group"][kind] ?? "" }
}

/// Who can see a folder, as far as the one who asks may know.
struct Shares: Decodable, Sendable {
    struct Grant: Decodable, Sendable, Identifiable {
        let kind: Person.Kind, principal: String, name: String, role: Item.Role
        /// The folder above that gives this.
        let through: String?

        var person: Person { Person(kind: kind, principal: principal, name: name) }
        var id: String { "\(person.id) \(through ?? "")" }
    }
    struct Home: Decodable, Sendable { let owner: String?, name: String }

    let canShare: Bool
    let home: Home
    let grants: [Grant]
    let inherited: [Grant]

    /// The folder above that gives this, unless it is the shared space, which
    /// the window names already.
    func way(of grant: Grant) -> String? {
        home.owner == nil && grant.through == home.name ? nil : grant.through
    }
}

/// An address that shows an item to anyone who has it, without an account.
struct PublicLink: Decodable, Sendable, Identifiable {
    enum State: String, Decodable, Sendable { case works, expired, inTrash = "in_trash", labelled, resting, switchedOff = "switched_off" }
    let id: String, label: String, byName: String, password: Bool, state: State
    /// Milliseconds since 1970.
    let expires: Int64?
    /// The folder above that it is for, if it isn't for this one.
    let through: String?

    var name: String { label.isEmpty ? "Public link" : label }
    var more: String {
        let end = expires.map { Date(timeIntervalSince1970: Double($0) / 1000).formatted(date: .abbreviated, time: .omitted) }
        let words = [through.map { "for all of “\($0)”" }, password ? "with a password" : "no password", end.map { "until \($0)" }]
        return state == .works ? words.compactMap(\.self).joined(separator: ", ") : state == .expired ? "expired" : "not working now"
    }
}

struct PublicLinks: Decodable, Sendable {
    /// What administrators allow.
    struct Rules: Decodable, Sendable { let on: Bool, password: Bool, days: Int? }
    let links: [PublicLink]
    let rules: Rules
}

/// The folder in the sharing window. Each change counts at once.
@MainActor @Observable
final class Sharing {
    let server: Server
    private(set) var folder: Item?
    private(set) var shares: Shares?
    /// Those that fit `text` and don't have access yet. None before asking.
    private(set) var found: [Person]?
    private(set) var hasLeft = false
    /// None if this person can't make any, or there are none on this server.
    private(set) var links: PublicLinks?
    /// Of the link just made. The server can't tell it again.
    private(set) var address: URL?
    private(set) var problem: String?
    var text = "" {
        // Return must never select a result from the previous search.
        didSet { if text != oldValue { found = nil } }
    }
    var role = Item.Role.viewer

    init(server: Server) { self.server = server }

    func open(_ id: String) async {
        await work {
            let folder = try await server.call("GET", "/api/items/\(id)", as: Item.self)
            self.folder = folder
            guard folder.canShare != nil else {
                throw Problem(status: 0, code: "old", message: "This server can’t share folders yet. It needs a newer version of Filgruvan.")
            }
            shares = try await server.call("GET", "/api/items/\(id)/sharing", as: Shares.self)
            if folder.canLink == true { try await lookForLinks() }
        }
    }

    private func lookForLinks() async throws {
        guard let folder else { return }
        let now = try await server.call("GET", "/api/items/\(folder.id)/public-links", as: PublicLinks.self)
        links = now.rules.on ? now : nil
    }

    /// Makes a public link that works to the end of a day, if one is given.
    func publish(password: String?, until day: Date?) async {
        struct Wish: Encodable { let password: String?, expires: Int64? }
        struct Made: Decodable { let address: URL }
        guard let folder else { return }
        let end = day.flatMap { Calendar.current.dateInterval(of: .day, for: $0)?.end }
        await work {
            let wish = Wish(password: password, expires: end.map { Int64($0.timeIntervalSince1970 * 1000) - 1 })
            address = try await server.call("POST", "/api/items/\(folder.id)/public-links", body: wish, as: Made.self).address
            try await lookForLinks()
        }
    }

    func turnOff(_ link: PublicLink) async {
        await work {
            try await server.call("DELETE", "/api/public-links/\(link.id)")
            address = nil
            try await lookForLinks()
        }
    }

    /// Looks for people and groups, once no more is typed for a moment.
    func look() async {
        let text = text.trimmingCharacters(in: .whitespaces)
        guard !text.isEmpty else { return found = nil }
        await work {
            try await Task.sleep(for: .milliseconds(200))
            let all = try await server.call("GET", "/api/people", query: ["q": text], as: [Person].self)
            try Task.checkCancellation()
            guard text == self.text.trimmingCharacters(in: .whitespaces) else { return }
            found = all.filter { one in one.principal != shares?.home.owner && shares?.grants.contains { $0.person.id == one.id } != true }
        }
    }

    func share(with person: Person) async {
        guard found?.contains(person) == true else { return }
        text = ""
        await set(person, role)
    }

    /// With no role, it is no longer shared with them.
    func set(_ person: Person, _ role: Item.Role?) async {
        struct Change: Encodable { let kind: Person.Kind, principal: String, role: Item.Role? }
        guard let folder else { return }
        await work {
            let change = Change(kind: person.kind, principal: person.principal, role: role)
            let now = try await server.call("PUT", "/api/items/\(folder.id)/sharing", body: change, as: Shares?.self)
            (shares, hasLeft) = (now ?? shares, now == nil)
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

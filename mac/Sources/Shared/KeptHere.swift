import Foundation

/// Which of the folders that someone keeps downloaded on their Macs this Mac
/// goes along with. The choice of the folders is on the server; this stays
/// here, where the app and its extension both read it.
///
/// A folder counts only once it was taken on, so that nothing is downloaded
/// before the app has seen that it fits. See docs/keep-downloaded.md.
///
/// A Mac can also be apart: then what is here is all there is to its choice,
/// and it has nothing to do with the server's.
struct KeptHere: Sendable {
    /// There can be several accounts, so each item is stored with the place it
    /// is in.
    private enum List: String, CaseIterable {
        case taken = "keptHere", declined = "keptElsewhere", told = "keptAsTold"
        /// Items that this Mac leaves out of a folder it keeps, while apart.
        case left = "leftOutHere"
        /// Those that the system has to hear of besides `taken`.
        case again = "keptToTell"
        /// Places, not items: whose user wants this Mac apart, and which are.
        case wanted = "wantedApart", apart = "keptApart"
    }

    private let store: Handed<UserDefaults>

    static let shared = KeptHere(
        (Bundle.main.object(forInfoDictionaryKey: "AppGroup") as? String).flatMap { UserDefaults(suiteName: $0) } ?? .standard)

    init(_ store: UserDefaults) { self.store = Handed(store) }

    // A shared folder has the same ID in two accounts. Use a separate key
    // for each place. Older clients wrote one map of item ID to place.
    private func key(_ list: List, _ place: String) -> String { "\(list.rawValue).v2.\(place)" }

    private func read(_ list: List, in place: String) -> [String: String] {
        if let own = store.value.dictionary(forKey: key(list, place)) as? [String: String] { return own }
        let old = store.value.dictionary(forKey: list.rawValue) as? [String: String] ?? [:]
        return old.filter { $0.value == place }
    }

    private func items(_ list: List, in place: String) -> Set<String> { Set(read(list, in: place).keys) }

    private func set(_ list: List, _ ids: Set<String>, in place: String, to on: Bool) {
        guard !ids.isEmpty else { return }
        let old = read(list, in: place)
        var new = old
        for id in ids { new[id] = on ? place : nil }
        if new != old { store.value.set(new, forKey: key(list, place)) }
    }

    func contains(_ id: String, in place: String) -> Bool { read(.taken, in: place)[id] != nil }

    /// Whether an item stays downloaded on this Mac. None if that is up to its
    /// folder.
    func choice(for item: Item, in place: String) -> Bool? {
        let taken = contains(item.id, in: place)
        if isApart(place) {
            if taken { return true }
            return read(.left, in: place)[item.id] == nil ? nil : false
        }
        return item.keep.map { $0 && taken }
    }
    func taken(in place: String) -> Set<String> { items(.taken, in: place) }
    /// Those that this Mac's user doesn't want here.
    func declined(in place: String) -> Set<String> { items(.declined, in: place) }

    func take(_ ids: Set<String>, in place: String) {
        set(.declined, ids, in: place, to: false)
        set(.taken, ids, in: place, to: true)
    }

    func decline(_ ids: Set<String>, in place: String) {
        set(.taken, ids, in: place, to: false)
        set(.declined, ids, in: place, to: true)
    }

    /// Those no longer kept anywhere. If they are again, that is a new question.
    func drop(_ ids: Set<String>, in place: String) { set(.taken, ids, in: place, to: false) }

    /// Those that the system has to hear of, as the server won't tell of what
    /// was decided here.
    func untold(in place: String) -> Set<String> {
        taken(in: place).symmetricDifference(items(.told, in: place)).union(items(.again, in: place))
    }

    /// Keep every offered ID pending until File Provider returns the anchor
    /// containing this receipt. An interrupted enumeration reoffers the IDs.
    func offer(in place: String) -> (ids: Set<String>, receipt: String?) {
        let ids = untold(in: place)
        guard !ids.isEmpty else { return ([], nil) }
        let receipt = UUID().uuidString
        let pending = Dictionary(uniqueKeysWithValues: ids.map { ($0, receipt) })
        store.value.set(pending, forKey: key(.again, place))
        let taken = taken(in: place)
        set(.told, ids.intersection(taken), in: place, to: true)
        set(.told, ids.subtracting(taken), in: place, to: false)
        return (ids, receipt)
    }

    func acknowledge(_ receipt: String?, in place: String) {
        guard let receipt else { return }
        let pending = read(.again, in: place)
        let remaining = pending.filter { $0.value != receipt }
        if remaining != pending { store.value.set(remaining, forKey: key(.again, place)) }
    }

    func forget(place: String) { for list in List.allCases { set(list, items(list, in: place), in: place, to: false) } }

    /// The files are gone, but the same person may sign in again. Then what the
    /// server doesn't know is still to be here.
    func pause(place: String) {
        let own: [List] = isApart(place) ? [.taken, .left] : []
        for list in List.allCases where !([.wanted, .apart, .declined] + own).contains(list) {
            set(list, items(list, in: place), in: place, to: false)
        }
    }

    // MARK: Apart

    /// Whether this Mac's choice is its own.
    func isApart(_ place: String) -> Bool { read(.apart, in: place)[place] != nil }
    /// Whether its user wants that. It takes the server to make it so.
    func wantsApart(_ place: String) -> Bool { read(.wanted, in: place)[place] != nil }
    func want(apart: Bool, _ place: String) { set(.wanted, [place], in: place, to: apart) }

    /// All that was chosen on this Mac, while apart.
    func choices(in place: String) -> [String: Bool] {
        let left = Dictionary(uniqueKeysWithValues: items(.left, in: place).map { ($0, false) })
        return left.merging(taken(in: place).map { ($0, true) }) { $1 }
    }

    /// Chooses while apart. None leaves it to the folder an item is in.
    func choose(_ choices: [String: Bool?], in place: String) {
        func those(_ choice: Bool?) -> Set<String> { Set(choices.filter { $0.value == choice }.keys) }
        set(.again, Set(choices.keys), in: place, to: true)
        set(.taken, those(false).union(those(nil)), in: place, to: false)
        set(.left, those(true).union(those(nil)), in: place, to: false)
        set(.left, those(false), in: place, to: true)
        take(those(true), in: place)
    }

    /// From now on this Mac goes its own way, starting with what it has: of all
    /// that is kept, what it goes along with. Nothing is removed by that.
    func part(from all: [Kept], in place: String) {
        let taken = taken(in: place)
        set(.taken, taken.subtracting(all.map(\.item.id)), in: place, to: false)
        set(.left, Set(all.filter { taken.contains($0.item.id) }.flatMap(\.except)), in: place, to: true)
        set(.again, Self.mentioned(in: all), in: place, to: true)
        // The extension may look at any moment, so this comes last.
        set(.apart, [place], in: place, to: true)
    }

    /// From now on it goes along with the others again, whose choice by now has
    /// this one's in it.
    func join(_ all: [Kept], in place: String) {
        let left = items(.left, in: place)
        set(.again, Self.mentioned(in: all).union(left).union(taken(in: place)), in: place, to: true)
        set(.apart, [place], in: place, to: false)
        set(.left, left, in: place, to: false)
    }

    private static func mentioned(in all: [Kept]) -> Set<String> { Set(all.flatMap { [$0.item.id] + $0.except }) }
}

/// Something that someone keeps on their Macs, with what there is to download.
struct Kept: Decodable, Sendable, Equatable {
    struct Step: Decodable, Sendable, Equatable {
        let id: String, name: String
        /// This person's own choice for it.
        var keep: Bool?
    }

    let item: Item
    let path: [Step]
    let files: Int
    let bytes: Int64
    /// Items in it that aren't to be downloaded.
    let except: [String]

    init(item: Item, path: [Step], files: Int, bytes: Int64, except: [String] = []) {
        (self.item, self.path, self.files, self.bytes, self.except) = (item, path, files, bytes, except)
    }

    private enum Keys: CodingKey { case path, files, bytes, except }

    init(from decoder: any Decoder) throws {
        let all = try decoder.container(keyedBy: Keys.self)
        item = try Item(from: decoder)
        path = try all.decode([Step].self, forKey: .path)
        files = try all.decode(Int.self, forKey: .files)
        bytes = try all.decode(Int64.self, forKey: .bytes)
        // An older server doesn't say.
        except = try all.decodeIfPresent([String].self, forKey: .except) ?? []
    }
}

extension Server {
    /// Whether an error is how a server answers that never heard of keeping.
    static func isTooOld(_ error: any Error) -> Bool {
        if let status = (error as? Problem)?.status { return status == 404 || status == 405 }
        return error is DecodingError
    }

    /// None from a server that can't do this yet.
    func kept() async throws -> [Kept]? {
        do {
            return try await call("GET", "/api/keeps", as: [Kept].self)
        } catch where Self.isTooOld(error) {
            return nil
        }
    }

    /// Whether someone's Macs can share what they keep. None from a server that
    /// knows nothing else, where no Mac can be apart.
    func syncsKept() async throws -> Bool? {
        struct Me: Decodable, Sendable { let syncKeptFolders: Bool? }
        return try await call("GET", "/api/me", as: Me.self).syncKeptFolders
    }

    /// Whether an error says that the server leaves the choice to each Mac.
    static func isLeavingItToMacs(_ error: any Error) -> Bool { (error as? Problem)?.code == "keeps_not_synced" }

    private struct Choices: Encodable { let choices: [String: Bool] }

    /// What there is to download by a Mac's own choices. The server only counts.
    func kept(by choices: [String: Bool]) async throws -> [Kept] {
        choices.isEmpty ? [] : try await call("POST", "/api/keeps", body: Choices(choices: choices), as: [Kept].self)
    }

    /// Adds a Mac's own choices to those that all share, and returns them.
    func share(_ choices: [String: Bool]) async throws -> [Kept] {
        try await call("PUT", "/api/keeps", body: Choices(choices: choices), as: [Kept].self)
    }

    /// Chooses for an item and all that is in it, on all of this person's Macs.
    @discardableResult
    func keep(_ id: String, _ keep: Bool) async throws -> Item {
        try await call("PUT", "/api/items/\(id)/keep", body: ["keep": keep], as: Item.self)
    }
}

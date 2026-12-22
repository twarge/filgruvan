import Foundation

/// Which of the folders that someone keeps downloaded on their Macs this Mac
/// goes along with. The choice of the folders is on the server; this stays
/// here, where the app and its extension both read it.
///
/// A folder counts only once it was taken on, so that nothing is downloaded
/// before the app has seen that it fits. See docs/keep-downloaded.md.
struct KeptHere: Sendable {
    /// Both would be of use to more than one account, so each item is stored
    /// with the place it is in.
    private enum List: String, CaseIterable { case taken = "keptHere", declined = "keptElsewhere", told = "keptAsTold" }

    private let store: Handed<UserDefaults>

    static let shared = KeptHere(
        (Bundle.main.object(forInfoDictionaryKey: "AppGroup") as? String).flatMap { UserDefaults(suiteName: $0) } ?? .standard)

    init(_ store: UserDefaults) { self.store = Handed(store) }

    private func read(_ list: List) -> [String: String] { store.value.dictionary(forKey: list.rawValue) as? [String: String] ?? [:] }

    private func items(_ list: List, in place: String) -> Set<String> { Set(read(list).filter { $0.value == place }.keys) }

    private func set(_ list: List, _ ids: Set<String>, in place: String, to on: Bool) {
        let old = read(list)
        var new = old
        for id in ids { new[id] = on ? place : nil }
        if new != old { store.value.set(new, forKey: list.rawValue) }
    }

    func contains(_ id: String) -> Bool { read(.taken)[id] != nil }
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
    func untold(in place: String) -> Set<String> { taken(in: place).symmetricDifference(items(.told, in: place)) }

    func tell(_ ids: Set<String>, in place: String) {
        let taken = taken(in: place)
        set(.told, ids.intersection(taken), in: place, to: true)
        set(.told, ids.subtracting(taken), in: place, to: false)
    }

    func forget(place: String) { for list in List.allCases { set(list, items(list, in: place), in: place, to: false) } }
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

    init(item: Item, path: [Step], files: Int, bytes: Int64) { (self.item, self.path, self.files, self.bytes) = (item, path, files, bytes) }

    private enum Keys: CodingKey { case path, files, bytes }

    init(from decoder: any Decoder) throws {
        let all = try decoder.container(keyedBy: Keys.self)
        item = try Item(from: decoder)
        path = try all.decode([Step].self, forKey: .path)
        files = try all.decode(Int.self, forKey: .files)
        bytes = try all.decode(Int64.self, forKey: .bytes)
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

    /// Chooses for an item and all that is in it, on all of this person's Macs.
    @discardableResult
    func keep(_ id: String, _ keep: Bool) async throws -> Item {
        try await call("PUT", "/api/items/\(id)/keep", body: ["keep": keep], as: Item.self)
    }
}

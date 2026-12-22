import FileProvider
import Foundation
import Synchronization
import Testing

/// Keeps what the keychain would, by the same names, and fails when told to.
final class MemoryStore: AccountStore {
    struct Contents { var entries: [String: Data] = [:], failing: Set<String> = [], writes = 0 }
    let contents = Mutex(Contents())

    init(_ entries: [String: String] = [:]) { contents.withLock { $0.entries = entries.mapValues { Data($0.utf8) } } }

    var names: Set<String> { contents.withLock { Set($0.entries.keys) } }
    var writes: Int { contents.withLock { $0.writes } }
    func fail(_ what: String...) { contents.withLock { $0.failing = Set(what) } }
    func entry(_ name: String) -> Account? { contents.withLock { $0.entries[name] }.flatMap { try? JSONDecoder().decode(Account.self, from: $0) } }

    private func check(_ what: String, _ contents: Contents) throws {
        if contents.failing.contains(what) { throw NSError(domain: NSOSStatusErrorDomain, code: Int(errSecInteractionNotAllowed)) }
    }

    func all() throws -> [Account] {
        try contents.withLock {
            try check("all", $0)
            return $0.entries.values.compactMap { try? JSONDecoder().decode(Account.self, from: $0) }
        }
    }

    func save(_ account: Account) throws {
        let data = try JSONEncoder().encode(account)
        try contents.withLock {
            try check("save", $0)
            $0.entries[account.place ?? Keychain.old] = data
            $0.writes += 1
        }
    }

    func forget(_ account: Account) throws {
        try contents.withLock {
            try check("forget", $0)
            $0.entries[account.place ?? Keychain.old] = nil
            $0.writes += 1
        }
    }
}

/// Finder, without one.
@MainActor final class FakeFinder: Finder {
    var known: [KnownPlace] = []
    var failing: Set<String> = []
    /// What was asked of each place.
    var asked: [String: [String]] = [:]
    var pending: [String: [Pending]] = [:]
    var transfers: [String: Progress] = [:]

    init(_ known: [KnownPlace] = []) { self.known = known }

    func places() async throws -> [KnownPlace] { known }
    func place(for account: Account) -> any Place { FakePlace(id: account.id, name: account.name, finder: self) }
    func count(_ what: String, _ id: String) -> Int { asked[id, default: []].count { $0 == what } }

    struct FakePlace: Place {
        let id: String, name: String, finder: FakeFinder

        private func ask(_ what: String) throws {
            finder.asked[id, default: []].append(what)
            if finder.failing.contains(what) { throw NSFileProviderError(.providerNotFound) }
        }

        func add() async throws {
            try ask("add")
            if !finder.known.contains(where: { $0.id == id }) { finder.known.append(KnownPlace(id: id, name: name)) }
        }

        func remove() async throws -> URL? {
            try ask("remove")
            finder.known.removeAll { $0.id == id }
            return nil
        }

        func progress(_ kind: Progress.FileOperationKind) -> Progress? { kind == .uploading ? finder.transfers[id] : nil }
        func refresh() async throws { try ask("refresh") }
        func retry() async { try? ask("retry") }
        func pending() async throws -> [Pending] { finder.pending[id] ?? [] }
        func url(of item: NSFileProviderItemIdentifier) async -> URL? { nil }
    }
}

@MainActor func until(_ what: Comment, _ isSo: () -> Bool) async throws {
    for _ in 0..<1000 where !isSo() { try await Task.sleep(for: .milliseconds(10)) }
    try #require(isSo(), what)
}

@MainActor @Suite struct ServersTests {
    static let ann = "0123456789abcdef0123456789abcdef"
    /// As the app wrote it when there could be only one.
    static let old = #"{"address":"http:\/\/localhost:1","token":"old","user":{"id":"\#(ann)","name":"Ann Berg","email":"ann@example.com"}}"#

    /// Nothing answers at any of these.
    private func account(_ address: String = "http://localhost:1", _ id: String = ann, name: String = "Ann Berg", token: String = "new") -> Account {
        Account(address: URL(string: address)!, token: token, user: .init(id: id, name: name, email: ""))
    }

    // MARK: Telling accounts apart

    @Test func anOldAccountKeepsItsPlace() async throws {
        let store = MemoryStore([Keychain.old: Self.old])
        let finder = FakeFinder([KnownPlace(id: Self.ann, name: "localhost")])
        let servers = Servers(finder: finder, store: store)
        let sync = try #require(servers.all.first)
        #expect(sync.id == Self.ann && sync.account.domain.identifier.rawValue == Self.ann)
        #expect(sync.account.domain.displayName == "localhost" && sync.account.token == "old")
        try await until("it looks for its server") { if case .offline = sync.state { true } else { false } }
        #expect(store.writes == 0, "nothing is moved, so nothing can get lost")
        #expect(finder.known.count == 1 && finder.count("remove", Self.ann) == 0)

        // Another beside it, whose user happens to have the same ID.
        try await servers.use(account("http://localhost:2"))
        #expect(servers.all.count == 2 && Set(servers.all.map(\.id)).count == 2)
        #expect(store.entry(Keychain.old)?.token == "old" && store.names.count == 2)
        #expect(finder.count("remove", Self.ann) == 0)

        // The same person again: the same place, and still the same entry.
        #expect(try await servers.use(account()) == false)
        #expect(store.entry(Keychain.old)?.token == "new" && store.names.count == 2)
        #expect(servers.all.contains { $0.id == Self.ann && $0.account.token == "new" })
        #expect(finder.count("remove", Self.ann) == 0)
        for sync in servers.all { await sync.stop() }
    }

    @Test func placesBelongToOnePersonOnOneServer() {
        let one = account("https://files.example.com")
        for same in ["https://FILES.example.com", "https://files.example.com:443"] {
            #expect(one.isSame(as: account(same)) && one.ownPlace == account(same).ownPlace)
        }
        for other in [account("https://files.example.org"), account("https://files.example.com:8443"), account("https://files.example.com", "other")] {
            #expect(!one.isSame(as: other) && one.ownPlace != other.ownPlace)
        }
        // File Provider allows neither of these, and a user's ID is shorter.
        #expect(!one.ownPlace.contains { "/:".contains($0) } && one.ownPlace.count == 64)
    }

    @Test func namesAreClearAndNeverTheSame() {
        let one = account("https://files.example.com")
        #expect(one.ownName(besides: []) == "files.example.com")
        #expect(one.ownName(besides: ["files.example.org"]) == "files.example.com")
        #expect(account("https://files.example.com:8443").ownName(besides: []) == "files.example.com port 8443")
        #expect(one.ownName(besides: ["Files.Example.com"]) == "files.example.com (Ann Berg)")
        #expect(one.ownName(besides: ["files.example.com", "files.example.com (ann berg)"]) == "files.example.com (Ann Berg) 2")
        // It becomes a folder's name, and the server says what people are called.
        let odd = account("https://files.example.com", name: "../a:b\n" + String(repeating: "x", count: 500)).ownName(besides: ["files.example.com"])
        #expect(!odd.contains { "/:\n".contains($0) } && odd.count < 100)
        #expect(account("https://files.example.com", name: "").ownName(besides: ["files.example.com"]) == "files.example.com 2")
    }

    // MARK: Signing in and out

    @Test func someoneElseOnTheSameServerIsBesideTheFirst() async throws {
        let (store, finder) = (MemoryStore([Keychain.old: Self.old]), FakeFinder())
        let servers = Servers(finder: finder, store: store)
        #expect(try await servers.use(account("http://localhost:1", "bob", name: "Bob Lind")))
        #expect(servers.all.map(\.account.user.name) == ["Ann Berg", "Bob Lind"])
        #expect(servers.all.map(\.account.name) == ["localhost", "localhost port 1"])
        #expect(finder.count("remove", Self.ann) == 0)

        try await servers.signOut(servers.all[1])
        #expect(servers.all.map(\.id) == [Self.ann] && store.names == [Keychain.old] && finder.known.map(\.id) == [Self.ann])
        for sync in servers.all { await sync.stop() }
    }

    @Test func aFailedWriteChangesNothing() async throws {
        let (store, finder) = (MemoryStore([Keychain.old: Self.old]), FakeFinder())
        let servers = Servers(finder: finder, store: store)
        store.fail("save")
        await #expect(throws: NSError.self) { try await servers.use(account("http://localhost:2")) }
        await #expect(throws: NSError.self) { try await servers.use(account()) }
        #expect(servers.all.map(\.account.token) == ["old"] && store.entry(Keychain.old)?.token == "old")
        #expect(finder.asked.keys.allSatisfy { $0 == Self.ann } && finder.count("remove", Self.ann) == 0)
        try await until("the old session goes on") { if case .offline = servers.all[0].state { true } else { false } }

        // Without a place in Finder, a new account is of no use.
        store.fail()
        finder.failing = ["add"]
        await #expect(throws: (any Error).self) { try await servers.use(account("http://localhost:2")) }
        #expect(servers.all.count == 1 && store.names == [Keychain.old])

        // Signing out does all of it or says that it didn't.
        finder.failing = ["remove"]
        await #expect(throws: (any Error).self) { try await servers.signOut(servers.all[0]) }
        #expect(servers.all.count == 1 && store.names == [Keychain.old])
        finder.failing = []
        store.fail("forget")
        await #expect(throws: (any Error).self) { try await servers.signOut(servers.all[0]) }
        try await until("the place is back") { finder.known.map(\.id) == [Self.ann] }
        store.fail()
        try await servers.signOut(servers.all[0])
        #expect(servers.all.isEmpty && store.names.isEmpty && finder.known.isEmpty)
        #expect(servers.words == "Not signed in")
    }

    @Test func aLockedKeychainIsNotAnEmptyOne() async throws {
        let store = MemoryStore([Keychain.old: Self.old])
        store.fail("all")
        let servers = Servers(finder: FakeFinder(), store: store)
        #expect(servers.all.isEmpty && servers.words == "The keychain can’t be read")
        await #expect(throws: NSError.self) { try await servers.use(account()) }
        #expect(store.writes == 0)
        store.fail()
        #expect(try await servers.use(account()) == false, "known after all")
        #expect(servers.problem == nil && servers.all.map(\.id) == [Self.ann] && store.names == [Keychain.old])
        for sync in servers.all { await sync.stop() }
    }

    /// Changes that were never sent may be in it.
    @Test func aPlaceTheKeychainForgotIsFoundAgain() {
        let old = KnownPlace(id: Self.ann, name: "files.example.com")
        let ann = account("https://files.example.com"), other = account("https://files.example.org")
        #expect(ann.settled(among: [], [old]).id == Self.ann)
        #expect(other.settled(among: [], [old]).id == other.ownPlace, "the same ID, on another server")
        #expect(ann.settled(among: [ann], [old]).id == ann.ownPlace, "that one is taken")
        let renamed = KnownPlace(id: ann.ownPlace, name: "files.example.com (Ann Berg)")
        #expect(ann.settled(among: [], [renamed]).name == renamed.name, "and isn't renamed")
    }

    // MARK: Links

    @Test func linksOnlyEverShow() async throws {
        let item = String(repeating: "a1", count: 16)
        for link in [AppLink(.history, item: item, server: "x y&z"), AppLink(.history, item: nil, server: "s"), AppLink(.history, item: item, server: nil)] {
            #expect(AppLink(link.url) == link)
        }
        #expect(AppLink(.history, item: item, server: nil).url.absoluteString == "filgruvan://history/\(item)", "as before")
        #expect(AppLink(URL(string: "filgruvan://history/../../api")!)?.item == nil)
        #expect(AppLink(URL(string: "filgruvan://sign-out/\(item)")!) == nil && AppLink(URL(string: "https://history/\(item)")!) == nil)

        let share = AppLink(.share, item: item, server: "s")
        #expect(share.url.absoluteString == "filgruvan://share/\(item)?server=s" && AppLink(share.url) == share)

        let servers = Servers(finder: FakeFinder(), store: MemoryStore([Keychain.old: Self.old]))
        try await servers.use(account("http://localhost:2"))
        let second = try #require(servers.all.first { $0.id != Self.ann })
        servers.open(AppLink(.share, item: item, server: second.id).url)
        #expect(servers.toShare?.item == item && servers.sharingOn === second && servers.past == nil)
        servers.open(AppLink(.share, item: item, server: nil).url)
        #expect(servers.sharingOn == nil, "without a server, it could be about another folder")
        servers.open(AppLink(.share, item: nil, server: second.id).url)
        #expect(servers.toShare?.server == nil, "there is no sharing everything")
        servers.open(AppLink(.history, item: item, server: second.id).url)
        #expect(servers.past?.item == item && servers.shown === second)
        servers.open(AppLink(.history, item: item, server: "gone").url)
        #expect(servers.shown == nil, "better nothing than something of another server")
        servers.open(URL(string: "filgruvan://history/all")!)
        #expect(servers.past?.item == nil && servers.shown === servers.active.first)
        servers.open(AppLink(.timeline, item: item, server: second.id).url)
        #expect(servers.toFollow?.item == item && servers.timelineOn === second && servers.past?.item == nil)
        servers.open(AppLink(.timeline, item: item, server: "gone").url)
        #expect(servers.timelineOn == nil)
        servers.open(AppLink(.timeline, item: nil, server: second.id).url)
        #expect(servers.toFollow?.server == "gone", "only one file has a timeline")
        for sync in servers.all { await sync.stop() }
    }
}

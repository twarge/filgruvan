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
    /// Fails the next time only, as when macOS's own service crashes.
    var interrupted: CocoaError.Code?
    /// What was asked of each place.
    var asked: [String: [String]] = [:]
    var pending: [String: [Pending]] = [:]
    var transfers: [String: Progress] = [:]
    /// Places with something that the server hasn't heard of.
    var unsent: Set<String> = []

    init(_ known: [KnownPlace] = []) { self.known = known }

    func places() async throws -> [KnownPlace] { known }
    func place(for account: Account) -> any Place { FakePlace(id: account.id, name: account.name, owner: account.ownPlace, finder: self) }
    func count(_ what: String, _ id: String) -> Int { asked[id, default: []].count { $0 == what } }

    struct FakePlace: Place {
        let id: String, name: String, owner: String, finder: FakeFinder

        private func ask(_ what: String) throws {
            finder.asked[id, default: []].append(what)
            if finder.failing.contains(what) { throw NSFileProviderError(.providerNotFound) }
        }

        func add() async throws {
            try ask("add")
            if let code = finder.interrupted {
                finder.interrupted = nil
                throw CocoaError(code)
            }
            let place = KnownPlace(id: id, name: name, owner: owner)
            if let index = finder.known.firstIndex(where: { $0.id == id }) {
                finder.known[index] = KnownPlace(id: id, name: name, holdsFolders: finder.known[index].holdsFolders, owner: owner)
            } else { finder.known.append(place) }
        }

        func rest() async throws { try ask("rest") }

        func remove(mayLose: Bool) async throws -> URL? {
            try ask("remove")
            finder.known.removeAll { $0.id == id }
            return nil
        }

        func takeFolders(into folder: String) async throws {
            try ask("take \(folder)")
            for index in finder.known.indices { finder.known[index].holdsFolders = finder.known[index].id == id }
        }

        func giveFoldersBack() async throws {
            try ask("give")
            for index in finder.known.indices where finder.known[index].id == id { finder.known[index].holdsFolders = false }
        }

        func progress(_ kind: Progress.FileOperationKind) -> Progress? { kind == .uploading ? finder.transfers[id] : nil }
        func refresh() async throws { try ask("refresh") }
        func retry() async { try? ask("retry") }
        func pending() async throws -> [Pending] { finder.pending[id] ?? [] }
        func isAllSent(within seconds: Double) async -> Bool { !finder.unsent.contains(id) }
        func url(of item: NSFileProviderItemIdentifier) async -> URL? { nil }
        var copies: any Copies { FakeCopies() }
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
        for (address, name) in [
            ("https://files.twinleaf.com", "Twinleaf"), ("https://FILES.twarge.com:8443", "Twarge"), ("https://example.com", "Example"),
            ("https://files.example.co.uk", "Example"), ("https://a.b.my-firm.se", "My-firm"),
            // Nothing in these to call it by.
            ("http://localhost:8443", "localhost port 8443"), ("https://192.168.1.20", "192.168.1.20"), ("https://[fd00::1]", "fd00--1"),
            ("https://nas", "nas"), ("https://files.ab.com", "files.ab.com"), ("https://files.xn--bcher-kva.example", "files.xn--bcher-kva.example"),
        ] { #expect(account(address).ownName(besides: []) == name) }
        let one = account("https://files.example.com")
        #expect(one.ownName(besides: ["example"]) == "files.example.com", "another server's")
        #expect(one.ownName(besides: ["Example", "Files.Example.com"]) == "files.example.com (Ann Berg)")
        #expect(one.ownName(besides: ["Example", "files.example.com", "files.example.com (ann berg)"]) == "files.example.com (Ann Berg) 2")
        #expect(one.ownName(besides: [], sharing: true) == "Example (Ann Berg)")
        #expect(one.ownName(besides: ["Example (Ann Berg)"], sharing: true) == "files.example.com (Ann Berg)")
        // It becomes a folder's name, and the server says what people are called.
        let odd = account("https://files.example.com", name: "../a:b\n" + String(repeating: "x", count: 500)).ownName(besides: [], sharing: true)
        #expect(!odd.contains { "/:\n".contains($0) } && odd.count < 100)
        #expect(account("https://files.example.com", name: "").ownName(besides: ["Example"], sharing: true) == "files.example.com")

        // As when signing in. One from before stays what it is.
        let before = one.at("p", named: "files.example.com"), bob = account("https://files.example.com", "bob", name: "Bob Lind")
        #expect(bob.settled(among: [before], []).name == "Example (Bob Lind)")
        #expect(one.settled(among: [], []).name == "Example" && one.settled(among: [], []).fullName == "Example (files.example.com)")
    }

    // MARK: Signing in and out

    @Test func someoneElseOnTheSameServerIsBesideTheFirst() async throws {
        let (store, finder) = (MemoryStore([Keychain.old: Self.old]), FakeFinder())
        let servers = Servers(finder: finder, store: store)
        #expect(try await servers.use(account("http://localhost:1", "bob", name: "Bob Lind")))
        #expect(servers.all.map(\.account.user.name) == ["Ann Berg", "Bob Lind"])
        #expect(servers.all.map(\.account.name) == ["localhost", "localhost port 1 (Bob Lind)"])
        #expect(finder.count("remove", Self.ann) == 0)

        try await servers.signOut(servers.all[1])
        #expect(servers.all.map(\.id) == [Self.ann] && store.names == [Keychain.old] && finder.known.map(\.id) == [Self.ann])
        for sync in servers.all { await sync.stop() }
    }

    /// Everyone has another ID there. No one else has come, so no name has to
    /// say whose the place is.
    @Test func aServerSetUpAnewIsNotSharedWithOneself() async throws {
        func someone(_ id: String, _ name: String, _ email: String) -> Account {
            Account(address: URL(string: "https://files.example.invalid")!, token: id, user: .init(id: id, name: name, email: email))
        }
        let (store, finder) = (MemoryStore(), FakeFinder())
        let servers = Servers(finder: finder, store: store)
        try await servers.use(someone("before", "Ann Berg", "ann@example.com"))
        // As when the server ends the session: it stays in the list.
        let before = servers.all[0]
        try await before.signOut()
        #expect(before.isGone && servers.all.count == 1)

        // If it can't be used, the old one is still there to sign in to.
        finder.failing = ["add"]
        await #expect(throws: (any Error).self) { try await servers.use(someone("after", "Ann Berg", "Ann@Example.com")) }
        #expect(servers.all.map(\.id) == [before.id])
        finder.failing = []

        #expect(try await servers.use(someone("after", "Ann Berg", "Ann@Example.com")))
        #expect(servers.all.map(\.account.name) == ["Example"] && servers.all[0].account.user.id == "after")
        #expect(finder.known.map(\.name) == ["Example"])

        // Someone else is, also where the first was signed out.
        try await servers.all[0].signOut()
        try await servers.use(someone("bob", "Bob Lind", "bob@example.com"))
        #expect(servers.all.map(\.account.name) == ["Example", "Example (Bob Lind)"])

        // One still in use never makes way, whatever its address says.
        try await servers.use(someone("double", "Bob Lind", "bob@example.com"))
        #expect(servers.all.count == 3 && servers.all.contains { $0.account.user.id == "bob" })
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

    /// The name can't tell any more whose an old place is.
    @Test func aRenamedPlaceTheKeychainForgotIsFoundAgain() {
        let ann = account("https://files.example.com"), other = account("https://files.example.org")
        let work = KnownPlace(id: Self.ann, name: "Work", owner: ann.ownPlace)
        let found = ann.settled(among: [], [work])
        #expect(found.id == Self.ann && found.name == "Work")
        #expect(other.settled(among: [], [work]).id == other.ownPlace)
        let misleading = KnownPlace(id: Self.ann, name: "files.example.org", owner: ann.ownPlace)
        #expect(other.settled(among: [], [misleading]).id == other.ownPlace, "it says whose it is")
        #expect(ann.domain.userInfo?[Account.owner] as? String == ann.ownPlace)
    }

    // MARK: Names in Finder

    @Test func theServerSaysTheName() {
        let ann = account("https://files.example.com").at("x", named: "Example")
        #expect(ann.name(as: "Work", besides: [], sharing: false) == "Work")
        #expect(ann.name(as: "Example", besides: ["Work"], sharing: true) == "Example", "it has that name")
        #expect(ann.name(as: "Work", besides: ["work"], sharing: false) == "files.example.com", "another server's")
        #expect(ann.name(as: "Work", besides: ["Work"], sharing: true) == "Work (Ann Berg)")
        #expect(ann.at("x", named: "Work (Ann Berg)").name(as: "Work", besides: ["Work"], sharing: true) == "Work (Ann Berg)")
        #expect(ann.name(as: "../a:b", besides: [], sharing: false) == "..-a-b")
        #expect(ann.name(as: " ", besides: [], sharing: false) == "Example")
        var new = account("https://files.example.com")
        new.given = "Work"
        #expect(new.settled(among: [], []).title == "Work")
        #expect(new.settled(among: [], [KnownPlace(id: new.ownPlace, name: "Old", owner: new.ownPlace)]).given == nil, "that place has yet to get it")
    }

    @Test func aNewNameShowsAndStays() async throws {
        let (store, finder) = (MemoryStore([Keychain.old: Self.old]), FakeFinder())
        let servers = Servers(finder: finder, store: store)
        try await servers.use(account("http://localhost:2"))
        let (sync, other) = (servers.all[0], servers.all[1])
        #expect(sync.id == Self.ann && sync.account.fullName == "localhost")

        try await sync.takeName?(" Work ")
        #expect(sync.account.name == "Work" && sync.account.fullName == "Work (localhost port 1)")
        #expect(finder.known.first { $0.id == Self.ann }?.name == "Work" && finder.count("remove", Self.ann) == 0)
        #expect(store.entry(Keychain.old)?.title == "Work" && store.entry(Keychain.old)?.token == "old" && store.names.count == 2)
        #expect(servers.all.map(\.account.name) == ["localhost port 2", "Work"], "sorted anew")
        try await other.takeName?("work")
        #expect(other.account.name == "localhost port 2" && other.account.given == "work", "only one can have it")

        // Signing in again, also after the server ended the session.
        #expect(try await servers.use(account()) == false)
        #expect(sync.account.name == "Work" && sync.account.token == "new" && sync.account.given == " Work ")
        #expect(store.entry(Keychain.old)?.title == "Work")
        for sync in servers.all { await sync.stop() }

        // The app starts again, and gives the place the name it has.
        let again = Servers(finder: finder, store: store)
        #expect(again.all.map(\.account.name) == ["localhost port 2", "Work"])
        try await until("the place is made sure of") { finder.count("add", Self.ann) == 4 }
        #expect(finder.known.first { $0.id == Self.ann }?.name == "Work")
        // Said again, it is no reason to bother macOS.
        try await again.all[1].takeName?("Work")
        #expect(finder.count("add", Self.ann) == 4 && again.all[1].account.given == "Work")
        for sync in again.all { await sync.stop() }
    }

    /// The menu asks, and the account window does it, once.
    @Test func signingInAgainNeedsNoTyping() async throws {
        let servers = Servers(finder: FakeFinder(), store: MemoryStore([Keychain.old: Self.old]))
        #expect(servers.takeSignIn() == nil)
        servers.signIn(to: servers.all[0])
        #expect(servers.toSignIn == servers.all[0].account.typed)
        #expect(servers.takeSignIn().flatMap(Server.address(from:)) == servers.all[0].account.address)
        #expect(servers.takeSignIn() == nil, "a window that opens later leaves it alone")
        await servers.all[0].stop()
    }

    @Test func aFailedRenameKeepsTheOldName() async throws {
        let (store, finder) = (MemoryStore([Keychain.old: Self.old]), FakeFinder())
        let servers = Servers(finder: finder, store: store)
        let sync = servers.all[0]
        try await until("the place is there") { finder.known.count == 1 }
        finder.failing = ["add"]
        await #expect(throws: (any Error).self) { try await sync.takeName?("Work") }
        finder.failing = []
        store.fail("save")
        await #expect(throws: NSError.self) { try await sync.takeName?("Work") }
        #expect(sync.account.name == "localhost" && finder.known[0].name == "localhost" && store.entry(Keychain.old)?.title == nil)
        store.fail()
        for (code, name) in [(CocoaError.Code.xpcConnectionInterrupted, "Work"), (.xpcConnectionInvalid, "Home")] {
            finder.interrupted = code
            try await sync.takeName?(name)
            #expect(finder.interrupted == nil && sync.account.name == name && finder.known[0].name == name)
        }
        await sync.stop()
    }

    // MARK: Turning one off

    private func isOffline(_ sync: Sync) -> Bool { if case .offline = sync.state { true } else { false } }

    @Test func oneThatIsOffStaysOffAndSignedIn() async throws {
        let (store, finder) = (MemoryStore([Keychain.old: Self.old]), FakeFinder())
        let servers = Servers(finder: finder, store: store)
        try await servers.use(account("http://localhost:2"))
        let (sync, other) = (servers.all[0], servers.all[1])
        try await until("they look for their servers") { isOffline(sync) && isOffline(other) }

        try await sync.turnOff()
        #expect(sync.state == .off && sync.words == "Turned off" && !sync.needsAttention && !sync.isTurning)
        #expect(finder.count("rest", Self.ann) == 1 && finder.count("remove", Self.ann) == 0)
        #expect(store.entry(Keychain.old)?.isOff == true, "the extension has to know")
        #expect(store.names.count == 2 && servers.all.count == 2 && servers.active.map(\.id) == [other.id])
        // Whatever the system says of it meanwhile, it stays so.
        let asked = finder.asked[Self.ann]
        finder.pending[Self.ann] = [Pending(id: "1", name: "a", isFolder: false)]
        await sync.placesChanged()
        await sync.lookAtPending()
        await sync.tryAgain()
        try await sync.turnOff()
        #expect(sync.state == .off && sync.pending.isEmpty && finder.count("rest", Self.ann) == 1)
        #expect(finder.asked[Self.ann]?.filter { $0 != "retry" } == asked, "nothing was asked of it")
        #expect(await sync.check() == "Turned off")
        for sync in servers.all { await sync.stop() }

        // Also when the app starts again.
        let adds = finder.count("add", Self.ann)
        let again = Servers(finder: finder, store: store)
        #expect(again.all.map(\.state) == [.off, .connecting])
        try await until("the other goes on") { isOffline(again.all[1]) }
        #expect(again.all[0].state == .off && finder.count("add", Self.ann) == adds)

        // And when an iPhone shows the app again.
        for sync in again.all { await sync.stop() }
        again.resume()
        try await until("the other goes on again") { isOffline(again.all[1]) }
        #expect(again.all[0].state == .off && finder.count("add", Self.ann) == adds)

        // If the place can't come back, it is still off.
        finder.failing = ["add"]
        await #expect(throws: (any Error).self) { try await again.all[0].turnOn() }
        #expect(again.all[0].state == .off && again.active.count == 1 && store.entry(Keychain.old)?.isOff == true)
        finder.failing = []
        try await again.all[0].turnOn()
        try await until("it goes on") { isOffline(again.all[0]) }
        #expect(finder.count("add", Self.ann) > adds && again.active.count == 2 && store.entry(Keychain.old)?.isOff == nil)
        for sync in again.all { await sync.stop() }
        let last = Servers(finder: finder, store: store)
        #expect(last.all.map(\.state) == [.connecting, .connecting])
        for sync in last.all { await sync.stop() }
    }

    @Test func whatFailsIsAsItWas() async throws {
        let (store, finder) = (MemoryStore([Keychain.old: Self.old]), FakeFinder())
        let servers = Servers(finder: finder, store: store)
        let sync = servers.all[0]
        finder.failing = ["rest"]
        await #expect(throws: NSFileProviderError.self) { try await sync.turnOff() }
        #expect(sync.state != .off && !sync.isTurning && store.entry(Keychain.old)?.isOff == nil)
        try await until("it goes on as before") { isOffline(sync) }
        finder.failing = []
        store.fail("save")
        await #expect(throws: NSError.self) { try await sync.turnOff() }
        #expect(sync.state != .off && finder.count("rest", Self.ann) == 1, "only once the extension can know")
        store.fail()

        // It stays off if signing out fails, and signed in.
        try await sync.turnOff()
        finder.failing = ["remove"]
        await #expect(throws: (any Error).self) { try await servers.signOut(sync) }
        #expect(sync.state == .off && servers.all.count == 1 && store.entry(Keychain.old)?.isOff == true)
        await sync.stop()
    }

    /// The system then keeps what waits, and has it sent later.
    @Test func theExtensionLeavesTheServerAlone() throws {
        let on = account(), off = on.turned(off: true)
        #expect(throws: Never.self) { try FilesExtension(account: { on }, temporaryFolder: { .temporaryDirectory }).server() }
        let error = #expect(throws: NSFileProviderError.self) { try FilesExtension(account: { off }, temporaryFolder: { .temporaryDirectory }).server() }
        #expect(error?.code == .serverUnreachable && error?.localizedDescription == "localhost is turned off in Filer.")
        #expect(providerError(try #require(error)).localizedDescription == error?.localizedDescription)
        // An account from before there was this is on.
        #expect(try JSONDecoder().decode(Account.self, from: Data(Self.old.utf8)).isOff == nil)
        #expect(try JSONDecoder().decode(Account.self, from: JSONEncoder().encode(off)) == off)
    }

    /// Whoever signs in there, or out, wants it to be so.
    @Test func signingInTurnsItOnAndSigningOutForgets() async throws {
        let (store, finder) = (MemoryStore([Keychain.old: Self.old]), FakeFinder())
        let servers = Servers(finder: finder, store: store)
        try await servers.all[0].turnOff()
        #expect(servers.status == .offline, "no warning, though there is no other")
        #expect(try await servers.use(account()) == false)
        #expect(servers.all[0].state != .off)
        try await servers.all[0].turnOff()
        try await servers.signOut(servers.all[0])
        #expect(servers.all.isEmpty && store.names.isEmpty && finder.known.isEmpty)
        try await servers.use(account())
        #expect(servers.all[0].state != .off)
        for sync in servers.all { await sync.stop() }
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
        servers.open(AppLink(.label, item: item, server: second.id).url)
        #expect(servers.toLabel?.item == item && servers.labellingOn === second && servers.past == nil)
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

@Suite struct TurnsTests {
    private actor Count {
        var now = 0, most = 0
        func enter() { now += 1; most = max(most, now) }
        func leave() { now -= 1 }
    }

    @Test func onlySoManyGoToAServerAtOnce() async throws {
        let (turns, one, other) = (Turns(most: 3), URL(string: "https://one")!, URL(string: "https://two")!)
        let count = Count()
        await withTaskGroup(of: Void.self) { group in
            for n in 0..<40 {
                group.addTask {
                    // What fails has to give its turn back as well.
                    try? await turns.take(one) {
                        await count.enter()
                        try? await Task.sleep(for: .milliseconds(2))
                        await count.leave()
                        if n % 3 == 0 { throw URLError(.timedOut) }
                    }
                }
            }
        }
        #expect(await count.most == 3)
        #expect(await count.now == 0)
        // One server that doesn't answer doesn't hold up another.
        try await turns.take(one) {
            try await turns.take(one) { try await turns.take(one) { try await turns.take(other) {} } }
        }
    }
}

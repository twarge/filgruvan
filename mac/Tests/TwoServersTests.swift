import FileProvider
import Foundation
import Network
import Synchronization
import Testing

/// Stands between the app and a development server. It can be cut, and it
/// remembers which tokens came by.
final class Wire: Sendable {
    private let listener: NWListener
    private let target: NWEndpoint.Port
    private let state = Mutex((isCut: false, open: [NWConnection](), seen: Set<String>()))
    private static let queue = DispatchQueue(label: "wire")

    init(to port: Int) async throws {
        target = NWEndpoint.Port(rawValue: UInt16(port))!
        listener = try NWListener(using: .tcp, on: .any)
        listener.newConnectionHandler = { [weak self] in self?.accept($0) }
        await withCheckedContinuation { done in
            listener.stateUpdateHandler = { if case .ready = $0 { done.resume() } }
            listener.start(queue: Self.queue)
        }
    }

    deinit { listener.cancel() }

    var address: URL { URL(string: "http://localhost:\(listener.port!.rawValue)")! }
    var tokens: Set<String> { state.withLock { $0.seen } }

    func cut() {
        for connection in state.withLock({ state in defer { state.open = [] }; state.isCut = true; return state.open }) { connection.forceCancel() }
    }

    func mend() { state.withLock { $0.isCut = false } }

    private func accept(_ client: NWConnection) {
        let server = NWConnection(host: "127.0.0.1", port: target, using: .tcp)
        let isOpen = state.withLock { state in
            if !state.isCut { state.open += [client, server] }
            return !state.isCut
        }
        guard isOpen else { return client.forceCancel() }
        for connection in [client, server] { connection.start(queue: Self.queue) }
        pass(from: client, to: server) { [weak self] data in
            let found = String(decoding: data, as: UTF8.self).matches(of: /[Bb]earer ([^\r\n]+)/).map { String($0.1) }
            self?.state.withLock { $0.seen.formUnion(found) }
        }
        pass(from: server, to: client) { _ in }
    }

    private func pass(from one: NWConnection, to other: NWConnection, _ look: @escaping @Sendable (Data) -> Void) {
        one.receive(minimumIncompleteLength: 1, maximumLength: 1 << 16) { data, _, isDone, error in
            if let data { look(data); other.send(content: data, completion: .idempotent) }
            if isDone || error != nil { one.cancel(); other.cancel() } else { self.pass(from: one, to: other, look) }
        }
    }
}

/// The app against two servers at once. `make test-live` starts both, and says
/// here who is signed in: Ann on the first, and on the second Ann, Ann once
/// more, and Bob.
@MainActor @Suite(.serialized, .enabled(if: Live.account != nil && Live.other("SECOND") != nil)) final class TwoServersTests {
    let store = MemoryStore()
    let finder = FakeFinder()
    let (one, two): (Wire, Wire)
    let (first, second): (Account, Account)

    init() async throws {
        (first, second) = (try #require(Live.account), try #require(Live.other("SECOND")))
        one = try await Wire(to: first.address.port!)
        two = try await Wire(to: second.address.port!)
    }

    private func by(_ wire: Wire, _ account: Account, title: String? = nil) -> Account {
        Account(address: wire.address, token: account.token, user: account.user, title: title)
    }

    /// As the app before there could be several left it, and the second added.
    private func both() async throws -> (Servers, Sync, Sync) {
        struct Old: Encodable { let address: URL, token: String, user: Account.User }
        let old = try JSONEncoder().encode(Old(address: one.address, token: first.token, user: first.user))
        store.contents.withLock { $0.entries = [Keychain.old: old] }
        finder.known = [KnownPlace(id: first.user.id, name: "localhost")]
        let servers = Servers(finder: finder, store: store)
        try await servers.use(by(two, second))
        let (a, b) = (try #require(servers.all.first { $0.id == first.user.id }), try #require(servers.all.first { $0.id != first.user.id }))
        try await until("both are connected") { a.state == .connected && b.state == .connected }
        // Both servers give their drive the same name, and only one can have it.
        try await until("both have the server's name") { a.account.given == "localhost" && b.account.given == "localhost" }
        #expect(a.account.name == "localhost" && b.account.name == "localhost port \(two.address.port!)")
        #expect(store.entry(Keychain.old)?.token == first.token && finder.count("remove", a.id) == 0)
        return (servers, a, b)
    }

    private func end(_ servers: Servers) async { for sync in servers.all { await sync.stop() } }

    private func driver(_ sync: Sync) -> FilesExtension {
        let account = sync.account
        return FilesExtension(account: { account }, temporaryFolder: { .temporaryDirectory })
    }

    private func file(_ name: String, _ text: String, on driver: FilesExtension) async throws -> Item {
        let space = try #require(try await driver.list(.rootContainer).first).id
        return try await driver.create(Live.item("\(name) \(UUID().uuidString).txt", in: space), Data(text.utf8)).item
    }

    @Test func eachHearsOnlyOfItsOwn() async throws {
        let (servers, a, b) = try await both()
        try await until("the first news are over") { finder.count("refresh", a.id) > 0 && finder.count("refresh", b.id) > 0 }
        let before = finder.count("refresh", a.id)
        let made = try await file("b", "on the second", on: driver(b))
        let heard = finder.count("refresh", b.id)
        try await until("the second hears") { finder.count("refresh", b.id) > heard || heard > 1 }
        #expect(finder.count("refresh", a.id) == before)
        #expect(try await driver(b).fetch(made.id).0 == Data("on the second".utf8))
        await #expect(throws: NSFileProviderError(.noSuchItem)) { try await driver(a).fetch(made.id) }
        #expect(one.tokens == [first.token] && two.tokens == [second.token], "a token is for its own server alone")
        await end(servers)
    }

    /// As Siri and Shortcuts ask.
    @Test func filesAreFoundOnBoth() async throws {
        let (servers, a, b) = try await both()
        let word = "w\(UUID().uuidString.prefix(8))"
        let here = try await file(word, "here", on: driver(a)), there = try await file("My \(word)", "there", on: driver(b))
        let finds = try await servers.find(word)
        #expect(finds.found.map(\.item.id) == [here.id, there.id] && finds.silent.isEmpty, "the name that starts so comes first")
        #expect(finds.found.map(\.server) == [a.id, b.id] && finds.found[0].path.last?.name == here.name)
        let files = servers.entities(finds.found)
        #expect(files.map(\.link.port) == [one.address.port, two.address.port] && files[0].folder == "My Files")
        #expect(try await servers.tops().map(\.server).contains(b.id))

        let parts = try #require(FileEntity.parts(of: files[1].id))
        #expect(try await servers.look(up: parts.item, on: parts.server)?.item.name == there.name)
        #expect(try await servers.look(up: parts.item, on: a.id) == nil, "the first server doesn't have it")
        try await b.account.server.call("PATCH", "/api/items/\(there.id)", body: Patch(base: there.contentRev, seen: there.metaRev, trashed: true), as: Item.self)
        #expect(try await servers.look(up: parts.item, on: parts.server) == nil)

        #expect(try await servers.check() == (true, "Everything is synced."))
        finder.pending = [b.id: [Pending(id: "x", name: "x", isFolder: false)]]
        #expect(try await servers.check() == (false, "\(b.account.name): Syncing 1 item…"))
        finder.pending = [:]
        finder.unsent = [a.id]
        #expect(try await servers.check() == (false, "\(a.account.name): Still syncing…"))
        two.cut()
        let left = try await servers.find(word)
        #expect(left.found.map(\.item.id) == [here.id] && left.silent == [b.account.name])
        await end(servers)
    }

    @Test func oneFailsAndTheOtherGoesOn() async throws {
        let (servers, a, b) = try await both()
        finder.pending = [b.id: [Pending(id: "x", name: "x", isFolder: false)]]
        let retried = finder.count("retry", b.id)
        one.cut()
        try await until("the first is offline") { if case .offline = a.state { true } else { false } }
        #expect(b.state == .connected && a.status == .offline)
        #expect(servers.words == "localhost: The server can’t be reached")
        let heard = finder.count("refresh", b.id)
        let made = try await file("still", "works", on: driver(b))
        try await until("the second still hears") { finder.count("refresh", b.id) > heard }
        #expect(try await driver(b).fetch(made.id).0 == Data("works".utf8))
        await b.lookAtPending()
        #expect(b.pending.count == 1 && a.pending.isEmpty)
        #expect(servers.status == .syncing(up: false, down: false), "which way isn't known")
        #expect(finder.count("remove", a.id) == 0 && store.names.count == 2)

        one.mend()
        await a.tryAgain()
        try await until("the first is back") { a.state == .connected }
        #expect(finder.count("retry", b.id) == retried && b.state == .connected, "which is no matter to the second")
        try await until("nothing is left there") { a.status == .synced }
        await end(servers)
    }

    @Test func oneSessionEndsAndTheOtherGoesOn() async throws {
        let (servers, a, b) = try await both()
        // The same person again: another session, the same place.
        let again = try #require(Live.other("AGAIN"))
        #expect(try await servers.use(by(two, again)) == false)
        #expect(servers.all.count == 2 && b.account.token == again.token && finder.count("remove", b.id) == 0)
        try await until("it goes on") { b.state == .connected }
        #expect(store.entry(b.id)?.token == again.token)

        // Ended from elsewhere.
        try await again.server.call("POST", "/auth/logout")
        two.cut()
        two.mend()
        try await until("the second is over") { b.state == .ended && b.isGone }
        #expect(finder.known.map(\.id) == [a.id] && store.names == [Keychain.old])
        #expect(a.state == .connected && a.account.token == first.token && servers.status == .problem)
        #expect(servers.active.map(\.id) == [a.id])
        _ = try await file("still", "works", on: driver(a))

        // And back, to where it was.
        #expect(try await servers.use(by(two, second)))
        try await until("it is back") { b.state == .connected }
        #expect(finder.known.contains { $0.id == b.id } && store.entry(b.id)?.token == second.token && servers.all.count == 2)
        #expect(one.tokens == [first.token] && two.tokens == [second.token, again.token])
        await end(servers)
    }

    /// Someone names the second server's drive on the web.
    @Test func anAdministratorNamesTheDrive() async throws {
        struct New: Encodable { let name: String? }
        let (servers, a, b) = try await both()
        let administrator = try await Browser(second.server, as: "ann berg")
        func name(_ name: String?) async throws {
            try await administrator.call("PUT", "/api/admin/drive-name", JSONEncoder().encode(New(name: name)))
            two.cut() // It asks each time it connects.
            two.mend()
        }
        do {
            let upload = Progress(totalUnitCount: 100)
            upload.completedUnitCount = 40
            finder.transfers[b.id] = upload
            await b.stop()
            b.start()
            try await until("it sends something") { b.state == .connected && b.uploads?.fraction != nil }
            let adds = finder.count("add", b.id)
            try await name("Work")
            try await Task.sleep(for: .seconds(3))
            #expect(finder.count("add", b.id) == adds && b.account.given == "localhost", "macOS would break off what is on its way")

            upload.completedUnitCount = 100
            try await until("that is sent") { b.uploads?.fraction == nil }
            await b.lookAtPending() // As when macOS says that nothing waits.
            finder.transfers[b.id] = nil
            try await until("it has the name") { b.account.name == "Work" }
            #expect(finder.known.first { $0.id == b.id }?.name == "Work" && store.entry(b.id)?.title == "Work")
            #expect(a.account.name == "localhost" && finder.count("remove", b.id) == 0)
        } catch {
            try? await name(nil)
            throw error
        }
        try await name(nil)
        try await until("it goes by the address again") { b.account.given == "localhost" }
        await end(servers)
    }

    @Test func twoPeopleOnOneServer() async throws {
        let (servers, a, b) = try await both()
        let bob = try #require(Live.other("OTHER"))
        #expect(try await servers.use(by(two, bob)))
        let c = try #require(servers.all.first { $0.account.user.id == bob.user.id })
        #expect(c.account.name == "localhost (Bob Lind)", "what the server calls it, and whose it is")
        try await until("all are connected") { servers.all.allSatisfy { $0.state == .connected } }
        let made = try await file("mine", "Ann's", on: driver(b))
        await #expect(throws: NSFileProviderError(.noSuchItem)) { try await driver(c).fetch(made.id) }

        try await servers.signOut(c)
        #expect(Set(servers.all.map(\.id)) == [a.id, b.id] && store.entry(c.id) == nil && finder.count("remove", b.id) == 0)
        #expect(try await driver(b).fetch(made.id).0 == Data("Ann's".utf8))
        await end(servers)
    }

    /// The development server suggests it.
    @Test func desktopAndDocumentsGoToOneServer() async throws {
        let (servers, a, b) = try await both()
        try await until("both servers offer it") { a.folders?.offer == .suggest && b.folders?.offer == .suggest }
        try await until("macOS may too") { a.account.takesFolders == true && b.account.takesFolders == true }
        #expect(finder.count("give", a.id) == 0 && !a.holdsFolders, "nothing happens unasked")

        let folder = try #require(a.folders?.folder)
        #expect(try await a.account.server.call("GET", "/api/spaces", as: Page.self).items.first { $0.name == "My Files" }?.id == folder)
        try await a.keepFolders(true)
        #expect(a.holdsFolders && !b.holdsFolders && finder.count("take \(folder)", a.id) == 1)
        // Its folders' paths would change.
        await #expect(throws: Account.BadName.self) { try await a.takeName?("Other") }

        try await a.keepFolders(false)
        #expect(!a.holdsFolders && finder.count("give", a.id) == 1)

        // Signing out gives them back before the files go, or doesn't happen.
        // Without a connection, the session stays for the other tests.
        try await a.keepFolders(true)
        one.cut()
        finder.failing = ["give"]
        await #expect(throws: (any Error).self) { try await servers.signOut(a) }
        #expect(finder.known.contains { $0.id == a.id } && store.contents.withLock { $0.entries[Keychain.old] } != nil)
        finder.failing = []
        try await servers.signOut(a)
        #expect(finder.asked[a.id]?.suffix(2) == ["give", "remove"])
        await end(servers)
    }

    @Test func macOSLearnsWhereTheyGo() async throws {
        let account = first
        let driver = FilesExtension(account: { account }, temporaryFolder: { .temporaryDirectory })
        let folder = try #require(try await DesktopAndDocuments.ask(first.server)?.folder)
        let answer: (Bool, Bool) = try await withCheckedThrowingContinuation { done in
            driver.getKnownFolderLocations(DesktopAndDocuments.both) { places, error in
                if let error { done.resume(throwing: error) } else { done.resume(returning: (places?.desktopLocation != nil, places?.documentsLocation != nil)) }
            }
        }
        #expect(answer == (true, true) && !folder.isEmpty)
    }

    @Test func linksFindTheRightServer() async throws {
        let (servers, a, b) = try await both()
        for (sync, text) in [(a, "one"), (b, "two")] {
            let item = try await file("linked", text, on: driver(sync)).id
            servers.open(AppLink(.history, item: item, server: sync.id).url)
            #expect(servers.shown === sync && servers.past?.item == item)
            // From before there could be several.
            let turn = servers.past!.turn
            servers.open(URL(string: "filgruvan://history/\(item)")!)
            try await until("its server is found") { servers.past!.turn > turn }
            #expect(servers.shown === sync && servers.past?.item == item)
            let history = History(server: sync.account.server)
            await history.open(item)
            #expect(history.problem == nil && history.selection == [item])
        }
        #expect(one.tokens == [first.token] && two.tokens == [second.token])
        await end(servers)
    }
}

extension Live {
    static func other(_ name: String) -> Account? {
        ProcessInfo.processInfo.environment["FILGRUVAN_\(name)"].flatMap { try? JSONDecoder().decode(Account.self, from: Data($0.utf8)) }
    }
}

/// Someone who administers a development server on the web, where its stand-in
/// for Pocket ID lets anyone in.
struct Browser {
    private let session = URLSession(configuration: .ephemeral)
    private let server: Server

    init(_ server: Server, as who: String) async throws {
        self.server = server
        for path in ["/auth/login", "/auth/admin"] {
            let asked = try await session.data(from: server.url(path)).1
            let answer = try #require(asked.url).appending(queryItems: [URLQueryItem(name: "as", value: who)])
            let back = try await session.data(from: answer).1
            #expect(back.url?.query() == nil, "it leads back without a problem")
        }
    }

    func call(_ method: String, _ path: String, _ body: Data) async throws {
        var request = URLRequest(url: server.url(path))
        (request.httpMethod, request.httpBody) = (method, body)
        request.setValue("1", forHTTPHeaderField: "x-filgruvan")
        request.setValue("application/json", forHTTPHeaderField: "content-type")
        let (data, response) = try await session.data(for: request)
        #expect((response as? HTTPURLResponse)?.statusCode == 200, "\(String(decoding: data, as: UTF8.self))")
    }
}

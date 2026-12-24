import FileProvider
import Foundation
import Synchronization
import Testing

/// A Mac's copies, without a Mac that has them.
final class FakeCopies: Copies {
    struct Contents {
        var all: [Copy] = []
        /// What can't be removed, and how often it is tried before it can.
        var stuck: [String: Int] = [:]
        var asked: [String] = []
    }
    let contents: Mutex<Contents>

    init(_ all: [Copy] = [], stuck: [String: Int] = [:]) { contents = Mutex(Contents(all: all, stuck: stuck)) }

    var asked: [String] { contents.withLock { $0.asked } }
    var ids: [String] { contents.withLock { $0.all.map(\.id) } }
    func all() async throws -> [Copy] { contents.withLock { $0.all } }
    func download(_ id: String) async throws { contents.withLock { $0.asked.append("download \(id)") } }
    func refresh() async throws { contents.withLock { $0.asked.append("refresh") } }

    func remove(_ id: String) async throws {
        try contents.withLock { now in
            now.asked.append("remove \(id)")
            // As the system does it: one after the other, until one can't go.
            var line = [id], next = 0
            while next < line.count {
                line += now.all.filter { $0.parent == line[next] }.map(\.id)
                next += 1
            }
            for one in line.reversed() {
                if let left = now.stuck[one], left > 0 {
                    now.stuck[one] = left - 1
                    throw NSError(domain: NSCocoaErrorDomain, code: 256)
                }
                now.all.removeAll { $0.id == one }
            }
        }
    }
}

private func item(_ id: String = "f1", _ keep: Bool? = nil, trashed: Int64? = nil) -> Item {
    var item = Item(
        id: id, space: "s1", parent: "p1", name: "Plans \(id)", kind: .folder, size: 0, executable: false, contentRev: 3,
        metaRev: 5, created: 1_000, modified: 2_500, trashed: trashed, role: .editor, shared: false, attributes: nil)
    item.keep = keep
    return item
}

/// Settings that never reach the disk.
private final class Passing: UserDefaults {
    private var all: [String: Any] = [:]
    override func dictionary(forKey name: String) -> [String: Any]? { all[name] as? [String: Any] }
    override func set(_ value: Any?, forKey name: String) { all[name] = value }
}

/// A memory of its own for each test.
private func memory() -> KeptHere { KeptHere(Passing()) }

@MainActor @Suite struct KeepingTests {
    let nowhere = Server(address: URL(string: "http://localhost:1")!)

    // MARK: What the system is told

    @Test func onlyWhatThisMacTookOnStays() {
        let here = memory()
        let before = FileItem(item("f1", true), here, place: "a")
        #expect(before.contentPolicy == .downloadLazily && before.decorations == nil, "not before its size was looked at")
        here.take(["f1"], in: "a")
        let kept = FileItem(item("f1", true), here, place: "a")
        #expect(kept.contentPolicy == .downloadEagerlyAndKeepDownloaded && kept.decorations?.count == 1)
        #expect(kept.userInfo?["kept.inherited"] as? String == "yes")
        let without = FileItem(item("f1", false), here, place: "a"), plain = FileItem(item(), here, place: "a")
        #expect(without.contentPolicy == .downloadLazily && without.userInfo?["kept.inherited"] as? String == "no")
        #expect(plain.contentPolicy == .inherited && plain.userInfo?["kept.inherited"] == nil && plain.decorations == nil)
        #expect(Set([before, kept, plain].map(\.itemVersion.metadataVersion)).count == 3)
        #expect(!String(decoding: plain.itemVersion.metadataVersion, as: UTF8.self).contains("kept"), "nothing else looks changed")
        let thrown = FileItem(item("f1", true, trashed: 1), here, place: "a")
        #expect(thrown.contentPolicy == .inherited && thrown.decorations == nil)
        #expect(Container(.rootContainer).contentPolicy == .downloadLazily)
    }

    @Test func findersMenuOffersWhatThereIsToDo() throws {
        let plist = URL(filePath: #filePath).deletingLastPathComponent().appending(path: "../Support/Files-Info.plist")
        let info = try #require(NSDictionary(contentsOf: plist)?["NSExtension"] as? [String: Any])
        #expect(info["NSExtensionFileProviderAllowsUserControlledEviction"] as? Bool == false)
        let badges = try #require(info["NSFileProviderDecorations"] as? [[String: Any]])
        #expect(badges.contains { ($0["Identifier"] as? String)?.hasSuffix(".kept") == true })
        let actions = try #require(info["NSExtensionFileProviderActions"] as? [[String: String]])
        func offers(isDownloaded: Bool = false, _ info: [String: String] = [:], own: [String: String] = [:], trashed: Bool = false, type: String = "public.folder") throws -> [String] {
            let seen: [String: Any] = [
                "isTrashed": trashed, "typeIdentifier": type, "isDownloaded": isDownloaded, "userInfo": own, "resolvedUserInfo": info,
            ]
            return try ["Keep Downloaded", "Remove Download"].filter { name in
                let rule = try #require(actions.first { $0["NSExtensionFileProviderActionName"] == name }?["NSExtensionFileProviderActionActivationRule"])
                return NSPredicate(format: rule).evaluate(with: ["fileproviderItems": [seen]], substitutionVariables: nil)
            }
        }
        let kept = ["kept.inherited": "yes"]
        #expect(try offers() == ["Keep Downloaded"])
        #expect(try offers(isDownloaded: true) == ["Keep Downloaded", "Remove Download"])
        #expect(try offers(kept) == ["Remove Download"] && offers(isDownloaded: true, kept) == ["Remove Download"])
        #expect(try offers(["kept.inherited": "no"]) == ["Keep Downloaded"])
        #expect(try offers(isDownloaded: true, trashed: true).isEmpty && offers(isDownloaded: true, type: "public.symlink").isEmpty)
        #expect(try offers(isDownloaded: true, own: ["keep": "no"]).isEmpty, "the top")
    }

    @Test func eachPlaceHasItsOwn() {
        let here = memory()
        here.take(["1", "2"], in: "a")
        here.take(["3"], in: "b")
        #expect(here.taken(in: "a") == ["1", "2"] && here.contains("3", in: "b") && !here.contains("4", in: "a"))
        #expect(here.untold(in: "a") == ["1", "2"])
        here.acknowledge(here.offer(in: "a").receipt, in: "a")
        #expect(here.untold(in: "a").isEmpty && here.untold(in: "b") == ["3"])
        here.decline(["1"], in: "a")
        #expect(here.declined(in: "a") == ["1"] && here.untold(in: "a") == ["1"] && !here.contains("1", in: "a"))
        here.forget(place: "a")
        #expect(here.taken(in: "a").isEmpty && here.declined(in: "a").isEmpty && here.untold(in: "a").isEmpty)
        #expect(here.taken(in: "b") == ["3"])
    }

    @Test func sharedIDsStayWithTheirAccount() {
        let store = Passing()
        store.set(["same": "a"], forKey: "keptHere")
        let here = KeptHere(store)
        #expect(here.taken(in: "a") == ["same"] && here.taken(in: "b").isEmpty)
        here.part(from: [kept("same", 1)], in: "a")
        #expect(FileItem(item("same"), here, place: "a").contentPolicy == .downloadEagerlyAndKeepDownloaded)
        #expect(FileItem(item("same", true), here, place: "b").contentPolicy == .downloadLazily)
        here.take(["same"], in: "b")
        here.choose(["same": false], in: "a")
        #expect(FileItem(item("same"), here, place: "a").contentPolicy == .downloadLazily)
        #expect(FileItem(item("same", true), here, place: "b").contentPolicy == .downloadEagerlyAndKeepDownloaded)
        here.forget(place: "a")
        #expect(KeptHere(store).taken(in: "a").isEmpty && here.taken(in: "b") == ["same"])
    }

    @Test func replayUntilFileProviderReturnsTheReceipt() throws {
        let store = Passing(), here = KeptHere(store)
        let legacy = ChangeAnchor(NSFileProviderSyncAnchor(Data("server".utf8)))
        #expect(legacy.cursor == "server" && legacy.receipt == nil)
        here.take(["f"], in: "a")
        let first = here.offer(in: "a")
        let restarted = KeptHere(store)
        restarted.acknowledge(legacy.receipt, in: "a")
        let retry = restarted.offer(in: "a")
        #expect(first.ids == ["f"] && retry.ids == first.ids && retry.receipt != first.receipt)
        restarted.acknowledge(first.receipt, in: "a")
        #expect(restarted.untold(in: "a") == ["f"], "an obsolete reply cannot clear the retry")
        let accepted = ChangeAnchor(ChangeAnchor.make("server", retry.receipt))
        #expect(accepted.cursor == "server" && accepted.receipt == retry.receipt)
        restarted.acknowledge(accepted.receipt, in: "a")
        #expect(restarted.untold(in: "a").isEmpty)
        restarted.decline(["f"], in: "a")
        let declined = restarted.offer(in: "a")
        restarted.take(["f"], in: "a")
        restarted.acknowledge(declined.receipt, in: "a")
        #expect(restarted.untold(in: "a") == ["f"], "new decisions survive an outstanding reply")
    }

    @Test func onlyExplicitSignOutForgetsDeclines() async throws {
        let here = memory()
        here.decline(["f"], in: "a")
        here.pause(place: "a")
        let back = KeptFolders("a", FakeCopies(), here: here, disk: disk(90, of: 100))
        try await back.use([kept("f", 1)])
        #expect(here.declined(in: "a") == ["f"] && here.taken(in: "a").isEmpty)
        back.forget()
        #expect(here.declined(in: "a").isEmpty)
    }

    // MARK: A Mac with its own choice

    @Test func partingChangesNothingHere() {
        let here = memory()
        // This Mac goes along with f, but for x in it, and not with g.
        here.take(["f", "ended"], in: "a")
        here.decline(["g"], in: "a")
        here.acknowledge(here.offer(in: "a").receipt, in: "a")
        let all = [kept("f", 1, except: ["x"]), kept("g", 1, except: ["y"])]
        here.part(from: all, in: "a")
        #expect(here.isApart("a") && !here.isApart("b") && here.choices(in: "a") == ["f": true, "x": false])
        #expect(here.untold(in: "a") == ["f", "x", "g", "y", "ended"], "the system took some of them for left out")
        here.acknowledge(here.offer(in: "a").receipt, in: "a")
        #expect(here.untold(in: "a").isEmpty)
        // The server doesn't say any more what others do.
        #expect(FileItem(item("f"), here, place: "a").contentPolicy == .downloadEagerlyAndKeepDownloaded)
        #expect(FileItem(item("x"), here, place: "a").contentPolicy == .downloadLazily)
        for id in ["g", "y"] { #expect(FileItem(item(id), here, place: "a").contentPolicy == .inherited) }
        #expect(FileItem(item("f", trashed: 1), here, place: "a").contentPolicy == .inherited)

        here.choose(["f": nil, "x": nil, "z": true, "w": false], in: "a")
        #expect(here.choices(in: "a") == ["z": true, "w": false] && here.untold(in: "a") == ["f", "x", "z", "w"])
        here.choose(["w": true, "z": false], in: "a")
        #expect(here.choices(in: "a") == ["z": false, "w": true])

        here.join([kept("w", 1), kept("g", 1)], in: "a")
        #expect(!here.isApart("a") && here.taken(in: "a") == ["w"] && here.declined(in: "a") == ["g"])
        #expect(here.untold(in: "a").isSuperset(of: ["w", "z", "g"]))
        #expect(FileItem(item("z"), here, place: "a").contentPolicy == .inherited && FileItem(item("w", true), here, place: "a").decorations?.count == 1)
    }

    @Test func whatIsOnlyKnownHereOutlivesTheSession() {
        let here = memory()
        here.take(["1"], in: "a")
        here.pause(place: "a")
        #expect(here.taken(in: "a").isEmpty, "the server knows")
        here.take(["1"], in: "a")
        here.want(apart: true, "a")
        here.part(from: [kept("1", 1, except: ["2"])], in: "a")
        here.pause(place: "a")
        #expect(here.wantsApart("a") && here.isApart("a") && here.choices(in: "a") == ["1": true, "2": false])
        #expect(here.untold(in: "a") == ["1"])
        here.forget(place: "a")
        #expect(!here.wantsApart("a") && !here.isApart("a") && here.choices(in: "a").isEmpty)
    }

    @Test func withoutAServerTheWishIsRemembered() async {
        let here = memory()
        let folders = KeptFolders("a", FakeCopies(), here: here)
        #expect(folders.isSynced && folders.isOffered == nil)
        await folders.sync(false, nowhere)
        #expect(!folders.isSynced && here.wantsApart("a") && !here.isApart("a") && folders.problem != nil)
        #expect(!KeptFolders("a", FakeCopies(), here: here).isSynced, "also the next time")
    }

    @Test func nothingIsForgottenWhileApart() async throws {
        let copies = FakeCopies(), here = memory()
        here.take(["f", "g"], in: "a")
        here.part(from: [kept("f", 1), kept("g", 1)], in: "a")
        let folders = KeptFolders("a", copies, here: here, disk: disk(200, of: 1000))
        try await folders.use([kept("f", 1)])
        #expect(here.taken(in: "a") == ["f", "g"] && !folders.needsChoice, "it may be in the trash, and come back")
    }

    // MARK: Remove Download

    private static let tree = [
        Copy(id: "f", parent: "own", name: "Plans", isFolder: true), Copy(id: "g", parent: "f", name: "Old", isFolder: true),
        Copy(id: "1", parent: "f", name: "a.txt", isFolder: false), Copy(id: "2", parent: "g", name: "b.txt", isFolder: false),
        Copy(id: "3", parent: "g", name: "c.txt", isFolder: false), Copy(id: "4", parent: "f", name: "d.txt", isFolder: false),
    ]

    @Test func removingNeedsNoServerWhereNothingIsKept() async throws {
        let copies = FakeCopies(Self.tree)
        try await Keeping(server: nowhere, place: "a", copies: copies, here: memory()).remove(["f"])
        #expect(copies.ids.isEmpty && copies.asked == ["remove f"])
    }

    @Test func whatHasToStayIsNamedAndTheRestGoes() async throws {
        let copies = FakeCopies(Self.tree, stuck: ["2": 99])
        let keeping = Keeping(server: nowhere, place: "a", copies: copies, here: memory())
        let error = await #expect(throws: Refusal.self) { try await keeping.remove(["f"]) }
        #expect(error?.errorDescription?.contains("“b.txt” couldn’t") == true)
        #expect(Set(copies.ids) == ["f", "g", "2"])
        #expect((providerError(error!).userInfo[NSLocalizedDescriptionKey] as? String)?.contains("b.txt") == true)
    }

    @Test func withoutAServerWhatIsKeptStays() async throws {
        let copies = FakeCopies(Self.tree), here = memory()
        here.take(["f"], in: "a")
        let keeping = Keeping(server: nowhere, place: "a", copies: copies, here: here)
        await #expect(throws: URLError.self) { try await keeping.remove(["f"]) }
        #expect(copies.ids.count == 6 && here.contains("f", in: "a"))
        // Something else that is here.
        try await keeping.remove(["4"])
        #expect(!copies.ids.contains("4"))
        await #expect(throws: URLError.self) { try await keeping.keep(["1"]) }
        #expect(here.taken(in: "a") == ["f"])
    }

    // MARK: Whether it fits

    private func kept(_ id: String, _ gigabytes: Int64, files: Int = 10, except: [String] = []) -> Kept {
        let path = [Kept.Step(id: "own", name: "Ann"), .init(id: id, name: id, keep: true)]
        return Kept(item: item(id, true), path: path, files: files, bytes: gigabytes * 1_000_000_000, except: except)
    }
    private func disk(_ free: Int64, of total: Int64) -> @Sendable () -> KeptFolders.Disk? {
        { KeptFolders.Disk(free: free * 1_000_000_000, total: total * 1_000_000_000) }
    }

    @Test func oneMissingFileMayBeMostOfTheBytes() async throws {
        let tiny = (0..<99).map { Copy(id: "tiny-\($0)", parent: "f", name: "tiny", isFolder: false) }
        let copies = FakeCopies([Self.tree[0], Self.tree[1], Self.tree[3]] + tiny)
        let folders = KeptFolders("a", copies, here: memory(), disk: disk(30, of: 200))
        try await folders.use([kept("f", 100, files: 100, except: ["g"])])
        #expect(folders.folders.first?.present == 99, "exclude cached files under g")
        #expect(folders.isAsking && copies.asked.isEmpty)
    }

    @Test func whatIsHereNeedsNoMoreSpace() async throws {
        let here = memory()
        here.take(["f"], in: "a")
        func files(_ size: Int64?) -> FakeCopies {
            FakeCopies([Self.tree[0]] + (0..<99).map { Copy(id: "\($0)", parent: "f", name: "x", isFolder: false, size: size) })
        }
        // One of 100 files of 2 GB is missing, with 150 GB free.
        let folders = KeptFolders("a", files(2_000_000_000), here: here, disk: disk(150, of: 500))
        try await folders.use([kept("f", 200, files: 100)])
        #expect(folders.folders.first?.missing == 2_000_000_000 && !folders.isTight)
        try await folders.use([kept("f", 200, files: 100), kept("new", 1, files: 1)])
        #expect(!folders.isAsking && here.taken(in: "a") == ["f", "new"])
        // Older versions can be larger than what the folder has by now.
        try await folders.use([kept("f", 100, files: 100)])
        #expect(folders.folders.first?.missing == 0)
        let unsaid = KeptFolders("a", files(nil), here: here, disk: disk(150, of: 500))
        try await unsaid.use([kept("f", 200, files: 100)])
        #expect(unsaid.isTight, "it may be the large one")
    }

    @Test func accountsShareTheDiskBudget() async throws {
        let budget = KeptFolders.Budget(), here = memory()
        let a = KeptFolders("a", FakeCopies(), here: here, budget: budget, disk: disk(100, of: 200))
        let b = KeptFolders("b", FakeCopies(), here: here, budget: budget, disk: disk(100, of: 200))
        try await a.use([kept("same", 50)])
        try await b.use([kept("same", 50)])
        #expect(!a.isAsking && b.isAsking)
        a.forget()
        try await b.use([kept("same", 50)])
        #expect(!b.isAsking)
    }

    @Test func whatFitsComesByItself() async throws {
        let copies = FakeCopies(), here = memory()
        let folders = KeptFolders("a", copies, here: here, disk: disk(200, of: 1000))
        #expect(!folders.needsChoice, "nothing is kept yet")
        try await folders.use([kept("f", 60), kept("g", 40)])
        #expect(!folders.needsChoice && here.taken(in: "a") == ["f", "g"] && folders.folders.allSatisfy(\.isTaken))
        #expect(copies.asked == ["refresh", "download f", "download g"])
        here.acknowledge(here.offer(in: "a").receipt, in: "a")
        try await folders.use([kept("f", 60), kept("g", 40)])
        #expect(copies.asked.count == 3, "asked once")
        // Ended elsewhere, and later chosen again.
        try await folders.use([kept("f", 60)])
        #expect(here.taken(in: "a") == ["f"])
    }

    @Test func whatDoesNotFitIsAskedAbout() async throws {
        for (free, total) in [(199, 1000), (119, 100)] as [(Int64, Int64)] {
            let copies = FakeCopies(), here = memory()
            let folders = KeptFolders("a", copies, here: here, disk: disk(free, of: total))
            try await folders.use([kept("f", 60), kept("g", 40)])
            #expect(folders.isAsking && folders.needsChoice && here.taken(in: "a").isEmpty && copies.asked.isEmpty)
            try await folders.use([kept("f", 60), kept("g", 40)])
            #expect(folders.isAsking, "until someone answers")
            await folders.set(folders.folders[1], true)
            #expect(!folders.isAsking && here.taken(in: "a") == ["g"] && here.declined(in: "a") == ["f"])
            #expect(copies.asked == ["refresh", "download g"])
            try await folders.use([kept("f", 60), kept("g", 40)])
            #expect(!folders.isAsking && folders.folders.map(\.isTaken) == [false, true])
            #expect(folders.needsChoice, "to switch the other on after all")
        }
        let folders = KeptFolders("a", FakeCopies(), here: memory(), disk: { nil })
        try await folders.use([kept("f", 1)])
        #expect(folders.isAsking, "not without knowing")
        folders.settle()
        #expect(!folders.isAsking && folders.folders.first?.isTaken == false)
        try await folders.use([kept("f", 1), kept("g", 0, files: 0)])
        #expect(!folders.isAsking && folders.folders.map(\.isTaken) == [false, true], "nothing to download")
    }

    @Test func nothingIsDecidedOnceSignedOut() async throws {
        let copies = FakeCopies(), here = memory()
        let folders = KeptFolders("a", copies, here: here, disk: disk(900, of: 1000))
        let task = Task {
            withUnsafeCurrentTask { $0?.cancel() }
            try await folders.use([kept("f", 1)])
        }
        await #expect(throws: CancellationError.self) { try await task.value }
        #expect(here.taken(in: "a").isEmpty && copies.asked.isEmpty)
        try await folders.use([kept("f", 1)])
        folders.forget()
        #expect(here.taken(in: "a").isEmpty && folders.folders.isEmpty)
    }

    @Test func saysHowMuchIsHere() async throws {
        let copies = FakeCopies(Self.tree), here = memory()
        here.take(["f", "g"], in: "a")
        let folders = KeptFolders("a", copies, here: here, disk: disk(23, of: 100))
        try await folders.use([kept("f", 8, files: 4), kept("g", 1, files: 2)])
        #expect(folders.folders.map(\.present) == [2, 2], "another kept folder counts for itself")
        #expect(folders.folders.map(\.missing) == [8_000_000_000, 0] && folders.isTight)
        #expect(copies.asked == ["refresh"], "both are here already")
        await folders.set(folders.folders[0], false)
        #expect(!folders.isTight && here.declined(in: "a") == ["f"] && copies.ids.count == 6, "the files stay")
    }
}

/// Against the first server of `make test-live`.
@MainActor @Suite(.serialized, .enabled(if: Live.account != nil)) struct KeepingLiveTests {
    private let here = KeptHere.shared

    private struct World {
        let driver: FilesExtension, copies: FakeCopies, server: Server, place: String
        let folder: Item, inner: Item, file: Item

        /// What the system hears, without what other tests do meanwhile.
        func changes(_ since: NSFileProviderSyncAnchor) async throws -> [Item] {
            let all = try await ChangeEnumerator(server, place: place).changes(since: since).changed
            return all.filter { [folder.id, inner.id, file.id].contains($0.id) }
        }
    }

    private func world(_ which: String = "ACCOUNT") async throws -> World {
        let account = try #require(Live.other(which)), copies = FakeCopies()
        let driver = FilesExtension(account: { account }, temporaryFolder: { .temporaryDirectory }, copies: { copies })
        let own = try #require(try await driver.list(.rootContainer).first).id
        let folder = try await driver.create(Live.item("Kept \(UUID().uuidString)", in: own, .folder)).item
        let inner = try await driver.create(Live.item("Old", in: folder.id, .folder)).item
        let file = try await driver.create(Live.item("a.txt", in: inner.id), Data("a".utf8)).item
        copies.contents.withLock {
            $0.all = [
                Copy(id: folder.id, parent: own, name: folder.name, isFolder: true), Copy(id: inner.id, parent: folder.id, name: "Old", isFolder: true),
                Copy(id: file.id, parent: inner.id, name: "a.txt", isFolder: false),
            ]
        }
        return World(driver: driver, copies: copies, server: account.server, place: account.id, folder: folder, inner: inner, file: file)
    }

    private func act(_ driver: FilesExtension, _ action: String, _ ids: String...) async throws {
        try await withCheckedThrowingContinuation { (done: CheckedContinuation<Void, any Error>) in
            _ = driver.performAction(identifier: .init("com.twarge.filgruvan.\(action)"), onItemsWithIdentifiers: ids.map { .init($0) }) {
                if let error = $0 { done.resume(throwing: error) } else { done.resume() }
            }
        }
    }

    private func cursor(_ server: Server) async throws -> NSFileProviderSyncAnchor {
        NSFileProviderSyncAnchor(Data(try await server.call("GET", "/api/changes", as: Changes.self).cursor.utf8))
    }

    @Test func aFolderIsKeptAndLetGo() async throws {
        let w = try await world(), since = try await cursor(w.server)
        defer { here.forget(place: w.place) }
        try await act(w.driver, "keep", w.folder.id)
        #expect(here.contains(w.folder.id, in: w.place) && w.copies.asked == ["refresh", "download \(w.folder.id)"])
        #expect(try await w.driver.see(w.folder.id).keep == true)
        #expect(try await w.changes(since).map(\.keep) == [true])
        #expect(try await w.server.kept()?.first { $0.item.id == w.folder.id }?.files == 1)

        // One folder of it goes. The rest stays kept.
        try await act(w.driver, "remove", w.inner.id)
        #expect(try await w.driver.see(w.inner.id).keep == false)
        #expect(try await w.driver.see(w.folder.id).keep == true)
        #expect(here.contains(w.folder.id, in: w.place) && w.copies.ids == [w.folder.id])

        // All of it, also before anything of it has come.
        w.copies.contents.withLock { $0.all = [] }
        try await act(w.driver, "remove", w.folder.id)
        #expect(try await w.driver.see(w.folder.id).keep == nil)
        #expect(try await w.driver.see(w.inner.id).keep == nil)
        #expect(!here.contains(w.folder.id, in: w.place))
        try await act(w.driver, "keep", w.folder.id)
        #expect(here.contains(w.folder.id, in: w.place))
        try await act(w.driver, "remove", w.folder.id)
    }

    @Test func theSystemMayTakeAWhile() async throws {
        let w = try await world()
        defer { here.forget(place: w.place) }
        try await w.server.keep(w.folder.id, true)
        here.take([w.folder.id], in: w.place)
        w.copies.contents.withLock { $0.stuck = [w.file.id: 3] }
        var keeping = Keeping(server: w.server, place: w.place, copies: w.copies)
        keeping.pause = .milliseconds(1)
        try await keeping.remove([w.folder.id])
        #expect(w.copies.ids.isEmpty && w.copies.asked.count == 5, "refresh, and four tries")

        // An open file, say: the rest goes.
        let open = try await world()
        try await open.server.keep(open.folder.id, true)
        here.take([open.folder.id], in: open.place)
        open.copies.contents.withLock { $0.stuck = [open.file.id: 9999] }
        keeping = Keeping(server: open.server, place: open.place, copies: open.copies)
        (keeping.pause, keeping.patience) = (.milliseconds(1), (.seconds(60), .milliseconds(50)))
        await #expect(throws: Refusal.self) { try await keeping.remove([open.folder.id]) }
        #expect(try await open.driver.see(open.folder.id).keep == nil)
    }

    @Test func aKeptFolderInsideIsLetGoToo() async throws {
        let w = try await world()
        defer { here.forget(place: w.place) }
        try await act(w.driver, "keep", w.inner.id)
        try await act(w.driver, "remove", w.folder.id)
        #expect(try await w.driver.see(w.inner.id).keep == nil)
        #expect(w.copies.ids.isEmpty)
    }

    @Test func whatThisMacLeavesOutIsNoOneElsesMatter() async throws {
        let w = try await world()
        defer { here.forget(place: w.place) }
        try await w.server.keep(w.folder.id, true)
        here.decline([w.folder.id], in: w.place)
        try await act(w.driver, "remove", w.folder.id)
        #expect(w.copies.ids.isEmpty)
        #expect(try await w.driver.see(w.folder.id).keep == true, "the other Macs go on")
        await #expect(throws: (any Error).self) { try await act(w.driver, "keep", w.inner.id) }
        try await act(w.driver, "keep", w.folder.id)
        #expect(here.contains(w.folder.id, in: w.place) && !here.declined(in: w.place).contains(w.folder.id))
        try await act(w.driver, "remove", w.folder.id)
    }

    private let roomy: @Sendable () -> KeptFolders.Disk? = { .init(free: 900_000_000_000, total: 1_000_000_000_000) }

    /// What the system is told of an item now.
    private func policy(_ w: World, _ id: String) async throws -> NSFileProviderContentPolicy {
        FileItem(try await w.driver.see(id), here, place: w.place).contentPolicy
    }

    @Test func aMacGoesItsOwnWayAndComesBack() async throws {
        let w = try await world(), other = try await world()
        defer { here.forget(place: w.place) }
        // Kept on all Macs but for one folder in it. The other one isn't wanted here.
        try await w.server.keep(w.folder.id, true)
        try await w.server.keep(w.inner.id, false)
        try await w.server.keep(other.folder.id, true)
        here.decline([other.folder.id], in: w.place)
        let folders = KeptFolders(w.place, w.copies, here: here, disk: roomy)
        await folders.look(w.server)
        #expect(folders.isOffered == true && folders.isSynced && here.contains(w.folder.id, in: w.place))

        await folders.sync(false, w.server)
        #expect(folders.problem == nil && here.isApart(w.place) && !folders.needsChoice)
        #expect(here.choices(in: w.place)[w.folder.id] == true && here.choices(in: w.place)[w.inner.id] == false)
        #expect(try await policy(w, w.folder.id) == .downloadEagerlyAndKeepDownloaded)
        #expect(try await policy(w, w.inner.id) == .downloadLazily)
        #expect(try await policy(w, other.folder.id) == .inherited)
        #expect(folders.folders.first { $0.id == w.folder.id }?.kept.files == 0)
        #expect(!folders.folders.contains { $0.id == other.folder.id })

        // What is chosen here stays here, and what is chosen elsewhere there.
        try await act(w.driver, "keep", w.folder.id)
        #expect(here.choices(in: w.place)[w.inner.id] == nil && here.contains(w.folder.id, in: w.place), "about all that is in it")
        await folders.look(w.server)
        #expect(folders.folders.first { $0.id == w.folder.id }?.kept.files == 1)
        try await act(w.driver, "keep", w.file.id)
        #expect(!here.contains(w.file.id, in: w.place), "its folder says so already")
        try await act(w.driver, "remove", w.file.id)
        #expect(here.choices(in: w.place)[w.file.id] == false && !w.copies.ids.contains(w.file.id))
        try await act(w.driver, "keep", other.inner.id)
        var shared = w.server
        shared.keepsApart = false
        let theirs = try #require(try await shared.kept())
        #expect(theirs.first { $0.item.id == w.folder.id }?.except == [w.inner.id])
        try await shared.keep(w.folder.id, false)
        await folders.look(w.server)
        #expect(here.contains(w.folder.id, in: w.place))

        // Back again: what either keeps is kept.
        await folders.sync(true, w.server)
        #expect(folders.problem == nil && !here.isApart(w.place) && folders.isSynced)
        let all = try #require(try await w.driver.server().kept())
        #expect(all.first { $0.item.id == w.folder.id }?.except == [w.file.id])
        #expect(all.contains { $0.item.id == other.folder.id })
        #expect(here.contains(w.folder.id, in: w.place) && !here.contains(other.folder.id, in: w.place), "still not wanted here")
        #expect(try await policy(w, w.folder.id) == .downloadEagerlyAndKeepDownloaded)
        for id in [w.folder.id, other.folder.id] { try await shared.keep(id, false) }
    }

    @Test func removingWhileApartIsForThisMacOnly() async throws {
        let w = try await world()
        defer { here.forget(place: w.place) }
        try await w.server.keep(w.folder.id, true)
        let folders = KeptFolders(w.place, w.copies, here: here, disk: roomy)
        await folders.look(w.server)
        await folders.sync(false, w.server)
        let since = try await cursor(w.server)
        try await act(w.driver, "remove", w.folder.id)
        #expect(!here.contains(w.folder.id, in: w.place) && w.copies.ids.isEmpty)
        #expect(try await w.server.kept()?.contains { $0.item.id == w.folder.id } == true)
        #expect(try await w.changes(since).map(\.id).contains(w.folder.id), "the system hears of it")
        #expect(try await policy(w, w.folder.id) == .inherited)
        try await w.server.keep(w.folder.id, false)
    }

    /// The second server leaves it to each Mac.
    @Test func theServerCanLeaveItToEachMac() async throws {
        let w = try await world("SECOND")
        defer { here.forget(place: w.place) }
        // Finder's menu, before the app has heard of it.
        try await act(w.driver, "keep", w.folder.id)
        #expect(here.isApart(w.place) && here.contains(w.folder.id, in: w.place))
        #expect(try await w.server.kept()?.contains { $0.item.id == w.folder.id } == false)
        try await act(w.driver, "remove", w.inner.id)
        #expect(here.choices(in: w.place) == [w.folder.id: true, w.inner.id: false])
        let folders = KeptFolders(w.place, w.copies, here: here, disk: roomy)
        await folders.look(w.server)
        #expect(folders.isOffered == false && !folders.isSynced && folders.folders.map(\.id) == [w.folder.id] && !folders.needsChoice)
        await folders.sync(true, w.server)
        #expect(!folders.isSynced && here.isApart(w.place) && folders.problem == nil)
    }

    /// The server has nothing new to say then.
    @Test func theSystemHearsWhatWasDecidedHere() async throws {
        let w = try await world()
        defer { here.forget(place: w.place) }
        try await w.server.keep(w.folder.id, true)
        var since = try await cursor(w.server)
        #expect(try await w.changes(since).isEmpty)
        let folders = KeptFolders(w.place, w.copies, disk: { .init(free: 900_000_000_000, total: 1_000_000_000_000) })
        await folders.look(w.server)
        #expect(folders.folders.first { $0.id == w.folder.id }?.present == 1 && here.contains(w.folder.id, in: w.place))
        #expect(w.copies.asked.contains("refresh"))
        #expect(try await w.changes(since).map(\.id) == [w.folder.id])
        since = try await cursor(w.server)
        #expect(try await w.changes(since).isEmpty, "once")
        try await act(w.driver, "remove", w.folder.id)
        await folders.look(w.server)
        #expect(!folders.folders.contains { $0.id == w.folder.id })
    }
}

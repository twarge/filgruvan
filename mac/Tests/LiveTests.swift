import FileProvider
import Foundation
import Testing
import UniformTypeIdentifiers

/// The driver against a real server, called the way the system calls it but
/// without needing a place in Finder. `make test-live` starts the server and
/// says here where it is and who is signed in.
@Suite(.enabled(if: Live.account != nil)) struct LiveTests {
    let driver = Live.driver
    let server = Live.account?.server ?? Server(address: URL(string: "https://localhost")!)

    /// What the app asks before it opens a browser to sign in.
    @Test func theServerIsToldFromAnother() async throws {
        #expect(try await server.isThere())
        // The development server's stand-in for Pocket ID.
        #expect(try await !Server(address: URL(string: "http://localhost:\(server.address.port! + 1)")!).isThere())
    }

    @Test func filesGoThereAndBack() async throws {
        let folder = try await folder()
        for size in [0, 1, Server.partSize, Server.partSize * 3 + 12_345] {
            let data = Live.random(size)
            let made = try await driver.create(Live.item("f\(size).bin", in: folder), data)
            #expect(made.item.size == Int64(size) && made.item.name == "f\(size).bin" && !made.fetch)
            let (back, item) = try await driver.fetch(made.item.id)
            #expect(back == data && item == made.item)
        }
        let listed = try await driver.list(.init(folder), pageSize: 3)
        #expect(listed.count == 4)
    }

    @Test func partsOfALargeFile() async throws {
        let data = Live.random(Server.partSize * 12 + 99)
        let made = try await driver.create(Live.item("film.mov", in: folder()), data).item
        let wanted = NSRange(location: Server.partSize * 5 + 100, length: 20_000)
        let (part, range) = try await driver.fetch(made, wanted)
        #expect(range == NSRange(location: Server.partSize * 5, length: Server.partSize))
        #expect(part[range.location..<NSMaxRange(range)] == data[range.location..<NSMaxRange(range)])
        #expect(part.count == NSMaxRange(range))

        var old = made
        old.contentRev = 0
        await #expect(throws: NSFileProviderError(.versionNoLongerAvailable)) { try await driver.fetch(old, wanted) }
    }

    @Test func savingRenamingAndTagging() async throws {
        let first = try await driver.create(Live.item("a.txt", in: folder()), Data("one".utf8)).item
        var edited = first
        var attributes = Attributes()
        attributes.tags = Data([7])
        (edited.name, edited.modified, edited.attributes) = ("b.txt", 1_700_000_000_000, attributes.text)
        let saved = try await driver.modify(edited, from: first, [.contents, .filename, .tagData, .contentModificationDate, .lastUsedDate], Data("two!".utf8))
        #expect(saved.item.name == "b.txt" && saved.item.size == 4 && saved.item.modified == 1_700_000_000_000)
        #expect(Attributes(saved.item.attributes).tags == Data([7]))
        #expect(saved.pending == .lastUsedDate && !saved.fetch)
        #expect(try await driver.fetch(first.id).0 == Data("two!".utf8))
    }

    @Test func neitherOfTwoSavesIsLost() async throws {
        let folder = try await folder()
        let first = try await driver.create(Live.item("plan.txt", in: folder), Data("first".utf8)).item
        _ = try await driver.modify(first, from: first, .contents, Data("theirs".utf8))
        // This Mac hasn't heard of that and saves too.
        let mine = try await driver.modify(first, from: first, .contents, Data("mine".utf8))
        #expect(mine.fetch, "the Mac has to fetch theirs")
        let all = try await driver.list(.init(folder))
        #expect(all.count == 2)
        let copy = try #require(all.first { $0.name != "plan.txt" })
        #expect(copy.name.contains("conflicted copy") && copy.name.hasSuffix(".txt"))
        #expect(try await driver.fetch(copy.id).0 == Data("mine".utf8))
        #expect(try await driver.fetch(first.id).0 == Data("theirs".utf8))
        if #available(macOS 26, *) {
            await #expect(throws: NSFileProviderError(.localVersionConflictingWithServer)) {
                try await driver.modify(first, from: first, .contents, Data("x".utf8), options: .failOnConflict)
            }
        }
    }

    @Test func trashAndBackAndGone() async throws {
        let folder = try await folder()
        let made = try await driver.create(Live.item("old.txt", in: folder), Data("x".utf8)).item
        var binned = made
        binned.trashed = 1
        let gone = try await driver.modify(binned, from: made, .parentItemIdentifier).item
        #expect(gone.trashed != nil)
        #expect(try await driver.list(.trashContainer).contains { $0.id == made.id })
        let back = try await driver.modify(made, from: gone, .parentItemIdentifier).item
        #expect(back.trashed == nil && back.parent == folder)
        await #expect(throws: NSFileProviderError(.directoryNotEmpty)) { try await driver.delete(folder) }
        try await driver.delete(made.id)
        try await driver.delete(made.id) // Again, as after a crash.
        await #expect(throws: NSFileProviderError(.noSuchItem)) { try await driver.fetch(made.id) }
        try await driver.delete(folder)
    }

    @Test func foldersOfOneNameBecomeOne() async throws {
        let folder = try await folder()
        let one = try await driver.create(Live.item("Photos", in: folder, .folder)).item
        #expect(try await driver.create(Live.item("photos", in: folder, .folder)).item.id == one.id)
        await #expect(throws: NSFileProviderError(.filenameCollision)) {
            try await driver.create(Live.item("Photos", in: folder), Data("x".utf8))
        }
        await #expect(throws: NSFileProviderError(.noSuchItem)) { try await driver.create(Live.item("x", in: "nowhere"), Data()) }
    }

    @Test func rebuildingFindsWhatIsThere() async throws {
        let folder = try await folder()
        let there = try await driver.create(Live.item("same.txt", in: folder), Data("same".utf8)).item
        let again = try await driver.create(there, Data("same".utf8), options: .mayAlreadyExist)
        #expect(again.item.id == there.id)
        #expect(try await driver.create(there, nil, options: .mayAlreadyExist).item.id == there.id)
        #expect(try await driver.list(.init(folder)).count == 1)
    }

    @Test func leavesOutWhatTheServerCannotKeep() async throws {
        var stray = Live.item("stray", in: "")
        stray.parent = nil
        await #expect(throws: NSFileProviderError(.excludedFromSync)) { try await driver.create(stray, Data()) }
        let space = try #require(try await driver.list(.rootContainer).first)
        #expect(space.kind == .space && space.name == "My Files")
    }

    @Test func hearsOfChanges() async throws {
        let feed = ChangeEnumerator(server)
        let before = try #require(await withCheckedContinuation { done in feed.currentSyncAnchor { done.resume(returning: Handed($0)) } }.value)
        let made = try await driver.create(Live.item("news.txt", in: folder()), Data("x".utf8)).item
        try await driver.delete(made.id)
        let kept = try await driver.create(Live.item("kept.txt", in: folder()), Data("x".utf8)).item
        let heard = try await feed.changes(since: before)
        #expect(heard.deleted.contains(made.id) && heard.changed.contains(kept))
        // One the server doesn't know: the system has to be told to compare
        // everything, or it never asks for changes again.
        let (told, tell) = AsyncStream.makeStream(of: Void.self)
        let lost = ChangeEnumerator(server) { tell.yield() }
        await #expect(throws: NSFileProviderError(.syncAnchorExpired)) {
            try await lost.changes(since: NSFileProviderSyncAnchor(Data("000000000000-1".utf8)))
        }
        for await _ in told { break }
    }

    @Test func stopsWhenTold() async throws {
        let folder = try await folder()
        let file = try Live.file(Live.random(Server.partSize * 20))
        let error = await withCheckedContinuation { done in
            let progress = driver.createItem(
                basedOn: FileItem(Live.item("big", in: folder)), fields: Live.fields, contents: file, options: [], request: .init()
            ) { _, _, _, error in done.resume(returning: error.map { $0 as NSError }) }
            progress.cancel()
        }
        #expect(error?.domain == NSCocoaErrorDomain && error?.code == NSUserCancelledError)
        #expect(try await driver.list(.init(folder)).isEmpty)
    }

    /// The app takes the files off the Mac on this, and only on this.
    @Test func hearsThatTheSessionEnded() async throws {
        let account = try #require(Live.account)
        let ended = Account(address: account.address, token: "expired", user: account.user)
        let error = await #expect(throws: (any Error).self) { try await ended.server.listen {} }
        #expect(error.map(Problem.isSignedOut) == true)
    }

    @Test func saysWhenSignedOut() async throws {
        let stranger = FilesExtension(account: { nil }, temporaryFolder: { .temporaryDirectory })
        await #expect(throws: NSFileProviderError(.notAuthenticated)) { try await stranger.fetch("x") }
        let account = try #require(Live.account)
        let expired = Account(address: account.address, token: "expired", user: account.user)
        let other = FilesExtension(account: { expired }, temporaryFolder: { .temporaryDirectory })
        await #expect(throws: NSFileProviderError(.notAuthenticated)) { try await other.fetch("x") }
    }

    @Test func findsFilesByName() async throws {
        let name = "needle+\(UUID().uuidString.prefix(6)) & co.txt"
        let made = try await driver.create(Live.item(name, in: folder()), Data("x".utf8)).item
        #expect(try await server.call("GET", "/api/search", query: ["q": name], as: [Item].self).map(\.id) == [made.id])
    }

    /// A new folder for each test, in the personal space.
    private func folder() async throws -> String {
        let space = try #require(try await driver.list(.rootContainer).first).id
        return try await driver.create(Live.item("Test \(UUID().uuidString)", in: space, .folder)).item.id
    }
}

enum Live {
    static let account = ProcessInfo.processInfo.environment["FILGRUVAN_ACCOUNT"]
        .flatMap { try? JSONDecoder().decode(Account.self, from: Data($0.utf8)) }
    static let driver = FilesExtension(account: { account }, temporaryFolder: { .temporaryDirectory })
    static let fields: NSFileProviderItemFields = [
        .contents, .filename, .parentItemIdentifier, .creationDate, .contentModificationDate, .fileSystemFlags,
    ]

    static func item(_ name: String, in parent: String, _ kind: Item.Kind = .file) -> Item {
        Item(
            id: "template", space: "", parent: parent, name: name, kind: kind, size: 0, executable: false, contentRev: 0, metaRev: 0,
            created: 1_600_000_000_000, modified: 1_600_000_000_123, trashed: nil, role: .editor, shared: false, attributes: nil)
    }

    static func random(_ size: Int) -> Data {
        var data = Data(count: size)
        data.withUnsafeMutableBytes { if size > 0 { arc4random_buf($0.baseAddress!, size) } }
        return data
    }

    static func file(_ data: Data) throws -> URL {
        let url = URL.temporaryDirectory.appending(path: UUID().uuidString)
        try data.write(to: url)
        return url
    }
}

struct Answered: Sendable { let item: Item, pending: NSFileProviderItemFields, fetch: Bool }

/// The system's calls, with `async` for their completion handlers.
extension FilesExtension {
    func create(_ item: Item, _ data: Data? = nil, options: NSFileProviderCreateItemOptions = []) async throws -> Answered {
        let file = try data.map(Live.file)
        return try await withCheckedThrowingContinuation { done in
            _ = createItem(basedOn: FileItem(item), fields: Live.fields, contents: file, options: options, request: .init()) { item, pending, fetch, error in
                done.resume(with: Self.result(error, (item as? FileItem).map { Answered(item: $0.item, pending: pending, fetch: fetch) }))
            }
        }
    }

    func modify(
        _ item: Item, from old: Item, _ fields: NSFileProviderItemFields, _ data: Data? = nil, options: NSFileProviderModifyItemOptions = []
    ) async throws -> Answered {
        let file = try data.map(Live.file)
        return try await withCheckedThrowingContinuation { done in
            _ = modifyItem(
                FileItem(item), baseVersion: FileItem(old).itemVersion, changedFields: fields, contents: file, options: options, request: .init()
            ) { item, pending, fetch, error in
                done.resume(with: Self.result(error, (item as? FileItem).map { Answered(item: $0.item, pending: pending, fetch: fetch) }))
            }
        }
    }

    func fetch(_ id: String) async throws -> (Data, Item) {
        try await withCheckedThrowingContinuation { done in
            _ = fetchContents(for: .init(id), version: nil, request: .init()) { file, item, error in
                done.resume(with: Self.result(error, file.flatMap { try? Data(contentsOf: $0) }.map { ($0, (item as! FileItem).item) }))
            }
        }
    }

    func fetch(_ item: Item, _ range: NSRange) async throws -> (Data, NSRange) {
        try await withCheckedThrowingContinuation { done in
            _ = fetchPartialContents(
                for: .init(item.id), version: FileItem(item).itemVersion, request: .init(), minimalRange: range, aligningTo: 16384,
                options: .strictVersioning
            ) { file, _, range, _, error in
                done.resume(with: Self.result(error, file.flatMap { try? Data(contentsOf: $0) }.map { ($0, range) }))
            }
        }
    }

    func delete(_ id: String) async throws {
        try await withCheckedThrowingContinuation { (done: CheckedContinuation<Void, any Error>) in
            let version = NSFileProviderItemVersion(contentVersion: Data("1".utf8), metadataVersion: Data())
            _ = deleteItem(identifier: .init(id), baseVersion: version, options: [], request: .init()) { error in
                done.resume(with: Self.result(error, ()))
            }
        }
    }

    func list(_ container: NSFileProviderItemIdentifier, pageSize: Int = 100) async throws -> [Item] {
        let enumerator = try enumerator(for: container, request: .init())
        var items: [Item] = []
        var page: NSFileProviderPage? = NSFileProviderPage(NSFileProviderPage.initialPageSortedByName as Data)
        while let from = page {
            let found = try await withCheckedThrowingContinuation { done in
                enumerator.enumerateItems(for: Observer(pageSize, done), startingAt: from)
            }
            items += found.0
            page = found.1
        }
        return items
    }

    private static func result<Value>(_ error: (any Error)?, _ value: Value?) -> Result<Value, any Error> {
        if let error { return .failure(NSFileProviderError.Code(rawValue: (error as NSError).code).map { NSFileProviderError($0) } ?? error) }
        return value.map { .success($0) } ?? .failure(CocoaError(.featureUnsupported))
    }

    private final class Observer: NSObject, NSFileProviderEnumerationObserver {
        typealias Done = CheckedContinuation<([Item], NSFileProviderPage?), any Error>
        private var items: [Item] = []
        private let done: Done
        let suggestedPageSize: Int
        init(_ size: Int, _ done: Done) { (suggestedPageSize, self.done) = (size, done) }
        func didEnumerate(_ items: [any NSFileProviderItem]) { self.items += items.map { ($0 as! FileItem).item } }
        func finishEnumerating(upTo page: NSFileProviderPage?) { done.resume(returning: (items, page)) }
        func finishEnumeratingWithError(_ error: any Error) { done.resume(throwing: error) }
    }
}

extension ChangeEnumerator {
    func changes(since anchor: NSFileProviderSyncAnchor) async throws -> (changed: [Item], deleted: [String]) {
        var (changed, deleted): ([Item], [String]) = ([], [])
        var next: NSFileProviderSyncAnchor? = anchor
        while let from = next {
            let heard = try await withCheckedThrowingContinuation { done in enumerateChanges(for: Observer(done), from: from) }
            changed += heard.0
            deleted += heard.1
            next = heard.2
        }
        return (changed, deleted)
    }

    private final class Observer: NSObject, NSFileProviderChangeObserver {
        typealias Done = CheckedContinuation<([Item], [String], NSFileProviderSyncAnchor?), any Error>
        private var (changed, deleted): ([Item], [String]) = ([], [])
        private let done: Done
        init(_ done: Done) { self.done = done }
        func didUpdate(_ items: [any NSFileProviderItem]) { changed += items.map { ($0 as! FileItem).item } }
        func didDeleteItems(withIdentifiers ids: [NSFileProviderItemIdentifier]) { deleted += ids.map(\.rawValue) }
        func finishEnumeratingChanges(upTo anchor: NSFileProviderSyncAnchor, moreComing: Bool) {
            done.resume(returning: (changed, deleted, moreComing ? anchor : nil))
        }
        func finishEnumeratingWithError(_ error: any Error) {
            done.resume(throwing: NSFileProviderError.Code(rawValue: (error as NSError).code).map { NSFileProviderError($0) } ?? error)
        }
    }
}

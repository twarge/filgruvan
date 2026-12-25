import FileProvider
import Foundation
import Testing

/// Two people on one server: the second of `make test-live`, with Ann and Bob.
@MainActor @Suite(.serialized, .enabled(if: Live.other("SECOND") != nil && Live.other("OTHER") != nil)) struct SharingTests {
    let ann = Live.other("SECOND")!, bob = Live.other("OTHER")!
    var anns: FilesExtension { Live.driver(ann) }
    var bobs: FilesExtension { Live.driver(bob) }

    /// A new folder of Ann's, and what her sharing window has for it.
    private func folder(_ role: Item.Role? = nil) async throws -> (Item, Sharing) {
        let own = try #require(try await anns.list(.rootContainer).first).id
        let folder = try await anns.create(Live.item("Shared \(UUID().uuidString)", in: own, .folder)).item
        let sharing = Sharing(server: ann.server)
        await sharing.open(folder.id)
        if let role { await sharing.set(person, role) }
        #expect(sharing.problem == nil)
        return (folder, sharing)
    }

    private var person: Person { Person(kind: .user, principal: bob.user.id, name: "") }
    private func tops(_ driver: FilesExtension) async throws -> [Item] { try await driver.list(.rootContainer) }

    private func cursor(_ account: Account) async throws -> NSFileProviderSyncAnchor {
        NSFileProviderSyncAnchor(Data(try await account.server.call("GET", "/api/changes", as: Changes.self).cursor.utf8))
    }

    /// Where something of Bob's went that couldn't stay in its place.
    private func isRecovered(_ item: Item, _ contents: String?) async throws {
        let place = try await bobs.see(#require(item.parent))
        let own = try await tops(bobs).first?.id
        #expect(place.name == "Recovered" && place.parent == own)
        if let contents { #expect(try await bobs.fetch(item.id).0 == Data(contents.utf8)) }
    }

    @Test func changingTheSearchImmediatelyInvalidatesTheSelection() async throws {
        let (_, sharing) = try await folder()
        sharing.text = "bob li"
        await sharing.look()
        let stale = try #require(sharing.found?.first)
        sharing.text = "someone else"
        #expect(sharing.found == nil)
        await sharing.share(with: stale)
        #expect(sharing.shares?.grants.isEmpty == true)
    }

    @Test func recoverySkipsSharedFoldersAndFiles() async throws {
        let (shared, _) = try await folder(.viewer)
        let own = try #require(shared.parent)
        _ = try await anns.create(Live.item("\(shared.name) 2", in: own), Data("occupied".utf8))
        let id = try #require(try await anns.recovered(ann.server, named: shared.name))
        let safe = try await anns.see(id)
        #expect(safe.parent == own && safe.name == "\(shared.name) 3" && !safe.shared)
        #expect(try await anns.recovered(ann.server, named: shared.name) == id)
        #expect(try await bobs.list(.init(shared.id)).isEmpty)
    }

    @Test func theWindowSharesAndEnds() async throws {
        let (folder, sharing) = try await folder()
        #expect(folder.canShare == true && sharing.shares?.home.owner == ann.user.id && sharing.shares?.grants.isEmpty == true)
        (sharing.text, sharing.role) = ("bob li", .editor)
        await sharing.look()
        let found = try #require(sharing.found?.first)
        #expect(sharing.found?.count == 1 && found.principal == bob.user.id && found.more == bob.user.email)
        await sharing.share(with: found)
        #expect(sharing.shares?.grants.map(\.role) == [.editor] && sharing.found == nil && sharing.problem == nil)
        sharing.text = "bob"
        await sharing.look()
        #expect(sharing.found == [], "already has access")

        let seen = try #require(try await tops(bobs).first { $0.id == folder.id })
        #expect(seen.kind == .space && seen.isShare == true && seen.canShare == false && seen.role == .editor && seen.name == folder.name)
        #expect(seen.owner == ann.user.name)
        await sharing.set(found, .viewer)
        #expect(try await bobs.see(folder.id).role == .viewer)

        // Bob sees who it is from, and can leave but not share.
        let bobs = Sharing(server: bob.server)
        await bobs.open(folder.id)
        #expect(bobs.shares?.canShare == false && bobs.shares?.home.name == ann.user.name && bobs.shares?.grants.count == 1)
        await bobs.set(found, .editor)
        #expect(bobs.problem != nil && !bobs.hasLeft)
        await bobs.set(try #require(bobs.shares?.grants.first?.person), nil)
        #expect(bobs.hasLeft && bobs.problem == nil)
        await sharing.open(folder.id)
        #expect(sharing.shares?.grants.isEmpty == true)
    }

    @Test func theWindowMakesPublicLinks() async throws {
        struct Rules: Codable { var on: Bool, password: Bool }
        // That is only for browsers.
        let administrator = try await Browser(ann.server, as: "ann berg")
        func allow(_ on: Bool, password: Bool = false) async throws {
            try await administrator.call("PUT", "/api/admin/public-links/rules", JSONEncoder().encode(Rules(on: on, password: password)))
        }
        try await allow(false)
        let (folder, sharing) = try await folder(.viewer)
        #expect(sharing.links == nil && sharing.shares?.grants.count == 1, "nothing about links while they are switched off")
        try await allow(true)
        await sharing.open(folder.id)
        #expect(sharing.links?.links.isEmpty == true && sharing.links?.rules.on == true)

        await sharing.publish(password: "short", until: .now)
        #expect(sharing.problem != nil && sharing.address == nil)
        await sharing.publish(password: "long enough", until: .now)
        #expect(sharing.problem == nil && sharing.address?.path.hasPrefix("/s/") == true)
        let link = try #require(sharing.links?.links.first)
        #expect(link.password && link.state == .works && link.more.contains("with a password, until "))
        let end = try #require(link.expires)
        #expect(Calendar.current.isDateInToday(Date(timeIntervalSince1970: Double(end) / 1000)))

        // Bob only views the folder.
        let bobs = Sharing(server: bob.server)
        await bobs.open(folder.id)
        #expect(bobs.folder?.canLink != true && bobs.links == nil && bobs.problem == nil)

        try await allow(true, password: true)
        await sharing.publish(password: nil, until: nil)
        #expect(sharing.problem != nil && sharing.links?.links.count == 1)
        await sharing.turnOff(link)
        #expect(sharing.links?.links.isEmpty == true && sharing.address == nil && sharing.problem == nil)
        try await allow(false)
    }

    /// Bob's app, from the notices that he gets.
    @Test func bobHearsOfWhatConcernsHim() async throws {
        let old = try await folder(.viewer).0
        let conflicts = Conflicts(folder: .temporaryDirectory.appending(path: UUID().uuidString))
        let notifier = FakeNotifier(), settings = UserDefaults(suiteName: "test.\(UUID().uuidString)")!
        let store = MemoryStore()
        try store.save(bob)
        let servers = Servers(finder: FakeFinder([.init(id: bob.id, name: "x")]), store: store, notifier: notifier, settings: settings, conflicts: conflicts)
        let key = "shares.\(bob.id)"
        try await until("the app has looked") { settings.stringArray(forKey: key)?.contains(old.id) == true }
        #expect(!notifier.told.contains { $0.kind == .shared }, "what was there before is no news")

        let (new, sharing) = try await folder(.editor)
        try await until("told") { notifier.told.contains { $0.item == new.id } }
        let notice = try #require(notifier.told.first { $0.item == new.id })
        #expect(notice.kind == .shared && notice.title.contains(new.name) && notice.body.contains(ann.user.name) && notice.body.contains("change"))
        #expect(!notifier.told.contains { $0.item == old.id })

        // Ann saves a file that Bob changed too.
        let file = try await anns.create(Live.item("a.txt", in: new.id), Data("one".utf8)).item
        _ = try await anns.modify(file, from: file, .contents, Data("hers".utf8))
        let place = Live.driver(bob, conflicts)
        #expect(try await place.modify(file, from: file, .contents, Data("his".utf8)).fetch)
        try await until("told of the copy") { notifier.told.contains { $0.kind == .conflict } }
        let copy = try #require(notifier.told.first { $0.kind == .conflict }?.item)
        #expect(try await bobs.fetch(copy).0 == Data("his".utf8))
        #expect(!notifier.told.contains { "\($0.title) \($0.body)".contains("a.txt") }, "no names of files")

        await sharing.set(person, nil)
        try await until("taken back") { notifier.takenBack.contains(notice.id) }
        for sync in servers.all { await sync.stop() }
    }

    @Test func aRenameReachesBothAndMovesNothing() async throws {
        let (folder, _) = try await folder(.editor)
        let file = try await anns.create(Live.item("a.txt", in: folder.id), Data("x".utf8)).item
        let (hers, his) = (try await cursor(ann), try await cursor(bob))
        // Bob renames it at his top, while Ann hasn't heard.
        let old = try #require(try await tops(bobs).first { $0.id == folder.id })
        var renamed = old
        renamed.name = "Plans \(UUID().uuidString)"
        #expect(try await bobs.modify(renamed, from: old, .filename).item.name == renamed.name)
        let heard = try await ChangeEnumerator(ann.server).changes(since: hers)
        #expect(heard.changed.map(\.id) == [folder.id] && heard.deleted.isEmpty, "nothing else is sent again")
        // She was offline, and renames it as well: hers came last.
        var again = folder
        again.name = "Budget \(UUID().uuidString)"
        #expect(try await anns.modify(again, from: folder, .filename).item.name == again.name)
        let news = try await ChangeEnumerator(bob.server).changes(since: his)
        #expect(news.changed.map(\.name) == [again.name] && news.changed.first?.parent == nil && news.deleted.isEmpty)
        #expect(try await tops(bobs).filter { $0.id == folder.id }.count == 1)
        #expect(try await bobs.see(file.id).contentRev == file.contentRev)
        #expect(try await bobs.fetch(file.id).0 == Data("x".utf8))
    }

    @Test func nothingUnsentIsLostWithTheShare() async throws {
        let (folder, sharing) = try await folder(.editor)
        let file = try await bobs.create(Live.item("a.txt", in: folder.id), Data("x".utf8)).item
        let inner = try await bobs.create(Live.item("in", in: folder.id, .folder)).item
        let deep = try await bobs.create(Live.item("Text.rtfd", in: inner.id, .package), at: Live.package()).item
        let since = try await cursor(bob)
        await sharing.set(person, nil)

        #expect(try await ChangeEnumerator(bob.server).changes(since: since).deleted.last == folder.id)
        await #expect(throws: NSFileProviderError(.noSuchItem)) { try await bobs.fetch(file.id) }
        let name = "\(UUID().uuidString)"
        var edited = file
        edited.name = "\(name).txt"
        try await isRecovered(bobs.modify(edited, from: file, [.contents, .filename], Data("mine".utf8)).item, "mine")
        let package = try await bobs.modify(deep, from: deep, .contents, at: Live.package()).item
        #expect(package.kind == .package)
        try await isRecovered(package, nil)
        // New things too, and what is in a new folder follows it.
        try await isRecovered(bobs.create(Live.item("\(name).txt", in: inner.id), Data("new".utf8)).item, "new")
        let made = try await bobs.create(Live.item(name, in: folder.id, .folder)).item
        try await isRecovered(made, nil)
        #expect(try await bobs.create(Live.item("b", in: made.id), Data("b".utf8)).item.parent == made.id)
        // The system brings back the folder itself if there is something new in it.
        let top = Live.item(folder.name, in: NSFileProviderItemIdentifier.rootContainer.rawValue, .folder)
        let back = try await bobs.create(top, options: .deletionConflicted).item
        try await isRecovered(back, nil)
        #expect(back.name == folder.name)
        #expect(try await bobs.create(Live.item("c", in: back.id), Data("c".utf8)).item.parent == back.id)
        // And Ann's are as they were.
        #expect(try await anns.fetch(file.id).0 == Data("x".utf8))
        #expect(try await anns.list(.init(folder.id)).count == 2)
    }

    @Test func whoMayOnlyLookNowKeepsTheirEdit() async throws {
        let (folder, sharing) = try await folder(.editor)
        let file = try await bobs.create(Live.item("\(UUID().uuidString).txt", in: folder.id), Data("x".utf8)).item
        await sharing.set(person, .viewer)
        let done = try await bobs.modify(file, from: file, .contents, Data("mine".utf8))
        #expect(done.fetch && done.item.id == file.id && done.item.role == .viewer)
        let recovered = try #require(try await bobs.list(.init(tops(bobs)[0].id)).first { $0.name == "Recovered" })
        let kept = try #require(try await bobs.list(.init(recovered.id)).first { $0.name == file.name })
        try await isRecovered(kept, "mine")
        try await isRecovered(bobs.create(Live.item("\(UUID().uuidString)", in: folder.id), Data("new".utf8)).item, "new")
        #expect(try await anns.fetch(file.id).0 == Data("x".utf8))
        #expect(try await anns.list(.init(folder.id)).count == 1)
        // A change of its name alone is put back.
        var renamed = done.item
        renamed.name = "other.txt"
        #expect(try await bobs.modify(renamed, from: done.item, .filename).item.name == file.name)
    }

    /// As the system hands it over where someone may only view the original.
    private func viewed(_ item: Item) -> Item {
        var item = item
        item.role = .viewer
        return item
    }

    @Test func aCopyOfWhatMayOnlyBeViewedIsTheirs() async throws {
        let (folder, _) = try await folder(.viewer), own = try await tops(bobs)[0].id
        let (name, form) = ("\(UUID().uuidString)", try await anns.create(Live.item("Form.txt", in: folder.id), Data("form".utf8)).item)
        #expect(!FileItem(try await bobs.see(form.id)).fileSystemFlags.contains(.userWritable))
        let copy = try await bobs.create(viewed(Live.item("\(name).txt", in: own)), Data("form".utf8)).item
        #expect(FileItem(copy).fileSystemFlags.contains(.userWritable))
        // They can still lock it themselves.
        let locked = try await bobs.modify(viewed(copy), from: copy, .fileSystemFlags).item
        #expect(locked.role == .editor && !FileItem(locked).fileSystemFlags.contains(.userWritable))

        // A document with files in it, which are read-only too.
        let text = try await anns.create(Live.item("Text.rtfd", in: folder.id, .package), at: Live.package(large: 10)).item
        let (place, seen) = try await bobs.fetchFile(text.id)
        #expect(seen.role == .viewer && access(place.appending(path: "TXT.rtf").path, W_OK) != 0)
        #expect(access(place.appending(path: "Contents").path, W_OK) == 0)
        let made = try await bobs.create(viewed(Live.item("\(name).rtfd", in: own, .package)), at: place)
        #expect(made.fetch, "to be written anew")
        let mine = try await bobs.fetchFile(made.item.id, reusing: place).0
        #expect(access(mine.appending(path: "TXT.rtf").path, W_OK) == 0 && !Package.isClosed(mine))
        #expect(access(mine.appending(path: "Contents/locked").path, W_OK) != 0, "as its owner has it")
    }

    @Test func aPackageOpensWithTheRole() async throws {
        let (folder, sharing) = try await folder(.viewer)
        let text = try await anns.create(Live.item("Text.rtfd", in: folder.id, .package), at: Live.package(large: 10)).item
        let (place, old) = try await bobs.fetchFile(text.id)
        await sharing.set(person, .editor)
        let now = try await bobs.see(text.id)
        #expect(FileItem(old).itemVersion.contentVersion != FileItem(now).itemVersion.contentVersion)
        // Saved before this Mac fetched it again.
        try FileManager.default.setAttributes([.posixPermissions: 0o644], ofItemAtPath: place.appending(path: "TXT.rtf").path)
        try Data("his".utf8).write(to: place.appending(path: "TXT.rtf"))
        let done = try await bobs.modify(now, from: old, .contents, at: place)
        #expect(done.fetch && done.item.id == text.id && done.item.contentRev > text.contentRev)
        let open = try await bobs.fetchFile(text.id, reusing: place).0
        #expect(try Data(contentsOf: open.appending(path: "TXT.rtf")) == Data("his".utf8) && !Package.isClosed(open))
    }

    @Test func bobHearsWhatWentToRecovered() async throws {
        let (folder, sharing) = try await folder(.editor), conflicts = Conflicts(folder: .temporaryDirectory.appending(path: UUID().uuidString))
        defer { try? FileManager.default.removeItem(at: conflicts.folder!) }
        let place = Live.driver(bob, conflicts), inner = try await bobs.create(Live.item("in", in: folder.id, .folder)).item
        let file = try await bobs.create(Live.item("\(UUID().uuidString).txt", in: inner.id), Data("x".utf8)).item
        let text = try await bobs.create(Live.item("\(UUID().uuidString).rtfd", in: inner.id, .package), at: Live.package(large: 10)).item
        await sharing.set(person, .viewer)
        // This Mac may have heard of it already, or not.
        for (now, version) in [(viewed(file), file), (file, file)] {
            #expect(try await place.modify(now, from: version, [.contents, .fileSystemFlags], Data("mine".utf8)).fetch)
            let told = conflicts.take(for: bob.id)
            #expect(told.map(\.recovered) == [.init(viewed: folder.name)], "the shared folder, not the one in it")
            let kept = try await bobs.see(#require(told.first).item)
            try await isRecovered(kept, "mine")
            #expect(FileItem(kept).fileSystemFlags.contains(.userWritable))
        }
        _ = try await place.modify(viewed(text), from: text, .contents, at: Live.package(large: 11))
        _ = try await place.create(Live.item("\(UUID().uuidString)", in: folder.id), Data("new".utf8))
        #expect(conflicts.take(for: bob.id).map(\.recovered) == [.init(viewed: folder.name), .init(viewed: folder.name)])
        // Only a name: that is put back, and there is nothing to tell.
        var renamed = file
        renamed.name = "other.txt"
        _ = try await place.modify(renamed, from: file, .filename)
        #expect(conflicts.take(for: bob.id).isEmpty)

        await sharing.set(person, nil)
        _ = try await place.modify(file, from: file, .contents, Data("late".utf8))
        let top = Live.item(folder.name, in: NSFileProviderItemIdentifier.rootContainer.rawValue, .folder)
        _ = try await place.create(top, options: .deletionConflicted)
        #expect(conflicts.take(for: bob.id).map(\.recovered) == [.init(), .init()])
    }

    @Test func whoMayOnlyViewSeesNoPast() async throws {
        let (folder, sharing) = try await folder(.editor)
        let file = try await bobs.create(Live.item("a.txt", in: folder.id), Data("old".utf8)).item
        _ = try await anns.modify(file, from: file, .contents, Data("new".utf8))
        let gone = try await bobs.create(Live.item("b.txt", in: folder.id), Data("x".utf8)).item
        var binned = gone
        binned.trashed = 1
        _ = try await bobs.modify(binned, from: gone, .parentItemIdentifier)
        #expect(try await bobs.list(.trashContainer).contains { $0.id == gone.id })
        let since = try await cursor(bob)
        await sharing.set(person, .viewer)
        let news = try await ChangeEnumerator(bob.server).changes(since: since)
        #expect(news.deleted.contains(gone.id), "it leaves his Trash")
        #expect(news.changed.contains { $0.id == file.id && $0.past == false })
        #expect(try await !bobs.list(.trashContainer).contains { $0.id == gone.id })
        await #expect(throws: Problem.self) { _ = try await bob.server.moments(folder.id) }
        #expect(try await bobs.fetch(file.id).0 == Data("new".utf8))
    }

    @Test func aSharedFolderStaysWhereItIs() async throws {
        // In a folder that Bob can see but not change, with one in it that he can.
        let (outer, _) = try await folder(.viewer)
        let inner = try await anns.create(Live.item("in", in: outer.id, .folder)).item
        let sharing = Sharing(server: ann.server)
        await sharing.open(inner.id)
        #expect(sharing.shares?.inherited.map(\.through) == [outer.name])
        #expect(sharing.shares.map { shares in shares.inherited.map { shares.way(of: $0) } } == [outer.name])
        await sharing.set(person, .editor)
        let seen = try await bobs.see(inner.id)
        #expect(seen.fixed == true && seen.role == .editor && seen.parent == outer.id)
        #expect(try await !tops(bobs).contains { $0.id == inner.id })
        var binned = seen
        binned.trashed = 1
        #expect(try await bobs.modify(binned, from: seen, .parentItemIdentifier).item.trashed == nil)
        await #expect(throws: NSFileProviderError(.deletionRejected)) { try await bobs.delete(inner.id, options: .recursive) }
        #expect(try await anns.see(inner.id).trashed == nil)
    }
}

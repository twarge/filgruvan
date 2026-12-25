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

    @Test func onlyWhatChangedIsFetched() async throws {
        let first = Live.random(Server.partSize + 300_000)
        let made = try await driver.create(Live.item("plan.key", in: folder()), first).item
        let second = first[..<2_000_000] + Data("a new slide".utf8) + first[2_000_000...]
        let saved = try await driver.modify(made, from: made, .contents, second).item
        let old = try Live.file(first)
        let (file, item) = try await driver.fetchFile(made.id, reusing: old)
        #expect(try Data(contentsOf: file) == second && item == saved)
        // And not because it was fetched whole.
        let contents = Contents(item: saved.id, size: saved.size, hash: try #require(saved.hash))
        func assemble(_ contents: Contents, _ old: URL?) async throws -> Data? {
            let (place, progress) = (URL.temporaryDirectory.appending(path: UUID().uuidString), Progress(totalUnitCount: contents.size))
            guard try await server.assemble(contents, from: old, to: place, progress: progress) else {
                #expect(!FileManager.default.fileExists(atPath: place.path) && progress.completedUnitCount == 0)
                return nil
            }
            #expect(progress.completedUnitCount == contents.size)
            return try Data(contentsOf: place)
        }
        #expect(try await assemble(contents, old) == second)
        // What has nothing in common, and what isn't what it should be, is.
        #expect(try await assemble(contents, Live.file(Live.random(2_000_000))) == nil)
        #expect(try await assemble(Contents(item: saved.id, size: saved.size, hash: "0"), old) == nil)
        #expect(try await driver.fetchFile(made.id, reusing: Live.file(Data("x".utf8))).0.resourceValues(forKeys: [.fileSizeKey]).fileSize == second.count)

        // The same for a file in a package.
        let package = try Live.package()
        let before = try await driver.create(Live.item("Text.rtfd", in: folder(), .package), at: package).item
        let copy = try await driver.fetchFile(before.id).0
        let large = package.appending(path: "Contents/large")
        try (Data("moved".utf8) + Data(contentsOf: large)).write(to: large)
        _ = try await driver.modify(before, from: before, .contents, at: package)
        let entry = try #require(try await server.manifest(before.id).entries.first { $0.path == "Contents/large" })
        let inside = Contents(item: before.id, object: entry.object, size: entry.size, hash: try #require(entry.hash))
        #expect(try await assemble(inside, copy.appending(path: "Contents/large")) == Data(contentsOf: large))
        let back = try await driver.fetchFile(before.id, reusing: copy).0
        #expect(Package.isSame(try Package.list(package).entries, try Package.list(back).entries))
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
        // What was to go into a folder that is gone is kept all the same.
        for kind in [Item.Kind.file, .folder] {
            let made = try await driver.create(Live.item("x \(kind)", in: "nowhere", kind), kind == .file ? Data() : nil).item
            #expect(try await driver.see(#require(made.parent)).name == "Recovered")
        }
        // But when the system only compares, it has to hear which is missing.
        do {
            _ = try await driver.create(Live.item("x", in: "nowhere"), Data(), options: .mayAlreadyExist)
            Issue.record("went nowhere")
        } catch let error as NSError {
            #expect(error.code == NSFileProviderError.noSuchItem.rawValue)
            #expect(error.userInfo[NSFileProviderErrorNonExistentItemIdentifierKey] as? String == "nowhere")
        }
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

    // MARK: Packages

    @Test func aPackageGoesThereAndBackWhole() async throws {
        let folder = try await folder()
        let package = try Live.package()
        let made = try await driver.create(Live.item("Text.rtfd", in: folder, .package), at: package)
        #expect(made.item.kind == .package && made.item.size > Int64(Server.partSize))
        #expect(try await driver.list(.init(folder)).count == 1)
        let (back, item) = try await driver.fetchFile(made.item.id)
        #expect(item == made.item)
        let (sent, got) = (try Package.list(package).entries, try Package.list(back).entries)
        #expect(sent.count == 9 && Package.isSame(sent, got))
        for (one, other) in zip(sent, got) {
            #expect(one.path == other.path && (one.kind == .link || one.modified == other.modified))
            // The system may add marks of its own, but nothing is missing.
            let (a, b) = (Attributes(one.attributes), Attributes(other.attributes))
            #expect((a.extended ?? [:]).allSatisfy { b.extended?[$0] == $1 } && a.hidden == b.hidden && a.readOnly == b.readOnly, "\(one.path)")
        }
    }

    @Test func aPackageChangesAsOne() async throws {
        let folder = try await folder()
        let package = try Live.package()
        let first = try await driver.create(Live.item("Text.rtfd", in: folder, .package), at: package).item
        // One small file changes. The large one isn't sent again.
        try Data("changed".utf8).write(to: package.appending(path: "TXT.rtf"))
        try FileManager.default.removeItem(at: package.appending(path: "Contents/run"))
        let second = try await driver.modify(first, from: first, .contents, at: package).item
        #expect(second.id == first.id && second.contentRev > first.contentRev)
        let (one, two) = (try await server.manifest(first.id, version: oldest(first.id)).entries, try await server.manifest(first.id).entries)
        #expect(one.first { $0.path == "Contents/large" }?.object == two.first { $0.path == "Contents/large" }?.object)
        #expect(two.count == one.count - 1)
        // Building on an earlier copy gives the same.
        let old = try await driver.fetchFile(first.id).0
        try Data("local".utf8).write(to: old.appending(path: "TXT.rtf"))
        let (back, _) = try await driver.fetchFile(first.id, reusing: old)
        #expect(Package.isSame(try Package.list(back).entries, two))

        // This Mac hasn't heard of the second and saves too.
        try Data("mine".utf8).write(to: package.appending(path: "TXT.rtf"))
        let mine = try await driver.modify(first, from: first, .contents, at: package)
        #expect(mine.fetch && mine.item.contentRev == second.contentRev)
        let copy = try #require(try await driver.list(.init(folder)).first { $0.id != first.id })
        #expect(copy.kind == .package && copy.name.contains("conflicted copy") && copy.name.hasSuffix(".rtfd"))
        #expect(try Data(contentsOf: await driver.fetchFile(copy.id).0.appending(path: "TXT.rtf")) == Data("mine".utf8))
    }

    private func oldest(_ id: String) async throws -> String {
        struct Version: Decodable, Sendable { let id: String }
        return try #require(try await server.call("GET", "/api/items/\(id)/versions", as: [Version].self).last).id
    }

    @Test func aPackageThatIsBeingWrittenIsNeverSentHalf() async throws {
        let folder = try await folder()
        let package = try Live.package(large: Server.partSize * 6)
        // As an app would that saves in place: both files have to match.
        func write(_ n: Int) throws {
            for name in ["TXT.rtf", "Contents/pair"] { try Data("\(n)".utf8).write(to: package.appending(path: name)) }
        }
        try write(0)
        let writer = Task {
            for n in 1...40 {
                try write(n)
                try await Task.sleep(for: .milliseconds(25))
            }
        }
        let made = try await driver.create(Live.item("Busy.rtfd", in: folder, .package), at: package).item
        try await writer.value
        let back = try await driver.fetchFile(made.id).0
        #expect(try Data(contentsOf: back.appending(path: "TXT.rtf")) == Data(contentsOf: back.appending(path: "Contents/pair")))
    }

    @Test func aPackageComesWithEverythingOrNotAtAll() async throws {
        let folder = try await folder()
        // The system once gave a package without contents, and an empty
        // folder took its place.
        await #expect(throws: NSFileProviderError(.cannotSynchronize)) { try await driver.create(Live.item("A.rtfd", in: folder, .package)) }
        let package = try Live.package()
        for name in ["Photos.photoslibrary", "Film.fcpbundle"] {
            await #expect(throws: NSFileProviderError(.cannotSynchronize)) { try await driver.create(Live.item(name, in: folder, .package), at: package) }
        }
        mkfifo(package.appending(path: "pipe").path, 0o600)
        await #expect(throws: NSFileProviderError(.cannotSynchronize)) { try await driver.create(Live.item("B.rtfd", in: folder, .package), at: package) }
        unlink(package.appending(path: "pipe").path)
        #expect(try await driver.list(.init(folder)).isEmpty)

        let there = try await driver.create(Live.item("C.rtfd", in: folder, .package), at: package).item
        #expect(try await driver.create(there, at: package, options: .mayAlreadyExist).item.id == there.id)
        #expect(try await driver.create(there, at: package).item.id == there.id, "an answer that got lost")
        try Data("other".utf8).write(to: package.appending(path: "TXT.rtf"))
        await #expect(throws: NSFileProviderError(.filenameCollision)) { try await driver.create(there, at: package, options: .mayAlreadyExist) }
    }

    @Test func whatIsTakenFromAnOlderCopyIsRight() async throws {
        let text = Data(String(repeating: "compress me ", count: 20_000).utf8)
        let package = URL.temporaryDirectory.appending(path: UUID().uuidString), old = URL.temporaryDirectory.appending(path: UUID().uuidString)
        try FileManager.default.createDirectory(at: package, withIntermediateDirectories: false)
        for name in ["compressed", "locked"] { try text.write(to: package.appending(path: name)) }
        let locked = package.appending(path: "locked").path
        setxattr(locked, "com.apple.metadata:_kMDItemUserTags", "new", 3, 0, 0)
        chmod(locked, 0o444)
        let made = try await driver.create(Live.item("Tool.app", in: folder(), .package), at: package).item
        // As installers leave apps: the file has a flag, and its contents elsewhere.
        let archive = URL.temporaryDirectory.appending(path: UUID().uuidString)
        for arguments in [["-c", package.path, archive.path], ["-x", "--hfsCompression", archive.path, old.path]] {
            try Process.run(URL(filePath: "/usr/bin/ditto"), arguments: arguments).waitUntilExit()
        }
        #expect(try Disk.status(old.appending(path: "compressed")).st_flags & UInt32(UF_COMPRESSED) != 0)
        let before = old.appending(path: "locked").path
        chmod(before, 0o644)
        setxattr(before, "com.apple.metadata:_kMDItemUserTags", "old", 3, 0, 0)
        chmod(before, 0o444)
        chflags(before, UInt32(UF_IMMUTABLE))
        defer { chflags(before, 0) }
        let back = try await driver.fetchFile(made.id, reusing: old).0
        for name in ["compressed", "locked"] { #expect(try Data(contentsOf: back.appending(path: name)) == text) }
        let (now, sent) = (try Package.list(back).entries, try Package.list(package).entries)
        #expect(now.map(\.attributes) == sent.map(\.attributes) && Package.isSame(now, sent))
    }

    @Test func aPackageOfManySmallFiles() async throws {
        let package = URL.temporaryDirectory.appending(path: UUID().uuidString)
        for n in 0..<500 {
            let folder = package.appending(path: "d\(n / 50)")
            try FileManager.default.createDirectory(at: folder, withIntermediateDirectories: true)
            try Data("\(n % 400)".utf8).write(to: folder.appending(path: "\(n)"))
        }
        let made = try await driver.create(Live.item("Many.xcodeproj", in: folder(), .package), at: package).item
        let back = try await driver.fetchFile(made.id).0
        #expect(Package.isSame(try Package.list(package).entries, try Package.list(back).entries))
    }

    // MARK: Links, forks and the like

    /// Contents that wait on the server are offered to every save that needs
    /// them, but only one can take them. The other must send them itself.
    @Test func twoPackagesWithTheSameFileDontWaitForEachOther() async throws {
        let folder = try await folder()
        let (small, large) = (try Live.package(large: 10), try Live.package(large: Server.partSize * 6))
        let same = Live.random(1000)
        for package in [small, large] { try same.write(to: package.appending(path: "same")) }
        _ = try await server.uploadWhole(small.appending(path: "same"), 1000)
        let (progress, start) = (Progress(), ContinuousClock.now)
        async let slow = server.commit(package: large, Commit(parent: folder, name: "Large.rtfd"), progress: progress)
        // Once it knows how much to send, it has been offered them.
        while progress.totalUnitCount < Server.partSize { try await Task.sleep(for: .milliseconds(1)) }
        _ = try await server.commit(package: small, Commit(parent: folder, name: "Small.rtfd"), progress: Progress())
        let saved = try await slow.item
        #expect(ContinuousClock.now - start < .seconds(20))
        #expect(try Data(contentsOf: await driver.fetchFile(saved.id).0.appending(path: "same")) == same)
    }

    @Test func linksStayLinks() async throws {
        let folder = try await folder()
        var link = Live.item("latest", in: folder, .link)
        link.target = "../../v2/x"
        let made = try await driver.create(link).item
        #expect(made.kind == .link && made.target == link.target)
        #expect(try await driver.create(link).item.id == made.id)
        var turned = made
        turned.target = "v3"
        #expect(try await driver.modify(turned, from: made, .contents).item.target == "v3")
    }

    @Test func resourceForksComeAlong() async throws {
        let file = try Live.file(Data("data".utf8)), fork = Live.random(Server.partSize + 5000)
        try Disk.setFork(of: file, from: Live.file(fork))
        let folder = try await folder()
        let made = try await driver.create(Live.item("Font", in: folder), at: file).item
        #expect(made.size == 4 && made.fork != nil)
        let back = try await driver.fetchFile(made.id).0
        #expect(try Data(contentsOf: back) == Data("data".utf8))
        #expect(try Data(contentsOf: #require(Disk.fork(of: back)).url) == fork)
        #expect(try await driver.create(made, at: file, options: .mayAlreadyExist).item.id == made.id)
        // Without the fork it is another file.
        await #expect(throws: NSFileProviderError(.filenameCollision)) { try await driver.create(made, Data("data".utf8), options: .mayAlreadyExist) }
        #expect(try await driver.modify(made, from: made, .contents, Data("data".utf8)).item.fork == nil)
    }

    // MARK: Nothing gets lost

    @Test func theSameSizeAndDateAreNotTheSameFile() async throws {
        let there = try await driver.create(Live.item("a.txt", in: folder()), Data("same".utf8)).item
        await #expect(throws: NSFileProviderError(.filenameCollision)) { try await driver.create(there, Data("else".utf8), options: .mayAlreadyExist) }
    }

    @Test func aStaleSaveKeepsItsNameAndLooksToItself() async throws {
        let folder = try await folder()
        var attributes = Attributes()
        attributes.tags = Data([7])
        let first = try await driver.create(Live.item("a.txt", in: folder), Data("first".utf8)).item
        var tagged = first
        (tagged.attributes, tagged.executable) = (attributes.text, true)
        tagged = try await driver.modify(tagged, from: first, [.tagData, .fileSystemFlags]).item
        _ = try await driver.modify(tagged, from: tagged, .contents, Data("theirs".utf8))
        var mine = tagged
        mine.name = "b.txt"
        let done = try await driver.modify(mine, from: tagged, [.contents, .filename], Data("mine".utf8))
        #expect(done.fetch && done.item.name == "a.txt")
        let copy = try #require(try await driver.list(.init(folder)).first { $0.id != first.id })
        #expect(copy.name.hasPrefix("b (") && copy.executable && Attributes(copy.attributes).tags == Data([7]))
        #expect(copy.created == first.created)
    }

    @Test func savingBringsBackWhatWasThrownAway() async throws {
        let folder = try await folder()
        let file = try await driver.create(Live.item("a.txt", in: folder), Data("x".utf8)).item
        let observed = try await server.item(folder)
        _ = try await server.change(folder, Patch(base: observed.contentRev, seen: observed.metaRev, trashed: true))
        let saved = try await driver.modify(file, from: file, .contents, Data("y".utf8)).item
        #expect(saved.trashed == nil && saved.parent != folder)
        // In the trash here too, it stays there.
        var binned = try await server.change(saved.id, Patch(base: saved.contentRev, seen: saved.metaRev, trashed: true))
        binned.modified += 1
        #expect(try await driver.modify(binned, from: binned, .contents, Data("z".utf8)).item.trashed != nil)
        try await driver.delete(saved.id)
    }

    /// The system deletes a file from the disk if it hears that it doesn't exist.
    @Test func anEditIsKeptWhateverBecameOfTheFile() async throws {
        let folder = try await folder()
        let file = try await driver.create(Live.item("a.txt", in: folder), Data("x".utf8)).item
        try await server.call("DELETE", "/api/items/\(file.id)", query: ["for_good": "true"])
        let saved = try await driver.modify(file, from: file, .contents, Data("mine".utf8)).item
        #expect(saved.id != file.id && saved.parent == folder && saved.name == "a.txt")
        #expect(try await driver.fetch(saved.id).0 == Data("mine".utf8))
        // Without new contents there is nothing to keep.
        await #expect(throws: NSFileProviderError(.noSuchItem)) { try await driver.modify(file, from: file, .filename) }

        // Moved into a folder that is gone: it's that one the system should look at.
        let other = try await driver.create(Live.item("other", in: folder, .folder)).item
        try await server.call("DELETE", "/api/items/\(other.id)", query: ["for_good": "true"])
        var moved = saved
        moved.parent = other.id
        for fields in [NSFileProviderItemFields.parentItemIdentifier, [.parentItemIdentifier, .contents]] {
            do {
                _ = try await driver.modify(moved, from: saved, fields, fields.contains(.contents) ? Data("new".utf8) : nil)
                Issue.record("went nowhere")
            } catch let error as NSError {
                #expect(error.code == NSFileProviderError.noSuchItem.rawValue)
                #expect(error.userInfo[NSFileProviderErrorNonExistentItemIdentifierKey] as? String == other.id)
            }
        }
        // With its place gone as well, it gets another.
        try await server.call("DELETE", "/api/items/\(folder)", query: ["for_good": "true"])
        let kept = try await driver.modify(saved, from: saved, .contents, Data("new".utf8)).item
        #expect(try await driver.see(#require(kept.parent)).name == "Recovered")
        #expect(try await driver.fetch(kept.id).0 == Data("new".utf8))
    }

    @Test func nothingPassesForSavedThatIsNot() async throws {
        let folder = try await folder()
        var link = Live.item("latest", in: folder, .link)
        link.target = "x"
        let made = try await driver.create(link).item
        var plain = made
        plain.target = nil
        let file = try await driver.create(Live.item("a.txt", in: folder), Data("x".utf8)).item
        await #expect(throws: NSFileProviderError(.cannotSynchronize)) { try await driver.modify(plain, from: made, .contents, Data("text".utf8)) }
        await #expect(throws: NSFileProviderError(.cannotSynchronize)) { try await driver.modify(file, from: file, .contents) }
        await #expect(throws: NSFileProviderError(.cannotSynchronize)) { try await driver.modify(file, from: file, .contents, at: Live.package()) }
        #expect(try await driver.fetch(file.id).0 == Data("x".utf8))
    }

    @Test func staleTrashAndRetargetAreRefused() async throws {
        let folder = try await folder()
        let old = try await driver.create(Live.item("notes", in: folder), Data("old".utf8)).item
        let newer = try await driver.modify(old, from: old, .contents, Data("new".utf8)).item
        var moved = old
        moved.trashed = 1
        let trash = moved
        // The answer has it where it was, with what is new in it.
        let back = try await driver.modify(trash, from: old, .parentItemIdentifier)
        #expect(back.item.trashed == nil && back.item.parent == folder && back.item.contentRev == newer.contentRev && back.fetch)
        #expect(try await server.visible(old.id).contentRev == newer.contentRev)
        var template = Live.item("latest", in: folder, .link)
        template.target = "a"
        let link = try await driver.create(template).item
        var edit = link
        edit.target = "b"
        _ = try await driver.modify(edit, from: link, .contents)
        edit.target = "c"
        let stale = edit
        await #expect(throws: NSFileProviderError(.cannotSynchronize)) { try await driver.modify(stale, from: link, .contents) }
        #expect(try await server.visible(link.id).target == "b")
    }

    @Test func deletingAFolderKeepsWhatOthersPutThere() async throws {
        let folder = try await folder()
        let old = try await driver.create(Live.item("old.txt", in: folder), Data("x".utf8)).item
        let newer = try await driver.modify(old, from: old, .contents, Data("newer".utf8)).item
        await #expect(throws: NSFileProviderError(.deletionRejected)) { try await driver.delete(old.id, seen: old) }
        try await driver.delete(folder, options: .recursive)
        try await driver.delete(folder, options: .recursive) // Again, as after a crash.
        await #expect(throws: NSFileProviderError(.noSuchItem)) { try await driver.see(folder) }
        #expect(try await driver.list(.trashContainer).allSatisfy { $0.id != folder })
        // The web still has it.
        #expect(try await server.call("GET", "/api/trash", query: ["all": "true"], as: [Item].self).contains { $0.id == folder })
        _ = try await server.change(folder, Patch(trashed: false))
        #expect(try await driver.fetch(newer.id).0 == Data("newer".utf8))
    }

    @Test func foldersThatWouldGoInsideEachOther() async throws {
        let top = try await folder()
        let (a, b) = (try await driver.create(Live.item("a", in: top, .folder)).item, try await driver.create(Live.item("b", in: top, .folder)).item)
        _ = try await server.change(b.id, Patch(parent: a.id))
        var moved = a
        (moved.parent, moved.name) = (b.id, "c")
        let done = try await driver.modify(moved, from: a, [.parentItemIdentifier, .filename]).item
        #expect(done.parent == top && done.name == "c")
    }

    @Test func officesMarksStayHere() async throws {
        let folder = try await folder()
        await #expect(throws: NSFileProviderError(.excludedFromSync)) { try await driver.create(Live.item("~$a.docx", in: folder), Data("x".utf8)) }
        let file = try await driver.create(Live.item("Strasse", in: folder), Data("x".utf8)).item
        await #expect(throws: NSFileProviderError(.filenameCollision)) { try await driver.create(Live.item("Straße", in: folder), Data("y".utf8)) }
        var away = file
        away.name = "Strasse.nosync"
        await #expect(throws: NSFileProviderError(.excludedFromSync)) { try await driver.modify(away, from: file, .filename) }
    }

    /// The system keeps a deleted folder until it has heard the same of all that is in it, and asks.
    @Test func aFolderDeletedElsewhereIsGoneWithAllInIt() async throws {
        let space = try #require(try await driver.list(.rootContainer).first), top = try await folder()
        let inner = try await driver.create(Live.item("in", in: top, .folder)).item
        let file = try await driver.create(Live.item("a.txt", in: inner.id), Data("x".utf8)).item
        let since = NSFileProviderSyncAnchor(Data(try await server.call("GET", "/api/changes", as: Changes.self).cursor.utf8))
        try await server.call("DELETE", "/api/items/\(top)")
        let deleted = try await ChangeEnumerator(server).changes(since: since).deleted.filter([top, inner.id, file.id].contains)
        #expect(deleted == [file.id, inner.id, top])
        for id in deleted { await #expect(throws: NSFileProviderError(.noSuchItem)) { try await server.visible(id) } }
        await #expect(throws: NSFileProviderError(.noSuchItem)) { try await driver.list(.init(inner.id)) }
        _ = try await server.change(top, Patch(trashed: false))
        #expect(try await driver.list(.init(inner.id)).map(\.id) == [file.id])
        #expect(try await server.visible(file.id).parent == inner.id)
        // Its date changes here with all that is put in it. That mustn't end in an error.
        var dated = space
        dated.modified += 1000
        #expect(try await driver.modify(dated, from: space, .contentModificationDate).item.id == space.id)
    }

    @Test func countsWhatWasDeleted() async throws {
        let folder = try await folder()
        for n in 0..<3 { _ = try await driver.create(Live.item("\(n)", in: folder), Data("x".utf8)) }
        let since = try await server.deletions(since: 0).now
        try await driver.delete(folder, options: .recursive)
        #expect(try await server.deletions(since: since).files >= 3)
        #expect(try await server.deletions(since: since + 3_600_000).files == 0)
    }

    @Test func aLabelStaysWithWhatHasIt() async throws {
        let top = try await folder()
        let folder = try await driver.create(Live.item("Drawings", in: top, .folder)).item
        let made = try await driver.create(Live.item("a.txt", in: folder.id), Data("x".utf8)).item
        #expect(made.label == nil)
        #expect(try await server.label(folder.id, "CUI").label == "CUI")
        let file = try await driver.see(made.id)
        #expect(file.label == "CUI" && FileItem(file).itemVersion.metadataVersion != FileItem(made).itemVersion.metadataVersion)
        #expect(try await driver.create(Live.item("new.txt", in: folder.id), Data("y".utf8)).item.label == "CUI")
        var moved = file
        moved.parent = top
        #expect(try await driver.modify(moved, from: file, .parentItemIdentifier).item.label == "CUI")
        // Finder copies the attribute, which says it to the server.
        var copy = Live.item("a copy.txt", in: top)
        copy.label = "CUI"
        #expect(try await driver.create(copy, Data("x".utf8)).item.label == "CUI")
        // Over something without one, it brings its own.
        let plain = try await driver.create(Live.item("b.txt", in: top), Data("b".utf8)).item
        var over = plain
        over.label = "CUI"
        #expect(try await driver.modify(over, from: plain, .contents, Data("x".utf8)).item.label == "CUI")
        // One that was taken away elsewhere doesn't come back with a save.
        #expect(try await server.label(file.id, nil).label == nil)
        #expect(try await driver.modify(moved, from: moved, .contents, Data("z".utf8)).item.label == nil)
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
    static let driver = driver(account)
    static func driver(_ account: Account?, _ conflicts: Conflicts = Conflicts(folder: nil)) -> FilesExtension {
        FilesExtension(account: { account }, temporaryFolder: { .temporaryDirectory }, conflicts: conflicts)
    }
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

    /// With one of everything a package can have in it.
    static func package(large: Int = Server.partSize + 77) throws -> URL {
        let package = URL.temporaryDirectory.appending(path: UUID().uuidString, directoryHint: .isDirectory)
        let files = FileManager.default, inside = package.appending(path: "Contents")
        try files.createDirectory(at: inside.appending(path: "empty folder"), withIntermediateDirectories: true)
        try Data("text".utf8).write(to: package.appending(path: "TXT.rtf"))
        try random(large).write(to: inside.appending(path: "large"))
        try Data("#!/bin/sh".utf8).write(to: inside.appending(path: "run"))
        try files.setAttributes([.posixPermissions: 0o755], ofItemAtPath: inside.appending(path: "run").path)
        try Data().write(to: inside.appending(path: "Å nothing"))
        try Data("fork".utf8).write(to: inside.appending(path: "forked"))
        try Disk.setFork(of: inside.appending(path: "forked"), from: file(Data("rsrc".utf8)))
        let locked = inside.appending(path: "locked")
        try Data("fork".utf8).write(to: locked)
        let tag = [UInt8]("tags".utf8)
        setxattr(locked.path, "com.apple.metadata:_kMDItemUserTags", tag, tag.count, 0, 0)
        try files.setAttributes([.posixPermissions: 0o444, .modificationDate: Date(milliseconds: 1_500_000_000_123)], ofItemAtPath: locked.path)
        try files.createSymbolicLink(atPath: package.appending(path: "Current").path, withDestinationPath: "Contents/run")
        return package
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
        try await create(item, at: data.map(Live.file), options: options)
    }

    func create(_ item: Item, at file: URL?, options: NSFileProviderCreateItemOptions = []) async throws -> Answered {
        try await withCheckedThrowingContinuation { done in
            _ = createItem(basedOn: FileItem(item), fields: Live.fields, contents: file, options: options, request: .init()) { item, pending, fetch, error in
                done.resume(with: Self.result(error, (item as? FileItem).map { Answered(item: $0.item, pending: pending, fetch: fetch) }))
            }
        }
    }

    func modify(
        _ item: Item, from old: Item, _ fields: NSFileProviderItemFields, _ data: Data? = nil, options: NSFileProviderModifyItemOptions = []
    ) async throws -> Answered {
        try await modify(item, from: old, fields, at: data.map(Live.file), options: options)
    }

    func modify(
        _ item: Item, from old: Item, _ fields: NSFileProviderItemFields, at file: URL?, options: NSFileProviderModifyItemOptions = []
    ) async throws -> Answered {
        try await withCheckedThrowingContinuation { done in
            _ = modifyItem(
                FileItem(item), baseVersion: FileItem(old).itemVersion, changedFields: fields, contents: file, options: options, request: .init()
            ) { item, pending, fetch, error in
                done.resume(with: Self.result(error, (item as? FileItem).map { Answered(item: $0.item, pending: pending, fetch: fetch) }))
            }
        }
    }

    func fetch(_ id: String) async throws -> (Data, Item) {
        let (file, item) = try await fetchFile(id)
        return (try Data(contentsOf: file), item)
    }

    func fetchFile(_ id: String, reusing old: URL? = nil) async throws -> (URL, Item) {
        try await withCheckedThrowingContinuation { done in
            let answer = { @Sendable (file: URL?, item: (any NSFileProviderItem)?, error: (any Error)?) in
                done.resume(with: Self.result(error, file.map { ($0, (item as! FileItem).item) }))
            }
            if let old {
                let version = NSFileProviderItemVersion()
                _ = fetchContents(
                    for: .init(id), version: nil, usingExistingContentsAt: old, existingVersion: version, request: .init(), completionHandler: answer)
            } else {
                _ = fetchContents(for: .init(id), version: nil, request: .init(), completionHandler: answer)
            }
        }
    }

    func see(_ id: String) async throws -> Item {
        try await withCheckedThrowingContinuation { done in
            _ = item(for: .init(id), request: .init()) { item, error in done.resume(with: Self.result(error, (item as? FileItem)?.item)) }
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

    func delete(_ id: String, seen item: Item? = nil, options: NSFileProviderDeleteItemOptions = []) async throws {
        try await withCheckedThrowingContinuation { (done: CheckedContinuation<Void, any Error>) in
            let version = item.map { FileItem($0).itemVersion } ?? NSFileProviderItemVersion()
            _ = deleteItem(identifier: .init(id), baseVersion: version, options: options, request: .init()) { error in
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
        if let error, (error as NSError).userInfo[NSFileProviderErrorNonExistentItemIdentifierKey] != nil { return .failure(error) }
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

import FileProvider
import Foundation
import Testing
import UniformTypeIdentifiers

private func item(_ change: (inout Item) -> Void = { _ in }) -> Item {
    var item = Item(
        id: "f1", space: "s1", parent: "p1", name: "Plan.txt", kind: .file, size: 12, executable: false, contentRev: 3,
        metaRev: 5, created: 1_000, modified: 2_500, trashed: nil, role: .editor, shared: false, attributes: nil)
    change(&item)
    return item
}

@Suite struct ItemTests {
    @Test func readsWhatTheServerSends() throws {
        let json = #"""
            {"id":"a","space":"s","parent":null,"name":"Å","kind":"space","size":0,"executable":false,"content_rev":1,
             "meta_rev":2,"created":1,"modified":2,"trashed":null,"role":"viewer","shared":true}
            """#
        let read = try Server.decoder.decode(Item.self, from: Data(json.utf8))
        #expect(read.metaRev == 2 && read.kind == .space && read.parent == nil && read.attributes == nil)
    }

    @Test func aSupersededReceiptRequiresANewDownload() throws {
        let bytes = try JSONEncoder().encode(item())
        let decoder = JSONDecoder()
        for flag in ["", ",\"refresh\":true"] {
            let json = "{\"item\":\(String(decoding: bytes, as: UTF8.self))\(flag)}"
            let receipt = try decoder.decode(Committed.self, from: Data(json.utf8))
            #expect(receipt.needsFetch == !flag.isEmpty)
        }
    }

    @Test func belongsWhereItIs() {
        #expect(FileItem(item()).parentItemIdentifier.rawValue == "p1")
        #expect(FileItem(item { $0.trashed = 9 }).parentItemIdentifier == .trashContainer)
        #expect(FileItem(item { ($0.kind, $0.parent) = (.space, nil) }).parentItemIdentifier == .rootContainer)
    }

    @Test func viewersOnlyRead() {
        let seen = FileItem(item { $0.role = .viewer })
        #expect(seen.capabilities == .allowsReading)
        #expect(!seen.fileSystemFlags.contains(.userWritable))
        let space = FileItem(item { ($0.kind, $0.parent) = (.space, nil) })
        #expect(space.capabilities.contains(.allowsAddingSubItems) && !space.capabilities.contains(.allowsRenaming))
    }

    @Test func whatSharingAllows() throws {
        let shared = FileItem(item { ($0.kind, $0.parent, $0.isShare, $0.canShare) = (.space, nil, true, false) })
        #expect(shared.capabilities.contains(.allowsRenaming) && !shared.capabilities.contains(.allowsTrashing))
        let fixed = FileItem(item { ($0.kind, $0.fixed) = (.folder, true) })
        #expect(fixed.capabilities.contains(.allowsRenaming))
        #expect(fixed.capabilities.isDisjoint(with: [.allowsReparenting, .allowsTrashing, .allowsDeleting]))
        #expect(fixed.itemVersion.metadataVersion != FileItem(item { $0.kind = .folder }).itemVersion.metadataVersion)

        // Finder's menu, as the rule in Info.plist has it. The system's own
        // items have this older name of the type.
        let plist = URL(filePath: #filePath).deletingLastPathComponent().appending(path: "../Support/Files-Info.plist")
        let info = try #require(NSDictionary(contentsOf: plist)?["NSExtension"] as? [String: Any])
        let actions = try #require(info["NSExtensionFileProviderActions"] as? [[String: String]])
        func isOffered(_ items: FileItem..., as name: String = "Share with…") -> Bool {
            let rule = actions.first { $0["NSExtensionFileProviderActionName"] == name }!["NSExtensionFileProviderActionActivationRule"]!
            let seen = items.map { item in
                ["isTrashed": item.item.trashed != nil, "typeIdentifier": item.contentType.identifier, "userInfo": item.userInfo ?? [:]] as [String: Any]
            }
            return NSPredicate(format: rule).evaluate(with: ["fileproviderItems": seen], substitutionVariables: nil)
        }
        let mine = FileItem(item { ($0.kind, $0.canShare) = (.folder, true) })
        #expect(isOffered(mine) && isOffered(FileItem(item { $0.kind = .folder })), "also if it isn't known")
        #expect(!isOffered(shared) && !isOffered(mine, mine) && !isOffered(FileItem(item())))
        #expect(!isOffered(FileItem(item { ($0.kind, $0.canShare, $0.trashed) = (.folder, true, 1) })))
        // The past, unless the server says that it isn't theirs to see.
        for (name, kind) in [("Browse History…", Item.Kind.folder), ("Timeline of Changes…", .file)] {
            #expect(isOffered(FileItem(item { $0.kind = kind }), as: name))
            #expect(!isOffered(FileItem(item { ($0.kind, $0.role, $0.past) = (kind, .viewer, false) }), as: name))
        }
        let viewed = FileItem(item { ($0.role, $0.past) = (.viewer, false) }), before = FileItem(item { $0.role = .viewer })
        #expect(viewed.itemVersion.metadataVersion != before.itemVersion.metadataVersion && viewed.itemVersion.contentVersion == before.itemVersion.contentVersion)
    }

    /// The warnings in Info.plist, by what they would say for each move.
    @Test func warnsWhenAMoveChangesWhoSeesIt() throws {
        let plist = URL(filePath: #filePath).deletingLastPathComponent().appending(path: "../Support/Files-Info.plist")
        let info = try #require(NSDictionary(contentsOf: plist)?["NSExtension"] as? [String: Any])
        let rules = try #require(info["NSFileProviderUserInteractions"] as? [[String: Any]])
        func seen(_ item: any NSFileProviderItem) -> [String: Any] {
            ["filename": item.filename, "isShared": (item as? FileItem)?.isShared ?? false, "userInfo": item.userInfo! as Any]
        }
        func warning(_ action: String, _ source: FileItem, to place: (any NSFileProviderItem)? = nil) throws -> String? {
            var asked: [String: Any] = ["action": action, "sourceItem": seen(source), "sourceItemsCount": 1]
            asked["destinationItem"] = place.map(seen)
            func matches(_ rule: [String: Any]) throws -> Bool {
                NSPredicate(format: try #require(rule["ActivationRule"] as? String)).evaluate(with: asked)
            }
            let found = try rules.filter(matches)
            #expect(found.count < 2)
            let inner = try (found.first?["SubInteractions"] as? [[String: Any]])?.filter(matches)
            #expect(inner == nil || inner?.count == 1)
            #expect((inner?.first?["Alert"] as? [String: Any])?.count ?? 3 >= 3)
            return inner?.first?["SuppressionIdentifier"] as? String
        }
        func folder(_ zone: String?, _ others: Bool, isShare: Bool = false) -> FileItem {
            FileItem(item { ($0.kind, $0.zone, $0.shared, $0.isShare) = (.folder, zone, others, isShare) })
        }
        func file(_ zone: String?, _ others: Bool) -> FileItem { FileItem(item { ($0.zone, $0.shared) = (zone, others) }) }
        let own = folder("me", false), shared = folder("a", true, isShare: true), inside = folder("a", true), team = folder("t", true)
        #expect(try warning("Move", file("me", false), to: shared) == "shown")
        #expect(try warning("Move", file("a", true), to: team) == "shown")
        #expect(try warning("Move", shared, to: team) == "shown")
        #expect(try warning("Move", file("a", true), to: own) == "hidden")
        #expect(try warning("Move", shared, to: own) == nil, "the share goes along")
        #expect(try warning("Move", file("a", true), to: inside) == nil && warning("Move", file("me", false), to: own) == nil)
        #expect(try warning("Copy", file("me", false), to: shared) == nil)
        #expect(try warning("MoveOut", file("a", true)) == "out" && warning("MoveOut", file("me", false)) == nil)
        #expect(try warning("Trash", shared) == "trash" && warning("Trash", inside) == nil && warning("Trash", own) == nil)
        // From a server that doesn't say, or known here since before.
        #expect(try warning("Move", file(nil, false), to: team) == nil && warning("Move", file(nil, false), to: folder(nil, true)) == nil)
        #expect(try warning("Move", file("me", false), to: Container(.rootContainer)) == nil)
    }

    @Test func rememberedWarningsStaySilent() {
        let name = "filgruvan-tests-\(UUID().uuidString)"
        defer { UserDefaults().removePersistentDomain(forName: name) }
        let warnings = Warnings(store: UserDefaults(suiteName: name))
        warnings.set("shown", silent: true)
        warnings.set("out", silent: true)
        warnings.set("out", silent: false)
        #expect(Warnings(store: UserDefaults(suiteName: name)).silent == ["shown"])
        warnings.showAll()
        #expect(warnings.silent.isEmpty)
    }

    @Test func onlyTheSharedFolderHasABadge() throws {
        let plain = FileItem(item { $0.kind = .folder }), mine = FileItem(item { ($0.kind, $0.shared, $0.isShare) = (.folder, true, true) })
        #expect(mine.decorations?.count == 1 && mine.itemVersion.metadataVersion != plain.itemVersion.metadataVersion)
        #expect(FileItem(item { ($0.kind, $0.parent, $0.shared) = (.space, nil, true) }).decorations?.count == 1)
        for other in [plain, FileItem(item { $0.shared = true }), FileItem(item { ($0.kind, $0.shared) = (.folder, true) }),
            FileItem(item { ($0.kind, $0.parent) = (.space, nil) }), FileItem(item { ($0.kind, $0.isShare, $0.trashed) = (.folder, true, 1) })]
        {
            #expect(other.decorations == nil)
        }
        // Whose it is. Finder takes what has no owner for this person's.
        let hers = FileItem(item { ($0.kind, $0.parent, $0.shared, $0.isShare, $0.owner) = (.space, nil, true, true, "Ann Berg") })
        #expect(mine.isShared && mine.isSharedByCurrentUser && mine.ownerNameComponents == nil)
        #expect(hers.isShared && !hers.isSharedByCurrentUser && hers.ownerNameComponents?.formatted() == "Ann Berg")
        #expect(!FileItem(item { ($0.kind, $0.parent, $0.shared) = (.space, nil, true) }).isShared)
        // Finder only knows those in Info.plist.
        let plist = URL(filePath: #filePath).deletingLastPathComponent().appending(path: "../Support/Files-Info.plist")
        let info = try #require(NSDictionary(contentsOf: plist)?["NSExtension"] as? [String: Any])
        let known = try #require(info["NSFileProviderDecorations"] as? [[String: Any]]).compactMap { ($0["Identifier"] as? String)?.split(separator: ".").last }
        #expect(known.contains { mine.decorations?.first?.rawValue.hasSuffix(".\($0)") == true })
    }

    @Test func aLabelShowsAndGoesAlongWithACopy() throws {
        let plain = FileItem(item()), cui = FileItem(item { $0.label = "CUI" })
        func ends(_ item: FileItem) -> [String] { (item.decorations ?? []).map { String($0.rawValue.split(separator: ".").last!) } }
        #expect(ends(cui) == ["label-cui", "label"] && ends(plain).isEmpty)
        #expect(ends(FileItem(item { $0.label = "Board only" })) == ["label"], "there is no oval for that")
        #expect(ends(FileItem(item { ($0.kind, $0.isShare, $0.label) = (.folder, true, "ITAR") })) == ["shared", "label-itar", "label"])
        #expect(cui.userInfo?["label"] as? String == "CUI")
        #expect(plain.itemVersion.metadataVersion != cui.itemVersion.metadataVersion && plain.itemVersion.contentVersion == cui.itemVersion.contentVersion)
        #expect(FileItem.hadLabel(cui.itemVersion) && !FileItem.hadLabel(plain.itemVersion))
        // Finder leaves it on a copy. The server is told it by itself.
        #expect(cui.copiedLabel == "CUI" && plain.copiedLabel == nil)
        #expect(Attributes().updated(from: cui, .extendedAttributes) == Attributes())
        #expect(FilesExtension.patch(item { $0.label = "CUI" }, cui, .extendedAttributes) == Patch())
        // All of them, and their pictures, are in Info.plist.
        let support = URL(filePath: #filePath).deletingLastPathComponent().appending(path: "../Support")
        let files = try #require(NSDictionary(contentsOf: support.appending(path: "Files-Info.plist"))?["NSExtension"] as? [String: Any])
        let known = try #require(files["NSFileProviderDecorations"] as? [[String: Any]])
        let types = try #require(NSDictionary(contentsOf: support.appending(path: "App-Info.plist"))?["UTExportedTypeDeclarations"] as? [[String: Any]])
        for label in ["CUI", "ITAR", "Confidential"] {
            for end in ends(FileItem(item { $0.label = label })) {
                let one = try #require(known.first { ($0["Identifier"] as? String)?.hasSuffix(".\(end)") == true })
                guard let badge = one["BadgeImageType"] as? String else { continue }
                let picture = try #require(types.first { $0["UTTypeIdentifier"] as? String == badge }?["UTTypeIconFile"] as? String)
                #expect(FileManager.default.fileExists(atPath: support.appending(path: "Labels/\(picture)").path))
            }
        }
    }

    /// The files in it are read-only on the disk, so it is fetched again when
    /// this person may change it.
    @Test func aPackageIsAnotherOneForWhoMayOnlyView() {
        let mine = FileItem(item { $0.kind = .package }).itemVersion, viewed = FileItem(item { ($0.kind, $0.role) = (.package, .viewer) }).itemVersion
        #expect(mine.contentVersion != viewed.contentVersion && FileItem.revision(of: viewed) == 3 && FileItem.revision(of: mine) == 3)
        #expect(FileItem(item()).itemVersion.contentVersion == FileItem(item { $0.role = .viewer }).itemVersion.contentVersion)
    }

    @Test func closingAPackage() throws {
        let package = try Live.package(large: 10), before = try Package.list(package).entries
        let copy = URL.temporaryDirectory.appending(path: UUID().uuidString)
        defer { for place in [package, copy] { try? FileManager.default.removeItem(at: place) } }
        #expect(!Package.isClosed(package))
        try Package.close(package)
        try FileManager.default.copyItem(at: package, to: copy)
        for place in [package, copy] {
            #expect(Package.isClosed(place) && access(place.appending(path: "TXT.rtf").path, W_OK) != 0)
            // To the server it is as it was: only what its owner locked is locked.
            let after = try Package.list(place).entries
            #expect(after.map { Attributes($0.attributes).readOnly } == before.map { Attributes($0.attributes).readOnly })
            #expect(after.map(\.executable) == before.map(\.executable) && Package.isSame(after, before))
            #expect(after.allSatisfy { Attributes($0.attributes).extended?["com.twarge.filgruvan.viewed"] == nil })
        }
        #expect(before.contains { Attributes($0.attributes).readOnly == true })
        // The system has to be able to replace it.
        try FileManager.default.removeItem(at: package)
    }

    @Test func renamingDoesNotDownloadAgain() {
        let (before, after) = (FileItem(item()).itemVersion, FileItem(item { $0.metaRev = 6 }).itemVersion)
        #expect(before.contentVersion == after.contentVersion && before.metadataVersion != after.metadataVersion)
        #expect(FileItem.revision(of: after) == 3)
        #expect(FileItem.revision(of: .init(contentVersion: NSFileProviderItemVersion.beforeFirstSyncComponent, metadataVersion: Data())) == nil)
    }

    @Test func foldersAreFoldersAndPackagesAreDocuments() {
        #expect(FileItem(item { ($0.kind, $0.name) = (.folder, "Photos 2.0") }).contentType == .folder)
        #expect(FileItem(item { ($0.kind, $0.name) = (.folder, "Text.rtfd") }).contentType == .folder)
        #expect(FileItem(item { ($0.kind, $0.name) = (.package, "Text.rtfd") }).contentType == .rtfd)
        #expect(FileItem(item { ($0.kind, $0.name) = (.package, "X.unheard-of") }).contentType.conforms(to: .package))
        #expect(FileItem(item { ($0.kind, $0.name) = (.package, "X") }).contentType == .package)
        #expect(FileItem(item { ($0.kind, $0.name, $0.target) = (.link, "L.txt", "x") }).contentType == .symbolicLink)
        #expect(FileItem(item { $0.attributes = #"{"alias":true}"# }).contentType == .aliasFile)
        #expect(FileItem(item()).contentType == .plainText)
    }

    @Test func downloadsCanBeRemoved() {
        #expect(Container(.rootContainer).contentPolicy == .downloadLazily)
        #expect(FileItem(item()).contentPolicy == .inherited)
    }

    @Test func tagsSurviveTheTrip() {
        var kept = Attributes()
        (kept.tags, kept.extended) = (Data([1, 2]), ["com.example.x#S": Data([3])])
        let shown = FileItem(item { $0.attributes = kept.text })
        #expect(shown.tagData == Data([1, 2]) && shown.extendedAttributes == ["com.example.x#S": Data([3])])
        #expect(Attributes().updated(from: shown, .attributes) == kept)
        #expect(Attributes("nonsense") == Attributes())
    }

    // MARK: Changes from the Mac

    @Test func sendsOnlyWhatChanged() {
        let mine = FileItem(item { ($0.name, $0.modified, $0.executable) = ("New.txt", 9_000, true) })
        #expect(FilesExtension.patch(item(), mine, .filename) == Patch(name: "New.txt"))
        #expect(FilesExtension.patch(item(), mine, [.contentModificationDate, .fileSystemFlags]) == Patch(executable: true, modified: 9_000))
        #expect(FilesExtension.patch(item(), mine, .lastUsedDate) == Patch())
        // Not allowed, and not a thing that anyone did.
        var space = item()
        (space.kind, space.parent) = (.space, nil)
        #expect(FilesExtension.patch(space, mine, [.contentModificationDate, .creationDate, .tagData]) == Patch())
        #expect(FilesExtension.patch(item(), FileItem(item()), [.filename, .parentItemIdentifier, .tagData]) == Patch())
    }

    @Test func keepsReadOnly() {
        let locked = FileItem(item { $0.attributes = #"{"readOnly":true}"# })
        #expect(!locked.fileSystemFlags.contains(.userWritable))
        #expect(Attributes(FilesExtension.patch(item(), locked, .fileSystemFlags).attributes).readOnly == true)
        #expect(Attributes(FilesExtension.patch(locked.item, FileItem(item()), .fileSystemFlags).attributes).readOnly == nil)
    }

    @Test func leavesOutWhatIsOnlyForThisMac() {
        for name in ["~$Plan.docx", ".~lock.Plan.odt#", "Build.nosync", "Plan.txt.sb-1a2b3c4d-Xy12Zz"] { #expect(Exceptions.stayHere(name)) }
        for name in ["Plan.docx", "~Plan", "nosync", "a.sb-1"] { #expect(!Exceptions.stayHere(name)) }
        #expect(Exceptions.isLibrary("Photos Library.photoslibrary") && !Exceptions.isLibrary("Photos"))
    }

    @Test func trashesAndPutsBack() {
        let binned = item { $0.trashed = 1 }
        #expect(FilesExtension.patch(item(), FileItem(binned), .parentItemIdentifier) == Patch(trashed: true))
        #expect(FilesExtension.patch(binned, FileItem(item()), .parentItemIdentifier) == Patch(parent: "p1", trashed: false))
        #expect(FilesExtension.patch(binned, FileItem(binned), .parentItemIdentifier) == Patch())
    }
}

@Suite struct PackageTests {
    @Test func hashesAsTheServerDoes() throws {
        // Of nothing, and of one part, as `content_hash` in model.rs has them.
        #expect(Disk.hash(Data()) == "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855")
        let file = try Live.file(Live.random(Server.partSize + 1))
        #expect(try Disk.hash(file) != Disk.hash(Data(contentsOf: file)), "of its parts, not of the whole")
        #expect(try Disk.hash(Live.file(Data("x".utf8))) == Disk.hash(Data("x".utf8)))
    }

    @Test func neverWritesOutsideOfAPackage() {
        func file(_ path: String) -> Entry { Entry(path: path, kind: .file, object: "o") }
        let (folder, link) = (Entry(path: "a", kind: .folder), Entry(path: "a", kind: .link, target: "/etc"))
        #expect(Package.isSafe([folder, file("a/b")]))
        for bad in [[file("../b")], [file("../\u{301}b")], [file("/\u{301}b")], [file("/b")], [folder, file("a/../b")], [file("a/b")], [link, file("a/b")], [folder, file("a/")], [file("")]] {
            #expect(!Package.isSafe(bad), "\(bad.map(\.path))")
        }
    }
}

@Suite struct RangeTests {
    let part = Int64(Server.partSize)

    @Test func fetchesWholeParts() {
        let size = 100 * part
        #expect(FilesExtension.widen(NSRange(location: Int(5 * part) + 7, length: 10), to: 16384, size: size) == 5 * part..<6 * part)
        #expect(FilesExtension.widen(NSRange(location: Int(6 * part) - 1, length: 2), to: 16384, size: size) == 5 * part..<7 * part)
        #expect(FilesExtension.widen(NSRange(location: Int(size) - 5, length: 5), to: 16384, size: size + 3) == 99 * part..<100 * part)
    }

    @Test func fetchesEverythingWhenThatIsSimpler() {
        #expect(FilesExtension.widen(NSRange(location: 0, length: 10), to: 16384, size: 3 * part) == 0..<3 * part)
        #expect(FilesExtension.widen(NSRange(location: 0, length: Int(60 * part)), to: 16384, size: 100 * part) == 0..<100 * part)
        #expect(FilesExtension.widen(NSRange(location: Int(200 * part), length: 10), to: 16384, size: 100 * part) == 0..<100 * part)
        #expect(FilesExtension.widen(NSRange(location: 0, length: 0), to: 16384, size: 0) == 0..<0)
    }
}

@Suite struct ErrorTests {
    @Test(arguments: [
        ("signed_out", NSFileProviderError.notAuthenticated), ("not_found", .noSuchItem), ("cursor_expired", .syncAnchorExpired),
        ("over_quota", .insufficientQuota), ("forbidden", .cannotSynchronize), ("unavailable", .serverUnreachable),
        ("sign_in_again", .notAuthenticated), ("internal", .serverUnreachable), ("name_taken", .filenameCollision),
    ])
    func speaksTheSystemsLanguage(code: String, expected: NSFileProviderError.Code) {
        let error = providerError(Problem(status: 0, code: code, message: ""))
        #expect(error.domain == NSFileProviderErrorDomain && error.code == expected.rawValue)
    }

    /// The app takes the files off the Mac only if someone ended its session.
    /// After a restore, they may be newer than what the server has.
    @Test func aRestoredServerTakesNothingAway() {
        #expect(Problem.isSignedOut(Problem(status: 401, code: "signed_out", message: "")))
        #expect(!Problem.isSignedOut(Problem(status: 401, code: "sign_in_again", message: "")))
    }

    @Test func sendsAgainWhatTheServerLost() async throws {
        let server = Server(address: URL(string: "http://localhost:1")!), progress = Progress(totalUnitCount: 4)
        for (code, most) in [("part_damaged", 3), ("upload_gone", 3), ("invalid", 1)] {
            var tries = 0
            await #expect(throws: Problem.self) {
                try await server.sendingAgain(progress) {
                    #expect(progress.completedUnitCount == 0, "from the start")
                    progress.completedUnitCount = 4
                    tries += 1
                    throw Problem(status: 409, code: code, message: "")
                }
            }
            #expect(tries == most)
            progress.completedUnitCount = 0
        }
        var tries = 0
        let answer = try await server.sendingAgain(progress) {
            tries += 1
            if tries == 1 { throw Problem(status: 409, code: "part_damaged", message: "") }
            return "saved"
        }
        #expect(answer == "saved" && tries == 2)
    }

    @Test func namesWhatIsInTheWay() {
        let error = providerError(Problem(status: 409, code: "name_taken", message: "", item: item()))
        #expect(error.code == NSFileProviderError.filenameCollision.rawValue)
        #expect((error.userInfo[NSFileProviderErrorItemKey] as? FileItem)?.item.id == "f1")
    }

    @Test func onlyUsesTheTwoAllowedDomains() {
        #expect(providerError(CancellationError()).code == NSUserCancelledError)
        #expect(providerError(URLError(.timedOut)).code == NSFileProviderError.serverUnreachable.rawValue)
        #expect(providerError(POSIXError(.EIO)).domain == NSCocoaErrorDomain)
    }
}

@Suite struct ServerTests {
    @Test(arguments: [
        ("files.example.com", "https://files.example.com"), (" https://files.example.com:8443/files/x ", "https://files.example.com:8443"),
        ("http://localhost:8443", "http://localhost:8443"),
    ])
    func readsAddresses(typed: String, address: String) { #expect(Server.address(from: typed)?.absoluteString == address) }

    @Test(arguments: ["", "http://files.example.com", "ftp://x", "https://ann:secret@files.example.com", "http://localhost.example.com"])
    func refusesOthers(typed: String) { #expect(Server.address(from: typed) == nil) }

    @Test func escapesQuestions() {
        let server = Server(address: URL(string: "https://x")!)
        #expect(server.url("/api/search", ["q": "a+b & c/å"]).absoluteString == "https://x/api/search?q=a%2Bb%20%26%20c/%C3%A5")
    }

    @Test func refusesSomeoneElsesCallback() async {
        let server = Server(address: URL(string: "https://x")!)
        let asked = Server.SignIn(server, name: "Mac")
        #expect(URLComponents(url: asked.url, resolvingAgainstBaseURL: false)?.queryItems?.first { $0.name == "challenge" }?.value?.count == 43)
        await #expect(throws: URLError.self) { try await asked.finish(server, URL(string: "filgruvan://signed-in?code=x&state=y")!) }
    }
}

import AppKit
import FileProvider
import OSLog
import UniformTypeIdentifiers

/// The driver: the system keeps a replica of the server's files on this Mac,
/// and asks here to fetch what someone opens and to pass on what they change.
final class FilesExtension: NSObject, NSFileProviderReplicatedExtension, Sendable {
    private let account: @Sendable () -> Account?
    private let temporaryFolder: @Sendable () throws -> URL
    private let startOver: @Sendable () async -> Void

    required convenience init(domain: NSFileProviderDomain) {
        let (user, manager) = (domain.identifier.rawValue, Handed(NSFileProviderManager(for: domain)))
        self.init {
            // Read each time, as signing in again changes it while this runs.
            Account.load().flatMap { $0.user.id == user ? $0 : nil }
        } temporaryFolder: {
            guard let manager = manager.value else { throw NSFileProviderError(.providerNotFound) }
            return try manager.temporaryDirectoryURL()
        } startOver: {
            do {
                try await manager.value?.reimportItems(below: .rootContainer)
            } catch {
                Logger(subsystem: "com.twarge.filgruvan", category: "files").error("Couldn't start over: \(error)")
            }
        }
    }

    init(
        account: @escaping @Sendable () -> Account?, temporaryFolder: @escaping @Sendable () throws -> URL,
        startOver: @escaping @Sendable () async -> Void = {}
    ) {
        (self.account, self.temporaryFolder, self.startOver) = (account, temporaryFolder, startOver)
        super.init()
        removeLeftovers()
    }

    func invalidate() {}

    private func server() throws -> Server {
        guard let account = account() else { throw NSFileProviderError(.notAuthenticated) }
        return account.server
    }

    /// The system takes each downloaded file away. Only a crash leaves one.
    private func removeLeftovers() {
        guard let folder = try? temporaryFolder(),
            let files = try? FileManager.default.contentsOfDirectory(at: folder, includingPropertiesForKeys: [.creationDateKey])
        else { return }
        for file in files where file.pathExtension == "filgruvan" {
            let created = try? file.resourceValues(forKeys: [.creationDateKey]).creationDate
            if let created, created < Date(timeIntervalSinceNow: -86400) { try? FileManager.default.removeItem(at: file) }
        }
    }

    private func temporaryFile() throws -> URL {
        try temporaryFolder().appending(path: "\(UUID().uuidString).filgruvan")
    }

    // MARK: Looking

    func enumerator(for container: NSFileProviderItemIdentifier, request: NSFileProviderRequest) throws -> any NSFileProviderEnumerator {
        do {
            let server = try server()
            return container == .workingSet ? ChangeEnumerator(server, startOver: startOver) : FolderEnumerator(server, container)
        } catch {
            throw providerError(error)
        }
    }

    func item(
        for identifier: NSFileProviderItemIdentifier, request: NSFileProviderRequest,
        completionHandler: @escaping (NSFileProviderItem?, (any Error)?) -> Void
    ) -> Progress {
        run { _ -> any NSFileProviderItem & Sendable in
            if [.rootContainer, .trashContainer].contains(identifier) { return Container(identifier) }
            return FileItem(try await self.server().item(identifier.rawValue))
        } then: { result in
            switch result {
            case .success(let item): completionHandler(item, nil)
            case .failure(let error): completionHandler(nil, error)
            }
        }
    }

    // MARK: Fetching

    func fetchContents(
        for identifier: NSFileProviderItemIdentifier, version: NSFileProviderItemVersion?, request: NSFileProviderRequest,
        completionHandler: @escaping (URL?, NSFileProviderItem?, (any Error)?) -> Void
    ) -> Progress {
        run(.file(.downloading)) { progress in
            try await self.fetch(self.server(), identifier.rawValue, progress)
        } then: { result in
            switch result {
            case .success(let (file, item)): completionHandler(file, FileItem(item), nil)
            case .failure(let error): completionHandler(nil, nil, error)
            }
        }
    }

    private func fetch(_ server: Server, _ id: String, _ progress: Progress) async throws -> (URL, Item) {
        var item = try await server.item(id)
        progress.totalUnitCount = max(item.size, 1)
        let file = try temporaryFile()
        let revision = try await server.download(id, to: file, progress: progress)
        // Saved by someone in between: say which revision this really is.
        if revision != item.contentRev { item = try await server.item(id) }
        guard revision == item.contentRev else {
            try? FileManager.default.removeItem(at: file)
            throw NSFileProviderError(.serverUnreachable)
        }
        return (file, item)
    }

    // MARK: Changing

    func createItem(
        basedOn template: NSFileProviderItem, fields: NSFileProviderItemFields, contents: URL?,
        options: NSFileProviderCreateItemOptions, request: NSFileProviderRequest,
        completionHandler: @escaping (NSFileProviderItem?, NSFileProviderItemFields, Bool, (any Error)?) -> Void
    ) -> Progress {
        let (template, contents) = (Handed(template), contents)
        return run(.file(.uploading)) { progress in
            try await self.create(self.server(), template.value, fields, contents, options, progress)
        } then: { result in
            switch result {
            case .success(let made): completionHandler(made.item, made.pending, made.fetch, nil)
            case .failure(let error): completionHandler(nil, [], false, error)
            }
        }
    }

    struct Outcome: Sendable {
        /// None if the item shouldn't be on the Mac.
        var item: FileItem?
        var pending: NSFileProviderItemFields = []
        /// The server has other contents than the Mac.
        var fetch = false
    }

    private func create(
        _ server: Server, _ template: NSFileProviderItem, _ fields: NSFileProviderItemFields, _ contents: URL?,
        _ options: NSFileProviderCreateItemOptions, _ progress: Progress
    ) async throws -> Outcome {
        let type = template.contentType ?? .data
        let isFolder = type.conforms(to: .directory)
        // The server has no such thing as a link, and the top is for spaces.
        guard !type.conforms(to: .symbolicLink), type.conforms(to: .data) || isFolder else {
            throw NSFileProviderError(.excludedFromSync)
        }
        let mayExist = options.contains(.mayAlreadyExist)
        if template.parentItemIdentifier == .rootContainer {
            let spaces = try await FolderEnumerator.spaces(server)
            guard isFolder, let same = spaces.first(where: { $0.isNamed(template.filename) }) else {
                throw NSFileProviderError(.excludedFromSync)
            }
            return Outcome(item: FileItem(same))
        }
        // Made and thrown away before it could be synced. Let it go.
        if template.parentItemIdentifier == .trashContainer { throw NSFileProviderError(.excludedFromSync) }

        let parent = template.parentItemIdentifier.rawValue
        let created = template.creationDate??.milliseconds
        let modified = template.contentModificationDate??.milliseconds
        let attributes = Attributes().updated(from: template, fields)
        let details = attributes == Attributes() ? nil : attributes.text

        if isFolder {
            let folder = NewFolder(parent: parent, name: template.filename, created: created, modified: modified, attributes: details)
            do {
                return Outcome(item: FileItem(try await server.call("POST", "/api/folders", body: folder, as: Item.self)))
            } catch let problem as Problem where problem.code == "name_taken" {
                // Two folders of one name become one, wherever each was made.
                guard let same = problem.item, same.kind != .file else { throw problem }
                return Outcome(item: FileItem(same))
            }
        }

        if mayExist, let same = try await server.child(of: parent, named: template.filename), same.kind == .file {
            // Without contents this is only a name the system remembers. With
            // them, the same size and date are good evidence of the same file.
            let size = try contents.map { try $0.resourceValues(forKeys: [.fileSizeKey]).fileSize ?? 0 }
            if size == nil || (Int64(size!) == same.size && modified == same.modified) { return Outcome(item: FileItem(same)) }
        } else if mayExist, contents == nil {
            return Outcome(item: nil)
        }

        let executable = template.fileSystemFlags?.contains(.userExecutable) ?? false
        let upload = try await server.upload(contents, progress: progress)
        let commit = Commit(
            parent: parent, name: template.filename, executable: executable, created: created, modified: modified,
            attributes: details)
        return Outcome(item: FileItem(try await server.commit(upload, commit).item))
    }

    func modifyItem(
        _ item: NSFileProviderItem, baseVersion version: NSFileProviderItemVersion, changedFields: NSFileProviderItemFields,
        contents: URL?, options: NSFileProviderModifyItemOptions, request: NSFileProviderRequest,
        completionHandler: @escaping (NSFileProviderItem?, NSFileProviderItemFields, Bool, (any Error)?) -> Void
    ) -> Progress {
        let (item, version) = (Handed(item), Handed(version))
        return run(.file(.uploading)) { progress in
            try await self.modify(self.server(), item.value, version.value, changedFields, contents, options, progress)
        } then: { result in
            switch result {
            case .success(let made): completionHandler(made.item, made.pending, made.fetch, nil)
            case .failure(let error): completionHandler(nil, [], false, error)
            }
        }
    }

    private func modify(
        _ server: Server, _ item: NSFileProviderItem, _ version: NSFileProviderItemVersion, _ fields: NSFileProviderItemFields,
        _ contents: URL?, _ options: NSFileProviderModifyItemOptions, _ progress: Progress
    ) async throws -> Outcome {
        let id = item.itemIdentifier.rawValue
        var current = try await server.item(id)
        // Asked again for only these, the system learns to stop asking.
        let pending = fields.intersection(.unsupported)
        let patch = Self.patch(current, item, fields)

        guard fields.contains(.contents) else {
            if patch != Patch() { current = try await server.call("PATCH", "/api/items/\(id)", body: patch, as: Item.self) }
            return Outcome(item: FileItem(current), pending: pending)
        }

        let base = FileItem.revision(of: version) ?? -1
        if #available(macOS 26, *), options.contains(.failOnConflict), base != current.contentRev {
            throw NSFileProviderError(.localVersionConflictingWithServer)
        }
        // A new name and new contents belong together, so neither shows
        // before the contents have arrived.
        let upload = try await server.upload(contents, progress: progress)
        do {
            if patch != Patch() { try await server.call("PATCH", "/api/items/\(id)", body: patch, as: Item.self) }
        } catch {
            server.discard(upload)
            throw error
        }
        // If someone else saved meanwhile, theirs keeps the name and this
        // becomes a copy beside it, which arrives as a change like any other.
        let done = try await server.commit(
            upload, Commit(item: id, base: base, modified: item.contentModificationDate??.milliseconds))
        return Outcome(item: FileItem(done.item), pending: pending, fetch: done.conflictCopy != nil)
    }

    /// What the server has to change for `item` to be as it is on the Mac.
    static func patch(_ current: Item, _ item: NSFileProviderItem, _ fields: NSFileProviderItemFields) -> Patch {
        var patch = Patch()
        if fields.contains(.parentItemIdentifier) {
            switch item.parentItemIdentifier {
            case .trashContainer: if current.trashed == nil { patch.trashed = true }
            // Nothing but spaces can be at the top. Answering with where the
            // item still is makes the system put it back.
            case .rootContainer: break
            case let parent:
                if current.trashed != nil { patch.trashed = false }
                if current.trashed != nil || current.parent != parent.rawValue { patch.parent = parent.rawValue }
            }
        }
        if fields.contains(.filename), item.filename != current.name { patch.name = item.filename }
        if fields.contains(.creationDate) { patch.created = item.creationDate??.milliseconds }
        if fields.contains(.contentModificationDate), !fields.contains(.contents) {
            patch.modified = item.contentModificationDate??.milliseconds
        }
        if fields.contains(.fileSystemFlags), current.kind == .file, let flags = item.fileSystemFlags,
            flags.contains(.userExecutable) != current.executable
        {
            patch.executable = !current.executable
        }
        if !fields.isDisjoint(with: .attributes) {
            let old = Attributes(current.attributes), new = old.updated(from: item, fields)
            if new != old { patch.attributes = new.text }
        }
        return patch
    }

    func deleteItem(
        identifier: NSFileProviderItemIdentifier, baseVersion version: NSFileProviderItemVersion,
        options: NSFileProviderDeleteItemOptions, request: NSFileProviderRequest,
        completionHandler: @escaping ((any Error)?) -> Void
    ) -> Progress {
        let base = FileItem.revision(of: version)
        return run { _ in
            let server = try self.server(), id = identifier.rawValue
            do {
                let item = try await server.item(id)
                if item.kind != .file, !options.contains(.recursive) {
                    let inside = try await server.call("GET", "/api/items/\(id)/children", query: ["limit": "1"], as: Page.self)
                    if !inside.items.isEmpty { throw NSFileProviderError(.directoryNotEmpty) }
                }
                // Another Mac saved it since: what's new shouldn't vanish unseen.
                if item.kind == .file, let base, base != item.contentRev {
                    throw NSFileProviderError(.deletionRejected)
                }
                try await server.call("DELETE", "/api/items/\(id)")
            } catch let problem as Problem where problem.code == "not_found" {
                // Gone already, which is what was wanted.
            } catch let problem as Problem where problem.code == "forbidden" {
                throw NSFileProviderError(.deletionRejected)
            }
        } then: { result in
            if case .failure(let error) = result { completionHandler(error) } else { completionHandler(nil) }
        }
    }
}

// MARK: - Fetching parts

extension FilesExtension: NSFileProviderPartialContentFetching {
    /// Lets a player skip into a film without all of it coming first.
    func fetchPartialContents(
        for identifier: NSFileProviderItemIdentifier, version: NSFileProviderItemVersion, request: NSFileProviderRequest,
        minimalRange: NSRange, aligningTo alignment: Int, options: NSFileProviderFetchContentsOptions,
        completionHandler: @escaping (URL?, NSFileProviderItem?, NSRange, NSFileProviderMaterializationFlags, (any Error)?) -> Void
    ) -> Progress {
        let wanted = FileItem.revision(of: version)
        return run(.file(.downloading)) { progress -> (URL, Item, Range<Int64>) in
            let server = try self.server(), id = identifier.rawValue
            let item = try await server.item(id)
            let strict = options.contains(.strictVersioning)
            if strict, item.contentRev != wanted { throw NSFileProviderError(.versionNoLongerAvailable) }
            let range = Self.widen(minimalRange, to: alignment, size: item.size)
            if range == 0..<item.size {
                let (file, item) = try await self.fetch(server, id, progress)
                if strict, item.contentRev != wanted { throw NSFileProviderError(.versionNoLongerAvailable) }
                return (file, item, 0..<item.size)
            }
            return (try await self.fetch(server, item, range, progress), item, range)
        } then: { result in
            switch result {
            case .success(let (file, item, range)):
                completionHandler(file, FileItem(item), NSRange(location: Int(range.lowerBound), length: range.count), [], nil)
            case .failure(let error): completionHandler(nil, nil, NSRange(), [], error)
            }
        }
    }

    /// Whole parts of the encrypted file, as the server has to read those
    /// anyway, or all of it if little would be left out.
    static func widen(_ range: NSRange, to alignment: Int, size: Int64) -> Range<Int64> {
        let step = Int64(max(alignment, Server.partSize))
        let lower = min(Int64(range.location), size) / step * step
        let upper = min((Int64(range.location) + Int64(range.length) + step - 1) / step * step, size)
        guard size > 4 * step, upper > lower, upper - lower < size / 2 else { return 0..<size }
        return lower..<upper
    }

    private func fetch(_ server: Server, _ item: Item, _ range: Range<Int64>, _ progress: Progress) async throws -> URL {
        let file = try temporaryFile()
        progress.totalUnitCount = Int64(range.count)
        guard FileManager.default.createFile(atPath: file.path, contents: nil) else { throw CocoaError(.fileWriteUnknown) }
        do {
            let handle = try FileHandle(forWritingTo: file)
            defer { try? handle.close() }
            // The rest stays a hole, which takes no space.
            try handle.truncate(atOffset: UInt64(range.upperBound))
            try await withThrowingTaskGroup(of: (Int64, Data).self) { group in
                var parts = stride(from: range.lowerBound, to: range.upperBound, by: Server.partSize).makeIterator()
                func start() {
                    guard let from = parts.next() else { return }
                    group.addTask {
                        let part = from..<min(from + Int64(Server.partSize), range.upperBound)
                        let (data, revision) = try await Server.patiently { try await server.download(item.id, part) }
                        guard revision == item.contentRev else { throw NSFileProviderError(.versionNoLongerAvailable) }
                        return (from, data)
                    }
                }
                for _ in 0..<4 { start() }
                while let (offset, data) = try await group.next() {
                    try handle.seek(toOffset: UInt64(offset))
                    try handle.write(contentsOf: data)
                    progress.completedUnitCount += Int64(data.count)
                    start()
                }
            }
            return file
        } catch {
            try? FileManager.default.removeItem(at: file)
            throw error
        }
    }
}

// MARK: - Finder's menu and search

extension FilesExtension: NSFileProviderCustomAction {
    func performAction(
        identifier: NSFileProviderExtensionActionIdentifier, onItemsWithIdentifiers items: [NSFileProviderItemIdentifier],
        completionHandler: @escaping ((any Error)?) -> Void
    ) -> Progress {
        run { _ in
            guard let item = items.first else { return }
            var url = try self.server().url(item == .rootContainer ? "/" : "/open/\(item.rawValue)")
            if identifier.rawValue == "com.twarge.filgruvan.history" {
                url = URL(string: "filgruvan://history/\(item == .rootContainer ? "all" : item.rawValue)")!
            }
            await MainActor.run {
                if identifier.rawValue == "com.twarge.filgruvan.link" {
                    NSPasteboard.general.clearContents()
                    NSPasteboard.general.setString(url.absoluteString, forType: .string)
                } else {
                    NSWorkspace.shared.open(url)
                }
            }
        } then: { result in
            if case .failure(let error) = result { completionHandler(error) } else { completionHandler(nil) }
        }
    }
}

@available(macOS 26, *)
extension FilesExtension: NSFileProviderSearching {
    func searchEnumerator(for request: NSFileProviderStringSearchRequest) -> any NSFileProviderSearchEnumerator {
        // Without an account every question gets the answer “signed out”.
        let server = (try? server()) ?? Server(address: URL(string: "https://localhost")!)
        return SearchEnumerator(server, request.query)
    }
}

// MARK: - Helpers

struct NewFolder: Encodable, Sendable {
    let parent: String, name: String, created: Int64?, modified: Int64?, attributes: String?
}

extension Server {
    func item(_ id: String) async throws -> Item { try await call("GET", "/api/items/\(id)", as: Item.self) }

    /// The one with this name, if there is one.
    func child(of parent: String, named name: String) async throws -> Item? {
        var query = ["limit": "2000"]
        while true {
            let page = try await call("GET", "/api/items/\(parent)/children", query: query, as: Page.self)
            if let found = page.items.first(where: { $0.isNamed(name) }) { return found }
            guard let next = page.next else { return nil }
            query["after"] = next
        }
    }
}

extension Item {
    /// Whether a Mac's file system would take this for the same name.
    func isNamed(_ other: String) -> Bool { name.compare(other, options: .caseInsensitive) == .orderedSame }
}

extension Progress {
    static func file(_ kind: FileOperationKind) -> Progress {
        let progress = Progress(totalUnitCount: 1)
        (progress.kind, progress.fileOperationKind) = (.file, kind)
        return progress
    }
}

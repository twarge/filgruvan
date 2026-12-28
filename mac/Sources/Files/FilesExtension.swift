#if os(macOS)
import AppKit
#else
import UIKit
#endif
import FileProvider
import OSLog
import UniformTypeIdentifiers

/// File Provider maintains the local replica. The extension fetches files
/// on demand and uploads local edits.
final class FilesExtension: NSObject, NSFileProviderReplicatedExtension, Sendable {
    private let account: @Sendable () -> Account?
    private let temporaryFolder: @Sendable () throws -> URL
    private let startOver: @Sendable () async -> Void
    private let copies: any Copies
    private let conflicts: Conflicts
    #if os(iOS)
    private let listening: Listening
    #endif

    required convenience init(domain: NSFileProviderDomain) {
        let (place, manager) = (domain.identifier.rawValue, Handed(NSFileProviderManager(for: domain)))
        self.init {
            // Read each time, as signing in again changes it while this runs.
            Keychain().account(of: place)
        } temporaryFolder: {
            guard let manager = manager.value else { throw NSFileProviderError(.providerNotFound) }
            return try manager.temporaryDirectoryURL()
        } startOver: {
            do {
                try await manager.value?.reimportItems(below: .rootContainer)
            } catch {
                Logger(subsystem: "com.twarge.filgruvan", category: "files").error("Couldn't start over: \(error)")
            }
        } copies: {
            SystemCopies(manager.value)
        }
    }

    init(
        account: @escaping @Sendable () -> Account?, temporaryFolder: @escaping @Sendable () throws -> URL,
        startOver: @escaping @Sendable () async -> Void = {}, conflicts: Conflicts = Conflicts(), copies: () -> any Copies = { SystemCopies(nil) }
    ) {
        (self.account, self.temporaryFolder, self.startOver) = (account, temporaryFolder, startOver)
        (self.conflicts, self.copies) = (conflicts, copies())
        #if os(iOS)
        listening = Listening { account().flatMap { $0.isOff == true ? nil : $0.server } } refresh: { [copies = self.copies] in try await copies.refresh() }
        #endif
        super.init()
        removeLeftovers()
        #if os(iOS)
        listening.begin()
        #endif
    }

    func invalidate() {
        #if os(iOS)
        listening.stop()
        #endif
    }

    private func fileItem(_ item: Item) -> FileItem { FileItem(item, place: account()?.id ?? "") }

    func server() throws -> Server {
        guard let account = account() else { throw NSFileProviderError(.notAuthenticated) }
        // The system keeps what waits, and the app has it try again later.
        if account.isOff == true {
            throw NSFileProviderError(.serverUnreachable, userInfo: [NSLocalizedDescriptionKey: "\(account.name) is turned off in Filer."])
        }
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

    func temporaryFile() throws -> URL {
        try temporaryFolder().appending(path: "\(UUID().uuidString).filgruvan")
    }

    // MARK: Looking

    func enumerator(for container: NSFileProviderItemIdentifier, request: NSFileProviderRequest) throws -> any NSFileProviderEnumerator {
        do {
            let server = try server()
            #if os(iOS)
            // It may have been turned off before, or signed out.
            listening.begin()
            #endif
            return container == .workingSet ? ChangeEnumerator(server, place: account()?.id ?? "", startOver: startOver) : FolderEnumerator(server, container, place: account()?.id ?? "")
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
            return self.fileItem(try await self.server().visible(identifier.rawValue))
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
            case .success(let (file, item)): completionHandler(file, self.fileItem(item), nil)
            case .failure(let error): completionHandler(nil, nil, error)
            }
        }
    }

    /// `old` is an earlier copy, if there is one.
    private func fetch(_ server: Server, _ id: String, _ progress: Progress, reusing old: URL? = nil) async throws -> (URL, Item) {
        var item = try await server.visible(id)
        progress.totalUnitCount = max(item.size, 1)
        let file = try temporaryFile()
        if item.kind == .package {
            item = try await server.download(package: id, to: file, reusing: old, progress: progress)
            if fileItem(item).isClosed {
                do { try Package.close(file) } catch {
                    try? FileManager.default.removeItem(at: file)
                    throw error
                }
            }
            add(pictureTo: item, from: file, server)
            return (file, item)
        }
        var revision = item.contentRev
        let contents = item.hash.map { Contents(item: id, size: item.size, hash: $0) }
        if let contents, try await server.assemble(contents, from: old, to: file, progress: progress) {
            // All that is left is what comes with it.
        } else {
            revision = try await server.download(id, to: file, progress: progress)
        }
        // Saved by someone in between: say which revision this really is.
        if revision != item.contentRev { item = try await server.visible(id) }
        do {
            if item.fork != nil, try await server.downloadFork(of: id, into: file) != revision { revision = -1 }
            guard revision == item.contentRev else { throw NSFileProviderError(.serverUnreachable) }
        } catch {
            try? FileManager.default.removeItem(at: file)
            throw error
        }
        add(pictureTo: item, from: file, server)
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
            let server = try self.server(), template = template.value
            var parent = template.parentItemIdentifier.rawValue, isBack = false
            // A shared folder or space that is gone, but had something in it that
            // wasn't sent. The system brings it back for that.
            if template.parentItemIdentifier == .rootContainer, options.contains(.deletionConflicted),
                let spare = try await self.recovered(server) { (parent, isBack) = (spare, true) }
            do {
                let made = try await self.create(server, template, in: parent, fields, contents, options, progress)
                if isBack, let item = made.item?.item { await self.tell(server, item, wentFrom: nil) }
                return made
            } catch let problem as Problem where ["not_found", "forbidden"].contains(problem.code) {
                // When the system only compares, it is nothing new.
                if !options.contains(.mayAlreadyExist), let spare = try await self.recovered(server) {
                    let made = try await self.create(server, template, in: spare, fields, contents, options, progress, onConflict: "rename")
                    if let item = made.item?.item { await self.tell(server, item, wentFrom: problem.code == "forbidden" ? parent : nil) }
                    return made
                }
                throw problem.code == "not_found" ? Self.missing(parent) : problem
            }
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
        _ server: Server, _ template: NSFileProviderItem, in parent: String, _ fields: NSFileProviderItemFields, _ contents: URL?,
        _ options: NSFileProviderCreateItemOptions, _ progress: Progress, onConflict: String? = nil
    ) async throws -> Outcome {
        let type = template.contentType ?? .data
        let kind = Self.kind(of: type, contents)
        guard let kind, !Exceptions.stayHere(template.filename) else { throw NSFileProviderError(.excludedFromSync) }
        let mayExist = options.contains(.mayAlreadyExist)
        if parent == NSFileProviderItemIdentifier.rootContainer.rawValue {
            let spaces = try await FolderEnumerator.spaces(server)
            guard kind == .folder, let same = spaces.first(where: { $0.isNamed(template.filename) }) else {
                throw NSFileProviderError(.excludedFromSync)
            }
            return Outcome(item: self.fileItem(same))
        }
        // Made and thrown away before it could be synced. Let it go.
        if template.parentItemIdentifier == .trashContainer { throw NSFileProviderError(.excludedFromSync) }
        // Half of a library, or one that is written to all the time, is worth
        // nothing. It stays on this Mac, and Finder says so.
        if kind == .folder || kind == .package, Exceptions.isLibrary(template.filename) {
            throw Package.Unsuitable(errorDescription: "“\(template.filename)” is a library that its app keeps changing. Syncing it could damage it.")
        }

        let created = template.creationDate??.milliseconds
        let modified = template.contentModificationDate??.milliseconds
        var attributes = Attributes().updated(from: template, fields)
        // A copy of what someone may only view is read-only as well, and can't
        // be told from one that is meant to be. But it is theirs.
        attributes.readOnly = nil
        if type.conforms(to: .aliasFile) { attributes.alias = true }
        let details = attributes == Attributes() ? nil : attributes.text

        if kind == .folder {
            let folder = NewFolder(parent: parent, name: template.filename, created: created, modified: modified, attributes: details, label: template.copiedLabel)
            do {
                return Outcome(item: self.fileItem(try await server.call("POST", "/api/folders", body: folder, as: Item.self)))
            } catch let problem as Problem where problem.code == "name_taken" {
                // Two folders of one name become one, wherever each was made.
                guard let same = problem.item, same.kind.isFolder else { throw problem }
                return Outcome(item: self.fileItem(same))
            }
        }

        if kind == .link {
            guard let target = template.symlinkTargetPath ?? nil else { throw NSFileProviderError(.cannotSynchronize) }
            let link = NewLink(parent: parent, name: template.filename, target: target, created: created, modified: modified, attributes: details, label: template.copiedLabel)
            do {
                return Outcome(item: self.fileItem(try await server.call("POST", "/api/links", body: link, as: Item.self)))
            } catch let problem as Problem where problem.code == "name_taken" {
                guard let same = problem.item, same.target == target else { throw problem }
                return Outcome(item: self.fileItem(same))
            }
        }

        if mayExist {
            let same = try await server.child(of: parent, named: template.filename)
            // Without contents this is only a name the system remembers.
            guard let contents else { return Outcome(item: same.flatMap { $0.kind == kind ? self.fileItem($0) : nil }) }
            if let same, try await server.holds(same, contents) { return Outcome(item: self.fileItem(same), fetch: Self.opens(same, contents)) }
        }
        // Never a package without what is in it.
        if kind == .package, contents == nil { throw NSFileProviderError(.cannotSynchronize) }

        let executable = kind == .file && template.fileSystemFlags?.contains(.userExecutable) ?? false
        let commit = Commit(
            parent: parent, name: template.filename, executable: executable, created: created, modified: modified,
            attributes: details, label: template.copiedLabel, onConflict: onConflict)
        do {
            let done = try await send(server, kind, type, contents, commit, progress)
            return Outcome(item: self.fileItem(done.item), fetch: done.needsFetch || Self.opens(done.item, contents))
        } catch let problem as Problem where problem.code == "name_taken" {
            // It may be this very file, if the answer to an earlier try got lost.
            guard let same = problem.item, let contents, try await server.holds(same, contents) else { throw problem }
            return Outcome(item: self.fileItem(same), fetch: Self.opens(same, contents))
        }
    }

    /// Whether it is fetched to make the files in it writable: it is a copy of
    /// a package that this person may only view, or was one until now.
    private static func opens(_ item: Item, _ contents: URL?) -> Bool {
        item.kind == .package && item.role == .editor && contents.map(Package.isClosed) ?? false
    }

    /// Leaves word that something is in Recovered. `place` is what this person
    /// may only view, if that is why.
    private func tell(_ server: Server, _ item: Item, wentFrom place: String?) async {
        guard let account = account() else { return }
        var from: Item?
        if let place { from = try? await server.item(place) }
        if let within = from, within.id != within.space { from = try? await server.item(within.space) }
        conflicts.add(.init(server: account.id, item: item.id, recovered: .init(viewed: from?.name)))
    }

    /// What the server calls it. None if it has no such thing.
    static func kind(of type: UTType, _ contents: URL?) -> Item.Kind? {
        if type.conforms(to: .symbolicLink) { return .link }
        if type.conforms(to: .package) { return .package }
        // Contents make a document of a folder, whatever its type.
        let isFolder = (try? contents?.resourceValues(forKeys: [.isDirectoryKey]).isDirectory) == true
        if isFolder { return .package }
        if type.conforms(to: .directory) { return .folder }
        return type.conforms(to: .data) ? .file : nil
    }

    /// Sends contents, with all that comes with them, to be saved as one.
    private func send(
        _ server: Server, _ kind: Item.Kind, _ type: UTType, _ contents: URL?, _ commit: Commit, _ progress: Progress
    ) async throws -> Committed {
        // The system asks for a picture once for all, so it has to be there
        // when the file is.
        async let picture = upload(pictureOf: contents, type, server)
        var commit = commit
        if kind == .package {
            guard let contents else { throw NSFileProviderError(.cannotSynchronize) }
            commit.picture = await picture
            return try await server.commit(package: contents, commit, progress: progress)
        }
        if let contents, let fork = Disk.fork(of: contents) { commit.fork = try await server.uploadWhole(fork.url, fork.size).id }
        commit.picture = await picture
        let ready = commit
        return try await server.sendingAgain(progress) {
            try await server.commit(server.upload(contents, progress: progress), ready)
        }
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

    /// Has the system find out what became of a folder that something was to go into.
    private static func missing(_ folder: String) -> any Error { NSError.fileProviderErrorForNonExistentItem(withIdentifier: .init(folder)) }

    /// The folder in My Files for what can't be sent where it belongs: that is
    /// gone, or this person may no longer change it. None without My Files.
    /// Never put unsent changes in a folder that someone else can see.
    func recovered(_ server: Server, named base: String = "Recovered") async throws -> String? {
        guard let own = try await FolderEnumerator.spaces(server).first(where: { !$0.shared && $0.isShare != true }) else { return nil }
        for number in 1...1000 {
            let name = number == 1 ? base : "\(base) \(number)"
            let folder = NewFolder(parent: own.id, name: name, created: nil, modified: nil, attributes: nil, label: nil)
            let item: Item
            do {
                item = try await server.call("POST", "/api/folders", body: folder, as: Item.self)
            } catch let problem as Problem where problem.code == "name_taken" {
                guard let existing = problem.item else { throw problem }
                item = existing
            }
            if item.kind == .folder, item.parent == own.id, !item.shared, item.isShare != true { return item.id }
        }
        throw NSFileProviderError(.cannotSynchronize)
    }

    /// The system deletes from the disk what is said not to exist, also if it
    /// was just changed there. So new contents get a new place on the server,
    /// if theirs is gone: in the same folder, or else in Recovered. If there
    /// is none, they stay on this Mac, and Finder says that they aren't synced.
    private func save(
        anew item: NSFileProviderItem, _ server: Server, _ contents: URL?, _ progress: Progress
    ) async throws -> Outcome {
        let parent = item.parentItemIdentifier
        // Thrown away here as well.
        if parent == .trashContainer { throw NSFileProviderError(.noSuchItem) }
        guard let contents, let kind = Self.kind(of: item.contentType ?? .data, contents), kind == .file || kind == .package else {
            throw NSFileProviderError(.cannotSynchronize)
        }
        let all: NSFileProviderItemFields = [.tagData, .extendedAttributes, .typeAndCreator, .fileSystemFlags]
        var place: String?, viewed: String?
        do {
            if try await server.visible(parent.rawValue).role == .editor { place = parent.rawValue } else { viewed = parent.rawValue }
        } catch where (error as? Problem)?.code == "not_found" || (error as? NSFileProviderError)?.code == .noSuchItem {}
        let isRecovered = place == nil
        if isRecovered { place = try await recovered(server) }
        guard let place else { throw NSFileProviderError(.cannotSynchronize) }
        var attributes = Attributes().updated(from: item, all)
        // It may be so only as this person may no longer change the original.
        attributes.readOnly = nil
        let commit = Commit(
            parent: place, name: item.filename, executable: kind == .file && item.fileSystemFlags?.contains(.userExecutable) ?? false,
            created: item.creationDate??.milliseconds, modified: item.contentModificationDate??.milliseconds,
            attributes: attributes.text, label: item.copiedLabel, onConflict: "rename")
        do {
            let done = try await send(server, kind, item.contentType ?? .data, contents, commit, progress)
            if isRecovered { await tell(server, done.item, wentFrom: viewed) }
            return Outcome(item: self.fileItem(done.item), fetch: done.needsFetch || Self.opens(done.item, contents))
        } catch let problem as Problem where problem.code == "not_found" {
            throw NSFileProviderError(.cannotSynchronize)
        }
    }

    private func modify(
        _ server: Server, _ item: NSFileProviderItem, _ version: NSFileProviderItemVersion, _ fields: NSFileProviderItemFields,
        _ contents: URL?, _ options: NSFileProviderModifyItemOptions, _ progress: Progress
    ) async throws -> Outcome {
        let id = item.itemIdentifier.rawValue
        var current: Item
        do {
            current = try await server.item(id)
        } catch let problem as Problem where problem.code == "not_found" && fields.contains(.contents) {
            return try await save(anew: item, server, contents, progress)
        }
        if fields.contains(.contents) {
            // Something of another kind has come in its place, or the system
            // didn't say what is in it. Neither may pass for saved.
            let isFolder = (try? contents?.resourceValues(forKeys: [.isDirectoryKey]).isDirectory) == true
            let fits = current.kind == .link ? (item.symlinkTargetPath ?? nil) != nil : contents != nil && isFolder == (current.kind == .package)
            guard fits else { throw NSFileProviderError(.cannotSynchronize) }
        }
        if fields.contains(.filename), item.filename != current.name, Exceptions.stayHere(item.filename) {
            throw NSFileProviderError(.excludedFromSync)
        }
        // Asked again for only these, the system learns to stop asking.
        let pending = fields.intersection(.unsupported)
        var patch = Self.patch(current, item, fields)

        guard fields.contains(.contents), current.kind != .link else {
            // Someone else threw it away, and it wasn't put anywhere here.
            if current.hidden == true, patch.trashed != false { throw NSFileProviderError(.noSuchItem) }
            if patch.trashed == true || patch.target != nil {
                // The version Finder edited, not the one we just read.
                patch.base = FileItem.revision(of: version) ?? -1
                patch.seen = FileItem.metaRevision(of: version) ?? -1
            }
            do {
                if patch != Patch() { current = try await server.change(id, patch) }
            } catch let problem as Problem where problem.code == "changed" {
                // A link target is local work. Keep it and surface the conflict.
                if patch.target != nil { throw NSFileProviderError(.cannotSynchronize) }
                // Someone saved what was to be thrown away. The answer says
                // where it is, and the system takes it out of the trash again.
                // “Deletion rejected” is only for `deleteItem`: from here the
                // system would try again, perhaps with the new version.
                current = try await server.visible(id)
            } catch let problem as Problem where problem.code == "cycle" {
                // Two moves, one on each side, that would have put two folders
                // inside each other. The answer says where this one stays.
                patch.parent = nil
                if patch != Patch() { current = try await server.change(id, patch) }
            } catch let problem as Problem where problem.code == "not_found" {
                throw try await missing(id, patch.parent, server, problem)
            } catch let problem as Problem where problem.code == "forbidden" {
                // An error would stay on the item for good. The answer says how
                // it is on the server, and the system puts that back.
            }
            // A metadata-only reply may include someone else's newer contents.
            let fetch = (current.kind == .file || current.kind == .package) && current.contentRev != FileItem.revision(of: version)
            return Outcome(item: self.fileItem(current), pending: pending, fetch: fetch)
        }

        // They may only look now. What they changed before is kept elsewhere,
        // and the file is fetched again.
        if current.role == .viewer {
            _ = try await save(anew: item, server, contents, progress)
            return Outcome(item: self.fileItem(current), pending: pending, fetch: true)
        }

        let base = FileItem.revision(of: version) ?? -1
        #if os(macOS)
        if #available(macOS 26, *), options.contains(.failOnConflict), base != current.contentRev {
            throw NSFileProviderError(.localVersionConflictingWithServer)
        }
        #endif
        // The new name and all else belong with the new contents, so the server
        // decides on them together. If someone else saved meanwhile, theirs
        // stays as it is, and this becomes a copy beside it, which arrives as
        // a change like any other.
        let commit = Commit(
            item: id, base: base, parent: patch.parent, name: patch.name, trashed: item.parentItemIdentifier == .trashContainer,
            executable: patch.executable, created: patch.created, modified: item.contentModificationDate??.milliseconds,
            attributes: patch.attributes)
        var done: Committed
        do {
            done = try await send(server, current.kind, item.contentType ?? .data, contents, commit, progress)
        } catch let problem as Problem where problem.code == "not_found" {
            // If it's the item that has gone meanwhile, the next try saves it anew.
            throw try await missing(id, patch.parent, server, URLError(.badServerResponse))
        }
        // A labelled file was copied over this one. Its label comes with it, but
        // not one that has been taken away since this Mac heard of the item.
        if let label = item.copiedLabel, done.item.label == nil, done.conflictCopy == nil, !FileItem.hadLabel(version) {
            done.item = try await server.label(id, label)
        }
        if let copy = done.conflictCopy, let account = account() { conflicts.add(.init(server: account.id, item: copy.id)) }
        return Outcome(item: self.fileItem(done.item), pending: pending, fetch: done.needsFetch || Self.opens(done.item, contents))
    }

    /// Whether it is the folder something was to go into that is gone, or `otherwise`.
    private func missing(_ id: String, _ parent: String?, _ server: Server, _ otherwise: any Error) async throws -> any Error {
        do {
            _ = try await server.item(id)
        } catch let problem as Problem where problem.code == "not_found" {
            return otherwise
        }
        return parent.map(Self.missing) ?? otherwise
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
        // Its date changes here with each thing put in it, which is no one's doing.
        if current.kind == .space { return patch }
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
        if fields.contains(.contents), current.kind == .link, let target = item.symlinkTargetPath ?? nil, target != current.target {
            patch.target = target
        }
        return patch
    }

    func deleteItem(
        identifier: NSFileProviderItemIdentifier, baseVersion version: NSFileProviderItemVersion,
        options: NSFileProviderDeleteItemOptions, request: NSFileProviderRequest,
        completionHandler: @escaping ((any Error)?) -> Void
    ) -> Progress {
        let base = FileItem.revision(of: version), seen = FileItem.metaRevision(of: version)
        return run { _ in
            let server = try self.server(), id = identifier.rawValue
            do {
                let item = try await server.item(id)
                if item.kind.isFolder, !options.contains(.recursive) {
                    let inside = try await server.call("GET", "/api/items/\(id)/children", query: ["limit": "1"], as: Page.self)
                    if !inside.items.isEmpty { throw NSFileProviderError(.directoryNotEmpty) }
                }
                // If another Mac saved it since, what's new shouldn't vanish
                // unseen. What is new inside a folder goes with it, into a
                // trash on the web: nothing outside of a trash is ever deleted
                // for good from here.
                var query: [String: String] = [:]
                if !item.kind.isFolder, let base { query["base"] = "\(base)" }
                // Only what this Mac knew to be in the trash goes for good.
                if let seen { query["seen"] = "\(seen)" }
                try await server.call("DELETE", "/api/items/\(id)", query: query)
            } catch let problem as Problem where problem.code == "not_found" {
                // Gone already, which is what was wanted.
            } catch let problem as Problem where ["forbidden", "changed"].contains(problem.code) {
                throw NSFileProviderError(.deletionRejected)
            }
        } then: { result in
            if case .failure(let error) = result { completionHandler(error) } else { completionHandler(nil) }
        }
    }
}

// MARK: - Fetching what changed

extension FilesExtension: NSFileProviderIncrementalContentFetching {
    /// Lets a large file or package of which little changed come quickly.
    func fetchContents(
        for identifier: NSFileProviderItemIdentifier, version: NSFileProviderItemVersion?, usingExistingContentsAt old: URL,
        existingVersion: NSFileProviderItemVersion, request: NSFileProviderRequest,
        completionHandler: @escaping (URL?, NSFileProviderItem?, (any Error)?) -> Void
    ) -> Progress {
        run(.file(.downloading)) { progress in
            try await self.fetch(self.server(), identifier.rawValue, progress, reusing: old)
        } then: { result in
            switch result {
            case .success(let (file, item)): completionHandler(file, self.fileItem(item), nil)
            case .failure(let error): completionHandler(nil, nil, error)
            }
        }
    }
}

// MARK: - Fetching parts

#if os(macOS)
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
            let item = try await server.visible(id)
            let strict = options.contains(.strictVersioning)
            if strict, item.contentRev != wanted { throw NSFileProviderError(.versionNoLongerAvailable) }
            let range = Self.widen(minimalRange, to: alignment, size: item.size)
            if range == 0..<item.size || item.kind == .package || item.fork != nil {
                let (file, item) = try await self.fetch(server, id, progress)
                if strict, item.contentRev != wanted { throw NSFileProviderError(.versionNoLongerAvailable) }
                return (file, item, 0..<item.size)
            }
            return (try await self.fetch(server, item, range, progress), item, range)
        } then: { result in
            switch result {
            case .success(let (file, item, range)):
                completionHandler(file, self.fileItem(item), NSRange(location: Int(range.lowerBound), length: range.count), [], nil)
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
            try await Server.fill(handle, Server.parts(of: [range]), progress) { part in
                let (data, revision) = try await Server.patiently { try await server.download(item.id, part) }
                guard revision == item.contentRev else { throw NSFileProviderError(.versionNoLongerAvailable) }
                return data
            }
            return file
        } catch {
            try? FileManager.default.removeItem(at: file)
            throw error
        }
    }
}
#endif

// MARK: - Finder's menu and search

extension FilesExtension: NSFileProviderCustomAction {
    func performAction(
        identifier: NSFileProviderExtensionActionIdentifier, onItemsWithIdentifiers items: [NSFileProviderItemIdentifier],
        completionHandler: @escaping ((any Error)?) -> Void
    ) -> Progress {
        run { _ in
            guard let item = items.first else { return }
            if ["com.twarge.filgruvan.keep", "com.twarge.filgruvan.remove"].contains(identifier.rawValue) {
                let keeping = Keeping(server: try self.server(), place: self.account()?.id ?? "", copies: self.copies)
                let ids = items.map(\.rawValue)
                return try await identifier.rawValue.hasSuffix(".keep") ? keeping.keep(ids) : keeping.remove(ids)
            }
            var url = try self.server().url(item == .rootContainer ? "/" : "/open/\(item.rawValue)")
            if let page = AppLink.Page(rawValue: identifier.rawValue.replacing("com.twarge.filgruvan.", with: "")) {
                url = AppLink(page, item: item == .rootContainer ? nil : item.rawValue, server: self.account()?.id).url
            }
            await MainActor.run {
                #if os(macOS)
                if identifier.rawValue == "com.twarge.filgruvan.link" {
                    NSPasteboard.general.clearContents()
                    NSPasteboard.general.setString(url.absoluteString, forType: .string)
                } else {
                    NSWorkspace.shared.open(url)
                }
                #else
                // An extension can't open anything there, so this is the only one.
                UIPasteboard.general.url = url
                #endif
            }
        } then: { result in
            if case .failure(let error) = result { completionHandler(error) } else { completionHandler(nil) }
        }
    }
}

#if os(macOS)
/// “Don't ask again” in the warnings that Info.plist describes. It counts for
/// all servers.
extension FilesExtension: NSFileProviderUserInteractionSuppressing {
    func setInteractionSuppressed(_ isSuppressed: Bool, forIdentifier identifier: String) { Warnings().set(identifier, silent: isSuppressed) }
    func isInteractionSuppressed(forIdentifier identifier: String) -> Bool { Warnings().silent.contains(identifier) }
}

@available(macOS 26, *)
extension FilesExtension: NSFileProviderSearching {
    func searchEnumerator(for request: NSFileProviderStringSearchRequest) -> any NSFileProviderSearchEnumerator {
        // Without an account every question gets the answer “signed out”.
        let server = (try? server()) ?? Server(address: URL(string: "https://localhost")!)
        return SearchEnumerator(server, request.query, place: account()?.id ?? "")
    }
}
#endif

// MARK: - Helpers

struct NewFolder: Encodable, Sendable {
    let parent: String, name: String, created: Int64?, modified: Int64?, attributes: String?, label: String?
}

struct NewLink: Encodable, Sendable {
    let parent: String, name: String, target: String, created: Int64?, modified: Int64?, attributes: String?, label: String?
}

/// What doesn't belong on a server.
enum Exceptions {
    /// Files that only mean something on this Mac: the marks that Office and
    /// LibreOffice leave beside an open document, halves of a save, and what
    /// someone has named to be left alone, as for iCloud Drive.
    static func stayHere(_ name: String) -> Bool {
        name.hasPrefix("~$") || name.hasPrefix(".~lock.") || name.lowercased().hasSuffix(".nosync") || name == ".DS_Store"
            || name.contains(/\.sb-[0-9a-f]{8}-[A-Za-z0-9]{6}$/)
    }

    private static let libraries: Set = [
        "photoslibrary", "photolibrary", "migratedphotolibrary", "aplibrary", "musiclibrary", "tvlibrary", "imovielibrary", "theater",
        "fcpbundle", "fcpcache", "sparsebundle", "vmwarevm", "pvm", "utm", "backupbundle",
    ]

    /// Databases in the shape of a package, and disks of other computers.
    static func isLibrary(_ name: String) -> Bool { libraries.contains((name as NSString).pathExtension.lowercased()) }
}

extension Server {
    func item(_ id: String) async throws -> Item { try await call("GET", "/api/items/\(id)", as: Item.self) }

    /// One that this person's Mac should have.
    func visible(_ id: String) async throws -> Item {
        let item = try await item(id)
        if item.hidden == true || item.gone == true { throw NSFileProviderError(.noSuchItem) }
        return item
    }

    func change(_ id: String, _ patch: Patch) async throws -> Item {
        try await call("PATCH", "/api/items/\(id)", body: patch, as: Item.self)
    }

    /// Whether an item has the very contents of a file or package here.
    func holds(_ item: Item, _ contents: URL) async throws -> Bool {
        let isPackage = try contents.resourceValues(forKeys: [.isDirectoryKey]).isDirectory == true
        guard item.kind == (isPackage ? .package : .file) else { return false }
        if isPackage { return Package.isSame(try Package.list(contents).entries, try await manifest(item.id).entries) }
        guard try Disk.status(contents).st_size == item.size, let hash = item.hash, try Disk.hash(contents) == hash else { return false }
        return try Disk.fork(of: contents).map { try Disk.hash($0.url) } == item.fork
    }

    /// The one with this name, if there is one.
    func child(of parent: String, named name: String) async throws -> Item? {
        try await call("GET", "/api/items/\(parent)/children", query: ["name": name], as: Page.self).items.first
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

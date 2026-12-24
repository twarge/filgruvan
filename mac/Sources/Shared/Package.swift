import CryptoKit
import Foundation

// A package is a folder that is one document to a Mac, such as an RTFD. The
// server keeps it whole: a list of everything in it, and the files. Saving
// one sends the files the server doesn't have yet, and then the list, with
// which all of it changes at once. Opening one builds it beside its place, and
// it is handed over when it is complete.

/// A folder, file or link in a package.
struct Entry: Codable, Sendable, Equatable {
    /// From the top of the package, with `/` between names.
    var path: String
    var kind: Item.Kind
    var object: String?
    var size: Int64 = 0
    var hash: String?
    /// The resource fork.
    var fork: String?
    var forkHash: String?
    var executable = false
    var target: String?
    var created: Int64?
    var modified: Int64?
    var attributes: String?

    /// What makes a package another one. Dates and tags don't.
    fileprivate var essence: [String?] { [path, kind.rawValue, hash, forkHash, target, executable ? "x" : nil] }
}

enum Package {
    /// A package was written to while it was read.
    struct Changing: Error {}

    /// So it is too if a file is gone that was there a moment ago.
    fileprivate static func isChanging(_ error: any Error) -> Bool {
        switch error {
        case is Changing: true
        case let error as CocoaError: [.fileReadNoSuchFile, .fileNoSuchFile].contains(error.code)
        case let error as POSIXError: error.code == .ENOENT
        default: false
        }
    }

    /// Something in it can't be kept, and it is no use to try again.
    struct Unsuitable: LocalizedError {
        let errorDescription: String?
    }

    struct Listing: Sendable {
        var entries: [Entry] = []
        /// Which file each piece of content is in, by its hash.
        var files: [String: (url: URL, size: Int64)] = [:]
        fileprivate var stamps: [String: [Int]] = [:]
    }

    static func isSame(_ one: [Entry], _ other: [Entry]) -> Bool {
        Set(one.map(\.essence)) == Set(other.map(\.essence))
    }

    /// Makes the files in a package read-only, for someone who may only view
    /// it. Apps save in some without looking at the package itself. The folders
    /// stay as they are, or the system couldn't replace or remove them.
    static func close(_ top: URL) throws {
        for file in try files(in: top) { try Disk.close(file) }
    }

    /// Whether `close` was here. It shows in copies, too.
    static func isClosed(_ top: URL) -> Bool {
        (try? files(in: top))?.contains(where: Disk.isClosed) ?? false
    }

    private static func files(in top: URL) throws -> [URL] {
        try FileManager.default.subpathsOfDirectory(atPath: top.path).map { top.appending(path: $0, directoryHint: .notDirectory) }
            .filter { try Disk.status($0).st_mode & S_IFMT == S_IFREG }
    }

    /// Everything in a package. Links aren't followed.
    static func list(_ top: URL, hashing: Bool = true) throws -> Listing {
        var listing = Listing()
        func look(in folder: String) throws {
            let names = try FileManager.default.contentsOfDirectory(atPath: top.path + (folder.isEmpty ? "" : "/" + folder))
            for name in names.sorted() where name != ".DS_Store" {
                try Task.checkCancellation()
                let path = folder.isEmpty ? name : folder + "/" + name
                let url = top.appending(path: path, directoryHint: .notDirectory)
                let status = try Disk.status(url)
                listing.stamps[path] = [
                    Int(status.st_ino), Int(status.st_size), Int(status.st_mode), status.st_mtimespec.tv_sec, status.st_mtimespec.tv_nsec,
                    status.st_ctimespec.tv_sec, status.st_ctimespec.tv_nsec,
                ]
                var entry = Entry(
                    path: path, kind: .file, created: Disk.milliseconds(status.st_birthtimespec), modified: Disk.milliseconds(status.st_mtimespec))
                switch status.st_mode & S_IFMT {
                case S_IFDIR: entry.kind = .folder
                case S_IFLNK:
                    entry.kind = .link
                    entry.target = try FileManager.default.destinationOfSymbolicLink(atPath: url.path)
                case S_IFREG:
                    entry.size = status.st_size
                    entry.executable = status.st_mode & S_IXUSR != 0
                    guard hashing else { break }
                    let hash = try Disk.hash(url)
                    entry.hash = hash
                    listing.files[hash] = (url, entry.size)
                    if let (fork, size) = Disk.fork(of: url) {
                        let hash = try Disk.hash(fork)
                        entry.forkHash = hash
                        listing.files[hash] = (fork, size)
                    }
                default: throw Unsuitable(errorDescription: "“\(name)” is neither a file nor a folder, and can’t be synced.")
                }
                if hashing, entry.kind != .link { entry.attributes = try Disk.attributes(url, status) }
                listing.entries.append(entry)
                if entry.kind == .folder { try look(in: path) }
            }
        }
        try look(in: "")
        return listing
    }

    fileprivate static func check(_ top: URL, is listing: Listing) throws {
        guard let now = try? list(top, hashing: false), now.stamps == listing.stamps else { throw Changing() }
    }

    /// Whether what the server lists stays inside the package. The server
    /// checks this too, but this Mac is the one that would be written to.
    static func isSafe(_ entries: [Entry]) -> Bool {
        // Byte by byte, as the disk does: to Swift, a slash with an accent on
        // it is another character than a slash.
        var folders: Set<[UInt8]> = [[]]
        for entry in entries {
            let path = Array(entry.path.utf8), slash = path.lastIndex(of: UInt8(ascii: "/"))
            let name = Array(slash.map { path[($0 + 1)...] } ?? path[...])
            guard folders.contains(slash.map { Array(path[..<$0]) } ?? []), slash != 0 else { return false }
            guard !["", ".", ".."].map({ Array($0.utf8) }).contains(name), !name.contains(0) else { return false }
            switch entry.kind {
            case .folder: folders.insert(path)
            case .file: if entry.object == nil { return false }
            case .link: if entry.target == nil { return false }
            case .space, .package: return false
            }
        }
        return true
    }
}

extension Server {
    struct Manifest: Decodable, Sendable {
        let item: Item
        let entries: [Entry]
    }

    /// What is in a package, now or at an old version.
    func manifest(_ id: String, version: String? = nil) async throws -> Manifest {
        try await call("GET", "/api/items/\(id)/manifest", query: version.map { ["version": $0] } ?? [:], as: Manifest.self)
    }

    // MARK: Saving

    /// Saves a package, all of it or nothing.
    func commit(package: URL, _ commit: Commit, progress: Progress) async throws -> Committed {
        var (waits, taken) = ([1, 3], 0)
        while true {
            do {
                return try await send(package, commit, progress)
            } catch where Package.isChanging(error) && !waits.isEmpty {
                // An app is still at it. Half of what it writes is no use.
                try await Task.sleep(for: .seconds(waits.removeFirst()))
            } catch let problem as Problem where problem.code == "upload_gone" && taken < 8 {
                // Another save has taken contents that both were to use. Each
                // time one has, that one is done, so this ends.
                taken += 1
            }
        }
    }

    private struct Save: Encodable, Sendable {
        /// Makes this save known to the server, should the answer get lost.
        let key = UUID().uuidString.replacing("-", with: "").lowercased()
        let entries: [Entry]
        let commit: Commit

        private enum Keys: CodingKey { case key, entries }
        func encode(to encoder: any Encoder) throws {
            try commit.encode(to: encoder)
            var container = encoder.container(keyedBy: Keys.self)
            try container.encode(key, forKey: .key)
            try container.encode(entries, forKey: .entries)
        }
    }

    private func send(_ package: URL, _ commit: Commit, _ progress: Progress) async throws -> Committed {
        let listing = try Package.list(package)
        // By their hashes: what the package has already, and what an earlier
        // attempt has sent.
        struct Question: Encodable { let hashes: [String], item: String? }
        let question = Question(hashes: Array(listing.files.keys), item: commit.item)
        var objects = try await call("POST", "/api/uploads/known", body: question, as: [String: String].self)
        let missing = listing.files.filter { objects[$0.key] == nil }
        progress.totalUnitCount = max(missing.values.reduce(0) { $0 + $1.size }, 1)
        try await withThrowingTaskGroup(of: (String, String, Int64).self) { group in
            var files = missing.makeIterator()
            func start() {
                guard let (hash, file) = files.next() else { return }
                group.addTask {
                    let sent = try await uploadWhole(file.url, file.size)
                    guard sent.hash == hash else { throw Package.Changing() }
                    return (hash, sent.id, file.size)
                }
            }
            for _ in 0..<6 { start() }
            while let (hash, object, size) = try await group.next() {
                objects[hash] = object
                progress.completedUnitCount = min(progress.completedUnitCount + size, progress.totalUnitCount)
                start()
            }
        }
        try Package.check(package, is: listing)
        let entries = listing.entries.map { entry in
            var entry = entry
            entry.object = entry.hash.flatMap { objects[$0] }
            entry.fork = entry.forkHash.flatMap { objects[$0] }
            return entry
        }
        let save = Save(entries: entries, commit: commit)
        return try await Self.patiently { try await call("POST", "/api/packages", body: save, as: Committed.self) }
    }

    // MARK: Opening

    /// Builds a package at `folder`, which mustn't exist, and says which
    /// revision it is. Files that `old`, an earlier copy, has too are taken
    /// from there.
    func download(
        package id: String, version: String? = nil, to folder: URL, reusing old: URL? = nil, progress: Progress
    ) async throws -> Item {
        let manifest = try await manifest(id, version: version)
        let entries = manifest.entries
        guard Package.isSafe(entries) else { throw URLError(.badServerResponse) }
        progress.totalUnitCount = max(entries.reduce(0) { $0 + $1.size }, 1)
        func place(_ entry: Entry) -> URL { folder.appending(path: entry.path, directoryHint: .notDirectory) }
        do {
            try FileManager.default.createDirectory(at: folder, withIntermediateDirectories: false)
            for entry in entries where entry.kind == .folder {
                try FileManager.default.createDirectory(at: place(entry), withIntermediateDirectories: false)
            }
            try await withThrowingTaskGroup(of: Int64.self) { group in
                var files = entries.filter { $0.kind == .file }.makeIterator()
                func start() {
                    guard let entry = files.next() else { return }
                    group.addTask {
                        try await fetch(entry, of: id, to: place(entry), old?.appending(path: entry.path, directoryHint: .notDirectory))
                        return entry.size
                    }
                }
                for _ in 0..<6 { start() }
                while let size = try await group.next() {
                    progress.completedUnitCount += size
                    start()
                }
            }
            // Links last, so that nothing is ever written through one.
            for entry in entries where entry.kind == .link {
                try FileManager.default.createSymbolicLink(atPath: place(entry).path, withDestinationPath: entry.target!)
            }
            // From the inside out, as each change also touches the folder around it.
            for entry in entries.reversed() where entry.kind == .folder { try Disk.apply(entry, to: place(entry)) }
        } catch {
            try? FileManager.default.removeItem(at: folder)
            throw error
        }
        return manifest.item
    }

    private func fetch(_ entry: Entry, of id: String, to place: URL, _ old: URL?) async throws {
        if let old, let hash = entry.hash, entry.fork == nil, let status = try? Disk.status(old), status.st_mode & S_IFMT == S_IFREG,
            status.st_size == entry.size, Disk.fork(of: old) == nil
        {
            // Takes no space on APFS. It is checked when all has been done to
            // it, so that what is handed over is known to be right.
            do {
                try FileManager.default.copyItem(at: old, to: place)
                try Disk.apply(entry, to: place)
                if try Disk.hash(place) == hash, Disk.fork(of: place) == nil { return }
            } catch is CancellationError {
                throw CancellationError()
            } catch {}
            try? FileManager.default.removeItem(at: place)
        }
        do {
            let contents = entry.hash.map { Contents(item: id, object: entry.object!, size: entry.size, hash: $0) }
            if let contents, try await assemble(contents, from: old, to: place, progress: Progress()) {
                // It is there, and right.
            } else {
                try await fetch("/api/items/\(id)/parts/\(entry.object!)", entry.size, entry.hash, to: place)
            }
            if let fork = entry.fork {
                let file = place.deletingLastPathComponent().appending(path: ".\(UUID().uuidString)")
                defer { try? FileManager.default.removeItem(at: file) }
                try await fetch("/api/items/\(id)/parts/\(fork)", nil, entry.forkHash, to: file)
                try Disk.setFork(of: place, from: file)
            }
        }
        try Disk.apply(entry, to: place)
    }

    private func fetch(_ path: String, _ size: Int64?, _ hash: String?, to file: URL) async throws {
        do {
            _ = try await Self.patiently { try await download(path, small: size.map { $0 <= Self.partSize } ?? false, to: file) }
        } catch let problem as Problem where problem.code == "not_found" {
            // Not the package itself: this version of it is no longer kept.
            throw URLError(.badServerResponse)
        }
        if let hash, try Disk.hash(file) != hash { throw URLError(.badServerResponse) }
    }
}

/// Files as they are on this Mac's disk, with what Foundation leaves out.
enum Disk {
    /// Of the link itself, if it is one.
    static func status(_ url: URL) throws -> stat {
        var status = stat()
        guard lstat(url.path, &status) == 0 else { throw failure() }
        return status
    }

    private static func failure() -> POSIXError { POSIXError(POSIXErrorCode(rawValue: errno) ?? .EIO) }

    static func milliseconds(_ time: timespec) -> Int64 { Int64(time.tv_sec) * 1000 + Int64(time.tv_nsec) / 1_000_000 }

    /// The hash of the hashes of a file's parts, as the server has it, which
    /// gets the parts in any order.
    static func hash(_ url: URL) throws -> String {
        let handle = try FileHandle(forReadingFrom: url)
        defer { try? handle.close() }
        var whole = SHA256()
        while let part = try autoreleasepool(invoking: { try handle.read(upToCount: Server.partSize) }), !part.isEmpty {
            try Task.checkCancellation()
            whole.update(data: Data(SHA256.hash(data: part)))
        }
        return whole.finalize().map { String(format: "%02x", $0) }.joined()
    }

    static func hash(_ data: Data) -> String {
        let parts = data.isEmpty ? Data() : Data(SHA256.hash(data: data))
        return SHA256.hash(data: parts).map { String(format: "%02x", $0) }.joined()
    }

    /// The resource fork, a second stream of contents that old fonts, folder
    /// icons and some other files have.
    static func fork(of url: URL) -> (url: URL, size: Int64)? {
        let size = getxattr(url.path, XATTR_RESOURCEFORK_NAME, nil, 0, 0, XATTR_NOFOLLOW)
        return size > 0 ? (url.appending(path: "..namedfork/rsrc", directoryHint: .notDirectory), Int64(size)) : nil
    }

    static func setFork(of url: URL, from file: URL) throws {
        let descriptor = open(url.path + "/..namedfork/rsrc", O_WRONLY | O_CREAT | O_TRUNC, 0o600)
        guard descriptor >= 0 else { throw failure() }
        let fork = FileHandle(fileDescriptor: descriptor, closeOnDealloc: true)
        let source = try FileHandle(forReadingFrom: file)
        defer { try? source.close() }
        while let part = try source.read(upToCount: Server.partSize), !part.isEmpty { try fork.write(contentsOf: part) }
        try fork.close()
    }

    /// Tells a file that is read-only as someone may only view it from one that
    /// its owner wants so. It stays on this Mac.
    private static let closed = "com.twarge.filgruvan.viewed"

    static func isClosed(_ url: URL) -> Bool { getxattr(url.path, closed, nil, 0, 0, XATTR_NOFOLLOW) >= 0 }

    static func close(_ url: URL) throws {
        let mode = try status(url).st_mode
        guard mode & 0o222 != 0 else { return }
        guard setxattr(url.path, closed, "", 0, 0, XATTR_NOFOLLOW) == 0, chmod(url.path, mode & 0o7777 & ~0o222) == 0 else { throw failure() }
    }

    /// The names of those that belong with a file wherever it goes.
    private static func extended(_ url: URL) throws -> [String] {
        let length = listxattr(url.path, nil, 0, XATTR_NOFOLLOW)
        guard length >= 0 else { throw failure() }
        guard length > 0 else { return [] }
        var names = [CChar](repeating: 0, count: length)
        let read = listxattr(url.path, &names, length, XATTR_NOFOLLOW)
        guard read >= 0 else { throw failure() }
        return names[..<read].split(separator: 0).map { String(decoding: $0.map(UInt8.init(bitPattern:)), as: UTF8.self) }.filter {
            // macOS puts the second on all that this extension writes, so it
            // would make each download look like a change. Other Macs get
            // their own in the same way.
            ![XATTR_RESOURCEFORK_NAME, "com.apple.quarantine", closed].contains($0) && xattr_preserve_for_intent($0, xattr_operation_intent_t(XATTR_OPERATION_INTENT_SYNC)) != 0
        }
    }

    static func attributes(_ url: URL, _ status: stat) throws -> String? {
        var attributes = Attributes(), values: [String: Data] = [:]
        for name in try extended(url) {
            let size = getxattr(url.path, name, nil, 0, 0, XATTR_NOFOLLOW)
            guard size >= 0 else { throw failure() }
            var value = Data(count: size)
            let read = value.withUnsafeMutableBytes { getxattr(url.path, name, $0.baseAddress, $0.count, 0, XATTR_NOFOLLOW) }
            guard read >= 0 else { throw failure() }
            values[name] = value.prefix(read)
        }
        if !values.isEmpty { attributes.extended = values }
        if status.st_flags & UInt32(UF_HIDDEN) != 0 { attributes.hidden = true }
        if status.st_mode & S_IWUSR == 0, !isClosed(url) { attributes.readOnly = true }
        return attributes == Attributes() ? nil : attributes.text
    }

    /// Gives a new file or folder all but its contents.
    static func apply(_ entry: Entry, to url: URL) throws {
        let attributes = Attributes(entry.attributes), values = attributes.extended ?? [:]
        // A copy of an older one may be read-only or locked. Other flags must
        // stay: without the one that says so, a compressed file is empty.
        let flags = try status(url).st_flags, open = flags & ~UInt32(UF_IMMUTABLE | UF_APPEND)
        if open != flags, chflags(url.path, open) != 0 { throw failure() }
        guard chmod(url.path, entry.kind == .folder ? 0o700 : 0o600) == 0 else { throw failure() }
        // Of an earlier copy that was only for viewing.
        removexattr(url.path, closed, XATTR_NOFOLLOW)
        for name in try extended(url) where values[name] == nil { removexattr(url.path, name, XATTR_NOFOLLOW) }
        for (name, value) in values {
            let set = value.withUnsafeBytes { setxattr(url.path, name, $0.baseAddress, $0.count, 0, XATTR_NOFOLLOW) }
            // Some are the system's alone to set.
            guard set == 0 || [EPERM, EACCES, ENOTSUP].contains(errno) else { throw failure() }
        }
        let wanted = attributes.hidden == true ? open | UInt32(UF_HIDDEN) : open & ~UInt32(UF_HIDDEN)
        if wanted != open, chflags(url.path, wanted) != 0 { throw failure() }
        let dates = [(FileAttributeKey.creationDate, entry.created), (.modificationDate, entry.modified)]
        let known = dates.compactMap { key, time in time.map { (key, Date(milliseconds: $0)) } }
        try FileManager.default.setAttributes(Dictionary(uniqueKeysWithValues: known), ofItemAtPath: url.path)
        let mode: mode_t = entry.kind == .folder || entry.executable ? 0o755 : 0o644
        guard chmod(url.path, attributes.readOnly == true ? mode & ~0o222 : mode) == 0 else { throw failure() }
    }
}

import Foundation

/// Says that signing out would lose changes that never reached the server.
struct Unsent: LocalizedError, Equatable {
    /// What couldn't be copied. Empty if it is no file, such as a new name.
    let names: [String]

    var errorDescription: String? {
        guard let first = names.first else { return "Some changes haven’t reached the server." }
        return names.count == 1 ? "“\(first)” hasn’t reached the server and couldn’t be copied."
            : "“\(first)” and \(names.count - 1) more haven’t reached the server and couldn’t be copied."
    }
}

/// Copies files that were never sent to where they outlive their place. macOS
/// does this by itself. iOS takes everything away, and its list of what is
/// pending leaves out new files that the server hasn't seen, so this looks at
/// the files themselves.
struct Rescue {
    enum State { case sent, unsent, away }

    let parent: URL
    var today = Date.now
    var zone = TimeZone.current
    /// What the system says of a file or folder. Never downloads anything.
    var state: @Sendable (URL) -> State = Self.ask

    /// Copies all or, unless some may be lost, nothing. Returns the folder with
    /// the copies, in the folders where they were. `known` are files that the
    /// system says are pending.
    func keep(from root: URL, known: [URL] = [], mayLose: Bool) async throws -> URL? {
        let isOurs = root.startAccessingSecurityScopedResource()
        defer { if isOurs { root.stopAccessingSecurityScopedResource() } }
        guard let found = try? look(in: root) else {
            if mayLose { return nil }
            throw Unsent(names: [])
        }
        // A place that was never turned on has nothing in it.
        if found.isEmpty { return nil }
        let base = root.standardizedFileURL.path + "/"
        var paths = Set(found.unsent)
        for url in known where state(url) != .away && url.standardizedFileURL.path.hasPrefix(base) {
            let path = String(url.standardizedFileURL.path.dropFirst(base.count))
            if !paths.contains(where: { path == $0 || path.hasPrefix($0 + "/") }) { paths.insert(path) }
        }
        let folder = free("Not Sent \(today.formatted(Date.ISO8601FormatStyle(timeZone: zone).year().month().day()))")
        let lost = paths.sorted().filter { !copy(root.appending(path: $0), to: folder.appending(path: $0)) }
        if !mayLose, paths.isEmpty || !lost.isEmpty {
            try? FileManager.default.removeItem(at: folder)
            throw Unsent(names: lost.map { ($0 as NSString).lastPathComponent })
        }
        return lost.count == paths.count ? nil : folder
    }

    /// The paths of what is unsent, and whether there is nothing at all.
    private func look(in root: URL) throws -> (unsent: [String], isEmpty: Bool) {
        var unsent: [String] = []
        /// Whether all of the folder is on this device.
        func look(at path: String) throws -> Bool {
            var isWhole = true
            for name in try FileManager.default.contentsOfDirectory(atPath: root.appending(path: path).path) where ![".DS_Store", ".Trash"].contains(name) {
                let inner = path.isEmpty ? name : path + "/" + name
                let url = root.appending(path: inner)
                let state = state(url)
                let kind = try url.resourceValues(forKeys: [.isDirectoryKey, .isPackageKey])
                if state == .away {
                    isWhole = false
                } else if kind.isDirectory == true {
                    let before = unsent.count
                    let isInnerWhole = try look(at: inner)
                    if !isInnerWhole { isWhole = false }
                    // Part of a package is of little use.
                    if kind.isPackage == true, isInnerWhole, unsent.count > before {
                        unsent.removeSubrange(before...)
                        unsent.append(inner)
                    }
                } else if state == .unsent {
                    unsent.append(inner)
                }
            }
            return isWhole
        }
        _ = try look(at: "")
        return (unsent, try FileManager.default.contentsOfDirectory(atPath: root.path).allSatisfy { $0.hasPrefix(".") })
    }

    private static let ask: @Sendable (URL) -> State = { url in
        var facts = stat()
        if lstat(url.path, &facts) == 0, facts.st_flags & UInt32(SF_DATALESS) != 0 { return .away }
        return (try? url.resourceValues(forKeys: [.ubiquitousItemIsUploadedKey]))?.ubiquitousItemIsUploaded == true ? .sent : .unsent
    }

    private func copy(_ url: URL, to copy: URL) -> Bool {
        var isDone = false
        NSFileCoordinator().coordinate(readingItemAt: url, options: .withoutChanges, error: nil) { url in
            do {
                try FileManager.default.createDirectory(at: copy.deletingLastPathComponent(), withIntermediateDirectories: true)
                try FileManager.default.copyItem(at: url, to: copy)
                isDone = true
            } catch {}
        }
        return isDone
    }

    /// A folder of that name, or with a number if there is one already.
    private func free(_ name: String) -> URL {
        var (url, number) = (parent.appending(path: name), 2)
        while FileManager.default.fileExists(atPath: url.path) {
            url = parent.appending(path: "\(name) \(number)")
            number += 1
        }
        return url
    }
}

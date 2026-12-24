import Foundation

/// The extension leaves word here when what was saved on this Mac isn't where
/// someone would look for it. Either someone else had saved the same file, and
/// it became a copy beside that, or it had to go to Recovered. The app tells.
struct Conflicts: Sendable {
    struct Copy: Codable, Sendable, Equatable {
        /// The account, and the item that the copy is.
        let server: String, item: String
        /// Set if it is in Recovered.
        var recovered: Recovered?
    }

    struct Recovered: Codable, Sendable, Equatable {
        /// The shared folder that this person may only view. None if it went
        /// there as its folder is gone.
        var viewed: String?
    }

    /// None in tests, and then nothing is kept.
    var folder = (Bundle.main.object(forInfoDictionaryKey: "AppGroup") as? String)
        .flatMap { FileManager.default.containerURL(forSecurityApplicationGroupIdentifier: $0) }?.appending(path: "Conflicts")

    /// One file each, so that nobody has to wait for another.
    func add(_ copy: Copy) {
        guard let folder, let data = try? JSONEncoder().encode(copy) else { return }
        try? FileManager.default.createDirectory(at: folder, withIntermediateDirectories: true)
        try? data.write(to: folder.appending(path: copy.item), options: .atomic)
    }

    /// Those of one account. Each is only told once.
    func take(for server: String) -> [Copy] {
        guard let folder, let files = try? FileManager.default.contentsOfDirectory(at: folder, includingPropertiesForKeys: nil) else { return [] }
        return files.sorted { $0.path < $1.path }.compactMap { file in
            guard let data = try? Data(contentsOf: file), let copy = try? JSONDecoder().decode(Copy.self, from: data), copy.server == server
            else { return nil }
            try? FileManager.default.removeItem(at: file)
            return copy
        }
    }
}

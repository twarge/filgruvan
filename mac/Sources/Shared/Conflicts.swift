import Foundation

/// The extension leaves word here when someone else had saved the same file,
/// and what was saved on this Mac became a copy beside it. The app tells.
struct Conflicts: Sendable {
    struct Copy: Codable, Sendable, Equatable {
        /// The account, and the item that the copy is.
        let server: String, item: String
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

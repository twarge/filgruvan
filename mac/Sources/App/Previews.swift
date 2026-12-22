import Foundation

/// Old versions, fetched only to be looked at.
struct Previews {
    let server: Server
    /// Two servers may have the same IDs for different contents.
    private let folder: URL

    /// `window` is the one they are for.
    init(_ server: Server, for window: String) {
        self.server = server
        folder = Self.folder(window).appending(path: UUID().uuidString, directoryHint: .isDirectory)
    }

    func file(_ id: String, _ kind: Item.Kind, version: String, name: String) async throws -> URL {
        let folder = folder.appending(path: version, directoryHint: .isDirectory)
        let place = folder.appending(path: name.replacing("/", with: ":"), directoryHint: .notDirectory)
        if !FileManager.default.fileExists(atPath: place.path) {
            try FileManager.default.createDirectory(at: folder, withIntermediateDirectories: true)
            if kind == .package {
                _ = try await server.download(package: id, version: version, to: place, progress: Progress())
            } else {
                try await server.download(id, version: version, to: place)
            }
        }
        return place
    }

    private static func folder(_ window: String) -> URL {
        FileManager.default.temporaryDirectory.appending(path: window, directoryHint: .isDirectory)
    }

    /// They don't stay on this Mac.
    static func forget(_ window: String) { try? FileManager.default.removeItem(at: folder(window)) }
}

import FileProvider

/// Whether the server takes a Mac's Desktop and Documents folders, and where.
struct DesktopAndDocuments: Decodable, Sendable, Equatable {
    enum Offer: String, Sendable { case off, allow, suggest }

    let offer: Offer
    /// The person's own files, which only they can see.
    let folder: String

    private enum Key: String, CodingKey { case offer, folder }

    init(offer: Offer, folder: String) { (self.offer, self.folder) = (offer, folder) }

    init(from decoder: any Decoder) throws {
        let values = try decoder.container(keyedBy: Key.self)
        // What a later server may say, this app can't do.
        offer = Offer(rawValue: try values.decode(String.self, forKey: .offer)) ?? .off
        folder = try values.decode(String.self, forKey: .folder)
    }

    /// None from a server that doesn't know of it.
    static func ask(_ server: Server) async throws -> DesktopAndDocuments? {
        struct Me: Decodable, Sendable { let desktopAndDocuments: DesktopAndDocuments? }
        return try await server.call("GET", "/api/me", as: Me.self).desktopAndDocuments
    }

    #if os(macOS)
    static let both: NSFileProviderKnownFolders = [.desktop, .documents]

    /// macOS uses the folders there if they exist, and else makes them.
    static func locations(in folder: String) -> NSFileProviderKnownFolderLocations {
        let (locations, parent) = (NSFileProviderKnownFolderLocations(), NSFileProviderItemIdentifier(folder))
        locations.desktopLocation = .init(parentItemIdentifier: parent, filename: "Desktop")
        locations.documentsLocation = .init(parentItemIdentifier: parent, filename: "Documents")
        return locations
    }
    #endif
}

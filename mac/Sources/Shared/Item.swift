import Foundation

/// A space, folder or file, as the server describes it.
struct Item: Codable, Sendable, Equatable {
    enum Kind: String, Codable, Sendable { case space, folder, file }
    enum Role: String, Codable, Sendable { case viewer, editor }

    var id: String
    var space: String
    /// None for a space.
    var parent: String?
    var name: String
    var kind: Kind
    var size: Int64
    var executable: Bool
    var contentRev: Int64
    var metaRev: Int64
    /// Milliseconds since 1970, like all the dates.
    var created: Int64
    var modified: Int64
    var trashed: Int64?
    var role: Role
    var shared: Bool
    /// An `Attributes`, which the server keeps without reading.
    var attributes: String?
}

/// What a Mac knows about a file that other systems have no word for.
struct Attributes: Codable, Sendable, Equatable {
    var tags: Data?
    var extended: [String: Data]?
    var type: UInt32?
    var creator: UInt32?
    var hidden: Bool?
    var hidesExtension: Bool?

    init(_ text: String? = nil) {
        if let text, let read = try? JSONDecoder().decode(Self.self, from: Data(text.utf8)) { self = read }
    }

    var text: String {
        let encoder = JSONEncoder()
        encoder.outputFormatting = .sortedKeys
        return String(decoding: try! encoder.encode(self), as: UTF8.self)
    }
}

struct Page: Decodable, Sendable {
    let items: [Item]
    let next: String?
}

struct Changes: Decodable, Sendable {
    let changed: [Item]
    let deleted: [String]
    let cursor: String
    let more: Bool
}

struct Upload: Decodable, Sendable {
    let id: String
    let partSize: Int64
    let parts: Int
}

/// What to change about an item. Anything left out stays as it is.
struct Patch: Encodable, Sendable, Equatable {
    var parent: String?
    var name: String?
    var trashed: Bool?
    var executable: Bool?
    var created: Int64?
    var modified: Int64?
    var attributes: String?
}

/// Where an upload goes: a new revision of `item`, or a new file.
struct Commit: Encodable, Sendable {
    var item: String?
    var base: Int64?
    var parent: String?
    var name: String?
    var executable: Bool?
    var created: Int64?
    var modified: Int64?
    var attributes: String?
}

struct Committed: Decodable, Sendable {
    let item: Item
    let conflictCopy: Item?
}

/// The server's explanation of why something wasn't done.
struct Problem: LocalizedError, Decodable, Sendable {
    var status = 0
    let code: String
    let message: String
    /// The one in the way, if a name is taken.
    var item: Item?

    var errorDescription: String? { message }

    private enum CodingKeys: CodingKey { case code, message, item }

    init(status: Int, code: String, message: String, item: Item? = nil) {
        (self.status, self.code, self.message, self.item) = (status, code, message, item)
    }

    /// Whether the same thing may well work in a while.
    static func isPassing(_ error: any Error) -> Bool {
        switch error {
        case let error as Problem: [502, 503, 504].contains(error.status)
        case let error as URLError: ![.cancelled, .userAuthenticationRequired].contains(error.code)
        default: false
        }
    }

    /// Whether the server itself says that this Mac's session is over.
    static func isSignedOut(_ error: any Error) -> Bool { (error as? Problem)?.code == "signed_out" }
}

extension Date {
    init(milliseconds: Int64) { self.init(timeIntervalSince1970: Double(milliseconds) / 1000) }
    var milliseconds: Int64 { Int64((timeIntervalSince1970 * 1000).rounded()) }
}

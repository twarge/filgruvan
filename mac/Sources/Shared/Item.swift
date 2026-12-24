import Foundation

/// A space, folder, file, link or package, as the server describes it.
struct Item: Codable, Sendable, Equatable {
    enum Kind: String, Codable, Sendable {
        case space, folder, file, link, package
        /// Whether other items can be in it.
        var isFolder: Bool { self == .space || self == .folder }
    }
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
    /// False if this person only sees what is there now: no earlier versions,
    /// and nothing that was deleted. An older server says nothing of it.
    var past: Bool?
    /// An `Attributes`, which the server keeps without reading.
    var attributes: String?
    /// Tells its contents from others, if the server knows.
    var hash: String?
    /// The hash of the resource fork, if there is one.
    var fork: String?
    /// Whether the server has a small picture of what is in it.
    var picture: Bool?
    /// Where a link points.
    var target: String?
    /// In the trash, but not in this person's Trash in Finder.
    var hidden: Bool?
    /// In a folder that is. Only known of an item asked for by itself.
    var gone: Bool?
    /// None of these from a server that can't share folders.
    var canShare: Bool?
    /// Whether this person may make a public link to it. None if not, and from a server
    /// that has no such links.
    var canLink: Bool?
    /// A shared folder. If this person can't see where it is, it has no
    /// parent and counts as a space.
    var isShare: Bool?
    /// Whose shared folder it is, if not this person's.
    var owner: String?
    /// It can't be moved or deleted by this person, as they can't change the
    /// folder it is in.
    var fixed: Bool?
    /// Whether this person wants it downloaded on all their Macs, or not
    /// though it is in a folder that is. None without a choice of its own.
    var keep: Bool?
    /// Such as CUI. Whoever sees it shall know that it isn't for everyone.
    var label: String?
    /// Whether this person may take that away. None if not, or without one.
    var canUnlabel: Bool?
    /// What decides who sees it: the nearest shared folder, or the space. None
    /// from an older server.
    var zone: String?
}

/// What a Mac knows about a file that other systems have no word for.
struct Attributes: Codable, Sendable, Equatable {
    var tags: Data?
    var extended: [String: Data]?
    var type: UInt32?
    var creator: UInt32?
    var hidden: Bool?
    var hidesExtension: Bool?
    /// With `chmod`, that is. What someone may do in a space is another matter.
    var readOnly: Bool?
    /// Finder's kind of link, which is a file of its own.
    var alias: Bool?

    /// The extended attribute with an item's label. The `S` has the system pass
    /// on a change of it, and Finder leaves it on a copy.
    static let label = "com.twarge.filgruvan.label#S"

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

/// A partial update. Omitted fields keep their current values.
struct Patch: Encodable, Sendable, Equatable {
    var base: Int64?
    var seen: Int64?
    var parent: String?
    var name: String?
    var trashed: Bool?
    var executable: Bool?
    var created: Int64?
    var modified: Int64?
    var attributes: String?
    /// Of a link.
    var target: String?
}

/// Where new contents go, and all that changed with them: a new revision of
/// `item`, or something new.
struct Commit: Encodable, Sendable {
    var item: String?
    var base: Int64?
    var parent: String?
    var name: String?
    /// Whether `item` is in the trash here. If it is there but not here, it
    /// comes back out.
    var trashed: Bool?
    var executable: Bool?
    var created: Int64?
    var modified: Int64?
    var attributes: String?
    /// Of what this is a copy of. It only counts for something new.
    var label: String?
    /// The upload with the resource fork.
    var fork: String?
    /// The upload with a small picture of the contents.
    var picture: String?
    /// What to do if a new item's name is taken: "rename", or fail.
    var onConflict: String?
}

struct Committed: Decodable, Sendable {
    var item: Item
    let conflictCopy: Item?
    let refresh: Bool?

    /// Also true for a lost reply when another Mac has saved in the meantime.
    var needsFetch: Bool { refresh == true || conflictCopy != nil }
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
    /// What was sent can't be used any more, and has to be sent again.
    var isLostUpload: Bool { ["upload_gone", "part_damaged"].contains(code) }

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

/// Why the Mac or iPhone itself can't do what someone asked for, in words for
/// people: from a command in Finder's menu, Siri or Shortcuts.
struct Refusal: LocalizedError, Equatable {
    let words: String
    var errorDescription: String? { words }
}

extension Date {
    init(milliseconds: Int64) { self.init(timeIntervalSince1970: Double(milliseconds) / 1000) }
    var milliseconds: Int64 { Int64((timeIntervalSince1970 * 1000).rounded()) }
}

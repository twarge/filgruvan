import CryptoKit
import FileProvider
import Foundation

/// The app and extension share the signed-in account and server address
/// through this Mac’s local keychain.
struct Account: Codable, Sendable, Equatable {
    struct User: Codable, Sendable, Equatable {
        let id: String
        let name: String
        let email: String
    }

    let address: URL
    let token: String
    let user: User
    /// What the system knows the place in Finder by. None in an account from
    /// before there could be several: its place goes by the user's ID, and
    /// has to keep doing so, as another name would be another, empty place.
    var place: String?
    /// The place's name in Finder. It stays, whatever is added later, until
    /// someone changes it.
    var title: String?
    /// Whether macOS may offer the place for Desktop and Documents. None until
    /// the server said so. macOS remembers it, so it isn't kept here.
    var takesFolders: Bool?

    private enum CodingKeys: String, CodingKey { case address, token, user, place, title }

    var id: String { place ?? user.id }
    var name: String { title ?? address.host() ?? "Filer" }
    var server: Server { Server(address: address, token: token, keepsApart: KeptHere.shared.isApart(id)) }
    /// The name, and the server's address too if the name doesn't say it.
    var fullName: String { title == nil || name.localizedCaseInsensitiveContains(host) ? name : "\(name) (\(host))" }

    /// The place in Finder that shows this account's files.
    var domain: NSFileProviderDomain {
        let domain = NSFileProviderDomain(identifier: NSFileProviderDomainIdentifier(id), displayName: name)
        domain.supportsSyncingTrash = true
        #if os(macOS)
        domain.userInfo = [Self.owner: ownPlace]
        if #available(macOS 26, *) { domain.supportsStringSearchRequest = true }
        #endif
        return domain
    }

    // MARK: Telling them apart

    /// The server's address in one spelling.
    var origin: String {
        let scheme = address.scheme?.lowercased() ?? "https"
        let host = (address.host() ?? "").lowercased()
        return "\(scheme)://\(host):\(address.port ?? (scheme == "http" ? 80 : 443))"
    }

    /// The same person on the same server. A user's ID alone says nothing: a
    /// server restored from another's backup has the same ones.
    func isSame(as other: Account) -> Bool { origin == other.origin && user.id == other.user.id }

    /// The same person as far as anyone can tell, though perhaps with another
    /// ID: a server that was set up anew gives everyone a new one.
    func seemsSame(as other: Account) -> Bool {
        origin == other.origin && !user.email.isEmpty && user.email.caseInsensitiveCompare(other.user.email) == .orderedSame
    }

    /// A place's identifier, which only this person on this server has. Made
    /// from the two, it is found again should the keychain forget it.
    var ownPlace: String {
        SHA256.hash(data: Data("\(origin)\n\(user.id)".utf8)).map { String(format: "%02x", $0) }.joined()
    }

    /// Where a place says whose it is, whatever its name.
    static let owner = "owner"

    // MARK: Names in Finder

    struct BadName: LocalizedError { let errorDescription: String? }

    private static let longest = 60

    /// The name is also a folder's name.
    private static func isForbidden(_ character: Character) -> Bool { "/:\0".contains(character) || character.isNewline }

    /// macOS leaves the spaces out of the folder's name, so they don't count.
    private static func isFree(_ name: String, besides taken: [String]) -> Bool {
        func bare(_ name: String) -> String { name.filter { !$0.isWhitespace } }
        return !taken.contains { bare($0).compare(bare(name), options: .caseInsensitive) == .orderedSame }
    }

    private static func clean(_ text: String) -> String {
        String(text.map { isForbidden($0) ? "-" : $0 }.prefix(longest)).trimmingCharacters(in: .whitespaces)
    }

    private var host: String { Self.clean(address.host() ?? "Filer") + (address.port.map { " port \($0)" } ?? "") }

    /// What people would call the server: "Twinleaf" for files.twinleaf.com.
    /// None if the address has no such word, as with a number or localhost.
    private var brand: String? {
        var words = (address.host() ?? "").lowercased().split(separator: ".")
        guard words.count > 1, let end = words.popLast(), end.contains(where: \.isLetter), !end.contains(":") else { return nil }
        // As in example.co.uk.
        if end.count == 2, words.count > 1, words.last!.count <= 3 { words.removeLast() }
        guard let word = words.last, word.count > 2, !word.hasPrefix("xn--") else { return nil }
        return Self.clean(word.prefix(1).uppercased() + word.dropFirst())
    }

    /// A name for the place that no other has. With someone else from the same
    /// server here, it says whose it is.
    func ownName(besides taken: [String], sharing: Bool = false) -> String {
        let person = Self.clean(user.name), plain = [brand, host].compactMap { $0 }
        let personal = person.isEmpty ? [] : plain.map { "\($0) (\(person))" }
        let names = sharing && !personal.isEmpty ? personal : plain + personal.suffix(1)
        if let name = names.first(where: { Self.isFree($0, besides: taken) }) { return name }
        return (2...).lazy.map { "\(names.last!) \($0)" }.first { Self.isFree($0, besides: taken) }!
    }

    /// The name that someone typed, or what is wrong with it.
    static func chosenName(_ text: String, besides taken: [String]) throws -> String {
        let name = text.trimmingCharacters(in: .whitespacesAndNewlines)
        if name.isEmpty { throw BadName(errorDescription: "Enter a name.") }
        if name.contains(where: isForbidden) { throw BadName(errorDescription: "A name can’t contain “/”, “:” or line breaks.") }
        // A folder's name also has a limit in bytes, which emoji can reach first.
        if name.count > longest || name.utf8.count > 240 { throw BadName(errorDescription: "That name is too long. It can have up to \(longest) characters.") }
        if !isFree(name, besides: taken) { throw BadName(errorDescription: "Another drive already has that name. Capital letters and spaces don’t make it different.") }
        return name
    }
}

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

    var id: String { place ?? user.id }
    var name: String { title ?? address.host() ?? "Filgruvan" }
    var server: Server { Server(address: address, token: token) }
    /// The name, and the server's address too if the name doesn't say it.
    var fullName: String { title == nil || name.localizedCaseInsensitiveContains(host) ? name : "\(name) (\(host))" }

    /// The place in Finder that shows this account's files.
    var domain: NSFileProviderDomain {
        let domain = NSFileProviderDomain(identifier: NSFileProviderDomainIdentifier(id), displayName: name)
        domain.supportsSyncingTrash = true
        domain.userInfo = [Self.owner: ownPlace]
        if #available(macOS 26, *) { domain.supportsStringSearchRequest = true }
        return domain
    }

    // MARK: Telling them apart

    /// The server's address in one spelling.
    private var origin: String {
        let scheme = address.scheme?.lowercased() ?? "https"
        let host = (address.host() ?? "").lowercased()
        return "\(scheme)://\(host):\(address.port ?? (scheme == "http" ? 80 : 443))"
    }

    /// The same person on the same server. A user's ID alone says nothing: a
    /// server restored from another's backup has the same ones.
    func isSame(as other: Account) -> Bool { origin == other.origin && user.id == other.user.id }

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

    private var host: String { Self.clean(address.host() ?? "Filgruvan") + (address.port.map { " port \($0)" } ?? "") }

    /// A name for the place that no other has.
    func ownName(besides taken: [String]) -> String {
        // Someone else on the same server.
        let person = Self.clean(user.name)
        let names = [host] + (person.isEmpty ? [] : ["\(host) (\(person))"])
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

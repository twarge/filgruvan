import CryptoKit
import FileProvider
import Foundation

/// Who is signed in, and where. There can be several, each with a place of
/// its own in Finder. They live in the `Keychain`.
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
    /// The place's name in Finder. It stays, whatever is added later.
    var title: String?

    var id: String { place ?? user.id }
    var name: String { title ?? address.host() ?? "Filgruvan" }
    var server: Server { Server(address: address, token: token) }

    /// The place in Finder that shows this account's files.
    var domain: NSFileProviderDomain {
        let domain = NSFileProviderDomain(identifier: NSFileProviderDomainIdentifier(id), displayName: name)
        domain.supportsSyncingTrash = true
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

    /// A name for the place that no other has. It is also a folder's name.
    func ownName(besides taken: [String]) -> String {
        func clean(_ text: String) -> String {
            String(text.map { "/:\0".contains($0) || $0.isNewline ? "-" : $0 }.prefix(60)).trimmingCharacters(in: .whitespaces)
        }
        func isFree(_ name: String) -> Bool { !taken.contains { $0.compare(name, options: .caseInsensitive) == .orderedSame } }
        let host = clean(address.host() ?? "Filgruvan") + (address.port.map { " port \($0)" } ?? "")
        // Someone else on the same server.
        let person = clean(user.name)
        let names = [host] + (person.isEmpty ? [] : ["\(host) (\(person))"])
        if let name = names.first(where: isFree) { return name }
        return (2...).lazy.map { "\(names.last!) \($0)" }.first(where: isFree)!
    }
}

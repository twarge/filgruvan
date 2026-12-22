import FileProvider
import Foundation
import Security

/// Who is signed in, and where. It lives in the keychain, on this Mac only,
/// where the app and its extension can both read it.
struct Account: Codable, Sendable, Equatable {
    struct User: Codable, Sendable, Equatable {
        let id: String
        let name: String
        let email: String
    }

    let address: URL
    let token: String
    let user: User

    var server: Server { Server(address: address, token: token) }

    /// The place in Finder that shows this account's files.
    var domain: NSFileProviderDomain {
        let domain = NSFileProviderDomain(
            identifier: NSFileProviderDomainIdentifier(user.id), displayName: address.host() ?? "Filgruvan")
        domain.supportsSyncingTrash = true
        if #available(macOS 26, *) { domain.supportsStringSearchRequest = true }
        return domain
    }

    // MARK: The keychain

    private static var entry: [CFString: Any] {
        [
            kSecClass: kSecClassGenericPassword,
            kSecUseDataProtectionKeychain: true,
            kSecAttrAccessGroup: Bundle.main.object(forInfoDictionaryKey: "KeychainGroup") as? String ?? "",
            kSecAttrService: "com.twarge.filgruvan",
            kSecAttrAccount: "account",
        ]
    }

    static func load() -> Account? {
        var found: CFTypeRef?
        let query = entry.merging([kSecReturnData: true]) { $1 }
        guard SecItemCopyMatching(query as CFDictionary, &found) == errSecSuccess, let data = found as? Data else { return nil }
        return try? JSONDecoder().decode(Self.self, from: data)
    }

    func save() throws {
        let values: [CFString: Any] = [
            kSecValueData: try JSONEncoder().encode(self),
            // Finder may ask for files before anyone unlocks the screen again.
            kSecAttrAccessible: kSecAttrAccessibleAfterFirstUnlockThisDeviceOnly,
        ]
        var status = SecItemUpdate(Self.entry as CFDictionary, values as CFDictionary)
        if status == errSecItemNotFound {
            status = SecItemAdd(Self.entry.merging(values) { $1 } as CFDictionary, nil)
        }
        if status != errSecSuccess { throw NSError(domain: NSOSStatusErrorDomain, code: Int(status)) }
    }

    static func forget() { SecItemDelete(entry as CFDictionary) }
}

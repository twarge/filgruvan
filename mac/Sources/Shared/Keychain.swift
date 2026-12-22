import Foundation
import OSLog
import Security

/// Where the accounts are kept.
protocol AccountStore: Sendable {
    func all() throws -> [Account]
    func save(_ account: Account) throws
    func forget(_ account: Account) throws
}

/// Keeps the accounts on this Mac only, where the app and its extension can
/// both read them. Each has an entry of its own, so that no change to one can
/// harm another, and there is no moment at which only half of them are there.
///
/// The account from before there could be several stays in the entry it is in.
/// So nothing has to be moved, and nothing can go wrong with that.
struct Keychain: AccountStore {
    static let old = "account"
    var group = Bundle.main.object(forInfoDictionaryKey: "KeychainGroup") as? String ?? ""

    private func entry(_ name: String?) -> [CFString: Any] {
        var entry: [CFString: Any] = [
            kSecClass: kSecClassGenericPassword,
            kSecUseDataProtectionKeychain: true,
            kSecAttrAccessGroup: group,
            kSecAttrService: "com.twarge.filgruvan",
        ]
        if let name { entry[kSecAttrAccount] = name }
        return entry
    }

    private static func check(_ status: OSStatus) throws {
        if status != errSecSuccess { throw NSError(domain: NSOSStatusErrorDomain, code: Int(status)) }
    }

    func all() throws -> [Account] {
        var found: CFTypeRef?
        let query = entry(nil).merging([kSecReturnAttributes: true, kSecMatchLimit: kSecMatchLimitAll]) { $1 }
        let status = SecItemCopyMatching(query as CFDictionary, &found)
        if status == errSecItemNotFound { return [] }
        try Self.check(status)
        let names = (found as? [[CFString: Any]] ?? []).compactMap { $0[kSecAttrAccount] as? String }
        return try names.compactMap(read)
    }

    /// The account of a place in Finder.
    func account(of place: String) -> Account? {
        for name in [place, Self.old] {
            if let account = try? read(name), account.id == place { return account }
        }
        return nil
    }

    /// None if there is no such entry, or it isn't an account. That one is
    /// left alone: a newer version of the app may know what it is.
    private func read(_ name: String) throws -> Account? {
        var found: CFTypeRef?
        let status = SecItemCopyMatching(entry(name).merging([kSecReturnData: true]) { $1 } as CFDictionary, &found)
        if status == errSecItemNotFound { return nil }
        try Self.check(status)
        let account = (found as? Data).flatMap { try? JSONDecoder().decode(Account.self, from: $0) }
        if account == nil { Logger(subsystem: "com.twarge.filgruvan", category: "keychain").error("An entry isn’t an account.") }
        return account
    }

    func save(_ account: Account) throws {
        let values: [CFString: Any] = [
            kSecValueData: try JSONEncoder().encode(account),
            // Finder may ask for files before anyone unlocks the screen again.
            kSecAttrAccessible: kSecAttrAccessibleAfterFirstUnlockThisDeviceOnly,
        ]
        let entry = entry(account.place ?? Self.old)
        var status = SecItemUpdate(entry as CFDictionary, values as CFDictionary)
        if status == errSecItemNotFound { status = SecItemAdd(entry.merging(values) { $1 } as CFDictionary, nil) }
        try Self.check(status)
    }

    func forget(_ account: Account) throws {
        let status = SecItemDelete(entry(account.place ?? Self.old) as CFDictionary)
        if status != errSecItemNotFound { try Self.check(status) }
    }
}

import CryptoKit
import SwiftUI

/// Where the addresses are kept: iCloud, or something else in a test.
protocol AddressStore: AnyObject {
    var dictionaryRepresentation: [String: Any] { get }
    func set(_ value: String?, forKey: String)
    func removeObject(forKey: String)
    @discardableResult func synchronize() -> Bool
}

extension NSUbiquitousKeyValueStore: AddressStore {}

/// The addresses of someone's servers, on all their devices by way of iCloud,
/// so that a new device needs no typing. Nothing else goes there: no sign-in,
/// as each device has a session of its own that can be ended by itself, no
/// person's name, and no drive's name, which the server says.
@MainActor @Observable
final class Elsewhere {
    /// As someone would type them, sorted.
    private(set) var addresses: [String] = []
    /// Whether this device takes part.
    var isOn: Bool {
        didSet {
            guard isOn != oldValue else { return }
            settings.set(!isOn, forKey: Self.off)
            look()
        }
    }
    /// Without one, this does nothing.
    @ObservationIgnored private let store: (any AddressStore)?
    @ObservationIgnored private let settings: UserDefaults
    private static let off = "noSharedServers", told = "sharedServers", start = "server."

    init(_ store: (any AddressStore)?, settings: UserDefaults = .standard) {
        (self.store, self.settings) = (store, settings)
        isOn = !settings.bool(forKey: Self.off)
        guard let store else { return }
        Task { [weak self] in
            let name = NSUbiquitousKeyValueStore.didChangeExternallyNotification
            for await _ in NotificationCenter.default.notifications(named: name).map({ _ in () }) { self?.look() }
        }
        store.synchronize()
        look()
    }

    var isThere: Bool { store != nil }

    /// Those that none of these accounts is on.
    func others(than accounts: [Account]) -> [String] {
        let here = Set(accounts.map(\.origin))
        return addresses.filter { address in Self.origin(address).map { !here.contains($0) } ?? false }
    }

    /// Someone signed in there, or did before there was this list. An address
    /// that was removed from the list only comes back with a new sign-in.
    func add(_ account: Account, isNew: Bool) {
        // One without TLS is a trial on this very computer.
        guard isOn, let store, account.address.scheme == "https" else { return }
        let key = Self.key(account.origin), told = settings.stringArray(forKey: Self.told) ?? []
        guard isNew || !told.contains(key) else { return }
        store.set(account.typed, forKey: key)
        if !told.contains(key) { settings.set(told + [key], forKey: Self.told) }
        look()
    }

    /// Off the list, on all devices. Nobody is signed out by it.
    func remove(_ address: String) {
        guard let store, let origin = Self.origin(address) else { return }
        store.removeObject(forKey: Self.key(origin))
        look()
    }

    private func look() {
        guard isOn, let store else { return addresses = [] }
        // Another version may have put something else there.
        let found = store.dictionaryRepresentation.compactMap { key, value -> String? in
            guard key.hasPrefix(Self.start), let address = value as? String, let origin = Self.origin(address), Self.key(origin) == key else { return nil }
            return address
        }
        addresses = found.sorted { $0.localizedStandardCompare($1) == .orderedAscending }
    }

    private static func origin(_ address: String) -> String? { Server.address(from: address).map { Account.origin(of: $0) } }

    /// Each has a key of its own, so that two devices can add one at the same
    /// time. A key can only have 64 bytes, which is less than an address.
    private static func key(_ origin: String) -> String {
        start + SHA256.hash(data: Data(origin.utf8)).prefix(16).map { String(format: "%02x", $0) }.joined()
    }
}

/// Servers to sign in to with a click, as another device knows them.
struct ElsewhereRows: View {
    /// Goes to sign in at an address.
    let signIn: (String) -> Void
    @Environment(Servers.self) private var servers

    var body: some View {
        ForEach(servers.elsewhere.others(than: servers.all.map(\.account)), id: \.self) { address in
            HStack {
                VStack(alignment: .leading, spacing: 2) {
                    Text(address).lineLimit(1).truncationMode(.middle)
                    Text("From iCloud").font(.callout).foregroundStyle(.secondary)
                }
                Spacer()
                Button("Sign In…") { signIn(address) }
                    .buttonStyle(.bordered)
                    .accessibilityLabel("Sign in to \(address)")
                Button("Remove", systemImage: "xmark.circle.fill") { servers.elsewhere.remove(address) }
                    .labelStyle(.iconOnly)
                    .buttonStyle(.borderless)
                    .foregroundStyle(.secondary)
                    .help("Remove from the list on all your devices")
                    .accessibilityLabel("Remove \(address) from the list on all your devices")
            }
        }
    }
}

/// Whether this device takes part.
struct ElsewhereToggle: View {
    @Environment(Servers.self) private var servers

    var body: some View {
        if servers.elsewhere.isThere {
            Toggle("Sync server addresses with iCloud", isOn: Binding(get: { servers.elsewhere.isOn }, set: servers.shareAddresses))
            Text("Your other devices then offer the same servers. You still sign in on each.")
                .font(.callout)
                .foregroundStyle(.secondary)
        }
    }
}

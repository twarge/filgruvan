import Foundation
import Testing

/// iCloud, without one. Several devices can share it.
final class FakeCloud: AddressStore {
    var dictionaryRepresentation: [String: Any] = [:]
    func set(_ value: String?, forKey key: String) { dictionaryRepresentation[key] = value }
    func removeObject(forKey key: String) { dictionaryRepresentation[key] = nil }
    func synchronize() -> Bool { true }
}

@MainActor @Suite struct ElsewhereTests {
    private func settings() -> UserDefaults {
        let name = "elsewhere-\(UUID().uuidString)"
        let settings = UserDefaults(suiteName: name)!
        settings.removePersistentDomain(forName: name)
        return settings
    }

    private func account(_ address: String, name: String = "Ann Berg") -> Account {
        Account(address: URL(string: address)!, token: "secret", user: .init(id: "ann", name: name, email: "ann@example.com"), title: "Private name")
    }

    @Test func onlyAddressesGoThere() {
        let (cloud, mac) = (FakeCloud(), settings())
        let here = Elsewhere(cloud, settings: mac)
        here.add(account("https://files.example.com"), isNew: true)
        here.add(account("https://\(String(repeating: "long.", count: 30))example.org:8443"), isNew: true)
        here.add(account("http://localhost:9000"), isNew: true)
        #expect(here.addresses.count == 2 && here.addresses[0] == "files.example.com")
        #expect(cloud.dictionaryRepresentation.keys.allSatisfy { $0.utf8.count <= 64 }, "iCloud's limit")
        let all = "\(cloud.dictionaryRepresentation)"
        for word in ["secret", "Ann", "ann@", "Private"] { #expect(!all.contains(word)) }
    }

    @Test func anotherDeviceOffersThem() {
        let (cloud, mac) = (FakeCloud(), settings())
        let here = Elsewhere(cloud, settings: mac)
        here.add(account("https://files.example.com"), isNew: false)
        let there = Elsewhere(cloud, settings: settings())
        #expect(there.others(than: []) == ["files.example.com"])
        #expect(there.others(than: [account("https://FILES.example.com:443")]).isEmpty, "it is signed in there")

        // Off the list, it stays off until someone signs in anew.
        there.remove("files.example.com")
        #expect(there.addresses.isEmpty && cloud.dictionaryRepresentation.isEmpty)
        let again = Elsewhere(cloud, settings: mac)
        again.add(account("https://files.example.com"), isNew: false)
        #expect(again.addresses.isEmpty)
        again.add(account("https://files.example.com"), isNew: true)
        #expect(again.addresses == ["files.example.com"])
    }

    @Test func aDeviceCanStayOut() {
        let (cloud, mac) = (FakeCloud(), settings())
        let here = Elsewhere(cloud, settings: mac)
        here.add(account("https://files.example.com"), isNew: true)
        here.isOn = false
        #expect(here.addresses.isEmpty && cloud.dictionaryRepresentation.count == 1, "the other devices keep it")
        here.add(account("https://files.example.org"), isNew: true)
        #expect(cloud.dictionaryRepresentation.count == 1)
        #expect(!Elsewhere(cloud, settings: mac).isOn)
        here.isOn = true
        #expect(here.addresses == ["files.example.com"])
        let none = Elsewhere(nil, settings: settings())
        none.add(account("https://files.example.com"), isNew: true)
        #expect(!none.isThere && none.addresses.isEmpty)
    }

    @Test func turnedOnItTakesTheServersHere() async throws {
        let cloud = FakeCloud()
        let servers = Servers(finder: FakeFinder(), store: MemoryStore(), elsewhere: Elsewhere(cloud, settings: settings()))
        servers.shareAddresses(false)
        try await servers.use(account("https://localhost:1"))
        #expect(cloud.dictionaryRepresentation.isEmpty)
        servers.shareAddresses(true)
        #expect(servers.elsewhere.addresses == ["localhost:1"])
        for sync in servers.all { await sync.stop() }
    }

    @Test func whatIsNoAddressIsLeftOut() {
        let cloud = FakeCloud()
        Elsewhere(cloud, settings: settings()).add(account("https://files.example.com"), isNew: true)
        let key = cloud.dictionaryRepresentation.keys.first!
        for odd: Any in ["files.example.org", "javascript:alert(1)", "", 7] {
            cloud.dictionaryRepresentation = [key: odd, "other": "files.example.com"]
            #expect(Elsewhere(cloud, settings: settings()).addresses.isEmpty, "\(odd)")
        }
    }

    @Test func signingInAddsAServer() async throws {
        let cloud = FakeCloud()
        let servers = Servers(finder: FakeFinder(), store: MemoryStore(), elsewhere: Elsewhere(cloud, settings: settings()))
        try await servers.use(account("https://localhost:1"))
        #expect(servers.elsewhere.addresses == ["localhost:1"] && servers.elsewhere.others(than: servers.all.map(\.account)).isEmpty)
        await servers.all[0].stop()
        try await servers.signOut(servers.all[0])
        #expect(servers.elsewhere.others(than: servers.all.map(\.account)) == ["localhost:1"], "to come back with a click")
    }
}

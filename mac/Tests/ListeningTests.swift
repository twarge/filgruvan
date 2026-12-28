import Foundation
import Synchronization
import Testing

/// How the extension hears of changes on an iPhone. `make test-live` starts
/// the server, and signs someone in whose files no other test changes.
@Suite(.serialized, .enabled(if: Live.other("QUIET") != nil)) @MainActor final class ListeningTests {
    private let told = Mutex(0)
    private let isOff = Mutex(false)
    private let wire: Wire
    private let account: Account
    private let driver: FilesExtension

    init() async throws {
        account = try #require(Live.other("QUIET"))
        driver = Live.driver(account)
        wire = try await Wire(to: account.address.port!)
    }

    private var count: Int { told.withLock { $0 } }

    private func listening(token: String? = nil) -> Listening {
        let server = Server(address: wire.address, token: token ?? account.token)
        return Listening { self.isOff.withLock { $0 } ? nil : server } refresh: { self.told.withLock { $0 += 1 } }
    }

    /// As another device would.
    private func change() async throws {
        let space = try #require(try await driver.list(.rootContainer).first).id
        _ = try await driver.create(Live.item("heard \(UUID().uuidString).txt", in: space), Data("x".utf8))
    }

    @Test func tellsOfChangesAndOfThoseItMissed() async throws {
        let listening = listening()
        listening.begin()
        listening.begin()
        try await until("it is connected") { count == 1 }
        try await change()
        try await until("a change is told") { count == 2 }

        // As when iOS stops the extension, or the server is away.
        wire.cut()
        try await change()
        #expect(count == 2)
        wire.mend()
        try await until("what it missed is told") { count == 3 }
        listening.stop()
    }

    @Test func manyChangesAreToldTogether() async throws {
        let listening = listening()
        listening.begin()
        try await until("it is connected") { count == 1 }
        for _ in 0..<8 {
            try await change()
            try await Task.sleep(for: .milliseconds(400))
        }
        let during = count
        #expect((2...4).contains(during), "\(during) times")
        try await until("the last one is told too") { count > during }
        listening.stop()
    }

    @Test func leavesTheServerAloneWhileTurnedOff() async throws {
        let listening = listening()
        listening.begin()
        try await until("it is connected") { count == 1 }
        isOff.withLock { $0 = true }
        try await change()
        try await Task.sleep(for: .seconds(2))
        try await change()
        try await Task.sleep(for: .seconds(1))
        #expect(count == 1)
        listening.begin()
        isOff.withLock { $0 = false }
        listening.begin()
        try await until("it goes on") { count == 2 }
        listening.stop()
    }

    @Test func endsWithTheSession() async throws {
        let listening = listening(token: "expired")
        listening.begin()
        try await until("it asked") { wire.tokens == ["expired"] }
        try await Task.sleep(for: .seconds(3))
        #expect(count == 0)
        listening.stop()
    }
}

import Foundation
import Testing

/// Hears what people would.
@MainActor final class FakeNotifier: Notifier {
    let patience = Duration.milliseconds(50)
    var isWanted = true
    private(set) var told: [Notice] = []
    private(set) var takenBack: [String] = []

    func tell(_ notice: Notice, about name: String) async -> Bool {
        if isWanted { told.append(notice) }
        return isWanted
    }

    func takeBack(_ ids: [String]) { takenBack += ids }
}

@MainActor @Suite struct NoticesTests {
    private let finder = FakeFinder(), notifier = FakeNotifier()

    private func servers() throws -> Servers {
        let store = MemoryStore()
        try store.save(Account(
            address: URL(string: "http://localhost:1")!, token: "x", user: .init(id: "ann", name: "Ann Berg", email: ""), place: "place", title: "x"))
        return Servers(
            finder: finder, store: store, notifier: notifier, settings: UserDefaults(suiteName: "test.\(UUID().uuidString)")!,
            conflicts: Conflicts(folder: nil))
    }

    @Test func suggestsDesktopAndDocumentsOnce() async {
        let settings = UserDefaults(suiteName: "test.\(UUID().uuidString)")!
        let account = Account(address: URL(string: "http://localhost:1")!, token: "", user: .init(id: "a", name: "Ann", email: ""))
        func news() -> News { News(notifier, settings: settings, conflicts: Conflicts(folder: nil)) { account } }
        await news().suggestFolders()
        await news().suggestFolders()
        #expect(notifier.told.map(\.kind) == [.folders])
        // It is all new after signing out.
        news().forget()
        await news().suggestFolders()
        #expect(notifier.told.count == 2)
    }

    private func stuck(_ count: Int) -> [Pending] { (0..<count).map { Pending(id: "\($0)", name: "secret \($0)", isFolder: false, isStuck: true) } }

    @Test func whatStaysStuckIsToldOnce() async throws {
        let sync = try #require(try servers().all.first)
        finder.pending[sync.id] = stuck(2)
        await sync.lookAtPending()
        #expect(notifier.told.isEmpty, "it may pass")
        try await until("told") { !notifier.told.isEmpty }
        finder.pending[sync.id] = stuck(3)
        await sync.lookAtPending()
        try await Task.sleep(for: .milliseconds(200))
        #expect(notifier.told.map(\.kind) == [.stuck] && notifier.told[0].title.hasPrefix("2 items"))
        #expect(!notifier.told[0].title.contains("secret") && !notifier.told[0].body.contains("secret"))
        // Once that is over, the next one is news again.
        finder.pending[sync.id] = []
        await sync.lookAtPending()
        #expect(notifier.takenBack == [notifier.told[0].id])
        finder.pending[sync.id] = stuck(1)
        await sync.lookAtPending()
        try await until("told again") { notifier.told.count == 2 }
        await sync.stop()
    }

    @Test func whatPassesSoonIsNotTold() async throws {
        let sync = try #require(try servers().all.first)
        finder.pending[sync.id] = stuck(1)
        await sync.lookAtPending()
        finder.pending[sync.id] = []
        await sync.lookAtPending()
        try await Task.sleep(for: .milliseconds(200))
        #expect(notifier.told.isEmpty)
        await sync.stop()
    }

    /// It can be clicked on after the app was started anew.
    @Test func aNoticeSurvivesTheApp() throws {
        for notice in [Notice.deletions(700, since: 1 << 40, until: 1 << 41, on: "s"), .conflict("i", on: "s"), .stuck(1, on: "s"), .ended("s", isKept: true)] {
            // As the system keeps it.
            let data = try PropertyListSerialization.data(fromPropertyList: notice.userInfo, format: .binary, options: 0)
            let info = try #require(try PropertyListSerialization.propertyList(from: data, format: nil) as? [AnyHashable: Any])
            #expect(Notice(info, title: notice.title, body: notice.body) == notice)
        }
        #expect(Notice([:], title: "", body: "") == nil)
    }

    @Test func aClickOpensWhatItIsAbout() async throws {
        let servers = try servers(), id = try #require(servers.all.first).id
        await servers.answer(.stuck(1, on: id))
        #expect(servers.toOpen?.window == "status")
        await servers.answer(.ended(id, isKept: false))
        #expect(servers.toOpen?.window == "account" && servers.toOpen?.turn == 2)
        await servers.answer(.conflict("i", on: "someone who has left"))
        #expect(servers.toOpen?.turn == 3)
        // The server isn't there, so there is another chance.
        await servers.answer(.deletions(700, since: 1, until: 2, on: id), putBack: true)
        #expect(notifier.told.last?.kind == .deletions && notifier.told.last?.files == 700 && notifier.told.last?.until == 2)
        for sync in servers.all { await sync.stop() }
    }

    @Test func conflictsAreHandedOverOnce() throws {
        let conflicts = Conflicts(folder: .temporaryDirectory.appending(path: UUID().uuidString))
        defer { try? FileManager.default.removeItem(at: conflicts.folder!) }
        #expect(conflicts.take(for: "a").isEmpty)
        for (server, item) in [("a", "1"), ("b", "2"), ("a", "3")] { conflicts.add(.init(server: server, item: item)) }
        #expect(conflicts.take(for: "a").map(\.item) == ["1", "3"])
        #expect(conflicts.take(for: "a").isEmpty && conflicts.take(for: "b").map(\.item) == ["2"])
        // One from before there was anything else to tell.
        try Data(#"{"server":"a","item":"4"}"#.utf8).write(to: conflicts.folder!.appending(path: "4"))
        conflicts.add(.init(server: "a", item: "5", recovered: .init(viewed: "Plans")))
        #expect(conflicts.take(for: "a").map(\.recovered) == [nil, .init(viewed: "Plans")])
    }

    /// Much can end up in Recovered at once, and is told of once.
    @Test func whatWasRecoveredIsToldTogether() async throws {
        func copy(_ item: String, _ viewed: String?) -> Conflicts.Copy { .init(server: "s", item: item, recovered: .init(viewed: viewed)) }
        let one = Notice.recovered([copy("1", "Plans")]), same = Notice.recovered([copy("1", "Plans"), copy("2", "Plans")])
        #expect(one.title == "You can only view “Plans”" && one.title == same.title && one.id == same.id && same.item == "2")
        #expect(Notice.recovered([copy("1", nil)]).body.hasPrefix("The folder is gone"))
        let mixed = Notice.recovered([copy("1", nil), copy("2", "Plans")])
        #expect(mixed.title.hasPrefix("2 changes") && mixed.body.hasPrefix("What you changed"))

        let conflicts = Conflicts(folder: .temporaryDirectory.appending(path: UUID().uuidString))
        defer { try? FileManager.default.removeItem(at: conflicts.folder!) }
        for n in 1...5 { conflicts.add(copy("\(n)", "Plans")) }
        conflicts.add(.init(server: "s", item: "6"))
        let account = Account(address: URL(string: "http://localhost:1")!, token: "", user: .init(id: "u", name: "", email: ""), place: "s")
        let news = News(notifier, settings: UserDefaults(suiteName: "test.\(UUID().uuidString)")!, conflicts: conflicts) { account }
        await news.lookForConflicts()
        #expect(notifier.told.map(\.kind) == [.conflict, .recovered])
        await news.lookForConflicts()
        #expect(notifier.told.count == 2)
    }
}

import AppKit
import Foundation
import SwiftUI
import Testing

/// The menu and the windows with one account and with several. What the menu
/// says is checked; the rest is drawn for someone to look at, if
/// `FILGRUVAN_PICTURES` names a folder.
@MainActor @Suite(.serialized) struct PicturesTests {
    private func account(_ host: String, _ name: String, port: Int, token: String = "x", id: String? = nil) -> Account {
        Account(
            address: URL(string: "http://localhost:\(port)")!, token: token,
            user: .init(id: id ?? host + name, name: name, email: "\(name.split(separator: " ")[0].lowercased())@example.com"),
            place: host + name, title: host)
    }

    private func servers(_ accounts: [Account], _ finder: FakeFinder = FakeFinder()) throws -> Servers {
        let store = MemoryStore()
        try accounts.forEach(store.save)
        return Servers(finder: finder, store: store)
    }

    private func isOffline(_ sync: Sync) -> Bool { if case .offline = sync.state { true } else { false } }

    /// Every line of the menu, with what is in a submenu further in.
    private func lines(_ menu: NSMenu, _ depth: Int = 0) -> [String] {
        menu.update()
        return menu.items.flatMap { item in
            #expect(item.image == nil, "no icons beside rows")
            let line = String(repeating: "  ", count: depth) + (item.isSeparatorItem ? "-" : item.title)
            return [line] + (item.submenu.map { lines($0, depth + 1) } ?? [])
        }
    }

    private func menu(_ servers: Servers) -> NSMenu { NSHostingMenu(rootView: AppMenu().environment(servers)) }

    @Test func theMenuWithNoneOneAndTwo() async throws {
        #expect(lines(menu(try servers([]))) == ["Not signed in", "-", "Sign In…", "-", "Quit Filer"])
        let one = try servers([account("files.work.example", "Ann Berg", port: 1)])
        try await until("it is offline") { one.all.allSatisfy(isOffline) }
        let single = menu(one)
        #expect(lines(single) == [
            "files.work.example", "Ann Berg", "The server can’t be reached", "-", "Open in Finder", "Browse History", "Open on the Web", "-",
            "Sync Status…", "Account…", "-", "Quit Filer",
        ])
        #expect(single.items.prefix(3).map(\.isEnabled) == [true, true, true], "they open a window")
        let two = try servers([account("files.work.example", "Ann Berg", port: 1), account("files.home.example", "Ann Berg", port: 1)])
        try await until("they are offline") { two.all.allSatisfy(isOffline) }
        let commands = ["  Ann Berg", "  -", "  Open in Finder", "  Browse History", "  Open on the Web"]
        #expect(lines(menu(two)) == ["files.home.example: The server can’t be reached"] + commands
            + ["files.work.example: The server can’t be reached"] + commands
            + ["-", "Sync Status…", "Accounts…", "-", "Quit Filer"])
        for sync in one.all + two.all { await sync.stop() }
    }

    @Test(.enabled(if: ProcessInfo.processInfo.environment["FILGRUVAN_PICTURES"] != nil && Live.account != nil))
    func pictures() async throws {
        let live = try #require(Live.account), port = live.address.port!
        let work = account("files.work.example", "Ann Berg", port: port, token: live.token, id: live.user.id)
        let home = account("files.home.example", "Ann Berg", port: 1), bob = account("files.work.example (Bob Lind)", "Bob Lind", port: port)
        let finder = FakeFinder()
        finder.pending[work.id] = [
            Pending(id: "1", name: "Budget 2027.numbers", isFolder: false, activity: .uploading),
            Pending(id: "2", name: "Plan.pdf", isFolder: false, problem: "Something else already has this name.", isStuck: true),
        ]
        finder.transfers[work.id] = Progress(totalUnitCount: 10_000_000)
        finder.transfers[work.id]!.completedUnitCount = 4_000_000

        try await draw(EmptyView(), "0-warm-up", .init(width: 100, height: 100))
        let calm = try servers([work])
        try await until("connected") { calm.all[0].state == .connected }
        try await windows(calm, "one-calm")
        try await sharing(calm)
        let one = try servers([work], finder)
        try await until("connected") { one.all[0].state == .connected && !one.all[0].pending.isEmpty }
        try await windows(one, "one")
        // The server knows nothing of Bob's session, so it is over.
        let several = try servers([work, home, bob], finder)
        try await until("all known") { several.all.allSatisfy { $0.state != .connecting } && !several.all[1].pending.isEmpty }
        try await windows(several, "several")
        try await draw(AccountView(isAdding: true).environment(several), "several-adding")
        try await draw(AccountView(note: "This Mac was already signed in there as Ann Berg.").environment(several), "several-note")
        try await several.all[1].turnOff()
        try await draw(AccountView().environment(several), "several-off")
        try await draw(StatusView().environment(several), "several-off-status", .init(width: 460, height: 560))
        try await several.all[1].turnOn()
        try await until("it is back") { several.all[1].state == .connected && !several.all[1].pending.isEmpty }
        try await several.all[1].takeName?("Work")
        try await windows(several, "several-renamed")
        try await draw(AccountView().environment(try self.servers([])), "none-account")
        let (cloud, settings) = (FakeCloud(), try #require(UserDefaults(suiteName: "pictures-\(UUID().uuidString)")))
        for address in ["files.example.com", "files.example.org"] {
            let account = Account(address: URL(string: "https://\(address)")!, token: "x", user: .init(id: "x", name: "Ann Berg", email: ""))
            Elsewhere(cloud, settings: settings).add(account, isNew: true)
        }
        try await draw(AccountView().environment(Servers(finder: FakeFinder(), store: MemoryStore(), elsewhere: Elsewhere(cloud, settings: settings))), "none-elsewhere")
        let other = Servers(finder: FakeFinder(), store: MemoryStore(), elsewhere: Elsewhere(cloud, settings: settings))
        try await other.use(home)
        try await draw(AccountView().environment(other), "one-elsewhere")
        await other.all[0].stop()
        several.open(AppLink(.history, item: nil, server: "gone").url)
        try await draw(HistoryView().environment(several), "several-history-gone", .init(width: 500, height: 560), dark: true)
        for sync in calm.all + one.all + several.all { await sync.stop() }
    }

    /// Once for the one whose folder it is, once for someone it is shared with.
    private func sharing(_ servers: Servers) async throws {
        let server = servers.all[0].account.server, driver = Live.driver
        let own = try #require(try await driver.list(.rootContainer).first).id
        let folder = try await driver.create(Live.item("Plans \(Int.random(in: 0..<100_000))", in: own, .folder)).item
        let model = Sharing(server: server)
        await model.open(folder.id)
        await model.set(Person(kind: .group, principal: "filgruvan-users", name: ""), .editor)
        servers.open(AppLink(.share, item: folder.id, server: servers.all[0].id).url)
        try await draw(ShareView().environment(servers), "share", .init(width: 440, height: 340))
        model.text = "ann"
        try await draw(SharedFolder(sharing: model).padding(20).frame(width: 440), "share-choosing", .init(width: 440, height: 380))

        var file = try await driver.create(Live.item("Draft.txt", in: folder.id), Data("one".utf8)).item
        for text in ["second", "the third"] { file = try await driver.modify(file, from: file, .contents, Data(text.utf8)).item }
        var renamed = file
        renamed.name = "Plan for a rather long year of work.txt"
        _ = try await driver.modify(renamed, from: file, .filename)
        let deeds = FileTimeline(server: server)
        await deeds.open(file.id)
        if let old = deeds.deeds.last?.versions.first { await deeds.restore(old) }
        servers.open(AppLink(.timeline, item: file.id, server: servers.all[0].id).url)
        for dark in [false, true] {
            try await draw(FileTimelineView().environment(servers), "timeline\(dark ? "-dark" : "")", .init(width: 520, height: 420), dark: dark)
        }
    }

    private func windows(_ servers: Servers, _ name: String) async throws {
        try await draw(AccountView().environment(servers), "\(name)-account")
        try await draw(StatusView().environment(servers), "\(name)-status", .init(width: 460, height: 560))
        servers.showHistory(of: nil, on: servers.all.first { $0.state == .connected }?.id)
        try await draw(HistoryView().environment(servers), "\(name)-history", .init(width: 500, height: 560), dark: true)
        try await draw(HistoryView().environment(servers), "\(name)-history-wide", .init(width: 1000, height: 680), dark: true)
        try await draw(menu(servers), "\(name)-menu")
    }

    private var folder: URL { URL(filePath: ProcessInfo.processInfo.environment["FILGRUVAN_PICTURES"]!) }

    private func draw(_ view: some View, _ name: String, _ size: CGSize? = nil, dark: Bool = false) async throws {
        let view = NSHostingView(rootView: view)
        let window = NSWindow(contentRect: .init(origin: .zero, size: size ?? view.fittingSize), styleMask: [.titled], backing: .buffered, defer: false)
        window.isReleasedWhenClosed = false // ARC does that.
        window.appearance = NSAppearance(named: dark ? .darkAqua : .aqua)
        window.contentView = view
        window.orderBack(nil)
        try await Task.sleep(for: .seconds(1))
        if size == nil { window.setContentSize(view.fittingSize) }
        try await Task.sleep(for: .seconds(0.3))
        try save(view, name)
        window.close()
    }

    private func save(_ view: NSView, _ name: String) throws {
        let image = try #require(view.bitmapImageRepForCachingDisplay(in: view.bounds))
        view.cacheDisplay(in: view.bounds, to: image)
        try image.representation(using: .png, properties: [:])?.write(to: folder.appending(path: name + ".png"))
    }

    /// Opens the menu for a moment, as only an open one is drawn.
    private func draw(_ menu: NSMenu, _ name: String) async throws {
        let shared = Handed(menu)
        let timer = Timer(timeInterval: 0.5, repeats: false) { _ in
            MainActor.assumeIsolated {
                for (index, window) in NSApp.windows.filter({ $0.isVisible && $0.className.contains("Menu") }).enumerated() {
                    if let view = window.contentView { try? save(view, "\(name)-\(index)") }
                }
                shared.value.cancelTracking()
            }
        }
        RunLoop.main.add(timer, forMode: .common)
        menu.popUp(positioning: nil, at: .init(x: 100, y: 600), in: nil)
    }
}

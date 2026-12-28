import FileProvider
import Observation
import OSLog

/// Everyone this Mac is signed in as, on one server or several.
@MainActor @Observable
final class Servers {
    /// Sorted by name. One that ended its session stays until someone signs in
    /// again or dismisses it.
    private(set) var all: [Sync] = []
    /// Why the accounts can't be read, if they can't. They are not gone.
    private(set) var problem: String?
    /// What the history window should show: an item, or everything, of one
    /// server or whichever comes first. The number tells one wish from the
    /// next, even for the same item.
    private(set) var past: (server: String?, item: String?, turn: Int)?
    /// The folder that the sharing window is about.
    private(set) var toShare: (server: String?, item: String, turn: Int)?
    /// What someone wants to put a label on.
    private(set) var toLabel: (server: String?, item: String, turn: Int)?
    /// The file that the timeline window is about.
    private(set) var toFollow: (server: String?, item: String, turn: Int)?
    /// A window that a notification asked for.
    private(set) var toOpen: (window: String, turn: Int)?
    /// Where to sign in, until the account window takes it.
    private(set) var toSignIn: String?
    /// The servers that this person's other devices know.
    let elsewhere: Elsewhere
    private let finder: any Finder
    private let store: any AccountStore
    private let notifier: (any Notifier)?
    private let settings: UserDefaults
    private let conflicts: Conflicts
    private static let log = Logger(subsystem: "com.twarge.filgruvan", category: "servers")

    /// Without a `notifier`, nothing is told.
    init(
        finder: any Finder = SystemFinder(), store: any AccountStore = Keychain(), notifier: (any Notifier)? = nil,
        settings: UserDefaults = .standard, conflicts: Conflicts = Conflicts(), elsewhere: Elsewhere = Elsewhere(nil)
    ) {
        (self.finder, self.store) = (finder, store)
        (self.notifier, self.settings, self.conflicts, self.elsewhere) = (notifier, settings, conflicts, elsewhere)
        load()
        Task { [weak self] in
            for await _ in NotificationCenter.default.notifications(named: .fileProviderDomainDidChange).map({ _ in () }) {
                self?.each { await $0.placesChanged() }
            }
        }
        Task { [weak self] in
            for await _ in NotificationCenter.default.notifications(named: .fileProviderPendingSetDidChange).map({ _ in () }) {
                self?.each { await $0.lookAtPending() }
            }
        }
        #if DEBUG
        // For tests that can't click through a browser.
        if let text = ProcessInfo.processInfo.environment["FILGRUVAN_ACCOUNT"], store is Keychain,
            let account = try? JSONDecoder().decode(Account.self, from: Data(text.utf8))
        {
            Task {
                do { try await use(account) } catch { Self.log.error("Not signed in: \(error)") }
            }
        }
        #endif
    }

    /// Those that this Mac is signed in to, and that aren't turned off.
    var active: [Sync] { all.filter { ![.ended, .off].contains($0.state) } }

    /// Each at its own pace: none waits for another.
    private func each(_ work: @escaping @MainActor (Sync) async -> Void) {
        for sync in all { Task { await work(sync) } }
    }

    private func load() {
        do {
            let known = Set(all.map(\.id))
            let new = try store.all().filter { !known.contains($0.id) }.map(sync)
            problem = nil
            insert(new)
            new.forEach { $0.start() }
            for sync in new { elsewhere.add(sync.account, isNew: false) }
        } catch {
            Self.log.error("The accounts couldn't be read: \(error)")
            problem = "The keychain can’t be read"
            Task { [weak self] in
                try? await Task.sleep(for: .seconds(10))
                if let self, self.problem != nil { self.load() }
            }
        }
    }

    private func sync(_ account: Account) -> Sync {
        let sync = Sync(account, finder: finder, store: store, notifier: notifier, settings: settings, conflicts: conflicts)
        sync.takeName = { [weak self, weak sync] in
            if let self, let sync { try await self.name(sync, as: $0) }
        }
        return sync
    }

    /// While the app is out of sight on an iPhone. It isn't signed out.
    func pause() { each { await $0.stop() } }

    func resume() {
        // Also those that are off, which look whether they are still signed in.
        for sync in all where sync.state != .ended { sync.start() }
    }

    private func insert(_ new: [Sync]) {
        all = (all + new).sorted {
            let order = $0.account.name.localizedStandardCompare($1.account.name)
            return order == .orderedSame ? $0.id < $1.id : order == .orderedAscending
        }
    }

    // MARK: Signing in and out

    /// Takes a new session into use, and says whether the account is new here
    /// as well. The same person on the same server goes on where they were.
    /// Anyone else, also on the same server, gets a place beside the others.
    @discardableResult
    func use(_ new: Account) async throws -> Bool {
        do {
            // One that can't be read now must not be taken for a new one.
            if problem != nil {
                _ = try store.all()
                load()
            }
            if let known = all.first(where: { $0.account.isSame(as: new) }) {
                let wasGone = known.state == .ended
                try await known.renew(new)
                elsewhere.add(new, isNew: true)
                return wasGone
            }
            // Better now than to rename the place a moment later. If it doesn't
            // answer, that is what happens.
            var new = new
            new.given = try? await within(5) { [new] in try await new.server.driveName() }
            let places = try await finder.places()
            // What the server ended and nothing is left of makes way for the
            // same person, who would look like someone else beside it.
            let old = all.filter { $0.isGone && $0.account.seemsSame(as: new) }.map(\.id)
            let account = new.settled(among: all.filter { !old.contains($0.id) }.map(\.account), places)
            let sync = sync(account)
            try await sync.begin()
            all.removeAll { old.contains($0.id) }
            insert([sync])
            elsewhere.add(account, isNew: true)
            return true
        } catch {
            // Nobody has this session's token now.
            Task { try? await new.server.call("POST", "/auth/logout") }
            throw error
        }
    }

    func signOut(_ sync: Sync, mayLose: Bool = false) async throws {
        try await sync.signOut(mayLose: mayLose)
        all.removeAll { $0 === sync }
    }

    // MARK: Names in Finder

    /// Administrators say what the server's drive is called, for everyone.
    private func name(_ sync: Sync, as given: String) async throws {
        let others = all.filter { $0 !== sync }
        let places = try await finder.places().filter { $0.id != sync.id }
        let name = sync.account.name(
            as: given, besides: others.map(\.account.name) + places.map(\.name), sharing: others.contains { $0.account.origin == sync.account.origin })
        try await sync.rename(name, as: given)
        insert([])
    }

    /// Those already here join the list too.
    func shareAddresses(_ isOn: Bool) {
        elsewhere.isOn = isOn
        for sync in all { elsewhere.add(sync.account, isNew: false) }
    }

    // MARK: All together

    var words: String {
        if let problem { return problem }
        if all.count < 2 { return all.first?.words ?? Sync.State.signedOut.words }
        let odd = all.filter(\.needsAttention)
        return (odd.isEmpty ? all : odd).map { "\($0.account.name): \($0.words)" }.joined(separator: ", ")
    }

    /// One that is turned off only counts if there is no other.
    var status: DriveStatus {
        guard problem == nil else { return .problem }
        let on = all.filter { $0.state != .off }
        return DriveStatus(of: (on.isEmpty ? all : on).map(\.status))
    }

    // MARK: What the windows show

    /// The one whose past to show. None if that isn't signed in here.
    var shown: Sync? {
        guard let server = past?.server else { return active.first }
        return active.first { $0.id == server }
    }

    func showHistory(of item: String?, on server: String?) { past = (server, item, (past?.turn ?? 0) + 1) }

    /// Someone clicked on it, maybe long after.
    func answer(_ notice: Notice, putBack: Bool = false) async {
        guard let sync = all.first(where: { $0.id == notice.server }) else { return open("account") }
        switch notice.kind {
        case .shared, .conflict, .recovered:
            if let item = notice.item, await !sync.showInFinder(item) { await sync.openInFinder() }
        case .stuck: open("status")
        case .ended, .folders: open("account")
        case .deletions:
            if !putBack {
                #if os(macOS)
                guard await DeletionQuestion(files: notice.files ?? 0, server: sync.account.fullName).answer() else { return }
                #else
                return open("account")
                #endif
            }
            await sync.putBack(notice)
        }
    }

    /// The account window does it, as a browser needs a window to belong to.
    func signIn(to sync: Sync) { toSignIn = sync.account.typed }

    func takeSignIn() -> String? {
        defer { toSignIn = nil }
        return toSignIn
    }

    private func open(_ window: String) { toOpen = (window, (toOpen?.turn ?? 0) + 1) }

    /// Where that folder is. None if this Mac isn't signed in there.
    var sharingOn: Sync? { active.first { $0.id == toShare?.server } }
    /// The same for what is to get a label.
    var labellingOn: Sync? { active.first { $0.id == toLabel?.server } }
    /// The same for the file with the timeline.
    var timelineOn: Sync? { active.first { $0.id == toFollow?.server } }

    /// Any program can ask with an `AppLink`, so all this can do is show
    /// something.
    func open(_ url: URL) {
        guard let link = AppLink(url) else { return }
        // For these, Finder's menu always says which server.
        if link.page == .share {
            if let item = link.item { toShare = (link.server, item, (toShare?.turn ?? 0) + 1) }
        } else if link.page == .label {
            if let item = link.item { toLabel = (link.server, item, (toLabel?.turn ?? 0) + 1) }
        } else if link.page == .timeline {
            if let item = link.item { toFollow = (link.server, item, (toFollow?.turn ?? 0) + 1) }
        } else if link.server == nil, let item = link.item, active.count > 1 {
            // It is on the one that knows it.
            Task { showHistory(of: item, on: await owner(of: item)?.id) }
        } else {
            showHistory(of: link.item, on: link.server)
        }
    }

    /// The server that has this item, if one says so soon enough.
    private func owner(of item: String) async -> Sync? {
        let id = await withTaskGroup(of: String?.self) { group in
            for (id, server) in active.map({ ($0.id, $0.account.server) }) {
                group.addTask { (try? await server.call("GET", "/api/items/\(item)", as: Item.self)).map { _ in id } }
            }
            group.addTask {
                try? await Task.sleep(for: .seconds(5))
                return "too late"
            }
            defer { group.cancelAll() }
            var left = active.count
            for await answer in group {
                if let answer { return Optional(answer) }
                left -= 1
                if left == 0 { break }
            }
            return nil
        }
        return active.first { $0.id == id }
    }
}

extension Account {
    /// Who is signed in.
    var login: String { [user.name, user.email].filter { !$0.isEmpty }.joined(separator: ", ") }

    /// The address as someone would type it.
    var typed: String { address.scheme == "https" ? address.absoluteString.replacing("https://", with: "") : address.absoluteString }

    func turned(off: Bool) -> Account {
        var new = self
        new.isOff = off ? true : nil
        return new
    }

    func at(_ place: String?, named title: String?) -> Account {
        var new = self
        (new.place, new.title) = (place, title)
        return new
    }

    /// The same, with a place that is no one else's.
    func settled(among accounts: [Account], _ places: [KnownPlace]) -> Account {
        // A place that the keychain forgot may hold changes that were never
        // sent. The user's ID could be from another server. The place says whose
        // it is, or an older version made it and its name is the address.
        let old = places.first {
            $0.id == user.id && ($0.owner.map { $0 == ownPlace } ?? ($0.name == name)) && !accounts.map(\.id).contains($0.id)
        }
        if let there = old ?? places.first(where: { $0.id == ownPlace }) {
            // It has the name it had, and gets the server's once connected.
            var known = at(there.id, named: there.name)
            known.given = nil
            return known
        }
        return at(ownPlace, named: ownName(
            besides: accounts.map(\.name) + places.map(\.name), sharing: accounts.contains { $0.origin == origin }))
    }
}

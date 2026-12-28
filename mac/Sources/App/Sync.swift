import FileProvider
import Observation
import OSLog
#if os(macOS)
import ServiceManagement
#endif

/// One account and the connection to its server. `Servers` has them all; what
/// happens to one is no matter to the others.
@MainActor @Observable
final class Sync: Identifiable {
    enum State: Equatable {
        case signedOut
        /// The server ended the session.
        case ended
        case connecting
        /// macOS waits for its user to allow a new place in Finder.
        case disabled
        /// Someone turned it off in the app. It is still signed in.
        case off
        case connected
        case offline(String)

        var words: String {
            switch self {
            case .signedOut: "Not signed in"
            case .ended: "Signed out by the server"
            case .connecting: "Connecting…"
            case .disabled: "Turned off in \(Here.files)"
            case .off: "Turned off"
            case .connected: "Up to date"
            case .offline(let why): why
            }
        }

        /// The same, with what is still to be synced in mind.
        func words(with pending: [Pending]) -> String {
            guard self == .connected, !pending.isEmpty else { return words }
            let stuck = pending.count(where: \.isStuck)
            if stuck > 0 { return stuck == 1 ? "1 item isn’t synced" : "\(stuck) items aren’t synced" }
            if pending.count >= Pending.most { return "Syncing many items…" }
            return pending.count == 1 ? "Syncing 1 item…" : "Syncing \(pending.count) items…"
        }

        /// `pending` is nil if it isn't known. That is not the same as nothing.
        func status(with pending: [Pending]?, isAsking: Bool = false, isUp: Bool = false, isDown: Bool = false) -> DriveStatus {
            switch self {
            case .connecting, .offline, .off: .offline
            case .signedOut, .ended, .disabled: .problem
            case .connected:
                if isAsking || pending?.contains(where: \.isStuck) == true {
                    .problem
                } else {
                    isUp || isDown || pending?.isEmpty != true ? .syncing(up: isUp, down: isDown) : .synced
                }
            }
        }
    }

    private(set) var state = State.connecting
    private(set) var account: Account
    /// What the system is moving right now, for all files together.
    private(set) var uploads: Transfer?
    private(set) var downloads: Transfer?
    /// What isn't synced yet, and why if the system can't.
    private(set) var pending: [Pending] = []
    private(set) var pendingProblem: String?
    /// Whether the system has said so since the app is in touch with the server.
    private(set) var isPendingKnown = false
    /// Whether nothing of the account is left on this Mac.
    private(set) var isGone = false
    #if os(macOS)
    let keeping: KeptFolders
    #endif
    /// Whether the server takes this Mac's Desktop and Documents, and has them.
    private(set) var folders: DesktopAndDocuments?
    private(set) var holdsFolders = false
    @ObservationIgnored private var hasAskedForFolders = false
    private var place: any Place
    private let finder: any Finder
    private let store: any AccountStore
    /// While it is being turned on or off, which takes the system a moment.
    private(set) var isTurning = false
    private var listening: Task<Void, Never>?
    private let deletions = Deletions()
    @ObservationIgnored private var news: News!
    private static let log = Logger(subsystem: "com.twarge.filgruvan", category: "sync")

    /// Gives the place the server's name for it. Only `Servers` knows which
    /// other names there are.
    @ObservationIgnored var takeName: ((String) async throws -> Void)?
    /// What the server calls its drive, and when it was asked.
    @ObservationIgnored private var wanted: (name: String?, at: Date)?
    /// A name that the place couldn't get. It is tried again with the next
    /// connection, as macOS may crash over it.
    @ObservationIgnored private var refused: String?
    @ObservationIgnored private var isNaming = false

    nonisolated let id: String

    init(
        _ account: Account, finder: any Finder, store: any AccountStore, notifier: (any Notifier)? = nil, settings: UserDefaults = .standard,
        conflicts: Conflicts = Conflicts()
    ) {
        (self.account, self.finder, self.store) = (account, finder, store)
        let place = finder.place(for: account)
        (id, self.place) = (account.id, place)
        #if os(macOS)
        keeping = KeptFolders(account.id, place.copies, budget: .shared)
        #endif
        news = News(notifier, settings: settings, conflicts: conflicts) { [weak self] in self?.account ?? account }
        if account.isOff == true { state = .off }
    }

    // MARK: Signing in and out

    func start() {
        listening?.cancel()
        listening = Task { if state == .off { await rest() } else { await follow() } }
    }

    /// Returns once nothing more happens by itself.
    func stop() async {
        deletions.stop()
        #if os(macOS)
        keeping.stop()
        #endif
        listening?.cancel()
        await listening?.value
        listening = nil
    }

    /// The first time: without a place in Finder, the account is of no use.
    func begin() async throws {
        try store.save(account)
        do {
            try await place.add()
        } catch {
            try? store.forget(account)
            throw error
        }
        start()
    }

    /// Goes on with a new session of the same person. The files that are on
    /// this Mac stay, and so do any changes still waiting.
    func renew(_ new: Account) async throws {
        // If the server is just ending the old session, that comes first.
        await stop()
        var new = new.at(account.place, named: account.title)
        new.given = account.given
        do {
            try store.save(new)
            if isGone { try await place.add() }
        } catch {
            if isGone { try? store.forget(new) } else if state != .ended { start() }
            throw error
        }
        (account, isGone, state) = (new, false, .connecting)
        start()
    }

    /// macOS renames the place and its folder where they are, with all that is
    /// in them. If that fails, or can't be kept, the old name stays.
    ///
    /// The part of macOS that does this sometimes crashes over it: twice in some
    /// 28 tries on macOS 27.2, once with nothing going on. It serves every such
    /// drive on this Mac, and starts again by itself within a second. The folder
    /// may have the new name then, but not the place. Asking again puts that right.
    func rename(_ name: String, as given: String) async throws {
        guard state != .ended else { return }
        if name == account.name, account.title != nil {
            var new = account
            new.given = given
            try store.save(new)
            return account = new
        }
        // Their paths would change with the name, and macOS may crash over it.
        if holdsFolders { throw Account.BadName(errorDescription: "This drive holds Desktop and Documents.") }
        let (renamed, takesFolders) = (finder.place(for: account.at(account.place, named: name)), account.takesFolders)
        do {
            do {
                try await renamed.add()
            } catch let error as CocoaError where [.xpcConnectionInterrupted, .xpcConnectionInvalid].contains(error.code) {
                try await Task.sleep(for: .seconds(1))
                try await renamed.add()
            }
        } catch CocoaError.fileWriteFileExists {
            throw Account.BadName(errorDescription: "Another folder on this Mac already has that name.")
        }
        // The server may have ended the session meanwhile, or someone renewed it.
        guard state != .ended else { return }
        var new = account.at(account.place, named: name)
        new.given = given
        do {
            try store.save(new)
        } catch {
            try? await place.add()
            throw error
        }
        (account, place) = (new, finder.place(for: new))
        // The same the other way round.
        if new.takesFolders != takesFolders { try? await place.add() }
    }

    func signOut(mayLose: Bool = false) async throws {
        guard !isGone else {
            #if os(macOS)
            // Nobody comes back for these.
            keeping.forget()
            #endif
            return
        }
        await stop()
        do {
            #if os(macOS)
            // Desktop and Documents have to have somewhere else to be.
            if try await finder.places().contains(where: { $0.id == id && $0.holdsFolders }) { try await place.giveFoldersBack() }
            #endif
            // One that is off may still have something to send.
            if state == .off { try store.save(account.turned(off: false)) }
            // First the files: once signed out, nothing more could be sent.
            try await removeFiles(mayLose: mayLose)
            try store.forget(account)
        } catch {
            // Still signed in, then, and the place comes back if it is gone.
            if state == .off { try? store.save(account) }
            if state != .ended { start() }
            throw error
        }
        news.forget()
        clear(isOver: false)
        // Without a connection, the session ends when it expires, or when
        // someone ends it on the web.
        let server = account.server
        Task { try? await server.call("POST", "/auth/logout") }
    }

    // MARK: Turning it off and on

    /// Whether the server is left alone, for now or for good.
    private var isResting: Bool { [.off, .ended].contains(state) }

    /// Stops syncing, and stays signed in. What is in the place stays.
    func turnOff() async throws {
        guard !isResting, !isTurning else { return }
        isTurning = true
        defer { isTurning = false }
        await stop()
        guard state != .ended else { return }
        // Nothing begins any more from here on. A new name wakes the place.
        state = .off
        while isNaming { try? await Task.sleep(for: .milliseconds(100)) }
        let off = account.turned(off: true)
        do {
            try store.save(off)
            try await place.rest()
        } catch {
            try? store.save(account)
            state = .connecting
            start()
            throw error
        }
        account = off
        news.look(at: 0) { 0 }
        (uploads, downloads, pending, pendingProblem) = (nil, nil, [], nil)
        start()
    }

    func turnOn() async throws {
        guard state == .off, !isTurning else { return }
        isTurning = true
        defer { isTurning = false }
        await stop()
        // The server may have ended the session meanwhile.
        guard state == .off else { return }
        let on = account.turned(off: false)
        do {
            try store.save(on)
            try await place.add()
        } catch {
            try? store.save(account)
            start()
            throw error
        }
        (account, state) = (on, .connecting)
        start()
    }

    /// While it is off. All that matters then is whether someone signed this
    /// device out from elsewhere, as its copies of the files have to go.
    private func rest() async {
        #if os(macOS)
        await lookForFolders()
        #endif
        while !Task.isCancelled {
            do {
                let server = account.server
                _ = try await server.call("GET", "/api/me")
            } catch where Problem.isSignedOut(error) {
                return await end()
            } catch {}
            try? await Task.sleep(for: .seconds(3600))
        }
    }

    /// Takes the account's files off this Mac. Changes that never reached the
    /// server are kept, in a folder that is then shown.
    @discardableResult
    private func removeFiles(mayLose: Bool) async throws -> Bool {
        guard let kept = try await place.remove(mayLose: mayLose) else { return false }
        Here.reveal(kept)
        return true
    }

    // MARK: Following the server

    private func follow() async {
        do {
            // Also brings a place back that was removed behind the app's back.
            try await place.add()
        } catch {
            Self.log.error("The place in Finder couldn't be made: \(error)")
        }
        uploads = place.progress(.uploading).map(Transfer.init)
        downloads = place.progress(.downloading).map(Transfer.init)
        var wait = 1
        state = .connecting
        hasAskedForFolders = false
        #if os(macOS)
        await lookForFolders()
        #endif
        while !Task.isCancelled {
            let started = Date.now
            do {
                try await account.server.listen { [weak self] in await self?.heard() }
            } catch where Problem.isSignedOut(error) {
                return await end()
            } catch {
                if Task.isCancelled { return }
                if started.timeIntervalSinceNow < -60 { wait = 1 }
                state = .offline(error is URLError ? "The server can’t be reached" : error.localizedDescription)
                try? await Task.sleep(for: .seconds(wait))
                wait = min(wait * 2, 60)
            }
        }
    }

    /// Connected, or something changed: have the system ask what.
    private func heard() async {
        let isEnabled = await isEnabled()
        // Removing a place is a change to it, too.
        guard !isResting else { return }
        guard isEnabled else { return state = .disabled }
        if state != .connected {
            (state, isPendingKnown, wanted, refused) = (.connected, false, nil, nil)
            // What waited for the server can be tried again at once.
            await place.retry()
            #if os(macOS)
            // Only so that macOS asks now whether Filer may use the local
            // network, if it has to. Without it, files come from the server.
            let server = account.server
            Task { if let cache = try? await server.nearby() { _ = await Neighbours.shared.answers(cache) } }
            #endif
        }
        do {
            try await place.refresh()
        } catch {
            Self.log.error("The system wasn't told of a change: \(error)")
        }
        deletions.look(account.server, named: account.fullName) { [news, id] in
            await news!.tell(.deletions($0, since: $1, until: $2, on: id))
        }
        #if os(macOS)
        keeping.lookSoon(account.server)
        #endif
        await askForName()
        await lookAtPending()
        await news.lookForShares()
        #if os(macOS)
        await lookAtFolders()
        #endif
    }

    // MARK: The drive's name

    /// With each connection, and now and then while there are changes.
    private func askForName() async {
        if let wanted, wanted.at.timeIntervalSinceNow > -600 { return }
        do { wanted = (try await account.server.driveName(), .now) } catch { Self.log.info("The server didn't say its drive's name: \(error)") }
    }

    /// Takes the server's name when nothing is on its way, as macOS breaks off
    /// a download over it. What waits here stays.
    private func followName() async {
        guard let name = wanted?.name, name != account.given, name != refused, !isNaming, state == .connected, !holdsFolders,
            uploads?.fraction == nil, downloads?.fraction == nil
        else { return }
        isNaming = true
        defer { isNaming = false }
        do {
            try await takeName?(name)
        } catch {
            refused = name
            Self.log.error("The drive couldn't get the server's name: \(error)")
        }
    }

    #if os(macOS)
    // MARK: Desktop and Documents

    /// Asks once per start whether the server takes them, and always whether
    /// it has them, as that can change in macOS too.
    private func lookAtFolders() async {
        if !hasAskedForFolders, let found = try? await DesktopAndDocuments.ask(account.server) {
            (folders, hasAskedForFolders) = (found, true)
        }
        await lookForFolders()
        guard state == .connected, let folders else { return }
        // If it has them, macOS has to go on thinking that it may.
        let takes = folders.offer != .off || holdsFolders
        if takes != account.takesFolders {
            do { try await letFolders(takes) } catch { Self.log.error("macOS wasn't told of Desktop and Documents: \(error)") }
        }
        // Only one place can have them.
        let isTaken = (try? await finder.places())?.contains(where: \.holdsFolders) ?? true
        if folders.offer == .suggest, !isTaken { await news.suggestFolders() }
    }

    private func lookForFolders() async {
        guard let places = try? await finder.places() else { return }
        holdsFolders = places.first { $0.id == id }?.holdsFolders ?? false
    }

    private func letFolders(_ takes: Bool) async throws {
        var new = account
        new.takesFolders = takes
        let place = finder.place(for: new)
        try await place.add()
        guard state != .ended else { return }
        account.takesFolders = takes
        self.place = finder.place(for: account)
        // It may have got another name meanwhile, which this took back.
        if account.name != new.name { try await self.place.add() }
    }

    /// Only ever after someone asked for it. macOS then asks them as well.
    func keepFolders(_ isOn: Bool) async throws {
        do {
            if isOn {
                guard let folders, folders.offer != .off else { return }
                if account.takesFolders != true { try await letFolders(true) }
                try await place.takeFolders(into: folders.folder)
            } else {
                try await place.giveFoldersBack()
            }
        } catch CocoaError.userCancelled {
            // They thought better of it.
        } catch {
            await lookForFolders()
            throw error
        }
        await lookForFolders()
    }
    #endif

    /// Whether the user lets the system show these files.
    private func isEnabled() async -> Bool {
        let places = (try? await finder.places()) ?? []
        return places.first { $0.id == id }?.isEnabled ?? false
    }

    /// Looks again when the system says that a place was turned on or off.
    func placesChanged() async {
        if [.disabled, .connected].contains(state) { await heard() }
    }

    /// Someone signed this Mac out from elsewhere, perhaps because it is
    /// lost. Its copies of the files go with the session.
    private func end() async {
        state = .ended
        deletions.stop()
        #if os(macOS)
        keeping.stop()
        #endif
        news.forget()
        var isKept = false
        do {
            #if os(macOS)
            if holdsFolders { try? await place.giveFoldersBack() }
            #endif
            // The files have to go, even if some of them can't be kept.
            isKept = try await removeFiles(mayLose: true)
            try store.forget(account)
            clear(isOver: true)
        } catch {
            // The account stays, so that this is tried again next time.
            Self.log.error("The files couldn't be removed: \(error)")
        }
        await news.tell(.ended(id, isKept: isKept))
    }

    private func clear(isOver: Bool) {
        (state, isGone) = (.ended, true)
        (uploads, downloads, pending, pendingProblem) = (nil, nil, [], nil)
        #if os(macOS)
        keeping.forget(isOver: isOver)
        #endif
        (folders, holdsFolders) = (nil, false)
    }

    // MARK: What is still to be synced

    /// Whether someone has to choose which folders stay here.
    private var isAsking: Bool {
        #if os(macOS)
        keeping.isAsking
        #else
        // They are for Macs only.
        false
        #endif
    }

    var words: String {
        guard state == .connected, pending.isEmpty else { return state.words(with: pending) }
        if isAsking { return "Choose what to keep on this Mac" }
        return switch status {
        case .syncing(up: false, down: false): "Checking…"
        case .syncing(up: true, down: false): "Uploading…"
        case .syncing(up: false, down: true): "Downloading…"
        case .syncing: "Syncing…"
        case .offline, .synced, .problem: state.words
        }
    }

    /// The same, unless all is as it should be.
    var oddWords: String? { state == .connected && status == .synced ? nil : words }

    /// Whether to warn. Of a server that is out of reach as well, though it
    /// may come back by itself.
    var needsAttention: Bool {
        switch state {
        case .signedOut, .ended, .disabled, .offline: true
        case .connecting, .off: false
        case .connected: isAsking || pending.contains(where: \.isStuck)
        }
    }

    var status: DriveStatus {
        state.status(with: isPendingKnown ? pending : nil, isAsking: isAsking, isUp: uploads?.fraction != nil, isDown: downloads?.fraction != nil)
    }

    func lookAtPending() async {
        guard ![.disabled, .off, .ended].contains(state) else { return (pending, pendingProblem) = ([], nil) }
        do {
            let found = try await place.pending()
            // Signed out or turned off while the system was looking.
            guard !isResting else { return }
            if found != pending { pending = found }
            (pendingProblem, isPendingKnown) = (nil, true)
            news.look(at: pending.count(where: \.isStuck)) { [weak self] in self?.pending.count(where: \.isStuck) ?? 0 }
            await news.lookForConflicts()
            await followName()
        } catch {
            guard !isResting else { return }
            (pendingProblem, isPendingKnown) = (error.localizedDescription, false)
        }
    }

    /// Has the system try everything again, and the app the server.
    func tryAgain() async {
        if case .offline = state { start() } else { await place.retry() }
        await lookAtPending()
    }

    /// What isn't as it should be, asked anew. None if all is well.
    func check() async -> String? {
        guard !isResting else { return state.words }
        guard await isEnabled() else { return State.disabled.words }
        do {
            let server = account.server
            _ = try await within(10) { try await server.call("GET", "/api/me") }
        } catch where Problem.isSignedOut(error) {
            return State.ended.words
        } catch {
            return "The server can’t be reached"
        }
        let place = place
        guard let found = try? await within(5, { try await place.pending() }) else { return "It isn’t known what is still to be synced" }
        if !found.isEmpty { return State.connected.words(with: found) }
        // That list can leave out what the server hasn't heard of at all.
        return await place.isAllSent(within: 5) ? nil : "Still syncing…"
    }

    // MARK: Showing

    /// False if the system doesn't know it, at least not yet.
    @discardableResult
    func showInFinder(_ id: String) async -> Bool {
        guard let url = await place.url(of: .init(id)) else { return false }
        Here.reveal(url)
        return true
    }

    /// Opens it, though maybe the system has never heard of it.
    func open(_ found: Found) async throws {
        guard await isEnabled() else { throw Refusal(words: "\(account.name) is turned off in \(Here.files).") }
        guard let url = await place.url(of: .init(found.item.id)) else {
            // The web knows it in any case.
            return Here.open(web: account.server.url("/open/\(found.item.id)"))
        }
        if found.item.kind == .link || !Here.isSafe(found.item) { Here.reveal(url) } else { Here.open(url) }
    }

    // MARK: Many deleted files

    /// Puts back what was deleted in that time. If it can't be now, that is
    /// said, with another chance.
    func putBack(_ notice: Notice) async {
        guard let since = notice.since, let until = notice.until else { return }
        do {
            try await account.server.undoDeletions(since: since, until: until)
        } catch {
            Self.log.error("The files couldn't be put back: \(error)")
            await news.tell(.stillDeleted(notice))
        }
    }

    func openInFinder() async {
        #if os(iOS)
        // Inside a place that is turned off, there is only an error to see.
        if state == .disabled { return Here.openFiles() }
        #endif
        guard let url = await place.url(of: .rootContainer) else { return }
        Here.open(url)
    }
}

#if os(macOS)
/// Without the app running, nobody tells the system about changes made
/// elsewhere, so it is best opened at login.
@MainActor @Observable
final class LoginItem {
    private(set) var isOn = SMAppService.mainApp.status == .enabled
    private(set) var problem: String?

    func set(_ on: Bool) {
        do {
            if on { try SMAppService.mainApp.register() } else { try SMAppService.mainApp.unregister() }
            problem = nil
        } catch {
            problem = error.localizedDescription
        }
        let status = SMAppService.mainApp.status
        isOn = status == .enabled
        if on, status == .requiresApproval { problem = "Allow Filer in System Settings › General › Login Items." }
    }
}
#endif

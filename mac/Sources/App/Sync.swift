import AppKit
import FileProvider
import Observation
import OSLog
import ServiceManagement

/// The account and the connection to its server.
@MainActor @Observable
final class Sync {
    enum State: Equatable {
        case signedOut
        /// The server ended the session.
        case ended
        case connecting
        /// macOS waits for its user to allow a new place in Finder.
        case disabled
        case connected
        case offline(String)

        var words: String {
            switch self {
            case .signedOut: "Not signed in"
            case .ended: "Signed out by the server"
            case .connecting: "Connecting…"
            case .disabled: "Turned off in Finder"
            case .connected: "Up to date"
            case .offline(let why): why
            }
        }

        var symbol: String {
            switch self {
            case .signedOut, .ended, .disabled, .offline: "externaldrive.badge.exclamationmark"
            case .connecting, .connected: "externaldrive"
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
    }

    private(set) var state = State.signedOut
    private(set) var account: Account?
    /// What the system is moving right now, for all files together.
    private(set) var uploads: Transfer?
    private(set) var downloads: Transfer?
    /// What isn't synced yet, and why if the system can't.
    private(set) var pending: [Pending] = []
    private(set) var pendingProblem: String?
    /// What the history window should show: an item, or everything. The number
    /// tells one wish from the next, even for the same item.
    private(set) var past: (id: String?, turn: Int)?
    private var listening: Task<Void, Never>?
    private var manager: NSFileProviderManager?
    private static let log = Logger(subsystem: "com.twarge.filgruvan", category: "sync")

    init() {
        Task { await watchDomains() }
        Task { await watchPending() }
        #if DEBUG
        // For tests that can't click through a browser.
        if let text = ProcessInfo.processInfo.environment["FILGRUVAN_ACCOUNT"],
            let account = try? JSONDecoder().decode(Account.self, from: Data(text.utf8))
        {
            Task {
                do { try await use(account) } catch { Self.log.error("Not signed in: \(error)") }
            }
            return
        }
        #endif
        guard let account = Account.load() else { return }
        self.account = account
        listening = Task { await follow(account) }
    }

    // MARK: Signing in and out

    /// Takes a new session into use. Signing in again as the same person
    /// keeps the files that are on this Mac, and any changes still waiting.
    func use(_ new: Account) async throws {
        listening?.cancel()
        if let old = account, old.user.id != new.user.id { try await removeFiles(of: old) }
        try new.save()
        do {
            try await NSFileProviderManager.add(new.domain)
        } catch {
            Account.forget()
            throw error
        }
        account = new
        listening = Task { await follow(new) }
    }

    func signOut() async throws {
        guard let account else { return }
        // First the files: once signed out, nothing more could be sent.
        try await removeFiles(of: account)
        listening?.cancel()
        // Without a connection, the session ends when it expires, or when
        // someone ends it on the web.
        _ = try? await account.server.call("POST", "/auth/logout")
        Account.forget()
        clear(.signedOut)
    }

    /// Takes the account's files off this Mac. Changes that never reached the
    /// server are kept, in a folder that is then shown.
    private func removeFiles(of account: Account) async throws {
        let kept = try await NSFileProviderManager.remove(account.domain, mode: .preserveDirtyUserData)
        if let kept { NSWorkspace.shared.activateFileViewerSelecting([kept]) }
    }

    // MARK: Following the server

    private func follow(_ account: Account) async {
        guard let manager = NSFileProviderManager(for: account.domain) else { return }
        do {
            // Also brings a place back that was removed behind the app's back.
            try await NSFileProviderManager.add(account.domain)
        } catch {
            Self.log.error("The place in Finder couldn't be made: \(error)")
        }
        self.manager = manager
        uploads = Transfer(manager.globalProgress(for: .uploading))
        downloads = Transfer(manager.globalProgress(for: .downloading))
        var wait = 1
        state = .connecting
        while !Task.isCancelled {
            let started = Date.now
            do {
                try await account.server.listen { [weak self] in await self?.heard() }
            } catch where Problem.isSignedOut(error) {
                return await end(account)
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
        guard let manager else { return }
        guard await isEnabled() else { return state = .disabled }
        if state != .connected {
            state = .connected
            // What waited for the server can be tried again at once.
            await retry(manager)
        }
        do {
            try await manager.signalEnumerator(for: .workingSet)
        } catch {
            Self.log.error("The system wasn't told of a change: \(error)")
        }
        await lookAtPending()
    }

    /// Whether the user lets the system show these files. A new place has to
    /// be turned on once, and can be turned off at any time.
    private func isEnabled() async -> Bool {
        let domains = (try? await NSFileProviderManager.domains()) ?? []
        return domains.first { $0.identifier.rawValue == account?.user.id }?.userEnabled ?? false
    }

    /// Looks again when the system says that a place was turned on or off.
    private func watchDomains() async {
        for await _ in NotificationCenter.default.notifications(named: .fileProviderDomainDidChange).map({ _ in () }) {
            if [.disabled, .connected].contains(state) { await heard() }
        }
    }

    /// Someone signed this Mac out from elsewhere, perhaps because it is
    /// lost. Its copies of the files go with the session.
    private func end(_ account: Account) async {
        do {
            try await removeFiles(of: account)
        } catch {
            Self.log.error("The files couldn't be removed: \(error)")
        }
        Account.forget()
        clear(.ended)
    }

    private func clear(_ state: State) {
        (account, self.state, manager) = (nil, state, nil)
        (uploads, downloads, pending, pendingProblem) = (nil, nil, [], nil)
    }

    // MARK: What is still to be synced

    var words: String { state.words(with: pending) }

    var symbol: String {
        state == .connected && pending.contains(where: \.isStuck) ? State.disabled.symbol : state.symbol
    }

    private func watchPending() async {
        for await _ in NotificationCenter.default.notifications(named: .fileProviderPendingSetDidChange).map({ _ in () }) {
            await lookAtPending()
        }
    }

    func lookAtPending() async {
        guard let manager, state != .disabled else { return (pending, pendingProblem) = ([], nil) }
        do {
            let found = try await Pending.all(of: manager)
            // Signed out while the system was looking.
            guard self.manager === manager else { return }
            if found != pending { pending = found }
            pendingProblem = nil
        } catch {
            guard self.manager === manager else { return }
            pendingProblem = error.localizedDescription
        }
    }

    /// Has the system try everything again, and the app the server.
    func tryAgain() async {
        guard let account, let manager else { return }
        if case .offline = state {
            listening?.cancel()
            listening = Task { await follow(account) }
        } else {
            await retry(manager)
        }
        await lookAtPending()
    }

    private func retry(_ manager: NSFileProviderManager) async {
        for code in [NSFileProviderError.serverUnreachable, .notAuthenticated, .insufficientQuota, .cannotSynchronize] {
            try? await manager.signalErrorResolved(NSFileProviderError(code))
        }
    }

    // MARK: Showing

    /// Finder's menu asks with an address like `filgruvan://history/<id>`.
    /// Any program could, so all it can do is show something.
    func open(_ url: URL) {
        guard url.scheme == "filgruvan", url.host() == "history" else { return }
        let id = url.lastPathComponent
        showHistory(of: id.count == 32 && id.allSatisfy(\.isHexDigit) ? id : nil)
    }

    func showHistory(of id: String?) { past = (id, (past?.turn ?? 0) + 1) }

    func showInFinder(_ id: String) async {
        guard let manager, let url = try? await manager.getUserVisibleURL(for: .init(id)) else { return }
        NSWorkspace.shared.activateFileViewerSelecting([url])
    }

    func openInFinder() async {
        guard let account, let manager = NSFileProviderManager(for: account.domain),
            let url = try? await manager.getUserVisibleURL(for: .rootContainer)
        else { return }
        NSWorkspace.shared.open(url)
    }
}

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
        if on, status == .requiresApproval { problem = "Allow Filgruvan in System Settings › General › Login Items." }
    }
}

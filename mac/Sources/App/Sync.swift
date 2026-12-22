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
    }

    private(set) var state = State.signedOut
    private(set) var account: Account?
    /// What the system is moving right now, for all files together.
    private(set) var uploads: Progress?
    private(set) var downloads: Progress?
    /// What the history window should show: an item, or everything. The number
    /// tells one wish from the next, even for the same item.
    private(set) var past: (id: String?, turn: Int)?
    private var listening: Task<Void, Never>?
    private var manager: NSFileProviderManager?
    private let deletions = Deletions()
    private static let log = Logger(subsystem: "com.twarge.filgruvan", category: "sync")

    init() {
        Task { await watchDomains() }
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
        (self.account, state, uploads, downloads) = (nil, .signedOut, nil, nil)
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
        uploads = manager.globalProgress(for: .uploading)
        downloads = manager.globalProgress(for: .downloading)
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
            for code in [NSFileProviderError.serverUnreachable, .notAuthenticated, .insufficientQuota, .cannotSynchronize] {
                try? await manager.signalErrorResolved(NSFileProviderError(code))
            }
        }
        do {
            try await manager.signalEnumerator(for: .workingSet)
        } catch {
            Self.log.error("The system wasn't told of a change: \(error)")
        }
        if let account { deletions.look(account.server) }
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
        (self.account, state, uploads, downloads) = (nil, .ended, nil, nil)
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

    func openInFinder() async {
        guard let account, let manager = NSFileProviderManager(for: account.domain),
            let url = try? await manager.getUserVisibleURL(for: .rootContainer)
        else { return }
        NSWorkspace.shared.open(url)
    }
}

/// Asks whether someone meant it when a great many files go at once, say
/// because a script went wrong. They are in the trash either way, but one
/// that nobody looks into is no help.
@MainActor
final class Deletions {
    static let many = 500
    /// By the server's clock, as this Mac's may be wrong.
    private var since: Int64?
    private let start = ContinuousClock.now
    private var looking: Task<Void, Never>?

    /// Waits for things to be quiet, to ask once and about all of it.
    func look(_ server: Server) {
        guard looking == nil else { return }
        looking = Task {
            defer { looking = nil }
            do {
                var last = 0
                if since == nil {
                    since = try await server.deletions(since: 1 << 52).now - Int64((ContinuousClock.now - start) / .milliseconds(1))
                }
                let since = since!
                while true {
                    try await Task.sleep(for: .seconds(last == 0 ? 2 : 10))
                    let gone = try await server.deletions(since: since)
                    // What is few stays few: next time counts from here.
                    if gone.files < Self.many {
                        if gone.now - since > 600_000 { self.since = gone.now - 60_000 }
                        return
                    }
                    if gone.files > last { last = gone.files; continue }
                    if ask(gone.files) { try await server.undoDeletions(since: since) }
                    self.since = gone.now
                    return
                }
            } catch {}
        }
    }

    /// True to have them back.
    private func ask(_ files: Int) -> Bool {
        let alert = NSAlert()
        alert.messageText = "Did you mean to delete \(files.formatted()) files?"
        alert.informativeText = "They were deleted from Filgruvan just now, and leave everyone’s Mac. They are kept for a while in the trash on the web."
        alert.addButton(withTitle: "Put Them Back")
        alert.addButton(withTitle: "Delete")
        NSApp.activate()
        return alert.runModal() == .alertFirstButtonReturn
    }
}

extension Server {
    struct Gone: Decodable, Sendable { let files: Int, now: Int64 }

    /// How many files this person has deleted since then.
    func deletions(since: Int64) async throws -> Gone {
        try await call("GET", "/api/deletions", query: ["since": "\(since)"], as: Gone.self)
    }

    func undoDeletions(since: Int64) async throws { try await call("DELETE", "/api/deletions", query: ["since": "\(since)"]) }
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

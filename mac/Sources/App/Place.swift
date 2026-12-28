import FileProvider

/// The places that the system shows in Finder. Behind a protocol, as tests
/// must never touch the real ones.
@MainActor protocol Finder {
    func places() async throws -> [KnownPlace]
    func place(for account: Account) -> any Place
}

struct KnownPlace: Sendable, Equatable {
    let id: String
    let name: String
    /// Whether the user lets the system show it. A new place has to be turned
    /// on once, and can be turned off at any time.
    var isEnabled = true
    /// Whether this Mac's Desktop and Documents are in it.
    var holdsFolders = false
    /// Whose it is: an account's `ownPlace`. None if an older version made it.
    var owner: String?
}

/// One account's place in Finder.
@MainActor protocol Place: Sendable {
    /// Makes the place. If it is there, it only gets the account's name, and
    /// goes on if it was at rest.
    func add() async throws
    /// Has the system leave the extension alone until `add`, and say why. What
    /// is in it stays, and new changes wait.
    func rest() async throws
    /// Takes it off this Mac. Changes that never reached the server are kept,
    /// in the folder that is returned. Throws `Unsent` if some can't be, unless
    /// they may be lost.
    func remove(mayLose: Bool) async throws -> URL?
    #if os(macOS)
    /// Moves this Mac's Desktop and Documents into that folder. macOS asks first.
    func takeFolders(into folder: String) async throws
    func giveFoldersBack() async throws
    #endif
    func progress(_ kind: Progress.FileOperationKind) -> Progress?
    /// Has the system ask what changed on the server.
    func refresh() async throws
    /// Has the system try again what failed.
    func retry() async
    func pending() async throws -> [Pending]
    /// Whether the server has every change. A long upload counts as unsent.
    func isAllSent(within seconds: Double) async -> Bool
    func url(of item: NSFileProviderItemIdentifier) async -> URL?
    /// What of it is on this Mac.
    var copies: any Copies { get }
}

struct SystemFinder: Finder {
    func places() async throws -> [KnownPlace] {
        try await NSFileProviderManager.domains().map {
            #if os(macOS)
            let owner = $0.userInfo?[Account.owner] as? String
            let holdsFolders = !$0.replicatedKnownFolders.isEmpty
            #else
            // iOS keeps nothing with a place but its identifier, which says it too.
            let (owner, holdsFolders): (String?, Bool) = (nil, false)
            #endif
            return KnownPlace(
                id: $0.identifier.rawValue, name: $0.displayName, isEnabled: $0.userEnabled, holdsFolders: holdsFolders, owner: owner)
        }
    }

    func place(for account: Account) -> any Place { SystemPlace(domain: account.domain, takesFolders: account.takesFolders) }
}

private struct SystemPlace: Place {
    let domain: NSFileProviderDomain
    let takesFolders: Bool?
    let manager: NSFileProviderManager?

    init(domain: NSFileProviderDomain, takesFolders: Bool?) {
        (self.domain, self.takesFolders, manager) = (domain, takesFolders, NSFileProviderManager(for: domain))
    }

    func add() async throws {
        #if os(macOS)
        // While it has Desktop and Documents, macOS must never hear that it can't.
        let known = try await NSFileProviderManager.domains().first { $0.identifier == domain.identifier }
        let holds = known?.replicatedKnownFolders.isEmpty == false
        let before = known?.supportedKnownFolders ?? []
        domain.supportedKnownFolders = holds || takesFolders == true ? DesktopAndDocuments.both : takesFolders == nil ? before : []
        #endif
        try await NSFileProviderManager.add(domain)
        #if os(macOS)
        if known?.isDisconnected == true { try await manager?.reconnect() }
        #endif
    }

    #if os(macOS)
    /// Not `isHidden`: on macOS 27.2 such a place sometimes came back by itself.
    func rest() async throws {
        guard let manager else { throw NSFileProviderError(.providerNotFound) }
        try await manager.disconnect(reason: "This server is turned off in Filer.", options: [])
    }

    func remove(mayLose: Bool) async throws -> URL? { try await NSFileProviderManager.remove(domain, mode: .preserveDirtyUserData) }

    func takeFolders(into folder: String) async throws {
        guard let manager else { throw NSFileProviderError(.providerNotFound) }
        try await manager.claimKnownFolders(
            DesktopAndDocuments.locations(in: folder),
            localizedReason: "Keep your Desktop and Documents in sync with Filer and reach them from your other devices and on the web.")
    }

    func giveFoldersBack() async throws {
        guard let manager else { throw NSFileProviderError(.providerNotFound) }
        try await manager.releaseKnownFolders(DesktopAndDocuments.both, localizedReason: "Filer no longer syncs your Desktop and Documents.")
    }
    #else
    /// iOS has nothing for this, so it is up to the extension alone. Without
    /// its place, the Files app would take it for turned off there as well,
    /// and not show it when it comes back.
    func rest() async throws {}

    func remove(mayLose: Bool) async throws -> URL? {
        // Someone may have taken it away already, and all that was in it.
        guard try await NSFileProviderManager.domains().contains(where: { $0.identifier == domain.identifier }) else { return nil }
        var kept: URL?
        if !(await isAllSent(within: 10)) {
            if let root = await url(of: .rootContainer) {
                var known: [URL] = []
                for item in (try? await pending()) ?? [] where item.activity != .downloading && !item.isFolder {
                    if let url = await url(of: .init(item.id)) { known.append(url) }
                }
                kept = try await Rescue(parent: .documentsDirectory).keep(from: root, known: known, mayLose: mayLose)
            } else if !mayLose {
                throw Unsent(names: [])
            }
        }
        try await NSFileProviderManager.remove(domain)
        return kept
    }
    #endif

    func progress(_ kind: Progress.FileOperationKind) -> Progress? { manager?.globalProgress(for: kind) }

    var copies: any Copies { SystemCopies(manager) }

    func refresh() async throws { try await manager?.signalEnumerator(for: .workingSet) }

    func retry() async {
        for code in [NSFileProviderError.serverUnreachable, .notAuthenticated, .insufficientQuota, .cannotSynchronize] {
            try? await manager?.signalErrorResolved(NSFileProviderError(code))
        }
    }

    func pending() async throws -> [Pending] {
        guard let manager else { return [] }
        return try await Pending.all(of: manager)
    }

    func isAllSent(within seconds: Double) async -> Bool {
        guard let manager else { return false }
        let answers = AsyncStream<Bool> { answer in
            manager.waitForChanges(below: .rootContainer) {
                answer.yield($0 == nil)
                answer.finish()
            }
            Task {
                try? await Task.sleep(for: .seconds(seconds))
                answer.yield(false)
                answer.finish()
            }
        }
        for await isSent in answers { return isSent }
        return false
    }

    func url(of item: NSFileProviderItemIdentifier) async -> URL? { try? await manager?.getUserVisibleURL(for: item) }
}

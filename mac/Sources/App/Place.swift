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
    /// Whose it is: an account's `ownPlace`. None if an older version made it.
    var owner: String?
}

/// One account's place in Finder.
@MainActor protocol Place {
    /// Makes the place. If it is there, it only gets the account's name.
    func add() async throws
    /// Takes it off this Mac. Changes that never reached the server are kept,
    /// in the folder that is returned. Throws `Unsent` if some can't be, unless
    /// they may be lost.
    func remove(mayLose: Bool) async throws -> URL?
    func progress(_ kind: Progress.FileOperationKind) -> Progress?
    /// Has the system ask what changed on the server.
    func refresh() async throws
    /// Has the system try again what failed.
    func retry() async
    func pending() async throws -> [Pending]
    func url(of item: NSFileProviderItemIdentifier) async -> URL?
}

struct SystemFinder: Finder {
    func places() async throws -> [KnownPlace] {
        try await NSFileProviderManager.domains().map {
            #if os(macOS)
            let owner = $0.userInfo?[Account.owner] as? String
            #else
            // iOS keeps nothing with a place but its identifier, which says it too.
            let owner: String? = nil
            #endif
            return KnownPlace(id: $0.identifier.rawValue, name: $0.displayName, isEnabled: $0.userEnabled, owner: owner)
        }
    }

    func place(for account: Account) -> any Place { SystemPlace(domain: account.domain) }
}

private struct SystemPlace: Place {
    let domain: NSFileProviderDomain
    let manager: NSFileProviderManager?

    init(domain: NSFileProviderDomain) { (self.domain, manager) = (domain, NSFileProviderManager(for: domain)) }

    func add() async throws { try await NSFileProviderManager.add(domain) }

    #if os(macOS)
    func remove(mayLose: Bool) async throws -> URL? { try await NSFileProviderManager.remove(domain, mode: .preserveDirtyUserData) }
    #else
    func remove(mayLose: Bool) async throws -> URL? {
        // Someone may have taken it away already, and all that was in it.
        guard try await NSFileProviderManager.domains().contains(where: { $0.identifier == domain.identifier }) else { return nil }
        var kept: URL?
        if !(await isAllSent()) {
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

    /// Whether the server has every change. A long upload counts as unsent.
    private func isAllSent() async -> Bool {
        guard let manager else { return false }
        let answers = AsyncStream<Bool> { answer in
            manager.waitForChanges(below: .rootContainer) {
                answer.yield($0 == nil)
                answer.finish()
            }
            Task {
                try? await Task.sleep(for: .seconds(10))
                answer.yield(false)
                answer.finish()
            }
        }
        for await isSent in answers { return isSent }
        return false
    }
    #endif

    func progress(_ kind: Progress.FileOperationKind) -> Progress? { manager?.globalProgress(for: kind) }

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

    func url(of item: NSFileProviderItemIdentifier) async -> URL? { try? await manager?.getUserVisibleURL(for: item) }
}

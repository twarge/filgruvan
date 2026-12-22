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
    /// in the folder that is returned.
    func remove() async throws -> URL?
    func progress(_ kind: Progress.FileOperationKind) -> Progress?
    /// Has the system ask what changed on the server.
    func refresh() async throws
    /// Has the system try again what failed.
    func retry() async
    func pending() async throws -> [Pending]
    func url(of item: NSFileProviderItemIdentifier) async -> URL?
    /// What of it is on this Mac.
    var copies: any Copies { get }
}

struct SystemFinder: Finder {
    func places() async throws -> [KnownPlace] {
        try await NSFileProviderManager.domains().map {
            KnownPlace(id: $0.identifier.rawValue, name: $0.displayName, isEnabled: $0.userEnabled, owner: $0.userInfo?[Account.owner] as? String)
        }
    }

    func place(for account: Account) -> any Place { SystemPlace(domain: account.domain) }
}

private struct SystemPlace: Place {
    let domain: NSFileProviderDomain
    let manager: NSFileProviderManager?

    init(domain: NSFileProviderDomain) { (self.domain, manager) = (domain, NSFileProviderManager(for: domain)) }

    func add() async throws { try await NSFileProviderManager.add(domain) }

    func remove() async throws -> URL? { try await NSFileProviderManager.remove(domain, mode: .preserveDirtyUserData) }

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

    func url(of item: NSFileProviderItemIdentifier) async -> URL? { try? await manager?.getUserVisibleURL(for: item) }
}

import FileProvider
import Observation

/// Something that isn't the same here and on the server yet, and why.
struct Pending: Identifiable, Equatable, Sendable {
    enum Activity: Sendable { case waiting, uploading, downloading }

    let id: String
    let name: String
    let isFolder: Bool
    var activity = Activity.waiting
    var problem: String?
    /// Whether it takes someone to do something, and not only time.
    var isStuck = false
}

extension Pending {
    init(_ item: any NSFileProviderItem) {
        id = item.itemIdentifier.rawValue
        name = item.filename
        isFolder = item.contentType?.conforms(to: .folder) ?? false
        if item.isUploading == true { activity = .uploading } else if item.isDownloading == true { activity = .downloading }
        if let error = (item.uploadingError ?? nil) ?? (item.downloadingError ?? nil) { (problem, isStuck) = Self.explain(error) }
    }

    /// The driver has few words for what went wrong; these are for people.
    static func explain(_ error: any Error) -> (words: String, isStuck: Bool) {
        switch (error as? NSFileProviderError)?.code {
        case .serverUnreachable: ("Waiting for the server.", false)
        case .notAuthenticated: ("Sign in again to sync this.", true)
        case .insufficientQuota: ("There isn’t enough space on the server.", true)
        case .cannotSynchronize: ("The server doesn’t accept this change. You may only be allowed to view this folder.", true)
        case .filenameCollision: ("Something else already has this name.", true)
        default: (error.localizedDescription, true)
        }
    }

    /// Enough to see what is going on. There may be a great many.
    static let most = 500

    /// Asks the system for what it still has to sync.
    @MainActor static func all(of manager: NSFileProviderManager) async throws -> [Pending] {
        try await all(from: manager.enumeratorForPendingItems())
    }

    @MainActor static func all(from enumerator: any NSFileProviderEnumerator) async throws -> [Pending] {
        defer { enumerator.invalidate() }
        var (found, page) = ([Pending](), Optional(NSFileProviderPage(Data())))
        while let next = page, found.count < most {
            let items: [Pending]
            (items, page) = try await withCheckedThrowingContinuation { enumerator.enumerateItems(for: Listener($0), startingAt: next) }
            found += items
        }
        return found
    }

    /// Hears one page. The system calls these one after the other.
    private final class Listener: NSObject, NSFileProviderEnumerationObserver {
        private var items: [Pending] = []
        private var answer: CheckedContinuation<([Pending], NSFileProviderPage?), any Error>?

        init(_ answer: CheckedContinuation<([Pending], NSFileProviderPage?), any Error>) { self.answer = answer }

        func didEnumerate(_ updatedItems: [any NSFileProviderItem]) { items += updatedItems.map(Pending.init) }

        func finishEnumerating(upTo nextPage: NSFileProviderPage?) {
            answer?.resume(returning: (items, nextPage))
            answer = nil
        }

        func finishEnumeratingWithError(_ error: any Error) {
            answer?.resume(throwing: error)
            answer = nil
        }
    }
}

/// Files on the move in one direction, all together.
@MainActor @Observable
final class Transfer {
    /// How far it is, from 0 to 1. None while nothing moves.
    private(set) var fraction: Double?
    private(set) var words = ""
    @ObservationIgnored private var watch: [NSKeyValueObservation] = []

    init(_ progress: Progress) {
        let changed: @Sendable () -> Void = { [weak self] in Task { @MainActor in self?.look(at: progress) } }
        watch = [
            progress.observe(\.completedUnitCount) { _, _ in changed() },
            progress.observe(\.totalUnitCount) { _, _ in changed() },
            progress.observe(\.isFinished) { _, _ in changed() },
        ]
        look(at: progress)
    }

    private func look(at progress: Progress) {
        // With nothing to do, the system's is 1 of 1.
        guard progress.totalUnitCount > 0, !progress.isFinished else { return fraction = nil }
        let style = ByteCountFormatStyle(style: .file)
        fraction = min(max(progress.fractionCompleted, 0), 1)
        words = "\(style.format(progress.completedUnitCount)) of \(style.format(progress.totalUnitCount))"
    }
}

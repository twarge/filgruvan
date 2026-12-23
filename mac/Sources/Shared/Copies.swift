import FileProvider

/// Something whose contents are on this Mac: a file, or a folder that was
/// listed.
struct Copy: Sendable, Equatable {
    let id: String
    let parent: String
    let name: String
    let isFolder: Bool
    /// None if the system doesn't say.
    var size: Int64?
}

/// What is on this Mac of one place in Finder. Behind a protocol, as tests
/// have no such place.
protocol Copies: Sendable {
    func all() async throws -> [Copy]
    /// Has the system fetch a file, or list a folder, when it finds the time.
    func download(_ id: String) async throws
    /// Takes the contents off this Mac, for a folder with all that is in it.
    /// The system stops at the first thing that has to stay.
    func remove(_ id: String) async throws
    /// Has the system ask what changed on the server.
    func refresh() async throws
}

struct SystemCopies: Copies {
    private let manager: Handed<NSFileProviderManager?>

    init(_ manager: NSFileProviderManager?) { self.manager = Handed(manager) }

    private func there() throws -> NSFileProviderManager {
        guard let manager = manager.value else { throw NSFileProviderError(.providerNotFound) }
        return manager
    }

    func download(_ id: String) async throws {
        try await there().requestDownloadForItem(withIdentifier: .init(id), requestedRange: NSRange(location: NSNotFound, length: 0))
    }

    func remove(_ id: String) async throws { try await there().evictItem(identifier: .init(id)) }
    func refresh() async throws { try await there().signalEnumerator(for: .workingSet) }

    func all() async throws -> [Copy] {
        let enumerator = Handed(try there().enumeratorForMaterializedItems())
        defer { enumerator.value.invalidate() }
        var (found, page) = ([Copy](), Optional(NSFileProviderPage(Data())))
        while let next = page {
            let copies: [Copy]
            (copies, page) = try await withCheckedThrowingContinuation {
                enumerator.value.enumerateItems(for: Listener($0), startingAt: next)
            }
            found += copies
        }
        return found
    }

    /// Hears one page. The system calls these one after the other.
    private final class Listener: NSObject, NSFileProviderEnumerationObserver {
        private var copies: [Copy] = []
        private var answer: CheckedContinuation<([Copy], NSFileProviderPage?), any Error>?

        init(_ answer: CheckedContinuation<([Copy], NSFileProviderPage?), any Error>) { self.answer = answer }

        func didEnumerate(_ updatedItems: [any NSFileProviderItem]) {
            copies += updatedItems.map {
                Copy(
                    id: $0.itemIdentifier.rawValue, parent: $0.parentItemIdentifier.rawValue, name: $0.filename,
                    isFolder: $0.contentType?.conforms(to: .folder) ?? false,
                    size: $0.documentSize??.int64Value)
            }
        }

        func finishEnumerating(upTo nextPage: NSFileProviderPage?) {
            answer?.resume(returning: (copies, nextPage))
            answer = nil
        }

        func finishEnumeratingWithError(_ error: any Error) {
            answer?.resume(throwing: error)
            answer = nil
        }
    }
}

/// Completion handlers and observers come from Objective-C without a word on
/// threads. File Provider documents that they can be called from any.
struct Handed<Value>: @unchecked Sendable {
    let value: Value
    init(_ value: Value) { self.value = value }
}

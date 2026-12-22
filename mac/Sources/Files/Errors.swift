import FileProvider

/// The words File Provider has for what went wrong. They decide what Finder
/// shows and when the system tries again, so each has to be the right one.
func providerError(_ error: any Error) -> NSError {
    func provider(_ code: NSFileProviderError.Code) -> NSError {
        NSError(domain: NSFileProviderErrorDomain, code: code.rawValue, userInfo: [NSUnderlyingErrorKey: error as NSError])
    }
    switch error {
    case is CancellationError, URLError.cancelled:
        return NSError(domain: NSCocoaErrorDomain, code: NSUserCancelledError)
    case let problem as Problem:
        switch problem.code {
        case "signed_out": return provider(.notAuthenticated)
        case "not_found": return provider(.noSuchItem)
        case "cursor_expired": return provider(.syncAnchorExpired)
        case "over_quota", "storage_full": return provider(.insufficientQuota)
        case "name_taken":
            guard let item = problem.item else { return provider(.filenameCollision) }
            return NSError.fileProviderErrorForCollision(with: FileItem(item)) as NSError
        // Not allowed, or not possible: trying again changes nothing, but the
        // file stays on the Mac and Finder says that it isn't synced.
        case "forbidden", "invalid": return provider(.cannotSynchronize)
        default: return provider(.serverUnreachable)
        }
    case is Package.Unsuitable:
        let info: [String: Any] = [NSLocalizedDescriptionKey: error.localizedDescription, NSUnderlyingErrorKey: error as NSError]
        return NSError(domain: NSFileProviderErrorDomain, code: NSFileProviderError.cannotSynchronize.rawValue, userInfo: info)
    case is URLError, is DecodingError:
        return provider(.serverUnreachable)
    case let error as NSError where [NSFileProviderErrorDomain, NSCocoaErrorDomain].contains(error.domain):
        return error
    default:
        // Only errors of those two domains may be returned.
        return NSError(
            domain: NSCocoaErrorDomain, code: NSXPCConnectionReplyInvalid, userInfo: [NSUnderlyingErrorKey: error as NSError])
    }
}

/// Completion handlers and observers come from Objective-C without a word on
/// threads. File Provider documents that they can be called from any.
struct Handed<Value>: @unchecked Sendable {
    let value: Value
    init(_ value: Value) { self.value = value }
}

/// Does the work in a task that ends when the system cancels `progress`.
func run<Answer>(
    _ progress: Progress = Progress(totalUnitCount: 1), _ work: @escaping @Sendable (Progress) async throws -> Answer,
    then: @escaping (Result<Answer, NSError>) -> Void
) -> Progress {
    let (then, shared) = (Handed(then), progress)
    let task = Task {
        do {
            let answer = try await work(shared)
            shared.completedUnitCount = shared.totalUnitCount
            then.value(.success(answer))
        } catch {
            then.value(.failure(providerError(error)))
        }
    }
    progress.cancellationHandler = { task.cancel() }
    return progress
}

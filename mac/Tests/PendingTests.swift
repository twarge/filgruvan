import FileProvider
import Foundation
import Testing
import UniformTypeIdentifiers

private final class Stuck: NSObject, NSFileProviderItem {
    let itemIdentifier: NSFileProviderItemIdentifier
    let parentItemIdentifier = NSFileProviderItemIdentifier.rootContainer
    let filename: String
    let contentType: UTType
    let isUploading: Bool
    let uploadingError: (any Error)?
    init(_ name: String, _ type: UTType = .data, uploading: Bool = false, error: (any Error)? = nil) {
        (itemIdentifier, filename, contentType, isUploading, uploadingError) = (.init(name), name, type, uploading, error)
    }
}

/// Hands out two items a page, as the system does for a long list.
private final class Pages: NSObject, NSFileProviderEnumerator {
    let items: [Stuck]
    let error: (any Error)?
    init(_ items: [Stuck], _ error: (any Error)? = nil) { (self.items, self.error) = (items, error) }
    func invalidate() {}
    func enumerateItems(for observer: any NSFileProviderEnumerationObserver, startingAt page: NSFileProviderPage) {
        if let error { return observer.finishEnumeratingWithError(error) }
        let start = Int(page.rawValue.first ?? 0)
        let end = min(start + 2, items.count)
        observer.didEnumerate(Array(items[start..<end]))
        observer.finishEnumerating(upTo: end < items.count ? NSFileProviderPage(Data([UInt8(end)])) : nil)
    }
}

@Suite struct PendingTests {
    @Test func everyPageIsRead() async throws {
        let found = try await Pending.all(from: Pages(["a", "b", "c", "d", "e"].map { Stuck($0) }))
        #expect(found.map(\.name) == ["a", "b", "c", "d", "e"])
        #expect(try await Pending.all(from: Pages([])).isEmpty)
        await #expect(throws: URLError.self) { try await Pending.all(from: Pages([], URLError(.timedOut))) }
    }

    @Test func saysWhatIsWrong() {
        let full = Pending(Stuck("a", .folder, error: NSFileProviderError(.insufficientQuota)))
        #expect(full.isStuck && full.isFolder && full.problem == "There isn’t enough space on the server.")
        // Time alone helps here.
        let away = Pending(Stuck("b", uploading: true, error: NSFileProviderError(.serverUnreachable)))
        #expect(!away.isStuck && away.problem != nil && away.activity == .uploading)
        #expect(Pending(Stuck("c")).problem == nil)
        // What the driver really returns when the server says no.
        let refused = providerError(Problem(status: 403, code: "forbidden", message: "No"))
        #expect(Pending(Stuck("d", error: refused)).isStuck)
    }

    @MainActor @Test func theMenuCountsThem() {
        let (waiting, stuck) = (Pending(Stuck("a")), Pending(Stuck("b", error: NSFileProviderError(.cannotSynchronize))))
        #expect(Sync.State.connected.words(with: []) == "Up to date")
        #expect(Sync.State.connected.words(with: [waiting]) == "Syncing 1 item…")
        #expect(Sync.State.connected.words(with: [waiting, waiting]) == "Syncing 2 items…")
        #expect(Sync.State.connected.words(with: [waiting, stuck]) == "1 item isn’t synced")
        #expect(Sync.State.offline("Away").words(with: [stuck]) == "Away")
    }

    @MainActor @Test func theDriveClaimsNoMoreThanIsKnown() {
        let (waiting, stuck) = (Pending(Stuck("a")), Pending(Stuck("b", error: NSFileProviderError(.cannotSynchronize))))
        let connected = Sync.State.connected
        #expect(connected.status(with: []) == .synced)
        #expect(connected.status(with: nil) == .syncing(up: false, down: false), "nobody has looked yet")
        #expect(connected.status(with: [waiting]) == .syncing(up: false, down: false), "it may go either way")
        #expect(connected.status(with: [waiting], isUp: true) == .syncing(up: true, down: false))
        #expect(connected.status(with: [], isDown: true) == .syncing(up: false, down: true))
        #expect(connected.status(with: [waiting, stuck], isUp: true) == .problem)
        #expect(connected.status(with: [], isAsking: true) == .problem)
        #expect([.connecting, .offline("Away")].map { (state: Sync.State) in state.status(with: [stuck]) } == [.offline, .offline])
        #expect([.signedOut, .ended, .disabled].map { (state: Sync.State) in state.status(with: []) } == [.problem, .problem, .problem])

        // Several accounts.
        let (up, down) = (DriveStatus.syncing(up: true, down: false), DriveStatus.syncing(up: false, down: true))
        #expect(DriveStatus(of: []) == .problem, "not signed in")
        #expect(DriveStatus(of: [.synced, .synced]) == .synced)
        #expect(DriveStatus(of: [.synced, .offline]) == .offline)
        #expect(DriveStatus(of: [up, .offline, down]) == .syncing(up: true, down: true))
        #expect(DriveStatus(of: [up, .synced, .problem]) == .problem)
    }

    @MainActor @Test func aTransferFollowsItsProgress() async throws {
        let progress = Progress(totalUnitCount: 1)
        progress.completedUnitCount = 1
        let transfer = Transfer(progress)
        #expect(transfer.fraction == nil)
        (progress.totalUnitCount, progress.completedUnitCount) = (10_000_000, 2_500_000)
        for _ in 0..<100 where transfer.fraction != 0.25 { try await Task.sleep(for: .milliseconds(10)) }
        #expect(transfer.fraction == 0.25 && transfer.words == "2.5 MB of 10 MB")
        progress.completedUnitCount = 10_000_000
        for _ in 0..<100 where transfer.fraction != nil { try await Task.sleep(for: .milliseconds(10)) }
        #expect(transfer.fraction == nil)
    }
}

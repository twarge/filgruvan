#if os(macOS)
import AppKit
#else
import Foundation
#endif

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

    /// Waits for things to be quiet, to ask once and about all of it. `tell`
    /// asks in a notification, and says whether it could. A window does if not.
    func look(_ server: Server, named name: String, tell: @escaping (_ files: Int, _ since: Int64, _ until: Int64) async -> Bool) {
        guard looking == nil else { return }
        looking = Task {
            // Once stopped, another may be looking already.
            defer { if !Task.isCancelled { looking = nil } }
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
                    if await tell(gone.files, since, gone.now) { return self.since = gone.now }
                    #if os(macOS)
                    let back = await DeletionQuestion(files: gone.files, server: name).answer()
                    // Not answered, then: it is asked again after signing in.
                    try Task.checkCancellation()
                    if back { try await server.undoDeletions(since: since, until: gone.now) }
                    #endif
                    self.since = gone.now
                    return
                }
            } catch {}
        }
    }

    /// Takes the question back, if there is one.
    func stop() {
        looking?.cancel()
        looking = nil
    }
}

#if os(macOS)
/// A window of its own. `runModal` would hold up everything else in the app
/// until someone answers, and with it every other server.
@MainActor
final class DeletionQuestion: NSObject {
    let alert = NSAlert()
    private var answered: CheckedContinuation<Bool, Never>?

    init(files: Int, server: String) {
        super.init()
        alert.messageText = "Did you mean to delete \(files.formatted()) files from \(server)?"
        alert.informativeText = "They leave everyone’s Mac, but are kept for a while in the trash on the web."
        for (title, action) in [("Put Them Back", #selector(putBack)), ("Delete", #selector(delete))] {
            let button = alert.addButton(withTitle: title)
            (button.target, button.action) = (self, action)
        }
    }

    /// True to have them back. False also if the task was cancelled.
    func answer() async -> Bool {
        await withTaskCancellationHandler {
            await withCheckedContinuation {
                answered = $0
                if Task.isCancelled { return finish(false) }
                alert.layout()
                alert.window.isReleasedWhenClosed = false
                alert.window.center()
                NSApp?.activate()
                alert.window.makeKeyAndOrderFront(nil)
            }
        } onCancel: {
            Task { @MainActor in self.finish(false) }
        }
    }

    @objc private func putBack() { finish(true) }
    @objc private func delete() { finish(false) }

    private func finish(_ back: Bool) {
        alert.window.orderOut(nil)
        answered?.resume(returning: back)
        answered = nil
    }
}
#endif

extension Server {
    struct Gone: Decodable, Sendable { let files: Int, now: Int64 }

    /// How many files this person has deleted since then.
    func deletions(since: Int64) async throws -> Gone {
        try await call("GET", "/api/deletions", query: ["since": "\(since)"], as: Gone.self)
    }

    /// Leaves alone what was deleted later. An older server doesn't.
    func undoDeletions(since: Int64, until: Int64) async throws {
        try await call("DELETE", "/api/deletions", query: ["since": "\(since)", "until": "\(until)"])
    }
}

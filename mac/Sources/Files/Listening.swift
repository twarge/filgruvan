import Foundation
import OSLog
import Synchronization

/// Has the system ask what changed on the server, as it doesn't by itself. On a
/// Mac the app does this. But iOS stops the app soon after it is out of sight,
/// and has the extension run for as long as someone looks at its folders.
final class Listening: Sendable {
    private let server: @Sendable () -> Server?
    private let refresh: @Sendable () async throws -> Void
    private let task = Mutex<Task<Void, Never>?>(nil)

    /// `server` is nil while the account is turned off or signed out.
    init(server: @escaping @Sendable () -> Server?, refresh: @escaping @Sendable () async throws -> Void) {
        (self.server, self.refresh) = (server, refresh)
    }

    /// Can be called at any time. It goes on until there is no server to listen
    /// to, and then has to be called again.
    func begin() {
        task.withLock { task in
            guard task == nil else { return }
            task = Task {
                await follow()
                // Whoever stopped it may have begun again already.
                self.task.withLock { if !Task.isCancelled { $0 = nil } }
            }
        }
    }

    func stop() {
        task.withLock { task in
            task?.cancel()
            task = nil
        }
    }

    private func follow() async {
        // However much happens meanwhile, it is told once.
        let (news, heard) = AsyncStream.makeStream(of: Void.self, bufferingPolicy: .bufferingNewest(1))
        async let telling: Void = tell(news)
        while !Task.isCancelled, let server = server() {
            do {
                // Also runs once connected, as there may be news from before.
                try await server.listen {
                    // Turned off meanwhile, so the server is to be left alone.
                    if self.server() == nil { stop() } else { heard.yield() }
                }
            } catch where Problem.isSignedOut(error) {
                break
            } catch {
                // iOS cuts the connection each time it stops the extension. So
                // this doesn't wait longer every time, as the app does: whoever
                // comes back wants to see what is new.
                try? await Task.sleep(for: .seconds(1))
            }
        }
        heard.finish()
        await telling
    }

    /// The first change at once, and then less and less often while there are
    /// more. Each time the system asks, iOS lets the extension run for another
    /// ten seconds. So with less than that between them, a phone in a pocket
    /// would stay awake for as long as someone else copies files.
    private func tell(_ news: AsyncStream<Void>) async {
        let clock = ContinuousClock(), longest = Duration.seconds(15)
        var (next, pause) = (clock.now, Duration.seconds(1))
        for await _ in news {
            try? await clock.sleep(until: next)
            if Task.isCancelled { return }
            // It was quiet for a while, or the extension stood still.
            if clock.now - next > longest { pause = .seconds(1) }
            do {
                try await refresh()
            } catch {
                Logger(subsystem: "com.twarge.filgruvan", category: "files").error("The system wasn't told of a change: \(error)")
            }
            (next, pause) = (clock.now + pause, min(pause * 2, longest))
        }
    }
}

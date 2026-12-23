import Foundation
import Observation
import OSLog

/// What someone keeps downloaded on their Macs, and what of it is on this one.
@MainActor @Observable
final class KeptFolders {
    struct Folder: Identifiable, Equatable {
        let kept: Kept
        /// Whether this Mac goes along with it.
        var isTaken: Bool
        /// How many of its files are here.
        var present: Int
        var id: String { kept.item.id }
        /// What is still to come, going by the number of files.
        var missing: Int64 { kept.files == 0 ? 0 : Int64(Double(kept.bytes) * Double(max(kept.files - present, 0)) / Double(kept.files)) }
    }

    struct Disk: Sendable, Equatable {
        var free: Int64
        var total: Int64
        /// Below this, a Mac isn't filled up without asking.
        var reserve: Int64 { max(total / 10, 20_000_000_000) }

        static func now() -> Disk? {
            let keys: Set<URLResourceKey> = [.volumeAvailableCapacityForImportantUsageKey, .volumeTotalCapacityKey]
            guard let values = try? URL.homeDirectory.resourceValues(forKeys: keys),
                let free = values.volumeAvailableCapacityForImportantUsage, let total = values.volumeTotalCapacity
            else { return nil }
            return Disk(free: free, total: Int64(total))
        }
    }

    private(set) var folders: [Folder] = []
    /// Whether there are folders that don't fit well, and nobody has said yet
    /// what to do.
    private(set) var isAsking = false
    /// Whether this Mac doesn't go along with all of them, or may not. Only then
    /// is there anything to choose here.
    var needsChoice: Bool { isAsking || folders.contains { !$0.isTaken } }
    private(set) var disk: Disk?
    private(set) var problem: String?
    private let place: String
    private let copies: any Copies
    private let here: KeptHere
    private let measure: @Sendable () -> Disk?
    /// Asked of the system since the app was opened.
    private var requested: Set<String> = []
    private var looking: Task<Void, Never>?
    private var again: Task<Void, Never>?
    private var last = ContinuousClock.now - .seconds(3600)
    private static let log = Logger(subsystem: "com.twarge.filgruvan", category: "keeping")

    init(_ place: String, _ copies: any Copies, here: KeptHere = .shared, disk: @escaping @Sendable () -> Disk? = Disk.now) {
        (self.place, self.copies, self.here, measure) = (place, copies, here, disk)
    }

    // MARK: Looking

    /// Something changed on the server. It has to add up sizes to answer, so
    /// it isn't asked each time someone saves a file.
    func lookSoon(_ server: Server, every pause: Duration = .seconds(30)) {
        guard again == nil else { return }
        let wait = pause - (ContinuousClock.now - last)
        again = Task { [weak self] in
            if wait > .zero { try? await Task.sleep(for: wait) }
            guard !Task.isCancelled else { return }
            self?.again = nil
            await self?.look(server)
        }
    }

    /// One look after the other, so that none works with what the last one
    /// is about to change.
    func look(_ server: Server) async {
        let before = looking
        let now = Task {
            await before?.value
            await update(server)
        }
        looking = now
        await now.value
    }

    func stop() {
        again?.cancel()
        looking?.cancel()
        again = nil
    }

    func forget() {
        stop()
        here.forget(place: place)
        (folders, isAsking, problem, requested) = ([], false, nil, [])
    }

    private func update(_ server: Server) async {
        guard !Task.isCancelled else { return }
        last = .now
        do {
            if let kept = try await server.kept() { try await use(kept) }
            problem = nil
        } catch where Task.isCancelled {
        } catch {
            Self.log.error("What is kept downloaded isn't known: \(error)")
            problem = error is URLError ? "The server can’t be reached." : error.localizedDescription
        }
    }

    func use(_ kept: [Kept]) async throws {
        let all = kept.isEmpty ? [] : try await copies.all()
        // Signed out meanwhile, nothing may be decided any more.
        try Task.checkCancellation()
        show(kept, all)
        here.drop(here.taken(in: place).subtracting(kept.map(\.item.id)), in: place)
        decide()
        try await fetch(all)
    }

    private func show(_ kept: [Kept], _ copies: [Copy]) {
        let inside = Dictionary(grouping: copies, by: \.parent)
        let known = Dictionary(copies.map { ($0.id, $0) }) { one, _ in one }
        let taken = here.taken(in: place), others = Set(kept.map(\.item.id))
        let now = kept.map { one in
            var (count, next) = (0, known[one.item.id].map { [$0] } ?? [])
            while let copy = next.popLast() {
                if copy.isFolder {
                    // Another of these counts for itself.
                    next += (inside[copy.id] ?? []).filter { !others.contains($0.id) }
                } else {
                    count += 1
                }
            }
            return Folder(kept: one, isTaken: taken.contains(one.item.id), present: min(count, one.files))
        }
        if folders != now { folders = now }
        disk = measure()
    }

    // MARK: Deciding

    /// Takes on what is new if all of it fits. If not, nothing starts before
    /// someone has chosen.
    private func decide() {
        let declined = here.declined(in: place)
        let new = folders.filter { !$0.isTaken && !declined.contains($0.id) }
        // What was taken on before comes as well.
        let wanted = folders.filter(\.isTaken).reduce(0) { $0 + $1.missing } + new.reduce(0) { $0 + $1.missing }
        let fits = wanted == 0 || disk.map { $0.free - wanted >= $0.reserve } ?? false
        isAsking = !new.isEmpty && !fits
        if fits { take(new.map(\.id)) }
    }

    private func take(_ ids: [String]) {
        here.take(Set(ids), in: place)
        for index in folders.indices where ids.contains(folders[index].id) { folders[index].isTaken = true }
    }

    /// The system finds a folder deep down only when asked for it.
    private func fetch(_ all: [Copy]) async throws {
        if !here.untold(in: place).isEmpty { try await copies.refresh() }
        let present = Set(all.map(\.id))
        for folder in folders where folder.isTaken && !present.contains(folder.id) && !requested.contains(folder.id) {
            try await copies.download(folder.id)
            requested.insert(folder.id)
        }
    }

    /// Someone chose for this Mac. That settles it for all others that were
    /// in question, too: they stay out until switched on.
    func set(_ folder: Folder, _ on: Bool) async {
        if on { take([folder.id]) } else {
            here.decline([folder.id], in: place)
            for index in folders.indices where folders[index].id == folder.id { folders[index].isTaken = false }
            requested.remove(folder.id)
        }
        settle()
        do {
            try await fetch(copies.all())
        } catch {
            problem = error.localizedDescription
        }
    }

    /// Leaves out all that nobody decided on.
    func settle() {
        guard isAsking else { return }
        here.decline(Set(folders.filter { !$0.isTaken }.map(\.id)), in: place)
        isAsking = false
    }

    // MARK: Words

    /// What there would be to download if a folder was switched on fits, if
    /// only just.
    func hasRoom(for folder: Folder) -> Bool { disk.map { $0.free > folder.missing } ?? true }

    /// Whether what is still to come would leave little space.
    var isTight: Bool {
        guard let disk else { return false }
        let missing = folders.filter(\.isTaken).reduce(0) { $0 + $1.missing }
        return missing > 0 && disk.free - missing < disk.reserve
    }
}

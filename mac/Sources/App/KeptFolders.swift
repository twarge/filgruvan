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
        /// How large those are together, as far as the system says.
        var here: Int64 = 0
        var id: String { kept.item.id }
        /// What is still to come. Going by the number of files would say
        /// little: one that is missing can be larger than all others together.
        var missing: Int64 { isTaken && present == kept.files ? 0 : max(kept.bytes - here, 0) }
    }

    /// All Finder accounts on this Mac compete for the same space. Each
    /// decision reserves its pending downloads before yielding the main actor.
    @MainActor final class Budget {
        static let shared = Budget()
        private let accounts = NSHashTable<KeptFolders>.weakObjects()
        func register(_ folders: KeptFolders) { accounts.add(folders) }
        func reserved(besides current: KeptFolders) -> Int64 {
            accounts.allObjects.filter { $0 !== current }.reduce(0) { Self.add($0, $1.pending) }
        }
        static func add(_ a: Int64, _ b: Int64) -> Int64 { a > Int64.max - b ? .max : a + b }
    }
    private let budget: Budget
    private var pending: Int64 { folders.filter(\.isTaken).reduce(0) { Budget.add($0, $1.missing) } }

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
    /// Whether the server lets this person's Macs share what they keep. None
    /// until it said so, or if it is too old for anything else.
    private(set) var isOffered: Bool?
    /// Whether this Mac's user wants it to have its own choice.
    private(set) var wantsApart: Bool
    var isSynced: Bool { isOffered != false && !wantsApart }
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

    init(_ place: String, _ copies: any Copies, here: KeptHere = .shared, budget: Budget = Budget(), disk: @escaping @Sendable () -> Disk? = Disk.now) {
        (self.place, self.copies, self.here, measure) = (place, copies, here, disk)
        self.budget = budget
        wantsApart = here.wantsApart(place)
        budget.register(self)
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

    /// What was chosen for this Mac alone stays if the session ended without
    /// its user's doing.
    func forget(isOver: Bool = false) {
        stop()
        if isOver { here.pause(place: place) } else { here.forget(place: place) }
        (folders, isAsking, problem, requested, isOffered) = ([], false, nil, [], nil)
        wantsApart = here.wantsApart(place)
    }

    /// Whether this Mac shares its choice with the others. Without a connection
    /// it is remembered, and becomes so with the next one.
    func sync(_ isOn: Bool, _ server: Server) async {
        here.want(apart: !isOn, place)
        wantsApart = !isOn
        await look(server)
    }

    /// Makes it so, and returns what is then to be here.
    private func whatIsKept(_ server: Server) async throws -> [Kept]? {
        var server = server
        server.keepsApart = false
        let offered = try await server.syncsKept()
        try Task.checkCancellation()
        isOffered = offered
        let isApart = offered.map { !$0 || wantsApart } ?? here.isApart(place)
        if isApart, !here.isApart(place) {
            let all = try await server.kept() ?? []
            try Task.checkCancellation()
            here.part(from: all, in: place)
        }
        while !isApart, here.isApart(place) {
            let own = here.choices(in: place)
            let all = try await server.share(own)
            try Task.checkCancellation()
            // Finder's menu may have changed them meanwhile.
            if own == here.choices(in: place) { here.join(all, in: place) }
        }
        return isApart ? try await server.kept(by: here.choices(in: place)) : try await server.kept()
    }

    private func update(_ server: Server) async {
        guard !Task.isCancelled else { return }
        last = .now
        do {
            if let kept = try await whatIsKept(server) { try await use(kept) }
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
        // While apart, this is the only one who knows. What is in the trash now
        // may come back.
        if !here.isApart(place) { here.drop(here.taken(in: place).subtracting(kept.map(\.item.id)), in: place) }
        decide()
        try await fetch(all)
    }

    private func show(_ kept: [Kept], _ copies: [Copy]) {
        let inside = Dictionary(grouping: copies, by: \.parent)
        let known = Dictionary(copies.map { ($0.id, $0) }) { one, _ in one }
        let taken = here.taken(in: place), others = Set(kept.map(\.item.id))
        let now = kept.map { one in
            let skip = others.union(one.except)
            var seen = Set<String>()
            var (count, bytes, next) = (0, Int64(0), known[one.item.id].map { [$0] } ?? [])
            while let copy = next.popLast() {
                guard seen.insert(copy.id).inserted else { continue }
                if copy.isFolder {
                    // Another of these counts for itself.
                    next += (inside[copy.id] ?? []).filter { !skip.contains($0.id) }
                } else {
                    count += 1
                    bytes = Budget.add(bytes, max(copy.size ?? 0, 0))
                }
            }
            return Folder(kept: one, isTaken: taken.contains(one.item.id), present: min(count, one.files), here: bytes)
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
        let reserved = Budget.add(pending, budget.reserved(besides: self))
        let wanted = new.reduce(reserved) { Budget.add($0, $1.missing) }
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
        let missing = Budget.add(pending, budget.reserved(besides: self))
        return missing > 0 && disk.free - missing < disk.reserve
    }
}

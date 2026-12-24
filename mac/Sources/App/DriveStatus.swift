/// What the drive in the menu bar tells, of one account or of all.
enum DriveStatus: Equatable, Sendable {
    /// Not in touch with the server, or not yet.
    case offline
    /// Nothing is left to do, as far as anyone knows.
    case synced
    /// It takes someone to look at it.
    case problem
    /// There is something to do. Only what really moves has a direction.
    case syncing(up: Bool, down: Bool)

    /// Several as one. What someone has to do comes first, then what is
    /// going on. Only if all are synced is everything synced.
    init(of all: [DriveStatus]) {
        var (isSyncing, isUp, isDown) = (false, false, false)
        for case .syncing(let up, let down) in all { (isSyncing, isUp, isDown) = (true, isUp || up, isDown || down) }
        self = if all.isEmpty || all.contains(.problem) {
            .problem
        } else if isSyncing {
            .syncing(up: isUp, down: isDown)
        } else {
            all.contains(.offline) ? .offline : .synced
        }
    }
}

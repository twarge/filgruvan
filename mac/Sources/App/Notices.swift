import UserNotifications

/// Something that someone should hear of while no window is open. What they are
/// told can show on a locked screen, so no file is ever named, only a folder
/// that is shared with them.
struct Notice: Equatable, Sendable {
    enum Kind: String, Sendable { case shared, stuck, conflict, recovered, ended, deletions, folders }

    let kind: Kind
    /// The account that it is about.
    let server: String
    /// What to show for it.
    var item: String?
    /// How many files were deleted, and between which times by the server's clock.
    var files: Int?
    var since: Int64?
    var until: Int64?
    let title: String
    let body: String

    /// A new one with the same takes the place of the last.
    /// Of what was recovered one is enough, as all of it is in one place.
    var id: String { [kind.rawValue, server, kind == .recovered ? nil : item].compactMap(\.self).joined(separator: "/") }

    static func shared(_ item: Item, on server: String) -> Notice {
        Notice(
            kind: .shared, server: server, item: item.id, title: "“\(item.name)” is shared with you",
            body: "\(item.owner ?? "Someone") lets you \(item.role == .editor ? "view and change" : "view") what is in this folder. It’s in \(Here.files) now.")
    }

    static func stuck(_ count: Int, on server: String) -> Notice {
        Notice(
            kind: .stuck, server: server, title: count == 1 ? "1 item isn’t synced" : "\(count.formatted()) items aren’t synced",
            body: "The server doesn’t have what changed on \(Here.device). Click to see why.")
    }

    static func conflict(_ copy: String, on server: String) -> Notice {
        Notice(
            kind: .conflict, server: server, item: copy, title: "There are two versions of a file",
            body: "Someone else saved it at the same time. Theirs kept the name, and yours is a copy beside it. Click to see it.")
    }

    /// `copies` are all that wasn't told of yet, one at least.
    static func recovered(_ copies: [Conflicts.Copy]) -> Notice {
        let last = copies.last!, folders = Set(copies.map(\.recovered?.viewed)), one = copies.count == 1
        let title =
            if folders.count == 1, let folder = last.recovered?.viewed {
                "You can only view “\(folder)”"
            } else {
                one ? "A change couldn’t be saved in its folder" : "\(copies.count.formatted()) changes couldn’t be saved in their folders"
            }
        let why = folders == [nil] ? (one ? "The folder is gone, or isn’t shared with you any more. " : "The folders are gone, or aren’t shared with you any more. ") : ""
        return Notice(
            kind: .recovered, server: last.server, item: last.item, title: title,
            body: why + "What you changed is in Recovered, in My Files. Click to see it.")
    }

    static func ended(_ server: String, isKept: Bool) -> Notice {
        Notice(
            kind: .ended, server: server, title: "Signed out by the server",
            body: (isKept ? "Changes that weren’t sent are kept in a folder on \(Here.device). " : "") + "Click to sign in and get your files back.")
    }

    static func deletions(_ files: Int, since: Int64, until: Int64, on server: String) -> Notice {
        Notice(
            kind: .deletions, server: server, files: files, since: since, until: until, title: "Did you mean to delete \(files.formatted()) files?",
            body: "They leave everyone’s Mac, but are kept for a while in the trash on the web.")
    }

    static func folders(_ server: String) -> Notice {
        Notice(
            kind: .folders, server: server, title: "Keep your Desktop and Documents in Filer?",
            body: "Then you also have them on your other devices and on the web. Click to turn it on.")
    }

    static func stillDeleted(_ notice: Notice) -> Notice {
        Notice(
            kind: .deletions, server: notice.server, files: notice.files, since: notice.since, until: notice.until, title: "The files aren’t back yet",
            body: "The server couldn’t be reached. Try again in a while.")
    }
}

/// Tells people. Behind a protocol, as tests should bother nobody.
@MainActor protocol Notifier: AnyObject {
    /// How long a file may be stuck before anyone hears of it.
    var patience: Duration { get }
    /// False if this person doesn't want to hear, or macOS doesn't let us.
    func tell(_ notice: Notice, about name: String) async -> Bool
    func takeBack(_ ids: [String])
}

@MainActor
final class SystemNotifier: NSObject, Notifier, UNUserNotificationCenterDelegate {
    enum Answer: Sendable { case show, putBack }

    let patience = Duration.seconds(300)
    /// Hears what someone chose. It may be long after, and the app may have
    /// been started just for it.
    var answered: (Notice, Answer) -> Void = { _, _ in }
    private let center = UNUserNotificationCenter.current()
    private nonisolated static let putBack = "putBack", off = "noNotices"

    override init() {
        super.init()
        center.delegate = self
        let action = UNNotificationAction(identifier: Self.putBack, title: "Put Them Back")
        center.setNotificationCategories([
            UNNotificationCategory(identifier: Notice.Kind.deletions.rawValue, actions: [action], intentIdentifiers: [])
        ])
    }

    static var isOn: Bool {
        get { !UserDefaults.standard.bool(forKey: off) }
        set { UserDefaults.standard.set(!newValue, forKey: off) }
    }

    /// Whether macOS was told to keep them back, which only its settings change.
    static func isRefused() async -> Bool {
        await UNUserNotificationCenter.current().notificationSettings().authorizationStatus == .denied
    }

    func tell(_ notice: Notice, about name: String) async -> Bool {
        // macOS asks the first time that there is something to say, when it is
        // plain what it is for. Later it answers by itself.
        guard Self.isOn, (try? await center.requestAuthorization(options: [.alert, .sound])) == true else { return false }
        let content = UNMutableNotificationContent()
        (content.title, content.subtitle, content.body) = (notice.title, name, notice.body)
        (content.categoryIdentifier, content.threadIdentifier) = (notice.kind.rawValue, notice.server)
        if notice.kind != .shared { content.sound = .default }
        content.userInfo = notice.userInfo
        return (try? await center.add(UNNotificationRequest(identifier: notice.id, content: content, trigger: nil))) != nil
    }

    func takeBack(_ ids: [String]) { center.removeDeliveredNotifications(withIdentifiers: ids) }

    /// Also while one of our windows is in front.
    nonisolated func userNotificationCenter(
        _ center: UNUserNotificationCenter, willPresent notification: UNNotification
    ) async -> UNNotificationPresentationOptions { [.banner, .list, .sound] }

    nonisolated func userNotificationCenter(_ center: UNUserNotificationCenter, didReceive response: UNNotificationResponse) async {
        let content = response.notification.request.content
        guard let notice = Notice(content.userInfo, title: content.title, body: content.body) else { return }
        let answer = response.actionIdentifier == Self.putBack ? Answer.putBack : .show
        await MainActor.run { answered(notice, answer) }
    }
}

extension Notice {
    var userInfo: [String: Any] {
        var info: [String: Any] = ["kind": kind.rawValue, "server": server]
        (info["item"], info["files"], info["since"], info["until"]) = (item, files, since, until)
        return info
    }

    init?(_ info: [AnyHashable: Any], title: String, body: String) {
        guard let kind = (info["kind"] as? String).flatMap(Kind.init), let server = info["server"] as? String else { return nil }
        self.init(
            kind: kind, server: server, item: info["item"] as? String, files: info["files"] as? Int, since: info["since"] as? Int64,
            until: info["until"] as? Int64, title: title, body: body)
    }
}

/// What is new for one account that nobody may have noticed.
@MainActor
final class News {
    private let account: () -> Account
    private let notifier: (any Notifier)?
    private let settings: UserDefaults
    private let conflicts: Conflicts
    private var waiting: Task<Void, Never>?
    private var hasToldOfStuck = false

    init(_ notifier: (any Notifier)?, settings: UserDefaults, conflicts: Conflicts, account: @escaping () -> Account) {
        (self.notifier, self.settings, self.conflicts, self.account) = (notifier, settings, conflicts, account)
    }

    @discardableResult
    func tell(_ notice: Notice) async -> Bool { await notifier?.tell(notice, about: account().name) ?? false }

    // MARK: Shared folders

    private var key: String { "shares.\(account().id)" }

    /// Folders of others at the top that weren't there the last time. The
    /// first time there is nothing to compare with, and all are old.
    func lookForShares() async {
        guard notifier != nil, let all = try? await account().server.call("GET", "/api/spaces", as: Page.self).items else { return }
        let shares = all.filter { $0.isShare == true && $0.owner != nil }
        let known = settings.stringArray(forKey: key).map(Set.init)
        guard known != Set(shares.map(\.id)) else { return }
        settings.set(shares.map(\.id), forKey: key)
        if let known {
            notifier?.takeBack(known.subtracting(shares.map(\.id)).map { "\(Notice.Kind.shared.rawValue)/\(account().id)/\($0)" })
            for share in shares where !known.contains(share.id) { await tell(.shared(share, on: account().id)) }
        }
    }

    private var suggested: String { "suggested.\(account().id)" }

    /// Says once that the server would take Desktop and Documents.
    func suggestFolders() async {
        guard notifier != nil, !settings.bool(forKey: suggested) else { return }
        settings.set(true, forKey: suggested)
        await tell(.folders(account().id))
    }

    // MARK: Files

    func lookForConflicts() async {
        guard notifier != nil else { return }
        let copies = conflicts.take(for: account().id), recovered = copies.filter { $0.recovered != nil }
        for copy in copies where copy.recovered == nil { await tell(.conflict(copy.item, on: copy.server)) }
        // Of a folder that is gone, all that wasn't sent can come at once.
        if !recovered.isEmpty { await tell(.recovered(recovered)) }
    }

    /// Tells once of what stays stuck for a while, until all of it is done.
    func look(at stuck: Int, now: @escaping () -> Int) {
        guard let notifier else { return }
        if stuck == 0 {
            waiting?.cancel()
            waiting = nil
            if hasToldOfStuck { notifier.takeBack(["\(Notice.Kind.stuck.rawValue)/\(account().id)"]) }
            hasToldOfStuck = false
        } else if waiting == nil, !hasToldOfStuck {
            waiting = Task {
                guard (try? await Task.sleep(for: notifier.patience)) != nil else { return }
                waiting = nil
                guard now() > 0 else { return }
                hasToldOfStuck = true
                await tell(.stuck(now(), on: account().id))
            }
        }
    }

    /// Signed out: nothing is left to tell of, and the next time all is new.
    func forget() {
        look(at: 0) { 0 }
        settings.removeObject(forKey: key)
        settings.removeObject(forKey: suggested)
    }
}

#if DEBUG
import FileProvider
import SwiftUI

/// Launch arguments that show made-up accounts, for `scripts/screenshots.sh`.
/// With none of them nothing changes, and a release has none of this.
///
///     -ScreenshotAccount <base64>    who is signed in, as `scripts/sign-in.py` says it
///     -ScreenshotName Tidewater      what the server's drive is called
///     -ScreenshotView history        on a Mac: history | share | label | timeline | status
///     -ScreenshotItem <id>           what the window is about, or what to show in Files
///     -ScreenshotEarlier 3           on a Mac: how far back in the history
///     -ScreenshotWindow 1080x675     on a Mac: the window's size, in points
///     -ScreenshotAppearance dark     on a Mac: light | dark, whatever the system's
///
/// On a Mac nothing is read from the keychain, and Finder never hears of it. So
/// the copy of the app that someone uses stays as it is. On an iPhone or iPad of
/// the Simulator it is all real.
@MainActor enum ScreenshotMode {
    private static func said(_ what: String) -> String? { UserDefaults.standard.string(forKey: "Screenshot\(what)") }

    private static var account: Account? {
        guard let text = said("Account") else { return nil }
        // Never on with the real ones instead.
        guard let data = Data(base64Encoded: text), let account = try? JSONDecoder().decode(Account.self, from: data) else { fatalError("no such account") }
        return account.at(account.ownPlace, named: said("Name"))
    }

    #if os(macOS)
    static let servers: Servers? = account.map { account in
        // A second one, where the window tells them apart.
        let accounts = said("View") == "status" ? [account, account.at("second", named: "Harbor Trust")] : [account]
        return Servers(finder: Places(accounts: accounts), store: Accounts(accounts: accounts))
    }

    static func start(_ servers: Servers) {
        guard let account else { return }
        // One with only a menu can’t be brought to the front from outside.
        NSApp.setActivationPolicy(.regular)
        NSApp.appearance = NSAppearance(named: said("Appearance") == "dark" ? .darkAqua : .aqua)
        let item = said("Item") ?? ""
        // The windows open from the icon in the menu bar, and macOS may not
        // show that of an app it doesn't know. So here is one like theirs.
        let (view, title): (any View, String) = switch said("View") {
        case "share": (ShareView(), "Share")
        case "label": (LabelView(), "Label")
        case "timeline": (FileTimelineView(), "Timeline")
        case "status": (StatusView(), "Sync Status")
        default: (HistoryView(), "Filer History")
        }
        switch said("View") {
        case "share": servers.open(AppLink(.share, item: item, server: account.id).url)
        case "label": servers.open(AppLink(.label, item: item, server: account.id).url)
        case "timeline": servers.open(AppLink(.timeline, item: item, server: account.id).url)
        case "status": break
        default: servers.showHistory(of: item, on: account.id)
        }
        let window = NSWindow(contentViewController: NSHostingController(rootView: AnyView(view).environment(servers)))
        window.title = title
        if said("View") == "history" {
            // As `hiddenTitleBar` has it.
            window.styleMask.insert(.fullSizeContentView)
            (window.titleVisibility, window.titlebarAppearsTransparent) = (.hidden, true)
        }
        let size = (said("Window") ?? "").split(separator: "x").compactMap { Double($0) }
        if size.count == 2 { window.setContentSize(CGSize(width: size[0], height: size[1])) } else { window.styleMask.remove(.resizable) }
        window.center()
        window.makeKeyAndOrderFront(nil)
        shown = window
        NSApp.activate()
        // So many steps into the past.
        Task {
            for _ in 0..<UserDefaults.standard.integer(forKey: "ScreenshotEarlier") {
                try? await Task.sleep(for: .seconds(1))
                press("\u{F700}", 126, in: window)
            }
        }
    }

    /// Command and that key.
    private static func press(_ key: String, _ code: UInt16, in window: NSWindow) {
        let event = NSEvent.keyEvent(
            with: .keyDown, location: .zero, modifierFlags: [.command, .function, .numericPad], timestamp: 0, windowNumber: window.windowNumber,
            context: nil, characters: key, charactersIgnoringModifiers: key, isARepeat: false, keyCode: code)
        if let event { _ = window.performKeyEquivalent(with: event) }
    }

    private static var shown: NSWindow?

    private struct Accounts: AccountStore {
        let accounts: [Account]
        func all() throws -> [Account] { accounts }
        func save(_ account: Account) throws {}
        func forget(_ account: Account) throws {}
    }

    private struct Places: Finder {
        let accounts: [Account]
        func places() async throws -> [KnownPlace] { accounts.map { KnownPlace(id: $0.id, name: $0.name, owner: $0.ownPlace) } }
        func place(for account: Account) -> any Place { Drive(isBusy: account.id == accounts[0].id && accounts.count > 1) }
    }

    private struct Drive: Place {
        let isBusy: Bool
        func add() async throws {}
        func rest() async throws {}
        func remove(mayLose: Bool) async throws -> URL? { nil }
        func takeFolders(into folder: String) async throws {}
        func giveFoldersBack() async throws {}
        func progress(_ kind: Progress.FileOperationKind) -> Progress? {
            guard isBusy, kind == .uploading else { return nil }
            let progress = Progress(totalUnitCount: 48_300_000)
            progress.completedUnitCount = 31_900_000
            return progress
        }
        func refresh() async throws {}
        func retry() async {}
        func pending() async throws -> [Pending] {
            isBusy ? ["Pier Model.usdz", "Walkthrough.mov"].map { Pending(id: $0, name: $0, isFolder: false, activity: .uploading) } : []
        }
        func isAllSent(within seconds: Double) async -> Bool { true }
        func url(of item: NSFileProviderItemIdentifier) async -> URL? { nil }
        var copies: any Copies { Nothing() }
    }

    private struct Nothing: Copies {
        func all() async throws -> [Copy] { [] }
        func download(_ id: String) async throws {}
        func remove(_ id: String) async throws {}
        func refresh() async throws {}
    }
    #else
    /// Without asking whether it may notify. The drive is the same one for every
    /// run, as iOS wants each new one turned on by hand.
    static let servers: Servers? = account.map {
        do { try Keychain().save($0.at("screenshots", named: $0.title)) } catch { fatalError("not signed in: \(error)") }
        return Servers()
    }

    /// Shows the item in the Files app, and leaves a note for the script once it does.
    static func start(_ servers: Servers) {
        let note = URL.documentsDirectory.appending(path: "shown")
        try? FileManager.default.removeItem(at: note)
        guard let item = said("Item"), let sync = servers.all.first else { return }
        Task {
            while sync.state != .connected { try? await Task.sleep(for: .milliseconds(200)) }
            while !(await sync.showInFinder(item)) { try? await Task.sleep(for: .milliseconds(500)) }
            try? Data().write(to: note)
        }
    }
    #endif
}
#endif

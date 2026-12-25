import AppIntents
import SwiftUI

/// The menu bar app handles sign-in and forwards remote changes to File Provider.
/// The extension keeps the local replica in sync with Finder.
@main
struct FilgruvanApp: App {
    @NSApplicationDelegateAdaptor private var delegate: Delegate
    private var servers: Servers { delegate.servers }

    var body: some Scene {
        MenuBarExtra {
            AppMenu().environment(servers)
        } label: {
            MenuBarLabel().environment(servers)
        }
        .menuBarExtraStyle(.menu)

        Window("Filer", id: "account") {
            AccountView().environment(servers)
        }
        .windowResizability(.contentSize)
        .defaultLaunchBehavior(.suppressed)
        .restorationBehavior(.disabled)
        .handlesExternalEvents(matching: [])

        Window("Sync Status", id: "status") {
            StatusView().environment(servers)
        }
        .defaultSize(width: 460, height: 380)
        .defaultLaunchBehavior(.suppressed)
        .restorationBehavior(.disabled)
        .handlesExternalEvents(matching: [])

        Window("Filer History", id: "history") {
            HistoryView().environment(servers)
        }
        .windowStyle(.hiddenTitleBar)
        .defaultSize(width: 1000, height: 680)
        .defaultLaunchBehavior(.suppressed)
        .restorationBehavior(.disabled)
        .handlesExternalEvents(matching: [])

        Window("Share", id: "share") {
            ShareView().environment(servers)
        }
        .windowResizability(.contentSize)
        .defaultLaunchBehavior(.suppressed)
        .restorationBehavior(.disabled)
        .handlesExternalEvents(matching: [])

        Window("Label", id: "label") {
            LabelView().environment(servers)
        }
        .windowResizability(.contentSize)
        .defaultLaunchBehavior(.suppressed)
        .restorationBehavior(.disabled)
        .handlesExternalEvents(matching: [])

        Window("Timeline", id: "timeline") {
            FileTimelineView().environment(servers)
        }
        .defaultSize(width: 520, height: 560)
        .defaultLaunchBehavior(.suppressed)
        .restorationBehavior(.disabled)
        .handlesExternalEvents(matching: [])
    }
}

/// Addresses come here, whether or not a window is open.
@MainActor
final class Delegate: NSObject, NSApplicationDelegate {
    private let notifier = SystemNotifier()
    #if DEBUG
    private(set) lazy var servers = ScreenshotMode.servers ?? Servers(notifier: notifier, elsewhere: Elsewhere(NSUbiquitousKeyValueStore.default))

    func applicationDidFinishLaunching(_ notification: Notification) { ScreenshotMode.start(servers) }
    #else
    private(set) lazy var servers = Servers(notifier: notifier, elsewhere: Elsewhere(NSUbiquitousKeyValueStore.default))
    #endif

    func applicationWillFinishLaunching(_ notification: Notification) {
        let servers = servers
        AppDependencyManager.shared.add { servers }
        notifier.answered = { notice, answer in Task { await servers.answer(notice, putBack: answer == .putBack) } }
    }

    func application(_ application: NSApplication, open urls: [URL]) { urls.forEach(servers.open) }
}

/// Always there, so it is also what opens the window on the first launch.
private struct MenuBarLabel: View {
    @Environment(Servers.self) private var servers
    @Environment(\.openWindow) private var openWindow

    var body: some View {
        DriveIcon(status: servers.status)
            .accessibilityLabel("Filer, \(servers.words)")
            .task {
                if servers.all.isEmpty, servers.problem == nil { show("account", openWindow) }
            }
            .onChange(of: servers.past?.turn, initial: true) {
                if servers.past != nil { show("history", openWindow) }
            }
            .onChange(of: servers.toOpen?.turn, initial: true) {
                if let window = servers.toOpen?.window { show(window, openWindow) }
            }
            .onChange(of: servers.toShare?.turn, initial: true) {
                if servers.toShare != nil { show("share", openWindow) }
            }
            .onChange(of: servers.toLabel?.turn, initial: true) {
                if servers.toLabel != nil { show("label", openWindow) }
            }
            .onChange(of: servers.toFollow?.turn, initial: true) {
                if servers.toFollow != nil { show("timeline", openWindow) }
            }
    }
}

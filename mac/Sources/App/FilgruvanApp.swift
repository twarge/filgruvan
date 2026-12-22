import SwiftUI

/// Sits in the menu bar. The files themselves are in Finder, kept there by
/// the File Provider extension; this signs in and passes on the news that
/// something changed.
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

        Window("Filgruvan", id: "account") {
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

        Window("Filgruvan History", id: "history") {
            HistoryView().environment(servers)
        }
        .windowStyle(.hiddenTitleBar)
        .defaultSize(width: 1000, height: 680)
        .defaultLaunchBehavior(.suppressed)
        .restorationBehavior(.disabled)
        .handlesExternalEvents(matching: [])
    }
}

/// Addresses come here, whether or not a window is open.
@MainActor
final class Delegate: NSObject, NSApplicationDelegate {
    let servers = Servers()

    func application(_ application: NSApplication, open urls: [URL]) { urls.forEach(servers.open) }
}

/// Always there, so it is also what opens the window on the first launch.
private struct MenuBarLabel: View {
    @Environment(Servers.self) private var servers
    @Environment(\.openWindow) private var openWindow

    var body: some View {
        Image(systemName: servers.symbol)
            .accessibilityLabel("Filgruvan, \(servers.words)")
            .task {
                if servers.all.isEmpty, servers.problem == nil { show("account", openWindow) }
            }
            .onChange(of: servers.past?.turn, initial: true) {
                guard servers.past != nil else { return }
                openWindow(id: "history")
                NSApp.activate()
            }
    }
}

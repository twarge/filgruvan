import SwiftUI

/// Sits in the menu bar. The files themselves are in Finder, kept there by
/// the File Provider extension; this signs in and passes on the news that
/// something changed.
@main
struct FilgruvanApp: App {
    @NSApplicationDelegateAdaptor private var delegate: Delegate
    private var sync: Sync { delegate.sync }

    var body: some Scene {
        MenuBarExtra {
            AppMenu().environment(sync)
        } label: {
            MenuBarLabel().environment(sync)
        }
        .menuBarExtraStyle(.menu)

        Window("Filgruvan", id: "account") {
            AccountView().environment(sync)
        }
        .windowResizability(.contentSize)
        .defaultLaunchBehavior(.suppressed)
        .restorationBehavior(.disabled)
        .handlesExternalEvents(matching: [])

        Window("Sync Status", id: "status") {
            StatusView().environment(sync)
        }
        .defaultSize(width: 460, height: 380)
        .defaultLaunchBehavior(.suppressed)
        .restorationBehavior(.disabled)
        .handlesExternalEvents(matching: [])

        Window("Filgruvan History", id: "history") {
            HistoryView().environment(sync)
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
    let sync = Sync()

    func application(_ application: NSApplication, open urls: [URL]) { urls.forEach(sync.open) }
}

/// Always there, so it is also what opens the window on the first launch.
private struct MenuBarLabel: View {
    @Environment(Sync.self) private var sync
    @Environment(\.openWindow) private var openWindow

    var body: some View {
        Image(systemName: sync.symbol)
            .accessibilityLabel("Filgruvan, \(sync.words)")
            .task {
                if sync.account == nil { show("account", openWindow) }
            }
            .onChange(of: sync.past?.turn, initial: true) {
                guard sync.past != nil else { return }
                openWindow(id: "history")
                NSApp.activate()
            }
    }
}

/// An app without a Dock icon has to step forward by itself.
@MainActor
func show(_ window: String, _ openWindow: OpenWindowAction) {
    openWindow(id: window)
    NSApp.activate()
}

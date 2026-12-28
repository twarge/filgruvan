import SwiftUI

/// What the menu bar icon shows: a menu like any other, drawn by the system.
struct AppMenu: View {
    @Environment(Servers.self) private var servers
    @Environment(\.openWindow) private var openWindow

    var body: some View {
        if let sync = servers.all.first, servers.all.count == 1, sync.state != .ended {
            // Where, who and how it goes. Each opens the window that says more.
            Button(sync.account.name) { show("account", openWindow) }
            if !sync.account.user.name.isEmpty { Button(sync.account.user.name) { show("account", openWindow) } }
            Button(sync.words) { show("status", openWindow) }
            Commands(sync: sync)
            Divider()
            Button("Sync Status…") { show("status", openWindow) }
            Button("Account…") { show("account", openWindow) }
        } else if servers.all.count > 1 {
            // Each with its state in sight, and what to do with it one step in.
            ForEach(servers.all) { sync in
                Menu("\(sync.account.name): \(sync.words)") {
                    if sync.state == .ended {
                        Button("Sign In Again…") {
                            servers.signIn(to: sync)
                            show("account", openWindow)
                        }
                    } else {
                        Text(sync.account.user.name)
                        Commands(sync: sync)
                    }
                }
            }
            Divider()
            Button("Sync Status…") { show("status", openWindow) }
            Button("Accounts…") { show("account", openWindow) }
        } else {
            Text(servers.words)
            Divider()
            Button("Sign In…") {
                // One that ended its session. Without any, the window asks.
                if let sync = servers.all.first { servers.signIn(to: sync) }
                show("account", openWindow)
            }
        }
        Divider()
        Button("Quit Filer") { NSApp.terminate(nil) }.keyboardShortcut("q")
    }
}

/// What there is to do with one server.
private struct Commands: View {
    let sync: Sync
    @Environment(Servers.self) private var servers
    @Environment(\.openURL) private var openURL
    @Environment(\.openWindow) private var openWindow

    var body: some View {
        if let up = sync.uploads, up.fraction != nil { Text("Uploading \(up.words)") }
        if let down = sync.downloads, down.fraction != nil { Text("Downloading \(down.words)") }
        if sync.keeping.isAsking { Button("Choose What to Keep on This Mac…") { show("account", openWindow) } }
        Divider()
        Button("Open in Finder") { Task { await sync.openInFinder() } }
        if sync.state != .off { Button("Browse History") { servers.showHistory(of: nil, on: sync.id) } }
        Button("Open on the Web") { openURL(sync.account.address) }
    }
}

/// An app without a Dock icon has to step forward by itself.
@MainActor
func show(_ window: String, _ openWindow: OpenWindowAction) {
    #if DEBUG
    // That has a window of its own.
    if ScreenshotMode.servers != nil { return }
    #endif
    openWindow(id: window)
    NSApp.activate()
}

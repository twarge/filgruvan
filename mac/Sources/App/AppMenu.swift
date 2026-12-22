import SwiftUI

/// What the menu bar icon shows: a menu like any other, drawn by the system.
struct AppMenu: View {
    @Environment(Sync.self) private var sync
    @Environment(\.openWindow) private var openWindow
    @Environment(\.openURL) private var openURL

    var body: some View {
        if let account = sync.account {
            Text("\(account.user.name): \(sync.words)")
            if let up = sync.uploads, up.fraction != nil { Text("Uploading \(up.words)") }
            if let down = sync.downloads, down.fraction != nil { Text("Downloading \(down.words)") }
            Divider()
            Button("Open in Finder") { Task { await sync.openInFinder() } }
            Button("Browse History") { sync.showHistory(of: nil) }
            Button("Open on the Web") { openURL(account.address) }
            Divider()
            Button("Sync Status…") { show("status", openWindow) }
            Button("Account…") { show("account", openWindow) }
        } else {
            Text(sync.words)
            Divider()
            Button("Sign In…") { show("account", openWindow) }
        }
        Divider()
        Button("Quit Filgruvan") { NSApp.terminate(nil) }.keyboardShortcut("q")
    }
}

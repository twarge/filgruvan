import AppIntents
import SwiftUI

/// Signs in, and says how things are. The files are in the Files app and in
/// every app that opens files, where the extension puts them.
@main
struct PhoneApp: App {
    @UIApplicationDelegateAdaptor private var delegate: Delegate
    @Environment(\.scenePhase) private var phase

    var body: some Scene {
        WindowGroup {
            HomeView().environment(delegate.servers)
        }
        // iOS stops the app soon after it is out of sight, and its
        // connections with it. For the Files app, the extension has its own,
        // see `Listening`.
        .onChange(of: phase) {
            switch phase {
            case .active: delegate.servers.resume()
            case .background: delegate.servers.pause()
            default: break
            }
        }
    }
}

@MainActor
final class Delegate: NSObject, UIApplicationDelegate {
    private let notifier = SystemNotifier()
    #if DEBUG
    private(set) lazy var servers = ScreenshotMode.servers ?? Servers(notifier: notifier, elsewhere: Elsewhere(NSUbiquitousKeyValueStore.default))
    #else
    private(set) lazy var servers = Servers(notifier: notifier, elsewhere: Elsewhere(NSUbiquitousKeyValueStore.default))
    #endif

    func application(_ application: UIApplication, didFinishLaunchingWithOptions options: [UIApplication.LaunchOptionsKey: Any]?) -> Bool {
        let servers = servers
        AppDependencyManager.shared.add { servers }
        notifier.answered = { notice, answer in Task { await servers.answer(notice, putBack: answer == .putBack) } }
        #if DEBUG
        ScreenshotMode.start(servers)
        #endif
        return true
    }
}

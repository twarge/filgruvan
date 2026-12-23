import SwiftUI

/// Whether to hear of things when no window is open.
struct NoticesRow: View {
    @State private var isOn = SystemNotifier.isOn
    @State private var isRefused = false
    @Environment(\.openURL) private var openURL

    #if os(macOS)
    private static let settings = URL(string: "x-apple.systempreferences:com.apple.Notifications-Settings.extension")!
    #else
    private static let settings = URL(string: UIApplication.openNotificationSettingsURLString)!
    #endif

    var body: some View {
        Toggle("Notifications", isOn: $isOn)
            .onChange(of: isOn) { SystemNotifier.isOn = isOn }
            .task { if Bundle.main.bundleURL.pathExtension == "app" { isRefused = await SystemNotifier.isRefused() } }
        if isOn, isRefused {
            LabeledContent("Filgruvan isn’t allowed to show any.") {
                Button("Open Settings…") { openURL(Self.settings) }
            }
        } else {
            Text("When a folder is shared with you, or files need your attention.")
                .font(.callout)
                .foregroundStyle(.secondary)
        }
    }
}

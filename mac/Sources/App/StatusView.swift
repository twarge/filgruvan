import SwiftUI

/// What the menu bar icon shows.
struct StatusView: View {
    @Environment(Sync.self) private var sync
    @Environment(\.openWindow) private var openWindow
    @Environment(\.openURL) private var openURL
    @Environment(\.dismiss) private var dismiss

    var body: some View {
        VStack(alignment: .leading, spacing: 12) {
            HStack(spacing: 10) {
                Image(systemName: symbol).font(.title2).foregroundStyle(tint).frame(width: 26)
                VStack(alignment: .leading, spacing: 1) {
                    Text(sync.account?.user.name ?? "Filgruvan").font(.headline)
                    Text(sync.state.words).font(.callout).foregroundStyle(.secondary).lineLimit(2)
                }
            }
            if sync.state == .disabled { EnableHint() }
            if let uploads = sync.uploads { Transfer(progress: uploads, title: "Uploading") }
            if let downloads = sync.downloads { Transfer(progress: downloads, title: "Downloading") }
            Divider()
            VStack(spacing: 2) {
                if let account = sync.account {
                    Row("Open in Finder", "folder") { Task { await sync.openInFinder() } }
                    Row("Browse History", "clock.arrow.circlepath") { sync.showHistory(of: nil) }
                    Row("Open on the Web", "globe") { openURL(account.address) }
                    Row("Account…", "person.crop.circle") { showAccount(openWindow) }
                } else {
                    Row("Sign In…", "person.crop.circle") { showAccount(openWindow) }
                }
                Row("Quit Filgruvan", "power") { NSApp.terminate(nil) }
            }
        }
        .padding(12)
        .frame(width: 270)
    }

    private var symbol: String {
        switch sync.state {
        case .connected: "checkmark.circle.fill"
        case .connecting: "arrow.triangle.2.circlepath"
        case .signedOut: "person.crop.circle"
        case .ended, .disabled, .offline: "exclamationmark.triangle.fill"
        }
    }

    private var tint: Color {
        switch sync.state {
        case .connected: .green
        case .connecting, .signedOut: .secondary
        case .ended, .disabled, .offline: .orange
        }
    }

    private func Row(_ title: LocalizedStringKey, _ symbol: String, _ action: @escaping () -> Void) -> some View {
        Button {
            dismiss()
            action()
        } label: {
            Label(title, systemImage: symbol).frame(maxWidth: .infinity, alignment: .leading).contentShape(.rect)
        }
        .buttonStyle(MenuRow())
    }
}

/// Finder shows the button that allows it, as soon as someone looks there.
struct EnableHint: View {
    @Environment(Sync.self) private var sync

    var body: some View {
        VStack(alignment: .leading, spacing: 6) {
            Text("macOS asks you to allow Filgruvan once. Open it in Finder and click Enable.")
                .font(.callout)
                .fixedSize(horizontal: false, vertical: true)
            Button("Open in Finder") { Task { await sync.openInFinder() } }
        }
    }
}

private struct MenuRow: ButtonStyle {
    @State private var isOver = false
    func makeBody(configuration: Configuration) -> some View {
        configuration.label
            .padding(.horizontal, 6)
            .padding(.vertical, 5)
            .background(.primary.opacity(configuration.isPressed ? 0.15 : isOver ? 0.08 : 0), in: .rect(cornerRadius: 6))
            .onHover { isOver = $0 }
    }
}

/// Files on the move, while there are any. `Progress` isn't observable, so
/// this looks once a second for as long as the menu is open.
private struct Transfer: View {
    let progress: Progress
    let title: LocalizedStringKey

    var body: some View {
        TimelineView(.periodic(from: .now, by: 1)) { _ in
            if progress.totalUnitCount > 0, !progress.isFinished {
                VStack(alignment: .leading, spacing: 3) {
                    HStack {
                        Text(title)
                        Spacer()
                        Text(sizes).foregroundStyle(.secondary).monospacedDigit()
                    }
                    .font(.callout)
                    ProgressView(value: min(max(progress.fractionCompleted, 0), 1))
                }
            }
        }
    }

    private var sizes: String {
        let style = ByteCountFormatStyle(style: .file)
        return "\(style.format(progress.completedUnitCount)) of \(style.format(progress.totalUnitCount))"
    }
}

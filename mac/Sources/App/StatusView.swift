import SwiftUI

/// Shows active transfers and sync errors.
struct StatusView: View {
    @Environment(Servers.self) private var servers
    @Environment(\.openWindow) private var openWindow

    var body: some View {
        Form {
            if servers.all.isEmpty {
                Section {
                    HStack(spacing: 12) {
                        Image(systemName: "person.crop.circle").font(.title).foregroundStyle(.secondary).frame(width: 32)
                        Text(servers.words).font(.headline)
                        Spacer()
                        Button("Sign In…") { show("account", openWindow) }
                    }
                }
            }
            ForEach(servers.all) { ServerStatus(isOnly: servers.all.count == 1).environment($0) }
        }
        .formStyle(.grouped)
        .frame(minWidth: 380, idealWidth: 460, minHeight: 200, idealHeight: 380)
        // The system tells of changes, but not always at once.
        .task {
            while !Task.isCancelled {
                for sync in servers.all { Task { await sync.lookAtPending() } }
                try? await Task.sleep(for: .seconds(3))
            }
        }
    }
}

private struct ServerStatus: View {
    let isOnly: Bool
    @Environment(Servers.self) private var servers
    @Environment(Sync.self) private var sync
    @Environment(\.openWindow) private var openWindow

    var body: some View {
        Group {
            Section {
                HStack(spacing: 12) {
                    Image(systemName: symbol).font(.title).foregroundStyle(tint).frame(width: 32)
                    VStack(alignment: .leading, spacing: 2) {
                        Text(sync.words).font(.headline)
                        Text(isOnly ? sync.account.address.host() ?? "" : sync.account.user.name).font(.callout).foregroundStyle(.secondary)
                    }
                    Spacer()
                    if sync.state == .ended {
                        Button("Sign In…") {
                            servers.signIn(to: sync)
                            show("account", openWindow)
                        }
                    } else if canTryAgain {
                        Button("Try Again") { Task { await sync.tryAgain() } }
                    }
                }
                if sync.state == .disabled { EnableHint() }
                if let up = sync.uploads, let fraction = up.fraction { Bar(title: "Uploading", words: up.words, fraction: fraction) }
                if let down = sync.downloads, let fraction = down.fraction { Bar(title: "Downloading", words: down.words, fraction: fraction) }
            } header: {
                if !isOnly { Text(sync.account.name) }
            }
            if let problem = sync.pendingProblem {
                Section { Text("macOS couldn’t say what is still to be synced: \(problem)").foregroundStyle(.orange) }
            }
            Items(title: isOnly ? "Not Synced" : "Not Synced on \(sync.account.name)", items: sync.pending.filter(\.isStuck))
            Items(title: isOnly ? "Waiting" : "Waiting on \(sync.account.name)", items: sync.pending.filter { !$0.isStuck })
        }
    }

    private var isStuck: Bool { sync.pending.contains(where: \.isStuck) }
    private var isSyncing: Bool { if case .syncing = sync.status { true } else { false } }

    private var canTryAgain: Bool {
        if case .offline = sync.state { return true }
        return sync.pending.contains { $0.problem != nil }
    }

    private var symbol: String {
        switch sync.state {
        case .connected where isStuck: "exclamationmark.triangle.fill"
        case .connected where isSyncing: "arrow.triangle.2.circlepath"
        case .connected: "checkmark.circle.fill"
        case .connecting: "arrow.triangle.2.circlepath"
        case .signedOut: "person.crop.circle"
        case .off: "pause.circle"
        case .ended, .disabled, .offline: "exclamationmark.triangle.fill"
        }
    }

    private var tint: Color {
        switch sync.state {
        case .connected where isStuck: .orange
        case .connected where isSyncing: .secondary
        case .connected: .green
        case .connecting, .signedOut, .off: .secondary
        case .ended, .disabled, .offline: .orange
        }
    }
}

/// Finder shows the button that allows it, as soon as someone looks there.
struct EnableHint: View {
    @Environment(Sync.self) private var sync

    var body: some View {
        VStack(alignment: .leading, spacing: 6) {
            Text("macOS asks you to allow Filer once. Open it in Finder and click Enable.")
                .font(.callout)
                .fixedSize(horizontal: false, vertical: true)
            Button("Open in Finder") { Task { await sync.openInFinder() } }
        }
    }
}

private struct Bar: View {
    let title: LocalizedStringKey
    let words: String
    let fraction: Double

    var body: some View {
        VStack(alignment: .leading, spacing: 4) {
            HStack {
                Text(title)
                Spacer()
                Text(words).foregroundStyle(.secondary).monospacedDigit()
            }
            .font(.callout)
            ProgressView(value: fraction)
        }
    }
}

private struct Items: View {
    let title: LocalizedStringKey
    let items: [Pending]
    @Environment(Sync.self) private var sync
    private static let most = 100

    var body: some View {
        if !items.isEmpty {
            Section(title) {
                ForEach(items.prefix(Self.most)) { item in
                    HStack {
                        VStack(alignment: .leading, spacing: 2) {
                            Text(item.name).lineLimit(1).truncationMode(.middle)
                            Text(item.problem ?? words(item))
                                .font(.callout)
                                .foregroundStyle(item.isStuck ? Color.orange : .secondary)
                                .fixedSize(horizontal: false, vertical: true)
                        }
                        Spacer()
                        Button("Show in Finder", systemImage: "magnifyingglass") { Task { await sync.showInFinder(item.id) } }
                            .labelStyle(.iconOnly)
                            .buttonStyle(.borderless)
                            .help("Show in Finder")
                    }
                }
                if items.count > Self.most { Text("And \(items.count - Self.most) more").foregroundStyle(.secondary) }
            }
        }
    }

    private func words(_ item: Pending) -> String {
        switch item.activity {
        case .waiting: "Waiting"
        case .uploading: "Uploading"
        case .downloading: "Downloading"
        }
    }
}

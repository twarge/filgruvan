import SwiftUI

/// What stays downloaded, and whether this Mac goes along with it.
struct KeptSection: View {
    let sync: Sync
    let title: String
    private var keeping: KeptFolders { sync.keeping }

    var body: some View {
        // Always there, as this is what looks.
        Section {
            if keeping.isAsking {
                Label("Not all of these fit well on this Mac. Switch on what you want here.", systemImage: "exclamationmark.triangle.fill")
                    .foregroundStyle(.orange)
                Button("Keep None of Them Here") { keeping.settle() }
            } else if keeping.isTight {
                Label("What is still to be downloaded leaves little space on this Mac.", systemImage: "exclamationmark.triangle.fill")
                    .foregroundStyle(.orange)
            }
            ForEach(keeping.folders) { folder in
                Toggle(isOn: Binding(get: { folder.isTaken }, set: { on in Task { await keeping.set(folder, on) } })) {
                    Text(folder.kept.item.name).lineLimit(1).truncationMode(.middle)
                    Text(words(folder)).monospacedDigit()
                }
                .disabled(!folder.isTaken && !keeping.hasRoom(for: folder))
                .help(folder.kept.path.map(\.name).joined(separator: " › "))
            }
            Text(footer).font(.callout).foregroundStyle(.secondary)
        } header: {
            Text(title)
        }
        .task(id: sync.state) {
            // Goes on while someone looks, as files arrive without a word.
            while !Task.isCancelled, sync.state == .connected {
                await keeping.look(sync.account.server)
                try? await Task.sleep(for: .seconds(5))
            }
        }
    }

    private func words(_ folder: KeptFolders.Folder) -> String {
        let size = folder.kept.bytes.formatted(.byteCount(style: .file))
        if !folder.isTaken { return keeping.hasRoom(for: folder) ? "\(size), not kept on this Mac" : "\(size), more than there is space for" }
        if folder.present >= folder.kept.files { return "\(size), all on this Mac" }
        return "\(size), \(folder.present.formatted()) of \(folder.kept.files.formatted()) files on this Mac"
    }

    private var footer: String {
        if let problem = keeping.problem { return problem }
        if keeping.folders.isEmpty { return "Choose Keep Downloaded in Finder’s menu for a folder, and it comes to all your Macs." }
        return "macOS downloads these when it finds the time. What you switch off stays until the space is needed."
    }
}

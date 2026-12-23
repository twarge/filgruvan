import QuickLook
import SwiftUI

/// The window behind *Timeline of Changes…* in Finder.
struct FileTimelineView: View {
    @Environment(Servers.self) private var servers
    @State private var timeline: FileTimeline?

    var body: some View {
        Group {
            if let timeline {
                FileDeeds(timeline: timeline, server: servers.active.count > 1 ? servers.timelineOn?.account.name : nil)
            } else {
                Text("This Mac isn’t signed in to the server that this file is on.").padding(20)
            }
        }
        .frame(minWidth: 420, maxWidth: .infinity, minHeight: 260, maxHeight: .infinity)
        // Again when another file is asked for, or someone else signs in.
        .task(id: [servers.timelineOn?.id, servers.timelineOn?.account.token, servers.toFollow.map { "\($0.turn)" }]) {
            guard let server = servers.timelineOn?.account.server, let wish = servers.toFollow else { return timeline = nil }
            let new = FileTimeline(server: server)
            timeline = new
            await new.open(wish.item)
        }
        .onDisappear {
            timeline = nil
            FileTimeline.forgetPreviews()
        }
    }
}

struct FileDeeds: View {
    let timeline: FileTimeline
    /// Its name, if this Mac is signed in to several.
    let server: String?
    @Environment(\.dismiss) private var dismiss
    @State private var preview: URL?

    var body: some View {
        VStack(alignment: .leading, spacing: 0) {
            VStack(alignment: .leading, spacing: 2) {
                if let server { Text(server).font(.callout).foregroundStyle(.secondary) }
                Text(timeline.file?.name ?? " ").font(.headline).lineLimit(2)
            }
            .padding([.horizontal, .top], 20)
            .padding(.bottom, 12)
            Divider()
            List {
                ForEach(timeline.deeds) { deed in
                    DeedRow(deed: deed, timeline: timeline, preview: $preview)
                }
                if timeline.next != nil {
                    Button("Show Earlier") { Task { await timeline.showEarlier() } }.disabled(timeline.isBusy)
                } else if let since = timeline.completeSince {
                    Text("This is complete since \(Deed.time(since)). Of the time before that, only some is known.")
                        .font(.callout).foregroundStyle(.secondary)
                }
            }
            .listStyle(.inset)
            .overlay { if timeline.deeds.isEmpty, timeline.isBusy { ProgressView() } }
            Divider()
            HStack {
                if let problem = timeline.problem {
                    Label(problem, systemImage: "exclamationmark.triangle").foregroundStyle(.red)
                } else if let note = timeline.note {
                    Text(note).foregroundStyle(.secondary)
                }
                Spacer()
                Button("Done") { dismiss() }.keyboardShortcut(.defaultAction)
            }
            .padding(.horizontal, 20)
            .padding(.vertical, 12)
        }
        .quickLookPreview($preview)
    }
}

private struct DeedRow: View {
    let deed: Deed
    let timeline: FileTimeline
    @Binding var preview: URL?
    @State private var isOpen = false

    var body: some View {
        VStack(alignment: .leading, spacing: 6) {
            HStack(spacing: 10) {
                VStack(alignment: .leading, spacing: 2) {
                    Text(deed.words).fontWeight(deed.isChange ? .semibold : .regular)
                        .foregroundStyle(deed.isChange ? .primary : .secondary)
                    Text(deed.details).font(.callout).foregroundStyle(.secondary)
                }
                .fixedSize(horizontal: false, vertical: true)
                Spacer()
                if let size = deed.size {
                    if let version = deed.versions.first {
                        Kept(version: version, timeline: timeline, preview: $preview)
                    } else {
                        Text(size, format: .byteCount(style: .file)).foregroundStyle(.secondary)
                        Text("No longer kept").foregroundStyle(.secondary)
                    }
                }
            }
            if deed.versions.count > 1 {
                // A list draws no arrow for a disclosure group inside a row.
                Button("Each save", systemImage: isOpen ? "chevron.down" : "chevron.right") { isOpen.toggle() }
                    .buttonStyle(.plain)
                    .foregroundStyle(.secondary)
                    .font(.callout)
                if isOpen {
                    ForEach(deed.versions) { version in
                        HStack(spacing: 10) {
                            Text(Deed.time(version.created))
                            Spacer()
                            Kept(version: version, timeline: timeline, preview: $preview)
                        }
                        .font(.callout)
                    }
                    if deed.lost > 0 {
                        Text(deed.lost == 1 ? "1 earlier save no longer kept" : "\(deed.lost) earlier saves no longer kept")
                            .font(.callout).foregroundStyle(.secondary)
                    }
                }
            }
        }
        .padding(.vertical, 4)
        .alignmentGuide(.listRowSeparatorLeading) { _ in 0 }
    }
}

/// The size of a version, and what can be done with it.
private struct KeptVersion: View {
    let version: Version
    let timeline: FileTimeline
    @Binding var preview: URL?

    var body: some View {
        Text(version.size, format: .byteCount(style: .file)).foregroundStyle(.secondary).monospacedDigit()
        if version.current {
            Text("Current").foregroundStyle(.tint)
        } else {
            Button("Open this version", systemImage: "eye") { Task { preview = await timeline.preview(version) } }
                .labelStyle(.iconOnly)
                .buttonStyle(.borderless)
                .help("Open this version")
            if timeline.file?.role == .editor {
                Button("Restore") { Task { await timeline.restore(version) } }.disabled(!timeline.canRestore)
            }
        }
    }
}

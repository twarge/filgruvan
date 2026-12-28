import QuickLook
import SwiftUI

/// The past of a folder: the front window shows it at one moment, with
/// earlier ones waiting behind it and all of them along the edge.
struct HistoryView: View {
    @Environment(Servers.self) private var servers
    @State private var history: History?

    var body: some View {
        ZStack {
            LinearGradient(colors: [Color(white: 0.17), Color(white: 0.05)], startPoint: .top, endPoint: .bottom).ignoresSafeArea()
            if let history {
                VStack(spacing: 0) {
                    if servers.active.count > 1 { ServerPicker().padding(.top, 8) }
                    HistoryBrowser(history: history)
                }
            } else if servers.shown == nil, !servers.active.isEmpty {
                ContentUnavailableView("Not Signed In There", systemImage: "clock.arrow.circlepath", description: Text("This Mac isn’t signed in to the server that this link is for."))
            } else if servers.shown == nil {
                ContentUnavailableView("Not Signed In", systemImage: "clock.arrow.circlepath", description: Text("Sign in to Filer to see earlier versions of your files."))
            }
        }
        .overlay(alignment: .top) {
            if servers.shown == nil, !servers.active.isEmpty { ServerPicker().padding(.top, 8) }
        }
        .frame(minWidth: 480, minHeight: 420)
        .preferredColorScheme(.dark)
        // Again when a different folder is asked for, or someone else signs in.
        .task(id: [servers.shown?.id, servers.shown?.account.token, servers.past.map { "\($0.turn)" }]) {
            guard let server = servers.shown?.account.server else { return history = nil }
            let new = History(server: server)
            history = new
            await new.open(servers.past?.item)
        }
        .onDisappear {
            history = nil
            History.forgetPreviews()
        }
    }
}

/// Whose past it is.
private struct ServerPicker: View {
    @Environment(Servers.self) private var servers

    var body: some View {
        Picker("Server", selection: Binding(get: { servers.shown?.id }, set: { servers.showHistory(of: nil, on: $0) })) {
            if servers.shown == nil { Text("Choose a Server").tag(String?.none) }
            ForEach(servers.active) { Text($0.account.name).tag(Optional($0.id)) }
        }
        .labelsHidden()
        .fixedSize()
    }
}

struct HistoryBrowser: View {
    @Bindable var history: History
    @Environment(\.accessibilityReduceMotion) private var isStill
    @State private var preview: URL?
    /// As the window is at first. The table then has only the columns that
    /// matter for bringing something back.
    @State private var isNarrow = false

    var body: some View {
        VStack(spacing: 0) {
            HStack(spacing: isNarrow ? 10 : 14) {
                ZStack {
                    ForEach([3, 2, 1], id: \.self) { depth in
                        if history.index + depth < history.stops.count { Behind(depth: depth) }
                    }
                    if let moment = history.moment {
                        FolderThen(history: history, moment: moment, isNarrow: isNarrow, preview: $preview)
                            .id("\(moment.path.last?.id ?? "")\(moment.at)")
                            .transition(isStill ? .opacity : .asymmetric(
                                insertion: .scale(scale: history.isGoingBack ? 0.94 : 1.12).combined(with: .opacity),
                                removal: .scale(scale: history.isGoingBack ? 1.12 : 0.94).combined(with: .opacity)))
                    } else if history.isBusy {
                        ProgressView()
                    }
                }
                .padding(.top, 44)
                .animation(.easeInOut(duration: isStill ? 0.1 : 0.28), value: history.moment?.at)
                // Beside each other, that would be too little for the names.
                let side = isNarrow ? AnyLayout(VStackLayout(spacing: 10)) : AnyLayout(HStackLayout(spacing: 14))
                side {
                    Arrows(history: history, isNarrow: isNarrow)
                    Timeline(history: history)
                }
                .padding(.top, isNarrow ? 44 : 0)
            }
            .padding(.top, 20)
            .padding(.horizontal, isNarrow ? 12 : 20)
            BottomBar(history: history).padding(isNarrow ? 12 : 20)
        }
        .onGeometryChange(for: Bool.self) { $0.size.width < 760 } action: { isNarrow = $0 }
        .quickLookPreview($preview)
    }
}

/// An earlier moment, waiting.
private struct Behind: View {
    let depth: Int
    var body: some View {
        RoundedRectangle(cornerRadius: 12)
            .fill(Color(white: 0.24 - Double(depth) * 0.04))
            .strokeBorder(.white.opacity(0.12))
            .scaleEffect(1 - Double(depth) * 0.045, anchor: .top)
            .offset(y: Double(depth) * -13)
            .accessibilityHidden(true)
    }
}

private struct FolderThen: View {
    @Bindable var history: History
    let moment: Moment
    let isNarrow: Bool
    @Binding var preview: URL?

    var body: some View {
        VStack(spacing: 0) {
            HStack(spacing: 4) {
                if history.spaces.count > 1 {
                    Menu {
                        ForEach(history.spaces, id: \.id) { space in
                            Button(space.name) { Task { await history.enter(space.id) } }
                        }
                    } label: { Image(systemName: "externaldrive") }
                    .menuStyle(.borderlessButton)
                    .fixedSize()
                    .accessibilityLabel("Spaces")
                }
                ForEach(moment.path) { step in
                    if step != moment.path.first { Image(systemName: "chevron.right").font(.caption).foregroundStyle(.tertiary) }
                    if step == moment.path.last {
                        Text(step.name).fontWeight(.semibold)
                    } else {
                        Button(step.name) { Task { await history.enter(step.id) } }.buttonStyle(.plain).foregroundStyle(.secondary)
                    }
                }
                .lineLimit(1)
                Spacer()
                if history.isBusy { ProgressView().controlSize(.small) }
            }
            .padding(.horizontal, 14)
            .frame(height: 40)
            Divider()
            Table(moment.items, selection: $history.selection) {
                TableColumn("Name") { past in
                    Label {
                        Text(past.name)
                    } icon: {
                        Image(systemName: past.symbol).foregroundStyle(past.isFolder ? Color.accentColor : .secondary)
                    }
                    .opacity(past.isFile && past.version == nil ? 0.5 : 1)
                }
                if !isNarrow {
                    TableColumn("Modified") { past in
                        if let modified = past.modified {
                            Text(Date(milliseconds: modified), format: .dateTime.day().month().year().hour().minute()).foregroundStyle(.secondary)
                        }
                    }
                    .width(min: 120, ideal: 150)
                    TableColumn("Size") { past in
                        if past.isFile, past.version != nil { Text(past.size, format: .byteCount(style: .file)).foregroundStyle(.secondary) }
                    }
                    .width(min: 60, ideal: 75)
                }
                TableColumn("Since Then") { past in Text(past.sinceThen).foregroundStyle(past.now == .deleted ? .orange : .secondary) }
                    .width(min: 80, ideal: isNarrow ? 90 : 100, max: isNarrow ? 100 : nil)
            }
            .contextMenu(forSelectionType: String.self) { ids in
                if let past = one(ids), past.kind != .link { Button(past.isFile ? "Quick Look" : "Open") { open(past) } }
                if history.canRestore, ids == history.selection { Button("Restore") { Task { await history.restore() } } }
            } primaryAction: { ids in
                if let past = one(ids) { open(past) }
            }
            .onKeyPress(.space) {
                guard let past = one(history.selection), past.isFile else { return .ignored }
                open(past)
                return .handled
            }
            .overlay {
                if moment.items.isEmpty {
                    Text(moment.existed ? "This folder was empty." : "This folder wasn’t here yet.").foregroundStyle(.secondary)
                }
            }
        }
        .background(Color(white: 0.13))
        .clipShape(.rect(cornerRadius: 12))
        .overlay(RoundedRectangle(cornerRadius: 12).strokeBorder(.white.opacity(0.16)))
        .shadow(color: .black.opacity(0.5), radius: 18, y: 8)
    }

    private func one(_ ids: Set<String>) -> Past? {
        ids.count == 1 ? moment.items.first { ids.contains($0.id) } : nil
    }

    private func open(_ past: Past) {
        Task {
            if past.isFile { preview = await history.preview(past) } else if past.isFolder { await history.enter(past.id) }
        }
    }
}

private extension Past {
    var symbol: String {
        switch kind {
        case .space, .folder: "folder.fill"
        case .file: "doc"
        case .link: "arrowshape.turn.up.right"
        case .package: "shippingbox"
        }
    }

    var sinceThen: LocalizedStringKey {
        if isFile, version == nil { return "No longer kept" }
        return switch now {
        case .same: "—"
        case .changed: "Changed"
        case .moved: "Moved"
        case .deleted: "Deleted"
        }
    }
}

private struct Arrows: View {
    let history: History
    let isNarrow: Bool

    var body: some View {
        let layout = isNarrow ? AnyLayout(HStackLayout(spacing: 10)) : AnyLayout(VStackLayout(spacing: 10))
        layout {
            arrow("Earlier", "chevron.up", .upArrow, history.index + 1 < history.stops.count) { await history.goBack() }
            arrow("Later", "chevron.down", .downArrow, history.index > 0) { await history.goForward() }
        }
    }

    private func arrow(_ name: LocalizedStringKey, _ symbol: String, _ key: KeyEquivalent, _ isOn: Bool, _ go: @escaping () async -> Void) -> some View {
        Button { Task { await go() } } label: {
            Image(systemName: symbol).font(.title2.bold()).frame(width: 40, height: 40).background(.white.opacity(0.1), in: .circle)
        }
        .buttonStyle(.plain)
        .disabled(!isOn)
        .opacity(isOn ? 1 : 0.3)
        // The arrows alone move through the list.
        .keyboardShortcut(key, modifiers: .command)
        .help(name)
        .accessibilityLabel(name)
    }
}

/// Every stop, the present at the bottom.
private struct Timeline: View {
    let history: History
    @State private var over: Int64?

    var body: some View {
        ScrollViewReader { reader in
            ScrollView(showsIndicators: false) {
                LazyVStack(alignment: .trailing, spacing: 0) {
                    ForEach(history.stops.reversed(), id: \.self) { stop in
                        let isHere = stop == history.stops[history.index]
                        Button { Task { await history.go(to: stop) } } label: {
                            HStack(spacing: 8) {
                                if isHere || over == stop || stop == history.stops.first || startsDay(stop) {
                                    Text(label(stop)).font(.caption).monospacedDigit().foregroundStyle(isHere ? .primary : .secondary)
                                }
                                Capsule().fill(isHere ? Color.accentColor : .white.opacity(over == stop ? 0.8 : 0.35))
                                    .frame(width: isHere ? 30 : 18, height: isHere ? 3 : 1.5)
                            }
                            .frame(maxWidth: .infinity, minHeight: 15, alignment: .trailing)
                            .contentShape(.rect)
                        }
                        .buttonStyle(.plain)
                        .onHover { over = $0 ? stop : nil }
                        .accessibilityLabel(label(stop))
                        .accessibilityAddTraits(isHere ? .isSelected : [])
                        .id(stop)
                    }
                }
                .padding(.vertical, 8)
            }
            .defaultScrollAnchor(.bottom)
            .onChange(of: history.at) {
                // Where nothing ever happened, there is no stop.
                guard history.stops.indices.contains(history.index) else { return }
                withAnimation { reader.scrollTo(history.stops[history.index], anchor: .center) }
            }
        }
        .frame(width: 150)
    }

    private func startsDay(_ stop: Int64) -> Bool {
        guard let index = history.stops.firstIndex(of: stop), index + 1 < history.stops.count else { return true }
        return !Calendar.current.isDate(Date(milliseconds: stop), inSameDayAs: Date(milliseconds: history.stops[index + 1]))
    }

    private func label(_ stop: Int64) -> String {
        stop == history.stops.first ? "Now" : Date(milliseconds: stop).formatted(.dateTime.day().month().hour().minute())
    }
}

private struct BottomBar: View {
    let history: History
    @Environment(\.dismiss) private var dismiss

    var body: some View {
        HStack {
            Button("Close") { dismiss() }.keyboardShortcut(.cancelAction)
            Spacer()
            VStack(spacing: 2) {
                Text(when).font(.headline)
                if let words = history.problem ?? history.note ?? hint {
                    Text(words).font(.callout).foregroundStyle(history.problem == nil ? Color.secondary : .orange).lineLimit(2)
                }
            }
            .multilineTextAlignment(.center)
            Spacer()
            Button("Restore") { Task { await history.restore() } }
                .buttonStyle(.borderedProminent)
                .keyboardShortcut(.defaultAction)
                .disabled(!history.canRestore || history.isNow)
        }
        .controlSize(.large)
    }

    private var when: String {
        if history.stops.isEmpty { return history.isBusy ? "" : "Nothing has changed here yet" }
        return history.isNow ? "Now" : Date(milliseconds: history.at).formatted(date: .complete, time: .shortened)
    }

    private var hint: String? {
        guard !history.isNow, let moment = history.moment else { return nil }
        if moment.role == .viewer { return "You can view this space, but not change it." }
        return history.selection.isEmpty ? "Choose what to bring back." : nil
    }
}

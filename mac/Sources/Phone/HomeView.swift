import AuthenticationServices
import SwiftUI

/// Every server that this device is signed in to, and all there is to do with
/// them. There is no page behind this one.
struct HomeView: View {
    @Environment(Servers.self) private var servers
    @Environment(\.webAuthenticationSession) private var browser
    /// Whether to ask for the address of one more server.
    @State private var isAdding = false
    @State private var note: String?
    /// For an address that is known, which goes straight to the browser.
    @State private var signIn = SignIn("")

    var body: some View {
        NavigationStack {
            Group {
                if servers.all.isEmpty, servers.problem == nil {
                    ScrollView { SignInView(SignIn.last) { _ in } }
                } else {
                    list
                }
            }
            // The name on the device, and the one that people look for.
            .navigationTitle(servers.all.isEmpty ? "" : "Filer (Filgruvan)")
        }
        .sheet(isPresented: $isAdding) {
            NavigationStack {
                ScrollView { SignInView("", isMore: true) { (isAdding, note) = (false, $0) } }
                    .toolbar { ToolbarItem(placement: .cancellationAction) { Button("Cancel") { isAdding = false } } }
            }
        }
    }

    private func start(_ address: String) {
        guard !signIn.isBusy else { return }
        (note, signIn.text) = (nil, address)
        signIn.start(servers, browser) { note = $0 }
    }

    private var list: some View {
        List {
            if let problem = servers.problem { Section { Label(problem, systemImage: "exclamationmark.triangle.fill").foregroundStyle(.orange) } }
            Section {
                ForEach(servers.all) { sync in
                    ServerLine(signIn: start) { note = $0 }.environment(sync)
                }
                ElsewhereRows(signIn: start)
                SigningIn(signIn: signIn)
                Button("Add New Server…", systemImage: "plus") { (isAdding, note) = (true, nil) }
            } header: {
                Text("File Servers")
            } footer: {
                VStack(alignment: .leading, spacing: 6) {
                    if let note { Text(note) }
                    // Files lists a new place, and asks about it once someone taps it.
                    // One that was turned off there is only under Edit.
                    if servers.all.contains(where: { $0.state == .disabled }) {
                        Text("In the Files app, tap Browse until you see Locations. Then tap Filer and Turn On. If Filer isn’t there, tap ⋯ and Edit, and turn it on.")
                    }
                }
            }
            ForEach(servers.active) { sync in
                PendingRows(title: servers.all.count == 1 ? "Not Synced" : "Not Synced on \(sync.account.name)", items: sync.pending.filter(\.isStuck), isOpen: true)
                PendingRows(title: servers.all.count == 1 ? "Waiting" : "Waiting on \(sync.account.name)", items: sync.pending.filter { !$0.isStuck }, isOpen: false)
            }
            Section {
                ElsewhereToggle()
                NoticesRow()
            }
        }
        .refreshable { for sync in servers.active { await sync.tryAgain() } }
        // The system tells of changes, but not always at once.
        .task {
            while !Task.isCancelled {
                for sync in servers.all { Task { await sync.lookAtPending() } }
                try? await Task.sleep(for: .seconds(3))
            }
        }
    }
}

/// One server, and all there is to do with it.
private struct ServerLine: View {
    /// Goes to sign in at an address.
    let signIn: (String) -> Void
    /// Hears why something couldn't be done, or that it could.
    let tell: (String?) -> Void
    @Environment(Servers.self) private var servers
    @Environment(Sync.self) private var sync
    @Environment(\.dynamicTypeSize) private var size
    @State private var isLeaving = false
    @State private var isBusy = false
    /// What signing out would lose.
    @State private var unsent: Unsent?

    var body: some View {
        // In very large type there is no room beside the name.
        let layout = size.isAccessibilitySize ? AnyLayout(VStackLayout(alignment: .leading, spacing: 12)) : AnyLayout(HStackLayout(spacing: 10))
        layout {
            Toggle("Sync with \(sync.account.fullName)", isOn: Binding(get: { ![.off, .ended].contains(sync.state) }, set: turn))
                .labelsHidden()
                .disabled(isBusy || sync.isTurning || sync.state == .ended)
            VStack(alignment: .leading, spacing: 2) {
                Text(sync.account.name).font(.headline).lineLimit(size.isAccessibilitySize ? nil : 2)
                Text(sync.account.user.email.isEmpty ? sync.account.user.name : sync.account.user.email).font(.footnote).foregroundStyle(.secondary)
                if let words = sync.oddWords { Text(words).font(.footnote).foregroundStyle(sync.needsAttention ? Color.orange : .secondary) }
            }
            .truncationMode(.middle)
            .lineLimit(size.isAccessibilitySize ? nil : 1)
            .minimumScaleFactor(0.75)
            .frame(maxWidth: .infinity, alignment: .leading)
            .accessibilityElement(children: .combine)
            HStack(spacing: 14) { buttons }
        }
        .confirmationDialog("Sign out of \(sync.account.fullName)?", isPresented: $isLeaving, titleVisibility: .visible) {
            Button("Sign Out", role: .destructive) { leave() }
        } message: {
            // The list of what is pending may leave some out.
            Text("Your files stay on the server and leave this device. What hasn’t reached the server yet is copied to On My \(UIDevice.current.model) › Filer.")
        }
        .alert(isPresented: Binding { unsent != nil } set: { if !$0 { unsent = nil } }, error: unsent) { _ in
            Button("Sign Out Anyway", role: .destructive) { leave(mayLose: true) }
            Button("Cancel", role: .cancel) {}
        } message: { _ in
            Text("If you sign out now, it may be lost.")
        }
    }

    @ViewBuilder private var buttons: some View {
        if sync.state == .ended {
            Button("Sign In…") { signIn(sync.account.typed) }.buttonStyle(.bordered)
        }
        Group {
            if sync.state != .ended {
                Button("Open \(sync.account.name) in Files", systemImage: "folder") { Task { await sync.openInFinder() } }
                Link(destination: sync.account.address) { Label("Open \(sync.account.name) on the web", systemImage: "globe") }
            }
            Button(sync.isGone ? "Remove \(sync.account.name)" : "Sign out of \(sync.account.name)", systemImage: "xmark.circle", role: .destructive) {
                if sync.isGone { leave() } else { isLeaving = true }
            }
            .tint(.red)
            .disabled(isBusy || sync.isTurning)
        }
        .labelStyle(.iconOnly)
        // Each by itself, and not the whole line.
        .buttonStyle(.borderless)
        .imageScale(.large)
    }

    private func turn(_ isOn: Bool) {
        Task {
            do {
                try await isOn ? sync.turnOn() : sync.turnOff()
                tell(nil)
            } catch {
                tell(error.localizedDescription)
            }
        }
    }

    private func leave(mayLose: Bool = false) {
        isBusy = true
        tell(nil)
        Task {
            defer { isBusy = false }
            do {
                try await servers.signOut(sync, mayLose: mayLose)
            } catch let error as Unsent {
                unsent = error
            } catch {
                tell(error.localizedDescription)
            }
        }
    }
}

/// What is still to be synced. Folded up unless it takes someone to do something.
private struct PendingRows: View {
    let title: LocalizedStringKey
    let items: [Pending]
    @State var isOpen: Bool
    private static let most = 100

    var body: some View {
        if !items.isEmpty {
            DisclosureGroup(isExpanded: $isOpen) {
                ForEach(items.prefix(Self.most)) { item in
                    VStack(alignment: .leading, spacing: 2) {
                        Text(item.name).lineLimit(1).truncationMode(.middle)
                        if let problem = item.problem {
                            Text(problem).font(.footnote).foregroundStyle(item.isStuck ? Color.orange : .secondary)
                        }
                    }
                }
                if items.count > Self.most { Text("And \(items.count - Self.most) more").foregroundStyle(.secondary) }
            } label: {
                LabeledContent(title) { Text(items.count, format: .number) }
            }
        }
    }
}

/// Asks for a server's address.
private struct SignInView: View {
    @State private var signIn: SignIn
    private let isMore: Bool
    private let done: (String?) -> Void
    @Environment(Servers.self) private var servers
    @Environment(\.webAuthenticationSession) private var browser
    @FocusState private var isTyping: Bool

    init(_ text: String, isMore: Bool = false, done: @escaping (String?) -> Void) {
        _signIn = State(initialValue: SignIn(text))
        (self.isMore, self.done) = (isMore, done)
    }

    var body: some View {
        VStack(spacing: 18) {
            Image(systemName: "externaldrive.fill.badge.person.crop").font(.system(size: 56)).foregroundStyle(.tint).padding(.top, 48)
            Text(isMore ? "Sign In to Another Server" : "Sign In to Filer").font(.title2.bold())
            Text(isMore ? "Its files get a place of their own in the Files app." : "Your files will appear in the Files app.").foregroundStyle(.secondary)
            TextField("Server", text: $signIn.text, prompt: Text(verbatim: "files.example.com"))
                .textFieldStyle(.roundedBorder)
                .keyboardType(.URL)
                .textInputAutocapitalization(.never)
                .autocorrectionDisabled()
                .submitLabel(.go)
                .focused($isTyping)
                .accessibilityLabel("Server address")
                .onSubmit(start)
            if let problem = signIn.problem { Label(problem, systemImage: "exclamationmark.triangle.fill").foregroundStyle(.orange) }
            Button(action: start) { Text("Continue in Browser").frame(maxWidth: .infinity) }
                .buttonStyle(.borderedProminent)
                .controlSize(.large)
                .disabled(signIn.isBusy || signIn.text.isEmpty)
            if !isMore {
                ElsewhereRows {
                    signIn.text = $0
                    start()
                }
                .multilineTextAlignment(.leading)
            }
        }
        .multilineTextAlignment(.center)
        .padding(24)
        .frame(maxWidth: 440)
        .frame(maxWidth: .infinity)
    }

    private func start() {
        // On an iPad the browser is a sheet over this. A field that keeps the
        // keyboard may leave none for the passcode that a passkey asks for.
        isTyping = false
        signIn.start(servers, browser, done: done)
    }
}

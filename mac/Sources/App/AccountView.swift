import AuthenticationServices
import SwiftUI

/// Signing in, and what there is to know and change once signed in.
struct AccountView: View {
    @Environment(Servers.self) private var servers
    /// Where to sign in while there are other accounts. Empty for a new one.
    @State var adding: String?
    @State var note: String?

    var body: some View {
        Group {
            if let adding {
                SignInView(adding, isMore: true) { note = $0; self.adding = nil }
            } else if servers.all.isEmpty {
                SignInView(SignIn.last) { _ in }
            } else if let sync = servers.all.first, servers.all.count == 1, sync.state == .ended {
                SignInView(sync.account.typed, isOver: true) { _ in }
            } else {
                AccountsView(note: note) { adding = $0; note = nil }
            }
        }
        .frame(width: 400)
        .fixedSize(horizontal: false, vertical: true)
    }
}

private struct SignInView: View {
    @State private var signIn: SignIn
    /// Whether there are other accounts to go back to.
    private let isMore: Bool
    /// Whether the server ended the session.
    private let isOver: Bool
    /// Hears that it is done, and what there is to say about it.
    private let done: (String?) -> Void
    @Environment(Servers.self) private var servers
    @Environment(\.webAuthenticationSession) private var browser

    init(_ text: String, isMore: Bool = false, isOver: Bool = false, done: @escaping (String?) -> Void) {
        _signIn = State(initialValue: SignIn(text))
        (self.isMore, self.isOver, self.done) = (isMore, isOver, done)
    }

    var body: some View {
        VStack(spacing: 14) {
            Image(nsImage: NSApp.applicationIconImage).resizable().frame(width: 80, height: 80)
            Text(isMore ? "Sign In to Another Server" : "Sign In to Filer").font(.title2.bold())
            Text(words)
                .foregroundStyle(.secondary)
            TextField("Server", text: $signIn.text, prompt: Text(verbatim: "files.example.com"))
                .textFieldStyle(.roundedBorder)
                .labelsHidden()
                .accessibilityLabel("Server address")
                .onSubmit(start)
            if let problem = signIn.problem {
                Label(problem, systemImage: "exclamationmark.triangle.fill")
                    .foregroundStyle(.orange)
                    .fixedSize(horizontal: false, vertical: true)
            }
            Button(action: start) {
                Text("Continue in Browser").frame(maxWidth: .infinity)
            }
            .buttonStyle(.borderedProminent)
            .controlSize(.large)
            .disabled(signIn.isBusy || signIn.text.isEmpty)
            if !isMore, !isOver {
                ElsewhereRows {
                    signIn.text = $0
                    start()
                }
                .multilineTextAlignment(.leading)
            }
            if isMore { Button("Cancel", role: .cancel) { done(nil) }.keyboardShortcut(.cancelAction) }
        }
        .multilineTextAlignment(.center)
        .padding(28)
    }

    private var words: String {
        if isOver { return "The server ended this Mac’s session. Sign in to get your files back." }
        return isMore ? "Its files get a place of their own in Finder." : "Your files will appear in Finder."
    }

    private func start() { signIn.start(servers, browser, done: done) }
}

private struct AccountsView: View {
    let note: String?
    /// Goes to sign in, at an address if there is one.
    let signIn: (String) -> Void
    @Environment(Servers.self) private var servers
    @State private var login = LoginItem()
    @State private var hasSilentWarnings = !Warnings().silent.isEmpty
    @State private var leaving: Sync?
    @State private var problem: String?

    var body: some View {
        Form {
            Section("File Servers") {
                ForEach(servers.all) { sync in
                    ServerLine(sync: sync, signIn: signIn, leave: { leave(sync) }) { problem = $0 }
                    if sync.state == .disabled { EnableHint().environment(sync) }
                }
                ElsewhereRows(signIn: signIn)
                Button("Add Server…") { signIn("") }
            }
            ForEach(servers.active) { ServerOptions(sync: $0, isOnly: servers.all.count == 1) }
            if let problem { Section { Text(problem).foregroundStyle(.orange) } } else if let note { Section { Text(note).foregroundStyle(.secondary) } }
            Section {
                Toggle("Open at login", isOn: Binding(get: { login.isOn }, set: login.set))
                if let problem = login.problem { Text(problem).font(.callout).foregroundStyle(.orange) }
                NoticesRow()
                ElsewhereToggle()
            }
            if hasSilentWarnings {
                Section {
                    LabeledContent("Finder’s warnings") {
                        Button("Show Again") {
                            Warnings().showAll()
                            hasSilentWarnings = false
                        }
                        .help("Some that say when a move changes who can see your files are turned off.")
                    }
                }
            }
        }
        .formStyle(.grouped)
        .toggleStyle(.checkbox)
        .confirmationDialog(
            servers.all.count == 1 ? "Sign out of Filer?" : "Sign out of \(leaving?.account.fullName ?? "")?",
            isPresented: Binding(get: { leaving != nil }, set: { if !$0 { leaving = nil } }), presenting: leaving
        ) { sync in
            Button("Sign Out") { signOut(sync) }
        } message: { sync in
            Text("Your files stay on the server and leave this Mac\(sync.holdsFolders ? ", also those in Desktop and Documents" : ""). Changes that haven’t been uploaded are kept in a folder here.")
        }
    }

    /// Asks first, unless nothing is left to lose.
    private func leave(_ sync: Sync) {
        if sync.isGone { signOut(sync) } else { leaving = sync }
    }

    private func signOut(_ sync: Sync) {
        Task {
            do {
                try await servers.signOut(sync)
                problem = nil
            } catch {
                problem = error.localizedDescription
            }
        }
    }
}

/// One server, and all there is to do with it.
private struct ServerLine: View {
    let sync: Sync
    let signIn: (String) -> Void
    let leave: () -> Void
    /// Hears why it couldn't be turned on or off, or that it could.
    let tell: (String?) -> Void

    var body: some View {
        HStack(spacing: 10) {
            Toggle("Sync with \(sync.account.fullName)", isOn: Binding(get: { ![.off, .ended].contains(sync.state) }, set: turn))
                .labelsHidden()
                .disabled(sync.isTurning || sync.state == .ended)
                .help(sync.state == .off ? "Turn on" : "Turn off, and stay signed in")
            VStack(alignment: .leading, spacing: 2) {
                Text(sync.account.name).font(.headline)
                Text(sync.account.login).font(.callout).foregroundStyle(.secondary).help(sync.account.login)
                if let words = sync.oddWords { Text(words).font(.callout).foregroundStyle(sync.needsAttention ? Color.orange : .secondary) }
            }
            .lineLimit(1)
            .truncationMode(.middle)
            Spacer()
            if sync.state == .ended { Button("Sign In…") { signIn(sync.account.typed) } }
            Group {
                if sync.state != .ended {
                    Button("Open \(sync.account.name) in Finder", systemImage: "folder") { Task { await sync.openInFinder() } }.help("Open in Finder")
                    Link(destination: sync.account.address) { Label("Open \(sync.account.name) on the web", systemImage: "globe") }.help("Open \(sync.account.typed)")
                }
                Button(sync.isGone ? "Remove \(sync.account.name)" : "Sign out of \(sync.account.name)", systemImage: "xmark.circle", action: leave)
                    .disabled(sync.isTurning)
                    .help(sync.isGone ? "Remove from this list" : "Sign out")
            }
            .labelStyle(.iconOnly)
            .buttonStyle(.borderless)
            .imageScale(.large)
        }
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
}

/// What someone chooses for one server alone. Not there at all if there is
/// nothing to choose.
private struct ServerOptions: View {
    let sync: Sync
    let isOnly: Bool

    var body: some View {
        if FoldersRow.isThere(sync) || sync.keeping.isOffered != nil {
            Section {
                FoldersRow(sync: sync)
                KeepingRow(sync: sync)
            } header: {
                if !isOnly { Text(sync.account.name) }
            }
        }
        if sync.keeping.needsChoice { KeptSection(sync: sync, title: isOnly ? "Kept Downloaded" : "Kept Downloaded from \(sync.account.name)") }
    }
}

/// Whether this Mac's Desktop and Documents are on that server. Not there at
/// all if the server doesn't take them.
private struct FoldersRow: View {
    let sync: Sync
    @State private var isBusy = false
    @State private var problem: String?

    var body: some View {
        if Self.isThere(sync) {
            Toggle("Keep Desktop and Documents here", isOn: Binding(get: { sync.holdsFolders }, set: change))
                .disabled(isBusy)
                .help("They go to My Files, and all your Macs that do this share the same two folders. First move Git repositories and databases elsewhere, as syncing can damage them.")
            if let problem { Text(problem).font(.callout).foregroundStyle(.orange) }
        }
    }

    static func isThere(_ sync: Sync) -> Bool {
        sync.holdsFolders || sync.state == .connected && ![nil, .off].contains(sync.folders?.offer)
    }

    private func change(_ isOn: Bool) {
        (isBusy, problem) = (true, nil)
        Task {
            defer { isBusy = false }
            do { try await sync.keepFolders(isOn) } catch { problem = error.localizedDescription }
        }
    }
}

/// Whether this Mac and the others keep the same folders downloaded. Not there
/// at all if the server is too old to leave a choice.
struct KeepingRow: View {
    let sync: Sync
    private var keeping: KeptFolders { sync.keeping }

    var body: some View {
        if let isOffered = keeping.isOffered {
            Toggle("Sync kept folders with my other Macs", isOn: Binding(get: { keeping.isSynced }, set: { isOn in
                Task { await keeping.sync(isOn, sync.account.server) }
            }))
            .disabled(!isOffered)
            .help(words(isOffered))
        }
    }

    private func words(_ isOffered: Bool) -> String {
        if !isOffered { return "On this server, each Mac has its own. “Keep Downloaded” in Finder is for this Mac only." }
        if keeping.isSynced { return "What you keep downloaded on one is downloaded on all." }
        return "“Keep Downloaded” in Finder is for this Mac only."
    }
}

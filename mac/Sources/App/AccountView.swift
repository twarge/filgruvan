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
    @State private var renaming: Sync?
    @State private var problem: String?

    var body: some View {
        Form {
            if let sync = servers.all.first, servers.all.count == 1 {
                Section {
                    LabeledContent("Name", value: sync.account.user.name)
                    LabeledContent("Email", value: sync.account.user.email)
                    LabeledContent("Server") { Link(sync.account.address.host() ?? "", destination: sync.account.address) }
                    LabeledContent("Name in Finder") {
                        Text(sync.account.name)
                        Button("Rename…") { renaming = sync }
                    }
                    LabeledContent("Status", value: sync.words)
                    if sync.state == .disabled { EnableHint().environment(sync) }
                    FoldersRow(sync: sync)
                    KeepingRow(sync: sync)
                }
                if sync.keeping.needsChoice { KeptSection(sync: sync, title: "Kept Downloaded") }
            } else {
                ForEach(servers.all) { sync in
                    Section {
                        AccountRow(sync: sync, signIn: signIn) { renaming = sync } leave: { leave(sync) }
                        if sync.state == .disabled { EnableHint().environment(sync) }
                        FoldersRow(sync: sync)
                        KeepingRow(sync: sync)
                    }
                    if sync.keeping.needsChoice { KeptSection(sync: sync, title: "Kept Downloaded from \(sync.account.name)") }
                }
            }
            Section {
                Toggle("Open at login", isOn: Binding(get: { login.isOn }, set: login.set))
                Text(login.problem ?? "Changes made elsewhere reach this Mac while Filer is open.")
                    .font(.callout)
                    .foregroundStyle(.secondary)
            }
            Section { NoticesRow() }
            if hasSilentWarnings {
                Section {
                    LabeledContent("Finder’s warnings") {
                        Button("Show Again") {
                            Warnings().showAll()
                            hasSilentWarnings = false
                        }
                    }
                    Text("Some that say when a move changes who can see your files are turned off.")
                        .font(.callout)
                        .foregroundStyle(.secondary)
                }
            }
            Section {
                if let problem { Text(problem).foregroundStyle(.orange) } else if let note { Text(note).foregroundStyle(.secondary) }
                HStack {
                    Button("Add Server…") { signIn("") }
                    Spacer()
                    if let sync = servers.all.first, servers.all.count == 1 { Button("Sign Out…") { leave(sync) } }
                }
            }
        }
        .formStyle(.grouped)
        .sheet(item: $renaming) { RenameView(sync: $0, text: $0.account.name) }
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

/// One of several.
private struct AccountRow: View {
    let sync: Sync
    let signIn: (String) -> Void
    let rename: () -> Void
    let leave: () -> Void

    var body: some View {
        HStack {
            VStack(alignment: .leading, spacing: 2) {
                Link(destination: sync.account.address) { Text(sync.account.name).multilineTextAlignment(.leading) }.font(.headline)
                if sync.account.fullName != sync.account.name { Text(sync.account.typed).foregroundStyle(.secondary) }
                Text([sync.account.user.name, sync.account.user.email].filter { !$0.isEmpty }.joined(separator: ", "))
                    .foregroundStyle(.secondary)
                Text(sync.words).foregroundStyle(sync.needsAttention ? Color.orange : .secondary)
            }
            .font(.callout)
            Spacer()
            if sync.state == .ended {
                Button("Sign In…") { signIn(sync.account.typed) }
                Button("Remove", action: leave)
            } else {
                VStack(alignment: .trailing) {
                    Button("Rename…", action: rename)
                    Button("Sign Out…", action: leave)
                }
            }
        }
    }
}

/// Whether this Mac's Desktop and Documents are on that server. Not there at
/// all if the server doesn't take them.
private struct FoldersRow: View {
    let sync: Sync
    @State private var isBusy = false
    @State private var problem: String?

    var body: some View {
        if sync.holdsFolders || sync.state == .connected && ![nil, .off].contains(sync.folders?.offer) {
            Toggle("Keep Desktop and Documents here", isOn: Binding(get: { sync.holdsFolders }, set: change)).disabled(isBusy)
            Text(problem ?? "They go to My Files, and all your Macs that do this share the same two folders. First move Git repositories and databases elsewhere, as syncing can damage them.")
                .font(.callout)
                .foregroundStyle(problem == nil ? Color.secondary : .orange)
        }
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
        if let isOffered = keeping.isOffered, sync.state != .ended {
            Toggle("Sync kept folders with my other Macs", isOn: Binding(get: { keeping.isSynced }, set: { isOn in
                Task { await keeping.sync(isOn, sync.account.server) }
            }))
            .disabled(!isOffered)
            Text(words(isOffered)).font(.callout).foregroundStyle(.secondary)
        }
    }

    private func words(_ isOffered: Bool) -> String {
        if !isOffered { return "On this server, each Mac has its own. “Keep Downloaded” in Finder is for this Mac only." }
        if keeping.isSynced { return "What you keep downloaded on one is downloaded on all." }
        return "“Keep Downloaded” in Finder is for this Mac only."
    }
}

/// Changes the name of a server's drive in Finder.
struct RenameView: View {
    let sync: Sync
    @State var text: String
    @Environment(Servers.self) private var servers
    @Environment(\.dismiss) private var dismiss
    @State private var problem: String?
    @State private var isBusy = false

    var body: some View {
        VStack(alignment: .leading, spacing: 12) {
            Text("Name in Finder").font(.headline)
            TextField("Name", text: $text).textFieldStyle(.roundedBorder).labelsHidden().onSubmit(rename)
            Text("Finder puts “Filer” in front of it, and shows only that while there is one server. The drive’s folder on this Mac is renamed too. Apps and scripts that remember its path may have to be shown the new one.")
                .font(.callout)
                .foregroundStyle(.secondary)
                .fixedSize(horizontal: false, vertical: true)
            if let problem { Text(problem).foregroundStyle(.orange).fixedSize(horizontal: false, vertical: true) }
            HStack {
                Button("Use Default") { text = servers.ownName(of: sync) }
                Spacer()
                Button("Cancel", role: .cancel) { dismiss() }.keyboardShortcut(.cancelAction)
                Button("Rename", action: rename).keyboardShortcut(.defaultAction)
            }
        }
        .padding(20)
        .frame(width: 360)
        .disabled(isBusy)
        .interactiveDismissDisabled(isBusy)
    }

    private func rename() {
        guard !isBusy else { return }
        (problem, isBusy) = (nil, true)
        Task {
            defer { isBusy = false }
            do {
                try await servers.rename(sync, to: text)
                dismiss()
            } catch {
                problem = error.localizedDescription
            }
        }
    }
}

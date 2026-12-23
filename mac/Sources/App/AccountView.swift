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
                SignInView(text: adding, isMore: true) { note = $0; self.adding = nil }
            } else if servers.all.isEmpty {
                SignInView(text: UserDefaults.standard.string(forKey: "address") ?? "") { _ in }
            } else if let sync = servers.all.first, servers.all.count == 1, sync.state == .ended {
                SignInView(text: sync.account.typed, isOver: true) { _ in }
            } else {
                AccountsView(note: note) { adding = $0; note = nil }
            }
        }
        .frame(width: 400)
        .fixedSize(horizontal: false, vertical: true)
    }
}

private extension Account {
    /// The address as someone would type it.
    var typed: String { address.scheme == "https" ? address.absoluteString.replacing("https://", with: "") : address.absoluteString }
}

private struct SignInView: View {
    @State var text: String
    /// Whether there are other accounts to go back to.
    var isMore = false
    /// Whether the server ended the session.
    var isOver = false
    /// Hears that it is done, and what there is to say about it.
    let done: (String?) -> Void
    @Environment(Servers.self) private var servers
    @Environment(\.webAuthenticationSession) private var browser
    @State private var problem: String?
    @State private var isBusy = false

    var body: some View {
        VStack(spacing: 14) {
            Image(nsImage: NSApp.applicationIconImage).resizable().frame(width: 80, height: 80)
            Text(isMore ? "Sign In to Another Server" : "Sign In to Filgruvan").font(.title2.bold())
            Text(words)
                .foregroundStyle(.secondary)
            TextField("Server", text: $text, prompt: Text(verbatim: "files.example.com"))
                .textFieldStyle(.roundedBorder)
                .labelsHidden()
                .accessibilityLabel("Server address")
                .onSubmit(signIn)
            if let problem {
                Label(problem, systemImage: "exclamationmark.triangle.fill")
                    .foregroundStyle(.orange)
                    .fixedSize(horizontal: false, vertical: true)
            }
            Button(action: signIn) {
                Text("Continue in Browser").frame(maxWidth: .infinity)
            }
            .buttonStyle(.borderedProminent)
            .controlSize(.large)
            .disabled(isBusy || text.isEmpty)
            if isMore { Button("Cancel", role: .cancel) { done(nil) }.keyboardShortcut(.cancelAction) }
        }
        .multilineTextAlignment(.center)
        .padding(28)
    }

    private var words: String {
        if isOver { return "The server ended this Mac’s session. Sign in to get your files back." }
        return isMore ? "Its files get a place of their own in Finder." : "Your files will appear in Finder."
    }

    private func signIn() {
        guard !isBusy else { return }
        guard let address = Server.address(from: text) else {
            problem = "That isn’t a server address. It should look like files.example.com."
            return
        }
        (problem, isBusy) = (nil, true)
        Task {
            defer { isBusy = false }
            do {
                let server = Server(address: address)
                // Better to hear about a typo here than on a browser's error page.
                guard try await server.isThere() else {
                    problem = "There is no Filgruvan server at that address."
                    return
                }
                let asked = Server.SignIn(server, name: Host.current().localizedName ?? "Mac")
                let callback = try await browser.authenticate(using: asked.url, callback: .customScheme("filgruvan"), additionalHeaderFields: [:])
                let account = try await asked.finish(server, callback)
                let isNew = try await servers.use(account)
                UserDefaults.standard.set(text, forKey: "address")
                done(isNew ? nil : "This Mac was already signed in there as \(account.user.name). To add someone else, sign out in the browser first.")
            } catch ASWebAuthenticationSessionError.canceledLogin {
                // Their own choice needs no comment.
            } catch {
                problem = error.localizedDescription
            }
        }
    }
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
                }
            } else {
                ForEach(servers.all) { sync in
                    Section {
                        AccountRow(sync: sync, signIn: signIn) { renaming = sync } leave: { leave(sync) }
                        if sync.state == .disabled { EnableHint().environment(sync) }
                    }
                }
            }
            Section {
                Toggle("Open at login", isOn: Binding(get: { login.isOn }, set: login.set))
                Text(login.problem ?? "Changes made elsewhere reach this Mac while Filgruvan is open.")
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
            servers.all.count == 1 ? "Sign out of Filgruvan?" : "Sign out of \(leaving?.account.fullName ?? "")?",
            isPresented: Binding(get: { leaving != nil }, set: { if !$0 { leaving = nil } }), presenting: leaving
        ) { sync in
            Button("Sign Out") { signOut(sync) }
        } message: { _ in
            Text("Your files stay on the server and leave this Mac. Changes that haven’t been uploaded are kept in a folder here.")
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

/// Whether to hear of things when no window is open.
private struct NoticesRow: View {
    @State private var isOn = SystemNotifier.isOn
    @State private var isRefused = false
    @Environment(\.openURL) private var openURL

    var body: some View {
        Toggle("Notifications", isOn: $isOn)
            .onChange(of: isOn) { SystemNotifier.isOn = isOn }
            .task { if Bundle.main.bundleURL.pathExtension == "app" { isRefused = await SystemNotifier.isRefused() } }
        if isOn, isRefused {
            LabeledContent("macOS doesn’t let Filgruvan show any.") {
                Button("Open Settings…") { openURL(URL(string: "x-apple.systempreferences:com.apple.Notifications-Settings.extension")!) }
            }
        } else {
            Text("When a folder is shared with you, or files need your attention.")
                .font(.callout)
                .foregroundStyle(.secondary)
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
            Text("Finder puts “Filgruvan” in front of it, and shows only that while there is one server. The drive’s folder on this Mac is renamed too. Apps and scripts that remember its path may have to be shown the new one.")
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

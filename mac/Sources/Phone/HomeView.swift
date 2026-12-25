import AuthenticationServices
import SwiftUI

/// Every server that this device is signed in to.
struct HomeView: View {
    @Environment(Servers.self) private var servers
    /// Where to sign in while there are other accounts. Empty for a new one.
    @State private var adding: Address?
    @State private var note: String?

    private struct Address: Identifiable { let id: String }

    var body: some View {
        NavigationStack {
            Group {
                if servers.all.isEmpty, servers.problem == nil {
                    ScrollView { SignInView(SignIn.last) { _ in } }
                } else {
                    list
                }
            }
            .navigationTitle(servers.all.isEmpty ? "" : "Filer")
            .navigationDestination(for: String.self) { id in
                if let sync = servers.all.first(where: { $0.id == id }) { AccountPage().environment(sync) }
            }
        }
        .sheet(item: $adding) { address in
            NavigationStack {
                ScrollView {
                    SignInView(address.id, isMore: true) {
                        note = $0
                        adding = nil
                    }
                }
                .toolbar { ToolbarItem(placement: .cancellationAction) { Button("Cancel") { adding = nil } } }
            }
        }
    }

    private var list: some View {
        List {
            if let problem = servers.problem { Section { Label(problem, systemImage: "exclamationmark.triangle.fill").foregroundStyle(.orange) } }
            ForEach(servers.all) { sync in
                Section {
                    NavigationLink(value: sync.id) { ServerRow().environment(sync) }
                    if sync.state == .ended {
                        Button("Sign In Again…") { adding = Address(id: sync.account.typed) }
                    } else {
                        Button("Open in Files", systemImage: "folder") { Task { await sync.openInFinder() } }
                    }
                } footer: {
                    if sync.state == .disabled { Text("In the Files app, tap Browse, then Filer, and turn it on. iOS asks this once.") }
                }
            }
            Section { ElsewhereRows { adding = Address(id: $0) } }
            Section { ElsewhereToggle() }
            Section {
                NoticesRow()
            } footer: {
                if let note { Text(note) }
            }
        }
        .toolbar { Button("Add Server", systemImage: "plus") { adding = Address(id: "") } }
        .refreshable { for sync in servers.active { await sync.tryAgain() } }
    }
}

private struct ServerRow: View {
    @Environment(Sync.self) private var sync
    @ScaledMetric(relativeTo: .title2) private var scale = 1.7

    var body: some View {
        HStack(spacing: 14) {
            DriveIcon(status: sync.status, scale: scale)
            VStack(alignment: .leading, spacing: 2) {
                Text(sync.account.name).font(.headline)
                Text(sync.account.user.name).font(.subheadline).foregroundStyle(.secondary)
                Text(sync.words).font(.subheadline).foregroundStyle(sync.needsAttention ? Color.orange : .secondary)
            }
        }
        .padding(.vertical, 4)
        .accessibilityElement(children: .combine)
    }
}

/// One account: what isn't synced, and signing out.
private struct AccountPage: View {
    @Environment(Servers.self) private var servers
    @Environment(Sync.self) private var sync
    @Environment(\.dismiss) private var dismiss
    @State private var isLeaving = false
    @State private var isBusy = false
    @State private var problem: String?
    /// What signing out would lose.
    @State private var unsent: Unsent?

    var body: some View {
        List {
            Section {
                LabeledContent("Name", value: sync.account.user.name)
                LabeledContent("Email", value: sync.account.user.email)
                LabeledContent("Status", value: sync.words)
                Link("Open on the Web", destination: sync.account.address)
            }
            items("Not Synced", sync.pending.filter(\.isStuck))
            items("Waiting", sync.pending.filter { !$0.isStuck })
            Section {
                Button(sync.isGone ? "Remove" : "Sign Out…", role: .destructive) { if sync.isGone { leave() } else { isLeaving = true } }
                    .disabled(isBusy)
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
            } footer: {
                if let problem { Text(problem).foregroundStyle(.orange) }
            }
        }
        .navigationTitle(sync.account.name)
        .navigationBarTitleDisplayMode(.inline)
        // The system tells of changes, but not always at once.
        .task {
            while !Task.isCancelled {
                await sync.lookAtPending()
                try? await Task.sleep(for: .seconds(3))
            }
        }
    }

    @ViewBuilder private func items(_ title: LocalizedStringKey, _ items: [Pending]) -> some View {
        if !items.isEmpty {
            Section(title) {
                ForEach(items.prefix(100)) { item in
                    VStack(alignment: .leading, spacing: 2) {
                        Text(item.name).lineLimit(1).truncationMode(.middle)
                        if let problem = item.problem {
                            Text(problem).font(.footnote).foregroundStyle(item.isStuck ? Color.orange : .secondary)
                        }
                    }
                }
                if items.count > 100 { Text("And \(items.count - 100) more").foregroundStyle(.secondary) }
            }
        }
    }

    private func leave(mayLose: Bool = false) {
        isBusy = true
        Task {
            defer { isBusy = false }
            do {
                try await servers.signOut(sync, mayLose: mayLose)
                dismiss()
            } catch let error as Unsent {
                unsent = error
            } catch {
                problem = error.localizedDescription
            }
        }
    }
}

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

import AuthenticationServices
import SwiftUI

/// Signing in, and what there is to know and change once signed in.
struct AccountView: View {
    @Environment(Sync.self) private var sync

    var body: some View {
        Group {
            if let account = sync.account { SignedInView(account: account) } else { SignInView() }
        }
        .frame(width: 400)
        .fixedSize(horizontal: false, vertical: true)
    }
}

private struct SignInView: View {
    @Environment(Sync.self) private var sync
    @Environment(\.webAuthenticationSession) private var browser
    @AppStorage("address") private var text = ""
    @State private var problem: String?
    @State private var isBusy = false

    var body: some View {
        VStack(spacing: 14) {
            Image(nsImage: NSApp.applicationIconImage).resizable().frame(width: 80, height: 80)
            Text("Sign In to Filgruvan").font(.title2.bold())
            Text(sync.state == .ended ? "The server ended this Mac’s session. Sign in to get your files back." : "Your files will appear in Finder.")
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
        }
        .multilineTextAlignment(.center)
        .padding(28)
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
                struct Health: Decodable {}
                try await server.call("GET", "/healthz", as: Health.self)
                let asked = Server.SignIn(server, name: Host.current().localizedName ?? "Mac")
                let callback = try await browser.authenticate(using: asked.url, callback: .customScheme("filgruvan"), additionalHeaderFields: [:])
                try await sync.use(asked.finish(server, callback))
            } catch ASWebAuthenticationSessionError.canceledLogin {
                // Their own choice needs no comment.
            } catch {
                problem = error is DecodingError ? "There is no Filgruvan server at that address." : error.localizedDescription
            }
        }
    }
}

private struct SignedInView: View {
    let account: Account
    @Environment(Sync.self) private var sync
    @State private var login = LoginItem()
    @State private var isLeaving = false
    @State private var problem: String?

    var body: some View {
        Form {
            Section {
                LabeledContent("Name", value: account.user.name)
                LabeledContent("Email", value: account.user.email)
                LabeledContent("Server") { Link(account.address.host() ?? "", destination: account.address) }
                LabeledContent("Status", value: sync.state.words)
                if sync.state == .disabled { EnableHint() }
            }
            Section {
                Toggle("Open at login", isOn: Binding(get: { login.isOn }, set: login.set))
                Text(login.problem ?? "Changes made elsewhere reach this Mac while Filgruvan is open.")
                    .font(.callout)
                    .foregroundStyle(.secondary)
            }
            Section {
                HStack {
                    if let problem { Text(problem).foregroundStyle(.orange) }
                    Spacer()
                    Button("Sign Out…") { isLeaving = true }
                }
            }
        }
        .formStyle(.grouped)
        .confirmationDialog("Sign out of Filgruvan?", isPresented: $isLeaving) {
            Button("Sign Out") {
                Task {
                    do { try await sync.signOut() } catch { problem = error.localizedDescription }
                }
            }
        } message: {
            Text("Your files stay on the server and leave this Mac. Changes that haven’t been uploaded are kept in a folder here.")
        }
    }
}

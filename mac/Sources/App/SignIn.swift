import AuthenticationServices
import Observation
import SwiftUI

/// Signing in to a server, through a browser.
@MainActor @Observable
final class SignIn {
    var text: String
    private(set) var problem: String?
    private(set) var isBusy = false

    init(_ text: String) { self.text = text }

    /// The address that was last signed in to.
    static var last: String { UserDefaults.standard.string(forKey: "address") ?? "" }

    /// `done` hears what there is to say about it, if anything.
    func start(_ servers: Servers, _ browser: WebAuthenticationSession, done: @escaping (String?) -> Void) {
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
                let asked = Server.SignIn(server, name: Here.name)
                let callback = try await browser.authenticate(using: asked.url, callback: .customScheme("filgruvan"), additionalHeaderFields: [:])
                let account = try await asked.finish(server, callback)
                let isNew = try await servers.use(account)
                UserDefaults.standard.set(text, forKey: "address")
                done(isNew ? nil : "\(Here.device.prefix(1).uppercased() + Here.device.dropFirst()) was already signed in there as \(account.user.name). To add someone else, sign out in the browser first.")
            } catch ASWebAuthenticationSessionError.canceledLogin {
                // Their own choice needs no comment.
            } catch {
                problem = error.localizedDescription
            }
        }
    }
}

/// How it goes, for a list of servers that it began in.
struct SigningIn: View {
    let signIn: SignIn

    var body: some View {
        if signIn.isBusy {
            HStack(spacing: 8) {
                ProgressView().controlSize(.small)
                Text("Signing in to \(signIn.text)…").foregroundStyle(.secondary).lineLimit(1).truncationMode(.middle)
            }
        } else if let problem = signIn.problem {
            Label(problem, systemImage: "exclamationmark.triangle.fill").foregroundStyle(.orange)
        }
    }
}

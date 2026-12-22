import SwiftUI

/// The window behind *Share with…* in Finder.
struct ShareView: View {
    @Environment(Servers.self) private var servers
    @State private var sharing: Sharing?

    var body: some View {
        VStack(alignment: .leading, spacing: 14) {
            if let sharing {
                if servers.active.count > 1, let sync = servers.sharingOn {
                    Text(sync.account.fullName).font(.callout).foregroundStyle(.secondary)
                }
                SharedFolder(sharing: sharing)
            } else {
                Text("This Mac isn’t signed in to the server that this folder is on.")
            }
        }
        .padding(20)
        .frame(width: 440, alignment: .leading)
        // Again when another folder is asked for, or someone else signs in.
        .task(id: [servers.sharingOn?.id, servers.sharingOn?.account.token, servers.toShare.map { "\($0.turn)" }]) {
            guard let server = servers.sharingOn?.account.server, let wish = servers.toShare else { return sharing = nil }
            let new = Sharing(server: server)
            sharing = new
            await new.open(wish.item)
        }
    }
}

struct SharedFolder: View {
    @Bindable var sharing: Sharing
    @Environment(\.dismiss) private var dismiss
    @State private var isLeaving = false

    var body: some View {
        if let folder = sharing.folder { Text(sharing.shares?.canShare == false ? folder.name : "Share “\(folder.name)”").font(.headline).lineLimit(2) }
        if let shares = sharing.shares {
            if shares.canShare { Editor(sharing: sharing, shares: shares) } else { about(shares) }
        } else if sharing.problem == nil {
            ProgressView().controlSize(.small)
        }
        if let problem = sharing.problem { Label(problem, systemImage: "exclamationmark.triangle").foregroundStyle(.red) }
        HStack {
            if let shares = sharing.shares, !shares.canShare, let own = shares.grants.first, let name = sharing.folder?.name {
                Button("Leave…") { isLeaving = true }
                    .confirmationDialog("Leave “\(name)”?", isPresented: $isLeaving) {
                        Button("Leave", role: .destructive) {
                            Task {
                                await sharing.set(own.person, nil)
                                if sharing.hasLeft { dismiss() }
                            }
                        }
                    } message: {
                        Text("You won’t see it any more, unless \(shares.home.name) shares it with you again. Nothing in it is deleted.")
                    }
            }
            Spacer()
            // While typing a name, Return chooses who was found.
            Button("Done") { dismiss() }.keyboardShortcut(sharing.text.isEmpty ? .defaultAction : nil)
        }
    }

    private func about(_ shares: Shares) -> some View {
        Text("Shared by \(shares.home.name). You \(sharing.folder?.role == .editor ? "can view and change what is in it" : "can view it"). Only those who can change the space it is in can share it.")
            .fixedSize(horizontal: false, vertical: true)
    }
}

private struct Editor: View {
    @Bindable var sharing: Sharing
    let shares: Shares

    var body: some View {
        HStack {
            TextField("Share with", text: $sharing.text, prompt: Text("Name, email address or group"))
                .labelsHidden()
                .textFieldStyle(.roundedBorder)
                .task(id: sharing.text) { await sharing.look() }
                .onSubmit { if let first = sharing.found?.first { Task { await sharing.share(with: first) } } }
            RolePicker(label: "What they can do", role: $sharing.role)
        }
        if let found = sharing.found {
            VStack(alignment: .leading, spacing: 2) {
                ForEach(found) { person in
                    Button { Task { await sharing.share(with: person) } } label: {
                        Row(person: person, more: person.more) { Image(systemName: "plus.circle").foregroundStyle(.tint) }.contentShape(.rect)
                    }
                    .buttonStyle(.plain)
                    .accessibilityLabel("Share with \(person.name)")
                }
                if found.isEmpty {
                    Text("Nobody else found. People can be chosen once they have signed in to Filgruvan.")
                        .font(.callout).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
                }
            }
        }
        Divider()
        ScrollView {
            VStack(alignment: .leading, spacing: 8) {
                Row(person: Person(kind: shares.home.owner == nil ? .local : .user, principal: "", name: shares.home.name), more: "") {
                    Text(shares.home.owner == nil ? "Shared space" : "Owner").foregroundStyle(.secondary)
                }
                ForEach(shares.inherited) { grant in
                    Row(person: grant.person, more: grant.through.map { "through “\($0)”" } ?? "") { Text(grant.role.words).foregroundStyle(.secondary) }
                }
                ForEach(shares.grants) { grant in
                    Row(person: grant.person, more: grant.person.more) {
                        RolePicker(label: "What \(grant.name) can do", role: Binding(get: { grant.role }, set: { role in Task { await sharing.set(grant.person, role) } }))
                        Button("Stop sharing with \(grant.name)", systemImage: "xmark") { Task { await sharing.set(grant.person, nil) } }
                            .labelStyle(.iconOnly)
                            .buttonStyle(.borderless)
                            .help("Stop sharing with \(grant.name)")
                    }
                }
            }
        }
        .frame(maxHeight: 260)
        .fixedSize(horizontal: false, vertical: true)
        Text("This covers everything in the folder. Whoever can edit can also rename it, but not move, delete or share it.")
            .font(.callout).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
    }
}

private struct RolePicker: View {
    let label: String
    @Binding var role: Item.Role

    var body: some View {
        Picker(label, selection: $role) {
            ForEach([Item.Role.viewer, .editor], id: \.self) { Text($0.words) }
        }
        .labelsHidden()
        .fixedSize()
    }
}

private struct Row<Trailing: View>: View {
    let person: Person
    let more: String
    @ViewBuilder let trailing: Trailing

    var body: some View {
        HStack {
            Image(systemName: person.symbol).frame(width: 20).foregroundStyle(.secondary)
            Text("\(person.name) \(Text(more).foregroundStyle(.secondary))").lineLimit(1)
            Spacer()
            trailing
        }
        .frame(minHeight: 24)
    }
}

extension Item.Role {
    var words: String { self == .editor ? "Can edit" : "Can view" }
}

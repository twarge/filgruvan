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
                    Text("Nobody else found. People can be chosen once they have signed in.")
                        .font(.callout).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
                }
            }
        }
        Divider()
        ScrollView {
            VStack(alignment: .leading, spacing: 8) {
                if shares.home.owner == nil {
                    Row(before: "Shared from:", person: Person(kind: .local, principal: "", name: shares.home.name), more: "") {}
                } else {
                    Row(person: Person(kind: .user, principal: "", name: shares.home.name), more: "") { Text("Owner").foregroundStyle(.secondary) }
                }
                ForEach(shares.inherited) { grant in
                    Row(before: "Already shared with:", person: grant.person, more: shares.way(of: grant).map { "through “\($0)”" } ?? "") { Text(grant.role.words).foregroundStyle(.secondary) }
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
        if let links = sharing.links {
            Divider()
            LinksSection(sharing: sharing, links: links)
        }
    }
}

/// The public links to the folder. More can be changed on the web.
private struct LinksSection: View {
    let sharing: Sharing
    let links: PublicLinks
    @State private var isMaking = false
    @State private var isWorking = false
    @State private var hasPassword = false
    @State private var password = ""
    @State private var ends = true
    @State private var day = Date.now
    @State private var toEnd: PublicLink?

    private var last: Date? { links.rules.days.map { Date.now.addingTimeInterval(Double($0) * 86_400) } }

    var body: some View {
        ForEach(links.links) { link in
            HStack {
                Image(systemName: "globe").frame(width: 20).foregroundStyle(.secondary)
                Text("\(link.name) \(Text(link.more).foregroundStyle(.secondary))").lineLimit(1).help(link.more)
                Spacer()
                Button("Turn off \(link.name)", systemImage: "xmark") { toEnd = link }
                    .labelStyle(.iconOnly).buttonStyle(.borderless).help("Turn off this link")
            }
            .frame(minHeight: 24)
        }
        .confirmationDialog("Turn off this public link?", isPresented: Binding(get: { toEnd != nil }, set: { if !$0 { toEnd = nil } }), presenting: toEnd) { link in
            Button("Turn Off", role: .destructive) { Task { await sharing.turnOff(link) } }
        } message: { _ in
            Text("Whoever has it can’t open it any more. This can’t be undone, but you can make a new link.")
        }
        if let address = sharing.address {
            HStack {
                Text("The new link is copied. It can’t be shown again later.").fixedSize(horizontal: false, vertical: true)
                Spacer()
                Button("Copy Again") { Here.copy(address) }
            }
        }
        if isMaking {
            Text("Whoever has the link can see and download all that is in the folder, without an account. So can those they pass it on to.")
                .font(.callout).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
            HStack {
                Toggle("Ask for a password", isOn: $hasPassword).disabled(links.rules.password)
                if hasPassword { TextField("Password", text: $password, prompt: Text("At least 8 characters")).labelsHidden().textFieldStyle(.roundedBorder) }
            }
            HStack {
                Toggle("Stop working after", isOn: $ends).disabled(last != nil)
                if ends { DatePicker("Last day", selection: $day, in: Date.now...(last ?? .distantFuture), displayedComponents: .date).labelsHidden() }
            }
            HStack {
                Spacer()
                Button("Cancel") { isMaking = false }
                Button("Make and Copy Link") {
                    isWorking = true
                    Task {
                        await sharing.publish(password: hasPassword ? password : nil, until: ends ? day : nil)
                        isWorking = false
                        guard sharing.problem == nil, let address = sharing.address else { return }
                        Here.copy(address)
                        isMaking = false
                    }
                }
                .disabled(isWorking || (hasPassword && password.count < 8))
            }
        } else {
            Button("New Public Link…") {
                (hasPassword, password, ends) = (links.rules.password, "", true)
                day = min(last ?? .distantFuture, Date.now.addingTimeInterval(30 * 86_400))
                isMaking = true
            }
        }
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
    var before = ""
    let person: Person
    let more: String
    @ViewBuilder let trailing: Trailing

    var body: some View {
        HStack {
            Image(systemName: person.symbol).frame(width: 20).foregroundStyle(.secondary)
            Text("\(Text(before.isEmpty ? "" : "\(before) ").foregroundStyle(.secondary))\(person.name) \(Text(more).foregroundStyle(.secondary))")
                .lineLimit(1)
                .help([before, person.name, more].filter { !$0.isEmpty }.joined(separator: " "))
            Spacer()
            trailing
        }
        .frame(minHeight: 24)
    }
}

extension Item.Role {
    var words: String { self == .editor ? "Can edit" : "Can view" }
}

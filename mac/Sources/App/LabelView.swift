import SwiftUI

/// The window behind *Label…* in Finder.
struct LabelView: View {
    @Environment(Servers.self) private var servers
    @State private var labelling: Labelling?

    var body: some View {
        VStack(alignment: .leading, spacing: 14) {
            if let labelling {
                if servers.active.count > 1, let sync = servers.labellingOn {
                    Text(sync.account.fullName).font(.callout).foregroundStyle(.secondary)
                }
                LabelChoice(labelling: labelling)
            } else {
                Text("This Mac isn’t signed in to the server that this is on.")
            }
        }
        .padding(20)
        .frame(width: 400, alignment: .leading)
        // Again when something else is asked for, or someone else signs in.
        .task(id: [servers.labellingOn?.id, servers.labellingOn?.account.token, servers.toLabel.map { "\($0.turn)" }]) {
            guard let server = servers.labellingOn?.account.server, let wish = servers.toLabel else { return labelling = nil }
            let new = Labelling(server: server)
            labelling = new
            await new.open(wish.item)
        }
    }
}

private struct LabelChoice: View {
    @Bindable var labelling: Labelling
    @Environment(\.dismiss) private var dismiss
    @State private var isSaving = false

    var body: some View {
        if let item = labelling.item {
            Text("Label “\(item.name)”").font(.headline).lineLimit(2)
            Picker("Label", selection: $labelling.choice) {
                Text("None").tag(String?.none)
                ForEach(labelling.labels, id: \.self) { Text($0).tag(Optional($0)) }
            }
            .pickerStyle(.radioGroup)
            .labelsHidden()
            .disabled(labelling.isFixed)
            Text(words(for: item)).font(.callout).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
        } else if labelling.problem == nil {
            ProgressView().controlSize(.small)
        }
        if let problem = labelling.problem {
            Label(problem, systemImage: "exclamationmark.triangle").foregroundStyle(.red).fixedSize(horizontal: false, vertical: true)
        }
        HStack {
            Spacer()
            Button(labelling.isFixed ? "Done" : "Cancel", role: .cancel) { dismiss() }.keyboardShortcut(.cancelAction)
            if !labelling.isFixed {
                Button("Save") {
                    isSaving = true
                    Task {
                        await labelling.save()
                        isSaving = false
                        if labelling.isDone { dismiss() }
                    }
                }
                .keyboardShortcut(.defaultAction)
                .disabled(isSaving || labelling.choice == labelling.item?.label)
            }
        }
    }

    private func words(for item: Item) -> String {
        if item.role == .viewer { return "You can view this, but not change it." }
        if labelling.isFixed { return "Only those who decide with whom this is shared can take its label away." }
        if labelling.choice == nil, item.label != nil {
            return "\(item.kind.isFolder ? "It goes from everything in the folder too. " : "")Public links can show it again."
        }
        let all = item.kind.isFolder ? "It counts for everything in the folder, also what is added later. " : ""
        return "\(all)A label shows that something isn’t for everyone. Public links never show what has one."
    }
}

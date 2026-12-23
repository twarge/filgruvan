import AppIntents

/// A file or folder, as Siri and Shortcuts know it. It is looked up on the
/// server each time, so no list of names is kept on this device or given to
/// the system.
struct FileEntity: AppEntity {
    static let typeDisplayRepresentation = TypeDisplayRepresentation(name: "File or Folder", numericFormat: "\(placeholder: .int) files and folders")
    static let defaultQuery = FileQuery()

    /// The account and the item, as in a shortcut that names this one.
    let id: String

    @Property(title: "Name") var name: String
    @Property(title: "Folder") var folder: String
    @Property(title: "Drive") var drive: String
    @Property(title: "Is Folder") var isFolder: Bool
    @Property(title: "Size") var size: Measurement<UnitInformationStorage>
    @Property(title: "Date Modified") var modified: Date
    @Property(title: "Link") var link: URL

    let server: String
    let item: String
    private let symbol: String

    init(_ found: Found, _ address: Server) {
        (server, item, id) = (found.server, found.item.id, "\(found.server)/\(found.item.id)")
        symbol = found.item.kind.isFolder ? "folder" : "doc"
        name = found.item.name
        folder = found.path.dropLast().map(\.name).joined(separator: " › ")
        drive = found.drive
        isFolder = found.item.kind.isFolder
        size = Measurement(value: Double(found.item.size), unit: .bytes)
        modified = Date(milliseconds: found.item.modified)
        link = address.url("/open/\(found.item.id)")
    }

    /// The account and the item of an `id`. Someone may have made it up.
    static func parts(of id: String) -> (server: String, item: String)? {
        let parts = id.split(separator: "/", omittingEmptySubsequences: false).map(String.init)
        guard parts.count == 2, !parts[0].isEmpty, parts[1].count == 32, parts[1].allSatisfy(\.isHexDigit) else { return nil }
        return (parts[0], parts[1])
    }

    var displayRepresentation: DisplayRepresentation {
        DisplayRepresentation(title: "\(name)", subtitle: "\(folder.isEmpty ? drive : folder)", image: .init(systemName: symbol))
    }
}

struct FileQuery: EntityStringQuery {
    @Dependency private var servers: Servers

    func entities(matching string: String) async throws -> [FileEntity] { try await servers.entities(servers.find(string).found) }

    func entities(for ids: [String]) async throws -> [FileEntity] {
        var found: [Found] = []
        for id in ids {
            if let (server, item) = FileEntity.parts(of: id), let one = try await servers.look(up: item, on: server) { found.append(one) }
        }
        return await servers.entities(found)
    }

    func suggestedEntities() async throws -> [FileEntity] { try await servers.entities(servers.tops()) }
}

/// Outside a shortcut of someone's own, the system lets people choose only from
/// what an app suggests, never by name. So some actions take a name and look
/// it up themselves. It has to be required, as iOS lets no other ask questions.
extension IntentParameter where Value == FileEntity? {
    @MainActor func ask(for name: String, _ servers: Servers) async throws -> FileEntity {
        let finds = try await servers.find(name)
        guard !finds.found.isEmpty else { throw Refusal(words: FindFiles.words(finds, for: name)) }
        let exact = finds.found.filter { $0.rank(for: name) == 0 }
        let meant = servers.entities(exact.count == 1 ? exact : Array(finds.found.prefix(20)))
        if meant.count == 1 { return meant[0] }
        return try await requestDisambiguation(among: meant, dialog: "Which one?")
    }
}

extension Servers {
    func entities(_ found: [Found]) -> [FileEntity] {
        found.compactMap { one in active.first { $0.id == one.server }.map { FileEntity(one, $0.account.server) } }
    }
}

/// Siri says these, and Shortcuts shows them.
extension Refusal: CustomLocalizedStringResourceConvertible {
    var localizedStringResource: LocalizedStringResource { "\(words)" }
}

// MARK: - What Siri and Shortcuts can do

struct FindFiles: AppIntent {
    static let title: LocalizedStringResource = "Find Files"
    static let description = IntentDescription("Finds files and folders by name, also those that aren’t on this device.", resultValueName: "Files")
    /// Names of files are nothing for whoever picks up a locked device.
    static let authenticationPolicy = IntentAuthenticationPolicy.requiresAuthentication
    static var parameterSummary: some ParameterSummary { Summary("Find files named \(\.$text)") }

    @Parameter(title: "Name", requestValueDialog: "What’s the file called?") var text: String
    @Dependency private var servers: Servers

    func perform() async throws -> some IntentResult & ReturnsValue<[FileEntity]> & ProvidesDialog {
        let finds = try await servers.find(text)
        return .result(value: await servers.entities(finds.found), dialog: "\(Self.words(finds, for: text))")
    }

    static func words(_ finds: Servers.Finds, for text: String) -> String {
        let names = finds.found.prefix(3).map { "“\($0.item.name)”" }
        let words = switch finds.found.count {
        case 0: "Nothing named “\(text)” was found."
        case 1: "Found \(names[0])."
        case 2...3: "Found \(names.formatted(.list(type: .and)))."
        default: "Found \(finds.found.count), such as \(names.formatted(.list(type: .and)))."
        }
        return finds.silent.isEmpty ? words : "\(words) \(Servers.unreachable(finds.silent))"
    }
}

struct OpenFile: OpenIntent {
    static let title: LocalizedStringResource = "Open File"
    static let description = IntentDescription("Opens a file or folder, and downloads it if it isn’t on this device.")
    static let authenticationPolicy = IntentAuthenticationPolicy.requiresAuthentication
    static var parameterSummary: some ParameterSummary { Summary("Open \(\.$target)") }
    #if os(macOS)
    /// The app itself has nothing to show for it.
    static let openAppWhenRun = false
    #else
    /// Only an app in front may open another one.
    static let openAppWhenRun = true
    #endif

    @Parameter(title: "File", requestValueDialog: "Which file?") var target: FileEntity
    @Dependency private var servers: Servers

    @MainActor func perform() async throws -> some IntentResult {
        try await servers.open(target.item, on: target.server)
        return .result()
    }
}

struct OpenFileByName: AppIntent {
    static let title: LocalizedStringResource = "Find and Open File"
    static let description = IntentDescription("Finds a file or folder by name and opens it. If there are several, it asks which.")
    static let authenticationPolicy = IntentAuthenticationPolicy.requiresAuthentication
    static var parameterSummary: some ParameterSummary { Summary("Find and open \(\.$text)") }

    @Parameter(title: "Name", requestValueDialog: "What’s the file called?") var text: String
    @Parameter(title: "File") var file: FileEntity?
    @Dependency private var servers: Servers

    @MainActor func perform() async throws -> some IntentResult & OpensIntent {
        let open = OpenFile()
        open.target = try await $file.ask(for: text, servers)
        return .result(opensIntent: open)
    }
}

struct CopyFileLink: AppIntent {
    static let title: LocalizedStringResource = "Copy Link to File"
    static let description = IntentDescription("Copies the web address of a file or folder. It works for people who can already open it.", resultValueName: "Link")
    static let authenticationPolicy = IntentAuthenticationPolicy.requiresAuthentication
    static var parameterSummary: some ParameterSummary { Summary("Copy the link to \(\.$file)") }

    @Parameter(title: "File", requestValueDialog: "Which file?") var file: FileEntity

    @MainActor func perform() async throws -> some IntentResult & ReturnsValue<URL> & ProvidesDialog {
        Here.copy(file.link)
        return .result(value: file.link, dialog: "Copied the link to “\(file.name)”.")
    }
}

struct CopyFileLinkByName: AppIntent {
    static let title: LocalizedStringResource = "Find File and Copy Link"
    static let description = IntentDescription("Finds a file or folder by name and copies its web address. If there are several, it asks which.", resultValueName: "Link")
    static let authenticationPolicy = IntentAuthenticationPolicy.requiresAuthentication
    static var parameterSummary: some ParameterSummary { Summary("Find \(\.$text) and copy its link") }

    @Parameter(title: "Name", requestValueDialog: "What’s the file called?") var text: String
    @Parameter(title: "File") var file: FileEntity?
    @Dependency private var servers: Servers

    @MainActor func perform() async throws -> some IntentResult & ReturnsValue<URL> & ProvidesDialog {
        let file = try await $file.ask(for: text, servers)
        Here.copy(file.link)
        return .result(value: file.link, dialog: "Copied the link to “\(file.name)”.")
    }
}

struct CheckSync: AppIntent {
    static let title: LocalizedStringResource = "Check Sync Status"
    static let description = IntentDescription("Says whether everything on this device is synced.", resultValueName: "Is Synced")
    static let authenticationPolicy = IntentAuthenticationPolicy.requiresAuthentication

    @Dependency private var servers: Servers

    func perform() async throws -> some IntentResult & ReturnsValue<Bool> & ProvidesDialog {
        let (isSynced, words) = try await servers.check()
        return .result(value: isSynced, dialog: "\(words)")
    }
}

/// These work at once, without anyone making a shortcut first. Each phrase has
/// to have the app's name in it.
struct Phrases: AppShortcutsProvider {
    static var appShortcuts: [AppShortcut] {
        AppShortcut(
            intent: FindFiles(),
            phrases: ["Find a file in \(.applicationName)", "Find files in \(.applicationName)", "Search \(.applicationName)"],
            shortTitle: "Find Files", systemImageName: "magnifyingglass")
        AppShortcut(
            intent: OpenFileByName(),
            phrases: ["Open a file in \(.applicationName)", "Open a folder in \(.applicationName)"],
            shortTitle: "Open File", systemImageName: "doc")
        AppShortcut(
            intent: CopyFileLinkByName(),
            phrases: ["Copy a link in \(.applicationName)", "Copy a file link in \(.applicationName)"],
            shortTitle: "Copy Link", systemImageName: "link")
        AppShortcut(
            intent: CheckSync(),
            phrases: ["Is everything synced in \(.applicationName)", "Is \(.applicationName) up to date", "Check \(.applicationName)"],
            shortTitle: "Check Sync Status", systemImageName: "checkmark.circle")
    }
}

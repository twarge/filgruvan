import FileProvider
import UniformTypeIdentifiers

/// An item as File Provider wants to see it.
final class FileItem: NSObject, NSFileProviderItemDecorating, Sendable {
    let item: Item
    private let attributes: Attributes
    /// Whether it stays downloaded on this Mac. None if that is up to its folder.
    private let isKept: Bool?

    init(_ item: Item, _ here: KeptHere = .shared, place: String = "") {
        self.item = item
        attributes = Attributes(item.attributes)
        #if os(macOS)
        isKept = item.trashed == nil ? here.choice(for: item, in: place) : nil
        #else
        // The choice is for Macs.
        isKept = nil
        #endif
    }

    var itemIdentifier: NSFileProviderItemIdentifier { .init(item.id) }

    var parentItemIdentifier: NSFileProviderItemIdentifier {
        if item.trashed != nil { return .trashContainer }
        return item.parent.map { .init($0) } ?? .rootContainer
    }

    var filename: String { item.name }

    var contentType: UTType {
        let name = (item.name as NSString).pathExtension
        return switch item.kind {
        case .file: attributes.alias == true ? .aliasFile : UTType(filenameExtension: name) ?? .data
        case .link: .symbolicLink
        // Folders with things of their own in them, whatever they are called.
        case .space, .folder: .folder
        // One document, also on a Mac that doesn't know the kind.
        case .package: (name.isEmpty ? nil : UTType(filenameExtension: name, conformingTo: .package)) ?? .package
        }
    }

    var symlinkTargetPath: String? { item.target }

    var capabilities: NSFileProviderItemCapabilities {
        guard item.role == .editor else { return .allowsReading }
        if item.kind == .space { return item.isShare == true ? [.allowsReading, .allowsWriting, .allowsRenaming] : [.allowsReading, .allowsWriting] }
        if item.fixed == true { return [.allowsReading, .allowsWriting, .allowsRenaming] }
        return [.allowsReading, .allowsWriting, .allowsReparenting, .allowsRenaming, .allowsTrashing, .allowsDeleting]
    }

    var fileSystemFlags: NSFileProviderFileSystemFlags {
        var flags: NSFileProviderFileSystemFlags = .userReadable
        if item.role == .editor, attributes.readOnly != true { flags.insert(.userWritable) }
        if item.kind != .file || item.executable { flags.insert(.userExecutable) }
        if attributes.hidden == true { flags.insert(.hidden) }
        if attributes.hidesExtension == true { flags.insert(.pathExtensionHidden) }
        return flags
    }

    /// Contents and the rest have versions of their own, so that renaming a
    /// large file doesn't download it again. What this person may do is part
    /// of the rest: it shows as permissions.
    var itemVersion: NSFileProviderItemVersion {
        NSFileProviderItemVersion(
            contentVersion: Data("\(item.contentRev)\(isClosed ? ".viewed" : "")".utf8),
            metadataVersion: Data("\(item.metaRev).\(item.contentRev).\(item.role).\(item.shared)\(item.canShare == true ? ".share" : "")\(item.fixed == true ? ".fixed" : "")\(item.past == false ? ".now" : "")\(isSharedFolder ? ".badge" : "")\(item.owner ?? "")\(isKept.map { $0 ? ".kept" : ".notkept" } ?? "")\(item.label.map { ".label.\($0)" } ?? "")\(item.zone.map { ".in.\($0)" } ?? "")".utf8))
    }

    /// A package that this person may only view has read-only files in it. So
    /// it is another one on the disk, and fetched again if that changes. Its
    /// files are still there, so little is sent for it.
    var isClosed: Bool { item.kind == .package && item.role == .viewer }

    static func revision(of version: NSFileProviderItemVersion) -> Int64? {
        String(decoding: version.contentVersion, as: UTF8.self).split(separator: ".").first.flatMap { Int64($0) }
    }

    static func metaRevision(of version: NSFileProviderItemVersion) -> Int64? {
        String(decoding: version.metadataVersion, as: UTF8.self).split(separator: ".").first.flatMap { Int64($0) }
    }

    static func hadLabel(_ version: NSFileProviderItemVersion) -> Bool {
        String(decoding: version.metadataVersion, as: UTF8.self).contains(".label.")
    }

    var documentSize: NSNumber? { [.file, .package].contains(item.kind) ? NSNumber(value: item.size) : nil }
    var creationDate: Date? { Date(milliseconds: item.created) }
    var contentModificationDate: Date? { Date(milliseconds: item.modified) }
    var lastUsedDate: Date? { nil }
    var tagData: Data? { attributes.tags }
    /// With its label, so that a copy which Finder makes has that too.
    var extendedAttributes: [String: Data] {
        var all = attributes.extended ?? [:]
        all[Attributes.label] = item.label.map { Data($0.utf8) }
        return all
    }
    var typeAndCreator: NSFileProviderTypeAndCreator {
        NSFileProviderTypeAndCreator(type: attributes.type ?? 0, creator: attributes.creator ?? 0)
    }
    /// Without a word on this, the system takes it that a downloaded file must
    /// stay, and “Remove Download” fails.
    var contentPolicy: NSFileProviderContentPolicy {
        #if os(macOS)
        switch isKept {
        case true?: .downloadEagerlyAndKeepDownloaded
        case false?: .downloadLazily
        case nil: .inherited
        }
        #else
        .inherited
        #endif
    }
    /// Finder writes this beside the name, and with whom. As it takes what has
    /// no owner for this person's, it isn't told of a space of several people.
    var isShared: Bool { item.isShare == true }
    var isSharedByCurrentUser: Bool { isShared && item.owner == nil }
    var ownerNameComponents: PersonNameComponents? { item.owner.map { PersonNameComponents(givenName: $0) } }
    /// The folder that others were given, or a space of several people. Not
    /// what is in it, or everything there would have a badge.
    private var isSharedFolder: Bool { item.isShare == true || item.kind == .space && item.shared }
    /// The labels that have an oval to put on the icon.
    private static let ovals = ["cui", "itar", "confidential"]
    /// As in Info.plist. Finder shows one on the icon, so a label comes first.
    var decorations: [NSFileProviderItemDecorationIdentifier]? {
        guard item.trashed == nil else { return nil }
        let oval = Self.ovals.first { $0 == item.label?.lowercased() }.map { ["label-\($0)"] } ?? []
        let names = (isSharedFolder ? ["shared"] : []) + oval + (item.label == nil ? [] : ["label"]) + (isKept == true ? ["kept"] : [])
        return names.isEmpty ? nil : names.map { .init("\(Bundle.main.bundleIdentifier ?? "").\($0)") }
    }
    /// For the rules in Info.plist: what Finder's menu offers, and when Finder
    /// warns that a move changes who can see something. The system passes on
    /// what is called “inherited” to all that is in a folder.
    var userInfo: [AnyHashable: Any]? {
        var info = ["others": item.shared ? "yes" : "no"]
        info["share"] = item.canShare.map { $0 ? "yes" : "no" }
        info["past"] = item.past.map { $0 ? "yes" : "no" }
        info["zone"] = item.zone
        info["label"] = item.label
        info["change"] = item.role == .editor ? "yes" : "no"
        info["kept.inherited"] = isKept.map { $0 ? "yes" : "no" }
        return info
    }
    var isUploaded: Bool { true }
}

#if os(macOS)
@available(macOS 26, *)
extension FileItem: NSFileProviderSearchResult {}
#endif

/// The two places that exist only on the Mac: the top, which lists the
/// spaces, and the trash.
final class Container: NSObject, NSFileProviderItem, Sendable {
    let itemIdentifier: NSFileProviderItemIdentifier
    init(_ identifier: NSFileProviderItemIdentifier) { itemIdentifier = identifier }

    var parentItemIdentifier: NSFileProviderItemIdentifier { .rootContainer }
    var filename: String { itemIdentifier == .rootContainer ? "Filer" : "Trash" }
    var contentType: UTType { .folder }
    /// Spaces are made on the web, by an administrator.
    var capabilities: NSFileProviderItemCapabilities {
        itemIdentifier == .rootContainer ? .allowsReading : [.allowsReading, .allowsWriting]
    }
    /// Files come when they are opened, and may go when space runs low.
    var contentPolicy: NSFileProviderContentPolicy {
        #if os(macOS)
        .downloadLazily
        #else
        // The only one of these that iOS has.
        .downloadLazilyAndEvictOnRemoteUpdate
        #endif
    }
    var userInfo: [AnyHashable: Any]? { ["share": "no", "keep": "no", "others": "no", "change": "no"] }
    var itemVersion: NSFileProviderItemVersion {
        NSFileProviderItemVersion(contentVersion: Data("1".utf8), metadataVersion: Data("5".utf8))
    }
}

extension NSFileProviderItemFields {
    /// Those kept together in `Attributes`.
    static let attributes: Self = [.tagData, .extendedAttributes, .typeAndCreator, .fileSystemFlags]
    /// Those that are about one person's use of a file, and aren't kept.
    static let unsupported: Self = [.lastUsedDate, .favoriteRank]
}

extension NSFileProviderItemProtocol {
    /// The label that a file on this Mac came with, as a copy of one that has it.
    var copiedLabel: String? { extendedAttributes?[Attributes.label].flatMap { String(data: $0, encoding: .utf8) } }
}

extension Attributes {
    /// These with the given fields of a Mac's item in place.
    func updated(from item: any NSFileProviderItem, _ fields: NSFileProviderItemFields) -> Attributes {
        var new = self
        if fields.contains(.tagData) { new.tags = item.tagData ?? nil }
        if fields.contains(.extendedAttributes) {
            var extended = item.extendedAttributes ?? [:]
            // The server keeps that by itself.
            extended[Attributes.label] = nil
            new.extended = extended.isEmpty ? nil : extended
        }
        if fields.contains(.typeAndCreator), let pair = item.typeAndCreator {
            new.type = pair.type == 0 ? nil : pair.type
            new.creator = pair.creator == 0 ? nil : pair.creator
        }
        if fields.contains(.fileSystemFlags), let flags = item.fileSystemFlags {
            new.hidden = flags.contains(.hidden) ? true : nil
            new.hidesExtension = flags.contains(.pathExtensionHidden) ? true : nil
            new.readOnly = flags.contains(.userWritable) ? nil : true
        }
        return new
    }
}

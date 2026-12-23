#if os(macOS)
import FileProvider

/// Asked when someone chooses this place for Desktop and Documents in macOS
/// itself, not in the app.
extension FilesExtension: NSFileProviderKnownFolderSupporting {
    func getKnownFolderLocations(
        _ knownFolders: NSFileProviderKnownFolders, completionHandler: @escaping (NSFileProviderKnownFolderLocations?, (any Error)?) -> Void
    ) {
        let answer = Handed(completionHandler)
        Task {
            do {
                guard let place = try await DesktopAndDocuments.ask(server()), place.offer != .off else {
                    throw NSFileProviderError(.cannotSynchronize)
                }
                answer.value(DesktopAndDocuments.locations(in: place.folder), nil)
            } catch {
                answer.value(nil, error)
            }
        }
    }
}
#endif

import Foundation

/// Which of Finder's warnings someone doesn't want to see again. The extension
/// hears of it, and the app can take it back.
struct Warnings {
    private static let key = "silentWarnings"
    var store = UserDefaults(suiteName: Bundle.main.object(forInfoDictionaryKey: "AppGroup") as? String)

    var silent: Set<String> { Set(store?.stringArray(forKey: Self.key) ?? []) }

    func set(_ warning: String, silent isSilent: Bool) {
        var all = silent
        if isSilent { all.insert(warning) } else { all.remove(warning) }
        store?.set(all.sorted(), forKey: Self.key)
    }

    func showAll() { store?.removeObject(forKey: Self.key) }
}

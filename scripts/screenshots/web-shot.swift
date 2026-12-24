// Takes a picture of a page of a development server, signed in as someone.
//
//   web-shot <server> <person, or - for a visitor> <path> <width>x<height> <light|dark> <out.png> [--admin] [JavaScript to run first]
//
// It is WebKit, as in Safari, in a window that never comes on screen. The
// JavaScript may await, and `press(text)` clicks on the button with that text.
import AppKit
import WebKit

func fail(_ why: String) -> Never {
    FileHandle.standardError.write(Data("web-shot: \(why)\n".utf8))
    exit(1)
}

@MainActor final class Shot: NSObject, WKNavigationDelegate {
    let view: WKWebView, window: NSWindow
    private var arrived: CheckedContinuation<Void, Never>?

    init(_ size: NSSize, isDark: Bool) {
        let settings = WKWebViewConfiguration()
        settings.websiteDataStore = .nonPersistent()
        view = WKWebView(frame: NSRect(origin: .zero, size: size), configuration: settings)
        window = NSWindow(contentRect: NSRect(origin: NSPoint(x: -20000, y: -20000), size: size), styleMask: .borderless, backing: .buffered, defer: false)
        super.init()
        window.contentView = view
        window.appearance = NSAppearance(named: isDark ? .darkAqua : .aqua)
        view.navigationDelegate = self
        window.orderBack(nil)
    }

    func go(_ address: String) async {
        guard let url = URL(string: address) else { fail("no address: \(address)") }
        await withCheckedContinuation {
            arrived = $0
            view.load(URLRequest(url: url))
        }
    }

    func webView(_: WKWebView, didFinish _: WKNavigation!) {
        arrived?.resume()
        arrived = nil
    }
    func webView(_: WKWebView, didFail _: WKNavigation!, withError error: any Error) { fail(error.localizedDescription) }
    func webView(_: WKWebView, didFailProvisionalNavigation _: WKNavigation!, withError error: any Error) { fail(error.localizedDescription) }

    /// Past the stand-in for Pocket ID, which asks who one is.
    func pass(_ start: String, as person: String) async {
        await go(start)
        let who = person.addingPercentEncoding(withAllowedCharacters: .alphanumerics)!
        await go("\(view.url!.absoluteString)&as=\(who)")
    }

    func run(_ script: String) async {
        let helpers = """
            const pause = (ms) => new Promise((r) => setTimeout(r, ms));
            const press = async (text) => {
              for (let i = 0; i < 50; i++) {
                const found = [...document.querySelectorAll("button, a, summary")].findLast((b) => b.textContent.trim() === text || b.getAttribute("aria-label") === text);
                if (found) { found.click(); await pause(400); return; }
                await pause(100);
              }
              throw new Error("nothing to press says " + text);
            };
            const type = async (label, text) => {
              const field = document.querySelector(`[aria-label="${label}"], [placeholder="${label}"]`);
              field.focus(); field.value = text; field.dispatchEvent(new Event("input", { bubbles: true })); await pause(900);
            };
            """
        do { _ = try await view.callAsyncJavaScript(helpers + script, contentWorld: .page) } catch { fail("\(error)") }
    }

    func save(to file: String) async {
        do {
            let image = try await view.takeSnapshot(configuration: nil)
            guard let picture = image.cgImage(forProposedRect: nil, context: nil, hints: nil),
                let png = NSBitmapImageRep(cgImage: picture).representation(using: .png, properties: [:])
            else { fail("no picture") }
            try png.write(to: URL(filePath: file))
        } catch { fail("\(error)") }
    }
}

var words = Array(CommandLine.arguments.dropFirst())
let isAdmin = words.contains("--admin")
words.removeAll { $0 == "--admin" }
guard words.count >= 6 else { fail("see the top of the file for what to say") }
let size = words[3].split(separator: "x").compactMap { Double($0) }
guard size.count == 2 else { fail("no size: \(words[3])") }

let app = NSApplication.shared
app.setActivationPolicy(.prohibited)
Task { @MainActor in
    let (server, person, path) = (words[0], words[1], words[2])
    let shot = Shot(NSSize(width: size[0], height: size[1]), isDark: words[4] == "dark")
    if person != "-" {
        await shot.pass("\(server)/auth/login?return_to=/", as: person)
        if isAdmin { await shot.pass("\(server)/auth/admin?return_to=/admin", as: person) }
    }
    await shot.go(path.hasPrefix("http") ? path : server + path)
    await shot.run("await pause(1200);" + words.dropFirst(6).joined(separator: ";"))
    // No blinking caret, and every small picture loaded.
    await shot.run("""
        document.head.append(Object.assign(document.createElement("style"), { textContent: "* { caret-color: transparent !important }" }));
        await Promise.all([...document.images].map((i) => i.decode().catch(() => {}))); await pause(400);
        """)
    await shot.save(to: words[5])
    exit(0)
}
app.run()

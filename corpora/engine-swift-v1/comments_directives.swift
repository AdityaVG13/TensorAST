// MARK: - Configuration

/*
 Block comment describing the module.
 /* Nested comments are allowed in Swift. */
 End of block.
 */

#if os(iOS)
import UIKit
typealias PlatformColor = UIColor
#elseif os(macOS)
import AppKit
typealias PlatformColor = NSColor
#else
typealias PlatformColor = Never
#endif

/// Documentation comment for the config.
/// - Parameter debug: whether debug mode is on.
struct Config {
    var debug: Bool // trailing comment
    var level: Int /* inline block */ = 3

    #if DEBUG
    static let shared = Config(debug: true)
    #else
    static let shared = Config(debug: false)
    #endif

    func log(_ message: String, file: String = #file, line: Int = #line) {
        guard debug else { return }
        print("[\(file):\(line)] \(message)")
    }
}

#warning("Remove before release")

@available(iOS 15.0, macOS 12.0, *)
func modernAPI() {
    if #available(iOS 16, *) {
        print("new")
    } else {
        print("old")
    }
}

let selector = #selector(Config.log(_:file:line:))
let path = #keyPath(Config.debug)

// TODO: clean up
/* a */ let x = 1 /* b */
let y = 2 // c

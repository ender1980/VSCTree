// Built only by the opt-in macOS KDiff3 test. Observe and interrupt the
// specific KDiff3 child created here. No global input or accessibility access.
import AppKit
import CoreGraphics
import Foundation

let work = URL(fileURLWithPath: FileManager.default.currentDirectoryPath)
let args = Array(CommandLine.arguments.dropFirst())
guard args.count == 8, args[0] == "--auto", args[1] == "--config", args[6] == "-o",
      args[3...5].map({ URL(fileURLWithPath: $0).lastPathComponent }) == ["base","local","incoming"],
      [2, 3, 4, 5, 7].allSatisfy({
          URL(fileURLWithPath: args[$0]).deletingLastPathComponent().resolvingSymlinksInPath().path ==
          work.resolvingSymlinksInPath().path
      }),
      let bundle = ProcessInfo.processInfo.environment["VSCTREE_TEST_KDIFF3"]
else { exit(64) }

let child = Process()
child.executableURL = URL(fileURLWithPath: bundle).appendingPathComponent("Contents/MacOS/kdiff3")
child.arguments = args
try child.run()
let pid = child.processIdentifier
let limit = Date().addingTimeInterval(15)
var observed = false
while child.isRunning && Date() < limit {
    let windows = CGWindowListCopyWindowInfo([.optionOnScreenOnly, .excludeDesktopElements],
                                             kCGNullWindowID) as? [[String: Any]] ?? []
    if NSRunningApplication(processIdentifier: pid)?.bundleIdentifier?.lowercased() == "org.kde.kdiff3" {
        // The conflict summary sheet can precede the editor in window order.
        for own in windows where (own[kCGWindowOwnerPID as String] as? pid_t) == pid {
            guard (own[kCGWindowLayer as String] as? Int) == 0,
                  let bounds = own[kCGWindowBounds as String] as? [String: Any],
                  let width = bounds["Width"] as? Int, let height = bounds["Height"] as? Int,
                  width > 560, height > 350 else { continue }
            print("Observed KDiff3 window", width, height)
            observed = true
            break
        }
    }
    if observed { break }
    Thread.sleep(forTimeInterval: 0.1)
}
if child.isRunning { child.terminate() }
child.waitUntilExit()
if observed && child.terminationStatus != 0 {
    let marker = URL(fileURLWithPath: CommandLine.arguments[0]).deletingLastPathComponent().appendingPathComponent("interrupted")
    try work.path.write(to: marker, atomically: true, encoding: .utf8)
}
exit(1)

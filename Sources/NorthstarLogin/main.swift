import AppKit
import Foundation
import Darwin
import NorthstarCore

if LoginSession.automaticLaunchAlreadyHandled() { exit(0) }

// LaunchServices owns the GUI instance. Registration can run this helper
// immediately, so never reopen an already-running Northstar window.
if !NSRunningApplication.runningApplications(withBundleIdentifier: "dev.northstar.client").isEmpty { exit(0) }
var size: UInt32 = 0
_ = _NSGetExecutablePath(nil, &size)
var buffer = [CChar](repeating: 0, count: Int(size))
guard _NSGetExecutablePath(&buffer, &size) == 0 else { exit(1) }
var containingApp = URL(fileURLWithPath: String(decoding: buffer.prefix { $0 != 0 }.map { UInt8(bitPattern: $0) }, as: UTF8.self)).resolvingSymlinksInPath().deletingLastPathComponent()
while containingApp.path != "/" && containingApp.pathExtension != "app" { containingApp.deleteLastPathComponent() }
guard containingApp.pathExtension == "app", Bundle(url: containingApp)?.bundleIdentifier == "dev.northstar.client" else { exit(1) }
let process = Process()
process.executableURL = URL(fileURLWithPath: "/usr/bin/open")
process.arguments = ["-g", "-a", containingApp.path, "--args", "--background"]
do { try process.run(); process.waitUntilExit(); exit(process.terminationStatus) } catch { exit(1) }

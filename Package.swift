// swift-tools-version: 6.0
import Foundation
import PackageDescription

// scripts/package-app.sh writes the release version into an Info.plist and names
// it here, so the command-line tool, which has no bundle, can report it.
var cliLinkerSettings: [LinkerSetting] = []
if let plist = ProcessInfo.processInfo.environment["NORTHSTAR_CLI_INFO_PLIST"], FileManager.default.fileExists(atPath: plist) {
    cliLinkerSettings.append(.unsafeFlags(["-Xlinker", "-sectcreate", "-Xlinker", "__TEXT", "-Xlinker", "__info_plist", "-Xlinker", plist]))
}

var targets: [Target] = [
    .target(name: "NorthstarCore"),
    .executableTarget(name: "NorthstarCLI", dependencies: ["NorthstarCore"], linkerSettings: cliLinkerSettings),
    .executableTarget(name: "NorthstarApp", dependencies: ["NorthstarCore"], resources: [.process("Resources")]),
    .executableTarget(name: "NorthstarLogin", dependencies: ["NorthstarCore"])
]
// The tests live in the development repository only.
let tests = URL(fileURLWithPath: #filePath).deletingLastPathComponent().appendingPathComponent("Tests/NorthstarCoreTests")
if FileManager.default.fileExists(atPath: tests.path) {
    targets.append(.testTarget(name: "NorthstarCoreTests", dependencies: ["NorthstarCore"]))
}

let package = Package(
    name: "Northstar",
    platforms: [.macOS(.v15)],
    products: [
        .executable(name: "northstar-cli", targets: ["NorthstarCLI"]),
        .executable(name: "Northstar", targets: ["NorthstarApp"]),
        .executable(name: "NorthstarLogin", targets: ["NorthstarLogin"])
    ],
    targets: targets
)

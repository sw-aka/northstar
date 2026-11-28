// swift-tools-version: 6.0
import Foundation
import PackageDescription

var targets: [Target] = [
    .target(name: "NorthstarCore"),
    .executableTarget(name: "NorthstarCLI", dependencies: ["NorthstarCore"]),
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

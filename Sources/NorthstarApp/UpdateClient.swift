import AppKit
import Foundation
import NorthstarCore

/// Finds, downloads and installs public releases. Nothing here decides when.
struct UpdateClient: Sendable {
    static let installedPath = "/Applications/Northstar.app"
    /// The installer replaces only this copy; any other is updated by hand.
    var canInstall: Bool { Bundle.main.bundleURL.standardizedFileURL.path == Self.installedPath }
    var installedVersion: String { Bundle.main.object(forInfoDictionaryKey: "CFBundleShortVersionString") as? String ?? "0.0.0-dev" }

    /// Set by scripts/package-app.sh from NORTHSTAR_RELEASE_REPOSITORY. A build
    /// without it, such as one you make yourself, is never replaced by a release.
    var repository: ReleaseRepository? {
        (Bundle.main.object(forInfoDictionaryKey: "NorthstarReleaseRepository") as? String).flatMap(ReleaseRepository.init)
    }

    /// Keeps no cookies or cache, and does not name the installed version.
    private static let session: URLSession = {
        let configuration = URLSessionConfiguration.ephemeral
        configuration.httpAdditionalHeaders = ["User-Agent": "Northstar"]
        configuration.timeoutIntervalForRequest = 20
        return URLSession(configuration: configuration)
    }()

    func latest() async throws -> AppRelease {
        guard let repository else { throw ClientError("update_check", "This build does not have updates.") }
        var request = URLRequest(url: repository.latestPage)
        request.httpMethod = "HEAD"
        let (_, response) = try await Self.session.data(for: request)
        guard (response as? HTTPURLResponse)?.statusCode == 200, let page = response.url, let release = repository.release(at: page) else {
            throw ClientError("update_check", "GitHub did not return a release. Try again later.")
        }
        return release
    }
    /// Nil when unavailable: the update works without its notes.
    func notes(for release: AppRelease) async -> String? {
        struct Reply: Decodable { let body: String? }
        guard let (data, response) = try? await Self.session.data(from: release.notesAddress),
              (response as? HTTPURLResponse)?.statusCode == 200 else { return nil }
        return try? JSONDecoder().decode(Reply.self, from: data).body
    }

    /// Returns the unpacked app after checking that the project signed it.
    func download(_ release: AppRelease, progress: @escaping @Sendable (Double) -> Void) async throws -> URL {
        let (file, response) = try await Self.session.download(from: release.archive, delegate: DownloadProgress(progress))
        defer { try? FileManager.default.removeItem(at: file) }
        guard (response as? HTTPURLResponse)?.statusCode == 200 else {
            throw ClientError("update_download", "GitHub did not return the update. Try again later.")
        }
        let folder = FileManager.default.temporaryDirectory.appendingPathComponent("NorthstarUpdate", isDirectory: true)
        try? FileManager.default.removeItem(at: folder)
        try FileManager.default.createDirectory(at: folder, withIntermediateDirectories: true, attributes: [.posixPermissions: 0o700])
        let app = folder.appendingPathComponent("Northstar.app")
        guard let record = Bundle.main.url(forResource: "signing-certificate", withExtension: "sha1") else {
            throw ClientError("update_verify", "This copy of Northstar cannot check updates. Download the release instead.")
        }
        let certificate = try String(contentsOf: record, encoding: .utf8).trimmingCharacters(in: .whitespacesAndNewlines)
        return try await Task.detached {
            guard try Self.run("/usr/bin/ditto", ["-x", "-k", file.path, folder.path]).status == 0 else {
                throw ClientError("update_unpack", "The downloaded update is damaged. Try again.")
            }
            // The installer repeats this check on its own copy. Checking here
            // avoids asking for a password for an app that will be refused.
            let requirement = "identifier \"dev.northstar.client\" and certificate leaf = H\"\(certificate)\""
            guard try Self.run("/usr/bin/codesign", ["--verify", "--deep", "--strict", "-R=\(requirement)", app.path]).status == 0 else {
                try? FileManager.default.removeItem(at: folder)
                throw ClientError("update_verify", "The downloaded app is not signed by the Northstar project. It was not installed.")
            }
            let info = NSDictionary(contentsOf: app.appendingPathComponent("Contents/Info.plist"))
            if let minimum = info?["LSMinimumSystemVersion"] as? String, !Self.systemIs(atLeast: minimum) {
                throw ClientError("update_system", "Northstar \(release.version) needs macOS \(minimum) or later.")
            }
            return app
        }.value
    }
    private static func systemIs(atLeast minimum: String) -> Bool {
        let parts = minimum.split(separator: ".").map { Int($0) ?? 0 } + [0, 0, 0]
        return ProcessInfo.processInfo.isOperatingSystemAtLeast(
            OperatingSystemVersion(majorVersion: parts[0], minorVersion: parts[1], patchVersion: parts[2]))
    }

    /// Replaces the app and its service. Throws CancellationError when the
    /// administrator prompt is dismissed.
    func install(_ app: URL, _ release: AppRelease) async throws {
        guard let script = Bundle.main.url(forResource: "install-update", withExtension: "sh") else {
            throw ClientError("update_install", "This copy of Northstar cannot install updates. Download the release instead.")
        }
        let command = "/bin/sh " + ([script.path, app.path, release.version.description, String(getuid())]
            .map { "'" + $0.replacingOccurrences(of: "'", with: "'\\''") + "'" }.joined(separator: " "))
        let escaped = command.replacingOccurrences(of: "\\", with: "\\\\").replacingOccurrences(of: "\"", with: "\\\"")
        let prompt = "Northstar wants to install version \(release.version)."
        let result = try await Task.detached {
            try Self.run("/usr/bin/osascript", ["-e", "do shell script \"\(escaped)\" with prompt \"\(prompt)\" with administrator privileges"])
        }.value
        guard result.status != 0 else { return }
        if result.error.contains("(-128)") { throw CancellationError() }
        let message = Self.scriptMessage(result.error)
        throw ClientError("update_install", message.isEmpty ? "The update could not be installed." : message)
    }

    /// osascript reports "0:123: execution error: MESSAGE (STATUS)".
    static func scriptMessage(_ output: String) -> String {
        (output.components(separatedBy: "execution error: ").last ?? "")
            .replacingOccurrences(of: #"\s*\(-?\d+\)\s*$"#, with: "", options: .regularExpression)
    }

    /// Opens the installed app once this process has ended.
    func reopenAfterExit() throws {
        let process = Process()
        process.executableURL = URL(fileURLWithPath: "/bin/sh")
        process.arguments = ["-c", "n=0; while kill -0 \"$1\" 2>/dev/null && [ $n -lt 150 ]; do sleep 0.2; n=$((n+1)); done; exec /usr/bin/open \"$2\"",
                             "sh", String(ProcessInfo.processInfo.processIdentifier), Self.installedPath]
        try process.run()
    }

    static func run(_ tool: String, _ arguments: [String]) throws -> (status: Int32, error: String) {
        let process = Process()
        process.executableURL = URL(fileURLWithPath: tool)
        process.arguments = arguments
        let pipe = Pipe()
        process.standardError = pipe; process.standardOutput = FileHandle.nullDevice
        try process.run()
        let output = pipe.fileHandleForReading.readDataToEndOfFile()
        process.waitUntilExit()
        return (process.terminationStatus, String(decoding: output, as: UTF8.self))
    }
}

private final class DownloadProgress: NSObject, URLSessionTaskDelegate, @unchecked Sendable {
    private let report: @Sendable (Double) -> Void
    private var observation: NSKeyValueObservation?
    init(_ report: @escaping @Sendable (Double) -> Void) { self.report = report }
    func urlSession(_ session: URLSession, didCreateTask task: URLSessionTask) {
        let report = report
        observation = task.progress.observe(\.fractionCompleted) { progress, _ in report(progress.fractionCompleted) }
    }
}

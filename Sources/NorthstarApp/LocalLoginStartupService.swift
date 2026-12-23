import Darwin
import Foundation
import ServiceManagement

/// Personal ad-hoc builds cannot reliably satisfy SMAppService's lightweight
/// code requirement after a rebuild. Use one ordinary, explicitly owned agent.
@MainActor
final class LocalLoginStartupService: LoginStartupService {
    nonisolated static let label = "dev.northstar.login.local"
    let legacy = SMAppService.agent(plistName: "dev.northstar.login.plist")
    private let agent: OwnedLoginAgent
    private var observed: SMAppService.Status?
    private(set) var observationError: Error?
    private var ownedFilePresent = false
    private var revision = 0
    var status: SMAppService.Status { observed ?? legacy.status }
    var configuredForLogin: Bool { ownedFilePresent || legacy.status == .enabled }

    init(bundle: Bundle = .main) {
        agent = OwnedLoginAgent(home: FileManager.default.homeDirectoryForCurrentUser,
                                bundle: bundle.bundleURL)
    }

    func refresh() async {
        let generation = revision
        do {
            let snapshot = try await agent.inspect()
            guard generation == revision else { return }
            observationError = nil
            ownedFilePresent = snapshot.present
            observed = Self.resolveStatus(
                legacy: legacy.status, present: snapshot.present, loaded: snapshot.loaded,
                disabled: snapshot.disabled, legacyDisabled: snapshot.legacyDisabled,
                authorization: snapshot.present ? SMAppService.statusForLegacyPlist(at: agent.plist) : .notRegistered)

        } catch {
            guard generation == revision else { return }
            observationError = error
            observed = .notFound
        }
    }

    static func resolveStatus(legacy: SMAppService.Status, present: Bool, loaded: Bool,
                              disabled: Bool, legacyDisabled: Bool,
                              authorization: SMAppService.Status) -> SMAppService.Status {
        // An old explicit denial must not become a new permission merely
        // because the replacement uses a different launchd label.
        if legacy == .requiresApproval || legacyDisabled || disabled { return .requiresApproval }
        // macOS reports an item that was never registered as notFound. Startup is
        // then simply off; refresh() keeps notFound for a failed inspection.
        if !present { return legacy == .notFound ? .notRegistered : legacy }
        if authorization == .requiresApproval { return .requiresApproval }
        return loaded ? .enabled : .notRegistered
    }

    func register() async throws {
        await refresh()
        if let observationError { throw observationError }
        guard status != .requiresApproval else { throw OwnedLoginAgent.failure("Allow Northstar in Login Items settings before enabling startup.") }
        revision += 1
        // Migration is limited to an actually enabled old registration. Never
        // unregister/re-enable an approval-required or disabled service.
        if legacy.status == .enabled { try await legacy.unregister() }
        do {
            try await agent.install()
            observed = nil
            await refresh()
            if let observationError { throw observationError }
            guard status == .enabled || status == .requiresApproval else {
                throw OwnedLoginAgent.failure("The login startup service could not be loaded.")
            }
        } catch {
            await refresh()
            throw error
        }
    }

    func unregister() async throws {
        revision += 1
        // Validate and stop only our exact local plist/job. A foreign collision
        // prevents cleanup rather than stopping a process we do not own.
        let snapshot = try await agent.inspect()
        try await agent.remove()
        if legacy.status == .enabled && !snapshot.legacyDisabled {
            try await legacy.unregister()
        }
        observed = nil
        await refresh()
    }
}

struct OwnedLoginAgent: Sendable {
    static let filename = LocalLoginStartupService.label + ".plist"
    let home: URL
    let bundle: URL
    var directory: URL { home.appendingPathComponent("Library/LaunchAgents", isDirectory: true) }
    var plist: URL { directory.appendingPathComponent(Self.filename) }
    var helper: URL { bundle.appendingPathComponent("Contents/MacOS/NorthstarLogin") }
    var target: String { "gui/\(getuid())/\(LocalLoginStartupService.label)" }

    struct Snapshot: Sendable {
        let present: Bool; let loaded: Bool; let disabled: Bool; let legacyDisabled: Bool
    }
    struct CommandResult: Sendable { let status: Int32; let text: String }

    static func failure(_ message: String) -> NSError {
        NSError(domain: "NorthstarLoginStartup", code: 3,
                userInfo: [NSLocalizedDescriptionKey: message])
    }

    func inspect() async throws -> Snapshot {
        let contents = try readOwnedFile(createDirectory: false)
        let overrides = try await Self.command(["print-disabled", "gui/\(getuid())"]).checked().text
        let disabled = try Self.disabledOverride(overrides)
        let legacyDisabled = try Self.disabledOverride(overrides, label: "dev.northstar.login")
        let job = try await Self.command(["print", target])
        let loaded: Bool
        if job.status == 0 {
            guard contents != nil else { throw Self.failure("An unexpected login job already uses Northstar's startup label.") }
            try Self.validateJob(job.text, plist: plist.path, helper: try Self.recordedHelper(contents!))
            loaded = true
        } else {
            guard job.text.contains("Could not find service \"\(LocalLoginStartupService.label)\"") else {
                throw Self.failure("Could not inspect Northstar's login job.")
            }
            loaded = false
        }
        return Snapshot(present: contents != nil, loaded: loaded, disabled: disabled, legacyDisabled: legacyDisabled)
    }

    func install() async throws {
        let snapshot = try await inspect()
        guard !snapshot.disabled && !snapshot.legacyDisabled else { throw Self.failure("Allow Northstar in Login Items settings before enabling startup.") }
        guard bundle.pathExtension == "app", FileManager.default.isExecutableFile(atPath: helper.path) else {
            throw Self.failure("Open the installed Northstar app to configure startup.")
        }
        if snapshot.loaded {
            _ = try await Self.command(["bootout", target]).checked()
        }
        try writeOwnedFile()
        do {
            _ = try await Self.command(["bootstrap", "gui/\(getuid())", plist.path]).checked()
        } catch {
            let bootstrapFailure = error
            // A failed initial bootstrap must not silently leave a plist that
            // starts the application at a later login while Settings shows Off.
            do { try await remove() }
            catch {
                throw Self.failure("Could not load or remove Northstar's startup file. It may still start at next login; turn startup off to retry cleanup.")
            }
            throw bootstrapFailure
        }
    }

    func remove() async throws {
        let snapshot = try await inspect()
        if snapshot.loaded {
            _ = try await Self.command(["bootout", target]).checked()
        }
        guard snapshot.present else { return }
        let fd = try openDirectory(create: false)
        defer { close(fd) }
        guard try readFile(directoryFD: fd) != nil else { return }
        guard unlinkat(fd, Self.filename, 0) == 0 else { throw Self.failure("Could not remove Northstar's login startup file.") }
        _ = fsync(fd)
    }

    // launchctl's text is not an API for general parsing. Match only our one
    // exact label and reject ambiguous output; never log other user labels.
    static func disabledOverride(_ text: String, label: String = LocalLoginStartupService.label) throws -> Bool {
        guard [LocalLoginStartupService.label, "dev.northstar.login"].contains(label) else {
            throw failure("Unexpected login startup label.")
        }
        let prefix = "\"\(label)\""
        let rows = text.split(separator: "\n").map { $0.trimmingCharacters(in: .whitespaces) }
            .filter { $0.hasPrefix(prefix) }
        guard rows.count <= 1 else { throw failure("Ambiguous Northstar login startup state.") }
        guard let row = rows.first else { return false }
        let pieces = row.components(separatedBy: "=>").map { $0.trimmingCharacters(in: .whitespaces) }
        guard pieces.count == 2, pieces[0] == prefix,
              ["true", "false", "disabled", "enabled"].contains(pieces[1]) else {
            throw failure("Could not verify Northstar's startup override.")
        }
        // macOS 27 reports enabled/disabled; earlier releases use booleans.
        return pieces[1] == "true" || pieces[1] == "disabled"
    }

    static func validateJob(_ text: String, plist: String, helper: String) throws {
        let rows = text.split(separator: "\n").map { $0.trimmingCharacters(in: .whitespaces) }
        let paths = rows.filter { $0.hasPrefix("path = ") }.map { String($0.dropFirst(7)) }
        let programs = rows.filter { $0.hasPrefix("program = ") }.map { String($0.dropFirst(10)) }
        guard paths == [plist], programs == [helper] else {
            throw failure("An unexpected job already uses Northstar's login startup label.")
        }
    }

    private var expected: [String: Any] {
        ["Label": LocalLoginStartupService.label, "Program": helper.path,
         "ProgramArguments": [helper.path], "RunAtLoad": true,
         "LimitLoadToSessionType": "Aqua", "ProcessType": "Background"]
    }

    func readOwnedFile(createDirectory: Bool) throws -> Data? {
        let fd: Int32
        do { fd = try openDirectory(create: createDirectory) }
        catch let error as NSError where error.domain == NSPOSIXErrorDomain && error.code == Int(ENOENT) { return nil }
        defer { close(fd) }
        return try readFile(directoryFD: fd)
    }

    private func readFile(directoryFD: Int32) throws -> Data? {
        let fd = openat(directoryFD, Self.filename, O_RDONLY | O_NONBLOCK | O_NOFOLLOW | O_CLOEXEC)
        if fd < 0 && errno == ENOENT { return nil }
        guard fd >= 0 else { throw Self.failure("Northstar's startup file is not safe to change.") }
        let handle = FileHandle(fileDescriptor: fd, closeOnDealloc: true)
        defer { try? handle.close() }
        var metadata = stat()
        guard fstat(fd, &metadata) == 0, metadata.st_uid == getuid(),
              metadata.st_mode & S_IFMT == S_IFREG, metadata.st_mode & 0o022 == 0,
              metadata.st_nlink == 1, metadata.st_size > 0, metadata.st_size <= 16_384 else {
            throw Self.failure("Northstar's startup file has unexpected ownership or permissions.")
        }
        guard let data = try handle.read(upToCount: 16_385), data.count <= 16_384 else {
            throw Self.failure("An unrecognized file already uses Northstar's startup path.")
        }
        _ = try Self.recordedHelper(data)
        return data
    }

    static func recordedHelper(_ data: Data) throws -> String {
        guard let value = try PropertyListSerialization.propertyList(from: data, options: [], format: nil) as? [String: Any],
              let program = value["Program"] as? String, program.hasPrefix("/") else {
            throw failure("An unrecognized file already uses Northstar's startup path.")
        }
        let executable = URL(fileURLWithPath: program)
        let containingApp = executable.deletingLastPathComponent().deletingLastPathComponent().deletingLastPathComponent()
        guard executable.standardizedFileURL.path == program,
              containingApp.pathExtension == "app",
              containingApp.appendingPathComponent("Contents/MacOS/NorthstarLogin").path == program else {
            throw failure("An unrecognized file already uses Northstar's startup path.")
        }
        let known: [String: Any] = [
            "Label": LocalLoginStartupService.label, "Program": program,
            "ProgramArguments": [program], "RunAtLoad": true,
            "LimitLoadToSessionType": "Aqua", "ProcessType": "Background"]
        guard NSDictionary(dictionary: value).isEqual(to: known) else {
            throw failure("An unrecognized file already uses Northstar's startup path.")
        }
        return program
    }

    func writeOwnedFile() throws {
        let fd = try openDirectory(create: true)
        defer { close(fd) }
        let previous = try readFile(directoryFD: fd)
        let data = try PropertyListSerialization.data(fromPropertyList: expected, format: .xml, options: 0)
        let name = ".\(Self.filename).\(UUID().uuidString).tmp"
        let file = openat(fd, name, O_WRONLY | O_CREAT | O_EXCL | O_NOFOLLOW | O_CLOEXEC, 0o600)
        guard file >= 0 else { throw Self.failure("Could not prepare Northstar's login startup file.") }
        defer { _ = unlinkat(fd, name, 0) }
        let handle = FileHandle(fileDescriptor: file, closeOnDealloc: true)
        defer { try? handle.close() }
        try handle.write(contentsOf: data)
        guard fsync(file) == 0 else { throw Self.failure("Could not save Northstar's login startup file.") }
        guard try readFile(directoryFD: fd) == previous else {
            throw Self.failure("Northstar's startup file changed during the update.")
        }
        if previous == nil {
            // Link rather than rename over an unexpected newly created target.
            guard linkat(fd, name, fd, Self.filename, 0) == 0 else {
                throw Self.failure("Northstar's startup path became occupied.")
            }
        } else {
            guard renameat(fd, name, fd, Self.filename) == 0 else {
                throw Self.failure("Could not replace Northstar's login startup file.")
            }
        }
        _ = fsync(fd)
    }

    private func openDirectory(create: Bool) throws -> Int32 {
        let components = directory.standardizedFileURL.pathComponents.filter { $0 != "/" }
        var parent = open("/", O_RDONLY | O_DIRECTORY | O_CLOEXEC)
        guard parent >= 0 else { throw Self.failure("Could not inspect the login startup directory.") }
        do {
            for (index, component) in components.enumerated() {
                var next = openat(parent, component, O_RDONLY | O_DIRECTORY | O_NOFOLLOW | O_CLOEXEC)
                if next < 0 && errno == ENOENT && create && index == components.count - 1 {
                    guard mkdirat(parent, component, 0o700) == 0 else { throw Self.failure("Could not create the login startup directory.") }
                    next = openat(parent, component, O_RDONLY | O_DIRECTORY | O_NOFOLLOW | O_CLOEXEC)
                }
                guard next >= 0 else { throw NSError(domain: NSPOSIXErrorDomain, code: Int(errno)) }
                close(parent)
                parent = next
                var info = stat()
                guard fstat(parent, &info) == 0, info.st_mode & S_IFMT == S_IFDIR,
                      [uid_t(0), getuid()].contains(info.st_uid), info.st_mode & 0o022 == 0 else {
                    throw Self.failure("The login startup directory has unsafe ownership or permissions.")
                }
            }
            var info = stat()
            guard fstat(parent, &info) == 0, info.st_uid == getuid() else {
                throw Self.failure("The login startup directory belongs to another user.")
            }
            return parent
        } catch { close(parent); throw error }
    }

    static func command(_ arguments: [String]) async throws -> CommandResult {
        try await Task.detached(priority: .utility) { try runCommand(arguments) }.value
    }

    private static func runCommand(_ arguments: [String]) throws -> CommandResult {
        let process = Process()
        process.executableURL = URL(fileURLWithPath: "/bin/launchctl")
        process.arguments = arguments
        process.environment = ["PATH": "/usr/bin:/bin:/usr/sbin:/sbin", "LC_ALL": "C"]
        let output = Pipe()
        process.standardOutput = output; process.standardError = output
        process.standardInput = FileHandle.nullDevice
        let reader = output.fileHandleForReading
        defer { try? reader.close() }
        let descriptor = reader.fileDescriptor
        guard fcntl(descriptor, F_SETFL, O_NONBLOCK) == 0 else { throw failure("Could not inspect login startup.") }
        try process.run()
        try? output.fileHandleForWriting.close()
        var data = Data()
        let deadline = Date().addingTimeInterval(5)
        var failed = false
        func drain() {
            var bytes = [UInt8](repeating: 0, count: 4096)
            while true {
                let count = Darwin.read(descriptor, &bytes, bytes.count)
                if count <= 0 { return }
                if data.count + count > 65_536 { failed = true; return }
                data.append(contentsOf: bytes.prefix(count))
            }
        }
        while process.isRunning && Date() < deadline && !failed {
            drain()
            Thread.sleep(forTimeInterval: 0.01)
        }
        if process.isRunning {
            process.terminate()
            let grace = Date().addingTimeInterval(0.25)
            while process.isRunning && Date() < grace { drain(); Thread.sleep(forTimeInterval: 0.01) }
            if process.isRunning { _ = kill(process.processIdentifier, SIGKILL) }
            // No unbounded waitUntilExit; launchctl is our direct child only.
            let reap = Date().addingTimeInterval(0.5)
            while process.isRunning && Date() < reap { Thread.sleep(forTimeInterval: 0.01) }
            throw failure("The login startup operation timed out. Please retry.")
        }
        drain()
        guard !failed else { throw failure("Could not safely inspect login startup output.") }
        return CommandResult(status: process.terminationStatus, text: String(decoding: data, as: UTF8.self))
    }
}

private extension OwnedLoginAgent.CommandResult {
    func checked() throws -> Self {
        guard status == 0 else { throw OwnedLoginAgent.failure("The login startup operation failed. Please retry.") }
        return self
    }
}

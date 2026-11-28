import CryptoKit
import Foundation
import ServiceManagement
import Darwin

@MainActor
protocol LoginStartupService: AnyObject {
    var status: SMAppService.Status { get }
    var configuredForLogin: Bool { get }
    func register() async throws
    func unregister() async throws
    func refresh() async
}

extension LoginStartupService {
    var configuredForLogin: Bool { status == .enabled || status == .requiresApproval }
    func refresh() async {}
}

/// Serializes login-item changes and refreshes previously enabled registrations
/// after an app update. The OS remains authoritative for disabled/approval states.
@MainActor
final class LoginStartup {
    static let desiredKey = "loginStartupDesired"
    static let fingerprintKey = "loginStartupRegistrationFingerprint"
    let service: any LoginStartupService
    private let defaults: UserDefaults
    private let fingerprint: () throws -> String
    private let prepareRegistration: () throws -> Void
    private let retryDelay: (Int) async throws -> Void
    private var operation: Task<Void, Never>?
    private var refreshTask: Task<Void, Never>?
    private var startupChecked = false
    private var stopping = false
    private(set) var busy = false
    var onChange: (() -> Void)?
    var onError: ((String) -> Void)?

    var enabled: Bool {
        if service.status == .requiresApproval {
            return defaults.object(forKey: Self.desiredKey) == nil || defaults.bool(forKey: Self.desiredKey)
        }
        return service.configuredForLogin
    }
    var approvalNeeded: Bool { service.status == .requiresApproval }

    init(service: (any LoginStartupService)? = nil, defaults: UserDefaults = .standard,
         fingerprint: @escaping () throws -> String = { try LoginStartup.bundleFingerprint() },
         prepareRegistration: @escaping () throws -> Void,
         retryDelay: @escaping (Int) async throws -> Void = { attempt in
             try await Task.sleep(for: .milliseconds(500 * attempt))
         }) {
        self.service = service ?? LocalLoginStartupService()
        self.defaults = defaults
        self.fingerprint = fingerprint
        self.prepareRegistration = prepareRegistration
        self.retryDelay = retryDelay
    }

    func refresh() {
        onChange?()
        guard !busy && !stopping && refreshTask == nil else { return }
        refreshTask = Task {
            await service.refresh()
            refreshTask = nil
            onChange?()
        }
    }

    func repairOnStartup() {
        guard !startupChecked && !stopping else { return }
        startupChecked = true
        guard !busy else { return }
        begin {
            await self.service.refresh()
            guard self.service.status != .notFound else {
                throw NSError(domain: "NorthstarLoginStartup", code: 4,
                              userInfo: [NSLocalizedDescriptionKey: "Could not check login startup. Reopen Northstar and try again."])
            }
            // Migrate only actual enabled registrations; stored intent alone
            // never enables a disabled or approval-required login service.
            if self.defaults.object(forKey: Self.desiredKey) == nil {
                self.defaults.set(self.enabled, forKey: Self.desiredKey)
            }
            guard self.service.status == .enabled && self.defaults.bool(forKey: Self.desiredKey) else { return }
            let current = try self.fingerprint()
            guard self.defaults.string(forKey: Self.fingerprintKey) != current else { return }
            try self.prepareRegistration()
            // Recheck consent immediately before changing the registration.
            guard self.service.status == .enabled else { return }
            try await self.service.unregister()
            try await self.register(fingerprint: current, afterUnregister: true)
        }
    }

    func setEnabled(_ enabled: Bool) {
        guard !busy && !stopping else { return }
        defaults.set(enabled, forKey: Self.desiredKey)
        begin {
            await self.service.refresh()
            if enabled {
                // Requiring approval can mean the user revoked consent in
                // System Settings. Re-registration must never bypass that.
                guard self.service.status != .requiresApproval else { return }
                let current = try self.fingerprint()
                try self.prepareRegistration()
                let replace = self.service.status == .enabled &&
                    self.defaults.string(forKey: Self.fingerprintKey) != current
                if replace {
                    try await self.service.unregister()
                } else if self.service.status == .enabled {
                    return
                }
                try await self.register(fingerprint: current, afterUnregister: replace)
            } else {
                // A valid RunAtLoad plist may be configured but not loaded.
                // Explicit Off must remove it even when status is notRegistered.
                try await self.service.unregister()
            }
        }
    }

    /// Finish any existing repair while the GUI is still running, so its helper
    /// exits without reopening the app and the enabled startup preference survives.
    func prepareToQuit() async {
        stopping = true
        await operation?.value
        await refreshTask?.value
    }
    func resumeAfterFailedQuit() { stopping = false }

    private func begin(_ action: @escaping @MainActor () async throws -> Void) {
        busy = true
        onChange?()
        operation = Task {
            defer { busy = false; operation = nil; onChange?() }
            await refreshTask?.value
            do { try await action() }
            catch { onError?("Could not change login startup: \(error.localizedDescription)") }
        }
    }

    private func register(fingerprint: String, afterUnregister: Bool) async throws {
        // Apple's completion callback normally suffices. A bounded delay also
        // handles documented transient launchd teardown failures after upgrades.
        for attempt in 0..<4 {
            guard service.status != .requiresApproval else { return }
            if attempt > 0 {
                try await retryDelay(attempt)
                guard service.status != .requiresApproval else { return }
            } else if afterUnregister {
                await Task.yield()
                guard service.status != .requiresApproval else { return }
            }
            do {
                try await service.register()
                defaults.set(fingerprint, forKey: Self.fingerprintKey)
                return
            } catch {
                guard service.status != .requiresApproval else { return }
                guard afterUnregister && attempt < 3 && Self.isTransientTeardown(error) else { throw error }
            }
        }
    }

    private static func isTransientTeardown(_ error: Error) -> Bool {
        let failure = error as NSError
        if failure.domain == NSPOSIXErrorDomain {
            return [Int(EPERM), Int(EBUSY), Int(EAGAIN)].contains(failure.code)
        }
        if failure.domain == SMAppServiceErrorDomain {
            if [Int(EPERM), Int(kSMErrorAlreadyRegistered), Int(kSMErrorServiceUnavailable)].contains(failure.code) { return true }
            // Newer SMAppService versions wrap the launchd/POSIX error.
            if let underlying = failure.userInfo[NSUnderlyingErrorKey] as? NSError,
               underlying.domain == NSPOSIXErrorDomain {
                return [Int(EPERM), Int(EBUSY), Int(EAGAIN)].contains(underlying.code)
            }
        }
        return false
    }

    /// Hash public app/helper code and launch metadata, including same-version
    /// rebuilds. Stream code files so startup does not retain executable copies.
    static func bundleFingerprint(bundle: Bundle = .main) throws -> String {
        guard let executable = bundle.executableURL,
              bundle.bundleURL.pathExtension == "app" else {
            throw NSError(domain: "NorthstarLoginStartup", code: 1,
                          userInfo: [NSLocalizedDescriptionKey: "Open the installed Northstar app to configure startup."])
        }
        let files = [executable,
                     bundle.bundleURL.appendingPathComponent("Contents/MacOS/NorthstarLogin"),
                     bundle.bundleURL.appendingPathComponent("Contents/Library/LaunchAgents/dev.northstar.login.plist"),
                     bundle.bundleURL.appendingPathComponent("Contents/Info.plist")]
        var hasher = SHA256()
        hasher.update(data: Data(bundle.bundleURL.standardizedFileURL.path.utf8))
        hasher.update(data: Data([0]))
        for file in files {
            hasher.update(data: Data(file.lastPathComponent.utf8))
            hasher.update(data: Data([0]))
            let handle = try FileHandle(forReadingFrom: file)
            defer { try? handle.close() }
            while let data = try handle.read(upToCount: 262_144), !data.isEmpty {
                hasher.update(data: data)
            }
        }
        return hasher.finalize().map { String(format: "%02x", $0) }.joined()
    }
}

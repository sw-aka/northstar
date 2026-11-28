import Darwin
import Foundation
import Security

/// Public GUI-login identity only; contains no account or authentication data.
public enum LoginSession {
    public static let preferencesDomain = "dev.northstar.client"
    public static let handledSessionKey = "loginStartupHandledSession"

    public static func currentIdentity() -> String? {
        var session: SecuritySessionId = 0
        guard SessionGetInfo(callerSecuritySession, &session, nil) == errSecSuccess,
              session != 0, session != callerSecuritySession else { return nil }
        var bytes = [CChar](repeating: 0, count: 128)
        var size = bytes.count
        guard sysctlbyname("kern.bootsessionuuid", &bytes, &size, nil, 0) == 0,
              size > 1, size <= bytes.count else { return nil }
        let boot = String(decoding: bytes.prefix(size).prefix { $0 != 0 }.map { UInt8(bitPattern: $0) }, as: UTF8.self)
        guard UUID(uuidString: boot) != nil else { return nil }
        return "\(boot.lowercased()):\(getuid()):\(session)"
    }

    /// Persist before registering a RunAtLoad helper and keep through Quit. A
    /// delayed helper in this login must not reopen the app; next login can.
    public static func markHandled() throws {
        guard let identity = currentIdentity(), let defaults = preferences() else {
            throw markerError()
        }
        defaults.set(identity, forKey: handledSessionKey)
        guard defaults.synchronize() else { throw markerError() }
    }

    public static func automaticLaunchAlreadyHandled() -> Bool {
        guard let identity = currentIdentity(), let defaults = preferences() else {
            // Keep first normal login startup available if OS identity lookup
            // fails. The GUI then refuses new registration without a marker.
            return false
        }
        return defaults.string(forKey: handledSessionKey) == identity
    }

    // Foundation forbids passing the current app's own bundle identifier to
    // init(suiteName:). The GUI uses its standard store; a separately identified
    // helper can use the documented other-application preference domain.
    static func preferences(
        bundleIdentifier: String? = Bundle.main.bundleIdentifier,
        standard: UserDefaults = .standard,
        makeSuite: (String) -> UserDefaults? = { UserDefaults(suiteName: $0) }
    ) -> UserDefaults? {
        if bundleIdentifier == preferencesDomain { return standard }
        return makeSuite(preferencesDomain)
    }

    private static func markerError() -> NSError {
        NSError(domain: "NorthstarLoginStartup", code: 2,
                userInfo: [NSLocalizedDescriptionKey: "Could not confirm this login session. Reopen Northstar before changing startup."])
    }
}

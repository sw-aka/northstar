import AppKit
import SwiftUI
import ServiceManagement
import NorthstarCore

@MainActor
final class AppModel: ObservableObject {
    @Published var status: ServiceStatus?
    @Published var countries: [ServerCountry] = []
    @Published var serviceAvailable = false
    @Published private(set) var statusPending = false
    @Published private(set) var statusUpdating = false
    var updatingStatus: Bool { busy || statusUpdating }
    @Published var busy = false {
        didSet {
            if busy && !oldValue { invalidateStatus() }
            if !busy && oldValue && !stopping {
                Task {
                    // An earlier read must finish before requesting the post-operation report.
                    while reading && !busy && !stopping { try? await Task.sleep(for: .milliseconds(100)) }
                    await refresh()
                }
            }
            if busy != oldValue { onStatusChange?() }
        }
    }
    @Published var stopping = false {
        didSet { if stopping != oldValue { onStatusChange?() } }
    }
    @Published var error: String?
    @Published var page: AppPage = .vpn { didSet { transfers.pageVisible = windowVisible && page == .files } }
    @Published var sidebarVisibility = NavigationSplitViewVisibility.all
    @Published var startAtLogin = false
    @Published var loginApprovalNeeded = false
    @Published private(set) var loginStartupBusy = false
    @Published var notificationsEnabled = UserDefaults.standard.bool(forKey: "connectionNotifications")
    @Published var notificationPermissionPending = false
    private let notifications = ConnectionNotifications()
    let transfers = TransfersModel()
    @Published private(set) var browserSigningIn = false
    private let browserLogin = BrowserLogin()
    private var browserLoginCanceled = false
    func beginBrowserSignIn() {
        guard !busy && !stopping && serviceAvailable && status?.loggedIn != true else { return }
        guard !statusPending else { error = "Wait for the background service before signing in."; return }
        guard status?.firewall?.active != true else { error = "Turn off the kill switch before opening browser sign-in."; return }
        busy = true; browserSigningIn = true; browserLoginCanceled = false; error = nil
        Task {
            defer { busy = false; browserSigningIn = false }
            do {
                let client = client
                let result = try await Task.detached { try client.send(ServiceRequest("login_begin")) }.value
                guard !browserLoginCanceled && !stopping else { return }
                guard let value = result.loginUrl, let url = URL(string: value), Self.isNordSignInURL(url) else {
                    throw ClientError("login_failed", "Browser sign-in is unavailable.")
                }
                let callback = try await browserLogin.authenticate(url)
                guard !browserLoginCanceled && !stopping else { return }
                // The callback stays in memory and travels only over the authenticated local socket.
                let response = try await Task.detached { try client.send(ServiceRequest("login_complete", callback: callback.absoluteString)) }.value
                if let status = response.status { receive(status) }
            } catch let failure as ClientError where failure.code == "login_canceled" {
                // Canceling sign-in leaves the existing account state alone.
            } catch {
                // Authentication errors may contain a private URL. Never display or log them.
                self.error = "Could not complete browser sign-in. Please retry or use an access token."
            }
        }
    }
    private static func isNordSignInURL(_ url: URL) -> Bool {
        guard url.scheme == "https", url.user == nil, url.password == nil, url.fragment == nil,
              url.port == nil || url.port == 443, let host = url.host else { return false }
        guard host == "api.nordvpn.com", url.path == "/v1/users/oauth/login-redirect", let query = URLComponents(url: url, resolvingAgainstBaseURL: false)?.queryItems else { return false }
        return query.count == 1 && query[0].name == "attempt" && query[0].value?.isEmpty == false
    }
    func cancelBrowserSignIn() { browserLoginCanceled = true; browserLogin.cancel() }
    func setNotificationsEnabled(_ enabled: Bool) {
        guard !notificationPermissionPending else { return }
        if !enabled {
            notificationsEnabled = false
            UserDefaults.standard.set(false, forKey: "connectionNotifications")
            return
        }
        notificationPermissionPending = true
        Task {
            defer { notificationPermissionPending = false }
            do {
                let granted = try await notifications.requestPermission()
                notificationsEnabled = granted
                UserDefaults.standard.set(granted, forKey: "connectionNotifications")
                if !granted { error = "Notifications are turned off for Northstar. You can allow them in System Settings → Notifications." }
            } catch { self.error = "Could not enable notifications: \(error.localizedDescription)" }
        }
    }
    private(set) lazy var loginStartup: LoginStartup = {
        let startup = LoginStartup(prepareRegistration: { try LoginSession.markHandled() })
        startup.onChange = { [weak self, weak startup] in
            guard let self, let startup else { return }
            startAtLogin = startup.enabled
            loginApprovalNeeded = startup.approvalNeeded
            loginStartupBusy = startup.busy
        }
        startup.onError = { [weak self] message in self?.error = message }
        return startup
    }()
    func refreshLoginSetting() { loginStartup.refresh() }
    func repairLoginStartup() { loginStartup.repairOnStartup() }
    func setStartAtLogin(_ enabled: Bool) {
        guard !stopping else { return }
        loginStartup.setEnabled(enabled)
    }
    func resumeLoginStartupAfterFailedQuit() { loginStartup.resumeAfterFailedQuit() }
    func openLoginSettings() { SMAppService.openSystemSettingsLoginItems() }
    private var reading = false
    private var statusGeneration = 0
    @Published private(set) var loadingCountries = false
    private(set) var countryLoadError: String?
    private var nextCountryLoad = Date.distantPast
    let client = ServiceClient()
    @Published var windowVisible = false { didSet { transfers.pageVisible = windowVisible && page == .files } }
    private var dismissedServiceError: String?
    var authenticationRequired: Bool { status?.authRequired == true }
    var visibleError: String? {
        let message = error ?? status?.error
        if authenticationRequired && message == ServiceStatus.signInAgainMessage { return nil }
        if error == nil && status?.error == dismissedServiceError { return nil }
        return message
    }
    var confirmedVPNConnected: Bool { serviceAvailable && !statusPending && status?.vpnConnected == true }
    var confirmedMeshRouting: Bool { serviceAvailable && !statusPending && status?.meshRouting?.state == "connected" }
    var confirmedMeshEnabled: Bool { serviceAvailable && !statusPending && status?.meshEnabled == true }
    var vpnDisplayLabel: String { statusPending ? "Status unavailable" : status?.vpnLabel ?? "Service unavailable" }
    var meshRouteRequested: Bool { status?.meshRouting?.exitPeer != nil }
    var meshRouteDisplayLabel: String {
        guard !statusPending else { return "Meshnet routing status unavailable" }
        switch status?.meshRouting?.state {
        case "authentication_required": return "Sign in again to use Meshnet routing"
        case "connected": return "Connected through Meshnet"
        case "connecting": return "Connecting through Meshnet…"
        case "reconnecting": return "Reconnecting through Meshnet…"
        case "waiting_for_network": return "Meshnet routing is waiting for internet…"
        default: return "Meshnet internet routing is off"
        }
    }
    var connectionDisplayLabel: String { meshRouteRequested ? meshRouteDisplayLabel : vpnDisplayLabel }
    var meshDisplayLabel: String { statusPending ? "Meshnet status unavailable" : status?.meshLabel ?? "Meshnet is off" }
    var protocolLabel: String {
        switch status?.vpnProtocol {
        case "nordlynx": "NordLynx"
        case "openvpn_udp": "OpenVPN (UDP)"
        case "openvpn_tcp": "OpenVPN (TCP)"
        default: "VPN"
        }
    }
    var vpnActive: Bool { status.map { $0.vpnDesired ?? ($0.vpn != "disconnected") } ?? false }
    var connectionDetail: String {
        guard !statusPending else { return "Waiting for a current report from the background service." }
        guard serviceAvailable else { return "Set up the background service in Account." }
        if authenticationRequired { return "Update your Nord sign-in in Account to resume your connections." }
        guard status?.loggedIn == true else { return "Sign in with your Nord account to connect." }
        if meshRouteRequested {
            let name = status?.meshRouting?.exitName ?? "the selected Meshnet device"
            return confirmedMeshRouting ? "VPN is disconnected. Internet traffic uses \(name)." : "VPN is disconnected. Waiting to route internet traffic through \(name)."
        }
        if let paused = status?.pausedUntil, status?.vpn == "paused" {
            let date = Date(timeIntervalSince1970: TimeInterval(paused))
            return "Resumes at \(date.formatted(date: .omitted, time: .shortened))"
        }
        if status?.vpnConnected == true { return [status?.city, status?.country].compactMap { $0 }.joined(separator: ", ") }
        if status?.network == "offline" { return "Reconnects when internet access returns." }
        if status?.vpn == "trusted_network" { return "Automatic VPN connections are paused on this trusted network. You can connect manually." }
        if vpnActive { return "Establishing an encrypted connection…" }
        return "Internet traffic is not using the VPN."
    }
    var pollInterval: Duration {
        if windowVisible || busy { return .seconds(2) }
        if authenticationRequired && !statusPending { return .seconds(10) }
        if statusPending || ["connecting", "reconnecting", "waiting_for_network"].contains(status?.vpn ?? "") || ["reconnecting", "waiting_for_network"].contains(status?.meshnet ?? "") || (meshRouteRequested && !confirmedMeshRouting) { return .seconds(3) }
        return .seconds(10)
    }
    private func invalidateStatus(updating: Bool = true) {
        statusGeneration += 1
        statusUpdating = updating
        if !statusPending { statusPending = true; onStatusChange?() }
    }
    func dismissError() { error = nil; dismissedServiceError = status?.error }
    func receive(_ result: ServiceStatus) {
        let wasPending = statusPending
        let becameAvailable = !serviceAvailable
        if status?.authRequired == true && result.authRequired != true && result.loggedIn && error == ServiceStatus.signInAgainMessage {
            error = nil
        }
        if becameAvailable { serviceAvailable = true }
        if statusPending { statusPending = false }
        if statusUpdating { statusUpdating = false }
        if result.error != dismissedServiceError { dismissedServiceError = nil }
        if status != result {
            if notificationsEnabled { notifications.update(from: status, to: result) }
            status = result; onStatusChange?()
        }
        if wasPending || becameAvailable { onStatusChange?() }
        transfers.updateMeshAvailability(result.meshEnabled)
    }
    var onStatusChange: (() -> Void)?
    var serviceNeedsUpdate: Bool {
        guard let installed = status?.version, let bundled = Bundle.main.object(forInfoDictionaryKey: "CFBundleShortVersionString") as? String else { return false }
        return installed != bundled
    }
    func setAutoConnectLocation(_ selection: String) {
        let location: AutoConnectLocation
        switch selection {
        case "last_country": location = .lastCountry
        case "recommended": location = .recommended
        default: location = .country(selection)
        }
        perform(ServiceRequest("preferences", autoConnectLocation: location))
    }

    func startService() async {
        guard !stopping else { return }
        reading = true
        defer { reading = false }
        do {
            let client = client
            let result = try await Task.detached { try client.send(ServiceRequest("start")) }.value
            if let status = result.status { receive(status) }
        } catch {
            serviceAvailable = false
            page = .account
            self.error = "Start or update the background service using Install background service below."
        }
    }
    func stopService() async throws {
        stopping = true
        await loginStartup.prepareToQuit()
        invalidateStatus(updating: false)
        cancelBrowserSignIn()
        try await transfers.shutdown()
        let deadline = Date().addingTimeInterval(50)
        while reading || busy || loadingCountries {
            guard Date() < deadline else { throw ClientError("service_busy", "An operation is still finishing. Please retry Quit shortly.") }
            try await Task.sleep(for: .milliseconds(100))
        }
        let client = client
        do { _ = try await Task.detached { try client.send(ServiceRequest("stop")) }.value }
        catch let failure as ClientError where failure.code == "service_unavailable" && !ServiceClient.isServiceRunning { return }
        let stoppedDeadline = Date().addingTimeInterval(5)
        while ServiceClient.isServiceRunning {
            guard Date() < stoppedDeadline else { throw ClientError("stop_failed", "The networking service has not stopped. Please retry Quit.") }
            try await Task.sleep(for: .milliseconds(100))
        }
    }
    func refresh() async {
        guard !reading && !busy && !stopping else { return }
        reading = true
        let epoch = statusGeneration
        defer { reading = false }
        do {
            let client = client
            let result = try await Task.detached { try client.status() }.value
            guard epoch == statusGeneration && !busy && !stopping else { return }
            receive(result)
            if windowVisible && countries.isEmpty && !loadingCountries && result.network != "offline" && Date() >= nextCountryLoad { await loadCountries() }
        } catch {
            guard epoch == statusGeneration && !busy && !stopping else { return }
            if let failure = error as? ClientError, failure.code == "service_read", ServiceClient.isServiceRunning {
                // Keep settings available for recovery, but never present stale protection as current.
                statusUpdating = false
                if !statusPending { statusPending = true; onStatusChange?() }
                transfers.updateMeshAvailability(false)
                return
            }
            if statusPending { statusPending = false }
            if statusUpdating { statusUpdating = false }
            if serviceAvailable || status != nil {
                serviceAvailable = false; status = nil
                transfers.updateMeshAvailability(false)
                onStatusChange?()
            }
        }
    }
    func loadCountries() async {
        guard !loadingCountries && !stopping else { return }
        loadingCountries = true
        nextCountryLoad = Date().addingTimeInterval(30)
        defer { loadingCountries = false }
        do {
            let client = client
            countries = try await Task.detached { try client.countries() }.value
            if error == countryLoadError { error = nil }
            countryLoadError = nil
        } catch {
            countryLoadError = error.localizedDescription
            self.error = countryLoadError
        }
    }
    func perform(_ request: ServiceRequest) {
        guard !busy && !stopping else { return }
        if !serviceAvailable { page = .account; return }
        if status?.loggedIn != true && !["login", "network_preferences"].contains(request.op) { page = .account; return }
        busy = true; error = nil
        Task {
            defer { busy = false }
            do {
                let client = client
                let response = try await Task.detached { try client.send(request) }.value
                if let result = response.status { receive(result) }
            } catch {
                let message = error.localizedDescription
                // A rejected replacement token still needs explicit feedback,
                // even when the previous sign-in already requires recovery.
                self.error = request.op == "login" && message == ServiceStatus.signInAgainMessage
                    ? "Could not sign in with this access token. Enter a new token and try again." : message
            }
        }
    }
    func connect(_ code: String? = nil) { perform(ServiceRequest("connect", country: code, quick: code == nil ? true : nil)) }
    func toggleVPN() {
        if status?.vpn == "paused" { perform(ServiceRequest("resume")) }
        else if vpnActive { perform(ServiceRequest("disconnect")) }
        else { connect() }
    }
    func installService() {
        guard !busy && !stopping else { return }
        guard let script = Bundle.main.url(forResource: "install-service", withExtension: "sh") else {
            error = "Build and open the packaged Northstar.app to install the background service."; return
        }
        let quote: (String) -> String = { "'" + $0.replacingOccurrences(of: "'", with: "'\\''") + "'" }
        let shell = "/bin/sh \(quote(script.path)) \(getuid())"
        let escaped = shell.replacingOccurrences(of: "\\", with: "\\\\").replacingOccurrences(of: "\"", with: "\\\"")
        let expression = "do shell script \"\(escaped)\" with administrator privileges"
        busy = true; error = nil
        Task {
            do {
                try await Task.detached {
                    let process = Process(); process.executableURL = URL(fileURLWithPath: "/usr/bin/osascript")
                    process.arguments = ["-e", expression]
                    let pipe = Pipe(); process.standardError = pipe; process.standardOutput = FileHandle.nullDevice
                    try process.run(); process.waitUntilExit()
                    guard process.terminationStatus == 0 else { throw ClientError("install_failed", "Service installation was cancelled or failed. You can also run the bundled installer from Terminal.") }
                }.value
                busy = false
                await refresh()
            } catch { busy = false; self.error = error.localizedDescription }
        }
    }
}

enum AppPage: String, CaseIterable {
    case vpn = "Overview", locations = "Locations", meshnet = "Devices", files = "Files", account = "Account", settings = "Settings"
    var shortcut: KeyEquivalent {
        switch self { case .vpn: "1"; case .locations: "2"; case .meshnet: "3"; case .files: "4"; case .settings: ","; case .account: "5" }
    }
    var symbol: String { switch self { case .vpn: "house"; case .locations: "globe.europe.africa"; case .meshnet: "point.3.connected.trianglepath.dotted"; case .files: "folder"; case .account: "person.crop.circle"; case .settings: "gearshape" } }
}

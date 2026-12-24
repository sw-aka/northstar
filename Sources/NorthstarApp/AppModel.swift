import AppKit
import SwiftUI
import ServiceManagement
import NorthstarCore

@MainActor
final class AppModel: ObservableObject {
    @Published var status: ServiceStatus?
    @Published var countries: [ServerCountry] = []
    @Published var serviceAvailable = false
    /// The service has not answered since this app opened. Nothing is known yet,
    /// so views must not show a missing setup, sign-in or connection.
    @Published private(set) var starting = true
    /// The service restores its connections first and may answer late meanwhile.
    private let connectionsRestoredBy = Date().addingTimeInterval(30)
    @Published private(set) var statusPending = false
    @Published private(set) var statusUpdating = false
    var updatingStatus: Bool { showsBusy || statusUpdating }
    /// Whether views show the running request. A setting is usually saved within
    /// a moment, and showing that would only make the window flash.
    @Published private(set) var showsBusy = false
    private var showBusyLater: Task<Void, Never>?
    private var savingSetting = false
    /// Changes made before a quick request finished, which run after it.
    private var queued: [ServiceRequest] = []
    /// A request is running. Not published: views use `showsBusy`.
    var busy = false {
        didSet {
            if busy && !oldValue { showBusy() }
            if !busy { showBusyLater?.cancel(); if showsBusy { showsBusy = false } }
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
    @Published var settingsCategory = SettingsCategory.general
    func openSettings(_ category: SettingsCategory) { settingsCategory = category; page = .settings }
    @Published var sidebarVisibility = NavigationSplitViewVisibility.all
    @Published var startAtLogin = false
    @Published var loginApprovalNeeded = false
    @Published private(set) var loginStartupBusy = false
    @Published var notificationsEnabled = UserDefaults.standard.bool(forKey: "connectionNotifications")
    @Published var notificationPermissionPending = false
    private let notifications = ConnectionNotifications()
    let transfers = TransfersModel()
    let updates = UpdateModel()
    init() { updates.app = self }
    /// The service holds an accepted sign-in until the user allows a new Meshnet device.
    @Published var confirmingMeshSetup = false
    func setUpMeshAgain() { perform(ServiceRequest("login_reset_meshnet")) }
    func cancelMeshSetup() { perform(ServiceRequest("login_cancel")) }
    private func offersMeshSetup(_ error: Error) -> Bool {
        guard (error as? ClientError)?.code == ServiceResponse.meshDeviceMissing else { return false }
        page = .account
        confirmingMeshSetup = true
        return true
    }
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
    /// The kill switch blocks the internet and no connection carries traffic.
    var internetBlocked: Bool {
        serviceAvailable && !statusPending && status?.firewall?.active == true && !confirmedVPNConnected && !confirmedMeshRouting
    }
    var vpnDisplayLabel: String { starting ? "Starting…" : statusPending ? "Status unavailable" : status?.vpnLabel ?? "Service unavailable" }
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
    var meshDisplayLabel: String { starting ? "Meshnet is starting…" : statusPending ? "Meshnet status unavailable" : status?.meshLabel ?? "Meshnet is off" }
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
            let resumes = "Resumes at \(date.formatted(date: .omitted, time: .shortened))"
            return internetBlocked ? "\(resumes). The kill switch blocks the internet until then." : resumes
        }
        if status?.vpnConnected == true { return [status?.city, status?.country].compactMap { $0 }.joined(separator: ", ") }
        if status?.network == "offline" { return "Reconnects when internet access returns." }
        if internetBlocked && !vpnActive { return "The kill switch is set to Keep blocked. Connect to get online, or change the kill switch." }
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
    private func showBusy() {
        guard savingSetting else { showsBusy = true; invalidateStatus(); return }
        // Reads that started earlier may miss the change.
        statusGeneration += 1
        showBusyLater = Task {
            try? await Task.sleep(for: .milliseconds(800))
            guard !Task.isCancelled && busy else { return }
            showsBusy = true; invalidateStatus()
        }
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
        // The service repaired its firewall, so a failed request's message about it is outdated.
        let repaired = status?.firewall?.error != nil && result.firewall?.error == nil
            || status?.meshRouting?.hosting != true && result.meshRouting?.hosting == true
        if repaired {
            if let shown = error, ServiceStatus.asksForReinstall(shown) { error = nil }
            serviceRepairs += 1
        }
        if becameAvailable { serviceAvailable = true }
        if starting { starting = false }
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
    /// Counts recoveries, so a page can load again what the problem prevented.
    @Published private(set) var serviceRepairs = 0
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
            starting = false; onStatusChange?()
            page = .account
            // Without a service the Account page shows the setup steps. That is
            // the normal first start, so it is not reported as an error.
            if (error as? ClientError)?.code != "service_unavailable" {
                self.error = "Could not start the background service. \(error.localizedDescription)"
            }
        }
    }
    /// What Quit ends, including a connection that is paused or being restored.
    var quitStopsVPN: Bool { serviceAvailable && ["connected", "connecting", "reconnecting", "waiting_for_network", "paused"].contains(status?.vpn ?? "") }
    var quitStopsMeshnet: Bool { serviceAvailable && ["connected", "reconnecting", "waiting_for_network"].contains(status?.meshnet ?? "") }
    var staysBlockedAfterQuit: Bool { serviceAvailable && status?.networkPreferences?.killSwitch == "strict" }
    func stopService(unblock: Bool = false) async throws {
        stopping = true
        queued = []
        await loginStartup.prepareToQuit()
        invalidateStatus(updating: false)
        try await transfers.shutdown()
        let deadline = Date().addingTimeInterval(50)
        while reading || busy || loadingCountries {
            guard Date() < deadline else { throw ClientError("service_busy", "An operation is still finishing. Please retry Quit shortly.") }
            try await Task.sleep(for: .milliseconds(100))
        }
        let client = client
        do { _ = try await Task.detached { try client.send(ServiceRequest("stop", unblock: unblock ? true : nil)) }.value }
        catch let failure as ClientError where !unblock && failure.code == "service_unavailable" && !ServiceClient.isServiceRunning { return }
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
                if Date() < connectionsRestoredBy && status != nil && !statusPending && !confirmedVPNConnected && !confirmedMeshRouting && !confirmedMeshEnabled { return }
                // Keep settings available for recovery, but never present stale protection as current.
                statusUpdating = false
                if !statusPending { statusPending = true; onStatusChange?() }
                transfers.updateMeshAvailability(false)
                return
            }
            if starting { starting = false; onStatusChange?() }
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
    /// Requests that save a setting. Others change a connection or the account,
    /// and are shown at once.
    private static let settingRequests: Set = ["preferences", "network_preferences", "trust_network", "clear_recents", "mesh_direct", "mesh_host"]
    func perform(_ request: ServiceRequest) {
        guard !stopping else { return }
        if busy {
            // The controls still look available until the request is shown.
            if !showsBusy && queued.last != request { queued.append(request) }
            return
        }
        if !serviceAvailable { page = .account; return }
        if status?.loggedIn != true && !["login", "login_reset_meshnet", "login_cancel", "network_preferences"].contains(request.op) { page = .account; return }
        savingSetting = Self.settingRequests.contains(request.op)
        busy = true
        savingSetting = false
        if error != nil { error = nil }
        Task {
            defer {
                busy = false
                if !stopping && !queued.isEmpty { perform(queued.removeFirst()) }
            }
            do {
                let client = client
                let response = try await Task.detached { try client.send(request) }.value
                if let result = response.status { receive(result) }
                // Controls show the reported value even when nothing changed.
                objectWillChange.send()
            } catch where offersMeshSetup(error) {
                // The Account page asks what to do.
            } catch {
                // Saving the next setting would hide this error.
                queued.removeAll { Self.settingRequests.contains($0.op) }
                let message = error.localizedDescription
                // A rejected replacement token still needs explicit feedback,
                // even when the previous sign-in already requires recovery.
                self.error = request.op == "login" && message == ServiceStatus.signInAgainMessage
                    ? "Could not sign in with this access token. Enter a new token and try again." : message
                // The window shows the error. Without it, only the menu bar menu does.
                if notificationsEnabled && !windowVisible, let shown = self.error { notifications.problem(shown) }
            }
        }
    }
    func connect(_ code: String? = nil, city: UInt64? = nil) {
        perform(ServiceRequest("connect", country: code, city: city, quick: code == nil ? true : nil))
    }
    /// Asks for attention when a device wants to send files and nobody is looking at them.
    func notifyWaitingFiles() {
        guard notificationsEnabled && !(windowVisible && page == .files && NSApp.isActive) else { return }
        notifications.filesWaiting { [weak self] in self?.page = .files; self?.onShowWindow?() }
    }
    func notifyUpdate(_ release: AppRelease) {
        // Once per version, and only when the window cannot show it.
        let key = "updateNotifiedVersion", version = release.version.description
        guard notificationsEnabled && !windowVisible && UserDefaults.standard.string(forKey: key) != version else { return }
        UserDefaults.standard.set(version, forKey: key)
        notifications.updateAvailable(version) { [weak self] in self?.showUpdate() }
    }
    func showUpdate() { onShowWindow?(); updates.open() }
    var onShowWindow: (() -> Void)?
    var connectionActionTitle: String {
        meshRouteRequested ? "Stop Routing" : status?.vpn == "paused" ? "Resume VPN" : vpnActive ? "Disconnect" : "Quick Connect"
    }
    /// The main connection button and its menu command.
    func toggleConnection() {
        if meshRouteRequested { perform(ServiceRequest("mesh_route")) } else { toggleVPN() }
    }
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
        let previous = error
        busy = true; error = nil
        Task {
            do {
                let result = try await Task.detached { try UpdateClient.run("/usr/bin/osascript", ["-e", expression]) }.value
                // The administrator prompt was dismissed.
                guard result.status == 0 || !result.error.contains("(-128)") else { busy = false; error = previous; return }
                guard result.status == 0 else {
                    // The installer's last line says why it stopped.
                    let reason = UpdateClient.scriptMessage(result.error).split(whereSeparator: \.isNewline).last.map(String.init)
                    throw ClientError("install_failed", "Could not install the background service. \(reason ?? "Try again, or run the bundled installer from Terminal.")")
                }
                busy = false
                await refresh()
                serviceRepairs += 1
            } catch { busy = false; self.error = error.localizedDescription }
        }
    }
}

enum AppPage: String, CaseIterable {
    case vpn = "Overview", locations = "Locations", meshnet = "Devices", files = "Files", account = "Account", settings = "Settings"
    var symbol: String { switch self { case .vpn: "house"; case .locations: "globe.europe.africa"; case .meshnet: "point.3.connected.trianglepath.dotted"; case .files: "folder"; case .account: "person.crop.circle"; case .settings: "gearshape" } }
}

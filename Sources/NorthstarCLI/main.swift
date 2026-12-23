import Foundation
import NorthstarCore
import Darwin

// Release builds embed an Info.plist with the version in the executable; see
// scripts/package-app.sh. A plain `swift build` reports the development version.
let northstarVersion = Bundle.main.object(forInfoDictionaryKey: "CFBundleShortVersionString") as? String ?? "0.0.0-dev"

let help = """
Northstar \(northstarVersion) - standalone NordVPN and Meshnet client for macOS

Usage: northstar <command> [options]

Commands:
  connect [country]       Connect to a country (GB or United_Kingdom); omit for recommended
  disconnect              Disconnect VPN while preserving Meshnet
  status                  Read this client's VPN and Meshnet state
  countries               List available NordVPN countries
  cities <country>        List cities in a country
  servers [country]       List recommended servers; optional --city NAME or ID
  quick                   Connect using the separate Quick connect location
  pause MINUTES           Pause VPN for 1–1440 minutes, then reconnect
  resume                  Resume a paused VPN
  killswitch off|auto|strict|status
                          PF protection during VPN use, or keep blocked after Quit
  dns [IP ...]|default    Read or set up to three VPN DNS servers
  protocol nordlynx|openvpn_udp|openvpn_tcp|status
                          Select VPN protocol; turn quantum off before OpenVPN
  groups                  List server types available for the configured protocol
  group standard|double_vpn|onion_over_vpn|status
                          Select server type; Onion over VPN requires OpenVPN
  quantum on|off|status   Request NordLynx post-quantum VPN; report actual activation
  trusted list|current   Read saved trusted networks or the recognized router
  trusted add ID|current [label]
  trusted remove ID      Change trusted-network auto-connect exceptions
  lan on|off|status       Allow or block direct local-network access when protected
  recents [clear]         List or clear the five most recently connected countries
  meshnet on|off|status    Control this client's Meshnet device
  autoconnect status      Read VPN and Meshnet startup preferences
  autoconnect vpn|meshnet on|off
                          Connect that service at startup; recover while enabled
  autoconnect country <country|last|recommended>
                          Set a separate startup location; one-off connects keep it
  quickconnect <country|last|recommended|status>
                          Set or read the Quick connect location
  meshnet devices         Read Meshnet devices and permissions
  meshnet route PEER_ID|off|status
                          Route internet through a permitted Meshnet peer;
                          this disconnects any active VPN
  meshnet host on|off|status
                          Allow permitted peers to use this Mac's internet
  meshnet direct on|off|status
                          Let devices try a direct connection, or stay on Nord's relay
  meshnet name <nickname> Rename this device (empty string restores default)
  meshnet peer <ID> name <nickname>
  meshnet peer <ID> permission incoming|routing|lan|files|autoaccept on|off
  meshnet remove <ID> confirm
                          Unregister another device of your own account
  files status            List current file transfers without starting receiving
  files send PEER_IP PATH [PATH ...]
  files receive on|off    Start or stop incoming offers; off cancels downloads
  files autoaccept FOLDER|off
                          Choose automatic downloads for permitted peers only;
                          receiving and that peer's autoaccept grant must be on
  files accept ID FOLDER  Save an incoming transfer in a new folder inside FOLDER
  files cancel|reject ID  Cancel a transfer or decline an incoming offer
  set meshnet on|off       Linux-compatible spelling
  login [--token-stdin] [--new-meshnet-device]
                          Enter a Nord account token privately; the second option
                          adds a new Meshnet device for Northstar if the one it
                          used on this Mac is not in the account
  logout                  Disconnect and unregister this client's Meshnet identity
  service start|stop|status
                          Start or stop the networking service
  doctor                  Check background service availability and authentication

Options:
  --json                  JSON output
  --timeout SECONDS       Maximum connection wait (default 45, maximum 600)
  --socket PATH           Use an alternative service socket
  --city NAME|ID          Select a city with connect or servers
  --server HOSTNAME       Select a server from the server list
  --                      Treat remaining values as arguments, including filenames
  --version               Show version
  -h, --help              Show this help

Install the service from Northstar.app first. Commands never launch or operate
an app window. The official NordVPN app is not required. Generate a token at
https://my.nordaccount.com/dashboard/nordvpn/ and enter it using login or the GUI.
Trusted routers are recognized, not authenticated; adding one allows direct internet
when startup VPN would otherwise connect. Keep-blocked mode can still block it.
PF protection starts with the service, includes connection/bootstrap exceptions and
allows local devices (including local DNS) when LAN access is enabled.
"""

struct Options {
    var command = "status"
    var arguments: [String] = []
    var json = false
    var tokenStdin = false
    var newMeshnetDevice = false
    var timeout: Double = 45
    var socket = ServiceClient.defaultSocket
    var city: String?
    var server: String?
    init(_ arguments: [String]) throws {
        var positionals: [String] = []; var index = 0
        while index < arguments.count {
            switch arguments[index] {
            case "--help", "-h": command = "help"; return
            case "--version":
                command = "version"
                json = json || arguments[(index + 1)...].prefix(while: { $0 != "--" }).contains("--json")
                return
            case "--json": json = true
            case "--": positionals.append(contentsOf: arguments.dropFirst(index + 1)); index = arguments.count; continue
            case "--token-stdin": tokenStdin = true
            case "--new-meshnet-device": newMeshnetDevice = true
            case "--timeout", "--socket", "--city", "--server":
                let flag = arguments[index]; index += 1
                guard index < arguments.count else { throw ClientError("usage", "\(flag) requires a value.") }
                if flag == "--socket" { socket = arguments[index] }
                else if flag == "--city" { city = arguments[index] }
                else if flag == "--server" { server = arguments[index] }
                else {
                    guard let value = Double(arguments[index]), value.isFinite, value > 0, value <= 600 else { throw ClientError("usage", "Timeout must be greater than zero and at most 600 seconds.") }
                    timeout = value
                }
            default:
                guard !arguments[index].hasPrefix("-") else { throw ClientError("usage", "Unknown option. Run northstar --help.") }
                positionals.append(arguments[index])
            }
            index += 1
        }
        if !positionals.isEmpty { command = positionals.removeFirst().lowercased() }
        self.arguments = positionals
        if tokenStdin && command != "login" { throw ClientError("usage", "--token-stdin is only valid with login.") }
        if newMeshnetDevice && command != "login" { throw ClientError("usage", "--new-meshnet-device is only valid with login.") }
        if city != nil && !["connect", "c", "servers"].contains(command) { throw ClientError("usage", "--city is only valid with connect or servers.") }
        if server != nil && !["connect", "c"].contains(command) { throw ClientError("usage", "--server is only valid with connect.") }
    }
}
func json<T: Encodable>(_ value: T) throws {
    let encoder = JSONEncoder(); encoder.outputFormatting = [.prettyPrinted, .sortedKeys, .withoutEscapingSlashes]
    encoder.keyEncodingStrategy = .convertToSnakeCase
    print(String(decoding: try encoder.encode(value), as: UTF8.self))
}
func printStatus(_ status: ServiceStatus, jsonOutput: Bool) throws {
    if jsonOutput { try json(status); return }
    print("VPN: \(status.vpn)")
    if let country = status.country { print("Country: \(country)") }
    if let server = status.server { print("Server: \(server)") }
    if let city = status.city { print("City: \(city)") }
    if let vpnProtocol = status.vpnProtocol { print("Protocol: \(vpnProtocol)") }
    if let group = status.vpnGroup ?? status.networkPreferences?.vpnGroup { print("Server type: \(group)") }
    if let requested = status.networkPreferences?.postQuantum { print("Post-quantum VPN: \(requested ? "requested" : "off") (\(status.postQuantumActive == true ? "active" : "not confirmed active"))") }
    print("Meshnet: \(status.meshnet)")
    if let firewall = status.firewall { print("Kill switch: \(firewall.mode) (\(firewall.active ? "blocking direct traffic" : "inactive"))"); if let error = firewall.error { print("Firewall note: \(error)") } }
    if let until = status.pausedUntil { print("Resumes: \(Date(timeIntervalSince1970: Double(until)).formatted())") }
    if let route = status.meshRouting, let name = route.exitName ?? route.exitPeer { print("Meshnet internet routing: \(route.state) via \(name)") }
    if status.meshRouting?.hosting == true { print("Meshnet traffic hosting: active") }
    else if status.meshRouting?.hostingDesired == true {print("Meshnet traffic hosting: requested, reconnecting")}
    if let name = status.meshName { print("Meshnet device: \(name)") }
    if !status.meshAddresses.isEmpty { print("Meshnet IP: \(status.meshAddresses.joined(separator: ", "))") }
    if let error = status.error { print("Service note: \(error)") }
}
func waitFor(_ client: ServiceClient, timeout: Double, pending: (ServiceStatus) -> Bool = { _ in false }, matches: (ServiceStatus) -> Bool) throws -> ServiceStatus {
    let deadline = ProcessInfo.processInfo.systemUptime + timeout
    var lastError: String?
    repeat {
        let status = try client.status()
        if matches(status) { return status }
        if let error = status.error {
            if !pending(status) { throw ClientError("operation_failed", error) }
            lastError = error
        }
        Thread.sleep(forTimeInterval: 0.3)
    } while ProcessInfo.processInfo.systemUptime < deadline
    let detail = lastError.map { " Last service error: \($0)" } ?? ""
    throw ClientError("timeout", "The requested state was not observed before the timeout. The background operation may still be running; inspect northstar status.\(detail)")
}
private let transferHelper = "/Library/PrivilegedHelperTools/dev.northstar.transfer"
func transferRequest(_ request: [String: Any]) throws -> [String: Any] {
    for path in ["/Library", "/Library/PrivilegedHelperTools", transferHelper] {
        guard let metadata = try? FileManager.default.attributesOfItem(atPath: path),
              (metadata[.ownerAccountID] as? NSNumber)?.uint32Value == 0,
              let mode = metadata[.posixPermissions] as? NSNumber, mode.intValue & 0o022 == 0,
              URL(fileURLWithPath: path).resolvingSymlinksInPath().path == path else {
            throw ClientError("transfer_helper_unavailable", "Update the background service in Northstar's Account page to install file transfers.")
        }
    }
    let payload = try JSONSerialization.data(withJSONObject: request)
    guard payload.count <= 65536 else { throw ClientError("usage", "The file request is too large. Select fewer files.") }
    let process = Process(); process.executableURL = URL(fileURLWithPath: transferHelper); process.arguments = ["request"]
    let input = Pipe(), output = Pipe()
    process.standardInput = input; process.standardOutput = output; process.standardError = FileHandle.nullDevice
    try process.run()
    try input.fileHandleForWriting.write(contentsOf: payload)
    try input.fileHandleForWriting.close()
    let response = output.fileHandleForReading.readDataToEndOfFile(); process.waitUntilExit()
    guard process.terminationStatus == 0 else { throw ClientError("transfers_unavailable", "The file transfer service is unavailable. Enable Meshnet, then use files receive on or files send to start it.") }
    guard response.count <= 8 * 1024 * 1024,
          let value = try JSONSerialization.jsonObject(with: response) as? [String: Any],
          let ok = value["ok"] as? Bool else { throw ClientError("transfer_response", "The file transfer service returned an invalid response.") }
    guard ok else { throw ClientError("transfer_failed", value["error"] as? String ?? "The file transfer command failed.") }
    return value
}
func printTransfers(_ response: [String: Any], jsonOutput: Bool) throws {
    if jsonOutput {
        let bytes = try JSONSerialization.data(withJSONObject: response, options: [.prettyPrinted, .sortedKeys, .withoutEscapingSlashes])
        print(String(decoding: bytes, as: UTF8.self)); return
    }
    if let running = response["running"] as? Bool { print("File service: \(running ? "running" : "stopped")") }
    if let receiving = response["receiving"] as? Bool { print("Receiving files: \(receiving ? "on" : "off")") }
    if let folder=response["auto_accept_folder"] as? String {print("Automatic downloads: \(folder) (\(response["auto_accept_active"] as? Bool == true ? "active" : "configured, inactive"))")}
    if let error=response["auto_accept_error"] as? String {print("Automatic download note: \(error)")}
    let transfers = response["transfers"] as? [[String: Any]] ?? []
    if transfers.isEmpty { print("No file transfers.") }
    for transfer in transfers {
        print("\(transfer["identifier"] as? String ?? "")  \(transfer["direction"] as? String ?? "")  \(transfer["state"] as? String ?? "")  \(transfer["peer"] as? String ?? "")")
        for file in transfer["files"] as? [[String: Any]] ?? [] { print("  \(file["name"] as? String ?? "")  \(file["transferred"] ?? 0)/\(file["size"] ?? 0) bytes") }
    }
}
func localPath(_ text: String) -> String {
    URL(fileURLWithPath: (text as NSString).expandingTildeInPath).standardizedFileURL.path
}
func run() throws {
    let options = try Options(Array(CommandLine.arguments.dropFirst()))
    if options.command == "help" { print(help); return }
    if options.command == "version" {
        struct Version: Encodable { let name: String; let version: String; let engine: String }
        let version = Version(name: "Northstar", version: northstarVersion, engine: "libtelio")
        if options.json { try json(version) } else { print("\(version.name) \(version.version) (\(version.engine))") }
        return
    }
    let client = ServiceClient(socketPath: options.socket)
    func cityID(country: String?) throws -> UInt64? {
        guard let text = options.city else { return nil }
        if let id = UInt64(text), id > 0 { return id }
        guard let country else { throw ClientError("usage", "Choose a country when selecting a city by name.") }
        let cities = try client.send(ServiceRequest("cities", country: country)).cities ?? []
        guard let city = cities.first(where: { $0.name.localizedCaseInsensitiveCompare(text.replacingOccurrences(of: "_", with: " ")) == .orderedSame }) else { throw ClientError("usage", "City not found in that country. Use northstar cities <country>.") }
        return city.id
    }
    var arguments = options.arguments
    var command = options.command
    if command == "set" {
        guard arguments.count == 2, arguments.removeFirst() == "meshnet" else { throw ClientError("usage", "Use set meshnet on|off.") }
        command = "meshnet"
    }
    switch command {
    case "status", "s", "doctor":
        guard arguments.isEmpty else { throw ClientError("usage", "This command takes no arguments.") }
        let status = try client.status()
        if command == "doctor" && !options.json {
            print("Background service: \(status.version) (\(status.source))")
            print("Account: \(status.loggedIn ? "signed in" : "login required")")
            print("No Accessibility permission or NordVPN.app is required.")
        } else { try printStatus(status, jsonOutput: options.json) }
    case "service":
        guard arguments.count == 1, ["start", "stop", "status"].contains(arguments[0]) else {
            throw ClientError("usage", "Use service start|stop|status.")
        }
        let action = arguments[0]
        if action == "status" { try printStatus(client.status(), jsonOutput: options.json); return }
        if action == "stop" && options.socket == ServiceClient.defaultSocket && !ServiceClient.isServiceRunning {
            if !options.json { print("The networking service is already stopped.") }
            return
        }
        let response = try client.send(ServiceRequest(action))
        if action == "stop" && options.socket == ServiceClient.defaultSocket {
            let deadline = ProcessInfo.processInfo.systemUptime + 5
            while ServiceClient.isServiceRunning && ProcessInfo.processInfo.systemUptime < deadline { Thread.sleep(forTimeInterval: 0.1) }
            guard !ServiceClient.isServiceRunning else { throw ClientError("stop_failed", "The networking service has not stopped.") }
        }
        if let status = response.status { try printStatus(status, jsonOutput: options.json) }
    case "countries":
        guard arguments.isEmpty else { throw ClientError("usage", "countries takes no arguments.") }
        let countries = try client.countries()
        if options.json { try json(countries) } else { countries.forEach { print("\($0.code)  \($0.name)") } }
    case "cities":
        guard !arguments.isEmpty else { throw ClientError("usage", "Use cities <country>.") }
        let country = try CountryResolver.code(arguments.joined(separator: " "))
        let cities = try client.send(ServiceRequest("cities", country: country)).cities ?? []
        if options.json { try json(cities) } else { cities.forEach { print("\($0.id)  \($0.name)") } }
    case "servers":
        let country = try arguments.isEmpty ? nil : CountryResolver.code(arguments.joined(separator: " "))
        let servers = try client.send(ServiceRequest("servers", country: country, city: cityID(country: country))).servers ?? []
        if options.json { try json(servers) } else { servers.forEach { print("\($0.hostname)  \($0.countryName)  \($0.cityName ?? "")  load \($0.load)%") } }
    case "recents":
        guard arguments.isEmpty || arguments == ["clear"] else { throw ClientError("usage", "Use recents or recents clear.") }
        let status = try arguments.isEmpty ? client.status() : client.send(ServiceRequest("clear_recents")).status
        guard let countries = status?.recentCountries else { throw ClientError("update_required", "Update Northstar's background service to use recent countries.") }
        if options.json { try json(countries) }
        else if countries.isEmpty { print("No recent countries.") }
        else { countries.forEach { print("\($0.code)  \($0.name)") } }
    case "login":
        guard arguments.isEmpty else { throw ClientError("usage", "Tokens must be entered privately, not passed as arguments. Use login or login --token-stdin.") }
        let token: String
        if options.tokenStdin {
            let data = FileHandle.standardInput.readData(ofLength: 514)
            guard data.count <= 513 else { throw ClientError("usage", "Token input exceeded its size limit.") }
            token = String(decoding: data, as: UTF8.self).trimmingCharacters(in: .whitespacesAndNewlines)
        } else {
            guard isatty(STDIN_FILENO) != 0, let pointer = getpass("Nord account token (hidden): ") else { throw ClientError("usage", "Use an interactive terminal or login --token-stdin.") }
            token = String(cString: pointer)
            memset(pointer, 0, strlen(pointer))
        }
        let response: ServiceResponse
        do { response = try client.send(ServiceRequest("login", token: token)) }
        catch let failure as ClientError where failure.code == ServiceResponse.meshDeviceMissing {
            guard options.newMeshnetDevice else {
                _ = try? client.send(ServiceRequest("login_cancel"))
                throw ClientError(failure.code, "Nord accepted this token, but the Meshnet device Northstar used on this Mac is not in that account. Use a token from the account you used before, or run login again with --new-meshnet-device to add a new one. The official NordVPN app's own Meshnet device is not changed.")
            }
            response = try client.send(ServiceRequest("login_reset_meshnet"))
        }
        if let status = response.status { try printStatus(status, jsonOutput: options.json) }
    case "logout", "disconnect", "d":
        guard arguments.isEmpty else { throw ClientError("usage", "This command takes no arguments.") }
        let response = try client.send(ServiceRequest(command == "logout" ? "logout" : "disconnect"))
        if let status = response.status { try printStatus(status, jsonOutput: options.json) }
    case "connect", "c", "quick":
        if command == "quick" && !arguments.isEmpty { throw ClientError("usage", "quick takes no arguments; set its location with quickconnect.") }
        let country = try arguments.isEmpty ? nil : CountryResolver.code(arguments.joined(separator: " "))
        _ = try client.send(ServiceRequest("connect", country: country, city: cityID(country: country), server: options.server, quick: command == "quick" ? true : nil))
        let status = try waitFor(client, timeout: options.timeout, pending: { $0.vpnDesired == true }) { $0.vpnConnected && (country == nil || $0.countryCode == country) && (options.server == nil || $0.server == options.server) }
        try printStatus(status, jsonOutput: options.json)
    case "pause":
        guard arguments.count == 1, let minutes = UInt64(arguments[0]), (1...1440).contains(minutes) else { throw ClientError("usage", "Use pause MINUTES (1–1440).") }
        if let status = try client.send(ServiceRequest("pause", seconds: minutes * 60)).status { try printStatus(status, jsonOutput: options.json) }
    case "resume":
        guard arguments.isEmpty else { throw ClientError("usage", "resume takes no arguments.") }
        _ = try client.send(ServiceRequest("resume"))
        try printStatus(waitFor(client, timeout: options.timeout, pending: { $0.vpnDesired == true }) { $0.vpnConnected }, jsonOutput: options.json)
    case "killswitch":
        guard arguments.count <= 1, ["off", "auto", "strict", "status"].contains(arguments.first ?? "status") else { throw ClientError("usage", "Use killswitch off|auto|strict|status.") }
        let mode = arguments.first ?? "status"
        let status = try mode == "status" ? client.status() : client.send(ServiceRequest("network_preferences", killSwitch: mode)).status
        if options.json { try json(status?.firewall) } else if let status { try printStatus(status, jsonOutput: false) }
    case "dns":
        let servers = arguments == ["default"] ? DNSServerEntries("") : DNSServerEntries(arguments.joined(separator: " "))
        if !arguments.isEmpty, let problem = servers.problem { throw ClientError("usage", problem + " Use dns ADDRESS... or dns default.") }
        let status = try arguments.isEmpty ? client.status() : client.send(ServiceRequest("network_preferences", dnsServers: servers.servers)).status
        if options.json { try json(status?.networkPreferences) } else { let servers = status?.networkPreferences?.dnsServers ?? []; print(servers.isEmpty ? "NordVPN DNS" : servers.joined(separator: ", ")) }
    case "protocol":
        let action = arguments.first ?? "status"
        guard arguments.count <= 1, ["nordlynx", "openvpn_udp", "openvpn_tcp", "status"].contains(action) else { throw ClientError("usage", "Use protocol nordlynx|openvpn_udp|openvpn_tcp|status. Turn quantum off before switching to OpenVPN.") }
        let status = try action == "status" ? client.status() : client.send(ServiceRequest("network_preferences", vpnProtocol: action)).status
        guard let status else { throw ClientError("service_response", "Protocol settings are unavailable.") }
        if options.json { try json(status.networkPreferences) }
        else { print("Configured protocol: \(status.networkPreferences?.vpnProtocol ?? "unavailable")"); if let actual = status.vpnProtocol { print("Reported protocol: \(actual)") } }
    case "groups":
        guard arguments.isEmpty else { throw ClientError("usage", "groups takes no arguments. Use group to select a server type.") }
        guard let groups = try client.send(ServiceRequest("groups")).groups else { throw ClientError("update_required", "Update the background service to list server types.") }
        if options.json { try json(groups) }
        else if groups.isEmpty { print("No server types are available for the configured protocol.") }
        else { groups.forEach { print("\($0.group)  \($0.name)") } }
    case "group":
        let action = arguments.first ?? "status"
        guard arguments.count <= 1, ["standard", "double_vpn", "onion_over_vpn", "status"].contains(action) else { throw ClientError("usage", "Use group standard|double_vpn|onion_over_vpn|status. Onion over VPN requires OpenVPN.") }
        let status = try action == "status" ? client.status() : client.send(ServiceRequest("network_preferences", vpnGroup: action)).status
        guard let status, let group = status.networkPreferences?.vpnGroup else { throw ClientError("update_required", "Update the background service to select a server type.") }
        if options.json { try json(status.networkPreferences) }
        else { print("Configured server type: \(group)") }
    case "quantum":
        let action = arguments.first ?? "status"
        guard arguments.count <= 1, ["on", "off", "status"].contains(action) else { throw ClientError("usage", "Use quantum on|off|status. Post-quantum VPN requires NordLynx.") }
        let status = try action == "status" ? client.status() : client.send(ServiceRequest("network_preferences", postQuantum: action == "on")).status
        guard let status else { throw ClientError("service_response", "Post-quantum settings are unavailable.") }
        struct QuantumStatus: Encodable { var enabled: Bool?; var active: Bool? }
        if options.json { try json(QuantumStatus(enabled: status.networkPreferences?.postQuantum, active: status.vpnConnected ? status.postQuantumActive : false)) }
        else { print("Post-quantum VPN requested: \(status.networkPreferences?.postQuantum == true ? "on" : "off")"); print("Protection: \(status.vpnConnected && status.postQuantumActive == true ? "active" : "not confirmed active")") }
    case "trusted":
        let action = arguments.first ?? "list"
        switch action {
        case "list", "current":
            guard arguments.count <= 1 else { throw ClientError("usage", "Use trusted list or trusted current.") }
            guard let policy = try client.status().networkPolicy else { throw ClientError("update_required", "Update the background service to manage trusted networks.") }
            if action == "current" {
                if options.json { try json(policy) }
                else if let current = policy.currentNetwork { print("\(current.id)  \(current.label)  \(policy.trusted ? "trusted" : "not trusted")") }
                else { print("No network could be recognized.") }
            } else if options.json { try json(policy.trustedNetworks) }
            else if policy.trustedNetworks.isEmpty { print("No trusted networks.") }
            else { policy.trustedNetworks.forEach { print("\($0.id)  \($0.label)") } }
        case "add":
            guard arguments.count >= 2 else { throw ClientError("usage", "Use trusted add ID|current [label]. Trust skips automatic VPN startup on that recognized router.") }
            let id: String, defaultLabel: String?
            if arguments[1] == "current" {
                guard let current = try client.status().networkPolicy?.currentNetwork else { throw ClientError("network_unavailable", "The current network cannot be recognized.") }
                id = current.id; defaultLabel = current.label
            } else { id = arguments[1]; defaultLabel = nil }
            let label = arguments.count > 2 ? arguments.dropFirst(2).joined(separator: " ") : defaultLabel
            if let status = try client.send(ServiceRequest("trust_network", id: id, label: label, trusted: true)).status { try printStatus(status, jsonOutput: options.json) }
        case "remove":
            guard arguments.count == 2 else { throw ClientError("usage", "Use trusted remove ID.") }
            if let status = try client.send(ServiceRequest("trust_network", id: arguments[1], trusted: false)).status { try printStatus(status, jsonOutput: options.json) }
        default: throw ClientError("usage", "Use trusted list|current|add ID|current [label]|remove ID.")
        }
    case "files":
        guard let action = arguments.first else { throw ClientError("usage", "Use files status|send|receive|autoaccept|accept|cancel|reject. Run northstar --help for arguments.") }
        let request: [String: Any]
        switch action {
        case "status":
            guard arguments.count == 1 else { throw ClientError("usage", "Use files status.") }
            request = ["op": "status"]
        case "send":
            guard arguments.count >= 3 else { throw ClientError("usage", "Use files send PEER_IP PATH [PATH ...].") }
            var address4 = in_addr(), address6 = in6_addr()
            guard inet_pton(AF_INET, arguments[1], &address4) == 1 || inet_pton(AF_INET6, arguments[1], &address6) == 1 else { throw ClientError("usage", "The recipient must be a Meshnet IP address, listed by meshnet devices.") }
            request = ["op": "send", "peer": arguments[1], "paths": arguments.dropFirst(2).map(localPath)]
        case "receive":
            guard arguments.count == 2, ["on", "off"].contains(arguments[1]) else { throw ClientError("usage", "Use files receive on|off. Turning receiving off cancels incoming transfers.") }
            request = ["op": "receiving", "enabled": arguments[1] == "on"]
        case "autoaccept":
            guard arguments.count==2 else {throw ClientError("usage","Use files autoaccept EXISTING_FOLDER|off. Only peers granted autoaccept are eligible; receiving must also be on.")}
            request=["op":"auto_accept","destination":arguments[1]=="off" ? NSNull() : localPath(arguments[1]) as Any]
        case "accept":
            guard arguments.count == 3, UUID(uuidString: arguments[1]) != nil else { throw ClientError("usage", "Use files accept TRANSFER_ID EXISTING_FOLDER.") }
            request = ["op": "accept", "transfer_id": arguments[1], "destination": localPath(arguments[2])]
        case "cancel", "reject":
            guard arguments.count == 2, UUID(uuidString: arguments[1]) != nil else { throw ClientError("usage", "Use files \(action) TRANSFER_ID.") }
            request = ["op": action, "transfer_id": arguments[1]]
        default: throw ClientError("usage", "Use files status|send|receive|autoaccept|accept|cancel|reject.")
        }
        // Startup is asynchronous; wait for the user socket only for explicit start commands.
        let starts = action == "send" || action == "autoaccept" || (action == "receive" && arguments[1] == "on")
        guard try JSONSerialization.data(withJSONObject: request).count <= 65536 else { throw ClientError("usage", "The file request is too large. Select fewer files.") }
        if starts { _ = try client.send(ServiceRequest("file_transfer_start")) }
        let deadline = ProcessInfo.processInfo.systemUptime + min(options.timeout, 15)
        if starts {
            while true {
                do { _ = try transferRequest(["op": "status"]); break }
                catch let failure as ClientError where failure.code == "transfers_unavailable" && ProcessInfo.processInfo.systemUptime < deadline { Thread.sleep(forTimeInterval: 0.1) }
            }
        }
        var response: [String: Any]
        do { response = try transferRequest(request); response["running"] = true }
        catch let failure as ClientError where failure.code == "transfers_unavailable" && (action == "status" || (action == "receive" && arguments[1] == "off")) {
            response = ["ok": true, "running": false, "receiving": false, "transfers": []]
        }
        try printTransfers(response, jsonOutput: options.json)
    case "lan":
        guard arguments.count <= 1, ["on", "off", "status"].contains(arguments.first ?? "status") else { throw ClientError("usage", "Use lan on|off|status.") }
        let action = arguments.first ?? "status"
        let status = try action == "status" ? client.status() : client.send(ServiceRequest("network_preferences", allowLan: action == "on")).status
        if options.json { try json(status?.networkPreferences) } else { print("Direct local-network access: \(status?.networkPreferences?.allowLan == true ? "allowed" : "blocked when protected")") }
    case "quickconnect":
        if arguments.isEmpty || arguments == ["status"] {
            let target = try client.status().preferences?.quickConnectLocation
            if options.json { try json(target) } else { print(target?.label ?? "Last selected country") }
        } else {
            let value = arguments.joined(separator: " ")
            let target: AutoConnectLocation = value == "last" ? .lastCountry : value == "recommended" ? .recommended : .country(try CountryResolver.code(value))
            if let status = try client.send(ServiceRequest("preferences", quickConnectLocation: target)).status { try printStatus(status, jsonOutput: options.json) }
        }
    case "autoconnect":
        if arguments.isEmpty || arguments == ["status"] {
            let status = try client.status()
            if options.json { try json(status.preferences) }
            else {
                print("VPN at startup: \(status.preferences?.autoConnectVpn == true ? "on" : "off")")
                print("Meshnet at startup: \(status.preferences?.autoConnectMeshnet == true ? "on" : "off")")
                print("VPN startup location: \(status.preferences?.autoConnectLocation?.label ?? "Last selected country")")
            }
            return
        }
        if arguments.first == "country" {
            guard arguments.count >= 2 else { throw ClientError("usage", "Use autoconnect country <country|last|recommended>.") }
            let value = arguments.dropFirst().joined(separator: " ")
            let location: AutoConnectLocation
            switch value.lowercased() {
            case "last": location = .lastCountry
            case "recommended": location = .recommended
            default: location = .country(try CountryResolver.code(value))
            }
            let response = try client.send(ServiceRequest("preferences", autoConnectLocation: location))
            if let status = response.status { try printStatus(status, jsonOutput: options.json) }
            return
        }
        guard arguments.count == 2, ["vpn", "meshnet"].contains(arguments[0]), ["on", "off"].contains(arguments[1]) else {
            throw ClientError("usage", "Use autoconnect vpn|meshnet on|off, autoconnect country <country|last|recommended>, or autoconnect status.")
        }
        let enabled = arguments[1] == "on"
        let response = try client.send(ServiceRequest("preferences", autoConnectVpn: arguments[0] == "vpn" ? enabled : nil,
                                                     autoConnectMeshnet: arguments[0] == "meshnet" ? enabled : nil))
        if let status = response.status { try printStatus(status, jsonOutput: options.json) }
    case "meshnet", "mesh":
        if let action = arguments.first, !["on", "off", "status"].contains(action) {
            switch action {
            case "route":
                guard arguments.count <= 2 else { throw ClientError("usage", "Use meshnet route PEER_ID|off|status. Routing disconnects any active VPN.") }
                let target = arguments.count == 2 ? arguments[1] : "status"
                let status = try target == "status" ? client.status() : client.send(ServiceRequest("mesh_route", peerId: target == "off" ? nil : target)).status
                if options.json { try json(status?.meshRouting) } else if let status { try printStatus(status, jsonOutput: false); if status.meshRouting?.exitPeer == nil { print("Meshnet internet routing: off") } }
            case "host":
                guard arguments.count <= 2, ["on", "off", "status"].contains(arguments.count == 2 ? arguments[1] : "status") else { throw ClientError("usage", "Use meshnet host on|off|status.") }
                let action = arguments.count == 2 ? arguments[1] : "status"
                let status = try action == "status" ? client.status() : client.send(ServiceRequest("mesh_host", enabled: action == "on")).status
                if options.json { try json(status?.meshRouting) } else if let state = status?.meshRouting { print("Traffic hosting: \(state.hosting ? "active" : "off") (\(state.hostingSupported ? "supported" : "unavailable on this Mac"))") }
            case "direct":
                guard arguments.count <= 2, ["on", "off", "status"].contains(arguments.count == 2 ? arguments[1] : "status") else { throw ClientError("usage", "Use meshnet direct on|off|status.") }
                let action = arguments.count == 2 ? arguments[1] : "status"
                guard let status = try action == "status" ? client.status() : client.send(ServiceRequest("mesh_direct", enabled: action == "on")).status else { throw ClientError("service_response", "Meshnet status is unavailable.") }
                if options.json { try json(status) } else { print("Direct Meshnet connections: \(status.meshDirect == true ? "allowed" : "off")") }
            case "devices":
                guard arguments.count == 1 else { throw ClientError("usage", "Use meshnet devices.") }
                guard let overview = try client.send(ServiceRequest("mesh_devices")).mesh else { throw ClientError("service_response", "Meshnet devices are unavailable.") }
                if options.json { try json(overview) } else { for device in [overview.device] + overview.peers { print("\(device.identifier)  \(device.name)  \(device.ipAddresses.joined(separator: ", "))") } }
            case "name":
                guard arguments.count == 2 else { throw ClientError("usage", "Use meshnet name <nickname>.") }
                if let status = try client.send(ServiceRequest("mesh_nickname", nickname: arguments[1])).status { try printStatus(status, jsonOutput: options.json) }
            case "peer":
                let changes: MeshPeerChanges
                if arguments.count == 4 && arguments[2] == "name" { changes = MeshPeerChanges(nickname: arguments[3]) }
                else if arguments.count == 5 && arguments[2] == "permission" && ["on", "off"].contains(arguments[4]) {
                    let enabled = arguments[4] == "on"
                    switch arguments[3] {
                    case "incoming": changes = MeshPeerChanges(allowIncomingConnections: enabled)
                    case "routing": changes = MeshPeerChanges(allowPeerTrafficRouting: enabled)
                    case "lan": changes = MeshPeerChanges(allowPeerLocalNetworkAccess: enabled)
                    case "files": changes = MeshPeerChanges(allowPeerSendFiles: enabled)
                    case "autoaccept": changes = MeshPeerChanges(alwaysAcceptFiles: enabled)
                    default: throw ClientError("usage", "Unknown peer permission.")
                    }
                } else { throw ClientError("usage", "Use meshnet peer <ID> name <nickname>, or meshnet peer <ID> permission incoming|routing|lan|files|autoaccept on|off.") }
                if let status = try client.send(ServiceRequest("mesh_peer_update", peerId: arguments[1], changes: changes)).status { try printStatus(status, jsonOutput: options.json) }
            case "remove":
                guard arguments.count == 3 && arguments[2] == "confirm" else { throw ClientError("usage", "This unregisters the device from your account. Use meshnet remove <ID> confirm.") }
                if let status = try client.send(ServiceRequest("mesh_peer_remove", peerId: arguments[1])).status { try printStatus(status, jsonOutput: options.json) }
            default: throw ClientError("usage", "Unknown Meshnet command. Run northstar --help.")
            }
            return
        }
        guard arguments.count <= 1 else { throw ClientError("usage", "Use meshnet on|off|status.") }
        let state = arguments.first ?? "status"
        if state == "status" { try printStatus(client.status(), jsonOutput: options.json); return }
        guard ["on", "off"].contains(state) else { throw ClientError("usage", "Use meshnet on|off|status.") }
        _ = try client.send(ServiceRequest("meshnet", enabled: state == "on"))
        try printStatus(waitFor(client, timeout: options.timeout, pending: { state == "on" && $0.meshnetDesired == true }) { $0.meshEnabled == (state == "on") }, jsonOutput: options.json)
    default: throw ClientError("usage", "Unknown command '\(command)'. Run northstar --help.")
    }
}
do { try run() }
catch {
    let failure = error as? ClientError ?? ClientError("internal_error", error.localizedDescription)
    if CommandLine.arguments.contains("--json") {
        struct Failure: Encodable { let error: Detail }
        struct Detail: Encodable { let code: String; let message: String }
        if let data = try? JSONEncoder().encode(Failure(error: Detail(code: failure.code, message: failure.message))) {
            FileHandle.standardError.write(data + Data([10]))
        }
    } else { FileHandle.standardError.write(Data("northstar: \(failure.message)\n".utf8)) }
    exit(failure.code == "usage" || failure.code == "invalid_country" ? 2 : failure.code == "service_unavailable" ? 3 : 1)
}

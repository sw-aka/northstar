import Foundation

public struct ClientError: Error, LocalizedError, Sendable {
    public let code: String
    public let message: String
    public var errorDescription: String? { message }
    public init(_ code: String, _ message: String) { self.code = code; self.message = message }
}

public struct ServiceStatus: Codable, Sendable, Equatable {
    public static let signInAgainMessage = "Your Nord sign-in has expired or been revoked. Sign in again in Account to resume VPN and Meshnet."
    /// Whether an error message tells the user to reinstall the service, so the
    /// app can offer that beside it. Older services said "update" about their hooks.
    public static func asksForReinstall(_ message: String) -> Bool {
        let text = message.lowercased()
        return text.contains("reinstall") && text.contains("background service")
            || text.contains("could not install the background service")
            || text.contains("firewall hook is not installed") || text.contains("hook is missing or bypassed")
    }
    public var version: String
    public var source: String
    public var authRequired: Bool?
    public var loggedIn: Bool
    public var vpn: String
    public var meshnet: String
    public var country: String?
    public var countryCode: String?
    public var server: String?
    public var vpnInterface: String?
    public var meshInterface: String?
    public var meshName: String?
    public var meshAddresses: [String]
    public var peers: [MeshPeer]
    public var connectedSince: UInt64?
    public var error: String?
    public var vpnDesired: Bool?
    public var meshnetDesired: Bool?
    public var network: String?
    public var preferences: StartupPreferences?
    public var recentCountries: [RecentCountry]?
    public var city: String?
    public var pausedUntil: UInt64?
    public var firewall: FirewallStatus?
    public var networkPreferences: NetworkPreferences?
    public var meshDirect: Bool?
    public var statistics: TrafficStatistics?
    public var vpnProtocol: String?
    public var vpnGroup:String?
    public var postQuantumActive: Bool?
    public var meshRouting: MeshRoutingStatus?
    public var networkPolicy: NetworkPolicyStatus?
    public var meshRequested: Bool { meshnetDesired ?? meshEnabled }
    public var vpnLabel: String {
        switch vpn {
        case "authentication_required": "Sign in again"
        case "connected": "Connected"
        case "connecting": "Connecting…"
        case "reconnecting": "Reconnecting…"
        case "waiting_for_network": "Waiting for internet…"
        case "paused": "Paused"
        case "trusted_network": "Auto-connect paused"
        default: "Disconnected"
        }
    }
    public var meshLabel: String {
        switch meshnet {
        case "authentication_required": "Sign in again to use Meshnet"
        case "connected": "Meshnet is on"
        case "reconnecting": "Meshnet is reconnecting…"
        case "waiting_for_network": "Meshnet is waiting for internet…"
        default: "Meshnet is off"
        }
    }
    public var vpnConnected: Bool { vpn == "connected" }
    public var meshEnabled: Bool { meshnet == "connected" }
}
public struct StartupPreferences: Codable, Sendable, Equatable {
    public var autoConnectVpn: Bool
    public var autoConnectMeshnet: Bool
    public var autoConnectLocation: AutoConnectLocation?
    public var quickConnectLocation: AutoConnectLocation?
}
public struct FirewallStatus: Codable, Sendable, Equatable {
    public var mode: String
    public var configured: Bool
    public var active: Bool
    public var error: String?
}
public struct NetworkPreferences: Codable, Sendable, Equatable {
    public var killSwitch: String
    public var allowLan: Bool
    public var dnsServers: [String]
    public var vpnProtocol: String?
    public var postQuantum: Bool?
    public var vpnGroup: String?
}
public struct MeshRoutingStatus: Codable, Sendable, Equatable {
    public var exitPeer: String?
    public var exitName: String?
    public var state: String
    public var hosting: Bool
    public var hostingDesired:Bool?
    public var hostingSupported: Bool
}
public struct TrustedNetwork: Codable, Sendable, Equatable, Identifiable {
    public var id: String
    public var label: String
}
public struct NetworkPolicyStatus: Codable, Sendable, Equatable {
    public var currentNetwork: TrustedNetwork?
    public var trustedNetworks: [TrustedNetwork]
    public var trusted: Bool
}
public struct TrafficStatistics: Codable, Sendable, Equatable {
    public var receivedBytes: UInt64
    public var sentBytes: UInt64
    public var sessionReceivedBytes: UInt64
    public var sessionSentBytes: UInt64
}
public struct ServerCity: Codable, Sendable, Identifiable, Equatable {
    public var id: UInt64
    public var name: String
}
public struct VPNServer: Codable, Sendable, Identifiable, Equatable {
    public var hostname: String
    public var countryCode: String
    public var countryName: String
    public var cityId: UInt64?
    public var cityName: String?
    public var load: UInt32
    public var id: String { hostname }
}
public struct AutoConnectLocation: Codable, Sendable, Equatable {
    public var mode: String
    public var code: String?
    public static let lastCountry = Self(mode: "last_country")
    public static let recommended = Self(mode: "recommended")
    public static func country(_ code: String) -> Self { Self(mode: "country", code: code) }
    public var selectionID: String { mode == "country" ? (code ?? "last_country") : mode }
    public var label: String {
        switch mode {
        case "recommended": "Recommended server"
        case "country": Locale(identifier: "en_US").localizedString(forRegionCode: code ?? "") ?? code ?? "Country"
        default: "Last selected country"
        }
    }
}
public struct RecentCountry: Codable, Sendable, Identifiable, Equatable {
    public var code: String
    public var name: String
    public var connectedAt: UInt64
    public var id: String { code }
    public var flag: String {
        String(String.UnicodeScalarView(code.uppercased().unicodeScalars.compactMap { UnicodeScalar(127397 + $0.value) }))
    }
}
public struct MeshPeer: Codable, Sendable, Identifiable, Equatable {
    public var name: String
    public var os: String? = nil
    public var addresses: [String]
    public var state: String
    public var connectionType: String?
    /// Whether the device answers pings. Older services do not report it.
    public var contact: String? = nil
    /// Seconds until the service contacts the device again.
    public var retryIn: UInt64? = nil
    /// Traffic gets through, as far as the service can tell.
    public var reachable: Bool {
        state == "connected" && [nil, "answering", "unverified"].contains(contact)
    }
    public var connectionLabel: String {
        if let retryIn { return "Reconnecting in \(retryIn) s" }
        // The service keeps trying to reach every device, so a device that is off or
        // asleep stays in the state "connecting" for as long as Meshnet is on.
        guard state == "connected" else { return "Not connected" }
        switch contact {
        case "checking": return "Checking connection"
        case "no_answer": return "Not responding"
        default: break
        }
        switch connectionType {
        case "direct": return "Connected · Direct"
        case "relay": return "Connected · Relay"
        default: return "Connected"
        }
    }
    public var id: String { name + addresses.joined() }
}
extension Array where Element == MeshPeer {
    /// Connected devices, then the rest, each in the order the service sent (by name).
    public var connectedFirst: [MeshPeer] { filter(\.reachable) + filter { !$0.reachable } }
}
public struct ServerCountry: Codable, Sendable, Identifiable, Equatable {
    public var id: UInt64
    public var name: String
    public var code: String
    public var cities: [ServerCity]?
    public var flag: String {
        String(String.UnicodeScalarView(code.uppercased().unicodeScalars.compactMap { UnicodeScalar(127397 + $0.value) }))
    }
}
public struct ServiceRequest: Encodable, Equatable, Sendable {
    enum CodingKeys: String, CodingKey {
        case op, country, enabled, token
        case autoConnectVpn = "auto_connect_vpn"
        case autoConnectMeshnet = "auto_connect_meshnet"
        case autoConnectLocation = "auto_connect_location"
        case quickConnectLocation = "quick_connect_location"
        case killSwitch = "kill_switch"
        case allowLan = "allow_lan"
        case dnsServers = "dns_servers"
        case city, server, seconds, quick
        case peerId = "peer_id"
        case changes, nickname, id, label, trusted, unblock
        case vpnProtocol = "vpn_protocol"
        case postQuantum = "post_quantum"
        case vpnGroup = "vpn_group"
    }
    // Read-only status must never activate networking after an explicit Quit.
    // Nor may a plain stop: starting the service blocks the internet again after
    // a quit that unblocked it.
    public var startsService: Bool {
        ["start", "connect", "resume", "login", "login_reset_meshnet", "logout"].contains(op) || (op == "meshnet" && enabled == true) || (op == "network_preferences" && killSwitch == "off") || (op == "stop" && unblock == true)
    }
    public let op: String
    public var country: String?
    public var enabled: Bool?
    public var token: String?
    public var autoConnectVpn: Bool?
    public var autoConnectMeshnet: Bool?
    public var autoConnectLocation: AutoConnectLocation?
    public var quickConnectLocation: AutoConnectLocation?
    public var killSwitch: String?
    public var allowLan: Bool?
    public var dnsServers: [String]?
    public var city: UInt64?
    public var server: String?
    public var seconds: UInt64?
    public var quick: Bool?
    public var peerId: String?
    public var changes: MeshPeerChanges?
    public var nickname: String?
    public var vpnProtocol: String?
    public var postQuantum: Bool?
    public var id: String?
    public var label: String?
    public var trusted: Bool?
    public var vpnGroup: String?
    public var unblock: Bool?
    public init(_ op: String, country: String? = nil, enabled: Bool? = nil, token: String? = nil, autoConnectVpn: Bool? = nil, autoConnectMeshnet: Bool? = nil, autoConnectLocation: AutoConnectLocation? = nil, quickConnectLocation: AutoConnectLocation? = nil, killSwitch: String? = nil, allowLan: Bool? = nil, dnsServers: [String]? = nil, city: UInt64? = nil, server: String? = nil, seconds: UInt64? = nil, quick: Bool? = nil, peerId: String? = nil, changes: MeshPeerChanges? = nil, nickname: String? = nil, vpnProtocol: String? = nil, postQuantum: Bool? = nil, id: String? = nil, label: String? = nil, trusted: Bool? = nil, vpnGroup:String?=nil, unblock: Bool? = nil) {
        self.op = op; self.country = country; self.enabled = enabled; self.token = token
        self.autoConnectVpn = autoConnectVpn; self.autoConnectMeshnet = autoConnectMeshnet
        self.autoConnectLocation = autoConnectLocation
        self.quickConnectLocation = quickConnectLocation; self.killSwitch = killSwitch; self.allowLan = allowLan; self.dnsServers = dnsServers
        self.city = city; self.server = server; self.seconds = seconds; self.quick = quick
        self.peerId = peerId; self.changes = changes; self.nickname = nickname
        self.vpnProtocol = vpnProtocol; self.postQuantum = postQuantum
        self.id = id; self.label = label; self.trusted = trusted
        self.vpnGroup=vpnGroup; self.unblock = unblock
    }
}
public struct ServiceResponse: Codable, Sendable {
    /// Nord accepted a sign-in, but the Meshnet device Northstar used on this Mac is not in that account. The
    /// service holds the sign-in for `login_reset_meshnet` or `login_cancel`.
    public static let meshDeviceMissing = "mesh_device_missing"
    public let ok: Bool
    public let status: ServiceStatus?
    public let countries: [ServerCountry]?
    public let cities: [ServerCity]?
    public let servers: [VPNServer]?
    public let mesh: MeshOverview?
    public let groups:[VPNGroup]?
    public let error: String?
    public let code: String?
}
public struct VPNGroup:Codable,Sendable,Equatable,Identifiable {
    public var group:String
    public var name:String
    public var id:String{group}
}

public struct MeshDevice: Codable, Sendable, Equatable, Identifiable {
    public var identifier: String
    public var hostname: String
    public var nickname: String
    public var os: String
    public var osVersion: String
    public var ipAddresses: [String]
    public var isLocal: Bool
    public var userEmail: String
    public var trafficRoutingSupported: Bool
    public var allowIncomingConnections: Bool
    public var allowOutgoingConnections: Bool
    public var allowPeerTrafficRouting: Bool
    public var peerAllowsTrafficRouting: Bool
    public var allowPeerLocalNetworkAccess: Bool
    public var peerAllowsLocalNetworkAccess: Bool
    public var allowPeerSendFiles: Bool
    public var peerAllowsSendFiles: Bool
    public var alwaysAcceptFiles: Bool
    public var id: String { identifier }
    public var name: String { nickname.isEmpty ? hostname : nickname }
}
public struct MeshOverview: Codable, Sendable, Equatable { public var device: MeshDevice; public var peers: [MeshDevice] }
public struct MeshPeerChanges: Encodable, Equatable, Sendable {
    enum CodingKeys: String, CodingKey {
        case nickname
        case allowIncomingConnections = "allow_incoming_connections"
        case allowPeerTrafficRouting = "allow_peer_traffic_routing"
        case allowPeerLocalNetworkAccess = "allow_peer_local_network_access"
        case allowPeerSendFiles = "allow_peer_send_files"
        case alwaysAcceptFiles = "always_accept_files"
    }
    public var nickname: String?
    public var allowIncomingConnections: Bool?
    public var allowPeerTrafficRouting: Bool?
    public var allowPeerLocalNetworkAccess: Bool?
    public var allowPeerSendFiles: Bool?
    public var alwaysAcceptFiles: Bool?
    public init(nickname: String? = nil, allowIncomingConnections: Bool? = nil, allowPeerTrafficRouting: Bool? = nil, allowPeerLocalNetworkAccess: Bool? = nil, allowPeerSendFiles: Bool? = nil, alwaysAcceptFiles: Bool? = nil) {
        self.nickname = nickname; self.allowIncomingConnections = allowIncomingConnections; self.allowPeerTrafficRouting = allowPeerTrafficRouting
        self.allowPeerLocalNetworkAccess = allowPeerLocalNetworkAccess; self.allowPeerSendFiles = allowPeerSendFiles; self.alwaysAcceptFiles = alwaysAcceptFiles
    }
}

public enum CountryResolver {
    public static func code(_ input: String) throws -> String {
        let text = input.replacingOccurrences(of: "_", with: " ").trimmingCharacters(in: .whitespacesAndNewlines).lowercased()
        let aliases = ["uk": "GB", "britain": "GB", "great britain": "GB", "usa": "US"]
        if let code = aliases[text] { return code }
        let locale = Locale(identifier: "en_US")
        for region in Locale.Region.isoRegions where region.identifier.count == 2 {
            if region.identifier.lowercased() == text || locale.localizedString(forRegionCode: region.identifier)?.lowercased() == text {
                return region.identifier
            }
        }
        throw ClientError("invalid_country", "Unknown country '\(input)'. Use an ISO code or an English country name.")
    }
}

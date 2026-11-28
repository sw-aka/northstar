import Darwin

/// Custom DNS servers typed as text, separated by commas or whitespace.
///
/// Mirrors the service's rules (`NetworkPreferences::validate_dns` and Rust's
/// address parser), so the form never offers to save a list the service
/// refuses.
public struct DNSServerEntries: Equatable, Sendable {
    /// The most servers the service accepts.
    public static let limit = 3

    /// Usable entries in the order typed, in canonical form (`2001:DB8::53`
    /// becomes `2001:db8::53`, as the service stores it).
    public let servers: [String]
    /// Entries that are not IP addresses, in the order typed.
    public let invalid: [String]
    /// Why the list cannot be saved, naming the first problem; nil when it can.
    public let problem: String?

    public init(_ text: String) {
        var servers: [String] = [], invalid: [String] = [], problem: String?
        for entry in text.split(whereSeparator: { $0 == "," || $0.isWhitespace }).map(String.init) {
            switch Self.classify(entry) {
            case .usable(let canonical):
                servers.append(canonical)
            case .notAnAddress:
                invalid.append(entry)
                problem = problem ?? "\"\(entry)\" is not an IP address."
            case .notUnicast:
                invalid.append(entry)
                problem = problem ?? "\"\(entry)\" cannot be a DNS server. Use a unicast address."
            }
        }
        if problem == nil, servers.count > Self.limit { problem = "Use at most three DNS servers." }
        self.servers = servers
        self.invalid = invalid
        self.problem = problem
    }

    public static func isIPAddress(_ text: String) -> Bool {
        if case .notAnAddress = classify(text) { return false }
        return true
    }

    private enum Kind { case usable(String), notAnAddress, notUnicast }

    private static func classify(_ text: String) -> Kind {
        // Darwin's inet_pton accepts an IPv6 zone such as fe80::1%en0 and IPv4
        // octets with leading zeros such as 010.0.0.1; the service accepts neither.
        guard !text.contains("%") else { return .notAnAddress }
        var address4 = in_addr()
        if inet_pton(AF_INET, text, &address4) == 1 {
            guard !text.split(separator: ".").contains(where: { $0.count > 1 && $0.hasPrefix("0") }) else { return .notAnAddress }
            let value = UInt32(bigEndian: address4.s_addr)
            let first = value >> 24
            // Unspecified, loopback (127/8), multicast (224/4) and broadcast.
            if value == 0 || first == 127 || (first >= 224 && first <= 239) || value == UInt32.max { return .notUnicast }
            return .usable(canonical(AF_INET, &address4, Int(INET_ADDRSTRLEN)) ?? text)
        }
        var address6 = in6_addr()
        if inet_pton(AF_INET6, text, &address6) == 1 {
            let bytes = withUnsafeBytes(of: address6) { Array($0) }
            let unspecified = bytes.allSatisfy { $0 == 0 }
            let loopback = bytes.dropLast().allSatisfy { $0 == 0 } && bytes.last == 1
            if unspecified || loopback || bytes[0] == 0xff { return .notUnicast }
            return .usable(canonical(AF_INET6, &address6, Int(INET6_ADDRSTRLEN)) ?? text)
        }
        return .notAnAddress
    }

    private static func canonical<Address>(_ family: Int32, _ address: inout Address, _ size: Int) -> String? {
        var buffer = [CChar](repeating: 0, count: size)
        guard inet_ntop(family, &address, &buffer, socklen_t(size)) != nil else { return nil }
        return String(cString: buffer)
    }
}

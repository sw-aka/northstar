import Foundation
import Darwin

public struct ServiceClient: Sendable {
    public static let defaultSocket = "/var/run/northstar/control.sock"
    public static var isServiceRunning: Bool {
        let path = "/var/run/northstar/control.pid"
        guard let metadata = try? FileManager.default.attributesOfItem(atPath: path),
              (metadata[.ownerAccountID] as? NSNumber)?.uint32Value == 0,
              let mode = metadata[.posixPermissions] as? NSNumber, mode.intValue & 0o022 == 0,
              let text = try? String(contentsOfFile: path, encoding: .utf8),
              let pid = Int32(text.trimmingCharacters(in: .whitespacesAndNewlines)), pid > 0 else { return false }
        var executable = [UInt8](repeating: 0, count: 4096)
        let count = proc_pidpath(pid, &executable, UInt32(executable.count))
        guard count > 0 else { return false }
        return String(decoding: executable.prefix { $0 != 0 }, as: UTF8.self) == "/Library/PrivilegedHelperTools/dev.northstar.daemon"
    }
    public let socketPath: String
    let requiredServerUID: uid_t
    public init(socketPath: String = Self.defaultSocket) { self.socketPath = socketPath; requiredServerUID = 0 }
    init(socketPath: String, requiredServerUID: uid_t) { self.socketPath = socketPath; self.requiredServerUID = requiredServerUID }

    public func send(_ request: ServiceRequest) throws -> ServiceResponse {
        if socketPath == Self.defaultSocket && !request.startsService && !Self.isServiceRunning {
            throw ClientError("service_unavailable", "Northstar's service is stopped. Open Northstar or run northstar connect to start it. Install the service from Account if needed.")
        }
        let descriptor = socket(AF_UNIX, SOCK_STREAM, 0)
        guard descriptor >= 0 else { throw ClientError("socket_error", "Cannot create a local service connection.") }
        defer { close(descriptor) }
        var noSignal: Int32 = 1
        setsockopt(descriptor, SOL_SOCKET, SO_NOSIGPIPE, &noSignal, socklen_t(MemoryLayout.size(ofValue: noSignal)))
        // Read-only views should not hold window closing behind a stalled API call.
        // Mutations keep their longer deadline because the service may be changing routes.
        let timeoutSeconds: Int
        switch request.op {
        case "status": timeoutSeconds = 5
        case "countries", "cities", "servers": timeoutSeconds = 10
        default: timeoutSeconds = 45
        }
        var timeout = timeval(tv_sec: timeoutSeconds, tv_usec: 0)
        setsockopt(descriptor, SOL_SOCKET, SO_RCVTIMEO, &timeout, socklen_t(MemoryLayout.size(ofValue: timeout)))
        setsockopt(descriptor, SOL_SOCKET, SO_SNDTIMEO, &timeout, socklen_t(MemoryLayout.size(ofValue: timeout)))
        var address = sockaddr_un()
        address.sun_family = sa_family_t(AF_UNIX)
        let path = Array(socketPath.utf8) + [UInt8(0)]
        guard path.count <= MemoryLayout.size(ofValue: address.sun_path) else { throw ClientError("socket_path", "Service socket path is too long.") }
        withUnsafeMutableBytes(of: &address.sun_path) { $0.copyBytes(from: path) }
        address.sun_len = UInt8(MemoryLayout<sockaddr_un>.size)
        let result = withUnsafePointer(to: &address) { pointer in
            pointer.withMemoryRebound(to: sockaddr.self, capacity: 1) { Darwin.connect(descriptor, $0, socklen_t(MemoryLayout<sockaddr_un>.size)) }
        }
        guard result == 0 else { throw ClientError("service_unavailable", "Northstar's background service is unavailable. Open Northstar and install its service first.") }
        var uid: uid_t = 0; var gid: gid_t = 0
        guard getpeereid(descriptor, &uid, &gid) == 0, uid == requiredServerUID else {
            throw ClientError("untrusted_service", "The local server is not running as the expected service user.")
        }
        var payload = try JSONEncoder().encode(request); payload.append(10)
        try payload.withUnsafeBytes { bytes in
            var offset = 0
            while offset < bytes.count {
                let sent = Darwin.send(descriptor, bytes.baseAddress!.advanced(by: offset), bytes.count - offset, 0)
                if sent < 0, errno == EINTR { continue }
                guard sent > 0 else { throw ClientError("service_write", "Cannot send the command to Northstar.") }
                offset += sent
            }
        }
        var data = Data(); var buffer = [UInt8](repeating: 0, count: 8192)
        while true {
            let count = recv(descriptor, &buffer, buffer.count, 0)
            if count < 0, errno == EINTR { continue }
            guard count > 0 else { throw ClientError("service_read", "The service did not return a complete response. Check its status before retrying.") }
            if let end = buffer[..<count].firstIndex(of: 10) { data.append(contentsOf: buffer[..<end]); guard data.count <= 2 * 1024 * 1024 else { throw ClientError("service_response", "Service response exceeded its size limit.") }; break }
            data.append(contentsOf: buffer[..<count])
            guard data.count <= 2 * 1024 * 1024 else { throw ClientError("service_response", "Service response exceeded its size limit.") }
        }
        let decoder = JSONDecoder(); decoder.keyDecodingStrategy = .convertFromSnakeCase
        let response: ServiceResponse
        do { response = try decoder.decode(ServiceResponse.self, from: data) }
        catch { throw ClientError("service_response", "Northstar returned an incompatible response. Update the app and service together.") }
        guard response.ok else { throw ClientError(response.code ?? "operation_failed", response.error ?? "The service rejected this operation.") }
        return response
    }
    public func status() throws -> ServiceStatus {
        guard let status = try send(ServiceRequest("status")).status else { throw ClientError("service_response", "Status is missing from the service response.") }
        return status
    }
    public func countries() throws -> [ServerCountry] {
        guard let countries = try send(ServiceRequest("countries")).countries else { throw ClientError("service_response", "Country list is missing from the service response.") }
        return countries
    }
}

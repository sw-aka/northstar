import Foundation
import Darwin
import NorthstarCore

struct FileTransfer: Decodable, Sendable, Identifiable, Equatable {
    var identifier: String
    var peer: String
    var direction: String
    var state: String
    var files: [TransferredFile]
    var id: String { identifier }
    var isFinished: Bool { ["finished", "canceled", "rejected", "failed", "protection_failed"].contains(state) }
    var totalBytes: UInt64 { files.reduce(0) { $0.addingReportingOverflow($1.size).overflow ? UInt64.max : $0 + $1.size } }
    var completedBytes: UInt64 { files.reduce(0) { $0.addingReportingOverflow($1.transferred).overflow ? UInt64.max : $0 + $1.transferred } }
}
struct TransferredFile: Decodable, Sendable, Identifiable, Equatable {
    var identifier: String
    var name: String
    var size: UInt64
    var transferred: UInt64
    var state: String
    var id: String { identifier }
}
struct TransferResponse: Decodable, Sendable {
    var ok: Bool
    var error: String?
    var transfers: [FileTransfer]
    var processID: Int32?
    var receiving: Bool?
    var autoAcceptFolder: String?
    var autoAcceptActive: Bool?
    var autoAcceptError: String?
}
struct TransferRequest: Encodable, Sendable {
    var op: String
    var peer: String?
    var paths: [String]?
    var transferId: String?
    var destination: String?
    var enabled: Bool?
    enum CodingKeys: String, CodingKey { case op, peer, paths, destination, enabled; case transferId = "transfer_id" }
}
struct TransferClient: Sendable {
    static let executable = "/Library/PrivilegedHelperTools/dev.northstar.transfer"
    private var socketPath: String { FileManager.default.homeDirectoryForCurrentUser.appendingPathComponent("Library/Application Support/Northstar/transfer.sock").path }
    static func checkInstallation() throws {
        for path in ["/Library", "/Library/PrivilegedHelperTools", executable] {
            let metadata = try FileManager.default.attributesOfItem(atPath: path)
            guard (metadata[.ownerAccountID] as? NSNumber)?.uint32Value == 0,
                  let mode = metadata[.posixPermissions] as? NSNumber, mode.intValue & 0o022 == 0,
                  URL(fileURLWithPath: path).resolvingSymlinksInPath().path == path else {
                throw ClientError("untrusted_transfer_helper", "The file transfer helper is not installed securely. Update the background service in Settings.")
            }
        }
        guard FileManager.default.isExecutableFile(atPath: executable) else {
            throw ClientError("transfer_helper_unavailable", "Update the background service in Settings to install file transfer support.")
        }
    }
    static func isRunning(_ pid: Int32) -> Bool {
        guard pid > 0 else { return false }
        var path = [UInt8](repeating: 0, count: 4096)
        guard proc_pidpath(pid, &path, UInt32(path.count)) > 0 else { return false }
        return String(decoding: path.prefix { $0 != 0 }, as: UTF8.self) == executable
    }
    func send(_ request: TransferRequest) throws -> TransferResponse {
        let path = socketPath
        guard let metadata = try? FileManager.default.attributesOfItem(atPath: path),
              (metadata[.ownerAccountID] as? NSNumber)?.uint32Value == getuid(),
              (metadata[.posixPermissions] as? NSNumber)?.intValue == 0o600,
              metadata[.type] as? FileAttributeType == .typeSocket else {
            throw ClientError("transfers_unavailable", "The file transfer service is not running.")
        }
        let descriptor = socket(AF_UNIX, SOCK_STREAM, 0)
        guard descriptor >= 0 else { throw ClientError("transfer_socket", "Cannot create a file transfer connection.") }
        defer { close(descriptor) }
        var noSignal: Int32 = 1
        setsockopt(descriptor, SOL_SOCKET, SO_NOSIGPIPE, &noSignal, socklen_t(MemoryLayout.size(ofValue: noSignal)))
        var timeout = timeval(tv_sec: request.op == "stop" ? 8 : 5, tv_usec: 0)
        setsockopt(descriptor, SOL_SOCKET, SO_RCVTIMEO, &timeout, socklen_t(MemoryLayout.size(ofValue: timeout)))
        setsockopt(descriptor, SOL_SOCKET, SO_SNDTIMEO, &timeout, socklen_t(MemoryLayout.size(ofValue: timeout)))
        var address = sockaddr_un(); address.sun_family = sa_family_t(AF_UNIX)
        let bytes = Array(path.utf8) + [UInt8(0)]
        guard bytes.count <= MemoryLayout.size(ofValue: address.sun_path) else { throw ClientError("transfer_socket", "The file transfer socket path is too long.") }
        withUnsafeMutableBytes(of: &address.sun_path) { $0.copyBytes(from: bytes) }
        address.sun_len = UInt8(MemoryLayout<sockaddr_un>.size)
        let result = withUnsafePointer(to: &address) { $0.withMemoryRebound(to: sockaddr.self, capacity: 1) { Darwin.connect(descriptor, $0, socklen_t(MemoryLayout<sockaddr_un>.size)) } }
        guard result == 0 else { throw ClientError("transfers_unavailable", "The file transfer service is not running.") }
        var uid: uid_t = 0; var gid: gid_t = 0
        guard getpeereid(descriptor, &uid, &gid) == 0 && uid == getuid() else { throw ClientError("untrusted_transfer_helper", "The file transfer service is running as another user.") }
        var peerPID: pid_t = 0
        var pidSize = socklen_t(MemoryLayout.size(ofValue: peerPID))
        guard getsockopt(descriptor, SOL_LOCAL, LOCAL_PEERPID, &peerPID, &pidSize) == 0,
              Self.isRunning(peerPID) else {
            throw ClientError("untrusted_transfer_helper", "The file transfer connection is not from the installed helper.")
        }
        var payload = try JSONEncoder().encode(request); payload.append(10)
        guard payload.count <= 64 * 1024 else { throw ClientError("transfer_request", "Too many files were selected. Send a smaller group.") }
        try payload.withUnsafeBytes { bytes in
            var offset = 0
            while offset < bytes.count {
                let count = Darwin.send(descriptor, bytes.baseAddress!.advanced(by: offset), bytes.count - offset, 0)
                if count < 0 && errno == EINTR { continue }
                guard count > 0 else { throw ClientError("transfer_write", "Cannot send the file transfer command.") }
                offset += count
            }
        }
        var data = Data(); var buffer = [UInt8](repeating: 0, count: 8192)
        while true {
            let count = recv(descriptor, &buffer, buffer.count, 0)
            if count < 0 && errno == EINTR { continue }
            guard count > 0 else { throw ClientError("transfer_read", "The file transfer service did not respond. Check its status before retrying.") }
            let end = buffer[..<count].firstIndex(of: 10)
            data.append(contentsOf: buffer[..<(end ?? count)])
            guard data.count <= 8 * 1024 * 1024 else { throw ClientError("transfer_response", "The file transfer response exceeded its size limit.") }
            if end != nil { break }
        }
        let decoder = JSONDecoder(); decoder.keyDecodingStrategy = .convertFromSnakeCase
        var response = try decoder.decode(TransferResponse.self, from: data)
        response.processID = peerPID
        guard response.ok else { throw ClientError("transfer_failed", response.error ?? "The file transfer command failed.") }
        return response
    }
}

import AppKit
import SwiftUI
import NorthstarCore

@MainActor
final class TransfersModel: ObservableObject {
    @Published private(set) var transfers: [FileTransfer] = []
    @Published private(set) var running = false
    @Published private(set) var busy = false
    @Published private(set) var meshAvailable = false
    @Published private(set) var receivingEnabled = UserDefaults.standard.bool(forKey: "receiveFiles")
    @Published private(set) var autoAcceptFolder: String?
    @Published private(set) var autoAcceptActive = false
    @Published private(set) var autoAcceptError: String?
    @Published var error: String?
    /// Where this app saved incoming transfers, for opening the folder afterwards.
    @Published private(set) var savedFolders: [String: URL] = [:]
    var pageVisible = false {
        didSet { if pageVisible && !oldValue { Task { await discoverRunningHelper() } } }
    }
    private let client = TransferClient()
    private var helperPID: Int32?
    private var pollTask: Task<Void, Never>?
    private var stopping = false
    private var discovering = false
    private var generation = 0
    private var pollID: UUID?
    private var nextStart = Date.distantPast
    // Observe a helper left by a GUI crash or started by the CLI. A missing socket
    // is normal: status discovery never starts the helper or networking service.
    func discoverRunningHelper() async {
        guard !running && !busy && !stopping && !discovering else { return }
        discovering = true
        defer { discovering = false }
        let client = client, epoch = generation
        guard let response = try? await Task.detached(operation: { try client.send(TransferRequest(op: "status")) }).value,
              !busy && !stopping && epoch == generation else { return }
        apply(response)
        startPolling()
    }
    func updateMeshAvailability(_ available: Bool) {
        if meshAvailable != available { meshAvailable = available }
        if available && receivingEnabled && !running && !busy && !stopping && Date() >= nextStart {
            run { try await self.ensureRunning(); try await self.setReceivingGate(true) }
        }
    }
    func setReceiving(_ enabled: Bool) {
        guard !busy && !stopping else { return }
        if !enabled && !running { saveReceiving(false); return }
        run {
            if enabled { try await self.ensureRunning() }
            try await self.setReceivingGate(enabled)
            self.saveReceiving(enabled)
            try await self.stopIfIdle()
        }
    }
    func setAutoAcceptFolder(_ folder: URL?) {
        run {
            try await self.ensureRunning()
            let client = self.client
            self.apply(try await Task.detached {
                try client.send(TransferRequest(op: "auto_accept", destination: folder?.path))
            }.value)
            try await self.stopIfIdle()
        }
    }
    func send(peer: String, paths: [String]) {
        guard !paths.isEmpty else { return }
        run {
            try await self.ensureRunning()
            let client = self.client
            self.apply(try await Task.detached { try client.send(TransferRequest(op: "send", peer: peer, paths: paths)) }.value)
        }
    }
    func accept(_ transfer: FileTransfer, destination: URL) {
        savedFolders[transfer.identifier] = destination
        command(TransferRequest(op: "accept", transferId: transfer.identifier, destination: destination.path))
    }
    func reject(_ transfer: FileTransfer) { command(TransferRequest(op: "reject", transferId: transfer.identifier)) }
    func cancel(_ transfer: FileTransfer) { command(TransferRequest(op: "cancel", transferId: transfer.identifier)) }
    private func command(_ request: TransferRequest) {
        run {
            let client = self.client
            self.apply(try await Task.detached { try client.send(request) }.value)
            try await self.stopIfIdle()
        }
    }
    private func run(_ action: @escaping @MainActor () async throws -> Void) {
        guard !busy && !stopping else { return }
        busy = true; error = nil; generation += 1
        Task {
            defer { busy = false }
            do { try await action() }
            catch { self.error = error.localizedDescription }
        }
    }
    private func saveReceiving(_ enabled: Bool) {
        receivingEnabled = enabled
        UserDefaults.standard.set(enabled, forKey: "receiveFiles")
    }
    private func setReceivingGate(_ enabled: Bool) async throws {
        let client = client
        apply(try await Task.detached { try client.send(TransferRequest(op: "receiving", enabled: enabled)) }.value)
    }
    private func ensureRunning() async throws {
        guard meshAvailable else { throw ClientError("meshnet_required", "Turn on Meshnet before using file transfers.") }
        if running { return }
        nextStart = Date().addingTimeInterval(30)
        let client = client
        if let response = try? await Task.detached(operation: { try client.send(TransferRequest(op: "status")) }).value {
            apply(response); startPolling(); return
        }
        do { try TransferClient.checkInstallation() }
        catch { throw ClientError("transfer_helper_unavailable", "Update the background service in Settings to install file transfer support.") }
        // The root service starts the helper and supplies its private context over a pipe.
        // Neither the app nor a helper launched by hand receives the account secret.
        let serviceClient = ServiceClient()
        _ = try await Task.detached { try serviceClient.send(ServiceRequest("file_transfer_start")) }.value
        let deadline = Date().addingTimeInterval(12)
        while Date() < deadline {
            if let response = try? await Task.detached(operation: { try client.send(TransferRequest(op: "status")) }).value {
                apply(response); startPolling(); return
            }
            try await Task.sleep(for: .milliseconds(100))
        }
        throw ClientError("transfer_start_failed", "Could not start file transfers. Check that Meshnet is connected and update the background service if needed.")
    }
    private func apply(_ response: TransferResponse) {
        if transfers != response.transfers { transfers = response.transfers }
        if let receiving=response.receiving,receiving != receivingEnabled {saveReceiving(receiving)}
        if autoAcceptFolder != response.autoAcceptFolder { autoAcceptFolder = response.autoAcceptFolder }
        let active = response.autoAcceptActive ?? false
        if autoAcceptActive != active { autoAcceptActive = active }
        if autoAcceptError != response.autoAcceptError { autoAcceptError = response.autoAcceptError }
        helperPID = response.processID
        if !running { running = true }
    }
    private func startPolling() {
        guard pollTask == nil else { return }
        let id = UUID(); pollID = id
        pollTask = Task { [weak self] in
            while !Task.isCancelled {
                guard let self else { return }
                if !busy && !stopping {
                    let client = client, epoch = generation
                    do {
                        let response = try await Task.detached { try client.send(TransferRequest(op: "status")) }.value
                        guard !busy && !stopping && epoch == generation else { continue }
                        apply(response)
                        try await stopIfIdle()
                    } catch {
                        guard !busy && !stopping && epoch == generation else { continue }
                        running = false; autoAcceptActive = false
                        if helperPID.map(TransferClient.isRunning) != true { self.error = "File transfers stopped. Check that Meshnet is on." }
                        break
                    }
                }
                let active = transfers.contains { !$0.isFinished }
                try? await Task.sleep(for: pageVisible ? .seconds(1) : active ? .seconds(3) : .seconds(5))
            }
            if self?.pollID == id { self?.pollTask = nil; self?.pollID = nil }
        }
    }
    private func stopIfIdle() async throws {
        guard !receivingEnabled && !transfers.contains(where: { !$0.isFinished }) else { return }
        let ownsBusy = !busy
        if ownsBusy { busy = true }
        defer { if ownsBusy { busy = false } }
        try await stopHelper()
    }
    private func stopHelper() async throws {
        guard running || helperPID.map(TransferClient.isRunning) == true else { return }
        let client = client
        do {
            let response = try await Task.detached { try client.send(TransferRequest(op: "stop")) }.value
            helperPID = response.processID
        } catch {
            if helperPID.map(TransferClient.isRunning) == true { throw error }
        }
        let deadline = Date().addingTimeInterval(8)
        while helperPID.map(TransferClient.isRunning) == true {
            guard Date() < deadline else { throw ClientError("transfer_stop_failed", "The file transfer service has not stopped. Please retry Quit.") }
            try await Task.sleep(for: .milliseconds(100))
        }
        running = false; autoAcceptActive = false; helperPID = nil
        // An intentional stop removes the socket. End its poller now so a
        // later read cannot report that expected removal as a service failure.
        pollTask?.cancel(); pollTask = nil; pollID = nil
    }
    func shutdown() async throws {
        stopping = true; generation += 1; pollTask?.cancel(); pollTask = nil; pollID = nil
        do {
            let deadline = Date().addingTimeInterval(15)
            while busy {
                guard Date() < deadline else { throw ClientError("transfer_busy", "A file transfer command is still finishing. Please retry Quit.") }
                try await Task.sleep(for: .milliseconds(100))
            }
            // Reattach a helper left by a previous app crash so Quit stops it too.
            let client = client
            if !running, let response = try? await Task.detached(operation: { try client.send(TransferRequest(op: "status")) }).value { apply(response) }
            try await stopHelper()
        } catch { stopping = false; if running { startPolling() }; throw error }
    }
    func resumeAfterFailedQuit() { stopping = false; if running { startPolling() } }
}

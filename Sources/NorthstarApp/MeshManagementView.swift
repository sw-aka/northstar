import SwiftUI
import NorthstarCore

/// Devices from the Nord account, and the changes made to them.
/// `ServiceStatus.peers` has the live connections; this has the permissions.
@MainActor
final class MeshManager: ObservableObject {
    @Published private(set) var overview: MeshOverview?
    @Published private(set) var loading = false
    @Published var error: String?
    @Published var nickname = ""
    private let model: AppModel

    init(model: AppModel) { self.model = model }

    var canLoad: Bool { model.serviceAvailable && !model.stopping && model.status?.loggedIn == true && !model.authenticationRequired }
    func loadDevices(replaceNickname: Bool = false) async {
        guard let response = await load("mesh_devices"), let mesh = response.mesh else { return }
        // A refresh must not discard a nickname draft.
        if replaceNickname || overview == nil || nickname == overview?.device.nickname { nickname = mesh.device.nickname }
        overview = mesh
    }
    private func load(_ operation: String) async -> ServiceResponse? {
        guard !loading && canLoad && !Task.isCancelled else { return nil }
        loading = true; defer { loading = false }
        let client = model.client
        do {
            let response = try await Task.detached { try client.send(ServiceRequest(operation)) }.value
            guard !model.stopping else { return nil }
            error = nil
            return response
        } catch {
            if !Task.isCancelled && !model.stopping { self.error = error.localizedDescription }
            return nil
        }
    }
    func performMutation(_ request: ServiceRequest) async throws {
        guard !model.busy && !model.stopping && !loading else {
            throw ClientError("busy", "Wait for the current operation to finish, then try again.")
        }
        guard !model.authenticationRequired else {
            throw ClientError("authentication_required", "Sign in again in Account before saving changes.")
        }
        model.busy = true; error = nil
        defer { model.busy = false }
        let client = model.client
        let response = try await Task.detached { try client.send(request) }.value
        guard !model.stopping else { return }
        if let status = response.status { model.receive(status) }
        // The mutation succeeded. A subsequent refresh error belongs to the
        // parent list, so callers must not repeat the change.
        await loadDevices(replaceNickname: request.op == "mesh_nickname")
    }
    func mutate(_ request: ServiceRequest) {
        Task {
            do { try await performMutation(request) }
            catch { self.error = error.localizedDescription }
        }
    }
}

struct MeshDeviceEditor: View {
    let device: MeshDevice
    let onSave: (MeshPeerChanges) async throws -> Void
    @Environment(\.dismiss) private var dismiss
    @State private var nickname: String
    @State private var incoming: Bool
    @State private var routing: Bool
    @State private var localNetwork: Bool
    @State private var files: Bool
    @State private var autoAccept: Bool
    @State private var confirmingAutoAccept = false
    @State private var saving = false
    @State private var saveError: String?
    init(device: MeshDevice, onSave: @escaping (MeshPeerChanges) async throws -> Void) {
        self.device = device; self.onSave = onSave
        _nickname = State(initialValue: device.nickname)
        _incoming = State(initialValue: device.allowIncomingConnections)
        _routing = State(initialValue: device.allowPeerTrafficRouting)
        _localNetwork = State(initialValue: device.allowPeerLocalNetworkAccess)
        _files = State(initialValue: device.allowPeerSendFiles)
        _autoAccept = State(initialValue: device.alwaysAcceptFiles)
    }
    var body: some View {
        VStack(spacing: 0) {
            VStack(alignment: .leading, spacing: 6) {
                Text(device.name).font(.title2.weight(.semibold))
                Text(device.hostname).font(.subheadline.monospaced())
                    .foregroundStyle(StudioTheme.secondary).textSelection(.enabled)
            }.frame(maxWidth: .infinity, alignment: .leading).padding(20)
            if let saveError {
                Label(saveError, systemImage: "exclamationmark.circle")
                    .font(.callout).foregroundStyle(.red).fixedSize(horizontal: false, vertical: true)
                    .frame(maxWidth: .infinity, alignment: .leading)
                    .padding(.horizontal, 20).padding(.bottom, 8)
            }
            Form {
                Section("Device") {
                    TextField("Nickname", text: $nickname).textFieldStyle(.roundedBorder)
                }
                Section {
                    Toggle("Connect to this Mac", isOn: $incoming)
                    Toggle("Route traffic through this Mac", isOn: $routing)
                    Toggle("Access this Mac’s local network", isOn: $localNetwork)
                    Toggle("Send files to this Mac", isOn: $files)
                    Toggle("Accept files without asking", isOn: Binding(get: { autoAccept }, set: { enabled in
                        if enabled { confirmingAutoAccept = true } else { autoAccept = false }
                    })).disabled(!files).accessibilityIdentifier("peer-automatic-file-saving")
                } header: {
                    Text("Access this device has to this Mac")
                } footer: {
                    VStack(alignment: .leading, spacing: 8) {
                        Text("Automatic saving also requires receiving to be on and a folder chosen in Files. Otherwise, each transfer asks where to save.")
                        Text("These are permissions for this device. Traffic routing also requires hosting support. The other device controls permissions in the opposite direction.")
                    }
                }
                Section("Other device") {
                    Label(device.peerAllowsTrafficRouting ? "Allows traffic routing" : "Does not allow traffic routing", systemImage: "arrow.up.right")
                        .foregroundStyle(StudioTheme.secondary)
                }
            }.formStyle(.grouped).toggleStyle(.switch).disabled(saving)
            HStack {
                Spacer()
                if saving { ProgressView().controlSize(.small).accessibilityLabel("Saving permissions") }
                Button("Cancel") { dismiss() }.buttonStyle(.bordered).keyboardShortcut(.cancelAction).disabled(saving)
                Button("Save", action: save)
                    .prominentAction().keyboardShortcut(.defaultAction).disabled(saving)
            }.padding(20)
        }.frame(width: 580, height: 560)
        .interactiveDismissDisabled(saving)
        .onChange(of: files) { _, enabled in if !enabled { autoAccept = false } }
        .confirmationDialog("Allow files from this device without asking?", isPresented: $confirmingAutoAccept, titleVisibility: .visible) {
            Button("Allow Automatic Saving") { autoAccept = true }
            Button("Cancel", role: .cancel) {}
        } message: {
            Text("After you save this permission, this device can save files without approval while receiving is on and an automatic saving folder is selected in Files. Downloaded files will not be opened.")
        }
    }
    private func save() {
        guard !saving else { return }
        let changes = MeshPeerChanges(nickname: nickname, allowIncomingConnections: incoming,
                                      allowPeerTrafficRouting: routing, allowPeerLocalNetworkAccess: localNetwork,
                                      allowPeerSendFiles: files, alwaysAcceptFiles: files && autoAccept)
        saving = true; saveError = nil
        Task {
            defer { saving = false }
            do { try await onSave(changes); dismiss() }
            catch { saveError = error.localizedDescription }
        }
    }

}

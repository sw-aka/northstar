import SwiftUI
import NorthstarCore

struct MeshManagementView: View {
    @ObservedObject var model: AppModel
    @Environment(\.dismiss) private var dismiss
    @State private var overview: MeshOverview?
    @State private var invitations: MeshInvitations?
    @State private var tab = 0
    @State private var loading = false
    @State private var error: String?
    @State private var editingDevice: MeshDevice?
    @State private var removingDevice: MeshDevice?
    @State private var routingDevice: MeshDevice?
    @State private var showInvite = false
    @State private var nickname = ""
    var body: some View {
        VStack(spacing: 0) {
            HStack(spacing: 12) {
                Text("Manage Meshnet").font(.title2.weight(.semibold))
                Spacer()
                if loading || model.busy { ProgressView().controlSize(.small) }
                Button("Refresh") { Task { await load() } }
                    .disabled(loading || model.busy).buttonStyle(.bordered)
                Button("Done") { dismiss() }.keyboardShortcut(.cancelAction).buttonStyle(.bordered).disabled(model.busy)
            }.padding(20)
            Picker("View", selection: $tab) {
                Text("Devices").tag(0)
                Text("Invitations").tag(1)
            }.studioSegmented().labelsHidden().disabled(loading || model.busy)
                .padding(.horizontal, 20).padding(.bottom, 16)
            if let error {
                Label(error, systemImage: "exclamationmark.circle")
                    .foregroundStyle(.red).textSelection(.enabled)
                    .frame(maxWidth: .infinity, alignment: .leading)
                    .padding(.horizontal, 20).padding(.bottom, 12)
            }
            if model.authenticationRequired {
                VStack(spacing: 12) {
                    ContentUnavailableView("Sign in again", systemImage: "person.crop.circle",
                                           description: Text("Your linked devices and settings are saved."))
                    Button("Open Account") { model.page = .account; dismiss() }.prominentAction()
                }.frame(maxWidth: .infinity, maxHeight: .infinity)
            } else if tab == 0 { devices }
            else { invitationList }
        }.frame(width: 760, height: 560)
            .interactiveDismissDisabled(model.busy)
            .task { await load() }
            .onChange(of: tab) { _, _ in Task { await load() } }
            .sheet(item: $editingDevice) { device in
                MeshDeviceEditor(device: device) { changes in
                    try await performMutation(ServiceRequest("mesh_peer_update", peerId: device.identifier, changes: changes))
                }
            }
            .sheet(isPresented: $showInvite) {
                MeshInviteView { email, permissions in
                    try await performMutation(ServiceRequest("mesh_invite", email: email, permissions: permissions))
                }
            }
            .confirmationDialog("Route this Mac’s internet through \(routingDevice?.name ?? "this device")?", isPresented: Binding(get: { routingDevice != nil }, set: { if !$0 { routingDevice = nil } }), titleVisibility: .visible) {
                if let device = routingDevice {
                    Button("Route through this device") { mutate(ServiceRequest("mesh_route", peerId: device.identifier)); routingDevice = nil }
                }
            } message: {
                Text("Any active VPN connection will disconnect. Internet traffic will use the other device’s internet connection. The other device controls which access it allows.")
            }
            .confirmationDialog(removalTitle, isPresented: Binding(get: { removingDevice != nil }, set: { if !$0 { removingDevice = nil } }), titleVisibility: .visible) {
                if let device = removingDevice {
                    Button(device.isLocal ? "Unregister device" : "Unlink device", role: .destructive) {
                        mutate(ServiceRequest("mesh_peer_remove", peerId: device.identifier)); removingDevice = nil
                    }
                }
            } message: {
                Text(removingDevice?.isLocal == true ? "This unregisters the device from your Nord account. Its Meshnet connections will stop until it registers again." : "This removes the Meshnet link with this Mac. The other person’s Nord account is unchanged.")
            }
    }
    private var removalTitle: String { "\(removingDevice?.isLocal == true ? "Unregister" : "Unlink") \(removingDevice?.name ?? "device")?" }
    private var devices: some View {
        Form {
            if let overview {
                Section("This Mac") {
                    LabeledContent("Nord name") {
                        Text(overview.device.hostname).font(.body.monospaced())
                            .foregroundStyle(.secondary).textSelection(.enabled)
                    }
                    HStack {
                        TextField("Nickname", text: $nickname, prompt: Text("e.g. work-macbook")).textFieldStyle(.roundedBorder)
                            .accessibilityIdentifier("this-mac-nickname")
                            .disabled(model.busy || loading)
                        Button("Save nickname") { mutate(ServiceRequest("mesh_nickname", nickname: nickname)) }
                            .accessibilityIdentifier("save-this-mac-nickname")
                            .disabled(nickname == overview.device.nickname || model.busy || loading)
                            .buttonStyle(.bordered)
                    }
                    Text("Your Nord name stays the same. Leave the nickname empty to use it again.")
                        .font(.caption).foregroundStyle(.secondary)
                }
                Section {
                    if overview.peers.isEmpty {
                        emptyState("No linked devices", detail: "Sign in to Meshnet on another device or invite someone to link their device.")
                    }
                    ForEach(overview.peers) { device in
                        HStack(spacing: 12) {
                            Image(systemName: meshDeviceSymbol(os: device.os))
                                .font(.title2).foregroundStyle(.secondary).frame(width: 28).accessibilityHidden(true)
                            VStack(alignment: .leading, spacing: 4) {
                                Text(device.name).font(.headline).textSelection(.enabled)
                                Text("\(device.os) · \(device.isLocal ? "Your account" : "External device")")
                                    .font(.subheadline).foregroundStyle(.secondary)
                                Text(device.ipAddresses.joined(separator: ", "))
                                    .font(.caption.monospaced()).foregroundStyle(.secondary).textSelection(.enabled)
                            }
                            .accessibilityElement(children: .combine)
                            .accessibilityLabel("\(device.name), \(device.os), \(device.isLocal ? "Your account" : "External device"), \(device.ipAddresses.joined(separator: ", "))")
                            Spacer(minLength: 12)
                            Button("Permissions…") { editingDevice = device }
                                .buttonStyle(.bordered).disabled(model.busy || loading)
                                .revealOnKeyboardFocus()
                            ActionMenu("Actions", accessibilityLabel: "Actions for \(device.name)", actions: deviceActions(device))
                                .disabled(model.busy || loading)

                        }.padding(.vertical, 4)
                    }
                } header: {
                    Text("Linked devices (\(overview.peers.count))")
                }
            } else if !loading {
                Section {
                    emptyState("Devices unavailable", detail: "Refresh to load devices from your Nord account.")
                }
            }
        }.formStyle(.grouped)
    }
    private func deviceActions(_ device: MeshDevice) -> [MenuAction] {
        var actions = [MenuAction("copy-name", title: "Copy name") { copyToClipboard(device.hostname) }]
        actions += device.ipAddresses.map { address in
            MenuAction("copy-\(address)", title: "Copy \(address)") { copyToClipboard(address) }
        }
        if model.status?.meshRouting?.exitPeer == device.identifier {
            actions.append(MenuAction("stop-routing", title: "Stop routing through this device", startsGroup: true) {
                mutate(ServiceRequest("mesh_route"))
            })
        } else if device.peerAllowsTrafficRouting && device.trafficRoutingSupported {
            actions.append(MenuAction("route", title: "Route internet through this device…", startsGroup: true) { routingDevice = device })
        }
        actions.append(MenuAction("remove", title: device.isLocal ? "Unregister device…" : "Unlink device…", destructive: true, startsGroup: true) {
            removingDevice = device
        })
        return actions
    }
    private var invitationList: some View {
        Form {
            Section {
                HStack {
                    Text("Link an external device")
                    Spacer()
                    Button("Invite…") { showInvite = true }
                        .prominentAction().disabled(model.busy || loading)
                }
            } footer: {
                Text("Invitations are sent to the email address associated with the other person’s Nord account.")
            }
            if let invitations {
                Section {
                    if invitations.received.isEmpty {
                        Text("No received invitations.").foregroundStyle(.secondary)
                    }
                    ForEach(invitations.received) { invitation in
                        HStack {
                            invitationDetails(invitation)
                            Spacer()
                            Button("Decline") { mutate(ServiceRequest("mesh_invitation", invitationId: invitation.identifier, action: "reject")) }
                                .buttonStyle(.bordered)
                                .revealOnKeyboardFocus()
                            Button("Accept") {
                                // Receiving an invitation does not grant access to this Mac.
                                mutate(ServiceRequest("mesh_invitation", invitationId: invitation.identifier, permissions: MeshInvitationPermissions(), action: "accept"))
                            }.prominentAction().revealOnKeyboardFocus()
                        }.disabled(model.busy || loading)
                    }
                } header: {
                    Text("Received invitations")
                } footer: {
                    Text("Accepted devices start with access to this Mac turned off. Set their permissions in Devices.")
                }
                Section("Sent invitations") {
                    if invitations.sent.isEmpty {
                        Text("No sent invitations.").foregroundStyle(.secondary)
                    }
                    ForEach(invitations.sent) { invitation in
                        HStack {
                            invitationDetails(invitation)
                            Spacer()
                            Button("Cancel invitation") { mutate(ServiceRequest("mesh_invitation", invitationId: invitation.identifier, action: "revoke")) }
                                .buttonStyle(.bordered)
                                .revealOnKeyboardFocus()
                        }.disabled(model.busy || loading)
                    }
                }
            }
        }.formStyle(.grouped)
    }
    private func invitationDetails(_ invitation: MeshInvitation) -> some View {
        VStack(alignment: .leading, spacing: 4) {
            Text(invitation.email).textSelection(.enabled)
            if !invitation.os.isEmpty { Text(invitation.os).font(.subheadline).foregroundStyle(.secondary) }
        }
    }
    private func emptyState(_ title: String, detail: String) -> some View {
        ContentUnavailableView(title, systemImage: "laptopcomputer", description: Text(detail))
            .frame(maxWidth: .infinity).padding(.vertical, 12)
    }
    @MainActor private func load(replaceNickname: Bool = false) async {
        guard !loading && !model.stopping && !model.authenticationRequired && !Task.isCancelled else { return }
        loading = true; defer { loading = false }
        let client = model.client, operation = tab == 0 ? "mesh_devices" : "mesh_invitations"
        do {
            let response = try await Task.detached { try client.send(ServiceRequest(operation)) }.value
            guard !Task.isCancelled && !model.stopping else { return }
            error = nil
            if let mesh = response.mesh {
                // Refresh and tab changes must not discard a nickname draft.
                if replaceNickname || overview == nil || nickname == overview?.device.nickname {
                    nickname = mesh.device.nickname
                }
                overview = mesh
            }
            if let invitations = response.invitations { self.invitations = invitations }
        } catch { if !Task.isCancelled && !model.stopping { self.error = error.localizedDescription } }
    }
    @MainActor private func performMutation(_ request: ServiceRequest) async throws {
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
        if !model.stopping, let status = response.status { model.receive(status) }
        // The mutation succeeded. A subsequent refresh error belongs to the
        // parent list, so callers must not resubmit a successful invitation.
        if !model.stopping { await load(replaceNickname: request.op == "mesh_nickname") }
    }
    private func mutate(_ request: ServiceRequest) {
        Task {
            do { try await performMutation(request) }
            catch { self.error = error.localizedDescription }
        }
    }
}

private struct MeshDeviceEditor: View {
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
                    .foregroundStyle(.secondary).textSelection(.enabled)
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
                        .foregroundStyle(.secondary)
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
            Button("Allow automatic saving") { autoAccept = true }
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

private struct MeshInviteView: View {
    let onInvite: (String, MeshInvitationPermissions) async throws -> Void
    @Environment(\.dismiss) private var dismiss
    @State private var email = ""
    @State private var incoming = false
    @State private var files = false
    @State private var sending = false
    @State private var sendError: String?
    var body: some View {
        VStack(spacing: 0) {
            Text("Invite a device").font(.title2.weight(.semibold))
                .frame(maxWidth: .infinity, alignment: .leading).padding(20)
            if let sendError {
                Label(sendError, systemImage: "exclamationmark.circle")
                    .font(.callout).foregroundStyle(.red).fixedSize(horizontal: false, vertical: true)
                    .frame(maxWidth: .infinity, alignment: .leading)
                    .padding(.horizontal, 20).padding(.bottom, 8)
            }
            Form {
                Section {
                    TextField("Nord account email", text: $email).textFieldStyle(.roundedBorder)
                } footer: {
                    Text("Enter the email address for the other person’s Nord account. They choose which device to link when they accept.")
                }
                Section {
                    Toggle("Allow connections to this Mac", isOn: $incoming)
                    Toggle("Allow files to this Mac", isOn: $files)
                } header: {
                    Text("Initial permissions")
                } footer: {
                    Text("Traffic routing and local network access start turned off. You can change permissions after the device is linked.")
                }
            }.formStyle(.grouped).toggleStyle(.switch).disabled(sending)
            HStack {
                Spacer()
                if sending { ProgressView().controlSize(.small).accessibilityLabel("Sending invitation") }
                Button("Cancel") { dismiss() }.buttonStyle(.bordered).keyboardShortcut(.cancelAction).disabled(sending)
                Button("Send invitation", action: send)
                    .prominentAction().keyboardShortcut(.defaultAction).disabled(sending || !email.contains("@"))
            }.padding(20)
        }.frame(width: 520, height: 450)
            .interactiveDismissDisabled(sending)
    }
    private func send() {
        guard !sending else { return }
        let recipient = email.trimmingCharacters(in: .whitespacesAndNewlines)
        let permissions = MeshInvitationPermissions(allowIncomingConnections: incoming, allowPeerSendFiles: files)
        sending = true; sendError = nil
        Task {
            defer { sending = false }
            do { try await onInvite(recipient, permissions); dismiss() }
            catch { sendError = error.localizedDescription }
        }
    }
}

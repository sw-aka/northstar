import AppKit
import SwiftUI
import NorthstarCore

struct MeshnetView: View {
    /// A device from the live status, the Nord account, or both.
    private struct Row: Identifiable {
        let peer: MeshPeer?
        let device: MeshDevice?
        var name: String { peer?.name ?? device?.name ?? "" }
        var os: String? { peer?.os ?? device?.os }
        var addresses: [String] { peer?.addresses ?? device?.ipAddresses ?? [] }
        var id: String { addresses.first ?? name }
    }

    @ObservedObject var model: AppModel
    @StateObject private var manager: MeshManager
    @State private var search = ""
    @State private var editingDevice: MeshDevice?
    @State private var removingDevice: MeshDevice?
    @State private var routingDevice: MeshDevice?

    init(model: AppModel) {
        self.model = model
        _manager = StateObject(wrappedValue: MeshManager(model: model))
    }

    private var rows: [Row] {
        let devices = manager.overview?.peers ?? []
        let peers = (model.status?.peers ?? []).connectedFirst
        let live = peers.map { peer in
            Row(peer: peer, device: devices.first { !Set($0.ipAddresses).isDisjoint(with: peer.addresses) })
        }
        let matched = Set(live.compactMap { $0.device?.identifier })
        // While Meshnet is off, the status has no devices but their permissions still apply.
        return live + devices.filter { !matched.contains($0.identifier) }.map { Row(peer: nil, device: $0) }
    }
    private func filtered(_ rows: [Row]) -> [Row] {
        guard !search.isEmpty else { return rows }
        return rows.filter { $0.name.localizedCaseInsensitiveContains(search) || $0.addresses.contains { $0.localizedCaseInsensitiveContains(search) } }
    }
    private var unavailable: Bool { model.showsBusy || !manager.canLoad }

    var body: some View {
        VStack(spacing: 0) {
            PageHeader("Devices", subtitle: "Reach your linked devices through Meshnet, with or without the VPN.").formPageHeader()
            Form {
                Section {
                    Toggle(isOn: Binding(get: { model.status?.meshRequested == true }, set: { model.perform(ServiceRequest("meshnet", enabled: $0)) })) {
                        SettingsLabel("Meshnet", detail: model.meshDisplayLabel)
                    }
                    .disabled(model.showsBusy || model.status?.loggedIn != true)
                    .accessibilityLabel("Enable Meshnet").accessibilityIdentifier("meshnet-toggle")
                }
                devices
                thisMac
                MeshRoutingView(model: model)
                if let direct = model.status?.meshDirect {
                    Section {
                        Toggle(isOn: Binding(get: { direct }, set: { model.perform(ServiceRequest("mesh_direct", enabled: $0)) })) {
                            SettingsLabel("Try direct connections", detail: "Often faster. Northstar returns to Nord’s relay when a device stops answering.")
                        }
                        .disabled(model.showsBusy || !model.serviceAvailable)
                        .accessibilityLabel("Try direct connections").accessibilityIdentifier("meshnet-direct-toggle")
                    } header: { Text("Connection") }
                }
            }.settingsForm().buttonStyle(.bordered)
        }
        .task(id: manager.canLoad) { await manager.loadDevices() }
        // A device that was just linked or removed has other permissions to load.
        .onChange(of: (model.status?.peers ?? []).map(\.id).sorted()) { _, _ in Task { await manager.loadDevices() } }
        .onChange(of: model.serviceRepairs) { _, _ in
            if let error = manager.error, ServiceStatus.asksForReinstall(error) { Task { await manager.loadDevices() } }
        }
        .sheet(item: $editingDevice) { device in
            MeshDeviceEditor(device: device) { changes in
                try await manager.performMutation(ServiceRequest("mesh_peer_update", peerId: device.identifier, changes: changes))
            }
        }
        .confirmationDialog("Route this Mac’s internet through \(routingDevice?.name ?? "this device")?", isPresented: Binding(get: { routingDevice != nil }, set: { if !$0 { routingDevice = nil } }), titleVisibility: .visible) {
            if let device = routingDevice {
                Button("Route Through This Device") { manager.mutate(ServiceRequest("mesh_route", peerId: device.identifier)); routingDevice = nil }
            }
        } message: {
            Text("Any active VPN connection will disconnect. Internet traffic will use the other device’s internet connection. The other device controls which access it allows.")
        }
        .confirmationDialog("Unregister \(removingDevice?.name ?? "device")?", isPresented: Binding(get: { removingDevice != nil }, set: { if !$0 { removingDevice = nil } }), titleVisibility: .visible) {
            if let device = removingDevice {
                Button("Unregister Device", role: .destructive) {
                    manager.mutate(ServiceRequest("mesh_peer_remove", peerId: device.identifier)); removingDevice = nil
                }
            }
        } message: {
            Text("This unregisters the device from your Nord account. Its Meshnet connections will stop until it registers again.")
        }
    }

    private var devices: some View {
        let rows = rows, shown = filtered(rows)
        return Section {
            if let error = manager.error {
                HStack(alignment: .firstTextBaseline) {
                    Label(error, systemImage: "exclamationmark.circle").font(.callout).foregroundStyle(.red)
                        .fixedSize(horizontal: false, vertical: true).textSelection(.enabled)
                    Spacer()
                    if ServiceStatus.asksForReinstall(error) { ReinstallServiceButton(model: model) }
                    Button("Refresh") { Task { await manager.loadDevices() } }.disabled(manager.loading || unavailable)
                }
            }
            if rows.count > 5 || !search.isEmpty {
                TextField("Search devices", text: $search, prompt: Text("Name or IP address"))
                    .textFieldStyle(.roundedBorder).accessibilityIdentifier("meshnet-device-search")
            }
            if model.authenticationRequired {
                VStack(spacing: 12) {
                    ContentUnavailableView("Sign in again", systemImage: "person.crop.circle",
                                           description: Text("Your linked devices are saved. Sign in to reconnect to them."))
                    Button("Open Account") { model.page = .account }
                }
            } else if shown.isEmpty {
                ContentUnavailableView(search.isEmpty ? model.status?.meshRequested == true ? "No Linked Devices" : "Meshnet Is Off" : "No Matching Devices",
                                       systemImage: search.isEmpty ? "desktopcomputer.and.macbook" : "magnifyingglass",
                                       description: Text(search.isEmpty ? model.status?.meshRequested == true ? "Sign in to Meshnet on another device." : "Turn on Meshnet to connect to your devices." : "Try another name or address."))
            } else {
                ForEach(shown) { row in deviceRow(row) }
            }
        } header: {
            HStack(spacing: 8) {
                Text("Linked Devices")
                Spacer()
                if manager.loading { ProgressView().controlSize(.small).accessibilityLabel("Loading device permissions") }
                Text(peerSummary).foregroundStyle(StudioTheme.secondary)
            }
        }
    }

    private func deviceRow(_ row: Row) -> some View {
        let connected = model.confirmedMeshEnabled && row.peer?.reachable == true
        return HStack(spacing: 12) {
            Image(systemName: meshDeviceSymbol(os: row.os)).font(.title2)
                .frame(width: 28, height: 28).foregroundStyle(StudioTheme.secondary).accessibilityHidden(true)
            VStack(alignment: .leading, spacing: 4) {
                SelectableValue(row.name, maximumLines: 3)
                Label(connectionLabel(row) + (row.device?.isLocal == false ? " · Another account" : ""), systemImage: connected ? "checkmark.circle.fill" : "circle")
                    .font(.callout).foregroundStyle(connected ? StudioTheme.success : StudioTheme.secondary)
                SelectableValue(row.addresses.joined(separator: ", "),
                                font: .monospacedSystemFont(ofSize: NSFont.preferredFont(forTextStyle: .callout).pointSize, weight: .regular),
                                color: .secondaryLabelColor)
            }
            Spacer(minLength: 12)
            Button("Permissions…") { editingDevice = row.device }
                .disabled(row.device == nil || unavailable)
                .accessibilityLabel("Permissions for \(row.name)")
                .revealOnKeyboardFocus()
            ActionMenu("Actions", accessibilityLabel: "Actions for \(row.name)", actions: actions(row))
        }.padding(.vertical, 6)
    }

    private func connectionLabel(_ row: Row) -> String {
        if model.statusPending { return "Status unavailable" }
        guard model.confirmedMeshEnabled else { return model.meshDisplayLabel }
        return row.peer?.connectionLabel ?? "Not connected"
    }

    private func actions(_ row: Row) -> [MenuAction] {
        var actions = copyActions(name: row.name, addresses: row.addresses)
        guard let device = row.device else { return actions }
        if model.status?.meshRouting?.exitPeer == device.identifier {
            actions.append(MenuAction("stop-routing", title: "Stop Routing Through This Device", enabled: !unavailable, startsGroup: true) {
                manager.mutate(ServiceRequest("mesh_route"))
            })
        } else {
            let allowed = device.peerAllowsTrafficRouting && device.trafficRoutingSupported
            actions.append(MenuAction("route", title: allowed ? "Route Internet Through This Device…" : "This Device Doesn’t Allow Routing",
                                      enabled: allowed && !unavailable, startsGroup: true) { routingDevice = device })
        }
        // The service refuses to remove a device of another account.
        if device.isLocal {
            actions.append(MenuAction("remove", title: "Unregister Device…", enabled: !unavailable, destructive: true, startsGroup: true) {
                removingDevice = device
            })
        }
        return actions
    }

    private func copyActions(name: String?, addresses: [String]) -> [MenuAction] {
        var actions: [MenuAction] = []
        if let name, !name.isEmpty {
            actions.append(MenuAction("name", title: "Copy Name") { copyToClipboard(name) })
        }
        return actions + addresses.map { address in
            MenuAction("address-\(address)", title: "Copy \(address)") { copyToClipboard(address) }
        }
    }

    @ViewBuilder private var thisMac: some View {
        if let status = model.status, status.meshName != nil || !status.meshAddresses.isEmpty || manager.overview != nil {
            Section {
                if let device = manager.overview?.device {
                    HStack {
                        TextField("Nickname", text: $manager.nickname, prompt: Text("e.g. work-macbook")).textFieldStyle(.roundedBorder)
                            .accessibilityIdentifier("this-mac-nickname").disabled(unavailable)
                        Button("Save") { manager.mutate(ServiceRequest("mesh_nickname", nickname: manager.nickname)) }
                            .accessibilityLabel("Save nickname").accessibilityIdentifier("save-this-mac-nickname")
                            .disabled(manager.nickname == device.nickname || manager.loading || unavailable)
                    }
                }
                LabeledContent("Nord name") {
                    SelectableValue(status.meshName ?? manager.overview?.device.hostname ?? "This Mac", alignment: .right)
                }
                ForEach(status.meshAddresses, id: \.self) { address in
                    LabeledContent("Address") {
                        SelectableValue(address, font: .monospacedSystemFont(ofSize: NSFont.preferredFont(forTextStyle: .body).pointSize, weight: .regular), alignment: .right)
                    }
                }
                LabeledContent("Copy details") {
                    ActionMenu("Copy", systemImage: "doc.on.doc", accessibilityLabel: "Copy details for this Mac",
                               actions: copyActions(name: status.meshName, addresses: status.meshAddresses))
                }
            } header: { Text("This Mac") } footer: {
                Text("Other devices reach this Mac by its Nord name or address. A nickname is an extra name; leave it empty to use only the Nord name.")
            }
        }
    }

    private var peerSummary: String {
        if model.authenticationRequired { return "Sign in again" }
        if model.statusPending || !model.serviceAvailable { return "Status unavailable" }
        guard model.confirmedMeshEnabled else { return model.meshDisplayLabel }
        let peers = model.status?.peers ?? []
        return "\(peers.filter(\.reachable).count) of \(peers.count) connected"
    }
}

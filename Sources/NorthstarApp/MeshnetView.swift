import AppKit
import SwiftUI
import NorthstarCore

struct MeshnetView: View {
    @ObservedObject var model: AppModel
    @State private var search = ""
    @State private var managing = false
    private var peers: [MeshPeer] { model.status?.peers ?? [] }
    private var filteredPeers: [MeshPeer] {
        guard !search.isEmpty else { return peers }
        return peers.filter { $0.name.localizedCaseInsensitiveContains(search) || $0.addresses.contains { $0.localizedCaseInsensitiveContains(search) } }
    }
    var body: some View {
        VStack(spacing: 0) {
            HStack {
                Text("Meshnet devices").font(.title2.weight(.semibold))
                Spacer()
                Button { managing = true } label: {
                    Label("Manage Devices…", systemImage: "person.2.badge.gearshape")
                        .labelStyle(.titleAndIcon)
                }.secondaryAction()
                    .disabled(model.status?.loggedIn != true || model.busy || !model.serviceAvailable)
                    .accessibilityIdentifier("manage-meshnet")
                    .help("Manage devices, permissions and invitations")
            }.padding(.horizontal, 24).padding(.top, 20).padding(.bottom, 8)
            Form {
                Section {
                    Toggle(isOn: Binding(get: { model.status?.meshRequested == true }, set: { model.perform(ServiceRequest("meshnet", enabled: $0)) })) {
                        HStack(spacing: 12) {
                            Image(systemName: "point.3.connected.trianglepath.dotted")
                                .font(.title2).foregroundStyle(.tint).accessibilityHidden(true)
                            VStack(alignment: .leading, spacing: 4) {
                                Text("Meshnet").font(.headline)
                                Text(model.meshDisplayLabel).font(.callout).foregroundStyle(.secondary)
                            }
                        }.padding(.vertical, 4)
                    }
                    .disabled(model.busy || model.status?.loggedIn != true)
                    .accessibilityLabel("Enable Meshnet").accessibilityIdentifier("meshnet-toggle")
                } footer: {
                    Text("Reach your linked devices, with or without a VPN connection.")
                }
                if let status = model.status, status.meshName != nil || !status.meshAddresses.isEmpty {
                    Section {
                        Group {
                            LabeledContent("Nord name") {
                                SelectableValue(status.meshName ?? "This Mac", alignment: .right)
                            }
                            ForEach(status.meshAddresses, id: \.self) { address in
                                LabeledContent("Address") {
                                    SelectableValue(address, font: .monospacedSystemFont(ofSize: NSFont.preferredFont(forTextStyle: .body).pointSize, weight: .regular), alignment: .right)
                                }
                            }
                            deviceCopyMenu(name: status.meshName, addresses: status.meshAddresses)
                            Button("Rename This Mac…") { managing = true }
                                .disabled(model.status?.loggedIn != true || model.busy || !model.serviceAvailable)
                                .accessibilityIdentifier("rename-this-mac")
                        }
                    } header: { Label("This Mac", systemImage: "laptopcomputer") }
                      footer: { Text("A nickname gives this Mac a custom name while keeping its Nord name.") }
                }
                Section {
                    if !peers.isEmpty {
                        TextField("Search devices", text: $search, prompt: Text("Name or IP address"))
                            .textFieldStyle(.roundedBorder).accessibilityIdentifier("meshnet-device-search")
                    }
                    if model.authenticationRequired {
                        VStack(spacing: 12) {
                            ContentUnavailableView("Sign in again", systemImage: "person.crop.circle",
                                                   description: Text("Your linked devices are saved. Sign in to reconnect to them."))
                            Button("Open Account") { model.page = .account }
                        }
                    } else if filteredPeers.isEmpty {
                        ContentUnavailableView(search.isEmpty ? model.status?.meshRequested == true ? "No Linked Devices" : "Meshnet Is Off" : "No Matching Devices",
                                               systemImage: search.isEmpty ? "desktopcomputer.and.macbook" : "magnifyingglass",
                                               description: Text(search.isEmpty ? model.status?.meshRequested == true ? "Devices linked to your Nord account appear here." : "Turn on Meshnet to connect to your devices." : "Try another name or address."))
                    } else {
                        ForEach(filteredPeers) { peer in
                            HStack(spacing: 12) {
                                Image(systemName: meshDeviceSymbol(os: peer.os)).font(.title2)
                                    .frame(width: 28, height: 28).foregroundStyle(.secondary).accessibilityHidden(true)
                                VStack(alignment: .leading, spacing: 5) {
                                    SelectableValue(peer.name, maximumLines: 3)
                                    SelectableValue(peer.addresses.joined(separator: ", "),
                                                    font: .monospacedSystemFont(ofSize: NSFont.preferredFont(forTextStyle: .caption1).pointSize, weight: .regular),
                                                    color: .secondaryLabelColor)
                                }
                                Spacer(minLength: 12)
                                Label(model.statusPending ? "Status unavailable" : model.confirmedMeshEnabled ? peer.connectionLabel : "Meshnet unavailable", systemImage: model.confirmedMeshEnabled && peer.state == "connected" ? "checkmark.circle.fill" : "circle")
                                    .font(.callout).foregroundStyle(model.confirmedMeshEnabled && peer.state == "connected" ? Color.green : .secondary)
                                deviceCopyMenu(name: peer.name, addresses: peer.addresses)
                            }.padding(.vertical, 6)
                        }
                    }
                } header: {
                    HStack {
                        Text("Devices")
                        Spacer()
                        Text(peerSummary)
                            .foregroundStyle(.secondary)
                    }
                }
                MeshRoutingView(model: model)
            }
            .formStyle(.grouped).scrollContentBackground(.hidden)
            .toggleStyle(.switch).buttonStyle(.bordered)
            .frame(maxWidth: .infinity, maxHeight: .infinity)
        }
        .sheet(isPresented: $managing) { MeshManagementView(model: model) }
    }
    private var peerSummary: String {
        if model.authenticationRequired { return "Sign in again" }
        if model.statusPending || !model.serviceAvailable { return "Status unavailable" }
        guard model.confirmedMeshEnabled else { return model.meshDisplayLabel }
        return "\(peers.filter { $0.state == "connected" }.count) of \(peers.count) connected"
    }
    private func deviceCopyMenu(name: String?, addresses: [String]) -> some View {
        var actions: [MenuAction] = []
        if let name, !name.isEmpty {
            actions.append(MenuAction("name", title: "Copy device name") { copyToClipboard(name) })
        }
        actions += addresses.map { address in
            MenuAction("address-\(address)", title: "Copy \(address)") { copyToClipboard(address) }
        }
        return ActionMenu("Copy", systemImage: "doc.on.doc", accessibilityLabel: "Copy details for \(name ?? "this device")", actions: actions)
    }
}

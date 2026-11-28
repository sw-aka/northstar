import SwiftUI
import NorthstarCore

struct MeshRoutingView: View {
    @ObservedObject var model: AppModel
    @State private var confirmingHosting = false
    var body: some View {
        if let routing = model.status?.meshRouting {
            Section {
                if model.authenticationRequired {
                    HStack {
                        Label("Sign in again to resume Meshnet routing.", systemImage: "person.crop.circle")
                            .font(.callout).foregroundStyle(.secondary)
                        Spacer()
                        Button("Open Account") { model.page = .account }
                    }
                } else {
                    if model.statusPending {
                        HStack {
                            Label("Routing status unavailable", systemImage: "clock").font(.callout).foregroundStyle(Color.orange)
                            Spacer()
                            if routing.exitPeer != nil { Button("Stop routing") { model.perform(ServiceRequest("mesh_route")) }.disabled(model.busy) }
                        }
                    } else if let name = routing.exitName ?? routing.exitPeer {
                        HStack {
                            VStack(alignment: .leading, spacing: 6) {
                                Text(name).font(.body)
                                Label(routeLabel(routing.state), systemImage: routing.state == "connected" ? "checkmark.circle.fill" : "clock")
                                    .font(.callout).foregroundStyle(routing.state == "connected" ? Color.green : muted)
                            }
                            Spacer()
                            Button("Stop routing") { model.perform(ServiceRequest("mesh_route")) }.disabled(model.busy)
                        }
                    } else {
                        Text("Choose a device in Manage Devices to use its internet connection.")
                            .font(.callout).foregroundStyle(muted)
                    }
                    if routing.hostingSupported {
                        Toggle(isOn: Binding(get: { routing.hostingDesired ?? routing.hosting }, set: { enabled in
                            if enabled { confirmingHosting = true }
                            else { model.perform(ServiceRequest("mesh_host", enabled: false)) }
                        })) {
                            VStack(alignment: .leading, spacing: 4) {
                                Text("Share this Mac’s internet")
                                Text(hostingDetail(routing))
                                    .font(.callout).foregroundStyle(.secondary)
                            }
                        }.toggleStyle(.switch).disabled(model.busy || hostingBlockReason(routing) != nil)
                            .accessibilityLabel("Share this Mac’s internet")
                            .accessibilityHint(hostingDetail(routing))
                            .accessibilityIdentifier("meshnet-host-routing")
                        if routing.hosting && !model.statusPending {
                            Label("Traffic hosting is active", systemImage: "checkmark.circle.fill").font(.callout).foregroundStyle(Color.green)
                        } else if routing.hostingDesired == true && !model.statusPending {
                            Label("Traffic hosting is reconnecting…", systemImage: "clock").font(.callout).foregroundStyle(muted)
                        }
                    } else {
                        Text("Hosting internet traffic is not available on this Mac.").font(.callout).foregroundStyle(muted)
                    }
                }
            } header: { Text("Internet Routing") } footer: {
                if routing.hostingSupported && !model.authenticationRequired {
                    Text("Sharing uses this Mac’s direct IPv4 connection. Disconnect the VPN and Meshnet exit, and turn off Keep blocked, before enabling it.")
                }
            }
                .confirmationDialog("Share this Mac’s internet connection?", isPresented: $confirmingHosting, titleVisibility: .visible) {
                    Button("Enable traffic hosting") { model.perform(ServiceRequest("mesh_host", enabled: true)) }
                } message: { Text("Devices with your routing permission can send internet traffic through this Mac. Their traffic uses this Mac’s internet connection.") }
        }
    }
    /// The first condition the user must change before hosting can be turned on.
    /// Hosting that is already on or requested stays switchable so it can be turned off.
    private func hostingBlockReason(_ routing: MeshRoutingStatus) -> String? {
        guard !(routing.hostingDesired ?? routing.hosting) else { return nil }
        if !model.confirmedMeshEnabled { return "Turn on Meshnet to share this Mac’s internet." }
        if model.vpnActive { return "Disconnect the VPN to share this Mac’s internet." }
        if routing.exitPeer != nil { return "Stop routing through another device to share this Mac’s internet." }
        if model.status?.firewall?.mode == "strict" { return "Turn off Keep blocked to share this Mac’s internet." }
        return nil
    }

    private func hostingDetail(_ routing: MeshRoutingStatus) -> String {
        hostingBlockReason(routing) ?? "Available to devices with routing permission."
    }

    private func routeLabel(_ state: String) -> String {
        switch state {
        case "authentication_required": "Sign in again to use Meshnet routing"
        case "connected": "Routing internet traffic through this device"
        case "connecting": "Connecting…"
        case "reconnecting": "Reconnecting…"
        case "waiting_for_network": "Waiting for internet…"
        default: "Disconnected"
        }
    }
}

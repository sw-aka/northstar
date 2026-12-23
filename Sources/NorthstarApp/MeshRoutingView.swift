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
                            .font(.callout).foregroundStyle(StudioTheme.secondary)
                        Spacer()
                        Button("Open Account") { model.page = .account }
                    }
                } else {
                    if model.statusPending {
                        HStack {
                            Label("Routing status unavailable", systemImage: "clock").font(.callout).foregroundStyle(StudioTheme.warning)
                            Spacer()
                            if routing.exitPeer != nil { Button("Stop Routing") { model.perform(ServiceRequest("mesh_route")) }.disabled(model.showsBusy) }
                        }
                    } else if let name = routing.exitName ?? routing.exitPeer {
                        HStack {
                            VStack(alignment: .leading, spacing: 6) {
                                Text(name).font(.body)
                                Label(routeLabel(routing.state), systemImage: routing.state == "connected" ? "checkmark.circle.fill" : "clock")
                                    .font(.callout).foregroundStyle(routing.state == "connected" ? StudioTheme.success : muted)
                            }
                            Spacer()
                            Button("Stop Routing") { model.perform(ServiceRequest("mesh_route")) }.disabled(model.showsBusy)
                        }
                    } else {
                        Text("To use another device’s internet connection, open its Actions menu above.")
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
                                    .font(.callout).foregroundStyle(StudioTheme.secondary)
                            }
                        }.toggleStyle(.switch).disabled(model.showsBusy || hostingBlockReason(routing) != nil)
                            .accessibilityLabel("Share this Mac’s internet")
                            .accessibilityHint(hostingDetail(routing))
                            .accessibilityIdentifier("meshnet-host-routing")
                        if routing.hosting && !model.statusPending {
                            Label("Sharing is on", systemImage: "checkmark.circle.fill").font(.callout).foregroundStyle(StudioTheme.success)
                        } else if routing.hostingDesired == true && !model.statusPending {
                            Label("Sharing is reconnecting…", systemImage: "clock").font(.callout).foregroundStyle(muted)
                        }
                    } else {
                        Text("Sharing this Mac’s internet is not available on this Mac.").font(.callout).foregroundStyle(muted)
                    }
                }
            } header: { Text("Internet Routing") } footer: {
                if routing.hostingSupported && !model.authenticationRequired {
                    Text("Sharing uses this Mac’s direct IPv4 connection. Disconnect the VPN, stop routing through another device, and turn off Keep blocked before you turn it on.")
                }
            }
                .confirmationDialog("Share this Mac’s internet connection?", isPresented: $confirmingHosting, titleVisibility: .visible) {
                    Button("Share This Mac’s Internet") { model.perform(ServiceRequest("mesh_host", enabled: true)) }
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

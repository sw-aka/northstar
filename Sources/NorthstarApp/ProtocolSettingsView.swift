import SwiftUI
import NorthstarCore

struct ProtocolSettingsView: View {
    @ObservedObject var model: AppModel
    @State private var pendingProtocol: String?
    var body: some View {
        Section {
            if let preferences = model.status?.networkPreferences, let selected = preferences.vpnProtocol {
                HStack(alignment: .center) {
                    Text("Protocol")
                    Spacer(minLength: 16)
                    ChoiceMenu("Protocol", value: selected == "openvpn_udp" ? "OpenVPN (UDP)" : selected == "openvpn_tcp" ? "OpenVPN (TCP)" : "NordLynx", selection: Binding(get: { selected }, set: { value in
                        if value != "nordlynx" && preferences.postQuantum == true { pendingProtocol = value }
                        else { model.perform(ServiceRequest("network_preferences", vpnProtocol: value)) }
                    }), options: [
                        MenuChoice(title: "NordLynx", value: "nordlynx", enabled: preferences.vpnGroup != "onion_over_vpn"),
                        MenuChoice(title: "OpenVPN (UDP)", value: "openvpn_udp"),
                        MenuChoice(title: "OpenVPN (TCP)", value: "openvpn_tcp")
                    ]).accessibilityIdentifier("vpn-protocol")
                }
                if let group = preferences.vpnGroup {
                    HStack(alignment: .center) {
                        SettingsLabel("Server type", detail: serverDescription(group, protocolName: selected))
                        Spacer(minLength: 16)
                        ChoiceMenu("Server type", value: group == "double_vpn" ? "Double VPN" : group == "onion_over_vpn" ? "Onion over VPN" : "Standard", selection: Binding(get: { group }, set: { value in
                            model.perform(ServiceRequest("network_preferences", vpnGroup: value))
                        }), options: [
                            MenuChoice(title: "Standard", value: "standard"),
                            MenuChoice(title: "Double VPN", value: "double_vpn"),
                            MenuChoice(title: "Onion over VPN", value: "onion_over_vpn", enabled: selected != "nordlynx")
                        ]).accessibilityIdentifier("vpn-server-type")
                    }
                } else {
                    Text("Update the background service to select a server type.").font(.callout).foregroundStyle(StudioTheme.secondary)
                }
                Toggle(isOn: Binding(get: { preferences.postQuantum == true }, set: {
                    model.perform(ServiceRequest("network_preferences", postQuantum: $0))
                })) {
                    SettingsLabel("Post-quantum VPN", detail: "Available with NordLynx.")
                }.toggleStyle(.switch).disabled(selected != "nordlynx")
                    .accessibilityLabel("Post-quantum VPN").accessibilityHint("Available with NordLynx.")
                    .accessibilityIdentifier("post-quantum-vpn")
                if model.confirmedVPNConnected && model.status?.postQuantumActive == true {
                    Label("Post-quantum protection active", systemImage: "checkmark.shield.fill").font(.callout).foregroundStyle(StudioTheme.success)
                } else if preferences.postQuantum == true {
                    Label("Post-quantum protection not yet confirmed", systemImage: "clock").font(.callout).foregroundStyle(StudioTheme.secondary)
                }
            } else { Text("Update the background service to select a protocol.").font(.callout).foregroundStyle(StudioTheme.secondary) }
        } header: { Text("VPN Protocol") } footer: {
            Text("Changes reconnect an active VPN. Available servers depend on the country and protocol.")
        }
        .disabled(model.showsBusy || !model.serviceAvailable)
        .confirmationDialog("Switch to OpenVPN and turn off post-quantum VPN?", isPresented: Binding(get: { pendingProtocol != nil }, set: { if !$0 { pendingProtocol = nil } }), titleVisibility: .visible) {
            if let selected = pendingProtocol {
                Button("Switch and turn off post-quantum VPN") {
                    model.perform(ServiceRequest("network_preferences", vpnProtocol: selected, postQuantum: false)); pendingProtocol = nil
                }
            }
        } message: { Text("OpenVPN cannot use the NordLynx post-quantum option. This changes both settings together.") }
    }
    private func serverDescription(_ group: String, protocolName selected: String) -> String {
        switch group {
        case "double_vpn": "Route through two VPN servers."
        case "onion_over_vpn": "Uses OpenVPN. Select another type before switching to NordLynx."
        default: selected == "nordlynx" ? "Onion over VPN requires OpenVPN." : "Connect directly to a VPN server."
        }
    }
}

import SwiftUI
import NorthstarCore

/// These exceptions affect automatic VPN connections only; manual Connect still works.
struct TrustedNetworksView: View {
    @ObservedObject var model: AppModel
    @Binding var networkName: String
    @State private var pendingNetwork: TrustedNetwork?
    @State private var confirmingTrust = false

    var body: some View {
        Section {
            if let policy = model.status?.networkPolicy {
                currentNetwork(policy)
                if !policy.trustedNetworks.isEmpty {
                    ForEach(policy.trustedNetworks) { network in
                        HStack(spacing: 12) {
                            VStack(alignment: .leading, spacing: 3) {
                                Text(network.label).font(.body)
                                if network.id == policy.currentNetwork?.id {
                                    Text("Current network").font(.callout).foregroundStyle(muted)
                                }
                            }
                            Spacer()
                            Button("Remove") {
                                model.perform(ServiceRequest("trust_network", id: network.id, trusted: false))
                            }
                            .accessibilityLabel("Remove \(network.label) from trusted networks")
                            .revealOnKeyboardFocus()
                        }
                    }
                }
            } else {
                Text("Update the background service in Settings > General to set trusted networks.")
                    .font(.callout).foregroundStyle(muted)
            }
        } header: { Text("Trusted Networks") } footer: {
            Text("Skip automatic VPN connections on these networks. Manual connections and Meshnet still work. Router recognition can be imitated, so only trust networks where you accept direct internet access. Keep blocked remains active.")
        }
        .disabled(model.showsBusy || !model.serviceAvailable || model.status?.loggedIn != true)
        .confirmationDialog("Skip automatic VPN connections on this network?", isPresented: $confirmingTrust) {
            Button("Trust this network") {
                guard let network = pendingNetwork,
                      network.id == model.status?.networkPolicy?.currentNetwork?.id else {
                    model.error = "The network changed. Choose the current network again."
                    pendingNetwork = nil
                    return
                }
                model.perform(ServiceRequest("trust_network", id: network.id, label: cleanedName, trusted: true))
                networkName = ""
                pendingNetwork = nil
            }
            Button("Cancel", role: .cancel) { pendingNetwork = nil }
        } message: {
            Text("Ordinary internet traffic may use this network directly. Northstar will recognise the router without reading the Wi-Fi name. This is a convenience setting, not proof that the network is safe. Your current VPN connection will stay connected.")
        }
    }

    @ViewBuilder
    private func currentNetwork(_ policy: NetworkPolicyStatus) -> some View {
        if let current = policy.currentNetwork {
            if policy.trusted {
                Label("Current network is trusted", systemImage: "checkmark.circle")
                    .font(.body)
                    .accessibilityIdentifier("current-network-trusted")
            } else {
                HStack(spacing: 12) {
                    TextField("Network name, such as Home", text: $networkName)
                        .textFieldStyle(.roundedBorder)
                        .accessibilityLabel("Name for the current network")
                        .accessibilityIdentifier("trusted-network-name")
                    Button("Add current network") {
                        pendingNetwork = current
                        confirmingTrust = true
                    }
                    .disabled(!validName)
                    .accessibilityIdentifier("trust-current-network")
                }
            }
        } else {
            Text("The current network cannot be recognised, so no auto-connect exception applies. A router must be reachable before you can add it.")
                .font(.callout).foregroundStyle(muted)
                .fixedSize(horizontal: false, vertical: true)
                .accessibilityIdentifier("current-network-unknown")
        }
    }

    private var cleanedName: String { networkName.trimmingCharacters(in: .whitespacesAndNewlines) }
    private var validName: Bool {
        !cleanedName.isEmpty && cleanedName.count <= 60 &&
            !cleanedName.unicodeScalars.contains(where: { CharacterSet.controlCharacters.contains($0) })
    }
}

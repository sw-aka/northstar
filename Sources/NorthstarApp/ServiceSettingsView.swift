import SwiftUI
import NorthstarCore

/// The background service in Settings. Account shows only its first installation.
struct ServiceSettingsView: View {
    @ObservedObject var model: AppModel
    private var serviceState: (title: String, icon: String) {
        if model.statusPending {
            return model.updatingStatus
                ? ("Checking status", "clock")
                : ("Not responding", "exclamationmark.circle")
        }
        return model.serviceAvailable
            ? ("Running", "checkmark.circle.fill")
            : ("Unavailable", "exclamationmark.circle")
    }
    var body: some View {
        Section {
            LabeledContent {
                Label(serviceState.title, systemImage: serviceState.icon)
                    .foregroundStyle(model.serviceAvailable && !model.statusPending ? StudioTheme.success : StudioTheme.secondary)
            } label: { Text("Status") }
            if let version = model.status?.version { LabeledContent("Version", value: version) }
            if !model.serviceAvailable || model.serviceNeedsUpdate {
                Button(!model.serviceAvailable ? "Install Background Service…" : "Update Background Service…") { model.installService() }
                    .primaryAction().disabled(model.showsBusy)
            } else {
                LabeledContent("Troubleshooting") { ReinstallServiceButton(model: model) }
            }
        } header: { Text("Background Service") } footer: {
            Text("Runs the VPN, Meshnet and kill switch for the app and command line. macOS asks for an administrator password to install it.")
        }
    }
}

/// Also shown beside errors that a reinstallation can solve.
struct ReinstallServiceButton: View {
    @ObservedObject var model: AppModel
    var body: some View {
        Button("Reinstall Service…") { model.installService() }
            .fixedSize().disabled(model.showsBusy)
            .accessibilityIdentifier("reinstall-service")
    }
}

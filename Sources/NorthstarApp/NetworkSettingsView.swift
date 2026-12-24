import AppKit
import SwiftUI
import NorthstarCore

struct NetworkSettingsView: View {
    @ObservedObject var model: AppModel
    @Binding var dnsText: String
    @Binding var savedDNS: String
    @State private var confirmingStrict = false
    var body: some View {
        Group {
            if let preferences = model.status?.networkPreferences {
                Section {
                    HStack(alignment: .center) {
                        Text("Kill switch")
                        Spacer(minLength: 16)
                        ChoiceMenu("Kill switch", value: preferences.killSwitch == "strict" ? "Keep blocked" : preferences.killSwitch == "auto" ? "During VPN use" : "Off", selection: Binding(get: { preferences.killSwitch }, set: { mode in
                            if mode == "strict" { confirmingStrict = true }
                            else { model.perform(ServiceRequest("network_preferences", killSwitch: mode)) }
                        }), options: [
                            MenuChoice(title: "Off", value: "off"),
                            MenuChoice(title: "During VPN use", value: "auto"),
                            MenuChoice(title: "Keep blocked", value: "strict")
                        ]).accessibilityIdentifier("kill-switch-mode")
                        .confirmationDialog("Keep internet access blocked outside the VPN?", isPresented: $confirmingStrict) {
                            Button("Enable Keep blocked") { model.perform(ServiceRequest("network_preferences", killSwitch: "strict")) }
                        } message: {
                            Text("Protection begins when the background service starts. Blocking remains in effect after Disconnect, Pause and Quit. Open Northstar and turn the kill switch off to restore normal internet access. Connection traffic and allowed local traffic are exceptions.")
                        }
                    }
                    ProtectionStatusView(model: model)
                    if let error = model.status?.firewall?.error {
                        HStack(alignment: .top, spacing: 8) {
                            Image(systemName: "exclamationmark.triangle.fill")
                                .font(.callout).foregroundStyle(Color.red).padding(.top, 2)
                                .accessibilityHidden(true)
                            SelectableValue(error, font: .preferredFont(forTextStyle: .callout),
                                            color: .systemRed, maximumLines: 0)
                        }.accessibilityElement(children: .combine)
                        if ServiceStatus.asksForReinstall(error) { ReinstallServiceButton(model: model) }
                    }
                    Toggle(isOn: Binding(get: { preferences.allowLan }, set: {
                        model.perform(ServiceRequest("network_preferences", allowLan: $0))
                    })) {
                        SettingsLabel("Allow local network access", detail: "Access printers, file servers and local DNS while protected.")
                    }.toggleStyle(.switch).accessibilityLabel("Allow local network access")
                        .accessibilityHint("Access printers, file servers and local DNS while protected.")
                        .accessibilityIdentifier("allow-local-network")
                } header: { Text("Network Protection") } footer: {
                    Text(killSwitchDescription(preferences.killSwitch) + " Meshnet remains available when local access is blocked.")
                }
                Section {
                    let entries = DNSServerEntries(dnsText)
                    TextField("DNS servers", text: $dnsText, prompt: Text("Automatic"))
                        .textFieldStyle(.roundedBorder).accessibilityIdentifier("custom-dns-servers")
                        .accessibilityHint(entries.problem ?? "Up to three IP addresses, separated by commas or spaces.")
                    if let problem = entries.problem {
                        HStack(alignment: .top, spacing: 8) {
                            Image(systemName: "exclamationmark.triangle.fill")
                                .font(.callout).foregroundStyle(Color.red).padding(.top, 2)
                                .accessibilityHidden(true)
                            Text(problem)
                                .font(.callout).foregroundStyle(Color.red).fixedSize(horizontal: false, vertical: true)
                        }.accessibilityElement(children: .combine).accessibilityIdentifier("custom-dns-error")
                            .onAppear { announce(problem) }
                            .onChange(of: problem) { _, problem in announce(problem) }
                    }
                    HStack {
                        Spacer()
                        Button("Revert") { dnsText = savedDNS }.disabled(dnsText == savedDNS)
                        Button("Save") {
                            model.perform(ServiceRequest("network_preferences", dnsServers: entries.servers))
                        }.disabled(dnsText == savedDNS || entries.problem != nil).accessibilityIdentifier("save-dns-servers")
                    }
                } header: { Text("DNS") } footer: {
                    Text("Separate addresses with commas or spaces. Leave empty to use VPN defaults.")
                }
            } else {
                Text("Update the background service in Settings > General to configure network protection.").font(.callout).foregroundStyle(muted)
            }
        }.disabled(model.showsBusy || !model.serviceAvailable)
    }
    private func announce(_ message: String) {
        NSAccessibility.post(element: NSApp as Any, notification: .announcementRequested,
                             userInfo: [.announcement: message, .priority: NSAccessibilityPriorityLevel.high.rawValue])
    }
    private func killSwitchDescription(_ mode: String) -> String {
        switch mode {
        case "auto": "Blocks direct internet traffic while the VPN or a Meshnet exit connection is connecting, connected or reconnecting. Disconnect or Quit restores normal access. Pausing the VPN also releases blocking."
        case "strict": "Keeps direct internet blocked after Disconnect, Pause and Quit. Protection begins when the background service starts. Turn this setting off to restore normal access."
        default: "Direct internet traffic is allowed when the VPN is disconnected."
        }
    }
}

struct ProtectionStatusView: View {
    @ObservedObject var model: AppModel
    var body: some View {
        if model.updatingStatus {
            Label("Updating protection…", systemImage: "shield").font(.callout).foregroundStyle(StudioTheme.secondary)
        } else if model.statusPending {
            Label("Protection status unavailable", systemImage: "questionmark.circle").font(.callout).foregroundStyle(StudioTheme.warning)
        } else if let firewall = model.status?.firewall {
            Label {
                Text(label(firewall)).foregroundStyle(.primary)
            } icon: {
                Image(systemName: firewall.error != nil ? "exclamationmark.triangle" : firewall.active ? "lock.shield.fill" : "shield")
                    .foregroundStyle(firewall.error != nil ? Color.red : firewall.active ? StudioTheme.success : muted)
            }
                .font(.callout)
                .accessibilityIdentifier("firewall-status")
        }
    }
    private func label(_ firewall: FirewallStatus) -> String {
        if firewall.error != nil { return "Kill switch needs attention" }
        if firewall.mode == "off" { return "Kill switch off" }
        if firewall.active { return model.confirmedVPNConnected || model.confirmedMeshRouting ? "Kill switch active" : "Direct internet blocked" }
        return "Kill switch inactive"
    }
}

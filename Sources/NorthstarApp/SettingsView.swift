import SwiftUI
import NorthstarCore

struct SettingsView: View {
    @ObservedObject var model: AppModel
    // Keep drafts above the category switch so browsing settings never loses edits.
    @State private var dnsText = ""
    @State private var savedDNS = ""
    @State private var networkName = ""

    var body: some View {
        VStack(spacing: 0) {
            PageHeader("Settings", subtitle: "Startup, connection and privacy.").formPageHeader()
            Picker("Settings category", selection: $model.settingsCategory) {
                ForEach(SettingsCategory.allCases) { category in
                    Text(category.rawValue).tag(category)
                }
            }
            .studioSegmented().labelsHidden()
            .frame(maxWidth: 360, alignment: .leading)
            .frame(maxWidth: formContentWidth, alignment: .leading)
            .padding(.horizontal, 20).padding(.top, 8).padding(.bottom, 8)
            .accessibilityIdentifier("settings-category")

            Form {
                switch model.settingsCategory {
                case .general:
                    general
                case .connection:
                    quickConnect
                    ProtocolSettingsView(model: model)
                case .privacy:
                    NetworkSettingsView(model: model, dnsText: $dnsText, savedDNS: $savedDNS)
                    TrustedNetworksView(model: model, networkName: $networkName)
                }
            }
            .settingsForm().buttonStyle(.bordered)
        }
        .frame(maxWidth: .infinity, maxHeight: .infinity, alignment: .top)
        .onAppear { syncDNS() }
        .onChange(of: model.status?.networkPreferences?.dnsServers) { _, _ in syncDNS() }
    }

    private var general: some View {
        Group {
            Section {
                Toggle(isOn: Binding(get: { model.startAtLogin }, set: { model.setStartAtLogin($0) })) {
                    SettingsLabel("Start at login", detail: "Open in the menu bar, with the window closed.")
                }
                .accessibilityLabel("Start at login").accessibilityHint("Open in the menu bar, with the window closed.")
                .accessibilityIdentifier("start-at-login").disabled(model.loginStartupBusy || model.stopping)
                if model.loginApprovalNeeded {
                    LabeledContent {
                        Button("Open Login Items…") { model.openLoginSettings() }
                    } label: {
                        SettingsLabel("Approval needed", detail: "Allow Northstar in macOS Login Items.")
                    }
                }
            } header: { Text("Launch") }

            Section {
                Toggle("Connect VPN", isOn: Binding(get: { model.status?.preferences?.autoConnectVpn == true }, set: {
                    model.perform(ServiceRequest("preferences", autoConnectVpn: $0))
                })).disabled(model.showsBusy || model.status?.loggedIn != true)
                HStack(alignment: .center) {
                    Text("Auto-connect location")
                    Spacer(minLength: 16)
                    ChoiceMenu("Auto-connect location", value: model.status?.preferences?.autoConnectLocation?.label ?? "Last selected country", selection: Binding(get: {
                        model.status?.preferences?.autoConnectLocation?.selectionID ?? "last_country"
                    }, set: { model.setAutoConnectLocation($0) }), options: locationChoices(lastCountryFirst: true, current: model.status?.preferences?.autoConnectLocation), separatorAfter: 2)
                    .accessibilityIdentifier("auto-connect-location")
                    .disabled(model.showsBusy || model.status?.loggedIn != true || model.status?.preferences?.autoConnectLocation == nil)
                }
                Toggle("Enable Meshnet", isOn: Binding(get: { model.status?.preferences?.autoConnectMeshnet == true }, set: {
                    model.perform(ServiceRequest("preferences", autoConnectMeshnet: $0))
                })).disabled(model.showsBusy || model.status?.loggedIn != true)
                if model.serviceNeedsUpdate { Button("Update Background Service…") { model.page = .account } }
            } header: { Text("When Northstar Starts") } footer: {
                VStack(alignment: .leading, spacing: 6) {
                    Text("The location applies at startup, or when you enable auto-connect while VPN is off. Connecting elsewhere doesn’t change it.")
                    Text("VPN and Meshnet reconnect after internet loss or wake while enabled. A manual disconnect stays off until you reconnect or restart Northstar.")
                }
            }

            Section {
                Toggle(isOn: Binding(get: { model.notificationsEnabled }, set: { model.setNotificationsEnabled($0) })) {
                    SettingsLabel("Connection notifications", detail: "When VPN or Meshnet connects or disconnects, a device sends files, an update is available, or something fails.")
                }
                .disabled(model.notificationPermissionPending)
                .accessibilityLabel("Connection notifications").accessibilityHint("When VPN or Meshnet connects or disconnects, a device sends files, an update is available, or something fails.")
                .accessibilityIdentifier("connection-notifications")
            } header: { Text("Notifications") } footer: {
                Text("macOS asks for notification permission when you enable this setting.")
            }

            UpdateSettings(updates: model.updates)
        }
    }

    private var quickConnect: some View {
        Section {
            HStack(alignment: .center) {
                Text("Location")
                Spacer(minLength: 16)
                ChoiceMenu("Quick connect location", value: model.status?.preferences?.quickConnectLocation?.label ?? "Recommended server", selection: Binding(get: {
                    model.status?.preferences?.quickConnectLocation?.selectionID ?? "recommended"
                }, set: { selection in
                    let location: AutoConnectLocation = selection == "recommended" ? .recommended : selection == "last_country" ? .lastCountry : .country(selection)
                    model.perform(ServiceRequest("preferences", quickConnectLocation: location))
                }), options: locationChoices(lastCountryFirst: false, current: model.status?.preferences?.quickConnectLocation), separatorAfter: 2)
                .accessibilityIdentifier("quick-connect-location")
                .disabled(model.showsBusy || !model.serviceAvailable || model.status?.loggedIn != true || model.status?.preferences?.quickConnectLocation == nil)
            }
        } header: { Text("Quick Connect") } footer: {
            Text("Used by Quick connect. Connections made from Locations use the country, city or server selected there.")
        }
    }

    private func locationChoices(lastCountryFirst: Bool, current: AutoConnectLocation?) -> [MenuChoice<String>] {
        let last = MenuChoice(title: "Last selected country", value: "last_country")
        let recommended = MenuChoice(title: "Recommended server", value: "recommended")
        var choices = lastCountryFirst ? [last, recommended] : [recommended, last]
        if let current, current.mode == "country", let code = current.code,
           !model.countries.contains(where: { $0.code == code }) {
            choices.append(MenuChoice(title: current.label, value: code))
        }
        choices += model.countries.map { MenuChoice(title: "\($0.flag)  \($0.name)", value: $0.code) }
        return choices
    }

    private func syncDNS() {
        let servers = model.status?.networkPreferences?.dnsServers
        let value = servers?.joined(separator: ", ") ?? ""
        let edited = DNSServerEntries(dnsText)
        if dnsText == savedDNS || (edited.problem == nil && edited.servers == servers) { dnsText = value }
        savedDNS = value
    }
}

enum SettingsCategory: String, CaseIterable, Identifiable {
    case general = "General", connection = "Connection", privacy = "Privacy"
    var id: Self { self }
}

/// A single form row, with its explanation attached to the control it describes.
struct SettingsLabel: View {
    let title: String
    let detail: String
    init(_ title: String, detail: String) { self.title = title; self.detail = detail }
    var body: some View {
        VStack(alignment: .leading, spacing: 3) {
            Text(title)
            Text(detail).font(.callout).foregroundStyle(StudioTheme.secondary)
                .fixedSize(horizontal: false, vertical: true)
        }.padding(.vertical, 3)
    }
}

import SwiftUI
import AppKit
import NorthstarCore

struct ContentView: View {
    @ObservedObject var model: AppModel
    @FocusState private var focusedPage: AppPage?

    var body: some View {
        NavigationSplitView(columnVisibility: $model.sidebarVisibility) {
            VStack(alignment: .leading, spacing: 20) {
                HStack(spacing: 10) {
                    NorthstarMark().fill(StudioTheme.accent).frame(width: 24, height: 24)
                    Text("Northstar").font(.system(size: 18, weight: .semibold)).lineLimit(1)
                }.padding(.horizontal, 20).padding(.top, 24).accessibilityElement(children: .combine)
                ScrollView {
                    VStack(alignment: .leading, spacing: 10) {
                        ForEach([AppPage.vpn, .locations, .meshnet, .files], id: \.self) { page in
                            navigationRow(page)
                        }
                        Divider().padding(.horizontal, 12).padding(.vertical, 14)
                        navigationRow(.settings)
                    }.padding(.horizontal, 11)
                }.frame(minHeight: 0, maxHeight: .infinity)
                VStack(alignment: .leading, spacing: 12) {
                    if (model.statusPending && !model.updatingStatus) || !model.serviceAvailable {
                        Label(model.statusPending ? "Waiting for service" : "Setup needed", systemImage: "exclamationmark.circle")
                            .font(.caption).foregroundStyle(StudioTheme.secondary)
                    }
                    if model.status?.firewall?.mode == "strict" {
                        Text("Internet stays blocked after Quit.").font(.caption).foregroundStyle(StudioTheme.secondary)
                    }
                    Button { model.page = .account } label: {
                        HStack(spacing: 10) {
                            Image(systemName: "person.crop.circle.fill").font(.system(size: 29, weight: .light)).foregroundStyle(StudioTheme.accent.opacity(0.65))
                            VStack(alignment: .leading, spacing: 3) {
                                Text("Nord Account").font(.callout).lineLimit(1)
                                Text(model.statusPending ? "Checking status" : model.authenticationRequired ? "Sign in again" : model.status?.loggedIn == true ? "Signed in" : "Sign in")
                                    .font(.caption2).foregroundStyle(StudioTheme.secondary).lineLimit(1)
                            }
                            Spacer(minLength: 0)
                        }.padding(.vertical, 6).contentShape(Rectangle())
                    }.buttonStyle(.plain).accessibilityIdentifier("sidebar-account")
                        .accessibilityAddTraits(model.page == .account ? [.isSelected] : [])
                        .accessibilityValue(model.page == .account ? "Selected" : "")
                        .keyboardShortcut(AppPage.account.shortcut, modifiers: [.command])
                }.padding(.horizontal, 20).padding(.bottom, 20)
            }
            .frame(minWidth: 184, maxWidth: .infinity, minHeight: 0, maxHeight: .infinity, alignment: .topLeading)
            .background(StudioTheme.sidebar.opacity(0.85), in: RoundedRectangle(cornerRadius: 19))
            .padding(.horizontal, 10).padding(.bottom, 10)
            .navigationSplitViewColumnWidth(min: 204, ideal: 204, max: 240)
            .toolbar(removing: .sidebarToggle)
        } detail: {
            VStack(spacing: 0) {
                if model.statusPending && !model.updatingStatus {
                    statusBanner("Waiting for the background service. Connection and protection status are unavailable.", systemImage: "clock")
                }
                if model.authenticationRequired {
                    HStack(spacing: 12) {
                        Image(systemName: "person.crop.circle.badge.exclamationmark")
                        Text("Your Nord sign-in has expired or been revoked.")
                            .fixedSize(horizontal: false, vertical: true)
                        Spacer(minLength: 0)
                        if model.page != .account {
                            Button("Sign In Again…") { model.page = .account }
                                .buttonStyle(.bordered).accessibilityIdentifier("reauthenticate")
                        }
                    }.font(.callout).padding().background(Color.orange.opacity(0.1))
                }
                if let error = model.visibleError { statusBanner(error, systemImage: "exclamationmark.triangle", dismiss: true) }
                Group {
                    switch model.page {
                    case .vpn: OverviewView(model: model)
                    case .locations: LocationsView(model: model)
                    case .meshnet: MeshnetView(model: model)
                    case .files: FilesView(model: model, transfers: model.transfers)
                    case .account: AccountView(model: model)
                    case .settings: SettingsView(model: model)
                    }
                }.frame(maxWidth: .infinity, minHeight: 0, maxHeight: .infinity)
            }
            .frame(maxWidth: .infinity, minHeight: 0, maxHeight: .infinity, alignment: .topLeading)
            .background(StudioTheme.background)
            .navigationTitle(model.page == .vpn ? "" : model.page.rawValue)
            .toolbarBackground(.visible, for: .windowToolbar)
            .toolbar {
                if #available(macOS 26, *) {
                    ToolbarItem(placement: .status) { activityIndicator }
                        .sharedBackgroundVisibility(.hidden)
                } else {
                    ToolbarItem(placement: .status) { activityIndicator }
                }
            }
        }
        .navigationSplitViewStyle(.balanced)
        .toolbar {
            if #available(macOS 26, *) {
                ToolbarItem(placement: .navigation) {
                    sidebarToggle.glassEffect(.regular.interactive(), in: Circle())
                }.sharedBackgroundVisibility(.hidden)
            } else {
                ToolbarItem(placement: .navigation) { sidebarToggle }
            }
        }
        .background(StudioTheme.background)
        .foregroundStyle(StudioTheme.text).tint(StudioTheme.accent)
        .controlSize(.regular).disabled(model.stopping)
    }

    private var sidebarToggle: some View {
        Button {
            model.sidebarVisibility = model.sidebarVisibility == .detailOnly ? .all : .detailOnly
        } label: {
            Image(systemName: "sidebar.left")
                .font(.system(size: 16))
                .frame(width: 20, height: 20)
                .frame(width: 32, height: 32)
                .contentShape(Rectangle())
        }
        .buttonStyle(.plain).fixedSize()
        .help(model.sidebarVisibility == .detailOnly ? "Show sidebar" : "Hide sidebar")
        .accessibilityLabel("Toggle sidebar")
        .accessibilityValue(model.sidebarVisibility == .detailOnly ? "Hidden" : "Shown")
        .accessibilityIdentifier("toggle-sidebar")
        .keyboardShortcut("s", modifiers: [.command, .control])
    }

    private var activityIndicator: some View {
        ZStack {
            if model.updatingStatus { ProgressView().controlSize(.small).accessibilityLabel("Working") }
        }.frame(width: 20, height: 20)
    }

    private func navigationRow(_ page: AppPage) -> some View {
        Button { model.page = page } label: {
            HStack(spacing: 12) {
                Image(systemName: page.symbol).font(.system(size: 17)).frame(width: 20)
                Text(page.rawValue).font(.system(size: 13, weight: model.page == page ? .medium : .regular)).lineLimit(1)
                Spacer(minLength: 0)
            }
            .foregroundStyle(model.page == page ? StudioTheme.text : StudioTheme.secondary)
            .padding(.horizontal, 12).frame(height: 40)
            .background(model.page == page ? StudioTheme.surface : Color.clear, in: RoundedRectangle(cornerRadius: 12))
            .contentShape(RoundedRectangle(cornerRadius: 12))
        }.buttonStyle(.plain)
            .focused($focusedPage, equals: page)
            .overlay {
                if focusedPage == page {
                    RoundedRectangle(cornerRadius: 12).stroke(StudioTheme.accent, lineWidth: 2)
                }
            }
            .accessibilityAddTraits(model.page == page ? [.isSelected] : [])
            .accessibilityValue(model.page == page ? "Selected" : "")
            .accessibilityIdentifier("navigation-\(page)")
            .keyboardShortcut(page.shortcut, modifiers: [.command])

    }

    private func statusBanner(_ text: String, systemImage: String, dismiss: Bool = false) -> some View {
        HStack(alignment: .top) {
            Label(text, systemImage: systemImage).fixedSize(horizontal: false, vertical: true)
            Spacer(minLength: 8)
            if dismiss {
                Button { model.dismissError() } label: { Image(systemName: "xmark") }
                    .buttonStyle(.borderless).help("Dismiss message").accessibilityLabel("Dismiss message")
            }
        }.font(.callout).padding().background(Color.orange.opacity(0.1))
    }
}

struct AccountView: View {
    @ObservedObject var model: AppModel
    @State private var token = ""
    @State private var confirmingLogout = false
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
        Form {
            Section {
                HStack(spacing: 16) {
                    Image(systemName: model.status?.loggedIn == true ? "person.crop.circle.badge.checkmark" : "person.crop.circle")
                        .font(.system(size: 40, weight: .light)).foregroundStyle(.tint)
                        .accessibilityHidden(true)
                    VStack(alignment: .leading, spacing: 4) {
                        Text("Nord Account").font(.title2).fontWeight(.semibold)
                        Text(model.authenticationRequired ? "Sign in again to resume VPN and Meshnet." : model.status?.loggedIn == true ? "You’re signed in to Northstar." : "Sign in to connect your VPN and devices.")
                            .foregroundStyle(.secondary)
                    }
                }.padding(.vertical, 12)
                if model.status?.loggedIn == true {
                    LabeledContent("Account") {
                        Button("Sign Out…", role: .destructive) { confirmingLogout = true }
                            .disabled(model.busy)
                            .confirmationDialog("Sign out and unlink this Mac?", isPresented: $confirmingLogout) {
                                Button("Sign out and unlink", role: .destructive) { model.perform(ServiceRequest("logout")) }
                            } message: { Text("VPN and Meshnet will disconnect. Signing in again creates a new Meshnet identity for this Mac.") }
                    }
                    DisclosureGroup("Replace access token") { tokenEntry }
                } else {
                    if model.authenticationRequired {
                        Text("Your settings and this Mac’s Meshnet identity are saved. Use a new token from the same Nord account; your enabled connections will resume automatically.")
                            .font(.callout).foregroundStyle(.secondary)
                        tokenEntry
                    }
                    if model.status?.firewall?.active == true {
                        VStack(alignment: .leading, spacing: 8) {
                            Text("Turn off the kill switch to allow browser sign-in.").foregroundStyle(.secondary)
                            Button("Turn Off Kill Switch for Sign-In") { model.perform(ServiceRequest("network_preferences", killSwitch: "off")) }.disabled(model.busy)
                        }
                    }
                    HStack {
                        Button("Sign In with Nord Account…") { model.beginBrowserSignIn() }
                            .primaryAction().controlSize(.large)
                            .disabled(model.busy || !model.serviceAvailable || model.statusPending || model.status?.firewall?.active == true)
                            .accessibilityIdentifier("browser-sign-in")
                        if model.browserSigningIn {
                            ProgressView().controlSize(.small)
                            Button("Cancel") { model.cancelBrowserSignIn() }
                        }
                    }.padding(.vertical, 6)
                    if !model.authenticationRequired {
                        DisclosureGroup("Use an access token") { tokenEntry }
                    }
                }
            } footer: {
                Text(model.status?.loggedIn == true ? "Northstar has its own Meshnet device identity." : "Sign-in opens your browser. Your password stays with Nord.")
            }
            Section {
                LabeledContent {
                    Label(serviceState.title, systemImage: serviceState.icon)
                        .foregroundStyle(model.serviceAvailable && !model.statusPending ? Color.green : .secondary)
                } label: { Text("Background service") }
                if !model.serviceAvailable || model.serviceNeedsUpdate {
                    Button(!model.serviceAvailable ? "Install Background Service…" : "Update Background Service…") { model.installService() }
                        .primaryAction().disabled(model.busy)
                } else {
                    DisclosureGroup("Service details") {
                        LabeledContent("Version", value: model.status?.version ?? "Unknown")
                        LabeledContent("Troubleshooting") {
                            Button("Reinstall Service…") { model.installService() }
                                .disabled(model.busy)
                        }
                    }
                }
            } header: { Text("Service") } footer: {
                Text(model.serviceAvailable ? "The app and command line share one background service." : "macOS will ask for administrator permission to install the networking service.")
            }
            Section {
                LabeledContent("Close window", value: "Keep connections running in the menu bar")
                LabeledContent("Quit Northstar (⌘Q)", value: "Stop the app and all networking services")
            } header: { Text("App Behavior") }
        }.settingsForm().buttonStyle(.bordered)
    }
    private var tokenEntry: some View {
        VStack(alignment: .leading, spacing: 12) {
            Text("Generate a token in your Nord account. It is stored privately by the background service.")
                .font(.callout).foregroundStyle(.secondary)
            Link("Open Nord Account", destination: URL(string: "https://my.nordaccount.com/dashboard/nordvpn/")!)
            SecureField("Access token", text: $token).textFieldStyle(.roundedBorder).onSubmit(signIn)
                .accessibilityIdentifier("account-access-token")
            Button(model.authenticationRequired || model.status?.loggedIn == true ? "Update Access Token" : "Sign In with Access Token", action: signIn)
                .disabled(model.busy || token.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty || !model.serviceAvailable)
                .accessibilityIdentifier("save-access-token")
        }.padding(.vertical, 8)
    }
    private func signIn() {
        let value = token.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !value.isEmpty, !model.busy, !model.stopping, model.serviceAvailable else { return }
        model.perform(ServiceRequest("login", token: value)); token = ""
    }
}

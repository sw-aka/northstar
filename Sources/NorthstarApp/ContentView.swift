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
                    UpdateReminder(updates: model.updates)
                    if (model.statusPending && !model.updatingStatus) || (!model.serviceAvailable && !model.starting) {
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
                                Text(model.starting ? "Starting…" : model.statusPending ? "Checking status" : model.authenticationRequired ? "Sign in again" : model.status?.loggedIn == true ? "Signed in" : "Sign in")
                                    .font(.caption2).foregroundStyle(StudioTheme.secondary).lineLimit(1)
                            }
                            Spacer(minLength: 0)
                        }.padding(.vertical, 6).contentShape(Rectangle())
                    }.buttonStyle(.plain).accessibilityIdentifier("sidebar-account")
                        .accessibilityAddTraits(model.page == .account ? [.isSelected] : [])
                        .accessibilityValue(model.page == .account ? "Selected" : "")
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
                ZStack {
                    if model.starting {
                        startingView
                    } else {
                        switch model.page {
                        case .vpn: OverviewView(model: model)
                        case .locations: LocationsView(model: model)
                        case .meshnet: MeshnetView(model: model)
                        case .files: FilesView(model: model, transfers: model.transfers)
                        case .account: AccountView(model: model)
                        case .settings: SettingsView(model: model)
                        }
                    }
                }.frame(maxWidth: .infinity, minHeight: 0, maxHeight: .infinity)
                    .animation(.easeOut(duration: 0.25), value: model.starting)
            }
            .frame(maxWidth: .infinity, minHeight: 0, maxHeight: .infinity, alignment: .topLeading)
            .background(StudioTheme.background)
            .navigationTitle("")
            .toolbarBackground(StudioTheme.background, for: .windowToolbar)
            // Only Overview scrolls under the toolbar. Elsewhere a page header sits below it.
            .toolbarBackground(model.page == .vpn ? .visible : .hidden, for: .windowToolbar)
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
        .modifier(UpdateSheetPresenter(model: model, updates: model.updates))
    }

    private var startingView: some View {
        VStack(spacing: 18) {
            NorthstarMark().fill(StudioTheme.accent).frame(width: 44, height: 44).accessibilityHidden(true)
            HStack(spacing: 10) {
                ProgressView().controlSize(.small).accessibilityHidden(true)
                Text("Starting Northstar…").foregroundStyle(StudioTheme.secondary)
            }
        }.frame(maxWidth: .infinity, maxHeight: .infinity)
            .accessibilityElement(children: .combine).accessibilityIdentifier("starting")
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
            .background(model.page == page ? StudioTheme.selection : Color.clear, in: RoundedRectangle(cornerRadius: 12))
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
        VStack(spacing: 0) {
            PageHeader("Account", subtitle: needsSetup ? "Two steps to get Northstar ready." : "Your Nord sign-in and the background service.").formPageHeader()
            page
        }
    }
    /// Nothing works before the service is installed, so that comes first.
    private var needsSetup: Bool { !model.serviceAvailable && !model.starting && !model.statusPending }
    private var setupSteps: some View {
        Section {
            HStack(alignment: .center, spacing: 16) {
                SettingsLabel("1. Install the background service", detail: "It runs the VPN and Meshnet. macOS asks for an administrator password.")
                Spacer(minLength: 0)
                Button("Install Background Service…") { model.installService() }
                    .primaryAction().controlSize(.large).disabled(model.showsBusy)
                    .accessibilityIdentifier("install-service")
            }.padding(.vertical, 6)
            SettingsLabel("2. Sign in with your Nord account", detail: "Available when the service is installed.")
                .foregroundStyle(StudioTheme.secondary).padding(.vertical, 6)
        } header: { Text("Set Up Northstar") }
    }
    private var page: some View {
        Form {
            if needsSetup { setupSteps } else { account }
            Section {
                LabeledContent("Close window", value: "Keep connections running in the menu bar")
                LabeledContent("Quit Northstar (⌘Q)", value: "Stop the app and all networking services")
            } header: { Text("App Behavior") }
        }.settingsForm().buttonStyle(.bordered)
        .confirmationDialog("Set up Northstar’s Meshnet again?", isPresented: $model.confirmingMeshSetup, titleVisibility: .visible) {
            Button("Set Up Again") { model.setUpMeshAgain() }
            Button("Cancel", role: .cancel) { model.cancelMeshSetup() }
        } message: {
            Text("You’re signed in to Nord, but the Meshnet device Northstar used on this Mac isn’t in this account. Northstar can add a new one. Your VPN settings stay the same, but you need to set up Northstar’s Meshnet permissions and traffic routing again.\n\nThe official NordVPN app has its own Meshnet device, which this doesn’t change.\n\nIf you have more than one Nord account, cancel and sign in to the one you used before.")
        }
    }
    @ViewBuilder private var account: some View {
            Section {
                HStack(spacing: 16) {
                    Image(systemName: model.status?.loggedIn == true ? "person.crop.circle.badge.checkmark" : "person.crop.circle")
                        .font(.system(size: 40, weight: .light)).foregroundStyle(.tint)
                        .accessibilityHidden(true)
                    VStack(alignment: .leading, spacing: 4) {
                        Text("Nord Account").font(.title2).fontWeight(.semibold)
                        Text(model.authenticationRequired ? "Sign in again to resume VPN and Meshnet." : model.status?.loggedIn == true ? "You’re signed in to Northstar." : "Sign in to connect your VPN and devices.")
                            .foregroundStyle(StudioTheme.secondary)
                    }
                }.padding(.vertical, 12)
                if model.status?.loggedIn == true {
                    LabeledContent("Account") {
                        Button("Sign Out…", role: .destructive) { confirmingLogout = true }
                            .disabled(model.showsBusy)
                            .confirmationDialog("Sign out and unlink this Mac?", isPresented: $confirmingLogout) {
                                Button("Sign out and unlink", role: .destructive) { model.perform(ServiceRequest("logout")) }
                            } message: { Text("VPN and Meshnet will disconnect. Signing in again creates a new Meshnet identity for this Mac.") }
                    }
                    DisclosureGroup("Replace access token") { tokenEntry }
                } else {
                    if model.authenticationRequired {
                        Text("Your settings and this Mac’s Meshnet identity are saved. Sign in to the same Nord account and your enabled connections will resume.")
                            .font(.callout).foregroundStyle(StudioTheme.secondary)
                    }
                    if model.status?.firewall?.active == true {
                        VStack(alignment: .leading, spacing: 8) {
                            Text("The kill switch is blocking your browser. Turn it off to create a token on Nord’s website.").foregroundStyle(StudioTheme.secondary)
                            Button("Turn Off Kill Switch for Sign-In") { model.perform(ServiceRequest("network_preferences", killSwitch: "off")) }.disabled(model.showsBusy)
                        }
                    }
                    tokenEntry
                }
            } footer: {
                Text(model.status?.loggedIn == true ? "Northstar has its own Meshnet device identity." : "You create the token on Nord’s website, so your password stays with Nord.")
            }
            Section {
                LabeledContent {
                    Label(serviceState.title, systemImage: serviceState.icon)
                        .foregroundStyle(model.serviceAvailable && !model.statusPending ? StudioTheme.success : StudioTheme.secondary)
                } label: { Text("Background service") }
                if !model.serviceAvailable || model.serviceNeedsUpdate {
                    Button(!model.serviceAvailable ? "Install Background Service…" : "Update Background Service…") { model.installService() }
                        .primaryAction().disabled(model.showsBusy)
                } else {
                    DisclosureGroup("Service details") {
                        LabeledContent("Version", value: model.status?.version ?? "Unknown")
                        LabeledContent("Troubleshooting") {
                            Button("Reinstall Service…") { model.installService() }
                                .disabled(model.showsBusy)
                        }
                    }
                }
            } header: { Text("Service") } footer: {
                Text(model.serviceAvailable ? "The app and command line share one background service." : "macOS will ask for administrator permission to install the networking service.")
            }
    }
    private var tokenEntry: some View {
        VStack(alignment: .leading, spacing: 12) {
            Text("Generate a token in your Nord account. It is stored privately by the background service.")
                .font(.callout).foregroundStyle(StudioTheme.secondary)
            Link("Open Nord Account", destination: URL(string: "https://my.nordaccount.com/dashboard/nordvpn/")!)
            SecureField("Access token", text: $token).textFieldStyle(.roundedBorder).onSubmit(signIn)
                .accessibilityIdentifier("account-access-token")
            Button(model.authenticationRequired || model.status?.loggedIn == true ? "Update Access Token" : "Sign In with Access Token", action: signIn)
                .primaryAction()
                .disabled(model.showsBusy || token.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty || !model.serviceAvailable)
                .accessibilityIdentifier("save-access-token")
        }.padding(.vertical, 8)
    }
    private func signIn() {
        let value = token.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !value.isEmpty, !model.busy, !model.stopping, model.serviceAvailable else { return }
        model.perform(ServiceRequest("login", token: value)); token = ""
    }
}

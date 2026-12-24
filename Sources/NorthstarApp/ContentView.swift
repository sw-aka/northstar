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
                banners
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
            .ignoresSafeArea(.container, edges: bannerInToolbar ? .top : [])
            .background(StudioTheme.background)
            .navigationTitle("")
            .toolbarBackground(StudioTheme.background, for: .windowToolbar)
            // Only Overview scrolls under the toolbar. Elsewhere a page header sits below it.
            .toolbarBackground(model.page == .vpn && !bannerInToolbar ? .visible : .hidden, for: .windowToolbar)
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
            if model.updatingStatus && !bannerInToolbar { ProgressView().controlSize(.small).accessibilityLabel("Working") }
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

    private var serviceNotResponding: Bool { model.statusPending && !model.updatingStatus }
    /// Messages share the toolbar's row with the sidebar button, except where the search field needs it.
    private var bannerInToolbar: Bool {
        model.page != .locations && (serviceNotResponding || model.authenticationRequired || model.visibleError != nil)
    }
    @ViewBuilder private var banners: some View {
        if serviceNotResponding {
            banner("Waiting for the background service. Connection and protection status are unavailable.", systemImage: "clock") {}
        }
        if model.authenticationRequired {
            banner("Your Nord sign-in has expired or been revoked.", systemImage: "person.crop.circle.badge.exclamationmark") {
                if model.page != .account {
                    Button("Sign In Again…") { model.page = .account }
                        .buttonStyle(.bordered).accessibilityIdentifier("reauthenticate")
                }
            }
        }
        if let error = model.visibleError {
            banner(error, systemImage: "exclamationmark.triangle") {
                if model.serviceAvailable && ServiceStatus.asksForReinstall(error) { ReinstallServiceButton(model: model).buttonStyle(.bordered) }
                Button { model.dismissError() } label: { Image(systemName: "xmark") }
                    .buttonStyle(.borderless).help("Dismiss message").accessibilityLabel("Dismiss message")
            }
        }
    }
    private func banner(_ text: String, systemImage: String, @ViewBuilder actions: () -> some View) -> some View {
        HStack(alignment: .firstTextBaseline) {
            Label {
                Text(text).fixedSize(horizontal: false, vertical: true)
            } icon: {
                // Replaces the toolbar's activity indicator, which has no room beside a message.
                if model.updatingStatus && bannerInToolbar {
                    ProgressView().controlSize(.mini).accessibilityLabel("Working")
                } else { Image(systemName: systemImage) }
            }
            Spacer(minLength: 8)
            actions()
        }
        .font(.callout).padding(.horizontal).padding(.vertical, 10)
        // Clears the sidebar button, and the window buttons while the sidebar is hidden.
        .padding(.leading, !bannerInToolbar ? 0 : model.sidebarVisibility == .detailOnly ? 124 : 36)
        .frame(minHeight: 52)
        // Without this, each message would also tint the rows above it.
        .background(Color.orange.opacity(0.1), ignoresSafeAreaEdges: [])
    }
}

struct AccountView: View {
    @ObservedObject var model: AppModel
    @State private var token = ""
    @State private var confirmingLogout = false
    var body: some View {
        VStack(spacing: 0) {
            PageHeader("Account", subtitle: needsSetup ? "Two steps to get Northstar ready." : "Your Nord sign-in.").formPageHeader()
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

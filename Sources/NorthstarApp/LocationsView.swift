import SwiftUI
import NorthstarCore

struct LocationsView: View {
    @ObservedObject var model: AppModel
    @State private var search = ""

    var body: some View {
        VStack(alignment: .leading, spacing: 20) {
            PageHeader("Locations", subtitle: "Connect to a country, or choose a city and server.") {
                if !model.countries.isEmpty {
                    Text("\(model.countries.count) countries")
                        .font(.callout).foregroundStyle(StudioTheme.secondary)
                }
            }
            CountryList(model: model, search: $search)
                .background(StudioTheme.surface, in: RoundedRectangle(cornerRadius: 20))
                .clipShape(RoundedRectangle(cornerRadius: 20))
        }
        .padding(.horizontal, 30).padding(.top, 20).padding(.bottom, 28)
        .frame(maxWidth: 1050)
        .frame(maxWidth: .infinity, maxHeight: .infinity, alignment: .top)
        .background(StudioTheme.background)
        .tint(StudioTheme.accent)
        .searchable(text: $search, placement: .toolbar, prompt: "Search countries and cities")
    }
}

struct CountryList: View {
    @ObservedObject var model: AppModel
    @Binding var search: String
    @State private var browsingCountry: ServerCountry?
    @FocusState private var focusedAction: CountryAction?

    private enum CountryAction: Hashable {
        case clear, retry, connect(String), details(String)

        var rowID: String {
            switch self {
            case .clear: "recent-header"
            case .retry: "country-empty"
            case .connect(let row), .details(let row): row
            }
        }
    }

    private var canUseLocations: Bool {
        !model.showsBusy && model.serviceAvailable && model.status?.loggedIn == true
    }
    private var actionColor: Color {
        canUseLocations ? StudioTheme.accent : Color(nsColor: .disabledControlTextColor)
    }

    private var filtered: [ServerCountry] {
        model.countries.filter {
            search.isEmpty || $0.name.localizedCaseInsensitiveContains(search) || $0.code.localizedCaseInsensitiveContains(search)
        }
    }

    private struct CityMatch: Identifiable {
        let country: ServerCountry
        let city: ServerCity
        var id: UInt64 { city.id }
    }
    /// Cities named like the search. One letter would match most of them.
    private var matchingCities: [CityMatch] {
        guard search.count > 1 else { return [] }
        return model.countries.flatMap { country in
            (country.cities ?? []).filter { $0.name.localizedCaseInsensitiveContains(search) }
                .map { CityMatch(country: country, city: $0) }
        }
    }

    var body: some View {
        ScrollViewReader { proxy in
            ScrollView {
                LazyVStack(alignment: .leading, spacing: 0) {
                    if search.isEmpty, let recent = model.status?.recentCountries, !recent.isEmpty {
                        HStack {
                            Text("Recent countries")
                            Spacer()
                            Button("Clear") { model.perform(ServiceRequest("clear_recents")) }
                                .buttonStyle(.borderless)
                                .foregroundStyle(actionColor)
                                .disabled(!canUseLocations)
                                .accessibilityLabel("Clear recent countries")
                                .accessibilityIdentifier("clear-recent-countries")
                                .focused($focusedAction, equals: .clear)
                        }
                        .font(.callout.weight(.semibold))
                        .padding(.vertical, 8)
                        .id("recent-header")
                        Divider()
                        ForEach(recent) { country in
                            countryRow(rowID: "recent-\(country.code)", code: country.code, name: country.name, flag: country.flag,
                                       details: model.countries.first { $0.code == country.code })
                                .accessibilityIdentifier("recent-country-\(country.code)")
                                .id("recent-\(country.code)")
                            Divider()
                        }
                    }
                    let cities = matchingCities
                    if !cities.isEmpty {
                        sectionTitle("Cities")
                        ForEach(cities) { match in
                            cityRow(match).id("city-\(match.id)")
                            Divider()
                        }
                    }
                    if search.isEmpty || !filtered.isEmpty || cities.isEmpty {
                        sectionTitle(search.isEmpty ? "All countries" : "Countries")
                    }
                    ForEach(filtered) { country in
                        countryRow(rowID: "all-\(country.code)", code: country.code, name: country.name, flag: country.flag, details: country)
                            .accessibilityIdentifier("country-\(country.code)")
                            .id("all-\(country.code)")
                        Divider()
                    }
                    if filtered.isEmpty && cities.isEmpty {
                        emptyState.id("country-empty")
                    }
                }
                .padding(.horizontal, 16)
                .padding(.vertical, 8)
            }
            .focusSection()
            .onChange(of: focusedAction) { _, action in
                if let action { proxy.scrollTo(action.rowID) }
            }
        }
        .foregroundStyle(StudioTheme.text)
        .sheet(item: $browsingCountry) { country in
            LocationBrowser(model: model, country: country)
        }
    }

    private var emptyState: some View {
        VStack(alignment: .leading, spacing: 12) {
            Label(model.countries.isEmpty ? emptyCountriesTitle : "No matching locations",
                  systemImage: model.countries.isEmpty ? "globe" : "magnifyingglass")
                .font(.headline).foregroundStyle(StudioTheme.text)
            Text(model.countries.isEmpty
                 ? emptyCountriesDetail
                 : "Try another country or city name, or a country code.")
                .font(.callout).foregroundStyle(StudioTheme.secondary)
                .fixedSize(horizontal: false, vertical: true)
            if model.serviceAvailable && model.countries.isEmpty {
                Button("Retry") { Task { await model.loadCountries() } }
                    .buttonStyle(.bordered)
                    .disabled(model.loadingCountries || model.stopping)
                    .focused($focusedAction, equals: .retry)
            }
        }.padding(.vertical, 24)
            .accessibilityElement(children: .contain)
            .focusSection()
    }

    private var emptyCountriesTitle: String {
        guard model.serviceAvailable else { return "Locations unavailable" }
        if model.loadingCountries { return "Loading locations…" }
        return model.countryLoadError == nil ? "No locations available" : "Locations unavailable"
    }

    private var emptyCountriesDetail: String {
        guard model.serviceAvailable else { return "Install the background service in Account to load countries." }
        if model.loadingCountries { return "Fetching the country list." }
        if model.countryLoadError != nil { return "Check your internet connection, then retry." }
        return "Try reloading the country list."
    }

    @ViewBuilder private func sectionTitle(_ title: String) -> some View {
        Text(title).font(.callout.weight(.semibold)).padding(.top, 16).padding(.bottom, 8)
            .accessibilityAddTraits(.isHeader)
        Divider()
    }

    private func cityRow(_ match: CityMatch) -> some View {
        let connected = model.confirmedVPNConnected && model.status?.countryCode == match.country.code && model.status?.city == match.city.name
        return Button { model.connect(match.country.code, city: match.city.id) } label: {
            HStack(spacing: 14) {
                Text(match.country.flag).font(.system(size: 25)).frame(width: 34).accessibilityHidden(true)
                Text(match.city.name).font(.body.weight(.medium)).lineLimit(1)
                Text(match.country.name).font(.callout).foregroundStyle(StudioTheme.secondary).lineLimit(1)
                Spacer(minLength: 12)
                if connected {
                    Label("Connected", systemImage: "checkmark.circle.fill").font(.callout).foregroundStyle(StudioTheme.success)
                } else {
                    Text("Connect").font(.callout).foregroundStyle(actionColor)
                }
            }.padding(.vertical, 10).contentShape(Rectangle())
        }
        .buttonStyle(.plain).disabled(!canUseLocations).allowsHitTesting(!connected).focusable(!connected)
        .accessibilityRemoveTraits(connected ? .isButton : [])
        .accessibilityLabel(connected ? "\(match.city.name), \(match.country.name), connected" : "Connect to \(match.city.name), \(match.country.name)")
        .accessibilityIdentifier("city-\(match.id)")
        .focused($focusedAction, equals: .connect("city-\(match.id)"))
        .padding(.vertical, 4)
    }

    private func countryRow(rowID: String, code: String, name: String, flag: String, details: ServerCountry?) -> some View {
        let connected = model.confirmedVPNConnected && model.status?.countryCode == code
        return HStack(spacing: 20) {
            Button { model.connect(code) } label: {
                HStack(spacing: 14) {
                    Text(flag).font(.system(size: 25)).frame(width: 34).accessibilityHidden(true)
                    Text(name).font(.body.weight(.medium)).lineLimit(1)
                    Spacer(minLength: 12)
                    if model.status?.countryCode == code && model.status?.vpn != "disconnected" {
                        Label(model.vpnDisplayLabel, systemImage: model.confirmedVPNConnected ? "checkmark.circle.fill" : "clock")
                            .font(.callout)
                            .foregroundStyle(model.confirmedVPNConnected ? StudioTheme.success : StudioTheme.secondary)
                    } else {
                        Text("Connect").font(.callout).foregroundStyle(actionColor)
                    }
                }
                .padding(.vertical, 10)
                .contentShape(Rectangle())
            }
            // Clicking the connected country would only interrupt it. Reconnect is in the context menu.
            .buttonStyle(.plain).allowsHitTesting(!connected).focusable(!connected)
            .accessibilityLabel(connected ? "\(name), connected" : "Connect to \(name)")
            .accessibilityRemoveTraits(connected ? .isButton : [])
            .focused($focusedAction, equals: .connect(rowID))
            if let country = details {
                Button { browsingCountry = country } label: {
                    HStack(spacing: 4) { Text("Cities"); Image(systemName: "chevron.right").font(.caption) }
                        .font(.callout).padding(.vertical, 10).contentShape(Rectangle())
                }
                .buttonStyle(.borderless).foregroundStyle(actionColor)
                .help("Choose city or server in \(name)")
                .accessibilityLabel("Choose city or server in \(name)")
                .focused($focusedAction, equals: .details(rowID))
            }
        }
        .disabled(!canUseLocations)
        .contextMenu {
            Button(connected ? "Reconnect to \(name)" : "Connect to \(name)") { model.connect(code) }
                .disabled(!canUseLocations)
            if let country = details {
                Button("Choose city or server…") { browsingCountry = country }
                    .disabled(!canUseLocations)
            }
        }
        .accessibilityElement(children: .contain)
        // Include space for the native focus ring in the row's scroll target.
        .padding(.vertical, 4)
    }
}

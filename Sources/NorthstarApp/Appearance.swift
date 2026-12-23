import AppKit
import SwiftUI

// Semantic system colors adapt to appearance and increased contrast.
let ink = Color.primary
let blue = Color.accentColor
let muted = Color.secondary
let pale = Color(nsColor: .windowBackgroundColor)
let surface = Color(nsColor: .controlBackgroundColor)

/// Readable width of the rows on pages made of a form.
let formContentWidth: CGFloat = 704

// Let AppKit/SwiftUI draw controls, including accessibility adaptations.
// Glass belongs on actions and navigation, rather than on content rows.
extension View {
    @ViewBuilder
    func primaryAction() -> some View {
        if #available(macOS 26, *) { self.buttonStyle(.glassProminent).tint(StudioTheme.fill) }
        else { self.buttonStyle(.borderedProminent).tint(StudioTheme.fill) }
    }

    /// Filled controls draw white labels on the tint, so they use the darker fill.
    func prominentAction() -> some View {
        buttonStyle(.borderedProminent).tint(StudioTheme.fill)
    }

    func studioSegmented() -> some View {
        pickerStyle(.segmented).tint(StudioTheme.fill)
    }

    @ViewBuilder
    func secondaryAction() -> some View {
        if #available(macOS 26, *) { self.buttonStyle(.glass).tint(nil) }
        else { self.buttonStyle(.bordered).tint(nil) }
    }

    /// Lines a page header up with the rows of a `settingsForm` below it.
    func formPageHeader(contentWidth: CGFloat = formContentWidth) -> some View {
        frame(maxWidth: contentWidth).padding(.horizontal, 20).padding(.top, 20).padding(.bottom, 8)
            .frame(maxWidth: .infinity)
    }

    func settingsForm(contentWidth: CGFloat = formContentWidth) -> some View {
        modifier(SettingsFormLayout(contentWidth: contentWidth))
    }
}

private struct SettingsFormLayout: ViewModifier {
    let contentWidth: CGFloat
    @State private var viewportWidth: CGFloat = 0

    func body(content: Content) -> some View {
        content.formStyle(.grouped)
            .scrollContentBackground(.hidden)
            // Keep the native scroll edge as wide as the page. Only the
            // form rows are centered within a readable content width.
            .contentMargins(.horizontal, max(0, (viewportWidth - contentWidth - 40) / 2), for: .scrollContent)
            .frame(maxWidth: .infinity, minHeight: 0, maxHeight: .infinity)
            .onGeometryChange(for: CGFloat.self) { $0.size.width } action: { viewportWidth = $0 }
            .toggleStyle(.switch).pickerStyle(.menu)
    }
}

func copyToClipboard(_ value: String) {
    guard !value.isEmpty else { return }
    NSPasteboard.general.clearContents()
    NSPasteboard.general.setString(value, forType: .string)
}

func meshSystemName(_ os: String) -> String {
    switch os.lowercased() {
    case "macos", "darwin": "macOS"
    case "ios": "iOS"
    case "ipados": "iPadOS"
    case "tvos": "tvOS"
    case "linux": "Linux"
    case "windows": "Windows"
    case "android": "Android"
    default: os
    }
}

func meshDeviceSymbol(os: String?) -> String {
    let name = os?.lowercased() ?? ""
    if name.contains("ipad") { return "ipad" }
    if name.contains("android") || name.contains("ios") { return "iphone" }
    if ["mac", "darwin", "windows", "linux"].contains(where: name.contains) { return "desktopcomputer" }
    return "laptopcomputer.and.iphone"
}

/// A read-only native value with normal mouse selection and Edit > Copy.
struct SelectableValue: NSViewRepresentable {
    let text: String
    var font: NSFont = .preferredFont(forTextStyle: .body)
    var color: NSColor = .labelColor
    var alignment: NSTextAlignment = .left
    var maximumLines = 2

    init(_ text: String, font: NSFont = .preferredFont(forTextStyle: .body), color: NSColor = .labelColor,
         alignment: NSTextAlignment = .left, maximumLines: Int = 2) {
        self.text = text; self.font = font; self.color = color
        self.alignment = alignment; self.maximumLines = maximumLines
    }
    func makeNSView(context: Context) -> NSTextField {
        let field = NSTextField(wrappingLabelWithString: text)
        field.isEditable = false; field.isSelectable = true
        field.isBordered = false; field.drawsBackground = false
        field.focusRingType = .none
        field.setContentHuggingPriority(.defaultLow, for: .horizontal)
        field.setContentCompressionResistancePriority(.defaultLow, for: .horizontal)
        return field
    }
    func updateNSView(_ field: NSTextField, context: Context) {
        if field.stringValue != text { field.stringValue = text }
        if field.font != font { field.font = font }
        if field.alignment != alignment { field.alignment = alignment }
        if field.maximumNumberOfLines != maximumLines { field.maximumNumberOfLines = maximumLines }
        if field.textColor != color { field.textColor = color }
        if field.toolTip != text { field.toolTip = text }
    }
    func sizeThatFits(_ proposal: ProposedViewSize, nsView: NSTextField, context: Context) -> CGSize? {
        let offered = proposal.width.flatMap { $0.isFinite ? $0 : nil }
        let width = max(0, offered ?? min(320, nsView.intrinsicContentSize.width))
        let lineHeight = ceil(font.ascender - font.descender + font.leading)
        let measured = nsView.cell?.cellSize(forBounds: NSRect(x: 0, y: 0, width: max(1, width), height: 10_000)).height ?? lineHeight
        if maximumLines == 0 {
            return CGSize(width: width, height: width == 0 ? lineHeight : max(lineHeight, measured))
        }
        return CGSize(width: width, height: max(lineHeight, min(measured, lineHeight * CGFloat(maximumLines) + 4)))
    }
}

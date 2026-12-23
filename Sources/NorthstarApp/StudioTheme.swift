import AppKit
import SwiftUI

/// Colors from the selected Studio board. Dark appearance keeps native contrast.
enum StudioTheme {
    /// Text, symbols and outlines drawn on page surfaces.
    static let accent = adaptive(0x706397, dark: 0xBCACE4)
    /// Fill behind white labels: prominent buttons and selected segments.
    /// The dark value keeps white text above 4.5:1 where `accent` gives 2.1:1.
    static let fill = adaptive(0x706397, dark: 0x6B5CA0)
    static let text = adaptive(0x33313D, dark: 0xF0EDF5)
    static let secondary = adaptive(0x6B6273, dark: 0xB6AEC1)
    static let background = adaptive(0xF7F6F3, dark: 0x1D1C21)
    static let sidebar = adaptive(0xE9E7E4, dark: 0x26242B)
    static let surface = adaptive(0xFFFFFF, dark: 0x2B2831)
    static let border = adaptive(0xE7E3E8, dark: 0x44404D)
    static let subtle = adaptive(0xF1EFF5, dark: 0x36313F)
    /// The selected sidebar row, which must stand out from `sidebar`.
    static let selection = adaptive(0xFFFFFF, dark: 0x564E68)
    /// Status text. System green and orange are too light to read on light surfaces.
    static let success = adaptive(0x1A7337, dark: 0x30D158)
    static let warning = adaptive(0x8A5200, dark: 0xFF9F0A)
    static let illustration = adaptive(0xDFD7EA, dark: 0x5A4E6C)

    private static func adaptive(_ light: UInt32, dark: UInt32) -> Color {
        Color(nsColor: NSColor(name: nil) { appearance in
            let rgb = appearance.bestMatch(from: [.darkAqua, .aqua]) == .darkAqua ? dark : light
            return NSColor(srgbRed: Double((rgb >> 16) & 255) / 255,
                           green: Double((rgb >> 8) & 255) / 255,
                           blue: Double(rgb & 255) / 255, alpha: 1)
        })
    }
}

/// The title at the top of every page, aligned with the content below it.
struct PageHeader<Trailing: View>: View {
    let title: String
    let subtitle: String
    @ViewBuilder var trailing: Trailing

    init(_ title: String, subtitle: String, @ViewBuilder trailing: () -> Trailing) {
        self.title = title; self.subtitle = subtitle; self.trailing = trailing()
    }
    var body: some View {
        HStack(alignment: .center, spacing: 16) {
            VStack(alignment: .leading, spacing: 8) {
                Text(title).font(.system(size: 31, weight: .regular)).tracking(-0.6)
                    .foregroundStyle(StudioTheme.text).accessibilityAddTraits(.isHeader)
                Text(subtitle).font(.callout).foregroundStyle(StudioTheme.secondary)
                    .fixedSize(horizontal: false, vertical: true)
            }
            Spacer(minLength: 0)
            trailing
        }
    }
}
extension PageHeader where Trailing == EmptyView {
    init(_ title: String, subtitle: String) { self.init(title, subtitle: subtitle) { EmptyView() } }
}

struct StudioCard<Content: View>: View {
    @ViewBuilder var content: Content
    var body: some View {
        content.padding(24)
            .background(StudioTheme.surface, in: RoundedRectangle(cornerRadius: 23))
            .overlay(RoundedRectangle(cornerRadius: 23).strokeBorder(StudioTheme.border, lineWidth: 1))
    }
}

struct NorthstarMark: Shape {
    func path(in rect: CGRect) -> Path {
        let points: [CGPoint] = [CGPoint(x: 0.5, y: 0), CGPoint(x: 0.62, y: 0.38),
            CGPoint(x: 1, y: 0.5), CGPoint(x: 0.62, y: 0.62), CGPoint(x: 0.5, y: 1),
            CGPoint(x: 0.38, y: 0.62), CGPoint(x: 0, y: 0.5), CGPoint(x: 0.38, y: 0.38)]
        return Path { path in
            for (index, point) in points.enumerated() {
                let point = CGPoint(x: rect.minX + point.x * rect.width, y: rect.minY + point.y * rect.height)
                if index == 0 { path.move(to: point) } else { path.addLine(to: point) }
            }
            path.closeSubpath()
        }
    }
}

/// The Studio board's London line drawing, drawn once without a timer or bitmap.
struct LondonArchitecture: Shape {
    func path(in rect: CGRect) -> Path {
        let segments: [[CGPoint]] = [
            [.init(x:17,y:148),.init(x:17,y:84),.init(x:51,y:84),.init(x:51,y:55),.init(x:77,y:55),.init(x:77,y:84),.init(x:110,y:84),.init(x:110,y:148)],
            [.init(x:0,y:148),.init(x:201,y:148)],
            [.init(x:111,y:148),.init(x:111,y:102),.init(x:152,y:102),.init(x:152,y:148)],
            [.init(x:156,y:148),.init(x:156,y:70),.init(x:188,y:70),.init(x:188,y:148)],
            [.init(x:163,y:70),.init(x:163,y:50),.init(x:181,y:50),.init(x:181,y:70)],
            [.init(x:172,y:50),.init(x:172,y:12)], [.init(x:165,y:34),.init(x:179,y:34)],
            [.init(x:169,y:12),.init(x:172,y:0),.init(x:175,y:12)]
        ]
        var path = Path()
        func point(_ p: CGPoint) -> CGPoint { .init(x: rect.minX + p.x / 201 * rect.width, y: rect.minY + p.y / 153 * rect.height) }
        for segment in segments {
            path.move(to: point(segment[0]))
            for p in segment.dropFirst() { path.addLine(to: point(p)) }
        }
        for x in [27.0,42,58,71,90] {
            path.move(to: point(.init(x:x,y:99))); path.addLine(to: point(.init(x:x,y:112)))
            path.move(to: point(.init(x:x,y:125))); path.addLine(to: point(.init(x:x,y:148)))
        }
        for x in [166.0,178] {
            for y in [84.0,107] {
                path.move(to: point(.init(x:x,y:y))); path.addLine(to: point(.init(x:x,y:y+11)))
            }
        }
        return path
    }
}

import Foundation
import CoreGraphics
import ImageIO
import UniformTypeIdentifiers

let directory = URL(fileURLWithPath: CommandLine.arguments[1], isDirectory: true)
try FileManager.default.createDirectory(at: directory, withIntermediateDirectories: true)
for points in [16, 32, 128, 256, 512] {
    for scale in [1, 2] {
        let size = points * scale
        let context = CGContext(data: nil, width: size, height: size, bitsPerComponent: 8, bytesPerRow: 0,
                                space: CGColorSpaceCreateDeviceRGB(), bitmapInfo: CGImageAlphaInfo.premultipliedLast.rawValue)!
        context.scaleBy(x: CGFloat(size) / 1024, y: CGFloat(size) / 1024)
        context.addPath(CGPath(roundedRect: CGRect(x: 75, y: 75, width: 874, height: 874), cornerWidth: 190, cornerHeight: 190, transform: nil))
        context.clip()
        let colors = [CGColor(red: 0.13, green: 0.29, blue: 0.88, alpha: 1), CGColor(red: 0.05, green: 0.10, blue: 0.29, alpha: 1)] as CFArray
        let gradient = CGGradient(colorsSpace: CGColorSpaceCreateDeviceRGB(), colors: colors, locations: [0, 1])!
        context.drawLinearGradient(gradient, start: CGPoint(x: 120, y: 940), end: CGPoint(x: 920, y: 90), options: [])
        context.setFillColor(CGColor(red: 0.64, green: 0.78, blue: 1, alpha: 1))
        context.beginPath(); context.move(to: CGPoint(x: 190, y: 310)); context.addLine(to: CGPoint(x: 436, y: 653))
        context.addLine(to: CGPoint(x: 657, y: 310)); context.closePath(); context.fillPath()
        context.setFillColor(CGColor(gray: 1, alpha: 1))
        context.beginPath(); context.move(to: CGPoint(x: 395, y: 310)); context.addLine(to: CGPoint(x: 641, y: 638))
        context.addLine(to: CGPoint(x: 849, y: 310)); context.closePath(); context.fillPath()
        context.fillEllipse(in: CGRect(x: 642, y: 719, width: 56, height: 56))
        let name = "icon_\(points)x\(points)\(scale == 2 ? "@2x" : "").png"
        let destination = CGImageDestinationCreateWithURL(directory.appendingPathComponent(name) as CFURL, UTType.png.identifier as CFString, 1, nil)!
        CGImageDestinationAddImage(destination, context.makeImage()!, nil)
        guard CGImageDestinationFinalize(destination) else { fatalError("Icon write failed") }
    }
}

// Merakit ikon aplikasi my-browser (1024×1024 PNG) dari master artwork
// `resources/icon/app-icon-source.png` (Luminous Crescent Prism) ke grid
// squircle macOS (824×824 dengan margin 100 pt, bayangan Dock, dan tepi kaca).
// Pemakaian: swift make-icon.swift <keluaran.png>
import AppKit

let size: CGFloat = 1024
let output = CommandLine.arguments.count > 1 ? CommandLine.arguments[1] : "icon-1024.png"
let scriptDir = URL(fileURLWithPath: CommandLine.arguments[0]).deletingLastPathComponent()
let sourceURL = scriptDir.appendingPathComponent("app-icon-source.png")

guard let srcImage = NSImage(contentsOf: sourceURL),
      let cgSource = srcImage.cgImage(forProposedRect: nil, context: nil, hints: nil) else {
    fputs("gagal membaca master ikon: \(sourceURL.path)\n", stderr)
    exit(1)
}

func color(_ hex: UInt32, _ alpha: CGFloat = 1) -> CGColor {
    CGColor(
        red: CGFloat((hex >> 16) & 0xff) / 255,
        green: CGFloat((hex >> 8) & 0xff) / 255,
        blue: CGFloat(hex & 0xff) / 255,
        alpha: alpha
    )
}

let space = CGColorSpaceCreateDeviceRGB()
let ctx = CGContext(
    data: nil, width: Int(size), height: Int(size), bitsPerComponent: 8, bytesPerRow: 0,
    space: space, bitmapInfo: CGImageAlphaInfo.premultipliedLast.rawValue
)!

// Grid ikon macOS standar: badan 824×824 di tengah kanvas 1024×1024.
let body = CGRect(x: 100, y: 100, width: 824, height: 824)
let shape = CGPath(roundedRect: body, cornerWidth: 186, cornerHeight: 186, transform: nil)

// Bayangan Dock lembut di bawah squircle.
ctx.saveGState()
ctx.setShadow(offset: CGSize(width: 0, height: -14), blur: 30, color: color(0x000000, 0.38))
ctx.addPath(shape)
ctx.setFillColor(color(0x16133A))
ctx.fillPath()
ctx.restoreGState()

// Artwork utama di dalam masker squircle + kilau tepi kaca halus.
ctx.saveGState()
ctx.addPath(shape)
ctx.clip()
ctx.interpolationQuality = .high
ctx.draw(cgSource, in: body)

// Highlight halus di tepi atas agar menyatu dengan cahaya ikon macOS.
let topGlow = CGGradient(
    colorsSpace: space,
    colors: [color(0xFFFFFF, 0.14), color(0xFFFFFF, 0.0)] as CFArray,
    locations: [0, 1]
)!
ctx.drawLinearGradient(
    topGlow,
    start: CGPoint(x: 512, y: 924),
    end: CGPoint(x: 512, y: 740),
    options: []
)

// Rim specular tipis di keliling squircle.
ctx.addPath(shape)
ctx.setStrokeColor(color(0xFFFFFF, 0.22))
ctx.setLineWidth(5)
ctx.strokePath()
ctx.restoreGState()

let image = ctx.makeImage()!
let rep = NSBitmapImageRep(cgImage: image)
try! rep.representation(using: .png, properties: [:])!.write(to: URL(fileURLWithPath: output))
print("ikon: \(output)")

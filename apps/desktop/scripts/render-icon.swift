import AppKit
let args = CommandLine.arguments
let svg = NSImage(contentsOfFile: args[1])!
let out = args[2]
for size in [16, 32, 64, 128, 256, 512, 1024] {
    let rep = NSBitmapImageRep(bitmapDataPlanes: nil, pixelsWide: size, pixelsHigh: size, bitsPerSample: 8, samplesPerPixel: 4, hasAlpha: true, isPlanar: false, colorSpaceName: .deviceRGB, bytesPerRow: 0, bitsPerPixel: 0)!
    NSGraphicsContext.saveGraphicsState()
    NSGraphicsContext.current = NSGraphicsContext(bitmapImageRep: rep)
    let s = CGFloat(size)
    let inset = s * 100.0 / 1024.0
    let shadow = NSShadow()
    shadow.shadowColor = NSColor.black.withAlphaComponent(0.3)
    shadow.shadowBlurRadius = s * 10.0 / 1024.0
    shadow.shadowOffset = NSSize(width: 0, height: -s * 6.0 / 1024.0)
    shadow.set()
    svg.draw(in: NSRect(x: inset, y: inset, width: s - 2 * inset, height: s - 2 * inset))
    NSGraphicsContext.restoreGraphicsState()
    try! rep.representation(using: .png, properties: [:])!.write(to: URL(fileURLWithPath: "\(out)/\(size).png"))
}

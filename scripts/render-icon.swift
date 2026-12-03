import AppKit

let source = CommandLine.arguments[1]
let target = CommandLine.arguments[2]
let data = try Data(contentsOf: URL(fileURLWithPath: source))
guard let original = NSBitmapImageRep(data: data),
      original.hasAlpha, let cgImage = original.cgImage else {
    fatalError("Cannot load the RGBA icon source")
}

// The approved whale is a separate transparent asset. The tile is drawn below
// with a solid fill, so generated background texture cannot enter the icon.
var minX = original.pixelsWide
var minY = original.pixelsHigh
var maxX = -1
var maxY = -1
for y in 0..<original.pixelsHigh {
    for x in 0..<original.pixelsWide {
        // Ignore near-invisible alpha specks outside the tile after background removal.
        if let color = original.colorAt(x: x, y: y), color.alphaComponent > 0.01 {
            minX = min(minX, x)
            minY = min(minY, y)
            maxX = max(maxX, x)
            maxY = max(maxY, y)
        }
    }
}
guard maxX >= minX, maxY >= minY else { fatalError("Icon is empty") }
let bounds = CGRect(x: minX, y: minY, width: maxX - minX + 1, height: maxY - minY + 1)
guard let cropped = cgImage.cropping(to: bounds) else { fatalError("Cannot crop icon padding") }
let image = NSImage(cgImage: cropped, size: bounds.size)
let tile = NSRect(x: 100, y: 100, width: 824, height: 824)
// 70% of the tile width: slightly larger than the approved 66% preview.
let scale = tile.width * 0.70 / bounds.width
let size = NSSize(width: bounds.width * scale, height: bounds.height * scale)
let destination = NSRect(x: (1024 - size.width) / 2, y: (1024 - size.height) / 2,
                         width: size.width, height: size.height)
let bitmap = NSBitmapImageRep(bitmapDataPlanes: nil, pixelsWide: 1024, pixelsHigh: 1024,
                             bitsPerSample: 8, samplesPerPixel: 4, hasAlpha: true,
                             isPlanar: false, colorSpaceName: .deviceRGB,
                             bytesPerRow: 0, bitsPerPixel: 0)!
NSGraphicsContext.saveGraphicsState()
NSGraphicsContext.current = NSGraphicsContext(bitmapImageRep: bitmap)
NSGraphicsContext.current?.imageInterpolation = .high
// Graphite (#292E35), a uniform fill without texture or a gradient.
NSColor(srgbRed: 41.0 / 255, green: 46.0 / 255, blue: 53.0 / 255, alpha: 1).setFill()
NSBezierPath(roundedRect: tile, xRadius: 190, yRadius: 190).fill()
image.draw(in: destination)
NSGraphicsContext.restoreGraphicsState()
try bitmap.representation(using: .png, properties: [:])!.write(to: URL(fileURLWithPath: target))

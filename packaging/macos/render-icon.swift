// Renders Relay's SVG icon as a 1024x1024 PNG on macOS's icon grid: the rounded square fills
// the central 824x824 pixels, the rest stays transparent.
//
//   swift render-icon.swift relay.svg out.png

import AppKit

let arguments = CommandLine.arguments
guard arguments.count == 3 else {
    FileHandle.standardError.write("usage: render-icon.swift SVG PNG\n".data(using: .utf8)!)
    exit(2)
}
guard let svg = NSImage(contentsOf: URL(fileURLWithPath: arguments[1])) else {
    FileHandle.standardError.write("could not read \(arguments[1])\n".data(using: .utf8)!)
    exit(1)
}

let canvas = 1024
// The SVG is 128 units with its rounded square at 4...124; that square maps to 100...924.
let scale = 824.0 / 120.0
let origin = 100.0 - 4.0 * scale
let side = 128.0 * scale

guard let bitmap = NSBitmapImageRep(
    bitmapDataPlanes: nil, pixelsWide: canvas, pixelsHigh: canvas, bitsPerSample: 8,
    samplesPerPixel: 4, hasAlpha: true, isPlanar: false, colorSpaceName: .deviceRGB,
    bytesPerRow: 0, bitsPerPixel: 0)
else { exit(1) }
bitmap.size = NSSize(width: canvas, height: canvas)

NSGraphicsContext.saveGraphicsState()
NSGraphicsContext.current = NSGraphicsContext(bitmapImageRep: bitmap)
NSGraphicsContext.current?.imageInterpolation = .high
svg.draw(in: NSRect(x: origin, y: origin, width: side, height: side))
NSGraphicsContext.restoreGraphicsState()

guard let png = bitmap.representation(using: .png, properties: [:]) else { exit(1) }
do {
    try png.write(to: URL(fileURLWithPath: arguments[2]))
} catch {
    FileHandle.standardError.write("could not write \(arguments[2]): \(error)\n".data(using: .utf8)!)
    exit(1)
}

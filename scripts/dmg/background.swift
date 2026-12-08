#!/usr/bin/env swift
// The picture behind Offrecord's disk-image window: the app on the left, the
// Applications folder on the right, an arrow between them and the one thing
// to do. dmgbuild (scripts/dmg/settings.py) sizes Finder's window to it and
// puts the two icons at the points named here, so a change to either is a
// change to both.
//
// Drawn in code rather than exported from a design tool, so it keeps to the
// app's look: flat, the neutral palette of styles.css, the system font. After
// a change, run it and commit the two files it writes:
//
//     swift scripts/dmg/background.swift

import AppKit
import ImageIO
import UniformTypeIdentifiers

let folder = URL(fileURLWithPath: #filePath).deletingLastPathComponent()

/// The window's content in points, origin at the top left (as Finder places
/// icons). settings.py repeats the width and the two centres.
///
/// The window is 380 points tall under macOS 26's 32-point title bar and 384
/// under macOS 14 and 15's 28, so the picture is the taller of the two. The
/// reader's own Finder settings may add a path bar and a status bar, about
/// 52 points over the bottom, so nothing that matters sits below 328.
let size = CGSize(width: 600, height: 384)
let appCenter = CGPoint(x: 165, y: 168)
let applicationsCenter = CGPoint(x: 435, y: 168)
/// Icons are 128 points (settings.py); the arrow keeps clear of both.
let arrowFrom = appCenter.x + 87
let arrowTo = applicationsCenter.x - 87
let hintBaseline: CGFloat = 300

/// styles.css, light: the ground, the subtle and the muted text colours.
let ground = CGColor(srgbRed: 1, green: 1, blue: 1, alpha: 1)
let arrow = CGColor(srgbRed: 0x8B / 255, green: 0x8B / 255, blue: 0x93 / 255, alpha: 1)
let ink = CGColor(srgbRed: 0x63 / 255, green: 0x63 / 255, blue: 0x6B / 255, alpha: 1)
let hint = "Drag Offrecord to Applications"

func render(scale: CGFloat) -> CGImage {
    let space = CGColorSpace(name: CGColorSpace.sRGB)!
    let context = CGContext(
        data: nil,
        width: Int(size.width * scale),
        height: Int(size.height * scale),
        bitsPerComponent: 8,
        bytesPerRow: 0,
        space: space,
        bitmapInfo: CGImageAlphaInfo.premultipliedLast.rawValue
    )!
    context.scaleBy(x: scale, y: scale)
    context.translateBy(x: 0, y: size.height)
    context.scaleBy(x: 1, y: -1)

    context.setFillColor(ground)
    context.fill(CGRect(origin: .zero, size: size))

    // The arrow: a line from the app towards the folder, and its head.
    context.setStrokeColor(arrow)
    context.setLineWidth(2)
    context.setLineCap(.round)
    context.setLineJoin(.round)
    context.move(to: CGPoint(x: arrowFrom, y: appCenter.y))
    context.addLine(to: CGPoint(x: arrowTo, y: appCenter.y))
    context.move(to: CGPoint(x: arrowTo - 9, y: appCenter.y - 9))
    context.addLine(to: CGPoint(x: arrowTo, y: appCenter.y))
    context.addLine(to: CGPoint(x: arrowTo - 9, y: appCenter.y + 9))
    context.strokePath()

    // What to do, under it all.
    let font = NSFont.systemFont(ofSize: 13, weight: .medium)
    let line = CTLineCreateWithAttributedString(NSAttributedString(
        string: hint,
        attributes: [.font: font, .foregroundColor: ink]
    ))
    let width = CTLineGetTypographicBounds(line, nil, nil, nil)
    context.textMatrix = CGAffineTransform(scaleX: 1, y: -1)
    context.textPosition = CGPoint(x: (size.width - width) / 2, y: hintBaseline)
    CTLineDraw(line, context)

    return context.makeImage()!
}

for (scale, name) in [(1.0, "background.png"), (2.0, "background@2x.png")] {
    let url = folder.appendingPathComponent(name)
    let destination = CGImageDestinationCreateWithURL(url as CFURL, UTType.png.identifier as CFString, 1, nil)!
    let dpi = 72 * scale
    CGImageDestinationAddImage(destination, render(scale: scale), [
        kCGImagePropertyDPIWidth: dpi,
        kCGImagePropertyDPIHeight: dpi,
    ] as CFDictionary)
    guard CGImageDestinationFinalize(destination) else { fatalError("couldn't write \(name)") }
    print("wrote \(url.path)")
}

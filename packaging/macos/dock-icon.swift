// Package the same artwork used in the editor with macOS Dock margins.
import AppKit
let url = URL(fileURLWithPath: CommandLine.arguments[1])
let dir = URL(fileURLWithPath: CommandLine.arguments[2])
guard let source = CGImageSourceCreateWithURL(url as CFURL,nil),
      let image = CGImageSourceCreateImageAtIndex(source,0,nil) else {exit(1)}
for size in [16,32,128,256,512] {
    for scale in [1,2] {
        let n = size * scale
        let suffix = scale == 2 ? "@2x" : ""
        let out = dir.appendingPathComponent("icon_\(size)x\(size)\(suffix).png")
        guard let c = CGContext(data:nil,width:n,height:n,bitsPerComponent:8,bytesPerRow:0,
                                space:CGColorSpace(name:CGColorSpace.sRGB)!,
                                bitmapInfo:CGImageAlphaInfo.premultipliedLast.rawValue),
              let dest = CGImageDestinationCreateWithURL(out as CFURL,"public.png" as CFString,1,nil)
        else {exit(1)}
        let width = CGFloat(n)
        // Source artwork occupies 960/1024. Target visible height is 824/1024.
        let inset = width * (1 - 824.0 / 960.0) / 2
        c.interpolationQuality = .high
        c.draw(image,in:CGRect(x:inset,y:inset,width:width-2*inset,height:width-2*inset))
        let env = ProcessInfo.processInfo.environment
        let patch = env["FIGCRAFT_VERSION"]?.split(separator: ".").last ?? ""
        let beta = env["FIGME_BETA_ICON"] == "1" || (patch.count == 3 && patch.hasPrefix("0"))
        if beta && n == 16 {
            // A small pixel alphabet avoids subpixel blur on the 16 px Finder icon.
            c.setFillColor(CGColor(red: 1, green: 0.74, blue: 0.08, alpha: 1))
            c.fill(CGRect(x: 0, y: 0, width: 16, height: 7))
            c.setFillColor(CGColor(gray: 0, alpha: 1))
            for (row, bits) in [0b110011101110010, 0b101010000100101, 0b110011000100111,
                                0b101010000100101, 0b110011100100101].enumerated() {
                for x in 0..<15 where bits & (1 << (14 - x)) != 0 {
                    c.fill(CGRect(x: x + 1, y: 5 - row, width: 1, height: 1))
                }
            }
        } else if beta {
            let small = n <= 32
            let badge = CGRect(x: width * (small ? 0.19 : 0.39), y: width * 0.035,
                               width: width * (small ? 0.79 : 0.58), height: width * (small ? 0.36 : 0.245))
            let radius = badge.height * 0.28
            c.addPath(CGPath(roundedRect: badge, cornerWidth: radius, cornerHeight: radius, transform: nil))
            c.setFillColor(CGColor(red: 1, green: 0.74, blue: 0.08, alpha: 1))
            c.setStrokeColor(CGColor(gray: 0.07, alpha: 1))
            c.setLineWidth(max(0.6, width * 0.013))
            c.drawPath(using: .fillStroke)
            let label = NSAttributedString(string: "BETA", attributes: [
                .font: NSFont.systemFont(ofSize: badge.width * 0.30, weight: .black),
                .foregroundColor: NSColor.black
            ])
            let line = CTLineCreateWithAttributedString(label)
            let bounds = CTLineGetBoundsWithOptions(line, .useGlyphPathBounds)
            c.textPosition = CGPoint(x: badge.midX - bounds.midX, y: badge.midY - bounds.midY)
            CTLineDraw(line, c)
        }
        guard let bitmap = c.makeImage() else {exit(1)}
        CGImageDestinationAddImage(dest,bitmap,nil)
        guard CGImageDestinationFinalize(dest) else {exit(1)}
    }
}

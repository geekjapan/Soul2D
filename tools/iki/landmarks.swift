// Vision receives the very same upright RGBA pixels the editor will split.
import Foundation
import Vision

func fail(_ message: String) -> Never {
    FileHandle.standardError.write(Data("\nIki Vision: \(message)\n".utf8))
    exit(1)
}

guard CommandLine.arguments.count == 3,
      let width = Int(CommandLine.arguments[1]), let height = Int(CommandLine.arguments[2]),
      (1...8192).contains(width), (1...8192).contains(height),
      let data = try FileHandle.standardInput.readToEnd(), data.count == width * height * 4,
      let provider = CGDataProvider(data: data as CFData),
      let image = CGImage(width: width, height: height, bitsPerComponent: 8, bitsPerPixel: 32,
                          bytesPerRow: width * 4, space: CGColorSpaceCreateDeviceRGB(),
                          bitmapInfo: CGBitmapInfo(rawValue: CGImageAlphaInfo.last.rawValue),
                          provider: provider, decode: nil, shouldInterpolate: false, intent: .defaultIntent)
else { fail("Invalid portrait pixels") }

let size = CGSize(width: width, height: height)
typealias Regions = [[[CGFloat]]]

func outlines(_ face: VNFaceObservation) -> Regions? {
    guard let marks = face.landmarks, let left = marks.leftEye, let right = marks.rightEye,
          let lips = marks.outerLips else { return nil }
    return [left, right, lips].map { region in
        region.pointsInImage(imageSize: size).map { [$0.x, size.height - $0.y] }
    }
}

// A stylized face may miss Vision's face detector. Ask its landmark model about
// centered portrait crops, then check for bilateral ink and a mouth on the actual pixels.
func illustratedPortrait() throws -> Regions? {
    var boxes: [VNFaceObservation] = []
    for scale: CGFloat in [0.25, 0.35, 0.45, 0.55, 0.65] {
        for y in stride(from: CGFloat(0.18), through: 0.58, by: 0.05) {
            for x: CGFloat in [0.44, 0.50] {
                let k = size.width / size.height
                let box = CGRect(x: x - scale * 0.5, y: 1 - (y + scale * 0.58) * k,
                                 width: scale, height: scale * k)
                if box.minY >= 0 { boxes.append(VNFaceObservation(boundingBox: box)) }
            }
        }
    }
    let request = VNDetectFaceLandmarksRequest()
    request.inputFaceObservations = boxes
    try VNImageRequestHandler(cgImage: image).perform([request])
    func center(_ points: [[CGFloat]]) -> CGPoint {
        let n = CGFloat(points.count)
        return CGPoint(x: points.reduce(0) { $0 + $1[0] } / n, y: points.reduce(0) { $0 + $1[1] } / n)
    }
    var candidates: [(CGFloat, CGFloat, CGFloat, CGFloat)] = []
    for face in request.results ?? [] {
        guard let regions = outlines(face), let confidence = face.landmarks?.confidence,
              confidence >= 0.8 else { continue }
        let a = center(regions[0]), b = center(regions[1]), mouth = center(regions[2])
        let x = (a.x + b.x) / 2, y = (a.y + b.y) / 2, gap = b.x - a.x
        guard gap > size.width * 0.055, abs(a.y - b.y) < gap * 0.14,
              abs(mouth.x - x) < gap * 0.18, abs(mouth.y - y - gap) < gap * 0.35 else { continue }
        candidates.append((x, y, gap, mouth.y))
    }
    guard candidates.count >= 3 else { return nil }
    func median(_ values: [CGFloat]) -> CGFloat { values.sorted()[values.count / 2] }
    let x = median(candidates.map { $0.0 }), y = median(candidates.map { $0.1 })
    let gap = candidates.map { $0.2 }.sorted()[candidates.count * 3 / 4]
    let mouthY = median(candidates.map { $0.3 })
    // Vision tends to place narrow human eyes inside the much larger drawn irises.
    func ink(_ cx: CGFloat, _ cy: CGFloat, _ rx: CGFloat, _ ry: CGFloat, eye: Bool) -> [[CGFloat]]? {
        let l = Int(cx - rx * gap), r = Int(cx + rx * gap)
        let t = Int(cy - ry * gap), b = Int(cy + ry * gap)
        guard l >= 0, r < width, t >= 0, b < height, r > l, b > t else { return nil }
        var rows: [(left: Int, right: Int, count: Int)] = []
        for row in t...b {
            var left = r, right = l, count = 0
            for col in l...r {
                let i = (row * width + col) * 4
                if data[i+3] < 180 || Int(data[i]) + Int(data[i+1]) + Int(data[i+2]) >= 510 { continue }
                count += 1
                left = min(left, col)
                right = max(right, col)
            }
            rows.append((left, right, count))
        }
        // Separate thin brows, nose and chin marks from the main band of ink.
        let strongest = rows.indices.max(by: { rows[$0].count < rows[$1].count })
        let firstWide = rows.firstIndex { CGFloat($0.right - $0.left) > gap * 0.16 && $0.count >= 2 }
        guard let peak = eye ? strongest : firstWide else { return nil }
        var first = peak, last = peak
        let minimum = max(1, rows[peak].count / 12)
        while first > 0 && rows[first-1].count >= minimum { first -= 1 }
        while last+1 < rows.count && rows[last+1].count >= minimum { last += 1 }
        let band = rows[first...last]
        let count = band.reduce(0) { $0 + $1.count }
        let left = band.map { $0.left }.min()!, right = band.map { $0.right }.max()!
        let coverage = CGFloat(count) / CGFloat((r-l+1) * (b-t+1))
        guard coverage > (eye ? 0.08 : 0.002), coverage < (eye ? 0.78 : 0.42),
              CGFloat(right-left) > gap * (eye ? 0.25 : 0.12) else { return nil }
        let pad = eye ? 0 : max(1, gap * 0.04)
        let x0 = CGFloat(left), x1 = CGFloat(right), y0 = CGFloat(t+first) - pad, y1 = CGFloat(t+last) + pad
        return [[x0,y0], [x1,y0], [x1,y1], [x0,y1]]
    }
    guard let left = ink(x - 0.59 * gap, y + 0.10 * gap, 0.40, 0.31, eye: true),
          let right = ink(x + 0.59 * gap, y + 0.10 * gap, 0.40, 0.31, eye: true),
          let mouth = ink(x, mouthY, 0.34, 0.29, eye: false) else { return nil }
    return [left, right, mouth]
}

let request = VNDetectFaceLandmarksRequest()
do {
    try VNImageRequestHandler(cgImage: image).perform([request])
    let faces = request.results ?? []
    let regions = try faces.isEmpty ? illustratedPortrait() : (faces.count == 1 ? outlines(faces[0]) : nil)
    guard let regions else { fail("Vision needs one upright face with both eyes and lips visible. Try named PNG layers or PSD.") }
    FileHandle.standardOutput.write(try JSONEncoder().encode(regions))
} catch { fail(error.localizedDescription) }

// Drives the real program on this desktop: drags an area on the capture screen and compares what it
// copies with the screen. Moves the pointer and replaces the clipboard. The terminal needs the Screen
// Recording and Accessibility permissions.
//   swiftc scripts/e2e-macos.swift -o e2e && ./e2e target/debug/Enquadre [folder for pictures]
import AppKit

let program = CommandLine.arguments[1]
let pictures = CommandLine.arguments.count > 2 ? CommandLine.arguments[2] : NSTemporaryDirectory()
let run = Process()
let trace = pictures + "/trace.txt"

func wait(_ seconds: Double) { RunLoop.main.run(until: Date(timeIntervalSinceNow: seconds)) }
func fail(_ why: String) -> Never {
    print("FAIL  \(why)")
    if run.isRunning { run.terminate() }
    exit(1)
}
func screen(_ name: String, _ area: [String] = []) -> NSBitmapImageRep {
    let path = pictures + "/" + name
    let tool = Process()
    tool.executableURL = URL(fileURLWithPath: "/usr/sbin/screencapture")
    tool.arguments = ["-x"] + area + [path]
    try! tool.run()
    tool.waitUntilExit()
    guard let data = FileManager.default.contents(atPath: path), let image = NSBitmapImageRep(data: data) else { fail("no \(name)") }
    return image
}
func mouse(_ type: CGEventType, _ x: Double, _ y: Double) {
    CGEvent(mouseEventSource: nil, mouseType: type, mouseCursorPosition: CGPoint(x: x, y: y), mouseButton: .left)!.post(tap: .cghidEventTap)
    wait(0.05)
}
/// The pixels as 8-bit RGBA, in the image's own color space.
func bytes(_ image: NSBitmapImageRep) -> [UInt8] {
    let picture = image.cgImage!
    var out = [UInt8](repeating: 0, count: picture.width * picture.height * 4)
    let context = CGContext(data: &out, width: picture.width, height: picture.height, bitsPerComponent: 8, bytesPerRow: picture.width * 4,
                            space: picture.colorSpace!, bitmapInfo: CGImageAlphaInfo.premultipliedLast.rawValue)!
    context.draw(picture, in: CGRect(x: 0, y: 0, width: picture.width, height: picture.height))
    return out
}

// A window of random colors, so that a picture shifted by a pixel doesn't match.
final class Pattern: NSView {
    override func draw(_ dirty: NSRect) {
        var seed: UInt32 = 7
        func next() -> CGFloat { seed = seed &* 1664525 &+ 1013904223; return CGFloat(seed >> 24) / 255 }
        for y in 0..<30 { for x in 0..<40 {
            NSColor(srgbRed: next(), green: next(), blue: next(), alpha: 1).setFill()
            NSRect(x: x * 10, y: y * 10, width: 10, height: 10).fill()
        } }
    }
}
NSApplication.shared.setActivationPolicy(.accessory)
let height = NSScreen.screens[0].frame.height
let window = NSWindow(contentRect: NSRect(x: 100, y: height - 500, width: 400, height: 300), styleMask: .borderless, backing: .buffered, defer: false)
window.level = .floating
window.hasShadow = false
window.contentView = Pattern()
window.orderFrontRegardless()
NSPasteboard.general.clearContents()
mouse(.mouseMoved, 60, 160)
wait(1)
_ = screen("before.png")
let expected = screen("expected.png", ["-R155,245,200,150"])

let settings = NSTemporaryDirectory() + "enquadre-e2e-\(getpid())"
try! FileManager.default.createDirectory(atPath: settings, withIntermediateDirectories: true)
run.executableURL = URL(fileURLWithPath: program)
run.arguments = ["--capture", "--copy"]
run.environment = ProcessInfo.processInfo.environment.merging(["ENQUADRE_SETTINGS_DIR": settings, "ENQUADRE_TRACE": "1"]) { $1 }
FileManager.default.createFile(atPath: trace, contents: nil)
run.standardError = FileHandle(forWritingAtPath: trace)
try! run.run()
wait(5)
_ = screen("capture.png")
if !run.isRunning { fail("the capture screen closed by itself with \(run.terminationStatus)") }
let said = (try? String(contentsOfFile: trace, encoding: .utf8)) ?? ""
print(said)
if !said.contains("window-shown") { fail("the program does not know that its window is shown") }
mouse(.mouseMoved, 155, 245)
wait(0.2)
mouse(.leftMouseDown, 155, 245)
for step in 1...10 { mouse(.leftMouseDragged, 155 + 20 * Double(step), 245 + 15 * Double(step)) }
_ = screen("drag.png")
mouse(.leftMouseUp, 355, 395)
for _ in 0..<100 where run.isRunning { wait(0.1) }
if run.isRunning { fail("the program did not end after the drag") }
guard let data = NSPasteboard.general.data(forType: .png) ?? NSPasteboard.general.data(forType: .tiff), let copied = NSBitmapImageRep(data: data) else {
    fail("no image on the clipboard")
}
try! copied.representation(using: .png, properties: [:])!.write(to: URL(fileURLWithPath: pictures + "/copied.png"))
if copied.pixelsWide != expected.pixelsWide || copied.pixelsHigh != expected.pixelsHigh {
    fail("copied \(copied.pixelsWide)x\(copied.pixelsHigh), not \(expected.pixelsWide)x\(expected.pixelsHigh)")
}
let wrong = zip(bytes(copied), bytes(expected)).filter { abs(Int($0) - Int($1)) > 2 }.count
if wrong > 0 { fail("\(wrong) values differ from the screen") }
try? FileManager.default.removeItem(atPath: settings)
print("ok    a dragged area is copied exactly, and stays on the clipboard after the program ends")

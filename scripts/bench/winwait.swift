// pid のプロセスの通常のウィンドウが画面に出るまで 5ms 間隔で待ち、
// 出た時刻（UNIX 時刻のミリ秒）とウィンドウの大きさ（pt）を "<ms> <幅> <高さ>" と出力する。
// run-macos.sh から使う。ウィンドウの所有者と大きさは画面収録の権限なしで取れる。
//
//   winwait <pid> <タイムアウト ms>
import CoreGraphics
import Foundation

let args = CommandLine.arguments
guard args.count == 3, let pid = Int32(args[1]), let timeoutMs = Double(args[2]) else {
    FileHandle.standardError.write("usage: winwait <pid> <timeout-ms>\n".data(using: .utf8)!)
    exit(2)
}

let deadline = Date().addingTimeInterval(timeoutMs / 1000)
while Date() < deadline {
    let list = CGWindowListCopyWindowInfo([.optionOnScreenOnly, .excludeDesktopElements], kCGNullWindowID)
        as? [[String: Any]] ?? []
    for w in list {
        guard (w[kCGWindowOwnerPID as String] as? Int32) == pid,
              (w[kCGWindowLayer as String] as? Int) == 0,
              let b = w[kCGWindowBounds as String] as? [String: Double],
              let width = b["Width"], let height = b["Height"], width > 100, height > 100
        else { continue }
        let ms = Int64(Date().timeIntervalSince1970 * 1000)
        print("\(ms) \(Int(width)) \(Int(height))")
        exit(0)
    }
    usleep(5000)
}
exit(1)

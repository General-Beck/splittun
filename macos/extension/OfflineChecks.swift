import Foundation
import Network

@main struct OfflineChecks {
  static func main() {
    let path = "/Applications/Lab.app/Contents/MacOS/Lab"
    let record: [String: Any] = ["adapter": "utun9", "index": 42, "targets": [path: "lab.client"]]
    let p = TargetPolicy(record)!
    precondition(p.action(path: path, signer: "lab.client", available: true) == .bind)
    precondition(p.action(path: path, signer: "lab.client", available: false) == .reject)
    precondition(p.action(path: path, signer: "other", available: true) == .reject)
    precondition(p.action(path: nil, signer: "lab.client", available: true) == .reject)
    precondition(p.action(path: "/other", signer: "other", available: true) == .ignore)
    precondition(
      TargetPolicy(["adapter": "lo0", "index": 1, "targets": [path: "lab.client"]]) == nil)
    precondition(
      TargetPolicy(["adapter": "en0", "index": 2, "targets": ["relative": "invalid"]]) == nil)
    precondition(TargetPolicy.inLab(.hostPort(host: "198.51.100.10", port: 443)))
    precondition(!TargetPolicy.inLab(.hostPort(host: "192.168.1.1", port: 443)))
    precondition(!TargetPolicy.inLab(.hostPort(host: "example.org", port: 443)))
    print("PASS: offline Network Extension selector (10 checks), provider not activated")
  }
}

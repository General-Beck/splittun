import Darwin
// Laboratory build only. No registration, activation or change to the host app.
import Foundation
import Network
import NetworkExtension

struct TargetPolicy {
  static func inLab(_ endpoint: Network.NWEndpoint) -> Bool {
    guard case .hostPort(.ipv4(let ip), let port) = endpoint else { return false }
    let bytes = Array(ip.rawValue)
    return bytes.prefix(3).elementsEqual([198, 51, 100]) && (1...254).contains(bytes[3])
      && port.rawValue != 0
  }
  let adapter: String
  let index: Int
  let targets: [String: String]  // exact executable path -> signing identifier
  init?(_ data: [String: Any]) {
    guard let name = data["adapter"] as? String, !name.isEmpty, name != "lo0",
      let idx = data["index"] as? Int, idx > 0,
      let entries = data["targets"] as? [String: String], (1...16).contains(entries.count),
      entries.allSatisfy({ path, id in
        path.hasPrefix("/") && (path as NSString).standardizingPath == path && !id.isEmpty
          && id != "org.generalbeck.splittun.provider" && !path.contains("\n")
          && !path.contains("\0")
      })
    else { return nil }
    adapter = name
    index = idx
    targets = entries
  }
  enum Action { case ignore, reject, bind }
  func action(path: String?, signer: String, available: Bool) -> Action {
    guard let path else { return targets.values.contains(signer) ? .reject : .ignore }
    guard let expected = targets[path] else { return .ignore }
    return signer == expected && available ? .bind : .reject
  }
}

private func sourcePath(_ token: Data?) -> String? {
  guard let token, token.count == MemoryLayout<audit_token_t>.size else { return nil }
  var audit = token.withUnsafeBytes { $0.loadUnaligned(as: audit_token_t.self) }
  var buf = [CChar](repeating: 0, count: 4096)
  guard proc_pidpath_audittoken(&audit, &buf, 4096) > 0 else { return nil }
  return buf.withUnsafeBufferPointer { String(validatingCString: $0.baseAddress!) }
}

// All pumps run on one serial queue. Limit to a single outstanding write per direction.
private final class Relay: @unchecked Sendable {
  let flow: NEAppProxyFlow
  let remote: Network.NWEndpoint
  let conn: NWConnection
  let q: DispatchQueue
  let remove: () -> Void
  var closed = false, opened = false
  var ended = 0
  init(
    _ flow: NEAppProxyFlow, _ remote: Network.NWEndpoint, _ device: NWInterface,
    _ q: DispatchQueue, _ remove: @escaping () -> Void
  ) {
    self.flow = flow
    self.remote = remote
    self.q = q
    self.remove = remove
    let params: NWParameters = flow is NEAppProxyTCPFlow ? .tcp : .udp
    params.requiredInterface = device
    conn = NWConnection(to: remote, using: params)
  }
  func finish() {
    guard !closed else { return }
    closed = true
    conn.stateUpdateHandler = nil
    conn.cancel()
    flow.closeReadWithError(nil)
    flow.closeWriteWithError(nil)
    remove()
  }
  func start() {
    conn.stateUpdateHandler = { [weak self] state in
      guard let self, !closed else { return }
      switch state {
      case .ready where !opened:
        opened = true
        flow.open(withLocalFlowEndpoint: nil) { [weak self] err in
          guard let self else { return }
          q.async {
            guard !self.closed else { return }
            if err != nil {
              self.finish()
              return
            }
            if let tcp = self.flow as? NEAppProxyTCPFlow {
              self.fromClient(tcp)
              self.fromNetwork(tcp)
            } else if let udp = self.flow as? NEAppProxyUDPFlow {
              self.fromDatagrams(udp)
              self.fromMessages(udp)
            } else {
              self.finish()
            }
          }
        }
      case .failed, .cancelled, .waiting: finish()
      default: break
      }
    }
    q.asyncAfter(deadline: .now() + 12) { [weak self] in if self?.opened == false { self?.finish() }
    }
    conn.start(queue: q)
  }
  func halfClose() {
    ended += 1
    if ended == 2 { finish() }
  }
  func fromClient(_ f: NEAppProxyTCPFlow) {
    guard !closed else { return }
    f.readData { [weak self] data, err in
      guard let self else { return }
      q.async { [self] in
        guard !self.closed else { return }
        if err != nil {
          self.finish()
          return
        }
        let final = data?.isEmpty != false
        self.conn.send(
          content: final ? nil : data, contentContext: final ? .finalMessage : .defaultMessage,
          isComplete: true,
          completion: .contentProcessed { [weak self] err in
            guard let self else { return }
            if err != nil { finish() } else if final { halfClose() } else { fromClient(f) }
          })
      }
    }
  }
  func fromNetwork(_ f: NEAppProxyTCPFlow) {
    guard !closed else { return }
    conn.receive(minimumIncompleteLength: 1, maximumLength: 65536) {
      [weak self] data, _, end, err in
      guard let self, !closed else { return }
      if err != nil {
        finish()
        return
      }
      let next: @Sendable (Error?) -> Void = { [weak self] e in
        guard let self else { return }
        q.async {
          guard !self.closed, let f = self.flow as? NEAppProxyTCPFlow else { return }
          if e != nil {
            self.finish()
          } else if end {
            f.closeWriteWithError(nil)
            self.halfClose()
          } else {
            self.fromNetwork(f)
          }
        }
      }
      if let data, !data.isEmpty { f.write(data, withCompletionHandler: next) } else { next(nil) }
    }
  }
  func fromDatagrams(_ f: NEAppProxyUDPFlow) {
    guard !closed else { return }
    f.readDatagrams { [weak self] batch, err in
      guard let self else { return }
      q.async {
        guard err == nil, let batch, !batch.isEmpty, batch.count <= 256,
          batch.allSatisfy({ $0.1 == self.remote })
        else {
          self.finish()
          return
        }
        self.sendBatch(f, batch.map { $0.0 }, 0)
      }
    }
  }
  func sendBatch(_ f: NEAppProxyUDPFlow, _ data: [Data], _ pos: Int) {
    guard !closed else { return }
    guard pos < data.count else {
      fromDatagrams(f)
      return
    }
    conn.send(
      content: data[pos],
      completion: .contentProcessed { [weak self] err in
        if err != nil { self?.finish() } else { self?.sendBatch(f, data, pos + 1) }
      })
  }
  func fromMessages(_ f: NEAppProxyUDPFlow) {
    guard !closed else { return }
    conn.receiveMessage { [weak self] data, _, _, err in
      guard let self, !closed else { return }
      guard err == nil, let data else {
        finish()
        return
      }
      f.writeDatagrams([(data, remote)]) { [weak self] e in
        guard let self else { return }
        q.async { if e != nil { self.finish() } else { self.fromMessages(f) } }
      }
    }
  }
}

@objc(SplitTunLabProvider)
final class SplitTunLabProvider: NETransparentProxyProvider, NEAppProxyUDPFlowHandling,
  @unchecked Sendable
{
  private let queue = DispatchQueue(label: "org.generalbeck.splittun.lab")
  private let monitor = NWPathMonitor()
  private var policy: TargetPolicy?
  private var device: NWInterface?
  private var sessions = [UUID: Relay]()
  override func startProxy(
    options: [String: Any]? = nil, completionHandler: @escaping (Error?) -> Void
  ) {
    guard let data = (protocolConfiguration as? NETunnelProviderProtocol)?.providerConfiguration,
      let plan = TargetPolicy(data)
    else {
      completionHandler(POSIXError(.EINVAL))
      return
    }
    queue.sync { policy = plan }
    monitor.pathUpdateHandler = { [weak self] path in
      guard let self else { return }
      device = path.availableInterfaces.first { $0.name == plan.adapter && $0.index == plan.index }
      if device == nil { Array(sessions.values).forEach { $0.finish() } }
    }
    monitor.start(queue: queue)
    let settings = NETransparentProxyNetworkSettings(tunnelRemoteAddress: "127.0.0.1")
    let subnet = Network.NWEndpoint.hostPort(host: "198.51.100.0", port: .any)
    settings.includedNetworkRules = [true, false].map { tcp in
      NENetworkRule(
        remoteNetworkEndpoint: subnet, remotePrefix: 24, localNetworkEndpoint: nil,
        localPrefix: 0, protocol: tcp ? .TCP : .UDP, direction: .outbound)
    }
    setTunnelNetworkSettings(settings, completionHandler: completionHandler)
  }
  override func stopProxy(
    with reason: NEProviderStopReason, completionHandler: @escaping () -> Void
  ) {
    monitor.cancel()
    queue.async { [self] in
      policy = nil
      device = nil
      Array(sessions.values).forEach { $0.finish() }
      completionHandler()
    }
  }
  override func handleNewFlow(_ flow: NEAppProxyFlow) -> Bool {
    admit(flow, (flow as? NEAppProxyTCPFlow)?.remoteFlowEndpoint)
  }
  func handleNewUDPFlow(
    _ flow: NEAppProxyUDPFlow, initialRemoteFlowEndpoint remoteEndpoint: Network.NWEndpoint
  ) -> Bool {
    admit(flow, remoteEndpoint)
  }
  private func admit(_ flow: NEAppProxyFlow, _ remote: Network.NWEndpoint?) -> Bool {
    let path = sourcePath(flow.metaData.sourceAppAuditToken)
    let signer = flow.metaData.sourceAppSigningIdentifier
    return queue.sync {
      guard let policy else { return false }
      let action = policy.action(path: path, signer: signer, available: device != nil)
      if action == .ignore { return false }
      guard action == .bind, let device, let remote, TargetPolicy.inLab(remote),
        sessions.count < 128
      else {
        let e = POSIXError(.EACCES)
        flow.closeReadWithError(e)
        flow.closeWriteWithError(e)
        return true
      }
      let id = UUID()
      let relay = Relay(flow, remote, device, queue) { [weak self] in
        self?.sessions.removeValue(forKey: id)
      }
      sessions[id] = relay
      relay.start()
      return true
    }
  }
}

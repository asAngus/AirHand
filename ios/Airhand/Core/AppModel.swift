import Foundation
import Observation
import UIKit

/// 整个应用的状态：设置、我的设备、与服务器的连接、当前的远程会话、本机的共享状态
@Observable
final class AppModel {
    static let shared = AppModel()

    var settings: AppSettings {
        didSet {
            guard settings != oldValue else { return }
            if oldValue.server != settings.server { SavedHostCode.clear() }
            if oldValue.primaryRelay.needsRestart(settings.primaryRelay) { SharedStore.remove(SharedStore.hostTrustFile) }
            settings.save()
            if oldValue.deviceName != settings.deviceName || oldValue.primaryRelay != settings.primaryRelay ||
                oldValue.relays != settings.relays || oldValue.selectedServer != settings.selectedServer {
                updateControllers(from: oldValue)
            }
        }
    }

    let devices: DeviceStore
    let games: GameStore
    /// 检查更新（见 Updater.swift）
    let updater = Updater()
    @ObservationIgnored private var controllers: [String: ControllerClient] = [:]
    @ObservationIgnored private var foreground = false

    /// 当前的远程会话（同一时间一个，和 Android 一样）
    var session: RemoteSession?
    /// 远程画面全屏显示着
    var showingSession = false {
        didSet {
            session?.setHidden(!showingSession)
            // 在这里推出 / 收回远程画面，不能靠 SwiftUI 的 onChange：远程画面是 .fullScreen 弹出的，
            // 下面的 SwiftUI 视图被移出窗口、不再更新，回到首页和断开时 onChange 不会触发。
            // 放到下一轮：session 和 showingSession 都改完了再同步
            DispatchQueue.main.async { [self] in SessionPresenter.sync(self) }
        }
    }
    /// 每台电脑独立的终端连接；terminal 是当前选择的电脑。
    private(set) var terminals: [TerminalSession] = []
    private(set) var terminal: TerminalSession?
    /// 远程终端全屏显示着（和 showingSession 一样在这里推出 / 收回）
    var showingTerminal = false {
        didSet { DispatchQueue.main.async { [self] in TerminalPresenter.sync(self) } }
    }
    /// 当前手动连接目标的连接进度。
    var connectingCode: String? {
        guard let session, session.server == preferredController()?.address, session.phase == .connecting else { return nil }
        return session.code
    }
    func terminal(on server: String, code: String) -> TerminalSession? {
        terminals.first { $0.server == server && $0.code == code }
    }
    var connectError: String?
    /// 对方要求配对码：弹出对话框
    var pairingFor: PairingRequest?
    /// 广播扩展的实时状态
    var hostLive: HostLive?
    var toast: Toast?
    var tab: Tab = .connect

    enum Tab: Hashable { case connect, share, settings }

    struct PairingRequest: Identifiable {
        var server: String
        var code: String
        var problem: Problem
        /// 是在开终端（输入配对码之后接着开终端）
        var terminal = false
        var viewOnly = false
        var extensionSize: ExtensionResolution? = nil
        var id: String { deviceKey(server, code) + problem.kind + (terminal ? "/terminal" : viewOnly ? "/viewOnly" : extensionSize != nil ? "/extension" : "") }
    }

    struct Toast: Equatable, Identifiable {
        var text: String
        var action: String? = nil
        var id = UUID()
        static func == (a: Toast, b: Toast) -> Bool { a.id == b.id }
    }

    @ObservationIgnored var toastAction: (() -> Void)?
    @ObservationIgnored private var phaseWatch: Timer?

    private init() {
        let initial = AppSettings.load()
        _ = IdentityStore.ensure()
        settings = initial
        devices = DeviceStore(primary: initial.server)
        games = GameStore(primary: initial.server)
        for relay in initial.enabledServers {
            controllers[relay.server] = Self.makeController(relay.server)
        }
        hostLive = HostLive.load()
        devices.onChange = { [weak self] list in
            guard let self, self.foreground else { return }
            for client in self.controllers.values { client.watchDevices(list) }
        }
        IPC.observe(IPC.hostLive) { [weak self] in
            self?.hostLive = HostLive.load()
            self?.settings.readHostTrust()
        }
        // 扩展被系统停掉时来不及说：隔一会儿看一下状态是不是太旧了
        Timer.scheduledTimer(withTimeInterval: 2, repeats: true) { [weak self] _ in
            guard let self else { return }
            let live = HostLive.load()
            if live != self.hostLive { self.hostLive = live }
        }
    }

    private static func makeController(_ address: String) -> ControllerClient {
        ControllerClient(address: address, settings: { AppModel.shared.settings }, learnTrust: { server, fp in
            AppModel.shared.settings.learnTrust(server, fp: fp)
        })
    }

    func setForeground(_ active: Bool) {
        foreground = active
        if active { settings.readHostTrust() }
        for (address, client) in controllers {
            let enabled = active && settings.relay(address)?.enabled == true && !address.isEmpty
            client.setForeground(enabled)
            client.watchDevices(enabled ? devices.list : [])
        }
    }

    func serverInUse(_ address: String) -> Bool {
        (address == settings.server && sharing) || session?.server == address || terminals.contains { $0.server == address }
    }

    private func updateControllers(from old: AppSettings) {
        for (address, client) in controllers {
            let next = settings.relay(address)
            if next?.enabled == true, old.deviceName == settings.deviceName,
               old.relay(address)?.needsRestart(next) == false { continue }
            if pairingFor?.server == address { pairingFor = nil }
            if session?.server == address { closeSession() }
            for t in terminals where t.server == address { closeTerminal(t) }
            controllers[address] = nil
            client.dispose()
        }
        for relay in settings.enabledServers where controllers[relay.server] == nil {
            let client = Self.makeController(relay.server)
            controllers[relay.server] = client
            if foreground {
                client.watchDevices(devices.list)
                client.setForeground(true)
            }
        }
        if old.selectedServer != settings.selectedServer { connectError = nil }
    }

    func relayClient(_ address: String) -> ControllerClient? { controllers[address] }

    var onlineServerCount: Int { settings.enabledServers.filter { controllers[$0.server]?.server.isConnected == true }.count }

    /// 空选择是自动。自动模式优先当前在线服务器，再退到主服务器或第一台已启用服务器。
    func preferredController() -> ControllerClient? {
        let connected = Set(settings.enabledServers.compactMap { relay in
            controllers[relay.server]?.server.isConnected == true ? relay.server.lowercased() : nil
        })
        guard let relay = settings.preferredRelay(connected: connected) else { return nil }
        return controllers[relay.server]
    }

    func selectRelay(_ address: String?) {
        settings.selectRelay(address)
        connectError = nil
    }

    struct ImportSummary { var servers: Int; var devices: Int }
    private(set) var relayImportError: String?

    func exportRelays() -> String? {
        struct Export: Encodable {
            let version = 1
            let servers: [RelayTransfer]
        }
        let list = settings.transferableServers
        guard !list.isEmpty, let data = try? JSONEncoder().encode(Export(servers: list)) else { return nil }
        return String(data: data, encoding: .utf8)
    }

    /// Rust 负责识别桌面端 JSON、config.toml 和逐行列表。这里负责 iOS 的信任保留和在用保护。
    func importRelays(_ raw: String, replace: Bool) -> ImportSummary? {
        relayImportError = nil
        guard let currentData = try? JSONEncoder().encode(settings.transferableServers),
              let current = String(data: currentData, encoding: .utf8),
              let text = Native.importRelays(raw, current: current, replace: replace),
              let data = text.data(using: .utf8),
              let result = try? JSONDecoder().decode(RelayImportResult.self, from: data) else { return nil }
        var seen = Set<String>()
        var next: [Relay] = []
        for item in result.servers.prefix(Relay.maxExtra + 1) {
            let address = item.address.trimmingCharacters(in: .whitespacesAndNewlines)
            guard Relay.validAddress(address), let fp = Relay.normalizeFp(item.fingerprint),
                  seen.insert(address.lowercased()).inserted else { return nil }
            let old = settings.servers.first { $0.server.lowercased() == address.lowercased() }
            let remembered = fp.isEmpty ? old?.remembered : nil
            next.append(Relay(server: old?.server ?? address, fingerprint: fp,
                              name: String(item.name.trimmingCharacters(in: .whitespacesAndNewlines).prefix(Relay.maxName)),
                              enabled: item.enabled, remembered: remembered))
        }
        if next.isEmpty, !result.devices.isEmpty { next = settings.servers }
        guard !next.isEmpty else { return nil }
        if sharing, next.first?.server.lowercased() != settings.server.lowercased() {
            relayImportError = L.t("server_import_in_use")
            return nil
        }
        for old in settings.servers where serverInUse(old.server) {
            guard let changed = next.first(where: { $0.server.lowercased() == old.server.lowercased() }),
                  changed.enabled, old.needsRestart(changed) == false else {
                relayImportError = L.t("server_import_in_use")
                return nil
            }
        }
        let primary = next.removeFirst()
        var updated = settings
        updated.server = primary.server
        updated.fingerprint = primary.fingerprint
        updated.primaryRelayName = primary.name
        updated.primaryRelayEnabled = primary.enabled
        updated.trustServer = primary.remembered == nil ? nil : primary.server
        updated.trustFp = primary.remembered
        updated.relays = next
        if !updated.selectedServer.isEmpty,
           updated.servers.first(where: { $0.server == updated.selectedServer })?.enabled != true {
            updated.selectedServer = ""
        }
        settings = updated
        let importedDevices = devices.importDevices(result.devices)
        return ImportSummary(servers: result.importedServers, devices: importedDevices)
    }

    /// 已保存设备严格使用其所属服务器。手动输入在自动模式下优先选在线服务器。
    private func connectionClient(server: String?) -> ControllerClient? {
        if let server {
            guard let relay = settings.relay(server), relay.enabled, let client = controllers[relay.server] else { return nil }
            return client.state.isConnected ? client : nil
        }
        return preferredController()
    }

    static func deviceName(_ s: AppSettings) -> String {
        let n = s.deviceName.trimmingCharacters(in: .whitespaces)
        return n.isEmpty ? UIDevice.current.name : n
    }

    static var osName: String {
        let d = UIDevice.current
        let name = d.userInterfaceIdiom == .pad ? "iPadOS" : "iOS"
        return "\(name) \(d.systemVersion)"
    }

    /// 完整的版本号（`0.4.1-rc.4`）：Info.plist 的 AirhandVersion（发布时 set-version.mjs 写进 project.yml）；
    /// 没有的话用 CFBundleShortVersionString（只能是 X.Y.Z）
    static var version: String {
        if let full = Bundle.main.object(forInfoDictionaryKey: "AirhandVersion") as? String, !full.isEmpty, !full.hasPrefix("$(") {
            return full
        }
        return (Bundle.main.object(forInfoDictionaryKey: "CFBundleShortVersionString") as? String) ?? "0"
    }

    func show(_ text: String, action: String? = nil, _ f: (() -> Void)? = nil) {
        toastAction = f
        toast = Toast(text: text, action: action)
    }

    // ───────────────────────────── 远程会话 ─────────────────────────────

    /// 连接一台设备（首页输入的控制码、我的设备、配对码对话框）。连接过程留在首页，连上了才进入远程画面
    func connect(code: String, server: String? = nil, pairing: String? = nil, forgetKey: Bool = false,
                 viewOnly: Bool? = nil, extensionSize: ExtensionResolution? = nil) {
        guard let client = connectionClient(server: server) else {
            connectError = L.t("server_unavailable")
            return
        }
        let only = extensionSize == nil && (viewOnly ?? settings.preferViewOnly)
        if let s = session {
            if s.server == client.address, s.code == code, s.requestedViewOnly == only, s.extensionSize == extensionSize,
               pairing == nil, s.phase.isActive {
                if s.phase == .live { showingSession = true }
                return
            }
            s.close()
            session = nil
        }
        let s = RemoteSession(app: self, client: client, code: code, forgetKey: forgetKey, pairing: pairing,
                              viewOnly: only, extensionSize: extensionSize)
        session = s
        connectError = nil
        s.onPhase = { [weak self, weak s] phase in
            guard let self, let s, self.session === s else { return }
            self.onPhase(s, phase)
        }
        s.start()
    }

    private func onPhase(_ s: RemoteSession, _ phase: RemoteSession.Phase) {
        switch phase {
        case .live:
            showingSession = true
        case .failed(let p):
            session = nil
            showingSession = false
            if p.needsPairing {
                pairingFor = PairingRequest(server: s.server, code: s.code, problem: p, viewOnly: s.requestedViewOnly, extensionSize: s.extensionSize)
            } else {
                connectError = Messages.problem(p)
            }
        case .ended(let p):
            if !showingSession {
                session = nil
                connectError = Messages.problem(p)
            }
        case .closed:
            if session === s { session = nil }
        default: break
        }
    }

    /// 关掉当前会话（断开、取消等待）
    func closeSession() {
        session?.close()
        session = nil
        showingSession = false
    }

    // ───────────────────────────── 远程终端 ─────────────────────────────

    func showTerminal(_ t: TerminalSession) {
        guard terminals.contains(where: { $0 === t }) else { return }
        terminal = t
        t.presented = true
        showingTerminal = true
    }

    func openTerminal(code: String, server: String? = nil, pairing: String? = nil) {
        guard let client = connectionClient(server: server) else {
            connectError = L.t("server_unavailable")
            return
        }
        if let t = terminal(on: client.address, code: code) {
            if pairing == nil, t.phase.isActive {
                if t.phase == .live || t.presented { showTerminal(t) }
                return
            }
            closeTerminal(t)
        }
        let s = TerminalSession(app: self, client: client, code: code, pairing: pairing)
        terminals.append(s)
        terminal = s
        connectError = nil
        s.onPhase = { [weak self, weak s] phase in
            guard let self, let s, self.terminals.contains(where: { $0 === s }) else { return }
            self.onTerminalPhase(s, phase)
        }
        s.start()
    }

    private func onTerminalPhase(_ s: TerminalSession, _ phase: RemoteSession.Phase) {
        switch phase {
        case .live:
            if terminal === s, !s.presented { showTerminal(s) }
        case .failed(let p):
            closeTerminal(s)
            if p.needsPairing {
                pairingFor = PairingRequest(server: s.server, code: s.code, problem: p, terminal: true)
            } else {
                connectError = Messages.problem(p)
            }
        case .ended(let p):
            if !showingTerminal || terminal !== s {
                closeTerminal(s)
                connectError = Messages.problem(p)
            }
        case .closed:
            closeTerminal(s)
        default: break
        }
    }

    /// 结束这台电脑上的所有标签，不影响其它电脑。
    func closeTerminal(_ t: TerminalSession) {
        terminals.removeAll { $0 === t }
        t.close()
        if terminal === t {
            terminal = nil
            showingTerminal = false
        }
    }

    func closeTerminals() {
        for t in terminals { closeTerminal(t) }
    }

    /// 链接：`airhand://connect/123456?pairing=654321`（分享控制码时可以发这样的链接，点一下就连）
    func open(_ url: URL) {
        guard url.scheme == "airhand", url.host == "connect" || url.host == "c" else { return }
        let code = Code.parse(url.lastPathComponent) ?? Code.find(url.absoluteString)
        guard let code else { return }
        let pairing = URLComponents(url: url, resolvingAgainstBaseURL: false)?.queryItems?.first { $0.name == "pairing" }?.value
            .flatMap { $0.count == 6 && $0.allSatisfy(\.isNumber) ? $0 : nil }
        tab = .connect
        connect(code: code, pairing: pairing)
    }

    // ───────────────────────────── 共享本机 ─────────────────────────────

    var sharing: Bool { hostLive?.isLive == true }

    /// 更换控制码（没在共享时：下次共享时分配新的；配对码也换一个、配对过的全部忘掉）
    func newHostCode() {
        if sharing {
            HostCommand.send("newCode")
        } else {
            SavedHostCode.clear()
            PairingFile.reset()
            show(L.t("settings_code_reset"))
        }
    }

    func forgetPaired() {
        if sharing { HostCommand.send("forgetPaired") } else { PairingFile.forgetPaired() }
    }
}

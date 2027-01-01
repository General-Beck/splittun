import SwiftUI
import AppKit
import Security
import UniformTypeIdentifiers

func signingID(_ path:String) -> String? {
    var code: SecStaticCode?
    let flags=SecCSFlags(rawValue:0)
    guard SecStaticCodeCreateWithPath(URL(fileURLWithPath:path) as CFURL,flags,&code)==errSecSuccess,let code else{return nil}
    var details:CFDictionary?
    guard SecCodeCopySigningInformation(code,SecCSFlags(rawValue:kSecCSSigningInformation),&details)==errSecSuccess,
        let info=details as? [String:Any],let identifier=info[kSecCodeInfoIdentifier as String] as? String,
        !identifier.isEmpty else{return nil}
    return identifier
}
struct Profile: Codable, Equatable {
    var schema = 1
    var adapter = ""
    var port = 18761
    var apps: [String] = []
    var services: [String] = []
    var targets: [String] { apps + services }
    var valid: Bool {
        schema == 1 && !adapter.isEmpty && (1024...65535).contains(port) &&
        (1...16).contains(targets.count) && Set(targets).count == targets.count &&
        targets.allSatisfy { $0.hasPrefix("/") && $0.utf8.count < 4096 && $0.rangeOfCharacter(from: .controlCharacters) == nil }
    }
}
func executable(_ url: URL) -> String? {
    let u = url.pathExtension.lowercased() == "app" ? Bundle(url: url)?.executableURL : url
    guard let path = u?.resolvingSymlinksInPath().path, FileManager.default.isExecutableFile(atPath:path) else { return nil }
    var dir: ObjCBool = false
    guard FileManager.default.fileExists(atPath:path,isDirectory:&dir), !dir.boolValue else {return nil}
    return path
}
func interfaces() -> [String] {
    var head: UnsafeMutablePointer<ifaddrs>?
    guard getifaddrs(&head)==0, let first=head else {return []}
    defer {freeifaddrs(first)}
    var names=Set<String>()
    var item=head
    while let p=item {
        let i=p.pointee; item=i.ifa_next
        if let addr=i.ifa_addr, Int32(addr.pointee.sa_family)==AF_INET,
           i.ifa_flags & UInt32(IFF_UP) != 0, i.ifa_flags & UInt32(IFF_LOOPBACK) == 0 {
            names.insert(String(cString:i.ifa_name))
        }
    }
    return names.sorted()
}
func applicationPaths() -> [String] {
    var paths=Set<String>()
    for base in ["/Applications","/System/Applications",NSHomeDirectory()+"/Applications"] {
        let urls=(try? FileManager.default.contentsOfDirectory(at:URL(fileURLWithPath:base),includingPropertiesForKeys:nil,options:.skipsHiddenFiles)) ?? []
        for u in urls where u.pathExtension=="app" { if let p=executable(u){paths.insert(p)} }
    }
    return paths.sorted {URL(fileURLWithPath:$0).lastPathComponent.localizedStandardCompare(URL(fileURLWithPath:$1).lastPathComponent) == .orderedAscending}
}
// Shared with the menu bar, so a session outlives the closed window.
final class AppModel:ObservableObject{
    @Published var profile = Profile()
    @Published var en = false
    @Published var live = false
    func stop(){st_stop();live=false}
}
struct TrayMenu:View{
    @ObservedObject var model:AppModel
    @Environment(\.openWindow) private var openWindow
    func t(_ ru:String,_ eng:String)->String {model.en ? eng : ru}
    var body:some View{
        Text(model.live ? "127.0.0.1:\(String(model.profile.port)) → \(model.profile.adapter)" : t("Сеанс остановлен","Session stopped"))
        Divider()
        Button(t("Открыть SplitTun","Open SplitTun")){openWindow(id:"main");NSApp.activate(ignoringOtherApps:true)}
        Button(t("Остановить сеанс","Stop session")){model.stop()}.disabled(!model.live)
        Button(model.en ? "Переключить на русский" : "Switch to English"){model.en.toggle()}
        Divider()
        Button(t("Выйти","Quit")){NSApp.terminate(nil)}
    }
}
struct MainView: View {
    @ObservedObject var model: AppModel
    var profile:Profile {get{model.profile} nonmutating set{model.profile=newValue}}
    var en:Bool {get{model.en} nonmutating set{model.en=newValue}}
    var live:Bool {get{model.live} nonmutating set{model.live=newValue}}
    @State private var available = interfaces()
    @State private var catalog = applicationPaths()
    @State private var path = ""
    @State private var search = ""
    @State private var service = false
    @State private var confirm = false
    @State private var message = ""
    func t(_ ru:String,_ eng:String)->String {en ? eng : ru}
    func add(_ url:URL) {
        guard let p=executable(url), !p.contains("\n"), !p.contains("\r") else {
            message=t("Выберите .app или исполняемый файл","Select an .app or executable file");return
        }
        guard !profile.targets.contains(p) && profile.targets.count<16 else {
            message=t("Уже добавлено или достигнут предел 16","Already selected or 16 entries reached");return
        }
        if service {profile.services.append(p)} else {profile.apps.append(p)}
        message="";path=""
    }
    func browse() {
        let p=NSOpenPanel();p.canChooseDirectories=false;p.allowsMultipleSelection=true
        if p.runModal() == .OK {for u in p.urls{add(u)}}
    }
    func save() {
        let p=NSSavePanel();p.allowedContentTypes=[.json];p.nameFieldStringValue="splittun-mac.json"
        guard p.runModal() == .OK,let u=p.url else{return}
        do{let e=JSONEncoder();e.outputFormatting=[.prettyPrinted,.sortedKeys];try e.encode(profile).write(to:u,options:.atomic);message=u.lastPathComponent}
        catch{message=error.localizedDescription}
    }
    func load() {
        let p=NSOpenPanel();p.allowedContentTypes=[.json]
        guard p.runModal() == .OK,let u=p.url else{return}
        do{
            let handle=try FileHandle(forReadingFrom:u);defer{try? handle.close()}
            let data=try handle.read(upToCount:65537) ?? Data()
            let v=try JSONDecoder().decode(Profile.self,from:data)
            guard data.count<=65536,v.valid else{throw CocoaError(.fileReadCorruptFile)}
            profile=v;path="";message=""
        }catch{message=error.localizedDescription}
    }
    func exportLab(){
        let index=if_nametoindex(profile.adapter)
        guard profile.valid, index>0, available.contains(profile.adapter) else {
            message=t("Проверьте интерфейс","Check the interface");return
        }
        var targets=[String:String]()
        for path in profile.targets {
            guard executable(URL(fileURLWithPath:path)) == path,let identifier=signingID(path) else{
                message=t("Проверьте путь и идентификатор подписи: ","Check path and signing identifier: ")+path
                return
            }
            targets[path]=identifier
        }
        let panel=NSSavePanel()
        panel.allowedContentTypes=[.json];panel.nameFieldStringValue="splittun-lab.json"
        panel.message=t("Только для стенда 198.51.100.0/24. Содержит локальные пути. Расширение не включается.","Lab subnet 198.51.100.0/24 only. Contains local paths. No extension activation.")
        guard panel.runModal() == .OK,let url=panel.url else{return}
        do {
            let config:[String:Any]=["adapter":profile.adapter,"index":index,"targets":targets]
            let data=try JSONSerialization.data(withJSONObject:config,options:[.prettyPrinted,.sortedKeys])
            try data.write(to:url,options:.atomic)
            message=t("Экспорт завершён. Сеть не изменена.","Export complete. No network changes.")
        } catch { message=error.localizedDescription }
    }
    func start(){
        guard profile.valid,interfaces().contains(profile.adapter),
              profile.targets.allSatisfy({executable(URL(fileURLWithPath:$0)) == $0}) else {
            message=t("Проверьте адаптер и пути","Check the adapter and paths");return
        }
        let result=st_open(profile.adapter,profile.targets.joined(separator:"\n"),UInt16(profile.port))
        live=result != 0;message=live ? "" : t("Не удалось открыть локальный порт","Could not open local port")
    }
    var endpoint:String {"http://127.0.0.1:\(profile.port)"}
    var body: some View {
        VStack(alignment:.leading,spacing:15) {
            HStack {
                Image(systemName:"arrow.triangle.branch").font(.title).foregroundStyle(.blue)
                Text("SplitTun").font(.title.bold())
                Text("macOS · 0.14.0-rc1").foregroundStyle(.secondary)
                Spacer()
                Button(en ? "RU" : "EN"){en.toggle()}
                Button(t("Открыть JSON","Open JSON"),action:load).disabled(live)
                Button(t("Сохранить JSON","Save JSON"),action:save).disabled(!profile.valid)
                Button(t("Экспорт для стенда","Lab export"),action:exportLab).disabled(!profile.valid || live)
            }
            Divider()
            VStack(alignment:.leading,spacing:12){
                HStack{
                    Picker(t("Интерфейс","Interface"),selection:$model.profile.adapter) {
                        Text(t("Выберите адаптер","Choose an adapter")).tag("")
                        ForEach(available,id:\.self){ Text($0).tag($0) }
                        if !profile.adapter.isEmpty && !available.contains(profile.adapter){
                            Text(profile.adapter+" · offline").tag(profile.adapter)
                        }
                    }
                    Button { available=interfaces();catalog=applicationPaths() } label:{ Image(systemName:"arrow.clockwise") }
                    Text(t("Порт","Port"))
                    TextField("",value:$model.profile.port,format:.number.grouping(.never)).frame(width:76)
                }
                Picker("",selection:$service){
                    Text(t("Приложения","Applications")).tag(false)
                    Text(t("Службы пользователя","User services")).tag(true)
                }.pickerStyle(.segmented).labelsHidden()
                HStack{
                    TextField(service ? "/opt/homebrew/bin/my-service" : "/Applications/Example.app",text:$path)
                        .onSubmit{if path.hasPrefix("/"){add(URL(fileURLWithPath:path))}}
                    Button(t("Обзор…","Browse…"),action:browse)
                    Button(t("Добавить","Add")){add(URL(fileURLWithPath:path))}.disabled(!path.hasPrefix("/"))
                }
                HStack(alignment:.top,spacing:16){
                    VStack(alignment:.leading){
                        if service{
                            Text(t("Исполняемый файл службы","Service executable")).font(.headline)
                            Text(t("Добавьте отдельный исполняемый файл службы текущего пользователя. Не выбирайте launchd, оболочку или общий интерпретатор. Правило относится ко всем экземплярам этого пути.","Choose the dedicated executable for a service running as this user. Do not select launchd or a shared interpreter. The rule covers every instance of this executable.")).foregroundStyle(.secondary)
                            Spacer()
                        }else{
                            TextField(t("Поиск приложений","Find an application"),text:$search)
                            List(catalog.filter{search.isEmpty || $0.localizedCaseInsensitiveContains(search)},id:\.self){p in
                                Button{add(URL(fileURLWithPath:p))} label:{
                                    Label(URL(fileURLWithPath:p).lastPathComponent,systemImage:"plus.circle")
                                }.buttonStyle(.plain).help(p).disabled(profile.targets.contains(p))
                            }.border(Color.secondary.opacity(0.2))
                        }
                    }.frame(minWidth:235)
                    VStack(alignment:.leading){
                        Text(t("Выбрано: ","Selected: ")+String(profile.targets.count)+" / 16").font(.headline)
                        List(profile.targets,id:\.self){p in
                            HStack{
                                Image(systemName:profile.services.contains(p) ? "gearshape":"app")
                                Text(p).lineLimit(2).truncationMode(.middle).help(p)
                                Spacer()
                                Button {profile.apps.removeAll{$0==p};profile.services.removeAll{$0==p}} label:{Image(systemName:"minus.circle")}.buttonStyle(.plain)
                            }
                        }.border(Color.secondary.opacity(0.2))
                    }.frame(minWidth:335)
                }.frame(minHeight:160)
            }.disabled(live)
            Divider()
            Text(t("Прокси HTTPS для выбранных программ и служб","HTTPS proxy for selected applications and services")).font(.headline)
            Text(t("Укажите этот адрес только в настройках нужного клиента. Только CONNECT, IPv4, порт 443. Системные маршруты и DNS не меняются. Остальной трафик не перехватывается.","Set this address only in the intended client. CONNECT, IPv4, port 443 only. No system route or DNS changes. Other traffic is not intercepted.")).foregroundStyle(.secondary)
            HStack{
                Circle().fill(live ? Color.green:Color.secondary).frame(width:9,height:9)
                Text(endpoint).font(.system(.body,design:.monospaced)).textSelection(.enabled)
                Button(t("Копировать","Copy")){NSPasteboard.general.clearContents();NSPasteboard.general.setString(endpoint,forType:.string)}
                Spacer()
                if live{Button(t("Остановить","Stop")){model.stop()}}
                else{Button(t("Запустить","Start")){confirm=true}.buttonStyle(.borderedProminent).disabled(!profile.valid || !available.contains(profile.adapter))}
            }
            Text(message).foregroundStyle(.secondary).lineLimit(2)
        }.padding(22).frame(minWidth:740,minHeight:580)
        .alert(t("Начать локальный сеанс?","Start local session?"),isPresented:$confirm) {
            Button(t("Отмена","Cancel"),role:.cancel){}
            Button(t("Запустить","Start"),action:start)
        } message:{Text(endpoint+" → "+profile.adapter+"\n"+t("Только программы с явно настроенным HTTPS-прокси. Не является блокировкой утечек.","Only clients explicitly using this HTTPS proxy. Not a kill switch."))}
    }
}
class Delegate:NSObject,NSApplicationDelegate{
    func applicationShouldTerminateAfterLastWindowClosed(_ sender:NSApplication)->Bool{false}
    func applicationWillTerminate(_ notification:Notification){st_stop()}
}
@main struct SplitTunApp:App{
    @NSApplicationDelegateAdaptor(Delegate.self) var delegate
    @StateObject private var model=AppModel()
    init(){
        if CommandLine.arguments.contains("--self-check"){
            let p=Profile(adapter:"utun2",apps:["/Applications/Client.app/Contents/MacOS/Client"],services:["/opt/Служба"])
            guard p.valid,let b=try? JSONEncoder().encode(p),(try? JSONDecoder().decode(Profile.self,from:b))==p, !Profile().valid else{exit(1)}
            guard let own=Bundle.main.executableURL, signingID(own.path) != nil else {exit(2)}
            print("SplitTun macOS profile and signing identifier self-check OK");exit(0)
        }
    }
    var body:some Scene{
        Window("SplitTun", id:"main"){MainView(model:model)}.defaultSize(width:830,height:640)
        MenuBarExtra("SplitTun",systemImage:model.live ? "arrow.triangle.branch.circle.fill" : "arrow.triangle.branch"){TrayMenu(model:model)}
    }
}

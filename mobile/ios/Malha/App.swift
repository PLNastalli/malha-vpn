import SwiftUI

@main struct MalhaApp: App {
    @StateObject private var client = Client()
    @StateObject private var nav = Nav()
    @Environment(\.scenePhase) private var phase

    var body: some Scene {
        WindowGroup {
            Root()
                .environmentObject(client)
                .environmentObject(nav)
                // Um link só abre a prévia; entrar depende de um toque.
                .onOpenURL { url in
                    guard url.scheme == "malhavpn" else { return }
                    nav.tab = 0
                    nav.go(.invite(url.absoluteString))
                }
                .onChange(of: phase) { p in client.active(p == .active) }
        }
    }
}

struct Root: View {
    @EnvironmentObject var client: Client
    @EnvironmentObject var nav: Nav
    private var th: Theme { Theme(look: client.view["look"]) }

    var body: some View {
        TabView(selection: $nav.tab) {
            tab(0, client.t("Redes", "Networks"), "circle.hexagongrid.fill") { HomePage(th: th) }
            tab(1, client.t("Servidores", "Servers"), "server.rack") { ServersPage(th: th) }
            tab(2, "Chat", "bubble.left.fill") { ChatsPage(th: th) }.badge(client.unread.count)
            tab(3, client.t("Ajustes", "Settings"), "gearshape.fill") { SettingsPage(th: th) }
        }
        .tint(th.accent)
        .preferredColorScheme(th.look["light"].bool ? .light : .dark)
        .sheet(item: $nav.form) { FormView(spec: $0, th: th) }
        .fullScreenCover(isPresented: $nav.scanning) { scanner }
        .alert(nav.notice ?? "", isPresented: Binding(get: { nav.notice != nil }, set: { if !$0 { nav.notice = nil } })) {
            Button("OK") {}
        }
        .fileImporter(isPresented: $nav.importing, allowedContentTypes: [.json, .plainText]) { r in
            guard let url = try? r.get(), url.startAccessingSecurityScopedResource() else { return }
            defer { url.stopAccessingSecurityScopedResource() }
            if let s = try? String(contentsOf: url, encoding: .utf8) { nav.imported?(s) }
        }
        .fileExporter(isPresented: Binding(get: { nav.exporting != nil }, set: { if !$0 { nav.exporting = nil } }),
            document: nav.exporting, contentType: .json, defaultFilename: nav.exporting?.name) { _ in }
    }

    private var scanner: some View {
        ZStack(alignment: .bottom) {
            Scanner(found: { nav.scanning = false; nav.tab = 0; nav.go(.invite($0)) },
                failed: { nav.scanning = false; nav.notice = $0 }).ignoresSafeArea()
            Button(client.t("Cancelar", "Cancel")) { nav.scanning = false }.buttonStyle(Fill(th: th)).padding()
        }
    }

    private func tab<V: View>(_ i: Int, _ name: String, _ icon: String, @ViewBuilder _ page: () -> V) -> some View {
        NavigationStack(path: $nav.paths[i]) {
            page().navigationDestination(for: Route.self, destination: open)
        }
        .tabItem { Label(name, systemImage: icon) }
        .tag(i)
    }

    @ViewBuilder private func open(_ r: Route) -> some View {
        switch r {
        case .network(let tag): NetworkPage(th: th, tag: tag)
        case .hub(let server, let id): HubNetworkPage(th: th, server: server, id: id)
        case .member(let tag, let id): MemberPage(th: th, tag: tag, id: id)
        case .invite(let link): InvitePage(th: th, link: link)
        case .server(let id): ServerPage(th: th, id: id)
        case .chat(let key): ChatPage(th: th, key: key)
        case .theme: ThemePage(th: th)
        case .shown(let link, let rows): ShownPage(th: th, link: link, rows: rows)
        }
    }
}

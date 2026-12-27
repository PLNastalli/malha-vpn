import SwiftUI

struct SettingsPage: View {
    @EnvironmentObject var client: Client
    @EnvironmentObject var nav: Nav
    let th: Theme

    private func option(_ name: String, _ key: String) -> some View {
        Toggle(name, isOn: Binding(get: { client.options[key].bool }, set: { v in nav.run { try await client.ask("options", [key: v]) } }))
    }

    var body: some View {
        let c = client
        Page(th, c.t("Ajustes", "Settings")) {
            Card(th) {
                Pair(th, c.t("Nome", "Name"), c.view["name"].str)
                Pair(th, "ID", short(c.view["id"].str))
                Buttons(th, [
                    Act(c.t("Alterar nome", "Change name")) {
                        nav.form = Form_(title: c.t("Alterar nome", "Change name"), fields: [.text(c.t("Nome", "Name"), c.view["name"].str)]) { v in
                            try await c.ask("name", ["name": v[0]])
                        }
                    },
                    Act(c.t("Copiar ID", "Copy ID")) { UIPasteboard.general.string = c.view["id"].str },
                    Act(c.t("Personalizar", "Customize")) { nav.go(.theme) },
                ])
            }
            Card(th) {
                Toggle(c.t("Religar sozinha", "Reconnect automatically"), isOn: Binding(get: { c.reconnect }, set: { c.reconnect = $0 }))
                option(c.t("Notificações de chat", "Chat notifications"), "notifications")
                option(c.t("Escudo: ninguém acessa este aparelho", "Shield: block access to this device"), "shield")
                option(c.t("Só meus servidores (sem relays públicos)", "Only my servers (no public relays)"), "independent")
                Toggle(c.t("Redes Radmin", "Radmin networks"), isOn: Binding(get: { c.options["radmin"].bool }, set: { v in
                    nav.run { try await c.ask("radmin", ["on": v, "relay": c.options["radmin_relay"].bool]) }
                }))
                option("English", "english")
            }
            .font(th.font(15)).foregroundColor(th.text)
            Text(c.t("Só as redes virtuais passam pela VPN. O resto da sua internet segue o caminho normal. O iOS não permite escolher aplicativos.",
                "Only the virtual networks go through the VPN. The rest of your internet takes its normal path. iOS does not allow choosing apps."))
                .font(th.font(13)).foregroundColor(th.dim)
        }
    }
}

struct ThemePage: View {
    @EnvironmentObject var client: Client
    @EnvironmentObject var nav: Nav
    let th: Theme
    private var look: J { client.view["look"] }

    private func edit(_ k: String, _ v: Any) {
        var o = look.dict
        o[k] = v
        nav.run { try await client.ask("theme", ["look": o]) }
    }
    private var json: String {
        let d = try? JSONSerialization.data(withJSONObject: look.dict, options: [.prettyPrinted, .sortedKeys])
        return String(decoding: d ?? Data(), as: UTF8.self)
    }
    private func paste(_ s: String) { nav.run { try await client.ask("import_theme", ["text": s]) } }

    var body: some View {
        let c = client
        Page(th, c.t("Personalizar", "Customize")) {
            Text(c.t("Os temas são os mesmos do computador: copie lá e cole aqui, ou o contrário.",
                "Themes are the same as on the desktop: copy there and paste here, or the other way.")).font(th.font(14)).foregroundColor(th.dim)
            Buttons(th, [
                Act(c.t("Copiar tema", "Copy theme")) { UIPasteboard.general.string = json },
                Act(c.t("Colar tema", "Paste theme")) { paste(UIPasteboard.general.string ?? "") },
                Act(c.t("Salvar em arquivo", "Save to file")) { nav.exporting = TextFile(name: "tema-malha.json", text: json) },
                Act(c.t("Abrir arquivo", "Open file")) { nav.pick(paste) },
                Act(c.t("Tema claro ou escuro", "Light or dark theme")) {
                    let light = !look["light"].bool
                    nav.run { try await c.ask("reset_theme", ["light": light]) }
                },
            ])
            Card(th) {
                ForEach([("text", c.t("Tamanho do texto (%)", "Text size (%)"), 5), ("radius", c.t("Cantos", "Corners"), 2), ("gap", c.t("Espaço entre redes", "Spacing"), 2)], id: \.0) { k, s, step in
                    Stepper("\(s): \(look[k].int)", onIncrement: { edit(k, look[k].int + step) }, onDecrement: { edit(k, max(0, look[k].int - step)) })
                }
                ForEach([("show_ip", c.t("Meu IP", "My IP")), ("show_member_ip", c.t("IP dos membros", "Member IPs")), ("show_signal", c.t("Sinal", "Signal")),
                    ("show_star", c.t("Estrela do dono", "Owner star")), ("show_offline", c.t("Membros offline", "Offline members"))], id: \.0) { k, s in
                    Toggle(s, isOn: Binding(get: { look[k].bool }, set: { edit(k, $0) }))
                }
            }
            .font(th.font(15)).foregroundColor(th.text)
            Card(th) {
                Text(c.t("Cores", "Colors")).font(th.font(16, bold: true)).foregroundColor(th.text)
                LazyVGrid(columns: [GridItem(.adaptive(minimum: 140))], spacing: 8) {
                    ForEach(look["colors"].dict.keys.sorted(), id: \.self, content: color)
                }
            }
            Card(th) {
                Text(c.t("Tema por código (Rhai)", "Theme by code (Rhai)")).font(th.font(16, bold: true)).foregroundColor(th.text)
                Text(c.t("Use a função aparencia(app, tema) do mesmo script do computador. No celular, a função janela não muda a tela.",
                    "Use the aparencia(app, tema) function of the same desktop script. On the phone, the janela function does not change the screen."))
                    .font(th.font(13)).foregroundColor(th.dim)
                if let e = c.view["script_error"].text { Text(e).font(th.font(13)).foregroundColor(th.off) }
                Buttons(th, [Act(c.t("Editar código", "Edit code")) {
                    nav.form = Form_(title: c.t("Código", "Code"), fields: [.text("Rhai", c.view["script_text"].str, lines: 14)]) { v in
                        try await c.ask("script", ["text": v[0], "on": true])
                    }
                }])
                Toggle(c.t("Usar o código", "Use the code"), isOn: Binding(get: { c.options["script"].bool }, set: { v in
                    nav.run { try await c.ask("script", ["text": c.view["script_text"].str, "on": v]) }
                })).font(th.font(15)).foregroundColor(th.text)
            }
        }
    }

    private func color(_ k: String) -> some View {
        let now = look["colors"][k].str
        return Button {
            nav.form = Form_(title: k, fields: [.text(client.t("Cor (#rrggbb)", "Color (#rrggbb)"), now)]) { v in
                let s = v[0].trimmingCharacters(in: .whitespaces)
                guard s.range(of: "^#[0-9a-fA-F]{6}$", options: .regularExpression) != nil else { throw MalhaError("#rrggbb") }
                var (o, colors) = (look.dict, look["colors"].dict)
                colors[k] = s
                o["colors"] = colors
                try await client.ask("theme", ["look": o])
            }
        } label: {
            HStack {
                RoundedRectangle(cornerRadius: 6).fill(Color(hex: UInt32(now.dropFirst(), radix: 16) ?? 0)).frame(width: 26, height: 26)
                    .overlay(RoundedRectangle(cornerRadius: 6).stroke(th.border))
                Text(k).font(th.font(14)).foregroundColor(th.text)
                Spacer()
            }
            .frame(minHeight: 40)
        }
    }
}

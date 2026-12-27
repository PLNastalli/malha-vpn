import AVFoundation
import SwiftUI
import UniformTypeIdentifiers

/// Tema vindo do núcleo, o mesmo do desktop: um tema copiado lá funciona aqui.
struct Theme {
    let look: J
    private func c(_ k: String, _ fallback: UInt32) -> Color {
        let s = look["colors"][k].str
        return Color(hex: UInt32(s.dropFirst(), radix: 16) ?? fallback)
    }
    var bg: Color { c("bg", 0x0E1621) }
    var card: Color { c("card", 0x252E3D) }
    var hover: Color { c("hover", 0x2F5580) }
    var border: Color { c("border", 0x3A4656) }
    var text: Color { c("text", 0xFFFFFF) }
    var dim: Color { c("dim", 0x93A0AE) }
    var accent: Color { c("accent", 0x40A2B5) }
    var status: Color { c("status", 0x3992A2) }
    var power: Color { c("power", 0x21A5BE) }
    var ring: Color { c("ring", 0x6B7886) }
    var off: Color { c("off", 0xB8434D) }
    var warn: Color { c("warn", 0xD0902F) }
    var button: Color { c("button", 0x3A6EA5) }
    var buttonText: Color { c("button_text", 0xFFFFFF) }
    var field: Color { c("field", 0x182533) }
    var radius: CGFloat { look.isNull ? 8 : CGFloat(look["radius"].int) }
    var gap: CGFloat { look.isNull ? 8 : CGFloat(look["gap"].int) }
    func show(_ k: String) -> Bool { look.isNull || look["show_" + k].bool }
    var title: String { look.isNull ? "Malha VPN" : "\(look["title"].str) \(look["subtitle"].str)".trimmingCharacters(in: .whitespaces) }

    /// Acompanha também o tamanho de letra escolhido no iOS.
    func font(_ size: CGFloat, bold: Bool = false) -> Font {
        let scaled = size * (look.isNull ? 1 : CGFloat(look["text"].int) / 100)
        let name = look["font"].str
        let f = name.isEmpty ? Font.system(size: UIFontMetrics.default.scaledValue(for: scaled)) : Font.custom(name, size: scaled)
        return bold ? f.bold() : f
    }
}

extension Color {
    init(hex: UInt32) {
        self.init(.sRGB, red: Double(hex >> 16 & 255) / 255, green: Double(hex >> 8 & 255) / 255, blue: Double(hex & 255) / 255)
    }
}

/// Campo de um formulário.
enum Field {
    case text(String, String = "", secret: Bool = false, lines: Int = 1)
    case choice(String, [String], Int = 0)

    var start: String {
        switch self {
        case .text(_, let v, _, _): return v
        case .choice(_, _, let i): return String(i)
        }
    }
}

/// Formulário ou confirmação. Os valores chegam na ordem dos campos; uma escolha chega
/// como o seu índice. Fecha só quando der certo.
struct Form_: Identifiable {
    let id = UUID()
    let title: String
    var text: String?
    var fields: [Field] = []
    var ok = "OK"
    let submit: @MainActor ([String]) async throws -> Void
}

/// Navegação e janelas.
@MainActor final class Nav: ObservableObject {
    @Published var tab = 0
    @Published var paths = [NavigationPath(), NavigationPath(), NavigationPath(), NavigationPath()]
    @Published var form: Form_?
    @Published var notice: String?
    @Published var scanning = false
    @Published var importing = false
    @Published var exporting: TextFile?
    var imported: ((String) -> Void)?

    func go(_ r: Route) { paths[tab].append(r) }
    func back() { if !paths[tab].isEmpty { paths[tab].removeLast() } }

    func run(_ f: @escaping @MainActor () async throws -> Void) {
        Task { do { try await f() } catch { notice = error.localizedDescription } }
    }

    func confirm(_ question: String, _ yes: String, _ act: @escaping @MainActor () async throws -> Void) {
        form = Form_(title: yes, text: question, ok: yes) { _ in try await act() }
    }

    func pick(_ done: @escaping (String) -> Void) {
        imported = done
        importing = true
    }
}

enum Route: Hashable {
    case network(String), hub(String, String), member(String, String), invite(String), server(String), chat(String), theme
    case shown(link: String, rows: [String])
}

struct TextFile: FileDocument {
    static let readableContentTypes = [UTType.json]
    let name: String
    let text: String
    init(name: String, text: String) { (self.name, self.text) = (name, text) }
    init(configuration c: ReadConfiguration) throws {
        self.init(name: "", text: String(decoding: c.file.regularFileContents ?? Data(), as: UTF8.self))
    }
    func fileWrapper(configuration: WriteConfiguration) throws -> FileWrapper { FileWrapper(regularFileWithContents: Data(text.utf8)) }
}

struct FormView: View {
    @EnvironmentObject var client: Client
    @Environment(\.dismiss) var dismiss
    let spec: Form_
    let th: Theme
    @State private var values: [String]
    @State private var error: String?
    @State private var busy = false

    init(spec: Form_, th: Theme) {
        self.spec = spec
        self.th = th
        _values = State(initialValue: spec.fields.map(\.start))
    }

    var body: some View {
        NavigationStack {
            ScrollView {
                VStack(alignment: .leading, spacing: 12) {
                    if let t = spec.text { Text(t).font(th.font(15)).foregroundColor(th.dim) }
                    ForEach(spec.fields.indices, id: \.self) { field($0) }
                    if let e = error { Text(e).font(th.font(15)).foregroundColor(th.off) }
                }
                .frame(maxWidth: .infinity, alignment: .leading)
                .padding()
            }
            .background(th.bg.ignoresSafeArea())
            .navigationTitle(spec.title)
            .navigationBarTitleDisplayMode(.inline)
            .toolbar {
                ToolbarItem(placement: .cancellationAction) { Button(client.t("Cancelar", "Cancel")) { dismiss() } }
                ToolbarItem(placement: .confirmationAction) {
                    if busy { ProgressView() } else { Button(spec.ok, action: submit) }
                }
            }
        }
        .tint(th.accent)
        .preferredColorScheme(th.look["light"].bool ? .light : .dark)
        .presentationDetents(spec.fields.count > 2 ? [.large] : [.medium, .large])
    }

    private func submit() {
        busy = true
        error = nil
        Task {
            do {
                try await spec.submit(values)
                dismiss()
            } catch { self.error = error.localizedDescription }
            busy = false
        }
    }

    @ViewBuilder private func field(_ i: Int) -> some View {
        switch spec.fields[i] {
        case .text(let label, _, let secret, let lines):
            Text(label).font(th.font(13)).foregroundColor(th.dim)
            Group {
                if secret {
                    SecureField("", text: $values[i])
                } else if lines > 1 {
                    TextEditor(text: $values[i]).scrollContentBackground(.hidden).frame(minHeight: CGFloat(lines) * 20)
                        .font(.system(size: 13, design: .monospaced))
                } else {
                    TextField("", text: $values[i])
                }
            }
            .modifier(Plain(th: th))
            .accessibilityLabel(label)
        case .choice(let label, let options, _):
            Text(label).font(th.font(13)).foregroundColor(th.dim)
            Picker(label, selection: $values[i]) {
                ForEach(options.indices, id: \.self) { Text(options[$0]).tag(String($0)) }
            }
            .pickerStyle(.segmented)
        }
    }
}

/// Caixa de texto sem correção automática: nomes, endereços e senhas são exatos.
struct Plain: ViewModifier {
    let th: Theme
    func body(content: Content) -> some View {
        content
            .textInputAutocapitalization(.never)
            .autocorrectionDisabled()
            .foregroundColor(th.text)
            .padding(12)
            .background(RoundedRectangle(cornerRadius: min(th.radius, 12)).fill(th.field))
            .overlay(RoundedRectangle(cornerRadius: min(th.radius, 12)).stroke(th.border))
    }
}

struct Fill: ButtonStyle {
    let th: Theme
    var primary = false
    func makeBody(configuration: Configuration) -> some View {
        configuration.label
            .font(th.font(15, bold: true))
            .foregroundColor(th.buttonText)
            .multilineTextAlignment(.center)
            .frame(maxWidth: .infinity, minHeight: 44)
            .padding(.horizontal, 8)
            .background(RoundedRectangle(cornerRadius: min(th.radius, 22)).fill(primary ? th.button : th.hover))
            .opacity(configuration.isPressed ? 0.7 : 1)
            .animation(.easeOut(duration: 0.12), value: configuration.isPressed)
    }
}

/// Uma ação com o seu texto.
struct Act: Identifiable {
    let id = UUID()
    let name: String
    let run: @MainActor () -> Void
    init(_ name: String, _ run: @escaping @MainActor () -> Void) { (self.name, self.run) = (name, run) }
}

struct Buttons: View {
    let th: Theme
    let acts: [Act]
    init(_ th: Theme, _ acts: [Act]) { (self.th, self.acts) = (th, acts) }
    var body: some View {
        LazyVGrid(columns: [GridItem(.adaptive(minimum: 150), spacing: 8)], spacing: 8) {
            ForEach(acts) { a in Button(a.name) { a.run() }.buttonStyle(Fill(th: th)) }
        }
    }
}

struct Card<Content: View>: View {
    let th: Theme
    let content: Content
    init(_ th: Theme, @ViewBuilder _ content: () -> Content) { (self.th, self.content) = (th, content()) }
    var body: some View {
        VStack(alignment: .leading, spacing: 8) { content }
            .frame(maxWidth: .infinity, alignment: .leading)
            .padding(12)
            .background(RoundedRectangle(cornerRadius: max(th.radius, 10)).fill(th.card))
    }
}

struct Pair: View {
    let th: Theme
    let name: String
    let value: String
    init(_ th: Theme, _ name: String, _ value: String) { (self.th, self.name, self.value) = (th, name, value) }
    var body: some View {
        HStack(alignment: .top) {
            Text(name).foregroundColor(th.dim)
            Spacer()
            Text(value).foregroundColor(th.text).multilineTextAlignment(.trailing).textSelection(.enabled)
        }
        .font(th.font(14))
    }
}

/// Moldura de cada página.
struct Page<Content: View>: View {
    @EnvironmentObject var client: Client
    let th: Theme
    let title: String
    let content: Content
    init(_ th: Theme, _ title: String, @ViewBuilder _ content: () -> Content) {
        (self.th, self.title, self.content) = (th, title, content())
    }
    var body: some View {
        ScrollView {
            VStack(alignment: .leading, spacing: max(th.gap, 6)) {
                if let e = client.error { Text(e).font(th.font(14)).foregroundColor(th.off) }
                content
            }
            .frame(maxWidth: 900, alignment: .leading)
            .padding(12)
            .frame(maxWidth: .infinity)
        }
        .background(th.bg.ignoresSafeArea())
        .navigationTitle(title)
        .navigationBarTitleDisplayMode(.inline)
        .toolbarBackground(th.bg, for: .navigationBar)
    }
}

/// Linhas de `0` e `1` como imagem, com a margem branca que os leitores pedem.
func qrImage(_ rows: [String]) -> UIImage {
    let n = rows.count + 8
    let k = 1 + 720 / n
    let f = UIGraphicsImageRendererFormat()
    f.scale = 1
    return UIGraphicsImageRenderer(size: CGSize(width: n * k, height: n * k), format: f).image { c in
        UIColor.white.setFill()
        c.fill(CGRect(x: 0, y: 0, width: n * k, height: n * k))
        UIColor.black.setFill()
        for (y, row) in rows.enumerated() {
            for (x, bit) in row.enumerated() where bit == "1" {
                c.fill(CGRect(x: (x + 4) * k, y: (y + 4) * k, width: k, height: k))
            }
        }
    }
}

/// Câmera para o QR Code de um convite. As imagens não saem do aparelho.
struct Scanner: UIViewControllerRepresentable {
    let found: (String) -> Void
    let failed: (String) -> Void

    func makeUIViewController(context: Context) -> Camera {
        let c = Camera()
        (c.found, c.failed) = (found, failed)
        return c
    }
    func updateUIViewController(_ c: Camera, context: Context) {}

    final class Camera: UIViewController, AVCaptureMetadataOutputObjectsDelegate {
        var found: ((String) -> Void)?
        var failed: ((String) -> Void)?
        private let session = AVCaptureSession()
        private var layer: AVCaptureVideoPreviewLayer?

        override func viewDidLoad() {
            super.viewDidLoad()
            view.backgroundColor = .black
            AVCaptureDevice.requestAccess(for: .video) { ok in
                DispatchQueue.main.async { ok ? self.open() : self.failed?("Libere a câmera nos Ajustes do iPhone.") }
            }
        }

        private func open() {
            guard let d = AVCaptureDevice.default(for: .video), let i = try? AVCaptureDeviceInput(device: d), session.canAddInput(i) else {
                failed?("A câmera não abriu.")
                return
            }
            session.addInput(i)
            let out = AVCaptureMetadataOutput()
            session.addOutput(out)
            out.setMetadataObjectsDelegate(self, queue: .main)
            out.metadataObjectTypes = [.qr]
            let l = AVCaptureVideoPreviewLayer(session: session)
            l.videoGravity = .resizeAspectFill
            l.frame = view.bounds
            view.layer.addSublayer(l)
            layer = l
            DispatchQueue.global().async { self.session.startRunning() }
        }

        override func viewDidLayoutSubviews() {
            super.viewDidLayoutSubviews()
            layer?.frame = view.bounds
        }

        override func viewWillDisappear(_ animated: Bool) {
            super.viewWillDisappear(animated)
            DispatchQueue.global().async { self.session.stopRunning() }
        }

        func metadataOutput(_ o: AVCaptureMetadataOutput, didOutput all: [AVMetadataObject], from c: AVCaptureConnection) {
            // Só convites: outro QR Code não abre nada. O núcleo confere o resto.
            guard let s = (all.first as? AVMetadataMachineReadableCodeObject)?.stringValue, s.contains("join/") else { return }
            session.stopRunning()
            found?(s)
            found = nil
        }
    }
}

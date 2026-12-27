package com.malha.vpn

import android.Manifest
import android.app.Activity
import android.content.Intent
import android.net.Uri
import android.net.VpnService
import android.os.Build
import android.os.Bundle
import android.os.Handler
import android.os.Looper
import android.view.MotionEvent
import android.view.View
import android.view.WindowInsets
import android.widget.FrameLayout
import android.widget.LinearLayout
import android.widget.ScrollView
import org.json.JSONObject

/** Uma página. `build` desenha do zero; `load` busca o que só o servidor sabe. */
abstract class Page {
    abstract fun title(): String
    abstract fun Ui.build(box: LinearLayout, a: MainActivity)
    open fun load(a: MainActivity) {}
    /** Falso enquanto a pessoa digita: redesenhar apagaria o texto. */
    open val live get() = true
}

class MainActivity : Activity() {
    private val stack = ArrayList<Page>()
    private lateinit var root: LinearLayout
    private val watcher = { refresh() }
    private val main = Handler(Looper.getMainLooper())
    private var scrolls = HashMap<String, Int>()
    private var drawn = 0
    private var touching = false
    private val late = Runnable { render(false) }
    private val poll = object : Runnable {
        override fun run() {
            stack.last().load(this@MainActivity)
            main.postDelayed(this, 3000)
        }
    }

    override fun onCreate(state: Bundle?) {
        super.onCreate(state)
        root = LinearLayout(this)
        setContentView(root)
        // O Android 15 desenha atrás das barras do sistema: abre espaço para elas.
        root.setOnApplyWindowInsetsListener { v, i ->
            if (Build.VERSION.SDK_INT >= 30) {
                val b = i.getInsets(WindowInsets.Type.systemBars() or WindowInsets.Type.ime() or WindowInsets.Type.displayCutout())
                v.setPadding(b.left, b.top, b.right, b.bottom)
                WindowInsets.CONSUMED
            } else {
                @Suppress("DEPRECATION")
                v.setPadding(i.systemWindowInsetLeft, i.systemWindowInsetTop, i.systemWindowInsetRight, i.systemWindowInsetBottom)
                i
            }
        }
        stack.add(Home())
        Client.start(this)
        if (Build.VERSION.SDK_INT >= 33) requestPermissions(arrayOf(Manifest.permission.POST_NOTIFICATIONS), 9)
        handle(intent)
        render(true)
    }

    override fun onStart() {
        super.onStart()
        Client.watchers.add(watcher)
        Client.ask("visible", obj("on" to true))
        main.post(poll)
        render(true)
    }

    override fun onStop() {
        super.onStop()
        Client.watchers.remove(watcher)
        Client.reading = null
        Client.ask("visible", obj("on" to false))
        main.removeCallbacks(poll)
        main.removeCallbacks(late)
        touching = false
    }

    override fun onNewIntent(i: Intent) {
        super.onNewIntent(i)
        handle(i)
    }

    /** Um link só abre a prévia; entrar depende de um toque. */
    private fun handle(i: Intent) {
        val link = i.data?.takeIf { i.action == Intent.ACTION_VIEW && it.scheme == "malhavpn" }
        if (link != null) go(InvitePage(link.toString()))
        i.getStringExtra("chat")?.let { go(ChatPage(it)) }
        i.data = null
        i.removeExtra("chat")
    }

    fun go(p: Page) {
        stack.add(p)
        p.load(this)
        render(true)
    }

    /** Páginas da barra de baixo: não se empilham. */
    fun tab(p: Page) {
        while (stack.size > 1) stack.removeAt(stack.size - 1)
        if (p !is Home) stack.add(p)
        p.load(this)
        render(true)
    }

    fun back() {
        if (stack.size > 1) { stack.removeAt(stack.size - 1); render(true) } else finish()
    }

    @Deprecated("") override fun onBackPressed() = back()

    override fun onConfigurationChanged(c: android.content.res.Configuration) {
        super.onConfigurationChanged(c)
        render(true)
    }

    fun power(on: Boolean) {
        if (!on) return Client.ask("power", obj("on" to false))
        // O Android mostra o próprio pedido de permissão na primeira vez.
        val consent = VpnService.prepare(this)
        if (consent != null) startActivityForResult(consent, ASK_VPN) else MalhaService.turnOn(this)
    }

    fun scan() = startActivityForResult(Intent(this, ScanActivity::class.java), ASK_SCAN)

    fun save(name: String, text: String) {
        saving = text
        val i = Intent(Intent.ACTION_CREATE_DOCUMENT).addCategory(Intent.CATEGORY_OPENABLE)
            .setType("application/json").putExtra(Intent.EXTRA_TITLE, name)
        startActivityForResult(i, ASK_SAVE)
    }

    fun pick(done: (String) -> Unit) {
        picked = done
        val i = Intent(Intent.ACTION_OPEN_DOCUMENT).addCategory(Intent.CATEGORY_OPENABLE).setType("*/*")
        startActivityForResult(i, ASK_OPEN)
    }

    private var saving: String? = null
    private var picked: ((String) -> Unit)? = null

    override fun onActivityResult(code: Int, result: Int, data: Intent?) {
        super.onActivityResult(code, result, data)
        if (result != RESULT_OK) return
        val uri: Uri? = data?.data
        when (code) {
            ASK_VPN -> MalhaService.turnOn(this)
            ASK_SCAN -> data?.getStringExtra("link")?.let { go(InvitePage(it)) }
            ASK_SAVE -> uri?.let { u ->
                contentResolver.openOutputStream(u)?.use { it.write(saving.orEmpty().toByteArray()) }
                saving = null
            }
            ASK_OPEN -> uri?.let { u ->
                val text = contentResolver.openInputStream(u)?.use { it.readBytes().toString(Charsets.UTF_8) }
                text?.let { picked?.invoke(it) }
                picked = null
            }
        }
    }

    fun share(text: String) = startActivity(
        Intent.createChooser(Intent(Intent.ACTION_SEND).setType("text/plain").putExtra(Intent.EXTRA_TEXT, text), null)
    )

    fun redraw() = render(true)

    /**
     * Atualização que ninguém pediu. Espera o dedo sair da tela: trocar as peças no meio
     * de um toque perderia o clique ou a rolagem.
     */
    fun refresh() {
        main.removeCallbacks(late)
        if (!touching) main.postDelayed(late, 150)
    }

    override fun dispatchTouchEvent(e: MotionEvent): Boolean {
        when (e.actionMasked) {
            MotionEvent.ACTION_DOWN -> { touching = true; main.removeCallbacks(late) }
            MotionEvent.ACTION_UP, MotionEvent.ACTION_CANCEL -> {
                touching = false
                main.removeCallbacks(late)
                main.postDelayed(late, 800)
            }
        }
        return super.dispatchTouchEvent(e)
    }

    private fun render(force: Boolean) {
        val p = stack.last()
        if (!force && !p.live) return
        val th = Theme(Client.view.optJSONObject("look"))
        val ui = Ui(this, th)
        val wide = resources.configuration.screenWidthDp >= 720 && p !is Home
        root.removeAllViews()
        root.setBackgroundColor(th.bg)
        window.statusBarColor = th.bg
        window.navigationBarColor = th.bg
        @Suppress("DEPRECATION")
        window.decorView.systemUiVisibility = if (th.light) View.SYSTEM_UI_FLAG_LIGHT_STATUS_BAR or
            View.SYSTEM_UI_FLAG_LIGHT_NAVIGATION_BAR else 0
        // Em tablets, as redes continuam à esquerda.
        if (wide) root.addView(pane(ui, stack.first(), false), LinearLayout.LayoutParams(0, -1, 2f))
        root.addView(pane(ui, p, true), LinearLayout.LayoutParams(0, -1, 3f))
        val at = System.identityHashCode(p)
        if (at != drawn) {
            // Só ao trocar de página; atualizar números não pode piscar.
            drawn = at
            val v = root.getChildAt(root.childCount - 1)
            v.alpha = 0f
            v.translationY = ui.dp(12).toFloat()
            v.animate().alpha(1f).translationY(0f).setDuration(160).start()
        }
    }

    private fun pane(ui: Ui, p: Page, main: Boolean): View = with(ui) {
        column().also { all ->
            val bar = row().apply { setPadding(dp(14), dp(10), dp(14), dp(10)) }
            if (main && stack.size > 1) {
                bar.addView(button("←") { back() }.apply { contentDescription = Client.t("Voltar", "Back") }, lp(-2, end = 10))
            }
            bar.addView(label(p.title(), 20, th.text, true), lp(weight = 1f))
            all.addView(bar)
            val body = column(12)
            val scroll = ScrollView(this@MainActivity).apply { addView(body); isFillViewport = true }
            // Largura de leitura confortável em telas grandes.
            val frame = FrameLayout(this@MainActivity)
            frame.addView(scroll, FrameLayout.LayoutParams(-1, -1))
            all.addView(frame, LinearLayout.LayoutParams(-1, 0, 1f))
            Client.error?.let { body.line(it, 14, th.off) }
            with(p) { ui.build(body, this@MainActivity) }
            val key = p.javaClass.name + p.title()
            scroll.post { scroll.scrollTo(0, scrolls[key] ?: 0) }
            scroll.setOnScrollChangeListener { _, _, y, _, _ -> scrolls[key] = y }
            if (main) all.addView(tabs(ui))
        }
    }

    private fun tabs(ui: Ui) = with(ui) {
        row().also { r ->
            r.setBackgroundColor(th.card)
            val now = stack.getOrNull(1) ?: stack[0]
            val chat = Client.t("Chat", "Chat") + if (Client.unread.isEmpty()) "" else " ●"
            listOf<Triple<String, Class<*>, () -> Page>>(
                Triple(Client.t("Redes", "Networks"), Home::class.java) { Home() },
                Triple(Client.t("Servidores", "Servers"), ServersPage::class.java) { ServersPage() },
                Triple(chat, ChatsPage::class.java) { ChatsPage() },
                Triple(Client.t("Ajustes", "Settings"), SettingsPage::class.java) { SettingsPage() },
            ).forEach { (name, kind, page) ->
                val on = kind.isInstance(now)
                r.addView(label(name, 13, if (on) th.accent else th.dim, on).apply {
                    gravity = android.view.Gravity.CENTER
                    minHeight = dp(56)
                    isSelected = on
                    setOnClickListener { tab(page()) }
                }, lp(weight = 1f))
            }
        }
    }

    private companion object {
        const val ASK_VPN = 1
        const val ASK_SCAN = 2
        const val ASK_SAVE = 3
        const val ASK_OPEN = 4
    }
}

/** `Reply` do servidor: `{"Status": {...}}` devolve o conteúdo. */
fun Any?.reply(kind: String): Any? = (this as? JSONObject)?.opt(kind)

package com.malha.vpn

import android.animation.LayoutTransition
import android.app.AlertDialog
import android.content.ClipData
import android.content.ClipboardManager
import android.content.Context
import android.content.res.ColorStateList
import android.graphics.Bitmap
import android.graphics.Color
import android.graphics.Typeface
import android.graphics.drawable.GradientDrawable
import android.graphics.drawable.RippleDrawable
import android.text.InputType
import android.view.Gravity
import android.view.View
import android.view.ViewGroup.LayoutParams.MATCH_PARENT
import android.view.ViewGroup.LayoutParams.WRAP_CONTENT
import android.widget.EditText
import android.widget.LinearLayout
import android.widget.ScrollView
import android.widget.Switch
import android.widget.TextView
import org.json.JSONObject

/** Tema vindo do núcleo, o mesmo do desktop: um tema copiado lá funciona aqui. */
class Theme(look: JSONObject?) {
    private val colors = look?.optJSONObject("colors")
    private val scale = (look?.optInt("text", 100) ?: 100) / 100f
    val radius = look?.optInt("radius", 8) ?: 8
    val light = look?.optBoolean("light") ?: false
    val font: String = look?.optString("font").orEmpty()
    val title: String = look?.text("title") ?: "Malha"
    val subtitle: String = look?.text("subtitle") ?: "VPN"
    val gap = look?.optInt("gap", 8) ?: 8
    val showOffline = look?.optBoolean("show_offline", true) ?: true
    val showMemberIp = look?.optBoolean("show_member_ip", true) ?: true
    val showIp = look?.optBoolean("show_ip", true) ?: true
    val showSignal = look?.optBoolean("show_signal", true) ?: true
    val showStar = look?.optBoolean("show_star", true) ?: true

    private fun c(k: String, fallback: Int): Int =
        try { Color.parseColor(colors?.optString(k)) } catch (_: Exception) { fallback }

    val bg = c("bg", 0xFF0E1621.toInt())
    val card = c("card", 0xFF252E3D.toInt())
    val header = c("header", card)
    val hover = c("hover", 0xFF2F5580.toInt())
    val border = c("border", 0xFF3A4656.toInt())
    val text = c("text", Color.WHITE)
    val dim = c("dim", 0xFF93A0AE.toInt())
    val accent = c("accent", 0xFF40A2B5.toInt())
    val status = c("status", 0xFF3992A2.toInt())
    val power = c("power", 0xFF21A5BE.toInt())
    val ring = c("ring", 0xFF6B7886.toInt())
    val off = c("off", 0xFFB8434D.toInt())
    val warn = c("warn", 0xFFD0902F.toInt())
    val button = c("button", 0xFF3A6EA5.toInt())
    val buttonText = c("button_text", Color.WHITE)
    val field = c("field", bg)

    fun sp(size: Int) = size * scale
}

/** Campo de um formulário. */
sealed class Field(val label: String) {
    class Text(label: String, val value: String = "", val secret: Boolean = false, val lines: Int = 1) : Field(label)
    class Choice(label: String, val options: List<String>, val at: Int = 0) : Field(label)
}

/** Peças da tela, sobre as Views do próprio Android: sem bibliotecas, pouca memória. */
class Ui(val c: Context, val th: Theme) {
    private val density = c.resources.displayMetrics.density
    fun dp(v: Int) = (v * density).toInt()

    private val face: Typeface =
        if (th.font.isEmpty()) Typeface.DEFAULT else Typeface.create(th.font, Typeface.NORMAL)

    fun box(color: Int, radius: Int = th.radius, line: Int = 0) = GradientDrawable().apply {
        setColor(color)
        cornerRadius = dp(radius).toFloat()
        if (line != 0) setStroke(dp(1), line)
    }

    fun column(pad: Int = 0) = LinearLayout(c).apply {
        orientation = LinearLayout.VERTICAL
        setPadding(dp(pad), dp(pad), dp(pad), dp(pad))
    }

    fun row() = LinearLayout(c).apply {
        orientation = LinearLayout.HORIZONTAL
        gravity = Gravity.CENTER_VERTICAL
    }

    fun card(parent: LinearLayout, build: LinearLayout.() -> Unit) = column(12).also {
        it.background = box(th.card, th.radius.coerceAtLeast(10))
        it.layoutTransition = LayoutTransition()
        it.build()
        parent.addView(it, lp(bottom = th.gap.coerceAtLeast(6)))
    }

    fun lp(w: Int = MATCH_PARENT, weight: Float = 0f, bottom: Int = 0, end: Int = 0) =
        LinearLayout.LayoutParams(if (weight > 0) 0 else w, WRAP_CONTENT, weight).apply {
            bottomMargin = dp(bottom)
            marginEnd = dp(end)
        }

    fun label(s: CharSequence, size: Int = 15, color: Int = th.text, bold: Boolean = false) = TextView(c).apply {
        text = s
        textSize = th.sp(size)
        setTextColor(color)
        typeface = if (bold) Typeface.create(face, Typeface.BOLD) else face
    }

    fun LinearLayout.line(s: CharSequence, size: Int = 15, color: Int = th.text, bold: Boolean = false) =
        label(s, size, color, bold).also { addView(it, lp(bottom = 4)) }

    fun LinearLayout.pair(k: String, v: String) = row().also {
        it.addView(label(k, 14, th.dim), lp(weight = 2f))
        it.addView(label(v, 14).apply { setTextIsSelectable(true) }, lp(weight = 3f))
        addView(it, lp(bottom = 4))
    }

    /** Área de toque de 48dp, como o Android recomenda. */
    fun button(s: String, primary: Boolean = false, click: () -> Unit) = label(s, 15, th.buttonText, true).apply {
        gravity = Gravity.CENTER
        minHeight = dp(48)
        minWidth = dp(64)
        setPadding(dp(16), dp(8), dp(16), dp(8))
        val shape = box(if (primary) th.button else th.hover, th.radius.coerceAtMost(24))
        background = RippleDrawable(ColorStateList.valueOf(0x40FFFFFF), shape, null)
        isFocusable = true
        setOnClickListener { click() }
    }

    fun LinearLayout.buttons(vararg b: Pair<String, () -> Unit>) {
        // Até três por linha; os outros descem.
        b.toList().chunked(if (resources.configuration.screenWidthDp >= 600) 4 else 2).forEach { group ->
            val r = row()
            group.forEach { (s, f) -> r.addView(button(s, click = f), lp(weight = 1f, end = 6)) }
            addView(r, lp(bottom = 6))
        }
    }

    fun LinearLayout.toggle(s: String, on: Boolean, set: (Boolean) -> Unit) = Switch(c).also {
        it.text = s
        it.textSize = th.sp(15)
        it.typeface = face
        it.setTextColor(th.text)
        it.minHeight = dp(48)
        it.isChecked = on
        it.setOnCheckedChangeListener { _, v -> set(v) }
        addView(it, lp())
    }

    fun input(f: Field.Text) = EditText(c).apply {
        setText(f.value)
        setTextColor(th.text)
        setHintTextColor(th.dim)
        textSize = th.sp(15)
        background = box(th.field, th.radius.coerceAtMost(12), th.border)
        setPadding(dp(12), dp(10), dp(12), dp(10))
        inputType = when {
            f.secret -> InputType.TYPE_CLASS_TEXT or InputType.TYPE_TEXT_VARIATION_PASSWORD
            f.lines > 1 -> InputType.TYPE_CLASS_TEXT or InputType.TYPE_TEXT_FLAG_MULTI_LINE or
                InputType.TYPE_TEXT_FLAG_NO_SUGGESTIONS
            else -> InputType.TYPE_CLASS_TEXT or InputType.TYPE_TEXT_FLAG_NO_SUGGESTIONS
        }
        if (f.lines > 1) { minLines = f.lines; gravity = Gravity.TOP }
        contentDescription = f.label
    }

    /**
     * Formulário numa janela. Os valores chegam na ordem dos campos (uma escolha chega
     * como o seu índice). Fecha só quando der certo.
     */
    fun form(
        title: String,
        text: String?,
        fields: List<Field>,
        ok: String = "OK",
        submit: (List<String>, (Result<Any?>) -> Unit) -> Unit,
    ) {
        val body = column(18)
        text?.let { body.line(it, 14, th.dim) }
        val read = fields.map { f ->
            body.line(f.label, 13, th.dim)
            when (f) {
                is Field.Text -> input(f).let { e ->
                    body.addView(e, lp(bottom = 10));
                    { e.text.toString() }
                }
                is Field.Choice -> {
                    var at = f.at
                    val r = row()
                    val views = f.options.map { o -> label(o, 14).apply { gravity = Gravity.CENTER; minHeight = dp(44) } }
                    val paint = {
                        views.forEachIndexed { i, v ->
                            v.background = box(if (i == at) th.button else th.field, 8)
                            v.setTextColor(if (i == at) th.buttonText else th.text)
                            v.isSelected = i == at
                        }
                    }
                    views.forEachIndexed { i, v ->
                        v.setOnClickListener { at = i; paint() }
                        r.addView(v, lp(weight = 1f, end = 4))
                    }
                    paint()
                    body.addView(r, lp(bottom = 10));
                    { at.toString() }
                }
            }
        }
        val error = body.line("", 14, th.off).apply { visibility = View.GONE }
        val dialog = AlertDialog.Builder(c).setTitle(title).setView(ScrollView(c).apply { addView(body) })
            .setPositiveButton(ok, null).setNegativeButton(Client.t("Cancelar", "Cancel"), null).create()
        dialog.show()
        dialog.window?.setBackgroundDrawable(box(th.bg, 16, th.border))
        dialog.getButton(AlertDialog.BUTTON_NEGATIVE).setTextColor(th.dim)
        dialog.getButton(AlertDialog.BUTTON_POSITIVE).apply {
            setTextColor(th.accent)
            setOnClickListener {
                isEnabled = false
                error.visibility = View.GONE
                submit(read.map { it() }) { r ->
                    isEnabled = true
                    r.onSuccess { if (dialog.isShowing) dialog.dismiss() }
                    r.onFailure { error.text = it.message; error.visibility = View.VISIBLE }
                }
            }
        }
    }

    fun confirm(question: String, yes: String, act: ((Result<Any?>) -> Unit) -> Unit) =
        form(Client.t("Confirmar", "Confirm"), question, emptyList(), yes) { _, done -> act(done) }

    fun copy(s: String) = c.getSystemService(ClipboardManager::class.java)
        .setPrimaryClip(ClipData.newPlainText("Malha", s))

    companion object {
        /** Linhas de `0` e `1` como imagem, com a margem branca que os leitores pedem. */
        fun qr(rows: List<String>): Bitmap {
            val n = rows.size + 8
            val px = IntArray(n * n) { Color.WHITE }
            rows.forEachIndexed { y, r ->
                r.forEachIndexed { x, bit -> if (bit == '1') px[(y + 4) * n + x + 4] = Color.BLACK }
            }
            val k = 1 + 720 / n
            return Bitmap.createScaledBitmap(Bitmap.createBitmap(px, n, n, Bitmap.Config.ARGB_8888), n * k, n * k, false)
        }
    }
}

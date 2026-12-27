package com.malha.vpn

import android.content.Context
import java.nio.ByteBuffer

/** Núcleo em Rust (`crates/mobile/src/android.rs`). Só [Client] fala com ele. */
object Core {
    init { System.loadLibrary("malha_mobile") }

    @JvmStatic external fun init(context: Context)
    /** Lança IllegalStateException com o motivo se não puder iniciar. */
    @JvmStatic external fun start(config: String, dir: String, device: String): Long
    /** Devolve o motivo da recusa, ou nulo. */
    @JvmStatic external fun send(session: Long, json: String): String?
    @JvmStatic external fun next(session: Long, waitMs: Int): String?
    @JvmStatic external fun stop(session: Long)
    @JvmStatic external fun scan(width: Int, height: Int, stride: Int, luma: ByteBuffer): String?
}

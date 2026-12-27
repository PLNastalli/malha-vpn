package com.malha.vpn

import android.content.Context
import android.security.keystore.KeyGenParameterSpec
import android.security.keystore.KeyProperties
import android.util.AtomicFile
import java.io.File
import java.security.KeyStore
import javax.crypto.Cipher
import javax.crypto.KeyGenerator
import javax.crypto.SecretKey
import javax.crypto.spec.GCMParameterSpec

/**
 * A configuração, que contém as chaves do aparelho e das redes, cifrada com uma chave
 * que nunca sai do Android Keystore.
 */
class Vault(context: Context) {
    private val file = AtomicFile(File(context.noBackupFilesDir, "malha.cofre"))

    private fun key(): SecretKey {
        val store = KeyStore.getInstance("AndroidKeyStore").apply { load(null) }
        (store.getKey(ALIAS, null) as? SecretKey)?.let { return it }
        // Havendo dados, uma chave nova só esconderia o problema.
        check(!file.baseFile.exists()) { "a chave que protege seus dados sumiu do aparelho" }
        val spec = KeyGenParameterSpec.Builder(
            ALIAS, KeyProperties.PURPOSE_ENCRYPT or KeyProperties.PURPOSE_DECRYPT
        )
            .setBlockModes(KeyProperties.BLOCK_MODE_GCM)
            .setEncryptionPaddings(KeyProperties.ENCRYPTION_PADDING_NONE)
            .setKeySize(256)
            .build()
        return KeyGenerator.getInstance(KeyProperties.KEY_ALGORITHM_AES, "AndroidKeyStore")
            .apply { init(spec) }.generateKey()
    }

    /** Vazio num aparelho novo. */
    fun load(): String {
        if (!file.baseFile.exists()) return ""
        val data = file.readFully()
        val cipher = Cipher.getInstance(MODE)
        cipher.init(Cipher.DECRYPT_MODE, key(), GCMParameterSpec(128, data, 0, IV))
        return String(cipher.doFinal(data, IV, data.size - IV), Charsets.UTF_8)
    }

    fun save(text: String) {
        val cipher = Cipher.getInstance(MODE)
        cipher.init(Cipher.ENCRYPT_MODE, key())
        val out = file.startWrite()
        try {
            out.write(cipher.iv)
            out.write(cipher.doFinal(text.toByteArray(Charsets.UTF_8)))
            file.finishWrite(out)
        } catch (e: Exception) {
            file.failWrite(out)
            throw e
        }
    }

    private companion object {
        const val ALIAS = "malha"
        const val MODE = "AES/GCM/NoPadding"
        const val IV = 12
    }
}

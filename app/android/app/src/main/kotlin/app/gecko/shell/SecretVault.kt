package app.gecko.shell

import android.content.Context
import android.security.keystore.KeyGenParameterSpec
import android.security.keystore.KeyProperties
import android.util.Base64
import io.flutter.plugin.common.MethodCall
import io.flutter.plugin.common.MethodChannel
import java.security.KeyStore
import javax.crypto.Cipher
import javax.crypto.KeyGenerator
import javax.crypto.SecretKey
import javax.crypto.spec.GCMParameterSpec

/**
 * Package secrets (passwords, tokens) for the `app.gecko/secrets` channel.
 * Values are encrypted with AES-GCM under a key that lives in the Android
 * keystore and never leaves it; only the ciphertext is stored, in private
 * shared preferences.
 */
class SecretVault(context: Context) : MethodChannel.MethodCallHandler {
    private val prefs = context.getSharedPreferences("gecko-secrets", Context.MODE_PRIVATE)

    private fun key(): SecretKey {
        val ks = KeyStore.getInstance("AndroidKeyStore").apply { load(null) }
        (ks.getEntry(ALIAS, null) as? KeyStore.SecretKeyEntry)?.let { return it.secretKey }
        val gen = KeyGenerator.getInstance(KeyProperties.KEY_ALGORITHM_AES, "AndroidKeyStore")
        gen.init(
            KeyGenParameterSpec.Builder(ALIAS, KeyProperties.PURPOSE_ENCRYPT or KeyProperties.PURPOSE_DECRYPT)
                .setBlockModes(KeyProperties.BLOCK_MODE_GCM)
                .setEncryptionPaddings(KeyProperties.ENCRYPTION_PADDING_NONE)
                .setKeySize(256)
                .build()
        )
        return gen.generateKey()
    }

    fun write(name: String, value: String) {
        val cipher = Cipher.getInstance(TRANSFORM)
        cipher.init(Cipher.ENCRYPT_MODE, key())
        val sealed = cipher.iv + cipher.doFinal(value.toByteArray(Charsets.UTF_8))
        prefs.edit().putString(name, Base64.encodeToString(sealed, Base64.NO_WRAP)).apply()
    }

    fun read(name: String): String? {
        val stored = prefs.getString(name, null) ?: return null
        return try {
            val sealed = Base64.decode(stored, Base64.NO_WRAP)
            val cipher = Cipher.getInstance(TRANSFORM)
            cipher.init(Cipher.DECRYPT_MODE, key(), GCMParameterSpec(128, sealed, 0, IV_BYTES))
            String(cipher.doFinal(sealed, IV_BYTES, sealed.size - IV_BYTES), Charsets.UTF_8)
        } catch (e: Exception) {
            // The key was reset (a restore to a new phone): the secret is gone.
            prefs.edit().remove(name).apply()
            null
        }
    }

    /** Every secret of package [pkg] (stored as `<pkg>/<name>`), by name. */
    fun allFor(pkg: String): Map<String, String> {
        val prefix = "$pkg/"
        return prefs.all.keys
            .filter { it.startsWith(prefix) }
            .mapNotNull { key -> read(key)?.let { key.removePrefix(prefix) to it } }
            .toMap()
    }

    override fun onMethodCall(call: MethodCall, result: MethodChannel.Result) {
        try {
            when (call.method) {
                "read" -> result.success(read(call.argument<String>("key")!!))
                "write" -> {
                    write(call.argument<String>("key")!!, call.argument<String>("value")!!)
                    result.success(null)
                }
                "delete" -> {
                    prefs.edit().remove(call.argument<String>("key")!!).apply()
                    result.success(null)
                }
                "clear" -> {
                    val prefix = call.argument<String>("prefix")!!
                    val edit = prefs.edit()
                    prefs.all.keys.filter { it.startsWith(prefix) }.forEach { edit.remove(it) }
                    edit.apply()
                    result.success(null)
                }
                else -> result.notImplemented()
            }
        } catch (e: Exception) {
            result.error("vault", e.message, null)
        }
    }

    companion object {
        private const val ALIAS = "gecko-package-secrets"
        private const val TRANSFORM = "AES/GCM/NoPadding"
        private const val IV_BYTES = 12
    }
}

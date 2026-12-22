package dev.luthesca.mobile.core.auth

import android.security.keystore.KeyGenParameterSpec
import android.security.keystore.KeyPermanentlyInvalidatedException
import android.security.keystore.KeyProperties
import android.util.Base64
import java.security.GeneralSecurityException
import java.security.KeyStore
import java.security.UnrecoverableKeyException
import javax.crypto.AEADBadTagException
import javax.crypto.Cipher
import javax.crypto.KeyGenerator
import javax.crypto.SecretKey
import javax.crypto.spec.GCMParameterSpec
import javax.inject.Inject
import javax.inject.Singleton

/**
 * Encrypts and decrypts sensitive strings (Bearer API keys) using an Android Keystore
 * AES-256-GCM symmetric key. Never stores raw key material outside the hardware/OS keystore.
 *
 * Failure semantics:
 * - Keystore operations are synchronized so two concurrent callers can never race key
 *   creation and end up with mismatched keys/ciphertext.
 * - A permanently invalidated keystore key is evicted so the next [encrypt] creates a fresh
 *   key, and a typed [CryptoException] with a user-safe message is thrown.
 * - [decryptOrThrow] never swallows failures: [ServerCredentialsStore] surfaces the error to
 *   the UI (instead of silently returning `null` and appearing disconnected with no reason).
 */
@Singleton
class CryptoManager @Inject constructor() {

    /** Typed keystore failure with a user-safe message (never includes key material). */
    class CryptoException(message: String, cause: Throwable? = null) : Exception(message, cause)

    private val keyStore: KeyStore = KeyStore.getInstance(KEYSTORE_PROVIDER).apply {
        load(null)
    }

    fun encrypt(plaintext: String): String {
        val key = try {
            getOrCreateSecretKey()
        } catch (e: KeyPermanentlyInvalidatedException) {
            invalidateKey()
            throw CryptoException(
                "Android Keystore key was invalidated; reconnect to store your API key again.",
                e,
            )
        } catch (e: GeneralSecurityException) {
            throw CryptoException("Could not access Android Keystore to save your API key.", e)
        }
        return try {
            val cipher = Cipher.getInstance(TRANSFORMATION)
            cipher.init(Cipher.ENCRYPT_MODE, key)
            val iv = cipher.iv
            val ciphertext = cipher.doFinal(plaintext.toByteArray(Charsets.UTF_8))
            val combined = ByteArray(1 + iv.size + ciphertext.size)
            combined[0] = iv.size.toByte()
            System.arraycopy(iv, 0, combined, 1, iv.size)
            System.arraycopy(ciphertext, 0, combined, 1 + iv.size, ciphertext.size)
            Base64.encodeToString(combined, Base64.NO_WRAP)
        } catch (e: KeyPermanentlyInvalidatedException) {
            invalidateKey()
            throw CryptoException(
                "Android Keystore key was invalidated; reconnect to store your API key again.",
                e,
            )
        } catch (e: GeneralSecurityException) {
            throw CryptoException("Could not encrypt your API key with Android Keystore.", e)
        }
    }

    /**
     * Decrypts a stored secret, throwing [CryptoException] with a user-safe explanation on
     * any keystore/decryption failure.
     */
    fun decryptOrThrow(encoded: String): String {
        val combined = try {
            Base64.decode(encoded, Base64.NO_WRAP)
        } catch (e: IllegalArgumentException) {
            throw CryptoException("Saved API key is malformed; reconnect with your API key.", e)
        }
        if (combined.size < 2) {
            throw CryptoException("Saved API key is malformed; reconnect with your API key.")
        }
        val ivLength = combined[0].toInt() and 0xFF
        if (combined.size <= 1 + ivLength) {
            throw CryptoException("Saved API key is malformed; reconnect with your API key.")
        }
        val iv = combined.copyOfRange(1, 1 + ivLength)
        val ciphertext = combined.copyOfRange(1 + ivLength, combined.size)
        val key = loadSecretKey()
            ?: throw CryptoException(
                "No Android Keystore key is available to decrypt the saved API key. Reconnect with your API key.",
            )
        return try {
            val cipher = Cipher.getInstance(TRANSFORMATION)
            cipher.init(Cipher.DECRYPT_MODE, key, GCMParameterSpec(GCM_TAG_BITS, iv))
            String(cipher.doFinal(ciphertext), Charsets.UTF_8)
        } catch (e: KeyPermanentlyInvalidatedException) {
            // Evict the invalid key so the next save can create a fresh one.
            invalidateKey()
            throw CryptoException(
                "Android Keystore key was invalidated (for example after a lock-screen change). Reconnect with your API key.",
                e,
            )
        } catch (e: AEADBadTagException) {
            throw CryptoException(
                "Saved API key could not be decrypted (the keystore key changed or the data is corrupted). Reconnect with your API key.",
                e,
            )
        } catch (e: GeneralSecurityException) {
            throw CryptoException("Saved API key could not be decrypted from Android Keystore.", e)
        }
    }

    /** Legacy nullable convenience; prefer [decryptOrThrow] so failures are surfaced. */
    fun decrypt(encoded: String): String? = runCatching { decryptOrThrow(encoded) }.getOrNull()

    @Synchronized
    private fun getOrCreateSecretKey(): SecretKey {
        loadSecretKey()?.let { return it }
        val keyGenerator = KeyGenerator.getInstance(
            KeyProperties.KEY_ALGORITHM_AES,
            KEYSTORE_PROVIDER,
        )
        val spec = KeyGenParameterSpec.Builder(
            KEY_ALIAS,
            KeyProperties.PURPOSE_ENCRYPT or KeyProperties.PURPOSE_DECRYPT,
        )
            .setBlockModes(KeyProperties.BLOCK_MODE_GCM)
            .setEncryptionPaddings(KeyProperties.ENCRYPTION_PADDING_NONE)
            .setKeySize(256)
            .build()
        keyGenerator.init(spec)
        return keyGenerator.generateKey()
    }

    /**
     * Loads the existing keystore key, returning `null` when it is absent or permanently
     * invalidated (in which case the unusable entry is evicted).
     */
    @Synchronized
    private fun loadSecretKey(): SecretKey? {
        return try {
            (keyStore.getEntry(KEY_ALIAS, null) as? KeyStore.SecretKeyEntry)?.secretKey
        } catch (e: KeyPermanentlyInvalidatedException) {
            invalidateKeyLocked()
            null
        } catch (e: UnrecoverableKeyException) {
            invalidateKeyLocked()
            null
        } catch (e: GeneralSecurityException) {
            null
        }
    }

    @Synchronized
    private fun invalidateKey() {
        invalidateKeyLocked()
    }

    private fun invalidateKeyLocked() {
        runCatching { keyStore.deleteEntry(KEY_ALIAS) }
    }

    private companion object {
        const val KEYSTORE_PROVIDER = "AndroidKeyStore"
        const val KEY_ALIAS = "luthesca_api_key_aes_gcm_v1"
        const val TRANSFORMATION = "AES/GCM/NoPadding"
        const val GCM_TAG_BITS = 128
    }
}

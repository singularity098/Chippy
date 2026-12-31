package io.github.singularity098.chippy

import android.security.keystore.KeyGenParameterSpec
import android.security.keystore.KeyProperties
import android.util.Log
import io.github.singularity098.chippy.core.Vault
import java.security.KeyStore
import javax.crypto.Cipher
import javax.crypto.KeyGenerator
import javax.crypto.SecretKey
import javax.crypto.spec.GCMParameterSpec

/**
 * Encrypts the network shares' logins (AES-GCM) with a key made in the
 * Android Keystore, which uses it for the app but never hands it out: the
 * file, itself in the app's private folder, can only be read by Chippy, on
 * this phone.
 */
class KeystoreVault : Vault {
    private companion object {
        const val STORE = "AndroidKeyStore"
        const val KEY = "network-shares"
        const val CIPHER = "AES/GCM/NoPadding"
        const val IV_BYTES = 12
        const val TAG_BITS = 128
    }

    /** The IV (made anew each time), then what it encrypted. */
    @Synchronized
    override fun seal(open: ByteArray): ByteArray? = try {
        encrypt(open, key() ?: newKey())
    } catch (e: Exception) {
        // A key gone bad (some phones lose them): what it encrypted is
        // lost already, a new one can still keep this.
        Log.w("chippy", "the key can't be used: making a new one", e)
        try {
            encrypt(open, newKey())
        } catch (e: Exception) {
            Log.e("chippy", "logins can't be encrypted", e)
            null
        }
    }

    @Synchronized
    override fun open(sealed: ByteArray): ByteArray? = try {
        key()?.let {
            val cipher = Cipher.getInstance(CIPHER)
            cipher.init(Cipher.DECRYPT_MODE, it, GCMParameterSpec(TAG_BITS, sealed, 0, IV_BYTES))
            cipher.doFinal(sealed, IV_BYTES, sealed.size - IV_BYTES)
        }
    } catch (e: Exception) {
        Log.w("chippy", "logins can't be decrypted", e)
        null
    }

    private fun encrypt(data: ByteArray, key: SecretKey): ByteArray {
        val cipher = Cipher.getInstance(CIPHER)
        cipher.init(Cipher.ENCRYPT_MODE, key)
        check(cipher.iv.size == IV_BYTES)
        return cipher.iv + cipher.doFinal(data)
    }

    private fun key(): SecretKey? {
        val store = KeyStore.getInstance(STORE).apply { load(null) }
        return store.getKey(KEY, null) as SecretKey?
    }

    /** (Takes the place of one there is.) */
    private fun newKey(): SecretKey {
        val use = KeyProperties.PURPOSE_ENCRYPT or KeyProperties.PURPOSE_DECRYPT
        val spec = KeyGenParameterSpec.Builder(KEY, use)
            .setBlockModes(KeyProperties.BLOCK_MODE_GCM)
            .setEncryptionPaddings(KeyProperties.ENCRYPTION_PADDING_NONE)
            .setKeySize(256)
            .build()
        return KeyGenerator.getInstance(KeyProperties.KEY_ALGORITHM_AES, STORE).run {
            init(spec)
            generateKey()
        }
    }
}

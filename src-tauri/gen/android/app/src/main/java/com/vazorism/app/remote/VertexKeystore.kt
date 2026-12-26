package com.vazorism.app.remote

import android.security.keystore.KeyGenParameterSpec
import android.security.keystore.KeyProperties
import android.util.Base64
import java.security.KeyFactory
import java.security.KeyPairGenerator
import java.security.KeyStore
import java.security.Signature
import java.security.spec.ECGenParameterSpec
import java.security.spec.X509EncodedKeySpec

/**
 * Hardware-backed ECDSA P-256 signing helper inside the main Vertex Android app (`com.vazorism.app`).
 * Private keys never leave Android Keystore.
 */
object VertexKeystore {
    private const val ANDROID_KEYSTORE = "AndroidKeyStore"
    private const val KEY_ALIAS = "vertex_remote_device_p256"

    private fun load(): KeyStore = KeyStore.getInstance(ANDROID_KEYSTORE).apply { load(null) }

    fun ensureDeviceKey() {
        val ks = load()
        if (ks.containsAlias(KEY_ALIAS)) return
        val kpg = KeyPairGenerator.getInstance(KeyProperties.KEY_ALGORITHM_EC, ANDROID_KEYSTORE)
        val spec = KeyGenParameterSpec.Builder(
            KEY_ALIAS,
            KeyProperties.PURPOSE_SIGN or KeyProperties.PURPOSE_VERIFY,
        )
            .setAlgorithmParameterSpec(ECGenParameterSpec("secp256r1"))
            .setDigests(KeyProperties.DIGEST_SHA256)
            .setUserAuthenticationRequired(false)
            .build()
        kpg.initialize(spec)
        kpg.generateKeyPair()
    }

    fun devicePublicKeySpkiB64(): String {
        ensureDeviceKey()
        val cert = load().getCertificate(KEY_ALIAS)
        return Base64.encodeToString(cert.publicKey.encoded, Base64.NO_WRAP)
    }

    fun signDerB64(message: ByteArray): String {
        ensureDeviceKey()
        val entry = load().getEntry(KEY_ALIAS, null) as KeyStore.PrivateKeyEntry
        val sig = Signature.getInstance("SHA256withECDSA").apply {
            initSign(entry.privateKey)
            update(message)
        }.sign()
        return Base64.encodeToString(sig, Base64.NO_WRAP)
    }

    fun verifyPcSignature(pcPubkeySpkiB64: String, message: ByteArray, sigB64: String): Boolean =
        try {
            val spkiBytes = Base64.decode(pcPubkeySpkiB64.trim(), Base64.DEFAULT)
            val pubKey = KeyFactory.getInstance("EC").generatePublic(X509EncodedKeySpec(spkiBytes))
            val sigBytes = Base64.decode(sigB64.trim(), Base64.DEFAULT)
            Signature.getInstance("SHA256withECDSA").run {
                initVerify(pubKey)
                update(message)
                verify(sigBytes)
            }
        } catch (_: Exception) {
            false
        }
}

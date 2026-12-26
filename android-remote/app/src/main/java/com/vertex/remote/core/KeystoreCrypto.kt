package com.vertex.remote.core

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
 * Manages the device ECDSA P-256 signing keypair inside Android Keystore.
 * The private key never leaves hardware-backed / TEE Keystore storage.
 */
object KeystoreCrypto {
    private const val ANDROID_KEYSTORE = "AndroidKeyStore"
    private const val KEY_ALIAS = "vertex_remote_device_p256"

    private fun loadKeyStore(): KeyStore =
        KeyStore.getInstance(ANDROID_KEYSTORE).apply { load(null) }

    fun ensureDeviceKey(): Unit {
        val ks = loadKeyStore()
        if (ks.containsAlias(KEY_ALIAS)) return

        val kpg = KeyPairGenerator.getInstance(KeyProperties.KEY_ALGORITHM_EC, ANDROID_KEYSTORE)
        val spec = KeyGenParameterSpec.Builder(
            KEY_ALIAS,
            KeyProperties.PURPOSE_SIGN or KeyProperties.PURPOSE_VERIFY,
        )
            .setAlgorithmParameterSpec(ECGenParameterSpec("secp256r1"))
            .setDigests(KeyProperties.DIGEST_SHA256)
            .setUserAuthenticationRequired(false) // Needed for lock/stats from widget without screen prompt
            .build()
        kpg.initialize(spec)
        kpg.generateKeyPair()
    }

    /** Base64 SPKI DER public key (matches Rust `p256` `to_public_key_der`). */
    fun devicePublicKeySpkiB64(): String {
        ensureDeviceKey()
        val cert = loadKeyStore().getCertificate(KEY_ALIAS)
        return Base64.encodeToString(cert.publicKey.encoded, Base64.NO_WRAP)
    }

    /** Sign canonical bytes with SHA256withECDSA, returning base64 ASN.1 DER signature. */
    fun signDerB64(message: ByteArray): String {
        ensureDeviceKey()
        val entry = loadKeyStore().getEntry(KEY_ALIAS, null) as KeyStore.PrivateKeyEntry
        val sig = Signature.getInstance("SHA256withECDSA").apply {
            initSign(entry.privateKey)
            update(message)
        }.sign()
        return Base64.encodeToString(sig, Base64.NO_WRAP)
    }

    /** Verify a PC ack/stats signature against the pinned PC SPKI DER public key. */
    fun verifyPcSignature(pcPubkeySpkiB64: String, message: ByteArray, sigB64: String): Boolean {
        return try {
            val spkiBytes = Base64.decode(pcPubkeySpkiB64.trim(), Base64.DEFAULT)
            val keySpec = X509EncodedKeySpec(spkiBytes)
            val pubKey = KeyFactory.getInstance("EC").generatePublic(keySpec)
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
}

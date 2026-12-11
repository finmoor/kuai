package io.github.finmoor.kuai

import android.security.keystore.KeyGenParameterSpec
import android.security.keystore.KeyProperties
import io.github.finmoor.kuai.core.CoreException
import io.github.finmoor.kuai.core.KeySigner
import java.math.BigInteger
import java.security.KeyPairGenerator
import java.security.KeyStore
import java.security.Signature
import java.security.interfaces.ECPublicKey
import java.security.spec.ECGenParameterSpec

/** 此手机的密钥：安卓密钥库里的 P-256，私钥导不出来，签名在密钥库里做。 */
class StoreKey : KeySigner {
    private fun entry(): KeyStore.PrivateKeyEntry {
        val store = KeyStore.getInstance(PROVIDER).apply { load(null) }
        if (!store.containsAlias(ALIAS)) {
            val spec = KeyGenParameterSpec.Builder(ALIAS, KeyProperties.PURPOSE_SIGN)
                .setAlgorithmParameterSpec(ECGenParameterSpec("secp256r1"))
                .setDigests(KeyProperties.DIGEST_SHA256)
                .build()
            KeyPairGenerator.getInstance(KeyProperties.KEY_ALGORITHM_EC, PROVIDER).apply {
                initialize(spec)
                generateKeyPair()
            }
        }
        return store.getEntry(ALIAS, null) as KeyStore.PrivateKeyEntry
    }

    override fun publicPoint(): ByteArray = guard {
        val w = (entry().certificate.publicKey as ECPublicKey).w
        byteArrayOf(4) + w.affineX.fixed() + w.affineY.fixed()
    }

    override fun sign(data: ByteArray): ByteArray = guard {
        Signature.getInstance("SHA256withECDSA").run {
            initSign(entry().privateKey)
            update(data)
            sign()
        }
    }

    private fun <T> guard(block: () -> T): T = try {
        block()
    } catch (e: Exception) {
        throw CoreException.Failed(e.toString())
    }

    /** 坐标写成 32 字节（去掉符号位、不足的前面补 0）。 */
    private fun BigInteger.fixed(): ByteArray {
        val bytes = toByteArray().dropWhile { it == 0.toByte() }.toByteArray()
        return ByteArray(32 - bytes.size) + bytes
    }

    companion object {
        private const val PROVIDER = "AndroidKeyStore"
        private const val ALIAS = "kuai-phone"
    }
}

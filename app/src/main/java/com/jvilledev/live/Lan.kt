package com.jvilledev.live

import java.io.IOException
import java.net.DatagramPacket
import java.net.DatagramSocket
import java.net.HttpURLConnection
import java.net.InetAddress
import java.net.NetworkInterface
import java.net.SocketTimeoutException
import java.net.URL
import java.security.MessageDigest
import java.security.SecureRandom
import java.security.cert.CertificateException
import java.security.cert.X509Certificate
import javax.net.ssl.HttpsURLConnection
import javax.net.ssl.SSLContext
import javax.net.ssl.SSLSocketFactory
import javax.net.ssl.X509TrustManager
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.withContext
import org.json.JSONException
import org.json.JSONObject

/** A PC that answered the search. */
data class Pc(val name: String, val host: String, val port: Int)

private const val DISCOVERY_PORT = 47803
private const val QUESTION = "LIVE_DISCOVER 1"

/** Ask the local network who is running Live. */
suspend fun discover(): List<Pc> = withContext(Dispatchers.IO) {
    val found = LinkedHashMap<String, Pc>()
    try {
        DatagramSocket().use { socket ->
            socket.broadcast = true
            val question = QUESTION.toByteArray()
            for (address in broadcastAddresses()) {
                runCatching { socket.send(DatagramPacket(question, question.size, address, DISCOVERY_PORT)) }
            }
            val deadline = System.nanoTime() + 1_500_000_000
            val buffer = ByteArray(512)
            while (System.nanoTime() < deadline && found.size < 16) {
                socket.soTimeout = ((deadline - System.nanoTime()) / 1_000_000).toInt().coerceAtLeast(1)
                val packet = DatagramPacket(buffer, buffer.size)
                socket.receive(packet)
                val host = packet.address.hostAddress ?: continue
                parseReply(String(packet.data, 0, packet.length), host)?.let { found[host] = it }
            }
        }
    } catch (_: SocketTimeoutException) {
        // Nobody else is going to answer.
    } catch (_: IOException) {
        // No network: nothing found.
    }
    found.values.toList()
}

private fun broadcastAddresses(): List<InetAddress> =
    NetworkInterface.getNetworkInterfaces().asSequence()
        .filter { it.isUp && !it.isLoopback }
        .flatMap { it.interfaceAddresses.asSequence() }
        .mapNotNull { it.broadcast }
        .plus(InetAddress.getByName("255.255.255.255"))
        .distinct()
        .toList()

fun parseReply(text: String, host: String): Pc? = try {
    val reply = JSONObject(text)
    val port = reply.getInt("port")
    if (reply.getInt("live") == 1 && port in 1..65535) Pc(reply.getString("name").take(64), host, port) else null
} catch (_: JSONException) {
    null
}

fun sha256(vararg parts: ByteArray): ByteArray =
    MessageDigest.getInstance("SHA-256").run {
        parts.forEach(::update)
        digest()
    }

fun ByteArray.hex() = joinToString("") { "%02x".format(it) }

fun String.unhex() = chunked(2).map { it.toInt(16).toByte() }.toByteArray()

/**
 * The number shown on both screens. It depends on the certificate each side sees, so it differs if
 * someone sits in between; the phone commits to its nonce first, so the number cannot be forced.
 */
fun verificationCode(certificate: ByteArray, clientNonce: ByteArray, serverNonce: ByteArray): String {
    val number = sha256(certificate, clientNonce, serverNonce).take(4)
        .fold(0L) { all, byte -> all shl 8 or (byte.toLong() and 0xff) }
    return "%06d".format(number % 1_000_000)
}

/**
 * TLS with Live, whose certificate is self-signed: what identifies the PC is its fingerprint. With
 * no [pin] any certificate is accepted and reported, which is only for pairing.
 */
fun pinnedTls(pin: String?, seen: (ByteArray) -> Unit = {}): Pair<SSLSocketFactory, X509TrustManager> {
    val trust = object : X509TrustManager {
        override fun checkClientTrusted(chain: Array<X509Certificate>, authType: String) =
            throw CertificateException("not a server")

        override fun checkServerTrusted(chain: Array<X509Certificate>, authType: String) {
            val fingerprint = sha256(chain.first().encoded)
            if (pin != null && fingerprint.hex() != pin) throw CertificateException("another certificate")
            seen(fingerprint)
        }

        override fun getAcceptedIssuers(): Array<X509Certificate> = emptyArray()
    }
    val context = SSLContext.getInstance("TLS").apply { init(null, arrayOf(trust), null) }
    return context.socketFactory to trust
}

fun secureConnection(url: URL, pin: String?, seen: (ByteArray) -> Unit = {}): HttpURLConnection =
    (url.openConnection() as HttpsURLConnection).apply {
        sslSocketFactory = pinnedTls(pin, seen).first
        // The certificate is pinned, so the address it is reached at says nothing more.
        setHostnameVerifier { _, _ -> true }
    }

/** One request to join a PC: [code] is to be compared with the one on its screen. */
class PairingRequest private constructor(
    private val pc: Pc,
    private val id: String,
    private val clientNonce: ByteArray,
    private val pin: String,
    val code: String,
) {
    /** Waits for the answer on the PC. */
    suspend fun accept(): Connection {
        val body = JSONObject().put("pairing_id", id).put("client_nonce", clientNonce.hex())
        val reply = post(pc, "finish", body, pin, timeout = 70_000)
        return Connection(pc.host, pc.port, reply.text("token"), pin)
    }

    companion object {
        suspend fun start(pc: Pc, device: String): PairingRequest {
            val clientNonce = ByteArray(16).also(SecureRandom()::nextBytes)
            var certificate: ByteArray? = null
            val body = JSONObject().put("device", device).put("commit", sha256(clientNonce).hex())
            val reply = post(pc, "start", body, pin = null, timeout = 10_000) { certificate = it }
            val seen = certificate ?: throw StudioException("Live did not identify itself.")
            val serverNonce = runCatching { reply.text("server_nonce").unhex() }
                .getOrElse { throw StudioException(NOT_UNDERSTOOD) }
            val code = verificationCode(seen, clientNonce, serverNonce)
            return PairingRequest(pc, reply.text("pairing_id"), clientNonce, seen.hex(), code)
        }

        private fun JSONObject.text(key: String) =
            optString(key).ifEmpty { throw StudioException(NOT_UNDERSTOOD) }

        private suspend fun post(
            pc: Pc,
            step: String,
            body: JSONObject,
            pin: String?,
            timeout: Int,
            seen: (ByteArray) -> Unit = {},
        ): JSONObject = withContext(Dispatchers.IO) {
            try {
                val connection = secureConnection(URL("https", pc.host, pc.port, "/pair/$step"), pin, seen)
                try {
                    val (status, text) = connection.postJson(body.toString(), timeout)
                    when (status) {
                        200 -> JSONObject(text)
                        403 -> throw StudioException("The PC rejected the request.")
                        408 -> throw StudioException("Nobody answered on the PC.")
                        409 -> throw StudioException("Another phone is waiting on the PC. Try again.")
                        429 -> throw StudioException("Wait a few seconds and try again.")
                        else -> throw StudioException("Live answered with HTTP $status.")
                    }
                } finally {
                    connection.disconnect()
                }
            } catch (_: IOException) {
                throw StudioException("Lost the connection to ${pc.name}.")
            } catch (_: JSONException) {
                throw StudioException(NOT_UNDERSTOOD)
            }
        }
    }
}

const val NOT_UNDERSTOOD = "Live sent an answer this app does not understand."

/** Sends JSON and returns the status with the body, which is empty unless the status is 200. */
fun HttpURLConnection.postJson(body: String, timeout: Int, token: String? = null): Pair<Int, String> {
    requestMethod = "POST"
    connectTimeout = 3_000
    readTimeout = timeout
    doOutput = true
    instanceFollowRedirects = false
    setRequestProperty("Content-Type", "application/json")
    setRequestProperty("Connection", "close")
    token?.let { setRequestProperty("Authorization", "Bearer $it") }
    val bytes = body.toByteArray()
    setFixedLengthStreamingMode(bytes.size)
    outputStream.use { it.write(bytes) }
    val status = responseCode
    return status to if (status == 200) inputStream.bufferedReader().use { it.readText() } else ""
}

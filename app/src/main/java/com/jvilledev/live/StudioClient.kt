package com.jvilledev.live

import java.io.IOException
import java.net.HttpURLConnection
import java.net.URL
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.withContext
import org.json.JSONException
import org.json.JSONObject

/** The desktop app refused a request or could not be reached. The message is safe to show. */
class StudioException(message: String) : Exception(message)

/**
 * Where Live is and how to get in. With a [pin] it is over the network, encrypted and checked against
 * that certificate; without one it is the USB tunnel to this phone's own 127.0.0.1.
 */
data class Connection(val host: String, val port: Int, val token: String, val pin: String?) {
    // The token stays out of anything that prints this.
    override fun toString() = "Connection($host:$port)"

    companion object {
        const val USB_HOST = "127.0.0.1"
        fun usb(port: Int, token: String) = Connection(USB_HOST, port, token, null)
    }
}

/**
 * Calls the tools of the desktop app's server (`crates/live-mcp` on `main`): JSON-RPC over HTTP with
 * a bearer token. The token is never logged or put in error messages.
 */
class StudioClient(val connection: Connection) {

    suspend fun state(): StudioState = StudioState.parse(call("get_state"))

    /** Returns the text the tool answered with. */
    suspend fun call(tool: String, arguments: JSONObject = JSONObject()): String = withContext(Dispatchers.IO) {
        val request = JSONObject()
            .put("jsonrpc", "2.0")
            .put("id", 1)
            .put("method", "tools/call")
            .put("params", JSONObject().put("name", tool).put("arguments", arguments))
        try {
            val result = JSONObject(post(request.toString())).getJSONObject("result")
            val text = result.getJSONArray("content").getJSONObject(0).getString("text")
            if (result.optBoolean("isError")) throw StudioException(text)
            text
        } catch (_: IOException) {
            throw StudioException(
                if (connection.pin == null) "Can't reach Live. Is it open and the USB tunnel set up?"
                else "Open Live on your PC. The controls come back on their own.",
            )
        } catch (_: JSONException) {
            throw StudioException(NOT_UNDERSTOOD)
        }
    }

    private fun post(body: String): String {
        val (host, port, token, pin) = connection
        val http = if (pin == null) {
            URL("http", host, port, "/mcp").openConnection() as HttpURLConnection
        } else {
            secureConnection(URL("https", host, port, "/mcp"), pin)
        }
        try {
            val (status, text) = http.postJson(body, timeout = 10_000, token = token)
            return when (status) {
                200 -> text
                401 -> throw StudioException("Live no longer accepts this phone. Connect it again.")
                else -> throw StudioException("Live answered with HTTP $status.")
            }
        } finally {
            http.disconnect()
        }
    }
}

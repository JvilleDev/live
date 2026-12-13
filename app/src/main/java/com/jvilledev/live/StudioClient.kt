package com.jvilledev.live

import java.io.IOException
import java.net.HttpURLConnection
import java.net.URL
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.withContext
import org.json.JSONObject

/** The desktop app refused a request or could not be reached. The message is safe to show. */
class StudioException(message: String) : Exception(message)

/**
 * Calls the tools of the desktop app's local server (`crates/live-mcp` on `main`): JSON-RPC over
 * HTTP with a bearer token. The token is never logged or put in error messages.
 */
class StudioClient(private val port: Int, private val token: String) {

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
        } catch (e: IOException) {
            throw StudioException("Can't reach Live. Is it open and the USB tunnel set up?")
        } catch (e: org.json.JSONException) {
            throw StudioException("Live sent an answer this app does not understand.")
        }
    }

    private fun post(body: String): String {
        val connection = URL("http://127.0.0.1:$port/mcp").openConnection() as HttpURLConnection
        try {
            connection.requestMethod = "POST"
            connection.connectTimeout = 3_000
            connection.readTimeout = 10_000
            connection.doOutput = true
            connection.setRequestProperty("Content-Type", "application/json")
            connection.setRequestProperty("Authorization", "Bearer $token")
            connection.outputStream.use { it.write(body.toByteArray()) }
            when (val status = connection.responseCode) {
                200 -> return connection.inputStream.bufferedReader().use { it.readText() }
                401 -> throw StudioException("Live rejected the token.")
                else -> throw StudioException("Live answered with HTTP $status.")
            }
        } finally {
            connection.disconnect()
        }
    }
}

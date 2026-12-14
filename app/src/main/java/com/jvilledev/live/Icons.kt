package com.jvilledev.live

import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.PathFillType
import androidx.compose.ui.graphics.SolidColor
import androidx.compose.ui.graphics.StrokeCap
import androidx.compose.ui.graphics.StrokeJoin
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.ui.graphics.vector.addPathNodes
import androidx.compose.ui.unit.dp

private fun builder() = ImageVector.Builder(defaultWidth = 24.dp, defaultHeight = 24.dp, viewportWidth = 24f, viewportHeight = 24f)

private fun lines(path: String) = builder().addPath(
    addPathNodes(path),
    stroke = SolidColor(Color.Black),
    strokeLineWidth = 2f,
    strokeLineCap = StrokeCap.Round,
    strokeLineJoin = StrokeJoin.Round,
).build()

private fun solid(path: String) = builder().addPath(
    addPathNodes(path),
    pathFillType = PathFillType.EvenOdd,
    fill = SolidColor(Color.Black),
).build()

private const val MIC = "M12 3a3 3 0 0 1 3 3v5a3 3 0 0 1-6 0V6a3 3 0 0 1 3-3zM5 11a7 7 0 0 0 14 0M12 18v3"
private const val SLASH = "M4 4l16 16"

object Icons {
    val mic = lines(MIC)
    val micOff = lines(MIC + SLASH)
    val media = lines("M9 18V5l11-2v13M9 18a3 3 0 1 1-6 0 3 3 0 0 1 6 0M20 16a3 3 0 1 1-6 0 3 3 0 0 1 6 0")
    val speaker = lines("M4 9h4l5-4v14l-5-4H4zM16.5 8.5a5 5 0 0 1 0 7M19 6a8.5 8.5 0 0 1 0 12")
    val speakerOff = lines("M4 9h4l5-4v14l-5-4H4zM17 9.5l5 5M22 9.5l-5 5")
    val plug = lines("M9 7V3M15 7V3M7 7h10v5a5 5 0 0 1-10 0zM12 17v4")
    val broadcast = lines("M12 10a2 2 0 1 1 0 4a2 2 0 1 1 0-4M8.5 15.5a5 5 0 0 1 0-7M15.5 8.5a5 5 0 0 1 0 7M5.6 18.4a9 9 0 0 1 0-12.8M18.4 5.6a9 9 0 0 1 0 12.8")
    val monitor = lines("M3 5h18v11H3zM8 20h8M12 16v4")
    val phone = lines("M8 3h8a1 1 0 0 1 1 1v16a1 1 0 0 1-1 1H8a1 1 0 0 1-1-1V4a1 1 0 0 1 1-1zM11 18h2")
    val grid = lines("M4 4h7v7H4zM13 4h7v7h-7zM4 13h7v7H4zM13 13h7v7h-7z")
    val chat = lines("M4 5h16v11H9l-5 4z")
    val send = lines("M4 4l17 8-17 8 3-8zM7 12h14")
    val layers = lines("M12 4l9 5-9 5-9-5zM3 14l9 5 9-5")
    val faders = lines("M7 4v16M17 4v16M4 14h6M14 8h6")
    val eye = lines("M2 12s4-7 10-7 10 7 10 7-4 7-10 7S2 12 2 12zM12 9a3 3 0 1 1 0 6a3 3 0 1 1 0-6")
    val eyeOff = lines("M2 12s4-7 10-7 10 7 10 7-4 7-10 7S2 12 2 12zM4 4l16 16")
    val stats = lines("M5 20V11M12 20V4M19 20v-6")
    val chevronRight = lines("M9 6l6 6-6 6")
    val chevronDown = lines("M6 9l6 6 6-6")
}

/** A platform's mark and color, or `null` for a destination that has neither. */
fun brand(name: String): Pair<ImageVector, Color>? = Brands.entries.firstOrNull { name.contains(it.key, ignoreCase = true) }?.value

// The same marks as `assets/brands` on `main`.
private val Brands = mapOf(
    "twitch" to (solid("M4.5 2 3 6v13h5v3h3l3-3h4l4-4V2H4.5ZM20 14l-3 3h-5l-3 3v-3H5V4h15v10ZM11 7h2v6h-2V7Zm5 0h2v6h-2V7Z") to Color(0xFF9146FF)),
    "youtube" to (solid("M5 5h14a4 4 0 0 1 4 4v6a4 4 0 0 1-4 4H5a4 4 0 0 1-4-4V9a4 4 0 0 1 4-4Zm5 3.5v7l6-3.5-6-3.5Z") to Color(0xFFFF4E45)),
    "kick" to (solid("M3 2h7v5h2V5h2V2h7v7h-2v2h-2v2h2v2h2v7h-7v-3h-2v-2h-2v5H3V2Z") to Color(0xFF53FC18)),
    "tiktok" to (solid("M13 2h3.500c.3 2.6 1.900 4.200 4.500 4.500V10c-1.700 0-3.200-.5-4.500-1.400v6.900a6.500 6.500 0 1 1-6.500-6.500c.3 0 .7 0 1 .1v3.600a3 3 0 1 0 2 2.800V2Z") to Color(0xFF25F4EE)),
    "facebook" to (solid("M12 2a10 10 0 0 0-1.600 19.900v-7H7.900V12h2.500V9.800c0-2.500 1.500-3.900 3.800-3.900 1.100 0 2.200.2 2.200.2v2.400h-1.200c-1.200 0-1.600.8-1.600 1.600V12h2.800l-.5 2.900h-2.300v7A10 10 0 0 0 12 2Z") to Color(0xFF1877F2)),
)

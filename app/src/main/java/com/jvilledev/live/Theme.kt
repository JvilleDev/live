package com.jvilledev.live

import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Typography
import androidx.compose.material3.darkColorScheme
import androidx.compose.runtime.Composable
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.text.font.Font
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.font.FontWeight

val Background = Color(0xFF131315)
val Raised = Color(0xFF1E1F22)
val Track = Color(0xFF303136)
val Bright = Color(0xFFF7F7F8)
val Body = Color(0xFFC9CAD0)
val Muted = Color(0xFF96979F)
val Accent = Color(0xFFE5484D)
/** The accent dark enough for white text on it. */
val AccentStrong = Color(0xFFC93A3F)
val Selected = Color(0xFF3A2023)
val Warning = Color(0xFFFFC163)

/** The desktop app's fonts. */
private val Geologica = FontFamily(
    Font(R.font.geologica_regular),
    Font(R.font.geologica_medium, FontWeight.Medium),
    Font(R.font.geologica_semibold, FontWeight.SemiBold),
)
val Mono = FontFamily(Font(R.font.azeret_mono))

@Composable
fun LiveTheme(content: @Composable () -> Unit) {
    val base = Typography()
    MaterialTheme(
        colorScheme = darkColorScheme(
            primary = Accent,
            onPrimary = Color.White,
            background = Background,
            onBackground = Body,
            surface = Background,
            onSurface = Body,
            surfaceContainerLow = Raised,
            error = Accent,
        ),
        typography = Typography(
            headlineMedium = base.headlineMedium.copy(fontFamily = Geologica),
            titleLarge = base.titleLarge.copy(fontFamily = Geologica),
            bodyLarge = base.bodyLarge.copy(fontFamily = Geologica),
            bodyMedium = base.bodyMedium.copy(fontFamily = Geologica),
            bodySmall = base.bodySmall.copy(fontFamily = Geologica),
            labelLarge = base.labelLarge.copy(fontFamily = Geologica),
        ),
        content = content,
    )
}

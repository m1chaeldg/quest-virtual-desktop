package com.example.ui.theme

import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Shapes
import androidx.compose.material3.darkColorScheme
import androidx.compose.material3.lightColorScheme
import androidx.compose.runtime.Composable
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.unit.dp

private val QuadDeskDarkColorScheme = darkColorScheme(
    primary = ElectricCyan,
    onPrimary = Color(0xFF04222B),
    primaryContainer = CyanDeep,
    onPrimaryContainer = CyanSoft,
    secondary = SignalEmerald,
    onSecondary = Color(0xFF022C22),
    secondaryContainer = EmeraldDeep,
    onSecondaryContainer = Color(0xFFA7F3D0),
    tertiary = AmberTelemetry,
    onTertiary = Color(0xFF2B1400),
    tertiaryContainer = AmberDeep,
    onTertiaryContainer = Color(0xFFFDE68A),
    error = CoralDrop,
    onError = Color(0xFF3F0212),
    errorContainer = CoralDeep,
    onErrorContainer = Color(0xFFFECDD3),
    background = ObsidianBg,
    onBackground = InkPrimary,
    surface = CarbonSurface,
    onSurface = InkPrimary,
    surfaceVariant = GlassElevated,
    onSurfaceVariant = InkSecondary,
    surfaceContainerLowest = ObsidianBg,
    surfaceContainerLow = CarbonSurface,
    surfaceContainer = GlassElevated,
    surfaceContainerHigh = SlateMuted,
    surfaceContainerHighest = Color(0xFF223044),
    outline = SlateBorder,
    outlineVariant = Color(0xFF1B2636),
)

private val QuadDeskLightColorScheme = lightColorScheme(
    primary = LightCyanPrimary,
    onPrimary = Color.White,
    primaryContainer = Color(0xFFE0F2FE),
    onPrimaryContainer = Color(0xFF0C4A6E),
    secondary = LightEmeraldSecondary,
    onSecondary = Color.White,
    secondaryContainer = Color(0xFFD1FAE5),
    onSecondaryContainer = Color(0xFF065F46),
    tertiary = LightAmberTertiary,
    onTertiary = Color.White,
    tertiaryContainer = Color(0xFFFEF3C7),
    onTertiaryContainer = Color(0xFF78350F),
    error = Color(0xFFE11D48),
    onError = Color.White,
    background = LightBg,
    onBackground = LightInk,
    surface = LightSurface,
    onSurface = LightInk,
    surfaceVariant = LightElevated,
    onSurfaceVariant = LightInkMuted,
    outline = LightBorder,
    outlineVariant = Color(0xFFE2E8F0),
)

val QuadDeskShapes = Shapes(
    extraSmall = RoundedCornerShape(6.dp),
    small = RoundedCornerShape(10.dp),
    medium = RoundedCornerShape(14.dp),
    large = RoundedCornerShape(20.dp),
    extraLarge = RoundedCornerShape(28.dp),
)

@Composable
fun QuadDeskTheme(
    darkTheme: Boolean = true,
    content: @Composable () -> Unit,
) {
    val colorScheme = if (darkTheme) QuadDeskDarkColorScheme else QuadDeskLightColorScheme

    MaterialTheme(
        colorScheme = colorScheme,
        typography = QuadDeskTypography,
        shapes = QuadDeskShapes,
        content = content,
    )
}
